# 【V3】TUFF-OS 総合基本設計書

**版:** V3.0 — 統合確定仕様版（現時点で確定した基本設計の集成）  
**統合基準日:** 2026-10-25（JST）  
**実装観測基準:** `elementary-particles-Man/TUFF-OS-BAREMETAL`、`feature/p1-kernel-j-generation-authority`、HEAD `96bd683654ed7b1cb98d6687401df9703f241f8f`、2026-10-24取得スナップショット  
**文書種別:** 正本となる基本設計仕様／実装完了宣言ではない

> **適用規則:** 本書で「確定」と記載するのは既存のTUFF-OS設計系列で閉じた設計原則と、本版でそのまま再統合した内容である。DR/GPT由来の6つの追加検討項目は採用決定ではない。実装の有無は実コードで判定し、設計の確定と混同しない。本書の再編集・仕様変更・未確定事項の採否は設計責任者の明示指示による。

---

## 0. 文書体系・適用範囲・情報の優先順位

### 0.1 文書体系

- **【V3】TUFF-OS総合基本設計書（本書）:** OSの世界モデル、権限、正本、不可変契約、意図的仕様差を定義する。
- **【V3】TUFF-OS総合詳細設計書:** 本書の正本配置、処理順序、状態遷移、実装モジュール対応、実装済み／未実装を記載する。ただし未承認の実装方式を確定させない。
- **TUFF-OS-BAREMETAL実ソース:** 何が実装されているかの唯一の観測基準。実コードが本書と違う場合は「実装差分」であって、本書の既決仕様が自動的に変更されたわけではない。
- **TUFF-KAIRO実ソース:** ネットワーク実装の観測基準。KAIRO-NW/kairo-secのリファインは別系列の作業とする。

### 0.2 基本設計上の確定と詳細未決の区別

本書は**確定済みの契約を統合してファイナライズした版**である。具体的なオンディスク符号化、TLB IPI方式、Raw-Recoveryのcommit evidence形式、競合ロック方式など、従前から方式が確定していないものは「未確定／詳細設計境界」として保全する。候補を既決へ昇格させない。

### 0.3 開発の基本線

Linux/Windows互換環境、PAL、コンテナ、POSIX互換性は必要な場面で使う**射影・接続層**であり、ベアメタルOSの存在正本・セキュリティ正本・実行モデルを決めない。

---

## 1. 存在意義と最上位原則

TUFF-OSは、既存Linuxカーネルを流用せずハードウェア直上から構築する、独立したRust主体のベアメタルOSである。目標は**存在、命名、権限、実行、監査、物理配置を互いに同一視しないこと**、および許可されない操作を結果生成より前の境界で成立不能にすることである。

1. **主客反転:** ObjectはPathやFolderに所有されない。Objectの存在が主、Namespace/Projectionは従。
2. **正本の一意性:** 同じ意味のAuthorityや状態を複数の権威ある表へ重複配置しない。
3. **Unauthorized = Invisible:** Subjectに権限のない対象は存在・検索結果・メタデータを漏らさない。列挙してから隠す事後フィルタは禁止。
4. **IdentityとAuthorityの直交:** DataIDは権限や名前の変化で別Objectにならない。OpenHandleはIdentityを保持するがAuthorityを永続保持しない。
5. **機密と整合性の不可分な実行境界:** 無権限要求で下流処理・物理変更・N/J状態消費を起こさない。
6. **観測事実優先:** 設計書中にある機構も、実コードで未確認なら「未実装／未確認」と表記する。

### 1.1 四つの直交世界

```text
Core Object Truth
  Genesis → TOD → (FS_UUID, DataID) → Current FMC → Content

Namespace Truth
  ViewID + BindingDomain + ParentDirectoryDataID + LocalName → TargetDataID

Authority Projection
  Current Object.SECID + USER-Sec + EXEC-Sec → Visible/Accessible Universe

Runtime / POSIX Projection
  Current View / Mount Tree + ProjectionID + InodeProjectionID + OpenHandle
```

この四層は重なり得るが相互代替しない。特にタグ辞書、FIC、Path、inode、ネットワークPアドレスをDataIDそのものにしない。

