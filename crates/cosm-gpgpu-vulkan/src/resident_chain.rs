//! Resident multi-dispatch command recording; resource ownership stays with runtime.
//! Not an independent Vulkan allocator, not a submission or completion API.
//! Public fixtures only until the existing protected-execution policy permits more.
use ash::{vk, Device};
use cosm_gpgpu_core::genuine_resident::LegacyLayerLayout;
use cosm_gpgpu_core::resident_chain::{Bucket, ReadyItem, ResidentPlan, LAYERS};

#[derive(Clone, Copy)]
pub struct BoundDispatch {
    pub pipeline: vk::Pipeline,
    pub layout: vk::PipelineLayout,
    pub descriptors: vk::DescriptorSet,
    /// The specialized kernel's actual workgroup count; never guessed from payload bytes.
    pub groups_x: u32,
}

/// One statically recorded operation from the dependency-aware ready
/// schedule. The descriptor set must bind the plan, source state, and
/// destination state expected by the existing four-word push-constant ABI.
#[derive(Clone, Copy)]
pub struct ReadyBoundDispatch {
    pub pipeline: vk::Pipeline,
    pub layout: vk::PipelineLayout,
    pub descriptors: vk::DescriptorSet,
    pub groups_x: u32,
    pub source_buffer: vk::Buffer,
    pub destination_buffer: vk::Buffer,
    pub state_offset_bytes: vk::DeviceSize,
    pub state_range_bytes: vk::DeviceSize,
}

#[derive(Clone, Copy)]
pub struct ReadyInvocation {
    pub item: ReadyItem,
    pub index_offset: u32,
    pub binding: ReadyBoundDispatch,
}

pub struct ReadySchedule {
    pub active_window: usize,
    pub invocations: Vec<ReadyInvocation>,
}
#[derive(Clone, Copy)]
pub struct LegacyPayloadCopy {
    pub source_offset_bytes: vk::DeviceSize,
    pub destination_offset_bytes: vk::DeviceSize,
    pub bytes: vk::DeviceSize,
}

pub struct LegacyBoundDispatch<'a> {
    pub pipeline: vk::Pipeline,
    pub layout: vk::PipelineLayout,
    pub descriptors: vk::DescriptorSet,
    pub groups_x: u32,
    /// The storage buffer bound by the legacy shader. Its header and material
    /// were uploaded before recording; the payload is overwritten in place.
    pub buffer: vk::Buffer,
    pub payload_offset_bytes: vk::DeviceSize,
    /// For stages after the first, copy the previous stage's payload into this
    /// buffer before dispatch. The copy is device-local and never host-visible.
    pub copy_source: Option<vk::Buffer>,
    pub copy_bytes: vk::DeviceSize,
    pub copy_regions: &'a [LegacyPayloadCopy],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordError { Unavailable, InvalidBinding, Capacity, Unsupported }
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

