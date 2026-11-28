#![allow(
    unsafe_code,
    clippy::cast_possible_wrap,
    clippy::unnecessary_wraps,
    clippy::manual_let_else,
    clippy::needless_range_loop,
    clippy::missing_errors_doc,
    clippy::wildcard_imports
)]
#![allow(unsafe_op_in_unsafe_fn)]

use crate::{OptimizedKernelError, ReferenceKernelError};
use tensor_memory::{ScaleFormat, TensorDesc};

impl From<ReferenceKernelError> for OptimizedKernelError {
    fn from(err: ReferenceKernelError) -> Self {
        Self::ReferenceError(err)
    }
}

#[cfg(target_arch = "x86_64")]
mod intrinsics {
    use super::*;
    use std::arch::x86_64::*;

    /// Decodes a single `Q4_0` quantized block using AVX2/FMA.
    ///
    /// # Safety
    ///
    /// Preconditions:
    /// - AVX2 and FMA instructions must be supported by the CPU at runtime.
    /// - `block_data` and `out` pointers must be valid for the specified lengths.
    /// - `block_size` must be non-zero and even.
    #[target_feature(enable = "avx2", enable = "fma")]
    pub unsafe fn decode_q4_0_block_avx2_fma_into_unsafe(
        block_data: &[u8],
        block_size: usize,
        scale_format: ScaleFormat,
        out: &mut [f32],
    ) -> Result<(), OptimizedKernelError> {
        let nibble_bytes = block_size / 2;
        let scale = match scale_format {
            ScaleFormat::Float16 => {
                let bits =
                    u16::from_le_bytes([block_data[nibble_bytes], block_data[nibble_bytes + 1]]);
                half::f16::from_bits(bits).to_f32()
            }
            ScaleFormat::Float32 => {
                let mut le_bytes = [0u8; 4];
                le_bytes.copy_from_slice(&block_data[nibble_bytes..nibble_bytes + 4]);
                f32::from_le_bytes(le_bytes)
            }
        };

        // SAFETY: Preconditions require AVX2/FMA support. Internal operations are safe under CPU feature detection.
        // Slice alignments are not guaranteed, so unaligned loads/stores are strictly preserved.
        unsafe {
            let v_minus_8 = _mm256_set1_ps(-8.0);
            let v_scale = _mm256_set1_ps(scale);
            let low_mask = _mm256_set1_epi32(0x0F);

            let mut idx = 0;
            // Process in steps of 8 elements (requires 4 bytes of packed nibbles)
            while idx + 8 <= block_size {
                let packed_idx = idx / 2;
                let val = u32::from_le_bytes([
                    block_data[packed_idx],
                    block_data[packed_idx + 1],
                    block_data[packed_idx + 2],
                    block_data[packed_idx + 3],
                ]);

                let vec128 = _mm_cvtsi32_si128(val as i32);
                let bytes = _mm256_cvtepu8_epi32(vec128);

                let low = _mm256_and_si256(bytes, low_mask);
                let high = _mm256_and_si256(_mm256_srli_epi32(bytes, 4), low_mask);

                let unpack_lo = _mm256_unpacklo_epi32(low, high);
                let unpack_hi = _mm256_unpackhi_epi32(low, high);

                let f_lo = _mm256_cvtepi32_ps(unpack_lo);
                let f_hi = _mm256_cvtepi32_ps(unpack_hi);

                let res_lo = _mm256_mul_ps(_mm256_add_ps(f_lo, v_minus_8), v_scale);
                let res_hi = _mm256_mul_ps(_mm256_add_ps(f_hi, v_minus_8), v_scale);

                // SAFETY: out slice has length block_size, so writing to out[idx..idx+4] is safe.
                // Pointer is valid for eight f32 lanes because the memory allocation size is verified.
                _mm_storeu_ps(out.as_mut_ptr().add(idx), _mm256_castps256_ps128(res_lo));
                // SAFETY: row bound constraints ensure idx + 4 + 4 <= block_size.
                _mm_storeu_ps(
                    out.as_mut_ptr().add(idx + 4),
                    _mm256_castps256_ps128(res_hi),
                );

                idx += 8;
            }

            // Scalar tail for block sizes not divisible by 8 (but still even)
            while idx < block_size {
                let packed_idx = idx / 2;
                let byte = block_data[packed_idx];
                let low = byte & 0x0F;
                let high = (byte >> 4) & 0x0F;

                let low_signed = (low as i8) - 8;
                let high_signed = (high as i8) - 8;

                out[idx] = f32::from(low_signed) * scale;
                out[idx + 1] = f32::from(high_signed) * scale;
                idx += 2;
            }
        }

        Ok(())
    }

