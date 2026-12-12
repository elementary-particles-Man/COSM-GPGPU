//! ORDER 024 addendum physical KAT and flat/shared/prefix tuning.
//!
//! This is an ignored public-fixture test. It uses the existing Vulkan device
//! directly for an isolated, exact readback probe; it does not alter the
//! protected runtime or production routing.

use ash::{vk, Device, Entry, Instance};
use cosm_gpgpu_core::prepared_sha256::{
    HmacPrefixDispatch, HmacPrefixMaterial, HmacTail, PackError, PreparedDispatch,
};
use cosm_gpgpu_core::resident_chain::{Direction, ResidentPlan, UnitKind, UnitPlan};
use cosm_gpgpu_core::shared_hmac::{SharedHmacDispatch, SharedHmacSplitDispatch, SharedJob};
use cosm_gpgpu_vulkan::resident_chain::{self, BoundDispatch, ReadyBoundDispatch};
use std::ffi::CString;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Instant;

const COUNTS: [usize; 5] = [1, 16, 64, 256, 512];
const TEMPLATE_COUNTS: [usize; 4] = [1, 2, 4, 8];
const PATCH_FIRST: u32 = 5;
const PATCH_COUNT: u32 = 1;

fn pack<T>(result: Result<T, PackError>) -> Result<T, Box<dyn std::error::Error>> {
    result.map_err(|error| format!("packing error: {error:?}").into())
}

#[derive(Clone)]
struct RawRecord {
    words: [u32; 32],
    expected: [u32; 8],
}

struct Gpu {
    _entry: Entry,
    instance: Instance,
    physical: vk::PhysicalDevice,
    queue_family: u32,
    device: Device,
    queue: vk::Queue,
    queue_alt: Option<vk::Queue>,
    command_pool: vk::CommandPool,
    command: vk::CommandBuffer,
    command_alt: Option<vk::CommandBuffer>,
    timestamp_period: f32,
}

struct Kernel {
    pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
    descriptor_layout: vk::DescriptorSetLayout,
}

struct RunResult {
    output: Vec<u32>,
    gpu_ns: u64,
    submit_wait_ns: u64,
    readback_ns: u64,
}

struct AsyncSplitSubmission {
    payload_buffer: vk::Buffer,
    payload_memory: vk::DeviceMemory,
    output_buffer: vk::Buffer,
    output_memory: vk::DeviceMemory,
    descriptor_pool: vk::DescriptorPool,
    query_pool: vk::QueryPool,
    fence: vk::Fence,
    output_words: usize,
    submitted_at: Instant,
}

struct ResidentBatchSlot {
    payload_buffer: vk::Buffer,
    payload_memory: vk::DeviceMemory,
    output_buffer: vk::Buffer,
    output_memory: vk::DeviceMemory,
    descriptor_pool: vk::DescriptorPool,
    descriptor_set: vk::DescriptorSet,
    query_pool: vk::QueryPool,
    fence: vk::Fence,
    command: vk::CommandBuffer,
    output_words: usize,
}

struct ResidentBatchResult {
    output: Vec<u32>,
    gpu_ns: u64,
}

struct ResidentChainSlot {
    state_a_buffer: vk::Buffer,
    state_a_memory: vk::DeviceMemory,
    state_b_buffer: vk::Buffer,
    state_b_memory: vk::DeviceMemory,
    descriptor_pool: vk::DescriptorPool,
    descriptor_sets: Vec<vk::DescriptorSet>,
    query_pool: vk::QueryPool,
    fence: vk::Fence,
    command: vk::CommandBuffer,
    state_words: usize,
}

struct ResidentChainResult {
    output: Vec<u32>,
    gpu_ns: u64,
}

enum AdapterJob<'a> {
    Shared(&'a SharedHmacDispatch),
    Prefix(&'a HmacPrefixDispatch),
}

fn words_to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

fn parse_fixture(root: &Path) -> Result<Vec<RawRecord>, Box<dyn std::error::Error>> {
    let path = root.join(".scratch/ri-021/storage4096_hmac.fixture");
    let lines = std::fs::read_to_string(&path)
        .map_err(|error| format!("fixture {}: {error}", path.display()))?;
    let mut rows = lines.lines();
    assert_eq!(rows.next(), Some("HMAC 8"));
    let mut records = Vec::new();
    for _ in 0..8 {
        let values = rows
            .next()
            .ok_or("missing HMAC record")?
            .split_whitespace()
            .map(|word| u32::from_str_radix(word, 16))
            .collect::<Result<Vec<_>, _>>()?;
        let words: [u32; 32] = values.try_into().map_err(|_| "invalid HMAC record width")?;
        let padded = words_to_bytes(&words[16..]);
        let bit_length = u64::from_be_bytes(padded[56..64].try_into()?);
        let tail_len = usize::try_from(bit_length / 8 - 384)?;
        assert!(tail_len <= 55 && padded[tail_len] == 0x80);
        let expected = [0u32; 8];
        records.push(RawRecord { words, expected });
    }
    let expected_line = rows.next().ok_or("missing expected HMAC line")?;
    let expected_words = expected_line
        .strip_prefix("EXPECTED ")
        .ok_or("invalid expected HMAC line")?
        .split_whitespace()
        .map(|word| u32::from_str_radix(word, 16))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(expected_words.len(), 64);
    for (index, record) in records.iter_mut().enumerate() {
        record
            .expected
            .copy_from_slice(&expected_words[index * 8..index * 8 + 8]);
    }
    Ok(records)
}

fn tail(record: &RawRecord) -> HmacTail {
    let padded = words_to_bytes(&record.words[16..]);
    let bit_length = u64::from_be_bytes(padded[56..64].try_into().unwrap());
    let tail_len = usize::try_from(bit_length / 8 - 384).unwrap();
    HmacTail::new(
        record.words[..8].try_into().unwrap(),
        record.words[8..16].try_into().unwrap(),
        384,
        &padded[..tail_len],
    )
    .unwrap()
}

fn repeated_tails(records: &[RawRecord], count: usize) -> Vec<HmacTail> {
    (0..count)
        .map(|index| tail(&records[index % records.len()]))
        .collect()
}

fn repeated_expected(records: &[RawRecord], count: usize) -> Vec<u32> {
    (0..count)
        .flat_map(|index| records[index % records.len()].expected)
        .collect()
}

fn prefix_material(record_index: usize, record: &RawRecord) -> HmacPrefixMaterial {
    let mut key = [0u8; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = ((record_index * 11 + index * 3 + 1) & 0xff) as u8;
    }
    let mut prefix = [0u8; 320];
    for (index, byte) in prefix.iter_mut().enumerate() {
        *byte = ((record_index * 29 + index * 17 + (index >> 5) * 7) & 0xff) as u8;
    }
    let padded_tail = words_to_bytes(&record.words[16..]);
    HmacPrefixMaterial::new(&key, &prefix, &padded_tail[..40]).unwrap()
}

fn prefix_dispatch(records: &[RawRecord], count: usize) -> HmacPrefixDispatch {
    let materials = (0..count)
        .map(|index| prefix_material(index % records.len(), &records[index % records.len()]))
        .collect::<Vec<_>>();
    HmacPrefixDispatch::build(&materials, count as u32, (count * 104) as u32).unwrap()
}

fn prefix_expected(records: &[RawRecord], count: usize) -> Vec<u32> {
    repeated_expected(records, count)
}

fn shader_path(root: &Path, kind: &str, wg: u32) -> PathBuf {
    let env_name = match kind {
        "flat" => match wg {
            32 => "COSM_HMAC_FLAT_WG32_SPV",
            _ => "COSM_HMAC_FLAT_WG64_SPV",
        },
        "shared" => match wg {
            32 => "COSM_HMAC_SHARED_WG32_SPV",
            _ => "COSM_HMAC_SHARED_WG64_SPV",
        },
        "split" => match wg {
            32 => "COSM_HMAC_SHARED_SPLIT_WG32_SPV",
            _ => "COSM_HMAC_SHARED_SPLIT_WG64_SPV",
        },
        "split_outer" => match wg {
            32 => "COSM_HMAC_SHARED_SPLIT_OUTER_WG32_SPV",
            _ => "COSM_HMAC_SHARED_SPLIT_OUTER_WG64_SPV",
        },
        "resident_stage" => match wg {
            32 => "COSM_RESIDENT_STAGE_WG32_SPV",
            _ => "COSM_RESIDENT_STAGE_WG64_SPV",
        },
        "prefix" => match wg {
            32 => "COSM_HMAC_PREFIX_WG32_SPV",
            _ => "COSM_HMAC_PREFIX_WG64_SPV",
        },
        _ => unreachable!(),
    };
    std::env::var_os(env_name)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let file_kind = match kind {
                "prefix" => "gpu_prefix",
                "split" => "shared_split",
                "split_outer" => "shared_split_outer",
                "resident_stage" => "resident_stage",
                _ => kind,
            };
            let dir = match kind {
                "split" | "split_outer" => ".scratch/ri-027",
                "resident_stage" => ".scratch/ri-030",
                _ => ".scratch/ri-024-addendum",
            };
            root.join(format!("{dir}/hmac_{file_kind}_wg{wg}.spv"))
        })
}

fn memory_type(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    requirements: vk::MemoryRequirements,
) -> Result<u32, Box<dyn std::error::Error>> {
    let properties = unsafe { instance.get_physical_device_memory_properties(physical) };
    let required = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    (0..properties.memory_type_count)
        .find(|index| {
            requirements.memory_type_bits & (1 << index) != 0
                && properties.memory_types[*index as usize]
                    .property_flags
                    .contains(required)
        })
        .ok_or_else(|| "no host-visible coherent memory type".into())
}

unsafe fn create_buffer(
    gpu: &Gpu,
    bytes: &[u8],
) -> Result<(vk::Buffer, vk::DeviceMemory), Box<dyn std::error::Error>> {
    let size = bytes.len().max(4) as u64;
    let buffer = gpu.device.create_buffer(
        &vk::BufferCreateInfo::builder()
            .size(size)
            .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
            .sharing_mode(vk::SharingMode::EXCLUSIVE),
        None,
    )?;
    let requirements = gpu.device.get_buffer_memory_requirements(buffer);
    let memory = gpu.device.allocate_memory(
        &vk::MemoryAllocateInfo::builder()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type(&gpu.instance, gpu.physical, requirements)?),
        None,
    )?;
    gpu.device.bind_buffer_memory(buffer, memory, 0)?;
    let mapped = gpu
        .device
        .map_memory(memory, 0, size, vk::MemoryMapFlags::empty())?;
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast(), bytes.len());
    if size > bytes.len() as u64 {
        std::ptr::write_bytes(
            mapped.cast::<u8>().add(bytes.len()),
            0,
            size as usize - bytes.len(),
        );
    }
    gpu.device.unmap_memory(memory);
    Ok((buffer, memory))
}

