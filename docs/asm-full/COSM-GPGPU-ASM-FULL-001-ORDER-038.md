# COSM-GPGPU-ASM-FULL-001 — ORDER038

## Scope and baseline

Baseline: `724f7bc3c7b2ea3f06b2df9205495433026c39c6`.
Device: AMD Radeon RX 7600 XT / RADV NAVI33 (`gfx1102`).  This order extends
the ORDER037 genuine backlog harness toward host/GPU overlap while preserving
the existing in-place eight-layer shader ABI.  No production route, protected
material, secret, cryptographic primitive, or backend-selection contract was
changed.

## New implementation

`run_async_ring` in
`crates/cosm-gpgpu-vulkan/tests/order032_fused_chain.rs` adds a finite
producer/consumer ring:

- A producer thread prepares genuine public-fixture batches while earlier GPU
  work is queued.
- Each ring slot has its own storage buffer, descriptor, command buffer, and
  timestamp query pool.
- A Vulkan timeline semaphore assigns monotonically increasing ownership
  values.  A slot is not rewritten until its value is waited, its output is
  read, and its next input is prepared.
- Readback occurs after the slot's signal while later slots remain queued;
  `overlap_readback_events` counts these cases.
- The shader remains in-place and uses host-visible coherent storage memory.
  Therefore this is asynchronous host map/read plus host write overlap, not a
  device-local staging/DMA implementation.  No intermediate device copy is
  introduced.
- Compatible command buffers are submitted in groups of `ring_depth / 2`
  (`submission_width`) to test submission-granularity effects without
  eliminating the overlap window.

The physical test covers 64 batches × 32 genuine records for both directions,
unit sizes 1280 and 4096, ring depths 2/4/8/16, and an additional ring-depth
32/64 sweep.  Fixture validation is performed after the timed execution
   phase and is reported separately.

## New physical results

The current grouped-submit implementation produced 24 records, all with
`parity=EXACT`, `timeline_final_value` matching the number of submissions, and
`overlap_readback_events=63`.  The best sustained compute-throughput values
were:

| unit | ring/submit width | direction | sustained compute | end-to-end |
|---:|---:|---|---:|---:|
| 1280 | 2/1 | decrypt | 2,042,245 B/s | 2,029,304 B/s |
| 4096 | 4/2 | encrypt | 2,221,528 B/s | 2,201,646 B/s |
| 4096 | 32/16 | decrypt | 2,192,090 B/s | 2,182,610 B/s |

GPU timestamp coverage ranged from 91.148% to 99.903%.  The smaller rings
mostly stayed above 98%; ring64 dropped to 91.148%/91.708% for 1280-byte
encrypt/decrypt.  Coverage is a timestamp interval ratio, not active-CU or
occupancy proof.

The first implementation, which submitted one command buffer per dispatch,
is preserved as negative evidence in a separate raw log.  It also achieved
exact parity and 63 overlap events per run, but its 4096-byte sustained rates
were approximately 2.08–2.27 MB/s.  Grouping submissions did not recover the
ORDER037 multi-dispatch command-buffer result, so submission count alone is
not the complete bottleneck.

## Host/device resource observations

The grouped-submit run collected 3,045 coarse samples:

- DRM `gpu_busy_percent`: minimum 0%, median 0%, mean 43.231%, maximum 100%;
  1,297 samples were at least 90%.
- Aggregate host CPU utilization: minimum 9.524%, median 32.143%, mean
  31.699%, maximum 81.928%; 12 samples were at least 50%.
- Logical CPU samples reported a mean of 4.842 active logical CPUs at the
  50%-busy threshold, median 5, maximum 14.

The ring32/64 extension collected 1,517 samples:

- GPU busy: median 1%, mean 48.072%, maximum 100%; 721 samples were at least
  90%.
- Aggregate CPU: median 7.229%, mean 11.577%, maximum 68.675%.
- Active logical CPUs: mean 1.636, median 1, maximum 14.

These samples include setup, retirement, readback, and inter-run idle time.
They do not prove physical compute-unit saturation or per-core saturation.

## Critical path and bottleneck evidence

The true eight-layer order inside each CSE record was preserved.  ORDER038 did
not claim an algebraic reformulation, ID39 encryption dependency reduction, or
ID164 decryption dependency reduction; existing ORDER031/036 critical-path
evidence remains authoritative.

The main new negative result is that host-visible in-place readback overlaps
later GPU submissions but can materially slow the GPU workload.  For example,
the grouped 4096-byte runs required roughly 3.73–3.91 seconds of summed GPU
timestamps for 2,048 records, while ORDER037's multi-dispatch command-buffer
path processed 1,024 records in roughly 0.195 seconds under its own timing
scope.  The workloads are not identical in batch count, so this is diagnostic
evidence rather than a speedup claim; it identifies coherent host-memory
access and command-buffer boundaries as a coupled bottleneck candidate.

The next safe optimization target is a separate device-local compute ring with
explicit host-visible staging buffers and measured H2D/compute/D2H intervals.
That candidate must be compared against this in-place path with exact parity;
it must not silently become a production ABI change.

## Unavailable measurements and remaining scope

Active compute units, active wavefronts, active-lane ratio, VALU/SALU use,
achieved occupancy, VGPR/SGPR, spill, scratch, actual memory bandwidth, GPU
clock, and hardware critical-path counters remain `UNKNOWN`.  VVL and
`spirv-val` remain unavailable.  All 256 canonical IDs and all 15 construction
families are not connected to this physical test path.  No native ASM or
mathematical serial-path reduction was accepted by this order.

## Evidence

```text
Previous one-dispatch-per-submit implementation:
.scratch/order038-async-ring.raw.log
SHA256 a7ead315eadad13b38ce87ae8f25589f2ad5013b62826be78112d6d94a466f20

Current grouped-submit implementation, ring 2/4/8/16:
.scratch/order038-async-ring-submit-batched.raw.log
SHA256 6bc17ab9fd238b2d4b4e82dc805825b3646622de68598a46a55d8968c91ccd59

Current grouped-submit implementation, ring 32/64:
.scratch/order038-large-ring.raw.log
SHA256 ee622ce44b6a158cc317b76e42e988cc0676eeda4e3f6930d36caaa7fbdd5af5

Current result counts:
ORDER038_ASYNC_RING 24
ORDER038_RESOURCE_SAMPLE 4562
parity=EXACT on all current result records
```

Status: `PARTIAL`.  Timeline-retired ring ownership, producer preparation,
overlapped host readback, grouped submission, and exact physical parity are
implemented.  Device-local staging, full hardware counters, all canonical
IDs/families, and true cryptographic serial-path reduction remain incomplete.
