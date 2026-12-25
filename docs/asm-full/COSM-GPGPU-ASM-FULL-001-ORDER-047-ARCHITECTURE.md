# COSM-GPGPU-ASM-FULL-001 — ORDER047-ADDENDUM-01: Independent Native Module Architecture

## 1. Module Boundaries

### Common Modules (Vendor-Neutral, `no_std`-compatible)
- `cosm-gpgpu-core`: Common cryptographic semantics, `WorkloadContract`, `PipelineRegistry`, `HardwareEnvironment`, `NativeModuleDescriptor`, `NativeModuleRegistry`, `MultiTargetDispatcher`. Zero vendor SDK, Vulkan, ROCm, or CUDA dependencies.
- `cosm-gpgpu-api` (planned extraction from `cosm-gpgpu-core`): Public vendor-neutral I/O contract (`NativeIoBatch`, `BackendPolicy`, `NativeExecutionMetrics`).
- `cosm-gpgpu-dispatch` (planned extraction from `cosm-gpgpu-core`): Startup environment capture, prebound entrypoint resolution, multi-GPU + CPU concurrent work distribution.

### Independent Execution Modules (Isolated Build / Test / ISA)
| Crate | Target ISA | Driver / Runtime Interface |
|---|---|---|
| `cosm-gpgpu-amd` | AMD RDNA / CDNA (`gfx1102`, etc.) | `/dev/kfd` / AMDGPU native ELF/HSACO (no mandatory ROCm SDK) |
| `cosm-gpgpu-nvidia` | NVIDIA PTX / SASS | NVIDIA native driver ABI (no mandatory CUDA SDK) |
| `cosm-gpgpu-arc` | Intel Xe ISA | Intel Level-Zero / DRM native ABI |
| `cosm-gpgpu-cpu` | `x86_64` (AVX2/AVX-512/AES-NI/SHA-NI) & `aarch64` (NEON/AES/SHA2) | Direct inline/external native ASM |
| `cosm-gpgpu-vulkan` | SPIR-V (Optional Compatibility Backend) | Vulkan 1.3 (excluded from primary native path) |

## 2. Common Native Execution ABI (`cosm-gpgpu-core::native_dispatch`)

- `NativeModuleDescriptor`: `{ target: NativeTarget, name: &'static str, device_index: u32, compute_units: u32, execute_fn: fn(&NativeIoBatch) -> Result<NativeDispatchResult, RuntimeError> }`
- `NativeIoBatch`: `{ unit_bytes: u32, record_count: u32, direction: u32, input_ptr: *const u8, output_ptr: *mut u8, len_bytes: usize }`
- `NativeModuleRegistry`: Registers all compatible modules detected at startup; prebinds `execute_fn` pointers; zero per-operation vendor detection.
- `MultiTargetDispatcher`: Distributes independent CSE chains across all registered GPU + CPU modules concurrently; returns explicit `RuntimeError` if a requested explicit target is unavailable (no silent fallback).
