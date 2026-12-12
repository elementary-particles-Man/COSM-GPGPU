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

The current Vulkan recorder still uses the existing stage-bucket ABI and
global stage barriers.  The queue is therefore a verified scheduling
projection, not a production GPU ready-queue connection.  Connecting it
requires a new storage/synchronization contract and exact parity coverage;
no legacy or protected route was changed.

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
