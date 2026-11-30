# COSM-GPGPU 全面ASM詳細設計 Rev.0
WORK_ID: COSM-GPGPU-ASM-FULL-001 | Priority P0 | implementation candidate
基準 main d070cd7c35daa6f7d28fecf06f97c1e08d8e4bbd / tree dad68ff40f0ccb490936f5dbabfc572d3a6b5913 / 90 files。既存設計・コード・試験・138仮説・Evidence・AGENTS/SKILLS Rev.2を保存。目標は全実行処理ASM、GPGPU適格処理全移管。OS本線の言語契約・凍結BootInfo ABIを変更しない。

## 1 実行構造
CPU x86-64 ASM、GPU SPIR-V Assembly及びGPU固有ISA。共通演算核はプラットフォーム非依存、Hosted Vulkan adapterとNative GPU adapterを独立して実装。外部API/firmwareは境界として記録し、自前処理のRust呼戻しはASM完成と数えない。既存Rustは正本・oracle・明示退避路。生成ASMと手書きASMを区別して台帳化し、生成しただけでは完成としない。
既存Rust ABIを呼出側で維持。Rustのrepr(Rust)・Vec・Result・Option・trait objectを推測でASMへ渡さない。既存repr(C)/repr(u32)等はlayout/align/offset/discriminantを実測、未固定型は内部の明示的固定幅adapterを用い、既存callerに差異を出さない。SysV x86-64、UEFI x64 Microsoft ABI（RCX/RDX/R8/R9, shadow space, nonvolatile XMM、stack alignment）、kernel独自ABIは実際の契約に従う。no-red-zone、unwind禁止境界、Callee-saved/GPR/XMM、CPUID/OSXSAVE/XGETBV、各CPU SIMD状態保存復元、MXCSR/丸め・FTZ/DAZを固定。命令未対応は既存fallback/typed reject。
 
## 2 全処理の実装単位
dependency-ledger.json が基準90件のblob単位台帳。A0で全関数・trait impl・macro展開・generic実体・inline/外部呼出し・shader entry・CLI・init/drop/error pathを列挙し、semantic unit ID、source/line/blob、callers/callees、ABI、権限、memory domain、GPU eligibility、ASM symbol、test IDs、evidence、ownerを追加する。file単位の完了表示禁止。
Core: workload contractの4class、256MiB初期上限（上限と実割当を区別）、readiness 5段階、PipelineKey(kernel_id,specialization,generation)、duplicate/missing/quarantine/chain順序を保存。
Tensor: Scalar Q4_0/Q4_1、scale/offset、F16/F32、packed nibble、shape/stride/padding/overflow、LayoutPlanner、AVX/FMA、dot/add/mul/scale/rmsnorm/matvec/matmul、HIP pathを含む実在経路、execution mode/typed rejection/fingerprint/runtime counters。既存テストの浮動小数許容とOS bit exactを混同しない。既存許容値を変えず、同一条件repeat bit-exact、cross-backendは正本契約のbit exact又は既存許容を明示。
Vulkan: capabilityとDevice/Pipeline/Algorithm/Chain/Production readinessを分離。persistent arena suballocation、alignment/overflow、generation、owner、lifetimes、staging/noncoherent flush/invalidate、descriptor/pipeline cache、command/queue/fence、async slot lifecycle、completionと資源隔離、timeouts/DeviceLostを全分岐で継承。未完了資源は再利用しない。Quarantineはpipeline key単位、Device故障はdevice単位。fallbackに障害・実際のbackendを記録、Require/Denyを尊重。 
KAIRO: packet descriptors、pre-driver batches、journal、AEGIS rule-table/prefilter/classification、fixture matrix、診断とenforcementの責任境界。GPU候補結果をAuthorityとせず、既存判定・認可・順序を保持。未認証はInert、入力範囲/整数overflow検査を省略しない。
 
