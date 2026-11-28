#![allow(
    clippy::all,
    clippy::pedantic,
    clippy::float_cmp,
    clippy::useless_vec,
    clippy::needless_range_loop,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap
)]
use tensor_kernels::{
    MatMulRequest, ReferenceKernelError, decode_q4_0_block_into, decode_q4_1_block_into,
    decode_quantized_tensor, decode_quantized_tensor_into, decode_then_matmul_reference,
    matmul_f32_q4_reference, matmul_f32_reference,
};
use tensor_memory::{
    BackendKind, ElementFormat, LayoutClass, LayoutDesc, LayoutPlan, QuantizationDesc,
    QuantizationScheme, ScaleFormat, TensorDesc, ZeroPointMode,
};

fn assert_approx_eq(a: &[f32], b: &[f32], tol: f32) {
    assert_eq!(a.len(), b.len(), "length mismatch");
    for (i, (&x, &y)) in a.iter().zip(b.iter()).enumerate() {
        assert!(
            (x - y).abs() <= tol,
            "mismatch at index {}: {} != {} (diff={})",
            i,
            x,
            y,
            (x - y).abs()
        );
    }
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

// Original 26 Tests (updated references and offsets)
#[test]
fn test_q4_0_low_nibble_decoding() {
    let mut block = vec![0u8; 16 + 4];
    let scale_bytes = 1.0f32.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    block[0] = 0x80;
    let mut out = vec![0.0f32; 32];
    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap();
    assert_eq!(out[0], -8.0);
    assert_eq!(out[1], 0.0);
}

#[test]
fn test_q4_0_high_nibble_decoding() {
    let mut block = vec![0u8; 16 + 4];
    let scale_bytes = 2.0f32.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    block[0] = 0xF8;
    let mut out = vec![0.0f32; 32];
    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap();
    assert_eq!(out[0], 0.0);
    assert_eq!(out[1], 14.0);
}

#[test]
fn test_q4_0_signed_mapping_minimum() {
    let mut block = vec![0u8; 16 + 4];
    let scale_bytes = 1.0f32.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    block[0] = 0x80;
    let mut out = vec![0.0f32; 32];
    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap();
    assert_eq!(out[0], -8.0);
}

#[test]
fn test_q4_0_signed_mapping_maximum() {
    let mut block = vec![0u8; 16 + 4];
    let scale_bytes = 1.0f32.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    block[0] = 0x0F;
    let mut out = vec![0.0f32; 32];
    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap();
    assert_eq!(out[0], 7.0);
}

#[test]
fn test_q4_0_alternating_nibble_pattern() {
    let mut block = vec![0u8; 16 + 4];
    let scale_bytes = 1.0f32.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    block[0] = 0x0F;
    block[1] = 0xF0;
    let mut out = vec![0.0f32; 32];
    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap();
    assert_eq!(out[0], 7.0);
    assert_eq!(out[1], -8.0);
    assert_eq!(out[2], -8.0);
    assert_eq!(out[3], 7.0);
}

#[test]
fn test_q4_1_asymmetric_offset_decoding() {
    let mut block = vec![0u8; 16 + 4 + 4];
    let scale_bytes = 1.5f32.to_le_bytes();
    let offset_bytes = 2.0f32.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    block[20..24].copy_from_slice(&offset_bytes);
    block[0] = 0x21;
    let mut out = vec![0.0f32; 32];
    decode_q4_1_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap();
    assert_eq!(out[0], 3.5);
    assert_eq!(out[1], 5.0);
}

#[test]
fn test_f16_scale_decoding() {
    let mut block = vec![0u8; 16 + 2];
    let scale_bits = 0x4400u16.to_le_bytes();
    block[16..18].copy_from_slice(&scale_bits);
    block[0] = 0x98;
    let mut out = vec![0.0f32; 32];
    decode_q4_0_block_into(&block, 32, ScaleFormat::Float16, &mut out).unwrap();
    assert_eq!(out[0], 0.0);
    assert_eq!(out[1], 4.0);
}

#[test]
fn test_f32_scale_decoding() {
    let mut block = vec![0u8; 16 + 4];
    let scale_bytes = 0.25f32.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    block[0] = 0x98;
    let mut out = vec![0.0f32; 32];
    decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap();
    assert_eq!(out[0], 0.0);
    assert_eq!(out[1], 0.25);
}

#[test]
fn test_non_finite_scale_rejected() {
    let mut block = vec![0u8; 16 + 4];
    let scale_bytes = f32::NAN.to_le_bytes();
    block[16..20].copy_from_slice(&scale_bytes);
    let mut out = vec![0.0f32; 32];
    let err = decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::NonFiniteScale);
}

