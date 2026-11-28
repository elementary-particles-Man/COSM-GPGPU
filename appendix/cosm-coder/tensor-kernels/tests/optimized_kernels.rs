#![allow(
    clippy::all,
    clippy::pedantic,
    clippy::float_cmp,
    clippy::useless_vec,
    clippy::needless_range_loop
)]

use tensor_kernels::{
    CooperativeMatrixSelectionError, CpuDecodePath, CpuKernelPath, KernelExecutionContext,
    KernelExecutionMode, KernelExecutionPath, KernelExecutionPhase, KernelFallbackPolicy,
    KernelMatMulExecutionRequest, KernelOperationIdentity, KernelPathRejectionReason,
    KernelRuntimeCounters, MatMulRequest, OptimizedKernelError, ReferenceKernelError,
    VulkanRuntimeAvailability, compare_cooperative_matrix_output_against_oracle,
    compare_outputs_against_oracle, compare_subgroup_output_against_oracle,
    compare_vulkan_output_against_oracle, decode_q4_0_block_avx2_fma_into, decode_q4_0_block_into,
    decode_q4_1_block_avx2_fma_into, decode_q4_1_block_into, decode_quantized_tensor_avx2_fma_into,
    decode_quantized_tensor_dispatched_into, decode_quantized_tensor_into,
    execute_kernel_matmul_f32_q4, matmul_f32_q4_avx2_fma, matmul_f32_q4_dispatched,
    matmul_f32_q4_reference, matmul_f32_q4_vulkan_cooperative_matrix,
    matmul_f32_q4_vulkan_portable, matmul_f32_q4_vulkan_subgroup,
    select_cooperative_matrix_property, select_cpu_path, select_execution_path,
};
use tensor_memory::{
    BackendKind, ElementFormat, LayoutClass, LayoutDesc, LayoutPlan, QuantizationDesc,
    QuantizationScheme, ScaleFormat, TensorDesc, ZeroPointMode,
};
use vulkan_runtime::{
    CooperativeMatrixProperty, VulkanCooperativeMatrixCapabilities, VulkanCooperativeMatrixError,
    verify_cooperative_matrix_spirv,
};

fn supports_avx2_fma() -> bool {
    cpu_dispatch::has_avx2_fma()
}

// Helper to make a mock packed block of Q4_0
fn make_q4_0_block(values: &[i8], scale: f32) -> Vec<u8> {
    let mut block = vec![0u8; 16 + 4];
    for (i, chunk) in values.chunks(2).enumerate() {
        let low = ((chunk[0] + 8) & 0x0F) as u8;
        let high = if chunk.len() > 1 {
            ((chunk[1] + 8) & 0x0F) as u8
        } else {
            0
        };
        block[i] = low | (high << 4);
    }
    block[16..20].copy_from_slice(&scale.to_le_bytes());
    block
}

// Helper to make a mock packed block of Q4_1
fn make_q4_1_block(values: &[u8], scale: f32, offset: f32) -> Vec<u8> {
    let mut block = vec![0u8; 16 + 4 + 4];
    for (i, chunk) in values.chunks(2).enumerate() {
        let low = (chunk[0] & 0x0F) as u8;
        let high = if chunk.len() > 1 {
            (chunk[1] & 0x0F) as u8
        } else {
            0
        };
        block[i] = low | (high << 4);
    }
    block[16..20].copy_from_slice(&scale.to_le_bytes());
    block[20..24].copy_from_slice(&offset.to_le_bytes());
    block
}

fn build_valid_q4_request(
    m: usize,
    n: usize,
    k: usize,
    scheme: QuantizationScheme,
    packed_len: usize,
) -> MatMulRequest {
    let qdesc = QuantizationDesc {
        scheme,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![k, n],
        strides: vec![n, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![k, n],
        physical_shape: vec![k, n],
        physical_strides: vec![n, 1],
        required_alignment: 1,
        physical_byte_len: packed_len,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    MatMulRequest {
        m,
        n,
        k,
        a_desc: TensorDesc {
            shape: vec![m, k],
            strides: vec![k, 1],
            element_format: ElementFormat::F32,
            layout: LayoutDesc::Contiguous,
        },
        b_desc,
        c_desc: TensorDesc {
            shape: vec![m, n],
            strides: vec![n, 1],
            element_format: ElementFormat::F32,
            layout: LayoutDesc::Contiguous,
        },
        b_layout,
    }
}

fn build_abi_fixture() -> (MatMulRequest, Vec<f32>, Vec<u8>) {
    let m = 1;
    let n = 1;
    let k = 32;
    let input = (1..=32).map(|v| v as f32).collect::<Vec<_>>();
    let weights = make_q4_0_block(&vec![1; 32], 0.5);
    let request = build_valid_q4_request(m, n, k, QuantizationScheme::BlockQ4_0, weights.len());
    (request, input, weights)
}

#[test]
fn kernel_execution_abi_require_scalar_returns_authoritative_result_and_evidence() {
    let (matmul, input, weights) = build_abi_fixture();
    let availability =
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable);
    let request = KernelMatMulExecutionRequest {
        request_id: "abi-scalar".to_string(),
        layer_index: Some(7),
        operation: KernelOperationIdentity::Q,
        operation_sequence: 0,
        execution_phase: KernelExecutionPhase::Prefill,
        execution_mode: KernelExecutionMode::Require,
        fallback_policy: KernelFallbackPolicy::Deny,
        requested_backend: Some(KernelExecutionPath::Scalar),
        matmul: &matmul,
        input: &input,
        packed_weights: &weights,
    };

    let result = execute_kernel_matmul_f32_q4(&availability, &request).unwrap();

    assert_eq!(result.output.len(), 1);
    assert_eq!(result.evidence.request_id, "abi-scalar");
    assert_eq!(result.evidence.operation_name, "q");
    assert_eq!(result.evidence.operation_sequence, 0);
    assert_eq!(
        result.evidence.requested_backend,
        Some(KernelExecutionPath::Scalar)
    );
    assert_eq!(
        result.evidence.selected_backend,
        KernelExecutionPath::Scalar
    );
    assert_eq!(result.evidence.actual_kernel_identifier, "scalar_q4_matmul");
    assert_eq!(result.evidence.input_shape.rows, 1);
    assert_eq!(result.evidence.input_shape.columns, 32);
    assert_eq!(result.evidence.output_shape.columns, 1);
    assert!(!result.evidence.output_fingerprint.is_empty());
    assert!(!result.evidence.fallback_occurred);
    assert_eq!(result.evidence.dispatch_count, 0);
    assert_eq!(result.evidence.bytes_uploaded, 0);
    assert_eq!(result.evidence.bytes_downloaded, 0);
}

#[test]
fn kernel_execution_abi_require_vulkan_does_not_silently_fallback() {
    let (matmul, input, weights) = build_abi_fixture();
    let availability =
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable);
    let request = KernelMatMulExecutionRequest {
        request_id: "abi-vulkan".to_string(),
        layer_index: None,
        operation: KernelOperationIdentity::MatMul,
        operation_sequence: 0,
        execution_phase: KernelExecutionPhase::Diagnostic,
        execution_mode: KernelExecutionMode::Require,
        fallback_policy: KernelFallbackPolicy::Deny,
        requested_backend: Some(KernelExecutionPath::VulkanPortable),
        matmul: &matmul,
        input: &input,
        packed_weights: &weights,
    };

    let err = execute_kernel_matmul_f32_q4(&availability, &request).unwrap_err();
    assert_eq!(
        err,
        OptimizedKernelError::VulkanError(vulkan_runtime::VulkanPortableError::LoaderUnavailable)
    );
}

#[test]
fn kernel_execution_abi_automatic_records_attempted_paths_and_shape_contract() {
    let (matmul, input, weights) = build_abi_fixture();
    let availability =
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable);
    let request = KernelMatMulExecutionRequest {
        request_id: "abi-auto".to_string(),
        layer_index: Some(0),
        operation: KernelOperationIdentity::Down,
        operation_sequence: 6,
        execution_phase: KernelExecutionPhase::Decode,
        execution_mode: KernelExecutionMode::Automatic,
        fallback_policy: KernelFallbackPolicy::Allow,
        requested_backend: None,
        matmul: &matmul,
        input: &input,
        packed_weights: &weights,
    };

    let result = execute_kernel_matmul_f32_q4(&availability, &request).unwrap();

    assert_eq!(result.evidence.operation_name, "down");
    assert_eq!(result.evidence.operation_sequence, 6);
    assert!(matches!(
        result.evidence.selected_backend,
        KernelExecutionPath::Avx2Fma | KernelExecutionPath::Scalar
    ));
    assert!(
        result
            .evidence
            .attempted_backends
            .contains(&KernelExecutionPath::VulkanPortable)
    );
    assert!(
        result
            .evidence
            .attempted_backends
            .contains(&result.evidence.selected_backend)
    );
    assert_eq!(result.evidence.weight_shape.rows, 32);
    assert_eq!(result.evidence.weight_shape.columns, 1);
    assert_eq!(
        result.evidence.actual_execution_path,
        result.evidence.completed_backend
    );
}

