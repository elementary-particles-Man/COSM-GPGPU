use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::common::TrafficDirection;
use crate::driver_bridge::PreDriverObservationEnvelope;
use crate::pre_driver_intake::{PreDriverHookIntakeError, PreDriverHookIntakeRecord};
use crate::pre_driver_platform::PreDriverPlatformHook;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreDriverHookIntakeBatchMode {
    /// Validate entire batch before processing any record.
    AtomicFailClosed,
    /// Process records in order; invalid records produce intake_error for that index.
    ContinueOnRecordFailure,
}

#[derive(Error, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreDriverHookIntakeBatchError {
    #[error("Empty batch")]
    EmptyBatch,
    #[error("Empty batch ID")]
    EmptyBatchId,
    #[error("Zero received timestamp")]
    ZeroReceivedTimestamp,
    #[error("Record validation failed at index {index}: {error}")]
    RecordValidationFailed {
        index: usize,
        error: PreDriverHookIntakeError,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreDriverHookIntakeBatchValidationReport {
    pub batch_id: String,
    pub record_count: usize,
    pub valid_count: usize,
    pub invalid_count: usize,
    pub first_error_index: Option<usize>,
    pub first_error: Option<PreDriverHookIntakeError>,
}

/// A structured input record for a single event within a batch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreDriverHookIntakeEventInput {
    pub sequence_id: u64,
    pub observed_unix_ms: u64,
    pub direction: TrafficDirection,
    pub payload_len: usize,
    pub payload_hash: [u8; 32],
    pub policy_generation: u64,
    pub queue_id: Option<u32>,
}

/// A collection of intake records received as a deterministic burst.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreDriverHookIntakeBatch {
    pub batch_id: String,
    pub records: Vec<PreDriverHookIntakeRecord>,
    pub received_unix_ms: u64,
}

impl PreDriverHookIntakeBatch {
    pub fn new(
        batch_id: String,
        records: Vec<PreDriverHookIntakeRecord>,
        received_unix_ms: u64,
    ) -> Self {
        Self {
            batch_id,
            records,
            received_unix_ms,
        }
    }

    /// Validates the structural consistency of all records in the batch.
    pub fn validate_structure(
        &self,
    ) -> Result<PreDriverHookIntakeBatchValidationReport, PreDriverHookIntakeBatchError> {
        if self.batch_id.is_empty() {
            return Err(PreDriverHookIntakeBatchError::EmptyBatchId);
        }
        if self.received_unix_ms == 0 {
            return Err(PreDriverHookIntakeBatchError::ZeroReceivedTimestamp);
        }
        if self.records.is_empty() {
            return Err(PreDriverHookIntakeBatchError::EmptyBatch);
        }

        let mut valid_count = 0;
        let mut invalid_count = 0;
        let mut first_error_index = None;
        let mut first_error = None;

        for (index, record) in self.records.iter().enumerate() {
            match record.validate_structure() {
                Ok(_) => valid_count += 1,
                Err(e) => {
                    invalid_count += 1;
                    if first_error.is_none() {
                        first_error_index = Some(index);
                        first_error = Some(e.clone());
                    }
                }
            }
        }

        let report = PreDriverHookIntakeBatchValidationReport {
            batch_id: self.batch_id.clone(),
            record_count: self.records.len(),
            valid_count,
            invalid_count,
            first_error_index,
            first_error: first_error.clone(),
        };

        if let Some(error) = first_error {
            return Err(PreDriverHookIntakeBatchError::RecordValidationFailed {
                index: first_error_index.unwrap(),
                error,
            });
        }

        Ok(report)
    }

    /// Converts all records in the batch to canonical envelopes.
    pub fn to_envelopes(
        &self,
    ) -> Result<Vec<PreDriverObservationEnvelope>, PreDriverHookIntakeBatchError> {
        self.validate_structure()?;

        let mut envelopes = Vec::with_capacity(self.records.len());
        for record in &self.records {
            // We already validated structure, so to_envelope should not fail with structural errors.
            // However, to_envelope technically returns a Result, so we handle it.
            let env = record.to_envelope().map_err(|e| {
                PreDriverHookIntakeBatchError::RecordValidationFailed {
                    index: envelopes.len(),
                    error: e,
                }
            })?;
            envelopes.push(env);
        }

        Ok(envelopes)
    }

    /// Builds a batch from a platform hook and a list of event inputs.
    pub fn from_platform_hook_records<H: PreDriverPlatformHook>(
        batch_id: String,
        hook: &H,
        event_inputs: Vec<PreDriverHookIntakeEventInput>,
        received_unix_ms: u64,
    ) -> Self {
        let platform = hook.platform_kind();
        let hook_stage = hook.default_hook_stage();
        let source_kind = hook.source_kind();
        let source_id = hook.source_id().to_string();
        let device_hint = hook.device_hint().to_string();
        let observation_kind = hook.default_observation_kind();

        let records = event_inputs
            .into_iter()
            .map(|input| PreDriverHookIntakeRecord {
                platform,
                hook_stage,
                source_kind,
                source_id: source_id.clone(),
                direction: input.direction,
                observation_kind,
                device_hint: device_hint.clone(),
                queue_id: input.queue_id.unwrap_or(0),
                payload_len: input.payload_len,
                payload_hash: input.payload_hash,
                sequence_id: input.sequence_id,
                observed_unix_ms: input.observed_unix_ms,
                policy_generation: input.policy_generation,
            })
            .collect();

        Self {
            batch_id,
            records,
            received_unix_ms,
        }
    }
}
