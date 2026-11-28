# 【V3】TUFF-OS 総合詳細設計書

**版:** V3.0 — 確定設計の詳細化とBAREMETAL実装対応版  
**統合基準日:** 2026-10-25（JST）  
**上位仕様:** `【V3】TUFF-OS総合基本設計書.md`  
**基準リポジトリ:** `https://github.com/elementary-particles-Man/TUFF-OS-BAREMETAL`  
**参照ブランチ／HEAD:** `feature/p1-kernel-j-generation-authority` / `96bd683654ed7b1cb98d6687401df9703f241f8f`  
**観測資料:** `TUFF-OS-BAREMETAL_SOURCE_SNAPSHOT.md`、2026-10-24、ソース79ファイル  
**文書種別:** 設計契約／実コード突合／未接続境界の識別。**実装・ビルド・実機検証の完了宣言ではない。**

> **拘束:** 本書は既に確定したTUFF-OS契約のHOWを記録する。決定済みでないJournal形式、Commit Evidence符号化、DMA/IOMMU/TLB同期プロトコル等を本書が勝手に採択しない。疑似型、フロー図は「論理契約」を表し、実ソースの存在を示すものではない。DR由来6項目は未採用候補として独立管理する。

---

## 0. 正本、実装、留保の三層表示

本書では次の記号を使用する。

| 区分 | 定義 |
|---|---|
| **[A] FIXED** | 総合基本設計書・群1〜9の確定契約 |
| **[B] CODE** | スナップショットHEADの実コードで観測できる機能 |
| **[C] GAP** | 設計が確定しているがコードへ未接続／未完成の範囲 |
| **[R] RESERVED** | 追加判断・方式選定が未実施の境界。AIが自動的に埋めない |

実行順は**正本の決定→実装→build/test→修正→commit**。本書の生成自体はコード変更ではない。

---

## 1. ソース構造・現状観測

### 1.1 Source snapshot identity [B]

```text
repository_root:
  /mnt/thpdoc/Develop/TUFF-OS/TUFF-OS-BAREMETAL
branch:
  feature/p1-kernel-j-generation-authority
HEAD:
  96bd683654ed7b1cb98d6687401df9703f241f8f
eligible source files: 79
captured source files: 79
source bytes: 195283
```

この情報は**スナップショット取得時点**のもの。GitHubやワークツリーの最新状態を恒久保証するものではない。

### 1.2 実装の主要構成 [B]

| パス | 観測された責務 |
|---|---|
| `TUFF-KERNEL/src/main.rs` | UEFI `#[entry]`、ExitBootServices、BootInfo確立、runtimeへ遷移 |
| `src/boot/boot_info.rs`, `boot/mod.rs` | BootInfoとHandoff Stateの型、基本検証 |
| `src/kernel_runtime.rs` | メモリ/ページング/CPU/割込み初期化、Executor開始 |
| `src/memory/frame_allocator.rs`, `region_allocator.rs` | CONVENTIONAL領域抽出、フレーム割当、4GiB境界の段階的解放 |
| `src/memory/paging.rs` | NXE有効化、疎な2MiB Identity Mapping、CR3更新 |
| `src/memory/heap.rs` | 連続フレームを取得するヒープ基礎 |
| `src/gdt.rs`, `src/interrupts.rs` | GDT/TSS、IDT、PIC、Timer、例外出力 |
| `src/task/executor.rs` | `no_std`非同期タスクのキュー／Waker／待機 |
| `src/cpu/features.rs`, `src/simd/dispatch.rs` | CPU feature検出とソフト/ベクタ境界 |
| `src/gpu/*` | Policy、ABI、DMA validationの一部、Request/Completion Ring |
| `src/security/s.rs` | 2bit×256、USER/EXEC、same/cross認可、SEC権能ガード |
| `src/storage/logical_io.rs` | S認可を入口にした複数の論理I/Oラッパー |
| `src/storage/j_guard.rs` | 300秒J Guard評価および抽象Backend |
| `src/storage/j_generation.rs` | **旧FolderAdminResolver**によるGeneration increment |
| `src/storage/folder_policy.rs` | Normal/AppendOnly内容変換 |
| `src/storage/physical_rw_queue.rs` | `Vec`上の要求キューと完了フラグの基礎 |
| `src/storage/fic.rs`, `db_chunk.rs`, `map_chunk.rs` | 旧/初期Storageモデルの構造体・処理 |
| `TUFF-KERNEL/tests/*` | S、Logical I/O、J Guard、旧J Generation、FrameAllocator等の単体テスト |

※表記上`src/`は`TUFF-KERNEL/src/`に相対。トップルートには`TUFF-SELECTOR`、各種scripts/docs/servicesもあるが、スナップショットの全体treeをそのまま単一の起動済み成果と同一視しない。

### 1.3 ビルド経路の観測 [B]

- `TUFF-KERNEL/.cargo/config.toml`の既定targetは`x86_64-unknown-uefi`。
- `src/main.rs`はUEFIエントリを持つ。
- `TUFF-KERNEL/scripts/build-kernel.sh`は`TARGET`既定`x86_64-unknown-none`、ELF生成/配置を想定。
- `Cargo.toml`にはUEFI/`no_std`依存と`legacy-poc`featureがある。

**[C]** 同一リポジトリ内にUEFI経路とELF引渡し経路が併存している。現時点で単一の全段階完成済みBOOT契約が実行確認されたとは扱わず、既存BOOT-TUFFとのインターフェースが必要な範囲を実装差分として管理する。新たなBoot方式を本書から採択しない。

---

## 2. Early Boot / BOOT-TUFF handoff

### 2.1 上位契約 [A]

```text
Firmware / Boot-TUFF
  → Inert early boundary
  → immutable BootInfo handoff
  → physical key / integrity / device identity gates
  → Armed kernel/runtime boundary
  → Native CPL3 services
```

Hardware Key（MK/TK/PK）、Genesis/CSE、CPL3への移行は旧基本・詳細設計にある後続段階であり、[B]のUEFI BootInfo生成だけで全段階完了を意味しない。

### 2.2 `BootInfo`の実コード項目 [B]