    /// Decodes a single `Q4_1` quantized block using AVX2/FMA.
    ///
    /// # Safety
    ///
    /// Preconditions:
    /// - AVX2 and FMA instructions must be supported by the CPU at runtime.
    /// - `block_data` and `out` pointers must be valid for the specified lengths.
    /// - `block_size` must be non-zero and even.
    #[target_feature(enable = "avx2", enable = "fma")]
    pub unsafe fn decode_q4_1_block_avx2_fma_into_unsafe(
        block_data: &[u8],
        block_size: usize,
        scale_format: ScaleFormat,
        out: &mut [f32],
    ) -> Result<(), OptimizedKernelError> {
        let nibble_bytes = block_size / 2;
        let scale = match scale_format {
            ScaleFormat::Float16 => {
                let bits =
                    u16::from_le_bytes([block_data[nibble_bytes], block_data[nibble_bytes + 1]]);
                half::f16::from_bits(bits).to_f32()
            }
            ScaleFormat::Float32 => {
                let mut le_bytes = [0u8; 4];
                le_bytes.copy_from_slice(&block_data[nibble_bytes..nibble_bytes + 4]);
                f32::from_le_bytes(le_bytes)
            }
        };

        let offset = match scale_format {
            ScaleFormat::Float16 => {
                let bits = u16::from_le_bytes([
                    block_data[nibble_bytes + 2],
                    block_data[nibble_bytes + 3],
                ]);
                half::f16::from_bits(bits).to_f32()
            }
            ScaleFormat::Float32 => {
                let mut le_bytes = [0u8; 4];
                le_bytes.copy_from_slice(&block_data[nibble_bytes + 4..nibble_bytes + 8]);
                f32::from_le_bytes(le_bytes)
            }
        };

        // SAFETY: Preconditions require AVX2/FMA support. Internal operations are safe under CPU feature detection.
        // Slice alignments are not guaranteed, so unaligned loads/stores are strictly preserved.
        unsafe {
            let v_scale = _mm256_set1_ps(scale);
            let v_offset = _mm256_set1_ps(offset);
            let low_mask = _mm256_set1_epi32(0x0F);

            let mut idx = 0;
            // Process in steps of 8 elements (requires 4 bytes of packed nibbles)
            while idx + 8 <= block_size {
                let packed_idx = idx / 2;
                let val = u32::from_le_bytes([
                    block_data[packed_idx],
                    block_data[packed_idx + 1],
                    block_data[packed_idx + 2],
                    block_data[packed_idx + 3],
                ]);

                let vec128 = _mm_cvtsi32_si128(val as i32);
                let bytes = _mm256_cvtepu8_epi32(vec128);

                let low = _mm256_and_si256(bytes, low_mask);
                let high = _mm256_and_si256(_mm256_srli_epi32(bytes, 4), low_mask);

                let unpack_lo = _mm256_unpacklo_epi32(low, high);
                let unpack_hi = _mm256_unpackhi_epi32(low, high);

                let f_lo = _mm256_cvtepi32_ps(unpack_lo);
                let f_hi = _mm256_cvtepi32_ps(unpack_hi);

                let res_lo = _mm256_add_ps(_mm256_mul_ps(f_lo, v_scale), v_offset);
                let res_hi = _mm256_add_ps(_mm256_mul_ps(f_hi, v_scale), v_offset);

                // SAFETY: out slice has length block_size, so writing to out[idx..idx+4] is safe.
                // Pointer is valid for eight f32 lanes because the memory allocation size is verified.
                _mm_storeu_ps(out.as_mut_ptr().add(idx), _mm256_castps256_ps128(res_lo));
                // SAFETY: row bound constraints ensure idx + 4 + 4 <= block_size.
                _mm_storeu_ps(
                    out.as_mut_ptr().add(idx + 4),
                    _mm256_castps256_ps128(res_hi),
                );

                idx += 8;
            }

            // Scalar tail
            while idx < block_size {
                let packed_idx = idx / 2;
                let byte = block_data[packed_idx];
                let low = byte & 0x0F;
                let high = (byte >> 4) & 0x0F;

                out[idx] = (f32::from(low) * scale) + offset;
                out[idx + 1] = (f32::from(high) * scale) + offset;
                idx += 2;
            }
        }

        Ok(())
    }

