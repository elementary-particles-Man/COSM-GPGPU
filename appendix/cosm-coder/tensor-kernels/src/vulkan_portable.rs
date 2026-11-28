#![allow(clippy::too_many_lines, clippy::manual_let_else)]

use crate::{MatMulRequest, OptimizedKernelError, ReferenceKernelError};
use tensor_memory::{ElementFormat, QuantizationScheme};
use vulkan_runtime::{
    PortableComputeRuntime, RuntimeEventCollector, VulkanPortableError, VulkanRuntimeEventEvidence,
};

pub fn matmul_f32_q4_vulkan_portable(
    runtime: &PortableComputeRuntime,
    req: &MatMulRequest,
    a: &[f32],
    b_packed_data: &[u8],
    c: &mut [f32],
) -> Result<VulkanRuntimeEventEvidence, OptimizedKernelError> {
    crate::validate_matmul_request_common(req).map_err(OptimizedKernelError::ReferenceError)?;
    crate::validate_vulkan_portable_matmul_layout(req)
        .map_err(OptimizedKernelError::ReferenceError)?;

    // Extract Quantization properties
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
        tensor_memory::ScaleFormat::Float16 => 1u32,
    };

    // 3. Size checks for bounds safety in execution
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

    let buffer_set = runtime
        .allocate_buffers(a.len(), b_packed_data.len(), c.len())
        .map_err(OptimizedKernelError::VulkanError)?;

    let mut write_and_run = || -> Result<VulkanRuntimeEventEvidence, VulkanPortableError> {
        let mut collector = RuntimeEventCollector::new();
        runtime.write_activation_recorded(&buffer_set, a, &mut collector)?;
        runtime.write_weight_recorded(&buffer_set, b_packed_data, &mut collector)?;
        runtime.execute(
            &buffer_set,
            req.m,
            req.n,
            req.k,
            qdesc.block_size,
            scheme_val,
            scale_format_val,
            &mut collector,
        )?;
        runtime.read_output_recorded(&buffer_set, c, &mut collector)?;
        Ok(collector.finish())
    };

    let res = write_and_run();
    runtime.destroy_buffer_set(buffer_set);

    res.map_err(OptimizedKernelError::VulkanError)
}

pub fn compare_vulkan_output_against_oracle(
    oracle: &[f32],
    actual: &[f32],
    tolerance: f32,
) -> Result<crate::OptimizedKernelComparison, crate::OptimizedKernelComparisonError> {
    crate::compare_outputs_against_oracle(oracle, actual, tolerance, tolerance, 1e-6)
}

pub fn dot_f32_vulkan(
    runtime: &PortableComputeRuntime,
    a: &[f32],
    b: &[f32],
    c: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    if a.len() != b.len() || c.len() != 1 {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }
    let buffer_set = runtime
        .allocate_buffers(a.len(), b.len() * 4, 1)
        .map_err(OptimizedKernelError::VulkanError)?;
    let mut write_and_run = || -> Result<(), VulkanPortableError> {
        runtime.write_activation(&buffer_set, a)?;
        runtime.write_weight(&buffer_set, bytemuck::cast_slice(b))?;
        runtime.execute_dot(&buffer_set, a.len(), c[0])?;
        runtime.read_output(&buffer_set, c)?;
        Ok(())
    };
    let res = write_and_run();
    runtime.destroy_buffer_set(buffer_set);
    res.map_err(OptimizedKernelError::VulkanError)
}

pub fn residual_add_vulkan(
    runtime: &PortableComputeRuntime,
    a: &mut [f32],
    b: &[f32],
) -> Result<(), OptimizedKernelError> {
    if a.len() != b.len() {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }
    let buffer_set = runtime
        .allocate_buffers(a.len(), b.len() * 4, a.len())
        .map_err(OptimizedKernelError::VulkanError)?;
    let mut write_and_run = || -> Result<(), VulkanPortableError> {
        runtime.write_activation(&buffer_set, a)?;
        runtime.write_weight(&buffer_set, bytemuck::cast_slice(b))?;
        runtime.execute_add(&buffer_set, a.len())?;
        runtime.read_output(&buffer_set, a)?;
        Ok(())
    };
    let res = write_and_run();
    runtime.destroy_buffer_set(buffer_set);
    res.map_err(OptimizedKernelError::VulkanError)
}

