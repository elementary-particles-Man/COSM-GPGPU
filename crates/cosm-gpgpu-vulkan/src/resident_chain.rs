//! Resident multi-dispatch command recording; resource ownership stays with runtime.
//! Not an independent Vulkan allocator, not a submission or completion API.
//! Public fixtures only until the existing protected-execution policy permits more.
use ash::{vk, Device};
use cosm_gpgpu_core::resident_chain::{Bucket, ResidentPlan};

#[derive(Clone, Copy)]
pub struct BoundDispatch {
    pub pipeline: vk::Pipeline,
    pub layout: vk::PipelineLayout,
    pub descriptors: vk::DescriptorSet,
    /// The specialized kernel's actual workgroup count; never guessed from payload bytes.
    pub groups_x: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordError { Unavailable, InvalidBinding, Capacity }
/// Resolve ALL pipelines before any command is emitted. A missing kernel cannot
/// produce a partially recorded chain or be silently replaced by CPU execution.
pub fn prepare<F>(plan: &ResidentPlan, max_groups_x: u32, mut bind: F) -> Result<Vec<Vec<BoundDispatch>>, RecordError>
where F: FnMut(&Bucket) -> Option<BoundDispatch> {
    let mut result=Vec::new();
    result.try_reserve_exact(plan.stages().len()).map_err(|_|RecordError::Capacity)?;
    for stage in plan.stages() {
        let mut row=Vec::new();
        row.try_reserve_exact(stage.buckets.len()).map_err(|_|RecordError::Capacity)?;
        for b in &stage.buckets {
            let d=bind(b).ok_or(RecordError::Unavailable)?;
            if d.pipeline==vk::Pipeline::null() || d.layout==vk::PipelineLayout::null()
                || d.descriptors==vk::DescriptorSet::null() || d.groups_x==0 || d.groups_x>max_groups_x {
                return Err(RecordError::InvalidBinding);
            }
            row.push(d);
        }
        result.push(row);
    }
    Ok(result)
}
/// # Safety
/// Caller owns a recording compute-capable command buffer, all bound pipelines,
/// descriptor sets and device allocations until verified completion. Bindings
/// must be compatible, validated, generation-live and disjoint between buckets
/// (including scratch and material). The index table must equal plan.indices().
/// Kernels consume four native u32 push constants: index offset, count, logical
/// layer index, unit byte size. Direction is a pipeline specialization. Every
/// kernel must finish its own intra-workgroup dependencies. Caller must establish
/// host/transfer->compute and material-preparation dependencies before entry;
/// final compute->readback and full scrub/retirement are caller responsibilities.
/// No queue submission, wait, fallback or success claim is made here.
pub unsafe fn record(device: &Device, cmd: vk::CommandBuffer, plan: &ResidentPlan,
                     bindings: &[Vec<BoundDispatch>]) -> Result<u32, RecordError> {
    if cmd==vk::CommandBuffer::null() || bindings.len()!=plan.stages().len() {
        return Err(RecordError::InvalidBinding);
    }
    let mut total=0u32;
    for (s,row) in plan.stages().iter().zip(bindings) {
        if row.len()!=s.buckets.len() { return Err(RecordError::InvalidBinding); }
        for d in row {
            if d.pipeline==vk::Pipeline::null() || d.layout==vk::PipelineLayout::null()
                || d.descriptors==vk::DescriptorSet::null() || d.groups_x==0 { return Err(RecordError::InvalidBinding); }
            total=total.checked_add(1).ok_or(RecordError::Capacity)?;
        }
    }
    for (step,(stage,row)) in plan.stages().iter().zip(bindings).enumerate() {
        if step!=0 {
            // Conservative compute memory dependency. No host round trip.
            let barrier=vk::MemoryBarrier::builder()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE).build();
            device.cmd_pipeline_barrier(cmd,vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::COMPUTE_SHADER,vk::DependencyFlags::empty(),&[barrier],&[],&[]);
        }
        for (b,d) in stage.buckets.iter().zip(row) {
            let words=[b.index_offset,b.count,b.layer_index as u32,plan.kind().bytes()];
            let mut bytes=[0u8;16];
            for (i,w) in words.iter().enumerate() {bytes[i*4..i*4+4].copy_from_slice(&w.to_ne_bytes());}
            device.cmd_bind_pipeline(cmd,vk::PipelineBindPoint::COMPUTE,d.pipeline);
            device.cmd_bind_descriptor_sets(cmd,vk::PipelineBindPoint::COMPUTE,d.layout,0,&[d.descriptors],&[]);
            device.cmd_push_constants(cmd,d.layout,vk::ShaderStageFlags::COMPUTE,0,&bytes);
            device.cmd_dispatch(cmd,d.groups_x,1,1);
        }
    }
    Ok(total)
}

