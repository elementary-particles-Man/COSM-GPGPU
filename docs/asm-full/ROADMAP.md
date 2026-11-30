# 全面ASM実装ロードマップ Rev.0
親WORK COSM-GPGPU-ASM-FULL-001 / P0。A0〜A7は最終範囲の分割であって目標縮小ではない。下記依存は結合のゲートであり、個別実装開始を妨げない。
## A0 基準・全関数棚卸・抽出
依存: なし
範囲: 全ソース・Cargo依存・外部技術・実機能力
受入: 全90件の分類と関数/モノモーフ化/外部呼出し/Shader/実行経路の漏れなし台帳、コンパイラ出力とリンク証跡
初期状態: PENDING

## A1 CPU Scalar／Core・Registry
依存: なし
範囲: core / tensor-kernels scalar
受入: wrapping、全参照演算、workload contract、registry/chain/quarantine、ABI layout・error parity
初期状態: PARTIAL (scalar candidate; host C-oracle only)

## A2 CPU SIMD／Tensor
依存: A1:型・oracle契約
範囲: avx2_fma.rs / tensor-kernels lib.rs
受入: 全演算、layout、Q4_0/1、FP16/32、tail/overflow、選択経路、AVX2/FMA/AVX512 capability
初期状態: PENDING

## A3 GPU SPIR-V Assembly
依存: なし
範囲: assets/shaders / vulkan-runtime/src/shaders
受入: 全Shaderの原本逆アセンブル・再実装、SPIR-V validation、実機出力と転送証跡
初期状態: PENDING

## A4 Hosted Vulkan実行基盤
依存: A1:ABI, A3:shader contract
範囲: canonical vulkan / CODER runtime
受入: loader/probe/device/descriptor/pipeline/arena/queue/fence、全エラー・Quarantine・Device lost、resident
初期状態: PENDING

## A5 KAIRO／AEGIS／Packet
依存: A1:ABI, A3:shader contract
範囲: kairo-core / kairo-net / kairo-sec
受入: 全packet descriptor、batch、rule table、journal、classification、GPU結果非権威、CPU enforcement・oracle
初期状態: PENDING

## A6 Native BAREMETAL GPU
依存: A1:ABI, A3:shader contract
範囲: V3正本 / 実GPU仕様・firmware・PCI/MMIO/DMA/IOMMU
受入: UEFI/Kernel Loading/Kernel Initialization/COSM-BOX/通常稼働の実機接続、所有移譲・DMA revoke・reset
初期状態: PENDING

## A7 統合・独立受入
依存: A1, A2, A3, A4, A5, A6
範囲: 全経路
受入: 既存全試験＋negative＋実機、両率100%（GPU適格分母）、独立受入、退避復旧
初期状態: PENDING

## 並行順序
A0抽出とA1/A3/A5の独立演算、A6の実機仕様取得を同時開始可能。A2/A4は明示済みABI部分から着手。依存未成立部分のみBLOCKED。全作業を1レーンで有限のチェックポイントに分割し、作業ツリー所有・予算・失敗指紋を維持。新規有償枠・他WORK中断なし。
各チェックポイント: objective/done_condition/allowed_scope/baseline/validation/budget/next_action、差分commit、未実装ID、測定raw log、fail/skip理由、次の独立経路。AGENTS Rev.2 同一失敗2回・停滞3サイクル・A/B/A循環のguardに従う。予算未指定の初回はローカル単位上限30分・再試行同一原因最大2回・新規外部支出0、ハーネスのより厳しい上限優先。予算到達時はチェックポイントを返す。親WORK完成はA7独立受入後のみ。
