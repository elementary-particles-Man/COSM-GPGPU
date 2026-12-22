//! Generic public-fixture HMAC tail packing with shared templates.
//! Independent candidate; no CSE authority data or production secret route.
//! Each job's complete padded input must already be constructed by HmacTail.
use alloc::vec::Vec;
use crate::prepared_sha256::{HmacTail,PackError};

pub struct SharedJob<'a> { pub template:u32, pub tail:&'a HmacTail }

pub struct SharedHmacDispatch {
    words:Vec<u32>, push:[u32;4], output_words:u32,
}
impl SharedHmacDispatch {
    /// patch_first and patch_count are in 32-bit words relative to the final
    /// 16-word SHA block. Midstates, length, padding, and every word outside
    /// that window must match the chosen template. Patches are full words,
    /// not byte masks; callers must use HmacTail to build valid padded blocks.
    /// The job order is unchanged. The caller supplies the actual memory budget.
    pub fn build(templates:&[HmacTail],jobs:&[SharedJob<'_>],
        patch_first:u32,patch_count:u32,max_jobs:u32,max_input_words:u32)
        ->Result<Self,PackError>{
        if templates.is_empty()||jobs.is_empty(){return Err(PackError::Empty)}
        if patch_count==0||patch_first>=16||patch_count>16-patch_first{return Err(PackError::Offset)}
        let t=u32::try_from(templates.len()).map_err(|_|PackError::Capacity)?;
        let n=u32::try_from(jobs.len()).map_err(|_|PackError::Capacity)?;
        if n>max_jobs{return Err(PackError::Capacity)}
        let len=t.checked_mul(32).and_then(|x|n.checked_mul(1+patch_count).and_then(|y|x.checked_add(y)))
            .filter(|&x|x<=max_input_words).ok_or(PackError::Capacity)?;
        let output_words=n.checked_mul(8).ok_or(PackError::Capacity)?;
        let lo=16+patch_first as usize;let hi=lo+patch_count as usize;
        // Validate all jobs before allocating the packed command input.
        for j in jobs{
            let template=templates.get(j.template as usize).ok_or(PackError::Offset)?.words();
            let full=j.tail.words();
            if template[..lo]!=full[..lo]||template[hi..]!=full[hi..]{
                return Err(PackError::MixedShape)
            }
        }
        let mut words=Vec::new();
        words.try_reserve_exact(len as usize).map_err(|_|PackError::Capacity)?;
        for t in templates{words.extend_from_slice(t.words());}
        for j in jobs{words.push(j.template);words.extend_from_slice(&j.tail.words()[lo..hi]);}
        Ok(Self{words,push:[t,n,patch_first,patch_count],output_words})
    }
    pub fn input_words(&self)->&[u32]{&self.words}
    pub fn push_words(&self)->&[u32;4]{&self.push}
    pub fn output_words(&self)->u32{self.output_words}
    pub fn groups(&self,wg:u32,max_groups:u32)->Result<u32,PackError>{
        if wg!=32&&wg!=64{return Err(PackError::Workgroup)}
        let n=self.push[1];let g=n/wg+u32::from(n%wg!=0);
        if g>max_groups||g.checked_mul(wg).is_none(){return Err(PackError::Capacity)}
        Ok(g)
    }
    pub fn full_input_words(&self)->u64{self.words.len() as u64}
}

/// Split material/payload layout for the resident three-buffer candidate.
/// Templates remain immutable in one buffer; each job stores only its template
/// index and patch words in a separate payload buffer. The packed two-buffer
/// ABI above remains the compatibility path.
pub struct SharedHmacSplitDispatch {
    templates:Vec<u32>, payload:Vec<u32>, push:[u32;4], output_words:u32,
}
impl SharedHmacSplitDispatch {
    pub fn build(templates:&[HmacTail],jobs:&[SharedJob<'_>],
        patch_first:u32,patch_count:u32,max_jobs:u32,max_template_words:u32,max_payload_words:u32)
        ->Result<Self,PackError>{
        if templates.is_empty()||jobs.is_empty(){return Err(PackError::Empty)}
        if patch_count==0||patch_first>=16||patch_count>16-patch_first{return Err(PackError::Offset)}
        let t=u32::try_from(templates.len()).map_err(|_|PackError::Capacity)?;
        let n=u32::try_from(jobs.len()).map_err(|_|PackError::Capacity)?;
        if n>max_jobs||t.checked_mul(32).filter(|&x|x<=max_template_words).is_none(){return Err(PackError::Capacity)}
        let payload_words=n.checked_mul(1+patch_count).filter(|&x|x<=max_payload_words).ok_or(PackError::Capacity)?;
        let output_words=n.checked_mul(8).ok_or(PackError::Capacity)?;
        let lo=16+patch_first as usize;let hi=lo+patch_count as usize;
        for j in jobs{
            let template=templates.get(j.template as usize).ok_or(PackError::Offset)?.words();
            let full=j.tail.words();
            if template[..lo]!=full[..lo]||template[hi..]!=full[hi..]{return Err(PackError::MixedShape)}
        }
        let mut template_words=Vec::new();template_words.try_reserve_exact((t*32) as usize).map_err(|_|PackError::Capacity)?;
        for template in templates{template_words.extend_from_slice(template.words());}
        let mut payload=Vec::new();payload.try_reserve_exact(payload_words as usize).map_err(|_|PackError::Capacity)?;
        for j in jobs{payload.push(j.template);payload.extend_from_slice(&j.tail.words()[lo..hi]);}
        Ok(Self{templates:template_words,payload,push:[t,n,patch_first,patch_count],output_words})
    }
    pub fn template_words(&self)->&[u32]{&self.templates}
    pub fn payload_words(&self)->&[u32]{&self.payload}
    pub fn push_words(&self)->&[u32;4]{&self.push}
    pub fn output_words(&self)->u32{self.output_words}
    pub fn groups(&self,wg:u32,max_groups:u32)->Result<u32,PackError>{
        if wg!=32&&wg!=64{return Err(PackError::Workgroup)}
        let n=self.push[1];let g=n/wg+u32::from(n%wg!=0);
        if g>max_groups||g.checked_mul(wg).is_none(){return Err(PackError::Capacity)}
        Ok(g)
    }
    pub fn full_input_words(&self)->u64{(self.templates.len()+self.payload.len()) as u64}
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tail(seed:u32,patch:u32)->HmacTail{
        let mut b=[0u8;40];b[20..24].copy_from_slice(&patch.to_le_bytes());
        HmacTail::new([seed;8],[seed+1;8],384,&b).unwrap()
    }
    #[test] fn reconstruct_mixed_templates_preserves_order(){
        let templates=[tail(1,0),tail(9,0)];
        let a=tail(9,123);let b=tail(1,0xffffffff);let c=tail(9,17);
        let jobs=[SharedJob{template:1,tail:&a},SharedJob{template:0,tail:&b},SharedJob{template:1,tail:&c}];
        let d=SharedHmacDispatch::build(&templates,&jobs,5,1,3,70).unwrap();
        assert_eq!(d.push_words(),&[2,3,5,1]);assert_eq!(d.input_words().len(),70);
        assert_eq!(d.full_input_words(),70);
        assert_eq!(d.output_words(),24);assert_eq!(d.groups(32,1),Ok(1));
        for (i,j) in jobs.iter().enumerate(){
            let at=64+2*i;let t=d.input_words()[at] as usize*32;
            let mut got=[0u32;32];got.copy_from_slice(&d.input_words()[t..t+32]);
            got[21]=d.input_words()[at+1];assert_eq!(&got,j.tail.words());
        }
    }
    #[test] fn rejects_mismatched_state_window_and_capacity(){
        let ts=[tail(1,0)];let a=tail(9,1);let b=tail(1,1);
        let j=[SharedJob{template:0,tail:&a}];
        assert!(matches!(SharedHmacDispatch::build(&ts,&j,5,1,1,64),Err(PackError::MixedShape)));
        let j=[SharedJob{template:0,tail:&b}];
        assert!(matches!(SharedHmacDispatch::build(&ts,&j,4,1,1,64),Err(PackError::MixedShape)));
        assert!(matches!(SharedHmacDispatch::build(&ts,&j,5,1,1,33),Err(PackError::Capacity)));
        assert!(matches!(SharedHmacDispatch::build(&ts,&j,16,1,1,64),Err(PackError::Offset)));
        let j=[SharedJob{template:1,tail:&b}];
        assert!(matches!(SharedHmacDispatch::build(&ts,&j,5,1,1,64),Err(PackError::Offset)));
    }
    #[test] fn split_layout_keeps_material_and_payload_disjoint(){
        let templates=[tail(1,0),tail(9,0)];
        let a=tail(9,123);let b=tail(1,0xffffffff);
        let jobs=[SharedJob{template:1,tail:&a},SharedJob{template:0,tail:&b}];
        let d=SharedHmacSplitDispatch::build(&templates,&jobs,5,1,2,64,4).unwrap();
        assert_eq!(d.push_words(),&[2,2,5,1]);
        assert_eq!(d.template_words().len(),64);assert_eq!(d.payload_words().len(),4);
        assert_eq!(d.full_input_words(),68);assert_eq!(d.groups(32,1),Ok(1));
        assert!(matches!(SharedHmacSplitDispatch::build(&templates,&jobs,5,1,2,63,4),Err(PackError::Capacity)));
        assert!(matches!(SharedHmacSplitDispatch::build(&templates,&jobs,5,1,2,64,3),Err(PackError::Capacity)));
    }
}