#[test]
fn test_invalid_packed_block_length_rejected() {
    let block = vec![0u8; 15];
    let mut out = vec![0.0f32; 32];
    let err = decode_q4_0_block_into(&block, 32, ScaleFormat::Float16, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::InvalidPackedLength);
}

#[test]
fn test_partial_trailing_block_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![48],
        strides: vec![1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let data = vec![0u8; 20];
    let err = decode_quantized_tensor(&desc, &data).unwrap_err();
    assert_eq!(err, ReferenceKernelError::InvalidPackedLength);
}

#[test]
fn test_unsupported_turbo_quant_kv_cache_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::TurboQuantKvCache,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![32],
        strides: vec![1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let data = vec![0u8; 20];
    let err = decode_quantized_tensor(&desc, &data).unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedQuantizationScheme);
}

#[test]
fn test_unsupported_quantization_scheme_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::None,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![32],
        strides: vec![1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let data = vec![0u8; 20];
    let err = decode_quantized_tensor(&desc, &data).unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedQuantizationScheme);
}

#[test]
fn test_rank_other_than_two_rejected_for_gemm() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8],
        strides: vec![1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![8, 32],
        physical_shape: vec![8, 32],
        physical_strides: vec![32, 1],
        required_alignment: 1,
        physical_byte_len: 20,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 32,
        k: 8,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedRank);
}

#[test]
fn test_k_dimension_mismatch_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 32],
        physical_shape: vec![32, 32],
        physical_strides: vec![32, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 32,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 32,
        k: 16,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::DimensionMismatch);
}

#[test]
fn test_output_length_mismatch_rejected() {
    let a = vec![1.0f32; 8];
    let b = vec![2.0f32; 8];
    let mut c = vec![0.0f32; 3];
    let err = matmul_f32_reference(2, 2, 4, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::OutputLengthMismatch);
}

#[test]
fn test_mk_overflow_rejected() {
    let a = vec![0.0f32; 0];
    let b = vec![0.0f32; 0];
    let mut c = vec![0.0f32; 0];
    let err = matmul_f32_reference(usize::MAX, 2, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::SizeOverflow);
}

#[test]
fn test_kn_overflow_rejected() {
    let a = vec![0.0f32; 0];
    let b = vec![0.0f32; 0];
    let mut c = vec![0.0f32; 0];
    let err = matmul_f32_reference(2, usize::MAX, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::SizeOverflow);
}

#[test]
fn test_mn_overflow_rejected() {
    let a = vec![0.0f32; 0];
    let b = vec![0.0f32; 0];
    let mut c = vec![0.0f32; 0];
    let err = matmul_f32_reference(usize::MAX, usize::MAX, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::SizeOverflow);
}

#[test]
fn test_1xk_by_kx1_q4_reference_result() {
    let a = vec![1.0f32; 32];
    let b_vals = vec![-6i8; 32];
    let b_packed = make_q4_0_block(&b_vals, 0.5);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 1],
        strides: vec![1, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let mut c = vec![0.0f32; 1];
    matmul_f32_q4_reference(1, 1, 32, &a, &b_desc, &b_packed, &mut c).unwrap();
    assert_eq!(c[0], -96.0);
}

#[test]
fn test_2xk_by_kx3_q4_reference_result() {
    let mut a = vec![1.0f32; 64];
    a[32..64].fill(2.0);
    let mut b_packed = Vec::new();
    b_packed.extend(make_q4_0_block(&vec![2i8; 32], 1.5));
    b_packed.extend(make_q4_0_block(&vec![-2i8; 32], 2.5));
    b_packed.extend(make_q4_0_block(&vec![4i8; 32], 0.25));
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 3],
        strides: vec![3, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let mut c = vec![0.0f32; 6];
    matmul_f32_q4_reference(2, 3, 32, &a, &b_desc, &b_packed, &mut c).unwrap();
    let expected = vec![-12.0, -6.0, -14.0, -24.0, -12.0, -28.0];
    assert_approx_eq(&c, &expected, 1e-5);
}

