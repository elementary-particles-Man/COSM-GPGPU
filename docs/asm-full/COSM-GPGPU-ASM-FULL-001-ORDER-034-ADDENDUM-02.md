# COSM-GPGPU-ASM-FULL-001 — ORDER034-ADDENDUM-02

## Scope and baseline

The actual baseline HEAD was `6b560eb4d781fed4d825a5a13e861bdf1d790112`.
This addendum preserves the ORDER033 shader, legacy ABI, mail reference
authority, protection boundary, 256-algorithm/8-layer semantics, and the
validated 256 MiB resident-capacity contract.

## New implementation

`crates/cosm-gpgpu-core/src/resident_chain.rs` now exposes a deterministic
`ReadyQueue` projection for heterogeneous chains.  Each unit starts at its
direction-appropriate first layer; completing one item unlocks only that
unit's successor.  Duplicate, stale, and out-of-order completion are
rejected.  This proves the dependency rule needed for cross-chain
interleaving without changing algorithm selection or chain semantics.

The existing `record` path still uses the stage-bucket ABI and global stage
barriers.  A separate `prepare_ready`/`record_ready` candidate now consumes
the same four-word push-constant ABI, emits one ready operation at a time,
and limits compute barriers to the affected state ranges.  It is an explicit
candidate API, not a default runtime route; legacy `record` and protected
execution remain unchanged.

`crates/cosm-gpgpu-vulkan/tests/order034_saturation.rs` adds a physical
saturation sweep using the already verified ORDER033 monolithic shader and
public genuine fixtures.  It repeats the verified 512-record fixture only to
vary independent batch width.  No production secret or protected material
is routed.

## New physical result

The physical device was AMD Radeon RX 7600 XT / RADV NAVI33 (`gfx1102`).  The
correct filtered run completed 16 new cases: 8 batch widths × 2 directions,
all with exact byte parity and zero intermediate device-copy bytes.

| unit bytes | count | packed bytes | encrypt GPU/e2e ns | encrypt B/s | decrypt GPU/e2e ns | decrypt B/s |
|---:|---:|---:|---:|---:|---:|---:|
| 1280 | 1024 | 24,363,024 | 93,004,840 / 93,585,795 | 14,093,029.997 | 88,858,920 / 89,286,988 | 14,750,573.156 |
| 1280 | 2048 | 48,726,032 | 150,004,440 / 150,439,322 | 17,475,749.384 | 150,122,200 / 150,581,550 | 17,462,040.924 |
| 1280 | 4096 | 97,452,048 | 246,834,360 / 247,305,244 | 21,240,478.838 | 250,259,800 / 250,836,415 | 20,949,749.021 |
| 1280 | 8192 | 194,904,080 | 444,662,560 / 445,172,087 | 23,581,387.198 | 444,103,040 / 444,575,192 | 23,611,097.100 |
| 4096 | 1024 | 70,500,368 | 207,621,320 / 208,166,232 | 20,201,701.829 | 207,814,760 / 208,253,175 | 20,182,897.500 |
| 4096 | 2048 | 141,000,720 | 356,133,080 / 356,790,150 | 23,554,700.395 | 356,257,080 / 356,683,399 | 23,546,501.869 |
| 4096 | 3072 | 211,501,072 | 499,307,720 / 500,080,210 | 25,200,715.903 | 501,648,320 / 502,081,629 | 25,083,133.937 |
| 4096 | 3584 | 246,751,248 | 567,564,840 / 568,250,868 | 25,864,998.966 | 571,693,840 / 572,223,539 | 25,678,191.670 |

The increasing throughput is batch-overhead amortization evidence, not proof
of maximum GPU saturation.  Counts 1280/16384 and 4096/4096 were not run:
their packed sizes would be 389,808,144 and 282,001,424 bytes respectively,
above the validated 256 MiB resident limit.

## Resource observations and unavailable counters

The 250 ms `rocm-smi` sampler collected 155 samples during the sweep:

- sampled GPU busy: 1–100%, mean 12.82%; this is coarse time-window data and
  is not an active-CU or per-kernel utilization measurement;
- sampled GPU SCLK: 599–2149 MHz, mean 941.7 MHz;
- VRAM allocation: 19%; read/write activity: 0–21%, mean 1.41%;
- memory activity was `N/A` and average memory bandwidth was `0` in the
  sampler output.

