use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::io::Cursor;
use std::time::{Duration, Instant};

use ash::{vk, Device, Entry, Instance};
use parking_lot::Mutex;
use tokio::time::sleep;
use zeroize::Zeroize;

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

const DEFAULT_PACKET_MIN_BATCH_BYTES: usize = 32 * 1024;
const DEFAULT_TIMEOUT_MS: u64 = 250;
const MAX_TIMEOUT_MS: u64 = 5_000;
const MIN_PENDING_POLL_MS: u64 = 1;
const MAX_PENDING_GPU_SUBMISSIONS: usize = 64;
// Initial tuning parameter, not a hardware optimum or ABI contract.
const DEFAULT_IDLE_POOL_CAPACITY: usize = 4;
const MAX_TERMINAL_RESULTS: usize = MAX_PENDING_GPU_SUBMISSIONS * 2;
const MAX_GPU_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;
const MAX_SURFACE_WORDS: usize = 1_048_576;
const MAX_TOTAL_GPU_ALLOCATION_BYTES: u64 = 256 * 1024 * 1024;

// SPIR-V for the matching shader.comp probe/assist shader. The shader increments
// each u32 in the supplied metadata buffer. Caller-visible rendering and filtering
// semantics remain CPU/SIMD authoritative; this backend does not claim to be a
// pixel compositor or screenshot transform implementation.
const COMPUTE_SHADER_BYTES: &[u8] = include_bytes!("shader.spv");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VulkanBackendState {
    Uninitialized,
    Ready,
    Disabled,
    Faulted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VulkanExecutionPath {
    Vulkan,
    CpuFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanQueueRoutingMode {
    ComputeOnly,
    SplitTransferCompute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanMemoryPath {
    HostVisibleDirect,
    DeviceLocalStaged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VulkanWorkloadClass {
    MaintenanceHashing,
    AuditScan,
    PacketPreclassification,
    BulkPrefilter,
    ScreenshotRefine,
    SceneComposition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanQueueClass {
    Any,
    ComputeOnly,
    TransferPreferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanPollStatus {
    Pending,
    Completed,
    TimedOut,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VulkanFallbackReason {
    NotInitialized,
    DisabledByPolicy,
    CapabilityUnavailable,
    BelowBatchThreshold,
    Timeout,
    SubmissionRejected,
    DriverUnavailable,
    ProbeStageStop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanProbeStage {
    InitOnly,
    AfterResourceAlloc,
    AfterDescriptorUpdate,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZeroizeScope {
    DeviceBuffers,
    HostStagingBuffers,
    AllTransientBuffers,
}

#[derive(Debug, Clone)]
pub struct VulkanBackendConfig {
    pub enable_vulkan: bool,
    pub packet_preclassification_min_batch_bytes: usize,
    pub submit_timeout: Duration,
}

impl Default for VulkanBackendConfig {
    fn default() -> Self {
        let accel_enabled = std::env::var("COSM_GPGPU_VULKAN_DISABLE").is_err();
        Self {
            enable_vulkan: cfg!(feature = "vulkan") && accel_enabled,
            packet_preclassification_min_batch_bytes: DEFAULT_PACKET_MIN_BATCH_BYTES,
            submit_timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VulkanBackendCapabilities {
    pub compute_available: bool,
    pub transfer_available: bool,
    pub driver_name: String,
    pub device_name: String,
}

impl Default for VulkanBackendCapabilities {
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
    pub workload: VulkanWorkloadClass,
    pub payload_len: usize,
    pub surface_words: Option<Vec<u32>>,
    pub timeout: Duration,
    pub requires_zeroize: bool,
    pub allows_gpu: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VulkanBatchHandle {
    pub id: u64,
    generation: u64,
    workload: VulkanWorkloadClass,
    path: VulkanExecutionPath,
    fallback_reason: Option<VulkanFallbackReason>,
}

#[derive(Debug, Clone)]
pub struct VulkanBatchResult {
    pub handle: VulkanBatchHandle,
    pub path: VulkanExecutionPath,
    pub workload: VulkanWorkloadClass,
    pub fallback_reason: Option<VulkanFallbackReason>,
    pub completed_at: Instant,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VulkanBackendMetrics {
    pub total_submissions: u64,
    pub vulkan_submissions: u64,
    pub cpu_fallback_submissions: u64,
    pub completed_vulkan_submissions: u64,
    pub timed_out_submissions: u64,
    pub driver_faults: u64,
    pub current_gpu_allocation_bytes: u64,
    pub peak_gpu_allocation_bytes: u64,
    pub zeroized_host_bytes: u64,
    pub zeroized_device_bytes: u64,
    pub pending_gpu_submissions: usize,
    pub quarantined_gpu_submissions: usize,
}

/// Counts successful Vulkan fence calls, not GPU execution or elapsed time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VulkanFenceReuseMetrics {
    pub created: u64,
    pub reset_for_reuse: u64,
    pub reset_failed: u64,
    pub cached: u64,
    pub idle: bool,
}

/// Buffer-pair counters. Allocation counts are successful bound pairs, not
/// individual Vulkan calls. Legacy current_gpu_allocation_bytes counts active
/// and quarantined submissions; total_owned_bytes includes the idle pair.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VulkanBufferReuseMetrics {
    pub allocated_pairs: u64,
    pub reused_pairs: u64,
    pub cached_pairs: u64,
    pub evicted_pairs: u64,
    pub idle_bytes: u64,
    pub total_owned_bytes: u64,
}

/// Counts successful descriptor set allocation, update and reuse calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VulkanDescriptorReuseMetrics {
    pub allocated_sets: u64,
    pub updated_sets: u64,
    pub reused_sets: u64,
    pub cached_sets: u64,
    pub idle: bool,
}

/// Counts successful command allocations and recordings, and cache transfers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VulkanCommandReuseMetrics {
    pub allocated_commands: u64,
    pub recorded_commands: u64,
    pub reused_commands: u64,
    pub cached_commands: u64,
    pub idle: bool,
}

/// Idle resources are included in total owned byte/slot accounting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VulkanIdlePoolMetrics {
    pub capacity: usize,
    pub idle_sets: usize,
    pub idle_fences: usize,
    pub active_or_quarantined: usize,
    pub idle_bytes: u64,
    pub total_owned_bytes: u64,
}

pub struct VulkanBackend {
    config: VulkanBackendConfig,
    inner: Mutex<VulkanBackendInner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SubmissionKey {
    generation: u64,
    id: u64,
}

struct VulkanBackendInner {
    state: VulkanBackendState,
    capabilities: VulkanBackendCapabilities,

    _entry: Option<Entry>,
    instance: Option<Instance>,
    device: Option<Device>,
    physical_device: vk::PhysicalDevice,
    compute_queue: vk::Queue,

    compute_pipeline: vk::Pipeline,
    pipeline_layout: vk::PipelineLayout,
    descriptor_set_layout: vk::DescriptorSetLayout,
    command_pool: vk::CommandPool,

    next_submission_id: u64,
    submission_generation: u64,
    handle_space_exhausted: bool,
    submissions: HashMap<SubmissionKey, VulkanStoredSubmission>,
    quarantined: HashMap<SubmissionKey, VulkanStoredSubmission>,
    terminal_results: HashMap<SubmissionKey, VulkanTerminalRecord>,
    terminal_order: VecDeque<SubmissionKey>,
    metrics: VulkanBackendMetrics,
    // Device-local ownership; never associated with an active submission.
    idle_fences: Vec<vk::Fence>,
    fence_reuse_metrics: VulkanFenceReuseMetrics,
    // FIFO of device-local, fully scrubbed exact-size sets, never active.
    idle_buffers: VecDeque<IdleBufferPair>,
    idle_pool_capacity: usize,
    buffer_reuse_metrics: VulkanBufferReuseMetrics,
    descriptor_reuse_metrics: VulkanDescriptorReuseMetrics,
    command_reuse_metrics: VulkanCommandReuseMetrics,
    #[cfg(test)]
    collect_physical_stages: bool,
    #[cfg(test)]
    experimental_dispatch_groups: Option<u32>,
    #[cfg(test)]
    experimental_subgroup_probe: bool,
    #[cfg(test)]
    experimental_cached_memory: bool,
    #[cfg(test)]
    experimental_gpu_scrub: bool,
    #[cfg(test)]
    experimental_fill_count: u64,
    #[cfg(test)]
    inject_scrub_failure: bool,
    #[cfg(test)]
    physical_stage_samples: VecDeque<PhysicalStageSample>,
}

struct IdleBufferPair {
    // Executable command references the exact descriptor/buffer/pipeline
    // below. Never reset or re-record while cached or pending.
    command_buffer: vk::CommandBuffer,
    // Binding 0 remains valid only while this exact buffer and range live.
    descriptor_pool: vk::DescriptorPool,
    descriptor_set: vk::DescriptorSet,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    payload_size: vk::DeviceSize,
    allocation_size: vk::DeviceSize,
}

impl IdleBufferPair {
    fn destroy(self, device: &Device, command_pool: vk::CommandPool) {
        unsafe {
            // Free the executable command before anything it references.
            device.free_command_buffers(command_pool, &[self.command_buffer]);
            // Destroy the descriptor allocation before its bound buffer.
            device.destroy_descriptor_pool(self.descriptor_pool, None);
            device.destroy_buffer(self.buffer, None);
            device.free_memory(self.memory, None);
        }
    }
}

// Test-only instrumentation: no timers, sample allocations or ABI changes in
// the production build. A skipped operation is None, never a fabricated zero.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
struct PhysicalStageSample {
    pool_lookup_ns: Option<u128>,
    buffer_allocate_ns: Option<u128>,
    input_map_copy_ns: Option<u128>,
    descriptor_allocate_ns: Option<u128>,
    descriptor_update_ns: Option<u128>,
    command_allocate_ns: Option<u128>,
    command_record_ns: Option<u128>,
    fence_prepare_ns: Option<u128>,
    queue_submit_ns: Option<u128>,
    zeroize_ns: Option<u128>,
    cleanup_after_zeroize_ns: Option<u128>,
}

struct VulkanStoredSubmission {
    #[cfg(test)]
    physical_stages: Option<PhysicalStageSample>,
    #[cfg(test)]
    scrub_pending: Option<(vk::CommandBuffer, vk::Fence)>,
    workload: VulkanWorkloadClass,
    fence: vk::Fence,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    descriptor_pool: vk::DescriptorPool,
    descriptor_set: vk::DescriptorSet,
    command_buffer: vk::CommandBuffer,
    allocation_size: vk::DeviceSize,
    payload_size: vk::DeviceSize,
    deadline: Instant,
    completed_at: Option<Instant>,
    requires_zeroize: bool,
}

#[derive(Debug, Clone, Copy)]
struct VulkanTerminalRecord {
    status: VulkanPollStatus,
    fallback_reason: VulkanFallbackReason,
    completed_at: Instant,
}

#[derive(Debug)]
enum SubmitError {
    Vulkan(vk::Result),
    Contract(&'static str),
}

impl From<vk::Result> for SubmitError {
    fn from(value: vk::Result) -> Self {
        Self::Vulkan(value)
    }
}

impl SubmitError {
    fn is_device_lost(&self) -> bool {
        matches!(self, Self::Vulkan(vk::Result::ERROR_DEVICE_LOST))
    }
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vulkan(error) => write!(formatter, "Vulkan error: {error:?}"),
            Self::Contract(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for SubmitError {}

struct VulkanInitGuard {
    entry: Option<Entry>,
    instance: Option<Instance>,
    device: Option<Device>,
    descriptor_set_layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    shader_module: vk::ShaderModule,
    compute_pipeline: vk::Pipeline,
    command_pool: vk::CommandPool,
}

impl VulkanInitGuard {
    fn new(entry: Entry) -> Self {
        Self {
            entry: Some(entry),
            instance: None,
            device: None,
            descriptor_set_layout: vk::DescriptorSetLayout::null(),
            pipeline_layout: vk::PipelineLayout::null(),
            shader_module: vk::ShaderModule::null(),
            compute_pipeline: vk::Pipeline::null(),
            command_pool: vk::CommandPool::null(),
        }
    }

    fn commit(
        mut self,
        inner: &mut VulkanBackendInner,
        physical_device: vk::PhysicalDevice,
        compute_queue: vk::Queue,
    ) {
        inner._entry = self.entry.take();
        inner.instance = self.instance.take();
        inner.device = self.device.take();
        inner.physical_device = physical_device;
        inner.compute_queue = compute_queue;
        inner.compute_pipeline =
            std::mem::replace(&mut self.compute_pipeline, vk::Pipeline::null());
        inner.pipeline_layout =
            std::mem::replace(&mut self.pipeline_layout, vk::PipelineLayout::null());
        inner.descriptor_set_layout =
            std::mem::replace(&mut self.descriptor_set_layout, vk::DescriptorSetLayout::null());
        inner.command_pool = std::mem::replace(&mut self.command_pool, vk::CommandPool::null());
    }
}

impl Drop for VulkanInitGuard {
    fn drop(&mut self) {
        if let Some(device) = self.device.as_ref() {
            unsafe {
                if self.command_pool != vk::CommandPool::null() {
                    device.destroy_command_pool(self.command_pool, None);
                }
                if self.compute_pipeline != vk::Pipeline::null() {
                    device.destroy_pipeline(self.compute_pipeline, None);
                }
                if self.shader_module != vk::ShaderModule::null() {
                    device.destroy_shader_module(self.shader_module, None);
                }
                if self.pipeline_layout != vk::PipelineLayout::null() {
                    device.destroy_pipeline_layout(self.pipeline_layout, None);
                }
                if self.descriptor_set_layout != vk::DescriptorSetLayout::null() {
                    device.destroy_descriptor_set_layout(self.descriptor_set_layout, None);
                }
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

struct PendingGpuResources<'a> {
    device: &'a Device,
    command_pool: vk::CommandPool,
    fence: vk::Fence,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    descriptor_pool: vk::DescriptorPool,
    descriptor_set: vk::DescriptorSet,
    command_buffer: vk::CommandBuffer,
    allocation_size: vk::DeviceSize,
    payload_size: vk::DeviceSize,
    requires_zeroize: bool,
    armed: bool,
}

impl<'a> PendingGpuResources<'a> {
    fn new(device: &'a Device, command_pool: vk::CommandPool, requires_zeroize: bool) -> Self {
        Self {
            device,
            command_pool,
            fence: vk::Fence::null(),
            buffer: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            descriptor_pool: vk::DescriptorPool::null(),
            descriptor_set: vk::DescriptorSet::null(),
            command_buffer: vk::CommandBuffer::null(),
            allocation_size: 0,
            payload_size: 0,
            requires_zeroize,
            armed: true,
        }
    }

    fn into_stored(
        mut self,
        workload: VulkanWorkloadClass,
        deadline: Instant,
    ) -> VulkanStoredSubmission {
        let stored = VulkanStoredSubmission {
            #[cfg(test)]
            physical_stages: None,
            #[cfg(test)]
            scrub_pending: None,
            workload,
            fence: self.fence,
            buffer: self.buffer,
            memory: self.memory,
            descriptor_pool: self.descriptor_pool,
            descriptor_set: self.descriptor_set,
            command_buffer: self.command_buffer,
            allocation_size: self.allocation_size,
            payload_size: self.payload_size,
            deadline,
            completed_at: None,
            requires_zeroize: self.requires_zeroize,
        };
        self.armed = false;
        stored
    }
}

impl Drop for PendingGpuResources<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        unsafe {
            if self.requires_zeroize
                && self.memory != vk::DeviceMemory::null()
                && self.allocation_size != 0
            {
                let _ = zeroize_device_memory(self.device, self.memory, self.allocation_size);
            }
            if self.fence != vk::Fence::null() {
                self.device.destroy_fence(self.fence, None);
            }
            if self.command_buffer != vk::CommandBuffer::null()
                && self.command_pool != vk::CommandPool::null()
            {
                self.device.free_command_buffers(self.command_pool, &[self.command_buffer]);
            }
            if self.descriptor_pool != vk::DescriptorPool::null() {
                self.device.destroy_descriptor_pool(self.descriptor_pool, None);
            }
            if self.buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.buffer, None);
            }
            if self.memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.memory, None);
            }
        }
    }
}

impl VulkanBackend {
    pub fn new(config: VulkanBackendConfig) -> Self {
        Self::with_idle_pool_capacity(config, DEFAULT_IDLE_POOL_CAPACITY)
    }

    /// 0 disables idle reuse; 1 preserves the single-set cache policy.
    /// Higher values retain multiple completed exact-size sets, bounded by
    /// both the existing total byte budget and resource slot ceiling.
    pub fn with_idle_pool_capacity(config: VulkanBackendConfig, capacity: usize) -> Self {
        Self {
            config,
            inner: Mutex::new(VulkanBackendInner {
                state: VulkanBackendState::Uninitialized,
                capabilities: VulkanBackendCapabilities::default(),
                _entry: None,
                instance: None,
                device: None,
                physical_device: vk::PhysicalDevice::null(),
                compute_queue: vk::Queue::null(),
                compute_pipeline: vk::Pipeline::null(),
                pipeline_layout: vk::PipelineLayout::null(),
                descriptor_set_layout: vk::DescriptorSetLayout::null(),
                command_pool: vk::CommandPool::null(),
                next_submission_id: 1,
                submission_generation: 1,
                handle_space_exhausted: false,
                submissions: HashMap::new(),
                quarantined: HashMap::new(),
                terminal_results: HashMap::new(),
                terminal_order: VecDeque::new(),
                metrics: VulkanBackendMetrics::default(),
                idle_fences: Vec::new(),
                fence_reuse_metrics: VulkanFenceReuseMetrics::default(),
                idle_buffers: VecDeque::new(),
                idle_pool_capacity: capacity.min(MAX_PENDING_GPU_SUBMISSIONS),
                buffer_reuse_metrics: VulkanBufferReuseMetrics::default(),
                descriptor_reuse_metrics: VulkanDescriptorReuseMetrics::default(),
                command_reuse_metrics: VulkanCommandReuseMetrics::default(),
                #[cfg(test)]
                collect_physical_stages: false,
                #[cfg(test)]
                experimental_dispatch_groups: None,
                #[cfg(test)]
                experimental_subgroup_probe: false,
                #[cfg(test)]
                experimental_cached_memory: false,
                #[cfg(test)]
                experimental_gpu_scrub: false,
                #[cfg(test)]
                experimental_fill_count: 0,
                #[cfg(test)]
                inject_scrub_failure: false,
                #[cfg(test)]
                physical_stage_samples: VecDeque::new(),
            }),
        }
    }

    pub fn initialize(&self) -> VulkanBackendCapabilities {
        let mut inner = self.inner.lock();
        match inner.state {
            VulkanBackendState::Ready
            | VulkanBackendState::Disabled
            | VulkanBackendState::Faulted => return inner.capabilities.clone(),
            VulkanBackendState::Uninitialized => {}
        }

        if !self.config.enable_vulkan {
            inner.state = VulkanBackendState::Disabled;
            return inner.capabilities.clone();
        }

        match self.try_init(&mut inner) {
            Ok(capabilities) => {
                inner.capabilities = capabilities;
                inner.state = VulkanBackendState::Ready;
                log::info!(
                    "vulkan-backend: initialized on device={}",
                    inner.capabilities.device_name
                );
            }
            Err(error) => {
                mark_faulted(&mut inner);
                eprintln!("vulkan-backend: initialization failed: {error:?}");
                log::error!("vulkan-backend: initialization failed: {:?}", error);
            }
        }

        inner.capabilities.clone()
    }

    pub fn state(&self) -> VulkanBackendState {
        self.inner.lock().state
    }

    pub fn metrics(&self) -> VulkanBackendMetrics {
        let mut inner = self.inner.lock();
        reap_quarantined(&mut inner);
        metrics_snapshot(&inner)
    }

    pub fn fence_reuse_metrics(&self) -> VulkanFenceReuseMetrics {
        let inner = self.inner.lock();
        VulkanFenceReuseMetrics {
            idle: !inner.idle_fences.is_empty(),
            ..inner.fence_reuse_metrics
        }
    }

    pub fn buffer_reuse_metrics(&self) -> VulkanBufferReuseMetrics {
        let inner = self.inner.lock();
        let idle_bytes = idle_buffer_bytes(&inner.idle_buffers);
        VulkanBufferReuseMetrics {
            idle_bytes,
            total_owned_bytes: inner.metrics.current_gpu_allocation_bytes.saturating_add(idle_bytes),
            ..inner.buffer_reuse_metrics
        }
    }

    pub fn descriptor_reuse_metrics(&self) -> VulkanDescriptorReuseMetrics {
        let inner = self.inner.lock();
        VulkanDescriptorReuseMetrics {
            idle: !inner.idle_buffers.is_empty(),
            ..inner.descriptor_reuse_metrics
        }
    }

    pub fn command_reuse_metrics(&self) -> VulkanCommandReuseMetrics {
        let inner = self.inner.lock();
        VulkanCommandReuseMetrics {
            idle: !inner.idle_buffers.is_empty(),
            ..inner.command_reuse_metrics
        }
    }

    pub fn idle_pool_metrics(&self) -> VulkanIdlePoolMetrics {
        let inner = self.inner.lock();
        let idle_bytes = idle_buffer_bytes(&inner.idle_buffers);
        VulkanIdlePoolMetrics {
            capacity: inner.idle_pool_capacity,
            idle_sets: inner.idle_buffers.len(),
            idle_fences: inner.idle_fences.len(),
            active_or_quarantined: active_gpu_resource_count(&inner),
            idle_bytes,
            total_owned_bytes: inner.metrics.current_gpu_allocation_bytes.saturating_add(idle_bytes),
        }
    }

    fn try_init(
        &self,
        inner: &mut VulkanBackendInner,
    ) -> Result<VulkanBackendCapabilities, Box<dyn std::error::Error>> {
        let entry = unsafe { Entry::load()? };
        let mut pending = VulkanInitGuard::new(entry);
        let app_name = CString::new("Waybroker")?;
        let engine_name = CString::new("TUFF-Xwin")?;

        #[cfg(test)]
        let api_version = if inner.experimental_subgroup_probe {
            vk::API_VERSION_1_1
        } else { vk::API_VERSION_1_0 };
        #[cfg(not(test))]
        let api_version = vk::API_VERSION_1_0;
        let app_info = vk::ApplicationInfo::builder()
            .application_name(&app_name)
            .engine_name(&engine_name)
            .api_version(api_version);
        let create_info = vk::InstanceCreateInfo::builder().application_info(&app_info);

        let instance = unsafe {
            pending
                .entry
                .as_ref()
                .expect("entry retained during initialization")
                .create_instance(&create_info, None)?
        };
        pending.instance = Some(instance);
        let instance = pending.instance.as_ref().expect("instance retained during initialization");

        let physical_devices = unsafe { instance.enumerate_physical_devices()? };
        let (physical_device, queue_family_index, queue_flags) = physical_devices
            .iter()
            .find_map(|&physical_device| {
                let properties = unsafe {
                    instance.get_physical_device_queue_family_properties(physical_device)
                };
                properties.iter().enumerate().find_map(|(index, queue)| {
                    queue.queue_flags.contains(vk::QueueFlags::COMPUTE).then_some((
                        physical_device,
                        index as u32,
                        queue.queue_flags,
                    ))
                })
            })
            .ok_or("No compute-capable GPU found")?;

        let device_properties = unsafe { instance.get_physical_device_properties(physical_device) };
        #[cfg(test)]
        if inner.experimental_subgroup_probe {
            if device_properties.api_version < vk::API_VERSION_1_1 {
                return Err("subgroup probe requires Vulkan 1.1 device".into());
            }
            let mut subgroup = vk::PhysicalDeviceSubgroupProperties::default();
            let mut properties = vk::PhysicalDeviceProperties2::builder().push_next(&mut subgroup).build();
            unsafe { instance.get_physical_device_properties2(physical_device, &mut properties) };
            if subgroup.subgroup_size < 32
                || !subgroup.supported_stages.contains(vk::ShaderStageFlags::COMPUTE)
                || !subgroup.supported_operations.contains(vk::SubgroupFeatureFlags::BASIC | vk::SubgroupFeatureFlags::SHUFFLE | vk::SubgroupFeatureFlags::BALLOT)
            {
                return Err("compute subgroup shuffle/ballot unavailable".into());
            }
            println!("SHAKE_SUBGROUP_CAPS,size={},operations={:?}", subgroup.subgroup_size, subgroup.supported_operations);
        }
        let device_name = unsafe {
            CStr::from_ptr(device_properties.device_name.as_ptr()).to_string_lossy().into_owned()
        };

        let priorities = [1.0f32];
        let queue_info = [vk::DeviceQueueCreateInfo::builder()
            .queue_family_index(queue_family_index)
            .queue_priorities(&priorities)
            .build()];
        let device_create_info = vk::DeviceCreateInfo::builder().queue_create_infos(&queue_info);
        let device = unsafe { instance.create_device(physical_device, &device_create_info, None)? };
        pending.device = Some(device);
        let device = pending.device.as_ref().expect("device retained during initialization");
        let compute_queue = unsafe { device.get_device_queue(queue_family_index, 0) };

        let descriptor_bindings = [vk::DescriptorSetLayoutBinding::builder()
            .binding(0)
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .build()];
        let descriptor_layout_info =
            vk::DescriptorSetLayoutCreateInfo::builder().bindings(&descriptor_bindings);
        pending.descriptor_set_layout =
            unsafe { device.create_descriptor_set_layout(&descriptor_layout_info, None)? };

        let layouts = [pending.descriptor_set_layout];
        let pipeline_layout_info = vk::PipelineLayoutCreateInfo::builder().set_layouts(&layouts);
        pending.pipeline_layout =
            unsafe { device.create_pipeline_layout(&pipeline_layout_info, None)? };

        let shader_code = ash::util::read_spv(&mut Cursor::new(COMPUTE_SHADER_BYTES))?;
        let shader_module_info = vk::ShaderModuleCreateInfo::builder().code(&shader_code);
        pending.shader_module = unsafe { device.create_shader_module(&shader_module_info, None)? };

        let main_cstr = CString::new("main")?;
        let shader_stage = vk::PipelineShaderStageCreateInfo::builder()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(pending.shader_module)
            .name(&main_cstr);
        let pipeline_info = vk::ComputePipelineCreateInfo::builder()
            .stage(shader_stage.build())
            .layout(pending.pipeline_layout);
        let compute_pipelines = unsafe {
            device.create_compute_pipelines(
                vk::PipelineCache::null(),
                &[pipeline_info.build()],
                None,
            )
        }
        .map_err(|(pipelines, error)| {
            for pipeline in pipelines {
                unsafe { device.destroy_pipeline(pipeline, None) };
            }
            error
        })?;
        pending.compute_pipeline =
            *compute_pipelines.first().ok_or("Vulkan returned no compute pipeline")?;

        unsafe {
            device.destroy_shader_module(pending.shader_module, None);
        }
        pending.shader_module = vk::ShaderModule::null();

        let command_pool_info = vk::CommandPoolCreateInfo::builder()
            .queue_family_index(queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        pending.command_pool = unsafe { device.create_command_pool(&command_pool_info, None)? };

        let capabilities = VulkanBackendCapabilities {
            compute_available: true,
            // Vulkan spec guarantees GRAPHICS and COMPUTE queues implicitly support TRANSFER.
            transfer_available: queue_flags.contains(vk::QueueFlags::TRANSFER)
                || queue_flags.contains(vk::QueueFlags::COMPUTE)
                || queue_flags.contains(vk::QueueFlags::GRAPHICS),
            driver_name: "vulkan-ash-v1".to_string(),
            device_name,
        };
        pending.commit(inner, physical_device, compute_queue);
        Ok(capabilities)
    }

    pub fn submit_batch(&self, mut submission: VulkanBatchSubmission) -> VulkanBatchHandle {
        let requires_zeroize = submission.requires_zeroize;
        let host_word_bytes = submission
            .surface_words
            .as_ref()
            .and_then(|words| words.len().checked_mul(std::mem::size_of::<u32>()))
            .unwrap_or(0);

        let handle = {
            let mut inner = self.inner.lock();
            reap_quarantined(&mut inner);
            inner.metrics.total_submissions = inner.metrics.total_submissions.saturating_add(1);

            if let Some(reason) = self.admission_fallback_reason(&inner, &submission) {
                inner.metrics.cpu_fallback_submissions =
                    inner.metrics.cpu_fallback_submissions.saturating_add(1);
                allocate_handle(
                    &mut inner,
                    submission.workload,
                    VulkanExecutionPath::CpuFallback,
                    Some(reason),
                )
            } else {
                let mut handle = allocate_handle(
                    &mut inner,
                    submission.workload,
                    VulkanExecutionPath::Vulkan,
                    None,
                );
                if handle.id == 0 {
                    handle.path = VulkanExecutionPath::CpuFallback;
                    handle.fallback_reason = Some(VulkanFallbackReason::SubmissionRejected);
                    inner.metrics.cpu_fallback_submissions =
                        inner.metrics.cpu_fallback_submissions.saturating_add(1);
                    handle
                } else {
                    let timeout = effective_timeout(submission.timeout, self.config.submit_timeout);
                    match self.try_submit(&mut inner, &submission, timeout) {
                        Ok(stored) => {
                            let allocation_size = stored.allocation_size;
                            let key = handle_key(handle);
                            inner.submissions.insert(key, stored);
                            inner.metrics.vulkan_submissions =
                                inner.metrics.vulkan_submissions.saturating_add(1);
                            inner.metrics.current_gpu_allocation_bytes = inner
                                .metrics
                                .current_gpu_allocation_bytes
                                .saturating_add(allocation_size);
                            inner.metrics.peak_gpu_allocation_bytes = inner
                                .metrics
                                .peak_gpu_allocation_bytes
                                .max(inner.metrics.current_gpu_allocation_bytes);
                            handle
                        }
                        Err(error) => {
                            if error.is_device_lost() {
                                mark_faulted(&mut inner);
                            }
                            log::error!("vulkan-backend: submission failed: {}", error);
                            handle.path = VulkanExecutionPath::CpuFallback;
                            handle.fallback_reason = Some(if error.is_device_lost() {
                                VulkanFallbackReason::DriverUnavailable
                            } else {
                                VulkanFallbackReason::SubmissionRejected
                            });
                            inner.metrics.cpu_fallback_submissions =
                                inner.metrics.cpu_fallback_submissions.saturating_add(1);
                            handle
                        }
                    }
                }
            }
        };

        if requires_zeroize {
            zeroize_surface_words(&mut submission.surface_words);
            if host_word_bytes != 0 {
                let mut inner = self.inner.lock();
                inner.metrics.zeroized_host_bytes =
                    inner.metrics.zeroized_host_bytes.saturating_add(host_word_bytes as u64);
            }
        }

        handle
    }

    fn admission_fallback_reason(
        &self,
        inner: &VulkanBackendInner,
        submission: &VulkanBatchSubmission,
    ) -> Option<VulkanFallbackReason> {
        if submission.payload_len == 0 || submission.payload_len > MAX_GPU_PAYLOAD_BYTES {
            return Some(VulkanFallbackReason::SubmissionRejected);
        }

        if let Some(words) = submission.surface_words.as_ref() {
            let Some(word_bytes) = words.len().checked_mul(std::mem::size_of::<u32>()) else {
                return Some(VulkanFallbackReason::SubmissionRejected);
            };
            if words.is_empty()
                || words.len() > MAX_SURFACE_WORDS
                || word_bytes != submission.payload_len
            {
                return Some(VulkanFallbackReason::SubmissionRejected);
            }
        }

        if submission.workload == VulkanWorkloadClass::PacketPreclassification
            && submission.payload_len < self.config.packet_preclassification_min_batch_bytes
        {
            return Some(VulkanFallbackReason::BelowBatchThreshold);
        }
        if !submission.allows_gpu {
            return Some(VulkanFallbackReason::DisabledByPolicy);
        }
        match inner.state {
            VulkanBackendState::Uninitialized => {
                return Some(VulkanFallbackReason::NotInitialized);
            }
            VulkanBackendState::Disabled => {
                return Some(VulkanFallbackReason::DisabledByPolicy);
            }
            VulkanBackendState::Faulted => {
                return Some(VulkanFallbackReason::DriverUnavailable);
            }
            VulkanBackendState::Ready => {}
        }
        if active_gpu_resource_count(inner) >= MAX_PENDING_GPU_SUBMISSIONS {
            return Some(VulkanFallbackReason::SubmissionRejected);
        }
        if !inner.capabilities.compute_available || inner.device.is_none() {
            return Some(VulkanFallbackReason::CapabilityUnavailable);
        }

        // The current shader consumes only explicit u32 metadata. Callers that do not
        // provide such metadata already execute their authoritative CPU/SIMD path, so
        // they remain on that fallback instead of dispatching uninitialized GPU memory.
        if submission.surface_words.is_none() {
            return Some(VulkanFallbackReason::CapabilityUnavailable);
        }

        None
    }

    fn try_submit(
        &self,
        inner: &mut VulkanBackendInner,
        submission: &VulkanBatchSubmission,
        timeout: Duration,
    ) -> Result<VulkanStoredSubmission, SubmitError> {
        let active_count = active_gpu_resource_count(inner);
        let device = inner.device.as_ref().ok_or(SubmitError::Contract("device missing"))?;
        let words = submission
            .surface_words
            .as_ref()
            .ok_or(SubmitError::Contract("metadata words missing"))?;
        let payload_size = vk::DeviceSize::try_from(submission.payload_len)
            .map_err(|_| SubmitError::Contract("payload length does not fit DeviceSize"))?;
        let mut pending =
            PendingGpuResources::new(device, inner.command_pool, submission.requires_zeroize);

        #[cfg(test)]
        let mut stages = inner.collect_physical_stages.then(PhysicalStageSample::default);
        #[cfg(test)]
        let stage_start = {
            let enabled = inner.collect_physical_stages;
            move || enabled.then(Instant::now)
        };
        #[cfg(test)]
        let started = stage_start();
        pending.payload_size = payload_size;
        let matching = if submission.requires_zeroize {
            inner.idle_buffers.iter().position(|pair| pair.payload_size == payload_size)
        } else {
            None
        };
        if let Some(index) = matching {
            let pair = inner.idle_buffers.remove(index).expect("matched idle set");
            // Transfer the entire immutable command/binding tuple into RAII.
            pending.buffer = pair.buffer;
            pending.memory = pair.memory;
            pending.descriptor_pool = pair.descriptor_pool;
            pending.descriptor_set = pair.descriptor_set;
            pending.command_buffer = pair.command_buffer;
            pending.allocation_size = pair.allocation_size;
            if !pool_bytes_fit(
                inner.metrics.current_gpu_allocation_bytes,
                idle_buffer_bytes(&inner.idle_buffers),
                pending.allocation_size,
            ) {
                return Err(SubmitError::Contract("aggregate GPU allocation budget exceeded"));
            }
            inner.buffer_reuse_metrics.reused_pairs =
                inner.buffer_reuse_metrics.reused_pairs.saturating_add(1);
        } else if inner.idle_pool_capacity == 1 {
            // Keep the 009 single-slot miss policy for A/B comparison.
            evict_oldest_idle_buffer(
                &mut inner.idle_buffers, &mut inner.buffer_reuse_metrics,
                device, inner.command_pool,
            );
        }

        #[cfg(test)]
        if let Some(sample) = stages.as_mut() {
            sample.pool_lookup_ns = started.map(|t| t.elapsed().as_nanos());
        }
        if pending.buffer == vk::Buffer::null() {
            #[cfg(test)]
            let started = stage_start();
            let usage = vk::BufferUsageFlags::STORAGE_BUFFER;
            #[cfg(test)]
            let usage = if inner.experimental_gpu_scrub {
                usage | vk::BufferUsageFlags::TRANSFER_DST
            } else { usage };
            let buffer_info = vk::BufferCreateInfo::builder()
                .size(payload_size)
                .usage(usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE);
            pending.buffer = unsafe { device.create_buffer(&buffer_info, None)? };
            let memory_requirements = unsafe { device.get_buffer_memory_requirements(pending.buffer) };
            let active_bytes = inner.metrics.current_gpu_allocation_bytes;
            // If active/quarantined resources alone prevent allocation,
            // leave unrelated clean cached entries intact.
            if !pool_bytes_fit(active_bytes, 0, memory_requirements.size) {
                return Err(SubmitError::Contract("aggregate GPU allocation budget exceeded"));
            }
            // Deterministic FIFO eviction only under slot/byte pressure.
            while active_count.saturating_add(inner.idle_buffers.len()) >= MAX_PENDING_GPU_SUBMISSIONS
                || !pool_bytes_fit(
                    active_bytes,
                    idle_buffer_bytes(&inner.idle_buffers),
                    memory_requirements.size,
                )
            {
                if !evict_oldest_idle_buffer(
                    &mut inner.idle_buffers, &mut inner.buffer_reuse_metrics,
                    device, inner.command_pool,
                ) {
                    return Err(SubmitError::Contract("aggregate GPU resource budget exceeded"));
                }
            }

            let instance = inner.instance.as_ref().ok_or(SubmitError::Contract("instance missing"))?;
            let memory_properties =
                unsafe { instance.get_physical_device_memory_properties(inner.physical_device) };
            let required = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            #[cfg(test)]
            let required = if inner.experimental_cached_memory {
                required | vk::MemoryPropertyFlags::HOST_CACHED
            } else { required };
            let memory_type_index = (0..memory_properties.memory_type_count)
                .find(|&index| {
                    (memory_requirements.memory_type_bits & (1 << index)) != 0
                        && memory_properties.memory_types[index as usize].property_flags.contains(required)
                })
                .ok_or(SubmitError::Contract("no compatible required host memory type"))?;
            #[cfg(test)]
            if inner.experimental_cached_memory || inner.experimental_gpu_scrub {
                println!("FT04_SCRUB_MEMORY,index={},flags={:?},payload={},allocation={}",
                    memory_type_index, memory_properties.memory_types[memory_type_index as usize].property_flags,
                    payload_size, memory_requirements.size);
            }
            let allocation_info = vk::MemoryAllocateInfo::builder()
                .allocation_size(memory_requirements.size)
                .memory_type_index(memory_type_index);
            pending.memory = unsafe { device.allocate_memory(&allocation_info, None)? };
            pending.allocation_size = memory_requirements.size;
            unsafe { device.bind_buffer_memory(pending.buffer, pending.memory, 0)? };
            inner.buffer_reuse_metrics.allocated_pairs =
                inner.buffer_reuse_metrics.allocated_pairs.saturating_add(1);
            #[cfg(test)]
            if let Some(sample) = stages.as_mut() {
                sample.buffer_allocate_ns = started.map(|t| t.elapsed().as_nanos());
            }
        }

        #[cfg(test)]
        let started = stage_start();
        let mapped = unsafe {
            device.map_memory(pending.memory, 0, payload_size, vk::MemoryMapFlags::empty())?
        };
        let bytes = words
            .len()
            .checked_mul(std::mem::size_of::<u32>())
            .ok_or(SubmitError::Contract("metadata byte length overflow"))?;
        unsafe {
            std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), mapped.cast::<u8>(), bytes);
            device.unmap_memory(pending.memory);
        }

        #[cfg(test)]
        if let Some(sample) = stages.as_mut() {
            sample.input_map_copy_ns = started.map(|t| t.elapsed().as_nanos());
        }
        if pending.descriptor_set == vk::DescriptorSet::null() {
            #[cfg(test)]
            let started = stage_start();
            let descriptor_pool_sizes = [vk::DescriptorPoolSize::builder()
                .ty(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .build()];
            let descriptor_pool_info =
                vk::DescriptorPoolCreateInfo::builder().max_sets(1).pool_sizes(&descriptor_pool_sizes);
            pending.descriptor_pool =
                unsafe { device.create_descriptor_pool(&descriptor_pool_info, None)? };
            let layouts = [inner.descriptor_set_layout];
            let descriptor_set_info = vk::DescriptorSetAllocateInfo::builder()
                .descriptor_pool(pending.descriptor_pool)
                .set_layouts(&layouts);
            let descriptor_sets = unsafe { device.allocate_descriptor_sets(&descriptor_set_info)? };
            pending.descriptor_set = *descriptor_sets
                .first()
                .ok_or(SubmitError::Contract("Vulkan returned no descriptor set"))?;
            inner.descriptor_reuse_metrics.allocated_sets =
                inner.descriptor_reuse_metrics.allocated_sets.saturating_add(1);
            #[cfg(test)]
            if let Some(sample) = stages.as_mut() {
                sample.descriptor_allocate_ns = started.map(|t| t.elapsed().as_nanos());
            }
            #[cfg(test)]
            let started = stage_start();
            let descriptor_buffer_info = [vk::DescriptorBufferInfo::builder()
                .buffer(pending.buffer)
                .offset(0)
                .range(payload_size)
                .build()];
            let descriptor_writes = [vk::WriteDescriptorSet::builder()
                .dst_set(pending.descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&descriptor_buffer_info)
                .build()];
            unsafe { device.update_descriptor_sets(&descriptor_writes, &[]) };
            inner.descriptor_reuse_metrics.updated_sets =
                inner.descriptor_reuse_metrics.updated_sets.saturating_add(1);
            #[cfg(test)]
            if let Some(sample) = stages.as_mut() {
                sample.descriptor_update_ns = started.map(|t| t.elapsed().as_nanos());
            }
        } else {
            // Reused only with the exact same buffer, offset, range, layout
            // and device, after completion and full allocation zeroization.
            inner.descriptor_reuse_metrics.reused_sets =
                inner.descriptor_reuse_metrics.reused_sets.saturating_add(1);
        }
        if pending.command_buffer == vk::CommandBuffer::null() {
            #[cfg(test)]
            let started = stage_start();
            let command_buffer_info = vk::CommandBufferAllocateInfo::builder()
                .command_pool(inner.command_pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            let command_buffers = unsafe { device.allocate_command_buffers(&command_buffer_info)? };
            pending.command_buffer = *command_buffers
                .first()
                .ok_or(SubmitError::Contract("Vulkan returned no command buffer"))?;
            inner.command_reuse_metrics.allocated_commands =
                inner.command_reuse_metrics.allocated_commands.saturating_add(1);
            #[cfg(test)]
            if let Some(sample) = stages.as_mut() {
                sample.command_allocate_ns = started.map(|t| t.elapsed().as_nanos());
            }
            #[cfg(test)]
            let started = stage_start();
            let begin_info = vk::CommandBufferBeginInfo::builder()
                .flags(vk::CommandBufferUsageFlags::empty());
            unsafe {
                device.begin_command_buffer(pending.command_buffer, &begin_info)?;
                device.cmd_bind_pipeline(
                    pending.command_buffer,
                    vk::PipelineBindPoint::COMPUTE,
                    inner.compute_pipeline,
                );
            }
            unsafe {
                device.cmd_bind_descriptor_sets(
                    pending.command_buffer,
                    vk::PipelineBindPoint::COMPUTE,
                    inner.pipeline_layout,
                    0,
                    &[pending.descriptor_set],
                    &[],
                );
            }

            let element_count = submission.payload_len / std::mem::size_of::<u32>();
            let group_count = element_count
                .checked_add(63)
                .ok_or(SubmitError::Contract("dispatch group count overflow"))?
                / 64;
            let group_count = u32::try_from(group_count)
                .map_err(|_| SubmitError::Contract("dispatch group count exceeds u32"))?;
            #[cfg(test)]
            let group_count = inner.experimental_dispatch_groups.unwrap_or(group_count);
            unsafe {
                device.cmd_dispatch(pending.command_buffer, group_count, 1, 1);
                device.end_command_buffer(pending.command_buffer)?;
            }
            inner.command_reuse_metrics.recorded_commands =
                inner.command_reuse_metrics.recorded_commands.saturating_add(1);
            #[cfg(test)]
            if let Some(sample) = stages.as_mut() {
                sample.command_record_ns = started.map(|t| t.elapsed().as_nanos());
            }
        } else {
            // The cache transfers the entire immutable binding/dispatch
            // tuple. Same payload size implies the same dispatch geometry.
            // Queue completion was verified before release; no simultaneous
            // use, reset, descriptor update or re-recording is necessary.
            inner.command_reuse_metrics.reused_commands =
                inner.command_reuse_metrics.reused_commands.saturating_add(1);
        }

        #[cfg(test)]
        let started = stage_start();
        // Transfer ownership into the existing RAII guard before reset.
        if let Some(fence) = inner.idle_fences.pop() {
            pending.fence = fence;
            match unsafe { device.reset_fences(&[pending.fence]) } {
                Ok(()) => {
                    inner.fence_reuse_metrics.reset_for_reuse =
                        inner.fence_reuse_metrics.reset_for_reuse.saturating_add(1);
                }
                Err(error) => {
                    inner.fence_reuse_metrics.reset_failed =
                        inner.fence_reuse_metrics.reset_failed.saturating_add(1);
                    if error == vk::Result::ERROR_DEVICE_LOST {
                        return Err(error.into());
                    }
                    // A previously completed fence with failed reset is discarded.
                    // Retry allocation using the original path, never submit it.
                    unsafe { device.destroy_fence(pending.fence, None) };
                    pending.fence = vk::Fence::null();
                }
            }
        }
        if pending.fence == vk::Fence::null() {
            let fence_info = vk::FenceCreateInfo::builder();
            pending.fence = unsafe { device.create_fence(&fence_info, None)? };
            inner.fence_reuse_metrics.created =
                inner.fence_reuse_metrics.created.saturating_add(1);
        }
        #[cfg(test)]
        if let Some(sample) = stages.as_mut() {
            sample.fence_prepare_ns = started.map(|t| t.elapsed().as_nanos());
        }
        #[cfg(test)]
        let started = stage_start();
        let command_buffers = [pending.command_buffer];
        let submit_info = [vk::SubmitInfo::builder().command_buffers(&command_buffers).build()];
        unsafe {
            device.queue_submit(inner.compute_queue, &submit_info, pending.fence)?;
        }

        #[cfg(test)]
        if let Some(sample) = stages.as_mut() {
            sample.queue_submit_ns = started.map(|t| t.elapsed().as_nanos());
        }
        let now = Instant::now();
        let deadline = now.checked_add(timeout).unwrap_or(now);
        #[cfg(test)]
        {
            let mut stored = pending.into_stored(submission.workload, deadline);
            stored.physical_stages = stages;
            Ok(stored)
        }
        #[cfg(not(test))]
        {
            Ok(pending.into_stored(submission.workload, deadline))
        }
    }

    pub fn poll_completion(&self, handle: VulkanBatchHandle) -> VulkanPollStatus {
        if handle.path == VulkanExecutionPath::CpuFallback {
            return VulkanPollStatus::Completed;
        }
        let key = handle_key(handle);
        let mut inner = self.inner.lock();
        reap_quarantined(&mut inner);
        if let Some(record) = inner.terminal_results.get(&key) {
            return record.status;
        }

        let Some(submission) = inner.submissions.get(&key) else {
            return VulkanPollStatus::Missing;
        };
        if submission.completed_at.is_some() {
            return VulkanPollStatus::Completed;
        }
        let fence = submission.fence;
        let deadline = submission.deadline;
        let Some(device) = inner.device.clone() else {
            terminalize_submission(
                &mut inner,
                key,
                VulkanPollStatus::Missing,
                VulkanFallbackReason::DriverUnavailable,
                Instant::now(),
            );
            mark_faulted(&mut inner);
            return VulkanPollStatus::Missing;
        };

        let now = Instant::now();
        match unsafe { device.get_fence_status(fence) } {
            Ok(true) => {
                if let Some(submission) = inner.submissions.get_mut(&key) {
                    submission.completed_at = Some(now);
                }
                VulkanPollStatus::Completed
            }
            Ok(false) if now >= deadline => {
                terminalize_submission(
                    &mut inner,
                    key,
                    VulkanPollStatus::TimedOut,
                    VulkanFallbackReason::Timeout,
                    now,
                );
                inner.metrics.timed_out_submissions =
                    inner.metrics.timed_out_submissions.saturating_add(1);
                mark_faulted(&mut inner);
                VulkanPollStatus::TimedOut
            }
            Ok(false) => VulkanPollStatus::Pending,
            Err(error) => {
                log::error!(
                    "vulkan-backend: fence status failed for id={} generation={}: {:?}",
                    handle.id,
                    handle.generation,
                    error
                );
                terminalize_submission(
                    &mut inner,
                    key,
                    VulkanPollStatus::Missing,
                    VulkanFallbackReason::DriverUnavailable,
                    now,
                );
                mark_faulted(&mut inner);
                VulkanPollStatus::Missing
            }
        }
    }

    pub async fn wait_for_completion(&self, handle: VulkanBatchHandle) -> VulkanBatchResult {
        if handle.path == VulkanExecutionPath::CpuFallback {
            return fallback_result(handle, handle.fallback_reason, Instant::now());
        }

        loop {
            match self.poll_completion(handle) {
                VulkanPollStatus::Completed => {
                    let mut inner = self.inner.lock();
                    if let Some(record) = take_terminal_result(&mut inner, handle_key(handle)) {
                        return fallback_result(
                            handle,
                            Some(record.fallback_reason),
                            record.completed_at,
                        );
                    }
                    let key = handle_key(handle);
                    let Some(submission) = inner.submissions.remove(&key) else {
                        return fallback_result(
                            handle,
                            Some(VulkanFallbackReason::SubmissionRejected),
                            Instant::now(),
                        );
                    };
                    let workload = submission.workload;
                    let completed_at = submission.completed_at.unwrap_or_else(Instant::now);
                    match release_gpu_submission(&mut inner, submission) {
                        Ok(()) => {}
                        Err(submission) => {
                            // Compute completion alone is not successful release.
                            // Keep allocation charged and never advertise Vulkan
                            // success while required cleanup is unconfirmed.
                            inner.quarantined.insert(key, submission);
                            mark_faulted(&mut inner);
                            inner.metrics.cpu_fallback_submissions =
                                inner.metrics.cpu_fallback_submissions.saturating_add(1);
                            log::error!("vulkan-backend: required release failed; resources quarantined");
                            return fallback_result(handle,
                                Some(VulkanFallbackReason::DriverUnavailable), Instant::now());
                        }
                    }
                    inner.metrics.completed_vulkan_submissions =
                        inner.metrics.completed_vulkan_submissions.saturating_add(1);
                    return VulkanBatchResult {
                        handle,
                        path: VulkanExecutionPath::Vulkan,
                        workload,
                        fallback_reason: None,
                        completed_at,
                    };
                }
                VulkanPollStatus::TimedOut | VulkanPollStatus::Missing => {
                    let mut inner = self.inner.lock();
                    if let Some(record) = take_terminal_result(&mut inner, handle_key(handle)) {
                        return fallback_result(
                            handle,
                            Some(record.fallback_reason),
                            record.completed_at,
                        );
                    }
                    return fallback_result(
                        handle,
                        Some(VulkanFallbackReason::SubmissionRejected),
                        Instant::now(),
                    );
                }
                VulkanPollStatus::Pending => {
                    sleep(Duration::from_millis(MIN_PENDING_POLL_MS)).await;
                }
            }
        }
    }

    pub fn retire_submission(&self, handle: VulkanBatchHandle) {
        if handle.path == VulkanExecutionPath::CpuFallback {
            return;
        }
        let key = handle_key(handle);
        let mut inner = self.inner.lock();
        reap_quarantined(&mut inner);
        if let Some(submission) = inner.submissions.remove(&key) {
            let signaled = match inner.device.clone() {
                Some(device) => match unsafe { device.get_fence_status(submission.fence) } {
                    Ok(signaled) => signaled,
                    Err(_) => {
                        mark_faulted(&mut inner);
                        false
                    }
                },
                None => {
                    mark_faulted(&mut inner);
                    false
                }
            };
            if signaled {
                if let Err(submission) = release_gpu_submission(&mut inner, submission) {
                    inner.quarantined.insert(key, submission);
                    mark_faulted(&mut inner);
                }
            } else {
                inner.quarantined.insert(key, submission);
            }
        }
        let _ = take_terminal_result(&mut inner, key);
    }

    /// Refines screenshot pixels using the process-wide acceleration policy.
    /// Swaps R and B channels (BGRA <-> RGBA) with exact scalar semantics.
    pub fn refine_screenshot_pixels(&self, pixels: &mut [u32]) {
        #[cfg(target_arch = "x86_64")]
        {
            if std::is_x86_feature_detected!("avx2") {
                unsafe {
                    self.refine_pixels_avx2(pixels);
                }
                return;
            }
        }
        refine_pixels_portable(pixels);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn refine_pixels_avx2(&self, pixels: &mut [u32]) {
        let mask = _mm256_setr_epi8(
            2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15, 2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8,
            11, 14, 13, 12, 15,
        );
        for chunk in pixels.chunks_mut(8) {
            if chunk.len() < 8 {
                refine_pixels_portable(chunk);
                break;
            }
            let ptr = chunk.as_mut_ptr().cast::<__m256i>();
            let data = _mm256_loadu_si256(ptr);
            let shuffled = _mm256_shuffle_epi8(data, mask);
            _mm256_storeu_si256(ptr, shuffled);
        }
    }
}

fn zeroize_surface_words(words: &mut Option<Vec<u32>>) {
    if let Some(words) = words.as_mut() {
        words.zeroize();
    }
}

fn refine_pixels_portable(pixels: &mut [u32]) {
    for pixel in pixels {
        let high = (*pixel >> 16) & 0xFF;
        let low = *pixel & 0xFF;
        *pixel = (*pixel & 0xFF00_FF00) | (low << 16) | high;
    }
}

fn effective_timeout(requested: Duration, configured: Duration) -> Duration {
    let hard_max = Duration::from_millis(MAX_TIMEOUT_MS);
    let configured = if configured.is_zero() {
        Duration::from_millis(DEFAULT_TIMEOUT_MS)
    } else {
        configured.min(hard_max)
    };
    if requested.is_zero() {
        configured
    } else {
        requested.min(configured).min(hard_max)
    }
}

fn handle_key(handle: VulkanBatchHandle) -> SubmissionKey {
    SubmissionKey { generation: handle.generation, id: handle.id }
}

fn allocate_handle(
    inner: &mut VulkanBackendInner,
    workload: VulkanWorkloadClass,
    path: VulkanExecutionPath,
    fallback_reason: Option<VulkanFallbackReason>,
) -> VulkanBatchHandle {
    if inner.handle_space_exhausted {
        return VulkanBatchHandle { id: 0, generation: 0, workload, path, fallback_reason };
    }
    let id = inner.next_submission_id;
    let generation = inner.submission_generation;
    if inner.next_submission_id == u64::MAX {
        if inner.submission_generation == u64::MAX {
            inner.handle_space_exhausted = true;
        } else {
            inner.next_submission_id = 1;
            inner.submission_generation += 1;
        }
    } else {
        inner.next_submission_id += 1;
    }
    VulkanBatchHandle { id, generation, workload, path, fallback_reason }
}

fn idle_buffer_bytes(pool: &VecDeque<IdleBufferPair>) -> u64 {
    pool.iter().fold(0u64, |sum, pair| sum.saturating_add(pair.allocation_size))
}

fn pool_bytes_fit(active: u64, idle: u64, incoming: u64) -> bool {
    active.checked_add(idle)
        .and_then(|sum| sum.checked_add(incoming))
        .is_some_and(|sum| sum <= MAX_TOTAL_GPU_ALLOCATION_BYTES)
}

fn evict_oldest_idle_buffer(
    pool: &mut VecDeque<IdleBufferPair>,
    metrics: &mut VulkanBufferReuseMetrics,
    device: &Device,
    command_pool: vk::CommandPool,
) -> bool {
    if let Some(pair) = pool.pop_front() {
        pair.destroy(device, command_pool);
        metrics.evicted_pairs = metrics.evicted_pairs.saturating_add(1);
        true
    } else {
        false
    }
}

fn active_gpu_resource_count(inner: &VulkanBackendInner) -> usize {
    inner.submissions.len().saturating_add(inner.quarantined.len())
}

fn metrics_snapshot(inner: &VulkanBackendInner) -> VulkanBackendMetrics {
    let mut metrics = inner.metrics;
    metrics.pending_gpu_submissions = inner.submissions.len();
    metrics.quarantined_gpu_submissions = inner.quarantined.len();
    metrics
}

fn mark_faulted(inner: &mut VulkanBackendInner) {
    if inner.state != VulkanBackendState::Faulted {
        inner.metrics.driver_faults = inner.metrics.driver_faults.saturating_add(1);
    }
    inner.state = VulkanBackendState::Faulted;
    inner.capabilities.compute_available = false;
    inner.capabilities.transfer_available = false;
}

fn terminalize_submission(
    inner: &mut VulkanBackendInner,
    key: SubmissionKey,
    status: VulkanPollStatus,
    fallback_reason: VulkanFallbackReason,
    completed_at: Instant,
) {
    if let Some(submission) = inner.submissions.remove(&key) {
        inner.quarantined.insert(key, submission);
        inner.metrics.cpu_fallback_submissions =
            inner.metrics.cpu_fallback_submissions.saturating_add(1);
    }
    insert_terminal_result(
        inner,
        key,
        VulkanTerminalRecord { status, fallback_reason, completed_at },
    );
}

fn insert_terminal_result(
    inner: &mut VulkanBackendInner,
    key: SubmissionKey,
    record: VulkanTerminalRecord,
) {
    if !inner.terminal_results.contains_key(&key) {
        while inner.terminal_results.len() >= MAX_TERMINAL_RESULTS {
            let Some(oldest) = inner.terminal_order.pop_front() else {
                break;
            };
            inner.terminal_results.remove(&oldest);
        }
        inner.terminal_order.push_back(key);
    }
    inner.terminal_results.insert(key, record);
}

fn take_terminal_result(
    inner: &mut VulkanBackendInner,
    key: SubmissionKey,
) -> Option<VulkanTerminalRecord> {
    let record = inner.terminal_results.remove(&key)?;
    inner.terminal_order.retain(|candidate| *candidate != key);
    Some(record)
}

fn fallback_result(
    handle: VulkanBatchHandle,
    reason: Option<VulkanFallbackReason>,
    completed_at: Instant,
) -> VulkanBatchResult {
    VulkanBatchResult {
        handle,
        path: VulkanExecutionPath::CpuFallback,
        workload: handle.workload,
        fallback_reason: reason.or(handle.fallback_reason),
        completed_at,
    }
}

fn reap_quarantined(inner: &mut VulkanBackendInner) {
    let Some(device) = inner.device.clone() else {
        return;
    };
    let keys: Vec<SubmissionKey> = inner.quarantined.keys().copied().collect();
    for key in keys {
        let Some(submission) = inner.quarantined.get(&key) else {
            continue;
        };
        let fence = submission.fence;
        // A compute fence does not prove a subsequent scrub submission is done.
        // Reaping must be non-blocking while that separate fence is pending.
        #[cfg(test)]
        if let Some((_, scrub_fence)) = submission.scrub_pending {
            match unsafe { device.get_fence_status(scrub_fence) } {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    mark_faulted(inner);
                    continue;
                }
            }
        }
        match unsafe { device.get_fence_status(fence) } {
            Ok(true) => {
                let Some(submission) = inner.quarantined.remove(&key) else {
                    continue;
                };
                if let Err(submission) = release_gpu_submission(inner, submission) {
                    inner.quarantined.insert(key, submission);
                    mark_faulted(inner);
                }
            }
            Ok(false) => {}
            Err(_) => mark_faulted(inner),
        }
    }
}

fn release_gpu_submission(
    inner: &mut VulkanBackendInner,
    submission: VulkanStoredSubmission,
) -> Result<(), VulkanStoredSubmission> {
    #[cfg(test)]
    let mut submission = submission;
    let Some(device) = inner.device.clone() else {
        return Err(submission);
    };
    #[cfg(test)]
    if inner.inject_scrub_failure && submission.requires_zeroize {
        return Err(submission);
    }
    #[cfg(test)]
    let mut physical_stages = submission.physical_stages;
    #[cfg(test)]
    let zeroize_started = (physical_stages.is_some() && submission.requires_zeroize).then(Instant::now);
    #[cfg(test)]
    let fill_eligible = inner.experimental_gpu_scrub
        && submission.requires_zeroize && submission.payload_size == submission.allocation_size
        && submission.allocation_size != 0 && submission.allocation_size % 4 == 0
        && submission.buffer != vk::Buffer::null();
    #[cfg(not(test))]
    let fill_eligible = false;
    #[cfg(test)]
    if fill_eligible {
        if experimental_full_buffer_fill(inner, &device, &mut submission).is_err() {
            return Err(submission);
        }
        inner.experimental_fill_count = inner.experimental_fill_count.saturating_add(1);
    }
    if submission.requires_zeroize && !fill_eligible
        && zeroize_device_memory(&device, submission.memory, submission.allocation_size).is_err()
    {
        return Err(submission);
    }

    #[cfg(test)]
    if let Some(sample) = physical_stages.as_mut() {
        sample.zeroize_ns = zeroize_started.map(|t| t.elapsed().as_nanos());
    }
    #[cfg(test)]
    let cleanup_started = physical_stages.is_some().then(Instant::now);

    // Every release caller has observed fence completion. The existing
    // zeroization failure return above precedes this ownership transfer.
    // Reusable command and binding resources move together after cleanup.
    if submission.fence != vk::Fence::null() {
        if inner.state == VulkanBackendState::Ready
            && inner.idle_fences.len() < inner.idle_pool_capacity
            && active_gpu_resource_count(inner).saturating_add(inner.idle_fences.len())
                < MAX_PENDING_GPU_SUBMISSIONS
        {
            inner.idle_fences.push(submission.fence);
            inner.fence_reuse_metrics.cached =
                inner.fence_reuse_metrics.cached.saturating_add(1);
        } else {
            unsafe { device.destroy_fence(submission.fence, None) };
        }
    }

    // Only completed submissions which already passed the original full
    // allocation wipe are eligible. Exact logical length avoids descriptor
    // range changes. Non-scrubbed, faulted, and excess pairs are destroyed.
    if submission.requires_zeroize
        && inner.state == VulkanBackendState::Ready
        && inner.idle_buffers.len() < inner.idle_pool_capacity
        && active_gpu_resource_count(inner).saturating_add(inner.idle_buffers.len())
            < MAX_PENDING_GPU_SUBMISSIONS
        // current bytes still include this completed allocation; transferring
        // to idle must not increase the total.
        && pool_bytes_fit(inner.metrics.current_gpu_allocation_bytes,
            idle_buffer_bytes(&inner.idle_buffers), 0)
        && submission.fence != vk::Fence::null()
        && submission.buffer != vk::Buffer::null()
        && submission.memory != vk::DeviceMemory::null()
        && submission.descriptor_pool != vk::DescriptorPool::null()
        && submission.descriptor_set != vk::DescriptorSet::null()
        && submission.command_buffer != vk::CommandBuffer::null()
        && inner.command_pool != vk::CommandPool::null()
        && submission.payload_size != 0
        && submission.payload_size <= submission.allocation_size
    {
        inner.idle_buffers.push_back(IdleBufferPair {
            command_buffer: submission.command_buffer,
            descriptor_pool: submission.descriptor_pool,
            descriptor_set: submission.descriptor_set,
            buffer: submission.buffer,
            memory: submission.memory,
            payload_size: submission.payload_size,
            allocation_size: submission.allocation_size,
        });
        inner.buffer_reuse_metrics.cached_pairs =
            inner.buffer_reuse_metrics.cached_pairs.saturating_add(1);
        inner.descriptor_reuse_metrics.cached_sets =
            inner.descriptor_reuse_metrics.cached_sets.saturating_add(1);
        inner.command_reuse_metrics.cached_commands =
            inner.command_reuse_metrics.cached_commands.saturating_add(1);
    } else {
        unsafe {
            if submission.command_buffer != vk::CommandBuffer::null()
                && inner.command_pool != vk::CommandPool::null()
            {
                device.free_command_buffers(inner.command_pool, &[submission.command_buffer]);
            }
            if submission.descriptor_pool != vk::DescriptorPool::null() {
                device.destroy_descriptor_pool(submission.descriptor_pool, None);
            }
            if submission.buffer != vk::Buffer::null() {
                device.destroy_buffer(submission.buffer, None);
            }
            if submission.memory != vk::DeviceMemory::null() {
                device.free_memory(submission.memory, None);
            }
        }
    }

    inner.metrics.current_gpu_allocation_bytes =
        inner.metrics.current_gpu_allocation_bytes.saturating_sub(submission.allocation_size);
    if submission.requires_zeroize {
        inner.metrics.zeroized_device_bytes =
            inner.metrics.zeroized_device_bytes.saturating_add(submission.allocation_size);
    }
    #[cfg(test)]
    if let Some(mut sample) = physical_stages {
        sample.cleanup_after_zeroize_ns = cleanup_started.map(|t| t.elapsed().as_nanos());
        // The harness drains after each completion. Fail rather than silently
        // dropping measurements if another test uses the collector incorrectly.
        assert!(inner.physical_stage_samples.len() < MAX_PENDING_GPU_SUBMISSIONS);
        inner.physical_stage_samples.push_back(sample);
    }
    Ok(())
}

// Synthetic test-only candidate. Compute completion is already observed.
// A separate fence owns the fill submission; no reset of the compute fence.
// On a failed/uncertain submit or wait, retain the fill objects in the
// quarantined allocation. No cache admission until fill completion.
#[cfg(test)]
fn experimental_full_buffer_fill(
    inner: &VulkanBackendInner,
    device: &Device,
    submission: &mut VulkanStoredSubmission,
) -> Result<(), vk::Result> {
    if submission.scrub_pending.is_none() {
        let info = vk::CommandBufferAllocateInfo::builder()
            .command_pool(inner.command_pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1);
        let cmd = unsafe { device.allocate_command_buffers(&info)? }[0];
        let record = (|| -> Result<(), vk::Result> {
            unsafe {
                device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::builder()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
                let prior = [vk::MemoryBarrier::builder()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE).build()];
                device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &prior, &[], &[]);
                device.cmd_fill_buffer(cmd, submission.buffer, 0, submission.allocation_size, 0);
                let visible = [vk::MemoryBarrier::builder()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ | vk::AccessFlags::HOST_WRITE).build()];
                device.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::HOST, vk::DependencyFlags::empty(), &visible, &[], &[]);
                device.end_command_buffer(cmd)?;
            }
            Ok(())
        })();
        if let Err(e) = record {
            unsafe { device.free_command_buffers(inner.command_pool, &[cmd]); }
            return Err(e);
        }
        let fence = match unsafe { device.create_fence(&vk::FenceCreateInfo::default(),None) } {
            Ok(f) => f,
            Err(e) => {
                unsafe { device.free_command_buffers(inner.command_pool,&[cmd]); }
                return Err(e);
            }
        };
        // Ownership is recorded before submit. Even a failed submit is not
        // silently treated as proof of scrub or immediately retried.
        submission.scrub_pending = Some((cmd,fence));
        let commands = [cmd];
        let infos = [vk::SubmitInfo::builder().command_buffers(&commands).build()];
        unsafe { device.queue_submit(inner.compute_queue,&infos,fence)?; }
    }
    let (cmd,fence) = submission.scrub_pending.expect("fill ownership");
    unsafe {
        device.wait_for_fences(&[fence],true,MAX_TIMEOUT_MS * 1_000_000)?;
        device.destroy_fence(fence,None);
        device.free_command_buffers(inner.command_pool,&[cmd]);
    }
    submission.scrub_pending = None;
    Ok(())
}

fn zeroize_device_memory(
    device: &Device,
    memory: vk::DeviceMemory,
    allocation_size: vk::DeviceSize,
) -> Result<(), vk::Result> {
    if memory == vk::DeviceMemory::null() || allocation_size == 0 {
        return Ok(());
    }
    let length =
        usize::try_from(allocation_size).map_err(|_| vk::Result::ERROR_OUT_OF_HOST_MEMORY)?;
    let pointer =
        unsafe { device.map_memory(memory, 0, allocation_size, vk::MemoryMapFlags::empty())? };
    unsafe {
        std::ptr::write_bytes(pointer.cast::<u8>(), 0, length);
        device.unmap_memory(memory);
    }
    Ok(())
}

// VK_ERROR_DEVICE_LOST permits object destruction for lifetime purposes,
// but is never evidence of successful execution or memory sanitization.
// Other wait failures do not establish that commands are no longer in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TeardownDisposition { Idle, Lost, Unverified }

fn teardown_disposition(result: Result<(), vk::Result>) -> TeardownDisposition {
    match result {
        Ok(()) => TeardownDisposition::Idle,
        Err(vk::Result::ERROR_DEVICE_LOST) => TeardownDisposition::Lost,
        Err(_) => TeardownDisposition::Unverified,
    }
}

impl Drop for VulkanBackendInner {
    fn drop(&mut self) {
        if let Some(device) = self.device.clone() {
            let disposition = teardown_disposition(unsafe { device.device_wait_idle() });
            if disposition == TeardownDisposition::Unverified {
                // Fail closed: do not map, free, destroy or unload a context
                // whose queues may still own memory. This exceptional path
                // intentionally retains the driver objects until process exit;
                // a supervised reset/recovery policy must be established
                // before accepting real secret workloads.
                log::error!("vulkan-backend: teardown idle unverified; retaining context, scrub not confirmed");
                std::mem::forget(self._entry.take());
                std::mem::forget(self.instance.take());
                std::mem::forget(self.device.take());
                return;
            }
            if disposition == TeardownDisposition::Lost {
                log::error!("vulkan-backend: device lost; object destruction allowed, scrub not confirmed");
            }

            let submissions = std::mem::take(&mut self.submissions);
            let quarantined = std::mem::take(&mut self.quarantined);
            for submission in submissions.into_values().chain(quarantined.into_values()) {
                #[cfg(test)]
                if let Some((cmd,fence)) = submission.scrub_pending {
                    // Existing teardown has already attempted device_wait_idle.
                    unsafe {
                        device.destroy_fence(fence,None);
                        device.free_command_buffers(self.command_pool,&[cmd]);
                    }
                }
                if submission.requires_zeroize && disposition == TeardownDisposition::Idle {
                    if let Err(error) = zeroize_device_memory(
                        &device, submission.memory, submission.allocation_size,
                    ) {
                        // No scrub-success claim on this exceptional path.
                        log::error!("vulkan-backend: teardown scrub unconfirmed: {:?}", error);
                    }
                }
                unsafe {
                    if submission.fence != vk::Fence::null() {
                        device.destroy_fence(submission.fence, None);
                    }
                    if submission.command_buffer != vk::CommandBuffer::null()
                        && self.command_pool != vk::CommandPool::null()
                    {
                        device
                            .free_command_buffers(self.command_pool, &[submission.command_buffer]);
                    }
                    if submission.descriptor_pool != vk::DescriptorPool::null() {
                        device.destroy_descriptor_pool(submission.descriptor_pool, None);
                    }
                    if submission.buffer != vk::Buffer::null() {
                        device.destroy_buffer(submission.buffer, None);
                    }
                    if submission.memory != vk::DeviceMemory::null() {
                        device.free_memory(submission.memory, None);
                    }
                }
            }

            while let Some(pair) = self.idle_buffers.pop_front() {
                pair.destroy(&device, self.command_pool);
            }

            unsafe {
                while let Some(fence) = self.idle_fences.pop() {
                    device.destroy_fence(fence, None);
                }
                if self.command_pool != vk::CommandPool::null() {
                    device.destroy_command_pool(self.command_pool, None);
                }
                if self.compute_pipeline != vk::Pipeline::null() {
                    device.destroy_pipeline(self.compute_pipeline, None);
                }
                if self.pipeline_layout != vk::PipelineLayout::null() {
                    device.destroy_pipeline_layout(self.pipeline_layout, None);
                }
                if self.descriptor_set_layout != vk::DescriptorSetLayout::null() {
                    device.destroy_descriptor_set_layout(self.descriptor_set_layout, None);
                }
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

unsafe impl Send for VulkanBackend {}
unsafe impl Sync for VulkanBackend {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_cache_starts_empty() {
        let backend = VulkanBackend::new(test_config());
        assert_eq!(backend.fence_reuse_metrics(), VulkanFenceReuseMetrics::default());
    }

    // Explicit hardware run; this tests the lifecycle and counters, not output
    // parity. Run canonical readback parity separately on the same device.
    #[tokio::test]
    #[ignore = "requires explicitly selected physical Vulkan device"]
    async fn fence_reuse_physical_smoke() {
        let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan: true,
            ..test_config()
        }, 1);
        assert!(backend.initialize().compute_available);
        for _ in 0..8 {
            let mut request = submission(
                VulkanWorkloadClass::AuditScan, 260, Some(vec![u32::MAX; 65]),
            );
            request.requires_zeroize = true;
            let handle = backend.submit_batch(request);
            let result = backend.wait_for_completion(handle).await;
            assert_eq!(result.path, VulkanExecutionPath::Vulkan);
            assert_eq!(backend.metrics().current_gpu_allocation_bytes, 0);
        }
        let counters = backend.fence_reuse_metrics();
        assert_eq!(counters.created, 1);
        assert_eq!(counters.reset_for_reuse, 7);
        assert_eq!(counters.reset_failed, 0);
        assert_eq!(counters.cached, 8);
        assert!(counters.idle);
        assert_eq!(backend.metrics().completed_vulkan_submissions, 8);
        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
    }

    #[test]
    fn buffer_cache_starts_empty() {
        let backend = VulkanBackend::new(test_config());
        assert_eq!(backend.buffer_reuse_metrics(), VulkanBufferReuseMetrics::default());
    }

    // Actual Vulkan output must be read before the production cleanup wipes
    // the allocation. This helper is test-only; no public readback API.
    async fn assert_buffer_reuse_dispatch(backend: &VulkanBackend, n: usize, seed: u32, wipe: bool) {
        let input: Vec<u32> = (0..n).map(|i| seed.wrapping_add(i as u32)).collect();
        let mut expected = input.clone();
        cosm_gpgpu_core::increment_u32_scalar(&mut expected);
        let mut request = submission(VulkanWorkloadClass::AuditScan, n * 4, Some(input));
        request.requires_zeroize = wipe;
        let handle = backend.submit_batch(request);
        assert_completed_gpu_output(backend, handle, &expected).await;
        let result = backend.wait_for_completion(handle).await;
        assert_eq!(result.path, VulkanExecutionPath::Vulkan);
        assert_eq!(backend.metrics().current_gpu_allocation_bytes, 0);
        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
        if wipe {
            let inner = backend.inner.lock();
            let pair = inner.idle_buffers.back().expect("completed scrubbed pair");
            let device = inner.device.as_ref().unwrap();
            let mapped = unsafe {
                device.map_memory(pair.memory, 0, pair.allocation_size, vk::MemoryMapFlags::empty())
            }.unwrap();
            let clean = unsafe {
                std::slice::from_raw_parts(mapped.cast::<u8>(), pair.allocation_size as usize)
                    .iter().all(|byte| *byte == 0)
            };
            unsafe { device.unmap_memory(pair.memory) };
            assert!(clean, "idle allocation must be entirely wiped");
        }
    }

    #[tokio::test]
    #[ignore = "requires explicitly selected physical Vulkan device"]
    async fn buffer_reuse_physical_smoke() {
        let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan: true,
            ..test_config()
        }, 1);
        assert!(backend.initialize().compute_available);
        for i in 0..8 {
            assert_buffer_reuse_dispatch(&backend, 65, u32::MAX.wrapping_sub(i), true).await;
        }
        let counters = backend.buffer_reuse_metrics();
        assert_eq!(counters.allocated_pairs, 1);
        assert_eq!(counters.reused_pairs, 7);
        assert_eq!(counters.cached_pairs, 8);
        assert_eq!(counters.evicted_pairs, 0);
        assert!(counters.idle_bytes >= 260);
        assert_eq!(counters.total_owned_bytes, counters.idle_bytes);

        // Different length evicts rather than exposing a larger buffer.
        assert_buffer_reuse_dispatch(&backend, 67, 42, true).await;
        // Existing non-zeroize path must not cache any unsanitized memory.
        assert_buffer_reuse_dispatch(&backend, 67, 123, false).await;
        let counters = backend.buffer_reuse_metrics();
        assert_eq!(counters.allocated_pairs, 3);
        assert_eq!(counters.reused_pairs, 7);
        assert_eq!(counters.cached_pairs, 9);
        assert_eq!(counters.evicted_pairs, 2);
        assert_eq!(counters.idle_bytes, 0);
        assert_eq!(counters.total_owned_bytes, 0);
        assert_eq!(backend.metrics().completed_vulkan_submissions, 10);
    }

    async fn assert_completed_gpu_output(
        backend: &VulkanBackend, handle: VulkanBatchHandle, expected: &[u32],
    ) {
        let n = expected.len();
        assert_eq!(handle.path, VulkanExecutionPath::Vulkan);
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            match backend.poll_completion(handle) {
                VulkanPollStatus::Completed => break,
                VulkanPollStatus::Pending if Instant::now() < until => {
                    sleep(Duration::from_millis(1)).await;
                }
                status => panic!("GPU completion failed: {:?}", status),
            }
        }
        let actual = {
            let inner = backend.inner.lock();
            let device = inner.device.as_ref().unwrap();
            let stored = inner.submissions.get(&handle_key(handle)).unwrap();
            let mapped = unsafe {
                device.map_memory(stored.memory, 0, stored.payload_size, vk::MemoryMapFlags::empty())
            }.unwrap();
            let mut values = vec![0u32; n];
            unsafe {
                std::ptr::copy_nonoverlapping(mapped.cast::<u8>(), values.as_mut_ptr().cast::<u8>(), n * 4);
                device.unmap_memory(stored.memory);
            }
            values
        };
        assert_eq!(actual.as_slice(), expected);
    }

    #[test]
    fn descriptor_cache_starts_empty() {
        let backend = VulkanBackend::new(test_config());
        assert_eq!(backend.descriptor_reuse_metrics(), VulkanDescriptorReuseMetrics::default());
    }

    #[tokio::test]
    #[ignore = "requires explicitly selected physical Vulkan device"]
    async fn descriptor_reuse_physical_smoke() {
        let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan: true,
            ..test_config()
        }, 1);
        assert!(backend.initialize().compute_available);
        for i in 0..8 {
            assert_buffer_reuse_dispatch(&backend, 65, u32::MAX.wrapping_sub(i), true).await;
        }
        let counters = backend.descriptor_reuse_metrics();
        assert_eq!(counters.allocated_sets, 1);
        assert_eq!(counters.updated_sets, 1);
        assert_eq!(counters.reused_sets, 7);
        assert_eq!(counters.cached_sets, 8);
        assert!(counters.idle);
        assert_buffer_reuse_dispatch(&backend, 67, 42, true).await;
        assert_buffer_reuse_dispatch(&backend, 67, 123, false).await;
        let counters = backend.descriptor_reuse_metrics();
        assert_eq!(counters.allocated_sets, 3);
        assert_eq!(counters.updated_sets, 3);
        assert_eq!(counters.reused_sets, 7);
        assert_eq!(counters.cached_sets, 9);
        assert!(!counters.idle);
    }

    // Multiple outstanding submissions, including out-of-order retirement.
    // This verifies resource identities and output, not simultaneous GPU execution.
    #[tokio::test]
    #[ignore = "requires explicitly selected physical Vulkan device"]
    async fn descriptor_reuse_multiple_outstanding_physical_smoke() {
        let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan: true,
            ..test_config()
        }, 1);
        assert!(backend.initialize().compute_available);
        let submit = |seed: u32| {
            let input: Vec<u32> = (0..65).map(|i| seed.wrapping_add(i)).collect();
            let mut expected = input.clone();
            cosm_gpgpu_core::increment_u32_scalar(&mut expected);
            let mut request = submission(VulkanWorkloadClass::AuditScan, 260, Some(input));
            request.requires_zeroize = true;
            let handle = backend.submit_batch(request);
            assert_eq!(handle.path, VulkanExecutionPath::Vulkan);
            (handle, expected)
        };
        let (a, expected_a) = submit(u32::MAX);
        let (b, expected_b) = submit(123);
        let (set_a, set_b, buffer_b, command_a, command_b) = {
            let inner = backend.inner.lock();
            let ra = inner.submissions.get(&handle_key(a)).unwrap();
            let rb = inner.submissions.get(&handle_key(b)).unwrap();
            assert_ne!(ra.descriptor_pool, rb.descriptor_pool);
            assert_ne!(ra.descriptor_set, rb.descriptor_set);
            assert_ne!(ra.buffer, rb.buffer);
            assert_ne!(ra.memory, rb.memory);
            assert_ne!(ra.fence, rb.fence);
            assert!(inner.idle_buffers.is_empty());
            assert_ne!(ra.command_buffer, rb.command_buffer);
            (ra.descriptor_set, rb.descriptor_set, rb.buffer, ra.command_buffer, rb.command_buffer)
        };
        assert_completed_gpu_output(&backend, b, &expected_b).await;
        assert_eq!(backend.wait_for_completion(b).await.path, VulkanExecutionPath::Vulkan);
        // A still owns its resources, even if the GPU already finished it.
        let (c, expected_c) = submit(999);
        {
            let inner = backend.inner.lock();
            let ra = inner.submissions.get(&handle_key(a)).unwrap();
            let rc = inner.submissions.get(&handle_key(c)).unwrap();
            assert_eq!(ra.descriptor_set, set_a);
            assert_eq!(rc.descriptor_set, set_b);
            assert_eq!(rc.buffer, buffer_b);
            assert_eq!(ra.command_buffer, command_a);
            assert_eq!(rc.command_buffer, command_b);
            assert_ne!(ra.command_buffer, rc.command_buffer);
            assert_ne!(ra.memory, rc.memory);
            assert_ne!(ra.fence, rc.fence);
        }
        assert_completed_gpu_output(&backend, a, &expected_a).await;
        assert_eq!(backend.wait_for_completion(a).await.path, VulkanExecutionPath::Vulkan);
        assert_completed_gpu_output(&backend, c, &expected_c).await;
        assert_eq!(backend.wait_for_completion(c).await.path, VulkanExecutionPath::Vulkan);
        let counters = backend.descriptor_reuse_metrics();
        assert_eq!(counters.allocated_sets, 2);
        assert_eq!(counters.updated_sets, 2);
        assert_eq!(counters.reused_sets, 1);
        assert_eq!(counters.cached_sets, 2);
        assert!(counters.idle);
        assert_eq!(backend.metrics().current_gpu_allocation_bytes, 0);
        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
        assert_eq!(backend.metrics().completed_vulkan_submissions, 3);
        let commands = backend.command_reuse_metrics();
        assert_eq!(commands.allocated_commands, 2);
        assert_eq!(commands.recorded_commands, 2);
        assert_eq!(commands.reused_commands, 1);
        assert_eq!(commands.cached_commands, 2);
        assert!(commands.idle);
        assert!(backend.buffer_reuse_metrics().total_owned_bytes <= MAX_TOTAL_GPU_ALLOCATION_BYTES);
    }

    #[test]
    fn command_cache_starts_empty() {
        let backend = VulkanBackend::new(test_config());
        assert_eq!(backend.command_reuse_metrics(), VulkanCommandReuseMetrics::default());
    }

    #[tokio::test]
    #[ignore = "requires explicitly selected physical Vulkan device"]
    async fn command_reuse_physical_smoke() {
        let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan: true,
            ..test_config()
        }, 1);
        assert!(backend.initialize().compute_available);
        for i in 0..8 {
            assert_buffer_reuse_dispatch(&backend, 65, u32::MAX.wrapping_sub(i), true).await;
        }
        let commands = backend.command_reuse_metrics();
        assert_eq!(commands.allocated_commands, 1);
        assert_eq!(commands.recorded_commands, 1);
        assert_eq!(commands.reused_commands, 7);
        assert_eq!(commands.cached_commands, 8);
        assert!(commands.idle);
        // Crossing a workgroup boundary proves that stale recorded geometry
        // is not used after a payload-size mismatch.
        assert_buffer_reuse_dispatch(&backend, 129, 42, true).await;
        assert_buffer_reuse_dispatch(&backend, 129, 123, false).await;
        let commands = backend.command_reuse_metrics();
        assert_eq!(commands.allocated_commands, 3);
        assert_eq!(commands.recorded_commands, 3);
        assert_eq!(commands.reused_commands, 7);
        assert_eq!(commands.cached_commands, 9);
        assert!(!commands.idle);
        assert_eq!(backend.metrics().completed_vulkan_submissions, 10);
        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
        assert_eq!(backend.buffer_reuse_metrics().total_owned_bytes, 0);
    }

    #[test]
    fn multipool_budget_checked_arithmetic() {
        assert!(pool_bytes_fit(MAX_TOTAL_GPU_ALLOCATION_BYTES - 8, 4, 4));
        assert!(!pool_bytes_fit(MAX_TOTAL_GPU_ALLOCATION_BYTES - 8, 4, 5));
        assert!(!pool_bytes_fit(u64::MAX, 1, 0));
        assert!(!pool_bytes_fit(1, u64::MAX, 1));
        assert_eq!(VulkanBackend::with_idle_pool_capacity(test_config(), usize::MAX)
            .idle_pool_metrics().capacity, MAX_PENDING_GPU_SUBMISSIONS);
        assert_eq!(VulkanBackend::new(test_config()).idle_pool_metrics().capacity,
            DEFAULT_IDLE_POOL_CAPACITY);
    }

    #[tokio::test]
    #[ignore = "requires explicitly selected physical Vulkan device"]
    async fn multipool_mixed_size_physical_smoke() {
        let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan: true, ..test_config()
        }, 4);
        assert!(backend.initialize().compute_available);
        for i in 0..8u32 {
            let n = if i % 2 == 0 { 65 } else { 129 };
            assert_buffer_reuse_dispatch(&backend, n, u32::MAX.wrapping_sub(i), true).await;
        }
        let m = backend.buffer_reuse_metrics();
        assert_eq!((m.allocated_pairs, m.reused_pairs, m.cached_pairs, m.evicted_pairs), (2, 6, 8, 0));
        let c = backend.command_reuse_metrics();
        assert_eq!((c.allocated_commands, c.recorded_commands, c.reused_commands), (2, 2, 6));
        let d = backend.descriptor_reuse_metrics();
        assert_eq!((d.allocated_sets, d.updated_sets, d.reused_sets), (2, 2, 6));
        assert_eq!(backend.idle_pool_metrics().idle_sets, 2);
        // Non-scrubbed work cannot consume or populate the clean pool.
        assert_buffer_reuse_dispatch(&backend, 65, 42, false).await;
        assert_eq!(backend.idle_pool_metrics().idle_sets, 2);
        assert_eq!(backend.buffer_reuse_metrics().allocated_pairs, 3);
        assert_eq!(backend.buffer_reuse_metrics().reused_pairs, 6);
        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
    }

    #[tokio::test]
    #[ignore = "requires explicitly selected physical Vulkan device"]
    async fn multipool_outstanding_waves_physical_smoke() {
        let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan: true, ..test_config()
        }, 4);
        assert!(backend.initialize().compute_available);
        for wave in 0..3u32 {
            let mut requests = Vec::new();
            for i in 0..4u32 {
                let n = if i % 2 == 0 { 65 } else { 129 };
                let input: Vec<u32> = (0..n).map(|j| wave.wrapping_mul(1000)
                    .wrapping_add(i * 100).wrapping_add(j as u32)).collect();
                let mut expected = input.clone();
                cosm_gpgpu_core::increment_u32_scalar(&mut expected);
                let mut request = submission(VulkanWorkloadClass::AuditScan, n * 4, Some(input));
                request.requires_zeroize = true;
                let handle = backend.submit_batch(request);
                assert_eq!(handle.path, VulkanExecutionPath::Vulkan);
                requests.push((handle, expected));
            }
            {
                let inner = backend.inner.lock();
                let stored: Vec<_> = requests.iter()
                    .map(|(h, _)| inner.submissions.get(&handle_key(*h)).unwrap()).collect();
                for i in 0..stored.len() {
                    for j in i+1..stored.len() {
                        assert_ne!(stored[i].buffer, stored[j].buffer);
                        assert_ne!(stored[i].memory, stored[j].memory);
                        assert_ne!(stored[i].descriptor_set, stored[j].descriptor_set);
                        assert_ne!(stored[i].command_buffer, stored[j].command_buffer);
                        assert_ne!(stored[i].fence, stored[j].fence);
                    }
                }
                assert!(inner.idle_buffers.is_empty());
            }
            for (handle, expected) in requests.into_iter().rev() {
                assert_completed_gpu_output(&backend, handle, &expected).await;
                assert_eq!(backend.wait_for_completion(handle).await.path, VulkanExecutionPath::Vulkan);
            }
            let p = backend.idle_pool_metrics();
            assert_eq!(p.idle_sets, 4);
            assert_eq!(p.idle_fences, 4);
            assert_eq!(p.active_or_quarantined, 0);
            assert_eq!(p.total_owned_bytes, p.idle_bytes);
            assert!(p.total_owned_bytes <= MAX_TOTAL_GPU_ALLOCATION_BYTES);
        }
        let m = backend.buffer_reuse_metrics();
        assert_eq!((m.allocated_pairs, m.reused_pairs, m.cached_pairs, m.evicted_pairs), (4, 8, 12, 0));
        let c = backend.command_reuse_metrics();
        assert_eq!((c.allocated_commands, c.recorded_commands, c.reused_commands), (4, 4, 8));
        let f = backend.fence_reuse_metrics();
        assert_eq!((f.created, f.reset_for_reuse, f.reset_failed), (4, 8, 0));
        assert_eq!(backend.metrics().completed_vulkan_submissions, 12);
        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
    }

    // The same optimized test binary compares all capacities. Only public,
    // synthetic integer metadata is used; no keys, private source or payloads
    // appear in the CSV. Host clock timings are not GPU timestamp queries.
    //
    // Run explicitly with --release --ignored --nocapture --test-threads=1.
    // Capture stdout; the FT02_STAGE_CSV prefix identifies machine-readable rows.
    #[tokio::test]
    #[ignore = "requires physical Vulkan device; emits raw timing samples"]
    async fn multipool_stage_timing_physical_sweep() {
        const CAPACITIES: [usize; 8] = [0, 1, 2, 4, 8, 16, 32, 64];
        const WARMUP: usize = 16;
        const SAMPLES: usize = 128;
        const REPEATS: usize = 3;
        let csv = |x: Option<u128>| x.map(|n| n.to_string()).unwrap_or_default();
        println!("FT02_STAGE_CSV,repeat,capacity,pattern,iteration,phase,bytes,submit_api_ns,fence_wait_ns,submit_return_to_fence_observed_ns,readback_oracle_ns,completion_api_ns,pool_lookup_ns,buffer_allocate_ns,input_map_copy_ns,descriptor_allocate_ns,descriptor_update_ns,command_allocate_ns,command_record_ns,fence_prepare_ns,queue_submit_ns,zeroize_ns,cleanup_after_zeroize_ns");
        for repeat in 0..REPEATS {
            // Rotate capacity order to reduce systematic thermal/time drift.
            for offset in 0..CAPACITIES.len() {
                let capacity = CAPACITIES[(offset + repeat) % CAPACITIES.len()];
                for pattern in ["same1280", "mixed1280_4096"] {
                    let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
                        enable_vulkan: true, ..test_config()
                    }, capacity);
                    let init = Instant::now();
                    let caps = backend.initialize();
                    let init_ns = init.elapsed().as_nanos();
                    assert!(caps.compute_available);
                    println!("FT02_INIT,{}, {}, {}, {}, {:?}", repeat, capacity, pattern, init_ns, caps.device_name);
                    backend.inner.lock().collect_physical_stages = true;
                    for iteration in 0..(1 + WARMUP + SAMPLES) {
                        let n = if pattern == "same1280" || iteration % 2 == 0 {320} else {1024};
                        let input: Vec<u32> = (0..n).map(|j|
                            (iteration as u32).wrapping_mul(0x9e3779b9).wrapping_add(j as u32)
                        ).collect();
                        let mut expected = input.clone();
                        cosm_gpgpu_core::increment_u32_scalar(&mut expected);
                        let mut request = submission(VulkanWorkloadClass::AuditScan, n * 4, Some(input));
                        request.requires_zeroize = true;
                        let submit_started = Instant::now();
                        let handle = backend.submit_batch(request);
                        let submit_ns = submit_started.elapsed().as_nanos();
                        let submit_returned = Instant::now();
                        assert_eq!(handle.path, VulkanExecutionPath::Vulkan);
                        // Test-only direct host fence wait, bounded by existing
                        // submission deadline. No 1ms polling sleep.
                        let wait_started = Instant::now();
                        {
                            let inner = backend.inner.lock();
                            let stored = inner.submissions.get(&handle_key(handle)).unwrap();
                            let remaining = stored.deadline.saturating_duration_since(Instant::now());
                            let timeout_ns = remaining.as_nanos().min(u64::MAX as u128) as u64;
                            let device = inner.device.as_ref().unwrap();
                            unsafe { device.wait_for_fences(&[stored.fence], true, timeout_ns) }.unwrap();
                        }
                        let wait_ns = wait_started.elapsed().as_nanos();
                        let observed_ns = submit_returned.elapsed().as_nanos();
                        assert_eq!(backend.poll_completion(handle), VulkanPollStatus::Completed);
                        let readback_started = Instant::now();
                        assert_completed_gpu_output(&backend, handle, &expected).await;
                        let readback_ns = readback_started.elapsed().as_nanos();
                        let completion_started = Instant::now();
                        assert_eq!(backend.wait_for_completion(handle).await.path, VulkanExecutionPath::Vulkan);
                        let completion_ns = completion_started.elapsed().as_nanos();
                        let sample = {
                            let mut inner = backend.inner.lock();
                            assert_eq!(inner.physical_stage_samples.len(), 1);
                            inner.physical_stage_samples.pop_front().unwrap()
                        };
                        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
                        assert_eq!(backend.metrics().current_gpu_allocation_bytes, 0);
                        let phase = if iteration == 0 {"cold"} else if iteration <= WARMUP {"warmup"} else {"warm"};
                        let values = [
                            repeat.to_string(), capacity.to_string(), pattern.to_string(),
                            iteration.to_string(), phase.to_string(), (n*4).to_string(),
                            submit_ns.to_string(), wait_ns.to_string(), observed_ns.to_string(),
                            readback_ns.to_string(), completion_ns.to_string(),
                            csv(sample.pool_lookup_ns), csv(sample.buffer_allocate_ns),
                            csv(sample.input_map_copy_ns), csv(sample.descriptor_allocate_ns),
                            csv(sample.descriptor_update_ns), csv(sample.command_allocate_ns),
                            csv(sample.command_record_ns), csv(sample.fence_prepare_ns),
                            csv(sample.queue_submit_ns), csv(sample.zeroize_ns),
                            csv(sample.cleanup_after_zeroize_ns),
                        ];
                        println!("FT02_STAGE_CSV,{}", values.join(","));
                    }
                    let m = backend.buffer_reuse_metrics();
                    let c = backend.command_reuse_metrics();
                    let d = backend.descriptor_reuse_metrics();
                    let f = backend.fence_reuse_metrics();
                    let p = backend.idle_pool_metrics();
                    assert!(p.total_owned_bytes <= MAX_TOTAL_GPU_ALLOCATION_BYTES);
                    assert_eq!(p.active_or_quarantined, 0);
                    assert_eq!(backend.metrics().completed_vulkan_submissions, (1+WARMUP+SAMPLES) as u64);
                    if capacity == 0 {
                        assert_eq!(m.reused_pairs, 0);
                        assert_eq!(p.idle_sets, 0);
                    } else if capacity >= 2 || pattern == "same1280" {
                        assert_eq!(m.allocated_pairs, if pattern == "same1280" {1} else {2});
                    }
                    println!("FT02_COUNTERS,{repeat},{capacity},{pattern},{m:?},{c:?},{d:?},{f:?},{p:?}");
                }
            }
        }
    }

    // Compare capacities beyond two useful sequential slots using multiple
    // outstanding requests. Fence wait-all is a host-observed wave boundary,
    // not a GPU timestamp. No production polling or synchronization change.
    #[tokio::test]
    #[ignore = "requires physical Vulkan device; emits outstanding-wave raw samples"]
    async fn multipool_outstanding_timing_physical_sweep() {
        const CAPACITIES: [usize; 8] = [0, 1, 2, 4, 8, 16, 32, 64];
        const WIDTHS: [usize; 3] = [4, 16, 64];
        const WAVES: usize = 11; // first cold, two warmup, eight measured
        println!("FT02_WAVE_CSV,repeat,capacity,width,wave,phase,submit_wave_ns,wait_all_ns,first_submit_to_all_observed_ns,readback_oracle_ns,cleanup_wave_ns,alloc_delta,reuse_delta,record_delta,fence_create_delta,idle_sets,idle_fences,total_owned_bytes");
        for repeat in 0..2 {
            for offset in 0..CAPACITIES.len() {
                let capacity = CAPACITIES[(offset + repeat) % CAPACITIES.len()];
                for width in WIDTHS {
                    let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
                        enable_vulkan: true,
                        submit_timeout: Duration::from_millis(MAX_TIMEOUT_MS),
                        ..test_config()
                    }, capacity);
                    assert!(backend.initialize().compute_available);
                    // Do not include per-stage instrumentation overhead in
                    // this independent host-observed throughput experiment.
                    for wave in 0..WAVES {
                        let before = backend.buffer_reuse_metrics();
                        let before_cmd = backend.command_reuse_metrics();
                        let before_fence = backend.fence_reuse_metrics();
                        let prepared: Vec<_> = (0..width).map(|i| {
                            let n = if i % 2 == 0 {320} else {1024};
                            let input: Vec<u32> = (0..n).map(|j|
                                (wave as u32).wrapping_mul(0x9e3779b9)
                                    .wrapping_add((i as u32).wrapping_mul(4096))
                                    .wrapping_add(j as u32)
                            ).collect();
                            let mut expected = input.clone();
                            cosm_gpgpu_core::increment_u32_scalar(&mut expected);
                            let mut request = submission(VulkanWorkloadClass::AuditScan, n * 4, Some(input));
                            request.requires_zeroize = true;
                            request.timeout = Duration::from_millis(MAX_TIMEOUT_MS);
                            (request, expected)
                        }).collect();
                        let mut outstanding = Vec::with_capacity(width);
                        let started = Instant::now();
                        for (request, expected) in prepared {
                            let handle = backend.submit_batch(request);
                            assert_eq!(handle.path, VulkanExecutionPath::Vulkan);
                            outstanding.push((handle, expected));
                        }
                        let submit_ns = started.elapsed().as_nanos();
                        let wait_started = Instant::now();
                        {
                            let inner = backend.inner.lock();
                            let mut fences = Vec::with_capacity(width);
                            let mut deadline = Instant::now() + Duration::from_millis(MAX_TIMEOUT_MS);
                            for (handle, _) in &outstanding {
                                let stored = inner.submissions.get(&handle_key(*handle)).unwrap();
                                assert!(!fences.contains(&stored.fence));
                                fences.push(stored.fence);
                                deadline = deadline.min(stored.deadline);
                            }
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            let timeout_ns = remaining.as_nanos().min(u64::MAX as u128) as u64;
                            let device = inner.device.as_ref().unwrap();
                            unsafe { device.wait_for_fences(&fences, true, timeout_ns) }.unwrap();
                        }
                        let wait_ns = wait_started.elapsed().as_nanos();
                        let observed_ns = started.elapsed().as_nanos();
                        let readback_started = Instant::now();
                        for (handle, expected) in &outstanding {
                            assert_eq!(backend.poll_completion(*handle), VulkanPollStatus::Completed);
                            assert_completed_gpu_output(&backend, *handle, expected).await;
                        }
                        let readback_ns = readback_started.elapsed().as_nanos();
                        let cleanup_started = Instant::now();
                        for (handle, _) in outstanding.into_iter().rev() {
                            assert_eq!(backend.wait_for_completion(handle).await.path, VulkanExecutionPath::Vulkan);
                        }
                        let cleanup_ns = cleanup_started.elapsed().as_nanos();
                        let after = backend.buffer_reuse_metrics();
                        let after_cmd = backend.command_reuse_metrics();
                        let after_fence = backend.fence_reuse_metrics();
                        let p = backend.idle_pool_metrics();
                        assert_eq!(p.active_or_quarantined, 0);
                        assert_eq!(backend.metrics().current_gpu_allocation_bytes, 0);
                        assert!(p.total_owned_bytes <= MAX_TOTAL_GPU_ALLOCATION_BYTES);
                        assert!(p.idle_sets <= capacity && p.idle_fences <= capacity);
                        let phase = if wave == 0 {"cold"} else if wave <= 2 {"warmup"} else {"warm"};
                        println!("FT02_WAVE_CSV,{repeat},{capacity},{width},{wave},{phase},{submit_ns},{wait_ns},{observed_ns},{readback_ns},{cleanup_ns},{},{},{},{},{},{},{}",
                            after.allocated_pairs - before.allocated_pairs,
                            after.reused_pairs - before.reused_pairs,
                            after_cmd.recorded_commands - before_cmd.recorded_commands,
                            after_fence.created - before_fence.created,
                            p.idle_sets, p.idle_fences, p.total_owned_bytes);
                    }
                    assert_eq!(backend.metrics().completed_vulkan_submissions, (width * WAVES) as u64);
                    assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
                    if capacity >= width {
                        assert_eq!(backend.buffer_reuse_metrics().allocated_pairs, width as u64);
                        assert_eq!(backend.command_reuse_metrics().recorded_commands, width as u64);
                    }
                    if capacity == 0 {
                        assert_eq!(backend.buffer_reuse_metrics().reused_pairs, 0);
                    }
                }
            }
        }
    }

    // Synthetic public metadata only. One packed dispatch exposes many
    // workgroups without changing the production shader or CSE semantics.
    // This is a transport/dispatch scaling probe, NOT a CSE benchmark.
    #[tokio::test]
    #[ignore = "requires physical Vulkan GPU; packed-unit scaling probe"]
    async fn manycore_packed_dispatch_physical_sweep() {
        const UNIT_BYTES: [usize; 2] = [1280, 4096];
        const UNIT_COUNTS: [usize; 7] = [1, 4, 16, 64, 256, 512, 1024];
        const REPEATS: usize = 3;
        const WARMUP: usize = 4;
        const SAMPLES: usize = 16;
        println!("FT04_PACKED_CSV,repeat,unit_bytes,units,words,groups,iteration,phase,submit_ns,wait_ns,host_observed_ns,readback_oracle_ns,cleanup_ns,allocated_pairs_delta,reused_pairs_delta,idle_bytes");
        for repeat in 0..REPEATS {
            for unit_bytes in UNIT_BYTES {
                for offset in 0..UNIT_COUNTS.len() {
                    let units = UNIT_COUNTS[(offset + repeat) % UNIT_COUNTS.len()];
                    let bytes = unit_bytes.checked_mul(units).unwrap();
                    assert!(bytes <= MAX_GPU_PAYLOAD_BYTES);
                    let words = bytes / 4;
                    assert!(words <= MAX_SURFACE_WORDS);
                    let groups = words.div_ceil(64);
                    let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
                        enable_vulkan: true,
                        submit_timeout: Duration::from_millis(MAX_TIMEOUT_MS),
                        ..test_config()
                    }, 4);
                    assert!(backend.initialize().compute_available);
                    for iteration in 0..(1 + WARMUP + SAMPLES) {
                        // Distinct unit signatures, tails and wraparound.
                        let input: Vec<u32> = (0..words).map(|i| {
                            let unit = i / (unit_bytes / 4);
                            let within = i % (unit_bytes / 4);
                            if within == 0 { u32::MAX } else {
                                (unit as u32).wrapping_mul(0x9e3779b9)
                                    .wrapping_add(within as u32)
                                    .wrapping_add(iteration as u32)
                            }
                        }).collect();
                        let mut expected = input.clone();
                        cosm_gpgpu_core::increment_u32_scalar(&mut expected);
                        let mut request = submission(VulkanWorkloadClass::AuditScan, bytes, Some(input));
                        request.requires_zeroize = true;
                        request.timeout = Duration::from_millis(MAX_TIMEOUT_MS);
                        let before = backend.buffer_reuse_metrics();
                        let started = Instant::now();
                        let handle = backend.submit_batch(request);
                        let submit_ns = started.elapsed().as_nanos();
                        assert_eq!(handle.path, VulkanExecutionPath::Vulkan);
                        let wait_started = Instant::now();
                        {
                            let inner = backend.inner.lock();
                            let stored = inner.submissions.get(&handle_key(handle)).unwrap();
                            let remaining = stored.deadline.saturating_duration_since(Instant::now());
                            let timeout_ns = remaining.as_nanos().min(u64::MAX as u128) as u64;
                            let device = inner.device.as_ref().unwrap();
                            unsafe { device.wait_for_fences(&[stored.fence], true, timeout_ns) }.unwrap();
                        }
                        let wait_ns = wait_started.elapsed().as_nanos();
                        let observed_ns = started.elapsed().as_nanos();
                        assert_eq!(backend.poll_completion(handle), VulkanPollStatus::Completed);
                        let readback_started = Instant::now();
                        assert_completed_gpu_output(&backend, handle, &expected).await;
                        let readback_ns = readback_started.elapsed().as_nanos();
                        let cleanup_started = Instant::now();
                        assert_eq!(backend.wait_for_completion(handle).await.path, VulkanExecutionPath::Vulkan);
                        let cleanup_ns = cleanup_started.elapsed().as_nanos();
                        let after = backend.buffer_reuse_metrics();
                        assert_eq!(backend.metrics().quarantined_gpu_submissions, 0);
                        assert_eq!(backend.metrics().current_gpu_allocation_bytes, 0);
                        assert!(after.total_owned_bytes <= MAX_TOTAL_GPU_ALLOCATION_BYTES);
                        let phase = if iteration == 0 {"cold"} else if iteration <= WARMUP {"warmup"} else {"warm"};
                        println!("FT04_PACKED_CSV,{repeat},{unit_bytes},{units},{words},{groups},{iteration},{phase},{submit_ns},{wait_ns},{observed_ns},{readback_ns},{cleanup_ns},{},{},{}",
                            after.allocated_pairs - before.allocated_pairs,
                            after.reused_pairs - before.reused_pairs, after.idle_bytes);
                    }
                    assert_eq!(backend.metrics().completed_vulkan_submissions, (1+WARMUP+SAMPLES) as u64);
                    assert_eq!(backend.buffer_reuse_metrics().allocated_pairs, 1);
                    assert_eq!(backend.command_reuse_metrics().recorded_commands, 1);
                }
            }
        }
    }

    // Public SHAKE vectors only. Test-only alternate pipeline, installed on
    // a fresh backend before any resources or recorded commands exist.
    #[tokio::test]
    #[ignore = "requires physical Vulkan device and explicit SHAKE fixture/SPIR-V paths"]
    async fn cooperative_shake_physical_smoke() {
        fn decode(s: &str) -> Vec<u8> {
            if s == "-" { return Vec::new(); }
            assert!(s.len() % 2 == 0 && s.is_ascii());
            (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i+2],16).unwrap()).collect()
        }
        fn append_words(dst: &mut Vec<u32>, bytes: &[u8]) {
            for chunk in bytes.chunks(4) {
                let mut word = [0u8;4];
                word[..chunk.len()].copy_from_slice(chunk);
                dst.push(u32::from_le_bytes(word));
            }
        }
        let shader = std::fs::read(std::env::var("COSM_SHAKE_SPV").unwrap()).unwrap();
        let fixtures = std::fs::read_to_string(std::env::var("COSM_SHAKE_FIXTURES").unwrap()).unwrap();
        let code = ash::util::read_spv(&mut Cursor::new(shader)).unwrap();
        let mut lines = fixtures.lines();
        while let Some(header) = lines.next() {
            let h: Vec<usize> = header.split_whitespace().map(|v| v.parse().unwrap()).collect();
            assert_eq!(h.len(),4);
            let (rate, in_len, out_len, count) = (h[0],h[1],h[2],h[3]);
            // Public HKDF experiment reuses the exact-buffer fixture harness.
            // The fourth header word denotes IKM length instead of SHAKE rate.
            let hkdf_wg = std::env::var("COSM_HKDF_WG_SIZE").ok()
                .map(|v| v.parse::<usize>().expect("HKDF workgroup size"));
            let dispatch_groups = if let Some(wg) = hkdf_wg {
                assert!(matches!(wg,32|64|128|256));
                assert!(matches!(rate,32|64) && in_len >= rate && in_len-rate <= 64);
                assert_ne!(std::env::var("COSM_SHAKE_SUBGROUP").as_deref(),Ok("1"));
                count.div_ceil(wg)
            } else {
                assert!(rate == 136 || rate == 168);
                count
            };
            assert!(in_len <= 4096 && out_len > 0 && out_len <= 4096 && count > 0);
            let stride = in_len.div_ceil(4) + out_len.div_ceil(4);
            let words = count.checked_mul(stride).unwrap().checked_add(4).unwrap();
            assert!(words <= MAX_SURFACE_WORDS);
            let mut input = vec![count as u32,in_len as u32,out_len as u32,rate as u32];
            let mut expected = input.clone();
            for _ in 0..count {
                let row: Vec<_> = lines.next().unwrap().split_whitespace().collect();
                assert_eq!(row.len(),2);
                let msg = decode(row[0]); let out = decode(row[1]);
                assert_eq!(msg.len(),in_len); assert_eq!(out.len(),out_len);
                append_words(&mut input,&msg); append_words(&mut expected,&msg);
                input.resize(input.len()+out_len.div_ceil(4),0xdeadbeef);
                append_words(&mut expected,&out);
            }
            assert_eq!(input.len(),words);
            let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
                enable_vulkan:true, submit_timeout:Duration::from_millis(MAX_TIMEOUT_MS), ..test_config()
            },4);
            backend.inner.lock().experimental_subgroup_probe =
                std::env::var("COSM_SHAKE_SUBGROUP").as_deref() == Ok("1");
            assert!(backend.initialize().compute_available);
            let compile_ns = {
                let mut inner = backend.inner.lock();
                assert!(inner.submissions.is_empty() && inner.quarantined.is_empty()
                    && inner.idle_buffers.is_empty());
                let device = inner.device.as_ref().unwrap().clone();
                let instance = inner.instance.as_ref().unwrap();
                let limits = unsafe { instance.get_physical_device_properties(inner.physical_device) }.limits;
                assert!(dispatch_groups <= limits.max_compute_work_group_count[0] as usize);
                if let Some(wg) = hkdf_wg {
                    assert!(wg <= limits.max_compute_work_group_invocations as usize
                        && wg <= limits.max_compute_work_group_size[0] as usize);
                }
                let module = unsafe { device.create_shader_module(
                    &vk::ShaderModuleCreateInfo::builder().code(&code),None
                ) }.unwrap();
                let name = CString::new("main").unwrap();
                let stage = vk::PipelineShaderStageCreateInfo::builder()
                    .stage(vk::ShaderStageFlags::COMPUTE).module(module).name(&name);
                let info = vk::ComputePipelineCreateInfo::builder()
                    .stage(stage.build()).layout(inner.pipeline_layout);
                let started = Instant::now();
                let result = unsafe { device.create_compute_pipelines(vk::PipelineCache::null(), &[info.build()],None) };
                let ns = started.elapsed().as_nanos();
                unsafe { device.destroy_shader_module(module,None) };
                let pipelines = result.map_err(|(p,e)| {
                    for pipeline in p { unsafe { device.destroy_pipeline(pipeline,None) }; }
                    e
                }).unwrap();
                assert_eq!(pipelines.len(),1);
                unsafe { device.destroy_pipeline(inner.compute_pipeline,None) };
                inner.compute_pipeline = pipelines[0];
                inner.experimental_dispatch_groups = Some(dispatch_groups as u32);
                ns
            };
            for iteration in 0..9 {
                let mut request = submission(VulkanWorkloadClass::AuditScan, words*4, Some(input.clone()));
                request.requires_zeroize = true;
                request.timeout = Duration::from_millis(MAX_TIMEOUT_MS);
                let started = Instant::now();
                let handle = backend.submit_batch(request);
                let submit_ns = started.elapsed().as_nanos();
                assert_eq!(handle.path,VulkanExecutionPath::Vulkan);
                let wait_started = Instant::now();
                {
                    let inner = backend.inner.lock();
                    let stored = inner.submissions.get(&handle_key(handle)).unwrap();
                    let timeout = stored.deadline.saturating_duration_since(Instant::now()).as_nanos().min(u64::MAX as u128) as u64;
                    unsafe { inner.device.as_ref().unwrap().wait_for_fences(&[stored.fence],true,timeout) }.unwrap();
                }
                let wait_ns = wait_started.elapsed().as_nanos();
                let observed_ns = started.elapsed().as_nanos();
                assert_eq!(backend.poll_completion(handle),VulkanPollStatus::Completed);
                assert_completed_gpu_output(&backend,handle,&expected).await;
                let cleanup = Instant::now();
                assert_eq!(backend.wait_for_completion(handle).await.path,VulkanExecutionPath::Vulkan);
                let cleanup_ns = cleanup.elapsed().as_nanos();
                assert_eq!(backend.metrics().quarantined_gpu_submissions,0);
                assert_eq!(backend.metrics().current_gpu_allocation_bytes,0);
                let tag = if hkdf_wg.is_some() {"HKDF_PHYSICAL"} else {"SHAKE_PHYSICAL"};
                println!("{tag},{rate},{in_len},{out_len},{count},{iteration},{compile_ns},{submit_ns},{wait_ns},{observed_ns},{cleanup_ns}");
            }
            assert_eq!(backend.buffer_reuse_metrics().allocated_pairs,1);
            assert_eq!(backend.command_reuse_metrics().recorded_commands,1);
        }
    }

    #[tokio::test]
    #[ignore = "physical synthetic full allocation scrub A/B; isolated process per mode"]
    async fn full_allocation_scrub_physical_sweep() {
        let cached = std::env::var("COSM_SCRUB_CACHED").as_deref()==Ok("1");
        let fill = std::env::var("COSM_SCRUB_GPU_FILL").as_deref()==Ok("1");
        println!("FT04_SCRUB_CSV,cached,fill,payload,allocation,iteration,submit_ns,wait_ns,verify_ns,cleanup_ns,fill_used,full_zero_check_ns");
        for bytes in [260usize,1280,4096,81920,262144,1048576,3686400,4194304] {
            let backend = VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
                enable_vulkan:true, submit_timeout:Duration::from_millis(MAX_TIMEOUT_MS), ..test_config()
            },4);
            {
                let mut inner=backend.inner.lock();
                inner.experimental_cached_memory=cached;
                inner.experimental_gpu_scrub=fill;
            }
            assert!(backend.initialize().compute_available);
            for iteration in 0..17 {
                let input=vec![0x9e3779b8u32;bytes/4];
                let expected=vec![0x9e3779b9u32;bytes/4];
                let mut req=submission(VulkanWorkloadClass::AuditScan,bytes,Some(input));
                req.requires_zeroize=true;
                req.timeout=Duration::from_millis(MAX_TIMEOUT_MS);
                let t=Instant::now();
                let handle=backend.submit_batch(req);
                let submit_ns=t.elapsed().as_nanos();
                assert_eq!(handle.path,VulkanExecutionPath::Vulkan,"memory mode unavailable or submission failed");
                let wait=Instant::now();
                let allocation={
                    let inner=backend.inner.lock();
                    let stored=inner.submissions.get(&handle_key(handle)).unwrap();
                    let timeout=stored.deadline.saturating_duration_since(Instant::now()).as_nanos().min(u64::MAX as u128) as u64;
                    unsafe { inner.device.as_ref().unwrap().wait_for_fences(&[stored.fence],true,timeout) }.unwrap();
                    stored.allocation_size
                };
                let wait_ns=wait.elapsed().as_nanos();
                assert_eq!(backend.poll_completion(handle),VulkanPollStatus::Completed);
                let verify=Instant::now();
                assert_completed_gpu_output(&backend,handle,&expected).await;
                let verify_ns=verify.elapsed().as_nanos();
                let before=backend.inner.lock().experimental_fill_count;
                let clean=Instant::now();
                assert_eq!(backend.wait_for_completion(handle).await.path,VulkanExecutionPath::Vulkan);
                let cleanup_ns=clean.elapsed().as_nanos();
                assert_eq!(backend.metrics().quarantined_gpu_submissions,0);
                assert_eq!(backend.metrics().current_gpu_allocation_bytes,0);
                let zero=Instant::now();
                let used={
                    let inner=backend.inner.lock();
                    let device=inner.device.as_ref().unwrap();
                    assert_eq!(inner.idle_buffers.len(),1);
                    let pair=inner.idle_buffers.front().unwrap();
                    assert_eq!(pair.allocation_size,allocation);
                    let ptr=unsafe {device.map_memory(pair.memory,0,allocation,vk::MemoryMapFlags::empty())}.unwrap();
                    let all_zero=unsafe {
                        std::slice::from_raw_parts(ptr.cast::<u8>(),usize::try_from(allocation).unwrap())
                            .iter().all(|&v|v==0)
                    };
                    unsafe {device.unmap_memory(pair.memory)};
                    assert!(all_zero,"entire allocation must be zero before reuse");
                    inner.experimental_fill_count-before
                };
                let zero_ns=zero.elapsed().as_nanos();
                assert_eq!(used,u64::from(fill && allocation==bytes as u64));
                println!("FT04_SCRUB_CSV,{cached},{fill},{bytes},{allocation},{iteration},{submit_ns},{wait_ns},{verify_ns},{cleanup_ns},{used},{zero_ns}");
            }
            assert_eq!(backend.buffer_reuse_metrics().allocated_pairs,1);
            assert_eq!(backend.command_reuse_metrics().recorded_commands,1);
        }
    }

    #[test]
    fn teardown_disposition_distinguishes_idle_lost_and_unverified() {
        assert_eq!(teardown_disposition(Ok(())),TeardownDisposition::Idle);
        assert_eq!(teardown_disposition(Err(vk::Result::ERROR_DEVICE_LOST)),TeardownDisposition::Lost);
        for error in [vk::Result::ERROR_OUT_OF_HOST_MEMORY, vk::Result::ERROR_OUT_OF_DEVICE_MEMORY,
                      vk::Result::ERROR_UNKNOWN, vk::Result::TIMEOUT] {
            assert_eq!(teardown_disposition(Err(error)),TeardownDisposition::Unverified);
        }
    }

    #[tokio::test]
    async fn completion_unconfirmed_release_never_reports_vulkan_success() {
        let backend=VulkanBackend::new(test_config());
        let handle={
            let mut inner=backend.inner.lock();
            let handle=allocate_handle(&mut inner,VulkanWorkloadClass::AuditScan,VulkanExecutionPath::Vulkan,None);
            let mut submission=fake_stored_submission(handle.workload);
            submission.completed_at=Some(Instant::now());
            submission.requires_zeroize=true;
            submission.allocation_size=4096;
            inner.metrics.current_gpu_allocation_bytes=4096;
            inner.submissions.insert(handle_key(handle),submission);
            handle
        };
        let result=backend.wait_for_completion(handle).await;
        assert_eq!(result.path,VulkanExecutionPath::CpuFallback);
        assert_eq!(result.fallback_reason,Some(VulkanFallbackReason::DriverUnavailable));
        let inner=backend.inner.lock();
        assert!(inner.quarantined.contains_key(&handle_key(handle)));
        assert!(inner.idle_buffers.is_empty());
        assert_eq!(inner.metrics.current_gpu_allocation_bytes,4096);
        assert_eq!(inner.metrics.zeroized_device_bytes,0);
        assert_eq!(inner.metrics.completed_vulkan_submissions,0);
        assert_eq!(inner.metrics.cpu_fallback_submissions,1);
        assert_eq!(inner.state,VulkanBackendState::Faulted);
    }

    #[tokio::test]
    #[ignore = "physical GPU, injected required scrub failure with public synthetic data"]
    async fn physical_scrub_failure_quarantine_recovery() {
        let backend=VulkanBackend::with_idle_pool_capacity(VulkanBackendConfig {
            enable_vulkan:true,submit_timeout:Duration::from_millis(MAX_TIMEOUT_MS),..test_config()
        },4);
        assert!(backend.initialize().compute_available);
        let mut req=submission(VulkanWorkloadClass::AuditScan,4096,Some(vec![0x11223344;1024]));
        req.requires_zeroize=true;
        req.timeout=Duration::from_millis(MAX_TIMEOUT_MS);
        let handle=backend.submit_batch(req);
        assert_eq!(handle.path,VulkanExecutionPath::Vulkan);
        assert_completed_gpu_output(&backend,handle,&vec![0x11223345;1024]).await;
        let allocation={
            let mut inner=backend.inner.lock();
            inner.inject_scrub_failure=true;
            inner.submissions.get(&handle_key(handle)).unwrap().allocation_size
        };
        let result=backend.wait_for_completion(handle).await;
        assert_eq!(result.path,VulkanExecutionPath::CpuFallback);
        assert_eq!(result.fallback_reason,Some(VulkanFallbackReason::DriverUnavailable));
        {
            let mut inner=backend.inner.lock();
            assert_eq!(inner.state,VulkanBackendState::Faulted);
            assert_eq!(inner.metrics.completed_vulkan_submissions,0);
            assert_eq!(inner.metrics.zeroized_device_bytes,0);
            assert_eq!(inner.metrics.current_gpu_allocation_bytes,allocation);
            assert!(inner.idle_buffers.is_empty());
            assert!(inner.quarantined.contains_key(&handle_key(handle)));
            reap_quarantined(&mut inner);
            assert!(inner.quarantined.contains_key(&handle_key(handle)));
            assert_eq!(inner.metrics.current_gpu_allocation_bytes,allocation);
            inner.inject_scrub_failure=false;
            reap_quarantined(&mut inner);
            assert!(inner.quarantined.is_empty());
            assert!(inner.idle_buffers.is_empty());
            assert_eq!(inner.metrics.current_gpu_allocation_bytes,0);
            assert_eq!(inner.metrics.zeroized_device_bytes,allocation);
            assert_eq!(inner.metrics.completed_vulkan_submissions,0);
            assert_eq!(inner.state,VulkanBackendState::Faulted);
        }
        let later=backend.submit_batch(submission(VulkanWorkloadClass::AuditScan,4,Some(vec![7])));
        assert_eq!(later.path,VulkanExecutionPath::CpuFallback);
    }

    fn test_config() -> VulkanBackendConfig {
        VulkanBackendConfig {
            enable_vulkan: false,
            packet_preclassification_min_batch_bytes: DEFAULT_PACKET_MIN_BATCH_BYTES,
            submit_timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
        }
    }

    fn submission(
        workload: VulkanWorkloadClass,
        payload_len: usize,
        surface_words: Option<Vec<u32>>,
    ) -> VulkanBatchSubmission {
        VulkanBatchSubmission {
            workload,
            payload_len,
            surface_words,
            timeout: Duration::from_millis(50),
            requires_zeroize: false,
            allows_gpu: true,
        }
    }

    fn fake_stored_submission(workload: VulkanWorkloadClass) -> VulkanStoredSubmission {
        VulkanStoredSubmission {
            #[cfg(test)]
            physical_stages: None,
            #[cfg(test)]
            scrub_pending: None,
            workload,
            fence: vk::Fence::null(),
            buffer: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            descriptor_pool: vk::DescriptorPool::null(),
            descriptor_set: vk::DescriptorSet::null(),
            command_buffer: vk::CommandBuffer::null(),
            allocation_size: 0,
            payload_size: 0,
            deadline: Instant::now(),
            completed_at: None,
            requires_zeroize: false,
        }
    }

    #[test]
    fn completion_refine_screenshot_pixels_matches_portable_semantics() {
        let backend = VulkanBackend::new(test_config());
        let mut expected = vec![0xFF33_2211u32; 101];
        let mut actual = expected.clone();
        refine_pixels_portable(&mut expected);
        backend.refine_screenshot_pixels(&mut actual);
        assert_eq!(actual, expected);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn completion_avx2_refine_matches_portable_when_available() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let backend = VulkanBackend::new(test_config());
        let mut expected: Vec<u32> =
            (0..257).map(|value| 0xFF00_0000 | ((value * 17) & 0x00FF_FFFF)).collect();
        let mut actual = expected.clone();
        refine_pixels_portable(&mut expected);
        unsafe { backend.refine_pixels_avx2(&mut actual) };
        assert_eq!(actual, expected);
    }

    #[test]
    fn completion_initialize_is_idempotent_when_disabled() {
        let backend = VulkanBackend::new(test_config());
        assert!(!backend.initialize().compute_available);
        assert_eq!(backend.state(), VulkanBackendState::Disabled);
        assert!(!backend.initialize().compute_available);
        assert_eq!(backend.state(), VulkanBackendState::Disabled);
    }

    #[tokio::test]
    async fn completion_disabled_backend_preserves_workload_and_reason() {
        let backend = VulkanBackend::new(test_config());
        backend.initialize();
        let handle = backend.submit_batch(submission(
            VulkanWorkloadClass::SceneComposition,
            4,
            Some(vec![1]),
        ));
        let result = backend.wait_for_completion(handle).await;
        assert_eq!(result.path, VulkanExecutionPath::CpuFallback);
        assert_eq!(result.workload, VulkanWorkloadClass::SceneComposition);
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::DisabledByPolicy));
        assert_eq!(backend.metrics().pending_gpu_submissions, 0);
    }

    #[tokio::test]
    async fn completion_submit_before_initialize_reports_not_initialized() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        let handle =
            backend.submit_batch(submission(VulkanWorkloadClass::BulkPrefilter, 4, Some(vec![1])));
        let result = backend.wait_for_completion(handle).await;
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::NotInitialized));
    }

    #[tokio::test]
    async fn completion_allows_gpu_false_never_enters_gpu_state() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        let mut request = submission(VulkanWorkloadClass::BulkPrefilter, 4, Some(vec![1]));
        request.allows_gpu = false;
        let result = backend.wait_for_completion(backend.submit_batch(request)).await;
        assert_eq!(result.path, VulkanExecutionPath::CpuFallback);
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::DisabledByPolicy));
        assert_eq!(backend.metrics().pending_gpu_submissions, 0);
    }

    #[tokio::test]
    async fn completion_oversized_payload_is_rejected_before_gpu_allocation() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        let request =
            submission(VulkanWorkloadClass::BulkPrefilter, MAX_GPU_PAYLOAD_BYTES + 1, None);
        let result = backend.wait_for_completion(backend.submit_batch(request)).await;
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::SubmissionRejected));
        assert_eq!(backend.metrics().current_gpu_allocation_bytes, 0);
    }

    #[tokio::test]
    async fn completion_surface_word_payload_mismatch_is_rejected() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        let result = backend
            .wait_for_completion(backend.submit_batch(submission(
                VulkanWorkloadClass::SceneComposition,
                8,
                Some(vec![1]),
            )))
            .await;
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::SubmissionRejected));
    }

    #[tokio::test]
    async fn completion_surface_word_count_is_bounded() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        let words = vec![0u32; MAX_SURFACE_WORDS + 1];
        let bytes = words.len() * std::mem::size_of::<u32>();
        let result = backend
            .wait_for_completion(backend.submit_batch(submission(
                VulkanWorkloadClass::SceneComposition,
                bytes,
                Some(words),
            )))
            .await;
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::SubmissionRejected));
    }

    #[tokio::test]
    async fn completion_packet_preclassification_honors_batch_threshold() {
        let backend = VulkanBackend::new(VulkanBackendConfig {
            enable_vulkan: true,
            packet_preclassification_min_batch_bytes: 1024,
            submit_timeout: Duration::from_millis(250),
        });
        let result = backend
            .wait_for_completion(backend.submit_batch(submission(
                VulkanWorkloadClass::PacketPreclassification,
                4,
                Some(vec![1]),
            )))
            .await;
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::BelowBatchThreshold));
    }

    #[tokio::test]
    async fn completion_ready_backend_without_metadata_uses_cpu_fallback() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        {
            let mut inner = backend.inner.lock();
            inner.state = VulkanBackendState::Ready;
            inner.capabilities.compute_available = true;
        }
        let result = backend
            .wait_for_completion(backend.submit_batch(submission(
                VulkanWorkloadClass::ScreenshotRefine,
                4096,
                None,
            )))
            .await;
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::CapabilityUnavailable));
        assert_eq!(backend.metrics().pending_gpu_submissions, 0);
    }

    #[tokio::test]
    async fn completion_faulted_backend_fails_soft_without_gpu_state() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        {
            let mut inner = backend.inner.lock();
            inner.state = VulkanBackendState::Faulted;
        }
        let result = backend
            .wait_for_completion(backend.submit_batch(submission(
                VulkanWorkloadClass::BulkPrefilter,
                4,
                Some(vec![1]),
            )))
            .await;
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::DriverUnavailable));
        assert_eq!(backend.metrics().pending_gpu_submissions, 0);
    }

    #[test]
    fn completion_pending_gpu_resource_budget_backpressures() {
        let backend =
            VulkanBackend::new(VulkanBackendConfig { enable_vulkan: true, ..test_config() });
        {
            let mut inner = backend.inner.lock();
            inner.state = VulkanBackendState::Ready;
            inner.capabilities.compute_available = true;
            for id in 1..=MAX_PENDING_GPU_SUBMISSIONS as u64 {
                inner.submissions.insert(
                    SubmissionKey { generation: 99, id },
                    fake_stored_submission(VulkanWorkloadClass::SceneComposition),
                );
            }
        }
        let handle = backend.submit_batch(submission(
            VulkanWorkloadClass::SceneComposition,
            4,
            Some(vec![1]),
        ));
        assert_eq!(handle.path, VulkanExecutionPath::CpuFallback);
        assert_eq!(handle.fallback_reason, Some(VulkanFallbackReason::SubmissionRejected));
        assert_eq!(backend.inner.lock().submissions.len(), MAX_PENDING_GPU_SUBMISSIONS);
    }

    #[test]
    fn completion_handle_wrap_changes_generation_and_never_aliases() {
        let backend = VulkanBackend::new(test_config());
        let mut inner = backend.inner.lock();
        inner.next_submission_id = u64::MAX;
        inner.submission_generation = 7;
        let first = allocate_handle(
            &mut inner,
            VulkanWorkloadClass::AuditScan,
            VulkanExecutionPath::CpuFallback,
            None,
        );
        let second = allocate_handle(
            &mut inner,
            VulkanWorkloadClass::AuditScan,
            VulkanExecutionPath::CpuFallback,
            None,
        );
        assert_eq!(first.id, u64::MAX);
        assert_eq!(first.generation, 7);
        assert_eq!(second.id, 1);
        assert_eq!(second.generation, 8);
        assert_ne!(handle_key(first), handle_key(second));
    }

    #[test]
    fn completion_handle_space_exhaustion_never_reuses_last_identity() {
        let backend = VulkanBackend::new(test_config());
        let mut inner = backend.inner.lock();
        inner.next_submission_id = u64::MAX;
        inner.submission_generation = u64::MAX;
        let last = allocate_handle(
            &mut inner,
            VulkanWorkloadClass::AuditScan,
            VulkanExecutionPath::CpuFallback,
            None,
        );
        let exhausted = allocate_handle(
            &mut inner,
            VulkanWorkloadClass::AuditScan,
            VulkanExecutionPath::CpuFallback,
            Some(VulkanFallbackReason::SubmissionRejected),
        );
        assert_eq!(last.id, u64::MAX);
        assert_eq!(last.generation, u64::MAX);
        assert_eq!(exhausted.id, 0);
        assert_eq!(exhausted.generation, 0);
    }

    #[test]
    fn completion_terminal_result_history_is_bounded() {
        let backend = VulkanBackend::new(test_config());
        let mut inner = backend.inner.lock();
        for id in 1..=(MAX_TERMINAL_RESULTS as u64 + 17) {
            insert_terminal_result(
                &mut inner,
                SubmissionKey { generation: 1, id },
                VulkanTerminalRecord {
                    status: VulkanPollStatus::TimedOut,
                    fallback_reason: VulkanFallbackReason::Timeout,
                    completed_at: Instant::now(),
                },
            );
        }
        assert_eq!(inner.terminal_results.len(), MAX_TERMINAL_RESULTS);
        assert_eq!(inner.terminal_order.len(), MAX_TERMINAL_RESULTS);
    }

    #[test]
    fn completion_effective_timeout_is_bounded() {
        assert_eq!(
            effective_timeout(Duration::ZERO, Duration::from_millis(250)),
            Duration::from_millis(250)
        );
        assert_eq!(
            effective_timeout(Duration::from_secs(60), Duration::from_secs(60)),
            Duration::from_millis(MAX_TIMEOUT_MS)
        );
        assert_eq!(
            effective_timeout(Duration::from_millis(50), Duration::from_millis(250)),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn completion_requires_zeroize_clears_host_surface_words() {
        let mut words = Some(vec![0xDEAD_BEEFu32, 0xA5A5_5A5A]);
        let byte_len = words.as_ref().unwrap().len() * std::mem::size_of::<u32>();
        zeroize_surface_words(&mut words);
        assert_eq!(byte_len, 8);
        assert!(words.unwrap().iter().all(|word| *word == 0));
    }

    #[test]
    fn completion_timeout_terminalization_quarantines_resources_without_destroying_them() {
        let backend = VulkanBackend::new(test_config());
        let mut inner = backend.inner.lock();
        let handle = allocate_handle(
            &mut inner,
            VulkanWorkloadClass::SceneComposition,
            VulkanExecutionPath::Vulkan,
            None,
        );
        let key = handle_key(handle);
        inner
            .submissions
            .insert(key, fake_stored_submission(VulkanWorkloadClass::SceneComposition));
        terminalize_submission(
            &mut inner,
            key,
            VulkanPollStatus::TimedOut,
            VulkanFallbackReason::Timeout,
            Instant::now(),
        );
        assert!(!inner.submissions.contains_key(&key));
        assert!(inner.quarantined.contains_key(&key));
        assert_eq!(
            inner.terminal_results.get(&key).map(|record| record.status),
            Some(VulkanPollStatus::TimedOut)
        );
    }

    #[test]
    fn completion_retire_of_unverifiable_gpu_submission_quarantines_it() {
        let backend = VulkanBackend::new(test_config());
        let handle = {
            let mut inner = backend.inner.lock();
            let handle = allocate_handle(
                &mut inner,
                VulkanWorkloadClass::BulkPrefilter,
                VulkanExecutionPath::Vulkan,
                None,
            );
            inner.submissions.insert(handle_key(handle), fake_stored_submission(handle.workload));
            handle
        };
        backend.retire_submission(handle);
        let inner = backend.inner.lock();
        assert!(!inner.submissions.contains_key(&handle_key(handle)));
        assert!(inner.quarantined.contains_key(&handle_key(handle)));
        assert_eq!(inner.state, VulkanBackendState::Faulted);
    }

    #[tokio::test]
    async fn completion_missing_gpu_handle_preserves_original_workload() {
        let backend = VulkanBackend::new(test_config());
        let handle = {
            let mut inner = backend.inner.lock();
            allocate_handle(
                &mut inner,
                VulkanWorkloadClass::MaintenanceHashing,
                VulkanExecutionPath::Vulkan,
                None,
            )
        };
        let result = backend.wait_for_completion(handle).await;
        assert_eq!(result.path, VulkanExecutionPath::CpuFallback);
        assert_eq!(result.workload, VulkanWorkloadClass::MaintenanceHashing);
        assert_eq!(result.fallback_reason, Some(VulkanFallbackReason::SubmissionRejected));
    }

    #[test]
    fn completion_metrics_report_active_and_quarantined_resources_separately() {
        let backend = VulkanBackend::new(test_config());
        {
            let mut inner = backend.inner.lock();
            inner.submissions.insert(
                SubmissionKey { generation: 1, id: 1 },
                fake_stored_submission(VulkanWorkloadClass::SceneComposition),
            );
            inner.quarantined.insert(
                SubmissionKey { generation: 1, id: 2 },
                fake_stored_submission(VulkanWorkloadClass::BulkPrefilter),
            );
        }
        let metrics = backend.metrics();
        assert_eq!(metrics.pending_gpu_submissions, 1);
        assert_eq!(metrics.quarantined_gpu_submissions, 1);
    }

    #[test]
    fn completion_terminal_result_preserves_timeout_reason() {
        let backend = VulkanBackend::new(test_config());
        let handle = {
            let mut inner = backend.inner.lock();
            let handle = allocate_handle(
                &mut inner,
                VulkanWorkloadClass::SceneComposition,
                VulkanExecutionPath::Vulkan,
                None,
            );
            insert_terminal_result(
                &mut inner,
                handle_key(handle),
                VulkanTerminalRecord {
                    status: VulkanPollStatus::TimedOut,
                    fallback_reason: VulkanFallbackReason::Timeout,
                    completed_at: Instant::now(),
                },
            );
            handle
        };
        assert_eq!(backend.poll_completion(handle), VulkanPollStatus::TimedOut);
    }

    #[tokio::test]
    async fn completion_requires_zeroize_counts_cleared_host_metadata_on_fallback() {
        let backend = VulkanBackend::new(test_config());
        backend.initialize();
        let mut request =
            submission(VulkanWorkloadClass::AuditScan, 8, Some(vec![0xDEAD_BEEF, 0xA5A5_5A5A]));
        request.requires_zeroize = true;
        let result = backend.wait_for_completion(backend.submit_batch(request)).await;
        assert_eq!(result.path, VulkanExecutionPath::CpuFallback);
        assert_eq!(backend.metrics().zeroized_host_bytes, 8);
    }

    #[tokio::test]
    async fn completion_cpu_fallbacks_do_not_accumulate_submission_state() {
        let backend = VulkanBackend::new(test_config());
        backend.initialize();
        for _ in 0..(MAX_PENDING_GPU_SUBMISSIONS * 4) {
            let handle =
                backend.submit_batch(submission(VulkanWorkloadClass::AuditScan, 4, Some(vec![1])));
            let result = backend.wait_for_completion(handle).await;
            assert_eq!(result.path, VulkanExecutionPath::CpuFallback);
        }
        let metrics = backend.metrics();
        assert_eq!(metrics.pending_gpu_submissions, 0);
        assert_eq!(metrics.quarantined_gpu_submissions, 0);
    }
}

// Public-fixture resident multi-dispatch recording candidate.
pub mod resident_chain;
