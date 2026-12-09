//! Generic public-fixture SHA-256 command input packing.
//! Numeric SHA words are big endian, counters are little endian byte fields.
//! No root-key API, no private domain strings, no production route.
use alloc::vec::Vec;
pub const SHA256_IV: [u32;8]=[0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19];

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PackError { Length, Offset, Capacity, MixedShape, Empty, Workgroup }
fn pad_tail(tail:&[u8],prefix_bytes:u64)->Result<([u32;32],u32),PackError>{
    if prefix_bytes%64!=0 || tail.len()>119{return Err(PackError::Length);}
    let blocks=if tail.len()<=55 {1}else{2};
    let length=prefix_bytes.checked_add(tail.len() as u64).and_then(|n|n.checked_mul(8)).ok_or(PackError::Length)?;
    let mut bytes=[0u8;128]; bytes[..tail.len()].copy_from_slice(tail); bytes[tail.len()]=0x80;
    bytes[blocks*64-8..blocks*64].copy_from_slice(&length.to_be_bytes());
    let words=core::array::from_fn(|i|u32::from_be_bytes(bytes[i*4..i*4+4].try_into().unwrap()));
    Ok((words,blocks as u32))
}
pub struct CounterTemplate { words:[u32;40], blocks:u32, byte_offset:u32 }
impl CounterTemplate {
    /// State is the SHA-256 state after prefix_bytes (a full-block prefix).
    /// Counter placeholder is overwritten by the GPU in little-endian order.
    pub fn new(state:[u32;8],prefix_bytes:u64,tail:&[u8],byte_offset:usize)->Result<Self,PackError>{
        if byte_offset.checked_add(4).filter(|&n|n<=tail.len()).is_none(){return Err(PackError::Offset);}
        let (padded,blocks)=pad_tail(tail,prefix_bytes)?;
        let mut words=[0u32;40];words[..8].copy_from_slice(&state);words[8..].copy_from_slice(&padded);
        Ok(Self{words,blocks,byte_offset:byte_offset as u32})
    }
    pub fn words(&self)->&[u32;40]{&self.words}
}
pub struct HmacTail { words:[u32;32] }
impl HmacTail {
    /// Inner state includes ipad and all completed prefix blocks.
    /// Outer state includes exactly one opad block. Tail includes any required
    /// domain/output-counter bytes and excludes SHA padding.
    pub fn new(inner:[u32;8],outer:[u32;8],prefix_bytes:u64,tail:&[u8])->Result<Self,PackError>{
        if prefix_bytes<64 || tail.len()>55{return Err(PackError::Length);}
        let (padded,blocks)=pad_tail(tail,prefix_bytes)?;
        if blocks!=1{return Err(PackError::Length);}
        let mut words=[0u32;32];words[..8].copy_from_slice(&inner);
        words[8..16].copy_from_slice(&outer);words[16..].copy_from_slice(&padded[..16]);
        Ok(Self{words})
    }
    pub fn words(&self)->&[u32;32]{&self.words}
}
pub struct PreparedDispatch {
    input:Vec<u32>, output_words:u32, jobs:u32, push:[u32;4], push_words:usize, blocks:u32,
}
impl PreparedDispatch {
    pub fn counters(templates:&[CounterTemplate],candidates:u32,counter_base:u32,max_jobs:u32)->Result<Self,PackError>{
        let first=templates.first().ok_or(PackError::Empty)?;
        if candidates==0{return Err(PackError::Empty);}
        let count=u32::try_from(templates.len()).map_err(|_|PackError::Capacity)?;
        let jobs=count.checked_mul(candidates).filter(|&n|n<=max_jobs).ok_or(PackError::Capacity)?;
        if templates.iter().any(|t|t.blocks!=first.blocks||t.byte_offset!=first.byte_offset){return Err(PackError::MixedShape);}
        let output_words=jobs.checked_mul(8).ok_or(PackError::Capacity)?;
        let len=count.checked_mul(40).ok_or(PackError::Capacity)?;
        let mut input=Vec::new();input.try_reserve_exact(len as usize).map_err(|_|PackError::Capacity)?;
        for t in templates{input.extend_from_slice(&t.words);}
        Ok(Self{input,output_words,jobs,push:[count,candidates,counter_base,first.byte_offset],push_words:4,blocks:first.blocks})
    }
    pub fn hmac(records:&[HmacTail],max_jobs:u32)->Result<Self,PackError>{
        if records.is_empty(){return Err(PackError::Empty);}
        let jobs=u32::try_from(records.len()).map_err(|_|PackError::Capacity)?;
        if jobs>max_jobs{return Err(PackError::Capacity);}
        let output_words=jobs.checked_mul(8).ok_or(PackError::Capacity)?;
        let len=jobs.checked_mul(32).ok_or(PackError::Capacity)?;
        let mut input=Vec::new();input.try_reserve_exact(len as usize).map_err(|_|PackError::Capacity)?;
        for r in records{input.extend_from_slice(&r.words);}
        Ok(Self{input,output_words,jobs,push:[jobs,0,0,0],push_words:1,blocks:0})
    }
    pub fn input_words(&self)->&[u32]{&self.input}
    pub fn output_words(&self)->u32{self.output_words}
    pub fn push_words(&self)->&[u32]{&self.push[..self.push_words]}
    /// 1/2 selects counter shader variant; 0 selects prepared HMAC shader.
    pub fn blocks(&self)->u32{self.blocks}
    pub fn groups(&self,wg:u32,max_groups:u32)->Result<u32,PackError>{
        if wg!=32&&wg!=64{return Err(PackError::Workgroup);}
        let groups=self.jobs/wg+u32::from(self.jobs%wg!=0);
        // Last partially occupied group must not wrap gl_GlobalInvocationID.x.
        if groups>max_groups||groups.checked_mul(wg).is_none(){return Err(PackError::Capacity);}
        Ok(groups)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn padding_and_shape() {
        let t=CounterTemplate::new(SHA256_IV,0,&[0;62],58).unwrap();
        assert_eq!(t.words()[23],0x00008000);
        assert_eq!(t.words()[39],496);
        let u=CounterTemplate::new(SHA256_IV,64,&[0;4],0).unwrap();
        assert_eq!(u.words()[9],0x80000000);assert_eq!(u.words()[23],544);
        assert!(matches!(PreparedDispatch::counters(&[t,u],7,0,14),Err(PackError::MixedShape)));
        let a=CounterTemplate::new(SHA256_IV,0,&[0;62],58).unwrap();
        let b=PreparedDispatch::counters(&[a],255,0,255).unwrap();
        assert_eq!(b.input_words().len(),40);assert_eq!(b.output_words(),2040);
        assert_eq!(b.push_words(),&[1,255,0,58]);assert_eq!(b.groups(32,8),Ok(8));
        assert_eq!(b.groups(64,3),Err(PackError::Capacity));
    }
    #[test] fn hmac_tail_length_includes_prefix() {
        let t=HmacTail::new([0;8],[0;8],384,&[0;40]).unwrap();
        assert_eq!(t.words()[26],0x80000000);assert_eq!(t.words()[31],3392);
        let d=PreparedDispatch::hmac(&[t],1).unwrap();
        assert_eq!(d.push_words(),&[1]);assert_eq!(d.output_words(),8);
        assert!(matches!(HmacTail::new([0;8],[0;8],384,&[0;56]),Err(PackError::Length)));
    }
}
