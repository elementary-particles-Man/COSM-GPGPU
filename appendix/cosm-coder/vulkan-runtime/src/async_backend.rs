#![allow(clippy::missing_errors_doc)]
use crate::async_compute::{VulkanAsyncError, VulkanExecutionSlot};
use ash::vk;

pub trait SchedulerBackend: Send + Sync {
    fn create_command_pool(
        &self,
        queue_family_index: u32,
    ) -> Result<vk::CommandPool, VulkanAsyncError>;
    fn allocate_command_buffer(
        &self,
        pool: vk::CommandPool,
    ) -> Result<vk::CommandBuffer, VulkanAsyncError>;
    fn allocate_descriptor_set(
        &self,
        pool: vk::DescriptorPool,
        layouts: &[vk::DescriptorSetLayout],
    ) -> Result<vk::DescriptorSet, VulkanAsyncError>;
    fn create_fence(&self) -> Result<vk::Fence, VulkanAsyncError>;

    fn destroy_fence(&self, fence: vk::Fence);
    fn destroy_command_pool(&self, pool: vk::CommandPool);

    fn reset_command_pool(&self, pool: vk::CommandPool) -> Result<(), VulkanAsyncError>;
    fn reset_fences(&self, fences: &[vk::Fence]) -> Result<(), VulkanAsyncError>;
    fn queue_submit(
        &self,
        command_buffer: vk::CommandBuffer,
        fence: vk::Fence,
    ) -> Result<(), VulkanAsyncError>;
    fn get_fence_status(&self, fence: vk::Fence) -> Result<bool, VulkanAsyncError>;
    fn wait_for_fences(
        &self,
        fences: &[vk::Fence],
        wait_all: bool,
        timeout: u64,
    ) -> Result<(), VulkanAsyncError>;
    fn sync_gpu_to_host(&self, slot: &mut VulkanExecutionSlot) -> Result<(), VulkanAsyncError>;
}

pub struct RealVulkanBackend {
    pub device: ash::Device,
    pub queue: vk::Queue,
}

impl SchedulerBackend for RealVulkanBackend {
    fn create_command_pool(
        &self,
        queue_family_index: u32,
    ) -> Result<vk::CommandPool, VulkanAsyncError> {
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        unsafe {
            self.device
                .create_command_pool(&pool_info, None)
                .map_err(|_| VulkanAsyncError::CommandRecordingFailed)
        }
    }

    fn allocate_command_buffer(
        &self,
        pool: vk::CommandPool,
    ) -> Result<vk::CommandBuffer, VulkanAsyncError> {
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        unsafe {
            let bufs = self
                .device
                .allocate_command_buffers(&alloc_info)
                .map_err(|_| VulkanAsyncError::CommandRecordingFailed)?;
            Ok(bufs[0])
        }
    }

    fn allocate_descriptor_set(
        &self,
        pool: vk::DescriptorPool,
        layouts: &[vk::DescriptorSetLayout],
    ) -> Result<vk::DescriptorSet, VulkanAsyncError> {
        let alloc_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool)
            .set_layouts(layouts);
        unsafe {
            let sets = self
                .device
                .allocate_descriptor_sets(&alloc_info)
                .map_err(|_| VulkanAsyncError::CommandRecordingFailed)?;
            Ok(sets[0])
        }
    }

    fn create_fence(&self) -> Result<vk::Fence, VulkanAsyncError> {
        let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
        unsafe {
            self.device
                .create_fence(&fence_info, None)
                .map_err(|_| VulkanAsyncError::CommandRecordingFailed)
        }
    }

    fn destroy_fence(&self, fence: vk::Fence) {
        unsafe {
            self.device.destroy_fence(fence, None);
        }
    }

    fn destroy_command_pool(&self, pool: vk::CommandPool) {
        unsafe {
            self.device.destroy_command_pool(pool, None);
        }
    }

    fn reset_command_pool(&self, pool: vk::CommandPool) -> Result<(), VulkanAsyncError> {
        unsafe {
            self.device
                .reset_command_pool(pool, vk::CommandPoolResetFlags::empty())
                .map_err(|_| VulkanAsyncError::CommandRecordingFailed)
        }
    }

    fn reset_fences(&self, fences: &[vk::Fence]) -> Result<(), VulkanAsyncError> {
        unsafe {
            self.device
                .reset_fences(fences)
                .map_err(|_| VulkanAsyncError::FenceResetFailed)
        }
    }

    fn queue_submit(
        &self,
        command_buffer: vk::CommandBuffer,
        fence: vk::Fence,
    ) -> Result<(), VulkanAsyncError> {
        let buffers = [command_buffer];
        let submit_info = vk::SubmitInfo::default().command_buffers(&buffers);
        unsafe {
            self.device
                .queue_submit(self.queue, &[submit_info], fence)
                .map_err(|_| VulkanAsyncError::QueueSubmissionFailed)
        }
    }

    fn get_fence_status(&self, fence: vk::Fence) -> Result<bool, VulkanAsyncError> {
        unsafe {
            self.device
                .get_fence_status(fence)
                .map_err(|_| VulkanAsyncError::FenceStatusFailed)
        }
    }

    fn wait_for_fences(
        &self,
        fences: &[vk::Fence],
        wait_all: bool,
        timeout: u64,
    ) -> Result<(), VulkanAsyncError> {
        unsafe {
            self.device
                .wait_for_fences(fences, wait_all, timeout)
                .map_err(|_| VulkanAsyncError::FenceWaitFailed)
        }
    }

    fn sync_gpu_to_host(&self, slot: &mut VulkanExecutionSlot) -> Result<(), VulkanAsyncError> {
        if let Some(set) = &slot.buffer_set {
            if slot.completed_output.len() != set.output_len {
                slot.completed_output.resize(set.output_len, 0.0);
            }
            if let Some((_, ref staging_alloc)) = set.staging_output {
                let ptr = staging_alloc
                    .mapped_ptr()
                    .ok_or(VulkanAsyncError::MapFailed)?
                    .as_ptr();
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        ptr.cast::<f32>(),
                        slot.completed_output.as_mut_ptr(),
                        set.output_len,
                    );
                }
            } else {
                let guard = set.output_alloc.lock().unwrap();
                let alloc = guard.as_ref().ok_or(VulkanAsyncError::MapFailed)?;
                let ptr = alloc
                    .mapped_ptr()
                    .ok_or(VulkanAsyncError::MapFailed)?
                    .as_ptr();
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        ptr.cast::<f32>(),
                        slot.completed_output.as_mut_ptr(),
                        set.output_len,
                    );
                }
            }
        }
        Ok(())
    }
}