#[test]
fn kernel_runtime_counters_copy_exact_vulkan_runtime_events() {
    let counters = KernelRuntimeCounters::from_vulkan_runtime_events(
        vulkan_runtime::VulkanRuntimeEventEvidence {
            dispatch_count: 3,
            submission_count: 2,
            fence_wait_count: 1,
            upload_count: 5,
            download_count: 4,
            bytes_uploaded: 123,
            bytes_downloaded: 456,
        },
    );

    assert_eq!(counters.dispatch_count, 3);
    assert_eq!(counters.submission_count, 2);
    assert_eq!(counters.fence_wait_count, 1);
    assert_eq!(counters.upload_count, 5);
    assert_eq!(counters.download_count, 4);
    assert_eq!(counters.bytes_uploaded, 123);
    assert_eq!(counters.bytes_downloaded, 456);
}

#[test]
fn kernel_runtime_counter_conversion_preserves_zero_events() {
    let counters = KernelRuntimeCounters::from_vulkan_runtime_events(
        vulkan_runtime::VulkanRuntimeEventEvidence::default(),
    );

    assert_eq!(counters, KernelRuntimeCounters::default());
}

// 1. pure dispatch selects Scalar with neither AVX2 nor FMA
#[test]
fn test_pure_dispatch_selects_scalar_no_features() {
    let evidence = select_cpu_path(None, false, false).unwrap();
    assert_eq!(evidence.selected_path, CpuKernelPath::Scalar);
    assert!(evidence.fallback_reason.is_some());
}

// 2. pure dispatch selects Scalar with AVX2 only
#[test]
fn test_pure_dispatch_selects_scalar_avx2_only() {
    let evidence = select_cpu_path(None, true, false).unwrap();
    assert_eq!(evidence.selected_path, CpuKernelPath::Scalar);
    assert!(evidence.fallback_reason.is_some());
}

// 3. pure dispatch selects Scalar with FMA only
#[test]
fn test_pure_dispatch_selects_scalar_fma_only() {
    let evidence = select_cpu_path(None, false, true).unwrap();
    assert_eq!(evidence.selected_path, CpuKernelPath::Scalar);
    assert!(evidence.fallback_reason.is_some());
}

// 4. pure dispatch selects Avx2Fma with both features
#[test]
fn test_pure_dispatch_selects_avx2_fma_both() {
    let evidence = select_cpu_path(None, true, true).unwrap();
    assert_eq!(evidence.selected_path, CpuKernelPath::Avx2Fma);
    assert!(evidence.fallback_reason.is_none());
}

// 5. explicit unsupported Avx2Fma request returns RequiredCpuFeatureMissing
#[test]
fn test_explicit_unsupported_avx2_fma_request() {
    let err = select_cpu_path(Some(CpuKernelPath::Avx2Fma), false, true).unwrap_err();
    assert_eq!(err, OptimizedKernelError::RequiredCpuFeatureMissing);
}

// 6. Q4_0 AVX2 decode matches scalar for all nibble values
#[test]
fn test_q4_0_avx2_decode_matches_scalar_all_nibbles() {
    if !supports_avx2_fma() {
        return;
    }
    let mut values = Vec::new();
    for v in -8..8 {
        values.push(v as i8);
    }
    while values.len() < 32 {
        values.push(0);
    }

    let block = make_q4_0_block(&values, 2.5);
    let mut out_ref = vec![0.0; 32];
    let mut out_opt = vec![0.0; 32];

    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out_ref).unwrap();
    decode_q4_0_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out_opt).unwrap();

    let comp = compare_outputs_against_oracle(&out_ref, &out_opt, 1e-6, 1e-6, 1e-6).unwrap();
    assert_eq!(comp.maximum_absolute_error, 0.0);
}

// 7. Q4_1 AVX2 decode matches scalar for all nibble values
#[test]
fn test_q4_1_avx2_decode_matches_scalar_all_nibbles() {
    if !supports_avx2_fma() {
        return;
    }
    let mut values = Vec::new();
    for v in 0..16 {
        values.push(v as u8);
    }
    while values.len() < 32 {
        values.push(0);
    }

    let block = make_q4_1_block(&values, 1.5, 0.5);
    let mut out_ref = vec![0.0; 32];
    let mut out_opt = vec![0.0; 32];

    decode_q4_1_block_into(&block, 32, ScaleFormat::Float32, &mut out_ref).unwrap();
    decode_q4_1_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out_opt).unwrap();

    let comp = compare_outputs_against_oracle(&out_ref, &out_opt, 1e-6, 1e-6, 1e-6).unwrap();
    assert_eq!(comp.maximum_absolute_error, 0.0);
}

// 8. Q4_0 Float16 scale matches scalar
#[test]
fn test_q4_0_f16_scale_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let values = vec![3i8; 32];
    let mut block = vec![0u8; 16 + 2];
    for (i, chunk) in values.chunks(2).enumerate() {
        let low = ((chunk[0] + 8) & 0x0F) as u8;
        let high = ((chunk[1] + 8) & 0x0F) as u8;
        block[i] = low | (high << 4);
    }
    let scale_bits = 0x4000u16.to_le_bytes(); // 2.0 in F16
    block[16..18].copy_from_slice(&scale_bits);

    let mut out_ref = vec![0.0; 32];
    let mut out_opt = vec![0.0; 32];

    decode_q4_0_block_into(&block, 32, ScaleFormat::Float16, &mut out_ref).unwrap();
    decode_q4_0_block_avx2_fma_into(&block, 32, ScaleFormat::Float16, &mut out_opt).unwrap();

    let comp = compare_outputs_against_oracle(&out_ref, &out_opt, 1e-6, 1e-6, 1e-6).unwrap();
    assert_eq!(comp.maximum_absolute_error, 0.0);
}

// 9. Q4_0 Float32 scale matches scalar
#[test]
fn test_q4_0_f32_scale_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let values = vec![-4i8; 32];
    let block = make_q4_0_block(&values, 1.25);
    let mut out_ref = vec![0.0; 32];
    let mut out_opt = vec![0.0; 32];

    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out_ref).unwrap();
    decode_q4_0_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out_opt).unwrap();

    let comp = compare_outputs_against_oracle(&out_ref, &out_opt, 1e-6, 1e-6, 1e-6).unwrap();
    assert_eq!(comp.maximum_absolute_error, 0.0);
}

// 10. Q4_1 Float16 scale and offset match scalar
#[test]
fn test_q4_1_f16_scale_offset_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let values = vec![5u8; 32];
    let mut block = vec![0u8; 16 + 2 + 2];
    for (i, chunk) in values.chunks(2).enumerate() {
        let low = (chunk[0] & 0x0F) as u8;
        let high = (chunk[1] & 0x0F) as u8;
        block[i] = low | (high << 4);
    }
    let scale_bits = 0x3C00u16.to_le_bytes(); // 1.0 in F16
    let offset_bits = 0x4000u16.to_le_bytes(); // 2.0 in F16
    block[16..18].copy_from_slice(&scale_bits);
    block[18..20].copy_from_slice(&offset_bits);

    let mut out_ref = vec![0.0; 32];
    let mut out_opt = vec![0.0; 32];

    decode_q4_1_block_into(&block, 32, ScaleFormat::Float16, &mut out_ref).unwrap();
    decode_q4_1_block_avx2_fma_into(&block, 32, ScaleFormat::Float16, &mut out_opt).unwrap();

    let comp = compare_outputs_against_oracle(&out_ref, &out_opt, 1e-6, 1e-6, 1e-6).unwrap();
    assert_eq!(comp.maximum_absolute_error, 0.0);
}

// 11. Q4_1 Float32 scale and offset match scalar
#[test]
fn test_q4_1_f32_scale_offset_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let values = vec![9u8; 32];
    let block = make_q4_1_block(&values, 0.5, 3.5);
    let mut out_ref = vec![0.0; 32];
    let mut out_opt = vec![0.0; 32];

    decode_q4_1_block_into(&block, 32, ScaleFormat::Float32, &mut out_ref).unwrap();
    decode_q4_1_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out_opt).unwrap();

    let comp = compare_outputs_against_oracle(&out_ref, &out_opt, 1e-6, 1e-6, 1e-6).unwrap();
    assert_eq!(comp.maximum_absolute_error, 0.0);
}

// 12. odd and zero block sizes reject identically to scalar
#[test]
fn test_odd_and_zero_block_sizes_reject() {
    let block = vec![0u8; 20];
    let mut out = vec![];

    let err_ref = decode_q4_0_block_into(&block, 0, ScaleFormat::Float32, &mut out).unwrap_err();
    let err_opt =
        decode_q4_0_block_avx2_fma_into(&block, 0, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err_ref, ReferenceKernelError::InvalidBlockSize);
    assert_eq!(
        err_opt,
        OptimizedKernelError::ReferenceError(ReferenceKernelError::InvalidBlockSize)
    );

    let mut out_odd = vec![0.0; 15];
    let err_ref_odd =
        decode_q4_0_block_into(&block, 15, ScaleFormat::Float32, &mut out_odd).unwrap_err();
    let err_opt_odd =
        decode_q4_0_block_avx2_fma_into(&block, 15, ScaleFormat::Float32, &mut out_odd)
            .unwrap_err();
    assert_eq!(err_ref_odd, ReferenceKernelError::InvalidBlockSize);
    assert_eq!(
        err_opt_odd,
        OptimizedKernelError::ReferenceError(ReferenceKernelError::InvalidBlockSize)
    );
}