## 3 Native / boot接続
POST後UEFI entryでCPU ASM準備、既存認可とBootInfo、メモリマップに従いGPU列挙。UEFI中に認可済みdevice init/DMA保護/queue成立ならGPU dispatch。未成立は既存CPU経路を明示しNative未達と記録。ExitBootServices前にin-flight drain/quarantine・所有権移譲の証跡を作成し、map key変更時の既存再試行と競合しない。kernel loader・kernel init・COSM-BOX・通常稼働でstageごとのdevice/readiness、arena generation、queue ownership、DMA mappingを検証。再初期化・失敗時mapping revoke、device reset、quiescence確定まで資源隔離。PCI BAR/MMIO/interrupt/firmware/queue packet/ISAは実デバイスの公開仕様と実機で確認、アドレス・命令・保護を捏造しない。GPU ISAはdevice familyごとに組み立て/逆アセンブル/実行検証。SPIR-VはGPU ISAそのものではない。Native adapterはHosted loaderに依存しない。CPU mandatoryはAuthority・privileged I/O等の実契約で根拠を個別記録、移管率分母から無断除外しない。
 
## 4 抽出・技術取得
gnzlbg/cargo-asm: https://github.com/gnzlbg/cargo-asm (README確認、MIT/Apache-2.0、commit未確定)。cargo asm <function> --rust / cargo llvm-ir <function>。pacak/cargo-show-asm: 5c0b140c004b1a90cd839745cedced6549995eea (README確認、MIT/Apache-2.0)。別install rootで cargo-asm 名の衝突を回避。cargo asm -p <crate> --lib --asm --everything / --llvm / --mir / --disasm、--bin等。実際のhelpで版を確定。rustc --emit=asm,llvm-ir,mir,obj、llvm-objdump/objdump、nm/readelf/link mapを保存。rustc -Vv、target、features、profile、LTO、RUSTFLAGS、Cargo.lock、artifact hash、commands/exit status。消えた関数はmonomorphic noinline抽出wrapper、最終linked binaryのinliningとreachabilityを別確認。全crateを再現build、Appendix依存はprovenanceのupstreamで復元、未取得はBLOCKED部分のみ。
llm.asm https://github.com/alesha-pro/llm.asm @677cd6c893ae884842c21d3776f44d4b0663148d MIT。README及びboot/runtime/smp/threads/matmul/sgemmの該当箇所確認、全原典精読はA0未完。共通math核＋platform adapter、CPUID/XCR0、物理map bump arena、2MiB pages、固定row分割、64B完了slot、generation release/acquire、SMP barrier、AVX2/F16C/FMA・prefetch・register tilingを候補化。Q8方式をQ4へ無検証転用しない（saturation/rounding/stride/tail）。巨大page/identity mapping/物理領域の採用はCOSMの所有権/DMA契約を満たす場合のみ。外部コード転記時は原典commit/license/NOTICE保存。全138台帳既知反証に照合、差分条件のない再試行禁止。
 
## 5 検証
A/Aノイズ→A/B/AまたはABAB。既存RustとASMを同一fixture/機器/環境で比較、独立oracleも利用。全functional/negative、ABI offset、zero/overflow/bounds、unaligned/tail、SIMD state、repeat/different worker counts、device reset/loss、quarantine unrelated chain、DMA fault、timeout/stale completion、stage handoff/rollback。Host/QEMU/物理GPUを区別し、SKIP/NOT_RUNをPASS扱いしない。wall time distribution、retired instructions（CPU/GPU別）、peak memory/VRAM、upload/download bytes、cache counters、resident bytes/time、dispatch latency、CPU active time、energy J/平均W、recovery elapsed/成立を記録。機器不在やcounter不可はUNAVAILABLE。物理上限と計測条件を保存。GPU選択表示のみでは移管と数えない。ASM率とGPU移管率の各分母は台帳で固定・差分管理、未確定の間はnull。最終全機能独立受入、既存試験無改変、main自動merge禁止。
 
## 6 初回実装と未完
asm/x86_64/increment_u32.S は既存wrapping scalarと同じ処理のSysV候補。GNU as (AT&T)採用はローカルにNASM/Rustなしのため。C独立oracleで1025長さ、zero length、wrap、両guard PASS。Rust直接比較、ABI adapter、GPU実行は未実施。compiler output未取得。GPU命令系/実機を偽装しない。独立経路は依存解消を待たず着手。