unsafe fn create_gpu() -> Result<Gpu, Box<dyn std::error::Error>> {
    create_gpu_with_queue_count(1)
}

unsafe fn create_gpu_with_queue_count(
    min_queue_count: u32,
) -> Result<Gpu, Box<dyn std::error::Error>> {
    if min_queue_count == 0 {
        return Err("queue count must be non-zero".into());
    }
    let entry = Entry::load().map_err(|error| format!("Vulkan loader: {error}"))?;
    let app_name = CString::new("cosm-order024-addendum-hmac")?;
    let engine_name = CString::new("cosm-gpgpu")?;
    let app = vk::ApplicationInfo::builder()
        .application_name(&app_name)
        .engine_name(&engine_name)
        .api_version(vk::API_VERSION_1_0);
    let instance = entry.create_instance(
        &vk::InstanceCreateInfo::builder().application_info(&app),
        None,
    )?;
    let physical = instance
        .enumerate_physical_devices()?
        .into_iter()
        .filter(|device| {
            instance.get_physical_device_properties(*device).device_type
                == vk::PhysicalDeviceType::DISCRETE_GPU
        })
        .find_map(|device| {
            instance
                .get_physical_device_queue_family_properties(device)
                .iter()
                .enumerate()
                .find(|(_, properties)| {
                    properties.queue_count >= min_queue_count
                        && properties.queue_flags.contains(vk::QueueFlags::COMPUTE)
                })
                .map(|(index, _)| (device, index as u32))
        })
        .or_else(|| {
            instance
                .enumerate_physical_devices()
                .ok()?
                .into_iter()
                .find_map(|device| {
                    instance
                        .get_physical_device_queue_family_properties(device)
                        .iter()
                        .enumerate()
                        .find(|(_, properties)| {
                            properties.queue_count >= min_queue_count
                                && properties.queue_flags.contains(vk::QueueFlags::COMPUTE)
                        })
                        .map(|(index, _)| (device, index as u32))
                })
        })
        .ok_or("no compute Vulkan device")?;
    let queue_properties = instance.get_physical_device_queue_family_properties(physical.0);
    if queue_properties[physical.1 as usize].timestamp_valid_bits == 0 {
        return Err("selected queue has no timestamp support".into());
    }
    let priorities = vec![1.0f32; min_queue_count as usize];
    let queue_info = [vk::DeviceQueueCreateInfo::builder()
        .queue_family_index(physical.1)
        .queue_priorities(&priorities)
        .build()];
    let device = instance.create_device(
        physical.0,
        &vk::DeviceCreateInfo::builder().queue_create_infos(&queue_info),
        None,
    )?;
    let queue = device.get_device_queue(physical.1, 0);
    let queue_alt = (min_queue_count >= 2).then(|| device.get_device_queue(physical.1, 1));
    let command_pool = device.create_command_pool(
        &vk::CommandPoolCreateInfo::builder()
            .queue_family_index(physical.1)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
        None,
    )?;
    let command_buffers = device.allocate_command_buffers(
        &vk::CommandBufferAllocateInfo::builder()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(min_queue_count),
    )?;
    let command = command_buffers[0];
    let command_alt = command_buffers.get(1).copied();
    let properties = instance.get_physical_device_properties(physical.0);
    Ok(Gpu {
        _entry: entry,
        instance,
        physical: physical.0,
        queue_family: physical.1,
        device,
        queue,
        queue_alt,
        command_pool,
        command,
        command_alt,
        timestamp_period: properties.limits.timestamp_period,
    })
}

unsafe fn create_kernel(
    gpu: &Gpu,
    path: &Path,
    push_bytes: u32,
    descriptor_count: u32,
) -> Result<Kernel, Box<dyn std::error::Error>> {
    if !(2..=3).contains(&descriptor_count) {
        return Err(format!("unsupported descriptor count: {descriptor_count}").into());
    }
    let bindings = [
        vk::DescriptorSetLayoutBinding::builder()
            .binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .build(),
        vk::DescriptorSetLayoutBinding::builder()
            .binding(1)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .build(),
        vk::DescriptorSetLayoutBinding::builder()
            .binding(2)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .build(),
    ];
    let descriptor_layout = gpu.device.create_descriptor_set_layout(
        &vk::DescriptorSetLayoutCreateInfo::builder()
            .bindings(&bindings[..descriptor_count as usize]),
        None,
    )?;
    let range = [vk::PushConstantRange::builder()
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .offset(0)
        .size(push_bytes)
        .build()];
    let pipeline_layout = gpu.device.create_pipeline_layout(
        &vk::PipelineLayoutCreateInfo::builder()
            .set_layouts(&[descriptor_layout])
            .push_constant_ranges(&range),
        None,
    )?;
    let bytes =
        std::fs::read(path).map_err(|error| format!("shader {}: {error}", path.display()))?;
    let code = ash::util::read_spv(&mut Cursor::new(bytes))?;
    let module = gpu
        .device
        .create_shader_module(&vk::ShaderModuleCreateInfo::builder().code(&code), None)?;
    let entry = CString::new("main")?;
    let stage = vk::PipelineShaderStageCreateInfo::builder()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&entry);
    let pipeline = match gpu.device.create_compute_pipelines(
        vk::PipelineCache::null(),
        &[vk::ComputePipelineCreateInfo::builder()
            .stage(stage.build())
            .layout(pipeline_layout)
            .build()],
        None,
    ) {
        Ok(pipelines) => pipelines[0],
        Err((_, error)) => {
            gpu.device.destroy_shader_module(module, None);
            gpu.device.destroy_pipeline_layout(pipeline_layout, None);
            gpu.device
                .destroy_descriptor_set_layout(descriptor_layout, None);
            return Err(error.into());
        }
    };
    gpu.device.destroy_shader_module(module, None);
    Ok(Kernel {
        pipeline,
        layout: pipeline_layout,
        descriptor_layout,
    })
}

unsafe fn destroy_kernel(gpu: &Gpu, kernel: Kernel) {
    gpu.device.destroy_pipeline(kernel.pipeline, None);
    gpu.device.destroy_pipeline_layout(kernel.layout, None);
    gpu.device
        .destroy_descriptor_set_layout(kernel.descriptor_layout, None);
}

unsafe fn run(
    gpu: &Gpu,
    kernel: &Kernel,
    input: &[u32],
    output_words: usize,
    push_words: &[u32],
    wg: u32,
    groups: u32,
    adapter_job: Option<AdapterJob<'_>>,
) -> Result<RunResult, Box<dyn std::error::Error>> {
    let input_bytes = input
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let output_bytes = vec![0u8; output_words * 4];
    let (input_buffer, input_memory) = create_buffer(gpu, &input_bytes)?;
    let (output_buffer, output_memory) = create_buffer(gpu, &output_bytes)?;
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(2)
        .build()];
    let descriptor_pool = gpu.device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(1)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_set = gpu.device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&[kernel.descriptor_layout]),
    )?[0];
    let input_info = [vk::DescriptorBufferInfo::builder()
        .buffer(input_buffer)
        .offset(0)
        .range(input_bytes.len() as u64)
        .build()];
    let output_info = [vk::DescriptorBufferInfo::builder()
        .buffer(output_buffer)
        .offset(0)
        .range(output_bytes.len() as u64)
        .build()];
    let writes = [
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&input_info)
            .build(),
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(1)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&output_info)
            .build(),
    ];
    gpu.device.update_descriptor_sets(&writes, &[]);
    let query_pool = gpu.device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(2),
        None,
    )?;
    let fence = gpu
        .device
        .create_fence(&vk::FenceCreateInfo::default(), None)?;
    let started = Instant::now();
    gpu.device
        .reset_command_buffer(gpu.command, vk::CommandBufferResetFlags::empty())?;
    gpu.device
        .begin_command_buffer(gpu.command, &vk::CommandBufferBeginInfo::builder())?;
    gpu.device
        .cmd_reset_query_pool(gpu.command, query_pool, 0, 2);
    gpu.device.cmd_write_timestamp(
        gpu.command,
        vk::PipelineStageFlags::TOP_OF_PIPE,
        query_pool,
        0,
    );
    match adapter_job {
        Some(AdapterJob::Shared(shared_job)) => resident_chain::record_shared_hmac(
            &gpu.device,
            gpu.command,
            shared_job,
            BoundDispatch {
                pipeline: kernel.pipeline,
                layout: kernel.layout,
                descriptors: descriptor_set,
                groups_x: groups,
            },
            wg,
            1024,
        )
        .map_err(|error| format!("shared HMAC ABI recording failed: {error:?}"))?,
        Some(AdapterJob::Prefix(prefix_job)) => resident_chain::record_hmac_prefix(
            &gpu.device,
            gpu.command,
            prefix_job,
            BoundDispatch {
                pipeline: kernel.pipeline,
                layout: kernel.layout,
                descriptors: descriptor_set,
                groups_x: groups,
            },
            wg,
            1024,
        )
        .map_err(|error| format!("HMAC prefix ABI recording failed: {error:?}"))?,
        None => {
            gpu.device.cmd_bind_pipeline(
                gpu.command,
                vk::PipelineBindPoint::COMPUTE,
                kernel.pipeline,
            );
            gpu.device.cmd_bind_descriptor_sets(
                gpu.command,
                vk::PipelineBindPoint::COMPUTE,
                kernel.layout,
                0,
                &[descriptor_set],
                &[],
            );
            let push_bytes = push_words
                .iter()
                .flat_map(|word| word.to_ne_bytes())
                .collect::<Vec<_>>();
            gpu.device.cmd_push_constants(
                gpu.command,
                kernel.layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                &push_bytes,
            );
            gpu.device.cmd_dispatch(gpu.command, groups, 1, 1);
        }
    }
    gpu.device.cmd_write_timestamp(
        gpu.command,
        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        query_pool,
        1,
    );
    gpu.device.end_command_buffer(gpu.command)?;
    let command_buffers = [gpu.command];
    gpu.device.queue_submit(
        gpu.queue,
        &[vk::SubmitInfo::builder()
            .command_buffers(&command_buffers)
            .build()],
        fence,
    )?;
    gpu.device.wait_for_fences(&[fence], true, u64::MAX)?;
    let submit_wait_ns = started.elapsed().as_nanos() as u64;
    let mut timestamps = [0u64; 2];
    gpu.device.get_query_pool_results(
        query_pool,
        0,
        2,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64,
    )?;
    let gpu_ns =
        (((timestamps[1] - timestamps[0]) as f64) * f64::from(gpu.timestamp_period)) as u64;
    let read_started = Instant::now();
    let mapped = gpu.device.map_memory(
        output_memory,
        0,
        output_bytes.len() as u64,
        vk::MemoryMapFlags::empty(),
    )?;
    let output = std::slice::from_raw_parts(mapped.cast::<u32>(), output_words).to_vec();
    gpu.device.unmap_memory(output_memory);
    let readback_ns = read_started.elapsed().as_nanos() as u64;
    gpu.device.destroy_fence(fence, None);
    gpu.device.destroy_query_pool(query_pool, None);
    gpu.device.destroy_descriptor_pool(descriptor_pool, None);
    gpu.device.destroy_buffer(input_buffer, None);
    gpu.device.free_memory(input_memory, None);
    gpu.device.destroy_buffer(output_buffer, None);
    gpu.device.free_memory(output_memory, None);
    Ok(RunResult {
        output,
        gpu_ns,
        submit_wait_ns,
        readback_ns,
    })
}

