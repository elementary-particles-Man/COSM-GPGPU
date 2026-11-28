#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CooperativeMatrixProperty {
    pub m_size: u32,
    pub n_size: u32,
    pub k_size: u32,
    pub a_type: i32,
    pub b_type: i32,
    pub c_type: i32,
    pub result_type: i32,
    pub scope: i32,
    pub saturating_accumulation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VulkanCooperativeMatrixCapabilities {
    pub feature_enabled: bool,
    pub properties: Vec<CooperativeMatrixProperty>,
    pub float16_supported: bool,
    pub int8_supported: bool,
    pub storage_buffer_alignment: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CooperativeMatrixPipelineState {
    pub is_ready: bool,
    pub selected_property: Option<CooperativeMatrixProperty>,
    pub verified_capabilities: VulkanCooperativeMatrixCapabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanCooperativeMatrixError {
    FeatureUnavailable,
    NoCompatibleProperty,
    UnsupportedScope,
    UnsupportedOperandType,
    UnsupportedAccumulatorType,
    PipelineCreationFailed,
    PipelinePropertyMismatch,
    CommandRecordingFailed,
    QueueSubmissionFailed,
    FenceWaitFailed,
    InputLengthMismatch,
    OutputLengthMismatch,
    SizeOverflow,
    Float16Unsupported,
    Int8Unsupported,
    MissingCooperativeInstructions,
}

/// Inspects compiled SPIR-V bytes to verify that real cooperative matrix instructions
/// (Load, `MulAdd`, Store) are emitted by the shader.
///
/// # Errors
/// Returns `VulkanCooperativeMatrixError::MissingCooperativeInstructions` if the SPIR-V
/// bytecode does not contain cooperative matrix instructions.
pub fn verify_cooperative_matrix_spirv(
    spirv_bytes: &[u8],
) -> Result<(), VulkanCooperativeMatrixError> {
    if spirv_bytes.len() < 20 || spirv_bytes.len() % 4 != 0 {
        return Err(VulkanCooperativeMatrixError::MissingCooperativeInstructions);
    }

    let mut words = Vec::with_capacity(spirv_bytes.len() / 4);
    for chunk in spirv_bytes.chunks_exact(4) {
        words.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }

    // Check SPIR-V Magic Number
    if words[0] != 0x0723_0203 {
        return Err(VulkanCooperativeMatrixError::MissingCooperativeInstructions);
    }

    let mut has_load = false;
    let mut has_mul_add = false;
    let mut has_store = false;

    let mut idx = 5;
    while idx < words.len() {
        let word = words[idx];
        let length = (word >> 16) as usize;
        let opcode = word & 0xFFFF;

        if length == 0 || idx + length > words.len() {
            break;
        }

        match opcode {
            4457 | 5357 => has_load = true,
            4459 | 5359 => has_mul_add = true,
            4458 | 5358 => has_store = true,
            _ => {}
        }

        idx += length;
    }

    if has_load && has_mul_add && has_store {
        Ok(())
    } else {
        Err(VulkanCooperativeMatrixError::MissingCooperativeInstructions)
    }
}
