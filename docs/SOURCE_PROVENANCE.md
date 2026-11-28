# Source provenance

| Imported asset | Source | Role |
|---|---|---|
| `crates/cosm-gpgpu-vulkan/src/lib.rs` | local TUFF-Xwin `crates/vulkan-backend/src/lib.rs` | hosted Vulkan device, queue, fence and resource lifecycle |
| `assets/shaders/increment_u32.comp` and `.spv` | local TUFF-Xwin Vulkan backend | reference compute shader and compiled SPIR-V |
| `crates/cosm-gpgpu-vulkan/src/backend_resolver.rs` | local TUFF-OS `crates/tuff-gpgpu/src/backend_resolver.rs` | backend selection and manifest boundary reference |
| `crates/cosm-gpgpu-vulkan/src/kernel_boundary.rs` | local TUFF-OS `crates/tuff-gpgpu/src/kernel_boundary.rs` | native adapter boundary reference |

The source repositories contained unrelated uncommitted changes; those changes were not modified or migrated. CSE-Mail was excluded.
