//! CSE accelerator API v1. Rust source contract, NOT a binary ABI.
//! Shared by the standalone Mail library and the OS-managed accelerator.
use alloc::vec::Vec;
pub use crate::resident_chain::{Direction, UnitKind};
pub const API_VERSION:u32=1;
pub const INITIAL_RESIDENT_BYTES:u64=256*1024*1024;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Distribution { MailBundled, OsShared }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Backend { Reference, CpuSimd, CpuAsm, Vulkan, Native }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Policy { ReferenceOnly, CpuSimdAsmOnly, GpuOnly, Auto }
impl Policy {
    pub fn permits(self,b:Backend)->bool {match self{
        Self::ReferenceOnly=>b==Backend::Reference,
        Self::CpuSimdAsmOnly=>matches!(b,Backend::CpuSimd|Backend::CpuAsm),
        Self::GpuOnly=>matches!(b,Backend::Vulkan|Backend::Native),
        Self::Auto=>true
    }}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Protection { PublicFixture, ProtectedCpu, ProtectedAccelerator }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum AccelError {
    Version, UnsupportedBackend, UnsupportedAlgorithm, UnsupportedOperation,
    InvalidContext, InvalidChainPlan, ProtectionMismatch, SessionExpired,
    GenerationExpired, Capacity, QueueFull, Timeout, DeviceLost,
    PipelineQuarantined, ScrubFailure, Cancelled, InvalidHandle, InvalidLength,
    DuplicateRequest, Busy, NotReady, AlreadyCollected, BackendFailure,
    AuthorityRejected, ClockFailure
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Layer { pub layer_index:u8,pub wire_id:u8,pub canonical_id:u8 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct UnitMetadata {
    pub context:[u8;256], pub layers:[Layer;8],
    // Opaque slot number interpreted ONLY by the authority of this generation.
    pub material_slot:u64
}
impl UnitMetadata {
    pub fn validate_shape(&self)->Result<(),AccelError>{
        let mut wire=[false;256];let mut canonical=[false;256];
        for (i,l) in self.layers.iter().enumerate(){
            if l.layer_index as usize!=i ||
                core::mem::replace(&mut wire[l.wire_id as usize],true) ||
                core::mem::replace(&mut canonical[l.canonical_id as usize],true){
                return Err(AccelError::InvalidChainPlan)
            }
        }
        Ok(())
    }
    // Merely a scheduling projection. Never replaces the authority metadata.
    pub fn scheduling_plan(&self)->crate::resident_chain::UnitPlan{
        crate::resident_chain::UnitPlan{canonical_ids:self.layers.map(|l|l.canonical_id)}
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct AlgorithmSet(pub [u64;4]);
impl AlgorithmSet {
    pub const EMPTY:Self=Self([0;4]);
    pub fn contains(self,id:u8)->bool {self.0[id as usize/64]&(1u64<<(id%64))!=0}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Evidence { Unverified, ModelOnly, ReferenceParity, PhysicalParity }
#[derive(Clone,Debug)]
pub struct AcceleratorCaps {
    pub api_version:u32,pub distribution:Distribution,pub backend:Backend,
    pub device_id:Option<alloc::string::String>,
    pub network1280:bool,pub storage4096:bool,pub encrypt:bool,pub decrypt:bool,
    pub algorithms:AlgorithmSet,pub single_layer:bool,pub chain8:bool,
    pub max_units:u32,pub max_in_flight:u32,pub available_bytes:Option<u64>,
    pub alignment:usize,pub protection:Protection,pub verified_scrub:bool,
    pub evidence:Evidence
}
#[derive(Clone,Copy,Debug)]
pub struct SessionRequest {pub api_version:u32,pub protection:Protection,pub policy:Policy}
#[derive(Clone,Copy,Debug)]
pub struct GenerationRequest {pub authority_generation:u64}
#[derive(Clone,Copy,Debug)]
pub struct BatchRequest<'a> {
    pub api_version:u32,pub request_id:u64,pub kind:UnitKind,pub direction:Direction,
    pub units:&'a [UnitMetadata],pub input:&'a [u8],
    // Absolute monotonic deadline in the backend clock domain; None means none.
    pub deadline_ns:Option<u64>
}
// Backend instance identity plus never-reused monotonic slot.
// Fields private; no public construction. This is not a security capability.
#[derive(Debug,PartialEq,Eq)]
pub struct SessionHandle {pub(crate) owner:u64,pub(crate) id:u64}
#[derive(Debug,PartialEq,Eq)]
pub struct GenerationHandle {pub(crate) owner:u64,pub(crate) id:u64}
#[derive(Debug,PartialEq,Eq)]
pub struct BatchHandle {pub(crate) owner:u64,pub(crate) id:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum BatchStatus { Queued, Running, CancelRequested, TimedOutInFlight,
    Completed, Failed(AccelError), Cancelled, Collected, Quarantined }
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Timings {
    pub queue_ns:Option<u64>,pub preparation_ns:Option<u64>,pub h2d_ns:Option<u64>,
    pub compute_ns:Option<u64>,pub d2h_ns:Option<u64>,pub scrub_ns:Option<u64>,
    pub end_to_end_ns:Option<u64>
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Completion { Success, Failure(AccelError), Cancelled }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ExecutionReport {
    pub request_id:u64,pub backend:Backend,pub completed_units:u32,
    pub input_bytes:u64,pub output_bytes:u64,pub timings:Timings,
    pub dispatch_count:Option<u64>,pub fallback_from:Option<Backend>,
    pub fallback_reason:Option<AccelError>,pub result:Completion
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ScrubReport {pub bytes:Option<u64>,pub verified:bool,pub scope:ScrubScope}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ScrubScope { PublicFixtureHostBuffers, BackendAllResources }
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Metrics {pub accepted:u64,pub completed:u64,pub failed:u64,pub cancelled:u64,
    pub collected:u64,pub in_flight:u32,pub quarantined:u32}
/// Submit must synchronously own/copy inputs before returning; never retain
/// caller borrows. Only a successful collect may modify caller output.
/// Cancel/timeout is not a fence. Retirement errors retain retryable handles.
/// The implementation must validate handles and authorization on every call.
/// &mut serializes API calls, not physical execution. OS frontends arbitrate
/// shared access externally; no Rust layout is an interprocess ABI.
pub trait CseAccelerator {
    fn capabilities(&self)->Vec<AcceleratorCaps>;
    fn monotonic_ns(&self)->Result<u64,AccelError>;
    fn open_session(&mut self,request:SessionRequest)->Result<SessionHandle,AccelError>;
    fn prepare_generation(&mut self,session:&SessionHandle,request:GenerationRequest)->Result<GenerationHandle,AccelError>;
    fn submit_batch(&mut self,generation:&GenerationHandle,request:BatchRequest<'_>)->Result<BatchHandle,AccelError>;
    fn poll(&mut self,batch:&BatchHandle)->Result<BatchStatus,AccelError>;
    fn wait(&mut self,batch:&BatchHandle,timeout_ns:u64)->Result<BatchStatus,AccelError>;
    fn collect(&mut self,batch:&BatchHandle,output:&mut [u8])->Result<ExecutionReport,AccelError>;
    fn cancel(&mut self,batch:&BatchHandle)->Result<BatchStatus,AccelError>;
    fn report(&self,batch:&BatchHandle)->Result<ExecutionReport,AccelError>;
    fn retire_batch(&mut self,batch:&BatchHandle)->Result<ScrubReport,AccelError>;
    fn retire_generation(&mut self,generation:&GenerationHandle)->Result<ScrubReport,AccelError>;
    fn close_session(&mut self,session:&SessionHandle)->Result<ScrubReport,AccelError>;
    fn metrics(&self)->Metrics;
}

// Issuer is deliberately not an authorization mechanism. A trusted backend or
// OS registry assigns an instance identity unique among all live/stale handles.
// External backends need construction/access without exposing Rust layout.
pub struct HandleIssuer { owner:u64,next:u64 }
impl HandleIssuer {
    pub fn new(instance_id:u64)->Result<Self,AccelError>{
        if instance_id==0{return Err(AccelError::InvalidHandle)}
        Ok(Self{owner:instance_id,next:1})
    }
    fn issue(&mut self)->Result<u64,AccelError>{
        let id=self.next;self.next=self.next.checked_add(1).ok_or(AccelError::Capacity)?;Ok(id)
    }
    pub fn session(&mut self)->Result<SessionHandle,AccelError>{
        let id=self.issue()?;Ok(SessionHandle{owner:self.owner,id})
    }
    pub fn generation(&mut self)->Result<GenerationHandle,AccelError>{
        let id=self.issue()?;Ok(GenerationHandle{owner:self.owner,id})
    }
    pub fn batch(&mut self)->Result<BatchHandle,AccelError>{
        let id=self.issue()?;Ok(BatchHandle{owner:self.owner,id})
    }
    fn check(&self,owner:u64,id:u64)->Result<u64,AccelError>{
        if self.owner!=owner||id==0||id>=self.next{Err(AccelError::InvalidHandle)}else{Ok(id)}
    }
    pub fn session_id(&self,h:&SessionHandle)->Result<u64,AccelError>{self.check(h.owner,h.id)}
    pub fn generation_id(&self,h:&GenerationHandle)->Result<u64,AccelError>{self.check(h.owner,h.id)}
    pub fn batch_id(&self,h:&BatchHandle)->Result<u64,AccelError>{self.check(h.owner,h.id)}
}
