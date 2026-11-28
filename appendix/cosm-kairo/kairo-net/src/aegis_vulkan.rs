use kairo_core::{
    KairoAegisGpuBatchResult, KairoAegisGpuBatchSummary, KairoAegisGpuDecisionMask,
    KairoAegisGpuFrameDescriptor, AEGIS_GPU_MASK_ALLOW_CANDIDATE, AEGIS_GPU_MASK_CLOSE_CONNECTION,
    AEGIS_GPU_MASK_DROP_DATAGRAM, AEGIS_GPU_MASK_FAIL_CLOSED, AEGIS_GPU_MASK_FIXTURE_HIT,
    AEGIS_GPU_MASK_MALFORMED, AEGIS_GPU_MASK_NO_RESPONSE, AEGIS_GPU_MASK_OVERLOAD,
    AEGIS_GPU_MASK_REPLAY, AEGIS_GPU_MASK_SEQUENCE_ANOMALY, AEGIS_GPU_MASK_UNKNOWN,
};
use std::fmt;

#[cfg(feature = "accel-vulkan")]
use ash::{vk, Device, Entry, Instance};

#[derive(Debug, thiserror::Error)]
pub enum KairoAegisAccelError {
    #[error("Vulkan is unavailable or disabled")]
    VulkanUnavailable,
    #[error("Invalid result returned from GPU")]
    AccelResultInvalid,
    #[error("GPU execution failed: {0}")]
    ExecutionFailed(String),
}

#[cfg(feature = "accel-vulkan")]
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
struct KairoAegisGpuBatchSummaryRaw {
    allow_candidate: u32,
    no_response: u32,
    close_connection: u32,
    drop_datagram: u32,
    fail_closed: u32,
    malformed: u32,
    replay: u32,
    sequence: u32,
    fixture_hit: u32,
    overload: u32,
    unknown: u32,
}

#[cfg(feature = "accel-vulkan")]
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
struct KairoAegisGpuFrameDescriptorRaw {
    source_hash_low: u32,
    source_hash_high: u32,
    route_hash: u32,
    session_hash: u32,
    protocol: u32,
    declared_len: u32,
    actual_len: u32,
    flags: u32,
    sequence_low: u32,
    sequence_high: u32,
    timestamp_bucket_low: u32,
    timestamp_bucket_high: u32,
    fixture_mask_low: u32,
    fixture_mask_high: u32,
    payload_class: u32,
    reserved: u32,
}

#[cfg(feature = "accel-vulkan")]
impl From<&KairoAegisGpuFrameDescriptor> for KairoAegisGpuFrameDescriptorRaw {
    fn from(value: &KairoAegisGpuFrameDescriptor) -> Self {
        Self {
            source_hash_low: value.source_hash as u32,
            source_hash_high: (value.source_hash >> 32) as u32,
            route_hash: value.route_hash as u32,
            session_hash: value.session_hash as u32,
            protocol: value.protocol,
            declared_len: value.declared_len,
            actual_len: value.actual_len,
            flags: value.flags,
            sequence_low: value.sequence as u32,
            sequence_high: (value.sequence >> 32) as u32,
            timestamp_bucket_low: value.timestamp_bucket as u32,
            timestamp_bucket_high: (value.timestamp_bucket >> 32) as u32,
            fixture_mask_low: value.fixture_mask as u32,
            fixture_mask_high: (value.fixture_mask >> 32) as u32,
            payload_class: value.payload_class,
            reserved: value.reserved,
        }
    }
}

#[cfg(feature = "accel-vulkan")]
impl From<KairoAegisGpuBatchSummaryRaw> for KairoAegisGpuBatchSummary {
    fn from(value: KairoAegisGpuBatchSummaryRaw) -> Self {
        Self {
            allow_candidate: value.allow_candidate as u64,
            no_response: value.no_response as u64,
            close_connection: value.close_connection as u64,
            drop_datagram: value.drop_datagram as u64,
            fail_closed: value.fail_closed as u64,
            malformed: value.malformed as u64,
            replay: value.replay as u64,
            sequence: value.sequence as u64,
            fixture_hit: value.fixture_hit as u64,
            overload: value.overload as u64,
            unknown: value.unknown as u64,
        }
    }
}

