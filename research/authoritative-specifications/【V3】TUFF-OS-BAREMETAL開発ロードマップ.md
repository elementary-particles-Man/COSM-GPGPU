# 【V3】TUFF-OS BAREMETAL 開発ロードマップ

**版:** V3-Roadmap 1.0  
**策定日:** 2026-10-25  
**実装基準:** `elementary-particles-Man/TUFF-OS-BAREMETAL`  
**静的確認対象:** `feature/p1-kernel-j-generation-authority` / `96bd683654ed7b1cb98d6687401df9703f241f8f`  
**参照資料:** `TUFF-OS-BAREMETAL_SOURCE_SNAPSHOT.md`（2026-10-24取得、79ソース）、`【V3】TUFF-OS総合基本設計書.md`、`【V3】TUFF-OS総合詳細設計書.md`。  
**対象:** TUFF-OS独立Bare-metalカーネル。TUFF-KAIROのネットワーク内部再構成は本ロードマップの対象外。

> **位置付け**：本書は、確認できた実コードとV3確定仕様の依存関係から策定した**開発順序の提案**。コード変更・build/test・commitはまだ実施していない。各Rゲートは**設計責任者が採否および必要な具体仕様を決める地点**であり、この文書や実装エージェントがR候補を自動採用することを意味しない。

## 1. 実コードから確認した出発点

| 既存資産 | 確認した実体 | 未接続の核心 |
|---|---|---|
| UEFI / Boot / CPU / Memory | `src/main.rs`, `boot/boot_info.rs`, `kernel_runtime.rs`, `memory/*`, `interrupts.rs`, `task/executor.rs` | Inert/Armed認証、Native CPL3実行、実際のサービス隔離。`build-kernel.sh`のELFターゲットと`.cargo/config.toml`のUEFIターゲットの使い分けは統一的に実証していない |
| S機密 | `security/s.rs`: `SecId`, 64byte bitmap×USER/EXEC、実効`min`、認可/遮断 | 永続User/Exec/FMC/Domain正本と実Subjectの結合。全入口の強制 |
| Logical I/O | `storage/logical_io.rs`: S判定ラッパー、J経由書込み経路 | Jを通らない書込み経路あり。下流のN/J/FMC/TOD一体コミットなし |
| J Guard | `storage/j_guard.rs`: 300秒判定、時計・状態backend抽象 | DataID結合・再起動を跨ぐCurrent FMC状態・受付とpublicationの不可分性 |
| J Generation | `storage/j_generation.rs`: `FolderAdminResolver`→世代+1 | 旧認可の置換、Object.SECIDの実効11、Pending0、Current FMCへの公刊 |
| 物理書込み | `storage/physical_rw_queue.rs`: `Vec`要求キュー | `process_next()`は`completed=true`にするだけで、実ブロックI/O・永続化・3N確認はしない。`virtio_blk.rs`も旧PoCスタブ |
| Metadata/DB | `storage/fic.rs`, `map_chunk.rs`, `db_chunk.rs` | 旧/初期型。V3のTOD/Current FMC/Binding Table/派生FICの正本構造ではない |
| GPU/SIMD | `gpu/*`, `simd/*` | 契約/dispatch先行。実デバイス、DMA隔離、完全なコンテキスト保存等は後続 |

**観測範囲:** スナップショットの静的ソース読解。以後のcommit・live HEAD、build/test/実機の動作はこの表では保証しない。

## 2. 最優先の判断と開発順序

優先順位は**業務価値の採点ではなく、後続モジュールを破壊せずに接続するための技術的依存順**で定める。

```text
P0 Boot/Kernel実行基盤の一本化・最低限の実行安全性
 ├─ P1 S/J純粋認可契約の旧Folderモデル除去
 └─ P2 実ブロックI/O、完了/Flush、物理3N/CSE接続基盤
       └─ P3 Genesis・FS_UUID/DataID・FMC候補 【R-04確定ゲート】
            └─ P4 TOD正本・Atomic Publication 【R-05 → R-01確定ゲート】
                 └─ P5 Current FMC上のS/N/J統合・Human Commit/Reject
                      └─ P6 Binding Table/不可視Namespace/派生FIC/Tag正本
                           └─ P7 Native Subject/OpenHandle/REVOCABLE 【R-06確定ゲート】
                                ├─ P8 Projection/Mount/Link 【R-03確定ゲート】
                                └─ P9 Cross-SECID Reclassification 【R-02確定ゲート】
                                      └─ P10 Native service群、Tagger、GPU等の展開
```

