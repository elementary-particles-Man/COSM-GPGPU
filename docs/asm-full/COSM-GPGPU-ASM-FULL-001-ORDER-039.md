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

## A/B interpretation

The prior ORDER038 path uses host-visible compute buffers and no device-local
H2D/D2H staging.  Under the same nominal fixture dimensions and ring=2, the
new path measured higher E2E throughput for 1280B ENCRYPT and 4096B ENCRYPT,
but lower values for the corresponding DECRYPT runs.  The queue-family choice
also changed from the earlier first-compute-family selection to the preferred
compute+transfer family, so these observations are not a clean causal A/B and
are not treated as a universal speedup claim.  The staged path is retained as
an available memory architecture and must be selected by measured workload and
direction.

## Remaining unknowns and bottlenecks

The following remain `UNKNOWN` in this order: active compute units, active
wavefronts, active lane ratio, VALU/SALU utilization, achieved occupancy,
VGPR/SGPR counts, spill/scratch, actual VRAM/PCIe bandwidth, GPU clock,
critical-path length, p50/p95/p99 latency, and per-primitive cost.  The
physical path also remains limited to the existing genuine eight-layer shader
and its current canonical construction; all 256 IDs and all 15 construction
families are not yet connected to this staged harness.

The next optimization target is a counter-backed comparison of the staged
path with the existing distinct path, including host retirement/readback cost,
then a dependency-aware multi-queue or multi-chain scheduler only where the
device exposes a safe supported path.  No transfer-only queue is available on
the current RX 7600 XT, so introducing one would be an unsupported claim.
