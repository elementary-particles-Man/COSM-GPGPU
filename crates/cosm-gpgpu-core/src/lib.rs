#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod native_dispatch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum WorkloadClass {
    MaintenanceHashing = 1,
    AuditScan = 2,
    PacketPreclassification = 3,
    BulkPrefilter = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    GpuResident,
    CpuMandatory,
    FallbackOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkloadContract {
    pub placement: Placement,
    pub min_batch_bytes: usize,
    pub resident: bool,
}

pub const INITIAL_VRAM_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Readiness {
    DeviceReady,
    PipelineReady,
    AlgorithmReady,
    ChainReady,
    ProductionReady,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineStatus {
    Ready,
    Quarantined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipelineKey {
    pub kernel_id: u32,
    pub specialization: u64,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeError {
    NotDeviceReady,
    PipelineQuarantined,
    MissingPipeline,
    DuplicatePipeline,
}

#[derive(Debug, Default)]
pub struct PipelineRegistry {
    entries: alloc::vec::Vec<(PipelineKey, PipelineStatus)>,
}

impl PipelineRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(&mut self, key: PipelineKey) -> Result<(), RuntimeError> {
        if self.entries.iter().any(|(existing, _)| *existing == key) {
            return Err(RuntimeError::DuplicatePipeline);
        }
        self.entries.push((key, PipelineStatus::Ready));
        Ok(())
    }
    pub fn quarantine(&mut self, key: PipelineKey) -> Result<(), RuntimeError> {
        let entry = self
            .entries
            .iter_mut()
            .find(|(existing, _)| *existing == key)
            .ok_or(RuntimeError::MissingPipeline)?;
        entry.1 = PipelineStatus::Quarantined;
        Ok(())
    }
    pub fn resolve_chain(&self, keys: &[PipelineKey]) -> Result<(), RuntimeError> {
        for key in keys {
            match self.entries.iter().find(|(existing, _)| existing == key) {
                Some((_, PipelineStatus::Ready)) => {}
                Some((_, PipelineStatus::Quarantined)) => {
                    return Err(RuntimeError::PipelineQuarantined)
                }
                None => return Err(RuntimeError::MissingPipeline),
            }
        }
        Ok(())
    }
}

pub const fn contract(class: WorkloadClass) -> WorkloadContract {
    match class {
        WorkloadClass::MaintenanceHashing => WorkloadContract {
            placement: Placement::GpuResident,
            min_batch_bytes: 64 * 1024,
            resident: true,
        },
        WorkloadClass::AuditScan => WorkloadContract {
            placement: Placement::GpuResident,
            min_batch_bytes: 16 * 1024,
            resident: true,
        },
        WorkloadClass::PacketPreclassification => WorkloadContract {
            placement: Placement::GpuResident,
            min_batch_bytes: 32 * 1024,
            resident: true,
        },
        WorkloadClass::BulkPrefilter => WorkloadContract {
            placement: Placement::GpuResident,
            min_batch_bytes: 64 * 1024,
            resident: true,
        },
    }
}

pub fn increment_u32_scalar(values: &mut [u32]) {
    for value in values {
        *value = value.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_is_wrapping() {
        let mut values = [u32::MAX, 1];
        increment_u32_scalar(&mut values);
        assert_eq!(values, [0, 2]);
    }

    #[test]
    fn quarantined_pipeline_does_not_hide_unrelated_chain() {
        let mut registry = PipelineRegistry::new();
        let bad = PipelineKey {
            kernel_id: 1,
            specialization: 10,
            generation: 1,
        };
        let good = PipelineKey {
            kernel_id: 2,
            specialization: 20,
            generation: 1,
        };
        registry.register(bad).unwrap();
        registry.register(good).unwrap();
        registry.quarantine(bad).unwrap();
        assert_eq!(registry.resolve_chain(&[good]), Ok(()));
        assert_eq!(
            registry.resolve_chain(&[bad]),
            Err(RuntimeError::PipelineQuarantined)
        );
    }
}

// Public-fixture resident scheduling candidate.
pub mod resident_chain;

// Validated adapter for the existing one-storage-buffer CSE layer ABI.
// It retains full authority metadata and exposes only a scheduling projection.
pub mod genuine_resident;

pub mod prepared_sha256;

// Common CSE API, independent of distribution and runtime.
pub mod cse_api;

#[cfg(feature = "std")]
pub mod cse_fixture_reference;

// Independent public-fixture shared HMAC packing candidate.
pub mod shared_hmac;

// ORDER-051: CSE-4MB cryptographic unit & UNIQUE 4 KiB x 1,024 chunk contract.
pub mod cse_4mb;
