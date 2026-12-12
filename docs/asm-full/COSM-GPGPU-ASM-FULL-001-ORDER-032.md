# COSM-GPGPU-ASM-FULL-001 — ORDER032

## Scope completed in this order

ORDER032 adds a test-only monolithic eight-layer Vulkan path for the already
verified public Mail-derived chain `[30, 220, 179, 164, 39, 123, 135, 169]`.
The production backend and legacy ABI were not changed.  The fused path uses
one storage buffer containing all eight material regions and the payload, and
one compute dispatch with one workgroup per record.  It therefore removes the
seven inter-layer device-local payload copies used by the ORDER031 distinct
pipeline harness.

The shader is preserved verbatim from historical COSM-GPGPU commit
`790f07e` (`experiments/manycore-threefish/cse_genuine_chain8_resident.comp`).
It was compiled locally for Vulkan 1.1 with `WG_SIZE=32`:

```text
glslc -O --target-env=vulkan1.1 -DWG_SIZE=32 \
  -o .scratch/order032/cse_genuine_chain8_wg32.spv \
  experiments/manycore-threefish/cse_genuine_chain8_resident.comp
```

The integration test is
`crates/cosm-gpgpu-vulkan/tests/order032_fused_chain.rs`.  It is ignored by
default and requires explicit local fixture/SPIR-V paths.

## Physical verification

Device: AMD Radeon RX 7600 XT (RADV NAVI33), timestamp period 10 ns.
Both fixture sizes ran counts `1, 16, 64, 256, 512` in both directions.
All 20 cases passed exact payload parity.  `intermediate_device_copy_bytes=0`
was observed in every case.

The following are the count-512 results.  `031 e2e B/s` is the preserved
ORDER031 distinct-pipeline reference; fused `e2e B/s` is recomputed from the
new raw `end_to_end_ns` so the comparison uses the same end-to-end definition.

| unit | direction | fused GPU ns | fused e2e ns | fused e2e B/s | 031 e2e B/s | host upload | legacy copies eliminated |
|---:|:---:|---:|---:|---:|---:|---:|---:|
| 1280 | Encrypt | 51,540,160 | 52,145,374 | 12,567,941 | 16,954,449 | 12,181,520 B | 4,587,520 B |
| 1280 | Decrypt | 52,080,800 | 52,507,702 | 12,481,217 | 16,867,056 | 12,181,520 B | 4,587,520 B |
| 4096 | Encrypt | 152,626,160 | 153,249,704 | 13,684,542 | 18,709,931 | 35,250,192 B | 14,680,064 B |
| 4096 | Decrypt | 158,718,240 | 159,457,643 | 13,151,781 | 18,023,310 | 35,250,192 B | 14,680,064 B |

At counts 16–256, the fused end-to-end throughput was higher than the
ORDER031 reference.  At count 512 it was lower: approximately 0.74x for
1280B and 0.73x for 4096B.  This is new negative evidence that eliminating
copies alone does not overcome the monolithic kernel's register/LDS and
instruction pressure on this RX 7600 XT.  No performance ceiling or forced
pipeline choice was introduced.

The fused path also reduced the single-upload footprint at count 512 by
27.358% for 1280B and 29.401% for 4096B.  These are host-upload reductions;
they do not imply a GPU execution-time reduction.

## Evidence

```text
SPIR-V: .scratch/order032/cse_genuine_chain8_wg32.spv
  SHA256 95d28feebc51b03b934da8cc9fdf4440cf45c55ffc532fed062b7d0844fc78dc

1280B raw log: .scratch/order032/fused_1280.raw.log
  SHA256 8ec8172375de905e8021aa30d6ebe5c25b45baa6d0a116edeadf53f08b233bfd

4096B raw log: .scratch/order032/fused_4096.raw.log
  SHA256 d9585593e7b2e8043c1e9dcc0f16446857ef12e4281d29d831867277b921640b

ORDER031 1280B reference:
  SHA256 9e8435d8a2a7ec7d63dfe3c586eca2adf2e91c79da17197c8aba400a5d2880d4
ORDER031 4096B reference:
  SHA256 3b2d832160bc4147cf53b15929c47da1fef65450dff7a7d60d40663670abd2c5
```

