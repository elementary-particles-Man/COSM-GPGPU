use std::fs::{File, OpenOptions};
use std::path::Path;

use crate::GpuFallbackReason;
pub use tuff_core::gpu_contract::{
    GpgpuCompletionDescriptor, GpgpuRequestDescriptor, GPGPU_ABI_VERSION,
};

const DEFAULT_BOUNDARY_DEVICE: &str = "/dev/tuff-gpgpu";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpgpuBoundaryStatus {
    Available,
    Unavailable,
    NotVerified,
}

pub type GpgpuKernelRequest = GpgpuRequestDescriptor;
pub type GpgpuKernelCompletion = GpgpuCompletionDescriptor;

pub struct KernelGpgpuBoundary {
    device_file: Option<File>,
    status: GpgpuBoundaryStatus,
}

impl KernelGpgpuBoundary {
    pub fn detect() -> GpgpuBoundaryStatus {
        let path = std::env::var("TUFF_GPGPU_DEVICE")
            .unwrap_or_else(|_| DEFAULT_BOUNDARY_DEVICE.to_string());

        if OpenOptions::new().read(true).write(true).open(&path).is_ok() {
            GpgpuBoundaryStatus::Available
        } else {
            GpgpuBoundaryStatus::Unavailable
        }
    }

    pub fn new() -> Self {
        let path = std::env::var("TUFF_GPGPU_DEVICE")
            .unwrap_or_else(|_| DEFAULT_BOUNDARY_DEVICE.to_string());
        let device_file = OpenOptions::new().read(true).write(true).open(path).ok();
        let status = if device_file.is_some() {
            GpgpuBoundaryStatus::Available
        } else {
            GpgpuBoundaryStatus::Unavailable
        };

        Self {
            device_file,
            status,
        }
    }

    pub fn status(&self) -> GpgpuBoundaryStatus {
        self.status
    }

    pub fn is_available(&self) -> bool {
        self.status == GpgpuBoundaryStatus::Available && self.device_file.is_some()
    }

    pub fn submit(
        &self,
        _request: GpgpuKernelRequest,
    ) -> Result<GpgpuKernelCompletion, GpuFallbackReason> {
        if !self.is_available() {
            return Err(GpuFallbackReason::RuntimeUnavailable);
        }

        // The stable ABI is defined here and in TUFF-KERNEL. Until the OS syscall
        // or device ioctl is assigned, the adapter must not report fake GPU work.
        let _abi_version = GPGPU_ABI_VERSION;
        Err(GpuFallbackReason::RuntimeUnavailable)
    }
}

impl Default for KernelGpgpuBoundary {
    fn default() -> Self {
        Self::new()
    }
}