---

## 2. OS権能と信頼境界

### 2.1 権能分割

- **root:** システム構成・導入・ストレージトポロジー等。
- **sys:** 保守、バックアップ、リストア、障害復旧等。S機密の通常変更権限を暗黙取得しない。
- **dev:** 装置・ドライバ・ハードウェアおよび通信開通の管理。
- **SEC:** セキュリティポリシー、USER-Sec/EXEC-Secの変更権限、監査関連の専管権能。
- **USR:** アカウント・ユーザー管理。

root/sys/devは直接ログイン系、SEC/USRは機能別サブルート。`sudo`は別人格を無制限に重ねる手段ではなく、ネストしたサブルート権能の累積は禁止する。特殊アカウント名のみでObjectに対するS=11またはJ Generation Authorityは生じない。

### 2.2 実行主体

実行時のアクセス主体は、少なくともAuthenticated UserとExecuting Binaryの組で定まり、Sは両者の弱い権限に制約される。AIであるか人間であるかはこの下限を迂回する理由にならない。

### 2.3 監査と通信

操作監査は内部で保持し、拒否理由・対象存在・検出段階を権限のない外部主体へ露出させない。KAIROのTrue Silent Dropはネットワークでの対応原則であるが、KAIRO-NW内部の再設計は本書の実装スコープ外とする。AIのファイル権限とネットワーク通信権限は別のAuthorityであり、`dev`側の通信開通要件をSのRWだけで代用しない。

---

## 3. TUFF-FS/DBのオブジェクト存在モデル

### 3.1 Genesis / TOD / FMC

- **Genesis:** ストレージ世界のブートストラップ起点。従前の基本設計では物理LBA 0の4096-byte固定ブロックを起点とする。
- **TOD（TUFF Object Directory）:** `DataID → Current FMC Locator`の**存在正本**。TODへSECID、タグ意味、ディレクトリ名、N/J/S操作正本を持ち込まない。
- **FMC:** ObjectのCurrent metadata/control snapshotと内容参照の正本。内容状態、N/J状態、Object SECID、Tag[]等の必要な制御情報を持つ。
- **Content:** 物理チャンク／extent等から成るObject内容。実体の物理位置はDataIDの同一性ではない。

TUFF-FSはオブジェクトストア／名前空間／DB機能を内包する設計であり、一般的な「ディレクトリ階層がデータの所有者」のモデルに戻さない。

### 3.2 DataID Identity Contract【群7】

1. FS内部Object Identityは**`DataID: u64`**。
2. システム外の一意性は**`(FS_UUID, DataID)`**で表す。
3. DataIDは割り当て後**Never-Reuse**。削除、障害、バックアップ復元を口実に再利用しない。
4. 同じFS_UUID内の採番フロンティアは退行させない。最新フロンティアを確実に復元できなければ同一FS_UUIDで新規DataIDを発行せず、ReadOnly recoveryまたはFork/Re-identityを行う。
5. 同じFS_UUIDの独立した複数RW宇宙は同時に成立させない（FS Universe Singularity）。
6. rename、namespace move、hardlink、Projection再接続、SECID reclassificationでは対象DataIDを保つ。
7. **Copy/Importは新しいDataID**を発行する。Cross-SECID CopyとReclassificationを混同しない。
8. u64の内部bit packing、allocator実装、永続Frontier配置は詳細設計境界。

### 3.3 確定済みの物理正本契約

FMC世代の更新はin-place書換えで既存Currentを破壊せず、新たなFMC候補を3N確立・検証後、TOD側のCurrent Locatorへ公刊する。Publicな正本状態は旧か新のいずれかに収束し、中間状態を見せない。

---

## 4. Namespace Truthと名前空間【群3】

### 4.1 Authoritative Binding Key

```text
(ViewID, BindingDomainID, ParentDirectoryDataID, LocalName)
    -> TargetDataID
```

- `ViewID`はResolution ContextかつAuthoritative Binding集合の識別。
- `BindingDomainID`は名前空間の一意性・可視性境界であってSECIDではない。
- `ParentDirectoryDataID`は親Directory Objectの不変Identity。
- `LocalName`はNamespace内の局所名。
- `TargetDataID`が参照される実体である。