The first physical attempt exposed and fixed a harness-only record-offset bug:
the global four-word header had accidentally been included in every record
stride.  Count 1 could not expose it; count 16 did.  After correcting the
offset calculation, all 20 cases passed.  The failed diagnostic log remains
outside the committed source as `.scratch/order032/fused_1280_diagnostic.raw.log`.

## Additional ORDER032 partial-fusion experiment

To test whether the monolithic kernel's high-batch register/LDS pressure was
the dominant cost, the same eight existing kernels were split into two
compile-time segments of four layers each. The two dispatches use the same
storage buffer and are connected by one compute memory barrier; there is no
host payload transfer or intermediate device copy.

New artifacts:

- `experiments/manycore-threefish/cse_genuine_chain8_partial.comp`
- `crates/cosm-gpgpu-vulkan/tests/order032_partial_chain.rs`

Both segment binaries were compiled with `WG_SIZE=32` and passed exact parity
for all 10 cases per fixture size (20 cases total). At count 512:

| unit | direction | partial GPU ns | monolithic GPU ns | partial e2e ns | ORDER031 distinct e2e ns |
|---:|:---:|---:|---:|---:|---:|
| 1280 | Encrypt | 52,539,480 | 51,540,160 | 53,255,867 | 39,290,962 |
| 1280 | Decrypt | 54,033,880 | 52,080,800 | 54,582,227 | 39,479,235 |
| 4096 | Encrypt | 142,059,080 | 152,626,160 | 142,745,587 | 112,945,376 |
| 4096 | Decrypt | 144,108,000 | 158,718,240 | 144,625,498 | 117,049,914 |

The 4096B split improves the monolithic GPU timestamp by approximately 6.9%
for Encrypt and 9.2% for Decrypt. The 1280B split is slower by approximately
1.9% and 3.8%, respectively. Distinct pipelines remain faster at count 512,
so the partial variant is retained as a measured candidate, not selected as a
universal production route.

Additional evidence:

```text
partial0 SPIR-V:
  SHA256 d0589ee1b3dbe177707cd7d20bd612ad78a10985efb1ab01aa2f7d57f3266605
partial1 SPIR-V:
  SHA256 a065a8936c912e9db1e0e62b6e9da00d86b92fca5c35d955bec5d149aa1add67
1280B partial raw log:
  SHA256 8ea5d2069a5de5ee8da26e5af1e9a74e826d683295dc9cbd0bfa5654435a1b18
4096B partial raw log:
  SHA256 3b2b704a9fb16574aa4084fc6a11f5c0367af614f5b134c2e02ea0587f88017c
```

## Hardware capability evidence

ROCm/HSA `rocminfo` identified the physical target as `gfx1102` / AMD Radeon
RX 7600 XT with Wave32, 32 compute units, 32 KiB L1, 2 MiB L2, 64 KiB group
memory, 128-byte cacheline, and no coherent host access. This supports the
WG32 experiment and the device-local resident-buffer design. The same report
states `IOMMU Support:: None`; therefore no DMA/IOMMU ownership handover or
direct firmware queue path was attempted.

```text
rocminfo raw log:
  SHA256 f428bd685e155d069f8c0bbc42271a9fbf16a0c4b0e43d957c1771b1985bf6a3
```

## Verification limits and remaining ORDER032 scope

- VVL, `spirv-val`, `spirv-dis`, `amdllpc`, and AMD VGPR/SGPR/spill/scratch
  counters were not available in this environment; those metrics remain
  `UNAVAILABLE`.
- The new shader is a fused integration artifact.  It does not yet perform
  source-level Threefish register/instruction tuning, SEED permutation tuning,
  Keccak/SHAKE native-ISA tuning, or fixed-base ECC implementation changes.
- Expansion to all 15 construction families and all 256 canonical IDs,
  CPU/GPU native ASM completion, API P1/P2 physical connection, and
  bare-metal DMA/IOMMU handover remain unimplemented in this order.  No
  production-secret route or protection downgrade was made.