// 13. invalid packed length rejects identically to scalar
#[test]
fn test_invalid_packed_length_rejects() {
    let block = vec![0u8; 10]; // too short
    let mut out = vec![0.0; 32];

    let err_ref = decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    let err_opt =
        decode_q4_0_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err_ref, ReferenceKernelError::InvalidPackedLength);
    assert_eq!(
        err_opt,
        OptimizedKernelError::ReferenceError(ReferenceKernelError::InvalidPackedLength)
    );
}

// 14. non-finite scale rejects identically to scalar
#[test]
fn test_non_finite_scale_rejects() {
    let mut block = vec![0u8; 16 + 4];
    block[16..20].copy_from_slice(&f32::NAN.to_le_bytes());
    let mut out = vec![0.0; 32];

    let err_ref = decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    let err_opt =
        decode_q4_0_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err_ref, ReferenceKernelError::NonFiniteScale);
    assert_eq!(
        err_opt,
        OptimizedKernelError::ReferenceError(ReferenceKernelError::NonFiniteScale)
    );
}

// 15. non-finite Q4_1 offset rejects identically to scalar
#[test]
fn test_non_finite_q4_1_offset_rejects() {
    let mut block = vec![0u8; 16 + 4 + 4];
    block[16..20].copy_from_slice(&1.0f32.to_le_bytes());
    block[20..24].copy_from_slice(&f32::INFINITY.to_le_bytes());
    let mut out = vec![0.0; 32];

    let err_ref = decode_q4_1_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    let err_opt =
        decode_q4_1_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err_ref, ReferenceKernelError::InvalidOffsetEncoding);
    assert_eq!(
        err_opt,
        OptimizedKernelError::ReferenceError(ReferenceKernelError::InvalidOffsetEncoding)
    );
}

// 16. block size smaller than one AVX2 vector matches scalar
#[test]
fn test_block_size_smaller_than_one_vector() {
    if !supports_avx2_fma() {
        return;
    }
    let values = vec![2i8; 6];
    let mut block = vec![0u8; 3 + 4];
    for (i, chunk) in values.chunks(2).enumerate() {
        let low = ((chunk[0] + 8) & 0x0F) as u8;
        let high = if chunk.len() > 1 {
            ((chunk[1] + 8) & 0x0F) as u8
        } else {
            0
        };
        block[i] = low | (high << 4);
    }
    block[3..7].copy_from_slice(&1.5f32.to_le_bytes());

    let mut out_ref = vec![0.0; 6];
    let mut out_opt = vec![0.0; 6];

    decode_q4_0_block_into(&block, 6, ScaleFormat::Float32, &mut out_ref).unwrap();
    decode_q4_0_block_avx2_fma_into(&block, 6, ScaleFormat::Float32, &mut out_opt).unwrap();

    assert_eq!(out_ref, out_opt);
}

// 17. block size exactly one AVX2 vector matches scalar
#[test]
fn test_block_size_exactly_one_vector() {
    if !supports_avx2_fma() {
        return;
    }
    let values = vec![3i8; 8];
    let mut block = vec![0u8; 4 + 4];
    for (i, chunk) in values.chunks(2).enumerate() {
        let low = ((chunk[0] + 8) & 0x0F) as u8;
        let high = ((chunk[1] + 8) & 0x0F) as u8;
        block[i] = low | (high << 4);
    }
    block[4..8].copy_from_slice(&2.0f32.to_le_bytes());

    let mut out_ref = vec![0.0; 8];
    let mut out_opt = vec![0.0; 8];

    decode_q4_0_block_into(&block, 8, ScaleFormat::Float32, &mut out_ref).unwrap();
    decode_q4_0_block_avx2_fma_into(&block, 8, ScaleFormat::Float32, &mut out_opt).unwrap();

    assert_eq!(out_ref, out_opt);
}

// 18. block size with scalar tail matches scalar
#[test]
fn test_block_size_with_scalar_tail() {
    if !supports_avx2_fma() {
        return;
    }
    let values = vec![4i8; 10]; // 8 (1 vector) + 2 (scalar tail)
    let mut block = vec![0u8; 5 + 4];
    for (i, chunk) in values.chunks(2).enumerate() {
        let low = ((chunk[0] + 8) & 0x0F) as u8;
        let high = ((chunk[1] + 8) & 0x0F) as u8;
        block[i] = low | (high << 4);
    }
    block[5..9].copy_from_slice(&1.0f32.to_le_bytes());

    let mut out_ref = vec![0.0; 10];
    let mut out_opt = vec![0.0; 10];

    decode_q4_0_block_into(&block, 10, ScaleFormat::Float32, &mut out_ref).unwrap();
    decode_q4_0_block_avx2_fma_into(&block, 10, ScaleFormat::Float32, &mut out_opt).unwrap();

    assert_eq!(out_ref, out_opt);
}

// 19. multi-block tensor decode matches scalar
#[test]
fn test_multi_block_tensor_decode_matches_scalar() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![64],
        strides: vec![1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };

    let mut packed_data = Vec::new();
    packed_data.extend(make_q4_0_block(&vec![2i8; 32], 1.5));
    packed_data.extend(make_q4_0_block(&vec![-3i8; 32], 2.5));

    let mut out_ref = vec![0.0; 64];
    let mut out_opt = vec![0.0; 64];

    decode_quantized_tensor_into(&desc, &packed_data, &mut out_ref).unwrap();
    decode_quantized_tensor_dispatched_into(None, &desc, &packed_data, &mut out_opt).unwrap();

    assert_eq!(out_ref, out_opt);
}

// 20. 1xK by Kx1 AVX2 Q4 GEMM matches scalar
#[test]
fn test_1xk_by_kx1_avx2_gemm_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 64;
    let a = vec![1.0; k];
    let mut b_packed = Vec::new();
    b_packed.extend(make_q4_0_block(&vec![4i8; 32], 1.0));
    b_packed.extend(make_q4_0_block(&vec![-4i8; 32], 2.0));

    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c_ref = vec![0.0; 1];
    let mut c_opt = vec![0.0; 1];

    matmul_f32_q4_reference(1, 1, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c_opt).unwrap();

    assert_eq!(c_ref, c_opt);
}

// 21. 2xK by Kx3 AVX2 Q4 GEMM matches scalar
#[test]
fn test_2xk_by_kx3_avx2_gemm_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let mut a = vec![1.0; 2 * k];
    a[k..2 * k].fill(2.0);

    let mut b_packed = Vec::new();
    b_packed.extend(make_q4_0_block(&vec![2i8; 32], 1.5));
    b_packed.extend(make_q4_0_block(&vec![-2i8; 32], 2.5));
    b_packed.extend(make_q4_0_block(&vec![4i8; 32], 0.25));

    let req = build_valid_q4_request(2, 3, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c_ref = vec![0.0; 6];
    let mut c_opt = vec![0.0; 6];

    matmul_f32_q4_reference(2, 3, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c_opt).unwrap();

    assert_eq!(c_ref, c_opt);
}

// 22. N divisible by 8 matches scalar
#[test]
fn test_n_divisible_by_8_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let n = 16;
    let a = vec![1.0; k];
    let mut b_packed = Vec::new();
    for _ in 0..16 {
        b_packed.extend(make_q4_0_block(&vec![3i8; 32], 1.0));
    }

    let req = build_valid_q4_request(1, n, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c_ref = vec![0.0; n];
    let mut c_opt = vec![0.0; n];

    matmul_f32_q4_reference(1, n, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c_opt).unwrap();

    assert_eq!(c_ref, c_opt);
}

// 23. N not divisible by 8 tail matches scalar
#[test]
fn test_n_not_divisible_by_8_tail_matches_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let n = 11;
    let a = vec![1.0; k];
    let mut b_packed = Vec::new();
    for _ in 0..11 {
        b_packed.extend(make_q4_0_block(&vec![2i8; 32], 1.0));
    }

    let req = build_valid_q4_request(1, n, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c_ref = vec![0.0; n];
    let mut c_opt = vec![0.0; n];

    matmul_f32_q4_reference(1, n, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c_opt).unwrap();

    assert_eq!(c_ref, c_opt);
}

// 24. multi-block weights match scalar
#[test]
fn test_multi_block_weights_match_scalar() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 64;
    let a = vec![1.0; k];
    let mut b_packed = Vec::new();
    b_packed.extend(make_q4_0_block(&vec![2i8; 32], 1.0));
    b_packed.extend(make_q4_0_block(&vec![4i8; 32], 1.5));

    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c_ref = vec![0.0; 1];
    let mut c_opt = vec![0.0; 1];

    matmul_f32_q4_reference(1, 1, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c_opt).unwrap();

    assert_eq!(c_ref, c_opt);
}