**FullPathを正本キーにしない。** `HUMAN_NAME`は独立の表示・意味Tagであり、rename時に`LocalName`と同期する義務はない。

### 4.2 Directory/Binding不変条件

DirectoryおよびMountEntryは単一親のRooted Treeを形成する。Directory/MountEntryへのhardlinkは禁止。通常Fileは複数Bindingを持てる。名前空間の真実（Binding Table）は3Nの永続正本であり、FMCやFICからPathを逆生成する方式にはしない。

### 4.3 FICの最終役割

FICはBinding Tableから生成できる**完全派生・再構築可能な高速化アクセラレータ**であり、名前空間の正本ではない。

FICの主要なcache-keyは以下。

```text
(ViewID, BindingDomainID, ParentDirectoryDataID)
```

FIC全損時はBinding Tableから再構築する。FIC内にSECID・J・N・タグ意味・Object Typeの独立な正本を保持しない。

---

## 5. S機密の基本構造【群5・群4・群9】

### 5.1 Resource側SECID

1 DataID-managed Objectは**単一の`SECID: u8`（0..255）**を持つ。多重所属をSECIDで表現しない。多面的意味分類はTag/Propertyへ分離する。

### 5.2 512-bit Bitmap × 2

各主体が持つ`USER-Sec`、各実行バイナリDataIDが持つ`EXEC-Sec`は、それぞれ256SECID×2bit＝64byte。権限値は`00 Deny`、`01 ReadOnly`、`10 ReadWrite`、`11 Admin`。

```text
EffectivePermission(secid)
    = weaker(USER-Sec[secid], EXEC-Sec[secid])
    = min(USER-Sec[secid], EXEC-Sec[secid])
```

ここで`min`は権限順位の最小を意味し、普通のbitwise ANDではない。`11`は万能権限ではなく、対象ObjectのそのSECIDに対するAdminであり、別の権能境界を自動的に突破しない。

### 5.3 四種のAuthority正本

| 正本の種類 | 格納先 |
|---|---|
| Object SECID | 対象DataIDのCurrent FMCのCore Object Control Field |
| BindingDomain SECID | Domain Control Record |
| USER-Sec | SEC管理下の永続User Authority Record |
| EXEC-Sec | 実行ファイルDataIDのCurrent FMCのExec Authority Control |

FIC、BindingRecord、Projection、TODにはこれらと競合するAuthority正本を持たせない。`SECID → DataID集合`は再構築可能なS Indexであり正本ではない。

### 5.4 Domain Security Homogeneity【群4】

```text
1 SECID : N BindingDomains
BindingDomain != SECID
forall Binding B in Domain D:
    Object.SECID(B.TargetDataID) == DomainControl(D).SECID
```

異なるBindingDomainが同じSECIDに所属することはあり得る。したがってCross-DomainとCross-SECIDは同義ではない。

### 5.5 不可視性

不可視対象はLookup/List/Search/Metadata結果へ入れず、権限のない主体へ存在を露出させない。Subject-relativeのVisible Universeを構成してからQuery/Traversalする。無権限Writeは内容・N/Jを変更しない。戻り値の詳細を決めていない操作について「成功偽装」や「ダミー値」と断定しない。

---

## 6. Projection/Mount/リンク意味論【群6】

### 6.1 ViewとProjection

`ViewID`（正当なBinding集合・解決コンテキスト）、`ProjectionSpec`（構成）、`AttachSpec`（接続条件）、`ProjectionID`（Runtimeインスタンス）を分離する。`InodeProjectionID`は同一Projectionインスタンス生存期間中一貫するが再起動跨ぎの永続性を約束しない。

### 6.2 MountEntry

MountEntryは、通常のNamespace Bindingで到達可能な**DataID-managed Directory Objectの特殊kind/status**。親BindingDomainと同じSECIDに属し、通常Childを持たない。実際の接続先はRuntime Projection Mount Treeが持ち、Binding Rooted Treeとは別世界とする。

