#![allow(unsafe_code)]
pub mod async_backend;

pub mod async_compute;
pub mod cooperative_matrix_compute;
pub mod portable_compute;

pub use cooperative_matrix_compute::{
    CooperativeMatrixPipelineState, CooperativeMatrixProperty, VulkanCooperativeMatrixCapabilities,
    VulkanCooperativeMatrixError, verify_cooperative_matrix_spirv,
};
pub use portable_compute::{
    PortableBufferSet, PortableComputeRuntime, RuntimeEventCollector, SubgroupPipelineState,
    VulkanBufferPath, VulkanPortableError, VulkanRuntimeEventEvidence, VulkanSubgroupCapabilities,
    VulkanSubgroupError,
};

/// Returns the SPIR-V bytecode of the compiled cooperative matrix compute shader.
#[must_use]
pub fn get_cooperative_matrix_spirv_bytes() -> &'static [u8] {
    include_bytes!(env!("MATMUL_COOPERATIVE_SPV_PATH"))
}

use ash::vk;
use std::ffi::{CStr, CString};

pub struct VulkanContext {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub physical_device: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue_family_index: u32,
    pub compute_queue: vk::Queue,
}

#[derive(Debug, Clone)]
pub struct VulkanDeviceCapabilities {
    pub name: String,
    pub api_version: String,
    pub driver_version: u32,
    pub subgroup_size: u32,
    pub shader_int8: bool,
    pub shader_int16: bool,
    pub storage_buffer_16bit_access: bool,
}

/// Checks if the Vulkan loader library can be loaded.
#[must_use]
pub fn detect_loader() -> bool {
    // SAFETY: Loading the Vulkan library dynamically is tested for presence.
    // If it fails to load, we return false.
    unsafe { ash::Entry::load().is_ok() }
}

