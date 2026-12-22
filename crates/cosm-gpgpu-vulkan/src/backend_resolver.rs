use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;

use crate::kernel_boundary::{GpgpuBoundaryStatus, KernelGpgpuBoundary};
use crate::{GpuWorkloadClass, TuffGpgpuBackendConfig};
use tuff_core::gpu_contract::GPGPU_ABI_VERSION;

#[derive(Debug, Clone)]
pub struct GpgpuBackendResolver {
    pub manifest_verified: bool,
    pub kernel_boundary_available: bool,
    pub local_vulkan_allowed: bool,
    pub allowed_workloads: Option<BTreeSet<GpuWorkloadClass>>,
    pub manifest: Option<GpgpuRuntimeManifest>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GpgpuRuntimeManifest {
    pub gpgpu_abi_version: u32,
    pub verified_manifest_digest: Option<String>,
    pub tuff_gpgpu_hash: Option<String>,
    pub shader_policy_hash: Option<String>,
    #[serde(default)]
    pub allowed_workloads: Vec<String>,
    #[serde(default)]
    pub allow_local_vulkan: bool,
}

impl GpgpuBackendResolver {
    pub fn new(config: &TuffGpgpuBackendConfig) -> Self {
        let manifest = load_manifest();
        let manifest_verified = manifest.as_ref().map(is_manifest_verified).unwrap_or(false);
        let allowed_workloads = manifest
            .as_ref()
            .map(|manifest| parse_allowed_workloads(&manifest.allowed_workloads));
        let local_vulkan_allowed = config.enable_vulkan
            && manifest
                .as_ref()
                .map(|manifest| manifest.allow_local_vulkan)
                .unwrap_or_else(|| {
                    std::env::var("TUFF_GPGPU_ALLOW_LOCAL_VULKAN").is_ok()
                        || std::env::var("TUFF_LOCAL_VULKAN_AVAILABLE").is_ok()
                });

        Self {
            manifest_verified,
            kernel_boundary_available: KernelGpgpuBoundary::detect()
                == GpgpuBoundaryStatus::Available,
            local_vulkan_allowed,
            allowed_workloads,
            manifest,
        }
    }

    pub fn resolve_backend(&self, workload: GpuWorkloadClass) -> GpgpuBackendKind {
        self.resolve_backend_checked(workload).0
    }

