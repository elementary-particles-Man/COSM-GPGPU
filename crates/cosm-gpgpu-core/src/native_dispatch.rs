//! Vendor-neutral I/O contract and direct native ASM dispatch (ORDER047).
//!
//! Captures hardware environment at initialization time and routes I/O
//! directly to target-specific native ASM modules without Vulkan in the
//! primary execution path.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuIsa {
    X86_64 {
        avx2: bool,
        avx512f: bool,
        aes_ni: bool,
        sha_ni: bool,
    },
    Aarch64 {
        neon: bool,
        aes: bool,
        sha2: bool,
    },
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuIsa {
    AmdRdnaCdna,
    NvidiaNative,
    IntelXe,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeTarget {
    AmdRdnaCdna,
    NvidiaNative,
    IntelXe,
    CpuX86_64Asm,
    CpuArm64Asm,
    VulkanCompatibility,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendPolicy {
    /// Automatic internal dispatch to the best detected native ASM module.
    DirectNativeAsm,
    /// Explicit target selection (no silent fallback).
    Explicit(NativeTarget),
    /// Independent Vulkan compatibility backend.
    VulkanCompatibility,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalGpuDevice {
    pub unique_id: alloc::string::String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub isa: GpuIsa,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareEnvironment {
    pub cpu: CpuIsa,
    pub gpu: GpuIsa,
    pub pci_vendor_id: u16,
    pub pci_device_id: u16,
    pub gpus: alloc::vec::Vec<PhysicalGpuDevice>,
}

impl HardwareEnvironment {
    /// Capture CPU/GPU ISA capabilities at initialization time via actual PCI vendor/device IDs.
    pub fn detect() -> Self {
        #[cfg(all(feature = "std", target_arch = "x86_64"))]
        let cpu = CpuIsa::X86_64 {
            avx2: std::is_x86_feature_detected!("avx2"),
            avx512f: std::is_x86_feature_detected!("avx512f"),
            aes_ni: std::is_x86_feature_detected!("aes"),
            sha_ni: std::is_x86_feature_detected!("sha"),
        };
        #[cfg(all(feature = "std", target_arch = "aarch64"))]
        let cpu = CpuIsa::Aarch64 {
            neon: true,
            aes: std::arch::is_aarch64_feature_detected!("aes"),
            sha2: std::arch::is_aarch64_feature_detected!("sha2"),
        };
        #[cfg(not(all(feature = "std", any(target_arch = "x86_64", target_arch = "aarch64"))))]
        let cpu = CpuIsa::Other;

        let mut gpu = GpuIsa::None;
        let mut pci_vendor_id = 0u16;
        let mut pci_device_id = 0u16;
        let mut gpus = alloc::vec::Vec::new();

        #[cfg(all(feature = "std", target_os = "linux"))]
        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if !name_str.starts_with("renderD") {
                    continue;
                }
                let dev_dir = entry.path().join("device");
                let vendor = std::fs::read_to_string(dev_dir.join("vendor"))
                    .ok()
                    .and_then(|s| u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok());
                let device = std::fs::read_to_string(dev_dir.join("device"))
                    .ok()
                    .and_then(|s| u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok());
                if let (Some(v), Some(d)) = (vendor, device) {
                    let isa = match v {
                        0x1002 => GpuIsa::AmdRdnaCdna,
                        0x10de => GpuIsa::NvidiaNative,
                        0x8086 => GpuIsa::IntelXe,
                        _ => GpuIsa::None,
                    };
                    // Preserve unique identity (distinguishes identical GPU models)
                    // and keep unknown devices in the inventory.
                    let bus_id = std::fs::read_link(&dev_dir)
                        .ok()
                        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                        .unwrap_or_else(|| name_str.into_owned());
                    gpus.push(PhysicalGpuDevice {
                        unique_id: bus_id,
                        vendor_id: v,
                        device_id: d,
                        isa,
                    });
                    if isa != GpuIsa::None && gpu == GpuIsa::None {
                        pci_vendor_id = v;
                        pci_device_id = d;
                        gpu = isa;
                    }
                }
            }
        }

        Self {
            cpu,
            gpu,
            pci_vendor_id,
            pci_device_id,
            gpus,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeDispatcher {
    pub env: HardwareEnvironment,
    pub resolved_target: NativeTarget,
    pub policy: BackendPolicy,
}

impl NativeDispatcher {
    /// Resolve the native execution module once at initialization time.
    pub fn init(policy: BackendPolicy) -> Self {
        let env = HardwareEnvironment::detect();
        let resolved_target = match policy {
            BackendPolicy::VulkanCompatibility => NativeTarget::VulkanCompatibility,
            BackendPolicy::Explicit(target) => target,
            BackendPolicy::DirectNativeAsm => match env.gpu {
                GpuIsa::AmdRdnaCdna => NativeTarget::AmdRdnaCdna,
                GpuIsa::NvidiaNative => NativeTarget::NvidiaNative,
                GpuIsa::IntelXe => NativeTarget::IntelXe,
                GpuIsa::None => match env.cpu {
                    CpuIsa::X86_64 { .. } => NativeTarget::CpuX86_64Asm,
                    CpuIsa::Aarch64 { .. } => NativeTarget::CpuArm64Asm,
                    CpuIsa::Other => NativeTarget::VulkanCompatibility,
                },
            },
        };
        Self {
            env,
            resolved_target,
            policy,
        }
    }
}

/// Common vendor-neutral I/O batch contract for direct native ASM modules.
#[derive(Debug, Clone, Copy)]
pub struct NativeIoBatch {
    pub unit_bytes: u32,
    pub record_count: u32,
    pub direction: u32,
    pub input_ptr: *const u8,
    pub output_ptr: *mut u8,
    pub len_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeDispatchResult {
    pub target: NativeTarget,
    pub device_index: u32,
    pub records_processed: u32,
}

/// # Safety
/// Implementations dereferencing `NativeIoBatch::input_ptr` / `output_ptr` must
/// uphold Rust aliasing, validity, alignment, and length contracts.
pub type NativeExecuteFn =
    unsafe fn(&NativeIoBatch) -> Result<NativeDispatchResult, crate::RuntimeError>;

/// Prebound descriptor for an independent native execution module.
#[derive(Clone, Copy)]
pub struct NativeModuleDescriptor {
    pub target: NativeTarget,
    pub name: &'static str,
    pub device_index: u32,
    pub compute_units: u32,
    pub execute_fn: NativeExecuteFn,
}

/// Registry of all startup-detected native modules (supports multi-GPU + CPU).
pub struct NativeModuleRegistry {
    modules: alloc::vec::Vec<NativeModuleDescriptor>,
}

impl NativeModuleRegistry {
    pub fn new() -> Self {
        Self {
            modules: alloc::vec::Vec::new(),
        }
    }

    pub fn register(&mut self, desc: NativeModuleDescriptor) {
        self.modules.push(desc);
    }

    pub fn len(&self) -> usize {
        self.modules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    /// Resolve an explicit target without silent fallback.
    pub fn resolve_explicit(
        &self,
        target: NativeTarget,
    ) -> Result<&NativeModuleDescriptor, crate::RuntimeError> {
        self.modules
            .iter()
            .find(|m| m.target == target)
            .ok_or(crate::RuntimeError::MissingPipeline)
    }

    /// Return all registered modules for concurrent multi-GPU + CPU work distribution.
    pub fn all_modules(&self) -> &[NativeModuleDescriptor] {
        &self.modules
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initializes_and_resolves_native_target_without_vulkan() {
        let dispatcher = NativeDispatcher::init(BackendPolicy::DirectNativeAsm);
        assert_ne!(dispatcher.resolved_target, NativeTarget::VulkanCompatibility);
    }

    #[test]
    fn explicit_policy_preserves_target_without_silent_fallback() {
        let dispatcher = NativeDispatcher::init(BackendPolicy::Explicit(NativeTarget::CpuX86_64Asm));
        assert_eq!(dispatcher.resolved_target, NativeTarget::CpuX86_64Asm);
    }
}