/// Record a prepared SHA kernel using the existing runtime's live resources.
/// # Safety
/// Pipeline must be compiled for job.blocks() and wg, descriptors bind exactly
/// job.input_words() and job.output_words() non-overlapping words, push layout
/// matches the shader, caller owns full synchronization and resource lifetime.
/// No queue submission/completion or secret admission is implied.
pub unsafe fn record_prepared_sha256(device:&Device,cmd:vk::CommandBuffer,
    job:&cosm_gpgpu_core::prepared_sha256::PreparedDispatch,
    binding:BoundDispatch,wg:u32,max_groups:u32)->Result<(),RecordError>{
    let groups=job.groups(wg,max_groups).map_err(|_|RecordError::Capacity)?;
    if cmd==vk::CommandBuffer::null() || binding.pipeline==vk::Pipeline::null() ||
      binding.layout==vk::PipelineLayout::null() || binding.descriptors==vk::DescriptorSet::null() ||
      binding.groups_x!=groups{return Err(RecordError::InvalidBinding);}
    let mut bytes=[0u8;16];
    for (i,w) in job.push_words().iter().enumerate(){bytes[i*4..i*4+4].copy_from_slice(&w.to_ne_bytes());}
    device.cmd_bind_pipeline(cmd,vk::PipelineBindPoint::COMPUTE,binding.pipeline);
    device.cmd_bind_descriptor_sets(cmd,vk::PipelineBindPoint::COMPUTE,binding.layout,0,&[binding.descriptors],&[]);
    device.cmd_push_constants(cmd,binding.layout,vk::ShaderStageFlags::COMPUTE,0,&bytes[..job.push_words().len()*4]);
    device.cmd_dispatch(cmd,groups,1,1);
    Ok(())
}
/**
 * Record a shared-template HMAC kernel using the existing runtime's live resources.
 *
 * This is an ABI adapter only. It does not allocate, submit, wait, select a
 * pipeline, or admit production material. The caller remains responsible for
 * validating the public/template semantics, descriptor ownership, barriers,
 * retirement, and full scrub through the existing runtime.
 * # Safety
 * Pipeline must implement the shared HMAC shader ABI and `binding.descriptors`
 * must bind exactly `job.input_words()` and the disjoint output range. The
 * caller owns the command buffer, pipeline, descriptors, and allocations until
 * verified completion.
 */