unsafe fn run_split(
    gpu: &Gpu,
    kernel: &Kernel,
    job: &SharedHmacSplitDispatch,
    output_words: usize,
    wg: u32,
    groups: u32,
) -> Result<RunResult, Box<dyn std::error::Error>> {
    let template_bytes = job
        .template_words()
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let payload_bytes = job
        .payload_words()
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let output_bytes = vec![0u8; output_words * 4];
    let (template_buffer, template_memory) = create_buffer(gpu, &template_bytes)?;
    let (payload_buffer, payload_memory) = create_buffer(gpu, &payload_bytes)?;
    let (output_buffer, output_memory) = create_buffer(gpu, &output_bytes)?;
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(3)
        .build()];
    let descriptor_pool = gpu.device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(1)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_set = gpu.device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&[kernel.descriptor_layout]),
    )?[0];
    let template_info = [vk::DescriptorBufferInfo::builder()
        .buffer(template_buffer)
        .offset(0)
        .range(template_bytes.len() as u64)
        .build()];
    let payload_info = [vk::DescriptorBufferInfo::builder()
        .buffer(payload_buffer)
        .offset(0)
        .range(payload_bytes.len() as u64)
        .build()];
    let output_info = [vk::DescriptorBufferInfo::builder()
        .buffer(output_buffer)
        .offset(0)
        .range(output_bytes.len() as u64)
        .build()];
    let writes = [
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&template_info)
            .build(),
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(1)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&payload_info)
            .build(),
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(2)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&output_info)
            .build(),
    ];
    gpu.device.update_descriptor_sets(&writes, &[]);
    let query_pool = gpu.device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(2),
        None,
    )?;
    let fence = gpu
        .device
        .create_fence(&vk::FenceCreateInfo::default(), None)?;
    let started = Instant::now();
    gpu.device
        .reset_command_buffer(gpu.command, vk::CommandBufferResetFlags::empty())?;
    gpu.device
        .begin_command_buffer(gpu.command, &vk::CommandBufferBeginInfo::builder())?;
    gpu.device
        .cmd_reset_query_pool(gpu.command, query_pool, 0, 2);
    gpu.device.cmd_write_timestamp(
        gpu.command,
        vk::PipelineStageFlags::TOP_OF_PIPE,
        query_pool,
        0,
    );
    resident_chain::record_shared_hmac_split(
        &gpu.device,
        gpu.command,
        job,
        BoundDispatch {
            pipeline: kernel.pipeline,
            layout: kernel.layout,
            descriptors: descriptor_set,
            groups_x: groups,
        },
        wg,
        1024,
    )
    .map_err(|error| format!("split HMAC ABI recording failed: {error:?}"))?;
    gpu.device.cmd_write_timestamp(
        gpu.command,
        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        query_pool,
        1,
    );
    gpu.device.end_command_buffer(gpu.command)?;
    let command_buffers = [gpu.command];
    gpu.device.queue_submit(
        gpu.queue,
        &[vk::SubmitInfo::builder()
            .command_buffers(&command_buffers)
            .build()],
        fence,
    )?;
    gpu.device.wait_for_fences(&[fence], true, u64::MAX)?;
    let submit_wait_ns = started.elapsed().as_nanos() as u64;
    let mut timestamps = [0u64; 2];
    gpu.device.get_query_pool_results(
        query_pool,
        0,
        2,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64,
    )?;
    let gpu_ns =
        (((timestamps[1] - timestamps[0]) as f64) * f64::from(gpu.timestamp_period)) as u64;
    let read_started = Instant::now();
    let mapped = gpu.device.map_memory(
        output_memory,
        0,
        output_bytes.len() as u64,
        vk::MemoryMapFlags::empty(),
    )?;
    let output = std::slice::from_raw_parts(mapped.cast::<u32>(), output_words).to_vec();
    gpu.device.unmap_memory(output_memory);
    let readback_ns = read_started.elapsed().as_nanos() as u64;
    gpu.device.destroy_fence(fence, None);
    gpu.device.destroy_query_pool(query_pool, None);
    gpu.device.destroy_descriptor_pool(descriptor_pool, None);
    gpu.device.destroy_buffer(template_buffer, None);
    gpu.device.free_memory(template_memory, None);
    gpu.device.destroy_buffer(payload_buffer, None);
    gpu.device.free_memory(payload_memory, None);
    gpu.device.destroy_buffer(output_buffer, None);
    gpu.device.free_memory(output_memory, None);
    Ok(RunResult {
        output,
        gpu_ns,
        submit_wait_ns,
        readback_ns,
    })
}

/// Submit one split payload against a caller-owned immutable material buffer.
/// This is a fixture-only async probe: the material buffer stays resident while
/// the payload and output allocations are owned by the returned submission.
unsafe fn submit_split_shared_template(
    gpu: &Gpu,
    kernel: &Kernel,
    template_buffer: vk::Buffer,
    template_bytes: usize,
    job: &SharedHmacSplitDispatch,
    output_words: usize,
    wg: u32,
    groups: u32,
    queue: vk::Queue,
    command: vk::CommandBuffer,
) -> Result<AsyncSplitSubmission, Box<dyn std::error::Error>> {
    if queue == vk::Queue::null() || command == vk::CommandBuffer::null() {
        return Err("async split queue or command buffer is null".into());
    }
    let payload_bytes = job
        .payload_words()
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let output_bytes = vec![0u8; output_words * 4];
    let (payload_buffer, payload_memory) = create_buffer(gpu, &payload_bytes)?;
    let (output_buffer, output_memory) = create_buffer(gpu, &output_bytes)?;
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(3)
        .build()];
    let descriptor_pool = gpu.device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(1)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_set = gpu.device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&[kernel.descriptor_layout]),
    )?[0];
    let template_info = [vk::DescriptorBufferInfo::builder()
        .buffer(template_buffer)
        .offset(0)
        .range(template_bytes as u64)
        .build()];
    let payload_info = [vk::DescriptorBufferInfo::builder()
        .buffer(payload_buffer)
        .offset(0)
        .range(payload_bytes.len() as u64)
        .build()];
    let output_info = [vk::DescriptorBufferInfo::builder()
        .buffer(output_buffer)
        .offset(0)
        .range(output_bytes.len() as u64)
        .build()];
    let writes = [
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&template_info)
            .build(),
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(1)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&payload_info)
            .build(),
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(2)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&output_info)
            .build(),
    ];
    gpu.device.update_descriptor_sets(&writes, &[]);
    let query_pool = gpu.device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(2),
        None,
    )?;
    let fence = gpu
        .device
        .create_fence(&vk::FenceCreateInfo::default(), None)?;
    gpu.device
        .reset_command_buffer(command, vk::CommandBufferResetFlags::empty())?;
    gpu.device
        .begin_command_buffer(command, &vk::CommandBufferBeginInfo::builder())?;
    gpu.device.cmd_reset_query_pool(command, query_pool, 0, 2);
    gpu.device
        .cmd_write_timestamp(command, vk::PipelineStageFlags::TOP_OF_PIPE, query_pool, 0);
    resident_chain::record_shared_hmac_split(
        &gpu.device,
        command,
        job,
        BoundDispatch {
            pipeline: kernel.pipeline,
            layout: kernel.layout,
            descriptors: descriptor_set,
            groups_x: groups,
        },
        wg,
        1024,
    )
    .map_err(|error| format!("async split recording failed: {error:?}"))?;
    gpu.device.cmd_write_timestamp(
        command,
        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        query_pool,
        1,
    );
    gpu.device.end_command_buffer(command)?;
    let submitted_at = Instant::now();
    gpu.device.queue_submit(
        queue,
        &[vk::SubmitInfo::builder()
            .command_buffers(&[command])
            .build()],
        fence,
    )?;
    Ok(AsyncSplitSubmission {
        payload_buffer,
        payload_memory,
        output_buffer,
        output_memory,
        descriptor_pool,
        query_pool,
        fence,
        output_words,
        submitted_at,
    })
}

unsafe fn collect_split_shared_template(
    gpu: &Gpu,
    submission: AsyncSplitSubmission,
) -> Result<RunResult, Box<dyn std::error::Error>> {
    gpu.device
        .wait_for_fences(&[submission.fence], true, u64::MAX)?;
    let mut timestamps = [0u64; 2];
    gpu.device.get_query_pool_results(
        submission.query_pool,
        0,
        2,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64,
    )?;
    let gpu_ns =
        (((timestamps[1] - timestamps[0]) as f64) * f64::from(gpu.timestamp_period)) as u64;
    let read_started = Instant::now();
    let output_bytes = (submission.output_words * 4) as u64;
    let mapped = gpu.device.map_memory(
        submission.output_memory,
        0,
        output_bytes,
        vk::MemoryMapFlags::empty(),
    )?;
    let output = std::slice::from_raw_parts(mapped.cast::<u32>(), submission.output_words).to_vec();
    gpu.device.unmap_memory(submission.output_memory);
    let readback_ns = read_started.elapsed().as_nanos() as u64;
    let submit_wait_ns = submission.submitted_at.elapsed().as_nanos() as u64;
    gpu.device.destroy_fence(submission.fence, None);
    gpu.device.destroy_query_pool(submission.query_pool, None);
    gpu.device
        .destroy_descriptor_pool(submission.descriptor_pool, None);
    gpu.device.destroy_buffer(submission.payload_buffer, None);
    gpu.device.free_memory(submission.payload_memory, None);
    gpu.device.destroy_buffer(submission.output_buffer, None);
    gpu.device.free_memory(submission.output_memory, None);
    Ok(RunResult {
        output,
        gpu_ns,
        submit_wait_ns,
        readback_ns,
    })
}