pub struct KairoAegisVulkanRuntime {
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
    #[cfg(feature = "accel-vulkan")]
    queue_family_index: Option<u32>,
}

impl fmt::Debug for KairoAegisVulkanRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KairoAegisVulkanRuntime")
            .field("available", &self.is_available())
            .finish()
    }
}

impl Default for KairoAegisVulkanRuntime {
    fn default() -> Self {
        Self::unavailable()
    }
}

impl KairoAegisVulkanRuntime {
    pub fn is_available(&self) -> bool {
        #[cfg(feature = "accel-vulkan")]
        {
            self.device.is_some()
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            false
        }
    }

    pub fn unavailable() -> Self {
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
            #[cfg(feature = "accel-vulkan")]
            queue_family_index: None,
        }
    }

    pub fn new(_force_vulkan: bool) -> Self {
        #[cfg(feature = "accel-vulkan")]
        {
            if std::env::var("KAIRO_VULKAN_DISABLE").is_ok() {
                return Self::unavailable();
            }

            let entry = match unsafe { Entry::load() } {
                Ok(entry) => entry,
                Err(_) => return Self::unavailable(),
            };

            let app_info = vk::ApplicationInfo::builder()
                .api_version(vk::API_VERSION_1_0)
                .build();
            let create_info = vk::InstanceCreateInfo::builder()
                .application_info(&app_info)
                .build();
            let instance = match unsafe { entry.create_instance(&create_info, None) } {
                Ok(instance) => instance,
                Err(_) => return Self::unavailable(),
            };

            let pdevices = match unsafe { instance.enumerate_physical_devices() } {
                Ok(pdevices) => pdevices,
                Err(_) => {
                    unsafe { instance.destroy_instance(None) };
                    return Self::unavailable();
                }
            };

            for pdevice in pdevices {
                let queue_props =
                    unsafe { instance.get_physical_device_queue_family_properties(pdevice) };
                if let Some((q_index, _)) = queue_props
                    .iter()
                    .enumerate()
                    .find(|(_, props)| props.queue_flags.contains(vk::QueueFlags::COMPUTE))
                {
                    let queue_priorities = [1.0];
                    let queue_create_info = vk::DeviceQueueCreateInfo::builder()
                        .queue_family_index(q_index as u32)
                        .queue_priorities(&queue_priorities)
                        .build();
                    let device_create_info = vk::DeviceCreateInfo::builder()
                        .queue_create_infos(std::slice::from_ref(&queue_create_info))
                        .build();
                    let device =
                        match unsafe { instance.create_device(pdevice, &device_create_info, None) }
                        {
                            Ok(device) => device,
                            Err(_) => continue,
                        };
                    let queue = unsafe { device.get_device_queue(q_index as u32, 0) };

                    return Self {
                        _entry: Some(entry),
                        instance: Some(instance),
                        device: Some(device),
                        physical_device: Some(pdevice),
                        queue: Some(queue),
                        queue_family_index: Some(q_index as u32),
                    };
                }
            }

            unsafe { instance.destroy_instance(None) };
            Self::unavailable()
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            Self::unavailable()
        }
    }

    #[cfg(feature = "accel-vulkan")]
    pub fn device_ref(&self) -> Result<&Device, KairoAegisAccelError> {
        #[cfg(feature = "accel-vulkan")]
        {
            self.device
                .as_ref()
                .ok_or(KairoAegisAccelError::VulkanUnavailable)
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            Err(KairoAegisAccelError::VulkanUnavailable)
        }
    }

    #[cfg(feature = "accel-vulkan")]
    pub fn instance_ref(&self) -> Result<&Instance, KairoAegisAccelError> {
        #[cfg(feature = "accel-vulkan")]
        {
            self.instance
                .as_ref()
                .ok_or(KairoAegisAccelError::VulkanUnavailable)
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            Err(KairoAegisAccelError::VulkanUnavailable)
        }
    }

    #[cfg(feature = "accel-vulkan")]
    pub fn queue_ref(&self) -> Result<vk::Queue, KairoAegisAccelError> {
        #[cfg(feature = "accel-vulkan")]
        {
            self.queue.ok_or(KairoAegisAccelError::VulkanUnavailable)
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            Err(KairoAegisAccelError::VulkanUnavailable)
        }
    }

    #[cfg(feature = "accel-vulkan")]
    pub fn queue_family_index_value(&self) -> Result<u32, KairoAegisAccelError> {
        #[cfg(feature = "accel-vulkan")]
        {
            self.queue_family_index
                .ok_or(KairoAegisAccelError::VulkanUnavailable)
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            Err(KairoAegisAccelError::VulkanUnavailable)
        }
    }

    pub async fn classify_aegis_batch(
        &self,
        descriptors: &[KairoAegisGpuFrameDescriptor],
    ) -> Result<KairoAegisGpuBatchResult, KairoAegisAccelError> {
        if descriptors.is_empty() {
            return Ok(KairoAegisGpuBatchResult {
                masks: Vec::new(),
                summary: KairoAegisGpuBatchSummary::default(),
            });
        }

        #[cfg(feature = "accel-vulkan")]
        {
            if !self.is_available() {
                return Err(KairoAegisAccelError::VulkanUnavailable);
            }
            self.dispatch_vulkan_batch(descriptors).await
        }
        #[cfg(not(feature = "accel-vulkan"))]
        {
            Err(KairoAegisAccelError::VulkanUnavailable)
        }
    }

    #[cfg(feature = "accel-vulkan")]
    async fn dispatch_vulkan_batch(
        &self,
        descriptors: &[KairoAegisGpuFrameDescriptor],
    ) -> Result<KairoAegisGpuBatchResult, KairoAegisAccelError> {
        let device = self.device_ref()?;
        let queue = self.queue_ref()?;
        let queue_family_index = self.queue_family_index_value()?;

        let spv_words = self.load_silent_drop_spv()?;

        unsafe {
            let raw_descriptors: Vec<KairoAegisGpuFrameDescriptorRaw> = descriptors
                .iter()
                .map(KairoAegisGpuFrameDescriptorRaw::from)
                .collect();
            let input_size = (std::mem::size_of::<KairoAegisGpuFrameDescriptorRaw>()
                * raw_descriptors.len()) as u64;
            let output_size =
                (std::mem::size_of::<KairoAegisGpuDecisionMask>() * descriptors.len()) as u64;
            let summary_size = std::mem::size_of::<KairoAegisGpuBatchSummaryRaw>() as u64;

            let input_guard = self.create_buffer_guard(
                input_size,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            let output_guard = self.create_buffer_guard(
                output_size,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            let summary_guard = self.create_buffer_guard(
                summary_size,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;

            self.map_and_copy_input(device, &input_guard, &raw_descriptors, input_size)?;
            self.zero_buffer(device, &output_guard, output_size)?;
            self.zero_buffer(device, &summary_guard, summary_size)?;

            let shader_module = {
                let shader_info = vk::ShaderModuleCreateInfo::builder()
                    .code(&spv_words)
                    .build();
                match device.create_shader_module(&shader_info, None) {
                    Ok(shader_module) => shader_module,
                    Err(_) => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to create shader module".into(),
                        ))
                    }
                }
            };
            let _shader_guard = VulkanShaderModuleGuard {
                device,
                handle: shader_module,
            };

            let set_layout = {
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
                let set_layout_info = vk::DescriptorSetLayoutCreateInfo::builder()
                    .bindings(&bindings)
                    .build();
                match device.create_descriptor_set_layout(&set_layout_info, None) {
                    Ok(layout) => layout,
                    Err(_) => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to create descriptor set layout".into(),
                        ))
                    }
                }
            };
            let _set_layout_guard = VulkanDescriptorSetLayoutGuard {
                device,
                handle: set_layout,
            };

            let pipeline_layout = {
                let pipeline_layout_info = vk::PipelineLayoutCreateInfo::builder()
                    .set_layouts(std::slice::from_ref(&set_layout))
                    .build();
                match device.create_pipeline_layout(&pipeline_layout_info, None) {
                    Ok(layout) => layout,
                    Err(_) => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to create pipeline layout".into(),
                        ))
                    }
                }
            };
            let _pipeline_layout_guard = VulkanPipelineLayoutGuard {
                device,
                handle: pipeline_layout,
            };

            let entry_point = std::ffi::CStr::from_bytes_with_nul(b"main\0").map_err(|_| {
                KairoAegisAccelError::ExecutionFailed("invalid shader entry point".into())
            })?;
            let pipeline = {
                let stage_info = vk::PipelineShaderStageCreateInfo::builder()
                    .stage(vk::ShaderStageFlags::COMPUTE)
                    .module(shader_module)
                    .name(entry_point)
                    .build();
                let pipeline_info = vk::ComputePipelineCreateInfo::builder()
                    .stage(stage_info)
                    .layout(pipeline_layout)
                    .build();
                match device.create_compute_pipelines(
                    vk::PipelineCache::null(),
                    std::slice::from_ref(&pipeline_info),
                    None,
                ) {
                    Ok(mut pipelines) => pipelines.remove(0),
                    Err(_) => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to create compute pipeline".into(),
                        ))
                    }
                }
            };
            let _pipeline_guard = VulkanPipelineGuard {
                device,
                handle: pipeline,
            };

            let descriptor_pool = {
                let pool_sizes = [vk::DescriptorPoolSize::builder()
                    .ty(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(3)
                    .build()];
                let pool_info = vk::DescriptorPoolCreateInfo::builder()
                    .max_sets(1)
                    .pool_sizes(&pool_sizes)
                    .build();
                match device.create_descriptor_pool(&pool_info, None) {
                    Ok(pool) => pool,
                    Err(_) => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to create descriptor pool".into(),
                        ))
                    }
                }
            };
            let _descriptor_pool_guard = VulkanDescriptorPoolGuard {
                device,
                handle: descriptor_pool,
            };

            let descriptor_set = {
                let alloc_info = vk::DescriptorSetAllocateInfo::builder()
                    .descriptor_pool(descriptor_pool)
                    .set_layouts(std::slice::from_ref(&set_layout))
                    .build();
                match device.allocate_descriptor_sets(&alloc_info) {
                    Ok(sets) if !sets.is_empty() => sets[0],
                    _ => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to allocate descriptor set".into(),
                        ))
                    }
                }
            };

            let input_info = [vk::DescriptorBufferInfo::builder()
                .buffer(input_guard.buffer)
                .offset(0)
                .range(input_size)
                .build()];
            let output_info = [vk::DescriptorBufferInfo::builder()
                .buffer(output_guard.buffer)
                .offset(0)
                .range(output_size)
                .build()];
            let summary_info = [vk::DescriptorBufferInfo::builder()
                .buffer(summary_guard.buffer)
                .offset(0)
                .range(summary_size)
                .build()];
            let descriptor_writes = [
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
                vk::WriteDescriptorSet::builder()
                    .dst_set(descriptor_set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&summary_info)
                    .build(),
            ];
            device.update_descriptor_sets(&descriptor_writes, &[]);

            let command_pool = {
                let pool_info = vk::CommandPoolCreateInfo::builder()
                    .queue_family_index(queue_family_index)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
                    .build();
                match device.create_command_pool(&pool_info, None) {
                    Ok(pool) => pool,
                    Err(_) => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to create command pool".into(),
                        ))
                    }
                }
            };
            let _command_pool_guard = VulkanCommandPoolGuard {
                device,
                handle: command_pool,
            };

            let command_buffer = {
                let alloc_info = vk::CommandBufferAllocateInfo::builder()
                    .command_pool(command_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1)
                    .build();
                match device.allocate_command_buffers(&alloc_info) {
                    Ok(buffers) if !buffers.is_empty() => buffers[0],
                    _ => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to allocate command buffer".into(),
                        ))
                    }
                }
            };

            let begin_info = vk::CommandBufferBeginInfo::builder()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)
                .build();
            if device
                .begin_command_buffer(command_buffer, &begin_info)
                .is_err()
            {
                return Err(KairoAegisAccelError::ExecutionFailed(
                    "failed to begin command buffer".into(),
                ));
            }

            device.cmd_bind_pipeline(command_buffer, vk::PipelineBindPoint::COMPUTE, pipeline);
            device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                pipeline_layout,
                0,
                std::slice::from_ref(&descriptor_set),
                &[],
            );

            let workgroup_count = ((descriptors.len() as u32) + 63) / 64;
            device.cmd_dispatch(command_buffer, workgroup_count, 1, 1);

            if device.end_command_buffer(command_buffer).is_err() {
                return Err(KairoAegisAccelError::ExecutionFailed(
                    "failed to end command buffer".into(),
                ));
            }

            let fence = {
                let fence_info = vk::FenceCreateInfo::builder().build();
                match device.create_fence(&fence_info, None) {
                    Ok(fence) => fence,
                    Err(_) => {
                        return Err(KairoAegisAccelError::ExecutionFailed(
                            "failed to create fence".into(),
                        ))
                    }
                }
            };
            let _fence_guard = VulkanFenceGuard {
                device,
                handle: fence,
            };

            let submit_info = vk::SubmitInfo::builder()
                .command_buffers(std::slice::from_ref(&command_buffer))
                .build();
            if device
                .queue_submit(queue, std::slice::from_ref(&submit_info), fence)
                .is_err()
            {
                return Err(KairoAegisAccelError::ExecutionFailed(
                    "queue submit failed".into(),
                ));
            }

            const FENCE_TIMEOUT_NS: u64 = 30_000_000_000;
            match device.wait_for_fences(std::slice::from_ref(&fence), true, FENCE_TIMEOUT_NS) {
                Ok(()) => {}
                Err(_) => {
                    return Err(KairoAegisAccelError::ExecutionFailed(
                        "fence wait timed out or failed".into(),
                    ))
                }
            }

            let masks = self.readback_masks(device, &output_guard, descriptors.len())?;
            let summary = self.readback_summary(device, &summary_guard)?;
            let result = KairoAegisGpuBatchResult { masks, summary };
            validate_aegis_batch_result(descriptors, &result)?;

            Ok(result)
        }
    }

    #[cfg(feature = "accel-vulkan")]
    fn load_silent_drop_spv(&self) -> Result<Vec<u32>, KairoAegisAccelError> {
        let mut spv_path = std::path::PathBuf::from(env!("OUT_DIR"));
        spv_path.push("aegis_silent_drop.spv");

        let bytes = std::fs::read(&spv_path).map_err(|_| {
            KairoAegisAccelError::ExecutionFailed(format!(
                "missing shader artifact: {}",
                spv_path.display()
            ))
        })?;

        if bytes.len() % 4 != 0 {
            return Err(KairoAegisAccelError::ExecutionFailed(format!(
                "invalid shader artifact size: {}",
                spv_path.display()
            )));
        }

        let mut words = Vec::with_capacity(bytes.len() / 4);
        for chunk in bytes.chunks_exact(4) {
            words.push(u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(words)
    }

    #[cfg(feature = "accel-vulkan")]
    fn create_buffer_guard(
        &self,
        size: u64,
        usage: vk::BufferUsageFlags,
        properties: vk::MemoryPropertyFlags,
    ) -> Result<VulkanBufferGuard<'_>, KairoAegisAccelError> {
        let device = self.device_ref()?;
        let instance = self.instance_ref()?;
        let pdevice = self
            .physical_device
            .ok_or(KairoAegisAccelError::VulkanUnavailable)?;

        unsafe {
            let buffer_info = vk::BufferCreateInfo::builder()
                .size(size)
                .usage(usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .build();
            let buffer = device.create_buffer(&buffer_info, None).map_err(|_| {
                KairoAegisAccelError::ExecutionFailed("buffer create failed".into())
            })?;

            let mem_reqs = device.get_buffer_memory_requirements(buffer);
            let mem_props = instance.get_physical_device_memory_properties(pdevice);
            let mem_type_index = mem_props
                .memory_types
                .iter()
                .enumerate()
                .position(|(index, memory_type)| {
                    (mem_reqs.memory_type_bits & (1 << index)) != 0
                        && memory_type.property_flags.contains(properties)
                })
                .map(|index| index as u32)
                .ok_or_else(|| {
                    device.destroy_buffer(buffer, None);
                    KairoAegisAccelError::ExecutionFailed("no compatible memory type".into())
                })?;

            let alloc_info = vk::MemoryAllocateInfo::builder()
                .allocation_size(mem_reqs.size)
                .memory_type_index(mem_type_index)
                .build();
            let memory = match device.allocate_memory(&alloc_info, None) {
                Ok(memory) => memory,
                Err(_) => {
                    device.destroy_buffer(buffer, None);
                    return Err(KairoAegisAccelError::ExecutionFailed(
                        "buffer memory allocation failed".into(),
                    ));
                }
            };

            if device.bind_buffer_memory(buffer, memory, 0).is_err() {
                device.free_memory(memory, None);
                device.destroy_buffer(buffer, None);
                return Err(KairoAegisAccelError::ExecutionFailed(
                    "buffer bind failed".into(),
                ));
            }

            Ok(VulkanBufferGuard {
                device,
                buffer,
                memory,
            })
        }
    }

    #[cfg(feature = "accel-vulkan")]
    fn map_and_copy_input(
        &self,
        device: &Device,
        input_guard: &VulkanBufferGuard<'_>,
        descriptors: &[KairoAegisGpuFrameDescriptorRaw],
        input_size: u64,
    ) -> Result<(), KairoAegisAccelError> {
        unsafe {
            let mapped = device
                .map_memory(
                    input_guard.memory,
                    0,
                    input_size,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|_| KairoAegisAccelError::ExecutionFailed("input map failed".into()))?;
            std::ptr::copy_nonoverlapping(
                descriptors.as_ptr() as *const u8,
                mapped as *mut u8,
                input_size as usize,
            );
            device.unmap_memory(input_guard.memory);
        }
        Ok(())
    }

    #[cfg(feature = "accel-vulkan")]
    fn zero_buffer(
        &self,
        device: &Device,
        guard: &VulkanBufferGuard<'_>,
        size: u64,
    ) -> Result<(), KairoAegisAccelError> {
        unsafe {
            let mapped = device
                .map_memory(guard.memory, 0, size, vk::MemoryMapFlags::empty())
                .map_err(|_| KairoAegisAccelError::ExecutionFailed("buffer map failed".into()))?;
            std::ptr::write_bytes(mapped as *mut u8, 0, size as usize);
            device.unmap_memory(guard.memory);
        }
        Ok(())
    }

    #[cfg(feature = "accel-vulkan")]
    fn readback_masks(
        &self,
        device: &Device,
        guard: &VulkanBufferGuard<'_>,
        count: usize,
    ) -> Result<Vec<KairoAegisGpuDecisionMask>, KairoAegisAccelError> {
        let size = std::mem::size_of::<KairoAegisGpuDecisionMask>() * count;
        let mut masks = vec![
            KairoAegisGpuDecisionMask {
                mask: 0,
                reserved: 0
            };
            count
        ];
        unsafe {
            let mapped = device
                .map_memory(guard.memory, 0, size as u64, vk::MemoryMapFlags::empty())
                .map_err(|_| {
                    KairoAegisAccelError::ExecutionFailed("mask readback failed".into())
                })?;
            std::ptr::copy_nonoverlapping(mapped as *const u8, masks.as_mut_ptr() as *mut u8, size);
            device.unmap_memory(guard.memory);
        }
        Ok(masks)
    }

    #[cfg(feature = "accel-vulkan")]
    fn readback_summary(
        &self,
        device: &Device,
        guard: &VulkanBufferGuard<'_>,
    ) -> Result<KairoAegisGpuBatchSummary, KairoAegisAccelError> {
        let size = std::mem::size_of::<KairoAegisGpuBatchSummaryRaw>();
        let mut raw = KairoAegisGpuBatchSummaryRaw::default();
        unsafe {
            let mapped = device
                .map_memory(guard.memory, 0, size as u64, vk::MemoryMapFlags::empty())
                .map_err(|_| {
                    KairoAegisAccelError::ExecutionFailed("summary readback failed".into())
                })?;
            std::ptr::copy_nonoverlapping(
                mapped as *const u8,
                &mut raw as *mut KairoAegisGpuBatchSummaryRaw as *mut u8,
                size,
            );
            device.unmap_memory(guard.memory);
        }
        Ok(raw.into())
    }
}

pub(crate) fn classify_aegis_batch_cpu(
    descriptors: &[KairoAegisGpuFrameDescriptor],
) -> KairoAegisGpuBatchResult {
    let mut masks = Vec::with_capacity(descriptors.len());
    let mut summary = KairoAegisGpuBatchSummary::default();

    for descriptor in descriptors {
        let mut mask = 0u32;
        let mut allow = true;

        if descriptor.declared_len != descriptor.actual_len {
            mask |= AEGIS_GPU_MASK_NO_RESPONSE | AEGIS_GPU_MASK_MALFORMED;
            allow = false;
            summary.malformed += 1;
        }

        if descriptor.declared_len > 0 && (descriptor.flags & 3) != 3 {
            mask |= AEGIS_GPU_MASK_NO_RESPONSE | AEGIS_GPU_MASK_MALFORMED;
            allow = false;
            summary.malformed += 1;
        }

        if (descriptor.flags & 4) != 0 {
            mask |= AEGIS_GPU_MASK_FAIL_CLOSED | AEGIS_GPU_MASK_MALFORMED;
            allow = false;
            summary.fail_closed += 1;
            summary.malformed += 1;
        }

        if descriptor.fixture_mask != 0 {
            mask |= AEGIS_GPU_MASK_NO_RESPONSE | AEGIS_GPU_MASK_FIXTURE_HIT;
            allow = false;
            summary.fixture_hit += 1;
        }

        if (descriptor.flags & 8) != 0 {
            mask |= AEGIS_GPU_MASK_NO_RESPONSE | AEGIS_GPU_MASK_REPLAY;
            allow = false;
            summary.replay += 1;
        }

        if (descriptor.flags & 16) != 0 {
            mask |= AEGIS_GPU_MASK_NO_RESPONSE | AEGIS_GPU_MASK_SEQUENCE_ANOMALY;
            allow = false;
            summary.sequence += 1;
        }

        if (descriptor.flags & 32) != 0 {
            mask |= AEGIS_GPU_MASK_NO_RESPONSE | AEGIS_GPU_MASK_OVERLOAD;
            allow = false;
            summary.overload += 1;
        }

        if !allow {
            if descriptor.protocol == 1 {
                mask |= AEGIS_GPU_MASK_CLOSE_CONNECTION;
                summary.close_connection += 1;
            } else if descriptor.protocol == 2 {
                mask |= AEGIS_GPU_MASK_DROP_DATAGRAM;
                summary.drop_datagram += 1;
            }
            if (mask & AEGIS_GPU_MASK_NO_RESPONSE) != 0 {
                summary.no_response += 1;
            }
        } else {
            mask |= AEGIS_GPU_MASK_ALLOW_CANDIDATE;
            summary.allow_candidate += 1;
        }

        masks.push(KairoAegisGpuDecisionMask { mask, reserved: 0 });
    }

    KairoAegisGpuBatchResult { masks, summary }
}

pub(crate) fn validate_aegis_batch_result(
    descriptors: &[KairoAegisGpuFrameDescriptor],
    result: &KairoAegisGpuBatchResult,
) -> Result<(), KairoAegisAccelError> {
    if result.masks.len() != descriptors.len() {
        return Err(KairoAegisAccelError::AccelResultInvalid);
    }

    let mut summary = KairoAegisGpuBatchSummary::default();
    for mask in &result.masks {
        let bits = mask.mask;
        let allow = (bits & AEGIS_GPU_MASK_ALLOW_CANDIDATE) != 0;
        let hostile =
            (bits & AEGIS_GPU_MASK_NO_RESPONSE) != 0 || (bits & AEGIS_GPU_MASK_FAIL_CLOSED) != 0;
        if allow && hostile {
            return Err(KairoAegisAccelError::AccelResultInvalid);
        }

        if allow {
            summary.allow_candidate += 1;
        }
        if (bits & AEGIS_GPU_MASK_NO_RESPONSE) != 0 {
            summary.no_response += 1;
        }
        if (bits & AEGIS_GPU_MASK_CLOSE_CONNECTION) != 0 {
            summary.close_connection += 1;
        }
        if (bits & AEGIS_GPU_MASK_DROP_DATAGRAM) != 0 {
            summary.drop_datagram += 1;
        }
        if (bits & AEGIS_GPU_MASK_FAIL_CLOSED) != 0 {
            summary.fail_closed += 1;
        }
        if (bits & AEGIS_GPU_MASK_MALFORMED) != 0 {
            summary.malformed += 1;
        }
        if (bits & AEGIS_GPU_MASK_REPLAY) != 0 {
            summary.replay += 1;
        }
        if (bits & AEGIS_GPU_MASK_SEQUENCE_ANOMALY) != 0 {
            summary.sequence += 1;
        }
        if (bits & AEGIS_GPU_MASK_FIXTURE_HIT) != 0 {
            summary.fixture_hit += 1;
        }
        if (bits & AEGIS_GPU_MASK_OVERLOAD) != 0 {
            summary.overload += 1;
        }
        if (bits & AEGIS_GPU_MASK_UNKNOWN) != 0 {
            summary.unknown += 1;
        }
    }

    if result.summary.allow_candidate != summary.allow_candidate
        || result.summary.no_response != summary.no_response
        || result.summary.close_connection != summary.close_connection
        || result.summary.drop_datagram != summary.drop_datagram
        || result.summary.fail_closed != summary.fail_closed
        || result.summary.malformed != summary.malformed
        || result.summary.replay != summary.replay
        || result.summary.sequence != summary.sequence
        || result.summary.fixture_hit != summary.fixture_hit
        || result.summary.overload != summary.overload
        || result.summary.unknown != summary.unknown
    {
        return Err(KairoAegisAccelError::AccelResultInvalid);
    }

    Ok(())
}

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
        unsafe {
            self.device.destroy_shader_module(self.handle, None);
        }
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
        unsafe {
            self.device.destroy_descriptor_set_layout(self.handle, None);
        }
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
        unsafe {
            self.device.destroy_pipeline_layout(self.handle, None);
        }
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
        unsafe {
            self.device.destroy_pipeline(self.handle, None);
        }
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
        unsafe {
            self.device.destroy_descriptor_pool(self.handle, None);
        }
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
        unsafe {
            self.device.destroy_command_pool(self.handle, None);
        }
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
        unsafe {
            self.device.destroy_fence(self.handle, None);
        }
    }
}
