//! ORDER039 physical transfer-bandwidth probe.
//!
//! The probe deliberately contains no CSE material or production data.  It
//! measures timestamped H2D, device-local copy, and D2H transfers using
//! separate host-visible staging buffers and reports the PCIe link identity
//! exposed by sysfs.  The effective copy rates are not raw PCIe counters.

use ash::{vk, Device, Entry, Instance};
use std::ffi::CString;
use std::time::Instant;

struct GpuBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
}

impl GpuBuffer {
    unsafe fn destroy(self, device: &Device) {
        device.destroy_buffer(self.buffer, None);
        device.free_memory(self.memory, None);
    }
}

unsafe fn memory_type_index(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    requirements: vk::MemoryRequirements,
    required: vk::MemoryPropertyFlags,
) -> Result<u32, Box<dyn std::error::Error>> {
    let properties = instance.get_physical_device_memory_properties(physical);
    (0..properties.memory_type_count)
        .find(|&index| {
            (requirements.memory_type_bits & (1 << index)) != 0
                && properties.memory_types[index as usize]
                    .property_flags
                    .contains(required)
        })
        .ok_or_else(|| format!("no Vulkan memory type with flags {required:?}").into())
}

unsafe fn create_buffer(
    instance: &Instance,
    device: &Device,
    physical: vk::PhysicalDevice,
    size: vk::DeviceSize,
    usage: vk::BufferUsageFlags,
    properties: vk::MemoryPropertyFlags,
) -> Result<GpuBuffer, Box<dyn std::error::Error>> {
    let buffer = device.create_buffer(
        &vk::BufferCreateInfo::builder()
            .size(size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE),
        None,
    )?;
    let requirements = device.get_buffer_memory_requirements(buffer);
    let memory_type_index = match memory_type_index(instance, physical, requirements, properties) {
        Ok(index) => index,
        Err(error) => {
            device.destroy_buffer(buffer, None);
            return Err(error);
        }
    };
    let memory = match device.allocate_memory(
        &vk::MemoryAllocateInfo::builder()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type_index),
        None,
    ) {
        Ok(memory) => memory,
        Err(error) => {
            device.destroy_buffer(buffer, None);
            return Err(error.into());
        }
    };
    if let Err(error) = device.bind_buffer_memory(buffer, memory, 0) {
        device.free_memory(memory, None);
        device.destroy_buffer(buffer, None);
        return Err(error.into());
    }
    Ok(GpuBuffer { buffer, memory })
}

unsafe fn host_fill(
    device: &Device,
    buffer: &GpuBuffer,
    size: vk::DeviceSize,
    value: u8,
) -> Result<(), Box<dyn std::error::Error>> {
    let mapped = device.map_memory(buffer.memory, 0, size, vk::MemoryMapFlags::empty())?;
    std::ptr::write_bytes(mapped.cast::<u8>(), value, size as usize);
    device.unmap_memory(buffer.memory);
    Ok(())
}

unsafe fn record_barrier(
    device: &Device,
    command: vk::CommandBuffer,
    buffer: vk::Buffer,
    src_stage: vk::PipelineStageFlags,
    dst_stage: vk::PipelineStageFlags,
    src_access: vk::AccessFlags,
    dst_access: vk::AccessFlags,
) {
    let barrier = vk::BufferMemoryBarrier::builder()
        .src_access_mask(src_access)
        .dst_access_mask(dst_access)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .buffer(buffer)
        .offset(0)
        .size(vk::WHOLE_SIZE)
        .build();
    device.cmd_pipeline_barrier(
        command,
        src_stage,
        dst_stage,
        vk::DependencyFlags::empty(),
        &[],
        &[barrier],
        &[],
    );
}

fn sysfs_value(names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| std::fs::read_to_string(name).ok())
        .map(|value| value.trim().replace(',', ";"))
        .unwrap_or_else(|| "UNKNOWN".to_owned())
}

