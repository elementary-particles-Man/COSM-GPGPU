# COSM-CSE-GPGPU-API-001 / API-P0 v1
Authority: immutable Mail reference commit specified by FT03-CSE-MAIL-013. Research: COSM-CSE-GPGPU-PERF-DR-001. Baseline: 348518bf3a7fc63a1ff1976c3a9ebcbbb9a4c622. No private implementation is reproduced here.

## Two deployment products, one Rust contract
- MailBundled: static Rust linkage, private Mail adapter in the trusted Mail build. No dependency on installed COSM-OS, OS shared library, Xwin or Vulkan. CPU protected execution remains in the Mail protection boundary. Optional public-fixture Vulkan feature in future; not enabled by this API.
- OsShared: OS-owned resource manager, common scheduler and native/Vulkan backends, shared with other subsystems (including Xwin). OS process boundary requires separately versioned serialized ABI and authority checks; never pass Rust objects, pointers or trait objects across that boundary. This branch does not implement the OS shared service.
- Common no_std+alloc types/trait in cosm-gpgpu-core::cse_api. Same semantics, independent linkage/resource owner. Neither product must wait for the other. Do not fork crypto semantics or duplicate the runtime implementation. A Rust API version is not a promise of stable Rust binary layout.
- Mail handles file/container/authentication/key/LBA/Context/ChainPlan. API uses full layer tuple + Context + opaque material slot, never root-key parameters. Authority must check every unit including mandatory selections, exact context bytes, wire map, generation, direction, unit size and material binding. Slot is not an authorization token.
- Existing resident_chain::UnitPlan is only the canonical-ID scheduling projection, not a complete CSE descriptor. Existing increment/assist Vulkan submit_batch is not CSE execution.
- Reference/fixture adapter is a separate std module for tests, not protected CPU production implementation. Ordinary public APIs cannot enable secret GPU paths. A private adapter must establish trusted admission within its actual protected boundary; caller flags/enum are not proof. Do not use public fixture harness for real keys, plans, data or midstates.
- &mut API calls serialized; asynchronous workers/resources execute independently. All request bytes copied/owned before submit returns. Bound queue and memory, no artificial coalescing. Only successful completed output is released. Timeout/Cancel does not imply stopping physical work. Resource retirement must prove completion and scrub or retain/quarantine.
- API separates report from collection for failed/cancelled requests. Added retire_batch so terminal records and resources have bounded lifetime; retirement handles borrowed to allow retry after Busy/ScrubFailure. Backend identity, evidence, real counters and optional unavailable timings kept separate. Deadline uses backend monotonic clock; backend must expose clock in its concrete integration. Capabilities are per backend, no invented GPU capacity or IDs.
- Linux/Xwin: same core dependency, future OS client or existing Vulkan integration; do not adopt CSE as Xwin display API. BAREMETAL uses same source contract with kernel adapter, no_std. No main merge.
## Cargo
Private Mail build: pin cosm-gpgpu-core via git + rev of this candidate after local acceptance, default-features=false for no_std. For fixture tests, enable std. Local path dependency works before publish. The existing cosm-gpgpu-vulkan remains optional; it is not yet an implementation of CseAccelerator.
## P0/P1 gates
P0 requires actual private ReferenceEngine adapter and differential tests for both fixed unit sizes/directions, full context and plan checks, generation and request lifecycle. Synthetic transport tests are not Mail oracle parity. P1 binds existing PreparedDispatch and resident recorder to validated runtime resources, includes physical completion and full scrub. P2 expands all 256 IDs and actual protected/native paths. Prior Orders 019/020/021, all ASM and local evidence preserved. GPU support is not advertised by P0.

