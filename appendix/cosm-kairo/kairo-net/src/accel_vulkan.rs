use kairo_core::{
    KairoAccelBackend, KairoAccelBackendRuntime, KairoAccelCapability, KairoAccelError,
    KairoAccelWorkloadDescriptor, KairoAccelWorkloadKind, KairoBatchComputeBackend,
    KairoBatchCounterResult,
};

#[cfg(feature = "accel-vulkan")]
use ash::{vk, Device, Entry, Instance};

pub struct KairoVulkanAccelRuntime {
    #[cfg(feature = "accel-vulkan")]
    _entry: Option<Entry>,
    #[cfg(feature = "accel-vulkan")]
    instance: Option<Instance>,
    #[cfg(feature = "accel-vulkan")]
    device: Option<Device>,
    #[cfg(feature = "accel-vulkan")]
    physical_device: Option<vk::PhysicalDevice>,
    #[cfg(feature = "accel-vulkan")]
    queue: Option<vk::Queue>,
    queue_family_index: Option<u32>,
    available: bool,
    reason: String,
    device_name: Option<String>,
    vendor_id: Option<u32>,
    device_id: Option<u32>,
    api_version: Option<u32>,
}

impl KairoVulkanAccelRuntime {
    pub fn probe() -> Result<Self, KairoAccelError> {
        #[cfg(feature = "accel-vulkan")]
        {
            let entry = unsafe { Entry::load().map_err(|_| KairoAccelError::VulkanProbeFailed)? };
            let app_info = vk::ApplicationInfo::builder()
                .api_version(vk::API_VERSION_1_0)
                .build();
            let create_info = vk::InstanceCreateInfo::builder()
                .application_info(&app_info)
                .build();
            let instance = unsafe {
                entry
                    .create_instance(&create_info, None)
                    .map_err(|_| KairoAccelError::VulkanProbeFailed)?
            };

            let pdevices = unsafe {
                match instance.enumerate_physical_devices() {
                    Ok(pdevices) => pdevices,
                    Err(_) => {
                        instance.destroy_instance(None);
                        return Ok(Self::unavailable("No physical devices"));
                    }
                }
            };

            for pdevice in pdevices {
                let props = unsafe { instance.get_physical_device_properties(pdevice) };
                let queue_props =
                    unsafe { instance.get_physical_device_queue_family_properties(pdevice) };

                if let Some((queue_family_index, _)) = queue_props
                    .iter()
                    .enumerate()
                    .find(|(_, p)| p.queue_flags.contains(vk::QueueFlags::COMPUTE))
                {
                    let queue_priorities = [1.0];
                    let queue_create_info = vk::DeviceQueueCreateInfo::builder()
                        .queue_family_index(queue_family_index as u32)
                        .queue_priorities(&queue_priorities)
                        .build();
                    let device_create_info = vk::DeviceCreateInfo::builder()
                        .queue_create_infos(std::slice::from_ref(&queue_create_info))
                        .build();

                    let device = unsafe {
                        match instance.create_device(pdevice, &device_create_info, None) {
                            Ok(device) => device,
                            Err(_) => continue,
                        }
                    };
                    let queue = unsafe { device.get_device_queue(queue_family_index as u32, 0) };

                    let device_name = props
                        .device_name
                        .iter()
                        .map(|&b| b as u8)
                        .take_while(|&b| b != 0)
                        .map(|b| b as char)
                        .collect::<String>();

                    return Ok(Self {
                        _entry: Some(entry),
                        instance: Some(instance),
                        device: Some(device),
                        physical_device: Some(pdevice),
                        queue: Some(queue),
                        queue_family_index: Some(queue_family_index as u32),
                        available: true,
                        reason: "Vulkan compute ready".into(),
                        device_name: Some(device_name),
                        vendor_id: Some(props.vendor_id),
                        device_id: Some(props.device_id),
                        api_version: Some(props.api_version),
                    });
                }
            }
            unsafe { instance.destroy_instance(None) };
            Ok(Self::unavailable("No compute-capable device found"))
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            Ok(Self::unavailable("accel-vulkan feature not enabled"))
        }
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            #[cfg(feature = "accel-vulkan")]
            _entry: None,
            #[cfg(feature = "accel-vulkan")]
            instance: None,
            #[cfg(feature = "accel-vulkan")]
            device: None,
            #[cfg(feature = "accel-vulkan")]
            physical_device: None,
            #[cfg(feature = "accel-vulkan")]
            queue: None,
            queue_family_index: None,
            available: false,
            reason: reason.into(),
            device_name: None,
            vendor_id: None,
            device_id: None,
            api_version: None,
        }
    }

    pub fn queue_family_index(&self) -> Option<u32> {
        self.queue_family_index
    }

    #[cfg(feature = "accel-vulkan")]
    pub fn aggregate_record_classes(
        &self,
        classes: &[u32],
    ) -> Result<KairoBatchCounterResult, KairoAccelError> {
        if classes.is_empty() {
            return Ok(kairo_core::aggregate_record_classes_scalar(&[]));
        }

        let device = self
            .device
            .as_ref()
            .ok_or(KairoAccelError::VulkanUnavailable)?;
        let q_index = self
            .queue_family_index
            .ok_or(KairoAccelError::VulkanUnavailable)?;
        let queue = self.queue.ok_or(KairoAccelError::VulkanUnavailable)?;

        unsafe {
            // 1. Create buffers with RAII guards
            let input_size = (classes.len() * 4) as u64;
            let output_size = 32u64; // 8 * 4 bytes

            let in_buf_guard = self.create_buffer_guard(
                input_size,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            let out_buf_guard = self.create_buffer_guard(
                output_size,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;

            // 2. Upload data
            let data_ptr = device
                .map_memory(
                    in_buf_guard.memory,
                    0,
                    input_size,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|_| KairoAccelError::VulkanProbeFailed)?;
            std::ptr::copy_nonoverlapping(classes.as_ptr(), data_ptr as *mut u32, classes.len());
            device.unmap_memory(in_buf_guard.memory);

            // Zero output counters
            let out_ptr = device
                .map_memory(
                    out_buf_guard.memory,
                    0,
                    output_size,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|_| KairoAccelError::VulkanProbeFailed)?;
            std::ptr::write_bytes(out_ptr, 0, output_size as usize);
            device.unmap_memory(out_buf_guard.memory);

            // 3. Create pipeline and descriptors with RAII guards
            let spv_data = include_bytes!(concat!(env!("OUT_DIR"), "/mythos_batch_counters.spv"));
            let spv_u32: Vec<u32> = spv_data
                .chunks_exact(4)
                .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                .collect();

            let shader_info = vk::ShaderModuleCreateInfo::builder().code(&spv_u32).build();
            let shader_module = device
                .create_shader_module(&shader_info, None)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let _shader_guard = VulkanShaderModuleGuard {
                device,
                handle: shader_module,
            };

            let d_set_layout_bindings = [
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
            ];
            let d_set_layout_info = vk::DescriptorSetLayoutCreateInfo::builder()
                .bindings(&d_set_layout_bindings)
                .build();
            let d_set_layout = device
                .create_descriptor_set_layout(&d_set_layout_info, None)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let _d_set_layout_guard = VulkanDescriptorSetLayoutGuard {
                device,
                handle: d_set_layout,
            };

            let push_constant_ranges = [vk::PushConstantRange::builder()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .offset(0)
                .size(4)
                .build()];
            let pipeline_layout_info = vk::PipelineLayoutCreateInfo::builder()
                .set_layouts(std::slice::from_ref(&d_set_layout))
                .push_constant_ranges(&push_constant_ranges)
                .build();
            let pipeline_layout = device
                .create_pipeline_layout(&pipeline_layout_info, None)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let _pipeline_layout_guard = VulkanPipelineLayoutGuard {
                device,
                handle: pipeline_layout,
            };

            let entry_point = std::ffi::CStr::from_bytes_with_nul(b"main\0").unwrap();
            let shader_stage_info = vk::PipelineShaderStageCreateInfo::builder()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(shader_module)
                .name(entry_point)
                .build();
            let pipeline_create_info = vk::ComputePipelineCreateInfo::builder()
                .stage(shader_stage_info)
                .layout(pipeline_layout)
                .build();

            let pipelines = device
                .create_compute_pipelines(
                    vk::PipelineCache::null(),
                    std::slice::from_ref(&pipeline_create_info),
                    None,
                )
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let pipeline = pipelines[0];
            let _pipeline_guard = VulkanPipelineGuard {
                device,
                handle: pipeline,
            };

            let d_pool_sizes = [vk::DescriptorPoolSize::builder()
                .ty(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(2)
                .build()];
            let d_pool_info = vk::DescriptorPoolCreateInfo::builder()
                .max_sets(1)
                .pool_sizes(&d_pool_sizes)
                .build();
            let d_pool = device
                .create_descriptor_pool(&d_pool_info, None)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let _d_pool_guard = VulkanDescriptorPoolGuard {
                device,
                handle: d_pool,
            };

            let d_set_alloc_info = vk::DescriptorSetAllocateInfo::builder()
                .descriptor_pool(d_pool)
                .set_layouts(std::slice::from_ref(&d_set_layout))
                .build();
            let d_sets = device
                .allocate_descriptor_sets(&d_set_alloc_info)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let d_set = d_sets[0];

            let in_buf_info = [vk::DescriptorBufferInfo::builder()
                .buffer(in_buf_guard.buffer)
                .offset(0)
                .range(input_size)
                .build()];
            let out_buf_info = [vk::DescriptorBufferInfo::builder()
                .buffer(out_buf_guard.buffer)
                .offset(0)
                .range(output_size)
                .build()];
            let writes = [
                vk::WriteDescriptorSet::builder()
                    .dst_set(d_set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&in_buf_info)
                    .build(),
                vk::WriteDescriptorSet::builder()
                    .dst_set(d_set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&out_buf_info)
                    .build(),
            ];
            device.update_descriptor_sets(&writes, &[]);

            // 4. Dispatch with RAII guards
            let cmd_pool_info = vk::CommandPoolCreateInfo::builder()
                .queue_family_index(q_index)
                .build();
            let cmd_pool = device
                .create_command_pool(&cmd_pool_info, None)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let _cmd_pool_guard = VulkanCommandPoolGuard {
                device,
                handle: cmd_pool,
            };

            let cmd_buf_alloc_info = vk::CommandBufferAllocateInfo::builder()
                .command_pool(cmd_pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1)
                .build();
            let cmd_bufs = device
                .allocate_command_buffers(&cmd_buf_alloc_info)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let cmd_buf = cmd_bufs[0];

            let begin_info = vk::CommandBufferBeginInfo::builder()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)
                .build();
            device
                .begin_command_buffer(cmd_buf, &begin_info)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            device.cmd_bind_pipeline(cmd_buf, vk::PipelineBindPoint::COMPUTE, pipeline);
            device.cmd_bind_descriptor_sets(
                cmd_buf,
                vk::PipelineBindPoint::COMPUTE,
                pipeline_layout,
                0,
                std::slice::from_ref(&d_set),
                &[],
            );
            let total_records = classes.len() as u32;
            device.cmd_push_constants(
                cmd_buf,
                pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                std::slice::from_raw_parts(&total_records as *const u32 as *const u8, 4),
            );
            device.cmd_dispatch(cmd_buf, (total_records + 63) / 64, 1, 1);
            device
                .end_command_buffer(cmd_buf)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;

            let fence_info = vk::FenceCreateInfo::builder().build();
            let fence = device
                .create_fence(&fence_info, None)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            let _fence_guard = VulkanFenceGuard {
                device,
                handle: fence,
            };

            let submit_info = vk::SubmitInfo::builder()
                .command_buffers(std::slice::from_ref(&cmd_buf))
                .build();
            device
                .queue_submit(queue, std::slice::from_ref(&submit_info), fence)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;
            device
                .wait_for_fences(std::slice::from_ref(&fence), true, u64::MAX)
                .map_err(|_| KairoAccelError::VulkanDispatchFailed)?;

            // 5. Readback
            let mut result_counters = [0u32; 8];
            let out_ptr = device
                .map_memory(
                    out_buf_guard.memory,
                    0,
                    output_size,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|_| KairoAccelError::VulkanReadbackFailed)?;
            std::ptr::copy_nonoverlapping(out_ptr as *const u32, result_counters.as_mut_ptr(), 8);
            device.unmap_memory(out_buf_guard.memory);

            // Resources are automatically destroyed by guards here
            Ok(KairoBatchCounterResult {
                record_count: result_counters[0] as usize,
                accepted_count: result_counters[1] as usize,
                fail_closed_count: result_counters[2] as usize,
                quarantine_count: result_counters[3] as usize,
                intake_error_count: result_counters[4] as usize,
                batch_error_count: result_counters[5] as usize,
                skipped_count: result_counters[6] as usize,
            })
        }
    }

    #[cfg(feature = "accel-vulkan")]
    fn create_buffer_guard(
        &self,
        size: u64,
        usage: vk::BufferUsageFlags,
        properties: vk::MemoryPropertyFlags,
    ) -> Result<VulkanBufferGuard<'_>, KairoAccelError> {
        let device = self
            .device
            .as_ref()
            .ok_or(KairoAccelError::VulkanUnavailable)?;
        let instance = self
            .instance
            .as_ref()
            .ok_or(KairoAccelError::VulkanUnavailable)?;
        let pdevice = self
            .physical_device
            .ok_or(KairoAccelError::VulkanUnavailable)?;

        unsafe {
            let buffer_info = vk::BufferCreateInfo::builder()
                .size(size)
                .usage(usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .build();
            let buffer = device
                .create_buffer(&buffer_info, None)
                .map_err(|_| KairoAccelError::VulkanProbeFailed)?;

            let mem_reqs = device.get_buffer_memory_requirements(buffer);
            let mem_props = instance.get_physical_device_memory_properties(pdevice);

            let mem_type_index =
                match mem_props
                    .memory_types
                    .iter()
                    .enumerate()
                    .position(|(i, t)| {
                        (mem_reqs.memory_type_bits & (1 << i)) != 0
                            && t.property_flags.contains(properties)
                    }) {
                    Some(idx) => idx as u32,
                    None => {
                        device.destroy_buffer(buffer, None);
                        return Err(KairoAccelError::VulkanProbeFailed);
                    }
                };

            let alloc_info = vk::MemoryAllocateInfo::builder()
                .allocation_size(mem_reqs.size)
                .memory_type_index(mem_type_index)
                .build();
            let memory = match device.allocate_memory(&alloc_info, None) {
                Ok(mem) => mem,
                Err(_) => {
                    device.destroy_buffer(buffer, None);
                    return Err(KairoAccelError::VulkanProbeFailed);
                }
            };

            if let Err(_) = device.bind_buffer_memory(buffer, memory, 0) {
                device.free_memory(memory, None);
                device.destroy_buffer(buffer, None);
                return Err(KairoAccelError::VulkanProbeFailed);
            }

            Ok(VulkanBufferGuard {
                device,
                buffer,
                memory,
            })
        }
    }
}

// RAII Guards for temporary Vulkan resources
#[cfg(feature = "accel-vulkan")]
struct VulkanBufferGuard<'a> {
    device: &'a Device,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanBufferGuard<'a> {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_buffer(self.buffer, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

#[cfg(feature = "accel-vulkan")]
struct VulkanShaderModuleGuard<'a> {
    device: &'a Device,
    handle: vk::ShaderModule,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanShaderModuleGuard<'a> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_shader_module(self.handle, None) };
    }
}

#[cfg(feature = "accel-vulkan")]
struct VulkanDescriptorSetLayoutGuard<'a> {
    device: &'a Device,
    handle: vk::DescriptorSetLayout,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanDescriptorSetLayoutGuard<'a> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_descriptor_set_layout(self.handle, None) };
    }
}

