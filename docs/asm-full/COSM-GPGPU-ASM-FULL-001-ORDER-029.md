# COSM-GPGPU-ASM-FULL-001 — ORDER 029

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `029`
STATUS: `PARTIAL`
Baseline local HEAD: `66b31b2`
Branch: `refine/ft04-shared-hmac-024-20261210`

## New implementation

- Extended the public-fixture Vulkan harness with reusable resident batch
  slots. Each slot owns a payload buffer, output buffer, descriptor set,
  timestamp query pair, fence, and command buffer; the eight-template material
  buffer is shared and remains resident across all batches and repeats.
- Added multi-batch serial-versus-pipelined AB measurement for double-buffer
  and triple-buffer configurations.
- Added physical queue-depth candidates from 1 through the active buffer
  count, alternating the two available compute queues for concurrent waves.
- Added WG32/WG64 candidate comparison and deterministic autotune reporting.
- Every serial and pipelined batch performs exact public-fixture readback KAT;
  no production material, private CSE-Mail source, key, route, backend policy,
  API authorization, firmware, or MMIO state was changed.

## New physical result

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`, queue family `1` with four
compute queues exposed by the driver. The fixture precomputed and kept eight
material templates resident (`template_bytes=1024`). Each batch used 128 jobs,
a 1,024-byte compact payload, and a 4,096-byte output.

The test executed 30 AB cases: WG32/WG64 × double/triple buffer × all valid
queue depths × three repetitions. Both serial and pipelined paths produced
exact expected output for every batch.

Mean pipeline/serial wall-clock ratios by configuration:

| Workgroup | Buffers | Queue depth | Mean serial | Mean pipeline | Pipeline/serial |
|---:|---:|---:|---:|---:|---:|
| 32 | 2 | 1 | 290,428 ns | 284,904 ns | 0.981 |
| 32 | 2 | 2 | 290,428 ns | 226,146 ns | 0.773 |
| 32 | 3 | 1 | 428,902 ns | 423,992 ns | 0.988 |
| 32 | 3 | 2 | 428,902 ns | 320,130 ns | 0.746 |
| 32 | 3 | 3 | 428,902 ns | 230,711 ns | 0.538 |
| 64 | 2 | 1 | 273,612 ns | 272,453 ns | 0.996 |
| 64 | 2 | 2 | 273,612 ns | 165,568 ns | 0.605 |
| 64 | 3 | 1 | 432,154 ns | 423,535 ns | 0.980 |
| 64 | 3 | 2 | 432,154 ns | 303,425 ns | 0.702 |
| 64 | 3 | 3 | 432,154 ns | 216,945 ns | 0.502 |

The best observed candidates in the finite autotune were:

- WG32 / double buffer: queue depth 2, `0.592` in the best repetition.
- WG32 / triple buffer: queue depth 3, `0.494` in the best repetition.
- WG64 / double buffer: queue depth 2, `0.586` in the best repetition.
- WG64 / triple buffer: queue depth 3, `0.394` in the best repetition.

The queue-depth-1 cases are the control path. The measurements include
submission and fence/readback wall time; GPU timestamps are reported
separately in the raw records. This does not establish a universal backend
switch or a production throughput guarantee.

## Raw evidence

```text
.scratch/ri-029-resident-multibatch.raw.log
sha256: 30c185639aca04cfad9e20ae9a1a332bacd0c03e51a795a4079258b115ccc7bf
```

No failed physical run occurred in this order. The ORDER 028 WG64 shader
selection failure remains preserved in its original raw log and report.

## Verification

- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 11 passed.
- `cargo check -p cosm-gpgpu-core --features std`: passed.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- `cargo test -p cosm-gpgpu-vulkan --test order024_addendum_hmac --no-run`:
  passed.
- Physical ignored KAT with `--nocapture`: passed, 30 AB records, zero output
  mismatches.
- `git diff --check`: passed.
- Targeted `rustfmt --check` reports only the two existing ORDER 027 formatting
  differences in the surrounding test; ORDER 029 additions are formatted.
- `spirv-val` and Vulkan Validation Layers remain unavailable; validation-layer
  acceptance is NOT_RUN.

## Remaining boundary

- This order validates eight public synthetic templates in one resident
  material buffer. It is not acceptance of the private/protected eight-chain
  CSE-Mail algorithm or all 256 canonical Mail IDs.
- Full-layer protected material precompute, genuine protected end-to-end chain
  integration, API P1/P2, full Native ASM, and BAREMETAL DMA/IOMMU handover
  remain unverified.
- The implementation is an ignored fixture harness extension; existing
  one-queue, flat/shared, and legacy fallback paths remain unchanged.