unsafe fn create_resident_batch_slot(
    gpu: &Gpu,
    kernel: &Kernel,
    template_buffer: vk::Buffer,
    template_bytes: usize,
    job: &SharedHmacSplitDispatch,
    output_words: usize,
    command: vk::CommandBuffer,
) -> Result<ResidentBatchSlot, Box<dyn std::error::Error>> {
    let payload_bytes = job
        .payload_words()
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let output_bytes = vec![0u8; output_words * 4];
    let (payload_buffer, payload_memory) = create_buffer(gpu, &payload_bytes)?;
    let (output_buffer, output_memory) = create_buffer(gpu, &output_bytes)?;
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(3)
        .build()];
    let descriptor_pool = gpu.device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(1)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let descriptor_set = gpu.device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&[kernel.descriptor_layout]),
    )?[0];
    let template_info = [vk::DescriptorBufferInfo::builder()
        .buffer(template_buffer)
        .offset(0)
        .range(template_bytes as u64)
        .build()];
    let payload_info = [vk::DescriptorBufferInfo::builder()
        .buffer(payload_buffer)
        .offset(0)
        .range(payload_bytes.len() as u64)
        .build()];
    let output_info = [vk::DescriptorBufferInfo::builder()
        .buffer(output_buffer)
        .offset(0)
        .range(output_bytes.len() as u64)
        .build()];
    let writes = [
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&template_info)
            .build(),
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(1)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&payload_info)
            .build(),
        vk::WriteDescriptorSet::builder()
            .dst_set(descriptor_set)
            .dst_binding(2)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&output_info)
            .build(),
    ];
    gpu.device.update_descriptor_sets(&writes, &[]);
    let query_pool = gpu.device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(2),
        None,
    )?;
    let fence = gpu
        .device
        .create_fence(&vk::FenceCreateInfo::default(), None)?;
    Ok(ResidentBatchSlot {
        payload_buffer,
        payload_memory,
        output_buffer,
        output_memory,
        descriptor_pool,
        descriptor_set,
        query_pool,
        fence,
        command,
        output_words,
    })
}

unsafe fn submit_resident_batch(
    gpu: &Gpu,
    kernel: &Kernel,
    slot: &ResidentBatchSlot,
    job: &SharedHmacSplitDispatch,
    wg: u32,
    groups: u32,
    queue: vk::Queue,
) -> Result<(), Box<dyn std::error::Error>> {
    if queue == vk::Queue::null() || slot.command == vk::CommandBuffer::null() {
        return Err("resident batch queue or command buffer is null".into());
    }
    gpu.device.reset_fences(&[slot.fence])?;
    gpu.device
        .reset_command_buffer(slot.command, vk::CommandBufferResetFlags::empty())?;
    gpu.device
        .begin_command_buffer(slot.command, &vk::CommandBufferBeginInfo::builder())?;
    gpu.device
        .cmd_reset_query_pool(slot.command, slot.query_pool, 0, 2);
    gpu.device.cmd_write_timestamp(
        slot.command,
        vk::PipelineStageFlags::TOP_OF_PIPE,
        slot.query_pool,
        0,
    );
    resident_chain::record_shared_hmac_split(
        &gpu.device,
        slot.command,
        job,
        BoundDispatch {
            pipeline: kernel.pipeline,
            layout: kernel.layout,
            descriptors: slot.descriptor_set,
            groups_x: groups,
        },
        wg,
        1024,
    )
    .map_err(|error| format!("resident batch recording failed: {error:?}"))?;
    gpu.device.cmd_write_timestamp(
        slot.command,
        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        slot.query_pool,
        1,
    );
    gpu.device.end_command_buffer(slot.command)?;
    gpu.device.queue_submit(
        queue,
        &[vk::SubmitInfo::builder()
            .command_buffers(&[slot.command])
            .build()],
        slot.fence,
    )?;
    Ok(())
}

unsafe fn collect_resident_batch(
    gpu: &Gpu,
    slot: &ResidentBatchSlot,
) -> Result<ResidentBatchResult, Box<dyn std::error::Error>> {
    gpu.device.wait_for_fences(&[slot.fence], true, u64::MAX)?;
    let mut timestamps = [0u64; 2];
    gpu.device.get_query_pool_results(
        slot.query_pool,
        0,
        2,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64,
    )?;
    let gpu_ns =
        (((timestamps[1] - timestamps[0]) as f64) * f64::from(gpu.timestamp_period)) as u64;
    let output_bytes = (slot.output_words * 4) as u64;
    let mapped = gpu.device.map_memory(
        slot.output_memory,
        0,
        output_bytes,
        vk::MemoryMapFlags::empty(),
    )?;
    let output = std::slice::from_raw_parts(mapped.cast::<u32>(), slot.output_words).to_vec();
    gpu.device.unmap_memory(slot.output_memory);
    Ok(ResidentBatchResult { output, gpu_ns })
}

unsafe fn destroy_resident_batch_slot(gpu: &Gpu, slot: ResidentBatchSlot) {
    gpu.device.destroy_fence(slot.fence, None);
    gpu.device.destroy_query_pool(slot.query_pool, None);
    gpu.device
        .destroy_descriptor_pool(slot.descriptor_pool, None);
    gpu.device.destroy_buffer(slot.payload_buffer, None);
    gpu.device.free_memory(slot.payload_memory, None);
    gpu.device.destroy_buffer(slot.output_buffer, None);
    gpu.device.free_memory(slot.output_memory, None);
}

fn chain_plan_data(
    plan: &ResidentPlan,
    unit_plans: &[UnitPlan],
    materials: &[[u32; 8]; 8],
) -> Vec<u32> {
    let indices_base = 4usize;
    let canonical_base = indices_base + plan.indices().len();
    let material_base = canonical_base + unit_plans.len() * 8;
    let mut words = vec![0u32; material_base + materials.len() * 8];
    words[0] = unit_plans.len() as u32;
    words[1] = indices_base as u32;
    words[2] = canonical_base as u32;
    words[3] = material_base as u32;
    words[indices_base..canonical_base].copy_from_slice(plan.indices());
    for (unit, unit_plan) in unit_plans.iter().enumerate() {
        let base = canonical_base + unit * 8;
        words[base..base + 8].copy_from_slice(&unit_plan.canonical_ids.map(u32::from));
    }
    for (canonical, material) in materials.iter().enumerate() {
        let base = material_base + canonical * 8;
        words[base..base + 8].copy_from_slice(material);
    }
    words
}

fn chain_expected(initial: &[u32], unit_plans: &[UnitPlan], materials: &[[u32; 8]; 8]) -> Vec<u32> {
    let mut state = initial.to_vec();
    for layer in 0..8usize {
        let mut next = vec![0u32; state.len()];
        for (unit, unit_plan) in unit_plans.iter().enumerate() {
            let canonical = unit_plan.canonical_ids[layer] as usize;
            for word in 0..8usize {
                let shift = ((layer + word) % 31 + 1) as u32;
                let salt = (layer as u32 + 1)
                    .wrapping_mul(0x9e37_79b9)
                    .wrapping_add(word as u32);
                next[unit * 8 + word] =
                    state[unit * 8 + word].rotate_left(shift) ^ materials[canonical][word] ^ salt;
            }
        }
        state = next;
    }
    state
}

unsafe fn create_resident_chain_slot(
    gpu: &Gpu,
    kernel: &Kernel,
    plan_buffer: vk::Buffer,
    plan_bytes: usize,
    initial_state: &[u32],
    command: vk::CommandBuffer,
) -> Result<ResidentChainSlot, Box<dyn std::error::Error>> {
    let state_bytes = initial_state
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let empty_state_bytes = vec![0u8; state_bytes.len()];
    let (state_a_buffer, state_a_memory) = create_buffer(gpu, &state_bytes)?;
    let (state_b_buffer, state_b_memory) = create_buffer(gpu, &empty_state_bytes)?;
    let pool_sizes = [vk::DescriptorPoolSize::builder()
        .ty(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(24)
        .build()];
    let descriptor_pool = gpu.device.create_descriptor_pool(
        &vk::DescriptorPoolCreateInfo::builder()
            .max_sets(8)
            .pool_sizes(&pool_sizes),
        None,
    )?;
    let layouts = vec![kernel.descriptor_layout; 8];
    let descriptor_sets = gpu.device.allocate_descriptor_sets(
        &vk::DescriptorSetAllocateInfo::builder()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&layouts),
    )?;
    let plan_info = [vk::DescriptorBufferInfo::builder()
        .buffer(plan_buffer)
        .offset(0)
        .range(plan_bytes as u64)
        .build()];
    let state_range = state_bytes.len() as u64;
    for (stage, descriptor_set) in descriptor_sets.iter().enumerate() {
        let input_buffer = if stage % 2 == 0 {
            state_a_buffer
        } else {
            state_b_buffer
        };
        let output_buffer = if stage % 2 == 0 {
            state_b_buffer
        } else {
            state_a_buffer
        };
        let input_info = [vk::DescriptorBufferInfo::builder()
            .buffer(input_buffer)
            .offset(0)
            .range(state_range)
            .build()];
        let output_info = [vk::DescriptorBufferInfo::builder()
            .buffer(output_buffer)
            .offset(0)
            .range(state_range)
            .build()];
        let writes = [
            vk::WriteDescriptorSet::builder()
                .dst_set(*descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&plan_info)
                .build(),
            vk::WriteDescriptorSet::builder()
                .dst_set(*descriptor_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&input_info)
                .build(),
            vk::WriteDescriptorSet::builder()
                .dst_set(*descriptor_set)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&output_info)
                .build(),
        ];
        gpu.device.update_descriptor_sets(&writes, &[]);
    }
    let query_pool = gpu.device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(2),
        None,
    )?;
    let fence = gpu
        .device
        .create_fence(&vk::FenceCreateInfo::default(), None)?;
    Ok(ResidentChainSlot {
        state_a_buffer,
        state_a_memory,
        state_b_buffer,
        state_b_memory,
        descriptor_pool,
        descriptor_sets,
        query_pool,
        fence,
        command,
        state_words: initial_state.len(),
    })
}

unsafe fn reset_resident_chain_input(
    gpu: &Gpu,
    slot: &ResidentChainSlot,
    initial_state: &[u32],
) -> Result<(), Box<dyn std::error::Error>> {
    if initial_state.len() != slot.state_words {
        return Err("resident chain initial state width mismatch".into());
    }
    let bytes = initial_state.len() * 4;
    let mapped = gpu.device.map_memory(
        slot.state_a_memory,
        0,
        bytes as u64,
        vk::MemoryMapFlags::empty(),
    )?;
    std::ptr::copy_nonoverlapping(initial_state.as_ptr(), mapped.cast(), initial_state.len());
    gpu.device.unmap_memory(slot.state_a_memory);
    Ok(())
}