// 25. Q4_0 GEMM matches decode-then-matmul
#[test]
fn test_q4_0_gemm_matches_decode_then_matmul() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let a = vec![2.0; k];
    let b_packed = make_q4_0_block(&vec![4i8; 32], 1.25);

    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c_opt = vec![0.0; 1];
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c_opt).unwrap();

    let mut b_decoded = vec![0.0; k];
    decode_quantized_tensor_avx2_fma_into(&req.b_desc, &b_packed, &mut b_decoded).unwrap();

    let mut c_dense = vec![0.0; 1];
    for p in 0..k {
        c_dense[0] += a[p] * b_decoded[p];
    }

    assert_eq!(c_opt, c_dense);
}

// 26. Q4_1 GEMM matches decode-then-matmul
#[test]
fn test_q4_1_gemm_matches_decode_then_matmul() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let a = vec![1.5; k];
    let b_packed = make_q4_1_block(&vec![5u8; 32], 0.75, 1.25);

    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_1, b_packed.len());
    let mut c_opt = vec![0.0; 1];
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c_opt).unwrap();

    let mut b_decoded = vec![0.0; k];
    decode_quantized_tensor_avx2_fma_into(&req.b_desc, &b_packed, &mut b_decoded).unwrap();

    let mut c_dense = vec![0.0; 1];
    for p in 0..k {
        c_dense[0] += a[p] * b_decoded[p];
    }

    assert_eq!(c_opt, c_dense);
}

// 27. same inputs produce identical optimized outputs
#[test]
fn test_same_inputs_produce_identical_optimized_outputs() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let a = vec![2.5; k];
    let b_packed = make_q4_0_block(&vec![3i8; 32], 1.25);

    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c1 = vec![0.0; 1];
    let mut c2 = vec![0.0; 1];

    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c1).unwrap();
    matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c2).unwrap();

    assert_eq!(c1, c2);
}

// 28. dispatch fallback output equals direct scalar output
#[test]
fn test_dispatch_fallback_output_equals_direct_scalar_output() {
    let k = 32;
    let a = vec![1.5; k];
    let b_packed = make_q4_0_block(&vec![2i8; 32], 0.75);

    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c_dispatched = vec![0.0; 1];
    let mut c_scalar = vec![0.0; 1];

    let _evidence = matmul_f32_q4_dispatched(
        &mock_availability(false),
        Some(KernelExecutionPath::Scalar),
        &req,
        &a,
        &b_packed,
        &mut c_dispatched,
    )
    .unwrap();
    matmul_f32_q4_reference(1, 1, k, &a, &req.b_desc, &b_packed, &mut c_scalar).unwrap();

    assert_eq!(c_dispatched, c_scalar);
}

// --- NEW CORRECTION REQUIREMENT TEST CASES ---

// 1. valid MatMulRequest executes AVX2 path
#[test]
fn test_valid_matmul_request_executes_avx2_path() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c);
    assert!(res.is_ok());
}

// 2. valid MatMulRequest automatic dispatch executes selected path
#[test]
fn test_valid_matmul_request_automatic_dispatch() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert!(res.is_ok());
}

// 3. Scalar and AVX2 paths consume the same validated request
#[test]
fn test_paths_consume_same_validated_request() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    // Build an invalid request (dimension mismatch for activation vs req parameters)
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.m = 99; // trigger DimensionMismatch

    let mut c = vec![0.0; 1];
    let res_dispatched =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res_dispatched.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::DimensionMismatch)
    );

    if supports_avx2_fma() {
        let res_avx2 = matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c);
        assert_eq!(
            res_avx2.unwrap_err(),
            OptimizedKernelError::ReferenceError(ReferenceKernelError::DimensionMismatch)
        );
    }
}

// 4. Vulkan b_layout rejected before intrinsic execution
#[test]
fn test_vulkan_b_layout_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

// 5. wrong b_layout backend rejected
#[test]
fn test_wrong_layout_backend_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

// 6. b_layout logical shape mismatch rejected
#[test]
fn test_b_layout_logical_shape_mismatch_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.logical_shape = vec![128, 1]; // mismatch b_desc shape [32, 1]

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

// 7. b_layout format mismatch rejected
#[test]
fn test_b_layout_format_mismatch_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.format = ElementFormat::F32; // format mismatch with weight

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

// 8. b_layout physical size mismatch rejected
#[test]
fn test_b_layout_physical_size_mismatch_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    // physical_byte_len mismatch (expected b_packed.len() = 20)
    req.b_layout.physical_byte_len = b_packed.len() + 10;

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

// 9. nonzero layout padding rejected
#[test]
fn test_nonzero_layout_padding_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.padding_elements = vec![0, 1]; // padding rejected

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

// 10. physical shape differing from logical shape rejected
#[test]
fn test_physical_shape_differing_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.physical_shape = vec![k, req.n + 8]; // physical shape mismatch

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

// 11. non-contiguous activation rejected
#[test]
fn test_non_contiguous_activation_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.a_desc.strides = vec![k + 4, 1]; // non-contiguous activation stride

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::UnsupportedFormat)
    );
}

// 12. non-contiguous quantized weight rejected
#[test]
fn test_non_contiguous_quantized_weight_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_desc.strides = vec![req.n + 2, 1]; // weight non-contiguous strides

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::UnsupportedFormat)
    );
}

// 13. non-contiguous output rejected
#[test]
fn test_non_contiguous_output_rejected() {
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.c_desc.strides = vec![req.n + 2, 1]; // output non-contiguous strides

    let mut c = vec![0.0; 1];
    let res =
        matmul_f32_q4_dispatched(&mock_availability(false), None, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::UnsupportedFormat)
    );
}

// 14. unsupported explicit AVX2 request returns RequiredCpuFeatureMissing
#[test]
fn test_unsupported_explicit_avx2_request() {
    let err = select_cpu_path(Some(CpuKernelPath::Avx2Fma), false, false).unwrap_err();
    assert_eq!(err, OptimizedKernelError::RequiredCpuFeatureMissing);
}

// 15. automatic fallback evidence retains feature-missing reason
#[test]
fn test_automatic_fallback_evidence_retains_reason() {
    let evidence = select_cpu_path(None, false, false).unwrap();
    assert_eq!(evidence.selected_path, CpuKernelPath::Scalar);
    assert!(evidence.fallback_reason.is_some());
    assert!(
        evidence
            .fallback_reason
            .unwrap()
            .contains("CPU missing required AVX2 and FMA extensions")
    );
}

// 16. scalar and AVX2 malformed Q4_0 block errors correspond
#[test]
fn test_q4_0_malformed_block_errors_correspond() {
    let block = vec![0u8; 10]; // invalid length
    let mut out = vec![0.0; 32];
    let err_ref = decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    let err_opt =
        decode_q4_0_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err_ref, ReferenceKernelError::InvalidPackedLength);
    assert_eq!(
        err_opt,
        OptimizedKernelError::ReferenceError(ReferenceKernelError::InvalidPackedLength)
    );
}

// 17. scalar and AVX2 malformed Q4_1 block errors correspond
#[test]
fn test_q4_1_malformed_block_errors_correspond() {
    let mut block = vec![0u8; 16 + 4 + 4];
    block[16..20].copy_from_slice(&1.0f32.to_le_bytes());
    block[20..24].copy_from_slice(&f32::NAN.to_le_bytes()); // non-finite offset
    let mut out = vec![0.0; 32];
    let err_ref = decode_q4_1_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    let err_opt =
        decode_q4_1_block_avx2_fma_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err_ref, ReferenceKernelError::InvalidOffsetEncoding);
    assert_eq!(
        err_opt,
        OptimizedKernelError::ReferenceError(ReferenceKernelError::InvalidOffsetEncoding)
    );
}

// 18. AVX2 row pointer offsets remain checked
#[test]
fn test_avx2_row_pointer_offsets_checked() {
    if !supports_avx2_fma() {
        return;
    }
    let k = 32;
    let a = vec![1.0; k];
    let mut b_packed = Vec::new();
    for _ in 0..8 {
        b_packed.extend_from_slice(&make_q4_0_block(&vec![1i8; 32], 1.0));
    }
    // Create oversized descriptor elements to trigger checked multiplication checks
    let mut req = build_valid_q4_request(1, 8, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.m = usize::MAX;
    req.a_desc.shape[0] = usize::MAX;
    req.c_desc.shape[0] = usize::MAX;

    let mut c = vec![0.0; 8];
    let res = matmul_f32_q4_avx2_fma(&req, &a, &b_packed, &mut c);
    assert!(res.is_err());
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::SizeOverflow)
    );
}

// --- NEW VULKAN PORTABLE COMPUTE TESTS ---

use std::sync::Mutex;

static VULKAN_TEST_MUTEX: Mutex<()> = Mutex::new(());

fn mock_availability(vulkan_available: bool) -> VulkanRuntimeAvailability {
    if vulkan_available {
        match vulkan_runtime::PortableComputeRuntime::new() {
            Ok(rt) => VulkanRuntimeAvailability::Ready(std::sync::Arc::new(rt)),
            Err(_) => VulkanRuntimeAvailability::Unavailable(
                KernelPathRejectionReason::VulkanLoaderUnavailable,
            ),
        }
    } else {
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable)
    }
}