    /// Resolve backend with explicit authorization provenance (no silent downgrade).
    pub fn resolve_backend_checked(
        &self,
        workload: GpuWorkloadClass,
    ) -> (GpgpuBackendKind, BackendAuthorization) {
        if !self.manifest_verified {
            return (
                GpgpuBackendKind::CpuFallback,
                BackendAuthorization::ManifestNotVerified,
            );
        }
        let workload_allowed = self
            .allowed_workloads
            .as_ref()
            .map(|allowed| !allowed.is_empty() && allowed.contains(&workload))
            .unwrap_or(false);
        if !workload_allowed {
            return (
                GpgpuBackendKind::CpuFallback,
                BackendAuthorization::WorkloadNotAllowed,
            );
        }
        if self.kernel_boundary_available {
            return (
                GpgpuBackendKind::KernelBoundary,
                BackendAuthorization::Authorized,
            );
        }
        if self.local_vulkan_allowed {
            return (
                GpgpuBackendKind::LocalVulkan,
                BackendAuthorization::Authorized,
            );
        }
        (
            GpgpuBackendKind::CpuFallback,
            BackendAuthorization::LocalVulkanDisabled,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendAuthorization {
    Authorized,
    ManifestNotVerified,
    WorkloadNotAllowed,
    LocalVulkanDisabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpgpuBackendKind {
    KernelBoundary,
    LocalVulkan,
    CpuFallback,
}

fn load_manifest() -> Option<GpgpuRuntimeManifest> {
    let path = std::env::var("TUFF_GPGPU_MANIFEST").ok()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw)
        .ok()
        .or_else(|| parse_toml_manifest(&raw))
}

/// Validates hexadecimal digest syntax ONLY. Does NOT authenticate provenance.
fn is_digest_syntax_valid(value: &str) -> bool {
    value.len() >= 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Checks authenticated trust provenance for the manifest, runtime artifact,
/// and shader policy. Until a cryptographic signature verifier / platform trust
/// root is wired, this MUST fail closed (never authorize from raw hex strings).
fn verify_authenticated_provenance(manifest: &GpgpuRuntimeManifest) -> bool {
    let _syntax_ok = manifest.gpgpu_abi_version == GPGPU_ABI_VERSION
        && manifest
            .verified_manifest_digest
            .as_deref()
            .is_some_and(is_digest_syntax_valid)
        && manifest
            .tuff_gpgpu_hash
            .as_deref()
            .is_some_and(is_digest_syntax_valid)
        && manifest
            .shader_policy_hash
            .as_deref()
            .is_some_and(is_digest_syntax_valid);
    // Fail closed: syntactic hex strings alone are NOT authenticated provenance.
    false
}

fn is_manifest_verified(manifest: &GpgpuRuntimeManifest) -> bool {
    verify_authenticated_provenance(manifest)
}

fn parse_allowed_workloads(raw: &[String]) -> BTreeSet<GpuWorkloadClass> {
    raw.iter()
        .filter_map(|name| workload_from_name(name))
        .collect()
}

fn workload_from_name(name: &str) -> Option<GpuWorkloadClass> {
    match name {
        "MaintenanceHashing" | "maintenance_hashing" => Some(GpuWorkloadClass::MaintenanceHashing),
        "AuditScan" | "audit_scan" => Some(GpuWorkloadClass::AuditScan),
        "PacketPreclassification" | "packet_preclassification" => {
            Some(GpuWorkloadClass::PacketPreclassification)
        }
        "BulkPrefilter" | "bulk_prefilter" => Some(GpuWorkloadClass::BulkPrefilter),
        "UserAuthScan" | "user_auth_scan" => Some(GpuWorkloadClass::UserAuthScan),
        "StorageAuditN" | "storage_audit_n" => Some(GpuWorkloadClass::StorageAuditN),
        "Graphics" | "graphics" => Some(GpuWorkloadClass::Graphics),
        "SceneHashing" | "scene_hashing" => Some(GpuWorkloadClass::SceneHashing),
        "SurfaceRegistryScan" | "surface_registry_scan" => {
            Some(GpuWorkloadClass::SurfaceRegistryScan)
        }
        "SelectionAudit" | "selection_audit" => Some(GpuWorkloadClass::SelectionAudit),
        "FramePreflight" | "frame_preflight" => Some(GpuWorkloadClass::FramePreflight),
        "BulkMemoryScan" | "bulk_memory_scan" => Some(GpuWorkloadClass::BulkMemoryScan),
        "BulkHashing" | "bulk_hashing" => Some(GpuWorkloadClass::BulkHashing),
        "StorageAudit" | "storage_audit" => Some(GpuWorkloadClass::StorageAudit),
        _ => None,
    }
}

fn parse_toml_manifest(raw: &str) -> Option<GpgpuRuntimeManifest> {
    let gpgpu_abi_version = toml_u32(raw, "gpgpu_abi_version")?;
    Some(GpgpuRuntimeManifest {
        gpgpu_abi_version,
        verified_manifest_digest: toml_string(raw, "verified_manifest_digest"),
        tuff_gpgpu_hash: toml_string(raw, "tuff_gpgpu_hash"),
        shader_policy_hash: toml_string(raw, "shader_policy_hash"),
        allowed_workloads: toml_string_array(raw, "allowed_workloads"),
        allow_local_vulkan: toml_bool(raw, "allow_local_vulkan").unwrap_or(false),
    })
}

fn toml_string(raw: &str, key: &str) -> Option<String> {
    let value = toml_value(raw, key)?;
    value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .map(str::to_string)
}

fn toml_u32(raw: &str, key: &str) -> Option<u32> {
    toml_value(raw, key)?.parse().ok()
}

fn toml_bool(raw: &str, key: &str) -> Option<bool> {
    match toml_value(raw, key)? {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn toml_string_array(raw: &str, key: &str) -> Vec<String> {
    let Some(value) = toml_value(raw, key) else {
        return Vec::new();
    };
    let Some(items) = value
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    else {
        return Vec::new();
    };
    items
        .split(',')
        .filter_map(|item| {
            item.trim()
                .strip_prefix('"')
                .and_then(|item| item.strip_suffix('"'))
                .map(str::to_string)
        })
        .collect()
}

fn toml_value<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    raw.lines().find_map(|line| {
        let line = line.trim();
        let (candidate, value) = line.split_once('=')?;
        (candidate.trim() == key).then_some(value.trim())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_boot_tuff_canonical_toml_manifest() {
        let raw = r#"
[gpgpu]
gpgpu_abi_version = 1
verified_manifest_digest = "0123456789abcdef0123456789abcdef"
tuff_gpgpu_hash = "fedcba9876543210fedcba9876543210"
shader_policy_hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
allowed_workloads = ["AuditScan", "SceneHashing"]
allow_local_vulkan = true
"#;

        let manifest = parse_toml_manifest(raw).unwrap();
        assert_eq!(manifest.gpgpu_abi_version, GPGPU_ABI_VERSION);
        assert_eq!(
            manifest.verified_manifest_digest.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            manifest.tuff_gpgpu_hash.as_deref(),
            Some("fedcba9876543210fedcba9876543210")
        );
        assert_eq!(
            manifest.shader_policy_hash.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(
            manifest.allowed_workloads,
            vec!["AuditScan".to_string(), "SceneHashing".to_string()]
        );
        assert!(manifest.allow_local_vulkan);
        // Syntactically valid hex strings alone must NOT pass authenticated provenance.
        assert!(manifest
            .verified_manifest_digest
            .as_deref()
            .is_some_and(is_digest_syntax_valid));
        assert!(!is_manifest_verified(&manifest));

        let mut bad = manifest.clone();
        bad.verified_manifest_digest = Some("short".to_string());
        assert!(!is_digest_syntax_valid(
            bad.verified_manifest_digest.as_deref().unwrap()
        ));
        assert!(!is_manifest_verified(&bad));
    }

    #[test]
    fn empty_allowed_workloads_denies_all_and_local_vulkan_requires_verification() {
        let empty_list = GpgpuBackendResolver {
            manifest_verified: true,
            kernel_boundary_available: true,
            local_vulkan_allowed: true,
            allowed_workloads: Some(BTreeSet::new()),
            manifest: None,
        };
        assert_eq!(
            empty_list.resolve_backend(GpuWorkloadClass::AuditScan),
            GpgpuBackendKind::CpuFallback
        );

        let mut allowed = BTreeSet::new();
        allowed.insert(GpuWorkloadClass::AuditScan);
        let unverified = GpgpuBackendResolver {
            manifest_verified: false,
            kernel_boundary_available: false,
            local_vulkan_allowed: true,
            allowed_workloads: Some(allowed.clone()),
            manifest: None,
        };
        assert_eq!(
            unverified.resolve_backend(GpuWorkloadClass::AuditScan),
            GpgpuBackendKind::CpuFallback
        );

        let verified = GpgpuBackendResolver {
            manifest_verified: true,
            kernel_boundary_available: false,
            local_vulkan_allowed: true,
            allowed_workloads: Some(allowed),
            manifest: None,
        };
        assert_eq!(
            verified.resolve_backend(GpuWorkloadClass::AuditScan),
            GpgpuBackendKind::LocalVulkan
        );
        assert_eq!(
            verified.resolve_backend(GpuWorkloadClass::SceneHashing),
            GpgpuBackendKind::CpuFallback
        );
    }
}