Authority消失で明示的detachがされていなければ、Projectionは`Inaccessible`状態を維持し、**ENOENT／No-Underlay-Fallback**を守る。再grantで同じProjectionIDを再利用できるのはそのLifetimeが明示的detachで終わっていないときだけ。detach後の再attachは新ProjectionID。

### 6.3 Hardlink

Hardlinkは単一DataIDへの**複数の明示的Namespace Binding**。普通のFileに限る。

- Base POSIXの`link`/`rename`は**同じ`ViewID`かつ同じ`BindingDomain`**の内部でのみ許可する。
- Directory/MountEntry Hardlink禁止。Cross-SECID Hardlink永久禁止。
- 同一Objectを複数のBindingDomainから参照するときも、Domain Security Homogeneityを壊さない。
- `st_nlink`は**当該Projectionに見える明示的Binding数**。不可視世界のBinding数やタグ一致件数は含めない。
- `d_ino`、`st_ino`は同一Projection内で同じDataIDに一貫して対応するが、内部DataIDの永続IDをそのまま外部へ晒さない。

### 6.4 Symlink

Symlinkは自身に独立DataIDを持ち、内容に**任意のターゲットパス文字列**を格納するObject。Hardlinkと異なり、対象DataIDへのAuthoritative Bindingを追加しない。

- Symlinkの文字列はCapabilityでもAuthorityでもない。
- 解決はCurrent View/Mount Tree/Effective Sで動的に再評価する。
- 対象ProjectionがCurrent Viewへattachされ、対象ObjectにEffectivePermission≥01がある場合だけ到達できる。
- Auto-Attach、下層Underlay露出、アクセス拒否の存在オラクルは禁止。
- 見えない／attachされていないターゲットはsubjectからdangling相当の`ENOENT`。相対パスもCurrent Viewの解決境界に従う。

### 6.5 Cross操作

| 操作 | 基本契約 |
|---|---|
| 同一View・同一DomainのBase POSIX rename/link | 許可可能。通常Operation/Mode/S Authorityを満たすこと |
| 異Viewまたは異DomainのBase POSIX rename/link | `EXDEV`、暗黙越境禁止 |
| Same-SECID Cross-Domain | 明示的Cross-Domain namespace transaction。Reclassification不要 |
| Cross-SECID Copy | Source/Destinationの各所定Authorityを満たし、新DataID生成 |
| Cross-SECID Reclassification | DataID維持、Object.SECID変更と全既存Bindingの新Domain側一括移行／旧側除去を不可分に扱う |

Reclassificationにおける旧OpenHandleのAccessibilityは新SECIDで再評価し、旧Authorityを保存した抜け道を許さない。

---

## 7. N/J状態保全【群9・群2】

### 7.1 二種類の「N」を混同しない

- **物理3N:** 物理Replicaの検証・耐媒体障害のための冗長性。
- **論理N:** Committed stateと、Human Commit/Reject前の最大5個のPending Candidateを保持する履歴・保全機構。設定レンジは従前の1N〜3N（標準3N）。

論理Nは`CommittedRef + P1..P5`を持ち、通常ReadはCommittedRefを読む。Pendingは存在するがCurrent Committed Contentではない。P5後の次Writeは`CR_REQUIRED`でブロックし、自動Commit/Rejectしない。Human Commitは最新PendingをCommittedへ、Human Rejectは全Pendingを破棄し旧Committedを保全する。N-ACは所定のストリーミング向け自動Commit例外。

### 7.2 J Write Guard

J-1は対象DataID単位のLogical Write Guard。既定300秒。単一の論理Writeを一回として数え、物理ブロック数・renameによるPath変更では回避できない。Guard timestampは再起動を跨いで保持する。

**純粋なNamespace rename/moveはJ Guardの消費対象ではない。** J Guardはコンテンツ更新のIdentityに結合し、旧FolderベースのJ意味論を復活させない。

### 7.3 J Generation Authority【群2】

