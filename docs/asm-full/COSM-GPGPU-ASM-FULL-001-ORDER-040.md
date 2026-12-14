# COSM-GPGPU-ASM-FULL-001 — ORDER040

WORK_ID: `COSM-GPGPU-ASM-FULL-001`
ORDER_ID: `040`
Status: `PARTIAL`

## Scope

ORDER040 adds a bounded repeated physical measurement for the existing exact
eight-layer distinct-pipeline path.  It does not change the production Vulkan
backend, CSE algorithm, shader ABI, Mail oracle, or protected-secret route.
The base was local HEAD `6b90c4e`; the actual resulting HEAD is recorded in the
completion report.

The new test uses the genuine public fixtures, count `512`, both unit sizes
(`1280` and `4096`), both directions, five repetitions, and queue family 1.
Each repetition records all eight per-layer GPU timestamps and validates the
final output byte-for-byte.  The test was invoked with the exact test filter,
so the nested ORDER031 ignored test was not repeated.

Implementation:

- `order031_genuine_resident.rs` now exposes a test-only ORDER040 repetition
  helper and an explicit queue-family override.
- `order040_per_primitive.rs` runs the finite distribution measurement.
- Queue family 1 was observed on every run as
  `COMPUTE | TRANSFER | SPARSE_BINDING`.

## New physical results

All 20 physical runs (`2 sizes × 2 directions × 5 repetitions`) passed exact
parity.  The timestamps below are GPU time for count 512, not host end-to-end
time.  ID39 is logical layer 4 and ID164 is logical layer 3 in the connected
chain `[30, 220, 179, 164, 39, 123, 135, 169]`.  Decrypt executes the chain in
reverse order, but the layer index remains the canonical chain position.

P95/P99 are the maximum order statistic because only five samples were
approved for this bounded distribution run; they are not a long-tail claim.

| unit | direction | primitive | P50 GPU ns | P95 GPU ns | P99 GPU ns | min–max GPU ns |
|---:|---|---|---:|---:|---:|---:|
| 1280 | Encrypt | ID164 | 18,257,520 | 18,264,360 | 18,264,360 | 9,057,960–18,264,360 |
| 1280 | Encrypt | ID39 | 26,053,240 | 26,085,360 | 26,085,360 | 13,043,680–26,085,360 |
| 1280 | Decrypt | ID164 | 26,199,920 | 26,316,200 | 26,316,200 | 26,083,040–26,316,200 |
| 1280 | Decrypt | ID39 | 21,107,080 | 21,284,840 | 21,284,840 | 20,999,560–21,284,840 |
| 4096 | Encrypt | ID164 | 49,574,000 | 53,908,480 | 53,908,480 | 26,205,920–53,908,480 |
| 4096 | Encrypt | ID39 | 70,937,000 | 74,072,280 | 74,072,280 | 37,571,400–74,072,280 |
| 4096 | Decrypt | ID164 | 60,355,800 | 61,017,560 | 61,017,560 | 59,962,480–61,017,560 |
| 4096 | Decrypt | ID39 | 62,482,520 | 63,045,440 | 63,045,440 | 60,962,600–63,045,440 |

The 8-layer summed GPU timestamp distributions were:

| unit | direction | P50 ns | P95 ns | P99 ns | min–max ns |
|---:|---|---:|---:|---:|---:|
| 1280 | Encrypt | 102,027,080 | 102,113,560 | 102,113,560 | 51,526,120–102,113,560 |
| 1280 | Decrypt | 102,398,640 | 102,802,160 | 102,802,160 | 102,299,280–102,802,160 |
| 4096 | Encrypt | 234,294,080 | 247,924,680 | 247,924,680 | 148,139,840–247,924,680 |
| 4096 | Decrypt | 240,093,000 | 242,439,360 | 242,439,360 | 237,624,480–242,439,360 |

The first Encrypt sample at each unit size was materially lower than the
remaining samples.  This is retained as observed warm/clock/cache variance;
it was not discarded or converted into a speedup claim.

## Physical mapping and resource evidence

The dispatch mapping is verified at the API level: the distinct recorder
submits `count=512` workgroups per layer, one workgroup per record.  The shader
candidate uses `WG_SIZE=32` and accepts only subgroup 0 with at least 32 lanes.
The physical runtime reports `gfx1102`, 32 compute units, and wavefront size
32.  The scheduler's actual workgroup-to-CU assignment and active-lane ratio
are not exposed by the available tools and remain `UNKNOWN`.

ROCm observations around the run:

- before: GPU busy 7%, VRAM allocation 22%, memory activity 2%, no KFD PIDs;
- after: GPU busy 70%, VRAM allocation 22%, memory activity 2%, no KFD PIDs.

This is low-contention evidence, not an exclusive-device guarantee.  No
unrelated process was terminated.  No saturation claim is made from these
aggregate counters.

## Native ISA and register statistics

Confirmed:

- GPU: AMD Radeon RX 7600 XT / RADV NAVI33 / `gfx1102`;
- Vulkan driver: RADV Mesa `26.1.6`;
- ISA target identified by `rocminfo`: `amdgcn-amd-amdhsa--gfx1102`;
- wavefront size: 32;
- compute units: 32.

Unavailable in this environment: `rocprof`, `rocprofv2`, `omniperf`,
`amdllpc`, `spirv-dis`, and `spirv-val`.  Consequently VGPR, SGPR, spill,
scratch, occupancy, VALU/SALU issue utilization, active wavefronts, and native
ISA instruction statistics remain `UNKNOWN`.  The existing shaders and
previous native64 negative evidence are preserved; no unsupported native ISA
claim is made.

## Dependency conclusion

The new measurements confirm that ID39 and ID164 are major per-layer costs,
but they do not prove a mathematically equivalent serial-path reformulation.
ID39's Threefish state fold and ID164's Keccak/HKDF round state remain true
data dependencies.  The safe present optimization boundary is independent
record/batch scheduling and primitive-specific code generation after native
counter access is available.  No cryptographic operation was reordered or
removed in ORDER040.

## Evidence

```text
.scratch/order040-per-primitive.raw.log
SHA256 9b1de3c3c669b8ee23a46fe10f73fa1e5f5cbfd54e6c66e93fd44a2e68ca71a9

.scratch/order040-rocm-smi-before.raw.log
SHA256 4c5b3a0d8e3bb8ce494cd79c1f212908cf87a489786edb110ed7ec38b684fc28

.scratch/order040-rocm-smi-after.raw.log
SHA256 e793a7ced5b07dc0b358b1f0964ade5061bbbaa298db41cbe99c4cf4e90ff648

.scratch/order040-vulkan-summary.raw.log
SHA256 d0d195322bd070b5bc726a5d3d6ec9688b6ad662454c74909d64a8e5c52e405f

.scratch/order040-rocminfo-target.raw.log
SHA256 05ff6616f04aeb9f53b919e75712e8df053e9336bdfa30998cb132568d12eb7c

.scratch/order040-native-tool-availability.raw.log
SHA256 579c8e746fa6edff01ab96782baefa7a80708ca7af9dac126401720e3d1fb80a
```

Remaining ORDER040 acceptance gaps are all-256-ID/all-15-family coverage,
native register/statistics counters, actual CU mapping, integer compute
ceiling, and a proven exact serial-dependency reformulation.
