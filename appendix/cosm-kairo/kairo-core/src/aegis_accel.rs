use serde::{Deserialize, Serialize};

/// GPU-safe representation of a single frame/record for bulk Aegis classification.
/// Must contain only fixed-width fields (no Strings or Vecs).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
#[repr(C)]
pub struct KairoAegisGpuFrameDescriptor {
    pub source_hash: u64,
    pub route_hash: u64,
    pub session_hash: u64,
    pub protocol: u32,
    pub declared_len: u32,
    pub actual_len: u32,
    pub flags: u32,
    pub sequence: u64,
    pub timestamp_bucket: u64,
    pub fixture_mask: u64,
    pub payload_class: u32,
    pub reserved: u32,
}

// Bit flags for KairoAegisGpuDecisionMask
pub const AEGIS_GPU_MASK_ALLOW_CANDIDATE: u32 = 1 << 0;
pub const AEGIS_GPU_MASK_NO_RESPONSE: u32 = 1 << 1;
pub const AEGIS_GPU_MASK_CLOSE_CONNECTION: u32 = 1 << 2;
pub const AEGIS_GPU_MASK_DROP_DATAGRAM: u32 = 1 << 3;
pub const AEGIS_GPU_MASK_FAIL_CLOSED: u32 = 1 << 4;
pub const AEGIS_GPU_MASK_BACKPRESSURE: u32 = 1 << 5;
pub const AEGIS_GPU_MASK_MALFORMED: u32 = 1 << 6;
pub const AEGIS_GPU_MASK_REPLAY: u32 = 1 << 7;
pub const AEGIS_GPU_MASK_SEQUENCE_ANOMALY: u32 = 1 << 8;
pub const AEGIS_GPU_MASK_FIXTURE_HIT: u32 = 1 << 9;
pub const AEGIS_GPU_MASK_OVERLOAD: u32 = 1 << 10;
pub const AEGIS_GPU_MASK_UNKNOWN: u32 = 1 << 11;

/// Represents the classification result and action mask for a single frame.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[repr(C)]
pub struct KairoAegisGpuDecisionMask {
    pub mask: u32,
    pub reserved: u32,
}

/// Aggregate summary returned by the Vulkan batch operation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[repr(C)]
pub struct KairoAegisGpuBatchSummary {
    pub allow_candidate: u64,
    pub no_response: u64,
    pub close_connection: u64,
    pub drop_datagram: u64,
    pub fail_closed: u64,
    pub malformed: u64,
    pub replay: u64,
    pub sequence: u64,
    pub fixture_hit: u64,
    pub overload: u64,
    pub unknown: u64,
}

/// Represents the full result of a GPU classification batch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KairoAegisGpuBatchResult {
    pub masks: Vec<KairoAegisGpuDecisionMask>,
    pub summary: KairoAegisGpuBatchSummary,
}
