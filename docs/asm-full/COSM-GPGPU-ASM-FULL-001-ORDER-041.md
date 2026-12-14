# COSM-GPGPU-ASM-FULL-001 — ORDER041

## 状態と範囲

- 実行時HEAD: `735615e9f1e430f03bf25302e6f425abaeecb1af`
- 対象GPU: AMD Radeon RX 7600 XT / RADV NAVI33 / `gfx1102`
- 既存baseline: `.scratch/order035-genuine-tuned-persistent-wg32.spv`
- baseline SPIR-V SHA256: `d8fb274f4ab4613d19bd3b3a26fc7c40a1f50191d8062de1e0be0d8e76fd976e`
- 実行経路: genuine public fixture、8-layer resident ABI、queue family 1、
  `records_per_batch=32`、`total_batches=64`、dispatch groups 16、ring depth
  1280B=2 / 4096B=4。

本ORDERではproduction backendの選択、shader ABI、Mail oracle、秘密値経路を変更していない。
候補SPIR-Vと物理ABは研究証跡として保存した。

## 新規実装

### ID164: unit-size固定化候補

`experiments/manycore-threefish/cse_genuine_chain8_threefish_tuned.comp:368-375`
に、次の研究用compile-time specializationを追加した。

- `ORDER041_ID164_FIXED_1280`: `half_bytes=640`, `half_words=160`
- `ORDER041_ID164_FIXED_4096`: `half_bytes=2048`, `half_words=512`

これによりID164のSHA3入力長、最終block、HKDF出力block数、payload走査の境界が
compile-time値となる。`HKDF`の`prev_t`依存、16 Feistel step順、Keccakの24 round順は
変更していない。専用SPIR-Vは対応unit sizeにだけ適用する。

生成物:

| variant | SPIR-V bytes | SHA256 |
|---|---:|---|
| `ID164_FIXED_1280` | 596,796 | `7474239c168c1bfc6de14a95be14d12c74e7f6a7bc5d7247cc5fa39b1af7c26d` |
| `ID164_FIXED_4096` | 596,812 | `b77c4f492247e3c8e12bbdfd00d1262e2aff7cf8ea946d7bd393a4372b256e4f` |

生成ログとSPIR-VのSHA256は下記raw証跡と照合できる。

### ID39: parity broadcast候補

`experiments/manycore-threefish/cse_genuine_chain8_threefish_tuned.comp:488-505`
に、Threefish key parityを全laneで再計算せずlane 0で計算し、
`subgroupShuffle(kp,0)`でbroadcastする候補を追加した。

baselineでは16 step × 32 lane × 8 parity XORの経路であるのに対し、候補の
source-level計算は16 step × 8 XORへ減少し、16回のbroadcastを追加する。ただし、
実機ではbroadcast/shuffleとregister pressureが勝る条件があり、候補をbest routeへ
選択していない。候補とnegative evidenceは保持する。

### native64候補

既知の全体native64失敗をそのまま再実行せず、split-u32の正しいlane-0 foldを維持し、
独立出力blockだけnative64 Threefishへ差し替える新候補を実装した
（`...:448-478`, `...:532-544`）。1280-byte genuine record 0でbyte parity mismatch
となったため不採用。native64 parity failureは未解決として保持し、実行可能なsplit-u32
経路を破壊していない。

## 物理AB結果

全ケースでbaseline/candidateとも`parity=EXACT`。以下は同一プロセス内でbaseline直後に
専用候補を実行した再確認の結果である。throughputは`gpu_compute_throughput_bytes_s`。

| unit | direction | baseline | `ID164_FIXED_*` | delta |
|---:|:---:|---:|---:|---:|
| 1280 | ENCRYPT | 1,775,344.577 | 1,789,734.636 | +0.811% |
| 1280 | DECRYPT | 1,762,014.289 | 1,803,274.069 | +2.342% |
| 4096 | ENCRYPT | 2,147,806.491 | 2,174,396.320 | +1.238% |
| 4096 | DECRYPT | 2,155,794.704 | 2,172,805.075 | +0.789% |

同じ再確認のE2E throughput:

| unit | direction | baseline | `ID164_FIXED_*` | delta |
|---:|:---:|---:|---:|---:|
| 1280 | ENCRYPT | 1,769,111.730 | 1,782,714.292 | +0.769% |
| 1280 | DECRYPT | 1,755,448.633 | 1,796,364.834 | +2.331% |
| 4096 | ENCRYPT | 2,136,881.951 | 2,160,100.681 | +1.087% |
| 4096 | DECRYPT | 2,145,856.008 | 2,161,750.227 | +0.741% |

