# COSM-GPGPU-ASM-FULL-001 — ORDER039

Status: `PARTIAL`

ORDER039 adds a physical, test-only staged-memory path.  It does not change
the production Vulkan backend, the existing shader ABI, the Mail reference
authority, or any protected-secret route.

## Implementation

`run_staged_async_ring` was added to
`crates/cosm-gpgpu-vulkan/tests/order032_fused_chain.rs`.  Each bounded ring
slot now owns three separate allocations:

- a device-local storage buffer used by the verified in-place chain shader;
- a persistently mapped host-visible input staging buffer;
- a persistently mapped host-visible output staging buffer.

Each pre-recorded command buffer performs, on the same compute+transfer queue,

1. host-write to transfer-read visibility barrier;
2. H2D copy into the device-local compute buffer;
3. transfer-write to compute shader read/write barrier;
4. the existing genuine eight-layer dispatch;
5. compute shader write to transfer-read barrier;
6. D2H copy into output staging;
7. transfer-write to host-read visibility barrier.

Six GPU timestamps separate H2D, compute, and D2H.  A timeline semaphore owns
each slot until completion; the host cannot overwrite input staging or read
output staging before retirement.  Intermediate device copies remain zero.

The queue selector prefers a queue family with COMPUTE+TRANSFER and without
GRAPHICS.  The RX 7600 XT exposes queue family 1 with COMPUTE+TRANSFER and
`queueCount=4`, but no transfer-only family.  The harness records this as
`dedicated_transfer_queue_available=false` and does not claim a dedicated
transfer path.

`order039_staged_ring.rs` adds the ignored physical test and optional filters:

```text
COSM_ORDER039_UNIT_BYTES=1280|4096
COSM_ORDER039_RING_DEPTH=2|4|8|16
COSM_ORDER039_DIRECTION=0|1
```

The test also samples `/sys/class/drm/*/gpu_busy_percent` and `/proc/stat`.
Those samples are observational only and are not substituted for hardware
occupancy or ISA counters.

## Verification

```text
cargo test -p cosm-gpgpu-vulkan --test order039_staged_ring --no-run  PASS
git diff --check                                                  PASS
```

Physical conditions were genuine public fixtures, the existing tuned
`order035-genuine-tuned-persistent-wg32.spv`, 32 records per batch, 64 total
batches, dispatch groups 16, both ENCRYPT and DECRYPT, and ring depths 2/4/8/16.

Final queue-family-selected runs produced eight staged records for each unit
size, all with `parity=EXACT`:

| unit | direction | best ring | sustained compute B/s | E2E B/s | GPU timestamp coverage |
|---:|---|---:|---:|---:|---:|
| 1280 | ENCRYPT | 2 | 1,878,525.564 | 1,873,401.049 | 98.861% |
| 1280 | DECRYPT | 8 | 1,875,066.353 | 1,870,450.234 | 98.294% |
| 4096 | ENCRYPT | 4 | 2,203,202.471 | 2,195,829.158 | 98.764% |
| 4096 | DECRYPT | 4 | 2,195,974.121 | 2,188,892.198 | 98.768% |

The sweep demonstrates that ring depth is workload-dependent.  Increasing the
ring to 16 reduced E2E throughput for both unit sizes; no fixed maximum depth
was selected.

The resource-sampled 4096B ring=4 run reported 357 samples:

```text
gpu_busy_mean=45.165%, gpu_busy_max=100%
cpu_aggregate_mean=9.925%, cpu_aggregate_max=72.727%
active_core_max=13
```

The GPU mean includes startup, retirement, and both directions; it is not a
proof of sustained compute-unit saturation.  The timestamp coverage and raw
GPU busy samples show useful queue execution, while CPU aggregate utilization
remains far below host saturation.

## Evidence

```text
.scratch/order039-staged-queue1-1280-ring-sweep.raw.log
SHA256 414fffe7983eb44b1d5122b9f0dfd9f6c9b4e2a62e02eb3d8b5ea4c8168690b4
records: ORDER039_STAGED_ASYNC_RING=8, parity=EXACT lines=16

.scratch/order039-staged-queue1-4096-ring-sweep.raw.log
SHA256 e7cba53dd248acd5eca90efcffa773f57a3482a6cb257547ffc5bf3456d6f9cf
records: ORDER039_STAGED_ASYNC_RING=8, parity=EXACT lines=16

.scratch/order039-staged-resource-sample-4096-ring4.raw.log
SHA256 f14377bafd41d77917522294de37bb2b5d20bfdd45e475812c7a4cadeffb244f
records: ORDER039_STAGED_ASYNC_RING=2, parity=EXACT lines=4,
         ORDER039_RESOURCE_SAMPLE=357
```

## ORDER039 staged-memory continuation

`order039_memory_ab.rs` adds a same-condition physical A/B.  Both variants use
the same public genuine fixture, tuned WG32 shader, 32 records per batch, 64
batches, 16 dispatch groups, the same ring depth, and queue family 1.  The
only intended change is the storage allocation/transfer architecture.  All
four cases completed byte-exact readback parity:

| unit | direction | ring | host-visible compute sustained B/s | staged sustained B/s | staged delta | host-visible E2E B/s | staged E2E B/s |
|---:|---|---:|---:|---:|---:|---:|---:|
| 1280 | ENCRYPT | 2 | 1,917,744.908 | 1,883,086.508 | -1.81% | 1,910,838.408 | 1,879,163.267 |
| 1280 | DECRYPT | 2 | 1,900,030.425 | 1,884,606.147 | -0.81% | 1,895,900.822 | 1,880,681.473 |
| 4096 | ENCRYPT | 4 | 2,216,468.129 | 2,180,380.073 | -1.63% | 2,209,155.752 | 2,172,863.161 |
| 4096 | DECRYPT | 4 | 2,225,458.627 | 2,190,984.013 | -1.55% | 2,217,505.863 | 2,183,366.412 |

The staged architecture is therefore retained as an exact, bounded option but
is not selected as the faster path under this queue-1 workload.  Its new
physical evidence is negative for throughput selection, not a correctness
failure.  The A/B command must use the exact test filter
`order039_host_visible_vs_staged_ab`; broad `--ignored` discovery also finds
the nested legacy ORDER032 test module.

`order039_memory_bandwidth.rs` separately measured transfer timestamps without
CSE data.  With a 32 MiB buffer and four repetitions on queue family 1:

| path | summed GPU time | effective rate |
|---|---:|---:|
| host to device-local (H2D) | 18,920,760 ns | 7,093,675,306.912 B/s |
| device-local to device-local | 815,480 ns | 164,587,393,927.503 B/s |
| device-local to host (D2H) | 10,383,520 ns | 12,926,033,560.873 B/s |

The device exposed `16.0 GT/s PCIe x8` as both current and maximum link state.
These are effective copy rates, not raw PCIe counters.  ROCm SMI reported GPU
use 15%, VRAM allocation 93%, memory activity 1%, average bandwidth N/A/0,
and another process using 12,007,731,200 bytes of VRAM during the observation;
the shared-device condition is retained as a measurement qualifier and that
process was not interrupted.

## Exact dependency evidence for ID39 and ID164

The existing shader source, not a guessed catalog mapping, establishes the
connected chain as `[30, 220, 179, 164, 39, 123, 135, 169]`.  `main` executes
logical layers in ascending order for ENCRYPT and in reverse order for
DECRYPT.  Thus ID164 is the fourth logical layer and ID39 the fifth; their
relative execution order is ID164 then ID39 for ENCRYPT and ID39 then ID164
for DECRYPT.

- ID164 (`run_sha3_512_hkdf`) performs 16 ordered Feistel rounds.  Each round
  reads the current right half, runs the Keccak permutation over its input
  blocks, performs the HKDF expansion into the left half, then executes a
  buffer barrier and workgroup barrier before the half swap/next round.
- ID39 (`run_threefish_wideblock`) also performs 16 ordered rounds.  For each
  round lane 0 first folds all half-unit blocks through a sequential
  Threefish-512 state, then the lanes apply per-block output work, followed by
  a buffer/workgroup barrier and the next half swap.  The fold cannot be
  reordered as an exact optimization merely because its inputs are separate:
  each Threefish invocation consumes the prior nonlinear state.  No exact
  algebraic reformulation or critical-path shortening was proved in ORDER039.
- Across layers, the payload written by one primitive is the payload read by
  the next.  The source barriers are true intra-workgroup visibility/order
  constraints, while independent records and independent batches remain
  parallel.  Existing material words are already packed in the fixture; the
  source does not justify claiming additional secret-dependent material
  precomputation without changing the ABI or revalidating the oracle.

Per-primitive timestamps and a hardware critical-path counter were not added
in this continuation, so exact nanosecond costs for ID39/ID164 remain
`UNKNOWN`.  The safe optimization boundary remains cross-record/cross-batch
work supply and transfer overlap; no cryptographic dependency was removed.

## Remaining unknowns and bottlenecks

The following remain `UNKNOWN` in this order: active compute units, active
wavefronts, active lane ratio, VALU/SALU utilization, achieved occupancy,
VGPR/SGPR counts, spill/scratch, raw VRAM/PCIe transfer counters, GPU clock,
critical-path length, p50/p95/p99 latency, and per-primitive cost.  Effective
copy rates and PCIe link identity are now measured by the dedicated probe, but
they must not be reported as raw hardware bandwidth counters.  The
physical path also remains limited to the existing genuine eight-layer shader
and its current canonical construction; all 256 IDs and all 15 construction
families are not yet connected to this staged harness.

The staged path is not promoted based on this A/B.  The next target is a
counter-backed comparison with the existing distinct path, including host
retirement/readback cost, followed by a dependency-aware multi-queue or
multi-chain scheduler only where the device exposes a safe supported path.  No
transfer-only queue is available on the current RX 7600 XT, so introducing one
would be an unsupported claim.

## New evidence

```text
.scratch/order039-memory-ab-queue1.raw.log
SHA256 e23c283bad85b62c415f7c84e90ac54ee170ccbb40395d424fecaf90d17267c3

.scratch/order039-memory-bandwidth-queue1.raw.log
SHA256 d1da4d12ddbf9de9079511618f56609b1caab0e8e637307c6ac9ff68d517aa8c

.scratch/order039-rocm-smi-current.raw.log
```
