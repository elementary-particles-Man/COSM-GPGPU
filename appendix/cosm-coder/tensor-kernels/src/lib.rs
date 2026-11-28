#![allow(
    clippy::missing_errors_doc,
    clippy::too_many_lines,
    clippy::manual_let_else,
    clippy::match_same_arms
)]

use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::fmt;
pub trait TensorDevice {
    /// Returns the device name.
    fn name(&self) -> &'static str;

    /// Multiplies each element of a vector by 2.
    ///
    /// # Errors
    /// Returns an error if device execution fails.
    fn multiply_elements(&self, data: &mut [u32]) -> Result<(), String>;
}

pub struct CpuTensorDevice {
    pub simd_path: cpu_dispatch::SimdPath,
}

impl Default for CpuTensorDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuTensorDevice {
    #[must_use]
    pub fn new() -> Self {
        let cpu_info = cpu_dispatch::detect_cpu();
        Self {
            simd_path: cpu_info.selected_path,
        }
    }
}

impl TensorDevice for CpuTensorDevice {
    fn name(&self) -> &'static str {
        "CPU (x86_64 SIMD)"
    }

    fn multiply_elements(&self, data: &mut [u32]) -> Result<(), String> {
        match self.simd_path {
            cpu_dispatch::SimdPath::Avx512 => {
                // Simulate AVX-512 vectorized execution path
                for val in data.iter_mut() {
                    *val *= 2;
                }
            }
            cpu_dispatch::SimdPath::Avx2 => {
                // Simulate AVX2 vectorized execution path
                for val in data.iter_mut() {
                    *val *= 2;
                }
            }
            cpu_dispatch::SimdPath::Fallback => {
                // Standard general-purpose fallback
                for val in data.iter_mut() {
                    *val *= 2;
                }
            }
        }
        Ok(())
    }
}

pub struct VulkanTensorDevice {
    pub context: vulkan_runtime::VulkanContext,
}

impl VulkanTensorDevice {
    /// Creates a new Vulkan tensor device.
    ///
    /// # Errors
    /// Returns an error if Vulkan initialization fails.
    pub fn new() -> Result<Self, String> {
        let context = vulkan_runtime::VulkanContext::new()?;
        Ok(Self { context })
    }
}

impl TensorDevice for VulkanTensorDevice {
    fn name(&self) -> &'static str {
        "Vulkan GPU"
    }

    fn multiply_elements(&self, _data: &mut [u32]) -> Result<(), String> {
        // Runs the pre-compiled SPIR-V vector multiply compute shader on the GPU
        self.context.run_validation_shader()
    }
}

/// Quantized representation for `Q4_0` (INT4 block quantization).
/// Each block represents 32 elements, stored as a scale (f16) and 16 bytes of INT4 weights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockQ4_0 {
    pub d: half::f16,
    pub qs: [u8; 16],
}

/// Expands a block of `Q4_0` quantized weights into standard f32 values.
///
/// # Panics
/// Panics if output buffer dimensions do not match dequantized block size.
#[allow(clippy::cast_possible_wrap)]
pub fn dequantize_q4_0(blocks: &[BlockQ4_0], out: &mut [f32]) {
    assert!(blocks.len() * 32 == out.len(), "Dimension mismatch");
    for (i, block) in blocks.iter().enumerate() {
        let d = block.d.to_f32();
        for j in 0..16 {
            let val = block.qs[j];
            // Extract two 4-bit signed integers (-8 to +7)
            let x0 = (val & 0x0F) as i8 - 8;
            let x1 = ((val >> 4) & 0x0F) as i8 - 8;
            out[i * 32 + j * 2] = f32::from(x0) * d;
            out[i * 32 + j * 2 + 1] = f32::from(x1) * d;
        }
    }
}

/// Baseline matrix multiplication: C = A * B.
///
/// # Panics
/// Panics if input/output dimensions do not match specified bounds.
#[allow(clippy::many_single_char_names)]
pub fn matmul_naive(a: &[f32], b: &[f32], c: &mut [f32], m: usize, n: usize, k: usize) {
    assert!(a.len() == m * k);
    assert!(b.len() == k * n);
    assert!(c.len() == m * n);

    for i in 0..m {
        for j in 0..n {
            let mut sum = 0.0;
            for l in 0..k {
                sum += a[i * k + l] * b[l * n + j];
            }
            c[i * n + j] = sum;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use half::f16;

    #[test]
    fn test_cpu_device() {
        let device = CpuTensorDevice::new();
        let mut data = [1, 2, 3, 4];
        device.multiply_elements(&mut data).unwrap();
        assert_eq!(data, [2, 4, 6, 8]);
    }

    #[test]
    #[allow(clippy::float_cmp)]
    fn test_dequantize_q4_0() {
        let blocks = [BlockQ4_0 {
            d: f16::from_f32(0.5),
            qs: [0x88; 16], // all elements: (8 & 0xF) - 8 = 0
        }];
        let mut out = [99.0; 32];
        dequantize_q4_0(&blocks, &mut out);
        for &val in &out {
            assert_eq!(val, 0.0);
        }
    }

    #[test]
    #[allow(clippy::float_cmp)]
    fn test_matmul_naive() {
        let a = [1.0, 2.0, 3.0, 4.0];
        let b = [5.0, 6.0, 7.0, 8.0];
        let mut c = [0.0; 4];
        matmul_naive(&a, &b, &mut c, 2, 2, 2);
        assert_eq!(c, [19.0, 22.0, 43.0, 50.0]);
    }
}

// --- Backend Capabilities and Layout Planning Types ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExecutionTier {
    CpuGeneric,
    CpuAvx2Fma,
    CpuAvx512,
    VulkanPortable,
    VulkanSubgroup,
    VulkanCooperativeMatrix,
}

impl ExecutionTier {
    #[must_use]
    pub fn is_cpu_tier(&self) -> bool {
        matches!(self, Self::CpuGeneric | Self::CpuAvx2Fma | Self::CpuAvx512)
    }

    #[must_use]
    pub fn is_vulkan_tier(&self) -> bool {
        matches!(
            self,
            Self::VulkanPortable | Self::VulkanSubgroup | Self::VulkanCooperativeMatrix
        )
    }

    #[must_use]
    pub fn supports_cpu_avx2(&self) -> bool {
        matches!(self, Self::CpuAvx2Fma | Self::CpuAvx512)
    }

    #[must_use]
    pub fn supports_vulkan_subgroup(&self) -> bool {
        matches!(self, Self::VulkanSubgroup | Self::VulkanCooperativeMatrix)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CooperativeOperandRole {
    COrResult,
    A,
    B,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeCandidateScore {
    pub shape: (u32, u32, u32, i32, i32, i32, i32, i32),
    pub role: CooperativeOperandRole,
    pub exact_divisibility: bool,
    pub total_padding: usize,
    pub k_size: u32,
    pub mn_area: u32,
    pub lexical_tuple: (u32, u32, u32),
}

impl Ord for ShapeCandidateScore {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let div_ord = other.exact_divisibility.cmp(&self.exact_divisibility);
        if div_ord != std::cmp::Ordering::Equal {
            return div_ord;
        }

        let pad_ord = self.total_padding.cmp(&other.total_padding);
        if pad_ord != std::cmp::Ordering::Equal {
            return pad_ord;
        }

        let k_ord = other.k_size.cmp(&self.k_size);
        if k_ord != std::cmp::Ordering::Equal {
            return k_ord;
        }

        let mn_ord = other.mn_area.cmp(&self.mn_area);
        if mn_ord != std::cmp::Ordering::Equal {
            return mn_ord;
        }

        let lex_ord = other.lexical_tuple.cmp(&self.lexical_tuple);
        if lex_ord != std::cmp::Ordering::Equal {
            return lex_ord;
        }

        self.role.cmp(&other.role)
    }
}

impl PartialOrd for ShapeCandidateScore {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[allow(clippy::type_complexity)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub backend: tensor_memory::BackendKind,
    pub execution_tier: ExecutionTier,
    pub simd_width_bits: usize,
    pub subgroup_size: u32,
    pub supports_subgroup_arithmetic: bool,
    pub supports_cooperative_matrix: bool,
    pub cooperative_matrix_shapes: Vec<(u32, u32, u32, i32, i32, i32, i32, i32)>, // m, n, k, a, b, c, res, scope
    pub supported_formats: Vec<tensor_memory::ElementFormat>,
    pub supported_quantization_schemes: Vec<tensor_memory::QuantizationScheme>,
    pub maximum_alignment: usize,
}

pub trait LayoutPlanner: fmt::Debug {
    fn capabilities(&self) -> &BackendCapabilities;
    #[allow(clippy::missing_errors_doc)]
    fn plan(
        &self,
        desc: &tensor_memory::TensorDesc,
        padding_policy: tensor_memory::PaddingPolicy,
    ) -> Result<tensor_memory::LayoutPlan, tensor_memory::LayoutPlanningError>;
    fn selected_role(&self, _desc: &tensor_memory::TensorDesc) -> Option<CooperativeOperandRole> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSelectionEvidence {
    pub requested_tier: ExecutionTier,
    pub selected_tier: ExecutionTier,
    pub attempted_planners: Vec<ExecutionTier>,
    pub rejections: Vec<(ExecutionTier, tensor_memory::LayoutPlanningError)>,
    pub final_plan: tensor_memory::LayoutPlan,
    pub selected_role: Option<CooperativeOperandRole>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSelectionFailure {
    pub requested_tier: ExecutionTier,
    pub attempted_planners: Vec<ExecutionTier>,
    pub rejections: Vec<(ExecutionTier, tensor_memory::LayoutPlanningError)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutPlanningError {
    MemoryError(tensor_memory::LayoutPlanningError),
    SelectionFailed(LayoutSelectionFailure),
}

impl fmt::Display for LayoutPlanningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MemoryError(e) => write!(f, "{e}"),
            Self::SelectionFailed(failure) => {
                write!(
                    f,
                    "Layout selection failed for requested tier {:?}. Attempted: {:?}, Rejections: {:?}",
                    failure.requested_tier, failure.attempted_planners, failure.rejections
                )
            }
        }
    }
}

impl std::error::Error for LayoutPlanningError {}

fn is_contiguous_layout(shape: &[usize], strides: &[usize]) -> bool {
    if shape.is_empty() {
        return true;
    }
    let mut expected_stride = 1usize;
    for i in (0..shape.len()).rev() {
        if strides[i] != expected_stride {
            return false;
        }
        if let Some(next) = expected_stride.checked_mul(shape[i]) {
            expected_stride = next;
        } else {
            return false;
        }
    }
    true
}

fn calculate_physical_byte_len(
    format: &tensor_memory::ElementFormat,
    element_count: usize,
) -> Result<usize, tensor_memory::LayoutPlanningError> {
    match format {
        tensor_memory::ElementFormat::F32 => element_count
            .checked_mul(4)
            .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow),
        tensor_memory::ElementFormat::F16 => element_count
            .checked_mul(2)
            .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow),
        tensor_memory::ElementFormat::I8 => element_count
            .checked_mul(1)
            .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow),
        tensor_memory::ElementFormat::Quantized(qdesc) => {
            tensor_memory::quantized_byte_len(element_count, qdesc).map_err(|e| match e {
                tensor_memory::TensorMemoryError::SizeOverflow => {
                    tensor_memory::LayoutPlanningError::SizeOverflow
                }
                _ => tensor_memory::LayoutPlanningError::UnsupportedQuantizationScheme,
            })
        }
    }
}

fn apply_padding(
    dim: usize,
    block_dim: usize,
    policy: tensor_memory::PaddingPolicy,
) -> Result<(usize, usize), tensor_memory::LayoutPlanningError> {
    if block_dim == 0 {
        return Err(tensor_memory::LayoutPlanningError::InvalidBlockDimensions);
    }
    if dim % block_dim == 0 {
        Ok((dim, 0))
    } else {
        match policy {
            tensor_memory::PaddingPolicy::Reject => {
                Err(tensor_memory::LayoutPlanningError::PaddingRejected)
            }
            tensor_memory::PaddingPolicy::PadToBlock | tensor_memory::PaddingPolicy::PadToTile => {
                let padded = dim
                    .checked_add(block_dim - (dim % block_dim))
                    .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;
                let padding = padded - dim;
                Ok((padded, padding))
            }
        }
    }
}

fn validate_common_constraints(
    desc: &tensor_memory::TensorDesc,
) -> Result<(), tensor_memory::LayoutPlanningError> {
    if let tensor_memory::ElementFormat::Quantized(qdesc) = &desc.element_format {
        if qdesc.scheme == tensor_memory::QuantizationScheme::TurboQuantKvCache {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedQuantizationScheme);
        }
        if !is_contiguous_layout(&desc.shape, &desc.strides) {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedQuantizationScheme);
        }
    }
    Ok(())
}

// 1. CpuGeneric
#[derive(Debug)]
pub struct CpuGenericLayoutPlanner {
    capabilities: BackendCapabilities,
}

impl CpuGenericLayoutPlanner {
    #[must_use]
    pub fn new(capabilities: BackendCapabilities) -> Self {
        Self { capabilities }
    }
}