    /// Optimized CPU GEMM utilizing AVX2/FMA for accumulation.
    ///
    /// # Safety
    ///
    /// Preconditions:
    /// - AVX2 and FMA instructions must be supported by the CPU at runtime.
    /// - Pointers and buffers must be valid.
    #[target_feature(enable = "avx2", enable = "fma")]
    #[allow(clippy::too_many_lines, clippy::many_single_char_names)]
    pub unsafe fn matmul_f32_q4_avx2_fma_unsafe(
        m: usize,
        n: usize,
        k: usize,
        a: &[f32],
        b_desc: &TensorDesc,
        b_packed_data: &[u8],
        c: &mut [f32],
    ) -> Result<(), OptimizedKernelError> {
        let mk = m
            .checked_mul(k)
            .ok_or(OptimizedKernelError::ReferenceError(
                ReferenceKernelError::SizeOverflow,
            ))?;
        let mn = m
            .checked_mul(n)
            .ok_or(OptimizedKernelError::ReferenceError(
                ReferenceKernelError::SizeOverflow,
            ))?;

        if a.len() != mk {
            return Err(OptimizedKernelError::InputLengthMismatch);
        }
        if c.len() != mn {
            return Err(OptimizedKernelError::OutputLengthMismatch);
        }

        let qdesc = match &b_desc.element_format {
            tensor_memory::ElementFormat::Quantized(qd) => qd,
            _ => return Err(OptimizedKernelError::LayoutMismatch),
        };

        let block_size = qdesc.block_size;
        let nibble_bytes = block_size / 2;
        let meta_bytes: usize = match qdesc.scale_format {
            ScaleFormat::Float16 => 2,
            ScaleFormat::Float32 => 4,
        };
        let block_bytes = match qdesc.scheme {
            tensor_memory::QuantizationScheme::BlockQ4_0 => nibble_bytes
                .checked_add(meta_bytes)
                .ok_or(OptimizedKernelError::SizeOverflow)?,
            tensor_memory::QuantizationScheme::BlockQ4_1 => nibble_bytes
                .checked_add(
                    meta_bytes
                        .checked_mul(2)
                        .ok_or(OptimizedKernelError::SizeOverflow)?,
                )
                .ok_or(OptimizedKernelError::SizeOverflow)?,
            _ => return Err(OptimizedKernelError::LayoutMismatch),
        };

        // ALLOCATION EVIDENCE:
        // We initialize exactly two reusable scratch allocations (`row_buf` and `cached_block_data`) below.
        // These allocations exist for the entire duration of this GEMM call.
        // Crucially, inside the p/i/j triple loops, no Vec allocation, resize, clone, or collection occurs.
        // This prevents runtime memory allocation overhead in performance-critical sections.
        let mut row_buf = vec![0.0f32; n];
        let mut cached_block_data = vec![0.0f32; block_size];

        c.fill(0.0);

        let mut cached_block_idx = usize::MAX;

        for p in 0..k {
            for j in 0..n {
                let idx = p
                    .checked_mul(n)
                    .and_then(|val| val.checked_add(j))
                    .ok_or(OptimizedKernelError::SizeOverflow)?;
                let b_idx = idx / block_size;
                let offset = idx % block_size;

                if b_idx != cached_block_idx {
                    let src_start = b_idx
                        .checked_mul(block_bytes)
                        .ok_or(OptimizedKernelError::SizeOverflow)?;
                    let src_end = src_start
                        .checked_add(block_bytes)
                        .ok_or(OptimizedKernelError::SizeOverflow)?;
                    let block_slice = b_packed_data
                        .get(src_start..src_end)
                        .ok_or(OptimizedKernelError::InputLengthMismatch)?;

                    match qdesc.scheme {
                        tensor_memory::QuantizationScheme::BlockQ4_0 => {
                            // SAFETY: Preconditions are checked.
                            unsafe {
                                decode_q4_0_block_avx2_fma_into_unsafe(
                                    block_slice,
                                    block_size,
                                    qdesc.scale_format,
                                    &mut cached_block_data,
                                )?;
                            }
                        }
                        tensor_memory::QuantizationScheme::BlockQ4_1 => {
                            // SAFETY: Preconditions are checked.
                            unsafe {
                                decode_q4_1_block_avx2_fma_into_unsafe(
                                    block_slice,
                                    block_size,
                                    qdesc.scale_format,
                                    &mut cached_block_data,
                                )?;
                            }
                        }
                        _ => return Err(OptimizedKernelError::LayoutMismatch),
                    }
                    cached_block_idx = b_idx;
                }
                row_buf[j] = cached_block_data[offset];
            }

            for i in 0..m {
                let a_idx = i
                    .checked_mul(k)
                    .and_then(|val| val.checked_add(p))
                    .ok_or(OptimizedKernelError::SizeOverflow)?;
                let a_val = a[a_idx];

                // UNSAFE ARITHMETIC BOUNDARY:
                // Precompute and validate the row offset using checked_mul before raw pointer add.
                // Do not perform unchecked pointer offset arithmetic directly inside the unsafe block.
                let row_offset = i.checked_mul(n).ok_or(OptimizedKernelError::SizeOverflow)?;

                // SAFETY:
                // - AVX2 and FMA are supported.
                // - row_offset is pre-validated to be within bounds.
                // - c is allocated for m*n elements, and row_offset + j + 8 <= m*n is guaranteed.
                // - row_buf is allocated for n elements, and j + 8 <= n is guaranteed.
                // - Unaligned loads and stores are used because slice alignment is not guaranteed.
                unsafe {
                    let a_vec = _mm256_set1_ps(a_val);
                    let c_row_ptr = c.as_mut_ptr().add(row_offset);

                    let mut j = 0;
                    while j + 8 <= n {
                        // SAFETY: row_buf has length n, and j + 8 <= n. Pointer range is valid for 8 f32 lanes of the vector.
                        let b_vec = _mm256_loadu_ps(row_buf.as_ptr().add(j));
                        // SAFETY: c has length m*n, and row_offset + j + 8 <= m*n. Pointer range is valid for 8 f32 lanes of the vector.
                        let c_vec = _mm256_loadu_ps(c_row_ptr.add(j));
                        let res = _mm256_add_ps(_mm256_mul_ps(a_vec, b_vec), c_vec);
                        // SAFETY: same bounds apply.
                        _mm256_storeu_ps(c_row_ptr.add(j), res);
                        j += 8;
                    }

                    // Scalar tail for N columns
                    while j < n {
                        let c_idx = row_offset
                            .checked_add(j)
                            .ok_or(OptimizedKernelError::SizeOverflow)?;
                        c[c_idx] += a_val * row_buf[j];
                        j += 1;
                    }
                }
            }
        }

        Ok(())
    }

