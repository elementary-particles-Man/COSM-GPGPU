//! COSM-OS GPGPU ABI V1 boundary types.
//!
//! These are wire descriptors only.  They intentionally do not authorize DMA,
//! mutate policy, or model completion as execution success.  Those operations
//! remain Kernel responsibilities.

use core::mem::{align_of, size_of};

pub const GPGPU_ABI_VERSION_V1: u32 = 1;
pub const GPGPU_RING_CAPACITY: usize = 128;
pub const GPGPU_STATUS_OK: u32 = 0;
pub const GPGPU_STATUS_REJECTED: u32 = 1;

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpgpuWorkloadClass {
    MaintenanceHashing = 1,
    AuditScan = 2,
    PacketPreclassification = 3,
    BulkPrefilter = 4,
    UserAuthScan = 5,
    StorageAuditN = 6,
    Graphics = 7,
    SceneHashing = 8,
    SurfaceRegistryScan = 9,
    SelectionAudit = 10,
    FramePreflight = 11,
    BulkMemoryScan = 12,
    BulkHashing = 13,
    StorageAudit = 14,
}

impl GpgpuWorkloadClass {
    pub const fn from_raw(value: u32) -> Option<Self> {
        Some(match value {
            1 => Self::MaintenanceHashing,
            2 => Self::AuditScan,
            3 => Self::PacketPreclassification,
            4 => Self::BulkPrefilter,
            5 => Self::UserAuthScan,
            6 => Self::StorageAuditN,
            7 => Self::Graphics,
            8 => Self::SceneHashing,
            9 => Self::SurfaceRegistryScan,
            10 => Self::SelectionAudit,
            11 => Self::FramePreflight,
            12 => Self::BulkMemoryScan,
            13 => Self::BulkHashing,
            14 => Self::StorageAudit,
            _ => return None,
        })
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpgpuRequestDescriptorV1 {
    pub request_id: u64,
    pub workload: u32,
    pub payload_addr: u64,
    pub payload_len: u64,
    pub flags: u32,
    pub policy_epoch: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpgpuCompletionDescriptorV1 {
    pub request_id: u64,
    pub path: u32,
    pub processed_bytes: u64,
    pub processed_items: u64,
    pub status: u32,
    pub fallback_reason: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpgpuBufferDescriptorV1 {
    pub phys_addr: u64,
    pub len: u64,
    pub flags: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpgpuAbiValidationError {
    ZeroRequestId,
    UnknownWorkload,
    ZeroPayloadAddress,
    ZeroPayloadLength,
    AddressOverflow,
    ZeroPolicyEpoch,
}

impl GpgpuRequestDescriptorV1 {
    pub fn validate_wire_fields(&self) -> Result<GpgpuWorkloadClass, GpgpuAbiValidationError> {
        if self.request_id == 0 {
            return Err(GpgpuAbiValidationError::ZeroRequestId);
        }
        let workload = GpgpuWorkloadClass::from_raw(self.workload)
            .ok_or(GpgpuAbiValidationError::UnknownWorkload)?;
        if self.payload_addr == 0 {
            return Err(GpgpuAbiValidationError::ZeroPayloadAddress);
        }
        if self.payload_len == 0 {
            return Err(GpgpuAbiValidationError::ZeroPayloadLength);
        }
        if self.payload_addr.checked_add(self.payload_len).is_none() {
            return Err(GpgpuAbiValidationError::AddressOverflow);
        }
        if self.policy_epoch == 0 {
            return Err(GpgpuAbiValidationError::ZeroPolicyEpoch);
        }
        Ok(workload)
    }
}

const _: () = {
    assert!(size_of::<GpgpuRequestDescriptorV1>() == 40);
    assert!(align_of::<GpgpuRequestDescriptorV1>() == 8);
    assert!(size_of::<GpgpuCompletionDescriptorV1>() == 40);
    assert!(align_of::<GpgpuCompletionDescriptorV1>() == 8);
    assert!(size_of::<GpgpuBufferDescriptorV1>() == 24);
    assert!(align_of::<GpgpuBufferDescriptorV1>() == 8);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_layout_matches_kernel_v1_contract() {
        assert_eq!(size_of::<GpgpuRequestDescriptorV1>(), 40);
        assert_eq!(size_of::<GpgpuCompletionDescriptorV1>(), 40);
        assert_eq!(size_of::<GpgpuBufferDescriptorV1>(), 24);
    }

    #[test]
    fn invalid_request_fails_closed_at_boundary() {
        let request = GpgpuRequestDescriptorV1 {
            request_id: 1,
            workload: GpgpuWorkloadClass::PacketPreclassification as u32,
            payload_addr: 0x1000,
            payload_len: 64,
            flags: 0,
            policy_epoch: 1,
        };
        assert_eq!(
            request.validate_wire_fields(),
            Ok(GpgpuWorkloadClass::PacketPreclassification)
        );
        assert_eq!(
            GpgpuRequestDescriptorV1 {
                payload_addr: 0,
                ..request
            }
            .validate_wire_fields(),
            Err(GpgpuAbiValidationError::ZeroPayloadAddress)
        );
    }
}