`src/boot/boot_info.rs`は`#[repr(C)] struct BootInfo`として以下を持つ。

```text
memory_map_addr: u64
memory_map_entry_count: u64
framebuffer_addr / framebuffer_size: u64
kernel_cmdline_addr: u64
verified_manifest_digest_addr/len: u64
gpgpu_abi_version: u32
gpgpu_policy_flags: u32
gpgpu_policy_hash_addr/len: u64
tuff_gpgpu_hash_addr/len: u64
shader_policy_hash_addr/len: u64
boot_services_exited: bool
memory_map_captured: bool
kernel_image_addr / kernel_image_size: u64
```

`boot::validate`はメモリマップの有無、フレームバッファの有無に応じ`MinimalSmokeBoot`、`MemoryMapProvided`、`FramebufferProvided`、`FullEarlyHandoff`を返す。

### 2.3 UEFI entryの実行順序 [B]

1. COM1 early serialを初期化。
2. `BootInfo::new()`でカーネル所有ハンドオフ領域を開始。
3. UEFI GOP（存在すれば）からフレームバッファ取得。
4. LoadedImageからkernel image base/size取得。
5. `system_table.exit_boot_services()`。
6. 最終メモリマップdescriptorを静的配列へコピー（現実装上限1024 entries）。
7. `memory_map_addr/count`と終了・取得フラグをセット。
8. 割込みを禁止して`kernel_runtime::enter(&boot_info)`へ遷移。

**[C]** 大域システムのInert/Armed、物理鍵、CSE/Genesisはこの入口で完結しているわけではない。`#[entry]`の存在をSecure Bootの全仕様成立とみなさない。

### 2.4 Kernel runtimeの実コード順序 [B]

```text
assert_secret_fd_boundary_sealed()
→ BootInfo必須情報・image boundsを検証
→ FRAME_ALLOCATOR.init
→ paging::init_paging
→ FRAME_ALLOCATOR.activate_extended_memory
→ heap::init
→ cpu::detect/log_features/enable_simd
→ SimdDispatch::init
→ GDT init
→ IDT + PIC init
→ Executor::new
→ interrupts enable
→ Executor::run
```

`fatal_halt`は`cli; hlt`の停止ループ。上位設計にある全要素の初期化は列挙済みコードにない限り[B]扱いしない。

---

## 3. 物理メモリ、仮想メモリ、割込み、実行

### 3.1 フレーム割当 [B]

`CanonicalFrameAllocator`はUEFI `CONVENTIONAL`領域を取り込み、Kernel Image領域との重複を排除し、物理4GiB下/上を分けて記録する。`RegionAllocator`の最大保持領域数は現実装64、`PAGE_SIZE=4096`。

```text
init_from_ranges()
    ├─ lower-than-4GiB : bootstrap allocation可能
    └─ higher-than-4GiB: extended activationまでは保留

allocate_frame() / allocate_contiguous()
activate_extended_memory()
get_stats()
```

**[C]** これはフレーム割当基礎であり、全資源の寿命管理・free-list/return・所有者単位quotaを完成とみなすものではない。

### 3.2 Paging / NX [B]

`paging.rs`は4-level page tableのための物理フレームを確保し、2MiBページによるIdentity Mapを生成してCR3へ切替える。MemoryDescriptor種別に応じMMIO uncached、一般領域NX等を区別する。EFER.NXE設定コードがある。

**[C]** これはOpen AuthorityのPTE/TLB同期失効、Subject毎のaddress-space isolation、W^Xの全頁粒度検証、CPL3 VMA管理を実装済みとする根拠ではない。

### 3.3 Interrupt / Timer [B]

GDT/TSS、例外ハンドラ、PIC、timer tick count、`SLEEP_QUEUE`のWaker起床基礎が存在する。`ENABLE_TIMER_SIMD_SAVE`はスナップショット上`false`。初期CPU SIMD有効化と、コンテキストスイッチ時の完全保存/復元を混同しない。

### 3.4 Executor / Scheduler [B/C]

`Executor`は`BTreeMap<TaskId, Task>`、`ArrayQueue`、Wakerを持ち、ready queue処理と`enable_and_hlt` idle動作を実装している。`scheduler/task.rs`の`FutureTimerDriven`等は境界型。**[C]** マルチプロセス/CPL3、全スケジューラPolicy、S-aware task authority contextは未完成の接続境界。

### 3.5 SIMD/GPGPU [B/C]

GPU契約は`GpgpuRequestDescriptor`、`GpgpuCompletionDescriptor`、`GpgpuKernelPolicy`、Request/Completion Ring等を持つ。`gpgpu_submit_boundary()`はPolicyでworkloadを判定し、queueへの投入またはRejected completionを返す。`dma.rs`の境界検証には実メモリマップとの照合がStubである旨のコメントがある。**[C]** GPU実機のVulkan runtime、IOMMU含むメモリ安全性、S管理下の機密Buffer転送は別の実装境界。

---

## 4. S機密: データ型と計算 [A/B]

### 4.1 入力表現 [A]

```text
SECID       : u8 (0..255)
SecBitmap   : 64byte = 256 × 2bits
USER-Sec    : SecBitmap
EXEC-Sec    : SecBitmap
permissions : 0/1/2/3 = Deny/ReadOnly/ReadWrite/Admin
```

```text
EffectivePermission(S)
  = min(UserSec.permission(S), ExecSec.permission(S))
```

ビット演算子`&`ではない。権限順序で弱い方を採る。

### 4.2 現行Rust実体 [B]

`src/security/s.rs`は以下の型を持つ。

```rust
pub struct SecId(pub u8);
pub enum SecPermission { Deny=0, ReadOnly=1, ReadWrite=2, Admin=3 }
pub struct SecBitmap { raw: [u8;64] }
pub struct UserSec(SecBitmap);
pub struct ExecSec(SecBitmap);
pub enum InternalDecision { Allow, Invisible, DenyNoData, SuppressNoMutation }
```

`SecBitmap::get()`は`secid/4`をbyte index、`(secid%4)*2`をbit shiftとして当該2bitを読み出す。変更は非公開`set()`、`UserSec::mutate()`と`ExecSec::mutate()`が`AuthorityKind::SecPolicy`に制限する。