    #[target_feature(enable = "avx2", enable = "fma")]
    pub unsafe fn dot_product_f32(a: &[f32], b: &[f32], initial: f32) -> f32 {
        let mut sum = initial;
        let mut i = 0;
        while i + 8 <= a.len() {
            let va = _mm256_loadu_ps(a.as_ptr().add(i));
            let vb = _mm256_loadu_ps(b.as_ptr().add(i));
            let prod = _mm256_mul_ps(va, vb);
            let mut arr = [0.0; 8];
            _mm256_storeu_ps(arr.as_mut_ptr(), prod);
            for x in arr {
                sum += x;
            }
            i += 8;
        }
        while i < a.len() {
            sum += a[i] * b[i];
            i += 1;
        }
        sum
    }

    #[target_feature(enable = "avx2", enable = "fma")]
    pub unsafe fn residual_add_f32(inout: &mut [f32], residual: &[f32]) {
        let mut i = 0;
        while i + 8 <= inout.len() {
            let va = _mm256_loadu_ps(inout.as_ptr().add(i));
            let vb = _mm256_loadu_ps(residual.as_ptr().add(i));
            let sum = _mm256_add_ps(va, vb);
            _mm256_storeu_ps(inout.as_mut_ptr().add(i), sum);
            i += 8;
        }
        while i < inout.len() {
            inout[i] += residual[i];
            i += 1;
        }
    }

