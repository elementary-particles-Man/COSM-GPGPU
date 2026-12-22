//! ORDER032 physical A/B for the verified eight-layer resident shader.
//!
//! This harness is intentionally ignored and requires explicit local fixture and
//! SPIR-V paths.  It is a test-only path: it does not alter the production
//! backend, route secrets, or replace the legacy ABI.  The monolithic variant
//! keeps all eight material regions and the payload in one storage buffer and
//! dispatches one workgroup per record, so the seven inter-layer device-local
//! payload copies present in ORDER031 are absent from this variant.

use ash::{vk, Device, Entry, Instance};
use std::ffi::CString;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Instant;

const IDS: [u8; 8] = [30, 220, 179, 164, 39, 123, 135, 169];

#[derive(Clone)]
struct Record {
    material: Vec<u8>,
    plain: Vec<u8>,
    cipher: Vec<u8>,
}

#[derive(Clone)]
struct Group {
    unit_bytes: usize,
    records: Vec<Record>,
}

struct GpuBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: vk::DeviceSize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum SlotOwnership {
    Free = 0,
    HostWrite = 1,
    SubmittedGpu = 2,
    ConsumerRead = 3,
}

impl SlotOwnership {
    fn is_legal(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Free, Self::HostWrite)
                | (Self::HostWrite, Self::SubmittedGpu)
                | (Self::SubmittedGpu, Self::ConsumerRead)
                | (Self::ConsumerRead, Self::Free)
        )
    }
}

struct SlotOwnershipTracker {
    state: AtomicU8,
    transitions: AtomicUsize,
}

impl SlotOwnershipTracker {
    fn new() -> Self {
        Self {
            state: AtomicU8::new(SlotOwnership::Free as u8),
            transitions: AtomicUsize::new(0),
        }
    }

    fn transition(&self, expected: SlotOwnership, next: SlotOwnership) -> Result<(), String> {
        if !expected.is_legal(next) {
            return Err(format!("illegal slot transition {:?} -> {:?}", expected, next));
        }
        self.state
            .compare_exchange(
                expected as u8,
                next as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|actual| {
                format!(
                    "premature slot reuse or ownership race: expected={expected:?} actual_raw={actual} next={next:?}"
                )
            })?;
        self.transitions.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn transition_count(&self) -> usize {
        self.transitions.load(Ordering::Acquire)
    }
}

struct AsyncRingSlot {
    buffer: GpuBuffer,
    #[allow(dead_code)]
    descriptor_set: vk::DescriptorSet,
    command: vk::CommandBuffer,
    query_pool: vk::QueryPool,
    active: Option<(u64, usize)>,
    ownership: SlotOwnershipTracker,
}

struct StagedRingSlot {
    compute_buffer: GpuBuffer,
    input_staging: PersistentHostBuffer,
    output_staging: PersistentHostBuffer,
    command: vk::CommandBuffer,
    query_pool: vk::QueryPool,
    active: Option<(u64, usize)>,
}

struct PersistentHostBuffer {
    buffer: GpuBuffer,
    mapped: *mut u8,
}

struct PreparedAsyncBatch {
    job_index: usize,
    input: Vec<u8>,
    prepare_ns: u128,
}

impl GpuBuffer {
    unsafe fn destroy(self, device: &Device) {
        device.destroy_buffer(self.buffer, None);
        device.free_memory(self.memory, None);
    }
}

fn decode_hex(value: &str) -> Vec<u8> {
    assert!(value.len() % 2 == 0 && value.is_ascii());
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
        .collect()
}

fn parse_fixture(path: &Path, wanted_bytes: usize) -> Vec<Group> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    let mut groups = Vec::new();
    while let Some(header) = lines.next() {
        if header.trim().is_empty() {
            continue;
        }
        let fields: Vec<usize> = header
            .split_whitespace()
            .map(|field| field.parse().unwrap())
            .collect();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0], 880);
        assert_eq!(fields[1], 8);
        let unit_bytes = fields[2];
        let count = fields[3];
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let row: Vec<_> = lines.next().unwrap().split_whitespace().collect();
            assert_eq!(row.len(), 3);
            records.push(Record {
                material: decode_hex(row[0]),
                plain: decode_hex(row[1]),
                cipher: decode_hex(row[2]),
            });
        }
        if unit_bytes == wanted_bytes {
            groups.push(Group {
                unit_bytes,
                records,
            });
        }
    }
    assert!(!groups.is_empty(), "fixture has no requested unit size");
    groups
}

fn material_words(unit_bytes: usize) -> usize {
    let unit_words = unit_bytes / 4;
    let nblocks64 = (unit_bytes / 2) / 64;
    let nrecords16 = unit_words / 4;
    let m0 = 0;
    let m1 = m0 + 128;
    let m2 = m1 + 128 + 16 * (unit_words / 2);
    let m3 = m2 + 8 + unit_words;
    let m4 = m3 + 128;
    let m5 = m4 + 16 * (16 + 8 * nblocks64);
    let m6 = m5 + 128;
    let m7 = m6 + 16 + 8 * nrecords16;
    m7 + 36
}

fn append_words(dst: &mut Vec<u8>, bytes: &[u8]) {
    assert_eq!(bytes.len() % 4, 0);
    dst.extend_from_slice(bytes);
}

fn packed_input(group: &Group, direction: u32) -> Vec<u8> {
    let count = group.records.len();
    let mut out =
        Vec::with_capacity(16 + count * (material_words(group.unit_bytes) * 4 + group.unit_bytes));
    out.extend_from_slice(&(count as u32).to_le_bytes());
    out.extend_from_slice(&(group.unit_bytes as u32).to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&direction.to_le_bytes());
    for record in &group.records {
        assert_eq!(record.material.len(), material_words(group.unit_bytes) * 4);
        assert_eq!(record.plain.len(), group.unit_bytes);
        assert_eq!(record.cipher.len(), group.unit_bytes);
        append_words(&mut out, &record.material);
        append_words(
            &mut out,
            if direction == 0 {
                &record.plain
            } else {
                &record.cipher
            },
        );
    }
    out
}

fn host_memory_type(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    requirements: vk::MemoryRequirements,
) -> u32 {
    let properties = unsafe { instance.get_physical_device_memory_properties(physical) };
    let required = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    (0..properties.memory_type_count)
        .find(|&index| {
            (requirements.memory_type_bits & (1 << index)) != 0
                && properties.memory_types[index as usize]
                    .property_flags
                    .contains(required)
        })
        .expect("host-visible coherent Vulkan memory")
}

unsafe fn create_buffer_with_properties(
    instance: &Instance,
    device: &Device,
    physical: vk::PhysicalDevice,
    size: vk::DeviceSize,
    usage: vk::BufferUsageFlags,
    properties: vk::MemoryPropertyFlags,
) -> GpuBuffer {
    let info = vk::BufferCreateInfo::builder()
        .size(size)
        .usage(usage)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let buffer = device.create_buffer(&info, None).unwrap();
    let requirements = device.get_buffer_memory_requirements(buffer);
    let memory_properties = instance.get_physical_device_memory_properties(physical);
    let memory_type_index = (0..memory_properties.memory_type_count)
        .find(|&index| {
            (requirements.memory_type_bits & (1 << index)) != 0
                && memory_properties.memory_types[index as usize]
                    .property_flags
                    .contains(properties)
        })
        .expect("requested Vulkan memory properties");
    let allocation = vk::MemoryAllocateInfo::builder()
        .allocation_size(requirements.size)
        .memory_type_index(memory_type_index);
    let memory = device.allocate_memory(&allocation, None).unwrap();
    device.bind_buffer_memory(buffer, memory, 0).unwrap();
    GpuBuffer {
        buffer,
        memory,
        size,
    }
}

unsafe fn create_device_local_buffer(
    instance: &Instance,
    device: &Device,
    physical: vk::PhysicalDevice,
    size: vk::DeviceSize,
) -> GpuBuffer {
    create_buffer_with_properties(
        instance,
        device,
        physical,
        size,
        vk::BufferUsageFlags::STORAGE_BUFFER
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::TRANSFER_DST,
        vk::MemoryPropertyFlags::DEVICE_LOCAL,
    )
}

unsafe fn create_persistent_host_buffer(
    instance: &Instance,
    device: &Device,
    physical: vk::PhysicalDevice,
    size: vk::DeviceSize,
    usage: vk::BufferUsageFlags,
) -> PersistentHostBuffer {
    let buffer = create_buffer_with_properties(
        instance,
        device,
        physical,
        size,
        usage,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
    );
    let mapped = device
        .map_memory(buffer.memory, 0, buffer.size, vk::MemoryMapFlags::empty())
        .unwrap()
        .cast();
    PersistentHostBuffer { buffer, mapped }
}

unsafe fn write_persistent_buffer(buffer: &PersistentHostBuffer, bytes: &[u8]) {
    assert_eq!(bytes.len(), buffer.buffer.size as usize);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.mapped, bytes.len());
}

unsafe fn read_persistent_buffer(buffer: &PersistentHostBuffer) -> Vec<u8> {
    let mut out = vec![0u8; buffer.buffer.size as usize];
    std::ptr::copy_nonoverlapping(buffer.mapped.cast_const(), out.as_mut_ptr(), out.len());
    out
}

unsafe fn destroy_persistent_host_buffer(buffer: PersistentHostBuffer, device: &Device) {
    device.unmap_memory(buffer.buffer.memory);
    buffer.buffer.destroy(device);
}

unsafe fn create_buffer(
    instance: &Instance,
    device: &Device,
    physical: vk::PhysicalDevice,
    bytes: &[u8],
) -> GpuBuffer {
    assert_eq!(bytes.len() % 4, 0);
    let info = vk::BufferCreateInfo::builder()
        .size(bytes.len() as u64)
        .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let buffer = device.create_buffer(&info, None).unwrap();
    let requirements = device.get_buffer_memory_requirements(buffer);
    let allocation = vk::MemoryAllocateInfo::builder()
        .allocation_size(requirements.size)
        .memory_type_index(host_memory_type(instance, physical, requirements));
    let memory = device.allocate_memory(&allocation, None).unwrap();
    device.bind_buffer_memory(buffer, memory, 0).unwrap();
    let mapped = device
        .map_memory(memory, 0, bytes.len() as u64, vk::MemoryMapFlags::empty())
        .unwrap();
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast(), bytes.len());
    device.unmap_memory(memory);
    GpuBuffer {
        buffer,
        memory,
        size: bytes.len() as u64,
    }
}

unsafe fn read_buffer(device: &Device, buffer: &GpuBuffer) -> Vec<u8> {
    let mapped = device
        .map_memory(buffer.memory, 0, buffer.size, vk::MemoryMapFlags::empty())
        .unwrap();
    let mut out = vec![0u8; buffer.size as usize];
    std::ptr::copy_nonoverlapping(mapped.cast_const().cast(), out.as_mut_ptr(), out.len());
    device.unmap_memory(buffer.memory);
    out
}

