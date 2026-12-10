# COSM-GPGPU-ASM-FULL-001 — ORDER 026

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `026`
STATUS: `PARTIAL`
Baseline local HEAD: `cebc773336d51d203ac374cd45ed8ebc83a2935e`
Branch: `refine/ft04-shared-hmac-024-20261210`

## Actual blockers

- VVL and `spirv-val` are still unavailable in the environment, so validation-layer and SPIR-V-validator acceptance remains NOT_RUN.
- The current tree still lacks accepted physical GPU parity for all 256 current Mail canonical IDs. Inventory completeness is not implementation or oracle parity.
- Full CPU/GPU native ASM and BAREMETAL firmware/DMA/IOMMU handover remain outside the available verified execution path. No unsafe MMIO or firmware mutation was attempted.
- The remote branch is not pushed; local work remains ahead of `origin`.

## New implementation

- Added checked public-fixture `HmacPrefixMaterial` and `HmacPrefixDispatch` in `crates/cosm-gpgpu-core/src/prepared_sha256.rs`.
  - Packs key, five 64-byte prefix blocks, and a checked padded final tail into the exact 104-word GPU ABI.
  - Enforces fixed prefix shape, tail length, dispatch capacity, output sizing, and WG32/WG64 geometry.
  - Added shape, padding, and capacity tests.
- Added `resident_chain::record_hmac_prefix` in `crates/cosm-gpgpu-vulkan/src/resident_chain.rs`.
  - Uses runtime-owned descriptor/command resources and validates the dispatch geometry.
  - Does not allocate, submit, wait, fallback, admit production material, or alter scrub policy.
- Updated the physical harness so both shared HMAC and full-material prefix paths record through resident adapters. The raw output identifies `resident_chain_shared_hmac_adapter` and `resident_chain_hmac_prefix_adapter` separately from the flat direct probe.

## New physical results

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`, queue family `0`.

- 60 dispatch configurations completed and exact public-fixture readback KAT passed for every configuration.
- Shared resident adapter: 40 conditions across WG32/WG64, template counts 1/2/4/8, and job counts 1/16/64/256/512.
- Full-material prefix resident adapter: 10 conditions across WG32/WG64 and job counts 1/16/64/256/512.
- At count 512, the best shared timestamp was `20,760 ns` at WG32/templates=2 and `20,400 ns` at WG64/templates=4. The corresponding flat direct probes were `23,840 ns` and `23,560 ns`.
- At count 512, full-material prefix adapter timestamps were `66,480 ns` (WG32) and `74,800 ns` (WG64); this remains a negative GPU-time result versus flat/shared for this workload, despite exact parity.
- The compact shared input was `4,224 bytes` for one template and `65,536 bytes` for flat at count 512. This is layout evidence only and does not claim zero host transfer.

Raw evidence:

```text
path: .scratch/ri-026/order026_full_material_adapters.raw.log
sha256: fbc06f98b20c55dbd2cb4ef6a02304588e080e0b27b63b56d6acf190ee92f36c
ORDER026 dispatch lines: 60
shared resident-adapter lines: 40
prefix resident-adapter lines: 10
```

Verification:

- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 10 passed.
- `cargo test -p cosm-gpgpu-vulkan --test order024_addendum_hmac --no-run`: PASS.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- Physical exact KAT: PASS on RX 7600 XT through both new resident adapters.

No private CSE-Mail source, production key, production material, or production route was modified or used.