/// Resolve a bounded, dependency-aware schedule before command recording.
/// Binding resolution is all-or-nothing: no command is emitted here and a
/// missing operation binding rejects the complete schedule.
pub fn prepare_ready<F>(
    plan: &ResidentPlan,
    active_window: usize,
    max_groups_x: u32,
    mut bind: F,
) -> Result<ReadySchedule, RecordError>
where
    F: FnMut(ReadyItem, u32) -> Option<ReadyBoundDispatch>,
{
    let mut queue = plan
        .ready_queue_with_window(active_window)
        .map_err(|_| RecordError::Unsupported)?;
    let operation_count = (plan.unit_count() as usize)
        .checked_mul(LAYERS)
        .ok_or(RecordError::Capacity)?;
    let mut invocations = Vec::new();
    invocations
        .try_reserve_exact(operation_count)
        .map_err(|_| RecordError::Capacity)?;
    while let Some(item) = queue.pop() {
        let index_offset = plan.ready_index(item).map_err(|_| RecordError::InvalidBinding)?;
        let binding = bind(item, index_offset).ok_or(RecordError::Unavailable)?;
        if binding.pipeline == vk::Pipeline::null()
            || binding.layout == vk::PipelineLayout::null()
            || binding.descriptors == vk::DescriptorSet::null()
            || binding.groups_x == 0
            || binding.groups_x > max_groups_x
            || binding.source_buffer == vk::Buffer::null()
            || binding.destination_buffer == vk::Buffer::null()
            || binding.state_range_bytes == 0
        {
            return Err(RecordError::InvalidBinding);
        }
        invocations.push(ReadyInvocation { item, index_offset, binding });
        queue.complete(item).map_err(|_| RecordError::InvalidBinding)?;
    }
    if !queue.finished() {
        return Err(RecordError::InvalidBinding);
    }
    Ok(ReadySchedule { active_window: queue.active_window(), invocations })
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

/// Record a statically scheduled dependency-aware chain using the existing
/// resident-stage shader ABI. Each operation dispatches one index-table entry;
/// only the source/destination state range for that unit is synchronized. No
/// queue submission, wait, fallback, or success claim is made here.
pub unsafe fn record_ready(
    device: &Device,
    cmd: vk::CommandBuffer,
    plan: &ResidentPlan,
    schedule: &ReadySchedule,
) -> Result<u32, RecordError> {
    if cmd == vk::CommandBuffer::null() || schedule.active_window == 0 {
        return Err(RecordError::InvalidBinding);
    }
    let expected = (plan.unit_count() as usize)
        .checked_mul(LAYERS)
        .ok_or(RecordError::Capacity)?;
    if schedule.invocations.len() != expected {
        return Err(RecordError::InvalidBinding);
    }
    let mut queue = plan
        .ready_queue_with_window(schedule.active_window)
        .map_err(|_| RecordError::InvalidBinding)?;
    let mut total = 0u32;
    for invocation in &schedule.invocations {
        let expected_item = queue.pop().ok_or(RecordError::InvalidBinding)?;
        if expected_item != invocation.item
            || plan.ready_index(invocation.item).map_err(|_| RecordError::InvalidBinding)?
                != invocation.index_offset
        {
            return Err(RecordError::InvalidBinding);
        }
        let binding = invocation.binding;
        if binding.pipeline == vk::Pipeline::null()
            || binding.layout == vk::PipelineLayout::null()
            || binding.descriptors == vk::DescriptorSet::null()
            || binding.groups_x == 0
            || binding.source_buffer == vk::Buffer::null()
            || binding.destination_buffer == vk::Buffer::null()
            || binding.state_range_bytes == 0
        {
            return Err(RecordError::InvalidBinding);
        }
        if invocation.item.step != 0 {
            let source_barrier = vk::BufferMemoryBarrier::builder()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .buffer(binding.source_buffer)
                .offset(binding.state_offset_bytes)
                .size(binding.state_range_bytes)
                .build();
            let destination_barrier = vk::BufferMemoryBarrier::builder()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_WRITE)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .buffer(binding.destination_buffer)
                .offset(binding.state_offset_bytes)
                .size(binding.state_range_bytes)
                .build();
            if binding.source_buffer == binding.destination_buffer {
                device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[source_barrier],
                    &[],
                );
            } else {
                device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[source_barrier, destination_barrier],
                    &[],
                );
            }
        }
        let words = [
            invocation.index_offset,
            1u32,
            invocation.item.layer_index as u32,
            plan.kind().bytes(),
        ];
        let mut bytes = [0u8; 16];
        for (index, word) in words.iter().enumerate() {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_ne_bytes());
        }
        device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, binding.pipeline);
        device.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            binding.layout,
            0,
            &[binding.descriptors],
            &[],
        );
        device.cmd_push_constants(cmd, binding.layout, vk::ShaderStageFlags::COMPUTE, 0, &bytes);
        device.cmd_dispatch(cmd, binding.groups_x, 1, 1);
        queue.complete(invocation.item).map_err(|_| RecordError::InvalidBinding)?;
        total = total.checked_add(1).ok_or(RecordError::Capacity)?;
    }
    if !queue.finished() { return Err(RecordError::InvalidBinding); }
    Ok(total)
}