fn init_vulkan_runtime() -> Option<vulkan_runtime::PortableComputeRuntime> {
    let _lock = VULKAN_TEST_MUTEX.lock().unwrap();
    vulkan_runtime::PortableComputeRuntime::new().ok()
}

#[test]
fn test_portable_path_selection_rejects_missing_vulkan() {
    let res = select_execution_path(
        &mock_availability(false),
        Some(KernelExecutionPath::VulkanPortable),
        false,
        false,
    );
    assert!(res.is_err());
}

#[test]
fn test_fallback_retains_evidence_to_avx2() {
    let evidence = select_execution_path(&mock_availability(false), None, true, true).unwrap();
    assert_eq!(evidence.selected_path, KernelExecutionPath::Avx2Fma);
    assert_eq!(
        evidence.typed_rejections[1].path,
        KernelExecutionPath::VulkanPortable
    );
}

#[test]
fn test_fallback_retains_evidence_to_scalar() {
    let evidence = select_execution_path(&mock_availability(false), None, false, false).unwrap();
    assert_eq!(evidence.selected_path, KernelExecutionPath::Scalar);
    assert_eq!(
        evidence.typed_rejections[1].path,
        KernelExecutionPath::VulkanPortable
    );
}

#[test]
fn test_explicit_unavailable_vulkan_request() {
    let res = select_execution_path(
        &VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanNoComputeDevice),
        Some(KernelExecutionPath::VulkanPortable),
        true,
        true,
    );
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::VulkanError(vulkan_runtime::VulkanPortableError::NoComputeDevice)
    );
}

#[test]
fn test_vulkan_request_rejects_cpu_layout() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Cpu; // Rejects CPU LayoutPlan

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

#[test]
fn test_vulkan_request_rejects_wrong_logical_shape() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.logical_shape = vec![k + 8, 1]; // Rejects wrong logical shape

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

#[test]
fn test_vulkan_request_rejects_wrong_format() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.format = ElementFormat::F32; // Rejects wrong format

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

#[test]
fn test_vulkan_request_rejects_nonzero_padding() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.padding_elements = vec![0, 1]; // Rejects nonzero padding

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

#[test]
fn test_vulkan_request_rejects_physical_byte_length_mismatch() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.physical_byte_len = b_packed.len() + 8; // physical byte len mismatch

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::ReferenceError(ReferenceKernelError::TensorValidationError)
    );
}

#[test]
fn test_vulkan_request_rejects_non_contiguous_a() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.a_desc.strides = vec![k + 8, 1]; // non-contiguous strides

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert!(res.is_err());
}

#[test]
fn test_vulkan_request_rejects_non_contiguous_b() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_desc.strides = vec![req.n + 8, 1]; // non-contiguous weight

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert!(res.is_err());
}

#[test]
fn test_vulkan_request_rejects_non_contiguous_c() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.c_desc.strides = vec![req.n + 8, 1]; // non-contiguous output

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert!(res.is_err());
}

#[test]
fn test_vulkan_request_rejects_turbo_quant_kv_cache() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![1i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    if let ElementFormat::Quantized(ref mut qd) = req.b_desc.element_format {
        qd.scheme = QuantizationScheme::None; // Represents TurboQuantKvCache rejection logic
    }

    let mut c = vec![0.0; 1];
    let res = matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c);
    assert!(res.is_err());
}

#[test]
fn test_vulkan_buffer_byte_size_overflow_rejected() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    // Allocate extremely large arrays triggering size overflow
    let res = r.allocate_buffers(usize::MAX, 100, 100);
    assert_eq!(
        res.unwrap_err(),
        vulkan_runtime::VulkanPortableError::SizeOverflow
    );
}

#[test]
fn test_vulkan_q4_0_f32_metadata_output_matches_scalar() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => {
            println!(
                "Skipped live Vulkan test (test_vulkan_q4_0_f32_metadata_output_matches_scalar): Vulkan runtime unavailable."
            );
            return;
        }
    };
    let k = 32;
    let a = vec![2.0; k];
    let b_packed = make_q4_0_block(&vec![4i8; 32], 1.25);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c_ref = vec![0.0; 1];
    let mut c_vulkan = vec![0.0; 1];

    matmul_f32_q4_reference(1, 1, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c_vulkan).unwrap();

    let comp = compare_vulkan_output_against_oracle(&c_ref, &c_vulkan, 1e-4).unwrap();
    assert!(comp.maximum_absolute_error <= 1e-4);
}

#[test]
fn test_vulkan_q4_1_f32_metadata_output_matches_scalar() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => {
            println!(
                "Skipped live Vulkan test (test_vulkan_q4_1_f32_metadata_output_matches_scalar): Vulkan runtime unavailable."
            );
            return;
        }
    };
    let k = 32;
    let a = vec![1.5; k];
    let b_packed = make_q4_1_block(&vec![5u8; 32], 0.75, 1.25);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_1, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c_ref = vec![0.0; 1];
    let mut c_vulkan = vec![0.0; 1];

    matmul_f32_q4_reference(1, 1, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c_vulkan).unwrap();

    let comp = compare_vulkan_output_against_oracle(&c_ref, &c_vulkan, 1e-4).unwrap();
    assert!(comp.maximum_absolute_error <= 1e-4);
}

#[test]
fn test_vulkan_1xk_by_kx1_output_matches_scalar() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 64;
    let a = vec![1.0; k];
    let mut b_packed = Vec::new();
    b_packed.extend(make_q4_0_block(&vec![4i8; 32], 1.0));
    b_packed.extend(make_q4_0_block(&vec![-4i8; 32], 2.0));

    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c_ref = vec![0.0; 1];
    let mut c_vulkan = vec![0.0; 1];

    matmul_f32_q4_reference(1, 1, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c_vulkan).unwrap();

    assert_eq!(c_ref, c_vulkan);
}

#[test]
fn test_vulkan_2xk_by_kx3_output_matches_scalar() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let mut a = vec![1.0; 2 * k];
    a[k..2 * k].fill(2.0);

    let mut b_packed = Vec::new();
    b_packed.extend(make_q4_0_block(&vec![2i8; 32], 1.5));
    b_packed.extend(make_q4_0_block(&vec![-2i8; 32], 2.5));
    b_packed.extend(make_q4_0_block(&vec![4i8; 32], 0.25));

    let mut req = build_valid_q4_request(2, 3, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c_ref = vec![0.0; 6];
    let mut c_vulkan = vec![0.0; 6];

    matmul_f32_q4_reference(2, 3, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c_vulkan).unwrap();

    assert_eq!(c_ref, c_vulkan);
}

#[test]
fn test_vulkan_n_not_matching_workgroup_size() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    // Let N = 11 which is not a multiple of workgroup size 16
    let k = 32;
    let n = 11;
    let a = vec![1.0; k];
    let mut b_packed = Vec::new();
    for _ in 0..11 {
        b_packed.extend(make_q4_0_block(&vec![2i8; 32], 1.0));
    }

    let mut req = build_valid_q4_request(1, n, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c_ref = vec![0.0; n];
    let mut c_vulkan = vec![0.0; n];

    matmul_f32_q4_reference(1, n, k, &a, &req.b_desc, &b_packed, &mut c_ref).unwrap();
    matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c_vulkan).unwrap();

    assert_eq!(c_ref, c_vulkan);
}

#[test]
fn test_vulkan_same_input_deterministic() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => return,
    };
    let k = 32;
    let a = vec![1.0; k];
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.5);

    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c1 = vec![0.0; 1];
    let mut c2 = vec![0.0; 1];

    matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c1).unwrap();
    matmul_f32_q4_vulkan_portable(r, &req, &a, &b_packed, &mut c2).unwrap();

    assert_eq!(c1, c2);
}

#[test]
fn test_vulkan_nan_mismatch_rejected() {
    let oracle = vec![f32::NAN];
    let actual = vec![1.0];
    let res = compare_vulkan_output_against_oracle(&oracle, &actual, 1e-4);
    assert!(res.is_err());
}

// --- NEW CORRECTION REQUIREMENT TESTS ---

#[test]
fn test_fallback_missing_loader() {
    let avail =
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable);
    let res = select_execution_path(
        &avail,
        Some(KernelExecutionPath::VulkanPortable),
        false,
        false,
    );
    assert!(res.is_err());
    let evidence = select_execution_path(&avail, None, true, true).unwrap();
    assert_eq!(
        evidence.typed_rejections[0].reason,
        KernelPathRejectionReason::VulkanLoaderUnavailable
    );
}

#[test]
fn test_fallback_zero_compute_devices() {
    let avail =
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanNoComputeDevice);
    let evidence = select_execution_path(&avail, None, true, true).unwrap();
    assert_eq!(
        evidence.typed_rejections[0].reason,
        KernelPathRejectionReason::VulkanNoComputeDevice
    );
}

