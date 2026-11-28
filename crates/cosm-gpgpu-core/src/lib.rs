#![cfg_attr(not(feature = "std"), no_std)]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum WorkloadClass {
    MaintenanceHashing = 1,
    AuditScan = 2,
    PacketPreclassification = 3,
    BulkPrefilter = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement { GpuResident, CpuMandatory, FallbackOnly }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkloadContract { pub placement: Placement, pub min_batch_bytes: usize, pub resident: bool }

pub const INITIAL_VRAM_BYTES: usize = 256 * 1024 * 1024;

pub const fn contract(class: WorkloadClass) -> WorkloadContract {
    match class {
        WorkloadClass::MaintenanceHashing => WorkloadContract { placement: Placement::GpuResident, min_batch_bytes: 64 * 1024, resident: true },
        WorkloadClass::AuditScan => WorkloadContract { placement: Placement::GpuResident, min_batch_bytes: 16 * 1024, resident: true },
        WorkloadClass::PacketPreclassification => WorkloadContract { placement: Placement::GpuResident, min_batch_bytes: 32 * 1024, resident: true },
        WorkloadClass::BulkPrefilter => WorkloadContract { placement: Placement::GpuResident, min_batch_bytes: 64 * 1024, resident: true },
    }
}

pub fn increment_u32_scalar(values: &mut [u32]) { for value in values { *value = value.wrapping_add(1); } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_is_wrapping() { let mut values = [u32::MAX, 1]; increment_u32_scalar(&mut values); assert_eq!(values, [0, 2]); }
}
