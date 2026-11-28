#![allow(
    unsafe_code,
    clippy::too_many_lines,
    clippy::missing_errors_doc,
    clippy::manual_let_else,
    clippy::wildcard_imports,
    clippy::cast_possible_truncation,
    unused_imports,
    clippy::too_many_arguments,
    clippy::single_match_else,
    clippy::missing_panics_doc,
    clippy::manual_div_ceil,
    clippy::redundant_field_names
)]

use crate::cooperative_matrix_compute::{
    CooperativeMatrixPipelineState, CooperativeMatrixProperty, VulkanCooperativeMatrixCapabilities,
    VulkanCooperativeMatrixError,
};
use ash::vk;
use std::ffi::CString;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanPortableError {
    LoaderUnavailable,
    InstanceCreationFailed,
    NoComputeDevice,
    DeviceCreationFailed,
    BufferCreationFailed,
    MemoryTypeUnavailable,
    MemoryAllocationFailed,
    DescriptorCreationFailed,
    ShaderCreationFailed,
    PipelineCreationFailed,
    CommandRecordingFailed,
    QueueSubmissionFailed,
    FenceWaitFailed,
    MapFailed,
    SizeOverflow,
    UnsupportedLayout,
    InputLengthMismatch,
    OutputLengthMismatch,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VulkanRuntimeEventEvidence {
    pub dispatch_count: u64,
    pub submission_count: u64,
    pub fence_wait_count: u64,
    pub upload_count: u64,
    pub download_count: u64,
    pub bytes_uploaded: u64,
    pub bytes_downloaded: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuntimeEventCollector {
    evidence: VulkanRuntimeEventEvidence,
}

impl RuntimeEventCollector {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_upload(&mut self, bytes: u64) -> Result<(), VulkanPortableError> {
        self.evidence.upload_count = self
            .evidence
            .upload_count
            .checked_add(1)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        self.evidence.bytes_uploaded = self
            .evidence
            .bytes_uploaded
            .checked_add(bytes)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        Ok(())
    }

    pub fn record_dispatch(&mut self) -> Result<(), VulkanPortableError> {
        self.evidence.dispatch_count = self
            .evidence
            .dispatch_count
            .checked_add(1)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        Ok(())
    }

    pub fn record_submission(&mut self) -> Result<(), VulkanPortableError> {
        self.evidence.submission_count = self
            .evidence
            .submission_count
            .checked_add(1)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        Ok(())
    }

    pub fn record_fence_wait(&mut self) -> Result<(), VulkanPortableError> {
        self.evidence.fence_wait_count = self
            .evidence
            .fence_wait_count
            .checked_add(1)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        Ok(())
    }

    pub fn record_download(&mut self, bytes: u64) -> Result<(), VulkanPortableError> {
        self.evidence.download_count = self
            .evidence
            .download_count
            .checked_add(1)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        self.evidence.bytes_downloaded = self
            .evidence
            .bytes_downloaded
            .checked_add(bytes)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        Ok(())
    }

    #[must_use]
    pub fn finish(self) -> VulkanRuntimeEventEvidence {
        self.evidence
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanBufferPath {
    DeviceLocalWithStaging,
    HostVisibleCoherent,
    HostVisibleNonCoherent,
}

#[derive(Debug)]
pub struct PortableBufferSet {
    pub activation_buffer: vk::Buffer,
    pub weight_buffer: vk::Buffer,
    pub output_buffer: vk::Buffer,
    pub activation_alloc: Mutex<Option<gpu_allocator::vulkan::Allocation>>,
    pub weight_alloc: Mutex<Option<gpu_allocator::vulkan::Allocation>>,
    pub output_alloc: Mutex<Option<gpu_allocator::vulkan::Allocation>>,
    pub staging_activation: Option<(vk::Buffer, gpu_allocator::vulkan::Allocation)>,
    pub staging_weight: Option<(vk::Buffer, gpu_allocator::vulkan::Allocation)>,
    pub staging_output: Option<(vk::Buffer, gpu_allocator::vulkan::Allocation)>,
    pub activation_len: usize,
    pub weight_len: usize,
    pub output_len: usize,
    pub memory_path: VulkanBufferPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct VulkanSubgroupCapabilities {
    pub subgroup_size: u32,
    pub compute_stage_supported: bool,
    pub basic_supported: bool,
    pub arithmetic_supported: bool,
    pub shuffle_supported: bool,
    pub shuffle_relative_supported: bool,
    pub float16_supported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubgroupPipelineState {
    pub is_ready: bool,
    pub capabilities: VulkanSubgroupCapabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanSubgroupError {
    CapabilityUnavailable,
    UnsupportedSubgroupSize,
    Float16Unsupported,
    ShaderCreationFailed,
    PipelineCreationFailed,
    InitializationFailed,
    DescriptorCreationFailed,
    CommandRecordingFailed,
    QueueSubmissionFailed,
    FenceWaitFailed,
    InputLengthMismatch,
    OutputLengthMismatch,
    SizeOverflow,
    RequestValidationFailed,
}

pub struct PortableComputeRuntime {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub physical_device: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue_family_index: u32,
    pub compute_queue: vk::Queue,
    pub allocator: Mutex<Option<gpu_allocator::vulkan::Allocator>>,
    pub descriptor_set_layout: vk::DescriptorSetLayout,
    pub pipeline_layout: vk::PipelineLayout,
    pub pipeline: vk::Pipeline,
    pub dot_pipeline: vk::Pipeline,
    pub add_pipeline: vk::Pipeline,
    pub mul_pipeline: vk::Pipeline,
    pub scale_pipeline: vk::Pipeline,
    pub rmsnorm_pipeline: vk::Pipeline,
    pub matvec_pipeline: vk::Pipeline,
    pub subgroup_pipeline: Option<vk::Pipeline>,
    pub subgroup_capabilities: VulkanSubgroupCapabilities,
    pub subgroup_pipeline_state: SubgroupPipelineState,
    pub cooperative_pipeline: Option<vk::Pipeline>,
    pub cooperative_capabilities: VulkanCooperativeMatrixCapabilities,
    pub cooperative_pipeline_state: CooperativeMatrixPipelineState,
    pub descriptor_pool: vk::DescriptorPool,
    pub async_scheduler: std::sync::Mutex<crate::async_compute::AsyncScheduler>,
}

struct PartialRuntime {
    instance: Option<ash::Instance>,
    device: Option<ash::Device>,
    allocator: Option<gpu_allocator::vulkan::Allocator>,
    descriptor_set_layout: Option<vk::DescriptorSetLayout>,
    pipeline_layout: Option<vk::PipelineLayout>,
    pipeline: Option<vk::Pipeline>,
    dot_pipeline: Option<vk::Pipeline>,
    add_pipeline: Option<vk::Pipeline>,
    mul_pipeline: Option<vk::Pipeline>,
    scale_pipeline: Option<vk::Pipeline>,
    rmsnorm_pipeline: Option<vk::Pipeline>,
    matvec_pipeline: Option<vk::Pipeline>,
    subgroup_pipeline: Option<vk::Pipeline>,
    cooperative_pipeline: Option<vk::Pipeline>,
    command_pool: Option<vk::CommandPool>,
    descriptor_pool: Option<vk::DescriptorPool>,
    fence: Option<vk::Fence>,
}

impl Drop for PartialRuntime {
    fn drop(&mut self) {
        unsafe {
            if let Some(ref device) = self.device {
                if let Some(fence) = self.fence {
                    device.destroy_fence(fence, None);
                }
                if let Some(descriptor_pool) = self.descriptor_pool {
                    device.destroy_descriptor_pool(descriptor_pool, None);
                }
                if let Some(command_pool) = self.command_pool {
                    device.destroy_command_pool(command_pool, None);
                }
                if let Some(cooperative_pipeline) = self.cooperative_pipeline {
                    device.destroy_pipeline(cooperative_pipeline, None);
                }
                if let Some(subgroup_pipeline) = self.subgroup_pipeline {
                    device.destroy_pipeline(subgroup_pipeline, None);
                }
                if let Some(pipeline) = self.pipeline {
                    device.destroy_pipeline(pipeline, None);
                }
                if let Some(pipe) = self.dot_pipeline {
                    device.destroy_pipeline(pipe, None);
                }
                if let Some(pipe) = self.add_pipeline {
                    device.destroy_pipeline(pipe, None);
                }
                if let Some(pipe) = self.mul_pipeline {
                    device.destroy_pipeline(pipe, None);
                }
                if let Some(pipe) = self.scale_pipeline {
                    device.destroy_pipeline(pipe, None);
                }
                if let Some(pipe) = self.rmsnorm_pipeline {
                    device.destroy_pipeline(pipe, None);
                }
                if let Some(pipe) = self.matvec_pipeline {
                    device.destroy_pipeline(pipe, None);
                }
                if let Some(pipeline_layout) = self.pipeline_layout {
                    device.destroy_pipeline_layout(pipeline_layout, None);
                }
                if let Some(descriptor_set_layout) = self.descriptor_set_layout {
                    device.destroy_descriptor_set_layout(descriptor_set_layout, None);
                }
                self.allocator.take();
                device.destroy_device(None);
            }
            if let Some(instance) = self.instance.take() {
                instance.destroy_instance(None);
            }
        }
    }
}

impl PortableComputeRuntime {
    pub fn new() -> Result<Self, VulkanPortableError> {
        if option_env!("VULKAN_SHADERS_STUBBED").is_some() {
            return Err(VulkanPortableError::ShaderCreationFailed);
        }
        let entry =
            unsafe { ash::Entry::load() }.map_err(|_| VulkanPortableError::LoaderUnavailable)?;

        let app_name = CString::new("TUFF-Coder").unwrap();
        let app_info = vk::ApplicationInfo::default()
            .application_name(&app_name)
            .api_version(vk::API_VERSION_1_1);
        let create_info = vk::InstanceCreateInfo::default().application_info(&app_info);

        let instance = unsafe {
            entry
                .create_instance(&create_info, None)
                .map_err(|_| VulkanPortableError::InstanceCreationFailed)?
        };

        let mut partial = PartialRuntime {
            instance: Some(instance.clone()),
            device: None,
            allocator: None,
            descriptor_set_layout: None,
            pipeline_layout: None,
            pipeline: None,
            dot_pipeline: None,
            add_pipeline: None,
            mul_pipeline: None,
            scale_pipeline: None,
            rmsnorm_pipeline: None,
            matvec_pipeline: None,
            subgroup_pipeline: None,
            cooperative_pipeline: None,
            command_pool: None,
            descriptor_pool: None,
            fence: None,
        };

        let physical_devices = unsafe {
            instance
                .enumerate_physical_devices()
                .map_err(|_| VulkanPortableError::NoComputeDevice)?
        };

        let mut selected_device = None;
        let mut selected_queue_family = None;

        for p_device in physical_devices {
            let queue_families =
                unsafe { instance.get_physical_device_queue_family_properties(p_device) };

            for (index, properties) in queue_families.iter().enumerate() {
                if properties.queue_flags.contains(vk::QueueFlags::COMPUTE) {
                    selected_device = Some(p_device);
                    selected_queue_family = Some(index as u32);
                    break;
                }
            }
            if selected_device.is_some() {
                break;
            }
        }

        let physical_device = selected_device.ok_or(VulkanPortableError::NoComputeDevice)?;
        let queue_family_index =
            selected_queue_family.ok_or(VulkanPortableError::NoComputeDevice)?;

        // Query supported extensions
        let extensions = unsafe {
            instance
                .enumerate_device_extension_properties(physical_device)
                .map_err(|_| VulkanPortableError::DeviceCreationFailed)?
        };
        let mut has_coop = false;
        let mut has_float16_int8 = false;
        let mut has_storage16 = false;
        for ext in &extensions {
            let name = unsafe { std::ffi::CStr::from_ptr(ext.extension_name.as_ptr()) };
            if name.to_bytes() == b"VK_KHR_cooperative_matrix" {
                has_coop = true;
            }
            if name.to_bytes() == b"VK_KHR_shader_float16_int8" {
                has_float16_int8 = true;
            }
            if name.to_bytes() == b"VK_KHR_16bit_storage" {
                has_storage16 = true;
            }
        }

        let mut extension_ptrs = Vec::new();
        if has_coop {
            extension_ptrs.push(c"VK_KHR_cooperative_matrix".as_ptr());
        }
        if has_float16_int8 {
            extension_ptrs.push(c"VK_KHR_shader_float16_int8".as_ptr());
        }
        if has_storage16 {
            extension_ptrs.push(c"VK_KHR_16bit_storage".as_ptr());
        }

        let mut coop_features =
            vk::PhysicalDeviceCooperativeMatrixFeaturesKHR::default().cooperative_matrix(true);
        let mut float16_features =
            vk::PhysicalDeviceShaderFloat16Int8Features::default().shader_float16(true);
        let mut storage16_features =
            vk::PhysicalDevice16BitStorageFeatures::default().storage_buffer16_bit_access(true);

        let mut features2 = vk::PhysicalDeviceFeatures2::default();
        if has_coop {
            features2 = features2.push_next(&mut coop_features);
        }
        if has_float16_int8 {
            features2 = features2.push_next(&mut float16_features);
        }
        if has_storage16 {
            features2 = features2.push_next(&mut storage16_features);
        }

        let priorities = [1.0_f32];
        let queue_create_info = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family_index)
            .queue_priorities(&priorities);

        let queue_create_infos = [queue_create_info];
        let device_create_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queue_create_infos)
            .enabled_extension_names(&extension_ptrs)
            .push_next(&mut features2);

        let device = unsafe {
            instance
                .create_device(physical_device, &device_create_info, None)
                .map_err(|_| VulkanPortableError::DeviceCreationFailed)?
        };
        partial.device = Some(device.clone());

        let compute_queue = unsafe { device.get_device_queue(queue_family_index, 0) };

        let allocator =
            gpu_allocator::vulkan::Allocator::new(&gpu_allocator::vulkan::AllocatorCreateDesc {
                instance: instance.clone(),
                device: device.clone(),
                physical_device,
                debug_settings: gpu_allocator::AllocatorDebugSettings::default(),
                buffer_device_address: false,
                allocation_sizes: gpu_allocator::AllocationSizes::default(),
            })
            .map_err(|_| VulkanPortableError::MemoryAllocationFailed)?;
        partial.allocator = Some(allocator);

        // Query Subgroup properties and Float16 features
        let mut subgroup_props = vk::PhysicalDeviceSubgroupProperties::default();
        let mut float16_features = vk::PhysicalDeviceShaderFloat16Int8Features::default();
        let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut subgroup_props);
        let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut float16_features);

        unsafe {
            instance.get_physical_device_properties2(physical_device, &mut props2);
            instance.get_physical_device_features2(physical_device, &mut features2);
        }

        let subgroup_capabilities = VulkanSubgroupCapabilities {
            subgroup_size: subgroup_props.subgroup_size,
            compute_stage_supported: subgroup_props
                .supported_stages
                .contains(vk::ShaderStageFlags::COMPUTE),
            basic_supported: subgroup_props
                .supported_operations
                .contains(vk::SubgroupFeatureFlags::BASIC),
            arithmetic_supported: subgroup_props
                .supported_operations
                .contains(vk::SubgroupFeatureFlags::ARITHMETIC),
            shuffle_supported: subgroup_props
                .supported_operations
                .contains(vk::SubgroupFeatureFlags::SHUFFLE),
            shuffle_relative_supported: subgroup_props
                .supported_operations
                .contains(vk::SubgroupFeatureFlags::SHUFFLE_RELATIVE),
            float16_supported: float16_features.shader_float16 == vk::TRUE,
        };

        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ];

        let layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        let descriptor_set_layout = unsafe {
            device
                .create_descriptor_set_layout(&layout_info, None)
                .map_err(|_| VulkanPortableError::DescriptorCreationFailed)?
        };
        partial.descriptor_set_layout = Some(descriptor_set_layout);

        let push_constant_ranges = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .offset(0)
            .size(24)];

        let layouts = [descriptor_set_layout];
        let pipeline_layout_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(&layouts)
            .push_constant_ranges(&push_constant_ranges);

        let pipeline_layout = unsafe {
            device
                .create_pipeline_layout(&pipeline_layout_info, None)
                .map_err(|_| VulkanPortableError::PipelineCreationFailed)?
        };
        partial.pipeline_layout = Some(pipeline_layout);

        let spv_data = include_bytes!(env!("MATMUL_PORTABLE_SPV_PATH"));
        let mut spv_code = Vec::with_capacity(spv_data.len() / 4);
        for chunk in spv_data.chunks_exact(4) {
            let val = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            spv_code.push(val);
        }

        let shader_module_create_info = vk::ShaderModuleCreateInfo::default().code(&spv_code);
        let shader_module = unsafe {
            device
                .create_shader_module(&shader_module_create_info, None)
                .map_err(|_| VulkanPortableError::ShaderCreationFailed)?
        };

        let entry_point = CString::new("main").unwrap();
        let stage_info = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(shader_module)
            .name(&entry_point);

        let pipeline_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage_info)
            .layout(pipeline_layout);

        let pipelines = unsafe {
            device
                .create_compute_pipelines(vk::PipelineCache::null(), &[pipeline_info], None)
                .map_err(|_| VulkanPortableError::PipelineCreationFailed)?
        };
        let pipeline = pipelines[0];
        partial.pipeline = Some(pipeline);
        unsafe {
            device.destroy_shader_module(shader_module, None);
        }

        let create_pipeline = |spv_data: &[u8]| -> Result<vk::Pipeline, VulkanPortableError> {
            let mut spv_code = Vec::with_capacity(spv_data.len() / 4);
            for chunk in spv_data.chunks_exact(4) {
                let val = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                spv_code.push(val);
            }
            let shader_module_create_info = vk::ShaderModuleCreateInfo::default().code(&spv_code);
            let shader_module = unsafe {
                device
                    .create_shader_module(&shader_module_create_info, None)
                    .map_err(|_| VulkanPortableError::ShaderCreationFailed)?
            };
            let stage_info = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(shader_module)
                .name(&entry_point);
            let pipeline_info = vk::ComputePipelineCreateInfo::default()
                .stage(stage_info)
                .layout(pipeline_layout);
            let pipelines = unsafe {
                device
                    .create_compute_pipelines(vk::PipelineCache::null(), &[pipeline_info], None)
                    .map_err(|_| VulkanPortableError::PipelineCreationFailed)?
            };
            unsafe {
                device.destroy_shader_module(shader_module, None);
            }
            Ok(pipelines[0])
        };

        partial.dot_pipeline = Some(create_pipeline(include_bytes!(env!("DOT_SPV_PATH")))?);
        partial.add_pipeline = Some(create_pipeline(include_bytes!(env!("ADD_SPV_PATH")))?);
        partial.mul_pipeline = Some(create_pipeline(include_bytes!(env!("MUL_SPV_PATH")))?);
        partial.scale_pipeline = Some(create_pipeline(include_bytes!(env!("SCALE_SPV_PATH")))?);
        partial.rmsnorm_pipeline = Some(create_pipeline(include_bytes!(env!("RMSNORM_SPV_PATH")))?);
        partial.matvec_pipeline = Some(create_pipeline(include_bytes!(env!("MATVEC_SPV_PATH")))?);

        // Subgroup pipeline creation
        let mut subgroup_pipeline = None;
        if subgroup_capabilities.compute_stage_supported
            && subgroup_capabilities.subgroup_size > 0
            && subgroup_capabilities.basic_supported
            && subgroup_capabilities.arithmetic_supported
        {
            let spv_data_sub = include_bytes!(env!("MATMUL_SUBGROUP_SPV_PATH"));
            let mut spv_code_sub = Vec::with_capacity(spv_data_sub.len() / 4);
            for chunk in spv_data_sub.chunks_exact(4) {
                let val = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                spv_code_sub.push(val);
            }

            let shader_module_create_info_sub =
                vk::ShaderModuleCreateInfo::default().code(&spv_code_sub);
            let shader_module_sub = unsafe {
                device
                    .create_shader_module(&shader_module_create_info_sub, None)
                    .map_err(|_| VulkanPortableError::ShaderCreationFailed)?
            };

            let stage_info_sub = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(shader_module_sub)
                .name(&entry_point);

            let pipeline_info_sub = vk::ComputePipelineCreateInfo::default()
                .stage(stage_info_sub)
                .layout(pipeline_layout);

            let pipelines_sub = unsafe {
                device
                    .create_compute_pipelines(vk::PipelineCache::null(), &[pipeline_info_sub], None)
                    .map_err(|_| VulkanPortableError::PipelineCreationFailed)?
            };
            let pipe_sub = pipelines_sub[0];
            partial.subgroup_pipeline = Some(pipe_sub);
            subgroup_pipeline = Some(pipe_sub);

            unsafe {
                device.destroy_shader_module(shader_module_sub, None);
            }
        }

        // Query Cooperative Matrix capabilities
        let mut coop_features = vk::PhysicalDeviceCooperativeMatrixFeaturesKHR::default();
        let mut features2_coop =
            vk::PhysicalDeviceFeatures2::default().push_next(&mut coop_features);
        unsafe {
            instance.get_physical_device_features2(physical_device, &mut features2_coop);
        }
        let feature_enabled = coop_features.cooperative_matrix == vk::TRUE;

        let mut coop_props_list = Vec::new();
        if feature_enabled {
            let coop_fn = ash::khr::cooperative_matrix::Instance::new(&entry, &instance);
            if let Ok(coop_props) = unsafe {
                coop_fn.get_physical_device_cooperative_matrix_properties(physical_device)
            } {
                for p in coop_props {
                    coop_props_list.push(CooperativeMatrixProperty {
                        m_size: p.m_size,
                        n_size: p.n_size,
                        k_size: p.k_size,
                        a_type: p.a_type.as_raw(),
                        b_type: p.b_type.as_raw(),
                        c_type: p.c_type.as_raw(),
                        result_type: p.result_type.as_raw(),
                        scope: p.scope.as_raw(),
                        saturating_accumulation: p.saturating_accumulation == vk::TRUE,
                    });
                }
            }
        }

        let cooperative_capabilities = VulkanCooperativeMatrixCapabilities {
            feature_enabled,
            properties: coop_props_list.clone(),
            float16_supported: subgroup_capabilities.float16_supported,
            int8_supported: subgroup_capabilities.float16_supported,
            storage_buffer_alignment: 16,
        };

        // Cooperative Matrix pipeline creation
        let mut cooperative_pipeline = None;
        let mut selected_property = None;

        if feature_enabled {
            let mut eligible_props: Vec<CooperativeMatrixProperty> = coop_props_list
                .iter()
                .filter(|p| {
                    p.scope == 3
                        && p.a_type == 0
                        && p.b_type == 0
                        && p.c_type == 1
                        && p.result_type == 1
                })
                .copied()
                .collect();

            eligible_props.sort_by(|a, b| {
                let a_mn = a.m_size * a.n_size;
                let b_mn = b.m_size * b.n_size;
                let a_lex = (
                    a.m_size,
                    a.n_size,
                    a.k_size,
                    a.a_type,
                    a.b_type,
                    a.c_type,
                    a.result_type,
                    a.scope,
                );
                let b_lex = (
                    b.m_size,
                    b.n_size,
                    b.k_size,
                    b.a_type,
                    b.b_type,
                    b.c_type,
                    b.result_type,
                    b.scope,
                );

                b.k_size
                    .cmp(&a.k_size)
                    .then_with(|| b_mn.cmp(&a_mn))
                    .then_with(|| a_lex.cmp(&b_lex))
            });

            let matched_prop = eligible_props.first();

            if let Some(prop) = matched_prop {
                let spv_data_coop = include_bytes!(env!("MATMUL_COOPERATIVE_SPV_PATH"));
                if crate::cooperative_matrix_compute::verify_cooperative_matrix_spirv(spv_data_coop)
                    .is_ok()
                {
                    let mut spv_code_coop = Vec::with_capacity(spv_data_coop.len() / 4);
                    for chunk in spv_data_coop.chunks_exact(4) {
                        let val = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        spv_code_coop.push(val);
                    }

                    let shader_module_create_info_coop =
                        vk::ShaderModuleCreateInfo::default().code(&spv_code_coop);
                    if let Ok(shader_module_coop) = unsafe {
                        device.create_shader_module(&shader_module_create_info_coop, None)
                    } {
                        let spec_entries = [
                            vk::SpecializationMapEntry {
                                constant_id: 0,
                                offset: 0,
                                size: 4,
                            },
                            vk::SpecializationMapEntry {
                                constant_id: 1,
                                offset: 4,
                                size: 4,
                            },
                            vk::SpecializationMapEntry {
                                constant_id: 2,
                                offset: 8,
                                size: 4,
                            },
                        ];
                        let spec_data = [prop.m_size, prop.n_size, prop.k_size];
                        let spec_data_raw = bytemuck::cast_slice(&spec_data);
                        let spec_info = vk::SpecializationInfo::default()
                            .map_entries(&spec_entries)
                            .data(spec_data_raw);

                        let stage_info_coop = vk::PipelineShaderStageCreateInfo::default()
                            .stage(vk::ShaderStageFlags::COMPUTE)
                            .module(shader_module_coop)
                            .name(&entry_point)
                            .specialization_info(&spec_info);

                        let pipeline_info_coop = vk::ComputePipelineCreateInfo::default()
                            .stage(stage_info_coop)
                            .layout(pipeline_layout);

                        if let Ok(pipelines_coop) = unsafe {
                            device.create_compute_pipelines(
                                vk::PipelineCache::null(),
                                &[pipeline_info_coop],
                                None,
                            )
                        } {
                            let pipe_coop = pipelines_coop[0];
                            partial.cooperative_pipeline = Some(pipe_coop);
                            cooperative_pipeline = Some(pipe_coop);
                            selected_property = Some(*prop);
                        }

                        unsafe {
                            device.destroy_shader_module(shader_module_coop, None);
                        }
                    }
                }
            }
        }

        let cooperative_pipeline_state = CooperativeMatrixPipelineState {
            is_ready: cooperative_pipeline.is_some(),
            selected_property,
            verified_capabilities: cooperative_capabilities.clone(),
        };

        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let command_pool = unsafe {
            device
                .create_command_pool(&pool_info, None)
                .map_err(|_| VulkanPortableError::CommandRecordingFailed)?
        };
        partial.command_pool = Some(command_pool);

        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffers = unsafe {
            device
                .allocate_command_buffers(&alloc_info)
                .map_err(|_| VulkanPortableError::CommandRecordingFailed)?
        };
        // We allocate but do not use the command_buffer here, we just use it during execute.
        let _ = command_buffers[0];

        let pool_sizes = [vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(6)];
        let desc_pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(2)
            .pool_sizes(&pool_sizes);
        let descriptor_pool = unsafe {
            device
                .create_descriptor_pool(&desc_pool_info, None)
                .map_err(|_| VulkanPortableError::DescriptorCreationFailed)?
        };
        partial.descriptor_pool = Some(descriptor_pool);

        let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::default());
        let fence = unsafe {
            device
                .create_fence(&fence_info, None)
                .map_err(|_| VulkanPortableError::FenceWaitFailed)?
        };
        partial.fence = Some(fence);

        let instance = partial.instance.take().unwrap();
        let device = partial.device.take().unwrap();
        let allocator = partial.allocator.take().unwrap();
        let descriptor_set_layout = partial.descriptor_set_layout.take().unwrap();
        let pipeline_layout = partial.pipeline_layout.take().unwrap();
        let pipeline = partial.pipeline.take().unwrap();
        let dot_pipeline = partial.dot_pipeline.take().unwrap();
        let add_pipeline = partial.add_pipeline.take().unwrap();
        let mul_pipeline = partial.mul_pipeline.take().unwrap();
        let scale_pipeline = partial.scale_pipeline.take().unwrap();
        let rmsnorm_pipeline = partial.rmsnorm_pipeline.take().unwrap();
        let matvec_pipeline = partial.matvec_pipeline.take().unwrap();
        let _command_pool = partial.command_pool.take().unwrap();
        let descriptor_pool = partial.descriptor_pool.take().unwrap();
        let _fence = partial.fence.take().unwrap();

        let subgroup_pipeline_state = SubgroupPipelineState {
            is_ready: subgroup_pipeline.is_some(),
            capabilities: subgroup_capabilities,
        };

        let async_scheduler = crate::async_compute::AsyncScheduler::new(
            device.clone(),
            compute_queue,
            queue_family_index,
            2,
            descriptor_pool,
            &[descriptor_set_layout],
        )
        .unwrap();

        Ok(Self {
            entry,
            instance,
            physical_device,
            device,
            queue_family_index,
            compute_queue,
            allocator: Mutex::new(Some(allocator)),
            descriptor_set_layout,
            pipeline_layout,
            pipeline,
            dot_pipeline,
            add_pipeline,
            mul_pipeline,
            scale_pipeline,
            rmsnorm_pipeline,
            matvec_pipeline,
            subgroup_pipeline,
            subgroup_capabilities,
            subgroup_pipeline_state,
            cooperative_pipeline,
            cooperative_capabilities,
            cooperative_pipeline_state,
            descriptor_pool,
            async_scheduler: std::sync::Mutex::new(async_scheduler),
        })
    }

    fn create_buffer_and_alloc(
        &self,
        allocator: &mut gpu_allocator::vulkan::Allocator,
        size: u64,
        usage: vk::BufferUsageFlags,
        location: gpu_allocator::MemoryLocation,
    ) -> Result<(vk::Buffer, gpu_allocator::vulkan::Allocation), VulkanPortableError> {
        let buffer_info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let buf = unsafe {
            self.device
                .create_buffer(&buffer_info, None)
                .map_err(|_| VulkanPortableError::BufferCreationFailed)?
        };
        let reqs = unsafe { self.device.get_buffer_memory_requirements(buf) };
        let alloc = allocator
            .allocate(&gpu_allocator::vulkan::AllocationCreateDesc {
                name: "tuff-coder-buffer",
                requirements: reqs,
                location,
                linear: true,
                allocation_scheme: gpu_allocator::vulkan::AllocationScheme::GpuAllocatorManaged,
            })
            .map_err(|_| {
                unsafe { self.device.destroy_buffer(buf, None) };
                VulkanPortableError::MemoryAllocationFailed
            })?;

        unsafe {
            if self
                .device
                .bind_buffer_memory(buf, alloc.memory(), alloc.offset())
                .is_err()
            {
                let _ = allocator.free(alloc);
                self.device.destroy_buffer(buf, None);
                return Err(VulkanPortableError::MemoryAllocationFailed);
            }
        }

        Ok((buf, alloc))
    }

    pub fn allocate_buffers(
        &self,
        activation_len: usize,
        weight_len: usize,
        output_len: usize,
    ) -> Result<PortableBufferSet, VulkanPortableError> {
        let act_size = (activation_len as u64)
            .checked_mul(4)
            .ok_or(VulkanPortableError::SizeOverflow)?;
        let weight_size = weight_len as u64;
        let out_size = (output_len as u64)
            .checked_mul(4)
            .ok_or(VulkanPortableError::SizeOverflow)?;

        let mut allocator_guard = self.allocator.lock().unwrap();
        let allocator = allocator_guard
            .as_mut()
            .ok_or(VulkanPortableError::MemoryAllocationFailed)?;

        let path = VulkanBufferPath::DeviceLocalWithStaging;

        let (act_buf, act_alloc, stage_act) = match path {
            VulkanBufferPath::DeviceLocalWithStaging => {
                let (buf, alloc) = self.create_buffer_and_alloc(
                    allocator,
                    act_size,
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
                    gpu_allocator::MemoryLocation::GpuOnly,
                )?;
                let (s_buf, s_alloc) = self.create_buffer_and_alloc(
                    allocator,
                    act_size,
                    vk::BufferUsageFlags::TRANSFER_SRC,
                    gpu_allocator::MemoryLocation::CpuToGpu,
                )?;
                (buf, alloc, Some((s_buf, s_alloc)))
            }
            _ => {
                let (buf, alloc) = self.create_buffer_and_alloc(
                    allocator,
                    act_size,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    gpu_allocator::MemoryLocation::CpuToGpu,
                )?;
                (buf, alloc, None)
            }
        };

        let (weight_buf, weight_alloc, stage_weight) = match path {
            VulkanBufferPath::DeviceLocalWithStaging => {
                let (buf, alloc) = self.create_buffer_and_alloc(
                    allocator,
                    weight_size,
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
                    gpu_allocator::MemoryLocation::GpuOnly,
                )?;
                let (s_buf, s_alloc) = self.create_buffer_and_alloc(
                    allocator,
                    weight_size,
                    vk::BufferUsageFlags::TRANSFER_SRC,
                    gpu_allocator::MemoryLocation::CpuToGpu,
                )?;
                (buf, alloc, Some((s_buf, s_alloc)))
            }
            _ => {
                let (buf, alloc) = self.create_buffer_and_alloc(
                    allocator,
                    weight_size,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    gpu_allocator::MemoryLocation::CpuToGpu,
                )?;
                (buf, alloc, None)
            }
        };

        let (out_buf, out_alloc, stage_out) = match path {
            VulkanBufferPath::DeviceLocalWithStaging => {
                let (buf, alloc) = self.create_buffer_and_alloc(
                    allocator,
                    out_size,
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC,
                    gpu_allocator::MemoryLocation::GpuOnly,
                )?;
                let (s_buf, s_alloc) = self.create_buffer_and_alloc(
                    allocator,
                    out_size,
                    vk::BufferUsageFlags::TRANSFER_DST,
                    gpu_allocator::MemoryLocation::GpuToCpu,
                )?;
                (buf, alloc, Some((s_buf, s_alloc)))
            }
            _ => {
                let (buf, alloc) = self.create_buffer_and_alloc(
                    allocator,
                    out_size,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    gpu_allocator::MemoryLocation::GpuToCpu,
                )?;
                (buf, alloc, None)
            }
        };

        Ok(PortableBufferSet {
            activation_buffer: act_buf,
            activation_alloc: Mutex::new(Some(act_alloc)),
            weight_buffer: weight_buf,
            weight_alloc: Mutex::new(Some(weight_alloc)),
            output_buffer: out_buf,
            output_alloc: Mutex::new(Some(out_alloc)),
            staging_activation: stage_act,
            staging_weight: stage_weight,
            staging_output: stage_out,
            activation_len,
            weight_len,
            output_len,
            memory_path: path,
        })
    }

    fn destroy_and_free(
        &self,
        allocator: &mut gpu_allocator::vulkan::Allocator,
        buf: vk::Buffer,
        alloc: &Mutex<Option<gpu_allocator::vulkan::Allocation>>,
    ) {
        unsafe { self.device.destroy_buffer(buf, None) };
        if let Ok(mut guard) = alloc.lock() {
            if let Some(a) = guard.take() {
                let _ = allocator.free(a);
            }
        }
    }

    pub fn destroy_buffer_set(&self, set: PortableBufferSet) {
        let mut allocator_guard = self.allocator.lock().unwrap();
        if let Some(ref mut allocator) = *allocator_guard {
            self.destroy_and_free(allocator, set.activation_buffer, &set.activation_alloc);
            self.destroy_and_free(allocator, set.weight_buffer, &set.weight_alloc);
            self.destroy_and_free(allocator, set.output_buffer, &set.output_alloc);

            if let Some((buf, alloc)) = set.staging_activation {
                unsafe { self.device.destroy_buffer(buf, None) };
                let _ = allocator.free(alloc);
            }
            if let Some((buf, alloc)) = set.staging_weight {
                unsafe { self.device.destroy_buffer(buf, None) };
                let _ = allocator.free(alloc);
            }
            if let Some((buf, alloc)) = set.staging_output {
                unsafe { self.device.destroy_buffer(buf, None) };
                let _ = allocator.free(alloc);
            }
        }
    }

    pub fn write_activation(
        &self,
        set: &PortableBufferSet,
        data: &[f32],
    ) -> Result<(), VulkanPortableError> {
        if data.len() != set.activation_len {
            return Err(VulkanPortableError::InputLengthMismatch);
        }
        if let Some((_, ref staging_alloc)) = set.staging_activation {
            let ptr = staging_alloc
                .mapped_ptr()
                .ok_or(VulkanPortableError::MapFailed)?
                .as_ptr();
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<f32>(), data.len());
            }
        } else {
            let guard = set.activation_alloc.lock().unwrap();
            let alloc = guard.as_ref().ok_or(VulkanPortableError::MapFailed)?;
            let ptr = alloc
                .mapped_ptr()
                .ok_or(VulkanPortableError::MapFailed)?
                .as_ptr();
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<f32>(), data.len());
            }
        }
        Ok(())
    }

    pub fn write_activation_recorded(
        &self,
        set: &PortableBufferSet,
        data: &[f32],
        collector: &mut RuntimeEventCollector,
    ) -> Result<(), VulkanPortableError> {
        self.write_activation(set, data)?;
        let bytes = u64::try_from(data.len())
            .ok()
            .and_then(|len| len.checked_mul(std::mem::size_of::<f32>() as u64))
            .ok_or(VulkanPortableError::SizeOverflow)?;
        collector.record_upload(bytes)
    }

    pub fn write_weight(
        &self,
        set: &PortableBufferSet,
        data: &[u8],
    ) -> Result<(), VulkanPortableError> {
        if data.len() != set.weight_len {
            return Err(VulkanPortableError::InputLengthMismatch);
        }
        if let Some((_, ref staging_alloc)) = set.staging_weight {
            let ptr = staging_alloc
                .mapped_ptr()
                .ok_or(VulkanPortableError::MapFailed)?
                .as_ptr();
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
            }
        } else {
            let guard = set.weight_alloc.lock().unwrap();
            let alloc = guard.as_ref().ok_or(VulkanPortableError::MapFailed)?;
            let ptr = alloc
                .mapped_ptr()
                .ok_or(VulkanPortableError::MapFailed)?
                .as_ptr();
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
            }
        }
        Ok(())
    }

    pub fn write_weight_recorded(
        &self,
        set: &PortableBufferSet,
        data: &[u8],
        collector: &mut RuntimeEventCollector,
    ) -> Result<(), VulkanPortableError> {
        self.write_weight(set, data)?;
        let bytes = u64::try_from(data.len()).map_err(|_| VulkanPortableError::SizeOverflow)?;
        collector.record_upload(bytes)
    }

    pub fn read_output(
        &self,
        set: &PortableBufferSet,
        data: &mut [f32],
    ) -> Result<(), VulkanPortableError> {
        if data.len() != set.output_len {
            return Err(VulkanPortableError::OutputLengthMismatch);
        }
        if let Some((_, ref staging_alloc)) = set.staging_output {
            let ptr = staging_alloc
                .mapped_ptr()
                .ok_or(VulkanPortableError::MapFailed)?
                .as_ptr();
            unsafe {
                std::ptr::copy_nonoverlapping(ptr.cast::<f32>(), data.as_mut_ptr(), data.len());
            }
        } else {
            let guard = set.output_alloc.lock().unwrap();
            let alloc = guard.as_ref().ok_or(VulkanPortableError::MapFailed)?;
            let ptr = alloc
                .mapped_ptr()
                .ok_or(VulkanPortableError::MapFailed)?
                .as_ptr();
            unsafe {
                std::ptr::copy_nonoverlapping(ptr.cast::<f32>(), data.as_mut_ptr(), data.len());
            }
        }
        Ok(())
    }

    pub fn read_output_recorded(
        &self,
        set: &PortableBufferSet,
        data: &mut [f32],
        collector: &mut RuntimeEventCollector,
    ) -> Result<(), VulkanPortableError> {
        self.read_output(set, data)?;
        let bytes = u64::try_from(data.len())
            .ok()
            .and_then(|len| len.checked_mul(std::mem::size_of::<f32>() as u64))
            .ok_or(VulkanPortableError::SizeOverflow)?;
        collector.record_download(bytes)
    }

    pub fn execute_dot(
        &self,
        set: &PortableBufferSet,
        len: usize,
        initial: f32,
    ) -> Result<(), VulkanPortableError> {
        let mut pc = [0u8; 8];
        pc[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        pc[4..8].copy_from_slice(&initial.to_bits().to_le_bytes());
        self.execute_simple(set, self.dot_pipeline, &pc, (len as u32).div_ceil(256), 1)
    }

    pub fn execute_add(
        &self,
        set: &PortableBufferSet,
        len: usize,
    ) -> Result<(), VulkanPortableError> {
        let mut pc = [0u8; 4];
        pc[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        self.execute_simple(set, self.add_pipeline, &pc, (len as u32).div_ceil(256), 1)
    }

    pub fn execute_mul(
        &self,
        set: &PortableBufferSet,
        len: usize,
    ) -> Result<(), VulkanPortableError> {
        let mut pc = [0u8; 4];
        pc[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        self.execute_simple(set, self.mul_pipeline, &pc, (len as u32).div_ceil(256), 1)
    }

    pub fn execute_scale(
        &self,
        set: &PortableBufferSet,
        len: usize,
        scale: f32,
    ) -> Result<(), VulkanPortableError> {
        let mut pc = [0u8; 8];
        pc[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        pc[4..8].copy_from_slice(&scale.to_bits().to_le_bytes());
        self.execute_simple(set, self.scale_pipeline, &pc, (len as u32).div_ceil(256), 1)
    }

    pub fn execute_rmsnorm(
        &self,
        set: &PortableBufferSet,
        len: usize,
        epsilon: f32,
        weight_offset: f32,
    ) -> Result<(), VulkanPortableError> {
        let mut pc = [0u8; 12];
        pc[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        pc[4..8].copy_from_slice(&epsilon.to_bits().to_le_bytes());
        pc[8..12].copy_from_slice(&weight_offset.to_bits().to_le_bytes());
        self.execute_simple(set, self.rmsnorm_pipeline, &pc, 1, 1)
    }

    pub fn execute_matvec(
        &self,
        set: &PortableBufferSet,
        m: usize,
        n: usize,
    ) -> Result<(), VulkanPortableError> {
        let mut pc = [0u8; 8];
        pc[0..4].copy_from_slice(&(m as u32).to_le_bytes());
        pc[4..8].copy_from_slice(&(n as u32).to_le_bytes());
        self.execute_simple(set, self.matvec_pipeline, &pc, m as u32, 1)
    }

    fn execute_simple(
        &self,
        set: &PortableBufferSet,
        pipeline: vk::Pipeline,
        pc_data: &[u8],
        group_x: u32,
        group_y: u32,
    ) -> Result<(), VulkanPortableError> {
        let mut scheduler = self.async_scheduler.lock().unwrap();
        let slot_idx = scheduler
            .acquire_slot()
            .map_err(|_| VulkanPortableError::CommandRecordingFailed)?;
        let slot = scheduler.get_slot(slot_idx);
        let command_buffer = slot.command_buffer;
        let descriptor_set = slot.descriptor_set;

        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
                .map_err(|_| VulkanPortableError::CommandRecordingFailed)?;

            if let Some((stage_buf, _)) = set.staging_activation {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.activation_len * 4) as u64);
                self.device.cmd_copy_buffer(
                    command_buffer,
                    stage_buf,
                    set.activation_buffer,
                    &[copy],
                );
            }
            if let Some((stage_buf, _)) = set.staging_weight {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size(set.weight_len as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, stage_buf, set.weight_buffer, &[copy]);
            }
            if set.staging_activation.is_some() || set.staging_weight.is_some() {
                let barrier1 = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                let barrier2 = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier1, barrier2],
                    &[],
                );
            }

            let buffer_infos = [
                vk::DescriptorBufferInfo::default()
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .range(vk::WHOLE_SIZE),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .range(vk::WHOLE_SIZE),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.output_buffer)
                    .offset(0)
                    .range(vk::WHOLE_SIZE),
            ];

            let write_sets = [
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&buffer_infos[0..1]),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&buffer_infos[1..2]),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&buffer_infos[2..3]),
            ];
            self.device.update_descriptor_sets(&write_sets, &[]);

            self.device
                .cmd_bind_pipeline(command_buffer, vk::PipelineBindPoint::COMPUTE, pipeline);

            let sets = [descriptor_set];
            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &sets,
                &[],
            );

            self.device.cmd_push_constants(
                command_buffer,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                pc_data,
            );

            self.device
                .cmd_dispatch(command_buffer, group_x, group_y, 1);

            if let Some(staging) = &set.staging_output {
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.output_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );

                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.output_len * 4) as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, set.output_buffer, staging.0, &[copy]);
            }

            self.device
                .end_command_buffer(command_buffer)
                .map_err(|_| VulkanPortableError::CommandRecordingFailed)?;
        }

        let token = scheduler
            .submit(
                slot_idx,
                crate::async_compute::VulkanExecutionPath::VulkanPortable,
            )
            .map_err(|_| VulkanPortableError::QueueSubmissionFailed)?;
        let wait_res = scheduler
            .wait(token)
            .map_err(|_| VulkanPortableError::CommandRecordingFailed);
        let _ = scheduler.release_completed(token);
        wait_res?;
        Ok(())
    }

    pub fn execute(
        &self,
        set: &PortableBufferSet,
        m: usize,
        n: usize,
        k: usize,
        block_size: usize,
        scheme: u32,
        scale_format: u32,
        collector: &mut RuntimeEventCollector,
    ) -> Result<(), VulkanPortableError> {
        let mut scheduler = self.async_scheduler.lock().unwrap();
        let slot_idx = scheduler
            .acquire_slot()
            .map_err(|_| VulkanPortableError::CommandRecordingFailed)?;
        let slot = scheduler.get_slot(slot_idx);
        let command_buffer = slot.command_buffer;
        let descriptor_set = slot.descriptor_set;

        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
                .map_err(|_| VulkanPortableError::CommandRecordingFailed)?;

            if let Some((stage_buf, _)) = set.staging_activation {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.activation_len * 4) as u64);
                self.device.cmd_copy_buffer(
                    command_buffer,
                    stage_buf,
                    set.activation_buffer,
                    &[copy],
                );
            }

            if let Some((stage_buf, _)) = set.staging_weight {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size(set.weight_len as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, stage_buf, set.weight_buffer, &[copy]);
            }

            if set.staging_activation.is_some() || set.staging_weight.is_some() {
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                let barrier_w = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier, barrier_w],
                    &[],
                );
            }

            let buffer_infos = [
                vk::DescriptorBufferInfo::default()
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .range((set.activation_len * 4) as u64),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .range(set.weight_len as u64),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.output_buffer)
                    .offset(0)
                    .range((set.output_len * 4) as u64),
            ];

            let write_act = [buffer_infos[0]];
            let write_weight = [buffer_infos[1]];
            let write_out = [buffer_infos[2]];

            let writes = [
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_act),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_weight),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_out),
            ];

            self.device.update_descriptor_sets(&writes, &[]);

            self.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline,
            );

            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[descriptor_set],
                &[],
            );

            let pcs_data = [
                m as u32,
                n as u32,
                k as u32,
                block_size as u32,
                scheme,
                scale_format,
            ];
            let raw_pcs = bytemuck::cast_slice(&pcs_data);
            self.device.cmd_push_constants(
                command_buffer,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                raw_pcs,
            );

            let group_x = (n + 15) / 16;
            let group_y = (m + 15) / 16;
            self.device
                .cmd_dispatch(command_buffer, group_x as u32, group_y as u32, 1);
            collector.record_dispatch()?;

            if let Some((stage_buf, _)) = set.staging_output {
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.output_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );

                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.output_len * 4) as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, set.output_buffer, stage_buf, &[copy]);
            }

            self.device
                .end_command_buffer(command_buffer)
                .map_err(|_| VulkanPortableError::CommandRecordingFailed)?;
        }

        let token = scheduler
            .submit(
                slot_idx,
                crate::async_compute::VulkanExecutionPath::VulkanPortable,
            )
            .map_err(|_| VulkanPortableError::QueueSubmissionFailed)?;
        collector.record_submission()?;
        scheduler
            .wait(token)
            .map_err(|_| VulkanPortableError::FenceWaitFailed)?;
        collector.record_fence_wait()?;
        let mut dummy = vec![0.0; scheduler.get_slot(slot_idx).output_capacity];
        scheduler
            .read_output(token, &mut dummy)
            .map_err(|_| VulkanPortableError::FenceWaitFailed)?;
        Ok(())
    }

    pub fn execute_subgroup(
        &self,
        set: &PortableBufferSet,
        m: usize,
        n: usize,
        k: usize,
        block_size: usize,
        scheme: u32,
        scale_format: u32,
        collector: &mut RuntimeEventCollector,
    ) -> Result<(), VulkanSubgroupError> {
        let mut scheduler = self.async_scheduler.lock().unwrap();
        let slot_idx = scheduler
            .acquire_slot()
            .map_err(|_| VulkanSubgroupError::CommandRecordingFailed)?;
        let slot = scheduler.get_slot(slot_idx);
        let command_buffer = slot.command_buffer;
        let descriptor_set = slot.descriptor_set;

        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        let subgroup_pipe = self
            .subgroup_pipeline
            .ok_or(VulkanSubgroupError::PipelineCreationFailed)?;

        unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
                .map_err(|_| VulkanSubgroupError::CommandRecordingFailed)?;

            if let Some((stage_buf, _)) = set.staging_activation {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.activation_len * 4) as u64);
                self.device.cmd_copy_buffer(
                    command_buffer,
                    stage_buf,
                    set.activation_buffer,
                    &[copy],
                );
            }

            if let Some((stage_buf, _)) = set.staging_weight {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size(set.weight_len as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, stage_buf, set.weight_buffer, &[copy]);
            }

            if set.staging_activation.is_some() || set.staging_weight.is_some() {
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                let barrier_w = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier, barrier_w],
                    &[],
                );
            }

            let buffer_infos = [
                vk::DescriptorBufferInfo::default()
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .range((set.activation_len * 4) as u64),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .range(set.weight_len as u64),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.output_buffer)
                    .offset(0)
                    .range((set.output_len * 4) as u64),
            ];

            let write_act = [buffer_infos[0]];
            let write_weight = [buffer_infos[1]];
            let write_out = [buffer_infos[2]];

            let writes = [
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_act),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_weight),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_out),
            ];

            self.device.update_descriptor_sets(&writes, &[]);

            self.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                subgroup_pipe,
            );

            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[descriptor_set],
                &[],
            );

            let pcs_data = [
                m as u32,
                n as u32,
                k as u32,
                block_size as u32,
                scheme,
                scale_format,
            ];
            let raw_pcs = bytemuck::cast_slice(&pcs_data);
            self.device.cmd_push_constants(
                command_buffer,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                raw_pcs,
            );

            let total_threads = (m as u32)
                .checked_mul(n as u32)
                .and_then(|mn| mn.checked_mul(self.subgroup_capabilities.subgroup_size))
                .ok_or(VulkanSubgroupError::SizeOverflow)?;
            let group_x = (total_threads + 63) / 64;

            self.device.cmd_dispatch(command_buffer, group_x, 1, 1);
            collector
                .record_dispatch()
                .map_err(|_| VulkanSubgroupError::SizeOverflow)?;

            if let Some((stage_buf, _)) = set.staging_output {
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.output_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );

                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.output_len * 4) as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, set.output_buffer, stage_buf, &[copy]);
            }

            self.device
                .end_command_buffer(command_buffer)
                .map_err(|_| VulkanSubgroupError::CommandRecordingFailed)?;
        }

        let token = scheduler
            .submit(
                slot_idx,
                crate::async_compute::VulkanExecutionPath::VulkanSubgroup,
            )
            .map_err(|_| VulkanSubgroupError::QueueSubmissionFailed)?;
        collector
            .record_submission()
            .map_err(|_| VulkanSubgroupError::SizeOverflow)?;
        scheduler
            .wait(token)
            .map_err(|_| VulkanSubgroupError::FenceWaitFailed)?;
        collector
            .record_fence_wait()
            .map_err(|_| VulkanSubgroupError::SizeOverflow)?;
        let mut dummy = vec![0.0; scheduler.get_slot(slot_idx).output_capacity];
        scheduler
            .read_output(token, &mut dummy)
            .map_err(|_| VulkanSubgroupError::FenceWaitFailed)?;
        Ok(())
    }

    pub fn execute_cooperative_matrix(
        &self,
        set: &PortableBufferSet,
        m: usize,
        n: usize,
        k: usize,
        block_size: usize,
        scheme: u32,
        scale_format: u32,
        collector: &mut RuntimeEventCollector,
    ) -> Result<(), VulkanCooperativeMatrixError> {
        let mut scheduler = self.async_scheduler.lock().unwrap();
        let slot_idx = scheduler
            .acquire_slot()
            .map_err(|_| VulkanCooperativeMatrixError::CommandRecordingFailed)?;
        let slot = scheduler.get_slot(slot_idx);
        let command_buffer = slot.command_buffer;
        let descriptor_set = slot.descriptor_set;

        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        let coop_pipe = self
            .cooperative_pipeline
            .ok_or(VulkanCooperativeMatrixError::PipelineCreationFailed)?;

        unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
                .map_err(|_| VulkanCooperativeMatrixError::CommandRecordingFailed)?;

            if let Some((stage_buf, _)) = set.staging_activation {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.activation_len * 4) as u64);
                self.device.cmd_copy_buffer(
                    command_buffer,
                    stage_buf,
                    set.activation_buffer,
                    &[copy],
                );
            }

            if let Some((stage_buf, _)) = set.staging_weight {
                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size(set.weight_len as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, stage_buf, set.weight_buffer, &[copy]);
            }

            if set.staging_activation.is_some() || set.staging_weight.is_some() {
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                let barrier_w = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier, barrier_w],
                    &[],
                );
            }

            let buffer_infos = [
                vk::DescriptorBufferInfo::default()
                    .buffer(set.activation_buffer)
                    .offset(0)
                    .range((set.activation_len * 4) as u64),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.weight_buffer)
                    .offset(0)
                    .range(set.weight_len as u64),
                vk::DescriptorBufferInfo::default()
                    .buffer(set.output_buffer)
                    .offset(0)
                    .range((set.output_len * 4) as u64),
            ];

            let write_act = [buffer_infos[0]];
            let write_weight = [buffer_infos[1]];
            let write_out = [buffer_infos[2]];

            let writes = [
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(0)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_act),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_weight),
                vk::WriteDescriptorSet::default()
                    .dst_set(descriptor_set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&write_out),
            ];

            self.device.update_descriptor_sets(&writes, &[]);

            self.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                coop_pipe,
            );

            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[descriptor_set],
                &[],
            );

            let pcs_data = [
                m as u32,
                n as u32,
                k as u32,
                block_size as u32,
                scheme,
                scale_format,
            ];
            let raw_pcs = bytemuck::cast_slice(&pcs_data);
            self.device.cmd_push_constants(
                command_buffer,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                raw_pcs,
            );

            let selected_prop = self
                .cooperative_pipeline_state
                .selected_property
                .ok_or(VulkanCooperativeMatrixError::PipelinePropertyMismatch)?;
            let tile_m = selected_prop.m_size as usize;
            let tile_n = selected_prop.n_size as usize;

            let num_tiles_m = (m + tile_m - 1) / tile_m;
            let num_tiles_n = (n + tile_n - 1) / tile_n;
            let total_workgroups = (num_tiles_m * num_tiles_n) as u32;

            self.device
                .cmd_dispatch(command_buffer, total_workgroups, 1, 1);
            collector
                .record_dispatch()
                .map_err(|_| VulkanCooperativeMatrixError::SizeOverflow)?;

            if let Some((stage_buf, _)) = set.staging_output {
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(set.output_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );

                let copy = vk::BufferCopy::default()
                    .src_offset(0)
                    .dst_offset(0)
                    .size((set.output_len * 4) as u64);
                self.device
                    .cmd_copy_buffer(command_buffer, set.output_buffer, stage_buf, &[copy]);
            }

            self.device
                .end_command_buffer(command_buffer)
                .map_err(|_| VulkanCooperativeMatrixError::CommandRecordingFailed)?;
        }

        let prop = self.cooperative_pipeline_state.selected_property.unwrap();
        let token = scheduler
            .submit(
                slot_idx,
                crate::async_compute::VulkanExecutionPath::VulkanCooperativeMatrix(prop),
            )
            .map_err(|_| VulkanCooperativeMatrixError::QueueSubmissionFailed)?;
        collector
            .record_submission()
            .map_err(|_| VulkanCooperativeMatrixError::SizeOverflow)?;
        scheduler
            .wait(token)
            .map_err(|_| VulkanCooperativeMatrixError::FenceWaitFailed)?;
        collector
            .record_fence_wait()
            .map_err(|_| VulkanCooperativeMatrixError::SizeOverflow)?;
        let mut dummy = vec![0.0; scheduler.get_slot(slot_idx).output_capacity];
        scheduler
            .read_output(token, &mut dummy)
            .map_err(|_| VulkanCooperativeMatrixError::FenceWaitFailed)?;
        Ok(())
    }
}

