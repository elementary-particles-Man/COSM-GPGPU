//! Bounded asynchronous CPU reference fixture adapter. NOT Protected Execution,
//! not a GPU path. No keys, private implementations or authorization tokens.
//! An actual Mail adapter supplies validation and reference execution callbacks
//! locally. This module never claims Mail parity on behalf of the callback.
use super::cse_api::*;
use std::{collections::BTreeMap, sync::{Arc,Mutex,Condvar,mpsc::{self,SyncSender}},thread::{self,JoinHandle},time::{Instant,Duration}};
use std::sync::atomic::{AtomicU64,Ordering};

static OWNER:AtomicU64=AtomicU64::new(1);
pub trait FixtureOracle:Send+Sync+'static {
    fn validate(&self,generation:u64,request:&BatchRequest<'_>)->Result<(),AccelError>;
    fn execute(&self,generation:u64,kind:UnitKind,direction:Direction,
        units:&[UnitMetadata],input:&[u8],output:&mut [u8])->Result<(),AccelError>;
}
#[derive(Clone,Copy)]
pub struct FixtureLimits {
    pub max_units:u32,pub max_batches:u32,pub max_sessions:u32,pub max_generations:u32,
    pub max_payload_bytes:u64,pub algorithms:AlgorithmSet
}
struct Session { policy:Policy }
struct Generation {session:u64,authority:u64}
struct State {
    status:BatchStatus, report:Option<ExecutionReport>, output:Vec<u8>,
    input_scrubbed:u64
}
type Shared=Arc<(Mutex<State>,Condvar)>;
struct Job {
    state:Shared, generation:u64,kind:UnitKind,direction:Direction,
    units:Vec<UnitMetadata>,input:Vec<u8>,request_id:u64,deadline:Option<u64>,submitted:u64
}
struct Batch {generation:u64,request_id:u64,bytes:u64,deadline:Option<u64>,state:Shared}
pub struct FixtureReference<O:FixtureOracle>{
    oracle:Arc<O>,issuer:HandleIssuer,limits:FixtureLimits,clock:Instant,
    sessions:BTreeMap<u64,Session>,generations:BTreeMap<u64,Generation>,
    batches:BTreeMap<u64,Batch>,sender:Option<SyncSender<Job>>,worker:Option<JoinHandle<()>>,
    counters:Metrics
}
fn now(clock:Instant)->u64{u64::try_from(clock.elapsed().as_nanos()).unwrap_or(u64::MAX)}
fn wipe(v:&mut [u8])->u64 {
    for b in v.iter_mut(){unsafe{core::ptr::write_volatile(b,0)}}
    core::sync::atomic::compiler_fence(Ordering::SeqCst);
    v.len() as u64
}
fn owned<T:Copy>(v:&[T])->Result<Vec<T>,AccelError>{
    let mut out=Vec::new();out.try_reserve_exact(v.len()).map_err(|_|AccelError::Capacity)?;
    out.extend_from_slice(v);Ok(out)
}
fn terminal(s:BatchStatus)->bool{matches!(s,BatchStatus::Completed|BatchStatus::Failed(_)|BatchStatus::Cancelled|BatchStatus::Collected|BatchStatus::Quarantined)}
fn observe_deadline(s:&mut State,deadline:Option<u64>,clock:Instant){
    if matches!(s.status,BatchStatus::Queued|BatchStatus::Running)&&deadline.map_or(false,|d|now(clock)>=d){s.status=BatchStatus::TimedOutInFlight;}
}
fn run<O:FixtureOracle>(oracle:&O,clock:Instant,mut j:Job){
    let start=now(clock);
    let mut state=j.state.0.lock().unwrap();
    let expired=j.deadline.map_or(false,|d|start>=d);
    let skip=matches!(state.status,BatchStatus::CancelRequested|BatchStatus::TimedOutInFlight)||expired;
    let cancel_before=state.status==BatchStatus::CancelRequested;
    if !skip{state.status=BatchStatus::Running;}
    drop(state);
    let mut output=Vec::new();
    let result=if skip {Err(if cancel_before{AccelError::Cancelled}else{AccelError::Timeout})}
        else if output.try_reserve_exact(j.input.len()).is_err(){Err(AccelError::Capacity)}
        else {
            output.resize(j.input.len(),0);
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                oracle.execute(j.generation,j.kind,j.direction,&j.units,&j.input,&mut output)))
                .unwrap_or(Err(AccelError::BackendFailure))
        };
    let end=now(clock);
    let input_bytes=j.input.len() as u64;
    let input_scrubbed=wipe(&mut j.input);
    let mut state=j.state.0.lock().unwrap();
    let outcome=if state.status==BatchStatus::CancelRequested||cancel_before{Err(AccelError::Cancelled)}
        else if state.status==BatchStatus::TimedOutInFlight||j.deadline.map_or(false,|d|end>=d){Err(AccelError::Timeout)}
        else{result};
    let (status,completion,n,out_bytes)=match outcome {
        Ok(())=>(BatchStatus::Completed,Completion::Success,j.units.len() as u32,output.len() as u64),
        Err(AccelError::Cancelled)=>(BatchStatus::Cancelled,Completion::Cancelled,0,0),
        Err(e)=>(BatchStatus::Failed(e),Completion::Failure(e),0,0)
    };
    let output_scrubbed=if outcome.is_err(){wipe(&mut output)}else{0};
    if outcome.is_ok(){state.output=output;}
    state.input_scrubbed=input_scrubbed+output_scrubbed;
    let finished=now(clock);
    state.report=Some(ExecutionReport{request_id:j.request_id,backend:Backend::Reference,
        completed_units:n,input_bytes,output_bytes:out_bytes,
        timings:Timings{queue_ns:Some(start.saturating_sub(j.submitted)),
            compute_ns:if skip{None}else{Some(end.saturating_sub(start))},
            scrub_ns:Some(finished.saturating_sub(end)),
            end_to_end_ns:Some(finished.saturating_sub(j.submitted)),..Timings::default()},
        dispatch_count:None,fallback_from:None,fallback_reason:None,result:completion});
    state.status=status;
    j.state.1.notify_all();
}
impl<O:FixtureOracle> FixtureReference<O>{
    pub fn new(oracle:O,limits:FixtureLimits)->Result<Self,AccelError>{
        if limits.max_batches==0||limits.max_units==0||limits.max_sessions==0||limits.max_generations==0||limits.max_payload_bytes==0{return Err(AccelError::Capacity)}
        let owner=OWNER.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|AccelError::Capacity)?;
        let issuer=HandleIssuer::new(owner)?;
        let oracle=Arc::new(oracle);let worker_oracle=Arc::clone(&oracle);
        let clock=Instant::now();let (tx,rx)=mpsc::sync_channel::<Job>(limits.max_batches as usize);
        let worker=thread::Builder::new().name("cse-fixture-reference".into()).spawn(move||{
            while let Ok(job)=rx.recv(){run(worker_oracle.as_ref(),clock,job);}
        }).map_err(|_|AccelError::BackendFailure)?;
        Ok(Self{oracle,issuer,limits,clock,sessions:BTreeMap::new(),generations:BTreeMap::new(),
            batches:BTreeMap::new(),sender:Some(tx),worker:Some(worker),counters:Metrics::default()})
    }
    fn batch(&self,h:&BatchHandle)->Result<&Batch,AccelError>{
        self.batches.get(&self.issuer.batch_id(h)?).ok_or(AccelError::InvalidHandle)
    }
}
impl<O:FixtureOracle> CseAccelerator for FixtureReference<O>{
    fn capabilities(&self)->Vec<AcceleratorCaps>{
        vec![AcceleratorCaps{api_version:API_VERSION,distribution:Distribution::MailBundled,
            backend:Backend::Reference,device_id:None,network1280:true,storage4096:true,encrypt:true,decrypt:true,
            algorithms:self.limits.algorithms,single_layer:false,chain8:true,max_units:self.limits.max_units,
            max_in_flight:self.limits.max_batches,available_bytes:Some(self.batches.values().fold(self.limits.max_payload_bytes,|n,b|n.saturating_sub(b.bytes))),
            alignment:1,protection:Protection::PublicFixture,verified_scrub:false,evidence:Evidence::Unverified}]
    }
    fn monotonic_ns(&self)->Result<u64,AccelError>{Ok(now(self.clock))}
    fn open_session(&mut self,r:SessionRequest)->Result<SessionHandle,AccelError>{
        if r.api_version!=API_VERSION{return Err(AccelError::Version)}
        if r.protection!=Protection::PublicFixture{return Err(AccelError::ProtectionMismatch)}
        if !r.policy.permits(Backend::Reference){return Err(AccelError::UnsupportedBackend)}
        if self.sessions.len()>=self.limits.max_sessions as usize{return Err(AccelError::Capacity)}
        let h=self.issuer.session()?;self.sessions.insert(h.id,Session{policy:r.policy});Ok(h)
    }
    fn prepare_generation(&mut self,s:&SessionHandle,r:GenerationRequest)->Result<GenerationHandle,AccelError>{
        let sid=self.issuer.session_id(s)?;
        if !self.sessions.contains_key(&sid){return Err(AccelError::SessionExpired)}
        if self.generations.len()>=self.limits.max_generations as usize{return Err(AccelError::Capacity)}
        let h=self.issuer.generation()?;
        self.generations.insert(h.id,Generation{session:sid,authority:r.authority_generation});Ok(h)
    }
    fn submit_batch(&mut self,g:&GenerationHandle,r:BatchRequest<'_>)->Result<BatchHandle,AccelError>{
        if r.api_version!=API_VERSION{return Err(AccelError::Version)}
        let gid=self.issuer.generation_id(g)?;
        let gen=self.generations.get(&gid).ok_or(AccelError::GenerationExpired)?;
        let session=self.sessions.get(&gen.session).ok_or(AccelError::SessionExpired)?;
        if !session.policy.permits(Backend::Reference){return Err(AccelError::UnsupportedBackend)}
        if r.deadline_ns.map_or(false,|d|now(self.clock)>=d){return Err(AccelError::Timeout)}
        if r.units.is_empty()||r.units.len()>self.limits.max_units as usize{return Err(AccelError::Capacity)}
        let bytes=r.units.len().checked_mul(r.kind.bytes() as usize).ok_or(AccelError::Capacity)?;
        if bytes!=r.input.len(){return Err(AccelError::InvalidLength)}
        if self.batches.len()>=self.limits.max_batches as usize{return Err(AccelError::QueueFull)}
        if self.batches.values().any(|b|b.request_id==r.request_id){return Err(AccelError::DuplicateRequest)}
        // Input plus result allocation budget, conservatively charged until retirement.
        let cost=(bytes as u64).checked_mul(2).ok_or(AccelError::Capacity)?;
        let total=self.batches.values().try_fold(cost,|n,b|n.checked_add(b.bytes)).ok_or(AccelError::Capacity)?;
        if total>self.limits.max_payload_bytes{return Err(AccelError::Capacity)}
        for u in r.units{
            u.validate_shape()?;
            for l in u.layers{if !self.limits.algorithms.contains(l.canonical_id){return Err(AccelError::UnsupportedAlgorithm)}}
        }
        self.oracle.validate(gen.authority,&r)?;
        let h=self.issuer.batch()?;
        let units=owned(r.units)?;let input=owned(r.input)?;
        let state=Arc::new((Mutex::new(State{status:BatchStatus::Queued,report:None,output:Vec::new(),input_scrubbed:0}),Condvar::new()));
        let j=Job{state:Arc::clone(&state),generation:gen.authority,kind:r.kind,direction:r.direction,
            units,input,request_id:r.request_id,deadline:r.deadline_ns,submitted:now(self.clock)};
        if let Err(e)=self.sender.as_ref().ok_or(AccelError::BackendFailure)?.try_send(j){
            let (mut job,error)=match e{mpsc::TrySendError::Full(j)=>(j,AccelError::QueueFull),mpsc::TrySendError::Disconnected(j)=>(j,AccelError::BackendFailure)};
            wipe(&mut job.input);return Err(error)
        }
        self.batches.insert(h.id,Batch{generation:gid,request_id:r.request_id,bytes:cost,deadline:r.deadline_ns,state});
        self.counters.accepted=self.counters.accepted.saturating_add(1);Ok(h)
    }
    fn poll(&mut self,b:&BatchHandle)->Result<BatchStatus,AccelError>{
        let batch=self.batch(b)?;let mut s=batch.state.0.lock().unwrap();observe_deadline(&mut s,batch.deadline,self.clock);Ok(s.status)
    }
    fn wait(&mut self,b:&BatchHandle,timeout_ns:u64)->Result<BatchStatus,AccelError>{
        let batch=self.batch(b)?;let mut s=batch.state.0.lock().unwrap();
        observe_deadline(&mut s,batch.deadline,self.clock);
        let pending=matches!(s.status,BatchStatus::Queued|BatchStatus::Running);
        let wait_ns=if pending{batch.deadline.map_or(timeout_ns,|d|timeout_ns.min(d.saturating_sub(now(self.clock))))}else{timeout_ns};
        let (mut s,_)=batch.state.1.wait_timeout_while(s,Duration::from_nanos(wait_ns),|s|!terminal(s.status)).map_err(|_|AccelError::BackendFailure)?;
        observe_deadline(&mut s,batch.deadline,self.clock);
        // A call-local wait timeout alone does not cancel or complete work.
        Ok(s.status)
    }
    fn collect(&mut self,b:&BatchHandle,out:&mut [u8])->Result<ExecutionReport,AccelError>{
        let report={
            let batch=self.batch(b)?;let mut s=batch.state.0.lock().unwrap();
            if s.status==BatchStatus::Collected{return Err(AccelError::AlreadyCollected)}
            if s.status!=BatchStatus::Completed{return Err(AccelError::NotReady)}
            if out.len()!=s.output.len(){return Err(AccelError::InvalidLength)}
            let report=s.report.ok_or(AccelError::BackendFailure)?;
            out.copy_from_slice(&s.output);
            let n=wipe(&mut s.output);s.input_scrubbed=s.input_scrubbed.saturating_add(n);
            s.output.clear();s.status=BatchStatus::Collected;report
        };
        self.counters.collected=self.counters.collected.saturating_add(1);Ok(report)
    }
    fn cancel(&mut self,b:&BatchHandle)->Result<BatchStatus,AccelError>{
        let batch=self.batch(b)?;let mut s=batch.state.0.lock().unwrap();
        observe_deadline(&mut s,batch.deadline,self.clock);
        if matches!(s.status,BatchStatus::Queued|BatchStatus::Running){s.status=BatchStatus::CancelRequested;}
        Ok(s.status)
    }
    fn report(&self,b:&BatchHandle)->Result<ExecutionReport,AccelError>{
        let batch=self.batch(b)?;let s=batch.state.0.lock().unwrap();s.report.ok_or(AccelError::NotReady)
    }
    fn retire_batch(&mut self,b:&BatchHandle)->Result<ScrubReport,AccelError>{
        let id=self.issuer.batch_id(b)?;
        let (status,bytes)={
            let batch=self.batch(b)?;let mut s=batch.state.0.lock().unwrap();
            if !terminal(s.status){return Err(AccelError::Busy)}
            if s.status==BatchStatus::Quarantined{return Err(AccelError::ScrubFailure)}
            let n=wipe(&mut s.output);(s.status,s.input_scrubbed.saturating_add(n))
        };
        self.batches.remove(&id);
        match status{BatchStatus::Completed|BatchStatus::Collected=>self.counters.completed=self.counters.completed.saturating_add(1),
            BatchStatus::Cancelled=>self.counters.cancelled=self.counters.cancelled.saturating_add(1),
            _=>self.counters.failed=self.counters.failed.saturating_add(1)}
        // Fixture initialized host bytes only. Not a protected allocation proof.
        Ok(ScrubReport{bytes:Some(bytes),verified:false,scope:ScrubScope::PublicFixtureHostBuffers})
    }
    fn retire_generation(&mut self,g:&GenerationHandle)->Result<ScrubReport,AccelError>{
        let id=self.issuer.generation_id(g)?;
        if !self.generations.contains_key(&id){return Err(AccelError::GenerationExpired)}
        if self.batches.values().any(|b|b.generation==id){return Err(AccelError::Busy)}
        self.generations.remove(&id);
        Ok(ScrubReport{bytes:Some(0),verified:false,scope:ScrubScope::PublicFixtureHostBuffers})
    }
    fn close_session(&mut self,s:&SessionHandle)->Result<ScrubReport,AccelError>{
        let id=self.issuer.session_id(s)?;
        if !self.sessions.contains_key(&id){return Err(AccelError::SessionExpired)}
        if self.generations.values().any(|g|g.session==id){return Err(AccelError::Busy)}
        self.sessions.remove(&id);
        Ok(ScrubReport{bytes:Some(0),verified:false,scope:ScrubScope::PublicFixtureHostBuffers})
    }
    fn metrics(&self)->Metrics{
        let mut m=self.counters;
        for b in self.batches.values(){
            match b.state.0.lock().unwrap().status{
                BatchStatus::Completed|BatchStatus::Collected=>m.completed=m.completed.saturating_add(1),
                BatchStatus::Cancelled=>m.cancelled=m.cancelled.saturating_add(1),
                BatchStatus::Failed(_)=>m.failed=m.failed.saturating_add(1),
                BatchStatus::Quarantined=>m.quarantined=m.quarantined.saturating_add(1),
                _=>m.in_flight=m.in_flight.saturating_add(1)
            }
        }
        m
    }
}
impl<O:FixtureOracle> Drop for FixtureReference<O>{
    fn drop(&mut self){
        for b in self.batches.values(){
            let mut s=b.state.0.lock().unwrap();if !terminal(s.status){s.status=BatchStatus::CancelRequested;}
        }
        drop(self.sender.take());
        if let Some(w)=self.worker.take(){let _=w.join();}
        for b in self.batches.values(){wipe(&mut b.state.0.lock().unwrap().output);}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // TRANSPORT test double. Not a CSE implementation or crypto KAT.
    struct TransportOracle;
    impl FixtureOracle for TransportOracle{
        fn validate(&self,g:u64,r:&BatchRequest<'_>)->Result<(),AccelError>{
            if g!=7{return Err(AccelError::AuthorityRejected)}
            if r.units.iter().any(|u|u.context[0]!=42||u.material_slot!=11){return Err(AccelError::InvalidContext)}
            Ok(())
        }
        fn execute(&self,_:u64,_:UnitKind,d:Direction,_:&[UnitMetadata],input:&[u8],output:&mut[u8])->Result<(),AccelError>{
            for (a,b) in output.iter_mut().zip(input){*a=match d{Direction::Encrypt=>b.wrapping_add(1),Direction::Decrypt=>b.wrapping_sub(1)};}
            Ok(())
        }
    }
    fn metadata()->UnitMetadata{
        let mut context=[0u8;256];context[0]=42;
        UnitMetadata{context,layers:core::array::from_fn(|i|Layer{layer_index:i as u8,wire_id:(i+8) as u8,canonical_id:i as u8}),material_slot:11}
    }
    fn limits()->FixtureLimits{FixtureLimits{max_units:4,max_batches:2,max_sessions:2,max_generations:2,max_payload_bytes:65536,algorithms:AlgorithmSet([255,0,0,0])}}
    fn session()->SessionRequest{SessionRequest{api_version:API_VERSION,protection:Protection::PublicFixture,policy:Policy::ReferenceOnly}}
    fn request<'a>(id:u64,kind:UnitKind,direction:Direction,units:&'a[UnitMetadata],input:&'a[u8])->BatchRequest<'a>{
        BatchRequest{api_version:API_VERSION,request_id:id,kind,direction,units,input,deadline_ns:None}
    }
    #[test]
    fn owned_async_roundtrip_both_sizes_and_lifecycle(){
        let mut a=FixtureReference::new(TransportOracle,limits()).unwrap();
        let s=a.open_session(session()).unwrap();
        let g=a.prepare_generation(&s,GenerationRequest{authority_generation:7}).unwrap();
        let mut id=1;
        for kind in [UnitKind::Network1280,UnitKind::Storage4096]{
            for n in [1usize,2]{
                let mut units=vec![metadata();n];
                // Heterogeneous full layer tuples, including non-identical wire order.
                if n==2{units[1].layers.swap(0,1);units[1].layers[0].layer_index=0;units[1].layers[1].layer_index=1;}
                let original:Vec<u8>=(0..kind.bytes() as usize*n).map(|i|i as u8).collect();
                let mut input=original.clone();
                let h=a.submit_batch(&g,request(id,kind,Direction::Encrypt,&units,&input)).unwrap();id+=1;
                input.fill(0); // caller ownership independent immediately after submit.
                assert_eq!(a.retire_generation(&g),Err(AccelError::Busy));
                assert_eq!(a.wait(&h,5_000_000_000).unwrap(),BatchStatus::Completed);
                let mut enc=vec![0;original.len()];
                let mut wrong=[19u8;1];assert_eq!(a.collect(&h,&mut wrong),Err(AccelError::InvalidLength));assert_eq!(wrong,[19]);
                let r=a.collect(&h,&mut enc).unwrap();assert_eq!(r.backend,Backend::Reference);assert_eq!(r.completed_units,n as u32);
                assert_eq!(r.result,Completion::Success);assert_eq!(r.dispatch_count,None);
                assert_eq!(a.collect(&h,&mut enc),Err(AccelError::AlreadyCollected));
                a.retire_batch(&h).unwrap();
                let h=a.submit_batch(&g,request(id,kind,Direction::Decrypt,&units,&enc)).unwrap();id+=1;
                assert_eq!(a.wait(&h,5_000_000_000).unwrap(),BatchStatus::Completed);
                let mut dec=vec![0;original.len()];a.collect(&h,&mut dec).unwrap();assert_eq!(dec,original);
                a.retire_batch(&h).unwrap();
            }
        }
        assert_eq!(a.close_session(&s),Err(AccelError::Busy));
        a.retire_generation(&g).unwrap();
        let units=[metadata()];let input=[0;1280];
        assert_eq!(a.submit_batch(&g,request(id,UnitKind::Network1280,Direction::Encrypt,&units,&input)),Err(AccelError::GenerationExpired));
        a.close_session(&s).unwrap();
        assert_eq!(a.prepare_generation(&s,GenerationRequest{authority_generation:7}),Err(AccelError::SessionExpired));
        assert_eq!(a.metrics().completed,8);assert_eq!(a.metrics().in_flight,0);
    }
    #[test]
    fn admission_and_multiple_outstanding(){
        let mut a=FixtureReference::new(TransportOracle,limits()).unwrap();
        assert_eq!(a.open_session(SessionRequest{policy:Policy::GpuOnly,..session()}),Err(AccelError::UnsupportedBackend));
        assert_eq!(a.open_session(SessionRequest{protection:Protection::ProtectedCpu,..session()}),Err(AccelError::ProtectionMismatch));
        let s=a.open_session(session()).unwrap();
        let g=a.prepare_generation(&s,GenerationRequest{authority_generation:7}).unwrap();
        let units=[metadata()];let input=[0;1280];
        let mut bad=metadata();bad.layers[1].wire_id=bad.layers[0].wire_id;
        assert_eq!(a.submit_batch(&g,request(1,UnitKind::Network1280,Direction::Encrypt,&[bad],&input)),Err(AccelError::InvalidChainPlan));
        let mut expired=request(1,UnitKind::Network1280,Direction::Encrypt,&units,&input);expired.deadline_ns=Some(0);
        assert_eq!(a.submit_batch(&g,expired),Err(AccelError::Timeout));
        let h1=a.submit_batch(&g,request(1,UnitKind::Network1280,Direction::Encrypt,&units,&input)).unwrap();
        let h2=a.submit_batch(&g,request(2,UnitKind::Network1280,Direction::Encrypt,&units,&input)).unwrap();
        assert_eq!(a.submit_batch(&g,request(3,UnitKind::Network1280,Direction::Encrypt,&units,&input)),Err(AccelError::QueueFull));
        for (h,id) in [(h2,2),(h1,1)]{
            assert_eq!(a.wait(&h,5_000_000_000).unwrap(),BatchStatus::Completed);
            let mut out=[0;1280];assert_eq!(a.collect(&h,&mut out).unwrap().request_id,id);assert_eq!(out,[1;1280]);a.retire_batch(&h).unwrap();
        }
        let mut other=FixtureReference::new(TransportOracle,limits()).unwrap();
        assert_eq!(other.prepare_generation(&s,GenerationRequest{authority_generation:7}),Err(AccelError::InvalidHandle));
    }
    struct GateOracle { gate:Arc<(Mutex<bool>,Condvar)>, started:mpsc::SyncSender<()> }
    impl FixtureOracle for GateOracle{
        fn validate(&self,_:u64,_:&BatchRequest<'_>)->Result<(),AccelError>{Ok(())}
        fn execute(&self,_:u64,_:UnitKind,_:Direction,_:&[UnitMetadata],_:&[u8],_:&mut[u8])->Result<(),AccelError>{
            let _=self.started.send(());
            let s=self.gate.0.lock().unwrap();
            let _guard=self.gate.1.wait_while(s,|s|!*s).unwrap();
            Ok(())
        }
    }
    #[test]
    fn cancel_does_not_release_running_work(){
        let gate=Arc::new((Mutex::new(false),Condvar::new()));let(tx,rx)=mpsc::sync_channel(1);
        let mut a=FixtureReference::new(GateOracle{gate:Arc::clone(&gate),started:tx},limits()).unwrap();
        let s=a.open_session(session()).unwrap();let g=a.prepare_generation(&s,GenerationRequest{authority_generation:7}).unwrap();
        let h=a.submit_batch(&g,request(1,UnitKind::Network1280,Direction::Encrypt,&[metadata()],&[0;1280])).unwrap();
        let started=rx.recv_timeout(Duration::from_secs(5));
        let cancel=a.cancel(&h);let busy=a.retire_batch(&h);
        let mut out=[19u8;1280];let collect=a.collect(&h,&mut out);
        // Release first so an assertion failure cannot strand the worker.
        *gate.0.lock().unwrap()=true;gate.1.notify_all();
        assert!(started.is_ok());assert_eq!(cancel,Ok(BatchStatus::CancelRequested));
        assert_eq!(busy,Err(AccelError::Busy));assert_eq!(collect,Err(AccelError::NotReady));assert_eq!(out,[19;1280]);
        assert_eq!(a.wait(&h,5_000_000_000).unwrap(),BatchStatus::Cancelled);
        assert_eq!(a.report(&h).unwrap().result,Completion::Cancelled);a.retire_batch(&h).unwrap();
    }
}
