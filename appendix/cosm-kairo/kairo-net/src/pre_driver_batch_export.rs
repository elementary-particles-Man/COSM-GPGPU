use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::pre_driver_runtime::PreDriverRuntimeBatchProcessResult;
use kairo_core::{KairoAccelDecision, KairoBatchCounterResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreDriverBatchDiagnosticsExportFormat {
    JsonCompact,
    JsonPretty,
    CompactText,
}

#[derive(Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreDriverBatchDiagnosticsExportError {
    #[error("JSON serialization failed")]
    JsonSerializationFailed,
}

/// A versioned envelope for exporting pre-driver batch diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreDriverBatchDiagnosticsExportEnvelope {
    pub schema_version: String,
    pub generated_unix_ms: u64,
    pub batch_result: PreDriverRuntimeBatchProcessResult,
    // Optional acceleration diagnostics
    pub accel_decision: Option<KairoAccelDecision>,
    pub accel_counter_result: Option<KairoBatchCounterResult>,
}

pub const KAIRO_PREDRIVER_BATCH_DIAGNOSTICS_SCHEMA_V1: &str =
    "KAIRO-PREDRIVER-BATCH-DIAGNOSTICS-v1";

/// A pure serialization helper for pre-driver batch diagnostics.
pub struct PreDriverBatchDiagnosticsExporter;

impl PreDriverBatchDiagnosticsExporter {
    /// Wraps a batch process result in a versioned export envelope.
    pub fn envelope(
        batch_result: PreDriverRuntimeBatchProcessResult,
        generated_unix_ms: u64,
    ) -> PreDriverBatchDiagnosticsExportEnvelope {
        PreDriverBatchDiagnosticsExportEnvelope {
            schema_version: KAIRO_PREDRIVER_BATCH_DIAGNOSTICS_SCHEMA_V1.to_string(),
            generated_unix_ms,
            batch_result,
            accel_decision: None,
            accel_counter_result: None,
        }
    }

    /// Serializes a batch envelope to a compact JSON string.
    pub fn to_json_string(
        envelope: &PreDriverBatchDiagnosticsExportEnvelope,
    ) -> Result<String, PreDriverBatchDiagnosticsExportError> {
        serde_json::to_string(envelope)
            .map_err(|_| PreDriverBatchDiagnosticsExportError::JsonSerializationFailed)
    }

    /// Serializes a batch envelope to a pretty-printed JSON string.
    pub fn to_json_pretty_string(
        envelope: &PreDriverBatchDiagnosticsExportEnvelope,
    ) -> Result<String, PreDriverBatchDiagnosticsExportError> {
        serde_json::to_string_pretty(envelope)
            .map_err(|_| PreDriverBatchDiagnosticsExportError::JsonSerializationFailed)
    }

    /// Generates compact human-readable lines from a batch envelope.
    pub fn to_compact_lines(envelope: &PreDriverBatchDiagnosticsExportEnvelope) -> Vec<String> {
        let mut lines = Vec::new();
        let res = &envelope.batch_result;

        lines.push(format!("--- KAIRO PRE-DRIVER BATCH DIAGNOSTICS EXPORT ---"));
        lines.push(format!("Schema Version: {}", envelope.schema_version));
        lines.push(format!(
            "Generated at (Unix MS): {}",
            envelope.generated_unix_ms
        ));
        lines.push(format!("Batch ID: {}", res.batch_id));
        lines.push(format!("Mode: {:?}", res.mode));
        lines.push(format!(
            "Counts: total={}, processed={}, accepted={}, fail_closed={}, quarantine={}, intake_error={}",
            res.record_count,
            res.processed_count,
            res.accepted_count,
            res.fail_closed_count,
            res.quarantine_count,
            res.intake_error_count
        ));

        if let Some(dec) = &envelope.accel_decision {
            lines.push(format!(
                "Acceleration: backend={:?}, fallback={}, reason={}",
                dec.selected_backend, dec.fallback_used, dec.reason
            ));
        }

        if let Some(err) = &res.batch_error {
            lines.push(format!("Batch-level Error: {:?}", err));
        }

        lines.push(format!("Record Results:"));
        for record in &res.record_results {
            let status_info = if let Some(err) = &record.intake_error {
                format!("ERROR: {:?}", err)
            } else if let Some(proc_res) = &record.result {
                format!(
                    "VERDICT: {:?}, DECISION: {:?}, KEY: {}",
                    proc_res.security_envelope.verdict,
                    proc_res.bridge_result.decision,
                    record.source_key.as_deref().unwrap_or("none")
                )
            } else {
                "SKIPPED".to_string()
            };

            lines.push(format!(
                "  [{:>3}] seq={:<10} {}",
                record.index, record.sequence_id, status_info
            ));
        }

        lines
    }

    /// Generates a single compact text block from a batch envelope.
    pub fn to_compact_text(envelope: &PreDriverBatchDiagnosticsExportEnvelope) -> String {
        Self::to_compact_lines(envelope).join("\n")
    }
}

// Processor integration
impl crate::pre_driver_runtime::PreDriverRuntimeProcessor {
    pub fn batch_diagnostics_export_envelope_accel(
        batch_run: &crate::pre_driver_mythos_harness::PreDriverMythosBatchRunResult,
        generated_unix_ms: u64,
    ) -> PreDriverBatchDiagnosticsExportEnvelope {
        PreDriverBatchDiagnosticsExportEnvelope {
            schema_version: KAIRO_PREDRIVER_BATCH_DIAGNOSTICS_SCHEMA_V1.to_string(),
            generated_unix_ms,
            batch_result: batch_run.batch_result.clone(),
            accel_decision: batch_run.accel_decision.clone(),
            accel_counter_result: batch_run.accel_counter_result.clone(),
        }
    }

    pub fn batch_diagnostics_json_accel(
        batch_run: &crate::pre_driver_mythos_harness::PreDriverMythosBatchRunResult,
        generated_unix_ms: u64,
        pretty: bool,
    ) -> Result<String, PreDriverBatchDiagnosticsExportError> {
        let envelope = Self::batch_diagnostics_export_envelope_accel(batch_run, generated_unix_ms);
        if pretty {
            PreDriverBatchDiagnosticsExporter::to_json_pretty_string(&envelope)
        } else {
            PreDriverBatchDiagnosticsExporter::to_json_string(&envelope)
        }
    }
}