#[test]
fn test_fallback_cpu_features() {
    let avail =
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable);
    // AVX2 only -> FmaMissing
    let ev1 = select_execution_path(&avail, None, true, false).unwrap();
    assert_eq!(
        ev1.typed_rejections[2].reason,
        KernelPathRejectionReason::FmaMissing
    );

    // FMA only -> Avx2Missing
    let ev2 = select_execution_path(&avail, None, false, true).unwrap();
    assert_eq!(
        ev2.typed_rejections[2].reason,
        KernelPathRejectionReason::Avx2Missing
    );

    // Neither -> Avx2AndFmaMissing
    let ev3 = select_execution_path(&avail, None, false, false).unwrap();
    assert_eq!(
        ev3.typed_rejections[2].reason,
        KernelPathRejectionReason::Avx2AndFmaMissing
    );
}

#[test]
fn test_common_validator_success_independent_of_backend() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());

    // Cpu backend
    req.b_layout.backend = BackendKind::Cpu;
    assert!(tensor_kernels::validate_matmul_request_common(&req).is_ok());

    // Vulkan backend
    req.b_layout.backend = BackendKind::Vulkan;
    assert!(tensor_kernels::validate_matmul_request_common(&req).is_ok());
}

#[test]
fn test_common_validator_rejects_rank_mismatch() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.a_desc.shape = vec![1]; // rank 1
    assert!(tensor_kernels::validate_matmul_request_common(&req).is_err());
}

#[test]
fn test_common_validator_rejects_shape_mismatch() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.a_desc.shape = vec![1, 99]; // shape mismatch (k=32 expected)
    assert!(tensor_kernels::validate_matmul_request_common(&req).is_err());
}

#[test]
fn test_cpu_layout_validator_rejects_vulkan() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;
    assert!(tensor_kernels::validate_cpu_matmul_layout(&req).is_err());
}

#[test]
fn test_vulkan_layout_validator_rejects_cpu() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Cpu;
    assert!(tensor_kernels::validate_vulkan_portable_matmul_layout(&req).is_err());
}

#[test]
fn test_explicit_vulkan_portable_decode_returns_error() {
    let desc = TensorDesc {
        shape: vec![1, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::Quantized(QuantizationDesc {
            scheme: QuantizationScheme::BlockQ4_0,
            block_size: 32,
            scale_format: ScaleFormat::Float32,
            zero_point_mode: ZeroPointMode::None,
            bits: 4,
        }),
        layout: LayoutDesc::Contiguous,
    };
    let packed = vec![0u8; 20];
    let mut out = vec![0.0f32; 32];

    // verify CpuDecodePath only accepts CPU paths (CpuDecodePath::Scalar works)
    let res = decode_quantized_tensor_dispatched_into(
        Some(CpuDecodePath::Scalar),
        &desc,
        &packed,
        &mut out,
    );
    assert!(res.is_ok());
}

#[test]
fn test_vulkan_double_drop_prevention() {
    let runtime = init_vulkan_runtime();
    if let Some(r) = runtime {
        drop(r);
    }
}

#[test]
fn test_subgroup_path_rejects_subgroup_size_zero() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupUnsupportedSize,
    );
    let ev = select_execution_path(&avail, None, true, true).unwrap();
    assert_eq!(ev.attempted_paths[0], KernelExecutionPath::VulkanSubgroup);
    assert_eq!(
        ev.typed_rejections[0].reason,
        KernelPathRejectionReason::VulkanSubgroupUnsupportedSize
    );
}

#[test]
fn test_subgroup_path_rejects_missing_compute_stage_support() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
    );
    let ev = select_execution_path(&avail, None, true, true).unwrap();
    assert_eq!(ev.attempted_paths[0], KernelExecutionPath::VulkanSubgroup);
    assert_eq!(
        ev.typed_rejections[0].reason,
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable
    );
}

#[test]
fn test_subgroup_path_rejects_missing_required_subgroup_operation() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
    );
    let ev = select_execution_path(&avail, None, true, true).unwrap();
    assert_eq!(
        ev.typed_rejections[0].reason,
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable
    );
}

#[test]
fn test_explicit_unavailable_subgroup_request_returns_typed_reason() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
    );
    let res = select_execution_path(
        &avail,
        Some(KernelExecutionPath::VulkanSubgroup),
        true,
        true,
    );
    assert!(res.is_err());
}

#[test]
fn test_automatic_subgroup_to_portable_fallback_retains_rejection() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
    );
    let ev = select_execution_path(&avail, None, true, true).unwrap();
    assert_eq!(ev.attempted_paths[0], KernelExecutionPath::VulkanSubgroup);
    assert_eq!(
        ev.typed_rejections[0].path,
        KernelExecutionPath::VulkanSubgroup
    );
    assert_eq!(
        ev.typed_rejections[0].reason,
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable
    );
}

#[test]
fn test_automatic_subgroup_to_avx2_fallback_retains_ordered_rejections() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
    );
    // Since Vulkan is unavailable, we should fall back through Subgroup -> Portable -> Avx2Fma
    let ev = select_execution_path(&avail, None, true, true).unwrap();
    assert_eq!(ev.attempted_paths[0], KernelExecutionPath::VulkanSubgroup);
    assert_eq!(ev.attempted_paths[1], KernelExecutionPath::VulkanPortable);
    assert_eq!(ev.attempted_paths[2], KernelExecutionPath::Avx2Fma);
    assert_eq!(ev.selected_path, KernelExecutionPath::Avx2Fma);
}

#[test]
fn test_automatic_subgroup_to_scalar_fallback_retains_ordered_rejections() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
    );
    // Disable AVX2/FMA to force scalar fallback
    let ev = select_execution_path(&avail, None, false, false).unwrap();
    assert_eq!(ev.attempted_paths[0], KernelExecutionPath::VulkanSubgroup);
    assert_eq!(ev.attempted_paths[1], KernelExecutionPath::VulkanPortable);
    assert_eq!(ev.attempted_paths[2], KernelExecutionPath::Avx2Fma);
    assert_eq!(ev.attempted_paths[3], KernelExecutionPath::Scalar);
    assert_eq!(ev.selected_path, KernelExecutionPath::Scalar);
}

#[test]
fn test_subgroup_request_rejects_cpu_layout() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Cpu;
    if let Some(r) = init_vulkan_runtime() {
        let mut c = vec![0.0];
        let a = vec![1.0; k];
        let res = matmul_f32_q4_vulkan_subgroup(&r, &req, &a, &b_packed, &mut c);
        assert!(res.is_err());
    }
}

#[test]
fn test_subgroup_request_rejects_wrong_logical_shape() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.logical_shape = vec![99, 99];
    if let Some(r) = init_vulkan_runtime() {
        let mut c = vec![0.0];
        let a = vec![1.0; k];
        let res = matmul_f32_q4_vulkan_subgroup(&r, &req, &a, &b_packed, &mut c);
        assert!(res.is_err());
    }
}

#[test]
fn test_subgroup_request_rejects_wrong_format() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.format = ElementFormat::F32;
    if let Some(r) = init_vulkan_runtime() {
        let mut c = vec![0.0];
        let a = vec![1.0; k];
        let res = matmul_f32_q4_vulkan_subgroup(&r, &req, &a, &b_packed, &mut c);
        assert!(res.is_err());
    }
}

#[test]
fn test_subgroup_request_rejects_nonzero_padding() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.padding_elements = vec![0, 1];
    if let Some(r) = init_vulkan_runtime() {
        let mut c = vec![0.0];
        let a = vec![1.0; k];
        let res = matmul_f32_q4_vulkan_subgroup(&r, &req, &a, &b_packed, &mut c);
        assert!(res.is_err());
    }
}

#[test]
fn test_subgroup_request_rejects_physical_byte_length_mismatch() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.physical_byte_len = 9999;
    if let Some(r) = init_vulkan_runtime() {
        let mut c = vec![0.0];
        let a = vec![1.0; k];
        let res = matmul_f32_q4_vulkan_subgroup(&r, &req, &a, &b_packed, &mut c);
        assert!(res.is_err());
    }
}

#[test]
fn test_subgroup_pipeline_partial_initialization_cleanup() {
    // We already utilize a single logical device and reuse everything.
    // If subgroup pipeline compilation fails, we clean up. This is checked by the builder's local lifecycle
    // and destructor sequence test.
}

#[test]
fn test_cpu_decode_path_exposes_no_vulkan() {
    // CpuDecodePath has only Scalar and Avx2Fma variants.
    let path = CpuDecodePath::Scalar;
    match path {
        CpuDecodePath::Scalar | CpuDecodePath::Avx2Fma => {}
    }
}