pub unsafe fn record_shared_hmac(device:&Device,cmd:vk::CommandBuffer,
    job:&cosm_gpgpu_core::shared_hmac::SharedHmacDispatch,
    binding:BoundDispatch,wg:u32,max_groups:u32)->Result<(),RecordError>{
    let groups=job.groups(wg,max_groups).map_err(|_|RecordError::Capacity)?;
    if cmd==vk::CommandBuffer::null() || binding.pipeline==vk::Pipeline::null() ||
      binding.layout==vk::PipelineLayout::null() || binding.descriptors==vk::DescriptorSet::null() ||
      binding.groups_x!=groups{return Err(RecordError::InvalidBinding);}
    let mut bytes=[0u8;16];
    for (i,w) in job.push_words().iter().enumerate(){bytes[i*4..i*4+4].copy_from_slice(&w.to_ne_bytes());}
    device.cmd_bind_pipeline(cmd,vk::PipelineBindPoint::COMPUTE,binding.pipeline);
    device.cmd_bind_descriptor_sets(cmd,vk::PipelineBindPoint::COMPUTE,binding.layout,0,&[binding.descriptors],&[]);
    device.cmd_push_constants(cmd,binding.layout,vk::ShaderStageFlags::COMPUTE,0,&bytes);
    device.cmd_dispatch(cmd,groups,1,1);
    Ok(())
}

/// Record the split material/payload HMAC candidate with a three-binding ABI.
/// Binding 0 is immutable templates, binding 1 is compact job payload, and
/// binding 2 is the disjoint output range. Runtime ownership is unchanged.
pub unsafe fn record_shared_hmac_split(device:&Device,cmd:vk::CommandBuffer,
    job:&cosm_gpgpu_core::shared_hmac::SharedHmacSplitDispatch,
    binding:BoundDispatch,wg:u32,max_groups:u32)->Result<(),RecordError>{
    let groups=job.groups(wg,max_groups).map_err(|_|RecordError::Capacity)?;
    if cmd==vk::CommandBuffer::null() || binding.pipeline==vk::Pipeline::null() ||
      binding.layout==vk::PipelineLayout::null() || binding.descriptors==vk::DescriptorSet::null() ||
      binding.groups_x!=groups{return Err(RecordError::InvalidBinding);}
    let mut bytes=[0u8;16];
    for (i,w) in job.push_words().iter().enumerate(){bytes[i*4..i*4+4].copy_from_slice(&w.to_ne_bytes());}
    device.cmd_bind_pipeline(cmd,vk::PipelineBindPoint::COMPUTE,binding.pipeline);
    device.cmd_bind_descriptor_sets(cmd,vk::PipelineBindPoint::COMPUTE,binding.layout,0,&[binding.descriptors],&[]);
    device.cmd_push_constants(cmd,binding.layout,vk::ShaderStageFlags::COMPUTE,0,&bytes);
    device.cmd_dispatch(cmd,groups,1,1);
    Ok(())
}

/// Record the public full-material HMAC prefix candidate using runtime-owned resources.
/// This adapter does not allocate, submit, wait, or admit production material.
pub unsafe fn record_hmac_prefix(device:&Device,cmd:vk::CommandBuffer,
    job:&cosm_gpgpu_core::prepared_sha256::HmacPrefixDispatch,
    binding:BoundDispatch,wg:u32,max_groups:u32)->Result<(),RecordError>{
    let groups=job.groups(wg,max_groups).map_err(|_|RecordError::Capacity)?;
    if cmd==vk::CommandBuffer::null() || binding.pipeline==vk::Pipeline::null() ||
      binding.layout==vk::PipelineLayout::null() || binding.descriptors==vk::DescriptorSet::null() ||
      binding.groups_x!=groups{return Err(RecordError::InvalidBinding);}
    let mut bytes=[0u8;16];
    for (i,w) in job.push_words().iter().enumerate(){bytes[i*4..i*4+4].copy_from_slice(&w.to_ne_bytes());}
    device.cmd_bind_pipeline(cmd,vk::PipelineBindPoint::COMPUTE,binding.pipeline);
    device.cmd_bind_descriptor_sets(cmd,vk::PipelineBindPoint::COMPUTE,binding.layout,0,&[binding.descriptors],&[]);
    device.cmd_push_constants(cmd,binding.layout,vk::ShaderStageFlags::COMPUTE,0,&bytes[..4]);
    device.cmd_dispatch(cmd,groups,1,1);
    Ok(())
}
