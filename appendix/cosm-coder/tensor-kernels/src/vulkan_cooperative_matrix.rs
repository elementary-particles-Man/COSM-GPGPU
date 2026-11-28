use crate::{MatMulRequest, OptimizedKernelError, ReferenceKernelError};
use tensor_memory::{ElementFormat, QuantizationScheme};
use vulkan_runtime::{
    CooperativeMatrixProperty, PortableComputeRuntime, RuntimeEventCollector,
    VulkanCooperativeMatrixCapabilities, VulkanCooperativeMatrixError, VulkanRuntimeEventEvidence,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CooperativeMatrixSelectionEvidence {
    pub selected_property: CooperativeMatrixProperty,
    pub exact_divisible: bool,
    pub total_padding: u32,
    pub tile_k: u32,
    pub mn_product: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CooperativeMatrixSelection {
    pub property: CooperativeMatrixProperty,
    pub tile_m: u32,
    pub tile_n: u32,
    pub tile_k: u32,
    pub padding: (u32, u32, u32),
    pub selection_evidence: CooperativeMatrixSelectionEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CooperativeMatrixSelectionError {
    CapabilityUnavailable,
    NoCompatibleProperty,
    UnsupportedScope,
    UnsupportedOperandType,
    UnsupportedAccumulatorType,
    UnsupportedSaturatingAccumulation,
    SizeOverflow,
}

pub fn select_cooperative_matrix_property(
    caps: &VulkanCooperativeMatrixCapabilities,
    m: usize,
    n: usize,
    k: usize,
    active_prop: Option<CooperativeMatrixProperty>,
) -> Result<CooperativeMatrixSelection, CooperativeMatrixSelectionError> {
    if !caps.feature_enabled || caps.properties.is_empty() {
        return Err(CooperativeMatrixSelectionError::CapabilityUnavailable);
    }

    if m == 0 || n == 0 || k == 0 {
        return Err(CooperativeMatrixSelectionError::NoCompatibleProperty);
    }

    let mut candidates = Vec::new();
    let search_properties = if let Some(active) = active_prop {
        if caps.properties.contains(&active) {
            vec![active]
        } else {
            return Err(CooperativeMatrixSelectionError::NoCompatibleProperty);
        }
    } else {
        caps.properties.clone()
    };

    for prop in &search_properties {
        // Must be Subgroup Scope (3)
        if prop.scope != 3 {
            continue;
        }

        // Float16 activation x Q4 weight requires F16 for A and B (0), and F32 for C and Result (1)
        if prop.a_type != 0 || prop.b_type != 0 || prop.c_type != 1 || prop.result_type != 1 {
            continue;
        }

        if prop.saturating_accumulation {
            return Err(CooperativeMatrixSelectionError::UnsupportedSaturatingAccumulation);
        }

        if prop.m_size == 0 || prop.n_size == 0 || prop.k_size == 0 {
            continue;
        }

        let tile_m = prop.m_size;
        let tile_n = prop.n_size;
        let tile_k = prop.k_size;

        let m_u32 = u32::try_from(m).map_err(|_| CooperativeMatrixSelectionError::SizeOverflow)?;
        let n_u32 = u32::try_from(n).map_err(|_| CooperativeMatrixSelectionError::SizeOverflow)?;
        let k_u32 = u32::try_from(k).map_err(|_| CooperativeMatrixSelectionError::SizeOverflow)?;

        let rem_m = m_u32 % tile_m;
        let pad_m = if rem_m == 0 { 0 } else { tile_m - rem_m };

        let rem_n = n_u32 % tile_n;
        let pad_n = if rem_n == 0 { 0 } else { tile_n - rem_n };

        let rem_k = k_u32 % tile_k;
        let pad_k = if rem_k == 0 { 0 } else { tile_k - rem_k };

        let exact_divisible = pad_m == 0 && pad_n == 0 && pad_k == 0;
        let total_padding = pad_m
            .checked_add(pad_n)
            .and_then(|sum| sum.checked_add(pad_k))
            .ok_or(CooperativeMatrixSelectionError::SizeOverflow)?;

        let mn_product = tile_m
            .checked_mul(tile_n)
            .ok_or(CooperativeMatrixSelectionError::SizeOverflow)?;

        candidates.push((
            exact_divisible,
            total_padding,
            tile_k,
            mn_product,
            (
                prop.m_size,
                prop.n_size,
                prop.k_size,
                prop.a_type,
                prop.b_type,
                prop.c_type,
                prop.result_type,
                prop.scope,
            ),
            *prop,
            (pad_m, pad_n, pad_k),
        ));
    }

    if candidates.is_empty() {
        return Err(CooperativeMatrixSelectionError::NoCompatibleProperty);
    }

    // Sort according to priority:
    // 1. exact_divisible (true > false)
    // 2. total_padding (ascending)
    // 3. tile_k (descending)
    // 4. mn_product (descending)
    // 5. lexical tuple (ascending)
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.4.cmp(&b.4))
    });

    let best = &candidates[0];
    let selected_prop = best.5;
    let padding = best.6;

    let evidence = CooperativeMatrixSelectionEvidence {
        selected_property: selected_prop,
        exact_divisible: best.0,
        total_padding: best.1,
        tile_k: best.2,
        mn_product: best.3,
    };

    Ok(CooperativeMatrixSelection {
        property: selected_prop,
        tile_m: selected_prop.m_size,
        tile_n: selected_prop.n_size,
        tile_k: selected_prop.k_size,
        padding,
        selection_evidence: evidence,
    })
}

pub fn matmul_f32_q4_vulkan_cooperative_matrix(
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

    // 2. Cooperative Matrix specific constraints check
    let caps = &runtime.cooperative_capabilities;
    if !caps.feature_enabled || caps.properties.is_empty() {
        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
            VulkanCooperativeMatrixError::FeatureUnavailable,
        ));
    }

    if !runtime.cooperative_pipeline_state.is_ready || runtime.cooperative_pipeline.is_none() {
        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
            VulkanCooperativeMatrixError::PipelineCreationFailed,
        ));
    }

    // Verify property selection match
    let req_selection = select_cooperative_matrix_property(
        caps,
        req.m,
        req.n,
        req.k,
        runtime.cooperative_pipeline_state.selected_property,
    )
    .map_err(|_| {
        OptimizedKernelError::VulkanCooperativeMatrixError(
            VulkanCooperativeMatrixError::NoCompatibleProperty,
        )
    })?;

    if let Some(pipe_prop) = runtime.cooperative_pipeline_state.selected_property {
        if pipe_prop != req_selection.property {
            return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                VulkanCooperativeMatrixError::PipelinePropertyMismatch,
            ));
        }
    } else {
        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
            VulkanCooperativeMatrixError::PipelinePropertyMismatch,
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
                return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                    VulkanCooperativeMatrixError::Float16Unsupported,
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

    let exec_res = runtime.execute_cooperative_matrix(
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

    exec_res.map_err(OptimizedKernelError::VulkanCooperativeMatrixError)?;
    read_res?;

    Ok(collector.finish())
}

pub fn compare_cooperative_matrix_output_against_oracle(
    oracle: &[f32],
    actual: &[f32],
    tolerance: f32,
) -> Result<crate::OptimizedKernelComparison, crate::OptimizedKernelComparisonError> {
    crate::compare_outputs_against_oracle(oracle, actual, tolerance, tolerance, 1e-6)
}