## Executable fixture Reference transport
`cse_fixture_reference::FixtureReference<O>` provides a bounded persistent std worker, owned request data, session/generation/batch tracking, explicit reference-only execution, cancellation, deadline checks, collect, retirement and metrics. `FixtureOracle` supplies actual validation and execution; it is invoked in the worker only for public/synthetic inputs. No production authority, no keys, no Vulkan, no mock cipher. The adapter reports Unverified until independently validated. It is NOT the Mail protected executor. Its scrub reports are limited to initialized public fixture buffers and explicitly unverified for protected resource disposal; no claim of verified GPU or secret scrub. Callback must not own hidden generation resources or hang indefinitely. Private production adapter must implement stronger lifecycle, admission, panic/timeout containment and secret storage in the actual boundary.
Session/generation close is explicit child-first: Busy retains handles until dependent batches are completed/retired. Wait timeout returns observed status, not success. Deadline checked at submission/worker start/end; in-flight work may continue. Report available after terminal execution. Reference fixture request IDs unique among retained jobs; caller should assign monotonically unique IDs. Memory cap accounts input+output logical payload, not metadata or allocator overhead; max_units/max_batches separately bound metadata. Full resource cap and measured device capacity required for P1. The worker serializes reference requests; GPU/ASM parallel work is independent and not scope-reduced.
`HandleIssuer` enables external backend implementations; instance namespace must be unique and never recycled while stale handles may exist. It does not authorize a request. Backend must validate owner, live typed slot, authenticated owner, policy, generation and material at every boundary. 

## Private adapter usage sample (not linked or run in this public branch)
```rust
use cosm_gpgpu_core::cse_api::*;
use cosm_gpgpu_core::cse_fixture_reference::{FixtureReference,FixtureOracle,FixtureLimits};
// MailFixtureOracle: implemented privately against the pinned Mail reference.
// It validates exact Context, all layer tuples and material slot binding, then
// invokes encrypt_1280/decrypt_1280 or encrypt_4096/decrypt_4096 with fixture keys.
fn fixture_example<O:FixtureOracle>(oracle:O, units:&[UnitMetadata], input:&[u8],
    output:&mut[u8], kind:UnitKind, limits:FixtureLimits)->Result<ExecutionReport,AccelError>{
    let mut a=FixtureReference::new(oracle,limits)?;
    let s=a.open_session(SessionRequest{api_version:API_VERSION,
        protection:Protection::PublicFixture,policy:Policy::ReferenceOnly})?;
    let g=a.prepare_generation(&s,GenerationRequest{authority_generation:1})?;
    let b=a.submit_batch(&g,BatchRequest{api_version:API_VERSION,request_id:1,
        kind,direction:Direction::Encrypt,units,input,deadline_ns:None})?;
    loop{
        match a.wait(&b,1_000_000_000)?{
            BatchStatus::Completed=>break,
            BatchStatus::Queued|BatchStatus::Running=>continue,
            BatchStatus::Failed(e)=>return Err(e),
            BatchStatus::Cancelled=>return Err(AccelError::Cancelled),
            _=>return Err(AccelError::BackendFailure)
        }
    }
    let report=a.collect(&b,output)?;
    a.retire_batch(&b)?;a.retire_generation(&g)?;a.close_session(&s)?;
    Ok(report)
}
```
Use one or multiple metadata entries and exactly kind.bytes()*units.len() bytes; preserve the Mail-owned LBA/effective-key binding in the private material slot. The sample owns its fixture worker; a long-lived application reuses session and generation rather than constructing a worker per request.
## Validation state
ADMIN added transport tests (both sizes/directions, mixed full layer tuples, caller-buffer ownership, multiple outstanding jobs, reverse collection order, stale handles, queue pressure, cancel-in-flight). These are deliberately NOT CSE cryptographic tests. Rust compiler and physical GPU are unavailable to ADMIN, so tests are unexecuted. Private adapter and real reference parity are outstanding; do not label P0 complete. Current implementation supports only CPU Reference fixture execution, capabilities evidence Unverified; no claim of any verified algorithm or physical GPU in this API. P1 and all previous physical results remain independent. Next: compile std/no_std, execute transport tests, add local private Mail fixture adapter, validate exact 1280/4096 reference parity, integrate existing resident pipeline with authenticated admission and measured per-device capabilities. 
