# COSM-GPGPU-ASM-FULL-001 — ORDER033

## Scope and baseline

This order refined the primitive path on the actual AMD Radeon RX 7600 XT
(RADV NAVI33, `gfx1102`) without changing the production backend, legacy ABI,
mail oracle, protection boundary, or secret routing.  The actual starting
HEAD was `a3df10a2ab1996a6802e6071df440847e5817bad`.

The existing ORDER031 per-layer evidence was re-analysed before changing the
primitive.  At the 4096-byte/count-512 point, the largest historical logical
layer costs were Threefish ID 39 (encrypt layer 4: 60,641,080 ns; decrypt
layer 4: 51,959,600 ns), with ID 164 and ID 123 also among the dominant
layers.  The new source-level change therefore targets only Threefish round
key injection/indexing; it does not alter the algorithm, material layout,
round constants, or payload layout.

## New implementation

Added test/research shader:

`experiments/manycore-threefish/cse_genuine_chain8_threefish_tuned.comp`

The change replaces the dynamic `(s+i)%9` key lookup in `tf_inject` with a
bounded `tf_key_at` helper and eight explicit key additions.  The split-32
representation and existing workgroup synchronization remain unchanged.
This is a candidate shader, not a production backend selection.

The shader was compiled with:

```text
glslc -O --target-env=vulkan1.1 -DWG_SIZE=32 \
  experiments/manycore-threefish/cse_genuine_chain8_threefish_tuned.comp \
  -o .scratch/order033-threefish-tuned-wg32.spv
```

SPIR-V SHA256:

```text
c3bd5fb1635544ed10c722f6d9305699c3e15c3dfc3a1d2bf7c4e5e393687b8e
```

## New physical result

The existing genuine eight-layer resident harness ran the new shader on the
physical GPU for both fixture sizes, counts `1, 16, 64, 256, 512`, and both
ENCRYPT and DECRYPT directions.  All 20 cases across both fixture sizes (10
per size) passed exact payload parity.  Intermediate device-copy bytes
remained zero.

At count 512, compared with the preserved ORDER032 monolithic shader:

| unit | direction | tuned GPU ns | tuned e2e ns | GPU delta | e2e delta |
|---:|:---:|---:|---:|---:|---:|
| 1280 | ENCRYPT | 52,505,200 | 53,211,890 | +1.872% | +2.045% |
| 1280 | DECRYPT | 51,668,400 | 52,056,326 | -0.792% | -0.860% |
| 4096 | ENCRYPT | 140,996,280 | 141,683,532 | -7.620% | -7.547% |
| 4096 | DECRYPT | 142,618,520 | 143,077,796 | -10.144% | -10.272% |

The result is beneficial for the 4096-byte monolithic candidate but mixed for
1280 bytes.  ORDER031 distinct pipelines remain the faster count-512
reference, so no universal route was selected.

Raw evidence:

```text
1280-byte log:
  .scratch/order033-threefish-1280.raw.log
  SHA256 2f7ae45a1bda3cfa4ad3f91b9e80aca42a38b8cab4bcc6719f75f9939e6f1234

4096-byte log:
  .scratch/order033-threefish-4096.raw.log
  SHA256 80b82ee05cee775af27eb933ef17d851af2b4f882256064b6c64f5a30a8fc30e
```

The harness reports `vgpr`, `sgpr`, `spill`, and `scratch` as unavailable in
this environment.  No fixed register ceiling was introduced.

## Native64 investigation and rejection

A separate native-64 Threefish candidate was compiled because the device
reports shader-int64 support:

```text
.scratch/order033-threefish-native64-wg32.spv
SHA256 ca4081de4aee27082e901e7ed7c029ea4eb70382b6e9c7e70c908e7cb44d4c2b
```

The full genuine chain failed exact parity at count 1 for the 1280-byte
fixture.  Adding an explicit shared-memory barrier did not change the
failure.  A standalone physical differential then showed that fixed-value
native64 Threefish arithmetic and pack/unpack mapping can agree, while the
actual 1280-byte, multi-block material/payload path does not:

```text
fixed primitive differential: 8/8 words equal
fixture Threefish-only differential, ENCRYPT: equal=false
split prefix : 85 39 c8 22 57 3a 5e c3 32 db fe 26 1e 95 f4 b7
native prefix: c9 d0 91 86 e0 5b b0 78 ff 98 46 7b 3b 31 b6 ac
```

This isolates the current negative evidence to the integrated multi-block
path (or its data/intermediate interaction), not to an accepted arithmetic
equivalence claim.  Native64 is not integrated and is not treated as a
performance result.

```text
full native64 failure log:
  .scratch/order033-native64-1280.raw.log
  SHA256 9f4700ee4d335a0aac0a312f2736cf264e71b058dfeb4b63f6158eed3260543a

barrier variant SPIR-V:
  .scratch/order033-threefish-native64-barrier-wg32.spv
  SHA256 7b145a717a8147731826a946ad8a0ec980e2c94f6e1525bbe1c9170a517139db

barrier variant failure log:
  .scratch/order033-native64-barrier-1280.raw.log
  SHA256 fffadb39b735bdf9be8df7a1b116ab7a5080e61270896100a1dd21fc98d22393
```

## Remaining ORDER033 scope

No new accepted implementation was established for SEED bitslicing or
permutation tuning, Keccak/SHAKE subgroup/native-ISA tuning, fixed-base ECC,
SHA-512/BLAKE ASM, all 15 construction families, all 256 canonical IDs,
API P1/P2 physical connection, or bare-metal DMA/IOMMU handover.  The
physical machine reports `IOMMU Support:: None`, so no unsafe handover path
was attempted.  Existing resident/material-precompute behavior and all
previous monolithic, partial-fusion, distinct-pipeline, and negative results
remain preserved.