1. `j_generation`はTarget DataIDのCurrent FMCに結合する。
2. Generation Updateには`EffectivePermission(Object.SECID) == 11 Admin`が必要。USER/EXECの両方が11。
3. root/sys/dev/SEC/USRという名前だけでは更新権限を得ない。
4. Generation Updateは**通常Content Writeではなく**、N Pendingを生成せず、J Guardも消費しない。
5. `pending_count == 0`が必須。Pendingがあれば先にHuman Commit/Reject。
6. `generation := generation + 1`のみ。再利用・任意ジャンプ・退行禁止。
7. Reclassification後は新Object.SECIDのS Authorityで判定する。

### 7.4 N/JのAuthoritative Placement【群9】

N/Jの唯一の正本は**Current FMC内のObject-local Control Snapshot**。J accepted markerとN Pending登録は**同一のFMC publication**で不可分に更新する。FIC、Binding、Projectionや独立N/Jテーブルへ正本を二重化しない。Human RejectはHumanによる操作であり、クラッシュ時orphan掃除をHuman Rejectと呼ばない。

---

## 8. Tag Dictionary / Tag DB【群8】

### 8.1 用語と役割

**Tag Group Dictionary / Tag Dictionary（タグ辞書）**に用語を統一し、Windows設定DBを想起させる`Registry`を使わない。

```text
Tag Group Dictionary  : 人間語・意味・alias ↔ GroupID:u32
Group-local Dictionary: 人間語・意味・alias ↔ TagID:u32
FMC.Tag[]             : Object → (GroupID:u32, TagID:u32)[] 〔正本〕
Tag DB                : (GroupID, TagID) → DataID集合 〔派生索引〕
```

Hot PathのTag値は8byte固定整数ペアであり、検索/解決で意味の文字列比較を必須としない。

### 8.2 辞書とタグの境界

- 辞書自身は独立したDataID/TODで列挙可能な3N永続正本Object。
- GroupID/TagIDはNever-Reuse。正本の改廃で識別子を使い回さない。
- System Reserved、Default Semantic、User Freeの3領域を分離する。User Free先頭は`0x8000_0000`、`HUMAN_NAME`は`0x0000_100C`の意味グループに属する。
- 初期辞書の**12基本意味軸**を保持する。ただし名称・予約コードの全表はこの会話で確認できた断片に存在せず、未確認の11軸を捏造しない。元の群8確定辞書表を取り込み対象とする。
- Taggerは辞書に存在する値を**選択**する無権限ワーカーであり、S/N/J正本や辞書採番を自律的に書き換えない。
- User Free TagおよびSystem Tagは制御権限を付与しない。
- SECID、USER-Sec、EXEC-Sec、N/J、Integrity、Physical Layout等をタグへ降格させない。
- Tag DB全損時はTOD→全DataID→Current FMC→Tag[]で再構築する。

---

## 9. Open Authority / Runtime Capability【群1】

### 9.1 唯一の適用ポリシー

**V1 Subject-facing Open Authority Policy = System-wide REVOCABLE**。Object、SECID、Open、Process単位でPOSIX_STABLEを選ぶOpt-outは禁止。

```text
OpenHandle → Target DataID 〔不変Identity〕
Accessibility = Current S Authorityにより変化
```

### 9.2 Revokeの同期契約

`revoke commit SUCCESS`は、新Authority Generationのpublication、派生Capabilityのstale化、旧Authorityによる新I/O/page fault開始遮断、in-flight I/O quiesce、file-backed mmapのPTE invalidation、実行し得る全CPUのTLB shootdown完了、および旧Authority由来の新規取得・書込み不能が成立してからのみ返す。

- `dup`/`fork`/`exec`/async I/O/lock/mmapはAuthorityを洗浄・固定する抜け道にならない。
- `exec`はEXEC Authority Transition Barrier。継承Handleは新EXEC-Secで再評価。Open Modeを後から昇格させない。
- Cross-SECID Reclassification後は新SECIDで再評価する。
- file-backed `MAP_SHARED`およびCOW未成立の`MAP_PRIVATE`はrevoke対象。
- COW済みanonymous private pageや`read()`後のコピー済みデータは「既取得情報」であり、遡及消去の対象外。
- 原則として、既存fdのAuthority不足は`EACCES`、file-backed mmapの再fault失敗は`SIGBUS`相当。Target DataIDを別IDへrebindしない。