P1とP2は、P0の安定化後、互いに独立する作業部分を並行実装できる。ただし単体テストが通ることをもって実ストレージやNative Subjectとの接続完了と呼ばない。P8とP9の順序はP6・P7の完了を共通条件とし、両者の実装内部を互いのAuthority正本へ依存させない。

## 3. フェーズ詳細・完了条件・Rゲート

### P0 — Boot/Kernelの実行基盤確立〔最優先〕

**対象:** `src/main.rs`、`src/boot/*`、`src/kernel_runtime.rs`、`src/memory/*`、`src/gdt.rs`、`src/interrupts.rs`、`src/task/*`、`.cargo/config.toml`、`scripts/build-kernel.sh`、`scripts/build-latest.sh`。

**実装:** 現存UEFI実行導線とBOOT-TUFF/ELFハンドオフの関係を、既定の設計契約に沿って接続する。フレーム割当、NX、IDT/例外、panic、heap、Executorが単一の動作経路として破綻しない状態を作る。Inert→Armedへの実認証前に保護資源・鍵を開かない。`legacy-poc`を正規導線へ混入させない。具体的なブート方式をエージェントが勝手に採択しない。

**完了の定義:** 既定の成果物をbuild可能、QEMUでKernel Runtimeへ到達、メモリ初期化・例外処理を再現可能。ブート鍵/CPL3は残課題と区別し、未実装なら完成とは呼ばない。**Rゲートなし。**

### P1 — S Authority／J Generationの純粋契約を確定設計へ整合

**対象:** `security/s.rs`、`storage/j_generation.rs`、`storage/j_guard.rs`、`tests/s_permission.rs`、`tests/j_generation_authority.rs`、`tests/j_write_guard.rs`。

**実装:** 既存`min(USER,EXEC)`等を再利用。Folder AdminをGeneration Authorityの根拠から外し、`Object.SECID`に対するEffective11と`pending_count==0`、checked +1、No N Pending/No J消費という契約へ変更する。Pending/FMCが未実装の段階では、永続publicationを実装したかのように報告しない。物理正本との接続はP5。

**完了の定義:** 旧`FolderAdminResolver`に依存するGeneration認可テストを新契約へ置換し、USER11/EXEC01やPending>0で世代が変化しないなどのテストが成立。**Rゲートなし。**

### P2 — 実Block I/O・物理3N・CSE接続の成立

**対象:** `storage/block_device.rs`、`physical_rw_queue.rs`、Bus/PCI/デバイス経路、既存のCSE/KeyCSE連携境界。

**実装:** `process_next()`を実際のI/O受理・実行・完了/失敗に接続し、`completed=true`だけで論理的な永続成功を返す状態を解消。物理3Nレプリカの配置と検証、必要な暗号化境界、Flush/Barrierを導入する。CSE鍵やハードウェアI/O契約を実装エージェントの自由選択に委ねない。ホスト内シミュレーションと実媒体への永続結果を区別する。

**完了の定義:** 実デバイス上でWrite→Flush→Readのバイト一致と異常終了・レプリカ不一致の失敗経路を実証。これはまだFMC/TOD成功判定ではない。**Rゲートなし**（個別の物理配置契約は着手前に設計責任者へ確定要求）。

### P3 — Genesis・DataID Never-Reuse・Current FMC候補

**対象:** 新規Genesis/TOD bootstrap/FS_UUID/DataID allocator、FMC candidate/control、`storage/fic.rs`等の旧型との分離。

**実装:** `(FS_UUID, DataID)`、永続採番フロンティア、Object.SECID、N/J control snapshot、Content参照、Tag[]の正本を構成する。FICは**派生cache**であり、現行`FileIntegrityCommitment`をそのまま新FIC正本とは扱わない。TOD拡張のBootstrap Allocation Boundaryを守る。

**ここで R-04 を確定:** **最初の永続FMCレコード形式・Raw ScanでのCommitted Current識別方法を固定する前**に、`Raw Recovery Commit Evidence`の採否と、採用/不採用どちらでもLatest Committedを決定論的に選べる具体的な情報・比較・障害時規則を設計責任者が確定する。

