//! Public-fixture resident batch planner. No keys, context decoder or oracle here.
//! A private adapter must derive and validate plans using the immutable authority.
//! The planner never changes the supplied order and never chooses algorithms.
use alloc::{collections::VecDeque, vec::Vec};
pub const LAYERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction { Encrypt, Decrypt }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind { Network1280, Storage4096 }
impl UnitKind {
    pub const fn bytes(self) -> u32 { match self { Self::Network1280 => 1280, Self::Storage4096 => 4096 } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitPlan { pub canonical_ids: [u8; LAYERS] }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bucket {
    pub canonical_id: u8,
    pub layer_index: u8,
    pub index_offset: u32,
    pub count: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError { Empty, Capacity, DuplicateId, InvalidWindow, InvalidRank }
pub struct Stage {
    pub layer_index: u8,
    pub buckets: Vec<Bucket>,
}
pub struct ResidentPlan {
    kind: UnitKind,
    direction: Direction,
    unit_count: u32,
    plans: Vec<UnitPlan>,
    // Flattened stable unit indices. Offset is in u32 elements, not bytes.
    indices: Vec<u32>,
    // Reverse lookup: [chain step * unit_count + unit] -> indices slot.
    ready_offsets: Vec<u32>,
    stages: Vec<Stage>,
}
impl ResidentPlan {
    pub fn build(kind: UnitKind, direction: Direction, plans: &[UnitPlan], max_units: u32) -> Result<Self, PlanError> {
        let n = u32::try_from(plans.len()).map_err(|_| PlanError::Capacity)?;
        if n == 0 { return Err(PlanError::Empty); }
        if n > max_units || n.checked_mul(LAYERS as u32).is_none() ||
            n.checked_mul(kind.bytes()).is_none() { return Err(PlanError::Capacity); }
        let total = plans.len().checked_mul(LAYERS).ok_or(PlanError::Capacity)?;
        for p in plans {
            let mut seen = [false; 256];
            for &id in &p.canonical_ids {
                if core::mem::replace(&mut seen[id as usize], true) { return Err(PlanError::DuplicateId); }
            }
        }
        let mut indices = Vec::new();
        indices.try_reserve_exact(total).map_err(|_| PlanError::Capacity)?;
        indices.resize(total, 0);
        let mut ready_offsets = Vec::new();
        ready_offsets.try_reserve_exact(total).map_err(|_| PlanError::Capacity)?;
        ready_offsets.resize(total, 0);
        let mut stages = Vec::new();
        stages.try_reserve_exact(LAYERS).map_err(|_| PlanError::Capacity)?;
        for step in 0..LAYERS {
            let layer = match direction { Direction::Encrypt => step, Direction::Decrypt => LAYERS-1-step };
            let mut counts = [0u32; 256];
            for p in plans { counts[p.canonical_ids[layer] as usize] += 1; }
            let mut cursor = [0u32; 256];
            let mut offset = (step as u32)*n;
            let mut buckets = Vec::new();
            buckets.try_reserve_exact(counts.iter().filter(|&&c| c!=0).count()).map_err(|_| PlanError::Capacity)?;
            for (id, &count) in counts.iter().enumerate() {
                cursor[id] = offset;
                if count != 0 { buckets.push(Bucket { canonical_id:id as u8, layer_index:layer as u8, index_offset:offset, count }); }
                offset += count;
            }
            for (unit,p) in plans.iter().enumerate() {
                let c = &mut cursor[p.canonical_ids[layer] as usize];
                let slot = *c;
                indices[slot as usize] = unit as u32;
                ready_offsets[step * plans.len() + unit] = slot;
                *c += 1;
            }
            stages.push(Stage { layer_index:layer as u8, buckets });
        }
        Ok(Self { kind, direction, unit_count:n, plans:plans.to_vec(), indices, ready_offsets, stages })
    }
    pub fn kind(&self) -> UnitKind { self.kind }
    pub fn direction(&self) -> Direction { self.direction }
    pub fn unit_count(&self) -> u32 { self.unit_count }
    pub fn payload_bytes(&self) -> u32 { self.unit_count*self.kind.bytes() }
    pub fn indices(&self) -> &[u32] { &self.indices }
    pub fn stages(&self) -> &[Stage] { &self.stages }
    pub fn dispatch_count(&self) -> usize { self.stages.iter().map(|s| s.buckets.len()).sum() }
    /// Create a dependency-aware queue that exposes only work whose previous
    /// layer has completed. This is a scheduling projection; it does not
    /// choose algorithms or change the supplied chain order.
    pub fn ready_queue(&self) -> ReadyQueue {
        ReadyQueue::new(self.direction, &self.plans, self.plans.len())
    }
    /// Create a bounded active window. Only this many independent chains are
    /// admitted at once; their layer operations are then interleaved in a
    /// deterministic round-robin order. A zero window is invalid.
    pub fn ready_queue_with_window(&self, window: usize) -> Result<ReadyQueue, PlanError> {
        if window == 0 { return Err(PlanError::InvalidWindow); }
        Ok(ReadyQueue::new(self.direction, &self.plans, window.min(self.plans.len())))
    }
    /// Resolve one ready operation to the single index-table entry consumed by
    /// the existing four-word Vulkan push-constant ABI.
    pub fn ready_index(&self, item: ReadyItem) -> Result<u32, PlanError> {
        let unit = usize::try_from(item.unit_index).map_err(|_| PlanError::InvalidWindow)?;
        if unit >= self.plans.len() || item.step as usize >= LAYERS {
            return Err(PlanError::InvalidWindow);
        }
        let layer = match self.direction {
            Direction::Encrypt => item.step as usize,
            Direction::Decrypt => LAYERS - 1 - item.step as usize,
        };
        if item.layer_index as usize != layer
            || item.canonical_id != self.plans[unit].canonical_ids[layer]
        {
            return Err(PlanError::InvalidWindow);
        }
        let offset = (item.step as usize)
            .checked_mul(self.plans.len())
            .and_then(|base| base.checked_add(unit))
            .ok_or(PlanError::Capacity)?;
        let index = *self.ready_offsets.get(offset).ok_or(PlanError::InvalidWindow)?;
        if self.indices.get(index as usize) == Some(&item.unit_index) {
            Ok(index)
        } else {
            Err(PlanError::InvalidWindow)
        }
    }
}

/// One independently executable layer operation. `step` is the position in
/// the chain; `layer_index` is the physical layer selected by direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadyItem {
    pub unit_index: u32,
    pub step: u8,
    pub layer_index: u8,
    pub canonical_id: u8,
}

/// Deterministic dependency scheduler for heterogeneous chains. Every unit
/// starts with its first layer ready. Completing one item unlocks only that
/// unit's next layer, so unrelated chains can be interleaved without a global
/// layer barrier. The caller still owns execution, synchronization, and
/// output verification.
pub struct ReadyQueue {
    direction: Direction,
    plans: Vec<UnitPlan>,
    steps: Vec<u8>,
    states: Vec<u8>,
    ready: VecDeque<u32>,
    active_window: usize,
    next_activation: usize,
    in_flight: usize,
    completed: usize,
}

impl ReadyQueue {
    fn new(direction: Direction, plans: &[UnitPlan], active_window: usize) -> Self {
        let active_window = active_window.min(plans.len());
        let mut ready = VecDeque::with_capacity(active_window);
        for index in 0..active_window {
            ready.push_back(index as u32);
        }
        let mut steps = Vec::new();
        steps.resize(plans.len(), 0);
        let mut states = Vec::new();
        states.resize(plans.len(), 3);
        for state in states.iter_mut().take(active_window) { *state = 0; }
        Self {
            direction,
            plans: plans.to_vec(),
            steps,
            states,
            ready,
            active_window,
            next_activation: active_window,
            in_flight: 0,
            completed: 0,
        }
    }

    fn item(&self, unit_index: u32) -> Result<ReadyItem, PlanError> {
        let index = usize::try_from(unit_index).map_err(|_| PlanError::InvalidWindow)?;
        let plan = self.plans.get(index).ok_or(PlanError::InvalidWindow)?;
        let step = *self.steps.get(index).ok_or(PlanError::InvalidWindow)?;
        let layer_index = match self.direction {
            Direction::Encrypt => step as usize,
            Direction::Decrypt => LAYERS - 1 - step as usize,
        };
        Ok(ReadyItem {
            unit_index,
            step,
            layer_index: layer_index as u8,
            canonical_id: plan.canonical_ids[layer_index],
        })
    }

    /// Pop one ready operation. Work is never returned twice before completion.
    pub fn pop(&mut self) -> Option<ReadyItem> {
        let unit_index = self.ready.pop_front()?;
        let index = unit_index as usize;
        if self.states[index] != 0 {
            return None;
        }
        self.states[index] = 1;
        self.in_flight += 1;
        self.item(unit_index).ok()
    }

    /// Mark an operation complete and unlock only its dependent successor.
    pub fn complete(&mut self, item: ReadyItem) -> Result<(), PlanError> {
        let index = usize::try_from(item.unit_index).map_err(|_| PlanError::InvalidWindow)?;
        if self.states.get(index) != Some(&1)
            || self.steps.get(index) != Some(&item.step)
            || self.item(item.unit_index)? != item
        {
            return Err(PlanError::InvalidWindow);
        }
        self.in_flight -= 1;
        self.completed += 1;
        if item.step as usize + 1 == LAYERS {
            self.states[index] = 2;
            if self.next_activation < self.plans.len() {
                let next = self.next_activation;
                self.next_activation += 1;
                self.states[next] = 0;
                self.ready.push_back(next as u32);
            }
        } else {
            self.steps[index] += 1;
            self.states[index] = 0;
            self.ready.push_back(item.unit_index);
        }
        Ok(())
    }

    pub fn ready_len(&self) -> usize { self.ready.len() }
    pub fn active_window(&self) -> usize { self.active_window }
    pub fn in_flight(&self) -> usize { self.in_flight }
    pub fn completed(&self) -> usize { self.completed }
    pub fn total_operations(&self) -> usize { self.plans.len() * LAYERS }
    pub fn finished(&self) -> bool { self.completed == self.total_operations() && self.in_flight == 0 }
}

/// Consume a contiguous candidate window in EXACT order. Rejection consumes a
/// counter but not a swap. The next window must begin at next_counter.
/// Candidate generation is independent; swap application is not.
/// Caller supplies rank and hash domains; this is not an authority plan generator.
pub struct ShuffleCursor { next_counter: u32, remaining: usize, rank_len: usize }
impl ShuffleCursor {
    pub fn new(rank_len: usize, start_counter: u32) -> Result<Self, PlanError> {
        if !(2..=256).contains(&rank_len) { return Err(PlanError::InvalidRank); }
        Ok(Self { next_counter:start_counter, remaining:rank_len-1, rank_len })
    }
    pub fn next_counter(&self) -> u32 { self.next_counter }
    pub fn finished(&self) -> bool { self.remaining == 0 }
    pub fn consume(&mut self, rank: &mut [u8], start: u32, words: &[u32]) -> Result<usize, PlanError> {
        if start != self.next_counter { return Err(PlanError::InvalidWindow); }
        if rank.len() != self.rank_len { return Err(PlanError::InvalidRank); }
        let mut used=0;
        for &word in words {
            if self.finished() { break; }
            let range=(self.remaining+1) as u64;
            let limit=((1u64<<32)/range)*range;
            self.next_counter=self.next_counter.wrapping_add(1);
            used+=1;
            if (word as u64) < limit {
                rank.swap(self.remaining, (word as u64%range) as usize);
                self.remaining-=1;
            }
        }
        Ok(used)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn heterogeneous_forward_reverse_preserve_order() {
        let plans=[UnitPlan{canonical_ids:[1,2,3,4,5,6,7,8]},UnitPlan{canonical_ids:[2,1,3,8,7,6,5,4]},UnitPlan{canonical_ids:[1,2,3,4,5,6,7,8]}];
        for direction in [Direction::Encrypt,Direction::Decrypt] {
            let p=ResidentPlan::build(UnitKind::Storage4096,direction,&plans,3).unwrap();
            assert_eq!(p.payload_bytes(),12288);
            assert_eq!(p.indices().len(),24);
            for (step,s) in p.stages().iter().enumerate() {
                let layer=if direction==Direction::Encrypt {step}else{7-step};
                assert_eq!(s.layer_index as usize,layer);
                let mut seen=[false;3];
                for b in &s.buckets {
                    for &i in &p.indices()[b.index_offset as usize..(b.index_offset+b.count) as usize] {
                        assert!(!seen[i as usize]);seen[i as usize]=true;
                        assert_eq!(plans[i as usize].canonical_ids[layer],b.canonical_id);
                    }
                }
                assert!(seen.iter().all(|x|*x));
            }
        }
    }
    #[test]
    fn rejects_capacity_and_duplicate() {
        let p=UnitPlan{canonical_ids:[1,2,3,4,5,6,7,8]};
        assert!(matches!(ResidentPlan::build(UnitKind::Network1280,Direction::Encrypt,&[p],0),Err(PlanError::Capacity)));
        assert!(matches!(ResidentPlan::build(UnitKind::Network1280,Direction::Encrypt,&[UnitPlan{canonical_ids:[1;8]}],1),Err(PlanError::DuplicateId)));
    }
    #[test]
    fn rejection_crosses_window_and_counter_wrap() {
        let mut rank=[0,1,2];
        let mut c=ShuffleCursor::new(3,u32::MAX).unwrap();
        assert_eq!(c.consume(&mut rank,u32::MAX,&[u32::MAX]),Ok(1)); // range 3 rejects
        assert_eq!(rank,[0,1,2]);assert_eq!(c.next_counter(),0);
        assert_eq!(c.consume(&mut rank,1,&[0]),Err(PlanError::InvalidWindow));
        assert_eq!(c.consume(&mut rank,0,&[1,0,99]),Ok(2));
        assert_eq!(rank,[2,0,1]);assert!(c.finished());assert_eq!(c.next_counter(),2);
    }
    #[test]
    fn ready_queue_unlocks_only_the_completed_chain() {
        let plans=[
            UnitPlan{canonical_ids:[10,11,12,13,14,15,16,17]},
            UnitPlan{canonical_ids:[20,21,22,23,24,25,26,27]},
        ];
        let mut q=ReadyQueue::new(Direction::Encrypt,&plans,plans.len());
        assert_eq!(q.ready_len(),2);
        let first=q.pop().unwrap();
        assert_eq!(first,(ReadyItem{unit_index:0,step:0,layer_index:0,canonical_id:10}));
        assert_eq!(q.ready_len(),1);
        assert_eq!(q.complete(first),Ok(()));
        assert_eq!(q.ready_len(),2);
        let a=q.pop().unwrap();
        let b=q.pop().unwrap();
        assert_eq!(a.unit_index,1);
        assert_eq!(b,(ReadyItem{unit_index:0,step:1,layer_index:1,canonical_id:11}));
        assert_eq!(q.complete(a),Ok(()));
        assert_eq!(q.complete(b),Ok(()));
        assert_eq!(q.completed(),3);
        assert_eq!(q.in_flight(),0);
    }
    #[test]
    fn ready_queue_preserves_reverse_layer_order() {
        let plans=[UnitPlan{canonical_ids:[30,31,32,33,34,35,36,37]}];
        let mut q=ReadyQueue::new(Direction::Decrypt,&plans,plans.len());
        let mut seen=[0u8;LAYERS];
        for slot in &mut seen {
            let item=q.pop().unwrap();
            *slot=item.layer_index;
            assert_eq!(q.complete(item),Ok(()));
        }
        assert_eq!(seen,[7,6,5,4,3,2,1,0]);
        assert!(q.finished());
    }
    #[test]
    fn ready_queue_rejects_duplicate_or_stale_completion() {
        let plans=[UnitPlan{canonical_ids:[1,2,3,4,5,6,7,8]}];
        let mut q=ReadyQueue::new(Direction::Encrypt,&plans,plans.len());
        let item=q.pop().unwrap();
        assert_eq!(q.complete(item),Ok(()));
        assert_eq!(q.complete(item),Err(PlanError::InvalidWindow));
        assert_eq!(q.completed(),1);
    }
    #[test]
    fn bounded_window_interleaves_independent_chains() {
        let plans=[
            UnitPlan{canonical_ids:[1,2,3,4,5,6,7,8]},
            UnitPlan{canonical_ids:[11,12,13,14,15,16,17,18]},
            UnitPlan{canonical_ids:[21,22,23,24,25,26,27,28]},
        ];
        let mut q=ReadyQueue::new(Direction::Encrypt,&plans,2);
        let mut seen=[(u32::MAX,u8::MAX);4];
        for slot in &mut seen {
            let item=q.pop().unwrap();
            *slot=(item.unit_index,item.step);
            assert_eq!(q.complete(item),Ok(()));
        }
        assert_eq!(seen,[(0,0),(1,0),(0,1),(1,1)]);
        assert_eq!(q.active_window(),2);
        assert_eq!(q.ready_len(),2);
    }
    #[test]
    fn bounded_window_activates_next_chain_after_terminal_completion() {
        let plans=[
            UnitPlan{canonical_ids:[1,2,3,4,5,6,7,8]},
            UnitPlan{canonical_ids:[11,12,13,14,15,16,17,18]},
            UnitPlan{canonical_ids:[21,22,23,24,25,26,27,28]},
        ];
        let mut q=ReadyQueue::new(Direction::Encrypt,&plans,2);
        for _ in 0..16 {
            let item=q.pop().unwrap();
            assert!(item.unit_index < 2);
            q.complete(item).unwrap();
        }
        let item=q.pop().unwrap();
        assert_eq!(item.unit_index,2);
        assert_eq!(item.step,0);
    }
    #[test]
    fn ready_index_resolves_each_stage_bucket_entry() {
        let plans=[
            UnitPlan{canonical_ids:[1,2,3,4,5,6,7,8]},
            UnitPlan{canonical_ids:[2,1,4,3,6,5,8,7]},
        ];
        let plan=ResidentPlan::build(UnitKind::Storage4096,Direction::Encrypt,&plans,2).unwrap();
        for unit in 0..2u32 {
            for step in 0..LAYERS as u8 {
                let item=ReadyItem{unit_index:unit,step,layer_index:step,canonical_id:plans[unit as usize].canonical_ids[step as usize]};
                let offset=plan.ready_index(item).unwrap();
                assert_eq!(plan.indices()[offset as usize],unit);
            }
        }
    }
}
