# COSM-GPGPU-ASM-FULL-001 — ORDER037

## Scope and baseline

Baseline: `302d8b504e61f6fea18f05cf2e28d6bea40c705e`.
Device: AMD Radeon RX 7600 XT / RADV NAVI33 (`gfx1102`).  This order targets
the observed resource-starvation condition with the existing public genuine
Mail-derived fixtures and the existing eight-layer CSE shader ABI.  No
protected material, production secret, production route, or backend-selection
contract was changed.

## New implementation

`crates/cosm-gpgpu-vulkan/tests/order032_fused_chain.rs` now exposes the
test-only `run_continuous_backlog` harness.  It creates one Vulkan device,
pipeline, descriptor set per independent batch, storage buffer per batch, and
one pre-recorded primary command buffer.  The command buffer records all
independent batch dispatches and timestamp pairs before submission; there is no
per-batch fence, host readback, or intermediate device copy.  The same command
buffer is submitted once cold and once after restoring its inputs, allowing the
command-buffer reuse path to be measured.

`crates/cosm-gpgpu-vulkan/tests/order037_continuous.rs` runs genuine 1280-byte
and 4096-byte fixtures at batch counts 1, 2, 4, 8, 16, and 32, with 32 records
per batch and 16 dispatch groups, for both encryption and decryption.  It also
samples the host aggregate `/proc/stat` CPU counter and the Linux DRM
`gpu_busy_percent` value while the physical run is in progress.  These are
coarse activity observations and are not per-CU hardware counters.

## New physical results

The physical run completed 48 `ORDER037_CONTINUOUS` records (COLD and
`STEADY_REUSED_COMMAND` for 12 configurations and two directions).  Every
record had `parity=EXACT`; all records reported
`intermediate_device_copy_bytes=0`.

For the steady reused-command phase, the best measured GPU-timestamp payload
throughput in this sweep was:

| unit | batch count | direction | GPU payload throughput | end-to-end throughput |
|---:|---:|---|---:|---:|
| 1280 | 16 | decrypt | 21,017,200 B/s | 6,975,553 B/s |
| 4096 | 32 | encrypt | 21,379,893 B/s | 7,552,335 B/s |
| 4096 | 32 | decrypt | 21,462,127 B/s | 9,536,183 B/s |

The 4096-byte decrypt steady run at batch 32 processed 1,024 genuine records;
its GPU span was 195,428,160ns and its inter-dispatch gap was 2,000ns.  The
corresponding encrypt run had a 196,179,840ns GPU span and a 2,240ns gap.  The
maximum inter-dispatch gap observed across the full sweep was 2,240ns.  This
is evidence that the recorded backlog itself does not suffer a material
per-batch host submission gap; it is not evidence of full CU occupancy.

## Resource and timeline observations

The sampler collected 2,060 samples over the 107.02-second physical run:

- DRM `gpu_busy_percent`: minimum 0%, median 4%, mean 8.364%, maximum 100%;
  105 samples were at least 50% and 54 were at least 90%.
- Aggregate `/proc/stat` CPU utilization: minimum 0%, median 35.294%, mean
  44.558%, maximum 100%; 805 samples were at least 50%.

The lower run-wide GPU mean includes setup and large host-visible readbacks;
it is not a steady-state device-utilization measurement.  The timeline does
show that queue submission is small relative to GPU execution and that the
GPU batch span is approximately the fence completion interval.  For large
batches, host readback is the dominant end-to-end cost: for example, steady
4096-byte batch-32 encryption spent 358,712,707ns reading back after a
196,179,840ns GPU span.  The CPU sampler also rises during these readbacks.

## Serial path and starvation findings

- The new path removes per-batch host submission/fence/readback boundaries and
  reuses a recorded command buffer.  This closes the tested host-dispatch gap
  between independent batches; it does not remove the true eight-layer order
  inside each CSE record.
- No busy-wait, dummy work, unbounded persistent kernel, or arbitrary global
  concurrency ceiling was introduced.
- The current harness waits for the complete backlog before reading all output
  buffers.  Asynchronous readback/next-backlog preparation is therefore still
  unimplemented and is the next host/device overlap target.
- Per-layer and per-primitive timestamps were not added to this continuous
  path, so ORDER031/036 dependency evidence remains the applicable existing
  critical-path evidence.  No algebraic reformulation or cryptographic
  dependency removal is claimed by ORDER037.

## Remaining measurements and scope

The following remain `UNKNOWN` or `NOT_RUN`: active compute units, active
wavefronts, active-lane ratio, VALU/SALU utilization, achieved occupancy,
VGPR/SGPR counts, spills, scratch, actual memory bandwidth, GPU clock,
per-layer/per-primitive continuous timestamps, and physical critical-path
counters.  VVL and `spirv-val` remain unavailable.  The connected physical
fixture is not yet the all-256-ID/all-15-family production ABI sweep.

The immediate next optimization target is a bounded asynchronous staging path
that overlaps verified readback and input preparation with independent GPU
backlog execution, followed by hardware-counter-backed mapping comparisons.
The existing monolithic, partial-fusion, distinct, and persistent candidates
remain preserved; this result does not promote a backend based on aggregate
`gpu_busy_percent` alone.

## Evidence

```text
.scratch/order037-continuous.raw.log
SHA256 7bbfdd8cb8eb337b02195ae238b625cb809f35a0f3bcd7c104d81d5c6c61cf9c

Physical result counts:
ORDER037_CONTINUOUS 48
parity=EXACT 72 (48 continuous records plus 24 batch-end records)
ORDER037_RESOURCE_SAMPLE 2060
```

Status: `PARTIAL`.  The genuine continuous backlog and command-buffer reuse
path is implemented and physically parity-validated, but true asynchronous
CPU/GPU overlap, hardware utilization counters, full canonical-ID/family
coverage, and production-path integration remain incomplete.