**完了の定義:** 再起動・削除・復元後もDataIDの再利用なし。Frontier不明時は同一FS_UUIDで新IDを発行しない。FMC候補の正当性/Commit候補の識別に必要な永続情報が欠落していないこと。

### P4 — TOD三重正本・FMC→TOD原子的公刊

**対象:** TOD locator、FMC candidate publication、物理レプリカ回復、クラッシュ時のCurrent再構成。

**実装:** `FMC_old → candidate_newの3N成立/検証 → TOD CurrentLocator publication`を外部からfully-old/fully-newとして観測させる。Candidate存在だけでCurrentと誤認しない。Readと書込みを同一DataIDで競合させた際にも中間状態を公開しない。

**ここで R-05 を確定:** **TOD物理レプリカ/更新・回復規則を固定する前**に、レプリカがold/newで割れた場合の`TOD Replica Recovery Convergence`の採否および決定論的な収束規則を設計責任者が確定する。

**ここで R-01 を確定:** **同一DataIDへの複数更新・Concurrent Publicationを許可する前**に、`Per-DataID Authoritative Publication Serialization`の採否と、選択した書込み直列化/競合解消の具体契約を設計責任者が確定する。単一Writerしか存在しない暫定実装を「全並行性解決済み」と呼ばない。

**完了の定義:** Power-cut/途中失敗を各Publication境界に注入しても、正本がoldかnewの一方へ決定論的に回復し、Currentが二重化・消失しない。TOD全損Raw Scanとの整合も確認。

### P5 — S/N/JをCurrent FMC Publicationへ統合

**対象:** `security/s.rs`、`storage/logical_io.rs`、`j_guard.rs`、`j_generation.rs`と新FMC正本。

**実装:** Object.SECID＝Current FMC、UserSec＝SEC管理User Authority Record、ExecSec＝Executable DataIDのCurrent FMC、Domain.SECID＝Domain Control Recordの4正本を区別して結合する。全Content Writeを `S → J → N candidate → physical3N → FMC/TOD publication`という必須意味順序へ接続。NはCommitted＋最大P1..P5、P5後Write6=`CR_REQUIRED`、Human Commit/Reject区別、N-AC例外。J accepted markerとN Pending registrationは同一FMC publicationで一体化する。J GenerationはEffective11+Pending0、J Guard/N Pendingを消費せず世代+1の公刊。

**完了の定義:** `LogicalIoBoundary`のJ非経由書込みが本番共通ゲートを迂回しない。S/J/CR拒否時に下流mutationなし。Human Reject後Committed不変。Power-cut後N/J両者だけが片側更新になる状態なし。**新しいRゲートなし**（P3/P4の確定方式を継承）。

### P6 — Binding Table・S不可視Namespace・FIC/Tag基盤

**対象:** ViewID/BindingDomain/ParentDirectoryDataID/LocalName正本、Directory rooted tree、Sによるvisibility gate、派生FIC、Tag Dictionary/Tag DB。

**実装:** 正本Binding Key `(ViewID, DomainID, ParentDirectoryDataID, LocalName) → DataID`を構成。Parent/Target SECID整合、Domain Security Homogeneityを守る。FICを再生成可能な高速化cacheとし、SECIDやNamespace Truthの別正本にしない。Tag辞書のGroupID/TagIDとFMC Tag[]を結合しTag DBを派生索引にする。`HUMAN_NAME`はLocalNameと自動同期しない。

**完了の定義:** UnauthorizedなDataIDはlookup/list/search/statの**列挙前**に不可視。Binding/FIC/Tag DBの再構築でDataID不変。**Rゲートなし**（Mount GraphはP8で扱う）。

### P7 — Native Subject・OpenHandle・System-wide REVOCABLE

**対象:** CPL3/Native runtime/exec遷移、OpenHandle registry、VMA/PTE、CPU間TLB同期、既存`memory/paging.rs`/`interrupts.rs`。

**実装:** OpenHandle→DataIDのIdentity固定、Current Authorityの再評価、`dup`/`exec`/async I/O/lock/mmapを旧Authorityの抜け道にしない。Revoke SUCCESSは旧I/Oの停止、in-flight quiesce、file-backed PTE invalidate、該当CPUのTLB shootdown完了後のみ。COW化済anonymous pageと既コピー済みbyteは遡及消去しない。Native runtimeのユーザー/実行ファイルAuthorityは永続S正本から取得。

