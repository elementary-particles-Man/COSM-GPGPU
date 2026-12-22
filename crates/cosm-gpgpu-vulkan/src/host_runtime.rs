use std::collections::{BTreeMap, HashMap};
use std::env;
use std::ffi::{CStr, CString};
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ash::util::Align;
use ash::{vk, Device, Entry, Instance};
use parking_lot::Mutex;
use tokio::time::sleep;

pub use tuff_core::gpu_contract::{
    GpgpuCompletionDescriptor, GpgpuRequestDescriptor, GpuExecutionPath, GpuFallbackReason,
    GpuPrefilter, GpuTelemetrySnapshot, GpuWorkloadClass, GPGPU_FALLBACK_REASON_NONE,
};

pub mod backend_resolver;
pub mod kernel_boundary;

use backend_resolver::{GpgpuBackendKind, GpgpuBackendResolver};
use kernel_boundary::KernelGpgpuBoundary;

const DEFAULT_PACKET_MIN_BATCH_BYTES: usize = 32 * 1024;
const DEFAULT_MAINTENANCE_MIN_BATCH_BYTES: usize = 64 * 1024;
const DEFAULT_AUDIT_MIN_BATCH_BYTES: usize = 16 * 1024;
const DEFAULT_BULK_MIN_BATCH_BYTES: usize = 64 * 1024;
const DEFAULT_GRAPHICS_MIN_BATCH_BYTES: usize = 0; // Always allow graphics
const DEFAULT_TIMEOUT_MS: u64 = 250;
const MIN_PENDING_POLL_MS: u64 = 1;
const SHARED_DESCRIPTOR_SET_CAPACITY: u32 = 64;
static NEXT_RUNTIME_REQUEST_ID: AtomicU64 = AtomicU64::new(1);
#[cfg(test)]
static NEXT_TEST_FILE_ID: AtomicU64 = AtomicU64::new(1);