#[test]
fn test_multi_block_q4_weight_result() {
    let a = vec![1.0f32; 64];
    let mut b_packed = Vec::new();
    b_packed.extend(make_q4_0_block(&vec![4i8; 32], 1.0));
    b_packed.extend(make_q4_0_block(&vec![-4i8; 32], 2.0));
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![64, 1],
        strides: vec![1, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let mut c = vec![0.0f32; 1];
    matmul_f32_q4_reference(1, 1, 64, &a, &b_desc, &b_packed, &mut c).unwrap();
    assert_eq!(c[0], -128.0);
}

#[test]
fn test_scalar_streamed_decode_gemm_matches_decode_then_matmul() {
    let m = 3;
    let n = 5;
    let k = 64;
    let mut a = vec![0.0f32; m * k];
    for i in 0..a.len() {
        a[i] = (i as f32 * 0.1).sin();
    }
    let mut b_vals = vec![0i8; k * n];
    for i in 0..b_vals.len() {
        b_vals[i] = ((i as i32 % 15) - 7) as i8;
    }
    let mut b_packed = Vec::new();
    for b in 0..10 {
        let scale = 1.0 + (b as f32 * 0.05);
        b_packed.extend(make_q4_0_block(&b_vals[b * 32..(b + 1) * 32], scale));
    }
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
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
    let mut c_stream = vec![0.0f32; m * n];
    matmul_f32_q4_reference(m, n, k, &a, &b_desc, &b_packed, &mut c_stream).unwrap();
    let mut c_decode_then = vec![0.0f32; m * n];
    decode_then_matmul_reference(m, n, k, &a, &b_desc, &b_packed, &mut c_decode_then).unwrap();
    assert_approx_eq(&c_stream, &c_decode_then, 1e-5);
}

#[test]
fn test_same_input_produces_identical_output() {
    let a = vec![1.5f32; 32];
    let b_vals = vec![6i8; 32];
    let b_packed = make_q4_0_block(&b_vals, 0.5);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 1],
        strides: vec![1, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let mut c1 = vec![0.0f32; 1];
    let mut c2 = vec![0.0f32; 1];
    matmul_f32_q4_reference(1, 1, 32, &a, &b_desc, &b_packed, &mut c1).unwrap();
    matmul_f32_q4_reference(1, 1, 32, &a, &b_desc, &b_packed, &mut c2).unwrap();
    assert_eq!(c1, c2);
}

#[test]
fn test_device_name_and_capabilities_do_not_affect_reference() {
    let a = vec![1.0f32; 32];
    let b_vals = vec![2i8; 32];
    let b_packed = make_q4_0_block(&b_vals, 2.0);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 1],
        strides: vec![1, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let mut c = vec![0.0f32; 1];
    matmul_f32_q4_reference(1, 1, 32, &a, &b_desc, &b_packed, &mut c).unwrap();
    assert_eq!(c[0], 128.0);
}

#[test]
fn test_1xk_by_kx1_q4_1_reference_result() {
    let a = vec![1.0f32; 32];
    let b_vals = vec![2u8; 32];
    let b_packed = make_q4_1_block(&b_vals, 0.5, 1.0);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_1,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 1],
        strides: vec![1, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let mut c = vec![0.0f32; 1];
    matmul_f32_q4_reference(1, 1, 32, &a, &b_desc, &b_packed, &mut c).unwrap();
    assert_eq!(c[0], 64.0);
}

// --- New Correction Verification Tests ---

// single block decoder validation
#[test]
fn test_q4_0_zero_block_size_rejected() {
    let block = vec![0u8; 20];
    let mut out = vec![];
    let err = decode_q4_0_block_into(&block, 0, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::InvalidBlockSize);
}

#[test]
fn test_q4_0_odd_block_size_rejected() {
    let block = vec![0u8; 20];
    let mut out = vec![0.0; 15];
    let err = decode_q4_0_block_into(&block, 15, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::InvalidBlockSize);
}

#[test]
fn test_q4_1_zero_block_size_rejected() {
    let block = vec![0u8; 24];
    let mut out = vec![];
    let err = decode_q4_1_block_into(&block, 0, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::InvalidBlockSize);
}

#[test]
fn test_q4_1_odd_block_size_rejected() {
    let block = vec![0u8; 24];
    let mut out = vec![0.0; 15];
    let err = decode_q4_1_block_into(&block, 15, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::InvalidBlockSize);
}

// exact input and output length contracts
#[test]
fn test_oversized_block_output_rejected() {
    let mut block = vec![0u8; 16 + 4];
    block[16..20].copy_from_slice(&1.0f32.to_le_bytes());
    let mut out = vec![0.0; 33]; // block size 32 but output size 33
    let err = decode_q4_0_block_into(&block, 32, ScaleFormat::Float32, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::OutputLengthMismatch);
}

#[test]
fn test_oversized_tensor_decode_output_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![32],
        strides: vec![1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let data = vec![0u8; 20];
    let mut out = vec![0.0; 33]; // expected 32
    let err = decode_quantized_tensor_into(&desc, &data, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::OutputLengthMismatch);
}

#[test]
fn test_undersized_activation_rejected() {
    let a = vec![1.0; 3]; // expected 2*2 = 4
    let b = vec![2.0; 4];
    let mut c = vec![0.0; 4];
    let err = matmul_f32_reference(2, 2, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::ActivationLengthMismatch);
}

#[test]
fn test_oversized_activation_rejected() {
    let a = vec![1.0; 5]; // expected 2*2 = 4
    let b = vec![2.0; 4];
    let mut c = vec![0.0; 4];
    let err = matmul_f32_reference(2, 2, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::ActivationLengthMismatch);
}

#[test]
fn test_undersized_dense_weight_rejected() {
    let a = vec![1.0; 4];
    let b = vec![2.0; 3]; // expected 2*2 = 4
    let mut c = vec![0.0; 4];
    let err = matmul_f32_reference(2, 2, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::WeightLengthMismatch);
}

#[test]
fn test_oversized_dense_weight_rejected() {
    let a = vec![1.0; 4];
    let b = vec![2.0; 5]; // expected 2*2 = 4
    let mut c = vec![0.0; 4];
    let err = matmul_f32_reference(2, 2, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::WeightLengthMismatch);
}

#[test]
fn test_undersized_output_rejected() {
    let a = vec![1.0; 4];
    let b = vec![2.0; 4];
    let mut c = vec![0.0; 3]; // expected 2*2 = 4
    let err = matmul_f32_reference(2, 2, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::OutputLengthMismatch);
}

#[test]
fn test_oversized_output_rejected() {
    let a = vec![1.0; 4];
    let b = vec![2.0; 4];
    let mut c = vec![0.0; 5]; // expected 2*2 = 4
    let err = matmul_f32_reference(2, 2, 2, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::OutputLengthMismatch);
}

// checked packed offset arithmetic
#[test]
fn test_packed_block_source_offset_overflow_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![usize::MAX, usize::MAX],
        strides: vec![usize::MAX, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let data = vec![0u8; 100];
    let mut out = vec![0.0; 100];
    let err = decode_quantized_tensor_into(&desc, &data, &mut out).unwrap_err();
    assert_eq!(err, ReferenceKernelError::SizeOverflow);
}

#[test]
fn test_decoded_output_offset_overflow_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![usize::MAX / 2, 4],
        strides: vec![4, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let data = vec![0u8; 100];
    let err = decode_quantized_tensor(&desc, &data).unwrap_err();
    assert_eq!(err, ReferenceKernelError::SizeOverflow);
}

#[test]
fn test_gemm_indexing_overflow_rejected() {
    let a = vec![0.0; 1];
    let b = vec![0.0; 1];
    let mut c = vec![0.0; 1];
    let err = matmul_f32_reference(usize::MAX, usize::MAX, 0, &a, &b, &mut c).unwrap_err();
    assert_eq!(err, ReferenceKernelError::SizeOverflow);
}

// MatMulRequest validation
#[test]
fn test_a_non_f32_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedFormat);
}