**ここで R-06 を確定:** **実OpenHandleの失効後の状態・エラーを外部APIとして固定する前**に、`Revoked Handle Observable State Freeze`の採否と、revoked fdから背後の変更を観測できるかどうかの契約を設計責任者が確定する。既決のEACCES/SIGBUS相当およびSystem-wide Revoke要件を消さない。

**完了の定義:** Revoke SUCCESS後、旧fd・旧mmap経由の新しいread/write/fault成功なし。Core/CPUを跨ぐin-flightが確実に停止または収束。**R-06以外のRevoke具体同期手段も採用前に所有者が決める。**

### P8 — Projection・Mount・Hardlink/Symlinkの実動作

**対象:** ViewID/ProjectionID/InodeProjectionID、MountEntry、link、rename、symlink、Base POSIX projection。

**実装:** File/Directory/Domainの区別、同一View/Domainのhardlinkだけ許可、Directory/MountEntry hardlink禁止、`st_ino`と`d_ino`の同一Projection生存期間安定、`st_nlink`はprojection-visibleに限る。Symlinkは独立DataIDのPathTextで参照先を解決時に現在Authorityで評価、auto-attach禁止。Cross DomainのBase POSIX rename/linkは`EXDEV`。

**ここで R-03 を確定:** **Runtime MountEntryを実際のMount Graphへ接続し、循環し得る変更を受付ける前**に、`Runtime Mount Graph Acyclicity`の採否と循環・再マウント・View境界の具体規則を設計責任者が確定する。Directory rooted treeとMount Graphを同一規則として勝手に読み替えない。

**完了の定義:** hardlink/renameでDataIDもS権限も変わらない。Symlinkの不可視/未attach先は`ENOENT`、MountによってBase POSIXが暗黙越境しない。

### P9 — Cross-SECID Reclassification・Revocationとの一体化

**対象:** Object.SECID更新、全関連Bindingの旧SECIDドメインからの移設、新ドメインでのPublish、OpenHandle再評価。

**実装:** Cross-SECID Copy/Import（新DataID）とReclassification（同DataID）を区別する。Reclassification時は**全旧Binding**とObject.SECIDを一致して遷移させ、1 Pathだけの部分移行を認めない。既存Handleを新SECID権限で再評価し、System-wide REVOCABLEの成功条件を崩さない。

**ここで R-02 を確定:** **実Reclassificationのauthoritative commit処理を実装する前**に、`ReclassificationとRevoke Barrierの同期一体化`の採否および、Authority移行・Binding publication・旧handle停止の観測上の順序を設計責任者が確定する。

**完了の定義:** Reclassificationと同時に古いBinding/handleが一瞬でも旧SECIDのWriteを許さない。Crash/rollback時のObject.SECIDとBinding集合に部分新旧状態なし。

### P10 — Nativeサービス群・AI/通信連携・性能最適化

**対象:** TUFF-Call、service/account/session、CSE/KeyCSE、CLEAR、Witness/Log/Audit、Tagger、GPU/SIMD、KAIROとのカーネル権限接続。

**実装:** 前工程のKernel Truthを唯一の認可根拠としてサービスを起動。Taggerは分類提案に留めS/Identity/正本の書換権能を付与しない。KAIROは専用リポジトリ・専用会話で改修し、kernel SをKAIROへ第二の正本として複製しない。GPU/MMIO/DMAは専用Policy+S+装置境界に従う。

**完了の定義:** Native CPL3サービスが確定Authorityで稼働し、認可外S情報・鍵・物理I/Oを露出させない。各Subsystem固有の受入テストは個別に実施。**R-01〜06の決定をP10まで先送りしない。**

## 4. R項目の決定予定表（この工程で採否とHOWを確定）

