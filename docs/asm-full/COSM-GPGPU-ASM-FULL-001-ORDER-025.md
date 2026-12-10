# COSM-GPGPU-ASM-FULL-001 — ORDER 025

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
STATUS: `PARTIAL`
Pre-change local HEAD: `cb47e3471ed9b65def1ea4591f8d9e39457a1064`
Branch: `refine/ft04-shared-hmac-024-20261210`

## Actual blocker

- `VK_LAYER_KHRONOS_validation` and `spirv-val` are not installed. VVL-on/off and validator acceptance cannot be executed in this environment; this is an environment blocker, not a code PASS.
- The current GPGPU tree has no accepted, physically verified GPU implementation/adapter for all 256 current Mail canonical IDs. The catalog inventory alone cannot authorize or prove those routes.
- Full native ASM/BAREMETAL acceptance remains blocked by the missing end-to-end UEFI/firmware/PCI-MMIO/DMA/IOMMU ownership and reset path. Existing x86-64 ASM parity is not equivalent to that acceptance.
- Remote `origin/refine/ft04-shared-hmac-024-20261210` remains at `74891702e46bf66488fd43731d8c170144422148`; local commits are not pushed.

These blockers do not prevent the bounded shared-HMAC ABI adapter and its public-fixture physical KAT.

## New implementation

- Added `resident_chain::record_shared_hmac` in `crates/cosm-gpgpu-vulkan/src/resident_chain.rs`.
  - Reuses existing `BoundDispatch` and runtime-owned descriptors/resources.
  - Validates workgroup geometry and non-null binding handles before recording.
  - Emits the four-word shared-HMAC push ABI and one dispatch.
  - Performs no allocation, submission, wait, fallback, production-secret admission, or scrub-policy change.
- Updated `crates/cosm-gpgpu-vulkan/tests/order024_addendum_hmac.rs` so the shared variant physically records through this adapter. Raw output identifies `record_path=resident_chain_shared_hmac_adapter`; flat and GPU-prefix probes remain explicitly `direct_probe`.

## New physical results

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`, queue family `0`.

- 60 physical dispatch configurations completed: 10 flat direct probes, 40 shared-template adapter probes, and 10 GPU-prefix direct probes.
- All 60 exact public-fixture readbacks passed. The shared adapter path accounts for 40 exact KATs across WG32/WG64, template counts 1/2/4/8, and counts 1/16/64/256/512.
- New run at count 512: flat direct `36,080 ns` (WG32) / `35,080 ns` (WG64); best shared adapter `34,480 ns` (WG32, templates 2/4) / `33,880 ns` (WG64, templates 2/8).
- Shared count-512 input remains `4,224 bytes` with one template versus flat `65,536 bytes`; this is input-layout evidence, not a claim of zero host transfer.
- The physical test completed with `test order025_shared_hmac_abi_adapter_physical_kat ... ok`.

Raw evidence:

```text
path: .scratch/ri-025/order025_shared_abi_adapter_v2.raw.log
sha256: b44a5e9071cee4c851bcd96d11fa30b5783137a16d36601442aa4ebe824df579
ORDER025 lines: 60
shared adapter lines: 40
```

Verification after the adapter change:

- `cargo test -p cosm-gpgpu-vulkan --test order024_addendum_hmac --no-run`: PASS.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- Physical exact KAT: PASS on the RX 7600 XT.

No CSE-Mail source, production key, private material, or production route was modified or used.