Active compute units, active wavefronts, active-lane ratio, VALU/SALU
utilization, occupancy, CPU-core utilization, VGPR/SGPR, spill, scratch,
per-layer timestamps, and per-primitive timestamps remain `UNKNOWN` or
`NOT_RUN`.  The existing harness reports one fused GPU timestamp per unit,
not a layer decomposition.

No physical critical-path reduction has been claimed.  The eight layers of
each CSE remain true serial dependencies.  The remaining avoidable runtime
serialization is the Vulkan stage-wide dispatch/barrier path; the new queue
identifies its replacement boundary but is not wired into that ABI yet.

## Verification and evidence

- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 17 passed,
  0 failed.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored, 0 failed.
- ORDER031, ORDER032, and ORDER034 test binaries: compiled successfully.
- Exact parity: 16/16 new physical cases.
- Host upload bytes equalled the packed allocation; intermediate device-copy
  bytes were zero in every new case.
- Relay diagnostic remained externally blocked with authenticated HTTP 502;
  local implementation and physical verification were independent of it.

Raw evidence:

```text
.scratch/order034-saturation-4096.raw.log
SHA256 340ac80788e515623e829a0e2e504b4f6703fecc75f2246801b34a9ab985ddb7

.scratch/order034-rocm-smi-sweep-4096.raw.log
SHA256 5c1cfc1441f77976aca84625033cc01b397f854fc4b8ecc1d32152e4d406d481
```

No API P1/P2 production connection, bare-metal DMA/IOMMU handover, native64
integration, or secret route was changed.  The next physical target is a
new, independently verified ready-queue-capable GPU ABI/recorder path, with
per-layer timestamps and active hardware counters before any route selection.

## Continuation: ready-window recorder and physical rejection

The Core scheduler now supports a bounded active window and precomputes the
reverse index-table position for every `(step, unit)` pair.  The Vulkan
candidate validates all bindings before recording, preserves the legacy
fallback, and uses range-scoped compute barriers for source and destination
state.  Core regression is now 20 passed, 0 failed.

The new physical test used the public synthetic `resident_stage` shader with
32 heterogeneous chains, active windows `2, 4, 8, 16, 32`, and WG32/WG64.
All 10 cases produced exact reference parity and zero intermediate host
transfer.  It is a new candidate measurement, not a repeat of ORDER030.

| WG | window | dispatches | GPU ns | e2e ns | units/s |
|---:|---:|---:|---:|---:|---:|
| 32 | 2 | 256 | 1,133,520 | 2,019,157 | 28,230 |
| 32 | 4 | 256 | 1,147,520 | 1,647,437 | 27,886 |
| 32 | 8 | 256 | 1,155,800 | 1,597,321 | 27,686 |
| 32 | 16 | 256 | 1,158,200 | 1,577,655 | 27,629 |
| 32 | 32 | 256 | 1,159,240 | 1,601,690 | 27,604 |
| 64 | 2 | 256 | 1,153,800 | 1,778,894 | 27,734 |
| 64 | 4 | 256 | 1,160,360 | 1,615,426 | 27,577 |
| 64 | 8 | 256 | 1,164,920 | 1,654,199 | 27,469 |
| 64 | 16 | 256 | 1,169,720 | 1,589,176 | 27,356 |
| 64 | 32 | 256 | 1,170,880 | 1,609,705 | 27,329 |

The candidate is negative for performance selection: the single-operation
schedule emits 256 dispatches versus 64 in the preserved ORDER030 stage
schedule.  The prior best ORDER030 physical result was 336,581 units/s
(from the preserved log, not rerun); the new candidate peaks at 28,230
units/s.  This identifies dispatch and synchronization granularity as the
current bottleneck.  The candidate is retained as exact-parity evidence and
is not selected for production.

VVL runtime validation was `NOT_RUN`: the host exposes no
`VK_LAYER_KHRONOS_validation`, and `spirv-val` is unavailable.  The host
does expose Vulkan 1.4.309 and the physical RADV device, but this does not
substitute for validation-layer evidence.  Active CU, wavefront, occupancy,
VALU/SALU, register, spill/scratch, CPU-core, and per-layer counters remain
`UNKNOWN` for this candidate.

```text
.scratch/order034-ready-interleaved.raw.log
SHA256 bfd6a416f3e33bc9b449b456e828a3e1c6a77347d85818bc1d5805b5636d2b7a

prior ORDER030 evidence:
.scratch/ri-030-genuine-chain-readback-fixed.raw.log
SHA256 8795efe3ad9e2e60a2df5d583810bdff3bd6f2292f9c6479bea48cbb41db0b99
```
