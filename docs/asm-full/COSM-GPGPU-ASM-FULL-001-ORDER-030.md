# COSM-GPGPU-ASM-FULL-001 — ORDER 030

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `030`
STATUS: `PARTIAL`
Baseline local HEAD: `fdd97f9`
Branch: `refine/ft04-shared-hmac-024-20261210`

## New implementation

- Added the public synthetic `resident_stage.comp` kernel with the existing
  four-word resident-chain push ABI. It consumes an immutable plan/index/
  material table and ping-pongs per-unit state between two caller-owned
  storage buffers.
- Connected the ignored physical harness to
  `resident_chain::record`, including all eight stages, heterogeneous
  canonical-ID buckets, seven compute barriers, and per-stage descriptor sets.
- Added resident-chain slot reuse with persistent state buffers, descriptor
  sets, query pool, fence, and command buffer. The initial state is reset only
  before a new batch; no host transfer occurs between the eight GPU stages.
- Added steady-state serial/pipelined AB over eight batches, double/triple
  buffer candidates, queue depth candidates, WG32/WG64 wave candidates, exact
  readback KATs, and logical state-traffic accounting.
- No protected CSE-Mail material, private source, production route, backend
  selection, firmware, MMIO, or DMA/IOMMU ownership was changed.

## New physical result

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`, queue family `1` with four
compute queues exposed by the driver.

The physical fixture used 32 heterogeneous units, eight distinct canonical
material entries, eight resident stages, and 64 dispatch buckets (8 stages ×
8 canonical buckets). Each measured candidate ran eight steady-state batches
and three repetitions. All 30 serial/pipelined AB cases passed exact output
comparison.

The run used 2,320 bytes of immutable plan/index/material data, 1,024 bytes of
state per slot, and 131,072 bytes of logical state traffic for the eight-batch
eight-stage measurement. Mean results:

| WG | Buffers | Queue depth | Mean serial | Mean pipeline | Pipeline/serial | Mean units/s |
|---:|---:|---:|---:|---:|---:|---:|
| 32 | 2 | 1 | 1,388,277 ns | 1,391,195 ns | 1.002 | 184,039 |
| 32 | 2 | 2 | 1,417,508 ns | 915,628 ns | 0.646 | 281,542 |
| 32 | 3 | 1 | 1,399,053 ns | 1,410,555 ns | 1.008 | 181,525 |
| 32 | 3 | 2 | 1,426,131 ns | 883,598 ns | 0.619 | 289,912 |
| 32 | 3 | 3 | 1,406,648 ns | 809,829 ns | 0.575 | 317,654 |
| 64 | 2 | 1 | 1,382,652 ns | 1,399,517 ns | 1.012 | 182,936 |
| 64 | 2 | 2 | 1,427,557 ns | 879,580 ns | 0.616 | 291,100 |
| 64 | 3 | 1 | 1,417,001 ns | 1,414,252 ns | 0.997 | 181,068 |
| 64 | 3 | 2 | 1,405,799 ns | 882,960 ns | 0.628 | 289,957 |
| 64 | 3 | 3 | 1,382,422 ns | 770,959 ns | 0.557 | 332,064 |

The best observed steady-state candidate was WG32 / triple buffer / queue
depth 3 at `336,581 units/s`; WG64 / triple buffer / depth 3 reached
`334,277 units/s`. The logical state-traffic estimate was approximately
`0.28 GB/s`; this is derived from bytes and GPU timestamps, not a hardware
VRAM-bandwidth counter.

## Preserved negative evidence and fixes

The first attempt failed before shader execution because the generated SPIR-V
name did not match the test's expected path. The second attempt executed but
read the wrong ping-pong buffer: the GPU output matched the CPU state after
layer 6, proving the eighth stage ran while readback selected buffer B instead
of the final buffer A. Both failures are preserved; the final run changed the
artifact path and corrected the even-stage readback parity.

Raw evidence:

```text
.scratch/ri-030-genuine-chain.raw.log
sha256: b353267cfd655386f6f18c0df87ea457253d6c07720e337e398195e931b15a42

.scratch/ri-030-genuine-chain-fixed.raw.log
sha256: 692929c4e5a20291f8745e9103dd6fb0aba07d9969ab0cca98f0b754100743ac

.scratch/ri-030-genuine-chain-readback-fixed.raw.log
sha256: 8795efe3ad9e2e60a2df5d583810bdff3bd6f2292f9c6479bea48cbb41db0b99
```

Shader artifacts:

```text
source sha256: 72445ff1970d1aeffb9f3d5e88cb1c8c9a13eb85e2c1cc8561a6c2ebcdf329a1
WG32 SPIR-V:   bf81f3624f8037efc59bff70ca21bc5a83779af40a9817538b139e8e73708ead
WG64 SPIR-V:   d10dcde790a229e91377eb854596d4aa28f9e34e2d6f579c65cc2b294bf9d988
```

## Verification

- Physical ignored KAT with `--nocapture`: passed, 30 AB cases, zero output
  mismatches.
- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 11 passed.
- `cargo check -p cosm-gpgpu-core --features std`: passed.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- `cargo test -p cosm-gpgpu-vulkan --test order024_addendum_hmac --no-run`:
  passed.
- `git diff --check`: passed.
- Targeted `rustfmt --check` reports only the two existing ORDER 027 formatting
  differences in the surrounding test; ORDER 030 additions are formatted.
- Core and Vulkan regression tests remain required after the final source
  change and passed as listed above.
- `spirv-val` and Vulkan Validation Layers are unavailable; validation-layer
  acceptance is NOT_RUN.

## Remaining boundary

- This is a genuine eight-stage public synthetic resident chain using the
  existing planner/recorder ABI. It is not acceptance of the private/protected
  CSE-Mail eight-chain algorithm or all 256 canonical Mail IDs.
- Actual VRAM bandwidth counters, VGPR/SGPR counts, spill/scratch statistics,
  full Native ASM, API P1/P2 protected connection, and BAREMETAL DMA/IOMMU
  handover remain unverified.
- Existing production runtime ownership, scrub, fallback, and backend policy
  remain unchanged.