/// Record the existing one-storage-buffer CSE layer ABI without changing its
/// shader body. All bindings must be resolved before recording; a missing or
/// incompatible layer rejects the complete chain. Intermediate payload copies
/// stay device-local and are never routed through host memory.
///
/// # Safety
/// The caller owns the Vulkan objects until completion and has validated the
/// descriptor contents, generation, material lifetime, queue ownership,
/// readback and scrub contract. Each buffer contains the four-word legacy
/// header, its complete material rows and the payload at `payload_offset_bytes`.
pub unsafe fn record_legacy_with_timestamps(
    device: &Device,
    cmd: vk::CommandBuffer,
    plan: &ResidentPlan,
    bindings: &[Vec<LegacyBoundDispatch>],
    layouts: &[LegacyLayerLayout; LAYERS],
    query_pool: Option<(vk::QueryPool, u32)>,
) -> Result<u32, RecordError> {
    if cmd == vk::CommandBuffer::null()
        || bindings.len() != plan.stages().len()
        || plan.stages().len() != LAYERS
    {
        return Err(RecordError::InvalidBinding);
    }
    if query_pool.is_some_and(|(pool, _)| pool == vk::QueryPool::null()) {
        return Err(RecordError::InvalidBinding);
    }
    let mut total = 0u32;
    for (step, (stage, row)) in plan.stages().iter().zip(bindings).enumerate() {
        if row.len() != stage.buckets.len() || row.is_empty() {
            return Err(RecordError::Unsupported);
        }
        let layout = layouts
            .get(stage.layer_index as usize)
            .ok_or(RecordError::InvalidBinding)?;
        for (bucket, binding) in stage.buckets.iter().zip(row) {
            if bucket.canonical_id != layout.canonical_id
                || binding.pipeline == vk::Pipeline::null()
                || binding.layout == vk::PipelineLayout::null()
                || binding.descriptors == vk::DescriptorSet::null()
                || binding.buffer == vk::Buffer::null()
                || binding.groups_x == 0
                || (step == 0 && (binding.copy_source.is_some() || binding.copy_bytes != 0))
                || (step != 0
                    && (binding.copy_source.is_none()
                        || binding.copy_bytes
                            != u64::from(bucket.count) * u64::from(plan.kind().bytes())))
            {
                return Err(RecordError::InvalidBinding);
            }
            total = total.checked_add(1).ok_or(RecordError::Capacity)?;
        }
    }

    for (step, (stage, row)) in plan.stages().iter().zip(bindings).enumerate() {
        if let Some((pool, first)) = query_pool {
            let start = first
                .checked_add((step as u32).checked_mul(2).ok_or(RecordError::Capacity)?)
                .ok_or(RecordError::Capacity)?;
            device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, pool, start);
        }
        if step != 0 {
            let barrier = vk::MemoryBarrier::builder()
                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                .build();
            device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[barrier],
                &[],
                &[],
            );
        }
        for (_bucket, binding) in stage.buckets.iter().zip(row) {
            if let Some(source) = binding.copy_source {
                if source == vk::Buffer::null()
                    || binding.copy_regions.is_empty()
                    || binding
                        .copy_regions
                        .iter()
                        .map(|region| region.bytes)
                        .try_fold(0u64, u64::checked_add)
                        != Some(binding.copy_bytes)
                {
                    return Err(RecordError::InvalidBinding);
                }
                for region in binding.copy_regions {
                    let region = vk::BufferCopy::builder()
                        .src_offset(region.source_offset_bytes)
                        .dst_offset(region.destination_offset_bytes)
                        .size(region.bytes)
                        .build();
                    device.cmd_copy_buffer(cmd, source, binding.buffer, &[region]);
                }
                let barrier = vk::BufferMemoryBarrier::builder()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(binding.buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE)
                    .build();
                device.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );
            }
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, binding.pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                binding.layout,
                0,
                &[binding.descriptors],
                &[],
            );
            device.cmd_dispatch(cmd, binding.groups_x, 1, 1);
        }
        if let Some((pool, first)) = query_pool {
            let end = first
                .checked_add((step as u32).checked_mul(2).ok_or(RecordError::Capacity)?)
                .and_then(|value| value.checked_add(1))
                .ok_or(RecordError::Capacity)?;
            device.cmd_write_timestamp(cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, pool, end);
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
    let push_words = job.push_words();
    if push_words.len() > 4 {
        return Err(RecordError::InvalidBinding);
    }
    let mut bytes=[0u8;16];
    for (i,w) in push_words.iter().enumerate(){bytes[i*4..i*4+4].copy_from_slice(&w.to_ne_bytes());}
    device.cmd_bind_pipeline(cmd,vk::PipelineBindPoint::COMPUTE,binding.pipeline);
    device.cmd_bind_descriptor_sets(cmd,vk::PipelineBindPoint::COMPUTE,binding.layout,0,&[binding.descriptors],&[]);
    device.cmd_push_constants(cmd,binding.layout,vk::ShaderStageFlags::COMPUTE,0,&bytes[..push_words.len()*4]);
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
    let push_words = job.push_words();
    if push_words.len() != 1 {
        return Err(RecordError::InvalidBinding);
    }
    let mut bytes=[0u8;4];
    bytes.copy_from_slice(&push_words[0].to_ne_bytes());
    device.cmd_bind_pipeline(cmd,vk::PipelineBindPoint::COMPUTE,binding.pipeline);
    device.cmd_bind_descriptor_sets(cmd,vk::PipelineBindPoint::COMPUTE,binding.layout,0,&[binding.descriptors],&[]);
    device.cmd_push_constants(cmd,binding.layout,vk::ShaderStageFlags::COMPUTE,0,&bytes);
    device.cmd_dispatch(cmd,groups,1,1);
    Ok(())
}