pub fn elementwise_mul_vulkan(
    runtime: &PortableComputeRuntime,
    a: &mut [f32],
    b: &[f32],
) -> Result<(), OptimizedKernelError> {
    if a.len() != b.len() {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }
    let buffer_set = runtime
        .allocate_buffers(a.len(), b.len() * 4, a.len())
        .map_err(OptimizedKernelError::VulkanError)?;
    let mut write_and_run = || -> Result<(), VulkanPortableError> {
        runtime.write_activation(&buffer_set, a)?;
        runtime.write_weight(&buffer_set, bytemuck::cast_slice(b))?;
        runtime.execute_mul(&buffer_set, a.len())?;
        runtime.read_output(&buffer_set, a)?;
        Ok(())
    };
    let res = write_and_run();
    runtime.destroy_buffer_set(buffer_set);
    res.map_err(OptimizedKernelError::VulkanError)
}

pub fn scalar_scale_vulkan(
    runtime: &PortableComputeRuntime,
    a: &mut [f32],
    scale: f32,
) -> Result<(), OptimizedKernelError> {
    let buffer_set = runtime
        .allocate_buffers(a.len(), 1, a.len())
        .map_err(OptimizedKernelError::VulkanError)?;
    let mut write_and_run = || -> Result<(), VulkanPortableError> {
        runtime.write_activation(&buffer_set, a)?;
        runtime.execute_scale(&buffer_set, a.len(), scale)?;
        runtime.read_output(&buffer_set, a)?;
        Ok(())
    };
    let res = write_and_run();
    runtime.destroy_buffer_set(buffer_set);
    res.map_err(OptimizedKernelError::VulkanError)
}

pub fn rmsnorm_vulkan(
    runtime: &PortableComputeRuntime,
    a: &mut [f32],
    w: &[f32],
    epsilon: f32,
    weight_offset: f32,
) -> Result<(), OptimizedKernelError> {
    if a.len() != w.len() {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }
    let buffer_set = runtime
        .allocate_buffers(a.len(), w.len() * 4, a.len())
        .map_err(OptimizedKernelError::VulkanError)?;
    let mut write_and_run = || -> Result<(), VulkanPortableError> {
        runtime.write_activation(&buffer_set, a)?;
        runtime.write_weight(&buffer_set, bytemuck::cast_slice(w))?;
        runtime.execute_rmsnorm(&buffer_set, a.len(), epsilon, weight_offset)?;
        runtime.read_output(&buffer_set, a)?;
        Ok(())
    };
    let res = write_and_run();
    runtime.destroy_buffer_set(buffer_set);
    res.map_err(OptimizedKernelError::VulkanError)
}

#[allow(clippy::many_single_char_names)]
pub fn matvec_f32_vulkan(
    runtime: &PortableComputeRuntime,
    w: &[f32],
    x: &[f32],
    y: &mut [f32],
    m: usize,
    n: usize,
) -> Result<(), OptimizedKernelError> {
    if w.len() != m * n || x.len() != n || y.len() != m {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }
    let buffer_set = runtime
        .allocate_buffers(w.len(), x.len() * 4, y.len())
        .map_err(OptimizedKernelError::VulkanError)?;
    let mut write_and_run = || -> Result<(), VulkanPortableError> {
        runtime.write_activation(&buffer_set, w)?;
        runtime.write_weight(&buffer_set, bytemuck::cast_slice(x))?;
        runtime.execute_matvec(&buffer_set, m, n)?;
        runtime.read_output(&buffer_set, y)?;
        Ok(())
    };
    let res = write_and_run();
    runtime.destroy_buffer_set(buffer_set);
    res.map_err(OptimizedKernelError::VulkanError)
}
