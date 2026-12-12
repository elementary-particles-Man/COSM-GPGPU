# COSM-GPGPU-ASM-FULL-001 — ORDER035

## Scope and actual baseline

The actual local baseline at the start of ORDER035 was
`0e9aade290f48101aead9b2a187963bc98c61eca`.  Existing ORDER034 ready-queue
and range-scoped recorder work remains preserved.  This order adds a bounded
persistent genuine-CSE candidate and its physical sweep; it does not change
the production backend selection, protected execution route, mail reference
authority, 256-algorithm/8-layer semantics, or the validated 256 MiB resident
capacity contract.

## New implementation

The two genuine public-fixture shaders now have an opt-in
`PERSISTENT_WORKGROUP` variant:

- `cse_genuine_chain8_resident.comp`
- `cse_genuine_chain8_threefish_tuned.comp`

The variant performs a finite workgroup-stride loop.  Each workgroup processes
multiple independent CSE records, scrubs its shared state, and executes a
workgroup barrier before taking the next record.  Dispatch width is bounded by
the host and never relies on cross-workgroup spin-waiting, an unbounded loop, or
an intermediate host transfer.  The default shader path remains unchanged.

`order032_fused_chain.rs` now accepts the test-only
`COSM_ORDER035_DISPATCH_GROUPS` override and reports the selected dispatch
width.  `order035_persistent.rs` covers the base/tuned candidate and the
steady-state sweep using the existing genuine Mail-derived public fixtures.
The candidate is intentionally test-only; no production route is selected.

The dependency-aware bounded ready scheduler and candidate recorder from
ORDER034 remain available at this baseline.  They are not silently presented
as a completed production ready-queue integration here.

## New physical results

Device: AMD Radeon RX 7600 XT / RADV NAVI33 (`gfx1102`).  The tuned WG32
bounded-persistent steady-state run completed 32 cases:

- 1280B: counts 1024, 2048, 4096, 8192; dispatch groups 256 and 512; both
  directions.
- 4096B: counts 1024, 2048, 3072, 3584; dispatch groups 512 and 1024; both
  directions.

All 32 cases reported `parity=EXACT`; intermediate device-copy bytes were
zero.  Best end-to-end throughput in this sweep was:

| unit | count | dispatch groups | direction | end-to-end ns | payload B/s |
|---:|---:|---:|---|---:|---:|
| 1280 | 1024 | 512 | encrypt | 64,221,320 | 20,540,813.646 |
| 1280 | 1024 | 512 | decrypt | 65,598,305 | 20,119,360.464 |
| 1280 | 2048 | 512 | encrypt | 134,843,815 | 19,546,222.001 |
| 1280 | 2048 | 512 | decrypt | 136,163,240 | 19,325,209.998 |
| 1280 | 4096 | 512 | encrypt | 268,441,688 | 19,563,770.545 |
| 1280 | 4096 | 512 | decrypt | 267,452,524 | 19,638,540.696 |
| 1280 | 8192 | 512 | encrypt | 526,916,394 | 19,918,058.658 |
| 1280 | 8192 | 512 | decrypt | 535,818,347 | 19,586,610.327 |
| 4096 | 1024 | 1024 | encrypt | 169,282,992 | 24,887,935.270 |
| 4096 | 1024 | 1024 | decrypt | 164,736,742 | 25,522,454.359 |
| 4096 | 2048 | 1024 | encrypt | 332,624,500 | 25,276,298.613 |
| 4096 | 2048 | 1024 | decrypt | 321,578,464 | 26,120,952.293 |
| 4096 | 3072 | 1024 | encrypt | 495,107,311 | 25,450,818.190 |
| 4096 | 3072 | 1024 | decrypt | 489,241,851 | 25,742,063.173 |
| 4096 | 3584 | 1024 | encrypt | 568,954,158 | 25,832,503.342 |
| 4096 | 3584 | 1024 | decrypt | 555,352,006 | 26,455,284.817 |

The broader 16–512 active-workgroup sweep also completed 48 exact-parity
cases for base persistent WG32/WG64.  The tuned 128/256/512 candidate sweep
completed 24 exact-parity cases.  These are physical candidate measurements,
not an acceptance claim that all GPU resources are saturated.

The tuned persistent candidate's best observed end-to-end values in the
count-512 comparison were 20.389 MB/s (1280B encrypt), 21.647 MB/s (1280B
decrypt), 21.405 MB/s (4096B encrypt), and 21.947 MB/s (4096B decrypt).
Compared with the preserved ORDER033 tuned count-512 values, the corresponding
end-to-end reductions were approximately 39.6%, 41.8%, 30.8%, and 33.2%.
That comparison is historical evidence from preserved logs, not a paired
same-process A/B run.

## Negative evidence and bottleneck

The initial active-workgroup value of 1 was started once and exceeded the
bounded 60-second observation window; it was stopped.  The low-width route was
not mechanically repeated.  The successful sweep shows that reducing dispatch
groups is not monotonic: the 4096B steady-state cases favored 1024 groups,
while the 1280B cases favored 512 groups in the tested range.  The next
physical bottleneck is therefore dispatch/resource mapping and memory/clock
behavior, not a justified fixed dispatch width.

The persistent loop removes repeated host-side dispatches for independent
records, but it does not shorten the eight true intra-CSE layer dependencies.
The generic ready-item candidate still requires a production-compatible
multi-operation GPU ABI before it can replace the existing stage-bucket path.
No cross-chain work stealing, all-256 production route, CPU-core saturation,
or serial-path proof is claimed by these measurements.

## Measurement limits

The harness reports one fused GPU timestamp per record group.  The following
remain `UNKNOWN` or `NOT_RUN` for this order: active compute units, active
wavefronts, active-lane ratio, VALU/SALU utilization, occupancy, VGPR/SGPR,
spill, scratch, actual memory bandwidth, CPU-core utilization, per-layer
timestamps, per-primitive timestamps, and hardware counter-derived critical
path length.  Vulkan Validation Layers and `spirv-val` were unavailable on the
host, so VVL/SPIR-V validation is `NOT_RUN`.

## Evidence

```text
.scratch/order035-tuned-steady.raw.log
SHA256 5f09486d08cbdac80cc5e951fad32c3430bf90a5cb31af46f5441171e9e721b5

.scratch/order035-persistent-16plus.raw.log
SHA256 dfdb3f6091612114374997e4ac408c3bbaa7d823066bae443f44222963891fb5

.scratch/order035-tuned-persistent.raw.log
SHA256 ea1493e9f1699881a0e065d673c92c81ac278b7710915b886ea5a83db60cac09

.scratch/order035-persistent.raw.log
SHA256 98559f6952a771ac3373a528781f54e7337af7c818a5ed14e4a24d76a14b1623
```

No CSE-Mail private source, production secret, protected material, API P1/P2
route, or bare-metal DMA/IOMMU handover was changed.  The next safe target is
to add per-layer instrumentation and hardware-counter collection, then run a
paired candidate comparison under identical conditions before considering any
runtime selection.