/// Enumerates the names of all Vulkan physical devices.
///
/// # Errors
/// Returns an error if Vulkan instance initialization or device enumeration fails.
pub fn enumerate_devices() -> Result<Vec<String>, String> {
    // SAFETY: Dynamic loading of Vulkan is checked.
    let entry = unsafe {
        ash::Entry::load().map_err(|e| format!("Failed to load Vulkan entry point: {e}"))?
    };

    let app_name = CString::new("TUFF-Coder").map_err(|e| e.to_string())?;
    let app_info = vk::ApplicationInfo::default()
        .application_name(&app_name)
        .api_version(vk::API_VERSION_1_1);
    let create_info = vk::InstanceCreateInfo::default().application_info(&app_info);

    // SAFETY: Creating instance and querying physical devices is safe as we follow Vulkan specs
    // and destroy the instance immediately.
    unsafe {
        let instance = entry
            .create_instance(&create_info, None)
            .map_err(|e| format!("Failed to create local instance: {e}"))?;

        let devices = instance
            .enumerate_physical_devices()
            .map_err(|e| format!("Failed to enumerate physical devices: {e}"))?;

        let mut device_names = Vec::with_capacity(devices.len());
        for &p_device in &devices {
            let props = instance.get_physical_device_properties(p_device);
            let name = CStr::from_ptr(props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned();

            let major = vk::api_version_major(props.api_version);
            let minor = vk::api_version_minor(props.api_version);
            device_names.push(format!("{name} (Vulkan {major}.{minor})"));
        }

        instance.destroy_instance(None);
        Ok(device_names)
    }
}

impl VulkanContext {
    /// Initializes Vulkan context, selecting a compute-capable physical device.
    ///
    /// # Errors
    /// Returns an error string if Vulkan dynamic loading or instance/device initialization fails.
    #[allow(clippy::cast_possible_truncation)]
    pub fn new() -> Result<Self, String> {
        // SAFETY: Loading the Vulkan library dynamically is safe as long as the system has a Vulkan loader.
        // We handle any dynamic loading errors gracefully.
        let entry = unsafe {
            ash::Entry::load().map_err(|e| format!("Failed to load Vulkan entry point: {e}"))?
        };

        let app_name = CString::new("TUFF-Coder").map_err(|e| e.to_string())?;
        let engine_name = CString::new("TUFF-Coder Engine").map_err(|e| e.to_string())?;
        let app_info = vk::ApplicationInfo::default()
            .application_name(&app_name)
            .application_version(vk::make_api_version(0, 1, 0, 0))
            .engine_name(&engine_name)
            .engine_version(vk::make_api_version(0, 1, 0, 0))
            .api_version(vk::API_VERSION_1_1);

        let create_info = vk::InstanceCreateInfo::default().application_info(&app_info);

        // SAFETY: We pass valid pointers to app_info and follow Vulkan spec requirements for instance creation.
        let instance = unsafe { instance_creation_helper(&entry, &create_info)? };

        // SAFETY: Calling physical device enumeration is safe on a valid instance.
        let physical_devices = unsafe {
            instance
                .enumerate_physical_devices()
                .map_err(|e| format!("Failed to enumerate physical devices: {e}"))?
        };

        if physical_devices.is_empty() {
            return Err("No Vulkan-capable physical devices found".to_string());
        }

        let mut selected_device = None;
        let mut selected_queue_family = None;

        for p_device in physical_devices {
            // SAFETY: Calling queue family properties query is safe on a valid physical device.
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

        let physical_device = selected_device
            .ok_or_else(|| "No Vulkan physical device with compute queue found".to_string())?;
        let queue_family_index =
            selected_queue_family.ok_or_else(|| "No compute queue family found".to_string())?;

        let priorities = [1.0_f32];
        let queue_create_info = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family_index)
            .queue_priorities(&priorities);

        let queue_create_infos = [queue_create_info];
        let device_create_info =
            vk::DeviceCreateInfo::default().queue_create_infos(&queue_create_infos);

        // SAFETY: Device creation parameters match requirements of the physical device queue flags.
        let device = unsafe {
            instance
                .create_device(physical_device, &device_create_info, None)
                .map_err(|e| format!("Failed to create Vulkan logical device: {e}"))?
        };

        // SAFETY: Obtaining a queue handle on a valid device and queue family index is safe.
        let compute_queue = unsafe { device.get_device_queue(queue_family_index, 0) };

        Ok(Self {
            entry,
            instance,
            physical_device,
            device,
            queue_family_index,
            compute_queue,
        })
    }

    /// Queries the capabilities of the selected physical device.
    ///
    /// # Errors
    /// Returns an error string if Vulkan query operations fail.
    pub fn query_capabilities(&self) -> Result<VulkanDeviceCapabilities, String> {
        // SAFETY: Calling physical device properties query is safe on a valid physical device.
        let props = unsafe {
            self.instance
                .get_physical_device_properties(self.physical_device)
        };
        let name = unsafe {
            CStr::from_ptr(props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned()
        };

        let major = vk::api_version_major(props.api_version);
        let minor = vk::api_version_minor(props.api_version);
        let patch = vk::api_version_patch(props.api_version);
        let api_version = format!("{major}.{minor}.{patch}");
        let driver_version = props.driver_version;

        // Query subgroup size & 16-bit float / 8-bit int / 16-bit storage features
        let mut subgroup_props = vk::PhysicalDeviceSubgroupProperties::default();
        let mut shader_int8_float16_features =
            vk::PhysicalDeviceShaderFloat16Int8Features::default();
        let mut storage_16bit_features = vk::PhysicalDevice16BitStorageFeatures::default();

        let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut subgroup_props);
        let mut features2 = vk::PhysicalDeviceFeatures2::default()
            .push_next(&mut shader_int8_float16_features)
            .push_next(&mut storage_16bit_features);

        // SAFETY: Physical device capability query is safe and checks Vulkan API version compatibility.
        unsafe {
            self.instance
                .get_physical_device_properties2(self.physical_device, &mut props2);
            self.instance
                .get_physical_device_features2(self.physical_device, &mut features2);
        }

        let subgroup_size = subgroup_props.subgroup_size;
        let shader_int16 = features2.features.shader_int16 == vk::TRUE;

        // By accessing feature properties in features2 first, and then referencing the nested features,
        // we satisfy Rust's borrow checker using NLL without calling drop() on Copy-implementing structs.
        let shader_int8 = shader_int8_float16_features.shader_int8 == vk::TRUE;
        let storage_buffer_16bit_access =
            storage_16bit_features.storage_buffer16_bit_access == vk::TRUE;

        Ok(VulkanDeviceCapabilities {
            name,
            api_version,
            driver_version,
            subgroup_size,
            shader_int8,
            shader_int16,
            storage_buffer_16bit_access,
        })
    }

    /// Runs a minimal compute shader to multiply an input array by 2 and verifies the results.
    ///
    /// # Errors
    /// Returns an error string if any Vulkan resource allocation, pipeline creation, shader execution, or verification step fails.
    #[allow(clippy::too_many_lines)]
    #[allow(clippy::cast_possible_truncation)]
    pub fn run_validation_shader(&self) -> Result<(), String> {
        // SPIR-V bytecode generated for the WGSL multiplier shader
        #[allow(clippy::unreadable_literal)]
        let spv_binary: &[u32] = &[
            119734787, 65536, 28, 27, 0, 131089, 1, 720906, 1599492179, 1599227979, 1919906931,
            1600481121, 1717990754, 1935635045, 1634889588, 1667196263, 1936941420, 0, 393227, 1,
            1280527431, 1685353262, 808793134, 0, 196622, 0, 1, 393231, 5, 13, 1852399981, 0, 10,
            393232, 13, 17, 64, 1, 1, 262215, 4, 6, 4, 262215, 6, 34, 0, 262215, 6, 33, 0, 196679,
            7, 2, 327752, 7, 0, 35, 0, 262215, 10, 11, 28, 131091, 2, 262165, 3, 32, 0, 196637, 4,
            3, 262167, 5, 3, 3, 196638, 7, 4, 262176, 8, 12, 7, 262203, 8, 6, 12, 262176, 11, 1, 5,
            262203, 11, 10, 1, 196641, 14, 2, 262176, 15, 12, 4, 262187, 3, 16, 0, 262187, 3, 18,
            2, 262176, 21, 12, 3, 327734, 2, 13, 0, 14, 131320, 9, 262205, 5, 12, 10, 327745, 15,
            17, 6, 16, 131321, 19, 131320, 19, 327761, 3, 20, 12, 0, 327761, 3, 22, 12, 0, 327745,
            21, 23, 17, 22, 262205, 3, 24, 23, 327812, 3, 25, 24, 18, 327745, 21, 26, 17, 20,
            196670, 26, 25, 65789, 65592,
        ];

        let shader_module_create_info = vk::ShaderModuleCreateInfo::default().code(spv_binary);

        // SAFETY: Creating a shader module with a valid SPIR-V binary is safe.
        let shader_module = unsafe {
            self.device
                .create_shader_module(&shader_module_create_info, None)
                .map_err(|e| format!("Failed to create shader module: {e}"))?
        };

        // Create Descriptor Set Layout
        let binding = vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE);

        let bindings = [binding];
        let layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);

        // SAFETY: Parameters match Vulkan specification guidelines for descriptor set layout creation.
        let descriptor_set_layout = unsafe {
            self.device
                .create_descriptor_set_layout(&layout_info, None)
                .map_err(|e| format!("Failed to create descriptor set layout: {e}"))?
        };

        // Create Pipeline Layout
        let layouts = [descriptor_set_layout];
        let pipeline_layout_info = vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts);

        // SAFETY: Layout parameters are valid and bounded.
        let pipeline_layout = unsafe {
            self.device
                .create_pipeline_layout(&pipeline_layout_info, None)
                .map_err(|e| format!("Failed to create pipeline layout: {e}"))?
        };

        // Create Compute Pipeline
        let entry_point = CString::new("main").map_err(|e| e.to_string())?;
        let stage_info = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(shader_module)
            .name(&entry_point);

        let pipeline_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage_info)
            .layout(pipeline_layout);

        let pipeline_infos = [pipeline_info];
        // SAFETY: Allocating a compute pipeline on a valid pipeline layout and shader module is safe.
        let pipelines = unsafe {
            self.device
                .create_compute_pipelines(vk::PipelineCache::null(), &pipeline_infos, None)
                .map_err(|(_, e)| format!("Failed to create compute pipeline: {e}"))?
        };
        let pipeline = pipelines[0];

        // Allocate test buffer memory using gpu-allocator
        let buffer_size = 64 * 4; // 64 u32s
        let buffer_create_info = vk::BufferCreateInfo::default()
            .size(buffer_size)
            .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);

        // SAFETY: Buffer creation arguments are valid and properly sized.
        let buffer = unsafe {
            self.device
                .create_buffer(&buffer_create_info, None)
                .map_err(|e| format!("Failed to create buffer: {e}"))?
        };

        // SAFETY: Retrieving buffer memory requirements is safe on a valid buffer.
        let memory_requirements = unsafe { self.device.get_buffer_memory_requirements(buffer) };

        let mut allocator =
            gpu_allocator::vulkan::Allocator::new(&gpu_allocator::vulkan::AllocatorCreateDesc {
                instance: self.instance.clone(),
                device: self.device.clone(),
                physical_device: self.physical_device,
                debug_settings: gpu_allocator::AllocatorDebugSettings::default(),
                buffer_device_address: false,
                allocation_sizes: gpu_allocator::AllocationSizes::default(),
            })
            .map_err(|e| format!("Failed to create GPU allocator: {e}"))?;

        let allocation = allocator
            .allocate(&gpu_allocator::vulkan::AllocationCreateDesc {
                name: "tuff-coder-test-buffer",
                requirements: memory_requirements,
                location: gpu_allocator::MemoryLocation::CpuToGpu,
                linear: true,
                allocation_scheme: gpu_allocator::vulkan::AllocationScheme::GpuAllocatorManaged,
            })
            .map_err(|e| format!("Failed to allocate buffer memory: {e}"))?;

        // SAFETY: Binding memory is safe because the buffer and allocator are compatible.
        unsafe {
            self.device
                .bind_buffer_memory(buffer, allocation.memory(), allocation.offset())
                .map_err(|e| format!("Failed to bind buffer memory: {e}"))?;
        }

        // Initialize elements 1..=64
        let raw_ptr = allocation
            .mapped_ptr()
            .ok_or("Failed to map memory")?
            .as_ptr();
        // SAFETY: Pointer is valid, aligned, and properly bounded within CpuToGpu allocation.
        unsafe {
            let data_slice = std::slice::from_raw_parts_mut(raw_ptr.cast::<u32>(), 64);
            for (i, val) in data_slice.iter_mut().enumerate() {
                *val = i as u32 + 1;
            }
        }

        // Create descriptor pool & descriptor set
        let pool_size = vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1);
        let pool_sizes = [pool_size];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&pool_sizes);

        // SAFETY: Descriptor pool creation matches standard constraints.
        let descriptor_pool = unsafe {
            self.device
                .create_descriptor_pool(&pool_info, None)
                .map_err(|e| format!("Failed to create descriptor pool: {e}"))?
        };

        let layouts = [descriptor_set_layout];
        let set_alloc_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&layouts);

        // SAFETY: Allocating descriptor sets on a valid pool and layout is safe.
        let descriptor_sets = unsafe {
            self.device
                .allocate_descriptor_sets(&set_alloc_info)
                .map_err(|e| format!("Failed to allocate descriptor set: {e}"))?
        };
        let descriptor_set = descriptor_sets[0];

        let buffer_info = vk::DescriptorBufferInfo::default()
            .buffer(buffer)
            .offset(0)
            .range(vk::WHOLE_SIZE);
        let buffer_infos = [buffer_info];

        let write_set = vk::WriteDescriptorSet::default()
            .dst_set(descriptor_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .buffer_info(&buffer_infos);
        let write_sets = [write_set];

        // SAFETY: Updating descriptor set with active buffer references is safe.
        unsafe {
            self.device.update_descriptor_sets(&write_sets, &[]);
        }

        // Create command pool & command buffer
        let cmd_pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(self.queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);

        // SAFETY: Command pool is bound to the verified compute queue family index.
        let command_pool = unsafe {
            self.device
                .create_command_pool(&cmd_pool_info, None)
                .map_err(|e| format!("Failed to create command pool: {e}"))?
        };

        let cmd_alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);

        // SAFETY: Allocating command buffers is safe on a valid command pool.
        let command_buffers = unsafe {
            self.device
                .allocate_command_buffers(&cmd_alloc_info)
                .map_err(|e| format!("Failed to allocate command buffer: {e}"))?
        };
        let command_buffer = command_buffers[0];

        // Record execution
        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        // SAFETY: Record sequence follows correct Vulkan command buffer constraints.
        unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
                .map_err(|e| format!("Failed to begin command buffer recording: {e}"))?;

            self.device
                .cmd_bind_pipeline(command_buffer, vk::PipelineBindPoint::COMPUTE, pipeline);

            let sets = [descriptor_set];
            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::COMPUTE,
                pipeline_layout,
                0,
                &sets,
                &[],
            );

            self.device.cmd_dispatch(command_buffer, 1, 1, 1);

            self.device
                .end_command_buffer(command_buffer)
                .map_err(|e| format!("Failed to end command buffer recording: {e}"))?;
        }

        // Submit to queue and wait
        let buffers = [command_buffer];
        let submit_info = vk::SubmitInfo::default().command_buffers(&buffers);
        let submits = [submit_info];

        // SAFETY: Submitting queue workload and waiting for execution completion is safe.
        unsafe {
            self.device
                .queue_submit(self.compute_queue, &submits, vk::Fence::null())
                .map_err(|e| format!("Failed to submit compute workload: {e}"))?;

            self.device
                .queue_wait_idle(self.compute_queue)
                .map_err(|e| format!("Failed to wait for compute queue idle: {e}"))?;
        }

        // Verify outputs
        let verify_ptr = allocation
            .mapped_ptr()
            .ok_or("Failed to map verification memory")?
            .as_ptr();
        // SAFETY: Memory access is bounded and safe on mapped memory.
        unsafe {
            let data_slice = std::slice::from_raw_parts(verify_ptr.cast::<u32>(), 64);
            for (i, &val) in data_slice.iter().enumerate() {
                let expected = (i as u32 + 1) * 2;
                if val != expected {
                    return Err(format!(
                        "Vulkan execution verification failed at index {i}: expected {expected}, got {val}"
                    ));
                }
            }
        }

        // Cleanup
        // SAFETY: Destroying resources in reverse creation order is required by Vulkan specs.
        unsafe {
            self.device.destroy_command_pool(command_pool, None);
            self.device.destroy_descriptor_pool(descriptor_pool, None);
            allocator
                .free(allocation)
                .map_err(|e| format!("Failed to free allocation: {e}"))?;
            self.device.destroy_buffer(buffer, None);
            self.device.destroy_pipeline(pipeline, None);
            self.device.destroy_pipeline_layout(pipeline_layout, None);
            self.device
                .destroy_descriptor_set_layout(descriptor_set_layout, None);
            self.device.destroy_shader_module(shader_module, None);
        }

        Ok(())
    }
}