現行`authorize_same_secid`のOperationClass判定は以下。

| 操作種別 | 必須Effective S | 不足時InternalDecision |
|---|---|---|
| Lookup/List/Search | `>= 01` | Invisible |
| Read | `>= 01` | DenyNoData |
| Write/CopySame/MoveSame/Remove | `>= 10` | SuppressNoMutation |
| Admin | `== 11` | SuppressNoMutation |

現行`authorize_cross_secid`の要件は以下。

| Cross種別 | 現コード上の条件 |
|---|---|
| CrossCopy / CrossMove | Source==11 AND Destination==11 |
| Export | Source==11 |
| Import | Destination==11 |

これは**現行のコード上の判定**であり、実物DataID採番、移動処理、完全なCross-SECIDトランザクションが存在することを意味しない。

### 4.3 不変のAuthority配置 [A]

```text
Current FMC                      : Object.SECID
BindingDomain Control Record     : Domain.SECID
SEC-managed User Authority Record: UserSec[256]
Executable DataID Current FMC    : ExecSec[256]
```

`AuthorityKind::SecPolicy`は権限制御の基礎型である一方、永続User Authority Record/Executable FMCから実行中SubjectへAuthorityを結合するライフサイクル全体は[B]に含まない。

### 4.4 閉塞条件 [A]

- Namespace可視集合を作る前にSを評価する。
- 判定拒絶後、下流のContent Write、物理queue、J受理時刻、N Pendingを実行しない。
- `00`対象の存在・metadata・S Indexが直接露出しない。
- S設定権能と実Objectに対する`11`権限を混同しない。
- AuthorityをFIC/Binding/Tagへ重複格納しない。

---

## 5. Logical I/O: 現コードと統合後契約

### 5.1 現行の入口 [B]

`src/storage/logical_io.rs`の`LogicalIoBoundary`は以下を公開する。

```text
authorize_same(ctx, resource_secid, OperationClass, callback)
authorize_cross(ctx, source_secid, dest_secid, CrossOperationClass, callback)
execute_policy_secured_write(ctx, ..., policy, incoming, read_current, write_downstream)
enqueue_secured_write(ctx, ..., request, queue)
enqueue_policy_secured_write(ctx, ..., policy, request, queue, read_current)
execute_j_secured_write(ctx, ..., policy, j_policy, j_key, clock, backend,
                        incoming, read_current, write_downstream)
```

`LogicalIoSecurityContext`は`&UserSec`、`&ExecSec`を持ち、callbackは`EnforcementWrapper::execute(Allowのみ呼ぶ)`によって囲われる。`LogicalOutcome`は`Forwarded`/`SuppressedNoMutation`/`Invisible`/`DenyNoData`。

### 5.2 現コードのJ経路 [B]

`execute_j_secured_write()`は以下。

```text
S認可
 → FolderMutationPolicyでPayload Transform
 → JStateBackend.load_state
 → JClock.now_seconds
 → JWriteGuardPolicy.evaluate_guard
 → write_downstream
 → JStateBackend.store_state(last_mutation_stamp)
```

**[C] 明示差分:** `execute_policy_secured_write`、`enqueue_secured_write`、`enqueue_policy_secured_write`等の経路は必ずしもJ Guardを通らない。また`execute_j_secured_write`の`write_downstream`成功とJ State storeは別操作であり、これだけではN+JのFMC/TOD atomic publicationは成立しない。

### 5.3 統合後の必須条件 [A]

```text
Subject/Exec → Current Resource SECID取得 → S Authority決定
  → Object identityに結合したPolicy/Logical Mutation分類
  → J Guard（対象のContent Write）
  → N candidate + J accepted markerの同一新FMC control snapshot
  → Content/Metadataの物理3N確立・検証
  → TOD current locator publication
  → Logical success
```

この図は必須依存関係の論理表現で、具体的な物理書込み順を固定するものではない。既存`FolderMutationPolicy`の`AppendOnly`内容変換を、Directoryに帰属する特権的な「所有権」と誤認しない。対象Object/BindingDomainのPolicyとしての最終配置は別途確定実装が必要。

### 5.4 No-effect rule [A]

S拒否、J Guard拒否、Nの`CR_REQUIRED`、データ/3N検証失敗、publication未完了のとき、**新しいCommitted Contentを観測可能にしない**。S拒否なら下流Callback自体を実行せず、N/Jの正本を消費しない。外部の正確なerror/silent semanticsは各Operation境界に従う。

---

## 6. TOD・FMC・DataIDの論理物理境界

### 6.1 識別契約 [A]

```text
Internal Object Identity = DataID:u64
External Universe Identity = (FS_UUID, DataID)
Existence Truth = TOD[DataID] → CurrentFmcLocator
Object Truth = Current FMC[DataID]
```

DataIDはrename、mount、Tag変更、SECID変更、物理extent変更によって不変。新たなCopy/Importは新DataIDを採番する。FS_UUIDを保った採番フロンティアの巻戻しは禁止。

### 6.2 論理FMC control snapshot [A]

以下は**論理フィールド群**であり、on-disk構造体・byte offsetを確定していない。

```text
Current FMC (DataID=X)
  ├─ identity/generation/integrity
  ├─ Object Type / DirectoryKind
  ├─ Object.SECID : u8
  ├─ Content/Extent references
  ├─ N State
  │    ├─ mode / CommittedRef
  │    ├─ PendingRefs[0..5] / pending_count
  │    └─ N-AC mode state
  ├─ J State
  │    ├─ guard interval
  │    ├─ last accepted logical-write marker
  │    └─ monotonic j_generation
  ├─ Tag[] : (GroupID:u32, TagID:u32)[]
  └─ optional ExecAuthorityControl (executable DataID)
```

TODは`DataID → Current FMC Locator`を担当し、SECIDやTag/Content Hashを正本として重複保持しない。

### 6.3 Publication契約 [A]

```text
CurrentFMC_old
  → new content/candidate/control snapshot生成
  → new FMC世代の3N成立・検証
  → TOD CurrentLocatorへatomic publication
  → CurrentFMC_new
```

