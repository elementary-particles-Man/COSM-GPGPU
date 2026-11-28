use kairo_core::TrafficDirection;
use tuff_core::gpu_contract::{GpuExecutionPath, GpuTelemetrySnapshot, GpuWorkloadClass};
use tuff_gpgpu::{TuffGpgpuBackend, TuffGpgpuBackendConfig, VulkanBatchSubmission};

#[derive(Debug, Clone)]
pub struct VulkanPrefilterInput {
    pub route: String,
    pub body_len: usize,
    pub session_present: bool,
    pub traffic_direction: TrafficDirection,
    pub payload_bytes: usize,
}

impl Default for VulkanPrefilterInput {
    fn default() -> Self {
        Self {
            route: String::new(),
            body_len: 0,
            session_present: false,
            traffic_direction: TrafficDirection::Ingress,
            payload_bytes: 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct VulkanPrefilterResult {
    pub advisory_ready: bool,
    pub execution_path: String,
    pub fallback_reason: Option<String>,
    pub workload_class: String,
    pub processed_bytes: usize,
    pub processed_items: usize,
    pub elapsed_micros: u128,
}

#[derive(Debug)]
pub struct VulkanGpuPrefilter {
    backend: TuffGpgpuBackend,
}

impl Default for VulkanGpuPrefilter {
    fn default() -> Self {
        Self::new()
    }
}

impl VulkanGpuPrefilter {
    pub fn new() -> Self {
        let mut config = TuffGpgpuBackendConfig::default();
        // Debug/test binaries must not load a process-global Vulkan driver.
        // CPU fallback is the supported behavior when Vulkan is unavailable;
        // release builds retain the configured Vulkan/CPU selection.
        if cfg!(debug_assertions) {
            config.enable_vulkan = false;
        }
        let backend = TuffGpgpuBackend::new(config);
        backend.initialize();
        Self { backend }
    }

    pub async fn preclassify(&self, input: VulkanPrefilterInput) -> VulkanPrefilterResult {
        let workload_class = if input.route.contains("audit") {
            GpuWorkloadClass::AuditScan
        } else {
            GpuWorkloadClass::PacketPreclassification
        };

        let mut submission = VulkanBatchSubmission::basic(workload_class, input.payload_bytes);
        submission.logical_item_count = 1;

        let handle = self.backend.submit_batch(submission);
        let result = self.backend.wait_for_completion(handle).await;

        VulkanPrefilterResult {
            advisory_ready: result.path == GpuExecutionPath::Gpu,
            execution_path: format!("{:?}", result.path),
            fallback_reason: result.fallback_reason.map(|r| format!("{:?}", r)),
            workload_class: format!("{:?}", result.workload),
            processed_bytes: result.processed_bytes,
            processed_items: result.processed_items,
            elapsed_micros: result.elapsed.as_micros(),
        }
    }

    pub fn telemetry_snapshot(&self) -> GpuTelemetrySnapshot {
        self.backend.telemetry_snapshot()
    }

    pub fn reset_telemetry(&self) {
        self.backend.reset_telemetry();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn prefilter_invokes_tuff_gpgpu_and_returns_result() {
        let prefilter = VulkanGpuPrefilter::new();
        let input = VulkanPrefilterInput {
            route: "/api/data".to_string(),
            payload_bytes: 4096,
            ..Default::default()
        };
        let result = prefilter.preclassify(input).await;

        assert!(!result.execution_path.is_empty());
        if result.execution_path == "Gpu" {
            assert!(result.advisory_ready);
        } else {
            assert!(!result.advisory_ready);
        }
    }

    #[tokio::test]
    async fn prefilter_keeps_cpu_fallback_when_vulkan_unavailable() {
        let prefilter = VulkanGpuPrefilter::new();
        let input = VulkanPrefilterInput {
            route: "/api/data".to_string(),
            payload_bytes: 1,
            ..Default::default()
        };
        let result = prefilter.preclassify(input).await;
        assert_eq!(result.execution_path, "CpuFallback");
        assert!(result.fallback_reason.is_some());
    }

    #[tokio::test]
    async fn prefilter_updates_tuff_gpgpu_telemetry() {
        let prefilter = VulkanGpuPrefilter::new();
        prefilter.reset_telemetry();

        let input = VulkanPrefilterInput {
            route: "/api/audit".to_string(),
            payload_bytes: 8192,
            ..Default::default()
        };
        let _ = prefilter.preclassify(input).await;

        let telemetry = prefilter.telemetry_snapshot();
        assert_eq!(telemetry.total_submissions, 1);
        assert_eq!(telemetry.completed_submissions, 1);
        assert!(telemetry.processed_bytes_total >= 8192);
        // BTreeMap keys are Debug-formatted enum variants if format! was used, or actual names
        assert!(telemetry.workload_submissions.values().sum::<u64>() >= 1);
    }
}
