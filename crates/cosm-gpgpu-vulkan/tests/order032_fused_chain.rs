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
use std::time::Instant;

const IDS: [u8; 8] = [30, 220, 179, 164, 39, 123, 135, 169];

struct Record {
    material: Vec<u8>,
    plain: Vec<u8>,
    cipher: Vec<u8>,
}

struct Group {
    unit_bytes: usize,
    records: Vec<Record>,
}

struct GpuBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: vk::DeviceSize,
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