| R | 優先 | **確定ゲート：ここを越えて実装しない** | 既決仕様（再審査しない） | 決定対象 |
|---|---|---|---|---|
| **R-04** Raw Recovery Commit Evidence | 最初 | **P3：永続FMCフォーマット確定前** | Raw ScanでCommitted Currentを一意選定 | どの永続証跡/整合検証/世代比較で一意性を保証するか、候補方式の採否 |
| **R-05** TOD Replica Recovery Convergence | 次 | **P4：TOD replica publication/recovery方式確定前** | 旧または新のいずれかのみを復元 | replica不一致の選定規則、Crash結果との整合、方式採否 |
| **R-01** Per-DataID Publication Serialization | 次 | **P4：同一DataIDのConcurrent Publication解放前** | FMC/TOD原子的Publication | 競合Write・順序・原子的公刊の直列化方式採否 |
| **R-06** Revoked Handle Observable State Freeze | 後段 | **P7：revoked handle APIの外部公開前** | System-wide REVOCABLE、Identity固定、EACCES/SIGBUS相当 | 失効後の観測状態をどこまで凍結するか、方式採否 |
| **R-03** Runtime Mount Graph Acyclicity | 後段 | **P8：動的Mount Graph接続前** | Directory rooted tree、Base POSIX domain越境禁止 | runtime graph cycle禁止の採否、検査・拒否境界 |
| **R-02** Reclassification＋Revoke同期 | 後段 | **P9：Cross-SECID Reclassificationの公開前** | SECID変更の一貫性、全Binding移設、Revoke | Authority遷移とrevokeの同期・publication順序、方式採否 |

**注:** R番号順には決めない。実装依存に従う。R採否の決定に先立ち、対応工程の既決契約・既存コードを再提示することはよいが、AI間の同意、DRの指摘、過去の原稿だけで採用済みにしない。採用しない場合も**既決不変条件を満たす別の具体方式**の決定が必要な工程では、方式未定のまま先行しない。

## 5. 最初の実装投入単位（大規模一括改修を避ける）

| 順 | 実変更のまとまり | 修正対象の中心 | 終了判断 |
|---|---|---|---|
| **C0** | Boot成果物/ランタイム一本化 | `main.rs`、`kernel_runtime.rs`、既存build scripts | 指定boot契約に沿う実起動＋build/test。実装方式の未決があればユーザー決定を先に取得 |
| **C1** | 旧J Generation Authority除去 | `security/s.rs`、`storage/j_generation.rs`、`tests/j_generation_authority.rs` | FolderAdmin非依存、Effective11+Pending0の実体テスト合格。物理FMCは未接続と明記 |
| **C2** | 物理要求キューを実ブロックI/Oに結合 | `storage/physical_rw_queue.rs`、`storage/block_device.rs`、デバイス実装 | `completed`が実完了と一貫し、Flush/Readback・エラー注入で再現できる |
| **C3** | 永続Object正本導入 | 新Genesis/DataID/FMCモジュール | **R-04確定後**にon-disk FMCを実装する |
| **C4** | TOD/Publication正本接続 | 新TOD + commit/recovery | **R-05・R-01確定後**に永続公刊/並行処理を実装する |

C0～C4を終えずにP5～P10の「完成」を宣言しない。各投入単位は**コード変更→build/test→修正→commit**で終了させる。追加の監査文書、dry-run、smoke harnessだけでは完了にならない。

## 6. 設計者の意思決定を要する非R境界

- **P0:** UEFI起動とBOOT-TUFF/ELFの正式な接続仕様。二つのビルド経路の存在をもってAIが片方を勝手に廃止しない。
- **P2:** 物理3N、Device I/O、CSE、鍵・DMA/Flushの実行仕様。暫定Mockを本番永続性とみなさない。
- **P3:** FS_UUID採番、DataID永続Frontier、FMC on-disk ABI。既決のNever-Reuseだけを満たすよう実装エージェントへ独断委任しない。
- **P5:** 再起動を跨ぐJ時刻証跡とN-AC例外を具体化する詳細形式。J Guardの300秒とDataID固定は既決。
- **P7:** Native CPL3実行/ABI、PTE・IPI・Authority epochの同期手段。System-wide REVOCABLEの意味自体は既決。
- **P6/P8:** Binding、Tag Dictionaryの識別子/表現、および名前空間Projectionの詳細形式。意味論はV3に従う。

## 7. このロードマップが意図的に決めていないこと

1. R-01〜R-06の**採用／不採用そのもの**。
2. 物理媒体・鍵・DMA・コミット証跡・ロック・IPIの**個別方式**。
3. 実装担当AIへの**技術方式選択権の委譲**。
4. カレンダー上の納期・工数や、現在の79ファイル全機能完成の宣言。
5. KAIRO-NW / `kairo-sec`自体のリストラクチャ。

**実施境界:** 本書は開発の順序と設計決定ゲートを示す。P0を最初に着手する提案であり、実際のコード変更はユーザーの実装指示を受けて行う。新しいHEADが提示されたら実装事実のみ更新し、V3の設計正本を暗黙に書き換えない。
