//! Independent CPU native ASM execution module (`x86_64` / `aarch64`).

use cosm_gpgpu_core::native_dispatch::{
    CpuIsa, HardwareEnvironment, NativeDispatchResult, NativeIoBatch, NativeModuleDescriptor,
    NativeModuleRegistry, NativeTarget,
};
use cosm_gpgpu_core::RuntimeError;

/// Execute XOR-fold in native x86_64 inline ASM (physical proof of direct ASM execution).
#[cfg(target_arch = "x86_64")]
#[inline(never)]
pub unsafe fn native_asm_xor_64(dst: *mut u64, src: *const u64, words: usize) {
    let mut i = 0usize;
    while i < words {
        let val: u64;
        unsafe {
            core::arch::asm!(
                "mov {tmp}, [{src} + {idx}*8]",
                "xor [{dst} + {idx}*8], {tmp}",
                src = in(reg) src,
                dst = in(reg) dst,
                idx = in(reg) i,
                tmp = out(reg) val,
                options(nostack)
            );
        }
        let _ = val;
        i += 1;
    }
}

/// Execute XOR-fold over validated, aligned, non-zero-free `u64` buffers.
///
/// # Safety
/// - `batch.input_ptr` must be valid for reads of `batch.len_bytes` bytes.
/// - `batch.output_ptr` must be valid for writes of `batch.len_bytes` bytes and
///   must not partially overlap `batch.input_ptr` (exact aliasing or disjoint).
pub unsafe fn execute_cpu_native(batch: &NativeIoBatch) -> Result<NativeDispatchResult, RuntimeError> {
    if batch.input_ptr.is_null() || batch.output_ptr.is_null() {
        return Err(RuntimeError::MissingPipeline);
    }
    let expected_len = (batch.record_count as usize)
        .checked_mul(batch.unit_bytes as usize)
        .ok_or(RuntimeError::MissingPipeline)?;
    if expected_len != batch.len_bytes || batch.len_bytes % 8 != 0 {
        return Err(RuntimeError::MissingPipeline);
    }
    if !(batch.input_ptr as usize).is_multiple_of(core::mem::align_of::<u64>())
        || !(batch.output_ptr as usize).is_multiple_of(core::mem::align_of::<u64>())
    {
        return Err(RuntimeError::MissingPipeline);
    }
    #[cfg(target_arch = "x86_64")]
    {
        unsafe {
            let words = batch.len_bytes / 8;
            native_asm_xor_64(batch.output_ptr as *mut u64, batch.input_ptr as *const u64, words);
        }
        Ok(NativeDispatchResult {
            target: NativeTarget::CpuX86_64Asm,
            device_index: 0,
            records_processed: batch.record_count,
        })
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        Err(RuntimeError::MissingPipeline)
    }
}

/// Safe validated wrapper over `execute_cpu_native` for initialized `u64` slices.
pub fn execute_cpu_native_slices(
    input: &[u64],
    output: &mut [u64],
    unit_bytes: u32,
    record_count: u32,
) -> Result<NativeDispatchResult, RuntimeError> {
    if input.len() != output.len() {
        return Err(RuntimeError::MissingPipeline);
    }
    let len_bytes = input
        .len()
        .checked_mul(core::mem::size_of::<u64>())
        .ok_or(RuntimeError::MissingPipeline)?;
    let batch = NativeIoBatch {
        unit_bytes,
        record_count,
        direction: 0,
        input_ptr: input.as_ptr() as *const u8,
        output_ptr: output.as_mut_ptr() as *mut u8,
        len_bytes,
    };
    // SAFETY: `input` and `output` are live, aligned, initialized, disjoint `u64` slices
    // of identical byte length `len_bytes`.
    unsafe { execute_cpu_native(&batch) }
}