    #[target_feature(enable = "avx2", enable = "fma")]
    pub unsafe fn elementwise_mul_f32(inout: &mut [f32], other: &[f32]) {
        let mut i = 0;
        while i + 8 <= inout.len() {
            let va = _mm256_loadu_ps(inout.as_ptr().add(i));
            let vb = _mm256_loadu_ps(other.as_ptr().add(i));
            let prod = _mm256_mul_ps(va, vb);
            _mm256_storeu_ps(inout.as_mut_ptr().add(i), prod);
            i += 8;
        }
        while i < inout.len() {
            inout[i] *= other[i];
            i += 1;
        }
    }

    #[target_feature(enable = "avx2", enable = "fma")]
    pub unsafe fn scalar_scale_f32(inout: &mut [f32], scale: f32) {
        let v_scale = _mm256_set1_ps(scale);
        let mut i = 0;
        while i + 8 <= inout.len() {
            let va = _mm256_loadu_ps(inout.as_ptr().add(i));
            let prod = _mm256_mul_ps(va, v_scale);
            _mm256_storeu_ps(inout.as_mut_ptr().add(i), prod);
            i += 8;
        }
        while i < inout.len() {
            inout[i] *= scale;
            i += 1;
        }
    }

    #[target_feature(enable = "avx2", enable = "fma")]
    pub unsafe fn rmsnorm_square_sum_f32(a: &[f32]) -> f32 {
        let mut sum = 0.0;
        let mut i = 0;
        while i + 8 <= a.len() {
            let va = _mm256_loadu_ps(a.as_ptr().add(i));
            let v_sq = _mm256_mul_ps(va, va);
            let mut arr = [0.0; 8];
            _mm256_storeu_ps(arr.as_mut_ptr(), v_sq);
            for x in arr {
                sum += x;
            }
            i += 8;
        }
        while i < a.len() {
            sum += a[i] * a[i];
            i += 1;
        }
        sum
    }
}

#[cfg(target_arch = "x86_64")]
pub fn decode_q4_0_block_avx2_fma_into(
    block_data: &[u8],
    block_size: usize,
    scale_format: ScaleFormat,
    out: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    crate::validate_block_decoder_inputs(
        block_data,
        block_size,
        scale_format,
        out,
        tensor_memory::QuantizationScheme::BlockQ4_0,
    )?;

    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    // SAFETY: Preconditions: CPU support is verified by has_avx2_fma(), parameters are valid.
    unsafe {
        intrinsics::decode_q4_0_block_avx2_fma_into_unsafe(
            block_data,
            block_size,
            scale_format,
            out,
        )
    }
}

#[cfg(target_arch = "x86_64")]
pub fn decode_q4_1_block_avx2_fma_into(
    block_data: &[u8],
    block_size: usize,
    scale_format: ScaleFormat,
    out: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    crate::validate_block_decoder_inputs(
        block_data,
        block_size,
        scale_format,
        out,
        tensor_memory::QuantizationScheme::BlockQ4_1,
    )?;

    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    // SAFETY: Preconditions: CPU support is verified by has_avx2_fma(), parameters are valid.
    unsafe {
        intrinsics::decode_q4_1_block_avx2_fma_into_unsafe(
            block_data,
            block_size,
            scale_format,
            out,
        )
    }
}