unsafe fn run_memory_bandwidth() -> Result<(), Box<dyn std::error::Error>> {
    const DEFAULT_BYTES: usize = 32 * 1024 * 1024;
    const DEFAULT_REPETITIONS: usize = 4;
    let size = std::env::var("COSM_ORDER039_BW_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(DEFAULT_BYTES);
    let repetitions = std::env::var("COSM_ORDER039_BW_REPETITIONS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(DEFAULT_REPETITIONS);
    if size == 0 || repetitions == 0 || !size.is_multiple_of(4) {
        return Err(
            "bandwidth size and repetitions must be non-zero; size must be 4-byte aligned".into(),
        );
    }

    let entry = Entry::load()?;
    let app_name = CString::new("cosm-order039-bandwidth")?;
    let engine_name = CString::new("cosm-gpgpu")?;
    let app = vk::ApplicationInfo::builder()
        .application_name(&app_name)
        .engine_name(&engine_name)
        .api_version(vk::API_VERSION_1_2);
    let instance = entry.create_instance(
        &vk::InstanceCreateInfo::builder().application_info(&app),
        None,
    )?;
    let queue_override = std::env::var("COSM_ORDER039_QUEUE_FAMILY")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    let (physical, queue_family, dedicated_transfer_available) = instance
        .enumerate_physical_devices()?
        .into_iter()
        .find_map(|device| {
            let queue_properties = instance.get_physical_device_queue_family_properties(device);
            let dedicated = queue_properties.iter().any(|properties| {
                properties.queue_flags.contains(vk::QueueFlags::TRANSFER)
                    && !properties
                        .queue_flags
                        .intersects(vk::QueueFlags::COMPUTE | vk::QueueFlags::GRAPHICS)
            });
            queue_properties
                .iter()
                .enumerate()
                .filter(|(_, properties)| {
                    properties
                        .queue_flags
                        .contains(vk::QueueFlags::COMPUTE | vk::QueueFlags::TRANSFER)
                })
                .filter(|(index, _)| {
                    queue_override
                        .map(|wanted| *index as u32 == wanted)
                        .unwrap_or(true)
                })
                .min_by_key(|(_, properties)| {
                    usize::from(properties.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                })
                .map(|(index, _properties)| (device, index as u32, dedicated))
        })
        .ok_or("no Vulkan queue with COMPUTE|TRANSFER")?;
    let queue_properties = instance.get_physical_device_queue_family_properties(physical);
    let timestamp_valid_bits = queue_properties[queue_family as usize].timestamp_valid_bits;
    if timestamp_valid_bits == 0 {
        println!(
            "ORDER039_MEMORY_BW,size_bytes={size},repetitions={repetitions},queue_family_index={queue_family},dedicated_transfer_queue_available={dedicated_transfer_available},timestamp_valid_bits=0,h2d_gpu_ns=UNKNOWN,d2d_gpu_ns=UNKNOWN,d2h_gpu_ns=UNKNOWN,effective_h2d_bytes_s=UNKNOWN,effective_d2d_bytes_s=UNKNOWN,effective_d2h_bytes_s=UNKNOWN,pcie_current_link_speed={},pcie_current_link_width={},pcie_max_link_speed={},pcie_max_link_width={},status=TIMESTAMP_UNAVAILABLE",
            sysfs_value(&[
                "/sys/class/drm/card0/device/current_link_speed",
                "/sys/class/drm/renderD128/device/current_link_speed",
            ]),
            sysfs_value(&[
                "/sys/class/drm/card0/device/current_link_width",
                "/sys/class/drm/renderD128/device/current_link_width",
            ]),
            sysfs_value(&[
                "/sys/class/drm/card0/device/max_link_speed",
                "/sys/class/drm/renderD128/device/max_link_speed",
            ]),
            sysfs_value(&[
                "/sys/class/drm/card0/device/max_link_width",
                "/sys/class/drm/renderD128/device/max_link_width",
            ]),
        );
        instance.destroy_instance(None);
        return Ok(());
    }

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
    let size_u64 = size as vk::DeviceSize;
    let input = create_buffer(
        &instance,
        &device,
        physical,
        size_u64,
        vk::BufferUsageFlags::TRANSFER_SRC,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
    )?;
    let output = create_buffer(
        &instance,
        &device,
        physical,
        size_u64,
        vk::BufferUsageFlags::TRANSFER_DST,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
    )?;
    let device_a = create_buffer(
        &instance,
        &device,
        physical,
        size_u64,
        vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
        vk::MemoryPropertyFlags::DEVICE_LOCAL,
    )?;
    let device_b = create_buffer(
        &instance,
        &device,
        physical,
        size_u64,
        vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
        vk::MemoryPropertyFlags::DEVICE_LOCAL,
    )?;
    host_fill(&device, &input, size_u64, 0xa5)?;

    let command_pool = device.create_command_pool(
        &vk::CommandPoolCreateInfo::builder().queue_family_index(queue_family),
        None,
    )?;
    let command = device.allocate_command_buffers(
        &vk::CommandBufferAllocateInfo::builder()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1),
    )?[0];
    let query_count = repetitions.checked_mul(6).ok_or("query count overflow")?;
    let query_pool = device.create_query_pool(
        &vk::QueryPoolCreateInfo::builder()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(query_count as u32),
        None,
    )?;
    device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::default())?;
    for repetition in 0..repetitions {
        let base = (repetition * 6) as u32;
        if repetition == 0 {
            record_barrier(
                &device,
                command,
                input.buffer,
                vk::PipelineStageFlags::HOST,
                vk::PipelineStageFlags::TRANSFER,
                vk::AccessFlags::HOST_WRITE,
                vk::AccessFlags::TRANSFER_READ,
            );
        }
        if repetition > 0 {
            record_barrier(
                &device,
                command,
                device_a.buffer,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::TRANSFER,
                vk::AccessFlags::TRANSFER_READ,
                vk::AccessFlags::TRANSFER_WRITE,
            );
            record_barrier(
                &device,
                command,
                device_b.buffer,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::TRANSFER,
                vk::AccessFlags::TRANSFER_READ,
                vk::AccessFlags::TRANSFER_WRITE,
            );
            record_barrier(
                &device,
                command,
                output.buffer,
                vk::PipelineStageFlags::HOST,
                vk::PipelineStageFlags::TRANSFER,
                vk::AccessFlags::HOST_READ,
                vk::AccessFlags::TRANSFER_WRITE,
            );
        }
        device.cmd_write_timestamp(command, vk::PipelineStageFlags::TRANSFER, query_pool, base);
        device.cmd_copy_buffer(
            command,
            input.buffer,
            device_a.buffer,
            &[vk::BufferCopy::builder().size(size_u64).build()],
        );
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::TRANSFER,
            query_pool,
            base + 1,
        );
        record_barrier(
            &device,
            command,
            device_a.buffer,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::TRANSFER,
            vk::AccessFlags::TRANSFER_WRITE,
            vk::AccessFlags::TRANSFER_READ,
        );
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::TRANSFER,
            query_pool,
            base + 2,
        );
        device.cmd_copy_buffer(
            command,
            device_a.buffer,
            device_b.buffer,
            &[vk::BufferCopy::builder().size(size_u64).build()],
        );
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::TRANSFER,
            query_pool,
            base + 3,
        );
        record_barrier(
            &device,
            command,
            device_b.buffer,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::TRANSFER,
            vk::AccessFlags::TRANSFER_WRITE,
            vk::AccessFlags::TRANSFER_READ,
        );
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::TRANSFER,
            query_pool,
            base + 4,
        );
        device.cmd_copy_buffer(
            command,
            device_b.buffer,
            output.buffer,
            &[vk::BufferCopy::builder().size(size_u64).build()],
        );
        device.cmd_write_timestamp(
            command,
            vk::PipelineStageFlags::TRANSFER,
            query_pool,
            base + 5,
        );
        record_barrier(
            &device,
            command,
            output.buffer,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::HOST,
            vk::AccessFlags::TRANSFER_WRITE,
            vk::AccessFlags::HOST_READ,
        );
    }
    device.end_command_buffer(command)?;
    let fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
    let submit = [vk::SubmitInfo::builder()
        .command_buffers(std::slice::from_ref(&command))
        .build()];
    let host_start = Instant::now();
    device.queue_submit(queue, &submit, fence)?;
    device.wait_for_fences(&[fence], true, u64::MAX)?;
    let host_e2e_ns = host_start.elapsed().as_nanos();
    let mut timestamps = vec![0u64; query_count];
    device.get_query_pool_results(
        query_pool,
        0,
        query_count as u32,
        &mut timestamps,
        vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
    )?;
    let timestamp_period = instance
        .get_physical_device_properties(physical)
        .limits
        .timestamp_period as f64;
    let mut h2d_ns = 0u128;
    let mut d2d_ns = 0u128;
    let mut d2h_ns = 0u128;
    for repetition in 0..repetitions {
        let base = repetition * 6;
        let to_ns = |start: u64, end: u64| {
            ((end.wrapping_sub(start) as f64) * timestamp_period).round() as u128
        };
        h2d_ns += to_ns(timestamps[base], timestamps[base + 1]);
        d2d_ns += to_ns(timestamps[base + 2], timestamps[base + 3]);
        d2h_ns += to_ns(timestamps[base + 4], timestamps[base + 5]);
    }
    let rate = |bytes: usize, ns: u128| {
        if ns == 0 {
            0.0
        } else {
            bytes as f64 * 1_000_000_000.0 / ns as f64
        }
    };
    let properties = instance.get_physical_device_properties(physical);
    let queue_flags = queue_properties[queue_family as usize].queue_flags;
    println!(
        "ORDER039_MEMORY_BW,size_bytes={size},repetitions={repetitions},queue_family_index={queue_family},queue_flags={queue_flags:?},dedicated_transfer_queue_available={dedicated_transfer_available},timestamp_valid_bits={timestamp_valid_bits},timestamp_period_ns={:.3},h2d_gpu_ns={h2d_ns},d2d_gpu_ns={d2d_ns},d2h_gpu_ns={d2h_ns},host_e2e_ns={host_e2e_ns},effective_h2d_bytes_s={:.3},effective_d2d_bytes_s={:.3},effective_d2h_bytes_s={:.3},pcie_current_link_speed={},pcie_current_link_width={},pcie_max_link_speed={},pcie_max_link_width={},reported_vram_counters=UNKNOWN,raw_pcie_transfer_counters=UNKNOWN,status=MEASURED_EFFECTIVE_COPY_RATE",
        properties.limits.timestamp_period,
        rate(size * repetitions, h2d_ns),
        rate(size * repetitions, d2d_ns),
        rate(size * repetitions, d2h_ns),
        sysfs_value(&[
            "/sys/class/drm/card0/device/current_link_speed",
            "/sys/class/drm/renderD128/device/current_link_speed",
        ]),
        sysfs_value(&[
            "/sys/class/drm/card0/device/current_link_width",
            "/sys/class/drm/renderD128/device/current_link_width",
        ]),
        sysfs_value(&[
            "/sys/class/drm/card0/device/max_link_speed",
            "/sys/class/drm/renderD128/device/max_link_speed",
        ]),
        sysfs_value(&[
            "/sys/class/drm/card0/device/max_link_width",
            "/sys/class/drm/renderD128/device/max_link_width",
        ]),
    );

    device.device_wait_idle()?;
    device.destroy_fence(fence, None);
    device.destroy_query_pool(query_pool, None);
    device.free_command_buffers(command_pool, &[command]);
    device.destroy_command_pool(command_pool, None);
    input.destroy(&device);
    output.destroy(&device);
    device_a.destroy(&device);
    device_b.destroy(&device);
    device.destroy_device(None);
    instance.destroy_instance(None);
    Ok(())
}

#[test]
#[ignore = "requires physical Vulkan device and exclusive transfer measurement window"]
fn order039_physical_memory_bandwidth() {
    unsafe { run_memory_bandwidth().unwrap() }
}