Revoke後のエラーから背後の変更を推測できるかというObservable State Freezeは、別途DR由来の**未採用検討項目**であり既決へ昇格させない。

---

## 10. Boot / CPU / Memory / Runtime

### 10.1 Boot

UEFIで起動し、信頼されたブート情報、メモリマップ、カーネルイメージ範囲を検証する。既存設計にはInert→Hardware Key認証→Armed Boot→Native Runtimeの段階がある。USB物理鍵（MK/TK/PK）、CSE、Genesis検証、Native CPL3移行は上位契約であり、現在のカーネルスナップショットにすべて実装されているとは見なさない。

### 10.2 カーネル内部

- Rust `no_std + alloc`主体。低レイヤunsafeはメモリ管理、割込み、MMIO、I/Oポート、実ハードウェアとの必要境界に限定し、境界を説明可能にする。
- Frame/Region Allocation、Paging/NX、Interrupt/Timer、Task Executor、PCIe/Driver、Storage、GPU/SIMDは段階的実装対象。
- Kernel TruthとRuntime/Serviceの責務を分離する。Linux process/ptrace/procfs/sysfs/systemd/全POSIX ABIを設計正本にしない。
- キー・平文・Audit情報のメモリ露出とDMA経路はS/装置Authorityに従い制限する。

### 10.3 Native実行系

TUFF Native Rust Runtime、TUFF-Call、service manifest、tbox/tfsh、login/session、CLEAR/Witness/Log/Audit/CSE/KeyCSEは別責務の連携部品。これらの実行サービスが存在することと、BAREMETALリポジトリに完成実装が存在することを混同しない。

---

## 11. 物理Storage Pipelineと障害復旧

### 11.1 論理Writeの責務順序

```text
Subject / Executable S判定
  → J Guard（対象Logical Writeの場合）
  → N候補生成／N-AC判定
  → logical content構成
  → 必要な圧縮・チャンク化・CSE
  → UQ / device HWQ
  → 物理3N確立・検証
  → J accepted marker + N stateを含む新FMC正本作成
  → TOD Current FMC Locator atomic publication
  → 成功応答
```

これは**意味論的な責務順序**であり、メモリ内構築と物理書込みの細かな並行・前後関係、UQ/HWQの実装構造を本書で確定するものではない。失敗要求でN/J stateを消費せず、3N・publication未完成なら論理成功を報告しない。

### 11.2 六つの正本不変条件（先行確定）

1. **Bootstrap Allocation Boundary:** TOD拡張やfreespace metadata更新が通常allocatorへ自己再帰しない。
2. **Raw-Recovery Current Selection:** 全TOD喪失時、Raw Scanで同一DataIDの複数FMC候補からCurrent Committed FMCを外部Indexなしに決定論的に選べる。
3. **FMC→TOD Publication Atomicity:** 停電後の復元結果はfully-oldまたはfully-newのみ。
4. **ViewID Semantics:** 正本Binding集合のViewIDと実行射影ProjectionIDを混同しない。
5. **InodeProjection Identity:** 同一Projection生存期間内の`d_ino/st_ino`一貫性を保つ。
6. **Base POSIX Cross-Domain Boundary:** Base POSIXの暗黙的越境を認めない。

上記は**要件として確定**している。一方、Raw Scan commit evidenceの具体フィールド、FMC/TODの物理トランザクション方式、Bootstrap allocatorの具体アルゴリズムは未確定の実装方式であり、旧稿に書かれた「静的領域」「固定フィールド」等を確定方式として復活させない。

### 11.3 復旧と機密

復旧時でもS機密・不可視性を緩和しない。`S Index`、`Tag DB`、`FIC`等の派生物は正本から再建する。Human Rejectと障害中の未publication Orphan cleanupは別操作。復旧のために主体へ全SECIDの平文を無制限開示しない。

---

## 12. Intentional Divergences / Compatibility Non-Goals

