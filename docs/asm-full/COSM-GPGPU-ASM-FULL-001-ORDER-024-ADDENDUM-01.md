# COSM-GPGPU-ASM-FULL-001 — ORDER 024-ADDENDUM-01

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `024-ADDENDUM-01`
STATUS: `PARTIAL`
Baseline: `74891702e46bf66488fd43731d8c170144422148`
Branch: `refine/ft04-shared-hmac-024-20261210`

## Scope and boundary

This addendum integrates and physically evaluates the public synthetic shared-HMAC candidate. It does not alter CSE-Mail, production routing, protected runtime behavior, private source, or production secrets. The physical probe uses host-visible buffers and isolated readback; it is not evidence that the resident production path has zero host transfer.

The material-precompute scope completed here is the prepared HMAC-SHA256 tail/template path and a GPU prefix-precompute candidate. Full all-layer CSE material precompute, all 256 canonical IDs on the physical GPU, and full native ASM coverage remain open.

## Implemented artifacts

- `experiments/resident-parallel/hmac_gpu_prefix.comp`: public synthetic GPU prefix-precompute candidate, WG32/WG64.
- `crates/cosm-gpgpu-vulkan/tests/order024_addendum_hmac.rs`: ignored physical Vulkan KAT and flat/shared/prefix measurement harness.
- Existing `hmac_prepared_tail.comp` and `hmac_shared_tail.comp` were exercised without changing the flat ABI.

The shared path uses `PATCH_FIRST=5`, `PATCH_COUNT=1`, retains the complete HMAC tail semantics, validates the non-patch words during host packing, and checks exact output order. It is only a public-fixture candidate; no production key or Mail material is routed through it.

## Physical result

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`
Driver/API: RADV, Vulkan `1.4.354`
GPU timestamp period: `10 ns`
Queue family: `0`

The test covered 60 dispatch configurations per run: flat (10), shared templates 1/2/4/8 (40), and GPU-prefix (10), for WG32/WG64 and counts 1/16/64/256/512. Three physical runs completed: 180 configurations, all exact readback KATs passed.

Median GPU timestamp, three runs, in nanoseconds:

| WG | count | flat | best shared (template count) | GPU prefix |
|---:|---:|---:|---:|---:|
| 32 | 1 | 19,840 | 20,560 (2) | 82,200 |
| 32 | 16 | 18,760 | 20,000 (1) | 69,040 |
| 32 | 64 | 20,000 | 19,960 (8) | 66,760 |
| 32 | 256 | 20,880 | 20,720 (4) | 67,400 |
| 32 | 512 | 23,440 | 20,920 (4) | 68,840 |
| 64 | 1 | 19,880 | 19,560 (2) | 144,120 |
| 64 | 16 | 19,840 | 20,000 (8) | 66,440 |
| 64 | 64 | 20,360 | 21,240 (1) | 77,480 |
| 64 | 256 | 20,800 | 20,720 (8) | 75,040 |
| 64 | 512 | 23,560 | 21,360 (2/4) | 75,880 |

Interpretation:

- Shared templates are a measured GPU win at batch 512 in both tested workgroup sizes and are near-flat at batch 256. At smaller counts, flat remains preferable in several conditions; no unconditional backend switch is justified by this sample.
- At count 512, the shared input is 4,224 bytes with one template versus 65,536 bytes flat: 93.5547% fewer input bytes. For 2/4/8 templates the reductions are 93.3594%/92.9688%/92.1875%.
- At count 512, median host packing was 1,258,600 ns flat WG32 versus 47,480 ns shared/template-1 WG32; WG64 was 1,239,975 ns versus 48,041 ns. These are packing measurements, not end-to-end latency or transfer measurements.
- GPU prefix preparation is exact but negative for this workload: it is approximately 2.9–7.4x slower than the best flat/shared timestamp in the three-run medians. It remains a retained research candidate, not the selected path.

The raw lines also include `submit_wait_ns`, `readback_ns`, `input_bytes`, and `output_bytes`. The three logs are preserved under `.scratch/ri-024-addendum/`:

| Evidence | SHA-256 |
|---|---|
| `hmac_physical_packtiming.raw.log` | `87b9533ec5bbc67e13c47696106e47b04fbb4eae45c1c995909bd0982e2e5c55` |
| `hmac_physical_packtiming_trial2.raw.log` | `08d3cc0759ccc159529b6a818731a992a09cacbd3e0c79c7398366305d2ddfc1` |
| `hmac_physical_packtiming_trial3.raw.log` | `1e44e19008fa7868a9f36ce87e1fe9b97f6b86ad5689cc5d72ab5424e4844c7e` |

## Verification

Passed:

- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 9 passed.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- `cargo test -p cosm-gpgpu-vulkan --test order024_addendum_hmac --no-run`: passed.
- `glslc -O -DWG_SIZE=32/64`: flat, shared, and prefix shaders compiled.
- Physical exact KAT: flat/shared/prefix, WG32/WG64, counts 1/16/64/256/512, all three runs passed.
- Independent fixture verifier: `STORAGE4096_REFERENCE_PARITY,PASS,manifest=8,counter_jobs=32,hmac_records=8`.
- Existing x86-64 ASM parity: `PASS: 1025 lengths, wrapping, zero length, both guards`.
- Current Mail catalog inventory: 256 canonical literals, min 0, max 255, no missing IDs in 0..255. This is inventory evidence only, not physical GPU coverage.

Shader artifact hashes:

```text
hmac_flat_wg32.spv       c3b886a57e7c95c713693435c115e49a9e24b156cd07322688959ef17df1d610
hmac_flat_wg64.spv       507718c33799bb6ca7abf0ec4f22bd1a79a014c587206e95a1df353d0f1eac63
hmac_shared_wg32.spv     23d32cc98557dbb02a71aed304c2512210b8c57ac02172c607a7f1aaee06d3a8
hmac_shared_wg64.spv     2b7731bcd939368c45e9c23296b2c82b50d88293a8c10f6a91ff6469d55c89e9
hmac_gpu_prefix_wg32.spv 43764fa31eaef679cd56dd422ff4453567bc0566af9a2762955fbedf70555b49
hmac_gpu_prefix_wg64.spv 789315678265ebaedaf41cb3133603237a1921fe0cf36479b8e4b5b5b4090270
```

Not available in this environment: `VK_LAYER_KHRONOS_validation` and `spirv-val`. The physical result is therefore a release-style Vulkan execution with exact readback KAT, not a VVL/SPIR-V-validator acceptance result. The target branch also has no `mail-reference` Cargo feature; that separate feature-gated command is not applicable to this baseline.

## Remaining work and stop reason

`PARTIAL / remaining_items`: full all-layer material precompute, genuine full-chain integration, all 256 canonical IDs with current Mail-oracle physical parity, full native ASM conversion/parity, VVL-on/off comparison, and production resident integration are not complete in this addendum.

The shared candidate is retained as an additive, public-fixture optimization. The flat ABI remains the fallback. Next safe action is to connect only the measured shared layout through the existing resident adapter after current Mail-derived per-layer metadata and independent parity are available; do not route production secrets or infer unsupported canonical coverage from the catalog inventory.
