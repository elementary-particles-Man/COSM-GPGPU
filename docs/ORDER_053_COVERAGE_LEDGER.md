# COSM-GPGPU ORDER-053 実装カバレッジ台帳

- ブランチ: `refine/ft04-shared-hmac-024-20261210`
- 公開リポジトリとプライベート上流（`COSM-CSE-Guard`）を厳格に分離。

## ワークストリーム状況

| ID | 状態 | 内容 / 証跡 |
| :--- | :--- | :--- |
| 053-A | 進行中 | `/mnt/thpdoc/Develop/BRANCH/cosm-cse-guard-4mb` 隔離 worktree 作成（`main` 未コミット差分保全）。実 CSE-4MB 暗号化・復号・UNIQUE キュー統合は上流側で継続。 |
| 053-B | 部分完了 | `tools/asm_optimizer.py` v5 でオペレーション単位 DAG ローワリング＋DAG mutation テスト（`xor64`→`add64`）実装。Threefish-512 フルブロック／全256 ID は継続。 |
| 053-C | 部分完了 | `gfx1102` + `x86_64` 実機ネイティブ実行・パリティ検証完了。NVIDIA/Intel ARC/aarch64 は継続。 |
| 053-D | 部分完了 | `hardware_researcher.py` 能力レコードを消費し、`gfx1102` / `x86_64` を独立選択。 |
| 053-E | 部分完了 | fail-closed 来歴検証・上限付き隔離（件数＋256 MiB バイト予算）実装済み。実信頼ルート接続が未完了。 |
| 053-F | 完了（v5） | 独立ターゲット実行、x86 バイナリ実行前後 SHA-256＋`llvm-objdump`、構造化 JSON パース、全 `G0..G10` 出力、ハードコード G8 撤廃。 |

## 次のアクション

1. `/mnt/thpdoc/Develop/BRANCH/cosm-cse-guard-4mb` 内の既存 CSE エンジン・UNIQUE キュー実装を特定し、4,194,304 B 単一暗号単位＋4,096 B×1,024 チャンク連携を実装。
2. `asm_optimizer.py` へ Threefish-512 フルブロック（4-round/80-round）DAG ローワリングを追加。
3. `backend_resolver.rs` へ実信頼ルート検証を接続。