- 読者にはfully-oldまたはfully-newのみ。
- FMC候補がディスク上に存在するだけではCurrentにならない。
- 旧Currentは新Currentが確定するまで守る。
- 同一DataIDに対する競合writeやPublicationの物理ロック方式は**[R]**。DRの「Per-DataID Serialization候補」はこの項で採用決定しない。

### 6.4 DataID Allocation Frontier [A]

- 新IDを一度割り当てたら永続Never-Reuse。
- Snapshot Restoreは旧フロンティアの再採番禁止。
- Frontier不明時はReadOnly RecoveryかFork/Re-identity。
- 同じFS_UUIDで独立並列RW禁止。
- 採番符号化、世代の永続配置、crash protocolは詳細方式が未採択（[R]）。

### 6.5 Physical Recovery [A/R]

Raw ScanではTODやTag DBが失われてもFMC候補群からObjectを列挙し、Commit済みCurrent FMCのみを一意選定できなければならない。必要な証跡の具体型（manifest、commit record、generation markers等）は**未決定**。ここに仮のphysical fieldを「採用済み」として持ち込まない。

---

## 7. Namespace Binding Table・FIC・Directory

### 7.1 正本キー [A]

```text
BindingKey {
  ViewID,
  BindingDomainID,
  ParentDirectoryDataID,
  LocalName
} → TargetDataID
```

`BindingDomainControl`は正確に1つのSECIDを持つ。全BindingのTarget Object.SECIDがDomain.SECIDと一致する。Namespace用IDと機密分類用IDは別物。

### 7.2 Tree constraint [A]

- Directoryは単一親（Rootを除く）。MountEntryも同じ制約。
- Directory/MountEntryのHardlink禁止。
- 通常Fileは複数Bindingを持ち得る。
- Binding TableはNamespace Truthを3N永続管理する。
- Pathは`ParentDirectoryDataID/LocalName`連鎖を解決した結果であり正本のキーでない。
- `HUMAN_NAME`はTag Dictionary意味層に属する独立表示情報。

### 7.3 FIC cache [A]

```text
FicKey = (ViewID, BindingDomainID, ParentDirectoryDataID)
FicValue = authoritative Binding Tableから派生した可視dirent高速化データ
```

FICはCache/Derived。FIC全損でNamespace Truthを失わない。Binding Table更新とFIC無効化/再生成の具体方式は実装詳細であって正本逆転の理由にしない。

### 7.4 現コードの境界 [B/C]

`src/storage/fic.rs`の`FileIntegrityCommitment`は`file_id`、`data_checksum`、`metadata_committed`を持つ旧/初期実装の型であり、**群3で確定した「FIC＝Binding派生Cache」の完成実装ではない**。旧名称の存在を上位仕様への型一致と捉えない。`src/storage/folder_policy.rs`も旧Folderベースの内容ポリシーであり、DirectoryがObject Authority正本である証拠ではない。

---

## 8. Projection / Mount / Link semantics

### 8.1 Identity分離 [A]

```text
ViewID:       authoritative namespace/resolve context
ProjectionSpec: projection intent/configuration
AttachSpec:     mount attach条件
ProjectionID:   runtime projection instance
InodeProjectionID: transient per-projection POSIX identity
```

`ViewID`の異なる世界を同一Domain名だけで一体視してはならない。Mount treeは同一Current View内のProjection接続を表すRuntime構造であり、Binding rooted treeと同一ではない。

### 8.2 MountEntry [A]

- DataIDを持つDirectory Objectの特別kind/status。
- 親Domainと同一SECIDを持つ通常のBinding対象。
- 通常のDirectory childを抱えないmount専用object。
- 本体とそのattach先は別の存在レイヤ。
- subjectから見えなくなったとき、明示detachがなければ`Inaccessible` stateを維持し、underlay/fallback露出を禁止。
- Lifetimeが継続する場合のregrantでは同一ProjectionIDへ復帰可能。explicit detach後は新ProjectionID。

### 8.3 Hardlink [A]

**定義:** 複数の明示的Bindingが同一DataIDを指す。TargetObject同一性は変えない。

```text
(ViewA,DomainD,ParentP,"a") → DataID X
(ViewA,DomainD,ParentQ,"b") → DataID X
```

Base POSIX `link`/`rename`は同一ViewIDかつ同一BindingDomainのみ。Directory/MountEntryおよびCross-SECIDは禁止。`st_nlink`は当該Projectionに見える明示的Binding数。POSIX `st_ino`はDataIDそのものを輸出しない。

### 8.4 Symlink [A]

**定義:** Symlink自身が独立DataIDを持ち、そのContentはターゲットパス文字列。

```text
Binding S → Symlink DataID Y
Current FMC(Y).content = "../relative/target"
resolve(Y) → Current View / Mount Tree / Target S Permission
```

- TargetDataIDへの永続Bindingを生成しない。
- シンボリックリンクを保有するだけで能力を付与しない。
- Link先が未attach・不可視ならsubjectにはdangling相当のENOENT。
- Auto-Attachしない。
- Relative symlinkはCurrent ViewのRoot/Traversal制約を越えない。
- Targetが同じDataIDのHardlinkとして追加された場合の効果と、Path文字列のSymlinkの効果を混同しない。

### 8.5 移動・再分類 [A]

| 操作 | DataID | Authority/namespace |
|---|---|---|
| Same-View/Domain rename | 維持 | Binding Key更新、Object J Guardは消費しない |
| Hardlink追加 | 維持 | 同一ObjectへのBinding追加 |
| Same-SECID Cross-Domain | 維持可能 | Base POSIXではなく明示的Namespace transaction |
| Cross-SECID Copy | **Fresh** | Source/Destination双方所定S Authorityを判定 |
| Cross-SECID Reclassification | **維持** | Object.SECID更新・旧全Binding除去・新適合Domainへの一括移行 |
| Import | **Fresh** | 受入先S分類とImport Authorityを満たす |

**[R]** Reclassification transactionとREVOCABLE Barrierを同一Commit単位へ含む物理方式はDR由来の未採用6項目の一つ。既決の「途中のDomain Homogeneity破壊を見せない」は維持する。

