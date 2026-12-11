# COSM-GPGPU-ASM-FULL-001 — ORDER 031

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `031`
STATUS: `PARTIAL`
Baseline local HEAD: `0ab3ea9`
Branch: `refine/ft04-shared-hmac-024-20261210`

## New implementation

- Added `genuine_resident::GenuineResidentAdapter` to preserve the complete
  `UnitMetadata` layer tuple while producing only the existing
  `ResidentPlan` scheduling projection. It validates both fixed unit sizes,
  all eight layer positions, and the eight currently verified legacy kernel
  layouts: `[30, 220, 179, 164, 39, 123, 135, 169]`.
- Added `record_legacy_with_timestamps` to the existing Vulkan resident
  recorder. It resolves every stage before recording, keeps the existing
  one-storage-buffer shader ABI, records per-layer timestamps, and performs
  intermediate payload copies device-locally. No host round trip is inserted
  between stages.
- Added the ignored `order031_genuine_resident_legacy_abi_physical` harness.
  It uses the existing Mail-derived public fixtures and the existing eight
  SPIR-V assets; it does not route protected Mail keys, production data, or
  private authorization through GPGPU.

## New physical results

Device: `AMD Radeon RX 7600 XT (RADV NAVI33)`, RADV, timestamp period 10 ns.
Both fixture sets contain the genuine Mail-derived 8-layer plan and five
counts: `1, 16, 64, 256, 512`. Encrypt and decrypt were each executed for
both `Network1280` and `Storage4096`; all 20 cases passed exact final
readback parity and emitted per-layer timestamps.

| Unit | Direction | Count | End-to-end example | Throughput | Host upload | Intermediate host transfer |
|---:|---|---:|---:|---:|---:|
| 1280 | Encrypt | 512 | 39,290,962 ns | 16,954,449 B/s | 16,769,152 B | 0 B |
| 1280 | Decrypt | 512 | 39,479,235 ns | 16,867,055 B/s | 16,769,152 B | 0 B |
| 4096 | Encrypt | 512 | 112,945,376 ns | 18,709,930 B/s | 49,930,368 B | 0 B |
| 4096 | Decrypt | 512 | 117,049,914 ns | 18,023,310 B/s | 49,930,368 B | 0 B |

Raw logs and hashes:

```text
.scratch/order031-genuine-resident-1280-all.raw.log
sha256: 9e8435d8a2a7ec7d63dfe3c586eca2adf2e91c79da17197c8aba400a5d2880d4

.scratch/order031-genuine-resident-4096-absolute.raw.log
sha256: 3b2d832160bc4147cf53b15929c47da1fef65450dff7a7d60d40663670abd2c5
```

Fixture hashes:

```text
.scratch/ri-023-fixtures/genuine_1280_023.fixture
sha256: 3fca6bd6bb24ed86dd0fe6436c54c82f050322572e8a45b9d70eb26c9c7e1905

.scratch/ri-023-fixtures/genuine_4096_023.fixture
sha256: 013532eedbc7d8b711eb31fc3243812ef4942a167aa97de9e807df1ddab2c2ac
```

The 1280B and 4096B paths each use 8 distinct legacy pipelines and 7
device-local payload transfers between stages. The measured zero applies to
intermediate host transfer only; it is not a claim that the legacy ABI has no
GPU-local copy traffic. Register, spill, scratch, and physical VRAM counters
were unavailable in this run.

## Preserved negative evidence

- The first 4096B attempt used the default fixture and stopped before GPU
  execution because that fixture contained only 1280B groups:
  `.scratch/order031-genuine-resident-4096.raw.log`, sha256
  `0227dda0f866b94a03a8224e70c372d83facf176c19421f5242bf6378fa8ba8c`.
- The next attempt used a relative explicit fixture path; Cargo's test
  working directory made it unreadable and it stopped before GPU execution:
  `.scratch/order031-genuine-resident-4096-real.raw.log`, sha256
  `57b3ed994094e4460d02035e2edff4cffe8186ca32cf86e39c3e4dc8252ecdce`.
- The existing VVL loader, `spirv-val`, and native VGPR/SGPR/spill/scratch
  counter path remain unavailable. The successful runs are release-style
  Vulkan execution with exact readback KATs, not validation-layer acceptance.

## Verification

- `cargo check -p cosm-gpgpu-core --no-default-features`: passed.
- `cargo check -p cosm-gpgpu-vulkan --tests`: passed.
- `cargo test -p cosm-gpgpu-core --lib --no-default-features`: 14 passed.
- `cargo test -p cosm-gpgpu-vulkan --lib`: 32 passed, 13 ignored.
- `cargo test -p cosm-gpgpu-vulkan --test order031_genuine_resident --no-run`:
  passed.
- `git diff --check`: passed.

## Remaining boundary

This closes the new public-fixture legacy-ABI connection and physical parity
for the eight verified kernels only. It does not establish all 15 construction
families or all 256 canonical IDs: no unverified mapping was invented. Full
native CPU/GPU ASM, per-primitive ISA tuning, VVL-on/off comparison, API P1/P2
protected connection, production CSE routing, and BAREMETAL firmware/DMA/IOMMU
handover remain unaccepted. Existing protected runtime and Mail source remain
unchanged.