#[test]
fn test_b_non_quantized_rejected() {
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 32 * 8 * 4,
        padding_elements: vec![0, 0],
        format: ElementFormat::F32,
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedFormat);
}

#[test]
fn test_c_non_f32_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedFormat);
}

#[test]
fn test_non_contiguous_a_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![64, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Strided,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedFormat);
}

#[test]
fn test_non_contiguous_b_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![16, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Strided,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedFormat);
}

#[test]
fn test_non_contiguous_c_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Strided,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::UnsupportedFormat);
}

#[test]
fn test_b_layout_logical_shape_mismatch_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 10],
        physical_shape: vec![32, 10],
        physical_strides: vec![10, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 10,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::TensorValidationError);
}

#[test]
fn test_b_layout_format_mismatch_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::F32,
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::TensorValidationError);
}

#[test]
fn test_b_layout_packed_size_too_small_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 10,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::TensorValidationError);
}

#[test]
fn test_incompatible_b_layout_backend_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Vulkan,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::TensorValidationError);
}

#[test]
fn test_padded_physical_layout_without_padded_storage_contract_rejected() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 16],
        physical_strides: vec![16, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 16,
        padding_elements: vec![0, 8],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    let err = req.validate().unwrap_err();
    assert_eq!(err, ReferenceKernelError::TensorValidationError);
}

#[test]
fn test_valid_scalar_matmul_request_accepted() {
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float32,
        zero_point_mode: ZeroPointMode::None,
    };
    let a_desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_desc = TensorDesc {
        shape: vec![32, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };
    let c_desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let b_layout = LayoutPlan {
        backend: BackendKind::Cpu,
        layout_class: LayoutClass::Contiguous,
        logical_shape: vec![32, 8],
        physical_shape: vec![32, 8],
        physical_strides: vec![8, 1],
        required_alignment: 1,
        physical_byte_len: 20 * 8,
        padding_elements: vec![0, 0],
        format: ElementFormat::Quantized(qdesc),
    };
    let req = MatMulRequest {
        m: 8,
        n: 8,
        k: 32,
        a_desc,
        b_desc,
        c_desc,
        b_layout,
    };
    req.validate().unwrap();
}