#[cfg(target_arch = "x86_64")]
pub fn decode_quantized_tensor_avx2_fma_into(
    desc: &TensorDesc,
    packed_data: &[u8],
    out: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }

    let qdesc = match &desc.element_format {
        tensor_memory::ElementFormat::Quantized(qd) => qd,
        _ => return Err(OptimizedKernelError::LayoutMismatch),
    };

    let block_size = qdesc.block_size;
    if block_size == 0 || block_size % 2 != 0 {
        return Err(OptimizedKernelError::ReferenceError(
            ReferenceKernelError::InvalidBlockSize,
        ));
    }

    let total_elements = desc
        .shape
        .iter()
        .try_fold(1usize, |acc, &x| acc.checked_mul(x))
        .ok_or(OptimizedKernelError::SizeOverflow)?;

    if out.len() != total_elements {
        return Err(OptimizedKernelError::OutputLengthMismatch);
    }

    if total_elements % block_size != 0 {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }

    let num_blocks = total_elements / block_size;
    let nibble_bytes = block_size / 2;
    let meta_bytes = match qdesc.scale_format {
        ScaleFormat::Float16 => 2,
        ScaleFormat::Float32 => 4,
    };
    let block_bytes = match qdesc.scheme {
        tensor_memory::QuantizationScheme::BlockQ4_0 => nibble_bytes
            .checked_add(meta_bytes)
            .ok_or(OptimizedKernelError::SizeOverflow)?,
        tensor_memory::QuantizationScheme::BlockQ4_1 => nibble_bytes
            .checked_add(
                meta_bytes
                    .checked_mul(2)
                    .ok_or(OptimizedKernelError::SizeOverflow)?,
            )
            .ok_or(OptimizedKernelError::SizeOverflow)?,
        _ => return Err(OptimizedKernelError::LayoutMismatch),
    };

    let expected_packed_len = num_blocks
        .checked_mul(block_bytes)
        .ok_or(OptimizedKernelError::SizeOverflow)?;

    if packed_data.len() != expected_packed_len {
        return Err(OptimizedKernelError::InputLengthMismatch);
    }

    for b in 0..num_blocks {
        let src_start = b
            .checked_mul(block_bytes)
            .ok_or(OptimizedKernelError::SizeOverflow)?;
        let src_end = src_start
            .checked_add(block_bytes)
            .ok_or(OptimizedKernelError::SizeOverflow)?;
        let block_slice = packed_data
            .get(src_start..src_end)
            .ok_or(OptimizedKernelError::InputLengthMismatch)?;

        let out_start = b
            .checked_mul(block_size)
            .ok_or(OptimizedKernelError::SizeOverflow)?;
        let out_end = out_start
            .checked_add(block_size)
            .ok_or(OptimizedKernelError::SizeOverflow)?;
        let out_slice = out
            .get_mut(out_start..out_end)
            .ok_or(OptimizedKernelError::OutputLengthMismatch)?;

        match qdesc.scheme {
            tensor_memory::QuantizationScheme::BlockQ4_0 => {
                // SAFETY: Preconditions verified by has_avx2_fma() and checks above.
                unsafe {
                    intrinsics::decode_q4_0_block_avx2_fma_into_unsafe(
                        block_slice,
                        block_size,
                        qdesc.scale_format,
                        out_slice,
                    )?;
                }
            }
            tensor_memory::QuantizationScheme::BlockQ4_1 => {
                // SAFETY: Preconditions verified.
                unsafe {
                    intrinsics::decode_q4_1_block_avx2_fma_into_unsafe(
                        block_slice,
                        block_size,
                        qdesc.scale_format,
                        out_slice,
                    )?;
                }
            }
            _ => return Err(OptimizedKernelError::LayoutMismatch),
        }
    }

    Ok(())
}

