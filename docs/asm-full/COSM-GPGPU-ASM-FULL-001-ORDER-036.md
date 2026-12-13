# COSM-GPGPU-ASM-FULL-001 — ORDER036

## Scope and baseline

Baseline: `cfff8b2f1cf9564286072c743e613b4ba61a82b3`.
Device: AMD Radeon RX 7600 XT / RADV NAVI33 (`gfx1102`).  This order used the
existing public genuine Mail-derived fixtures and the same eight-layer storage
buffer ABI for both candidates.  No protected material, production secret, or
production backend selection was changed.

## New implementation

`crates/cosm-gpgpu-vulkan/tests/order036_critical_path.rs` adds a physical
ORDER036 harness with two bounded scopes:

1. A single-CSE A/B between the existing monolithic shader and the
   `PERSISTENT_WORKGROUP` shader compiled from the same genuine chain source.
2. A tuned bounded-persistent concurrency sweep at counts 16, 64, 128, and
   256, with dispatch groups `count, count, count, 128` respectively.

The harness validates final bytes against the existing fixture oracle for both
directions and samples the real host `/proc/stat` aggregate CPU counter and
Linux DRM `gpu_busy_percent`.  These are coarse host/device activity
observations, not per-CU or per-core hardware counters.

## New physical results

The run completed 24 result records, all with exact parity and zero
intermediate device-copy bytes.

### Single-CSE A/B

GPU and end-to-end timestamps are nanoseconds.

| unit | direction | monolithic GPU/e2e | bounded-persistent GPU/e2e |
|---:|---|---:|---:|
| 1280 | encrypt | 10,460,240 / 11,779,810 | 11,328,320 / 11,641,520 |
| 1280 | decrypt | 11,874,840 / 12,192,387 | 11,982,880 / 12,320,097 |
| 4096 | encrypt | 52,263,560 / 53,037,538 | 53,192,920 / 54,446,971 |
| 4096 | decrypt | 33,751,720 / 34,071,728 | 36,154,920 / 36,527,268 |

The persistent candidate is not a single-CSE latency winner.  Its valid role
remains reducing repeated dispatches for independent records; it is not
selected as the default low-latency backend.

### Genuine concurrent CSE sweep

Throughput is end-to-end payload bytes per second.

| unit | count/groups | encrypt B/s | decrypt B/s |
|---:|---:|---:|---:|
| 1280 | 16/16 | 2,080,125 | 1,974,585 |
| 1280 | 64/64 | 8,350,935 | 7,920,455 |
| 1280 | 128/128 | 14,433,055 | 15,527,091 |
| 1280 | 256/128 | 13,088,959 | 13,247,475 |
| 4096 | 16/16 | 1,935,254 | 1,993,524 |
| 4096 | 64/64 | 7,827,016 | 7,776,566 |
| 4096 | 128/128 | 13,601,605 | 14,385,953 |
| 4096 | 256/128 | 13,251,696 | 12,892,051 |

Within this new range, the local throughput peak was at 128 concurrent
records/groups.  The decline at 256 records with 128 groups is evidence of a
resource or mapping knee, not a fixed global concurrency ceiling.  ORDER035
already measured larger batches under different dispatch widths; those results
remain preserved and were not repeated here.

## CPU/GPU activity observations

The sampler collected 2,018 samples over the 43.43 second physical run on a
16-logical-CPU host:

- DRM `gpu_busy_percent`: min 0%, median 2%, mean 25.921%, max 100%;
  497 samples were at least 50% and 446 were at least 90%.
- Aggregate `/proc/stat` CPU utilization: min 0.000%, median 8.824%, mean
  10.642%, max 87.097%; 21 samples were at least 50%.

These values show real GPU-busy intervals but do not establish active compute
units, lane occupancy, or per-core saturation.  The CPU value is aggregate
host utilization and is not a per-core utilization proof.

## Per-layer cost and serial path

The existing ORDER031 per-layer timestamp evidence was re-analysed without
rerunning it.  At count 1, the eight true layer operations form the sequential
chain.  The summed distinct-pipeline GPU path and largest primitive were:

| unit | direction | 8-layer summed GPU path | largest measured primitive |
|---:|---|---:|---:|
| 1280 | encrypt | 54,197,400 ns | ID39: 15,400,320 ns |
| 1280 | decrypt | 52,287,480 ns | ID164: 14,509,520 ns |
| 4096 | encrypt | 154,768,680 ns | ID39: 43,442,480 ns |
| 4096 | decrypt | 144,401,280 ns | ID164: 41,193,440 ns |

The fused monolithic and persistent shaders expose only one dispatch timestamp,
so their internal eight-layer critical path is not directly decomposed by this
run.  No algebraic reformulation or cryptographic dependency removal is
claimed.  The persistent loop removes repeated host dispatches for independent
records and keeps each record's true eight-layer order; it does not shorten
that order.

## Remaining bottlenecks and unavailable measurements

- The generic dependency-aware ready queue is still a candidate recorder, not
  a production multi-operation genuine-CSE GPU ABI.
- The local peak at 128 groups must be retested with per-device wave/register
  profiles before selecting a mapping.
- Active CUs, active wavefronts, active-lane ratio, VALU/SALU utilization,
  occupancy, VGPR/SGPR, spill, scratch, actual memory bandwidth, clock,
  per-layer fused timestamps, per-primitive fused timestamps, and exact
  hardware critical-path counters remain `UNKNOWN` or `NOT_RUN`.
- VVL and `spirv-val` remain unavailable; validation-layer A/B was not run.
- All 15 construction families and all 256 canonical IDs are not yet
  connected to this genuine eight-layer physical candidate.

The safe next target is per-layer instrumentation on the connected genuine ABI,
followed by hardware-counter collection and a paired mapping comparison.  No
runtime route is promoted on the basis of aggregate GPU busy percentage alone.

## Evidence

```text
.scratch/order036-critical-path.raw.log
SHA256 902214528526c3c80d251fa6f4667e4ec988c2cb69ecdf03894097a57dc26130

Existing per-layer source evidence re-analysed:
.scratch/order031-genuine-resident-1280-all.raw.log
.scratch/order031-genuine-resident-4096-absolute.raw.log
```