unsafe fn write_buffer(device: &Device, buffer: &GpuBuffer, bytes: &[u8]) {
    assert_eq!(bytes.len(), buffer.size as usize);
    let mapped = device
        .map_memory(
            buffer.memory,
            0,
            buffer.size,
            vk::MemoryMapFlags::empty(),
        )
        .unwrap();
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast(), bytes.len());
    device.unmap_memory(buffer.memory);
}

unsafe fn retire_timeline_slot(
    device: &Device,
    timeline: vk::Semaphore,
    slot: &AsyncRingSlot,
    timestamp_period: f64,
    value: u64,
    run_start: &Instant,
) -> Result<(u128, Vec<u8>, u128, u128, u128), Box<dyn std::error::Error>> {
    let semaphores = [timeline];
    let values = [value];
    let wait_info = vk::SemaphoreWaitInfo::builder()
        .semaphores(&semaphores)
        .values(&values);
    let wait_start = Instant::now();
    device.wait_semaphores(&wait_info, u64::MAX)?;
    let wait_ns = wait_start.elapsed().as_nanos();
    let completion_offset_ns = run_start.elapsed().as_nanos();

    let mut timestamps = [0u64; 2];
    device.get_query_pool_results(
        slot.query_pool,
        0,
        2,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
    )?;
    let gpu_ns = ((timestamps[1].wrapping_sub(timestamps[0]) as f64) * timestamp_period)
        .round() as u128;
    let readback_start = Instant::now();
    let output = read_buffer(device, &slot.buffer);
    let readback_ns = readback_start.elapsed().as_nanos();
    Ok((
        gpu_ns,
        output,
        wait_ns,
        readback_ns,
        completion_offset_ns,
    ))
}

unsafe fn retire_staged_timeline_slot(
    device: &Device,
    timeline: vk::Semaphore,
    slot: &StagedRingSlot,
    timestamp_period: f64,
    value: u64,
    run_start: &Instant,
) -> Result<(u128, u128, u128, Vec<u8>, u128, u128, u128), Box<dyn std::error::Error>> {
    let semaphores = [timeline];
    let values = [value];
    let wait_info = vk::SemaphoreWaitInfo::builder()
        .semaphores(&semaphores)
        .values(&values);
    let wait_start = Instant::now();
    device.wait_semaphores(&wait_info, u64::MAX)?;
    let wait_ns = wait_start.elapsed().as_nanos();
    let completion_offset_ns = run_start.elapsed().as_nanos();

    let mut timestamps = [0u64; 6];
    device.get_query_pool_results(
        slot.query_pool,
        0,
        6,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
    )?;
    let elapsed = |start: usize, end: usize| {
        ((timestamps[end].wrapping_sub(timestamps[start]) as f64) * timestamp_period).round()
            as u128
    };
    let h2d_ns = elapsed(0, 1);
    let compute_ns = elapsed(2, 3);
    let d2h_ns = elapsed(4, 5);
    let readback_start = Instant::now();
    let output = read_persistent_buffer(&slot.output_staging);
    let readback_ns = readback_start.elapsed().as_nanos();
    Ok((
        h2d_ns,
        compute_ns,
        d2h_ns,
        output,
        wait_ns,
        readback_ns,
        completion_offset_ns,
    ))
}

unsafe fn run_group(
    shader_path: &Path,
    group: &Group,
    direction: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let input = packed_input(group, direction);
    let entry = Entry::load()?;
    let app_name = CString::new("cosm-order032")?;
    let engine_name = CString::new("cosm-gpgpu")?;
    let app = vk::ApplicationInfo::builder()
        .application_name(&app_name)
        .engine_name(&engine_name)
        .api_version(vk::API_VERSION_1_1);
    let instance = entry.create_instance(
        &vk::InstanceCreateInfo::builder().application_info(&app),
        None,
    )?;
    let (physical, queue_family) = instance
        .enumerate_physical_devices()?
        .into_iter()
        .find_map(|device| {
            instance
                .get_physical_device_queue_family_properties(device)
                .iter()
                .enumerate()
                .find(|(_, properties)| properties.queue_flags.contains(vk::QueueFlags::COMPUTE))
                .map(|(index, _)| (device, index as u32))
        })
        .ok_or("no compute Vulkan device")?;
    let queue_info = [vk::DeviceQueueCreateInfo::builder()
        .queue_family_index(queue_family)
        .queue_priorities(&[1.0])
        .build()];
    let device = instance.create_device(
        physical,
        &vk::DeviceCreateInfo::builder().queue_create_infos(&queue_info),
        None,
    )?;
    let queue = device.get_device_queue(queue_family, 0);
    let descriptor_binding = [vk::DescriptorSetLayoutBinding::builder()
        .binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .build()];
    let descriptor_layout = device.create_descriptor_set_layout(
        &vk::DescriptorSetLayoutCreateInfo::builder().bindings(&descriptor_binding),
        None,
    )?;
    let set_layouts = [descriptor_layout];
    let pipeline_layout = device.create_pipeline_layout(
        &vk::PipelineLayoutCreateInfo::builder().set_layouts(&set_layouts),
        None,
    )?;
    let buffer = create_buffer(&instance, &device, physical, &input);
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .build()];
    let descriptor_pool = device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(1)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_set = device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&set_layouts),
    )?[0];
    let buffer_info = [vk::DescriptorBufferInfo::builder()
        .buffer(buffer.buffer)
        .offset(0)
        .range(buffer.size)
        .build()];
    let writes = [vk::WriteDescriptorSet::builder()
        .dst_set(descriptor_set)
        .dst_binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .buffer_info(&buffer_info)
        .build()];
    device.update_descriptor_sets(&writes, &[]);
    let shader_bytes = std::fs::read(shader_path)?;
    let code = ash::util::read_spv(&mut Cursor::new(shader_bytes))?;
    let module =
        device.create_shader_module(&vk::ShaderModuleCreateInfo::builder().code(&code), None)?;
    let name = CString::new("main")?;
    let stage = vk::PipelineShaderStageCreateInfo::builder()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&name);
    let pipeline = device
        .create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::builder()
                .stage(stage.build())
                .layout(pipeline_layout)
                .build()],
            None,
        )
        .map_err(|(_, error)| error)?[0];
    device.destroy_shader_module(module, None);
    let query_pool = device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(2),
        None,
    )?;
    let command_pool = device.create_command_pool(
        &vk::CommandPoolCreateInfo::builder()
            .queue_family_index(queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
        None,
    )?;
    let command = device.allocate_command_buffers(
        &vk::CommandBufferAllocateInfo::builder()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1),
    )?[0];
    device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::builder())?;
    device.cmd_reset_query_pool(command, query_pool, 0, 2);
    device.cmd_write_timestamp(
        command,
        vk::PipelineStageFlags::COMPUTE_SHADER,
        query_pool,
        0,
    );
    device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, pipeline);
    device.cmd_bind_descriptor_sets(
        command,
        vk::PipelineBindPoint::COMPUTE,
        pipeline_layout,
        0,
        &[descriptor_set],
        &[],
    );
    let dispatch_groups = std::env::var("COSM_ORDER035_DISPATCH_GROUPS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(group.records.len());
    assert!(dispatch_groups > 0 && dispatch_groups <= group.records.len());
    device.cmd_dispatch(command, dispatch_groups as u32, 1, 1);
    device.cmd_write_timestamp(
        command,
        vk::PipelineStageFlags::COMPUTE_SHADER,
        query_pool,
        1,
    );
    device.end_command_buffer(command)?;
    let fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
    let command_buffers = [command];
    let submit = [vk::SubmitInfo::builder()
        .command_buffers(&command_buffers)
        .build()];
    let host_start = Instant::now();
    device.queue_submit(queue, &submit, fence)?;
    device.wait_for_fences(&[fence], true, u64::MAX)?;
    let end_to_end_ns = host_start.elapsed().as_nanos();
    let mut timestamps = [0u64; 2];
    device.get_query_pool_results(
        query_pool,
        0,
        2,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
    )?;
    let properties = instance.get_physical_device_properties(physical);
    let gpu_ns = ((timestamps[1].wrapping_sub(timestamps[0]) as f64)
        * properties.limits.timestamp_period as f64)
        .round() as u128;
    let output = read_buffer(&device, &buffer);
    // The four-word header is global; it is not part of each record stride.
    let stride = material_words(group.unit_bytes) + group.unit_bytes / 4;
    for (index, record) in group.records.iter().enumerate() {
        let payload_offset = (stride * index + 4 + material_words(group.unit_bytes)) * 4;
        let expected = if direction == 0 {
            &record.cipher
        } else {
            &record.plain
        };
        let actual = &output[payload_offset..payload_offset + group.unit_bytes];
        if actual != expected {
            let first_diff = actual
                .iter()
                .zip(expected)
                .position(|(actual, expected)| actual != expected);
            let shifted_match =
                expected.len() > 16 && actual[..expected.len() - 16] == expected[16..];
            panic!(
                "fused parity mismatch unit={index} first_diff={first_diff:?} shifted_16_match={shifted_match} actual_prefix={:02x?} expected_prefix={:02x?}",
                &actual[..actual.len().min(32)],
                &expected[..expected.len().min(32)]
            );
        }
    }
    let throughput = if gpu_ns == 0 {
        0.0
    } else {
        (group.records.len() * group.unit_bytes) as f64 * 1_000_000_000.0 / gpu_ns as f64
    };
    let variant = if std::env::var_os("COSM_ORDER035_DISPATCH_GROUPS").is_some() {
        "BOUNDED_PERSISTENT"
    } else {
        "MONOLITHIC"
    };
    let marker = if variant == "BOUNDED_PERSISTENT" {
        "ORDER035_AB"
    } else {
        "ORDER032_FUSED_AB"
    };
    println!(
        "{marker},variant={variant},unit_bytes={},count={},dispatch_groups={},direction={},gpu_ns={},end_to_end_ns={},throughput_bytes_s={:.3},host_upload_bytes={},intermediate_device_copy_bytes=0,eliminated_legacy_copy_bytes={},per_layer_gpu_ns=FUSED_SINGLE_TIMESTAMP,vgpr=UNAVAILABLE,sgpr=UNAVAILABLE,spill=UNAVAILABLE,scratch=UNAVAILABLE",
        group.unit_bytes,
        group.records.len(),
        dispatch_groups,
        if direction == 0 { "ENCRYPT" } else { "DECRYPT" },
        gpu_ns,
        end_to_end_ns,
        throughput,
        input.len(),
        7 * group.records.len() * group.unit_bytes
    );
    device.device_wait_idle()?;
    device.destroy_fence(fence, None);
    device.free_command_buffers(command_pool, &[command]);
    device.destroy_command_pool(command_pool, None);
    device.destroy_query_pool(query_pool, None);
    device.destroy_pipeline(pipeline, None);
    device.destroy_descriptor_pool(descriptor_pool, None);
    buffer.destroy(&device);
    device.destroy_pipeline_layout(pipeline_layout, None);
    device.destroy_descriptor_set_layout(descriptor_layout, None);
    device.destroy_device(None);
    instance.destroy_instance(None);
    Ok(())
}

