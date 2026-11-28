#![allow(clippy::manual_let_else, clippy::too_many_lines)]
use crate::{MatMulRequest, OptimizedKernelError, ReferenceKernelError};
use tensor_memory::{ElementFormat, QuantizationScheme};
use vulkan_runtime::{
    PortableComputeRuntime, RuntimeEventCollector, VulkanRuntimeEventEvidence, VulkanSubgroupError,
};

pub fn matmul_f32_q4_vulkan_subgroup(
    runtime: &PortableComputeRuntime,
    req: &MatMulRequest,
    a: &[f32],
    b_packed_data: &[u8],
    c: &mut [f32],
) -> Result<VulkanRuntimeEventEvidence, OptimizedKernelError> {
    // 1. Common semantic validation
    crate::validate_matmul_request_common(req).map_err(OptimizedKernelError::ReferenceError)?;
    crate::validate_vulkan_portable_matmul_layout(req)
        .map_err(OptimizedKernelError::ReferenceError)?;

    // 2. Subgroup specific constraints check
    let caps = &runtime.subgroup_capabilities;
    if caps.subgroup_size == 0 {
        return Err(OptimizedKernelError::VulkanSubgroupError(
            VulkanSubgroupError::UnsupportedSubgroupSize,
        ));
    }
    if !caps.compute_stage_supported || !caps.basic_supported || !caps.arithmetic_supported {
        return Err(OptimizedKernelError::VulkanSubgroupError(
            VulkanSubgroupError::CapabilityUnavailable,
        ));
    }

    if !runtime.subgroup_pipeline_state.is_ready || runtime.subgroup_pipeline.is_none() {
        return Err(OptimizedKernelError::VulkanSubgroupError(
            VulkanSubgroupError::PipelineCreationFailed,
        ));
    }

    let qdesc = match &req.b_desc.element_format {
        ElementFormat::Quantized(qd) => qd,
        _ => {
            return Err(OptimizedKernelError::ReferenceError(
                ReferenceKernelError::UnsupportedFormat,
            ));
        }
    };

    let scheme_val = match qdesc.scheme {
        QuantizationScheme::BlockQ4_0 => 1u32,
        QuantizationScheme::BlockQ4_1 => 2u32,
        _ => {
            return Err(OptimizedKernelError::ReferenceError(
                ReferenceKernelError::UnsupportedQuantizationScheme,
            ));
        }
    };

    let scale_format_val = match qdesc.scale_format {
        tensor_memory::ScaleFormat::Float32 => 0u32,
        tensor_memory::ScaleFormat::Float16 => {
            if !caps.float16_supported {
                return Err(OptimizedKernelError::VulkanSubgroupError(
                    VulkanSubgroupError::Float16Unsupported,
                ));
            }
            1u32
        }
    };

    // 3. Size checks for bounds safety
    let mk = req
        .m
        .checked_mul(req.k)
        .ok_or(OptimizedKernelError::ReferenceError(
            ReferenceKernelError::SizeOverflow,
        ))?;
    let mn = req
        .m
        .checked_mul(req.n)
        .ok_or(OptimizedKernelError::ReferenceError(
            ReferenceKernelError::SizeOverflow,
        ))?;

    if a.len() != mk {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }
    if c.len() != mn {
        return Err(OptimizedKernelError::OutputLengthMismatch);
    }

    // 4. Resource allocation & computation execution
    let buffer_set = runtime
        .allocate_buffers(a.len(), b_packed_data.len(), c.len())
        .map_err(OptimizedKernelError::VulkanError)?;

    let mut collector = RuntimeEventCollector::new();
    runtime
        .write_activation_recorded(&buffer_set, a, &mut collector)
        .map_err(OptimizedKernelError::VulkanError)?;
    runtime
        .write_weight_recorded(&buffer_set, b_packed_data, &mut collector)
        .map_err(OptimizedKernelError::VulkanError)?;

    let exec_res = runtime.execute_subgroup(
        &buffer_set,
        req.m,
        req.n,
        req.k,
        qdesc.block_size,
        scheme_val,
        scale_format_val,
        &mut collector,
    );

    let read_res = if exec_res.is_ok() {
        runtime
            .read_output_recorded(&buffer_set, c, &mut collector)
            .map_err(OptimizedKernelError::VulkanError)
    } else {
        Ok(())
    };

    runtime.destroy_buffer_set(buffer_set);

    exec_res.map_err(OptimizedKernelError::VulkanSubgroupError)?;
    read_res?;

    Ok(collector.finish())
}

pub fn compare_subgroup_output_against_oracle(
    oracle: &[f32],
    actual: &[f32],
    tolerance: f32,
) -> Result<crate::OptimizedKernelComparison, crate::OptimizedKernelComparisonError> {
    crate::compare_outputs_against_oracle(oracle, actual, tolerance, tolerance, 1e-6)
}