impl Drop for PortableComputeRuntime {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            if let Some(cooperative_pipeline) = self.cooperative_pipeline {
                self.device.destroy_pipeline(cooperative_pipeline, None);
            }
            if let Some(subgroup_pipeline) = self.subgroup_pipeline {
                self.device.destroy_pipeline(subgroup_pipeline, None);
            }
            if let Ok(mut sched) = self.async_scheduler.lock() {
                let slots = std::mem::take(&mut sched.slots);
                for slot in slots {
                    if slot.state == crate::async_compute::ExecutionSlotState::Submitted {
                        let _ = sched.backend.wait_for_fences(&[slot.fence], true, u64::MAX);
                    }
                    sched.backend.destroy_fence(slot.fence);
                    sched.backend.destroy_command_pool(slot.command_pool);
                }
            }
            self.device
                .destroy_descriptor_pool(self.descriptor_pool, None);
            self.device.destroy_pipeline(self.pipeline, None);
            self.device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            self.device
                .destroy_descriptor_set_layout(self.descriptor_set_layout, None);
            let mut guard = self.allocator.lock().unwrap();
            drop(guard.take());
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

#[cfg(test)]
mod runtime_event_tests {
    use super::{RuntimeEventCollector, VulkanPortableError, VulkanRuntimeEventEvidence};