unsafe fn submit_resident_chain(
    gpu: &Gpu,
    kernel: &Kernel,
    slot: &ResidentChainSlot,
    plan: &ResidentPlan,
    wg: u32,
    queue: vk::Queue,
) -> Result<(), Box<dyn std::error::Error>> {
    if queue == vk::Queue::null() || slot.command == vk::CommandBuffer::null() {
        return Err("resident chain queue or command buffer is null".into());
    }
    gpu.device.reset_fences(&[slot.fence])?;
    gpu.device
        .reset_command_buffer(slot.command, vk::CommandBufferResetFlags::empty())?;
    gpu.device
        .begin_command_buffer(slot.command, &vk::CommandBufferBeginInfo::builder())?;
    gpu.device
        .cmd_reset_query_pool(slot.command, slot.query_pool, 0, 2);
    gpu.device.cmd_write_timestamp(
        slot.command,
        vk::PipelineStageFlags::TOP_OF_PIPE,
        slot.query_pool,
        0,
    );
    let mut bindings = Vec::with_capacity(plan.stages().len());
    for (stage_index, stage) in plan.stages().iter().enumerate() {
        let mut row = Vec::with_capacity(stage.buckets.len());
        for bucket in &stage.buckets {
            let groups = bucket.count / wg + u32::from(bucket.count % wg != 0);
            row.push(BoundDispatch {
                pipeline: kernel.pipeline,
                layout: kernel.layout,
                descriptors: slot.descriptor_sets[stage_index],
                groups_x: groups,
            });
        }
        bindings.push(row);
    }
    resident_chain::record(&gpu.device, slot.command, plan, &bindings)
        .map_err(|error| format!("resident chain recording failed: {error:?}"))?;
    gpu.device.cmd_write_timestamp(
        slot.command,
        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        slot.query_pool,
        1,
    );
    gpu.device.end_command_buffer(slot.command)?;
    gpu.device.queue_submit(
        queue,
        &[vk::SubmitInfo::builder()
            .command_buffers(&[slot.command])
            .build()],
        slot.fence,
    )?;
    Ok(())
}

unsafe fn submit_resident_chain_ready(
    gpu: &Gpu,
    kernel: &Kernel,
    slot: &ResidentChainSlot,
    plan: &ResidentPlan,
    active_window: usize,
    queue: vk::Queue,
) -> Result<(), Box<dyn std::error::Error>> {
    gpu.device.reset_fences(&[slot.fence])?;
    gpu.device
        .reset_command_buffer(slot.command, vk::CommandBufferResetFlags::empty())?;
    gpu.device
        .begin_command_buffer(slot.command, &vk::CommandBufferBeginInfo::builder())?;
    gpu.device.cmd_reset_query_pool(slot.command, slot.query_pool, 0, 2);
    gpu.device.cmd_write_timestamp(
        slot.command,
        vk::PipelineStageFlags::TOP_OF_PIPE,
        slot.query_pool,
        0,
    );
    let schedule = resident_chain::prepare_ready(
        plan,
        active_window,
        1,
        |item, _index_offset| {
            let source_buffer = if item.step % 2 == 0 {
                slot.state_a_buffer
            } else {
                slot.state_b_buffer
            };
            let destination_buffer = if item.step % 2 == 0 {
                slot.state_b_buffer
            } else {
                slot.state_a_buffer
            };
            Some(ReadyBoundDispatch {
                pipeline: kernel.pipeline,
                layout: kernel.layout,
                descriptors: slot.descriptor_sets[item.step as usize],
                groups_x: 1,
                source_buffer,
                destination_buffer,
                state_offset_bytes: u64::from(item.unit_index) * 8 * 4,
                state_range_bytes: 8 * 4,
            })
        },
    )
    .map_err(|error| format!("ORDER034 ready schedule failed: {error:?}"))?;
    resident_chain::record_ready(&gpu.device, slot.command, plan, &schedule)
        .map_err(|error| format!("ORDER034 ready recording failed: {error:?}"))?;
    gpu.device.cmd_write_timestamp(
        slot.command,
        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        slot.query_pool,
        1,
    );
    gpu.device.end_command_buffer(slot.command)?;
    gpu.device.queue_submit(
        queue,
        &[vk::SubmitInfo::builder()
            .command_buffers(&[slot.command])
            .build()],
        slot.fence,
    )?;
    Ok(())
}

unsafe fn collect_resident_chain(
    gpu: &Gpu,
    slot: &ResidentChainSlot,
) -> Result<ResidentChainResult, Box<dyn std::error::Error>> {
    gpu.device.wait_for_fences(&[slot.fence], true, u64::MAX)?;
    let mut timestamps = [0u64; 2];
    gpu.device.get_query_pool_results(
        slot.query_pool,
        0,
        2,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64,
    )?;
    let gpu_ns =
        (((timestamps[1] - timestamps[0]) as f64) * f64::from(gpu.timestamp_period)) as u64;
    let output_bytes = (slot.state_words * 4) as u64;
    // Eight stages end in the A buffer: A->B->A repeated four times.
    let mapped = gpu.device.map_memory(
        slot.state_a_memory,
        0,
        output_bytes,
        vk::MemoryMapFlags::empty(),
    )?;
    let output = std::slice::from_raw_parts(mapped.cast::<u32>(), slot.state_words).to_vec();
    gpu.device.unmap_memory(slot.state_a_memory);
    Ok(ResidentChainResult { output, gpu_ns })
}

unsafe fn destroy_resident_chain_slot(gpu: &Gpu, slot: ResidentChainSlot) {
    gpu.device.destroy_fence(slot.fence, None);
    gpu.device.destroy_query_pool(slot.query_pool, None);
    gpu.device
        .destroy_descriptor_pool(slot.descriptor_pool, None);
    gpu.device.destroy_buffer(slot.state_a_buffer, None);
    gpu.device.free_memory(slot.state_a_memory, None);
    gpu.device.destroy_buffer(slot.state_b_buffer, None);
    gpu.device.free_memory(slot.state_b_memory, None);
}

unsafe fn shutdown(gpu: Gpu) {
    let _ = gpu.device.device_wait_idle();
    gpu.device.destroy_command_pool(gpu.command_pool, None);
    gpu.device.destroy_device(None);
    gpu.instance.destroy_instance(None);
}

fn assert_output(actual: &[u32], expected: &[u32], label: &str) {
    assert_eq!(actual, expected, "physical HMAC mismatch: {label}");
}

#[test]
#[ignore = "requires physical Vulkan device and compiled public HMAC shaders"]
fn order026_shared_hmac_full_material_physical_kat() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let records = parse_fixture(&root)?;
    let gpu = unsafe { create_gpu()? };
    let mut kernels = Vec::new();
    for wg in [32u32, 64] {
        kernels.push((
            wg,
            unsafe { create_kernel(&gpu, &shader_path(&root, "flat", wg), 4, 2)? },
            "flat",
        ));
        kernels.push((
            wg,
            unsafe { create_kernel(&gpu, &shader_path(&root, "shared", wg), 16, 2)? },
            "shared",
        ));
        kernels.push((
            wg,
            unsafe { create_kernel(&gpu, &shader_path(&root, "prefix", wg), 4, 2)? },
            "prefix",
        ));
    }

    for wg in [32u32, 64] {
        let flat_kernel = &kernels
            .iter()
            .find(|(size, _, kind)| *size == wg && *kind == "flat")
            .unwrap()
            .1;
        let shared_kernel = &kernels
            .iter()
            .find(|(size, _, kind)| *size == wg && *kind == "shared")
            .unwrap()
            .1;
        let prefix_kernel = &kernels
            .iter()
            .find(|(size, _, kind)| *size == wg && *kind == "prefix")
            .unwrap()
            .1;
        for count in COUNTS {
            let flat_pack_started = Instant::now();
            let flat_tails = repeated_tails(&records, count);
            let flat = pack(PreparedDispatch::hmac(&flat_tails, count as u32))?;
            let flat_pack_ns = flat_pack_started.elapsed().as_nanos() as u64;
            let flat_groups = pack(flat.groups(wg, 1024))?;
            let flat_run = unsafe {
                run(
                    &gpu,
                    flat_kernel,
                    flat.input_words(),
                    count * 8,
                    flat.push_words(),
                    wg,
                    flat_groups,
                    None,
                )?
            };
            assert_output(
                &flat_run.output,
                &repeated_expected(&records, count),
                &format!("flat count={count} wg={wg}"),
            );
            println!("ORDER026_AB,variant=FLAT,record_path=direct_probe,wg={wg},templates=0,count={count},host_pack_ns={flat_pack_ns},gpu_ns={},submit_wait_ns={},readback_ns={},input_bytes={},output_bytes={}",
                flat_run.gpu_ns, flat_run.submit_wait_ns, flat_run.readback_ns, flat.input_words().len()*4, flat.output_words()*4);

            for template_count in TEMPLATE_COUNTS {
                let shared_pack_started = Instant::now();
                let templates = repeated_tails(&records, template_count);
                let jobs = (0..count)
                    .map(|index| SharedJob {
                        template: (index % template_count) as u32,
                        tail: &templates[index % template_count],
                    })
                    .collect::<Vec<_>>();
                let shared = pack(SharedHmacDispatch::build(
                    &templates,
                    &jobs,
                    PATCH_FIRST,
                    PATCH_COUNT,
                    count as u32,
                    1_000_000,
                ))?;
                let shared_pack_ns = shared_pack_started.elapsed().as_nanos() as u64;
                let shared_groups = pack(shared.groups(wg, 1024))?;
                let shared_run = unsafe {
                    run(
                        &gpu,
                        shared_kernel,
                        shared.input_words(),
                        count * 8,
                        shared.push_words(),
                        wg,
                        shared_groups,
                        Some(AdapterJob::Shared(&shared)),
                    )?
                };
                let shared_expected = repeated_expected(&records[..template_count], count);
                assert_output(
                    &shared_run.output,
                    &shared_expected,
                    &format!("shared templates={template_count} count={count} wg={wg}"),
                );
                println!("ORDER026_AB,variant=SHARED,record_path=resident_chain_shared_hmac_adapter,wg={wg},templates={template_count},count={count},host_pack_ns={shared_pack_ns},gpu_ns={},submit_wait_ns={},readback_ns={},input_bytes={},output_bytes={}",
                    shared_run.gpu_ns, shared_run.submit_wait_ns, shared_run.readback_ns, shared.input_words().len()*4, shared.output_words()*4);
            }

            let prefix_pack_started = Instant::now();
            let prefix = prefix_dispatch(&records, count);
            let prefix_pack_ns = prefix_pack_started.elapsed().as_nanos() as u64;
            let expected = prefix_expected(&records, count);
            let prefix_groups = pack(prefix.groups(wg, 1024))?;
            let prefix_run = unsafe {
                run(
                    &gpu,
                    prefix_kernel,
                    prefix.input_words(),
                    count * 8,
                    prefix.push_words(),
                    wg,
                    prefix_groups,
                    Some(AdapterJob::Prefix(&prefix)),
                )?
            };
            assert_output(
                &prefix_run.output,
                &expected,
                &format!("gpu-prefix count={count} wg={wg}"),
            );
            println!("ORDER026_PREFIX,record_path=resident_chain_hmac_prefix_adapter,wg={wg},count={count},host_pack_ns={prefix_pack_ns},gpu_ns={},submit_wait_ns={},readback_ns={},input_bytes={},output_bytes={}",
                prefix_run.gpu_ns, prefix_run.submit_wait_ns, prefix_run.readback_ns, prefix.input_words().len()*4, prefix.output_words()*4);
        }
    }

    let device_name =
        unsafe { gpu.instance.get_physical_device_properties(gpu.physical) }.device_name;
    let device_name_bytes = device_name
        .iter()
        .map(|value| *value as u8)
        .take_while(|value| *value != 0)
        .collect::<Vec<_>>();
    let device_name = String::from_utf8_lossy(&device_name_bytes);
    println!(
        "ORDER026_DEVICE,name={device_name},queue_family={}",
        gpu.queue_family
    );
    for (_, kernel, _) in kernels {
        unsafe { destroy_kernel(&gpu, kernel) };
    }
    unsafe { shutdown(gpu) };
    Ok(())
}