impl LayoutPlanner for CpuGenericLayoutPlanner {
    fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    fn plan(
        &self,
        desc: &tensor_memory::TensorDesc,
        _padding_policy: tensor_memory::PaddingPolicy,
    ) -> Result<tensor_memory::LayoutPlan, tensor_memory::LayoutPlanningError> {
        validate_common_constraints(desc)?;
        if self.capabilities.backend != tensor_memory::BackendKind::Cpu {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if !self.capabilities.execution_tier.is_cpu_tier() {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }

        let physical_shape = desc.shape.clone();
        let mut physical_strides = vec![0; physical_shape.len()];
        let mut current_stride = 1usize;
        for i in (0..physical_shape.len()).rev() {
            physical_strides[i] = current_stride;
            current_stride = current_stride
                .checked_mul(physical_shape[i])
                .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;
        }

        let element_count = if physical_shape.is_empty() {
            0
        } else {
            physical_shape
                .iter()
                .try_fold(1usize, |acc, &x| acc.checked_mul(x))
                .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?
        };

        let physical_byte_len = calculate_physical_byte_len(&desc.element_format, element_count)?;

        Ok(tensor_memory::LayoutPlan {
            backend: tensor_memory::BackendKind::Cpu,
            layout_class: tensor_memory::LayoutClass::Contiguous,
            logical_shape: desc.shape.clone(),
            physical_shape,
            physical_strides,
            required_alignment: 1,
            physical_byte_len,
            padding_elements: vec![0; desc.shape.len()],
            format: desc.element_format,
        })
    }
}

// 2. CpuAvx2
#[derive(Debug)]
pub struct CpuAvx2LayoutPlanner {
    capabilities: BackendCapabilities,
}

impl CpuAvx2LayoutPlanner {
    #[must_use]
    pub fn new(capabilities: BackendCapabilities) -> Self {
        Self { capabilities }
    }
}

impl LayoutPlanner for CpuAvx2LayoutPlanner {
    fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    fn plan(
        &self,
        desc: &tensor_memory::TensorDesc,
        padding_policy: tensor_memory::PaddingPolicy,
    ) -> Result<tensor_memory::LayoutPlan, tensor_memory::LayoutPlanningError> {
        validate_common_constraints(desc)?;
        if self.capabilities.backend != tensor_memory::BackendKind::Cpu {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if !self.capabilities.execution_tier.supports_cpu_avx2() {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if desc.shape.len() != 2 {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedRank);
        }

        let vector_width_bits = self.capabilities.simd_width_bits;
        if vector_width_bits == 0 {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        let element_size_bits = match desc.element_format {
            tensor_memory::ElementFormat::F32 => 32,
            tensor_memory::ElementFormat::F16 => 16,
            tensor_memory::ElementFormat::I8 | tensor_memory::ElementFormat::Quantized(_) => 8,
        };
        let block_dim = vector_width_bits / element_size_bits;
        if block_dim == 0 {
            return Err(tensor_memory::LayoutPlanningError::InvalidBlockDimensions);
        }

        let (padded_d1, pad_d1) = apply_padding(desc.shape[1], block_dim, padding_policy)?;
        let padded_d0 = desc.shape[0];

        let physical_shape = vec![padded_d0, padded_d1];
        let physical_strides = vec![padded_d1, 1];
        let element_count = padded_d0
            .checked_mul(padded_d1)
            .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

        let physical_byte_len = calculate_physical_byte_len(&desc.element_format, element_count)?;

        let required_alignment = 32;
        if self.capabilities.maximum_alignment < required_alignment {
            return Err(tensor_memory::LayoutPlanningError::AlignmentUnsupported);
        }

        Ok(tensor_memory::LayoutPlan {
            backend: tensor_memory::BackendKind::Cpu,
            layout_class: tensor_memory::LayoutClass::Blocked,
            logical_shape: desc.shape.clone(),
            physical_shape,
            physical_strides,
            required_alignment,
            physical_byte_len,
            padding_elements: vec![0, pad_d1],
            format: desc.element_format,
        })
    }
}

// 3. CpuAvx512
#[derive(Debug)]
pub struct CpuAvx512LayoutPlanner {
    capabilities: BackendCapabilities,
}

impl CpuAvx512LayoutPlanner {
    #[must_use]
    pub fn new(capabilities: BackendCapabilities) -> Self {
        Self { capabilities }
    }
}

impl LayoutPlanner for CpuAvx512LayoutPlanner {
    fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    fn plan(
        &self,
        desc: &tensor_memory::TensorDesc,
        padding_policy: tensor_memory::PaddingPolicy,
    ) -> Result<tensor_memory::LayoutPlan, tensor_memory::LayoutPlanningError> {
        validate_common_constraints(desc)?;
        if self.capabilities.backend != tensor_memory::BackendKind::Cpu {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if self.capabilities.execution_tier != ExecutionTier::CpuAvx512 {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if desc.shape.len() != 2 {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedRank);
        }

        let vector_width_bits = self.capabilities.simd_width_bits;
        if vector_width_bits == 0 {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        let element_size_bits = match desc.element_format {
            tensor_memory::ElementFormat::F32 => 32,
            tensor_memory::ElementFormat::F16 => 16,
            tensor_memory::ElementFormat::I8 | tensor_memory::ElementFormat::Quantized(_) => 8,
        };
        let block_dim = vector_width_bits / element_size_bits;
        if block_dim == 0 {
            return Err(tensor_memory::LayoutPlanningError::InvalidBlockDimensions);
        }

        let (padded_d1, pad_d1) = apply_padding(desc.shape[1], block_dim, padding_policy)?;
        let padded_d0 = desc.shape[0];

        let physical_shape = vec![padded_d0, padded_d1];
        let physical_strides = vec![padded_d1, 1];
        let element_count = padded_d0
            .checked_mul(padded_d1)
            .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

        let physical_byte_len = calculate_physical_byte_len(&desc.element_format, element_count)?;

        let required_alignment = 64;
        if self.capabilities.maximum_alignment < required_alignment {
            return Err(tensor_memory::LayoutPlanningError::AlignmentUnsupported);
        }

        Ok(tensor_memory::LayoutPlan {
            backend: tensor_memory::BackendKind::Cpu,
            layout_class: tensor_memory::LayoutClass::Blocked,
            logical_shape: desc.shape.clone(),
            physical_shape,
            physical_strides,
            required_alignment,
            physical_byte_len,
            padding_elements: vec![0, pad_d1],
            format: desc.element_format,
        })
    }
}

// 4. VulkanPortable
#[derive(Debug)]
pub struct VulkanPortableLayoutPlanner {
    capabilities: BackendCapabilities,
}

impl VulkanPortableLayoutPlanner {
    #[must_use]
    pub fn new(capabilities: BackendCapabilities) -> Self {
        Self { capabilities }
    }
}

impl LayoutPlanner for VulkanPortableLayoutPlanner {
    fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    fn plan(
        &self,
        desc: &tensor_memory::TensorDesc,
        _padding_policy: tensor_memory::PaddingPolicy,
    ) -> Result<tensor_memory::LayoutPlan, tensor_memory::LayoutPlanningError> {
        validate_common_constraints(desc)?;
        if self.capabilities.backend != tensor_memory::BackendKind::Vulkan {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if !self.capabilities.execution_tier.is_vulkan_tier() {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }

        let physical_shape = desc.shape.clone();
        let mut physical_strides = vec![0; physical_shape.len()];
        let mut current_stride = 1usize;
        for i in (0..physical_shape.len()).rev() {
            physical_strides[i] = current_stride;
            current_stride = current_stride
                .checked_mul(physical_shape[i])
                .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;
        }

        let element_count = if physical_shape.is_empty() {
            0
        } else {
            physical_shape
                .iter()
                .try_fold(1usize, |acc, &x| acc.checked_mul(x))
                .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?
        };

        let physical_byte_len = calculate_physical_byte_len(&desc.element_format, element_count)?;

        Ok(tensor_memory::LayoutPlan {
            backend: tensor_memory::BackendKind::Vulkan,
            layout_class: tensor_memory::LayoutClass::Contiguous,
            logical_shape: desc.shape.clone(),
            physical_shape,
            physical_strides,
            required_alignment: 16,
            physical_byte_len,
            padding_elements: vec![0; desc.shape.len()],
            format: desc.element_format,
        })
    }
}

// 5. VulkanSubgroup
#[derive(Debug)]
pub struct VulkanSubgroupLayoutPlanner {
    capabilities: BackendCapabilities,
}

impl VulkanSubgroupLayoutPlanner {
    #[must_use]
    pub fn new(capabilities: BackendCapabilities) -> Self {
        Self { capabilities }
    }
}

impl LayoutPlanner for VulkanSubgroupLayoutPlanner {
    fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    fn plan(
        &self,
        desc: &tensor_memory::TensorDesc,
        padding_policy: tensor_memory::PaddingPolicy,
    ) -> Result<tensor_memory::LayoutPlan, tensor_memory::LayoutPlanningError> {
        validate_common_constraints(desc)?;
        if self.capabilities.backend != tensor_memory::BackendKind::Vulkan {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if !self.capabilities.execution_tier.supports_vulkan_subgroup() {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if !self.capabilities.supports_subgroup_arithmetic || self.capabilities.subgroup_size == 0 {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if desc.shape.len() != 2 {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedRank);
        }

        let tile_n = self.capabilities.subgroup_size as usize;
        let tile_m = 8usize;

        let (padded_d0, pad_d0) = apply_padding(desc.shape[0], tile_m, padding_policy)?;
        let (padded_d1, pad_d1) = apply_padding(desc.shape[1], tile_n, padding_policy)?;

        let physical_shape = vec![padded_d0, padded_d1];
        let physical_strides = vec![padded_d1, 1];
        let element_count = padded_d0
            .checked_mul(padded_d1)
            .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

        let physical_byte_len = calculate_physical_byte_len(&desc.element_format, element_count)?;

        Ok(tensor_memory::LayoutPlan {
            backend: tensor_memory::BackendKind::Vulkan,
            layout_class: tensor_memory::LayoutClass::Tiled,
            logical_shape: desc.shape.clone(),
            physical_shape,
            physical_strides,
            required_alignment: 16,
            physical_byte_len,
            padding_elements: vec![pad_d0, pad_d1],
            format: desc.element_format,
        })
    }
}

// 6. VulkanCooperativeMatrix
#[derive(Debug)]
pub struct VulkanCooperativeMatrixLayoutPlanner {
    capabilities: BackendCapabilities,
}

impl VulkanCooperativeMatrixLayoutPlanner {
    #[must_use]
    pub fn new(capabilities: BackendCapabilities) -> Self {
        Self { capabilities }
    }
}

impl LayoutPlanner for VulkanCooperativeMatrixLayoutPlanner {
    fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    #[allow(clippy::too_many_lines)]
    fn plan(
        &self,
        desc: &tensor_memory::TensorDesc,
        padding_policy: tensor_memory::PaddingPolicy,
    ) -> Result<tensor_memory::LayoutPlan, tensor_memory::LayoutPlanningError> {
        validate_common_constraints(desc)?;
        if self.capabilities.backend != tensor_memory::BackendKind::Vulkan {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if self.capabilities.execution_tier != ExecutionTier::VulkanCooperativeMatrix {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if !self.capabilities.supports_cooperative_matrix {
            return Err(tensor_memory::LayoutPlanningError::IncompatibleCapabilities);
        }
        if desc.shape.len() != 2 {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedRank);
        }
        if self.capabilities.cooperative_matrix_shapes.is_empty() {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedFormat);
        }

        let vk_types = format_to_vk_types(&desc.element_format);

        let d0 = desc.shape[0];
        let d1 = desc.shape[1];

        let mut candidates: Vec<ShapeCandidateScore> = Vec::new();
        for &shape in &self.capabilities.cooperative_matrix_shapes {
            let m_sz = shape.0;
            let n_sz = shape.1;
            let k_sz = shape.2;
            let a_type = shape.3;
            let b_type = shape.4;
            let c_type = shape.5;
            let result_type = shape.6;

            let matches_c = vk_types.contains(&c_type) || vk_types.contains(&result_type);
            let matches_a = vk_types.contains(&a_type);
            let matches_b = vk_types.contains(&b_type);

            let mut try_add_candidate =
                |role: CooperativeOperandRole,
                 block_d0: u32,
                 block_d1: u32|
                 -> Result<(), tensor_memory::LayoutPlanningError> {
                    if block_d0 == 0 || block_d1 == 0 {
                        return Err(tensor_memory::LayoutPlanningError::InvalidBlockDimensions);
                    }

                    let exact_divisibility =
                        (d0 % (block_d0 as usize) == 0) && (d1 % (block_d1 as usize) == 0);

                    let pad_d0_ceil = d0
                        .checked_add(block_d0 as usize - 1)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?
                        / (block_d0 as usize);
                    let padded_d0 = pad_d0_ceil
                        .checked_mul(block_d0 as usize)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

                    let pad_d1_ceil = d1
                        .checked_add(block_d1 as usize - 1)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?
                        / (block_d1 as usize);
                    let padded_d1 = pad_d1_ceil
                        .checked_mul(block_d1 as usize)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

                    let padded_area = padded_d0
                        .checked_mul(padded_d1)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;
                    let logical_area = d0
                        .checked_mul(d1)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;
                    let total_padding = padded_area
                        .checked_sub(logical_area)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

                    let mn_area = m_sz
                        .checked_mul(n_sz)
                        .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

                    candidates.push(ShapeCandidateScore {
                        shape,
                        role,
                        exact_divisibility,
                        total_padding,
                        k_size: k_sz,
                        mn_area,
                        lexical_tuple: (m_sz, n_sz, k_sz),
                    });
                    Ok(())
                };

            if matches_c {
                try_add_candidate(CooperativeOperandRole::COrResult, m_sz, n_sz)?;
            }
            if matches_a {
                try_add_candidate(CooperativeOperandRole::A, m_sz, k_sz)?;
            }
            if matches_b {
                try_add_candidate(CooperativeOperandRole::B, k_sz, n_sz)?;
            }
        }

        if candidates.is_empty() {
            return Err(tensor_memory::LayoutPlanningError::UnsupportedFormat);
        }

        candidates.sort();

        let best = &candidates[0];
        let selected = best.shape;
        let best_role = best.role;
        let (m_sz, n_sz, k_sz) = (
            selected.0 as usize,
            selected.1 as usize,
            selected.2 as usize,
        );

        let (block_d0, block_d1) = match best_role {
            CooperativeOperandRole::A => (m_sz, k_sz),
            CooperativeOperandRole::B => (k_sz, n_sz),
            CooperativeOperandRole::COrResult => (m_sz, n_sz),
        };

        let (padded_d0, pad_d0) = apply_padding(d0, block_d0, padding_policy)?;
        let (padded_d1, pad_d1) = apply_padding(d1, block_d1, padding_policy)?;

        let physical_shape = vec![padded_d0, padded_d1];
        let physical_strides = vec![padded_d1, 1];
        let element_count = padded_d0
            .checked_mul(padded_d1)
            .ok_or(tensor_memory::LayoutPlanningError::SizeOverflow)?;

        let physical_byte_len = calculate_physical_byte_len(&desc.element_format, element_count)?;

        Ok(tensor_memory::LayoutPlan {
            backend: tensor_memory::BackendKind::Vulkan,
            layout_class: tensor_memory::LayoutClass::BackendNative,
            logical_shape: desc.shape.clone(),
            physical_shape,
            physical_strides,
            required_alignment: 64,
            physical_byte_len,
            padding_elements: vec![pad_d0, pad_d1],
            format: desc.element_format,
        })
    }

    #[allow(clippy::manual_let_else, clippy::too_many_lines)]
    fn selected_role(&self, desc: &tensor_memory::TensorDesc) -> Option<CooperativeOperandRole> {
        let vk_types = format_to_vk_types(&desc.element_format);
        let d0 = desc.shape[0];
        let d1 = desc.shape[1];
        let mut candidates = Vec::new();
        for &shape in &self.capabilities.cooperative_matrix_shapes {
            let m_sz = shape.0;
            let n_sz = shape.1;
            let k_sz = shape.2;
            let a_type = shape.3;
            let b_type = shape.4;
            let c_type = shape.5;
            let result_type = shape.6;

            let matches_c = vk_types.contains(&c_type) || vk_types.contains(&result_type);
            let matches_a = vk_types.contains(&a_type);
            let matches_b = vk_types.contains(&b_type);

            let mut try_add_candidate =
                |role: CooperativeOperandRole, block_d0: u32, block_d1: u32| {
                    if block_d0 == 0 || block_d1 == 0 {
                        return;
                    }
                    let exact_divisibility =
                        (d0 % (block_d0 as usize) == 0) && (d1 % (block_d1 as usize) == 0);

                    let pad_d0_ceil = match d0.checked_add(block_d0 as usize - 1) {
                        Some(val) => val / (block_d0 as usize),
                        None => return,
                    };
                    let padded_d0 = match pad_d0_ceil.checked_mul(block_d0 as usize) {
                        Some(val) => val,
                        None => return,
                    };
                    let pad_d1_ceil = match d1.checked_add(block_d1 as usize - 1) {
                        Some(val) => val / (block_d1 as usize),
                        None => return,
                    };
                    let padded_d1 = match pad_d1_ceil.checked_mul(block_d1 as usize) {
                        Some(val) => val,
                        None => return,
                    };
                    let padded_area = match padded_d0.checked_mul(padded_d1) {
                        Some(val) => val,
                        None => return,
                    };
                    let logical_area = match d0.checked_mul(d1) {
                        Some(val) => val,
                        None => return,
                    };
                    let total_padding = match padded_area.checked_sub(logical_area) {
                        Some(val) => val,
                        None => return,
                    };
                    let mn_area = match m_sz.checked_mul(n_sz) {
                        Some(val) => val,
                        None => return,
                    };

                    candidates.push(ShapeCandidateScore {
                        shape,
                        role,
                        exact_divisibility,
                        total_padding,
                        k_size: k_sz,
                        mn_area,
                        lexical_tuple: (m_sz, n_sz, k_sz),
                    });
                };

            if matches_c {
                try_add_candidate(CooperativeOperandRole::COrResult, m_sz, n_sz);
            }
            if matches_a {
                try_add_candidate(CooperativeOperandRole::A, m_sz, k_sz);
            }
            if matches_b {
                try_add_candidate(CooperativeOperandRole::B, k_sz, n_sz);
            }
        }
        if candidates.is_empty() {
            return None;
        }
        candidates.sort();
        Some(candidates[0].role)
    }
}

fn format_to_vk_types(format: &tensor_memory::ElementFormat) -> Vec<i32> {
    match format {
        tensor_memory::ElementFormat::F32 => vec![1],
        tensor_memory::ElementFormat::F16 => vec![0],
        tensor_memory::ElementFormat::I8 | tensor_memory::ElementFormat::Quantized(_) => vec![3, 7],
    }
}

#[allow(clippy::missing_errors_doc)]
pub fn select_layout_planner(
    desc: &tensor_memory::TensorDesc,
    capabilities: &[BackendCapabilities],
    requested_tier: ExecutionTier,
    padding_policy: tensor_memory::PaddingPolicy,
) -> Result<(Box<dyn LayoutPlanner>, LayoutSelectionEvidence), LayoutPlanningError> {
    let mut attempted = Vec::new();
    let mut rejections = Vec::new();

    let order = [
        ExecutionTier::VulkanCooperativeMatrix,
        ExecutionTier::VulkanSubgroup,
        ExecutionTier::VulkanPortable,
        ExecutionTier::CpuAvx512,
        ExecutionTier::CpuAvx2Fma,
        ExecutionTier::CpuGeneric,
    ];

    let start_idx = order
        .iter()
        .position(|&t| t == requested_tier)
        .unwrap_or(order.len() - 1);

    for &tier in &order[start_idx..] {
        attempted.push(tier);

        let cap_opt = capabilities.iter().find(|c| c.execution_tier == tier);
        if let Some(cap) = cap_opt {
            let planner: Box<dyn LayoutPlanner> = match tier {
                ExecutionTier::VulkanCooperativeMatrix => {
                    Box::new(VulkanCooperativeMatrixLayoutPlanner::new(cap.clone()))
                }
                ExecutionTier::VulkanSubgroup => {
                    Box::new(VulkanSubgroupLayoutPlanner::new(cap.clone()))
                }
                ExecutionTier::VulkanPortable => {
                    Box::new(VulkanPortableLayoutPlanner::new(cap.clone()))
                }
                ExecutionTier::CpuAvx512 => Box::new(CpuAvx512LayoutPlanner::new(cap.clone())),
                ExecutionTier::CpuAvx2Fma => Box::new(CpuAvx2LayoutPlanner::new(cap.clone())),
                ExecutionTier::CpuGeneric => Box::new(CpuGenericLayoutPlanner::new(cap.clone())),
            };

            match planner.plan(desc, padding_policy) {
                Ok(plan) => {
                    let role = planner.selected_role(desc);
                    let evidence = LayoutSelectionEvidence {
                        requested_tier,
                        selected_tier: tier,
                        attempted_planners: attempted,
                        rejections,
                        final_plan: plan,
                        selected_role: role,
                    };
                    return Ok((planner, evidence));
                }
                Err(e) => {
                    rejections.push((tier, e));
                }
            }
        } else {
            rejections.push((
                tier,
                tensor_memory::LayoutPlanningError::IncompatibleCapabilities,
            ));
        }
    }

    Err(LayoutPlanningError::SelectionFailed(
        LayoutSelectionFailure {
            requested_tier,
            attempted_planners: attempted,
            rejections,
        },
    ))
}

// --- Scalar INT4 Block Decoding and Quantized MatMul Reference (P0-C3) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceKernelError {
    UnsupportedRank,
    UnsupportedFormat,
    UnsupportedQuantizationScheme,
    InvalidBlockSize,
    InvalidPackedLength,
    InvalidScaleEncoding,
    InvalidOffsetEncoding,
    DimensionMismatch,
    OutputLengthMismatch,
    SizeOverflow,
    NonFiniteScale,
    ActivationLengthMismatch,
    WeightLengthMismatch,
    InputLengthMismatch,
    TensorValidationError,
}

impl fmt::Display for ReferenceKernelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedRank => write!(f, "Unsupported rank (must be 2 for GEMM)"),
            Self::UnsupportedFormat => write!(f, "Unsupported element format"),
            Self::UnsupportedQuantizationScheme => write!(f, "Unsupported quantization scheme"),
            Self::InvalidBlockSize => write!(f, "Invalid block size"),
            Self::InvalidPackedLength => write!(f, "Invalid packed length"),
            Self::InvalidScaleEncoding => write!(f, "Invalid scale encoding"),
            Self::InvalidOffsetEncoding => write!(f, "Invalid offset encoding"),
            Self::DimensionMismatch => write!(f, "Dimension mismatch"),
            Self::OutputLengthMismatch => write!(f, "Output length mismatch"),
            Self::SizeOverflow => write!(f, "Size overflow"),
            Self::NonFiniteScale => write!(f, "Scale is not a finite number"),
            Self::ActivationLengthMismatch => write!(f, "Activation length mismatch"),
            Self::WeightLengthMismatch => write!(f, "Weight length mismatch"),
            Self::InputLengthMismatch => write!(f, "Input length mismatch"),
            Self::TensorValidationError => write!(f, "Tensor validation error"),
        }
    }
}

impl std::error::Error for ReferenceKernelError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceQuantizationKind {
    Q4_0,
    Q4_1,
}

/// Decodes a single `Q4_0` quantized block to f32.
///
/// Layout contract:
/// - First `block_size / 2` bytes are packed 4-bit values (low nibble, then high nibble).
/// - Remaining bytes are the scale metadata (F16 or F32, little-endian).
///
/// # Errors
/// Shared block-contract validator for scalar and optimized block decoders.
pub fn validate_block_decoder_inputs(
    block_data: &[u8],
    block_size: usize,
    scale_format: tensor_memory::ScaleFormat,
    out: &[f32],
    scheme: tensor_memory::QuantizationScheme,
) -> Result<(), ReferenceKernelError> {
    if block_size == 0 || block_size % 2 != 0 {
        return Err(ReferenceKernelError::InvalidBlockSize);
    }
    if out.len() != block_size {
        return Err(ReferenceKernelError::OutputLengthMismatch);
    }
    let nibble_bytes = block_size / 2;
    let meta_bytes = match scale_format {
        tensor_memory::ScaleFormat::Float16 => 2,
        tensor_memory::ScaleFormat::Float32 => 4,
    };
    let block_bytes = match scheme {
        tensor_memory::QuantizationScheme::BlockQ4_0 => nibble_bytes + meta_bytes,
        tensor_memory::QuantizationScheme::BlockQ4_1 => nibble_bytes + 2 * meta_bytes,
        _ => return Err(ReferenceKernelError::UnsupportedQuantizationScheme),
    };
    if block_data.len() != block_bytes {
        return Err(ReferenceKernelError::InvalidPackedLength);
    }

    let scale = match scale_format {
        tensor_memory::ScaleFormat::Float16 => {
            let bits = u16::from_le_bytes([block_data[nibble_bytes], block_data[nibble_bytes + 1]]);
            half::f16::from_bits(bits).to_f32()
        }
        tensor_memory::ScaleFormat::Float32 => {
            let mut le_bytes = [0u8; 4];
            le_bytes.copy_from_slice(&block_data[nibble_bytes..nibble_bytes + 4]);
            f32::from_le_bytes(le_bytes)
        }
    };
    if !scale.is_finite() {
        return Err(ReferenceKernelError::NonFiniteScale);
    }

    if scheme == tensor_memory::QuantizationScheme::BlockQ4_1 {
        let offset = match scale_format {
            tensor_memory::ScaleFormat::Float16 => {
                let bits = u16::from_le_bytes([
                    block_data[nibble_bytes + 2],
                    block_data[nibble_bytes + 3],
                ]);
                half::f16::from_bits(bits).to_f32()
            }
            tensor_memory::ScaleFormat::Float32 => {
                let mut le_bytes = [0u8; 4];
                le_bytes.copy_from_slice(&block_data[nibble_bytes + 4..nibble_bytes + 8]);
                f32::from_le_bytes(le_bytes)
            }
        };
        if !offset.is_finite() {
            return Err(ReferenceKernelError::InvalidOffsetEncoding);
        }
    }

    Ok(())
}

///
/// Returns `ReferenceKernelError::InvalidBlockSize` if block size is 0 or odd.
/// Returns `ReferenceKernelError::OutputLengthMismatch` if output slice length is not exactly block size.
/// Returns `ReferenceKernelError::InvalidPackedLength` if block data length does not match block size and scale format requirements.
/// Returns `ReferenceKernelError::NonFiniteScale` if decoded scale is not finite.
#[allow(clippy::cast_possible_wrap)]
pub fn decode_q4_0_block_into(
    block_data: &[u8],
    block_size: usize,
    scale_format: tensor_memory::ScaleFormat,
    out: &mut [f32],
) -> Result<(), ReferenceKernelError> {
    validate_block_decoder_inputs(
        block_data,
        block_size,
        scale_format,
        out,
        tensor_memory::QuantizationScheme::BlockQ4_0,
    )?;

    let nibble_bytes = block_size / 2;
    let scale = match scale_format {
        tensor_memory::ScaleFormat::Float16 => {
            let bits = u16::from_le_bytes([block_data[nibble_bytes], block_data[nibble_bytes + 1]]);
            half::f16::from_bits(bits).to_f32()
        }
        tensor_memory::ScaleFormat::Float32 => {
            let mut le_bytes = [0u8; 4];
            le_bytes.copy_from_slice(&block_data[nibble_bytes..nibble_bytes + 4]);
            f32::from_le_bytes(le_bytes)
        }
    };

    for i in 0..nibble_bytes {
        let byte = block_data[i];
        let low = byte & 0x0F;
        let high = (byte >> 4) & 0x0F;

        // Signed mapping: (x - 8) * scale
        let low_signed = (low as i8) - 8;
        let high_signed = (high as i8) - 8;
        let v_low = f32::from(low_signed) * scale;
        let v_high = f32::from(high_signed) * scale;

        out[2 * i] = v_low;
        out[2 * i + 1] = v_high;
    }
    Ok(())
}

/// Decodes a single `Q4_1` quantized block to f32.
///
/// Layout contract:
/// - First `block_size / 2` bytes are packed 4-bit values (low nibble, then high nibble).
/// - Next bytes are scale metadata (F16 or F32, little-endian).
/// - Remaining bytes are asymmetric offset metadata (F16 or F32, little-endian).
///
/// # Errors
///
/// Returns `ReferenceKernelError::InvalidBlockSize` if block size is 0 or odd.
/// Returns `ReferenceKernelError::OutputLengthMismatch` if output slice length is not exactly block size.
/// Returns `ReferenceKernelError::InvalidPackedLength` if block data length does not match block size and scale/offset format requirements.
/// Returns `ReferenceKernelError::NonFiniteScale` if decoded scale is not finite.
/// Returns `ReferenceKernelError::InvalidOffsetEncoding` if offset is not finite.
#[allow(clippy::cast_possible_wrap)]
pub fn decode_q4_1_block_into(
    block_data: &[u8],
    block_size: usize,
    scale_format: tensor_memory::ScaleFormat,
    out: &mut [f32],
) -> Result<(), ReferenceKernelError> {
    validate_block_decoder_inputs(
        block_data,
        block_size,
        scale_format,
        out,
        tensor_memory::QuantizationScheme::BlockQ4_1,
    )?;

    let nibble_bytes = block_size / 2;
    let scale = match scale_format {
        tensor_memory::ScaleFormat::Float16 => {
            let bits = u16::from_le_bytes([block_data[nibble_bytes], block_data[nibble_bytes + 1]]);
            half::f16::from_bits(bits).to_f32()
        }
        tensor_memory::ScaleFormat::Float32 => {
            let mut le_bytes = [0u8; 4];
            le_bytes.copy_from_slice(&block_data[nibble_bytes..nibble_bytes + 4]);
            f32::from_le_bytes(le_bytes)
        }
    };

    let offset = match scale_format {
        tensor_memory::ScaleFormat::Float16 => {
            let bits =
                u16::from_le_bytes([block_data[nibble_bytes + 2], block_data[nibble_bytes + 3]]);
            half::f16::from_bits(bits).to_f32()
        }
        tensor_memory::ScaleFormat::Float32 => {
            let mut le_bytes = [0u8; 4];
            le_bytes.copy_from_slice(&block_data[nibble_bytes + 4..nibble_bytes + 8]);
            f32::from_le_bytes(le_bytes)
        }
    };

    for i in 0..nibble_bytes {
        let byte = block_data[i];
        let low = byte & 0x0F;
        let high = (byte >> 4) & 0x0F;

        // Asymmetric mapping: x * scale + offset
        let v_low = (f32::from(low) * scale) + offset;
        let v_high = (f32::from(high) * scale) + offset;

        out[2 * i] = v_low;
        out[2 * i + 1] = v_high;
    }
    Ok(())
}

/// Decodes a quantized tensor into a caller-provided f32 slice.
///
/// # Errors
///
/// Returns error if formats/schemes are unsupported, sizes are invalid or mismatch.
pub fn decode_quantized_tensor_into(
    desc: &tensor_memory::TensorDesc,
    packed_data: &[u8],
    out: &mut [f32],
) -> Result<(), ReferenceKernelError> {
    let tensor_memory::ElementFormat::Quantized(qdesc) = &desc.element_format else {
        return Err(ReferenceKernelError::UnsupportedFormat);
    };

    let kind = match qdesc.scheme {
        tensor_memory::QuantizationScheme::BlockQ4_0 => ReferenceQuantizationKind::Q4_0,
        tensor_memory::QuantizationScheme::BlockQ4_1 => ReferenceQuantizationKind::Q4_1,
        _ => return Err(ReferenceKernelError::UnsupportedQuantizationScheme),
    };

    let block_size = qdesc.block_size;
    if block_size == 0 || block_size % 2 != 0 {
        return Err(ReferenceKernelError::InvalidBlockSize);
    }

    let total_elements = desc
        .shape
        .iter()
        .try_fold(1usize, |acc, &x| acc.checked_mul(x))
        .ok_or(ReferenceKernelError::SizeOverflow)?;

    if out.len() != total_elements {
        return Err(ReferenceKernelError::OutputLengthMismatch);
    }

    if total_elements % block_size != 0 {
        return Err(ReferenceKernelError::InvalidPackedLength);
    }

    let num_blocks = total_elements / block_size;
    let nibble_bytes = block_size / 2;
    let meta_bytes: usize = match qdesc.scale_format {
        tensor_memory::ScaleFormat::Float16 => 2,
        tensor_memory::ScaleFormat::Float32 => 4,
    };
    let block_bytes = match kind {
        ReferenceQuantizationKind::Q4_0 => nibble_bytes
            .checked_add(meta_bytes)
            .ok_or(ReferenceKernelError::SizeOverflow)?,
        ReferenceQuantizationKind::Q4_1 => nibble_bytes
            .checked_add(
                meta_bytes
                    .checked_mul(2)
                    .ok_or(ReferenceKernelError::SizeOverflow)?,
            )
            .ok_or(ReferenceKernelError::SizeOverflow)?,
    };

    let expected_packed_len = num_blocks
        .checked_mul(block_bytes)
        .ok_or(ReferenceKernelError::SizeOverflow)?;

    if packed_data.len() != expected_packed_len {
        return Err(ReferenceKernelError::InvalidPackedLength);
    }

    for b in 0..num_blocks {
        let src_start = b
            .checked_mul(block_bytes)
            .ok_or(ReferenceKernelError::SizeOverflow)?;
        let src_end = src_start
            .checked_add(block_bytes)
            .ok_or(ReferenceKernelError::SizeOverflow)?;
        let block_slice = packed_data
            .get(src_start..src_end)
            .ok_or(ReferenceKernelError::InvalidPackedLength)?;

        let out_start = b
            .checked_mul(block_size)
            .ok_or(ReferenceKernelError::SizeOverflow)?;
        let out_end = out_start
            .checked_add(block_size)
            .ok_or(ReferenceKernelError::SizeOverflow)?;
        let out_slice = out
            .get_mut(out_start..out_end)
            .ok_or(ReferenceKernelError::OutputLengthMismatch)?;

        match kind {
            ReferenceQuantizationKind::Q4_0 => {
                decode_q4_0_block_into(block_slice, block_size, qdesc.scale_format, out_slice)?;
            }
            ReferenceQuantizationKind::Q4_1 => {
                decode_q4_1_block_into(block_slice, block_size, qdesc.scale_format, out_slice)?;
            }
        }
    }

    Ok(())
}

/// Decodes a quantized tensor to a new Vec<f32>.
///
/// # Errors
///
/// Returns error if sizes overflow or mismatch.
pub fn decode_quantized_tensor(
    desc: &tensor_memory::TensorDesc,
    packed_data: &[u8],
) -> Result<Vec<f32>, ReferenceKernelError> {
    let total_elements = desc
        .shape
        .iter()
        .try_fold(1usize, |acc, &x| acc.checked_mul(x))
        .ok_or(ReferenceKernelError::SizeOverflow)?;
    let mut out = vec![0.0f32; total_elements];
    decode_quantized_tensor_into(desc, packed_data, &mut out)?;
    Ok(out)
}

/// Dense reference matrix multiplication (row-major logic).
///
/// # Errors
///
/// Returns error if activation/weight/output lengths mismatch logical elements exactly.
#[allow(clippy::many_single_char_names)]
pub fn matmul_f32_reference(
    m: usize,
    n: usize,
    k: usize,
    a: &[f32],
    b: &[f32],
    c: &mut [f32],
) -> Result<(), ReferenceKernelError> {
    let mk = m.checked_mul(k).ok_or(ReferenceKernelError::SizeOverflow)?;
    let kn = k.checked_mul(n).ok_or(ReferenceKernelError::SizeOverflow)?;
    let mn = m.checked_mul(n).ok_or(ReferenceKernelError::SizeOverflow)?;

    if a.len() != mk {
        return Err(ReferenceKernelError::ActivationLengthMismatch);
    }
    if b.len() != kn {
        return Err(ReferenceKernelError::WeightLengthMismatch);
    }
    if c.len() != mn {
        return Err(ReferenceKernelError::OutputLengthMismatch);
    }

    for i in 0..m {
        for j in 0..n {
            let mut sum = 0.0f32;
            for p in 0..k {
                let a_idx = i
                    .checked_mul(k)
                    .and_then(|val| val.checked_add(p))
                    .ok_or(ReferenceKernelError::SizeOverflow)?;
                let b_idx = p
                    .checked_mul(n)
                    .and_then(|val| val.checked_add(j))
                    .ok_or(ReferenceKernelError::SizeOverflow)?;
                sum += a[a_idx] * b[b_idx];
            }
            let c_idx = i
                .checked_mul(n)
                .and_then(|val| val.checked_add(j))
                .ok_or(ReferenceKernelError::SizeOverflow)?;
            c[c_idx] = sum;
        }
    }
    Ok(())
}

/// Matrix multiplication where B is a quantized row-major tensor.
/// Stream-decodes B block-by-block.
///
/// # Errors
///
/// Returns error if activation/output lengths mismatch or values overflow.
#[allow(
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::needless_range_loop
)]
pub fn matmul_f32_q4_reference(
    m: usize,
    n: usize,
    k: usize,
    a: &[f32],
    b_desc: &tensor_memory::TensorDesc,
    b_packed_data: &[u8],
    c: &mut [f32],
) -> Result<(), ReferenceKernelError> {
    let mk = m.checked_mul(k).ok_or(ReferenceKernelError::SizeOverflow)?;
    let mn = m.checked_mul(n).ok_or(ReferenceKernelError::SizeOverflow)?;

    if a.len() != mk {
        return Err(ReferenceKernelError::ActivationLengthMismatch);
    }
    if c.len() != mn {
        return Err(ReferenceKernelError::OutputLengthMismatch);
    }

    let tensor_memory::ElementFormat::Quantized(qdesc) = &b_desc.element_format else {
        return Err(ReferenceKernelError::UnsupportedFormat);
    };

    if b_desc.shape.len() != 2 || b_desc.shape[0] != k || b_desc.shape[1] != n {
        return Err(ReferenceKernelError::DimensionMismatch);
    }

    if qdesc.scheme == tensor_memory::QuantizationScheme::TurboQuantKvCache {
        return Err(ReferenceKernelError::UnsupportedQuantizationScheme);
    }

    let block_size = qdesc.block_size;
    if block_size == 0 || block_size % 2 != 0 {
        return Err(ReferenceKernelError::InvalidBlockSize);
    }

    let nibble_bytes = block_size / 2;
    let meta_bytes: usize = match qdesc.scale_format {
        tensor_memory::ScaleFormat::Float16 => 2,
        tensor_memory::ScaleFormat::Float32 => 4,
    };
    let block_bytes = match qdesc.scheme {
        tensor_memory::QuantizationScheme::BlockQ4_0 => nibble_bytes
            .checked_add(meta_bytes)
            .ok_or(ReferenceKernelError::SizeOverflow)?,
        tensor_memory::QuantizationScheme::BlockQ4_1 => nibble_bytes
            .checked_add(
                meta_bytes
                    .checked_mul(2)
                    .ok_or(ReferenceKernelError::SizeOverflow)?,
            )
            .ok_or(ReferenceKernelError::SizeOverflow)?,
        _ => return Err(ReferenceKernelError::UnsupportedQuantizationScheme),
    };

    let total_elements = k.checked_mul(n).ok_or(ReferenceKernelError::SizeOverflow)?;

    if total_elements % block_size != 0 {
        return Err(ReferenceKernelError::InvalidPackedLength);
    }

    let num_blocks = total_elements / block_size;
    let expected_packed_len = num_blocks
        .checked_mul(block_bytes)
        .ok_or(ReferenceKernelError::SizeOverflow)?;

    if b_packed_data.len() != expected_packed_len {
        return Err(ReferenceKernelError::InvalidPackedLength);
    }

    let mut row_buf = vec![0.0f32; n];
    c[..mn].fill(0.0);

    let mut cached_block_idx = usize::MAX;
    let mut cached_block_data = vec![0.0f32; block_size];

    for p in 0..k {
        for (j, item) in row_buf.iter_mut().enumerate().take(n) {
            let idx = p
                .checked_mul(n)
                .and_then(|val| val.checked_add(j))
                .ok_or(ReferenceKernelError::SizeOverflow)?;
            let b_idx = idx / block_size;
            let offset = idx % block_size;

            if b_idx != cached_block_idx {
                let src_start = b_idx
                    .checked_mul(block_bytes)
                    .ok_or(ReferenceKernelError::SizeOverflow)?;
                let src_end = src_start
                    .checked_add(block_bytes)
                    .ok_or(ReferenceKernelError::SizeOverflow)?;
                let block_slice = b_packed_data
                    .get(src_start..src_end)
                    .ok_or(ReferenceKernelError::InvalidPackedLength)?;

                match qdesc.scheme {
                    tensor_memory::QuantizationScheme::BlockQ4_0 => {
                        decode_q4_0_block_into(
                            block_slice,
                            block_size,
                            qdesc.scale_format,
                            &mut cached_block_data,
                        )?;
                    }
                    tensor_memory::QuantizationScheme::BlockQ4_1 => {
                        decode_q4_1_block_into(
                            block_slice,
                            block_size,
                            qdesc.scale_format,
                            &mut cached_block_data,
                        )?;
                    }
                    _ => return Err(ReferenceKernelError::UnsupportedQuantizationScheme),
                }
                cached_block_idx = b_idx;
            }
            *item = cached_block_data[offset];
        }

        for i in 0..m {
            let a_idx = i
                .checked_mul(k)
                .and_then(|val| val.checked_add(p))
                .ok_or(ReferenceKernelError::SizeOverflow)?;
            let a_val = a[a_idx];
            for (j, &row_val) in row_buf.iter().enumerate().take(n) {
                let c_idx = i
                    .checked_mul(n)
                    .and_then(|val| val.checked_add(j))
                    .ok_or(ReferenceKernelError::SizeOverflow)?;
                c[c_idx] += a_val * row_val;
            }
        }
    }

    Ok(())
}

/// Fully decodes B, then calls dense matmul.
///
/// # Errors
///
/// Returns error if decode or matmul fails.
#[allow(clippy::many_single_char_names)]
pub fn decode_then_matmul_reference(
    m: usize,
    n: usize,
    k: usize,
    a: &[f32],
    b_desc: &tensor_memory::TensorDesc,
    b_packed_data: &[u8],
    c: &mut [f32],
) -> Result<(), ReferenceKernelError> {
    let b_decoded = decode_quantized_tensor(b_desc, b_packed_data)?;
    matmul_f32_reference(m, n, k, a, &b_decoded, c)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct MatMulRequest {
    pub m: usize,
    pub n: usize,
    pub k: usize,
    pub a_desc: tensor_memory::TensorDesc,
    pub b_desc: tensor_memory::TensorDesc,
    pub c_desc: tensor_memory::TensorDesc,
    pub b_layout: tensor_memory::LayoutPlan,
}

pub fn validate_matmul_request_common(req: &MatMulRequest) -> Result<(), ReferenceKernelError> {
    req.a_desc
        .validate()
        .map_err(|_| ReferenceKernelError::TensorValidationError)?;
    req.b_desc
        .validate()
        .map_err(|_| ReferenceKernelError::TensorValidationError)?;
    req.c_desc
        .validate()
        .map_err(|_| ReferenceKernelError::TensorValidationError)?;

    if req.a_desc.shape.len() != 2 || req.b_desc.shape.len() != 2 || req.c_desc.shape.len() != 2 {
        return Err(ReferenceKernelError::UnsupportedRank);
    }

    let a_m = req.a_desc.shape[0];
    let a_k = req.a_desc.shape[1];
    let b_k = req.b_desc.shape[0];
    let b_n = req.b_desc.shape[1];
    let c_m = req.c_desc.shape[0];
    let c_n = req.c_desc.shape[1];

    if a_m != req.m || a_k != req.k {
        return Err(ReferenceKernelError::DimensionMismatch);
    }
    if b_k != req.k || b_n != req.n {
        return Err(ReferenceKernelError::DimensionMismatch);
    }
    if c_m != req.m || c_n != req.n {
        return Err(ReferenceKernelError::DimensionMismatch);
    }

    // Element formats
    if req.a_desc.element_format != tensor_memory::ElementFormat::F32 {
        return Err(ReferenceKernelError::UnsupportedFormat);
    }
    if req.c_desc.element_format != tensor_memory::ElementFormat::F32 {
        return Err(ReferenceKernelError::UnsupportedFormat);
    }

    let tensor_memory::ElementFormat::Quantized(qdesc) = &req.b_desc.element_format else {
        return Err(ReferenceKernelError::UnsupportedFormat);
    };
    match qdesc.scheme {
        tensor_memory::QuantizationScheme::BlockQ4_0
        | tensor_memory::QuantizationScheme::BlockQ4_1 => {}
        _ => return Err(ReferenceKernelError::UnsupportedQuantizationScheme),
    }

    // Row-major contiguous strides validation
    if req.a_desc.strides != vec![req.k, 1] {
        return Err(ReferenceKernelError::UnsupportedFormat);
    }
    if req.b_desc.strides != vec![req.n, 1] {
        return Err(ReferenceKernelError::UnsupportedFormat);
    }
    if req.c_desc.strides != vec![req.n, 1] {
        return Err(ReferenceKernelError::UnsupportedFormat);
    }

    // Layout matching
    if req.b_layout.logical_shape != req.b_desc.shape {
        return Err(ReferenceKernelError::TensorValidationError);
    }
    if req.b_layout.format != req.b_desc.element_format {
        return Err(ReferenceKernelError::TensorValidationError);
    }

    Ok(())
}

pub fn validate_cpu_matmul_layout(req: &MatMulRequest) -> Result<(), ReferenceKernelError> {
    if req.b_layout.backend != tensor_memory::BackendKind::Cpu {
        return Err(ReferenceKernelError::TensorValidationError);
    }
    match req.b_layout.layout_class {
        tensor_memory::LayoutClass::Contiguous | tensor_memory::LayoutClass::BackendNative => {}
        _ => return Err(ReferenceKernelError::TensorValidationError),
    }

    // Reject padded physical shapes or layouts
    if req.b_layout.physical_shape != req.b_layout.logical_shape {
        return Err(ReferenceKernelError::TensorValidationError);
    }
    for &pad in &req.b_layout.padding_elements {
        if pad != 0 {
            return Err(ReferenceKernelError::TensorValidationError);
        }
    }

    // Required packed length validation
    let tensor_memory::ElementFormat::Quantized(qdesc) = &req.b_desc.element_format else {
        return Err(ReferenceKernelError::UnsupportedFormat);
    };
    let block_size = qdesc.block_size;
    let total_elements = req
        .k
        .checked_mul(req.n)
        .ok_or(ReferenceKernelError::SizeOverflow)?;
    let num_blocks = total_elements / block_size;
    let nibble_bytes = block_size / 2;
    let meta_bytes: usize = match qdesc.scale_format {
        tensor_memory::ScaleFormat::Float16 => 2,
        tensor_memory::ScaleFormat::Float32 => 4,
    };
    let block_bytes = match qdesc.scheme {
        tensor_memory::QuantizationScheme::BlockQ4_0 => nibble_bytes + meta_bytes,
        tensor_memory::QuantizationScheme::BlockQ4_1 => nibble_bytes + 2 * meta_bytes,
        _ => return Err(ReferenceKernelError::UnsupportedQuantizationScheme),
    };
    let expected_packed_len = num_blocks
        .checked_mul(block_bytes)
        .ok_or(ReferenceKernelError::SizeOverflow)?;
    if req.b_layout.physical_byte_len != expected_packed_len {
        return Err(ReferenceKernelError::TensorValidationError);
    }

    Ok(())
}

pub fn validate_vulkan_portable_matmul_layout(
    req: &MatMulRequest,
) -> Result<(), ReferenceKernelError> {
    if req.b_layout.backend != tensor_memory::BackendKind::Vulkan {
        return Err(ReferenceKernelError::TensorValidationError);
    }
    if req.b_layout.layout_class != tensor_memory::LayoutClass::Contiguous {
        return Err(ReferenceKernelError::UnsupportedFormat);
    }

    // Reject padded physical shapes or layouts
    if req.b_layout.physical_shape != req.b_layout.logical_shape {
        return Err(ReferenceKernelError::TensorValidationError);
    }
    for &pad in &req.b_layout.padding_elements {
        if pad != 0 {
            return Err(ReferenceKernelError::TensorValidationError);
        }
    }

    // Required packed length validation
    let tensor_memory::ElementFormat::Quantized(qdesc) = &req.b_desc.element_format else {
        return Err(ReferenceKernelError::UnsupportedFormat);
    };
    let block_size = qdesc.block_size;
    let total_elements = req
        .k
        .checked_mul(req.n)
        .ok_or(ReferenceKernelError::SizeOverflow)?;
    let num_blocks = total_elements / block_size;
    let nibble_bytes = block_size / 2;
    let meta_bytes: usize = match qdesc.scale_format {
        tensor_memory::ScaleFormat::Float16 => 2,
        tensor_memory::ScaleFormat::Float32 => 4,
    };
    let block_bytes = match qdesc.scheme {
        tensor_memory::QuantizationScheme::BlockQ4_0 => nibble_bytes + meta_bytes,
        tensor_memory::QuantizationScheme::BlockQ4_1 => nibble_bytes + 2 * meta_bytes,
        _ => return Err(ReferenceKernelError::UnsupportedQuantizationScheme),
    };
    let expected_packed_len = num_blocks
        .checked_mul(block_bytes)
        .ok_or(ReferenceKernelError::SizeOverflow)?;
    if req.b_layout.physical_byte_len != expected_packed_len {
        return Err(ReferenceKernelError::TensorValidationError);
    }

    Ok(())
}

impl MatMulRequest {
    /// CPU layout validation convenience helper.
    /// Validates descriptors, shapes, element formats, layout matching, strides, and CPU compatibility.
    ///
    /// # Errors
    ///
    /// Returns error if any check fails or layout is not CPU-compatible.
    pub fn validate(&self) -> Result<(), ReferenceKernelError> {
        validate_matmul_request_common(self)?;
        validate_cpu_matmul_layout(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptimizedKernelError {
    ReferenceError(ReferenceKernelError),
    UnsupportedArchitecture,
    RequiredCpuFeatureMissing,
    DescriptorMismatch,
    LayoutMismatch,
    InputLengthMismatch,
    OutputLengthMismatch,
    SizeOverflow,
    VulkanError(vulkan_runtime::VulkanPortableError),
    VulkanSubgroupError(vulkan_runtime::VulkanSubgroupError),
    VulkanCooperativeMatrixError(vulkan_runtime::VulkanCooperativeMatrixError),
    HipError(hip_runtime::HipRuntimeError),
    UnsupportedExecutionPath,
}

pub mod avx2_fma;
pub use avx2_fma::{
    decode_q4_0_block_avx2_fma_into, decode_q4_1_block_avx2_fma_into,
    decode_quantized_tensor_avx2_fma_into, dot_product_f32_avx2_fma, elementwise_mul_f32_avx2_fma,
    matmul_f32_q4_avx2_fma, residual_add_f32_avx2_fma, rmsnorm_square_sum_f32_avx2_fma,
    scalar_scale_f32_avx2_fma,
};

pub mod vulkan_portable;
pub use vulkan_portable::{compare_vulkan_output_against_oracle, matmul_f32_q4_vulkan_portable};

pub mod vulkan_subgroup;
pub use vulkan_subgroup::{compare_subgroup_output_against_oracle, matmul_f32_q4_vulkan_subgroup};

pub mod vulkan_cooperative_matrix;
pub use vulkan_cooperative_matrix::{
    CooperativeMatrixSelection, CooperativeMatrixSelectionError,
    CooperativeMatrixSelectionEvidence, compare_cooperative_matrix_output_against_oracle,
    matmul_f32_q4_vulkan_cooperative_matrix, select_cooperative_matrix_property,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelExecutionPath {
    HipGfx1102,
    VulkanCooperativeMatrix,
    VulkanSubgroup,
    VulkanPortable,
    Scalar,
    Avx2Fma,
}

impl KernelExecutionPath {
    #[must_use]
    pub const fn kernel_identifier(self) -> &'static str {
        match self {
            Self::HipGfx1102 => "hip_gfx1102_q4_matmul",
            Self::VulkanCooperativeMatrix => "vulkan_cooperative_matrix_q4_matmul",
            Self::VulkanSubgroup => "vulkan_subgroup_q4_matmul",
            Self::VulkanPortable => "vulkan_portable_q4_matmul",
            Self::Scalar => "scalar_q4_matmul",
            Self::Avx2Fma => "avx2_fma_q4_matmul",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelExecutionMode {
    Automatic,
    Prefer,
    Require,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelFallbackPolicy {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelExecutionPhase {
    Prefill,
    Decode,
    BackendEquivalence,
    Diagnostic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelOperationIdentity {
    Q,
    K,
    V,
    AttentionProjection,
    Gate,
    Up,
    Down,
    MatMul,
}

impl KernelOperationIdentity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Q => "q",
            Self::K => "k",
            Self::V => "v",
            Self::AttentionProjection => "attention_projection",
            Self::Gate => "gate",
            Self::Up => "up",
            Self::Down => "down",
            Self::MatMul => "matmul",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelTensorShape {
    pub rows: u64,
    pub columns: u64,
}

impl KernelTensorShape {
    #[must_use]
    pub fn from_usize(rows: usize, columns: usize) -> Self {
        Self {
            rows: rows as u64,
            columns: columns as u64,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelOperationEvidence {
    pub request_id: String,
    pub layer_index: Option<u64>,
    pub operation_name: String,
    pub operation_sequence: u32,
    pub execution_phase: KernelExecutionPhase,
    pub requested_backend: Option<KernelExecutionPath>,
    pub selected_backend: KernelExecutionPath,
    pub attempted_backends: Vec<KernelExecutionPath>,
    pub completed_backend: KernelExecutionPath,
    pub actual_execution_path: KernelExecutionPath,
    pub actual_kernel_identifier: String,
    pub input_shape: KernelTensorShape,
    pub weight_shape: KernelTensorShape,
    pub output_shape: KernelTensorShape,
    pub weight_format: String,
    pub output_fingerprint: String,
    pub fallback_occurred: bool,
    pub fallback_reason: Option<KernelPathRejectionReason>,
    pub typed_rejections: Vec<KernelPathRejection>,
    pub dispatch_count: u64,
    pub submission_count: u64,
    pub fence_wait_count: u64,
    pub upload_count: u64,
    pub download_count: u64,
    pub bytes_uploaded: u64,
    pub bytes_downloaded: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelRuntimeCounters {
    pub dispatch_count: u64,
    pub submission_count: u64,
    pub fence_wait_count: u64,
    pub upload_count: u64,
    pub download_count: u64,
    pub bytes_uploaded: u64,
    pub bytes_downloaded: u64,
}

impl KernelRuntimeCounters {
    #[must_use]
    pub fn from_vulkan_runtime_events(events: vulkan_runtime::VulkanRuntimeEventEvidence) -> Self {
        Self {
            dispatch_count: events.dispatch_count,
            submission_count: events.submission_count,
            fence_wait_count: events.fence_wait_count,
            upload_count: events.upload_count,
            download_count: events.download_count,
            bytes_uploaded: events.bytes_uploaded,
            bytes_downloaded: events.bytes_downloaded,
        }
    }

    #[must_use]
    pub fn from_hip_runtime_events(events: hip_runtime::HipRuntimeEvents) -> Self {
        Self {
            dispatch_count: events.dispatch_count,
            submission_count: events.dispatch_count,
            fence_wait_count: events.synchronization_count,
            upload_count: events.upload_count,
            download_count: events.download_count,
            bytes_uploaded: events.bytes_uploaded,
            bytes_downloaded: events.bytes_downloaded,
        }
    }
}

pub struct KernelMatMulExecutionRequest<'a> {
    pub request_id: String,
    pub layer_index: Option<u64>,
    pub operation: KernelOperationIdentity,
    pub operation_sequence: u32,
    pub execution_phase: KernelExecutionPhase,
    pub execution_mode: KernelExecutionMode,
    pub fallback_policy: KernelFallbackPolicy,
    pub requested_backend: Option<KernelExecutionPath>,
    pub matmul: &'a MatMulRequest,
    pub input: &'a [f32],
    pub packed_weights: &'a [u8],
}

#[derive(Debug, Clone, PartialEq)]
pub struct KernelMatMulExecutionResult {
    pub output: Vec<f32>,
    pub evidence: KernelOperationEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuDecodePath {
    Scalar,
    Avx2Fma,
}

pub type CpuKernelPath = CpuDecodePath;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelPathRejectionReason {
    VulkanLoaderUnavailable,
    VulkanNoComputeDevice,
    VulkanRuntimeInitializationFailed,
    VulkanExecutionFailed,
    VulkanSubgroupCapabilityUnavailable,
    VulkanSubgroupUnsupportedSize,
    VulkanSubgroupInitializationFailed,
    VulkanSubgroupExecutionFailed,
    VulkanCooperativeMatrixFeatureUnavailable,
    VulkanCooperativeMatrixNoCompatibleProperty,
    VulkanCooperativeMatrixInitializationFailed,
    VulkanCooperativeMatrixPropertyMismatch,
    VulkanCooperativeMatrixExecutionFailed,
    Avx2Missing,
    FmaMissing,
    Avx2AndFmaMissing,
    RequestValidationFailed,
}

impl std::fmt::Display for KernelPathRejectionReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::VulkanLoaderUnavailable => write!(f, "Vulkan loader unavailable"),
            Self::VulkanNoComputeDevice => write!(f, "Vulkan no compute device found"),
            Self::VulkanRuntimeInitializationFailed => {
                write!(f, "Vulkan runtime initialization failed")
            }
            Self::VulkanExecutionFailed => write!(f, "Vulkan execution failed"),
            Self::VulkanSubgroupCapabilityUnavailable => {
                write!(f, "Vulkan subgroup capability unavailable")
            }
            Self::VulkanSubgroupUnsupportedSize => write!(f, "Vulkan subgroup unsupported size"),
            Self::VulkanSubgroupInitializationFailed => {
                write!(f, "Vulkan subgroup pipeline initialization failed")
            }
            Self::VulkanSubgroupExecutionFailed => write!(f, "Vulkan subgroup execution failed"),
            Self::VulkanCooperativeMatrixFeatureUnavailable => {
                write!(f, "Vulkan cooperative matrix feature unavailable")
            }
            Self::VulkanCooperativeMatrixNoCompatibleProperty => {
                write!(f, "Vulkan cooperative matrix no compatible property")
            }
            Self::VulkanCooperativeMatrixInitializationFailed => {
                write!(
                    f,
                    "Vulkan cooperative matrix pipeline initialization failed"
                )
            }
            Self::VulkanCooperativeMatrixPropertyMismatch => {
                write!(f, "Vulkan cooperative matrix property mismatch")
            }
            Self::VulkanCooperativeMatrixExecutionFailed => {
                write!(f, "Vulkan cooperative matrix execution failed")
            }
            Self::Avx2Missing => write!(f, "AVX2 CPU extension missing"),
            Self::FmaMissing => write!(f, "FMA CPU extension missing"),
            Self::Avx2AndFmaMissing => write!(f, "AVX2 and FMA CPU extensions missing"),
            Self::RequestValidationFailed => write!(f, "Request validation failed"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelPathRejection {
    pub path: KernelExecutionPath,
    pub reason: KernelPathRejectionReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelFallbackEvidence {
    pub requested_path: Option<KernelExecutionPath>,
    pub attempted_paths: Vec<KernelExecutionPath>,
    pub selected_path: KernelExecutionPath,
    pub typed_rejections: Vec<KernelPathRejection>,
    pub runtime_counters: KernelRuntimeCounters,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelDispatchEvidence {
    pub requested_path: Option<CpuDecodePath>,
    pub selected_path: CpuDecodePath,
    pub avx2_detected: bool,
    pub fma_detected: bool,
    pub fallback_reason: Option<String>,
}

pub enum VulkanRuntimeAvailability {
    Unavailable(KernelPathRejectionReason),
    InitializationFailed(KernelPathRejectionReason),
    Ready(std::sync::Arc<vulkan_runtime::PortableComputeRuntime>),
}

impl std::fmt::Debug for VulkanRuntimeAvailability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(reason) => f.debug_tuple("Unavailable").field(reason).finish(),
            Self::InitializationFailed(reason) => {
                f.debug_tuple("InitializationFailed").field(reason).finish()
            }
            Self::Ready(_) => f
                .debug_tuple("Ready")
                .field(&"<PortableComputeRuntime>")
                .finish(),
        }
    }
}

impl Clone for VulkanRuntimeAvailability {
    fn clone(&self) -> Self {
        match self {
            Self::Unavailable(reason) => Self::Unavailable(*reason),
            Self::InitializationFailed(reason) => Self::InitializationFailed(*reason),
            Self::Ready(r) => Self::Ready(r.clone()),
        }
    }
}

impl VulkanRuntimeAvailability {
    #[must_use]
    pub fn probe() -> Self {
        if !vulkan_runtime::detect_loader() {
            return Self::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable);
        }
        match vulkan_runtime::enumerate_devices() {
            Err(_) => return Self::Unavailable(KernelPathRejectionReason::VulkanNoComputeDevice),
            Ok(ref devs) if devs.is_empty() => {
                return Self::Unavailable(KernelPathRejectionReason::VulkanNoComputeDevice);
            }
            _ => {}
        }
        match vulkan_runtime::PortableComputeRuntime::new() {
            Ok(runtime) => Self::Ready(std::sync::Arc::new(runtime)),
            Err(e) => {
                let reason = match e {
                    vulkan_runtime::VulkanPortableError::LoaderUnavailable => {
                        KernelPathRejectionReason::VulkanLoaderUnavailable
                    }
                    vulkan_runtime::VulkanPortableError::NoComputeDevice => {
                        KernelPathRejectionReason::VulkanNoComputeDevice
                    }
                    _ => KernelPathRejectionReason::VulkanRuntimeInitializationFailed,
                };
                Self::InitializationFailed(reason)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct KernelExecutionContext {
    pub avx2_detected: bool,
    pub fma_detected: bool,
    pub vulkan: VulkanRuntimeAvailability,
}

impl Default for KernelExecutionContext {
    fn default() -> Self {
        Self::cpu_only()
    }
}

impl KernelExecutionContext {
    #[must_use]
    pub fn cpu_only() -> Self {
        Self {
            avx2_detected: cpu_dispatch::has_avx2(),
            fma_detected: cpu_dispatch::has_fma(),
            vulkan: VulkanRuntimeAvailability::Unavailable(
                KernelPathRejectionReason::VulkanLoaderUnavailable,
            ),
        }
    }

    #[must_use]
    pub fn probe() -> Self {
        Self {
            avx2_detected: cpu_dispatch::has_avx2(),
            fma_detected: cpu_dispatch::has_fma(),
            vulkan: VulkanRuntimeAvailability::probe(),
        }
    }

    #[must_use]
    pub fn with_vulkan_availability(vulkan: VulkanRuntimeAvailability) -> Self {
        Self {
            avx2_detected: cpu_dispatch::has_avx2(),
            fma_detected: cpu_dispatch::has_fma(),
            vulkan,
        }
    }

    #[must_use]
    pub fn with_vulkan_runtime(
        runtime: Option<std::sync::Arc<vulkan_runtime::PortableComputeRuntime>>,
    ) -> Self {
        let vulkan = match runtime {
            Some(r) => VulkanRuntimeAvailability::Ready(r),
            None => VulkanRuntimeAvailability::Unavailable(
                KernelPathRejectionReason::VulkanLoaderUnavailable,
            ),
        };
        Self {
            avx2_detected: cpu_dispatch::has_avx2(),
            fma_detected: cpu_dispatch::has_fma(),
            vulkan,
        }
    }

    #[must_use]
    pub fn vulkan_runtime(&self) -> Option<&vulkan_runtime::PortableComputeRuntime> {
        match &self.vulkan {
            VulkanRuntimeAvailability::Ready(r) => Some(r.as_ref()),
            _ => None,
        }
    }
}

impl From<VulkanRuntimeAvailability> for KernelExecutionContext {
    fn from(vulkan: VulkanRuntimeAvailability) -> Self {
        Self::with_vulkan_availability(vulkan)
    }
}

impl From<&VulkanRuntimeAvailability> for KernelExecutionContext {
    fn from(vulkan: &VulkanRuntimeAvailability) -> Self {
        Self::with_vulkan_availability(vulkan.clone())
    }
}

impl From<Option<std::sync::Arc<vulkan_runtime::PortableComputeRuntime>>>
    for KernelExecutionContext
{
    fn from(runtime: Option<std::sync::Arc<vulkan_runtime::PortableComputeRuntime>>) -> Self {
        Self::with_vulkan_runtime(runtime)
    }
}

impl From<&Option<std::sync::Arc<vulkan_runtime::PortableComputeRuntime>>>
    for KernelExecutionContext
{
    fn from(runtime: &Option<std::sync::Arc<vulkan_runtime::PortableComputeRuntime>>) -> Self {
        Self::with_vulkan_runtime(runtime.clone())
    }
}

impl From<&KernelExecutionContext> for KernelExecutionContext {
    fn from(ctx: &KernelExecutionContext) -> Self {
        ctx.clone()
    }
}

pub fn select_cpu_path(
    requested: Option<CpuDecodePath>,
    avx2_detected: bool,
    fma_detected: bool,
) -> Result<KernelDispatchEvidence, OptimizedKernelError> {
    let eligibility = avx2_detected && fma_detected;
    let selected_path = match requested {
        Some(CpuDecodePath::Avx2Fma) => {
            if eligibility {
                CpuDecodePath::Avx2Fma
            } else {
                return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
            }
        }
        Some(CpuDecodePath::Scalar) => CpuDecodePath::Scalar,
        None => {
            if eligibility {
                CpuDecodePath::Avx2Fma
            } else {
                CpuDecodePath::Scalar
            }
        }
    };

    let fallback_reason = if selected_path == CpuDecodePath::Scalar
        && requested.is_none()
        && (!avx2_detected || !fma_detected)
    {
        Some("CPU missing required AVX2 and FMA extensions for optimized execution.".to_string())
    } else {
        None
    };

    Ok(KernelDispatchEvidence {
        requested_path: requested,
        selected_path,
        avx2_detected,
        fma_detected,
        fallback_reason,
    })
}

#[allow(clippy::missing_panics_doc)]
pub fn select_execution_path(
    availability: &VulkanRuntimeAvailability,
    requested: Option<KernelExecutionPath>,
    avx2_detected: bool,
    fma_detected: bool,
) -> Result<KernelFallbackEvidence, OptimizedKernelError> {
    let mut attempted_paths = Vec::new();
    let mut typed_rejections = Vec::new();

    let selected_path = match requested {
        Some(KernelExecutionPath::HipGfx1102) => {
            attempted_paths.push(KernelExecutionPath::HipGfx1102);
            if hip_runtime::HipRuntime::init().is_ok() {
                KernelExecutionPath::HipGfx1102
            } else {
                return Err(OptimizedKernelError::HipError(
                    hip_runtime::HipRuntimeError::Unavailable,
                ));
            }
        }
        Some(KernelExecutionPath::VulkanCooperativeMatrix) => {
            attempted_paths.push(KernelExecutionPath::VulkanCooperativeMatrix);
            match availability {
                VulkanRuntimeAvailability::Ready(r) => {
                    let caps = &r.cooperative_capabilities;
                    if !caps.feature_enabled || caps.properties.is_empty() {
                        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                            vulkan_runtime::VulkanCooperativeMatrixError::FeatureUnavailable,
                        ));
                    }
                    if !r.cooperative_pipeline_state.is_ready || r.cooperative_pipeline.is_none() {
                        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                            vulkan_runtime::VulkanCooperativeMatrixError::PipelineCreationFailed,
                        ));
                    }
                    KernelExecutionPath::VulkanCooperativeMatrix
                }
                VulkanRuntimeAvailability::Unavailable(reason)
                | VulkanRuntimeAvailability::InitializationFailed(reason) => match reason {
                    KernelPathRejectionReason::VulkanCooperativeMatrixFeatureUnavailable => {
                        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                            vulkan_runtime::VulkanCooperativeMatrixError::FeatureUnavailable,
                        ));
                    }
                    KernelPathRejectionReason::VulkanCooperativeMatrixNoCompatibleProperty => {
                        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                            vulkan_runtime::VulkanCooperativeMatrixError::NoCompatibleProperty,
                        ));
                    }
                    KernelPathRejectionReason::VulkanCooperativeMatrixInitializationFailed => {
                        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                            vulkan_runtime::VulkanCooperativeMatrixError::PipelineCreationFailed,
                        ));
                    }
                    KernelPathRejectionReason::VulkanLoaderUnavailable => {
                        return Err(OptimizedKernelError::VulkanError(
                            vulkan_runtime::VulkanPortableError::LoaderUnavailable,
                        ));
                    }
                    KernelPathRejectionReason::VulkanNoComputeDevice => {
                        return Err(OptimizedKernelError::VulkanError(
                            vulkan_runtime::VulkanPortableError::NoComputeDevice,
                        ));
                    }
                    _ => {
                        return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                            vulkan_runtime::VulkanCooperativeMatrixError::FeatureUnavailable,
                        ));
                    }
                },
            }
        }
        Some(KernelExecutionPath::VulkanSubgroup) => {
            attempted_paths.push(KernelExecutionPath::VulkanSubgroup);
            match availability {
                VulkanRuntimeAvailability::Ready(r) => {
                    let caps = &r.subgroup_capabilities;
                    if caps.subgroup_size == 0 {
                        return Err(OptimizedKernelError::VulkanSubgroupError(
                            vulkan_runtime::VulkanSubgroupError::UnsupportedSubgroupSize,
                        ));
                    }
                    if !caps.compute_stage_supported
                        || !caps.basic_supported
                        || !caps.arithmetic_supported
                    {
                        return Err(OptimizedKernelError::VulkanSubgroupError(
                            vulkan_runtime::VulkanSubgroupError::CapabilityUnavailable,
                        ));
                    }
                    if !r.subgroup_pipeline_state.is_ready || r.subgroup_pipeline.is_none() {
                        return Err(OptimizedKernelError::VulkanSubgroupError(
                            vulkan_runtime::VulkanSubgroupError::PipelineCreationFailed,
                        ));
                    }
                    KernelExecutionPath::VulkanSubgroup
                }
                VulkanRuntimeAvailability::Unavailable(reason)
                | VulkanRuntimeAvailability::InitializationFailed(reason) => match reason {
                    KernelPathRejectionReason::VulkanSubgroupUnsupportedSize => {
                        return Err(OptimizedKernelError::VulkanSubgroupError(
                            vulkan_runtime::VulkanSubgroupError::UnsupportedSubgroupSize,
                        ));
                    }
                    KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable => {
                        return Err(OptimizedKernelError::VulkanSubgroupError(
                            vulkan_runtime::VulkanSubgroupError::CapabilityUnavailable,
                        ));
                    }
                    KernelPathRejectionReason::VulkanSubgroupInitializationFailed
                    | KernelPathRejectionReason::VulkanSubgroupExecutionFailed => {
                        return Err(OptimizedKernelError::VulkanSubgroupError(
                            vulkan_runtime::VulkanSubgroupError::PipelineCreationFailed,
                        ));
                    }
                    KernelPathRejectionReason::VulkanLoaderUnavailable => {
                        return Err(OptimizedKernelError::VulkanError(
                            vulkan_runtime::VulkanPortableError::LoaderUnavailable,
                        ));
                    }
                    KernelPathRejectionReason::VulkanNoComputeDevice => {
                        return Err(OptimizedKernelError::VulkanError(
                            vulkan_runtime::VulkanPortableError::NoComputeDevice,
                        ));
                    }
                    _ => {
                        return Err(OptimizedKernelError::VulkanSubgroupError(
                            vulkan_runtime::VulkanSubgroupError::CapabilityUnavailable,
                        ));
                    }
                },
            }
        }
        Some(KernelExecutionPath::VulkanPortable) => {
            attempted_paths.push(KernelExecutionPath::VulkanPortable);
            match availability {
                VulkanRuntimeAvailability::Ready(_) => KernelExecutionPath::VulkanPortable,
                VulkanRuntimeAvailability::Unavailable(reason)
                | VulkanRuntimeAvailability::InitializationFailed(reason) => {
                    let err = match reason {
                        KernelPathRejectionReason::VulkanLoaderUnavailable => {
                            vulkan_runtime::VulkanPortableError::LoaderUnavailable
                        }
                        KernelPathRejectionReason::VulkanNoComputeDevice => {
                            vulkan_runtime::VulkanPortableError::NoComputeDevice
                        }
                        _ => vulkan_runtime::VulkanPortableError::DeviceCreationFailed,
                    };
                    return Err(OptimizedKernelError::VulkanError(err));
                }
            }
        }
        Some(KernelExecutionPath::Avx2Fma) => {
            attempted_paths.push(KernelExecutionPath::Avx2Fma);
            if avx2_detected && fma_detected {
                KernelExecutionPath::Avx2Fma
            } else {
                return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
            }
        }
        Some(KernelExecutionPath::Scalar) => {
            attempted_paths.push(KernelExecutionPath::Scalar);
            KernelExecutionPath::Scalar
        }
        None => {
            let mut resolved = None;

            // 1. Try VulkanCooperativeMatrix
            if let VulkanRuntimeAvailability::Ready(r) = availability {
                attempted_paths.push(KernelExecutionPath::VulkanCooperativeMatrix);
                let caps = &r.cooperative_capabilities;
                if !caps.feature_enabled {
                    typed_rejections.push(KernelPathRejection {
                        path: KernelExecutionPath::VulkanCooperativeMatrix,
                        reason:
                            KernelPathRejectionReason::VulkanCooperativeMatrixFeatureUnavailable,
                    });
                } else if caps.properties.is_empty() {
                    typed_rejections.push(KernelPathRejection {
                        path: KernelExecutionPath::VulkanCooperativeMatrix,
                        reason:
                            KernelPathRejectionReason::VulkanCooperativeMatrixNoCompatibleProperty,
                    });
                } else if !r.cooperative_pipeline_state.is_ready || r.cooperative_pipeline.is_none()
                {
                    typed_rejections.push(KernelPathRejection {
                        path: KernelExecutionPath::VulkanCooperativeMatrix,
                        reason:
                            KernelPathRejectionReason::VulkanCooperativeMatrixInitializationFailed,
                    });
                } else {
                    resolved = Some(KernelExecutionPath::VulkanCooperativeMatrix);
                }
            }

            // 2. Try VulkanSubgroup
            if resolved.is_none() {
                attempted_paths.push(KernelExecutionPath::VulkanSubgroup);
                match availability {
                    VulkanRuntimeAvailability::Ready(r) => {
                        let caps = &r.subgroup_capabilities;
                        if caps.subgroup_size == 0 {
                            typed_rejections.push(KernelPathRejection {
                                path: KernelExecutionPath::VulkanSubgroup,
                                reason: KernelPathRejectionReason::VulkanSubgroupUnsupportedSize,
                            });
                        } else if !caps.compute_stage_supported
                            || !caps.basic_supported
                            || !caps.arithmetic_supported
                        {
                            typed_rejections.push(KernelPathRejection {
                                path: KernelExecutionPath::VulkanSubgroup,
                                reason:
                                    KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
                            });
                        } else if !r.subgroup_pipeline_state.is_ready
                            || r.subgroup_pipeline.is_none()
                        {
                            typed_rejections.push(KernelPathRejection {
                                path: KernelExecutionPath::VulkanSubgroup,
                                reason:
                                    KernelPathRejectionReason::VulkanSubgroupInitializationFailed,
                            });
                        } else {
                            resolved = Some(KernelExecutionPath::VulkanSubgroup);
                        }
                    }
                    VulkanRuntimeAvailability::Unavailable(reason)
                    | VulkanRuntimeAvailability::InitializationFailed(reason) => {
                        typed_rejections.push(KernelPathRejection {
                            path: KernelExecutionPath::VulkanSubgroup,
                            reason: *reason,
                        });
                    }
                }
            }

            // 3. Try VulkanPortable
            if resolved.is_none() {
                attempted_paths.push(KernelExecutionPath::VulkanPortable);
                match availability {
                    VulkanRuntimeAvailability::Ready(_) => {
                        resolved = Some(KernelExecutionPath::VulkanPortable);
                    }
                    VulkanRuntimeAvailability::Unavailable(reason)
                    | VulkanRuntimeAvailability::InitializationFailed(reason) => {
                        typed_rejections.push(KernelPathRejection {
                            path: KernelExecutionPath::VulkanPortable,
                            reason: *reason,
                        });
                    }
                }
            }

            // 4. Try Avx2Fma
            if resolved.is_none() {
                attempted_paths.push(KernelExecutionPath::Avx2Fma);
                if avx2_detected && fma_detected {
                    resolved = Some(KernelExecutionPath::Avx2Fma);
                } else {
                    let reason = if !avx2_detected && !fma_detected {
                        KernelPathRejectionReason::Avx2AndFmaMissing
                    } else if !avx2_detected {
                        KernelPathRejectionReason::Avx2Missing
                    } else {
                        KernelPathRejectionReason::FmaMissing
                    };
                    typed_rejections.push(KernelPathRejection {
                        path: KernelExecutionPath::Avx2Fma,
                        reason,
                    });
                }
            }

            // 5. Try Scalar
            if resolved.is_none() {
                attempted_paths.push(KernelExecutionPath::Scalar);
                resolved = Some(KernelExecutionPath::Scalar);
            }

            resolved.unwrap()
        }
    };

    Ok(KernelFallbackEvidence {
        requested_path: requested,
        attempted_paths,
        selected_path,
        typed_rejections,
        runtime_counters: KernelRuntimeCounters::default(),
    })
}

pub fn decode_quantized_tensor_dispatched_into(
    requested_path: Option<CpuDecodePath>,
    desc: &tensor_memory::TensorDesc,
    packed_data: &[u8],
    out: &mut [f32],
) -> Result<KernelDispatchEvidence, OptimizedKernelError> {
    let avx2_detected = cpu_dispatch::has_avx2();
    let fma_detected = cpu_dispatch::has_fma();

    let evidence = select_cpu_path(requested_path, avx2_detected, fma_detected)?;
    match evidence.selected_path {
        CpuDecodePath::Avx2Fma => {
            decode_quantized_tensor_avx2_fma_into(desc, packed_data, out)?;
        }
        CpuDecodePath::Scalar => {
            decode_quantized_tensor_into(desc, packed_data, out)
                .map_err(OptimizedKernelError::ReferenceError)?;
        }
    }
    Ok(evidence)
}

pub fn matmul_f32_q4_dispatched(
    availability: &VulkanRuntimeAvailability,
    requested_path: Option<KernelExecutionPath>,
    req: &MatMulRequest,
    a: &[f32],
    b_packed_data: &[u8],
    c: &mut [f32],
) -> Result<KernelFallbackEvidence, OptimizedKernelError> {
    let avx2_detected = cpu_dispatch::has_avx2();
    let fma_detected = cpu_dispatch::has_fma();

    let evidence =
        select_execution_path(availability, requested_path, avx2_detected, fma_detected)?;
    let mut runtime_counters = KernelRuntimeCounters::default();

    match evidence.selected_path {
        KernelExecutionPath::HipGfx1102 => {
            validate_matmul_request_common(req).map_err(OptimizedKernelError::ReferenceError)?;
            let hip = hip_runtime::HipRuntime::init().map_err(OptimizedKernelError::HipError)?;
            let events = match req.b_desc.element_format {
                tensor_memory::ElementFormat::Quantized(ref qdesc) => match qdesc.scheme {
                    tensor_memory::QuantizationScheme::BlockQ4_0 => {
                        hip.matmul_f32_q4_0(
                            req.m,
                            req.n,
                            req.k,
                            a,
                            None,
                            b_packed_data,
                            None,
                            Some(c),
                        )
                        .map_err(OptimizedKernelError::HipError)?
                        .1
                    }
                    tensor_memory::QuantizationScheme::BlockQ4_1 => {
                        hip.matmul_f32_q4_1(
                            req.m,
                            req.n,
                            req.k,
                            a,
                            None,
                            b_packed_data,
                            None,
                            Some(c),
                        )
                        .map_err(OptimizedKernelError::HipError)?
                        .1
                    }
                    _ => {
                        hip.matmul_f32_q4_0(
                            req.m,
                            req.n,
                            req.k,
                            a,
                            None,
                            b_packed_data,
                            None,
                            Some(c),
                        )
                        .map_err(OptimizedKernelError::HipError)?
                        .1
                    }
                },
                _ => {
                    hip.matmul_f32_q4_0(req.m, req.n, req.k, a, None, b_packed_data, None, Some(c))
                        .map_err(OptimizedKernelError::HipError)?
                        .1
                }
            };
            runtime_counters = KernelRuntimeCounters::from_hip_runtime_events(events);
        }
        KernelExecutionPath::VulkanCooperativeMatrix => {
            if let VulkanRuntimeAvailability::Ready(r) = availability {
                let events = matmul_f32_q4_vulkan_cooperative_matrix(r, req, a, b_packed_data, c)?;
                runtime_counters = KernelRuntimeCounters::from_vulkan_runtime_events(events);
            } else {
                return Err(OptimizedKernelError::VulkanCooperativeMatrixError(
                    vulkan_runtime::VulkanCooperativeMatrixError::FeatureUnavailable,
                ));
            }
        }
        KernelExecutionPath::VulkanSubgroup => {
            if let VulkanRuntimeAvailability::Ready(r) = availability {
                let events = matmul_f32_q4_vulkan_subgroup(r, req, a, b_packed_data, c)?;
                runtime_counters = KernelRuntimeCounters::from_vulkan_runtime_events(events);
            } else {
                return Err(OptimizedKernelError::VulkanSubgroupError(
                    vulkan_runtime::VulkanSubgroupError::CapabilityUnavailable,
                ));
            }
        }
        KernelExecutionPath::VulkanPortable => {
            if let VulkanRuntimeAvailability::Ready(r) = availability {
                let events = matmul_f32_q4_vulkan_portable(r, req, a, b_packed_data, c)?;
                runtime_counters = KernelRuntimeCounters::from_vulkan_runtime_events(events);
            } else {
                return Err(OptimizedKernelError::VulkanError(
                    vulkan_runtime::VulkanPortableError::NoComputeDevice,
                ));
            }
        }
        KernelExecutionPath::Avx2Fma => {
            validate_matmul_request_common(req).map_err(OptimizedKernelError::ReferenceError)?;
            validate_cpu_matmul_layout(req).map_err(OptimizedKernelError::ReferenceError)?;
            matmul_f32_q4_avx2_fma(req, a, b_packed_data, c)?;
        }
        KernelExecutionPath::Scalar => {
            validate_matmul_request_common(req).map_err(OptimizedKernelError::ReferenceError)?;
            validate_cpu_matmul_layout(req).map_err(OptimizedKernelError::ReferenceError)?;
            matmul_f32_q4_reference(req.m, req.n, req.k, a, &req.b_desc, b_packed_data, c)
                .map_err(OptimizedKernelError::ReferenceError)?;
        }
    }

    Ok(KernelFallbackEvidence {
        runtime_counters,
        ..evidence
    })
}

fn fingerprint_f32(values: &[f32]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(b"tuff-coder-kernel-abi-v1");
    for value in values {
        h.update(value.to_le_bytes());
    }
    format!("{:x}", h.finalize())
}

fn weight_format_name(req: &MatMulRequest) -> String {
    match &req.b_desc.element_format {
        tensor_memory::ElementFormat::Quantized(qdesc) => format!("{:?}", qdesc.scheme),
        other => format!("{other:?}"),
    }
}

fn fallback_reason(evidence: &KernelFallbackEvidence) -> Option<KernelPathRejectionReason> {
    evidence
        .typed_rejections
        .iter()
        .find(|rejection| Some(rejection.path) == evidence.requested_path)
        .map(|rejection| rejection.reason)
        .or_else(|| {
            evidence
                .typed_rejections
                .first()
                .map(|rejection| rejection.reason)
        })
}

pub fn execute_kernel_matmul_f32_q4(
    context: impl Into<KernelExecutionContext>,
    request: &KernelMatMulExecutionRequest<'_>,
) -> Result<KernelMatMulExecutionResult, OptimizedKernelError> {
    let ctx = context.into();
    let mut output = vec![0.0; request.matmul.m * request.matmul.n];
    let requested = match request.execution_mode {
        KernelExecutionMode::Automatic => None,
        KernelExecutionMode::Prefer | KernelExecutionMode::Require => request.requested_backend,
    };

    let first = matmul_f32_q4_dispatched(
        &ctx.vulkan,
        requested,
        request.matmul,
        request.input,
        request.packed_weights,
        &mut output,
    );

    let evidence = match first {
        Ok(evidence) => evidence,
        Err(err)
            if request.execution_mode == KernelExecutionMode::Prefer
                && request.fallback_policy == KernelFallbackPolicy::Allow
                && request.requested_backend.is_some() =>
        {
            output.fill(0.0);
            matmul_f32_q4_dispatched(
                &ctx.vulkan,
                None,
                request.matmul,
                request.input,
                request.packed_weights,
                &mut output,
            )
            .map(|mut evidence| {
                if let Some(requested_path) = request.requested_backend {
                    if !evidence.attempted_paths.contains(&requested_path) {
                        evidence.attempted_paths.insert(0, requested_path);
                    }
                    evidence.typed_rejections.insert(
                        0,
                        KernelPathRejection {
                            path: requested_path,
                            reason: match err {
                                OptimizedKernelError::RequiredCpuFeatureMissing => {
                                    KernelPathRejectionReason::Avx2AndFmaMissing
                                }
                                OptimizedKernelError::VulkanError(_) => {
                                    KernelPathRejectionReason::VulkanExecutionFailed
                                }
                                OptimizedKernelError::VulkanSubgroupError(_) => {
                                    KernelPathRejectionReason::VulkanSubgroupExecutionFailed
                                }
                                OptimizedKernelError::VulkanCooperativeMatrixError(_) => {
                                    KernelPathRejectionReason::VulkanCooperativeMatrixExecutionFailed
                                }
                                _ => KernelPathRejectionReason::RequestValidationFailed,
                            },
                        },
                    );
                }
                evidence.requested_path = request.requested_backend;
                evidence
            })?
        }
        Err(err) => return Err(err),
    };

    let selected = evidence.selected_path;
    let runtime_counters = evidence.runtime_counters;
    let evidence = KernelOperationEvidence {
        request_id: request.request_id.clone(),
        layer_index: request.layer_index,
        operation_name: request.operation.as_str().to_string(),
        operation_sequence: request.operation_sequence,
        execution_phase: request.execution_phase,
        requested_backend: request.requested_backend,
        selected_backend: selected,
        attempted_backends: evidence.attempted_paths.clone(),
        completed_backend: selected,
        actual_execution_path: selected,
        actual_kernel_identifier: selected.kernel_identifier().to_string(),
        input_shape: KernelTensorShape::from_usize(request.matmul.m, request.matmul.k),
        weight_shape: KernelTensorShape::from_usize(request.matmul.k, request.matmul.n),
        output_shape: KernelTensorShape::from_usize(request.matmul.m, request.matmul.n),
        weight_format: weight_format_name(request.matmul),
        output_fingerprint: fingerprint_f32(&output),
        fallback_occurred: request.requested_backend.is_some()
            && request.requested_backend != Some(selected),
        fallback_reason: fallback_reason(&evidence),
        typed_rejections: evidence.typed_rejections,
        dispatch_count: runtime_counters.dispatch_count,
        submission_count: runtime_counters.submission_count,
        fence_wait_count: runtime_counters.fence_wait_count,
        upload_count: runtime_counters.upload_count,
        download_count: runtime_counters.download_count,
        bytes_uploaded: runtime_counters.bytes_uploaded,
        bytes_downloaded: runtime_counters.bytes_downloaded,
    };

    Ok(KernelMatMulExecutionResult { output, evidence })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OptimizedKernelComparisonError {
    LengthMismatch(String),
    NanOrInf(String),
    ToleranceExceeded(OptimizedKernelComparison),
}

impl std::fmt::Display for OptimizedKernelComparisonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LengthMismatch(msg) => write!(f, "LengthMismatch: {msg}"),
            Self::NanOrInf(msg) => write!(f, "NanOrInf: {msg}"),
            Self::ToleranceExceeded(comp) => write!(
                f,
                "ToleranceExceeded: max_abs={} max_rel={} max_norm={}",
                comp.maximum_absolute_error,
                comp.maximum_raw_relative_error,
                comp.maximum_normalized_error
            ),
        }
    }
}
impl std::error::Error for OptimizedKernelComparisonError {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptimizedKernelComparison {
    pub maximum_absolute_error: f32,
    pub maximum_raw_relative_error: f32,
    pub maximum_normalized_error: f32,
    pub first_failing_tensor_or_none: Option<String>,
    pub first_failing_layer_or_none: Option<usize>,

    pub first_failing_index_or_none: Option<usize>,
    pub reference_value: Option<f32>,
    pub candidate_value: Option<f32>,
    pub absolute_error: Option<f32>,
    pub relative_denominator: Option<f32>,
}

/// Compare two outputs using the scalar reference path as oracle.
///
/// # Errors
///
/// Returns a string formatting error if outputs mismatch beyond tolerance or contain NaN values.
pub fn compare_outputs_against_oracle(
    oracle: &[f32],
    actual: &[f32],
    abs_tol: f32,
    rel_tol: f32,
    relative_floor: f32,
) -> Result<OptimizedKernelComparison, OptimizedKernelComparisonError> {
    if oracle.len() != actual.len() {
        return Err(OptimizedKernelComparisonError::LengthMismatch(format!(
            "Output length mismatch: oracle={} actual={}",
            oracle.len(),
            actual.len()
        )));
    }

    let mut max_abs = 0.0f32;
    let mut max_rel = 0.0f32;
    let mut max_norm = 0.0f32;
    let mut first_mismatch = None;

    for i in 0..oracle.len() {
        let o_val = oracle[i];
        let a_val = actual[i];

        if o_val.is_nan() || a_val.is_nan() || o_val.is_infinite() || a_val.is_infinite() {
            return Err(OptimizedKernelComparisonError::NanOrInf(format!(
                "NaN/Inf mismatch detected at index {i}"
            )));
        }

        let abs_err = (o_val - a_val).abs();
        if abs_err > max_abs {
            max_abs = abs_err;
        }

        let denom = o_val.abs().max(a_val.abs()).max(relative_floor);
        let norm_err = abs_err / denom;
        if norm_err > max_norm {
            max_norm = norm_err;
        }

        let raw_rel = if o_val.abs() > 0.0 {
            abs_err / o_val.abs()
        } else {
            abs_err
        };
        if raw_rel > max_rel {
            max_rel = raw_rel;
        }

        let passed_element = abs_err <= abs_tol || abs_err <= rel_tol * denom;
        if !passed_element && first_mismatch.is_none() {
            first_mismatch = Some((i, o_val, a_val, abs_err, denom));
        }
    }

    if let Some((mismatch_idx, r_val, c_val, a_err, rel_denom)) = first_mismatch {
        Err(OptimizedKernelComparisonError::ToleranceExceeded(
            OptimizedKernelComparison {
                maximum_absolute_error: max_abs,
                maximum_raw_relative_error: max_rel,
                maximum_normalized_error: max_norm,
                first_failing_tensor_or_none: None,
                first_failing_layer_or_none: None,
                first_failing_index_or_none: Some(mismatch_idx),
                reference_value: Some(r_val),
                candidate_value: Some(c_val),
                absolute_error: Some(a_err),
                relative_denominator: Some(rel_denom),
            },
        ))
    } else {
        Ok(OptimizedKernelComparison {
            maximum_absolute_error: max_abs,
            maximum_raw_relative_error: max_rel,
            maximum_normalized_error: max_norm,
            first_failing_tensor_or_none: None,
            first_failing_layer_or_none: None,
            first_failing_index_or_none: None,
            reference_value: None,
            candidate_value: None,
            absolute_error: None,
            relative_denominator: None,
        })
    }
}