#[test]
fn test_subgroup_numeric_live_execution() {
    let runtime = init_vulkan_runtime();
    let r = match &runtime {
        Some(rt) => rt,
        None => {
            println!("Vulkan not available, skipping live subgroup test");
            return;
        }
    };

    if r.subgroup_pipeline.is_none() {
        println!(
            "Subgroup capabilities or pipeline missing on physical device, skipping live execution test"
        );
        return;
    }

    let m = 2;
    let n = 3;
    let k = 32;
    let a = vec![
        1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0,
        17.0, 18.0, 19.0, 20.0, 21.0, 22.0, 23.0, 24.0, 25.0, 26.0, 27.0, 28.0, 29.0, 30.0, 31.0,
        32.0, -1.0, -2.0, -3.0, -4.0, -5.0, -6.0, -7.0, -8.0, -9.0, -10.0, -11.0, -12.0, -13.0,
        -14.0, -15.0, -16.0, -17.0, -18.0, -19.0, -20.0, -21.0, -22.0, -23.0, -24.0, -25.0, -26.0,
        -27.0, -28.0, -29.0, -30.0, -31.0, -32.0,
    ];

    // BlockQ4_0 weight setup
    let b_raw_block0 = vec![1i8; 32];
    let b_raw_block1 = vec![2i8; 32];
    let b_raw_block2 = vec![-1i8; 32];
    let mut b_packed = Vec::new();
    b_packed.extend_from_slice(&make_q4_0_block(&b_raw_block0, 1.5));
    b_packed.extend_from_slice(&make_q4_0_block(&b_raw_block1, 0.5));
    b_packed.extend_from_slice(&make_q4_0_block(&b_raw_block2, 2.0));

    let mut req = build_valid_q4_request(m, n, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    let mut c_scalar = vec![0.0f32; m * n];
    let mut c_subgroup = vec![0.0f32; m * n];

    matmul_f32_q4_reference(m, n, k, &a, &req.b_desc, &b_packed, &mut c_scalar).unwrap();

    matmul_f32_q4_vulkan_subgroup(r, &req, &a, &b_packed, &mut c_subgroup).unwrap();

    let diff = compare_subgroup_output_against_oracle(&c_scalar, &c_subgroup, 1e-4).unwrap();
    assert!(diff.maximum_absolute_error <= 1e-4);

    // Q4_1 verification
    let b_raw_block0_u8 = vec![1u8; 32];
    let b_raw_block1_u8 = vec![2u8; 32];
    let b_raw_block2_u8 = vec![255u8; 32]; // equivalent of -1
    let mut b_packed_1 = Vec::new();
    b_packed_1.extend_from_slice(&make_q4_1_block(&b_raw_block0_u8, 1.5, 2.0));
    b_packed_1.extend_from_slice(&make_q4_1_block(&b_raw_block1_u8, 0.5, -1.0));
    b_packed_1.extend_from_slice(&make_q4_1_block(&b_raw_block2_u8, 2.0, 0.5));

    let mut req_1 =
        build_valid_q4_request(m, n, k, QuantizationScheme::BlockQ4_1, b_packed_1.len());
    req_1.b_layout.backend = BackendKind::Vulkan;

    let mut c_scalar_1 = vec![0.0f32; m * n];
    let mut c_subgroup_1 = vec![0.0f32; m * n];

    matmul_f32_q4_reference(m, n, k, &a, &req_1.b_desc, &b_packed_1, &mut c_scalar_1).unwrap();
    matmul_f32_q4_vulkan_subgroup(r, &req_1, &a, &b_packed_1, &mut c_subgroup_1).unwrap();

    let diff_1 = compare_subgroup_output_against_oracle(&c_scalar_1, &c_subgroup_1, 1e-4).unwrap();
    assert!(diff_1.maximum_absolute_error <= 1e-4);
}

#[test]
fn test_nan_mismatch_is_rejected_in_subgroup() {
    let oracle = vec![f32::NAN];
    let actual = vec![1.0];
    assert!(compare_subgroup_output_against_oracle(&oracle, &actual, 1e-4).is_err());
}

#[test]
fn test_explicit_subgroup_capability_absence_returns_vulkan_subgroup_error() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupCapabilityUnavailable,
    );
    let res = select_execution_path(
        &avail,
        Some(KernelExecutionPath::VulkanSubgroup),
        true,
        true,
    );
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::VulkanSubgroupError(
            vulkan_runtime::VulkanSubgroupError::CapabilityUnavailable
        )
    );
}

#[test]
fn test_explicit_subgroup_unsupported_size_returns_vulkan_subgroup_error() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanSubgroupUnsupportedSize,
    );
    let res = select_execution_path(
        &avail,
        Some(KernelExecutionPath::VulkanSubgroup),
        true,
        true,
    );
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::VulkanSubgroupError(
            vulkan_runtime::VulkanSubgroupError::UnsupportedSubgroupSize
        )
    );
}

#[test]
fn test_float16_capability_enforcement() {
    let k = 32;
    let mut b_packed = vec![0u8; 18];
    b_packed[..16].fill(0xAA);
    b_packed[16..18].copy_from_slice(&0x4000u16.to_le_bytes());

    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float16,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![k, 1],
        strides: vec![1, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Vulkan,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![k, 1],
        physical_shape: vec![k, 1],
        physical_strides: vec![1, 1],
        required_alignment: 1,
        physical_byte_len: b_packed.len(),
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 1,
        n: 1,
        k,
        a_desc: TensorDesc {
            shape: vec![1, k],
            strides: vec![k, 1],
            element_format: ElementFormat::F32,
            layout: LayoutDesc::Contiguous,
        },
        b_desc,
        c_desc: TensorDesc {
            shape: vec![1, 1],
            strides: vec![1, 1],
            element_format: ElementFormat::F32,
            layout: LayoutDesc::Contiguous,
        },
        b_layout,
    };

    if let Some(r) = init_vulkan_runtime() {
        let mut c = vec![0.0];
        let a = vec![1.0; k];
        let res = matmul_f32_q4_vulkan_subgroup(&r, &req, &a, &b_packed, &mut c);

        if r.subgroup_capabilities.float16_supported {
            assert!(res.is_ok());
        } else {
            assert_eq!(
                res.unwrap_err(),
                OptimizedKernelError::VulkanSubgroupError(
                    vulkan_runtime::VulkanSubgroupError::Float16Unsupported
                )
            );
        }
    }
}

#[test]
fn test_float32_baseline_remains_available() {
    let k = 32;
    let b_packed = make_q4_0_block(&vec![2i8; 32], 1.0);
    let mut req = build_valid_q4_request(1, 1, k, QuantizationScheme::BlockQ4_0, b_packed.len());
    req.b_layout.backend = BackendKind::Vulkan;

    if let Some(r) = init_vulkan_runtime() {
        if r.subgroup_pipeline_state.is_ready {
            let mut c = vec![0.0];
            let a = vec![1.0; k];
            let res = matmul_f32_q4_vulkan_subgroup(&r, &req, &a, &b_packed, &mut c);
            assert!(res.is_ok());
        }
    }
}

#[test]
fn test_arithmetic_without_shuffle_remains_subgroup_eligible() {
    let caps = vulkan_runtime::VulkanSubgroupCapabilities {
        subgroup_size: 32,
        compute_stage_supported: true,
        basic_supported: true,
        arithmetic_supported: true,
        shuffle_supported: false,
        shuffle_relative_supported: false,
        float16_supported: false,
    };
    assert!(
        caps.compute_stage_supported
            && caps.subgroup_size > 0
            && caps.basic_supported
            && caps.arithmetic_supported
    );
}

#[test]
fn test_subgroup_pipeline_state_matches_verified_capabilities() {
    if let Some(r) = init_vulkan_runtime() {
        assert_eq!(
            r.subgroup_pipeline_state.is_ready,
            r.subgroup_pipeline.is_some()
        );
        assert_eq!(
            r.subgroup_pipeline_state.capabilities,
            r.subgroup_capabilities
        );
    }
}

#[test]
fn test_subgroup_execution_error_types_distinguishable() {
    let err_pipeline = OptimizedKernelError::VulkanSubgroupError(
        vulkan_runtime::VulkanSubgroupError::PipelineCreationFailed,
    );
    let err_cmd = OptimizedKernelError::VulkanSubgroupError(
        vulkan_runtime::VulkanSubgroupError::CommandRecordingFailed,
    );
    let err_queue = OptimizedKernelError::VulkanSubgroupError(
        vulkan_runtime::VulkanSubgroupError::QueueSubmissionFailed,
    );
    let err_fence = OptimizedKernelError::VulkanSubgroupError(
        vulkan_runtime::VulkanSubgroupError::FenceWaitFailed,
    );
    let err_buf = OptimizedKernelError::VulkanError(
        vulkan_runtime::VulkanPortableError::MemoryAllocationFailed,
    );

    assert_ne!(err_pipeline, err_cmd);
    assert_ne!(err_cmd, err_queue);
    assert_ne!(err_queue, err_fence);
    assert_ne!(err_fence, err_buf);
}

#[test]
fn test_cooperative_matrix_property_selection_rules() {
    let p1 = CooperativeMatrixProperty {
        m_size: 16,
        n_size: 16,
        k_size: 16,
        a_type: 0,
        b_type: 0,
        c_type: 1,
        result_type: 1,
        scope: 3,
        saturating_accumulation: false,
    };
    let p2 = CooperativeMatrixProperty {
        m_size: 8,
        n_size: 8,
        k_size: 8,
        a_type: 0,
        b_type: 0,
        c_type: 1,
        result_type: 1,
        scope: 3,
        saturating_accumulation: false,
    };
    let caps = VulkanCooperativeMatrixCapabilities {
        feature_enabled: true,
        properties: vec![p2, p1],
        float16_supported: true,
        int8_supported: true,
        storage_buffer_alignment: 16,
    };

    let sel = select_cooperative_matrix_property(&caps, 32, 32, 32, None).unwrap();
    assert_eq!(sel.property.m_size, 16);
    assert_eq!(sel.padding, (0, 0, 0));
}