---

## 9. N Logical Redundancy / Human Commit-Reject

### 9.1 N状態（論理モデル）[A]

```text
CommittedRef: current readable content
PendingRefs:  P1, P2, P3, P4, P5 (最大5)
pending_count: 0..5
N mode:       logical N / N-AC
```

`PendingRef`は永続候補だが通常Readで見せるCurrent Contentではない。

### 9.2 Write受付遷移 [A]

| 現状態 | 入力 | 結果 |
|---|---|---|
| `pending_count=0..4` | S/J許可のWrite | 候補生成・検証後、P(n+1)登録とJ accepted markerを同一FMC publication |
| `pending_count=5` | 次のWrite | `CR_REQUIRED`、自動Commit/Reject禁止 |
| 任意 | S拒否 | 不可視/抑止。N/J正本変化なし |
| 任意 | J Guard拒否 | N CandidateをCurrentに登録しない |
| 任意 | 3N/Commit失敗 | 現Current FMCは保持。未publish候補はOrphan/cleanup対象 |

### 9.3 Human Commit [A]

```text
latest valid Pending → new CommittedRef
Pending list → empty
new FMC → 3N verify → TOD publish
old states → publication後に安全なreclaim
```

### 9.4 Human Reject [A]

```text
CommittedRef unchanged
Pending list → empty
new FMC → 3N verify → TOD publish
pending candidate → safe reclaim
```

クラッシュ時の未成立Transaction破棄・Orphan処理をHuman Rejectと呼ばない。許可のないAuto-Rejectを導入しない。

### 9.5 N-AC [A]

N-ACは別契約の自動Commit例外。Write受入・新候補検証・CommittedRef更新・FMC/TOD公刊を一体の確定パイプラインにする。N-ACだからS/Jの制御を任意にスキップできるわけではない。

### 9.6 Storage現状 [B/C]

`src/storage/db_chunk.rs`は2bitレコードステータスのbitmap（512 record slots）を持つが、この2bitは**DB chunk allocation状態**であり、S機密の2bit×256やN Pendingと同一ではない。`src/storage/physical_rw_queue.rs`はRAM `Vec`に置く要求キューを実装するが、物理3Nへの永続コミットやFMC/TOD公刊まで完成したものではない。

---

## 10. J Guard / J Generation

### 10.1 J-1 Write Guard [A]

- KeyはObject Identity（Target DataID）でありPath/Folderでない。
- 既定時間300秒。
- 一つのLogical Content Writeを一つのGuard消費単位とする。
- Rename/Namespace MoveそのものはContent Writeではない。
- Last Accepted Logical Write MarkerはCurrent FMCのJ State正本に永続保持。
- Guard拒否時はS/N/FMC/Contentの成立状況と矛盾する下流副作用を生じさせない。

### 10.2 J-1現コード [B]

`src/storage/j_guard.rs`には`JWriteGuardPolicy`、`JWriteGuardState(last_mutation_stamp)`、`JDecision::Allow / Guarded`、`JClock`、`JStateBackend`、`ClockRegression`を定義する。`LogicalMutationClass`に`Rename`、`Move`が残るが**群2の確定設計では純粋Namespace操作はJ消費対象ではない**。このenum値の存在を最新版仕様とは扱わない。

### 10.3 J-2 Generation Update [A]

```text
Input:
  TargetDataID
  Current Object.SECID from Current FMC
  Current USER-Sec, Current EXEC-Sec
  Current FMC pending_count
  Current J generation

Preconditions:
  EffectivePermission(Object.SECID) == Admin (11)
  pending_count == 0
  next_generation = checked current_generation + 1

Effects:
  only J generation advances (new FMC control snapshot)
  no content write
  no N Pending addition
  no J Guard consumption
  no implicit Object rebinding

Commit:
  3N new FMC → TOD atomic publication
```

Renaming・Hardlink・Projection付替えによって認可主体を変えない。Reclassification後は新SECIDで11を要求。root/SECというアカウント名で11判定をバイパスしない。

### 10.4 J-2現コードと差分 [B/C]

現行`src/storage/j_generation.rs`は次の実体を持つ。

```rust
pub trait FolderAdminResolver<Subject, FolderKey> {
    fn is_folder_admin(&self, subject:&Subject, folder_key:&FolderKey)
        -> Result<bool, GenerationUpdateError>;
}

pub trait JGenerationBackend<ResourceKey> {
    fn load_generation(&self, key:&ResourceKey)
        -> Result<JGenerationState, GenerationUpdateError>;
    fn store_generation(&mut self, key:&ResourceKey, state:JGenerationState)
        -> Result<(), GenerationUpdateError>;
}
```

`request_generation_update()`はFolderAdmin確認後に`load_generation`→checked+1→`store_generation`する。以下は**未反映**。

1. Folder AdminをDataID Object.SECID/Effective S=11へ移すこと。
2. Current FMCの`pending_count==0`評価。
3. Generation UpdateをCurrent FMC新世代作成とTOD publicationへ束ねること。
4. Reclassification後の新SECID Authorityの実効判定。
5. 競合更新中の見かけ上のGeneration重複を防ぐ物理公刊境界。

`tests/j_generation_authority.rs`も旧モデルのテストを持つ。これを「新仕様がテスト済み」と記述しない。

---

## 11. S State Placement / Update / Reclassification

### 11.1 S Authoritative Records [A]

| 対象 | 格納正本 | 更新原理 |
|---|---|---|
| Object.SECID | Current FMC Core Object Control | Security Reclassification以外の単独変更禁止 |
| Domain.SECID | Domain Control Record | 全Bindingとの均質性を保持 |
| USER-Sec | SEC管理のUser Authority Record | SEC専管の変更、generation/integrityを持つ永続metadata |
| EXEC-Sec | Executable DataIDのCurrent FMC | rename/Hardlink/Projectionでは変化せず、Copyは別DataID |

### 11.2 Reclassification transaction [A]

```text
DataID X (SECID=A) + all explicit Bindings in A-domains
  → classify destination SECID=B
  → require Source/Destination effective S=11 where applicable
  → plan removal of *all* old-SECID bindings
  → plan migration to B-homogeneous binding domains
  → Object.SECID = B and Namespace Truth migration
  → publish one authoritative consistent state
```