    #[test]
    fn default_collector_is_all_zero() {
        assert_eq!(
            RuntimeEventCollector::new().finish(),
            VulkanRuntimeEventEvidence::default()
        );
    }

    #[test]
    fn collector_records_uploads_and_bytes() {
        let mut collector = RuntimeEventCollector::new();
        collector.record_upload(12).unwrap();
        collector.record_upload(30).unwrap();

        let evidence = collector.finish();
        assert_eq!(evidence.upload_count, 2);
        assert_eq!(evidence.bytes_uploaded, 42);
        assert_eq!(evidence.dispatch_count, 0);
        assert_eq!(evidence.download_count, 0);
    }

    #[test]
    fn collector_records_independent_execution_events() {
        let mut collector = RuntimeEventCollector::new();
        collector.record_dispatch().unwrap();
        collector.record_submission().unwrap();
        collector.record_fence_wait().unwrap();

        let evidence = collector.finish();
        assert_eq!(evidence.dispatch_count, 1);
        assert_eq!(evidence.submission_count, 1);
        assert_eq!(evidence.fence_wait_count, 1);
        assert_eq!(evidence.upload_count, 0);
        assert_eq!(evidence.download_count, 0);
    }

    #[test]
    fn collector_records_downloads_and_bytes() {
        let mut collector = RuntimeEventCollector::new();
        collector.record_download(16).unwrap();

        let evidence = collector.finish();
        assert_eq!(evidence.download_count, 1);
        assert_eq!(evidence.bytes_downloaded, 16);
        assert_eq!(evidence.upload_count, 0);
    }

    #[test]
    fn collector_rejects_byte_overflow() {
        let mut collector = RuntimeEventCollector::new();
        collector.record_upload(u64::MAX).unwrap();

        assert_eq!(
            collector.record_upload(1),
            Err(VulkanPortableError::SizeOverflow)
        );
    }
}