| 項目 | TUFF-OSの既決仕様 |
|---|---|
| データ実体 | パスではなくTOD/DataID/Current FMCが正本 |
| 名前と表示 | `LocalName` ≠ `HUMAN_NAME`。同期不要 |
| 拒絶 | Unauthorizedは不可視・No-Effect。詳細応答は操作境界ごとに規定 |
| ID | DataID永続、`InodeProjectionID`はProjection寿命内のみ |
| リンク数 | `st_nlink`はProjection-visibleな明示Binding数 |
| Base POSIX | `(ViewID, BindingDomain)`内に閉じ、暗黙Cross-Domainは禁止 |
| Hardlink | 正本Bindingの追加。Directory/MountEntry/Cross-SECIDは禁止 |
| Symlink | 独立DataIDのパス文字列。権能ゼロ・動的解決・Auto-Attach禁止 |
| 既存fd/mmap | System-wide REVOCABLE。POSIX_STABLE opt-outなし |
| 既取得情報 | revokeで匿名COW/コピー済みバイトを消去しない |
| Linux依存機構 | Linux eBPF/LSM/XDP、procfs等をネイティブカーネルの前提にしない |

---

## 13. 実装観測の基準（2026-10-24 Snapshot）

スナップショットで確認されたのは79対象ソースファイルの静的内容。`TUFF-KERNEL/src/security/s.rs`には2bit×256のSecBitmap、UserSec/ExecSec、`min`実効権限、same/cross認可、SEC専管変更、EnforcementWrapperが存在する。`src/storage/logical_io.rs`にはS-gated writeとJ Guardを通る個別経路が存在するが**全Write共通のJ/N/FMC atomic publicationは未成立**。`src/storage/j_generation.rs`には旧FolderAdminResolverが残る。

UEFI boot/BootInfo、frame allocator、identity paging/NX、GDT/IDT/PIC、async executor、GPU contract・queue、SIMD dispatcher等の基礎実装を確認できる。実機での全機能稼働、総合FS完成、CPL3サービス群完成は**確認していない**。

---

## 14. 未採用の論点・停止条件

以下の6項目は**GPTがDRから抽出した検討候補**であり、承認済みの基本設計への自動追加ではない。

1. 同一DataIDのAuthoritative FMC/TOD Publication直列化。
2. Cross-SECID Reclassificationへの同期Revoke Barrier内包。
3. Projection Mount GraphのRuntime Acyclicity。
4. Raw-Recoveryで最後のCommitted FMCを識別する物理Commit Evidence。
5. TOD複数Replica不一致からのOld/New Recovery Convergenceの具体方式。
6. Revoked Handleの背後状態変化を漏らさないObservable State Freeze。

**扱い:** 欠陥確定／採用／実装着手とは呼ばない。設計責任者が対象・結論・境界を明示した場合のみ次版へ反映する。既決の主客反転、S不可視性、System-wide REVOCABLE、Identity等は再審査しない。

---

## 15. V3適合条件と改訂管理

本版への適合は、**既決仕様との整合**と**実装済みの客観確認**を別々に記録することで表現する。ソースが存在しない機構は計画・詳細未実装のまま記載し、監査結果やAI間合意によって既決化しない。

本書の恒久境界は「存在の正本、Namespace正本、SのAuthority正本、N/J正本、Runtime Projectionの分離」にある。修正はその区分と設計責任者の明示指示に従う。

---

### 参照系譜（本書に統合した資料）

- `TUFF-OS 総合基本設計書`（従来統合版。旧Folder Admin/旧FIC等は本書で置換）
- `TUFF-OS BAREMETAL 詳細設計書 v0.2`（ハードウェア／Native Runtime／Service境界）
- TUFF-OS開発会話記録、2026-10-23〜24（群1〜9の確定、不変条件、旧版訂正）
- `TUFF-OS Architecture Audit Review.docx`（論点抽出資料。独立の設計正本ではない）
- `TUFF-OS-BAREMETAL_SOURCE_SNAPSHOT.md`（2026-10-24取得、HEAD `96bd683...`、79ファイル）
- `tuff_kernel.md`（Geminiによる現行実装突合参考資料）