**部分移行は不可。** 同じDataIDが複数BindingDomainに属していても一つのPathだけを勝手に移動してはいけない。Cross-SECID Copyはこれではなく、新DataIDを作る独立操作。

### 11.3 RECOVERY/S Index [A]

`SECID → DataID Universe` S Indexは派生物。失われてもTOD→Current FMC.Object.SECIDから再構築できる。復旧処理に特別な不可視性解除・任意Read許可を作らない。

---

## 12. OpenHandle / REVOCABLEの実行時状態遷移

### 12.1 Handle Identity [A]

```text
OpenHandle H -> DataID X   (不変)
Original Open Mode        (権限再付与で勝手に昇格しない)
Current Authority         (USER/EXEC/Object SECIDで逐次／epochを用いて再評価)
```

Open時のS権限を永続Grant Tokenとして保存しない。`POSIX_STABLE`オプトアウトはV1では存在しない。

### 12.2 Revoke commit [A]

意味論上の完了条件：

1. 新Authority Generationを正本にpublic。
2. 旧Authorityに依存するOpenHandle派生Capabilityをstale化。
3. 旧Generationによる新規I/O／新規page faultを遮断。
4. in-flight file I/Oをcommit前に成立または中止へ収束。
5. 全file-backed mmapに関係するPTEをinvalidate。
6. 関連Address Spaceを実行できる全CPUのTLB shootdown完了を確認。
7. revoke SUCCESS後、旧Authorityのみを根拠とする新規Read/Writeを成立させない。

これは要求であり、現HEADにPTE/TLB shootdownの完成実装があるという意味ではない。lock ordering、IPI詳細、Authority Generation bit幅は詳細方式未決定。

### 12.3 exec / dup / fork / mmap / lock / async I/O [A]

| 派生Capability | 契約 |
|---|---|
| `dup` | 同じTarget Identityへの追加参照。Authorityを複写固定しない |
| `fork`互換経路 | 親由来fdを持ち得ても子自身のCurrent Authorityで再評価 |
| `exec` | EXEC-Sec Transition Barrier。継承fdは新EXEC-Secで再評価、Open Mode昇格なし |
| `mmap` | file-backedはS revoke時にstale＋PTE invalidation＋TLB shootdown |
| `MAP_PRIVATE COW` | anonymous化済みは既取得情報。file capabilityから離脱 |
| async I/O | requestはAuthority Generationに結合し、競合時commit前に成立か中止 |
| locks | revoke後もObjectへ継続効果を与える旧Authority lockを残さない |

原則的にfdのAuthority不足は`EACCES`、mmapの再fault拒否は`SIGBUS`相当。不可視名前空間の`ENOENT`とは観測API境界が異なるので混同しない。

### 12.4 現HEADとの差 [C]

現行`src/memory/paging.rs`と`src/interrupts.rs`はPTE/NXE・PIC/IDTの基礎を持つが、OpenHandle registry、VMA lifecycle、IPI-based TLB shootdown、Authority epoch transition、file-backed PTEの同期失効を備えたREVOCABLE実装の存在は確認できない。

---

## 13. Tag Dictionary / Tag DB / Tagger

### 13.1 Tagの正本 [A]

```text
GroupID: u32
TagID:   u32
Tag pair: (GroupID, TagID) = 8byte

Tag Group Dictionary (per GroupID)
Tag Dictionary (Group-local TagID)
Object Current FMC.Tag[] (authoritative association)
Tag DB (derived inverted index)
```

辞書の意味とタグの関連付けは分離。FMCのTag[]は文字列ではなく整数ペア。Tag辞書自身は独立したDataID-managed 3N ObjectでありTODに載る。

### 13.2 3種類のID空間 [A]

- System Reserved: `0x0000_0000..0x0000_0FFF`。
- Default Semantic: `0x0000_1000..0x0000_7FFF`。
- User Free: `0x8000_0000`から始まるユーザー用空間。
- `HUMAN_NAME`はDefault Semanticの`0x0000_100C`。

GroupID/TagIDはNever-Reuse。12の基本意味軸を持つことは確定しているが、**この資料群では全12軸の名称・ID対応表の原表を取得できなかった**。既決リストを捏造せず、元の群8タグ辞書仕様を正本追補対象として残す。

### 13.3 Tag DB再構築 [A]

```text
for each DataID from TOD:
  read Current FMC metadata (subject authorizationを維持)
  for each (GroupID,TagID) in FMC.Tag[]:
     derived index[(GroupID,TagID)].add(DataID)
```

これは論理表現。一般Subjectへ全DataIDの存在を公開する走査APIではない。Recoveryの権能と通常Subjectの検索結果を混同しない。

### 13.4 Tagger契約 [A]

Taggerは既存辞書から整数Tagを選択するだけ。辞書採番、SECID変更、N/J書込み、Authority昇格を行わない。User Free TagにS/N/Jの制御効果を与えない。

---

## 14. 物理I/Oと3N、CSE、キュー

### 14.1 定義 [A]

- **Logical Write**はユーザーに見える一個の論理トランザクション。
- **Physical 3N**は媒体故障耐性の複製契約。
- **N Logical History**はHuman Commit/Rejectのための保留状態。
- **UQ/HWQ**は物理dispatchのQueueであり、N/J/S正本を持たない。
- **CSE**は内容暗号・マスキングの境界であり、S Authorityを代替しない。

従前基本設計ではHWQはデバイスごと8MiB、圧縮→チャンク化（4KiB）→CSE→UQ/HWQ→3N検証という構成がある。ただしそれを現HEADで全実装済みとしない。

### 14.2 物理処理の成立条件 [A]

```text
authorized logical mutation
   → stable candidate payload / logical metadata
   → required physical encoding, CSE/queue handling
   → 3N copies and metadata verified
   → candidate/new FMC generation verified
   → TOD CurrentLocator publication
   → caller-visible logical success
```

未publication候補をCommitted Truthとして外部へ見せない。Read Priorityやキューバッチングは保証したい性能境界だが、最優先はAuthority/正本整合。