// SAFETY: Custom entry/instance wrapper is safe, wrapping unsafe instance creation.
unsafe fn instance_creation_helper(
    entry: &ash::Entry,
    create_info: &vk::InstanceCreateInfo<'_>,
) -> Result<ash::Instance, String> {
    unsafe {
        entry
            .create_instance(create_info, None)
            .map_err(|e| format!("Failed to create Vulkan instance: {e}"))
    }
}

impl Drop for VulkanContext {
    fn drop(&mut self) {
        // SAFETY: Destroying Vulkan logical device and instance handles on drop is required to avoid memory leaks.
        unsafe {
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct VulkanProbeDevice {
    pub name: String,
    pub api_version: String,
    pub driver_version: u32,
    pub extensions: Vec<String>,
    pub has_compute_queue: bool,
    pub subgroup_size: u32,
    pub subgroup_supported_stages: vk::ShaderStageFlags,
    pub subgroup_supported_operations: vk::SubgroupFeatureFlags,
    pub shader_int8: bool,
    pub shader_int16: bool,
    pub storage_buffer_16bit_access: bool,
    pub has_subgroup_extended_types: bool,
    pub has_cooperative_matrix_khr: bool,
    pub has_cooperative_matrix_nv: bool,
    pub cooperative_matrix_properties_khr: Vec<CooperativeMatrixPropertiesKHR>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CooperativeMatrixPropertiesKHR {
    pub m_size: u32,
    pub n_size: u32,
    pub k_size: u32,
    pub a_type: i32,
    pub b_type: i32,
    pub c_type: i32,
    pub result_type: i32,
    pub scope: i32,
}

/// Probes and queries capabilities of all available Vulkan physical devices.
///
/// # Errors
/// Returns an error string if Vulkan loader fails or instance creation fails.
#[allow(clippy::too_many_lines)]
pub fn probe_devices() -> Result<Vec<VulkanProbeDevice>, String> {
    // SAFETY: Loading the Vulkan library dynamically is safe as long as the system has a Vulkan loader.
    let entry = unsafe {
        ash::Entry::load().map_err(|e| format!("Failed to load Vulkan entry point: {e}"))?
    };

    let app_name = CString::new("TUFF-Coder").map_err(|e| e.to_string())?;
    let app_info = vk::ApplicationInfo::default()
        .application_name(&app_name)
        .api_version(vk::API_VERSION_1_1);
    let create_info = vk::InstanceCreateInfo::default().application_info(&app_info);

    // SAFETY: Creating instance is safe as we follow Vulkan specs and destroy it inside the block.
    unsafe {
        let instance = entry
            .create_instance(&create_info, None)
            .map_err(|e| format!("Failed to create local instance: {e}"))?;

        let physical_devices = instance
            .enumerate_physical_devices()
            .map_err(|e| format!("Failed to enumerate physical devices: {e}"))?;

        let mut probed_devices = Vec::with_capacity(physical_devices.len());

        for p_device in physical_devices {
            // Get physical device properties
            let props = instance.get_physical_device_properties(p_device);
            let name = CStr::from_ptr(props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned();

            let major = vk::api_version_major(props.api_version);
            let minor = vk::api_version_minor(props.api_version);
            let patch = vk::api_version_patch(props.api_version);
            let api_version = format!("{major}.{minor}.{patch}");
            let driver_version = props.driver_version;

            // Enumerate device extensions
            let extensions = match instance.enumerate_device_extension_properties(p_device) {
                Ok(exts) => exts,
                Err(e) => {
                    instance.destroy_instance(None);
                    return Err(format!("Failed to enumerate device extensions: {e}"));
                }
            };

            let mut extension_names = Vec::new();
            for ext in &extensions {
                let ext_name = CStr::from_ptr(ext.extension_name.as_ptr())
                    .to_string_lossy()
                    .into_owned();
                extension_names.push(ext_name);
            }

            let has_subgroup_extended_types = extension_names
                .iter()
                .any(|name| name == "VK_KHR_shader_subgroup_extended_types");
            let has_cooperative_matrix_khr = extension_names
                .iter()
                .any(|name| name == "VK_KHR_cooperative_matrix");
            let has_cooperative_matrix_nv = extension_names
                .iter()
                .any(|name| name == "VK_NV_cooperative_matrix");

            // Check compute queue family
            let queue_families = instance.get_physical_device_queue_family_properties(p_device);
            let has_compute_queue = queue_families
                .iter()
                .any(|properties| properties.queue_flags.contains(vk::QueueFlags::COMPUTE));

            // Query subgroup properties and features
            let mut subgroup_props = vk::PhysicalDeviceSubgroupProperties::default();
            let mut shader_int8_float16_features =
                vk::PhysicalDeviceShaderFloat16Int8Features::default();
            let mut storage_16bit_features = vk::PhysicalDevice16BitStorageFeatures::default();

            let mut props2 =
                vk::PhysicalDeviceProperties2::default().push_next(&mut subgroup_props);
            let mut features2 = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut shader_int8_float16_features)
                .push_next(&mut storage_16bit_features);

            instance.get_physical_device_properties2(p_device, &mut props2);
            instance.get_physical_device_features2(p_device, &mut features2);

            let subgroup_size = subgroup_props.subgroup_size;
            let subgroup_supported_stages = subgroup_props.supported_stages;
            let subgroup_supported_operations = subgroup_props.supported_operations;
            let shader_int16 = features2.features.shader_int16 == vk::TRUE;

            let shader_int8 = shader_int8_float16_features.shader_int8 == vk::TRUE;
            let storage_buffer_16bit_access =
                storage_16bit_features.storage_buffer16_bit_access == vk::TRUE;

            // Query KHR cooperative matrix properties if supported
            let mut cooperative_matrix_properties_khr = Vec::new();
            if has_cooperative_matrix_khr {
                let coop_matrix_ext =
                    ash::khr::cooperative_matrix::Instance::new(&entry, &instance);
                if let Ok(properties) =
                    coop_matrix_ext.get_physical_device_cooperative_matrix_properties(p_device)
                {
                    for prop in properties {
                        cooperative_matrix_properties_khr.push(CooperativeMatrixPropertiesKHR {
                            m_size: prop.m_size,
                            n_size: prop.n_size,
                            k_size: prop.k_size,
                            a_type: prop.a_type.as_raw(),
                            b_type: prop.b_type.as_raw(),
                            c_type: prop.c_type.as_raw(),
                            result_type: prop.result_type.as_raw(),
                            scope: prop.scope.as_raw(),
                        });
                    }
                }
            }

            probed_devices.push(VulkanProbeDevice {
                name,
                api_version,
                driver_version,
                extensions: extension_names,
                has_compute_queue,
                subgroup_size,
                subgroup_supported_stages,
                subgroup_supported_operations,
                shader_int8,
                shader_int16,
                storage_buffer_16bit_access,
                has_subgroup_extended_types,
                has_cooperative_matrix_khr,
                has_cooperative_matrix_nv,
                cooperative_matrix_properties_khr,
            });
        }

        instance.destroy_instance(None);
        Ok(probed_devices)
    }
}
