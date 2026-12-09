//! Public-fixture resident batch planner. No keys, context decoder or oracle here.
//! A private adapter must derive and validate plans using the immutable authority.
//! The planner never changes the supplied order and never chooses algorithms.
use alloc::vec::Vec;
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
    // Flattened stable unit indices. Offset is in u32 elements, not bytes.
    indices: Vec<u32>,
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
                indices[*c as usize] = unit as u32;
                *c += 1;
            }
            stages.push(Stage { layer_index:layer as u8, buckets });
        }
        Ok(Self { kind, direction, unit_count:n, indices, stages })
    }
    pub fn kind(&self) -> UnitKind { self.kind }
    pub fn direction(&self) -> Direction { self.direction }
    pub fn unit_count(&self) -> u32 { self.unit_count }
    pub fn payload_bytes(&self) -> u32 { self.unit_count*self.kind.bytes() }
    pub fn indices(&self) -> &[u32] { &self.indices }
    pub fn stages(&self) -> &[Stage] { &self.stages }
    pub fn dispatch_count(&self) -> usize { self.stages.iter().map(|s| s.buckets.len()).sum() }
}

/// Consume a contiguous candidate window in EXACT order. Rejection consumes a
/// counter but not a swap. The next window must begin at next_counter.
/// Candidate generation is independent; swap application is not.
/// Caller supplies rank and hash domains; this is not an authority plan generator.
pub struct ShuffleCursor { next_counter: u32, remaining: usize }
impl ShuffleCursor {
    pub fn new(rank_len: usize, start_counter: u32) -> Result<Self, PlanError> {
        if !(2..=256).contains(&rank_len) { return Err(PlanError::InvalidRank); }
        Ok(Self { next_counter:start_counter, remaining:rank_len-1 })
    }
    pub fn next_counter(&self) -> u32 { self.next_counter }
    pub fn finished(&self) -> bool { self.remaining == 0 }
    pub fn consume(&mut self, rank: &mut [u8], start: u32, words: &[u32]) -> Result<usize, PlanError> {
        if start != self.next_counter { return Err(PlanError::InvalidWindow); }
        if rank.len() <= self.remaining || !(2..=256).contains(&rank.len()) { return Err(PlanError::InvalidRank); }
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
}