### 14.3 現コード状態 [B/C]

`PhysicalRwRequest`は`request_id`、`data_type`、`issuer_id`、`placement`、`payload`、`completed`を持ち、`PhysicalRwQueue::enqueue()`/`process_next()`を備える。現段階の`process_next()`は完了マーク更新が中心であり、デバイス3NフラッシュやTOD publicationを担わない。

---

## 15. Recoverabilityと派生索引

### 15.1 派生物マトリクス [A]

| 構造 | 正本か | 復元元 |
|---|---|---|
| Genesis | Bootstrap truth | 固有の復旧契約 |
| TOD | Existence truth | Raw Scan/FMC evidenceから再構築可能という要件 |
| Current FMC | Object/control/content truth | 3NとCommit Evidenceを利用した決定論的選定 |
| Binding Table | Namespace truth | 3N authoritative record |
| Domain Control | Domain SECID truth | 3N authoritative record |
| User Authority Record | USER-Sec truth | SEC管理persistent record |
| FIC | Derived cache | Binding Table |
| S Index | Derived index | TOD→FMC SECID |
| Tag DB | Derived index | TOD→FMC Tag[] |
| POSIX inode mapping | Runtime projection | Projection内のObject identity mapping |

### 15.2 Recovery基本順序 [A]

```text
Genesis / physical integrity roots
  → TOD replica recovery or Raw Scan
  → Current Committed FMC selection per DataID
  → Object/Domains/UserAuthority/Binding正本整合検証
  → FIC / S Index / Tag DB等の派生再構築
  → Subjectへ許可済みVisible Universeのみ提供
```

「古いバックアップを戻したがFrontierが不明」の状況で同一FS_UUIDに新DataIDを発行しない。User Human RejectをCrash cleanupの自動操作へ読み替えない。

### 15.3 詳細方式の留保 [R]

Current FMCをraw evidenceから選ぶ具体的commit証跡、TOD replica convergence protocol、Bootstrap allocation self recursion防止アルゴリズムは未選定。要件確定と方式未決の境界を保持する。

---

## 16. Native Runtime、Account、Service、Auditとの接続

### 16.1 Native Runtimeの上位境界 [A]

Linuxの`fork/exec`やPOSIX processを内部Truthに据えず、TUFF Native Rust RuntimeとTUFF-CallによってCPL3側のサービスを接続する。従前のBAREMETAL詳細設計にある主な要素は以下。

- `TuffKernelCall`領域: Console、Auth、Session、Service、Db、Fs、KeyVault、Witness、Log、Kairo、Pal。
- `TuffServiceImage`/`TuffServiceContext`、manifest、dependency、restart policy。
- Native Rust service群: CLEAR、TUFF-DB、Witness/Log/Audit、KeyVault、KAIRO、tbox/tfsh。
- Login/session、root/sys/dev/SEC/USRの権能境界。
- Crash quarantine、Secret memoryのdump禁止/zeroization、救出／Recoveryモード。

これらは**システム設計側の接続契約**。スナップショットの`Executor`一つでサービス群実装済みとみなさない。

### 16.2 AI実行/通信 [A]

AI Executableは特別なSポリシー制限を受ける。データPush/Pull/clean等のAI境界、dev認可の外部通信ゲート、KAIRO True Silent Drop、異常反復操作による一時Authority停止とAuditを連動させる上位契約がある。KAIRO実コードの大規模restructureは別専用会話に属し、本書から任意の新ネットワークプロトコルを制定しない。

### 16.3 Secure Evidence [A/C]

ログ／監査／Witness/CSEは攻撃者にOracleを与えない形で内部証跡を保持する。高機密の復旧・証跡管理で全平文開示を許可しない。実コード上の`kernel_security::assert_secret_fd_boundary_sealed()`はLinux固有fd-introspection ABI不在を表す既存境界であり、総合S機密権限の全実装ではない。

---

## 17. Intentional Divergencesの実装上の契約

| API / 面 | 要求 |
|---|---|
| Namespace lookup/stat/readdir | 権限外は存在しないよう見せる。事後フィルタで元候補を外部生成しない |
| Base POSIX `rename/link` | 同一ViewID・同一BindingDomain、違えば`EXDEV` |
| `st_ino`/`d_ino` | 同一Projection Lifetime内でのみ安定 |
| `st_nlink` | Projection-visible explicit Binding数のみ |
| `symlink/readlink` | 別DataIDのText Path。解決時AuthorityとMountを再評価 |
| `OpenHandle` | Target DataIDを維持、AuthorityはCurrent。System-wide REVOCABLE |
| `exec` | New EXEC-SecへのReauth Barrier |
| `mmap` | file-backed accessのPTE/TLB同期revoke、匿名COWは非遡及 |
| Security Reclassification | DataID継続、SECIDと全Bindingの一括整合 |
| TagQuery | 辞書ID/派生Tag DBを使うがS Visible Universeを突破しない |
| Recovery | Raw Scan、FIC/Index再建はSの存在秘匿を破壊しない |

---

## 18. 実装差分台帳（本版確定時点）

| 設計契約 [A] | 参照できる現コード [B] | 接続差分 [C] |
|---|---|---|
| S 256×2bit、effective min | `security/s.rs` | 永続Authority records、実Subject/EXEC binding |
| S拒否のNo-Effect | `EnforcementWrapper`, `logical_io.rs` | 全IO入口から物理publicationまでの一貫した強制 |
| J Guard DataID永続 | `j_guard.rs`, `logical_io.rs`一部 | Current FMC正本、Rename/Move旧対象の再正規化 |
| J Generation Object-11 | `j_generation.rs`旧FolderAdmin | Object.SECID・S=11・Pending0・FMC/TOD commit |
| N Pending/Human C/R | `db_chunk.rs`等基礎のみ | N State/FMC/物理3N/Publishの完成 |
| TOD/Current FMC | `fic.rs`等初期Storage型 | 正本実装、FMC世代、Atomic Publication |
| Binding Table/FIC派生 | `fic.rs`旧型 | 4元Binding Key、3N Namespace、FIC再生成 |
| DataID Frontier | 一部`u64`識別型 | FS_UUID、一意発行、Never-Reuse／Fork規則 |
| Projection/Mount/Hardlink/Symlink | Kernel骨格のみ | View・Domain・MountEntry・POSIX射影実装 |
| Tag Dictionary/Tag DB | 不在または未確認 | Group/Tag辞書正本、FMC Tag[]、派生Index |
| System-wide REVOCABLE | `paging.rs`, `interrupts.rs`基礎 | Handles/VMA/TLB shootdown/epoch/quiesce |
| Bootinfo/Memory/NX | `main.rs`, `kernel_runtime.rs`, `memory/*` | Inert/Armed key gate、native CPL3実行 |
| GPGPU/SIMD | `gpu/*`, `simd/*` | 実デバイス・Context・DMA safe boundary |
| KAIROとの通信S Authority | 本Repo外 | 専用KAIROリファイン。カーネルAuthorityの別正本化禁止 |

