# COSM-GPGPU-ASM-FULL-001 — ORDER 028

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `028`
STATUS: `PARTIAL`
Baseline local HEAD: `96b7c56`
Branch: `refine/ft04-shared-hmac-024-20261210`

## New implementation

- Extended the ignored public-fixture harness in
  `crates/cosm-gpgpu-vulkan/tests/order024_addendum_hmac.rs` with a resident
  material / split payload asynchronous probe.
- Added a queue-count-aware fixture device setup. The probe selects a compute
  family with two queues, allocates one command buffer per queue, and leaves
  the existing one-queue fixture paths unchanged.
- Added caller-owned immutable template-buffer binding for the split HMAC
  recorder. Each submission owns only its payload/output buffers, descriptor
  pool, timestamp queries, and fence; the shared material buffer remains alive
  across serial and concurrent submissions.
- Added exact readback KATs for two payloads submitted serially and on two
  compute queues. The test covers both WG32 and WG64 pipelines with three
  measured repetitions after a per-pipeline warmup.
- Corrected the probe to compile/select a WG-specific shader for each dispatch.
  No production runtime, backend selection contract, protected adapter, CSE
  source, key material, or mail route was changed.

## New physical result

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`, queue family `1` with four
compute queues exposed by the driver. The submitted record path was
`resident_shared_material_two_payload_queues`.

All six measured cases produced exact expected output for both payloads; the
test passed with 6 records (12 exact output checks):

| Workgroup | Repetitions | Mean serial wall | Mean overlap wall | overlap/serial | Mean serial GPU sum | Mean overlap GPU max |
|---:|---:|---:|---:|---:|---:|---:|
| 32 | 3 | 971,023 ns | 698,059 ns | 0.719 | 32,280 ns | 18,213 ns |
| 64 | 3 | 1,016,372 ns | 662,959 ns | 0.652 | 32,200 ns | 20,533 ns |

Each case used a 1,024-byte resident template buffer, two 4,096-byte payload
buffers, and a 16,384-byte output buffer. The timestamps measure the isolated
fixture submissions; allocation, descriptor construction, fence wait, and
readback remain in the host wall-clock path. This is overlap evidence for the
candidate path, not a claim of zero transfer or a production throughput
benchmark.

## Preserved negative evidence

The first run was intentionally not overwritten. WG32 passed its three
observations, but the WG64 warmup failed because the test reused the WG32
shader while dispatching with WG64. The failure was at the fixture KAT, not a
production result. The test was changed to compile and select the matching
WG32/WG64 shader before the fixed run; no same-condition retry was used.

Raw first-run failure:

```text
.scratch/ri-028-material-payload-async.raw.log
sha256: 789841c27bb721048f7ff3c5cca2e069de7872126325875bd9331826b5979d25
```

Raw fixed physical run:

```text
.scratch/ri-028-material-payload-async-fixed.raw.log
sha256: 28398c7d4b35ad3f3a38b9af9f3b5f2dd719323ad267712e3ad6a60eca903521
```

The public shader source used by this probe has SHA-256
`4f80cff681ae78e334ea897b5a37eeac678e8b8a2eaaba344da7ef8d59b3397e`.

## Verification

- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 11 passed.
- `cargo check -p cosm-gpgpu-core --features std`: passed.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- `cargo test -p cosm-gpgpu-vulkan --test order024_addendum_hmac --no-run`:
  passed.
- Physical ignored KAT with `--nocapture`: passed, 6 measured records, zero
  output mismatches.
- `git diff --check`: passed.
- Targeted `rustfmt --check` still reports two pre-existing formatting changes
  in the surrounding ORDER 026 test; this order did not reformat unrelated
  existing code.
- `spirv-val` and Vulkan Validation Layers remain unavailable; validation-layer
  acceptance is NOT_RUN.

## Remaining boundary

- All 256 canonical Mail IDs, full-layer material precompute, and genuine
  protected CSE-Mail integration remain open.
- API P1/P2 protected backend connection remains incomplete. This fixture
  helper is not a `CseAccelerator` implementation and does not route
  production secrets.
- Full CPU/GPU native ASM coverage and BAREMETAL DMA/IOMMU handover remain
  unverified; no MMIO, firmware, or ownership/reset mutation was attempted.
- The legacy one-queue and flat/shared paths remain rollback/fallback paths.
  This result does not change backend selection policy.