/// Reuse the verified ORDER032 execution path for a bounded independent-batch
/// saturation sweep. Records are repeated from the public 512-record fixture;
/// no production or protected material is introduced.
pub unsafe fn run_repeated_saturation(
    fixture_path: &Path,
    shader_path: &Path,
    unit_bytes: usize,
    count: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let base = parse_fixture(fixture_path, unit_bytes)
        .into_iter()
        .find(|group| group.records.len() == 512)
        .ok_or("missing 512-record genuine fixture")?;
    let row_bytes = material_words(unit_bytes)
        .checked_mul(4)
        .and_then(|bytes| bytes.checked_add(unit_bytes))
        .ok_or("row size overflow")?;
    let total_bytes = 16usize
        .checked_add(count.checked_mul(row_bytes).ok_or("batch size overflow")?)
        .ok_or("batch size overflow")?;
    const RESIDENT_CAPACITY: usize = 256 * 1024 * 1024;
    if total_bytes > RESIDENT_CAPACITY {
        return Err(format!(
            "batch exceeds validated 256 MiB contract: unit={unit_bytes} count={count} bytes={total_bytes}"
        )
        .into());
    }
    let mut records = Vec::with_capacity(count);
    for index in 0..count {
        let source = &base.records[index % base.records.len()];
        records.push(Record {
            material: source.material.clone(),
            plain: source.plain.clone(),
            cipher: source.cipher.clone(),
        });
    }
    let group = Group { unit_bytes, records };
    println!(
        "ORDER034_SATURATION_BEGIN,unit_bytes={unit_bytes},count={count},packed_bytes={total_bytes},cap_bytes={RESIDENT_CAPACITY},shader={}",
        shader_path.display()
    );
    for direction in [0u32, 1u32] {
        run_group(shader_path, &group, direction)?;
    }
    println!("ORDER034_SATURATION_END,unit_bytes={unit_bytes},count={count},parity=EXACT");
    Ok(())
}

/// Submit a pre-recorded genuine-CSE backlog without a fence or readback
/// between independent batches.  The same command buffer is submitted twice:
/// once as a cold run and once after restoring the input buffers, proving the
/// command-buffer reuse path.  This remains a physical test harness only.
#[allow(dead_code)]
pub unsafe fn run_continuous_backlog(
    fixture_path: &Path,
    shader_path: &Path,
    unit_bytes: usize,
    records_per_batch: usize,
    batch_count: usize,
    dispatch_groups: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    if records_per_batch == 0 || batch_count == 0 || dispatch_groups == 0 {
        return Err("continuous backlog dimensions must be non-zero".into());
    }
    if usize::try_from(dispatch_groups).unwrap_or(usize::MAX) > records_per_batch {
        return Err("dispatch groups exceed records per batch".into());
    }
    let base = parse_fixture(fixture_path, unit_bytes)
        .into_iter()
        .find(|group| group.records.len() == 512)
        .ok_or("missing 512-record genuine fixture")?;
    let row_bytes = material_words(unit_bytes)
        .checked_mul(4)
        .and_then(|bytes| bytes.checked_add(unit_bytes))
        .ok_or("row size overflow")?;
    let batch_bytes = 16usize
        .checked_add(records_per_batch.checked_mul(row_bytes).ok_or("batch size overflow")?)
        .ok_or("batch size overflow")?;
    let total_bytes = batch_bytes
        .checked_mul(batch_count)
        .ok_or("backlog size overflow")?;
    const RESIDENT_CAPACITY: usize = 256 * 1024 * 1024;
    if total_bytes > RESIDENT_CAPACITY {
        return Err(format!(
            "backlog exceeds validated 256 MiB contract: unit={unit_bytes} batches={batch_count} bytes={total_bytes}"
        )
        .into());
    }

    let direction = std::env::var("COSM_ORDER037_DIRECTION")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    if direction > 1 {
        return Err("direction must be 0 or 1".into());
    }

    let mut groups = Vec::with_capacity(batch_count);
    for batch in 0..batch_count {
        let mut records = Vec::with_capacity(records_per_batch);
        for index in 0..records_per_batch {
            let source = &base.records[(batch * records_per_batch + index) % base.records.len()];
            records.push(Record {
                material: source.material.clone(),
                plain: source.plain.clone(),
                cipher: source.cipher.clone(),
            });
        }
        groups.push(Group { unit_bytes, records });
    }
    let inputs = groups
        .iter()
        .map(|group| packed_input(group, direction))
        .collect::<Vec<_>>();

    let entry = Entry::load()?;
    let app_name = CString::new("cosm-order037")?;
    let engine_name = CString::new("cosm-gpgpu")?;
    let app = vk::ApplicationInfo::builder()
        .application_name(&app_name)
        .engine_name(&engine_name)
        .api_version(vk::API_VERSION_1_1);
    let instance = entry.create_instance(
        &vk::InstanceCreateInfo::builder().application_info(&app),
        None,
    )?;
    let (physical, queue_family) = instance
        .enumerate_physical_devices()?
        .into_iter()
        .find_map(|device| {
            instance
                .get_physical_device_queue_family_properties(device)
                .iter()
                .enumerate()
                .find(|(_, properties)| properties.queue_flags.contains(vk::QueueFlags::COMPUTE))
                .map(|(index, _)| (device, index as u32))
        })
        .ok_or("no compute Vulkan device")?;
    let queue_info = [vk::DeviceQueueCreateInfo::builder()
        .queue_family_index(queue_family)
        .queue_priorities(&[1.0])
        .build()];
    let device = instance.create_device(
        physical,
        &vk::DeviceCreateInfo::builder().queue_create_infos(&queue_info),
        None,
    )?;
    let queue = device.get_device_queue(queue_family, 0);
    let descriptor_binding = [vk::DescriptorSetLayoutBinding::builder()
        .binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .build()];
    let descriptor_layout = device.create_descriptor_set_layout(
        &vk::DescriptorSetLayoutCreateInfo::builder().bindings(&descriptor_binding),
        None,
    )?;
    let set_layouts = [descriptor_layout];
    let pipeline_layout = device.create_pipeline_layout(
        &vk::PipelineLayoutCreateInfo::builder().set_layouts(&set_layouts),
        None,
    )?;
    let buffers = inputs
        .iter()
        .map(|input| create_buffer(&instance, &device, physical, input))
        .collect::<Vec<_>>();
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(batch_count as u32)
        .build()];
    let descriptor_pool = device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(batch_count as u32)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_sets = device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&vec![descriptor_layout; batch_count]),
    )?;
    let buffer_infos = buffers
        .iter()
        .map(|buffer| {
            vk::DescriptorBufferInfo::builder()
                .buffer(buffer.buffer)
                .offset(0)
                .range(buffer.size)
                .build()
        })
        .collect::<Vec<_>>();
    let writes = descriptor_sets
        .iter()
        .zip(buffer_infos.iter())
        .map(|(descriptor_set, buffer_info)| {
            vk::WriteDescriptorSet::builder()
                .dst_set(*descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(std::slice::from_ref(buffer_info))
                .build()
        })
        .collect::<Vec<_>>();
    device.update_descriptor_sets(&writes, &[]);

    let shader_bytes = std::fs::read(shader_path)?;
    let code = ash::util::read_spv(&mut Cursor::new(shader_bytes))?;
    let module = device.create_shader_module(
        &vk::ShaderModuleCreateInfo::builder().code(&code),
        None,
    )?;
    let name = CString::new("main")?;
    let stage = vk::PipelineShaderStageCreateInfo::builder()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&name);
    let pipeline = device
        .create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::builder()
                .stage(stage.build())
                .layout(pipeline_layout)
                .build()],
            None,
        )
        .map_err(|(_, error)| error)?[0];
    device.destroy_shader_module(module, None);

    if batch_count == 0 {
        return Err("batch_count must be non-zero".into());
    }
    let query_count = batch_count.checked_mul(2).ok_or("query count overflow")?;
    let query_count_u32 = u32::try_from(query_count).map_err(|_| "query count exceeds u32")?;
    let query_pool = device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(query_count_u32),
        None,
    )?;
    let command_pool = device.create_command_pool(
        &vk::CommandPoolCreateInfo::builder()
            .queue_family_index(queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
        None,
    )?;
    let command = device.allocate_command_buffers(
        &vk::CommandBufferAllocateInfo::builder()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1),
    )?[0];
    let record_start = Instant::now();
    device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::builder())?;
    device.cmd_reset_query_pool(command, query_pool, 0, query_count as u32);
    device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, pipeline);
    for (index, descriptor_set) in descriptor_sets.iter().enumerate() {
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            query_pool,
            (index * 2) as u32,
        );
        device.cmd_bind_descriptor_sets(
            command,
            vk::PipelineBindPoint::COMPUTE,
            pipeline_layout,
            0,
            &[*descriptor_set],
            &[],
        );
        device.cmd_dispatch(command, dispatch_groups, 1, 1);
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            query_pool,
            (index * 2 + 1) as u32,
        );
    }
    device.end_command_buffer(command)?;
    let command_record_ns = record_start.elapsed().as_nanos();
    let fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
    let command_buffers = [command];
    let submit = [vk::SubmitInfo::builder()
        .command_buffers(&command_buffers)
        .build()];
    let properties = instance.get_physical_device_properties(physical);

    for repetition in 0..2usize {
        let restore_start = Instant::now();
        if repetition != 0 {
            for (buffer, input) in buffers.iter().zip(inputs.iter()) {
                let mapped = device.map_memory(
                    buffer.memory,
                    0,
                    buffer.size,
                    vk::MemoryMapFlags::empty(),
                )?;
                std::ptr::copy_nonoverlapping(input.as_ptr(), mapped.cast(), input.len());
                device.unmap_memory(buffer.memory);
            }
        }
        let restore_ns = restore_start.elapsed().as_nanos();
        if repetition != 0 {
            device.reset_fences(&[fence])?;
        }
        let submit_start = Instant::now();
        device.queue_submit(queue, &submit, fence)?;
        let queue_submit_ns = submit_start.elapsed().as_nanos();
        let wait_start = Instant::now();
        device.wait_for_fences(&[fence], true, u64::MAX)?;
        let fence_wait_ns = wait_start.elapsed().as_nanos();
        let submit_to_fence_ns = submit_start.elapsed().as_nanos();
        let mut timestamps = vec![0u64; query_count];
        device.get_query_pool_results(
            query_pool,
            0,
            query_count as u32,
            &mut timestamps,
            vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
        )?;
        let timestamp_period = properties.limits.timestamp_period as f64;
        let mut gpu_sum_ns = 0u128;
        for index in 0..batch_count {
            gpu_sum_ns += ((timestamps[index * 2 + 1]
                .wrapping_sub(timestamps[index * 2]) as f64)
                * timestamp_period)
                .round() as u128;
        }
        let gpu_span_ns = ((timestamps[query_count - 1]
            .wrapping_sub(timestamps[0]) as f64)
            * timestamp_period)
            .round() as u128;
        let gpu_gap_ns = gpu_span_ns.saturating_sub(gpu_sum_ns);
        let readback_start = Instant::now();
        for (group, buffer) in groups.iter().zip(buffers.iter()) {
            let output = read_buffer(&device, buffer);
            let stride = material_words(group.unit_bytes) + group.unit_bytes / 4;
            for (index, record) in group.records.iter().enumerate() {
                let payload_offset = (stride * index + 4 + material_words(group.unit_bytes)) * 4;
                let expected = if direction == 0 {
                    &record.cipher
                } else {
                    &record.plain
                };
                let actual = &output[payload_offset..payload_offset + group.unit_bytes];
                if actual != expected {
                    return Err(format!(
                        "continuous parity mismatch batch={index} direction={direction}"
                    )
                    .into());
                }
            }
        }
        let readback_ns = readback_start.elapsed().as_nanos();
        let end_to_end_ns = submit_to_fence_ns + readback_ns;
        let payload_bytes = (records_per_batch * batch_count * unit_bytes) as f64;
        let rate = |duration_ns: u128| {
            if duration_ns == 0 {
                0.0
            } else {
                payload_bytes * 1_000_000_000.0 / duration_ns as f64
            }
        };
        println!(
            "ORDER037_CONTINUOUS,phase={},unit_bytes={},records_per_batch={},batch_count={},total_records={},dispatch_groups={},direction={},gpu_sum_ns={},gpu_span_ns={},gpu_gap_ns={},queue_submit_ns={},fence_wait_ns={},submit_to_fence_ns={},readback_ns={},end_to_end_ns={},command_record_ns={},restore_ns={},gpu_throughput_bytes_s={:.3},submit_fence_throughput_bytes_s={:.3},end_to_end_throughput_bytes_s={:.3},intermediate_device_copy_bytes=0,parity=EXACT",
            if repetition == 0 { "COLD" } else { "STEADY_REUSED_COMMAND" },
            unit_bytes,
            records_per_batch,
            batch_count,
            records_per_batch * batch_count,
            dispatch_groups,
            if direction == 0 { "ENCRYPT" } else { "DECRYPT" },
            gpu_sum_ns,
            gpu_span_ns,
            gpu_gap_ns,
            queue_submit_ns,
            fence_wait_ns,
            submit_to_fence_ns,
            readback_ns,
            end_to_end_ns,
            command_record_ns,
            restore_ns,
            rate(gpu_span_ns),
            rate(submit_to_fence_ns),
            rate(end_to_end_ns),
        );
    }

    device.device_wait_idle()?;
    device.destroy_fence(fence, None);
    device.free_command_buffers(command_pool, &[command]);
    device.destroy_command_pool(command_pool, None);
    device.destroy_query_pool(query_pool, None);
    device.destroy_pipeline(pipeline, None);
    for buffer in buffers {
        buffer.destroy(&device);
    }
    device.destroy_descriptor_pool(descriptor_pool, None);
    device.destroy_pipeline_layout(pipeline_layout, None);
    device.destroy_descriptor_set_layout(descriptor_layout, None);
    device.destroy_device(None);
    instance.destroy_instance(None);
    Ok(())
}