この表は採点表ではなく、**確定仕様と2026-10-24 snapshotの事実の差を失わないための索引**である。

---

## 19. 既存テストに対する契約対応

現ソースに存在するテスト：

- `tests/s_permission.rs`: `SecBitmap`、USER/EXECのmin、same/cross認可等。
- `tests/logical_io_s_gate.rs`: S gate後のcallback抑止/forward。
- `tests/j_write_guard.rs`: 300秒Guard、clock/backend等。
- `tests/j_generation_authority.rs`: **旧Folder Admin**モデルのGenerationテスト。
- `tests/folder_mutation_policy.rs`: Normal/AppendOnly payload変換。
- `tests/frame_allocator.rs`: Region/Frame allocationの基本。

**[C]** 今後の実装では確定仕様に接続する際、当該テストを更新する。テストファイルの存在はPTE/TLB RevokeやFMC/TOD atomic publicationが既に試験・合格していることを示さない。現環境ではビルド/テスト未実行。

### 19.1 設計上の最小受入シナリオ [A]

- USER11/EXEC00→実効00、USER01/EXEC10→実効01（bitwise ANDの誤実装不可）。
- S不可視Objectはlookup/list/searchから見えず、Write拒否後にContent・N/J・物理queueを汚染しない。
- RenameしてもDataIDとJ Guard markerとExec Authorityが変わらない。
- 同一View/Domain Hardlinkは同じDataID、別Viewまたは別Domain Base POSIX Link/Renameは`EXDEV`。
- Symlinkの未attach/不可視先はAuto-Attachせず`ENOENT`。
- Pending5中Write6は`CR_REQUIRED`、Human RejectでCommittedは維持。
- J GenerationはEffective11+Pending0だけが+1でき、Folder Adminだけではできない。
- Old/NewのどちらかへしかFMC/TOD crash recoveryできない。
- Revoke SUCCESS後に旧Authority I/O、file-backed mmap read/writeが成立しない。
- DataID Frontier喪失時に同じFS_UUIDで新ID再発行しない。

これは**設計上の確認契約**。これらをすべて既にテスト済みと報告してはならない。

---

## 20. DR由来の追加候補（非採用・明示的留保）

以下は今回のV3へ**実装判断として組み込んでいない**。

| 番号 | 候補 | 既決事項と区別する点 |
|---|---|---|
| R-01 | Per-DataID Authoritative Publication Serialization | 新しい具体的競合直列化方式は未採用。Atomicity要件自体は既決 |
| R-02 | ReclassificationとRevoke Barrierの同期一体化 | ReclassificationのGlobal ConsistencyとREVOCABLEは既決。物理統合方式は未採用 |
| R-03 | Runtime Mount Graph Acyclicity | Binding rooted treeとRuntime Mount topologyは別。Runtime cycle抑止追加は未採用 |
| R-04 | Raw Recovery Commit Evidence | Currentを一意選定する要件は既決。証跡方式は未採用 |
| R-05 | TOD replica Recovery Convergence | Fully-old/fully-newは既決。Replica選択具体方式は未採用 |
| R-06 | Revoked Handle Observable State Freeze | S不可視性の延長候補だが、特定observable固定方式は未採用 |

これらを「監査で指摘されたので必ず実装」「三者合意により確定」として他項へ混入させない。設計責任者による採否があるまではこの節から移動しない。

---

## 21. 詳細設計の実装運用境界

1. **設計書は実装成果ではない。**「完了」はコード変更、ビルド、テスト、修正、必要なcommitがある場合だけ使用。
2. コード変更は対象ファイルと具体的契約が特定された実装命令として行う。
3. 現HEADにある実体を先に読み、不要な全量作り直しは行わない。
4. Dry-runや追加監査文書を本体実装の代わりにしない。
5. 設計責任者の未採択事項をAgentに判断させない。
6. 原則としてKAIRO-NWのSec crateリストラクチャは別会話。本会話はBAREMETALのKernel Truthとその実コード。
7. Snapshot以後のcommitを導入する際は新HEADに基づいて[B/C]を更新する。設計[A]は暗黙に書き換えない。

---

## 22. 出典・継承記録

- `【V3】TUFF-OS総合基本設計書.md`（本詳細書の上位契約）
- `TUFF-OS 総合基本設計書.md`／従来V1 Integrated系列（上流史料。旧Folder Admin、旧FIC役割等はV3に置換）
- `TUFF-OS BAREMETAL 詳細設計書 v0.2`（Boot/Runtime/Service/CSE/KeyVault等の責務基底）
- TUFF-OS開発会話記録（2026-10-23〜24、群1〜9、9群上流依存、訂正境界）
- `TUFF-OS-BAREMETAL_SOURCE_SNAPSHOT.md`（HEAD `96bd683...`、79ソース、cat全文）
- `tuff_kernel.md`（Gemini現行実装突合、参考資料）
- `TUFF-OS Architecture Audit Review.docx`（採用決定ではなく論点抽出資料）

**本版での詳細設計の到達点:** 既存9群の意味論・正本配置・Operation contractと、BAREMETAL現行実装の具体的な接続箇所を、設計変更を創作せずに一文書へ集成した。未採用6候補、方式未確定領域、未実装機能は上位契約を守るために明示的に区別した。