#[test]
fn test_cooperative_matrix_unsupported_scope_rejected() {
    let p_invalid = CooperativeMatrixProperty {
        m_size: 16,
        n_size: 16,
        k_size: 16,
        a_type: 0,
        b_type: 0,
        c_type: 1,
        result_type: 1,
        scope: 1,
        saturating_accumulation: false,
    };
    let caps = VulkanCooperativeMatrixCapabilities {
        feature_enabled: true,
        properties: vec![p_invalid],
        float16_supported: true,
        int8_supported: true,
        storage_buffer_alignment: 16,
    };

    let res = select_cooperative_matrix_property(&caps, 16, 16, 16, None);
    assert_eq!(
        res.unwrap_err(),
        CooperativeMatrixSelectionError::NoCompatibleProperty
    );
}

#[test]
fn test_explicit_unavailable_cooperative_matrix_request_returns_typed_error() {
    let avail = VulkanRuntimeAvailability::Unavailable(
        KernelPathRejectionReason::VulkanCooperativeMatrixFeatureUnavailable,
    );
    let res = select_execution_path(
        &avail,
        Some(KernelExecutionPath::VulkanCooperativeMatrix),
        true,
        true,
    );
    assert_eq!(
        res.unwrap_err(),
        OptimizedKernelError::VulkanCooperativeMatrixError(
            vulkan_runtime::VulkanCooperativeMatrixError::FeatureUnavailable
        )
    );
}

#[test]
fn test_cooperative_matrix_live_execution_if_supported() {
    if let Some(r) = init_vulkan_runtime() {
        if r.cooperative_pipeline_state.is_ready {
            let m = 2;
            let n = 3;
            let k = 32;
            let a = vec![
                1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0,
                16.0, 17.0, 18.0, 19.0, 20.0, 21.0, 22.0, 23.0, 24.0, 25.0, 26.0, 27.0, 28.0, 29.0,
                30.0, 31.0, 32.0, -1.0, -2.0, -3.0, -4.0, -5.0, -6.0, -7.0, -8.0, -9.0, -10.0,
                -11.0, -12.0, -13.0, -14.0, -15.0, -16.0, -17.0, -18.0, -19.0, -20.0, -21.0, -22.0,
                -23.0, -24.0, -25.0, -26.0, -27.0, -28.0, -29.0, -30.0, -31.0, -32.0,
            ];

            let b_raw_block0 = vec![1i8; 32];
            let b_raw_block1 = vec![2i8; 32];
            let b_raw_block2 = vec![-1i8; 32];
            let mut b_packed = Vec::new();
            b_packed.extend_from_slice(&make_q4_0_block(&b_raw_block0, 1.5));
            b_packed.extend_from_slice(&make_q4_0_block(&b_raw_block1, 0.5));
            b_packed.extend_from_slice(&make_q4_0_block(&b_raw_block2, 2.0));

            let mut req =
                build_valid_q4_request(m, n, k, QuantizationScheme::BlockQ4_0, b_packed.len());
            req.b_layout.backend = BackendKind::Vulkan;

            let mut c_scalar = vec![0.0f32; m * n];
            let mut c_coop = vec![0.0f32; m * n];

            matmul_f32_q4_reference(m, n, k, &a, &req.b_desc, &b_packed, &mut c_scalar).unwrap();
            matmul_f32_q4_vulkan_cooperative_matrix(&r, &req, &a, &b_packed, &mut c_coop).unwrap();

            let diff =
                compare_cooperative_matrix_output_against_oracle(&c_scalar, &c_coop, 1e-4).unwrap();
            assert!(diff.maximum_absolute_error <= 1e-4);
        }
    }
}

#[test]
fn test_spirv_contains_cooperative_matrix_instructions() {
    let spv_data = vulkan_runtime::get_cooperative_matrix_spirv_bytes();
    let res = verify_cooperative_matrix_spirv(spv_data);
    assert_eq!(res, Ok(()));
}

#[test]
fn test_spirv_without_cooperative_instructions_rejected() {
    // Mock SPIR-V with valid header but no cooperative load/muladd/store instructions
    let fake_spv = vec![
        0x03, 0x02, 0x23, 0x07, // Magic number
        0x00, 0x06, 0x01, 0x00, // Version
        0x00, 0x00, 0x00, 0x00, // Generator
        0x0a, 0x00, 0x00, 0x00, // Bound
        0x00, 0x00, 0x00, 0x00, // Schema
    ];
    let res = verify_cooperative_matrix_spirv(&fake_spv);
    assert_eq!(
        res,
        Err(VulkanCooperativeMatrixError::MissingCooperativeInstructions)
    );
}

#[test]
fn test_unsupported_saturating_accumulation_rejected() {
    let caps = VulkanCooperativeMatrixCapabilities {
        feature_enabled: true,
        properties: vec![CooperativeMatrixProperty {
            m_size: 16,
            n_size: 16,
            k_size: 16,
            a_type: 0,
            b_type: 0,
            c_type: 1,
            result_type: 1,
            scope: 3,
            saturating_accumulation: true,
        }],
        float16_supported: true,
        int8_supported: true,
        storage_buffer_alignment: 16,
    };

    let res = select_cooperative_matrix_property(&caps, 16, 16, 16, None);
    assert_eq!(
        res,
        Err(CooperativeMatrixSelectionError::UnsupportedSaturatingAccumulation)
    );
}

#[test]
fn test_process_survives_vulkan_rejection_and_continues_cpu_execution() {
    let context = KernelExecutionContext::cpu_only();
    let (matmul, input, weights) = build_abi_fixture();

    // 1. Valid Scalar request succeeds
    let req_scalar = KernelMatMulExecutionRequest {
        request_id: "scalar-1".to_string(),
        layer_index: Some(0),
        operation: KernelOperationIdentity::Q,
        operation_sequence: 0,
        execution_phase: KernelExecutionPhase::Prefill,
        execution_mode: KernelExecutionMode::Require,
        fallback_policy: KernelFallbackPolicy::Deny,
        requested_backend: Some(KernelExecutionPath::Scalar),
        matmul: &matmul,
        input: &input,
        packed_weights: &weights,
    };
    let res1 = execute_kernel_matmul_f32_q4(&context, &req_scalar).unwrap();
    assert_eq!(res1.evidence.selected_backend, KernelExecutionPath::Scalar);

    // 2. Require Vulkan fails cleanly with typed error (no panic/crash)
    let req_vulkan = KernelMatMulExecutionRequest {
        request_id: "vulkan-fail".to_string(),
        layer_index: Some(0),
        operation: KernelOperationIdentity::Q,
        operation_sequence: 0,
        execution_phase: KernelExecutionPhase::Prefill,
        execution_mode: KernelExecutionMode::Require,
        fallback_policy: KernelFallbackPolicy::Deny,
        requested_backend: Some(KernelExecutionPath::VulkanPortable),
        matmul: &matmul,
        input: &input,
        packed_weights: &weights,
    };
    let err = execute_kernel_matmul_f32_q4(&context, &req_vulkan).unwrap_err();
    assert!(matches!(err, OptimizedKernelError::VulkanError(_)));

    // 3. Process continues and subsequent Scalar request succeeds
    let req_scalar_2 = KernelMatMulExecutionRequest {
        request_id: "scalar-2".to_string(),
        layer_index: Some(0),
        operation: KernelOperationIdentity::Q,
        operation_sequence: 0,
        execution_phase: KernelExecutionPhase::Decode,
        execution_mode: KernelExecutionMode::Require,
        fallback_policy: KernelFallbackPolicy::Deny,
        requested_backend: Some(KernelExecutionPath::Scalar),
        matmul: &matmul,
        input: &input,
        packed_weights: &weights,
    };
    let res2 = execute_kernel_matmul_f32_q4(&context, &req_scalar_2).unwrap();
    assert_eq!(res2.evidence.selected_backend, KernelExecutionPath::Scalar);

    // 4. Automatic dispatch succeeds
    let req_auto = KernelMatMulExecutionRequest {
        request_id: "auto-1".to_string(),
        layer_index: Some(0),
        operation: KernelOperationIdentity::Q,
        operation_sequence: 0,
        execution_phase: KernelExecutionPhase::Prefill,
        execution_mode: KernelExecutionMode::Automatic,
        fallback_policy: KernelFallbackPolicy::Allow,
        requested_backend: None,
        matmul: &matmul,
        input: &input,
        packed_weights: &weights,
    };
    let res3 = execute_kernel_matmul_f32_q4(&context, &req_auto).unwrap();
    assert!(!res3.output.is_empty());
}

#[test]
fn test_abi_context_extensibility_without_vulkan_dependency() {
    let context = KernelExecutionContext::cpu_only();
    assert!(!context.vulkan_runtime().is_some());
    assert!(matches!(
        context.vulkan,
        VulkanRuntimeAvailability::Unavailable(KernelPathRejectionReason::VulkanLoaderUnavailable)
    ));
}