#[cfg(feature = "accel-vulkan")]
struct VulkanPipelineLayoutGuard<'a> {
    device: &'a Device,
    handle: vk::PipelineLayout,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanPipelineLayoutGuard<'a> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_pipeline_layout(self.handle, None) };
    }
}

#[cfg(feature = "accel-vulkan")]
struct VulkanPipelineGuard<'a> {
    device: &'a Device,
    handle: vk::Pipeline,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanPipelineGuard<'a> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_pipeline(self.handle, None) };
    }
}

#[cfg(feature = "accel-vulkan")]
struct VulkanDescriptorPoolGuard<'a> {
    device: &'a Device,
    handle: vk::DescriptorPool,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanDescriptorPoolGuard<'a> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_descriptor_pool(self.handle, None) };
    }
}

#[cfg(feature = "accel-vulkan")]
struct VulkanCommandPoolGuard<'a> {
    device: &'a Device,
    handle: vk::CommandPool,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanCommandPoolGuard<'a> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_command_pool(self.handle, None) };
    }
}

#[cfg(feature = "accel-vulkan")]
struct VulkanFenceGuard<'a> {
    device: &'a Device,
    handle: vk::Fence,
}

#[cfg(feature = "accel-vulkan")]
impl<'a> Drop for VulkanFenceGuard<'a> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_fence(self.handle, None) };
    }
}