#[test]
#[ignore = "requires physical Vulkan device and compiled split HMAC shader"]
fn order027_split_material_payload_physical_kat() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let records = parse_fixture(&root)?;
    let gpu = unsafe { create_gpu()? };
    let mut kernels = Vec::new();
    for variant in ["split_outer", "split"] {
        for wg in [32u32, 64] {
            kernels.push((
                wg,
                unsafe { create_kernel(&gpu, &shader_path(&root, variant, wg), 16, 3)? },
                variant,
            ));
        }
    }

    // Warm each pipeline once before measuring. RADV may lazily specialize a
    // newly created pipeline on its first dispatch; without this guard,
    // creation order is incorrectly reported as shader performance.
    let warm_templates = repeated_tails(&records, 1);
    let warm_jobs = vec![SharedJob {
        template: 0,
        tail: &warm_templates[0],
    }];
    let warm_split = pack(SharedHmacSplitDispatch::build(
        &warm_templates,
        &warm_jobs,
        PATCH_FIRST,
        PATCH_COUNT,
        1,
        1_000_000,
        1_000_000,
    ))?;
    for (wg, kernel, _) in &kernels {
        let groups = pack(warm_split.groups(*wg, 1024))?;
        let _ = unsafe { run_split(&gpu, kernel, &warm_split, 8, *wg, groups)? };
    }

    for wg in [32u32, 64] {
        for count in COUNTS {
            for template_count in TEMPLATE_COUNTS {
                let pack_started = Instant::now();
                let templates = repeated_tails(&records, template_count);
                let jobs = (0..count)
                    .map(|index| SharedJob {
                        template: (index % template_count) as u32,
                        tail: &templates[index % template_count],
                    })
                    .collect::<Vec<_>>();
                let split = pack(SharedHmacSplitDispatch::build(
                    &templates,
                    &jobs,
                    PATCH_FIRST,
                    PATCH_COUNT,
                    count as u32,
                    1_000_000,
                    1_000_000,
                ))?;
                let pack_ns = pack_started.elapsed().as_nanos() as u64;
                let groups = pack(split.groups(wg, 1024))?;
                for variant in ["split_outer", "split"] {
                    let kernel = &kernels
                        .iter()
                        .find(|(size, _, kind)| *size == wg && *kind == variant)
                        .unwrap()
                        .1;
                    let result = unsafe {
                        run_split(&gpu, kernel, &split, count * 8, wg, groups)?
                    };
                    assert_output(
                        &result.output,
                        &repeated_expected(&records[..template_count], count),
                        &format!(
                            "split variant={variant} templates={template_count} count={count} wg={wg}"
                        ),
                    );
                    println!("ORDER027_SPLIT_AB,variant={variant},record_path=resident_chain_shared_hmac_split_adapter,wg={wg},templates={template_count},count={count},host_pack_ns={pack_ns},gpu_ns={},submit_wait_ns={},readback_ns={},template_bytes={},payload_bytes={},total_input_bytes={},output_bytes={}",
                        result.gpu_ns, result.submit_wait_ns, result.readback_ns,
                        split.template_words().len()*4, split.payload_words().len()*4,
                        split.full_input_words()*4, split.output_words()*4);
                }
            }
        }
    }

    let device_name = unsafe { gpu.instance.get_physical_device_properties(gpu.physical) }.device_name;
    let device_name_bytes = device_name
        .iter()
        .map(|value| *value as u8)
        .take_while(|value| *value != 0)
        .collect::<Vec<_>>();
    let device_name = String::from_utf8_lossy(&device_name_bytes);
    println!(
        "ORDER027_DEVICE,name={device_name},queue_family={}",
        gpu.queue_family
    );
    for (_, kernel, _) in kernels {
        unsafe { destroy_kernel(&gpu, kernel) };
    }
    unsafe { shutdown(gpu) };
    Ok(())
}