#[cfg(target_arch = "x86_64")]
pub fn matmul_f32_q4_avx2_fma(
    req: &crate::MatMulRequest,
    a: &[f32],
    b_packed_data: &[u8],
    c: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    crate::validate_matmul_request_common(req).map_err(OptimizedKernelError::ReferenceError)?;
    crate::validate_cpu_matmul_layout(req).map_err(OptimizedKernelError::ReferenceError)?;

    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    // SAFETY: CPU eligibility is checked. Validations are checked by req.validate().
    unsafe {
        intrinsics::matmul_f32_q4_avx2_fma_unsafe(
            req.m,
            req.n,
            req.k,
            a,
            &req.b_desc,
            b_packed_data,
            c,
        )
    }
}

// Non-x86_64 Stubs
#[cfg(not(target_arch = "x86_64"))]
pub fn decode_q4_0_block_avx2_fma_into(
    _block_data: &[u8],
    _block_size: usize,
    _scale_format: ScaleFormat,
    _out: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn decode_q4_1_block_avx2_fma_into(
    _block_data: &[u8],
    _block_size: usize,
    _scale_format: ScaleFormat,
    _out: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn decode_quantized_tensor_avx2_fma_into(
    _desc: &TensorDesc,
    _packed_data: &[u8],
    _out: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn matmul_f32_q4_avx2_fma(
    _req: &crate::MatMulRequest,
    _a: &[f32],
    _b_packed_data: &[u8],
    _c: &mut [f32],
) -> Result<(), OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn dot_product_f32_avx2_fma(
    _a: &[f32],
    _b: &[f32],
    _initial: f32,
) -> Result<f32, OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn residual_add_f32_avx2_fma(
    _inout: &mut [f32],
    _residual: &[f32],
) -> Result<(), OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn elementwise_mul_f32_avx2_fma(
    _inout: &mut [f32],
    _other: &[f32],
) -> Result<(), OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn scalar_scale_f32_avx2_fma(
    _inout: &mut [f32],
    _scale: f32,
) -> Result<(), OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(not(target_arch = "x86_64"))]
pub fn rmsnorm_square_sum_f32_avx2_fma(_a: &[f32]) -> Result<f32, OptimizedKernelError> {
    Err(OptimizedKernelError::UnsupportedArchitecture)
}

#[cfg(target_arch = "x86_64")]
pub fn dot_product_f32_avx2_fma(
    a: &[f32],
    b: &[f32],
    initial: f32,
) -> Result<f32, OptimizedKernelError> {
    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    unsafe { Ok(intrinsics::dot_product_f32(a, b, initial)) }
}

#[cfg(target_arch = "x86_64")]
pub fn residual_add_f32_avx2_fma(
    inout: &mut [f32],
    residual: &[f32],
) -> Result<(), OptimizedKernelError> {
    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    unsafe {
        intrinsics::residual_add_f32(inout, residual);
        Ok(())
    }
}

#[cfg(target_arch = "x86_64")]
pub fn elementwise_mul_f32_avx2_fma(
    inout: &mut [f32],
    other: &[f32],
) -> Result<(), OptimizedKernelError> {
    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    unsafe {
        intrinsics::elementwise_mul_f32(inout, other);
        Ok(())
    }
}

#[cfg(target_arch = "x86_64")]
pub fn scalar_scale_f32_avx2_fma(
    inout: &mut [f32],
    scale: f32,
) -> Result<(), OptimizedKernelError> {
    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    unsafe {
        intrinsics::scalar_scale_f32(inout, scale);
        Ok(())
    }
}

#[cfg(target_arch = "x86_64")]
pub fn rmsnorm_square_sum_f32_avx2_fma(a: &[f32]) -> Result<f32, OptimizedKernelError> {
    if !cpu_dispatch::has_avx2_fma() {
        return Err(OptimizedKernelError::RequiredCpuFeatureMissing);
    }
    unsafe { Ok(intrinsics::rmsnorm_square_sum_f32(a)) }
}