/// Register the CPU native module only if an executable backend is implemented
/// for the host CPU ISA (unimplemented `aarch64` registration is rejected).
pub fn register_if_supported(registry: &mut NativeModuleRegistry, env: &HardwareEnvironment) -> bool {
    match env.cpu {
        #[cfg(target_arch = "x86_64")]
        CpuIsa::X86_64 { .. } => {
            registry.register(NativeModuleDescriptor {
                target: NativeTarget::CpuX86_64Asm,
                name: "cosm-gpgpu-cpu-x86_64",
                device_index: 0,
                compute_units: 1,
                execute_fn: execute_cpu_native,
            });
            true
        }
        #[cfg(not(target_arch = "x86_64"))]
        CpuIsa::X86_64 { .. } => false,
        CpuIsa::Aarch64 { .. } => false,
        CpuIsa::Other => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_and_executes_native_cpu_asm() {
        let env = HardwareEnvironment::detect();
        let mut reg = NativeModuleRegistry::new();
        assert!(register_if_supported(&mut reg, &env));
        let target = match env.cpu {
            CpuIsa::X86_64 { .. } => NativeTarget::CpuX86_64Asm,
            CpuIsa::Aarch64 { .. } => NativeTarget::CpuArm64Asm,
            CpuIsa::Other => panic!("unsupported CPU ISA in test"),
        };
        let desc = reg.resolve_explicit(target).unwrap();
        let input = [0x1122_3344_5566_7788u64; 4];
        let mut output = [0xFFFF_FFFF_FFFF_FFFFu64; 4];
        let batch = NativeIoBatch {
            unit_bytes: 32,
            record_count: 1,
            direction: 0,
            input_ptr: input.as_ptr() as *const u8,
            output_ptr: output.as_mut_ptr() as *mut u8,
            len_bytes: 32,
        };
        #[cfg(target_arch = "x86_64")]
        {
            let res = unsafe { (desc.execute_fn)(&batch) }.unwrap();
            assert_eq!(res.records_processed, 1);
            assert_eq!(res.target, NativeTarget::CpuX86_64Asm);
            assert_eq!(output, [0x1122_3344_5566_7788u64 ^ 0xFFFF_FFFF_FFFF_FFFFu64; 4]);
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            assert!(matches!(unsafe { (desc.execute_fn)(&batch) }, Err(RuntimeError::MissingPipeline)));
        }
    }

    #[test]
    fn rejects_misaligned_and_mismatched_batches() {
        let buf = [0u8; 40];
        let mut out = [0u8; 40];
        let misaligned = NativeIoBatch {
            unit_bytes: 32,
            record_count: 1,
            direction: 0,
            input_ptr: unsafe { buf.as_ptr().add(1) },
            output_ptr: out.as_mut_ptr(),
            len_bytes: 32,
        };
        assert!(unsafe { execute_cpu_native(&misaligned) }.is_err());

        let tail_bytes = NativeIoBatch {
            unit_bytes: 36,
            record_count: 1,
            direction: 0,
            input_ptr: buf.as_ptr(),
            output_ptr: out.as_mut_ptr(),
            len_bytes: 36,
        };
        assert!(unsafe { execute_cpu_native(&tail_bytes) }.is_err());

        let mismatch_len = NativeIoBatch {
            unit_bytes: 16,
            record_count: 1,
            direction: 0,
            input_ptr: buf.as_ptr(),
            output_ptr: out.as_mut_ptr(),
            len_bytes: 32,
        };
        assert!(unsafe { execute_cpu_native(&mismatch_len) }.is_err());
    }

    #[test]
    fn safe_slice_wrapper_matches_xor_reference() {
        let input = [0x1122_3344_5566_7788u64; 4];
        let mut output = [0x0F0F_F0F0_AAAA_5555u64; 4];
        #[cfg(target_arch = "x86_64")]
        {
            let res = execute_cpu_native_slices(&input, &mut output, 32, 1).unwrap();
            assert_eq!(res.records_processed, 1);
            assert_eq!(output, [0x1122_3344_5566_7788u64 ^ 0x0F0F_F0F0_AAAA_5555u64; 4]);
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            assert!(execute_cpu_native_slices(&input, &mut output, 32, 1).is_err());
        }
    }
}