// SPIR-V for a simple compute shader that increments each element in a buffer
const COMPUTE_SHADER_BYTES: &[u8] = include_bytes!("shader.spv");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuffGpgpuBackendState {
    Uninitialized,
    Ready,
    Disabled,
    Faulted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanPollStatus {
    Pending,
    Completed,
    TimedOut,
    Missing,
}

#[derive(Debug, Clone)]
pub struct TuffGpgpuBackendConfig {
    pub enable_vulkan: bool,
    pub packet_preclassification_min_batch_bytes: usize,
    pub maintenance_hashing_min_batch_bytes: usize,
    pub audit_scan_min_batch_bytes: usize,
    pub bulk_prefilter_min_batch_bytes: usize,
    pub graphics_min_batch_bytes: usize,
    pub scene_hashing_min_batch_bytes: usize,
    pub surface_registry_scan_min_batch_bytes: usize,
    pub selection_audit_min_batch_bytes: usize,
    pub frame_preflight_min_batch_bytes: usize,
    pub bulk_memory_scan_min_batch_bytes: usize,
    pub submit_timeout: Duration,
}

impl Default for TuffGpgpuBackendConfig {
    fn default() -> Self {
        Self {
            enable_vulkan: env::var("KAIRO_VULKAN_DISABLE").is_err(),
            packet_preclassification_min_batch_bytes: DEFAULT_PACKET_MIN_BATCH_BYTES,
            maintenance_hashing_min_batch_bytes: DEFAULT_MAINTENANCE_MIN_BATCH_BYTES,
            audit_scan_min_batch_bytes: DEFAULT_AUDIT_MIN_BATCH_BYTES,
            bulk_prefilter_min_batch_bytes: DEFAULT_BULK_MIN_BATCH_BYTES,
            graphics_min_batch_bytes: DEFAULT_GRAPHICS_MIN_BATCH_BYTES,
            scene_hashing_min_batch_bytes: 4096,
            surface_registry_scan_min_batch_bytes: 4096,
            selection_audit_min_batch_bytes: 4096,
            frame_preflight_min_batch_bytes: 4096,
            bulk_memory_scan_min_batch_bytes: 4096,
            submit_timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TuffGpgpuBackendCapabilities {
    pub compute_available: bool,
    pub transfer_available: bool,
    pub driver_name: String,
    pub device_name: String,
}

impl Default for TuffGpgpuBackendCapabilities {
    fn default() -> Self {
        Self {
            compute_available: false,
            transfer_available: false,
            driver_name: "cpu-fallback-contract".to_string(),
            device_name: "unbound".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VulkanBatchSubmission {
    pub workload_class: GpuWorkloadClass,
    pub payload_len: usize,
    pub surface_words: Option<Vec<u32>>,
    pub timeout: Duration,
    pub requires_zeroize: bool,
    pub allows_gpu: bool,
    pub logical_item_count: usize,
    pub byte_stride: usize,
    pub debug_label: Option<String>,
}

impl VulkanBatchSubmission {
    pub fn basic(workload_class: GpuWorkloadClass, payload_len: usize) -> Self {
        Self {
            workload_class,
            payload_len,
            surface_words: None,
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            requires_zeroize: false,
            allows_gpu: true,
            logical_item_count: 0,
            byte_stride: 1,
            debug_label: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VulkanBatchHandle {
    pub id: u64,
}

#[derive(Debug, Clone)]
pub struct VulkanBatchResult {
    pub handle: VulkanBatchHandle,
    pub path: GpuExecutionPath,
    pub workload: GpuWorkloadClass,
    pub fallback_reason: Option<GpuFallbackReason>,
    pub completed_at: Instant,
    pub processed_bytes: usize,
    pub processed_items: usize,
    pub elapsed: Duration,
}

pub struct GpgpuRuntime {
    resolver: GpgpuBackendResolver,
    kernel_boundary: KernelGpgpuBoundary,
    local_backend: TuffGpgpuBackend,
}

#[derive(Debug, Clone)]
pub struct GpgpuRequest {
    pub workload: GpuWorkloadClass,
    pub payload_addr: u64,
    pub payload_len: usize,
    pub flags: u32,
}

#[derive(Debug, Clone)]
pub struct GpgpuResult {
    pub request_id: u64,
    pub path: GpuExecutionPath,
    pub processed_bytes: usize,
    pub processed_items: usize,
    pub fallback_reason: Option<GpuFallbackReason>,
}

impl GpgpuRuntime {
    pub fn new(config: TuffGpgpuBackendConfig) -> Self {
        Self {
            resolver: GpgpuBackendResolver::new(&config),
            kernel_boundary: KernelGpgpuBoundary::new(),
            local_backend: TuffGpgpuBackend::new(config),
        }
    }

    pub fn initialize(&self) -> TuffGpgpuBackendCapabilities {
        self.local_backend.initialize()
    }

    pub async fn submit(&self, request: GpgpuRequest) -> GpgpuResult {
        let (backend, auth) = self.resolver.resolve_backend_checked(request.workload);
        let request_id = NEXT_RUNTIME_REQUEST_ID.fetch_add(1, Ordering::Relaxed);

        match backend {
            GpgpuBackendKind::KernelBoundary => {
                let descriptor = GpgpuRequestDescriptor {
                    request_id,
                    workload: request.workload,
                    payload_addr: request.payload_addr,
                    payload_len: request.payload_len as u64,
                    flags: request.flags,
                    policy_epoch: 0,
                };
                match self.kernel_boundary.submit(descriptor) {
                    Ok(comp) => GpgpuResult {
                        request_id: comp.request_id,
                        path: comp.path,
                        processed_bytes: comp.processed_bytes as usize,
                        processed_items: comp.processed_items as usize,
                        fallback_reason: GpuFallbackReason::from_abi(comp.fallback_reason),
                    },
                    Err(reason) => GpgpuResult {
                        request_id,
                        path: GpuExecutionPath::CpuFallback,
                        processed_bytes: 0,
                        processed_items: 0,
                        fallback_reason: Some(reason),
                    },
                }
            }
            GpgpuBackendKind::LocalVulkan => {
                let submission =
                    VulkanBatchSubmission::basic(request.workload, request.payload_len);
                let handle = self.local_backend.submit_batch(submission);
                let result = self.local_backend.wait_for_completion(handle).await;
                GpgpuResult {
                    request_id,
                    path: result.path,
                    processed_bytes: result.processed_bytes,
                    processed_items: result.processed_items,
                    fallback_reason: result.fallback_reason,
                }
            }
            GpgpuBackendKind::CpuFallback => {
                let (processed_bytes, processed_items, reason) = match auth {
                    BackendAuthorization::ManifestNotVerified
                    | BackendAuthorization::WorkloadNotAllowed => {
                        (0, 0, GpuFallbackReason::SubmissionRejected)
                    }
                    BackendAuthorization::LocalVulkanDisabled
                    | BackendAuthorization::Authorized => (
                        request.payload_len,
                        1,
                        GpuFallbackReason::RuntimeUnavailable,
                    ),
                };
                GpgpuResult {
                    request_id,
                    path: GpuExecutionPath::CpuFallback,
                    processed_bytes,
                    processed_items,
                    fallback_reason: Some(reason),
                }
            }
        }
    }

    pub fn preclassify(&self, workload: GpuWorkloadClass, payload_len: usize) -> GpuExecutionPath {
        let (backend, auth) = self.resolver.resolve_backend_checked(workload);
        match (backend, auth) {
            (GpgpuBackendKind::KernelBoundary, BackendAuthorization::Authorized) => {
                GpuExecutionPath::GpuBoundary
            }
            (GpgpuBackendKind::LocalVulkan, BackendAuthorization::Authorized) => {
                self.local_backend.preclassify(workload, payload_len)
            }
            _ => GpuExecutionPath::CpuFallback,
        }
    }

    pub async fn preclassify_async(
        &self,
        workload: GpuWorkloadClass,
        payload_len: usize,
    ) -> GpuExecutionPath {
        self.preclassify(workload, payload_len)
    }

    pub async fn hash_batch(&self, addr: u64, len: usize) -> GpgpuResult {
        self.submit(GpgpuRequest {
            workload: GpuWorkloadClass::BulkHashing,
            payload_addr: addr,
            payload_len: len,
            flags: 0,
        })
        .await
    }

    pub async fn scene_hash(&self, addr: u64, len: usize) -> GpgpuResult {
        self.submit(GpgpuRequest {
            workload: GpuWorkloadClass::SceneHashing,
            payload_addr: addr,
            payload_len: len,
            flags: 0,
        })
        .await
    }
}

impl GpuPrefilter for TuffGpgpuBackend {
    fn preclassify(&self, workload: GpuWorkloadClass, payload_len: usize) -> GpuExecutionPath {
        let inner = self.inner.lock();
        let submission = VulkanBatchSubmission::basic(workload, payload_len);
        if let Some(_) = self.preflight_fallback_reason(&inner, &submission) {
            GpuExecutionPath::CpuFallback
        } else {
            // Ideally we'd actually try to submit but preclassify is often a lightweight hint
            if inner.state == TuffGpgpuBackendState::Ready && inner.capabilities.compute_available {
                GpuExecutionPath::Gpu
            } else {
                GpuExecutionPath::CpuFallback
            }
        }
    }

    fn telemetry(&self) -> GpuTelemetrySnapshot {
        let inner = self.inner.lock();
        inner.telemetry.clone()
    }
}

pub struct TuffGpgpuBackend {
    config: TuffGpgpuBackendConfig,
    inner: Mutex<TuffGpgpuBackendInner>,
}

const MAX_QUARANTINED_SUBMISSIONS: usize = 64;
const MAX_QUARANTINED_BYTES: u64 = 256 * 1024 * 1024;

struct TuffGpgpuBackendInner {
    state: TuffGpgpuBackendState,
    capabilities: TuffGpgpuBackendCapabilities,

    _entry: Option<Entry>,
    instance: Option<Instance>,
    device: Option<Device>,
    physical_device: vk::PhysicalDevice,
    compute_queue: vk::Queue,
    queue_family_index: u32,

    compute_pipeline: vk::Pipeline,
    pipeline_layout: vk::PipelineLayout,
    descriptor_set_layout: vk::DescriptorSetLayout,
    descriptor_pool: vk::DescriptorPool,
    command_pool: vk::CommandPool,

    next_submission_id: u64,
    submissions: HashMap<u64, VulkanStoredSubmission>,
    quarantined_submissions: HashMap<u64, VulkanStoredSubmission>,
    telemetry: GpuTelemetrySnapshot,
}

struct VulkanStoredSubmission {
    workload: GpuWorkloadClass,
    path: GpuExecutionPath,
    fallback_reason: Option<GpuFallbackReason>,
    fence: vk::Fence,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    descriptor_set: vk::DescriptorSet,
    command_buffer: vk::CommandBuffer,
    descriptor_pool: vk::DescriptorPool,
    command_pool: vk::CommandPool,
    size: vk::DeviceSize,
    requires_zeroize: bool,
    deadline: Instant,
    completed_at: Option<Instant>,
    logical_item_count: usize,
    started_at: Instant,
}

impl TuffGpgpuBackend {
    pub fn new(config: TuffGpgpuBackendConfig) -> Self {
        Self {
            config,
            inner: Mutex::new(TuffGpgpuBackendInner {
                state: TuffGpgpuBackendState::Uninitialized,
                capabilities: TuffGpgpuBackendCapabilities::default(),
                _entry: None,
                instance: None,
                device: None,
                physical_device: vk::PhysicalDevice::null(),
                compute_queue: vk::Queue::null(),
                queue_family_index: 0,
                compute_pipeline: vk::Pipeline::null(),
                pipeline_layout: vk::PipelineLayout::null(),
                descriptor_set_layout: vk::DescriptorSetLayout::null(),
                descriptor_pool: vk::DescriptorPool::null(),
                command_pool: vk::CommandPool::null(),
                next_submission_id: 1,
                submissions: HashMap::new(),
                quarantined_submissions: HashMap::new(),
                telemetry: GpuTelemetrySnapshot {
                    total_submissions: 0,
                    gpu_submissions: 0,
                    cpu_fallback_submissions: 0,
                    completed_submissions: 0,
                    timeout_count: 0,
                    missing_count: 0,
                    processed_bytes_total: 0,
                    processed_items_total: 0,
                    elapsed_micros_total: 0,
                    workload_submissions: BTreeMap::new(),
                    workload_completions: BTreeMap::new(),
                    fallback_reasons: BTreeMap::new(),
                },
            }),
        }
    }

    pub fn telemetry_snapshot(&self) -> GpuTelemetrySnapshot {
        self.telemetry()
    }

    pub fn reset_telemetry(&self) {
        let mut inner = self.inner.lock();
        inner.telemetry = GpuTelemetrySnapshot {
            total_submissions: 0,
            gpu_submissions: 0,
            cpu_fallback_submissions: 0,
            completed_submissions: 0,
            timeout_count: 0,
            missing_count: 0,
            processed_bytes_total: 0,
            processed_items_total: 0,
            elapsed_micros_total: 0,
            workload_submissions: BTreeMap::new(),
            workload_completions: BTreeMap::new(),
            fallback_reasons: BTreeMap::new(),
        };
    }

    pub fn initialize(&self) -> TuffGpgpuBackendCapabilities {
        let mut inner = self.inner.lock();
        if !self.config.enable_vulkan {
            inner.state = TuffGpgpuBackendState::Disabled;
            return inner.capabilities.clone();
        }

        match self.try_init(&mut inner) {
            Ok(_) => {
                inner.state = TuffGpgpuBackendState::Ready;
                inner.capabilities.compute_available = true;
                log::info!(
                    "vulkan-backend: initialized on device={}",
                    inner.capabilities.device_name
                );
            }
            Err(e) => {
                inner.state = TuffGpgpuBackendState::Faulted;
                log::error!("vulkan-backend: initialization failed: {:?}", e);
            }
        }

        inner.capabilities.clone()
    }

    fn try_init(
        &self,
        inner: &mut TuffGpgpuBackendInner,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let entry = unsafe { Entry::load()? };
        let app_name = CString::new("Waybroker")?;
        let engine_name = CString::new("TUFF-Xwin")?;

        let app_info = vk::ApplicationInfo::builder()
            .application_name(&app_name)
            .engine_name(&engine_name)
            .api_version(vk::API_VERSION_1_0);

        let create_info = vk::InstanceCreateInfo::builder().application_info(&app_info);
        let instance = unsafe { entry.create_instance(&create_info, None)? };

        let pdevices = unsafe { instance.enumerate_physical_devices()? };
        let (pdevice, q_index) = pdevices
            .iter()
            .find_map(|&p| {
                let props = unsafe { instance.get_physical_device_queue_family_properties(p) };
                props.iter().enumerate().find_map(|(i, q)| {
                    if q.queue_flags.contains(vk::QueueFlags::COMPUTE) {
                        Some((p, i as u32))
                    } else {
                        None
                    }
                })
            })
            .ok_or("No compute-capable GPU found")?;

        let device_props = unsafe { instance.get_physical_device_properties(pdevice) };
        inner.capabilities.device_name = unsafe {
            CStr::from_ptr(device_props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned()
        };
        inner.capabilities.driver_name = "vulkan-ash-v1".to_string();

        let queue_info = [vk::DeviceQueueCreateInfo::builder()
            .queue_family_index(q_index)
            .queue_priorities(&[1.0])
            .build()];

        let device_create_info = vk::DeviceCreateInfo::builder().queue_create_infos(&queue_info);
        let device = unsafe { instance.create_device(pdevice, &device_create_info, None)? };
        let queue = unsafe { device.get_device_queue(q_index, 0) };

        let desc_layout_bindings = [vk::DescriptorSetLayoutBinding::builder()
            .binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .build()];
        let desc_layout_info =
            vk::DescriptorSetLayoutCreateInfo::builder().bindings(&desc_layout_bindings);
        let desc_layout = unsafe { device.create_descriptor_set_layout(&desc_layout_info, None)? };

        let layouts = [desc_layout];
        let pipeline_layout_info = vk::PipelineLayoutCreateInfo::builder().set_layouts(&layouts);
        let pipeline_layout =
            unsafe { device.create_pipeline_layout(&pipeline_layout_info, None)? };

        let descriptor_pool_sizes = [vk::DescriptorPoolSize::builder()
            .ty(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(SHARED_DESCRIPTOR_SET_CAPACITY)
            .build()];
        let descriptor_pool_info = vk::DescriptorPoolCreateInfo::builder()
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET)
            .max_sets(SHARED_DESCRIPTOR_SET_CAPACITY)
            .pool_sizes(&descriptor_pool_sizes);
        let descriptor_pool =
            unsafe { device.create_descriptor_pool(&descriptor_pool_info, None)? };

        let shader_module_info = vk::ShaderModuleCreateInfo::builder().code(unsafe {
            let (prefix, code, suffix) = COMPUTE_SHADER_BYTES.align_to::<u32>();
            if !prefix.is_empty() || !suffix.is_empty() {
                return Err("Shader bytes not aligned".into());
            }
            code
        });
        let shader_module = unsafe { device.create_shader_module(&shader_module_info, None)? };

        let main_cstr = CString::new("main")?;
        let shader_stage_info = vk::PipelineShaderStageCreateInfo::builder()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(shader_module)
            .name(&main_cstr);

        let compute_pipeline_info = vk::ComputePipelineCreateInfo::builder()
            .stage(shader_stage_info.build())
            .layout(pipeline_layout);

        let compute_pipelines = unsafe {
            device
                .create_compute_pipelines(
                    vk::PipelineCache::null(),
                    &[compute_pipeline_info.build()],
                    None,
                )
                .map_err(|(_, e)| e)?
        };
        let compute_pipeline = compute_pipelines[0];

        unsafe { device.destroy_shader_module(shader_module, None) };

        let pool_info = vk::CommandPoolCreateInfo::builder()
            .queue_family_index(q_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let pool = unsafe { device.create_command_pool(&pool_info, None)? };

        inner._entry = Some(entry);
        inner.instance = Some(instance);
        inner.device = Some(device);
        inner.physical_device = pdevice;
        inner.compute_queue = queue;
        inner.queue_family_index = q_index;
        inner.compute_pipeline = compute_pipeline;
        inner.pipeline_layout = pipeline_layout;
        inner.descriptor_set_layout = desc_layout;
        inner.descriptor_pool = descriptor_pool;
        inner.command_pool = pool;

        Ok(())
    }

    fn min_batch_bytes_for_workload(&self, workload: GpuWorkloadClass) -> usize {
        match workload {
            GpuWorkloadClass::MaintenanceHashing => self.config.maintenance_hashing_min_batch_bytes,
            GpuWorkloadClass::AuditScan => self.config.audit_scan_min_batch_bytes,
            GpuWorkloadClass::PacketPreclassification => {
                self.config.packet_preclassification_min_batch_bytes
            }
            GpuWorkloadClass::BulkPrefilter => self.config.bulk_prefilter_min_batch_bytes,
            GpuWorkloadClass::Graphics => self.config.graphics_min_batch_bytes,
            GpuWorkloadClass::SceneHashing => self.config.scene_hashing_min_batch_bytes,
            GpuWorkloadClass::SurfaceRegistryScan => {
                self.config.surface_registry_scan_min_batch_bytes
            }
            GpuWorkloadClass::SelectionAudit => self.config.selection_audit_min_batch_bytes,
            GpuWorkloadClass::FramePreflight => self.config.frame_preflight_min_batch_bytes,
            GpuWorkloadClass::BulkMemoryScan => self.config.bulk_memory_scan_min_batch_bytes,
            _ => 4096,
        }
    }

    fn preflight_fallback_reason(
        &self,
        inner: &TuffGpgpuBackendInner,
        submission: &VulkanBatchSubmission,
    ) -> Option<GpuFallbackReason> {
        match inner.state {
            TuffGpgpuBackendState::Uninitialized => return Some(GpuFallbackReason::NotInitialized),
            TuffGpgpuBackendState::Disabled => return Some(GpuFallbackReason::DisabledByPolicy),
            TuffGpgpuBackendState::Faulted => return Some(GpuFallbackReason::DriverUnavailable),
            TuffGpgpuBackendState::Ready => {}
        }

        if !submission.allows_gpu {
            return Some(GpuFallbackReason::DisabledByPolicy);
        }

        if !inner.capabilities.compute_available {
            return Some(GpuFallbackReason::CapabilityUnavailable);
        }

        // Bound outstanding + quarantined submissions and bytes together so recovery
        // pressure blocks new admissions instead of accumulating unbounded resources.
        let active_bytes: u64 = inner.submissions.values().map(|s| s.size).sum();
        let quarantined_bytes: u64 = inner.quarantined_submissions.values().map(|s| s.size).sum();
        let reserved_bytes = active_bytes
            .saturating_add(quarantined_bytes)
            .saturating_add(submission.payload_len as u64);
        if inner.quarantined_submissions.len() >= MAX_QUARANTINED_SUBMISSIONS
            || inner.submissions.len().saturating_add(inner.quarantined_submissions.len())
                >= MAX_QUARANTINED_SUBMISSIONS
            || reserved_bytes > MAX_QUARANTINED_BYTES
        {
            return Some(GpuFallbackReason::DriverUnavailable);
        }

        if submission.payload_len < self.min_batch_bytes_for_workload(submission.workload_class) {
            return Some(GpuFallbackReason::BelowBatchThreshold);
        }

        None
    }

    fn cpu_fallback_submission(
        &self,
        submission: &VulkanBatchSubmission,
        fallback_reason: GpuFallbackReason,
    ) -> VulkanStoredSubmission {
        VulkanStoredSubmission {
            workload: submission.workload_class,
            path: GpuExecutionPath::CpuFallback,
            fallback_reason: Some(fallback_reason),
            fence: vk::Fence::null(),
            buffer: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            descriptor_set: vk::DescriptorSet::null(),
            command_buffer: vk::CommandBuffer::null(),
            descriptor_pool: vk::DescriptorPool::null(),
            command_pool: vk::CommandPool::null(),
            size: submission.payload_len as vk::DeviceSize,
            requires_zeroize: submission.requires_zeroize,
            deadline: Instant::now()
                .checked_add(submission.timeout)
                .unwrap_or_else(Instant::now),
            completed_at: None,
            logical_item_count: submission.logical_item_count,
            started_at: Instant::now(),
        }
    }

    fn cleanup_vulkan_submission(device: &Device, sub: &VulkanStoredSubmission) -> bool {
        unsafe {
            if sub.requires_zeroize && sub.memory != vk::DeviceMemory::null() && sub.size > 0 {
                match device.map_memory(sub.memory, 0, sub.size, vk::MemoryMapFlags::empty()) {
                    Ok(ptr) => {
                        std::ptr::write_bytes(ptr, 0, sub.size as usize);
                        device.unmap_memory(sub.memory);
                    }
                    Err(_) => {
                        // Do not release memory or handles if required zeroize could not be confirmed.
                        return false;
                    }
                }
            }

            if sub.fence != vk::Fence::null() {
                device.destroy_fence(sub.fence, None);
            }
            if sub.command_buffer != vk::CommandBuffer::null()
                && sub.command_pool != vk::CommandPool::null()
            {
                device.free_command_buffers(sub.command_pool, &[sub.command_buffer]);
            }
            if sub.descriptor_set != vk::DescriptorSet::null()
                && sub.descriptor_pool != vk::DescriptorPool::null()
            {
                let _ = device.free_descriptor_sets(sub.descriptor_pool, &[sub.descriptor_set]);
            }
            if sub.buffer != vk::Buffer::null() {
                device.destroy_buffer(sub.buffer, None);
            }
            if sub.memory != vk::DeviceMemory::null() {
                device.free_memory(sub.memory, None);
            }
            true
        }
    }

    pub fn submit_batch(&self, submission: VulkanBatchSubmission) -> VulkanBatchHandle {
        let mut inner = self.inner.lock();
        let id = inner.next_submission_id;
        inner.next_submission_id += 1;

        let handle = VulkanBatchHandle { id };

        // Telemetry: track total and workload submissions
        inner.telemetry.total_submissions += 1;
        *inner
            .telemetry
            .workload_submissions
            .entry(format!("{:?}", submission.workload_class))
            .or_insert(0) += 1;

        if let Some(reason) = self.preflight_fallback_reason(&inner, &submission) {
            // Telemetry: track fallback
            inner.telemetry.cpu_fallback_submissions += 1;
            *inner
                .telemetry
                .fallback_reasons
                .entry(format!("{:?}", reason))
                .or_insert(0) += 1;

            inner
                .submissions
                .insert(id, self.cpu_fallback_submission(&submission, reason));
            return handle;
        }

        match self.try_submit_inner(&mut inner, &submission) {
            Ok(stored) => {
                // Telemetry: track successful vulkan submission
                inner.telemetry.gpu_submissions += 1;
                inner.submissions.insert(id, stored);
            }
            Err(e) => {
                log::error!("vulkan-backend: submission failed: {:?}", e);
                // Telemetry: track fallback on rejection
                inner.telemetry.cpu_fallback_submissions += 1;
                *inner
                    .telemetry
                    .fallback_reasons
                    .entry(format!("{:?}", GpuFallbackReason::SubmissionRejected))
                    .or_insert(0) += 1;

                inner.submissions.insert(
                    id,
                    self.cpu_fallback_submission(
                        &submission,
                        GpuFallbackReason::SubmissionRejected,
                    ),
                );
            }
        }

        handle
    }

    pub async fn try_submit(
        &self,
        submission: VulkanBatchSubmission,
    ) -> Result<VulkanBatchHandle, Box<dyn std::error::Error>> {
        Ok(self.submit_batch(submission))
    }

    fn try_submit_inner(
        &self,
        inner: &mut TuffGpgpuBackendInner,
        submission: &VulkanBatchSubmission,
    ) -> Result<VulkanStoredSubmission, Box<dyn std::error::Error>> {
        let device = inner.device.as_ref().ok_or("Device not initialized")?;
        let instance = inner.instance.as_ref().ok_or("Instance not initialized")?;

        let payload_size = submission.payload_len.max(4) as vk::DeviceSize;
        let buffer_info = vk::BufferCreateInfo::builder()
            .size(payload_size)
            .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);

        let buffer = unsafe { device.create_buffer(&buffer_info, None)? };
        let mem_reqs = unsafe { device.get_buffer_memory_requirements(buffer) };

        let mem_props =
            unsafe { instance.get_physical_device_memory_properties(inner.physical_device) };

        let mem_type_index = (0..mem_props.memory_type_count)
            .find(|&i| {
                (mem_reqs.memory_type_bits & (1 << i)) != 0
                    && mem_props.memory_types[i as usize].property_flags.contains(
                        vk::MemoryPropertyFlags::HOST_VISIBLE
                            | vk::MemoryPropertyFlags::HOST_COHERENT,
                    )
            })
            .ok_or("No suitable memory type found")?;

        let alloc_info = vk::MemoryAllocateInfo::builder()
            .allocation_size(mem_reqs.size)
            .memory_type_index(mem_type_index);

        let memory = unsafe { device.allocate_memory(&alloc_info, None)? };
        unsafe { device.bind_buffer_memory(buffer, memory, 0)? };

        if let Some(words) = &submission.surface_words {
            let word_bytes = words
                .len()
                .checked_mul(size_of::<u32>())
                .ok_or("surface_words size overflow")?;
            if word_bytes as vk::DeviceSize > payload_size {
                return Err("surface_words exceed allocated Vulkan buffer size".into());
            }
            let ptr =
                unsafe { device.map_memory(memory, 0, payload_size, vk::MemoryMapFlags::empty())? };
            let mut slice =
                unsafe { Align::new(ptr, size_of::<u32>() as vk::DeviceSize, payload_size) };
            slice.copy_from_slice(words);
            unsafe { device.unmap_memory(memory) };
        }

        let cmd_buf_allocate_info = vk::CommandBufferAllocateInfo::builder()
            .command_pool(inner.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);

        let cmd_bufs = unsafe { device.allocate_command_buffers(&cmd_buf_allocate_info)? };
        let cmd_buf = cmd_bufs[0];

        let begin_info = vk::CommandBufferBeginInfo::builder()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        unsafe {
            device.begin_command_buffer(cmd_buf, &begin_info)?;
            device.cmd_bind_pipeline(
                cmd_buf,
                vk::PipelineBindPoint::COMPUTE,
                inner.compute_pipeline,
            );

            let layouts = [inner.descriptor_set_layout];
            let descriptor_set_allocate_info = vk::DescriptorSetAllocateInfo::builder()
                .descriptor_pool(inner.descriptor_pool)
                .set_layouts(&layouts);
            let descriptor_sets = device.allocate_descriptor_sets(&descriptor_set_allocate_info)?;
            let descriptor_set = descriptor_sets[0];

            let buffer_info_vk = [vk::DescriptorBufferInfo::builder()
                .buffer(buffer)
                .offset(0)
                .range(payload_size)
                .build()];
            let write_sets = [vk::WriteDescriptorSet::builder()
                .dst_set(descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&buffer_info_vk)
                .build()];
            device.update_descriptor_sets(&write_sets, &[]);

            device.cmd_bind_descriptor_sets(
                cmd_buf,
                vk::PipelineBindPoint::COMPUTE,
                inner.pipeline_layout,
                0,
                &[descriptor_set],
                &[],
            );

            let group_count = ((payload_size / 4) + 63) / 64;
            device.cmd_dispatch(cmd_buf, group_count as u32, 1, 1);
            device.end_command_buffer(cmd_buf)?;

            let fence_info = vk::FenceCreateInfo::builder();
            let fence = device.create_fence(&fence_info, None)?;

            let submit_info = [vk::SubmitInfo::builder()
                .command_buffers(&[cmd_buf])
                .build()];
            device.queue_submit(inner.compute_queue, &submit_info, fence)?;

            Ok(VulkanStoredSubmission {
                workload: submission.workload_class,
                path: GpuExecutionPath::Gpu,
                fallback_reason: None,
                fence,
                buffer,
                memory,
                descriptor_set,
                command_buffer: cmd_buf,
                descriptor_pool: inner.descriptor_pool,
                command_pool: inner.command_pool,
                size: payload_size,
                requires_zeroize: submission.requires_zeroize,
                deadline: Instant::now() + submission.timeout,
                completed_at: None,
                logical_item_count: submission.logical_item_count,
                started_at: Instant::now(),
            })
        }
    }

    pub fn quarantine_count(&self) -> usize {
        self.inner.lock().quarantined_submissions.len()
    }

    pub fn quarantine_bytes(&self) -> u64 {
        self.inner
            .lock()
            .quarantined_submissions
            .values()
            .map(|sub| sub.size)
            .sum()
    }

    fn reap_quarantined_submissions(inner: &mut TuffGpgpuBackendInner) {
        let Some(device) = inner.device.clone() else {
            return;
        };
        let ready_ids: Vec<u64> = inner
            .quarantined_submissions
            .iter()
            .filter_map(|(&id, sub)| {
                if sub.path != GpuExecutionPath::Gpu {
                    return Some(id);
                }
                // Never treat a null fence as proof of GPU completion.
                if sub.fence == vk::Fence::null() {
                    return None;
                }
                match unsafe { device.get_fence_status(sub.fence) } {
                    Ok(true) => Some(id),
                    Ok(false) | Err(_) => None,
                }
            })
            .collect();
        for id in ready_ids {
            if let Some(sub) = inner.quarantined_submissions.remove(&id) {
                if sub.path == GpuExecutionPath::Gpu
                    && !Self::cleanup_vulkan_submission(&device, &sub)
                {
                    // Retain in quarantine if required zeroize failed.
                    inner.quarantined_submissions.insert(id, sub);
                }
            }
        }
    }

    pub fn poll_completion(&self, handle: VulkanBatchHandle) -> VulkanPollStatus {
        let mut inner = self.inner.lock();
        Self::reap_quarantined_submissions(&mut inner);
        let now = Instant::now();

        let device = inner.device.as_ref().cloned();

        if let Some(sub) = inner.submissions.get_mut(&handle.id) {
            if sub.completed_at.is_some() {
                return VulkanPollStatus::Completed;
            }

            if sub.path == GpuExecutionPath::CpuFallback {
                sub.completed_at = Some(now);
                return VulkanPollStatus::Completed;
            }

            let Some(device) = device else {
                inner.telemetry.missing_count += 1;
                return VulkanPollStatus::Missing;
            };

            unsafe {
                match device.get_fence_status(sub.fence) {
                    Ok(true) => {
                        sub.completed_at = Some(now);
                        VulkanPollStatus::Completed
                    }
                    Ok(false) => {
                        if now >= sub.deadline {
                            inner.telemetry.timeout_count += 1;
                            VulkanPollStatus::TimedOut
                        } else {
                            VulkanPollStatus::Pending
                        }
                    }
                    Err(_) => {
                        inner.telemetry.missing_count += 1;
                        VulkanPollStatus::Missing
                    }
                }
            }
        } else {
            inner.telemetry.missing_count += 1;
            VulkanPollStatus::Missing
        }
    }

    pub async fn wait_for_completion(&self, handle: VulkanBatchHandle) -> VulkanBatchResult {
        loop {
            let status = self.poll_completion(handle);
            match status {
                VulkanPollStatus::TimedOut => {
                    // Quarantine instead of destroying while the fence is unsignaled.
                    // Reclamation runs in reap_quarantined_submissions once fence signals.
                    let snapshot = {
                        let mut inner = self.inner.lock();
                        if inner.quarantined_submissions.len() >= MAX_QUARANTINED_SUBMISSIONS {
                            inner.state = TuffGpgpuBackendState::Faulted;
                        }
                        inner.submissions.remove(&handle.id).map(|sub| {
                            let workload = sub.workload;
                            let path = sub.path;
                            let elapsed = Instant::now().duration_since(sub.started_at);
                            if path == GpuExecutionPath::Gpu {
                                inner.quarantined_submissions.insert(handle.id, sub);
                            }
                            (workload, path, elapsed)
                        })
                    };
                    let (workload, path, elapsed) = snapshot.unwrap_or((
                        GpuWorkloadClass::BulkPrefilter,
                        GpuExecutionPath::CpuFallback,
                        Duration::default(),
                    ));
                    return VulkanBatchResult {
                        handle,
                        path,
                        workload,
                        fallback_reason: Some(GpuFallbackReason::RuntimeUnavailable),
                        completed_at: Instant::now(),
                        processed_bytes: 0,
                        processed_items: 0,
                        elapsed,
                    };
                }
                VulkanPollStatus::Completed => {
                    let removed = {
                        let mut inner = self.inner.lock();
                        inner.submissions.remove(&handle.id).map(|sub| {
                            let device = inner.device.as_ref().cloned();
                            (device, sub)
                        })
                    };

                    let Some((device, sub)) = removed else {
                        return VulkanBatchResult {
                            handle,
                            path: GpuExecutionPath::CpuFallback,
                            workload: GpuWorkloadClass::BulkPrefilter,
                            fallback_reason: Some(GpuFallbackReason::SubmissionRejected),
                            completed_at: Instant::now(),
                            processed_bytes: 0,
                            processed_items: 0,
                            elapsed: Duration::default(),
                        };
                    };

                    let workload = sub.workload;
                    let path = sub.path;
                    let fallback_reason = sub.fallback_reason;
                    let completed_at = sub.completed_at.unwrap_or_else(Instant::now);
                    let processed_bytes = sub.size as usize;
                    let processed_items = sub.logical_item_count;
                    let elapsed = completed_at.duration_since(sub.started_at);

                    {
                        let mut inner = self.inner.lock();
                        inner.telemetry.completed_submissions += 1;
                        inner.telemetry.processed_bytes_total += processed_bytes as u64;
                        inner.telemetry.processed_items_total += processed_items as u64;
                        inner.telemetry.elapsed_micros_total += elapsed.as_micros() as u64;
                        *inner
                            .telemetry
                            .workload_completions
                            .entry(format!("{:?}", workload))
                            .or_insert(0) += 1;
                    }

                    if path == GpuExecutionPath::Gpu {
                        if let Some(device) = device {
                            Self::cleanup_vulkan_submission(&device, &sub);
                        }
                    }

                    return VulkanBatchResult {
                        handle,
                        path,
                        workload,
                        fallback_reason,
                        completed_at,
                        processed_bytes,
                        processed_items,
                        elapsed,
                    };
                }
                VulkanPollStatus::Pending => {
                    sleep(Duration::from_millis(MIN_PENDING_POLL_MS)).await;
                }
                VulkanPollStatus::Missing => {
                    return VulkanBatchResult {
                        handle,
                        path: GpuExecutionPath::CpuFallback,
                        workload: GpuWorkloadClass::BulkPrefilter,
                        fallback_reason: Some(GpuFallbackReason::SubmissionRejected),
                        completed_at: Instant::now(),
                        processed_bytes: 0,
                        processed_items: 0,
                        elapsed: Duration::default(),
                    };
                }
            }
        }
    }
}

impl Drop for TuffGpgpuBackendInner {
    fn drop(&mut self) {
        if let Some(device) = self.device.as_ref() {
            // Only destroy GPU objects when device_wait_idle explicitly succeeds.
            let wait_ok = unsafe { device.device_wait_idle().is_ok() };
            if !wait_ok {
                // Preserve handles on uncertain completion / DEVICE_LOST to prevent UAF.
                return;
            }
            unsafe {
                for (_, sub) in self
                    .submissions
                    .drain()
                    .chain(self.quarantined_submissions.drain())
                {
                    if sub.path == GpuExecutionPath::Gpu {
                        let _ = TuffGpgpuBackend::cleanup_vulkan_submission(device, &sub);
                    }
                }

                device.destroy_command_pool(self.command_pool, None);
                device.destroy_descriptor_pool(self.descriptor_pool, None);
                device.destroy_pipeline(self.compute_pipeline, None);
                device.destroy_pipeline_layout(self.pipeline_layout, None);
                device.destroy_descriptor_set_layout(self.descriptor_set_layout, None);
                device.destroy_device(None);
            }
        }
        if let Some(instance) = self.instance.as_ref() {
            unsafe {
                instance.destroy_instance(None);
            }
        }
    }
}

impl fmt::Debug for TuffGpgpuBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.lock();
        f.debug_struct("TuffGpgpuBackend")
            .field("config", &self.config)
            .field("state", &inner.state)
            .field("telemetry", &inner.telemetry)
            .finish()
    }
}

use std::fmt;

unsafe impl Send for TuffGpgpuBackend {}
unsafe impl Sync for TuffGpgpuBackend {}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_submission(workload: GpuWorkloadClass, payload_len: usize) -> VulkanBatchSubmission {
        let mut sub = VulkanBatchSubmission::basic(workload, payload_len);
        sub.timeout = Duration::from_millis(25);
        sub
    }

    fn backend_with_state(state: TuffGpgpuBackendState) -> TuffGpgpuBackend {
        let backend = TuffGpgpuBackend::new(TuffGpgpuBackendConfig::default());
        let mut inner = backend.inner.lock();
        inner.state = state;
        inner.capabilities.compute_available = state == TuffGpgpuBackendState::Ready;
        drop(inner);
        backend
    }

    #[tokio::test]
    async fn returns_not_initialized_before_gpu_attempt() {
        let backend = backend_with_state(TuffGpgpuBackendState::Uninitialized);
        let handle = backend.submit_batch(test_submission(
            GpuWorkloadClass::PacketPreclassification,
            65536,
        ));
        let result = backend.wait_for_completion(handle).await;

        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert_eq!(
            result.fallback_reason,
            Some(GpuFallbackReason::NotInitialized)
        );
    }

    #[tokio::test]
    async fn returns_disabled_when_policy_disallows_gpu() {
        let backend = backend_with_state(TuffGpgpuBackendState::Ready);
        let mut submission = test_submission(GpuWorkloadClass::PacketPreclassification, 65536);
        submission.allows_gpu = false;

        let handle = backend.submit_batch(submission);
        let result = backend.wait_for_completion(handle).await;

        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert_eq!(
            result.fallback_reason,
            Some(GpuFallbackReason::DisabledByPolicy)
        );
    }

    #[tokio::test]
    async fn rejects_below_packet_threshold_before_submit() {
        let backend = backend_with_state(TuffGpgpuBackendState::Ready);
        let handle = backend.submit_batch(test_submission(
            GpuWorkloadClass::PacketPreclassification,
            1024,
        ));
        let result = backend.wait_for_completion(handle).await;

        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert_eq!(
            result.fallback_reason,
            Some(GpuFallbackReason::BelowBatchThreshold)
        );
    }

    #[tokio::test]
    async fn applies_workload_specific_audit_threshold() {
        let backend = backend_with_state(TuffGpgpuBackendState::Ready);
        let handle = backend.submit_batch(test_submission(GpuWorkloadClass::AuditScan, 8 * 1024));
        let result = backend.wait_for_completion(handle).await;

        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert_eq!(
            result.fallback_reason,
            Some(GpuFallbackReason::BelowBatchThreshold)
        );
    }

    #[tokio::test]
    async fn reports_capability_unavailable_when_ready_without_compute() {
        let backend = TuffGpgpuBackend::new(TuffGpgpuBackendConfig::default());
        let mut inner = backend.inner.lock();
        inner.state = TuffGpgpuBackendState::Ready;
        inner.capabilities.compute_available = false;
        drop(inner);

        let handle = backend.submit_batch(test_submission(
            GpuWorkloadClass::PacketPreclassification,
            65536,
        ));
        let result = backend.wait_for_completion(handle).await;

        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert_eq!(
            result.fallback_reason,
            Some(GpuFallbackReason::CapabilityUnavailable)
        );
    }

    #[tokio::test]
    async fn large_payload_reaches_submit_path_after_preflight() {
        let backend = backend_with_state(TuffGpgpuBackendState::Ready);
        let handle = backend.submit_batch(test_submission(
            GpuWorkloadClass::PacketPreclassification,
            65536,
        ));
        let result = backend.wait_for_completion(handle).await;

        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert!(
            matches!(
                result.fallback_reason,
                Some(GpuFallbackReason::SubmissionRejected)
                    | Some(GpuFallbackReason::RuntimeUnavailable)
            ),
            "unexpected fallback reason: {:?}",
            result.fallback_reason
        );
    }

    #[tokio::test]
    async fn telemetry_tracks_cpu_fallback() {
        let backend = backend_with_state(TuffGpgpuBackendState::Uninitialized);
        let workload = GpuWorkloadClass::PacketPreclassification;
        let payload_len = 65536;
        let handle = backend.submit_batch(test_submission(workload, payload_len));
        let _ = backend.wait_for_completion(handle).await;

        let telemetry = backend.telemetry_snapshot();
        assert_eq!(telemetry.total_submissions, 1);
        assert_eq!(telemetry.cpu_fallback_submissions, 1);
        assert_eq!(telemetry.gpu_submissions, 0);
        assert_eq!(telemetry.completed_submissions, 1);
        assert_eq!(telemetry.processed_bytes_total, payload_len as u64);
        assert_eq!(
            telemetry
                .workload_submissions
                .get(&format!("{:?}", workload)),
            Some(&1)
        );
        assert_eq!(telemetry.fallback_reasons.get("NotInitialized"), Some(&1));
    }

    #[tokio::test]
    async fn telemetry_tracks_threshold_fallback() {
        let backend = backend_with_state(TuffGpgpuBackendState::Ready);
        let workload = GpuWorkloadClass::PacketPreclassification;
        let payload_len = 1024; // Below threshold
        let handle = backend.submit_batch(test_submission(workload, payload_len));
        let _ = backend.wait_for_completion(handle).await;

        let telemetry = backend.telemetry_snapshot();
        assert_eq!(telemetry.cpu_fallback_submissions, 1);
        assert_eq!(
            telemetry.fallback_reasons.get("BelowBatchThreshold"),
            Some(&1)
        );
    }

    #[test]
    fn telemetry_snapshot_before_init_does_not_panic() {
        let backend = TuffGpgpuBackend::new(TuffGpgpuBackendConfig::default());
        let telemetry = backend.telemetry_snapshot();
        assert_eq!(telemetry.total_submissions, 0);
    }

    #[tokio::test]
    async fn telemetry_resets_to_zero() {
        let backend = backend_with_state(TuffGpgpuBackendState::Uninitialized);
        let handle = backend.submit_batch(test_submission(GpuWorkloadClass::Graphics, 1024));
        let _ = backend.wait_for_completion(handle).await;

        assert_eq!(backend.telemetry_snapshot().total_submissions, 1);
        backend.reset_telemetry();
        assert_eq!(backend.telemetry_snapshot().total_submissions, 0);
    }

    #[tokio::test]
    async fn boundary_unavailable_falls_back_to_cpu() {
        // No environment variables set, so it should fallback
        let runtime = GpgpuRuntime::new(TuffGpgpuBackendConfig::default());
        let request = GpgpuRequest {
            workload: GpuWorkloadClass::AuditScan,
            payload_addr: 0,
            payload_len: 1024,
            flags: 0,
        };
        let result = runtime.submit(request).await;
        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
    }

    #[tokio::test]
    async fn resolver_prefers_kernel_boundary_when_verified() {
        let test_id = NEXT_TEST_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let device_path = std::env::temp_dir().join(format!("tuff-gpgpu-test-device-{test_id}"));
        let manifest_path =
            std::env::temp_dir().join(format!("tuff-gpgpu-test-manifest-{test_id}.json"));
        std::fs::write(&device_path, b"test-boundary").unwrap();
        std::fs::write(
            &manifest_path,
            r#"{
                "gpgpu_abi_version": 1,
                "verified_manifest_digest": "digest",
                "tuff_gpgpu_hash": "runtime-hash",
                "shader_policy_hash": "policy-hash",
                "allowed_workloads": ["AuditScan"],
                "allow_local_vulkan": false
            }"#,
        )
        .unwrap();
        std::env::set_var("TUFF_GPGPU_DEVICE", &device_path);
        std::env::set_var("TUFF_GPGPU_MANIFEST", &manifest_path);

        let runtime = GpgpuRuntime::new(TuffGpgpuBackendConfig::default());
        assert_eq!(
            runtime.preclassify(GpuWorkloadClass::AuditScan, 1024),
            GpuExecutionPath::GpuBoundary
        );
        let request = GpgpuRequest {
            workload: GpuWorkloadClass::AuditScan,
            payload_addr: 0,
            payload_len: 1024,
            flags: 0,
        };
        let result = runtime.submit(request).await;
        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert_eq!(
            result.fallback_reason,
            Some(GpuFallbackReason::RuntimeUnavailable)
        );

        std::env::remove_var("TUFF_GPGPU_DEVICE");
        std::env::remove_var("TUFF_GPGPU_MANIFEST");
        let _ = std::fs::remove_file(device_path);
        let _ = std::fs::remove_file(manifest_path);
    }

    #[tokio::test]
    async fn resolver_uses_local_vulkan_when_boundary_unavailable_but_policy_allows() {
        std::env::set_var("TUFF_LOCAL_VULKAN_AVAILABLE", "1");

        let runtime = GpgpuRuntime::new(TuffGpgpuBackendConfig::default());
        // We need to manually set the local backend state to Ready for simulation
        {
            let mut inner = runtime.local_backend.inner.lock();
            inner.state = TuffGpgpuBackendState::Ready;
            inner.capabilities.compute_available = true;
        }

        let request = GpgpuRequest {
            workload: GpuWorkloadClass::AuditScan,
            payload_addr: 0,
            payload_len: 1024 * 1024, // Above threshold
            flags: 0,
        };
        let result = runtime.submit(request).await;

        // Note: try_submit_inner will likely fail due to no real Vulkan device,
        // so it should fallback to CpuFallback with SubmissionRejected
        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert!(
            matches!(
                result.fallback_reason,
                Some(GpuFallbackReason::SubmissionRejected)
                    | Some(GpuFallbackReason::RuntimeUnavailable)
            ),
            "unexpected fallback reason: {:?}",
            result.fallback_reason
        );

        std::env::remove_var("TUFF_LOCAL_VULKAN_AVAILABLE");
    }

    #[tokio::test]
    async fn manifest_missing_does_not_use_kernel_boundary() {
        let test_id = NEXT_TEST_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let device_path = std::env::temp_dir().join(format!("tuff-gpgpu-test-device-{test_id}"));
        std::fs::write(&device_path, b"test-boundary").unwrap();
        std::env::set_var("TUFF_GPGPU_DEVICE", &device_path);
        std::env::remove_var("TUFF_GPGPU_MANIFEST");

        let runtime = GpgpuRuntime::new(TuffGpgpuBackendConfig::default());
        assert_eq!(
            runtime.preclassify(GpuWorkloadClass::AuditScan, 1024),
            GpuExecutionPath::CpuFallback
        );
        let request = GpgpuRequest {
            workload: GpuWorkloadClass::AuditScan,
            payload_addr: 0,
            payload_len: 1024,
            flags: 0,
        };
        let result = runtime.submit(request).await;
        assert_eq!(result.path, GpuExecutionPath::CpuFallback);

        std::env::remove_var("TUFF_GPGPU_DEVICE");
        let _ = std::fs::remove_file(device_path);
    }

    #[tokio::test]
    async fn public_submit_api_keeps_same_call_shape() {
        std::env::remove_var("TUFF_GPGPU_DEVICE");
        std::env::remove_var("TUFF_GPGPU_MANIFEST");
        std::env::remove_var("TUFF_GPGPU_ALLOW_LOCAL_VULKAN");
        std::env::remove_var("TUFF_LOCAL_VULKAN_AVAILABLE");

        let runtime = GpgpuRuntime::new(TuffGpgpuBackendConfig::default());
        let result = runtime
            .submit(GpgpuRequest {
                workload: GpuWorkloadClass::SceneHashing,
                payload_addr: 0,
                payload_len: 4096,
                flags: 0,
            })
            .await;

        assert_eq!(result.path, GpuExecutionPath::CpuFallback);
        assert_eq!(
            result.fallback_reason,
            Some(GpuFallbackReason::RuntimeUnavailable)
        );
    }
}