同一条件の直接ABをもう1回実行しても全4条件でexact parityを確認した。上表はその
再確認値であり、統計的な最終性能保証ではない。production選択はまだ行わず、size別
candidateとして保存する。

## 依存性と削減量

- ID39のlane-0 foldはThreefishの非線形合成であり、入力block間のfold順を変更できない。
  ここは真のserial critical pathとして維持した。
- ID39のfold後の独立出力blockは既存どおり`lane<nblocks`へ分散されている。
- ID164のKeccak stateはsubgroup lane間で協調している。
- ID164 HKDFの`T(i)`は`T(i-1)`を入力とするため、exact semanticsのままblock間を
  無条件に並列化していない。
- 固定化候補が除去するのは実行時unit-size算術と、それに依存する境界計算である。
  GPU ISA命令数、critical-path ns、VGPR/SGPR、spill/scratchの独立カウンタはこの環境で
  取得できず、削減量は`UNKNOWN`とする。
- parity broadcast候補の理論上の削減量はsource-levelでuvec2 XOR 3,968回/record
  （16 step × (32-1) lane × 8）だが、実機では有効とは認定していない。

## 検証と利用不能計測

- `cargo test -p cosm-gpgpu-vulkan --test order041_kernel_ab --no-run`: PASS
- SPIR-V compile: `glslc 2025.2-1`: PASS
- SPIR-V validation: local preserved tool
  `.scratch/spirv-tools/unpacked/usr/bin/spirv-val`, SPIR-V Tools 2025.1: PASS
- PATH上の`spirv-val`, `spirv-dis`, `rocprof`, `rocprofv2`, `omniperf`, `radeontop`は
  未検出。ただし保存済みlocal SPIR-V Toolsのvalidatorを明示利用した。
- VGPR / SGPR / spill / scratch / VALU-SALU / wave occupancy / active CU / memory
  bandwidth / GPU clock / native ISA counter: `UNKNOWN`
- queue family 1は既存ORDER040同様 `COMPUTE|TRANSFER|SPARSE_BINDING`。
- external GPU workloadの停止・他プロセス終了・exclusive device確保は行っていない。
- 実行後read-only状態取得ではGPU busy 15%、VRAM 22%、memory activity 1%、
  sclk 797 MHz、PCIe 16.0 GT/s x8。これは実行終了後の共有状態であり、AB中の専有
  saturation値とは扱わない。raw SHA256は`device-state.raw.log`で照合する。

## raw証跡

新規rawログは`.scratch/order041/`に保存した。主な正しい直接ABは次のとおり。

- `physical-fixed-direct-ab-repeat-corrected.raw.log`
  SHA256 `ff2e432d61a2d7f601f24cbce4f28b97f69cdc940678b42dffff3c244e649978`
- `physical-1280-fixed-direct-ab.raw.log`
  SHA256 `90b0790d0a44db8b548771a200b783a9e9f213338a69a07017b57de637e933`
- `physical-4096-fixed-direct-ab.raw.log`
  SHA256 `378d9234a41fba969667a52dde965c6cdac7adb0ea7f5d357bb7b80a4ec01345`
- `physical-1280-direct-ab.raw.log` / `physical-4096-direct-ab.raw.log`
  parity broadcast合成のnegative evidence
- `device-state.raw.log` 実行後のread-only GPU/ROCm/Vulkan状態

native64 failure:

- `.scratch/order041/physical-1280-encrypt.raw.log` は新native64出力候補の
  record 0 mismatchを保存する。
- 既存ORDER033のnative64 failure logsも変更していない。

## 未完了と次の安全な対象

- native64 integrated parity: **UNRESOLVED**。新候補もrejectされたため、同じ実装の
  機械的再試行は停止した。次は独立した中間状態比較またはAMD native ISA検証が必要。
- 既知のnative64失敗候補はABハーネスの通常実行から除外し、
  `COSM_ORDER041_INCLUDE_FAILED_NATIVE64=1`を明示した場合だけ再現経路を有効にした。
- exact critical-path ns、register/spill、GPU hardware counters: **UNKNOWN**。
- 全256 canonical ID / 15 construction family: 本ORDERの新候補ABは8-layer genuine
  chain `[30,220,179,164,39,123,135,169]`に限定。既存の全ID工程を完了扱いにしない。
- ID164 fixed candidateは研究用size-specialized best candidateであり、production
  backendへ自動選択していない。