impl Drop for KairoVulkanAccelRuntime {
    fn drop(&mut self) {
        #[cfg(feature = "accel-vulkan")]
        {
            if let Some(device) = self.device.take() {
                unsafe { device.destroy_device(None) };
            }
            if let Some(instance) = self.instance.take() {
                unsafe { instance.destroy_instance(None) };
            }
        }
    }
}

impl KairoAccelBackendRuntime for KairoVulkanAccelRuntime {
    fn capability(&self) -> KairoAccelCapability {
        KairoAccelCapability {
            backend: KairoAccelBackend::Vulkan,
            available: self.available,
            deterministic: false,
            device_name: self.device_name.clone(),
            vendor_id: self.vendor_id,
            device_id: self.device_id,
            api_version: self.api_version,
            reason: Some(self.reason.clone()),
        }
    }

    fn supports(&self, workload: &KairoAccelWorkloadDescriptor) -> bool {
        self.available
            && (workload.workload_kind == KairoAccelWorkloadKind::MythosBatchCounters
                || workload.workload_kind == KairoAccelWorkloadKind::BatchDiagnosticsCounters)
            && !workload.requires_bit_exact
    }

    fn backend(&self) -> KairoAccelBackend {
        KairoAccelBackend::Vulkan
    }
}

impl KairoBatchComputeBackend for KairoVulkanAccelRuntime {
    fn aggregate_record_classes(
        &self,
        classes: &[u32],
    ) -> Result<KairoBatchCounterResult, KairoAccelError> {
        #[cfg(feature = "accel-vulkan")]
        {
            self.aggregate_record_classes(classes)
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            let _ = classes;
            Err(KairoAccelError::VulkanUnavailable)
        }
    }
}