/// Run a finite genuine-CSE producer/consumer ring.  The producer prepares
/// the next public-fixture batch while the Vulkan queue executes earlier
/// batches.  A timeline semaphore value owns each slot until its GPU signal;
/// only then may the host read it and write the next input into that slot.
/// This remains a physical test harness and preserves the in-place shader ABI.
#[allow(dead_code)]
pub unsafe fn run_async_ring(
    fixture_path: &Path,
    shader_path: &Path,
    unit_bytes: usize,
    records_per_batch: usize,
    total_batches: usize,
    ring_depth: usize,
    dispatch_groups: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    if records_per_batch == 0 || total_batches == 0 || ring_depth == 0 || dispatch_groups == 0 {
        return Err("async ring dimensions must be non-zero".into());
    }
    if usize::try_from(dispatch_groups).unwrap_or(usize::MAX) > records_per_batch {
        return Err("dispatch groups exceed records per batch".into());
    }
    let producer_base = parse_fixture(fixture_path, unit_bytes)
        .into_iter()
        .find(|group| group.records.len() == 512)
        .ok_or("missing 512-record genuine fixture")?;
    let validation_base = parse_fixture(fixture_path, unit_bytes)
        .into_iter()
        .find(|group| group.records.len() == 512)
        .ok_or("missing validation fixture")?;
    let row_bytes = material_words(unit_bytes)
        .checked_mul(4)
        .and_then(|bytes| bytes.checked_add(unit_bytes))
        .ok_or("row size overflow")?;
    let batch_bytes = 16usize
        .checked_add(
            records_per_batch
                .checked_mul(row_bytes)
                .ok_or("batch size overflow")?,
        )
        .ok_or("batch size overflow")?;
    const RESIDENT_CAPACITY: usize = 256 * 1024 * 1024;
    let resident_bytes = batch_bytes
        .checked_mul(ring_depth)
        .ok_or("resident ring size overflow")?;
    if resident_bytes > RESIDENT_CAPACITY {
        return Err(format!(
            "async ring exceeds validated 256 MiB contract: unit={unit_bytes} ring={ring_depth} bytes={resident_bytes}"
        )
        .into());
    }
    let direction = std::env::var("COSM_ORDER038_DIRECTION")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    if direction > 1 {
        return Err("direction must be 0 or 1".into());
    }
    let ring_depth_u32 = u32::try_from(ring_depth).map_err(|_| "ring depth exceeds u32")?;

    let entry = Entry::load()?;
    let app_name = CString::new("cosm-order038")?;
    let engine_name = CString::new("cosm-gpgpu")?;
    let app = vk::ApplicationInfo::builder()
        .application_name(&app_name)
        .engine_name(&engine_name)
        .api_version(vk::API_VERSION_1_2);
    let instance = entry.create_instance(
        &vk::InstanceCreateInfo::builder().application_info(&app),
        None,
    )?;
    let queue_family_override = std::env::var("COSM_ORDER039_QUEUE_FAMILY")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let (physical, queue_family) = instance
        .enumerate_physical_devices()?
        .into_iter()
        .find_map(|device| {
            instance
                .get_physical_device_queue_family_properties(device)
                .iter()
                .enumerate()
                .find(|(index, properties)| {
                    properties.queue_flags.contains(vk::QueueFlags::COMPUTE)
                        && queue_family_override
                            .map(|wanted| *index as u32 == wanted)
                            .unwrap_or(true)
                })
                .map(|(index, _)| (device, index as u32))
        })
        .ok_or("no compute Vulkan device")?;
    let mut supported_timeline = vk::PhysicalDeviceTimelineSemaphoreFeatures::default();
    let mut supported_features = vk::PhysicalDeviceFeatures2::default();
    supported_features.p_next =
        &mut supported_timeline as *mut vk::PhysicalDeviceTimelineSemaphoreFeatures
            as *mut std::ffi::c_void;
    instance.get_physical_device_features2(physical, &mut supported_features);
    if supported_timeline.timeline_semaphore != vk::TRUE {
        return Err("timeline semaphore feature unavailable".into());
    }
    let queue_info = [vk::DeviceQueueCreateInfo::builder()
        .queue_family_index(queue_family)
        .queue_priorities(&[1.0])
        .build()];
    let mut enabled_timeline = vk::PhysicalDeviceTimelineSemaphoreFeatures::builder()
        .timeline_semaphore(true);
    let device = instance.create_device(
        physical,
        &vk::DeviceCreateInfo::builder()
            .queue_create_infos(&queue_info)
            .push_next(&mut enabled_timeline),
        None,
    )?;
    let queue = device.get_device_queue(queue_family, 0);
    let descriptor_binding = [vk::DescriptorSetLayoutBinding::builder()
        .binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .build()];
    let descriptor_layout = device.create_descriptor_set_layout(
        &vk::DescriptorSetLayoutCreateInfo::builder().bindings(&descriptor_binding),
        None,
    )?;
    let set_layouts = [descriptor_layout];
    let pipeline_layout = device.create_pipeline_layout(
        &vk::PipelineLayoutCreateInfo::builder().set_layouts(&set_layouts),
        None,
    )?;
    let zero_input = vec![0u8; batch_bytes];
    let buffers = (0..ring_depth)
        .map(|_| create_buffer(&instance, &device, physical, &zero_input))
        .collect::<Vec<_>>();
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(ring_depth_u32)
        .build()];
    let descriptor_pool = device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(ring_depth_u32)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_sets = device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&vec![descriptor_layout; ring_depth]),
    )?;
    let buffer_infos = buffers
        .iter()
        .map(|buffer| {
            vk::DescriptorBufferInfo::builder()
                .buffer(buffer.buffer)
                .offset(0)
                .range(buffer.size)
                .build()
        })
        .collect::<Vec<_>>();
    let writes = descriptor_sets
        .iter()
        .zip(buffer_infos.iter())
        .map(|(descriptor_set, buffer_info)| {
            vk::WriteDescriptorSet::builder()
                .dst_set(*descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(std::slice::from_ref(buffer_info))
                .build()
        })
        .collect::<Vec<_>>();
    device.update_descriptor_sets(&writes, &[]);

    let shader_bytes = std::fs::read(shader_path)?;
    let code = ash::util::read_spv(&mut Cursor::new(shader_bytes))?;
    let module = device.create_shader_module(
        &vk::ShaderModuleCreateInfo::builder().code(&code),
        None,
    )?;
    let name = CString::new("main")?;
    let stage = vk::PipelineShaderStageCreateInfo::builder()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&name);
    let pipeline = device
        .create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::builder()
                .stage(stage.build())
                .layout(pipeline_layout)
                .build()],
            None,
        )
        .map_err(|(_, error)| error)?[0];
    device.destroy_shader_module(module, None);

    let command_pool = device.create_command_pool(
        &vk::CommandPoolCreateInfo::builder()
            .queue_family_index(queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
        None,
    )?;
    let commands = device.allocate_command_buffers(
        &vk::CommandBufferAllocateInfo::builder()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(ring_depth_u32),
    )?;
    let query_pools = (0..ring_depth)
        .map(|_| {
            device
                .create_query_pool(
                    &vk::QueryPoolCreateInfo::builder()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(2),
                    None,
                )
                .map_err(|error| -> Box<dyn std::error::Error> { Box::new(error) })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut slots = Vec::with_capacity(ring_depth);
    for ((buffer, descriptor_set), (command, query_pool)) in buffers
        .into_iter()
        .zip(descriptor_sets)
        .zip(commands.into_iter().zip(query_pools))
    {
        device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::builder())?;
        device.cmd_reset_query_pool(command, query_pool, 0, 2);
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            query_pool,
            0,
        );
        device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, pipeline);
        device.cmd_bind_descriptor_sets(
            command,
            vk::PipelineBindPoint::COMPUTE,
            pipeline_layout,
            0,
            &[descriptor_set],
            &[],
        );
        device.cmd_dispatch(command, dispatch_groups, 1, 1);
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            query_pool,
            1,
        );
        device.end_command_buffer(command)?;
        slots.push(AsyncRingSlot {
            buffer,
            descriptor_set,
            command,
            query_pool,
            active: None,
            ownership: SlotOwnershipTracker::new(),
        });
    }

    let mut semaphore_type_info = vk::SemaphoreTypeCreateInfo::builder()
        .semaphore_type(vk::SemaphoreType::TIMELINE)
        .initial_value(0)
        .build();
    let timeline = device.create_semaphore(
        &vk::SemaphoreCreateInfo::builder().push_next(&mut semaphore_type_info),
        None,
    )?;
    let (sender, receiver) = sync_channel::<PreparedAsyncBatch>(ring_depth.saturating_mul(2).max(1));
    let producer = thread::spawn(move || {
        for job_index in 0..total_batches {
            let prepare_start = Instant::now();
            let mut records = Vec::with_capacity(records_per_batch);
            for index in 0..records_per_batch {
                let source = &producer_base.records
                    [(job_index * records_per_batch + index) % producer_base.records.len()];
                records.push(Record {
                    material: source.material.clone(),
                    plain: source.plain.clone(),
                    cipher: source.cipher.clone(),
                });
            }
            let input = packed_input(
                &Group {
                    unit_bytes,
                    records,
                },
                direction,
            );
            sender
                .send(PreparedAsyncBatch {
                    job_index,
                    input,
                    prepare_ns: prepare_start.elapsed().as_nanos(),
                })
                .map_err(|_| "async producer consumer disconnected")?;
        }
        Ok::<(), &'static str>(())
    });
    let run_start = Instant::now();
    let properties = instance.get_physical_device_properties(physical);
    let timestamp_period = properties.limits.timestamp_period as f64;
    let mut first_submit_ns = None;
    let mut last_submit_ns = 0u128;
    let mut last_gpu_complete_ns = 0u128;
    let mut producer_prepare_ns = 0u128;
    let mut producer_wait_ns = 0u128;
    let mut input_write_ns = 0u128;
    let mut queue_submit_ns = 0u128;
    let mut retire_wait_ns = 0u128;
    let mut readback_ns = 0u128;
    let mut gpu_compute_ns = 0u128;
    let mut overlap_readback_events = 0usize;
    let mut completed_outputs = Vec::with_capacity(total_batches);
    let submission_width = (ring_depth / 2).max(1);
    let mut pending_submissions = Vec::<(usize, usize)>::with_capacity(submission_width);
    let mut timeline_value = 0u64;

    let mut submit_while_readback_events = 0usize;
    let mut readback_in_progress_max = 0usize;
    let mut total_slot_transitions = 0usize;
    let decoupled = std::env::var_os("COSM_ORDER046_DECOUPLED").is_some();
    if decoupled {
        // Explicit ownership state machine per slot:
        // Free -> HostWrite (submitter writes input)
        // HostWrite -> SubmittedGpu (submitter calls vkQueueSubmit; sole VkQueue owner)
        // SubmittedGpu -> ConsumerRead (consumer completed vkWaitSemaphores + timestamps)
        // ConsumerRead -> Free (consumer finished read_buffer; safe to recycle)
        let (free_tx, free_rx) = std::sync::mpsc::channel::<usize>();
        let (inflight_tx, inflight_rx) = std::sync::mpsc::channel::<(usize, u64, usize)>();
        for i in 0..ring_depth {
            free_tx.send(i)?;
        }
        let inflight_reads = AtomicUsize::new(0);
        let active_gpu_slots = AtomicUsize::new(0);
        let max_inflight_reads = AtomicUsize::new(0);
        let overlap_counter = AtomicUsize::new(0);
        let submit_overlap_counter = AtomicUsize::new(0);
        let (c_gpu_ns, c_wait_ns, c_readback_ns, c_last_complete, c_outputs) =
            std::thread::scope(|s| -> Result<_, String> {
                let device_ref = &device;
                let slots_ref = &slots;
                let run_start_ref = &run_start;
                let free_tx_c = free_tx.clone();
                let inflight_reads_ref = &inflight_reads;
                let active_gpu_slots_ref = &active_gpu_slots;
                let max_inflight_reads_ref = &max_inflight_reads;
                let consumer = s.spawn(move || -> Result<_, String> {
                    let mut g_ns = 0u128;
                    let mut w_ns = 0u128;
                    let mut r_ns = 0u128;
                    let mut l_comp = 0u128;
                    let mut outs = Vec::with_capacity(total_batches);
                    while let Ok((slot_index, val, job_index)) = inflight_rx.recv() {
                        let slot = &slots_ref[slot_index];
                        // Wait for GPU timeline completion and read query timestamps BEFORE
                        // transitioning ownership to ConsumerRead for host buffer mapping.
                        let semaphores = [timeline];
                        let values = [val];
                        let wait_info = vk::SemaphoreWaitInfo::builder()
                            .semaphores(&semaphores)
                            .values(&values);
                        let wait_start = Instant::now();
                        device_ref
                            .wait_semaphores(&wait_info, u64::MAX)
                            .map_err(|e| e.to_string())?;
                        w_ns += wait_start.elapsed().as_nanos();
                        let completion_ns = run_start_ref.elapsed().as_nanos();

                        let mut timestamps = [0u64; 2];
                        device_ref
                            .get_query_pool_results(
                                slot.query_pool,
                                0,
                                2,
                                &mut timestamps,
                                vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
                            )
                            .map_err(|e| e.to_string())?;
                        let gpu_ns = ((timestamps[1].wrapping_sub(timestamps[0]) as f64)
                            * timestamp_period)
                            .round() as u128;

                        slot.ownership
                            .transition(SlotOwnership::SubmittedGpu, SlotOwnership::ConsumerRead)?;
                        let current_reads =
                            inflight_reads_ref.fetch_add(1, Ordering::AcqRel) + 1;
                        max_inflight_reads_ref.fetch_max(current_reads, Ordering::Relaxed);
                        let readback_start = Instant::now();
                        let output = read_buffer(device_ref, &slot.buffer);
                        r_ns += readback_start.elapsed().as_nanos();
                        inflight_reads_ref.fetch_sub(1, Ordering::AcqRel);
                        active_gpu_slots_ref.fetch_sub(1, Ordering::AcqRel);

                        slot.ownership
                            .transition(SlotOwnership::ConsumerRead, SlotOwnership::Free)?;
                        g_ns += gpu_ns;
                        l_comp = l_comp.max(completion_ns);
                        free_tx_c.send(slot_index).map_err(|e| e.to_string())?;
                        outs.push((job_index, output));
                    }
                    Ok((g_ns, w_ns, r_ns, l_comp, outs))
                });
                drop(free_tx);
                for job_index in 0..total_batches {
                    let receive_start = Instant::now();
                    let prepared = receiver
                        .recv()
                        .map_err(|_| "async producer disconnected before all batches".to_string())?;
                    producer_wait_ns += receive_start.elapsed().as_nanos();
                    if prepared.job_index != job_index {
                        return Err(format!(
                            "producer order mismatch: expected={job_index} actual={}",
                            prepared.job_index
                        ));
                    }
                    producer_prepare_ns += prepared.prepare_ns;
                    let slot_index = free_rx.recv().map_err(|e| e.to_string())?;
                    let slot = &slots[slot_index];
                    slot.ownership
                        .transition(SlotOwnership::Free, SlotOwnership::HostWrite)?;

                    let input_write_start = Instant::now();
                    write_buffer(&device, &slot.buffer, &prepared.input);
                    input_write_ns += input_write_start.elapsed().as_nanos();

                    let active_now = active_gpu_slots.load(Ordering::Acquire);
                    let reads_now = inflight_reads.load(Ordering::Acquire);
                    if active_now > 0 || reads_now > 0 {
                        overlap_counter.fetch_add(1, Ordering::Relaxed);
                    }
                    if reads_now > 0 {
                        submit_overlap_counter.fetch_add(1, Ordering::Relaxed);
                    }

                    let next_timeline_value = timeline_value
                        .checked_add(1)
                        .ok_or_else(|| "timeline semaphore value overflow".to_string())?;
                    let signal_values = [next_timeline_value];
                    let signal_semaphores = [timeline];
                    let command_buffers = [slot.command];
                    let mut timeline_submit = vk::TimelineSemaphoreSubmitInfo::builder()
                        .signal_semaphore_values(&signal_values)
                        .build();
                    let submit = vk::SubmitInfo::builder()
                        .command_buffers(&command_buffers)
                        .signal_semaphores(&signal_semaphores)
                        .push_next(&mut timeline_submit)
                        .build();
                    slot.ownership
                        .transition(SlotOwnership::HostWrite, SlotOwnership::SubmittedGpu)?;
                    active_gpu_slots.fetch_add(1, Ordering::AcqRel);
                    let submit_before_ns = run_start.elapsed().as_nanos();
                    let submit_start = Instant::now();
                    let submit_res = device.queue_submit(queue, &[submit], vk::Fence::null());
                    let submit_done_ns = run_start.elapsed().as_nanos();
                    queue_submit_ns += submit_start.elapsed().as_nanos();
                    if let Err(err) = submit_res {
                        // Roll back accounting on submit failure and let consumer drain safely.
                        active_gpu_slots.fetch_sub(1, Ordering::AcqRel);
                        let _ = slot
                            .ownership
                            .transition(SlotOwnership::SubmittedGpu, SlotOwnership::ConsumerRead)
                            .and_then(|_| {
                                slot.ownership
                                    .transition(SlotOwnership::ConsumerRead, SlotOwnership::Free)
                            });
                        return Err(err.to_string());
                    }
                    timeline_value = next_timeline_value;
                    first_submit_ns.get_or_insert(submit_before_ns);
                    last_submit_ns = submit_done_ns;
                    inflight_tx
                        .send((slot_index, timeline_value, job_index))
                        .map_err(|e| e.to_string())?;
                }
                drop(inflight_tx);
                consumer
                    .join()
                    .map_err(|_| "consumer panicked".to_string())?
            })?;
        let producer_result = producer.join().map_err(|_| "async producer panicked")?;
        if let Err(message) = producer_result {
            return Err(message.into());
        }
        gpu_compute_ns = c_gpu_ns;
        retire_wait_ns = c_wait_ns;
        readback_ns = c_readback_ns;
        last_gpu_complete_ns = c_last_complete;
        completed_outputs = c_outputs;
        overlap_readback_events = overlap_counter.load(Ordering::Acquire);
        submit_while_readback_events = submit_overlap_counter.load(Ordering::Acquire);
        readback_in_progress_max = max_inflight_reads.load(Ordering::Acquire);
        total_slot_transitions = slots.iter().map(|s| s.ownership.transition_count()).sum();
    } else {
    for job_index in 0..total_batches {
        let receive_start = Instant::now();
        let prepared = receiver
            .recv()
            .map_err(|_| "async producer disconnected before all batches")?;
        producer_wait_ns += receive_start.elapsed().as_nanos();
        if prepared.job_index != job_index {
            return Err(format!(
                "producer order mismatch: expected={job_index} actual={}",
                prepared.job_index
            )
            .into());
        }
        producer_prepare_ns += prepared.prepare_ns;
        let slot_index = job_index % ring_depth;
        if let Some((value, old_job_index)) = slots[slot_index].active {
            let active_count = slots.iter().filter(|slot| slot.active.is_some()).count();
            let (gpu_ns, output, wait_ns, slot_readback_ns, completion_ns) =
                retire_timeline_slot(
                    &device,
                    timeline,
                    &slots[slot_index],
                    timestamp_period,
                    value,
                    &run_start,
                )?;
            slots[slot_index].active = None;
            gpu_compute_ns += gpu_ns;
            retire_wait_ns += wait_ns;
            readback_ns += slot_readback_ns;
            last_gpu_complete_ns = last_gpu_complete_ns.max(completion_ns);
            overlap_readback_events += usize::from(active_count > 1);
            completed_outputs.push((old_job_index, output));
        }
        let input_write_start = Instant::now();
        write_buffer(&device, &slots[slot_index].buffer, &prepared.input);
        input_write_ns += input_write_start.elapsed().as_nanos();
        pending_submissions.push((slot_index, job_index));
        if pending_submissions.len() == submission_width || job_index + 1 == total_batches {
            timeline_value += 1;
            let signal_values = [timeline_value];
            let signal_semaphores = [timeline];
            let command_buffers = pending_submissions
                .iter()
                .map(|(pending_slot, _)| slots[*pending_slot].command)
                .collect::<Vec<_>>();
            let mut timeline_submit = vk::TimelineSemaphoreSubmitInfo::builder()
                .signal_semaphore_values(&signal_values)
                .build();
            let submit = vk::SubmitInfo::builder()
                .command_buffers(&command_buffers)
                .signal_semaphores(&signal_semaphores)
                .push_next(&mut timeline_submit)
                .build();
            let submit_before_ns = run_start.elapsed().as_nanos();
            let submit_start = Instant::now();
            device.queue_submit(queue, std::slice::from_ref(&submit), vk::Fence::null())?;
            queue_submit_ns += submit_start.elapsed().as_nanos();
            let submit_after_ns = run_start.elapsed().as_nanos();
            first_submit_ns.get_or_insert(submit_before_ns);
            last_submit_ns = submit_after_ns;
            for (pending_slot, pending_job) in pending_submissions.drain(..) {
                slots[pending_slot].active = Some((timeline_value, pending_job));
            }
        }
    }
    let producer_result = producer.join().map_err(|_| "async producer panicked")?;
    if let Err(message) = producer_result {
        return Err(message.into());
    }

    for slot_index in 0..ring_depth {
        if let Some((value, old_job_index)) = slots[slot_index].active {
            let active_count = slots.iter().filter(|slot| slot.active.is_some()).count();
            let (gpu_ns, output, wait_ns, slot_readback_ns, completion_ns) =
                retire_timeline_slot(
                    &device,
                    timeline,
                    &slots[slot_index],
                    timestamp_period,
                    value,
                    &run_start,
                )?;
            slots[slot_index].active = None;
            gpu_compute_ns += gpu_ns;
            retire_wait_ns += wait_ns;
            readback_ns += slot_readback_ns;
            last_gpu_complete_ns = last_gpu_complete_ns.max(completion_ns);
            overlap_readback_events += usize::from(active_count > 1);
            completed_outputs.push((old_job_index, output));
        }
    }
    }
    let execution_end_ns = run_start.elapsed().as_nanos();
    let first_submit_ns = first_submit_ns.ok_or("no async submission recorded")?;
    let gpu_pipeline_wall_ns = last_gpu_complete_ns.saturating_sub(first_submit_ns);
    let submit_wall_ns = last_submit_ns.saturating_sub(first_submit_ns);
    let validation_start = Instant::now();
    completed_outputs.sort_by_key(|(job_index, _)| *job_index);
    for (expected_idx, (job_index, _)) in completed_outputs.iter().enumerate() {
        if *job_index != expected_idx {
            return Err(format!(
                "async ring output order mismatch: expected={expected_idx} actual={job_index}"
            )
            .into());
        }
    }
    let available_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let validation_workers = completed_outputs.len().min(available_workers).max(1);
    let validation_result: Result<(), String> = std::thread::scope(|s| {
        let chunk_size = (completed_outputs.len() + validation_workers - 1) / validation_workers;
        let handles = completed_outputs
            .chunks(chunk_size)
            .map(|chunk| {
                let group = &validation_base;
                s.spawn(move || -> Result<(), String> {
                    let stride = material_words(group.unit_bytes) + group.unit_bytes / 4;
                    for (job_index, output) in chunk {
                        for index in 0..records_per_batch {
                            let record = &group.records
                                [(*job_index * records_per_batch + index) % group.records.len()];
                            let payload_offset =
                                (stride * index + 4 + material_words(group.unit_bytes)) * 4;
                            let expected = if direction == 0 {
                                &record.cipher
                            } else {
                                &record.plain
                            };
                            let actual = &output[payload_offset..payload_offset + unit_bytes];
                            if actual != expected {
                                return Err(format!(
                                    "async ring parity mismatch job={job_index} record={index} direction={direction}"
                                ));
                            }
                        }
                    }
                    Ok(())
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            handle.join().map_err(|_| "validation worker panicked".to_string())??;
        }
        Ok(())
    });
    validation_result?;
    let validation_ns = validation_start.elapsed().as_nanos();
    // Residual wall time not covered by GPU compute timestamps (NOT measured hardware GPU idle).
    let pipeline_wall_residual_ns = gpu_pipeline_wall_ns.saturating_sub(gpu_compute_ns);
    if completed_outputs.len() != total_batches {
        return Err(format!(
            "async ring completed output count mismatch: expected={total_batches} actual={}",
            completed_outputs.len()
        )
        .into());
    }
    let payload_bytes = (total_batches * records_per_batch * unit_bytes) as f64;
    let rate = |duration_ns: u128| {
        if duration_ns == 0 {
            0.0
        } else {
            payload_bytes * 1_000_000_000.0 / duration_ns as f64
        }
    };
    let gpu_coverage = if gpu_pipeline_wall_ns == 0 {
        0.0
    } else {
        100.0 * gpu_compute_ns as f64 / gpu_pipeline_wall_ns as f64
    };
    let timeline_value = device.get_semaphore_counter_value(timeline)?;
    println!(
        "ORDER038_ASYNC_RING,unit_bytes={unit_bytes},records_per_batch={records_per_batch},total_batches={total_batches},ring_depth={ring_depth},submission_width={submission_width},dispatch_groups={dispatch_groups},direction={},resident_bytes={resident_bytes},timeline_final_value={timeline_value},gpu_compute_sum_ns={gpu_compute_ns},gpu_pipeline_wall_ns={gpu_pipeline_wall_ns},submit_wall_ns={submit_wall_ns},end_to_end_ns={execution_end_ns},producer_prepare_ns={producer_prepare_ns},producer_wait_ns={producer_wait_ns},input_write_ns={input_write_ns},queue_submit_ns={queue_submit_ns},retire_wait_ns={retire_wait_ns},readback_ns={readback_ns},validation_ns={validation_ns},overlap_readback_events={overlap_readback_events},gpu_timestamp_coverage_percent={gpu_coverage:.3},gpu_compute_throughput_bytes_s={:.3},sustained_compute_throughput_bytes_s={:.3},end_to_end_throughput_bytes_s={:.3},host_input_bytes={},intermediate_device_copy_bytes=0,parity=EXACT",
        if direction == 0 { "ENCRYPT" } else { "DECRYPT" },
        rate(gpu_compute_ns),
        rate(gpu_pipeline_wall_ns),
        rate(execution_end_ns),
        batch_bytes * total_batches,
    );
    println!(
        "ORDER046_METRICS,mode={},unit_bytes={unit_bytes},groups={dispatch_groups},direction={},ring_depth={ring_depth},total_processed_bytes={},pipeline_wall_residual_ns={pipeline_wall_residual_ns},submit_while_readback_events={submit_while_readback_events},readback_in_progress_max={readback_in_progress_max},slot_ownership_transitions={total_slot_transitions},validation_workers={validation_workers},order_verified=true,parity=EXACT",
        if decoupled { "DECOUPLED_RING" } else { "SYNC_RING" },
        if direction == 0 { "ENCRYPT" } else { "DECRYPT" },
        total_batches * records_per_batch * unit_bytes,
    );

    device.device_wait_idle()?;
    let command_handles = slots.iter().map(|slot| slot.command).collect::<Vec<_>>();
    device.free_command_buffers(command_pool, &command_handles);
    for slot in slots {
        device.destroy_query_pool(slot.query_pool, None);
        slot.buffer.destroy(&device);
    }
    device.destroy_semaphore(timeline, None);
    device.destroy_command_pool(command_pool, None);
    device.destroy_pipeline(pipeline, None);
    device.destroy_descriptor_pool(descriptor_pool, None);
    device.destroy_pipeline_layout(pipeline_layout, None);
    device.destroy_descriptor_set_layout(descriptor_layout, None);
    device.destroy_device(None);
    instance.destroy_instance(None);
    Ok(())
}

/// Run the same genuine-CSE ring with separate host-visible staging buffers and
/// a device-local compute buffer per slot.  The command buffer owns the full
/// H2D -> compute -> D2H sequence, so the host never maps active compute
/// memory and no intermediate result is copied through the host.
#[allow(dead_code)]
pub unsafe fn run_staged_async_ring(
    fixture_path: &Path,
    shader_path: &Path,
    unit_bytes: usize,
    records_per_batch: usize,
    total_batches: usize,
    ring_depth: usize,
    dispatch_groups: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    if records_per_batch == 0 || total_batches == 0 || ring_depth == 0 || dispatch_groups == 0 {
        return Err("staged async ring dimensions must be non-zero".into());
    }
    if usize::try_from(dispatch_groups).unwrap_or(usize::MAX) > records_per_batch {
        return Err("dispatch groups exceed records per batch".into());
    }
    let producer_base = parse_fixture(fixture_path, unit_bytes)
        .into_iter()
        .find(|group| group.records.len() == 512)
        .ok_or("missing 512-record genuine fixture")?;
    let validation_base = producer_base.clone();
    let row_bytes = material_words(unit_bytes)
        .checked_mul(4)
        .and_then(|bytes| bytes.checked_add(unit_bytes))
        .ok_or("batch row size overflow")?;
    let batch_bytes = 16usize
        .checked_add(
            records_per_batch
                .checked_mul(row_bytes)
                .ok_or("staged batch size overflow")?,
        )
        .ok_or("staged batch size overflow")?;
    const RESIDENT_CAPACITY: usize = 256 * 1024 * 1024;
    let resident_bytes = batch_bytes
        .checked_mul(ring_depth)
        .ok_or("staged resident size overflow")?;
    if resident_bytes > RESIDENT_CAPACITY {
        return Err(format!(
            "staged ring exceeds validated 256 MiB contract: unit={unit_bytes} ring={ring_depth} bytes={resident_bytes}"
        )
        .into());
    }
    let direction = std::env::var("COSM_ORDER039_DIRECTION")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    if direction > 1 {
        return Err("direction must be 0 or 1".into());
    }
    let ring_depth_u32 = u32::try_from(ring_depth).map_err(|_| "ring depth exceeds u32")?;

    let entry = Entry::load()?;
    let app_name = CString::new("cosm-order039")?;
    let engine_name = CString::new("cosm-gpgpu")?;
    let app = vk::ApplicationInfo::builder()
        .application_name(&app_name)
        .engine_name(&engine_name)
        .api_version(vk::API_VERSION_1_2);
    let instance = entry.create_instance(
        &vk::InstanceCreateInfo::builder().application_info(&app),
        None,
    )?;
    let queue_family_override = std::env::var("COSM_ORDER039_QUEUE_FAMILY")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let (physical, queue_family, dedicated_transfer_available) = instance
        .enumerate_physical_devices()?
        .into_iter()
        .find_map(|device| {
            let queue_properties = instance.get_physical_device_queue_family_properties(device);
            let dedicated_transfer_available = queue_properties.iter().any(|properties| {
                properties.queue_flags.contains(vk::QueueFlags::TRANSFER)
                    && !properties
                        .queue_flags
                        .intersects(vk::QueueFlags::COMPUTE | vk::QueueFlags::GRAPHICS)
            });
            let queue_family = queue_properties
                .iter()
                .enumerate()
                .filter(|(_, properties)| {
                    properties
                        .queue_flags
                        .contains(vk::QueueFlags::COMPUTE | vk::QueueFlags::TRANSFER)
                })
                .filter(|(index, _)| {
                    queue_family_override
                        .map(|wanted| *index as u32 == wanted)
                        .unwrap_or(true)
                })
                .min_by_key(|(_, properties)| {
                    usize::from(properties.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                })
                .map(|(index, _)| index as u32);
            queue_family.map(|index| (device, index, dedicated_transfer_available))
        })
        .ok_or("no compute+transfer Vulkan queue")?;
    let mut supported_timeline = vk::PhysicalDeviceTimelineSemaphoreFeatures::default();
    let mut supported_features = vk::PhysicalDeviceFeatures2::default();
    supported_features.p_next = &mut supported_timeline
        as *mut vk::PhysicalDeviceTimelineSemaphoreFeatures
        as *mut std::ffi::c_void;
    instance.get_physical_device_features2(physical, &mut supported_features);
    if supported_timeline.timeline_semaphore != vk::TRUE {
        return Err("timeline semaphore feature unavailable".into());
    }
    let queue_info = [vk::DeviceQueueCreateInfo::builder()
        .queue_family_index(queue_family)
        .queue_priorities(&[1.0])
        .build()];
    let mut enabled_timeline =
        vk::PhysicalDeviceTimelineSemaphoreFeatures::builder().timeline_semaphore(true);
    let device = instance.create_device(
        physical,
        &vk::DeviceCreateInfo::builder()
            .queue_create_infos(&queue_info)
            .push_next(&mut enabled_timeline),
        None,
    )?;
    let queue = device.get_device_queue(queue_family, 0);
    let descriptor_binding = [vk::DescriptorSetLayoutBinding::builder()
        .binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .build()];
    let descriptor_layout = device.create_descriptor_set_layout(
        &vk::DescriptorSetLayoutCreateInfo::builder().bindings(&descriptor_binding),
        None,
    )?;
    let set_layouts = [descriptor_layout];
    let pipeline_layout = device.create_pipeline_layout(
        &vk::PipelineLayoutCreateInfo::builder().set_layouts(&set_layouts),
        None,
    )?;
    let shader_bytes = std::fs::read(shader_path)?;
    let code = ash::util::read_spv(&mut Cursor::new(shader_bytes))?;
    let module =
        device.create_shader_module(&vk::ShaderModuleCreateInfo::builder().code(&code), None)?;
    let name = CString::new("main")?;
    let stage = vk::PipelineShaderStageCreateInfo::builder()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&name);
    let pipeline = device
        .create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::builder()
                .stage(stage.build())
                .layout(pipeline_layout)
                .build()],
            None,
        )
        .map_err(|(_, error)| error)?[0];
    device.destroy_shader_module(module, None);

    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(ring_depth_u32)
        .build()];
    let descriptor_pool = device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(ring_depth_u32)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_sets = device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&vec![descriptor_layout; ring_depth]),
    )?;
    let command_pool = device.create_command_pool(
        &vk::CommandPoolCreateInfo::builder()
            .queue_family_index(queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
        None,
    )?;
    let commands = device.allocate_command_buffers(
        &vk::CommandBufferAllocateInfo::builder()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(ring_depth_u32),
    )?;
    let query_pools = (0..ring_depth)
        .map(|_| {
            device
                .create_query_pool(
                    &vk::QueryPoolCreateInfo::builder()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(6),
                    None,
                )
                .map_err(|error| -> Box<dyn std::error::Error> { Box::new(error) })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut slots = Vec::with_capacity(ring_depth);
    for ((descriptor_set, command), query_pool) in descriptor_sets
        .into_iter()
        .zip(commands.into_iter())
        .zip(query_pools)
    {
        let compute_buffer =
            create_device_local_buffer(&instance, &device, physical, batch_bytes as vk::DeviceSize);
        let input_staging = create_persistent_host_buffer(
            &instance,
            &device,
            physical,
            batch_bytes as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_SRC,
        );
        let output_staging = create_persistent_host_buffer(
            &instance,
            &device,
            physical,
            batch_bytes as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_DST,
        );
        let descriptor_info = [vk::DescriptorBufferInfo::builder()
            .buffer(compute_buffer.buffer)
            .offset(0)
            .range(compute_buffer.size)
            .build()];
        let writes = [vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&descriptor_info)
            .build()];
        device.update_descriptor_sets(&writes, &[]);

        device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::builder())?;
        device.cmd_reset_query_pool(command, query_pool, 0, 6);
        let host_to_transfer = vk::BufferMemoryBarrier::builder()
            .src_access_mask(vk::AccessFlags::HOST_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(input_staging.buffer.buffer)
            .offset(0)
            .size(input_staging.buffer.size)
            .build();
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::HOST,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[host_to_transfer],
            &[],
        );
        device.cmd_write_timestamp(command, vk::PipelineStageFlags::TRANSFER, query_pool, 0);
        let h2d_region = vk::BufferCopy::builder().size(batch_bytes as u64).build();
        device.cmd_copy_buffer(
            command,
            input_staging.buffer.buffer,
            compute_buffer.buffer,
            &[h2d_region],
        );
        device.cmd_write_timestamp(command, vk::PipelineStageFlags::TRANSFER, query_pool, 1);
        let transfer_to_compute = vk::BufferMemoryBarrier::builder()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(compute_buffer.buffer)
            .offset(0)
            .size(compute_buffer.size)
            .build();
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::DependencyFlags::empty(),
            &[],
            &[transfer_to_compute],
            &[],
        );
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            query_pool,
            2,
        );
        device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, pipeline);
        device.cmd_bind_descriptor_sets(
            command,
            vk::PipelineBindPoint::COMPUTE,
            pipeline_layout,
            0,
            &[descriptor_set],
            &[],
        );
        device.cmd_dispatch(command, dispatch_groups, 1, 1);
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            query_pool,
            3,
        );
        let compute_to_transfer = vk::BufferMemoryBarrier::builder()
            .src_access_mask(vk::AccessFlags::SHADER_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(compute_buffer.buffer)
            .offset(0)
            .size(compute_buffer.size)
            .build();
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[compute_to_transfer],
            &[],
        );
        device.cmd_write_timestamp(command, vk::PipelineStageFlags::TRANSFER, query_pool, 4);
        let d2h_region = vk::BufferCopy::builder().size(batch_bytes as u64).build();
        device.cmd_copy_buffer(
            command,
            compute_buffer.buffer,
            output_staging.buffer.buffer,
            &[d2h_region],
        );
        device.cmd_write_timestamp(command, vk::PipelineStageFlags::TRANSFER, query_pool, 5);
        let transfer_to_host = vk::BufferMemoryBarrier::builder()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::HOST_READ)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(output_staging.buffer.buffer)
            .offset(0)
            .size(output_staging.buffer.size)
            .build();
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::HOST,
            vk::DependencyFlags::empty(),
            &[],
            &[transfer_to_host],
            &[],
        );
        device.end_command_buffer(command)?;
        slots.push(StagedRingSlot {
            compute_buffer,
            input_staging,
            output_staging,
            command,
            query_pool,
            active: None,
        });
    }

    let mut semaphore_type_info = vk::SemaphoreTypeCreateInfo::builder()
        .semaphore_type(vk::SemaphoreType::TIMELINE)
        .initial_value(0)
        .build();
    let timeline = device.create_semaphore(
        &vk::SemaphoreCreateInfo::builder().push_next(&mut semaphore_type_info),
        None,
    )?;
    let (sender, receiver) =
        sync_channel::<PreparedAsyncBatch>(ring_depth.saturating_mul(2).max(1));
    let producer = thread::spawn(move || {
        for job_index in 0..total_batches {
            let prepare_start = Instant::now();
            let mut records = Vec::with_capacity(records_per_batch);
            for index in 0..records_per_batch {
                let source = &producer_base.records
                    [(job_index * records_per_batch + index) % producer_base.records.len()];
                records.push(Record {
                    material: source.material.clone(),
                    plain: source.plain.clone(),
                    cipher: source.cipher.clone(),
                });
            }
            let input = packed_input(
                &Group {
                    unit_bytes,
                    records,
                },
                direction,
            );
            sender
                .send(PreparedAsyncBatch {
                    job_index,
                    input,
                    prepare_ns: prepare_start.elapsed().as_nanos(),
                })
                .map_err(|_| "staged producer consumer disconnected")?;
        }
        Ok::<(), &'static str>(())
    });
    let run_start = Instant::now();
    let properties = instance.get_physical_device_properties(physical);
    let timestamp_period = properties.limits.timestamp_period as f64;
    let mut first_submit_ns = None;
    let mut last_submit_ns = 0u128;
    let mut last_gpu_complete_ns = 0u128;
    let mut producer_prepare_ns = 0u128;
    let mut producer_wait_ns = 0u128;
    let mut input_write_ns = 0u128;
    let mut queue_submit_ns = 0u128;
    let mut retire_wait_ns = 0u128;
    let mut readback_ns = 0u128;
    let mut gpu_h2d_ns = 0u128;
    let mut gpu_compute_ns = 0u128;
    let mut gpu_d2h_ns = 0u128;
    let mut overlap_readback_events = 0usize;
    let mut completed_outputs = Vec::with_capacity(total_batches);
    let submission_width = (ring_depth / 2).max(1);
    let mut pending_submissions = Vec::<(usize, usize)>::with_capacity(submission_width);
    let mut timeline_value = 0u64;

    for job_index in 0..total_batches {
        let receive_start = Instant::now();
        let prepared = receiver
            .recv()
            .map_err(|_| "staged producer disconnected before all batches")?;
        producer_wait_ns += receive_start.elapsed().as_nanos();
        if prepared.job_index != job_index {
            return Err(format!(
                "staged producer order mismatch: expected={job_index} actual={}",
                prepared.job_index
            )
            .into());
        }
        producer_prepare_ns += prepared.prepare_ns;
        let slot_index = job_index % ring_depth;
        if let Some((value, old_job_index)) = slots[slot_index].active {
            let active_count = slots.iter().filter(|slot| slot.active.is_some()).count();
            let (h2d_ns, compute_ns, d2h_ns, output, wait_ns, slot_readback_ns, completion_ns) =
                retire_staged_timeline_slot(
                    &device,
                    timeline,
                    &slots[slot_index],
                    timestamp_period,
                    value,
                    &run_start,
                )?;
            slots[slot_index].active = None;
            gpu_h2d_ns += h2d_ns;
            gpu_compute_ns += compute_ns;
            gpu_d2h_ns += d2h_ns;
            retire_wait_ns += wait_ns;
            readback_ns += slot_readback_ns;
            last_gpu_complete_ns = last_gpu_complete_ns.max(completion_ns);
            overlap_readback_events += usize::from(active_count > 1);
            completed_outputs.push((old_job_index, output));
        }
        let input_write_start = Instant::now();
        write_persistent_buffer(&slots[slot_index].input_staging, &prepared.input);
        input_write_ns += input_write_start.elapsed().as_nanos();
        pending_submissions.push((slot_index, job_index));
        if pending_submissions.len() == submission_width || job_index + 1 == total_batches {
            timeline_value += 1;
            let signal_values = [timeline_value];
            let signal_semaphores = [timeline];
            let command_buffers = pending_submissions
                .iter()
                .map(|(pending_slot, _)| slots[*pending_slot].command)
                .collect::<Vec<_>>();
            let mut timeline_submit = vk::TimelineSemaphoreSubmitInfo::builder()
                .signal_semaphore_values(&signal_values)
                .build();
            let submit = vk::SubmitInfo::builder()
                .command_buffers(&command_buffers)
                .signal_semaphores(&signal_semaphores)
                .push_next(&mut timeline_submit)
                .build();
            let submit_before_ns = run_start.elapsed().as_nanos();
            let submit_start = Instant::now();
            device.queue_submit(queue, std::slice::from_ref(&submit), vk::Fence::null())?;
            queue_submit_ns += submit_start.elapsed().as_nanos();
            let submit_after_ns = run_start.elapsed().as_nanos();
            first_submit_ns.get_or_insert(submit_before_ns);
            last_submit_ns = submit_after_ns;
            for (pending_slot, pending_job) in pending_submissions.drain(..) {
                slots[pending_slot].active = Some((timeline_value, pending_job));
            }
        }
    }
    let producer_result = producer.join().map_err(|_| "staged producer panicked")?;
    if let Err(message) = producer_result {
        return Err(message.into());
    }
    for slot_index in 0..ring_depth {
        if let Some((value, old_job_index)) = slots[slot_index].active {
            let active_count = slots.iter().filter(|slot| slot.active.is_some()).count();
            let (h2d_ns, compute_ns, d2h_ns, output, wait_ns, slot_readback_ns, completion_ns) =
                retire_staged_timeline_slot(
                    &device,
                    timeline,
                    &slots[slot_index],
                    timestamp_period,
                    value,
                    &run_start,
                )?;
            slots[slot_index].active = None;
            gpu_h2d_ns += h2d_ns;
            gpu_compute_ns += compute_ns;
            gpu_d2h_ns += d2h_ns;
            retire_wait_ns += wait_ns;
            readback_ns += slot_readback_ns;
            last_gpu_complete_ns = last_gpu_complete_ns.max(completion_ns);
            overlap_readback_events += usize::from(active_count > 1);
            completed_outputs.push((old_job_index, output));
        }
    }
    let execution_end_ns = run_start.elapsed().as_nanos();
    let first_submit_ns = first_submit_ns.ok_or("no staged submission recorded")?;
    let gpu_pipeline_wall_ns = last_gpu_complete_ns.saturating_sub(first_submit_ns);
    let submit_wall_ns = last_submit_ns.saturating_sub(first_submit_ns);
    let validation_start = Instant::now();
    for (job_index, output) in &completed_outputs {
        let stride = material_words(validation_base.unit_bytes) + validation_base.unit_bytes / 4;
        for index in 0..records_per_batch {
            let record = &validation_base.records
                [(*job_index * records_per_batch + index) % validation_base.records.len()];
            let payload_offset = (stride * index + 4 + material_words(unit_bytes)) * 4;
            let expected = if direction == 0 {
                &record.cipher
            } else {
                &record.plain
            };
            let actual = &output[payload_offset..payload_offset + unit_bytes];
            if actual != expected {
                return Err(format!(
                    "staged ring parity mismatch job={job_index} record={index} direction={direction}"
                )
                .into());
            }
        }
    }
    let validation_ns = validation_start.elapsed().as_nanos();
    if completed_outputs.len() != total_batches {
        return Err(format!(
            "staged ring completed output count mismatch: expected={total_batches} actual={}",
            completed_outputs.len()
        )
        .into());
    }
    let payload_bytes = (total_batches * records_per_batch * unit_bytes) as f64;
    let rate = |duration_ns: u128| {
        if duration_ns == 0 {
            0.0
        } else {
            payload_bytes * 1_000_000_000.0 / duration_ns as f64
        }
    };
    let gpu_coverage = if gpu_pipeline_wall_ns == 0 {
        0.0
    } else {
        100.0 * gpu_compute_ns as f64 / gpu_pipeline_wall_ns as f64
    };
    let timeline_value = device.get_semaphore_counter_value(timeline)?;
    println!(
        "ORDER039_STAGED_ASYNC_RING,unit_bytes={unit_bytes},records_per_batch={records_per_batch},total_batches={total_batches},ring_depth={ring_depth},submission_width={submission_width},dispatch_groups={dispatch_groups},direction={},resident_bytes={resident_bytes},device_local_compute_bytes={},staging_input_bytes={},staging_output_bytes={},timeline_final_value={timeline_value},gpu_h2d_sum_ns={gpu_h2d_ns},gpu_compute_sum_ns={gpu_compute_ns},gpu_d2h_sum_ns={gpu_d2h_ns},gpu_pipeline_wall_ns={gpu_pipeline_wall_ns},submit_wall_ns={submit_wall_ns},end_to_end_ns={execution_end_ns},producer_prepare_ns={producer_prepare_ns},producer_wait_ns={producer_wait_ns},input_write_ns={input_write_ns},queue_submit_ns={queue_submit_ns},retire_wait_ns={retire_wait_ns},readback_ns={readback_ns},validation_ns={validation_ns},overlap_readback_events={overlap_readback_events},gpu_timestamp_coverage_percent={gpu_coverage:.3},gpu_h2d_throughput_bytes_s={:.3},gpu_compute_throughput_bytes_s={:.3},gpu_d2h_throughput_bytes_s={:.3},sustained_compute_throughput_bytes_s={:.3},end_to_end_throughput_bytes_s={:.3},host_input_bytes={},host_output_bytes={},intermediate_device_copy_bytes=0,queue_family_index={queue_family},dedicated_transfer_queue_available={},queue_mode=COMPUTE_TRANSFER_SHARED,parity=EXACT",
        if direction == 0 { "ENCRYPT" } else { "DECRYPT" },
        batch_bytes * ring_depth,
        batch_bytes * ring_depth,
        batch_bytes * ring_depth,
        rate(gpu_h2d_ns),
        rate(gpu_compute_ns),
        rate(gpu_d2h_ns),
        rate(gpu_pipeline_wall_ns),
        rate(execution_end_ns),
        batch_bytes * total_batches,
        batch_bytes * total_batches,
        if dedicated_transfer_available { "true" } else { "false" },
    );

    device.device_wait_idle()?;
    let command_handles = slots.iter().map(|slot| slot.command).collect::<Vec<_>>();
    device.free_command_buffers(command_pool, &command_handles);
    for slot in slots {
        device.destroy_query_pool(slot.query_pool, None);
        destroy_persistent_host_buffer(slot.input_staging, &device);
        destroy_persistent_host_buffer(slot.output_staging, &device);
        slot.compute_buffer.destroy(&device);
    }
    device.destroy_semaphore(timeline, None);
    device.destroy_command_pool(command_pool, None);
    device.destroy_pipeline(pipeline, None);
    device.destroy_descriptor_pool(descriptor_pool, None);
    device.destroy_pipeline_layout(pipeline_layout, None);
    device.destroy_descriptor_set_layout(descriptor_layout, None);
    device.destroy_device(None);
    instance.destroy_instance(None);
    Ok(())
}

#[test]
#[ignore = "requires physical Vulkan device, explicit public fixture, and ORDER032 fused SPIR-V"]
fn order032_genuine_fused_physical() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = std::env::var_os("COSM_ORDER032_FIXTURE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".scratch/ri-023-fixtures/genuine_1280_023.fixture"));
    let shader = std::env::var_os("COSM_ORDER032_SHADER")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".scratch/order032/cse_genuine_chain8_wg32.spv"));
    let unit_bytes = std::env::var("COSM_ORDER032_UNIT_BYTES")
        .ok()
        .map(|value| value.parse().unwrap())
        .unwrap_or(1280);
    assert!(matches!(unit_bytes, 1280 | 4096));
    assert_eq!(IDS, [30, 220, 179, 164, 39, 123, 135, 169]);
    for group in parse_fixture(&fixture, unit_bytes) {
        for direction in [0, 1] {
            unsafe { run_group(&shader, &group, direction).unwrap() };
        }
    }
}
