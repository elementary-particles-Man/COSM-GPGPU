use crate::nic_boundary_descriptor::{
    load_kairo_nic_boundary_input_from_dir, nic_boundary_input_to_aegis_descriptor,
    BIT_BROADCAST_CORRELATED, BIT_FIRMWARE_REQUIRED, BIT_IPERF_INCOMPLETE, BIT_IPERF_PASS,
    BIT_MANUAL_DRIVER_REQUIRED, BIT_NATIVE_SUPPORTED, BIT_NIC_RX_ERROR, BIT_NIC_RX_MISSED,
    BIT_OBSERVE_ONLY, BIT_SOFTNET_DROPPED, BIT_SOFTNET_TIME_SQUEEZE,
};
use kairo_core::aegis_accel::{
    KairoAegisGpuFrameDescriptor, AEGIS_GPU_MASK_ALLOW_CANDIDATE, AEGIS_GPU_MASK_BACKPRESSURE,
    AEGIS_GPU_MASK_FAIL_CLOSED, AEGIS_GPU_MASK_FIXTURE_HIT, AEGIS_GPU_MASK_UNKNOWN,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum KairoNicBoundaryBatchError {
    #[error("Empty input: no paths provided")]
    EmptyInput,
    #[error("Path not found: {0}")]
    PathNotFound(String),
    #[error("Invalid descriptor JSON in {0}: {1}")]
    InvalidDescriptorJson(String, String),
    #[error("Adapter error for {0}: {1}")]
    AdapterError(String, String),
    #[error("Read failure for {0}: {1}")]
    ReadFailure(String, String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum KairoNicDescriptorBatchInputKind {
    EvidenceDir,
    DescriptorJson,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KairoNicDescriptorBatchRecord {
    pub source_path: String,
    pub input_kind: KairoNicDescriptorBatchInputKind,
    pub descriptor: KairoAegisGpuFrameDescriptor,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KairoNicDescriptorBatchSummary {
    pub allow_candidate: u64,
    pub backpressure: u64,
    pub fail_closed: u64,
    pub fixture_hit: u64,
    pub unknown: u64,
    pub native_supported: u64,
    pub observe_only: u64,
    pub manual_driver_required: u64,
    pub firmware_required: u64,
    pub iperf_pass: u64,
    pub iperf_incomplete: u64,
    pub broadcast_correlated: u64,
    pub softnet_dropped: u64,
    pub softnet_time_squeeze: u64,
    pub rx_missed: u64,
    pub rx_error: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KairoNicDescriptorBatchManifest {
    pub created_at_utc: String,
    pub record_count: u64,
    pub summary: KairoNicDescriptorBatchSummary,
    pub records: Vec<KairoNicDescriptorBatchRecord>,
}

/// Loads a batch of NIC descriptors from the provided paths.
/// Paths can be either evidence directories or descriptor JSON files.
/// Input paths are sorted lexicographically to ensure deterministic batch ordering,
/// unless preserve_order is set to true.
pub fn load_nic_descriptor_batch_from_paths(
    paths: &[PathBuf],
    preserve_order: bool,
) -> Result<KairoNicDescriptorBatchManifest, KairoNicBoundaryBatchError> {
    if paths.is_empty() {
        return Err(KairoNicBoundaryBatchError::EmptyInput);
    }

    let mut processed_paths = paths.to_vec();
    if !preserve_order {
        processed_paths.sort();
    }

    let mut records = Vec::new();
    let mut summary = KairoNicDescriptorBatchSummary::default();

    for path in processed_paths {
        if !path.exists() {
            return Err(KairoNicBoundaryBatchError::PathNotFound(
                path.to_string_lossy().to_string(),
            ));
        }

        let (descriptor, kind) = if path.is_dir() {
            let input = load_kairo_nic_boundary_input_from_dir(&path).map_err(|e| {
                KairoNicBoundaryBatchError::AdapterError(
                    path.to_string_lossy().to_string(),
                    e.to_string(),
                )
            })?;
            let descriptor = nic_boundary_input_to_aegis_descriptor(&input).map_err(|e| {
                KairoNicBoundaryBatchError::AdapterError(
                    path.to_string_lossy().to_string(),
                    e.to_string(),
                )
            })?;
            (descriptor, KairoNicDescriptorBatchInputKind::EvidenceDir)
        } else {
            let content = std::fs::read_to_string(&path).map_err(|e| {
                KairoNicBoundaryBatchError::ReadFailure(
                    path.to_string_lossy().to_string(),
                    e.to_string(),
                )
            })?;
            let descriptor: KairoAegisGpuFrameDescriptor =
                serde_json::from_str(&content).map_err(|e| {
                    KairoNicBoundaryBatchError::InvalidDescriptorJson(
                        path.to_string_lossy().to_string(),
                        e.to_string(),
                    )
                })?;
            (descriptor, KairoNicDescriptorBatchInputKind::DescriptorJson)
        };

        update_summary(&mut summary, &descriptor);

        records.push(KairoNicDescriptorBatchRecord {
            source_path: path.to_string_lossy().to_string(),
            input_kind: kind,
            descriptor,
            note: None,
        });
    }

    Ok(KairoNicDescriptorBatchManifest {
        created_at_utc: chrono::Utc::now().to_rfc3339(),
        record_count: records.len() as u64,
        summary,
        records,
    })
}

fn update_summary(
    summary: &mut KairoNicDescriptorBatchSummary,
    descriptor: &KairoAegisGpuFrameDescriptor,
) {
    let f = descriptor.flags;
    let m = descriptor.fixture_mask;

    if f & AEGIS_GPU_MASK_ALLOW_CANDIDATE != 0 {
        summary.allow_candidate += 1;
    }
    if f & AEGIS_GPU_MASK_BACKPRESSURE != 0 {
        summary.backpressure += 1;
    }
    if f & AEGIS_GPU_MASK_FAIL_CLOSED != 0 {
        summary.fail_closed += 1;
    }
    if f & AEGIS_GPU_MASK_FIXTURE_HIT != 0 {
        summary.fixture_hit += 1;
    }
    if f & AEGIS_GPU_MASK_UNKNOWN != 0 {
        summary.unknown += 1;
    }

    if m & BIT_NATIVE_SUPPORTED != 0 {
        summary.native_supported += 1;
    }
    if m & BIT_OBSERVE_ONLY != 0 {
        summary.observe_only += 1;
    }
    if m & BIT_MANUAL_DRIVER_REQUIRED != 0 {
        summary.manual_driver_required += 1;
    }
    if m & BIT_FIRMWARE_REQUIRED != 0 {
        summary.firmware_required += 1;
    }
    if m & BIT_IPERF_PASS != 0 {
        summary.iperf_pass += 1;
    }
    if m & BIT_IPERF_INCOMPLETE != 0 {
        summary.iperf_incomplete += 1;
    }
    if m & BIT_BROADCAST_CORRELATED != 0 {
        summary.broadcast_correlated += 1;
    }
    if m & BIT_SOFTNET_DROPPED != 0 {
        summary.softnet_dropped += 1;
    }
    if m & BIT_SOFTNET_TIME_SQUEEZE != 0 {
        summary.softnet_time_squeeze += 1;
    }
    if m & BIT_NIC_RX_MISSED != 0 {
        summary.rx_missed += 1;
    }
    if m & BIT_NIC_RX_ERROR != 0 {
        summary.rx_error += 1;
    }
}

/// Extracts only the descriptor array from a batch manifest.
pub fn descriptors_from_batch(
    batch: &KairoNicDescriptorBatchManifest,
) -> Vec<KairoAegisGpuFrameDescriptor> {
    batch.records.iter().map(|r| r.descriptor).collect()
}