#[test]
#[ignore = "requires a physical Vulkan device with two compute queues and compiled split HMAC shader"]
fn order028_material_payload_async_overlap_physical_kat() -> Result<(), Box<dyn std::error::Error>>
{
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let records = parse_fixture(&root)?;
    let gpu = unsafe { create_gpu_with_queue_count(2)? };
    let queue_alt = gpu
        .queue_alt
        .ok_or("selected device did not expose an alternate compute queue")?;
    let command_alt = gpu
        .command_alt
        .ok_or("selected device did not expose an alternate command buffer")?;
    let mut kernels = Vec::new();
    for wg in [32u32, 64] {
        kernels.push((wg, unsafe {
            create_kernel(&gpu, &shader_path(&root, "split", wg), 16, 3)?
        }));
    }
    let templates = repeated_tails(&records, 8);
    let count = 512usize;
    let jobs_a = (0..count)
        .map(|index| SharedJob {
            template: (index % templates.len()) as u32,
            tail: &templates[index % templates.len()],
        })
        .collect::<Vec<_>>();
    let jobs_b = (0..count)
        .map(|index| {
            let template_index = (index + 1) % templates.len();
            SharedJob {
                template: template_index as u32,
                tail: &templates[template_index],
            }
        })
        .collect::<Vec<_>>();
    let material_a = pack(SharedHmacSplitDispatch::build(
        &templates,
        &jobs_a,
        PATCH_FIRST,
        PATCH_COUNT,
        count as u32,
        1_000_000,
        1_000_000,
    ))?;
    let material_b = pack(SharedHmacSplitDispatch::build(
        &templates,
        &jobs_b,
        PATCH_FIRST,
        PATCH_COUNT,
        count as u32,
        1_000_000,
        1_000_000,
    ))?;
    assert_eq!(material_a.template_words(), material_b.template_words());
    let template_bytes = material_a
        .template_words()
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let (template_buffer, template_memory) = unsafe { create_buffer(&gpu, &template_bytes)? };
    let expected_a = (0..count)
        .flat_map(|index| records[index % records.len()].expected)
        .collect::<Vec<_>>();
    let expected_b = (0..count)
        .flat_map(|index| records[(index + 1) % records.len()].expected)
        .collect::<Vec<_>>();
    let output_words = count * 8;

    for wg in [32u32, 64] {
        let kernel = &kernels
            .iter()
            .find(|(size, _)| *size == wg)
            .ok_or("missing async split workgroup pipeline")?
            .1;
        let groups = pack(material_a.groups(wg, 1024))?;
        let warm = unsafe {
            submit_split_shared_template(
                &gpu,
                &kernel,
                template_buffer,
                template_bytes.len(),
                &material_a,
                output_words,
                wg,
                groups,
                gpu.queue,
                gpu.command,
            )?
        };
        let warm_result = unsafe { collect_split_shared_template(&gpu, warm)? };
        assert_output(
            &warm_result.output,
            &expected_a,
            &format!("async warmup wg={wg}"),
        );

        for repeat in 0..3u32 {
            let serial_started = Instant::now();
            let serial_a = unsafe {
                submit_split_shared_template(
                    &gpu,
                    &kernel,
                    template_buffer,
                    template_bytes.len(),
                    &material_a,
                    output_words,
                    wg,
                    groups,
                    gpu.queue,
                    gpu.command,
                )?
            };
            let serial_a_result = unsafe { collect_split_shared_template(&gpu, serial_a)? };
            let serial_b = unsafe {
                submit_split_shared_template(
                    &gpu,
                    &kernel,
                    template_buffer,
                    template_bytes.len(),
                    &material_b,
                    output_words,
                    wg,
                    groups,
                    gpu.queue,
                    gpu.command,
                )?
            };
            let serial_b_result = unsafe { collect_split_shared_template(&gpu, serial_b)? };
            let serial_wall_ns = serial_started.elapsed().as_nanos() as u64;
            assert_output(
                &serial_a_result.output,
                &expected_a,
                &format!("async serial A wg={wg} repeat={repeat}"),
            );
            assert_output(
                &serial_b_result.output,
                &expected_b,
                &format!("async serial B wg={wg} repeat={repeat}"),
            );

            let overlap_started = Instant::now();
            let overlap_a = unsafe {
                submit_split_shared_template(
                    &gpu,
                    &kernel,
                    template_buffer,
                    template_bytes.len(),
                    &material_a,
                    output_words,
                    wg,
                    groups,
                    gpu.queue,
                    gpu.command,
                )?
            };
            let overlap_b = unsafe {
                submit_split_shared_template(
                    &gpu,
                    &kernel,
                    template_buffer,
                    template_bytes.len(),
                    &material_b,
                    output_words,
                    wg,
                    groups,
                    queue_alt,
                    command_alt,
                )?
            };
            let overlap_a_result = unsafe { collect_split_shared_template(&gpu, overlap_a)? };
            let overlap_b_result = unsafe { collect_split_shared_template(&gpu, overlap_b)? };
            let overlap_wall_ns = overlap_started.elapsed().as_nanos() as u64;
            assert_output(
                &overlap_a_result.output,
                &expected_a,
                &format!("async overlap A wg={wg} repeat={repeat}"),
            );
            assert_output(
                &overlap_b_result.output,
                &expected_b,
                &format!("async overlap B wg={wg} repeat={repeat}"),
            );
            let serial_gpu_sum_ns = serial_a_result.gpu_ns + serial_b_result.gpu_ns;
            let overlap_gpu_max_ns = overlap_a_result.gpu_ns.max(overlap_b_result.gpu_ns);
            let speedup_milli = overlap_wall_ns
                .checked_mul(1_000)
                .and_then(|value| value.checked_div(serial_wall_ns.max(1)))
                .unwrap_or(0);
            println!("ORDER028_ASYNC_AB,wg={wg},repeat={repeat},record_path=resident_shared_material_two_payload_queues,queue_family={},serial_wall_ns={serial_wall_ns},overlap_wall_ns={overlap_wall_ns},serial_gpu_sum_ns={serial_gpu_sum_ns},overlap_gpu_max_ns={overlap_gpu_max_ns},overlap_over_serial_milli={speedup_milli},template_bytes={},payload_a_bytes={},payload_b_bytes={},output_bytes={}",
                gpu.queue_family,
                template_bytes.len(),
                material_a.payload_words().len() * 4,
                material_b.payload_words().len() * 4,
                output_words * 4);
        }
    }

    unsafe {
        for (_, kernel) in kernels {
            destroy_kernel(&gpu, kernel);
        }
        gpu.device.destroy_buffer(template_buffer, None);
        gpu.device.free_memory(template_memory, None);
        shutdown(gpu);
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical Vulkan device with two compute queues and compiled split HMAC shader"]
fn order029_resident_multibatch_queue_depth_autotune_physical_kat(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let records = parse_fixture(&root)?;
    let gpu = unsafe { create_gpu_with_queue_count(2)? };
    let queue_alt = gpu
        .queue_alt
        .ok_or("selected device did not expose an alternate compute queue")?;
    let templates = repeated_tails(&records, 8);
    assert_eq!(
        templates.len(),
        8,
        "ORDER029 requires all eight material templates"
    );
    let template_bytes = templates
        .iter()
        .flat_map(|template| template.words().iter().flat_map(|word| word.to_ne_bytes()))
        .collect::<Vec<_>>();
    let (template_buffer, template_memory) = unsafe { create_buffer(&gpu, &template_bytes) }?;
    let mut kernels = Vec::new();

    for wg in [32u32, 64] {
        let kernel = unsafe { create_kernel(&gpu, &shader_path(&root, "split", wg), 16, 3)? };
        kernels.push((wg, kernel));
        for buffer_slots in [2usize, 3] {
            let count = 128usize;
            let mut batches = Vec::with_capacity(buffer_slots);
            let mut expected_batches = Vec::with_capacity(buffer_slots);
            for batch in 0..buffer_slots {
                let jobs = (0..count)
                    .map(|index| {
                        let global = batch * count + index;
                        let record_index = global % records.len();
                        SharedJob {
                            template: (global % templates.len()) as u32,
                            tail: &templates[record_index],
                        }
                    })
                    .collect::<Vec<_>>();
                let expected = (0..count)
                    .flat_map(|index| {
                        let global = batch * count + index;
                        records[global % records.len()].expected
                    })
                    .collect::<Vec<_>>();
                let material = pack(SharedHmacSplitDispatch::build(
                    &templates,
                    &jobs,
                    PATCH_FIRST,
                    PATCH_COUNT,
                    count as u32,
                    1_000_000,
                    1_000_000,
                ))?;
                assert_eq!(material.template_words().len(), templates.len() * 32);
                batches.push(material);
                expected_batches.push(expected);
            }
            let output_words = count * 8;
            let groups = pack(batches[0].groups(wg, 1024))?;
            let commands = unsafe {
                gpu.device.allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::builder()
                        .command_pool(gpu.command_pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(buffer_slots as u32),
                )?
            };
            let mut slots = Vec::with_capacity(buffer_slots);
            for (batch, command) in batches.iter().zip(commands.iter().copied()) {
                slots.push(unsafe {
                    create_resident_batch_slot(
                        &gpu,
                        &kernels
                            .iter()
                            .find(|(size, _)| *size == wg)
                            .ok_or("missing ORDER029 workgroup kernel")?
                            .1,
                        template_buffer,
                        template_bytes.len(),
                        batch,
                        output_words,
                        command,
                    )?
                });
            }
            let kernel = &kernels
                .iter()
                .find(|(size, _)| *size == wg)
                .ok_or("missing ORDER029 workgroup kernel")?
                .1;

            for batch in 0..buffer_slots {
                unsafe {
                    submit_resident_batch(
                        &gpu,
                        kernel,
                        &slots[batch],
                        &batches[batch],
                        wg,
                        groups,
                        gpu.queue,
                    )?;
                    let result = collect_resident_batch(&gpu, &slots[batch])?;
                    assert_output(
                        &result.output,
                        &expected_batches[batch],
                        &format!("ORDER029 warmup wg={wg} buffers={buffer_slots} batch={batch}"),
                    );
                }
            }

            let mut best = None::<(u32, u64)>;
            for repeat in 0..3u32 {
                let serial_started = Instant::now();
                let mut serial_gpu_sum_ns = 0u64;
                for batch in 0..buffer_slots {
                    unsafe {
                        submit_resident_batch(
                            &gpu,
                            kernel,
                            &slots[batch],
                            &batches[batch],
                            wg,
                            groups,
                            gpu.queue,
                        )?;
                        let result = collect_resident_batch(&gpu, &slots[batch])?;
                        assert_output(
                            &result.output,
                            &expected_batches[batch],
                            &format!(
                                "ORDER029 serial wg={wg} buffers={buffer_slots} batch={batch} repeat={repeat}"
                            ),
                        );
                        serial_gpu_sum_ns = serial_gpu_sum_ns.saturating_add(result.gpu_ns);
                    }
                }
                let serial_wall_ns = serial_started.elapsed().as_nanos() as u64;

                for queue_depth in 1..=buffer_slots as u32 {
                    let pipeline_started = Instant::now();
                    let mut pipeline_gpu_sum_ns = 0u64;
                    let mut pipeline_gpu_max_ns = 0u64;
                    for wave_start in (0..buffer_slots).step_by(queue_depth as usize) {
                        let wave_end = (wave_start + queue_depth as usize).min(buffer_slots);
                        for batch in wave_start..wave_end {
                            let queue = if queue_depth == 1 || (batch - wave_start) % 2 == 0 {
                                gpu.queue
                            } else {
                                queue_alt
                            };
                            unsafe {
                                submit_resident_batch(
                                    &gpu,
                                    kernel,
                                    &slots[batch],
                                    &batches[batch],
                                    wg,
                                    groups,
                                    queue,
                                )?;
                            }
                        }
                        for batch in wave_start..wave_end {
                            unsafe {
                                let result = collect_resident_batch(&gpu, &slots[batch])?;
                                assert_output(
                                    &result.output,
                                    &expected_batches[batch],
                                    &format!(
                                        "ORDER029 pipeline wg={wg} buffers={buffer_slots} depth={queue_depth} batch={batch} repeat={repeat}"
                                    ),
                                );
                                pipeline_gpu_sum_ns =
                                    pipeline_gpu_sum_ns.saturating_add(result.gpu_ns);
                                pipeline_gpu_max_ns = pipeline_gpu_max_ns.max(result.gpu_ns);
                            }
                        }
                    }
                    let pipeline_wall_ns = pipeline_started.elapsed().as_nanos() as u64;
                    let ratio_milli = pipeline_wall_ns
                        .saturating_mul(1_000)
                        .checked_div(serial_wall_ns.max(1))
                        .unwrap_or(0);
                    if best.map_or(true, |(_, best_ratio)| ratio_milli < best_ratio) {
                        best = Some((queue_depth, ratio_milli));
                    }
                    println!(
                        "ORDER029_PIPELINE_AB,wg={wg},buffers={buffer_slots},queue_depth={queue_depth},repeat={repeat},batches={buffer_slots},templates=8,queue_family={},serial_wall_ns={serial_wall_ns},pipeline_wall_ns={pipeline_wall_ns},serial_gpu_sum_ns={serial_gpu_sum_ns},pipeline_gpu_sum_ns={pipeline_gpu_sum_ns},pipeline_gpu_max_ns={pipeline_gpu_max_ns},pipeline_over_serial_milli={ratio_milli},template_bytes={},payload_bytes={},output_bytes={}",
                        gpu.queue_family,
                        template_bytes.len(),
                        batches[0].payload_words().len() * 4,
                        output_words * 4,
                    );
                }
            }
            let (best_depth, best_ratio) = best.ok_or("ORDER029 did not measure a queue depth")?;
            println!(
                "ORDER029_AUTOTUNE,wg={wg},buffers={buffer_slots},best_queue_depth={best_depth},best_pipeline_over_serial_milli={best_ratio}"
            );

            unsafe {
                for slot in slots {
                    destroy_resident_batch_slot(&gpu, slot);
                }
                gpu.device.free_command_buffers(gpu.command_pool, &commands);
            }
        }
    }

    unsafe {
        for (_, kernel) in kernels {
            destroy_kernel(&gpu, kernel);
        }
        gpu.device.destroy_buffer(template_buffer, None);
        gpu.device.free_memory(template_memory, None);
        shutdown(gpu);
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical Vulkan device with two compute queues and compiled resident-stage shader"]
fn order030_genuine_eight_layer_resident_chain_physical_kat(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let gpu = unsafe { create_gpu_with_queue_count(2)? };
    let queue_alt = gpu
        .queue_alt
        .ok_or("selected device did not expose an alternate compute queue")?;
    let unit_plans = (0..32usize)
        .map(|unit| {
            let canonical_ids = core::array::from_fn(|layer| {
                let position = (layer + unit) % 8;
                let canonical = match unit % 3 {
                    0 => 7 - position,
                    1 => (position * 3) % 8,
                    _ => position,
                };
                canonical as u8
            });
            UnitPlan { canonical_ids }
        })
        .collect::<Vec<_>>();
    let plan = ResidentPlan::build(
        UnitKind::Storage4096,
        Direction::Encrypt,
        &unit_plans,
        unit_plans.len() as u32,
    )
    .map_err(|error| format!("ORDER030 plan build failed: {error:?}"))?;
    assert_eq!(plan.stages().len(), 8);
    assert_eq!(plan.dispatch_count(), 64);
    let materials = core::array::from_fn(|canonical| {
        core::array::from_fn(|word| {
            0x1357_9bdfu32
                .wrapping_add((canonical as u32).wrapping_mul(0x1020_3040))
                .rotate_left((word + canonical) as u32 % 31 + 1)
                ^ (word as u32).wrapping_mul(0x0101_0101)
        })
    });
    let plan_words = chain_plan_data(&plan, &unit_plans, &materials);
    let plan_bytes = plan_words
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let (plan_buffer, plan_memory) = unsafe { create_buffer(&gpu, &plan_bytes) }?;
    let initial_state = (0..unit_plans.len() * 8)
        .map(|index| {
            0x2468_ace1u32
                .wrapping_add((index as u32).wrapping_mul(0x0102_0305))
                .rotate_left((index % 29 + 1) as u32)
        })
        .collect::<Vec<_>>();
    let expected = chain_expected(&initial_state, &unit_plans, &materials);
    let mut kernels = Vec::new();
    for wg in [32u32, 64] {
        kernels.push((wg, unsafe {
            create_kernel(&gpu, &shader_path(&root, "resident_stage", wg), 16, 3)?
        }));
    }
    let mut global_best = None::<(u32, usize, u32, u64)>;
    let batch_count = 8usize;
    let logical_state_bytes = (plan.unit_count() as u64)
        .saturating_mul(8)
        .saturating_mul(4)
        .saturating_mul(2)
        .saturating_mul(8)
        .saturating_mul(batch_count as u64);

    for (wg, kernel) in &kernels {
        for buffer_slots in [2usize, 3] {
            let commands = unsafe {
                gpu.device.allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::builder()
                        .command_pool(gpu.command_pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(buffer_slots as u32),
                )?
            };
            let mut slots = Vec::with_capacity(buffer_slots);
            for command in commands.iter().copied() {
                slots.push(unsafe {
                    create_resident_chain_slot(
                        &gpu,
                        kernel,
                        plan_buffer,
                        plan_bytes.len(),
                        &initial_state,
                        command,
                    )?
                });
            }
            unsafe {
                reset_resident_chain_input(&gpu, &slots[0], &initial_state)?;
                submit_resident_chain(&gpu, kernel, &slots[0], &plan, *wg, gpu.queue)?;
                let warm = collect_resident_chain(&gpu, &slots[0])?;
                assert_output(&warm.output, &expected, &format!("ORDER030 warmup wg={wg}"));
            }

            for queue_depth in 1..=buffer_slots as u32 {
                let mut best_candidate = 0u64;
                for repeat in 0..3u32 {
                    let serial_started = Instant::now();
                    let mut serial_gpu_sum_ns = 0u64;
                    for _batch in 0..batch_count {
                        unsafe {
                            reset_resident_chain_input(&gpu, &slots[0], &initial_state)?;
                            submit_resident_chain(&gpu, kernel, &slots[0], &plan, *wg, gpu.queue)?;
                            let result = collect_resident_chain(&gpu, &slots[0])?;
                            assert_output(
                                &result.output,
                                &expected,
                                &format!(
                                    "ORDER030 serial wg={wg} buffers={buffer_slots} depth={queue_depth} repeat={repeat}"
                                ),
                            );
                            serial_gpu_sum_ns = serial_gpu_sum_ns.saturating_add(result.gpu_ns);
                        }
                    }
                    let serial_wall_ns = serial_started.elapsed().as_nanos() as u64;
                    let pipeline_started = Instant::now();
                    let mut pipeline_gpu_sum_ns = 0u64;
                    let mut pipeline_gpu_max_ns = 0u64;
                    for wave_start in (0..batch_count).step_by(queue_depth as usize) {
                        let wave_end = (wave_start + queue_depth as usize).min(batch_count);
                        for batch in wave_start..wave_end {
                            let slot_index = batch % buffer_slots;
                            let queue = if queue_depth == 1 || (batch - wave_start) % 2 == 0 {
                                gpu.queue
                            } else {
                                queue_alt
                            };
                            unsafe {
                                reset_resident_chain_input(
                                    &gpu,
                                    &slots[slot_index],
                                    &initial_state,
                                )?;
                                submit_resident_chain(
                                    &gpu,
                                    kernel,
                                    &slots[slot_index],
                                    &plan,
                                    *wg,
                                    queue,
                                )?;
                            }
                        }
                        for batch in wave_start..wave_end {
                            let slot_index = batch % buffer_slots;
                            unsafe {
                                let result = collect_resident_chain(&gpu, &slots[slot_index])?;
                                assert_output(
                                    &result.output,
                                    &expected,
                                    &format!(
                                        "ORDER030 pipeline wg={wg} buffers={buffer_slots} depth={queue_depth} repeat={repeat} batch={batch}"
                                    ),
                                );
                                pipeline_gpu_sum_ns =
                                    pipeline_gpu_sum_ns.saturating_add(result.gpu_ns);
                                pipeline_gpu_max_ns = pipeline_gpu_max_ns.max(result.gpu_ns);
                            }
                        }
                    }
                    let pipeline_wall_ns = pipeline_started.elapsed().as_nanos() as u64;
                    let total_units = (batch_count as u64) * plan.unit_count() as u64;
                    let serial_units_per_sec = total_units
                        .saturating_mul(1_000_000_000)
                        .checked_div(serial_wall_ns.max(1))
                        .unwrap_or(0);
                    let pipeline_units_per_sec = total_units
                        .saturating_mul(1_000_000_000)
                        .checked_div(pipeline_wall_ns.max(1))
                        .unwrap_or(0);
                    let ratio_milli = pipeline_wall_ns
                        .saturating_mul(1_000)
                        .checked_div(serial_wall_ns.max(1))
                        .unwrap_or(0);
                    let logical_gbps_milli = logical_state_bytes
                        .saturating_mul(1_000)
                        .checked_div(pipeline_gpu_sum_ns.max(1))
                        .unwrap_or(0);
                    best_candidate = best_candidate.max(pipeline_units_per_sec);
                    if global_best.map_or(true, |(_, _, _, throughput)| {
                        pipeline_units_per_sec > throughput
                    }) {
                        global_best =
                            Some((*wg, buffer_slots, queue_depth, pipeline_units_per_sec));
                    }
                    println!(
                        "ORDER030_CHAIN_AB,wg={wg},buffers={buffer_slots},queue_depth={queue_depth},repeat={repeat},batches={batch_count},stages=8,dispatches={},queue_family={},serial_wall_ns={serial_wall_ns},pipeline_wall_ns={pipeline_wall_ns},serial_gpu_sum_ns={serial_gpu_sum_ns},pipeline_gpu_sum_ns={pipeline_gpu_sum_ns},pipeline_gpu_max_ns={pipeline_gpu_max_ns},pipeline_over_serial_milli={ratio_milli},serial_units_per_sec={serial_units_per_sec},pipeline_units_per_sec={pipeline_units_per_sec},logical_state_bytes={logical_state_bytes},logical_state_gbps_milli={logical_gbps_milli},plan_bytes={},state_bytes={}",
                        plan.dispatch_count(),
                        gpu.queue_family,
                        plan_bytes.len(),
                        initial_state.len() * 4,
                    );
                }
                println!(
                    "ORDER030_AUTOTUNE,wg={wg},buffers={buffer_slots},best_queue_depth_throughput={best_candidate}"
                );
            }
            unsafe {
                for slot in slots {
                    destroy_resident_chain_slot(&gpu, slot);
                }
                gpu.device.free_command_buffers(gpu.command_pool, &commands);
            }
        }
    }
    let (best_wg, best_buffers, best_depth, best_throughput) =
        global_best.ok_or("ORDER030 did not measure a chain candidate")?;
    println!(
        "ORDER030_WAVE_AUTOTUNE,best_wg={best_wg},best_buffers={best_buffers},best_queue_depth={best_depth},best_pipeline_units_per_sec={best_throughput}"
    );
    unsafe {
        for (_, kernel) in kernels {
            destroy_kernel(&gpu, kernel);
        }
        gpu.device.destroy_buffer(plan_buffer, None);
        gpu.device.free_memory(plan_memory, None);
        shutdown(gpu);
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical Vulkan device and compiled public resident-stage shader"]
fn order034_ready_interleaved_resident_chain_physical_kat(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let gpu = unsafe { create_gpu_with_queue_count(1)? };
    let unit_plans = (0..32usize)
        .map(|unit| {
            let canonical_ids = core::array::from_fn(|layer| {
                let position = (layer + unit) % 8;
                let canonical = match unit % 3 {
                    0 => 7 - position,
                    1 => (position * 3) % 8,
                    _ => position,
                };
                canonical as u8
            });
            UnitPlan { canonical_ids }
        })
        .collect::<Vec<_>>();
    let plan = ResidentPlan::build(
        UnitKind::Storage4096,
        Direction::Encrypt,
        &unit_plans,
        unit_plans.len() as u32,
    )
    .map_err(|error| format!("ORDER034 plan build failed: {error:?}"))?;
    let materials = core::array::from_fn(|canonical| {
        core::array::from_fn(|word| {
            0x1357_9bdfu32
                .wrapping_add((canonical as u32).wrapping_mul(0x1020_3040))
                .rotate_left((word + canonical) as u32 % 31 + 1)
                ^ (word as u32).wrapping_mul(0x0101_0101)
        })
    });
    let plan_words = chain_plan_data(&plan, &unit_plans, &materials);
    let plan_bytes = plan_words
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect::<Vec<_>>();
    let (plan_buffer, plan_memory) = unsafe { create_buffer(&gpu, &plan_bytes) }?;
    let initial_state = (0..unit_plans.len() * 8)
        .map(|index| {
            0x2468_ace1u32
                .wrapping_add((index as u32).wrapping_mul(0x0102_0305))
                .rotate_left((index % 29 + 1) as u32)
        })
        .collect::<Vec<_>>();
    let expected = chain_expected(&initial_state, &unit_plans, &materials);
    let windows = [2usize, 4, 8, 16, 32];

    for wg in [32u32, 64] {
        let kernel = unsafe { create_kernel(&gpu, &shader_path(&root, "resident_stage", wg), 16, 3)? };
        let commands = unsafe {
            gpu.device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::builder()
                    .command_pool(gpu.command_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?
        };
        let command = commands[0];
        let slot = unsafe {
            create_resident_chain_slot(
                &gpu,
                &kernel,
                plan_buffer,
                plan_bytes.len(),
                &initial_state,
                command,
            )?
        };
        for active_window in windows {
            unsafe { reset_resident_chain_input(&gpu, &slot, &initial_state)? };
            let started = Instant::now();
            unsafe {
                submit_resident_chain_ready(
                    &gpu,
                    &kernel,
                    &slot,
                    &plan,
                    active_window,
                    gpu.queue,
                )?;
            }
            let result = unsafe { collect_resident_chain(&gpu, &slot)? };
            let end_to_end_ns = started.elapsed().as_nanos();
            assert_output(
                &result.output,
                &expected,
                &format!("ORDER034 ready wg={wg} active_window={active_window}"),
            );
            let units_per_sec = (plan.unit_count() as u128)
                .saturating_mul(1_000_000_000)
                .checked_div(result.gpu_ns.max(1) as u128)
                .unwrap_or(0);
            println!(
                "ORDER034_READY_AB,wg={wg},active_window={active_window},units={},stages=8,dispatches={},gpu_ns={},end_to_end_ns={end_to_end_ns},units_per_sec={units_per_sec},parity=EXACT,intermediate_host_transfer_bytes=0",
                plan.unit_count() * 1,
                plan.unit_count() as usize * 8,
                result.gpu_ns,
            );
        }
        unsafe {
            destroy_resident_chain_slot(&gpu, slot);
            gpu.device.free_command_buffers(gpu.command_pool, &[command]);
            destroy_kernel(&gpu, kernel);
        }
    }
    unsafe {
        gpu.device.destroy_buffer(plan_buffer, None);
        gpu.device.free_memory(plan_memory, None);
        shutdown(gpu);
    }
    Ok(())
}
