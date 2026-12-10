# COSM-GPGPU-ASM-FULL-001 — ORDER 027

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `027`
STATUS: `PARTIAL`
Baseline local HEAD: `8098c1862cb9424469f3e5753482f042fee4979d`
Branch: `refine/ft04-shared-hmac-024-20261210`

## New implementation

- Added `SharedHmacSplitDispatch` in `crates/cosm-gpgpu-core/src/shared_hmac.rs`.
  - Keeps immutable 32-word HMAC templates separate from compact per-job payloads.
  - Payload layout is `[template_index, patch_words...]`; the host builder checks
    the complete non-patch shape, template index, job count, output size, and
    independent template/payload capacity limits.
  - The existing packed two-buffer `SharedHmacDispatch` remains unchanged as a
    compatibility path.
- Added `resident_chain::record_shared_hmac_split` in
  `crates/cosm-gpgpu-vulkan/src/resident_chain.rs`.
  - Binding 0 is templates, binding 1 is payload, binding 2 is disjoint output.
  - The recorder only binds caller-owned resources, pushes the checked four-word
    ABI, and records one dispatch. It does not allocate, submit, wait, fallback,
    admit production material, or change scrub ownership.
- Added the public-fixture shader
  `experiments/resident-parallel/hmac_shared_split.comp`.
  - It reuses the inner-state register array for the outer HMAC midstate instead
    of retaining a second `outer[8]` local array.
  - The shader remains a candidate only; no private CSE-Mail source, key, context,
    production material, or production route is used.
- Extended the physical harness with a three-binding layout, corrected the
  descriptor-count/push-constant ABI defect found by the first physical probe,
  and added warmed AB measurement between the preserved `outer[8]` baseline and
  the register-reuse candidate.

## New physical results

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`, queue family `0`.

- Corrected split ABI: WG32/WG64 × counts `1/16/64/256/512` × templates
  `1/2/4/8` = 40 exact public-fixture KATs. All passed.
- Warmed AB: the preserved baseline and register-reuse candidate were both
  executed for the same 40 conditions, with exact output parity for all 80
  observations.
- Warmed count-512 GPU timestamp means over eight template/workgroup cases:
  - baseline `split_outer`: `11,510 ns` (min `11,240`, max `11,840`)
  - candidate `split`: `11,320 ns` (min `11,200`, max `11,640`)
  - observed difference: approximately `1.7%`, one warmed run only; not a
    sufficient basis for a universal backend switch.
- Warmed count-256 means were `11,375 ns` baseline and `11,280 ns` candidate
  (approximately `0.8%`).
- The split layout at count 512 uses `4,224/4,352/4,608/5,120` input bytes for
  1/2/4/8 templates respectively, versus `65,536` bytes for the flat full-tail
  layout. This is layout/residency evidence, not a claim that the isolated
  host-visible fixture harness has zero transfer.
- A cold, un-warmed run appeared to show a roughly 37% candidate improvement;
  the second run removed that difference. It is retained as negative evidence
  of a first-dispatch/JIT confound and is not used as an optimization claim.
- A separate `glslc -O` candidate passed all 80 exact KAT observations but was
  not selected: its count-512 means were `35,115 ns` baseline and `35,145 ns`
  candidate in that run, and its SPIR-V was larger.

Raw evidence:

```text
.scratch/ri-027/order027_split_material_payload_abi_fix.raw.log
.scratch/ri-027/order027_split_material_payload_warm_ab.raw.log
  sha256: 5441f75b3b3f1854630d577287ca4fccf7f159e4c50bb5ce0d9ed20f5ac6803a
.scratch/ri-027/order027_split_material_payload_opt_ab_abs.raw.log
  sha256: 1b520724343b7d040f87bb0d8bd9e0743c1ac4f595f69179de14e7a89e95fbca
```

Shader artifacts used for the warmed AB:

```text
source sha256: c800525fd66eb0463a385b51dca019b601679a08249280bdd251b21830f8d851
candidate WG32 sha256: 24263c1074e22686ca70c3adea02ba89951b979e0764687f0f994e09525b0372
candidate WG64 sha256: ce5dd2f32fe3eba2b4b09524749856e1fde1c5f2d837722167c2133ed5403093
baseline WG32 sha256: 26c2ad248ac64dadb4dd35a0670e8792a0490bfb11ed6862929d7571b329b4f7
baseline WG64 sha256: 7ee98326fc307baa7f5bbd182000bfa546fc24ca6e0594c2ff9b10e4ba1769c1
```

## Verification

- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 11 passed.
- `cargo check -p cosm-gpgpu-core --no-default-features`: passed.
- `cargo check -p cosm-gpgpu-core --features std`: passed.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- `cargo test -p cosm-gpgpu-vulkan --test order024_addendum_hmac --no-run`: passed.
- `git diff --check`: passed.
- Existing x86-64 ASM parity also passed independently for 1,025 lengths,
  zero length, wrapping, and guards; no new ASM source was claimed by this order.
- `spirv-val` and Vulkan Validation Layers remain unavailable in this
  environment; validation-layer acceptance is NOT_RUN.

## Remaining blockers and scope boundary

- All 256 current Mail canonical IDs still lack accepted physical GPU parity;
  catalog inventory is not implementation or oracle evidence.
- Full all-layer CSE material precompute and genuine protected Mail chain
  integration remain open. This order only advances a public synthetic HMAC
  material/payload candidate.
- API P1/P2 protected backend connection is not complete. The new recorder is
  an additive resident candidate, not a `CseAccelerator` implementation and not
  an authorization boundary.
- Full CPU/GPU native ASM coverage and BAREMETAL firmware/DMA/IOMMU handover
  remain blocked by the absent verified end-to-end ownership/reset path. No
  unsafe MMIO or firmware mutation was attempted.
- The flat/shared legacy paths remain the rollback/fallback routes. The measured
  near-neutral result does not justify changing backend selection policy.

No CSE-Mail repository, private source, key material, production material, or
production route was modified.
