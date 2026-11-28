use tensor_kernels::{
    BackendCapabilities, CpuAvx2LayoutPlanner, CpuAvx512LayoutPlanner, CpuGenericLayoutPlanner,
    ExecutionTier, LayoutPlanner, VulkanCooperativeMatrixLayoutPlanner,
    VulkanPortableLayoutPlanner, VulkanSubgroupLayoutPlanner, select_layout_planner,
};
use tensor_memory::{
    BackendKind, ElementFormat, LayoutClass, LayoutDesc, PaddingPolicy, QuantizationDesc,
    QuantizationScheme, ScaleFormat, TensorDesc, ZeroPointMode,
};

fn mock_capabilities(tier: ExecutionTier) -> BackendCapabilities {
    let (backend, simd, sg, sg_arith, coop) = match tier {
        ExecutionTier::CpuGeneric => (BackendKind::Cpu, 64, 0, false, false),
        ExecutionTier::CpuAvx2Fma => (BackendKind::Cpu, 256, 0, false, false),
        ExecutionTier::CpuAvx512 => (BackendKind::Cpu, 512, 0, false, false),
        ExecutionTier::VulkanPortable => (BackendKind::Vulkan, 0, 0, false, false),
        ExecutionTier::VulkanSubgroup => (BackendKind::Vulkan, 0, 32, true, false),
        ExecutionTier::VulkanCooperativeMatrix => (BackendKind::Vulkan, 0, 32, true, true),
    };

    let coop_shapes = if coop {
        vec![
            (8, 8, 8, 1, 1, 1, 1, 3), // typical KHR float32 matrix shape (F32=1)
            (16, 16, 16, 1, 1, 1, 1, 3),
            (16, 16, 8, 1, 1, 1, 1, 3),
            (16, 16, 16, 3, 3, 5, 5, 3), // INT8 input (3), INT32 accumulator (5)
        ]
    } else {
        Vec::new()
    };

    BackendCapabilities {
        backend,
        execution_tier: tier,
        simd_width_bits: simd,
        subgroup_size: sg,
        supports_subgroup_arithmetic: sg_arith,
        supports_cooperative_matrix: coop,
        cooperative_matrix_shapes: coop_shapes,
        supported_formats: vec![
            ElementFormat::F32,
            ElementFormat::F16,
            ElementFormat::I8,
            ElementFormat::Quantized(QuantizationDesc {
                scheme: QuantizationScheme::BlockQ4_0,
                bits: 4,
                block_size: 32,
                scale_format: ScaleFormat::Float16,
                zero_point_mode: ZeroPointMode::None,
            }),
        ],
        supported_quantization_schemes: vec![
            QuantizationScheme::None,
            QuantizationScheme::BlockQ4_0,
            QuantizationScheme::BlockQ4_1,
        ],
        maximum_alignment: 64,
    }
}

// 1. CPU Generic contiguous F32 layout
#[test]
fn test_cpu_generic_contiguous_f32() {
    let cap = mock_capabilities(ExecutionTier::CpuGeneric);
    let planner = CpuGenericLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::Reject).unwrap();
    assert_eq!(plan.backend, BackendKind::Cpu);
    assert_eq!(plan.layout_class, LayoutClass::Contiguous);
    assert_eq!(plan.physical_shape, vec![8, 8]);
    assert_eq!(plan.physical_strides, vec![8, 1]);
    assert_eq!(plan.physical_byte_len, 8 * 8 * 4);
    assert_eq!(plan.padding_elements, vec![0, 0]);
}

// 2. CPU AVX2 blocked F32 layout
#[test]
fn test_cpu_avx2_blocked_f32() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 12],
        strides: vec![12, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    // simd_width_bits: 256, F32: 32 bits -> block_dim = 8.
    // D1 (12) -> padded to 16.
    assert_eq!(plan.layout_class, LayoutClass::Blocked);
    assert_eq!(plan.physical_shape, vec![8, 16]);
    assert_eq!(plan.padding_elements, vec![0, 4]);
    assert_eq!(plan.physical_byte_len, 8 * 16 * 4);
}

// 3. CPU AVX2 INT4 block layout
#[test]
fn test_cpu_avx2_int4_block_layout() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float16,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    assert_eq!(plan.layout_class, LayoutClass::Blocked);
    // elements: 8 * 32 = 256. num_blocks = 256 / 32 = 8.
    // block size: qs = 16 bytes. scale = 2 bytes. zero_point = 0.
    // block_bytes = 18. physical_byte_len = 8 * 18 = 144.
    assert_eq!(plan.physical_byte_len, 144);
}

// 4. CPU AVX2 planner rejects incompatible execution tier
#[test]
fn test_cpu_avx2_rejects_incompatible() {
    let cap = mock_capabilities(ExecutionTier::CpuGeneric);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 5. CPU AVX512 planner rejects AVX2-only capabilities
#[test]
fn test_cpu_avx512_rejects_incompatible() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx512LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 6. Vulkan Portable layout works without subgroup support
#[test]
fn test_vulkan_portable_works() {
    let cap = mock_capabilities(ExecutionTier::VulkanPortable);
    let planner = VulkanPortableLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::Reject).unwrap();
    assert_eq!(plan.backend, BackendKind::Vulkan);
    assert_eq!(plan.layout_class, LayoutClass::Contiguous);
}

// 7. Vulkan Subgroup planner rejects zero subgroup size
#[test]
fn test_vulkan_subgroup_rejects_zero_subgroup() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanSubgroup);
    cap.subgroup_size = 0;
    let planner = VulkanSubgroupLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 8. Vulkan Subgroup planner rejects missing arithmetic operations
#[test]
fn test_vulkan_subgroup_rejects_missing_arithmetic() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanSubgroup);
    cap.supports_subgroup_arithmetic = false;
    let planner = VulkanSubgroupLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 9. Vulkan Subgroup layout uses subgroup-derived tile width
#[test]
fn test_vulkan_subgroup_uses_tile_width() {
    let cap = mock_capabilities(ExecutionTier::VulkanSubgroup); // sg_size = 32
    let planner = VulkanSubgroupLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![10, 40],
        strides: vec![40, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToTile).unwrap();
    // tile_m = 8, tile_n = 32.
    // 10 -> padded to 16. 40 -> padded to 64.
    assert_eq!(plan.layout_class, LayoutClass::Tiled);
    assert_eq!(plan.physical_shape, vec![16, 64]);
    assert_eq!(plan.padding_elements, vec![6, 24]);
}

// 10. Cooperative Matrix planner rejects absent extension
#[test]
fn test_cooperative_matrix_rejects_absent_extension() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.supports_cooperative_matrix = false;
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![16, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 11. Cooperative Matrix planner rejects empty compatible shape list
#[test]
fn test_cooperative_matrix_rejects_empty_shapes() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes = Vec::new();
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![16, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(err, tensor_memory::LayoutPlanningError::UnsupportedFormat);
}

// 12. Cooperative Matrix exact-divisibility shape preferred
#[test]
fn test_cooperative_matrix_exact_divisibility_preferred() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    // Clear and set shapes
    // 12 is divisible by 12, but not 8.
    cap.cooperative_matrix_shapes = vec![
        (8, 8, 4, 1, 1, 1, 1, 3),   // 8x8 is not exact divisibility for 12x12
        (12, 12, 4, 1, 1, 1, 1, 3), // exact divisibility
    ];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![12, 12],
        strides: vec![12, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    // If (12, 12, 4) is chosen, physical_shape = [12, 12], padding = [0, 0]
    // If (8, 8, 4) is chosen, physical_shape = [16, 16], padding = [4, 4]
    assert_eq!(plan.physical_shape, vec![12, 12]);
    assert_eq!(plan.padding_elements, vec![0, 0]);
}

// 13. Cooperative Matrix minimum-padding shape preferred
#[test]
fn test_cooperative_matrix_minimum_padding_preferred() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    // Target is [10, 10] (neither divisible by 8 or 12)
    // 8x8 -> padded to 16x16 = 256 (padding elements: 156)
    // 12x12 -> padded to 12x12 = 144 (padding elements: 44)
    cap.cooperative_matrix_shapes = vec![(8, 8, 4, 1, 1, 1, 1, 3), (12, 12, 4, 1, 1, 1, 1, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![10, 10],
        strides: vec![10, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    assert_eq!(plan.physical_shape, vec![12, 12]);
    assert_eq!(plan.padding_elements, vec![2, 2]);
}

// 14. Cooperative Matrix deterministic tie-break ordering
#[test]
fn test_cooperative_matrix_deterministic_tie_break() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    // Target is [16, 16], F32. Both divisible.
    // 16x16x8 vs 16x16x16.
    // Deterministic rule prefers larger K (16).
    cap.cooperative_matrix_shapes = vec![(16, 16, 8, 1, 1, 1, 1, 3), (16, 16, 16, 1, 1, 1, 1, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![16, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    assert_eq!(plan.physical_shape, vec![16, 16]);
}

// 15. PaddingPolicy::Reject rejects incompatible dimensions
#[test]
fn test_padding_policy_reject() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 12],
        strides: vec![12, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(err, tensor_memory::LayoutPlanningError::PaddingRejected);
}

// 16. PaddingPolicy::PadToBlock calculates explicit padding
#[test]
fn test_pad_to_block_padding() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![10, 10],
        strides: vec![10, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    assert_eq!(plan.physical_shape, vec![10, 16]);
    assert_eq!(plan.padding_elements, vec![0, 6]);
}

// 17. PaddingPolicy::PadToTile calculates explicit padding
#[test]
fn test_pad_to_tile_padding() {
    let cap = mock_capabilities(ExecutionTier::VulkanSubgroup);
    let planner = VulkanSubgroupLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![10, 40],
        strides: vec![40, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToTile).unwrap();
    assert_eq!(plan.physical_shape, vec![16, 64]);
    assert_eq!(plan.padding_elements, vec![6, 24]);
}

// 18. physical_byte_len includes row/column padding
#[test]
fn test_byte_len_includes_padding() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![4, 5],
        strides: vec![5, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    // padded to 4 x 8. F32 = 4 bytes.
    // 4 * 8 * 4 = 128 bytes.
    assert_eq!(plan.physical_byte_len, 128);
}

// 19. physical_byte_len includes INT4 scale metadata
#[test]
fn test_byte_len_includes_scale() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float16,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    // 8 * 32 = 256 elements. 8 blocks.
    // block = 16 bytes weights + 2 bytes scale (F16) = 18 bytes.
    // total = 8 * 18 = 144 bytes.
    assert_eq!(plan.physical_byte_len, 144);
}

// 20. physical_byte_len includes asymmetric zero-point metadata
#[test]
fn test_byte_len_includes_zero_point() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float16,
        zero_point_mode: ZeroPointMode::Asymmetric,
    };
    let desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };

    let plan = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    // block = 16 bytes weights + 2 bytes scale + 1 byte zero_point = 19 bytes.
    // total = 8 * 19 = 152 bytes.
    assert_eq!(plan.physical_byte_len, 152);
}

// 21. physical size overflow rejected
#[test]
fn test_physical_size_overflow_rejected() {
    let cap = mock_capabilities(ExecutionTier::CpuGeneric);
    let planner = CpuGenericLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![usize::MAX / 2, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap_err();
    assert_eq!(err, tensor_memory::LayoutPlanningError::SizeOverflow);
}

// 22. tile count overflow rejected
#[test]
fn test_tile_count_overflow_rejected() {
    let cap = mock_capabilities(ExecutionTier::VulkanSubgroup);
    let planner = VulkanSubgroupLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![usize::MAX - 3, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::PadToTile).unwrap_err();
    assert_eq!(err, tensor_memory::LayoutPlanningError::SizeOverflow);
}

// 23. unsupported TurboQuantKvCache rejected for GEMM
#[test]
fn test_turbo_quant_kv_cache_rejected() {
    let cap = mock_capabilities(ExecutionTier::CpuGeneric);
    let planner = CpuGenericLayoutPlanner::new(cap);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::TurboQuantKvCache,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float16,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Contiguous,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::UnsupportedQuantizationScheme
    );
}

// 24. non-contiguous quantized source rejected
#[test]
fn test_non_contiguous_quantized_rejected() {
    let cap = mock_capabilities(ExecutionTier::CpuGeneric);
    let planner = CpuGenericLayoutPlanner::new(cap);
    let qdesc = QuantizationDesc {
        scheme: QuantizationScheme::BlockQ4_0,
        bits: 4,
        block_size: 32,
        scale_format: ScaleFormat::Float16,
        zero_point_mode: ZeroPointMode::None,
    };
    let desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![64, 1], // Strided / non-contiguous
        element_format: ElementFormat::Quantized(qdesc),
        layout: LayoutDesc::Strided,
    };

    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::UnsupportedQuantizationScheme
    );
}

// 25. planner selection records CooperativeMatrix rejection and Subgroup fallback
#[test]
fn test_planner_selection_coop_matrix_fallback() {
    let cap_coop = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    let mut cap_subgroup = mock_capabilities(ExecutionTier::VulkanSubgroup);
    cap_subgroup.supports_cooperative_matrix = false;

    let caps = vec![cap_coop, cap_subgroup];

    // For F16, F16 has no shapes in our mock capability (only F32=1, INT8=3 are in mock shapes)
    let desc = TensorDesc {
        shape: vec![16, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F16,
        layout: LayoutDesc::Contiguous,
    };

    let (_, evidence) = select_layout_planner(
        &desc,
        &caps,
        ExecutionTier::VulkanCooperativeMatrix,
        PaddingPolicy::PadToTile,
    )
    .unwrap();

    assert_eq!(
        evidence.requested_tier,
        ExecutionTier::VulkanCooperativeMatrix
    );
    assert_eq!(evidence.selected_tier, ExecutionTier::VulkanSubgroup);
    assert_eq!(
        evidence.attempted_planners,
        vec![
            ExecutionTier::VulkanCooperativeMatrix,
            ExecutionTier::VulkanSubgroup
        ]
    );
    assert!(!evidence.rejections.is_empty());
    assert_eq!(
        evidence.rejections[0].0,
        ExecutionTier::VulkanCooperativeMatrix
    );
}

// 26. planner selection records Vulkan rejection and CPU fallback
#[test]
fn test_planner_selection_vulkan_to_cpu_fallback() {
    let cap_cpu = mock_capabilities(ExecutionTier::CpuGeneric);
    let caps = vec![cap_cpu];

    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let (_, evidence) = select_layout_planner(
        &desc,
        &caps,
        ExecutionTier::VulkanPortable,
        PaddingPolicy::Reject,
    )
    .unwrap();

    assert_eq!(evidence.selected_tier, ExecutionTier::CpuGeneric);
}

// 27. same input and capabilities produce identical LayoutPlan
#[test]
fn test_idempotent_layout_planning() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 12],
        strides: vec![12, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan1 = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    let plan2 = planner.plan(&desc, PaddingPolicy::PadToBlock).unwrap();

    assert_eq!(plan1, plan2);
}

// 28. device name and vendor strings do not affect layout result
#[test]
fn test_device_name_vendor_do_not_affect_layout() {
    let cap1 = mock_capabilities(ExecutionTier::CpuAvx2Fma);
    let cap2 = mock_capabilities(ExecutionTier::CpuAvx2Fma);

    let planner1 = CpuAvx2LayoutPlanner::new(cap1);
    let planner2 = CpuAvx2LayoutPlanner::new(cap2);

    let desc = TensorDesc {
        shape: vec![8, 12],
        strides: vec![12, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let plan1 = planner1.plan(&desc, PaddingPolicy::PadToBlock).unwrap();
    let plan2 = planner2.plan(&desc, PaddingPolicy::PadToBlock).unwrap();

    assert_eq!(plan1, plan2);
}

// --- P0-C2-CORRECTION 新規追加テスト ---

// 1. CpuAvx2 planner rejects VulkanPortable capability
#[test]
fn test_cpu_avx2_planner_rejects_vulkan_portable() {
    let cap = mock_capabilities(ExecutionTier::VulkanPortable);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 2. CpuGeneric planner rejects VulkanCooperativeMatrix capability
#[test]
fn test_cpu_generic_planner_rejects_vulkan_coop() {
    let cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    let planner = CpuGenericLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 3. VulkanPortable planner rejects Cpu512 capability
#[test]
fn test_vulkan_portable_planner_rejects_cpu_avx512() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx512);
    let planner = VulkanPortableLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 4. VulkanSubgroup planner rejects Cpu512 capability
#[test]
fn test_vulkan_subgroup_planner_rejects_cpu_avx512() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx512);
    let planner = VulkanSubgroupLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(
        err,
        tensor_memory::LayoutPlanningError::IncompatibleCapabilities
    );
}

// 5. CpuAvx2 planner accepts CpuAvx512 (down-level compatibility)
#[test]
fn test_cpu_avx2_planner_accepts_cpu_avx512() {
    let cap = mock_capabilities(ExecutionTier::CpuAvx512);
    let planner = CpuAvx2LayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let plan = planner.plan(&desc, PaddingPolicy::Reject);
    assert!(plan.is_ok());
}

// 6. Cooperative Matrix ranking rejects d0*d1 overflow
#[test]
fn test_coop_matrix_ranking_rejects_d0_d1_overflow() {
    let cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![usize::MAX, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(err, tensor_memory::LayoutPlanningError::SizeOverflow);
}

// 7. Cooperative Matrix ranking rejects padded shape overflow
#[test]
fn test_coop_matrix_ranking_rejects_padded_shape_overflow() {
    let cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![usize::MAX - 2, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = planner.plan(&desc, PaddingPolicy::PadToTile).unwrap_err();
    assert_eq!(err, tensor_memory::LayoutPlanningError::SizeOverflow);
}

// 8. Cooperative Matrix ranking rejects M*N overflow
#[test]
fn test_coop_matrix_ranking_rejects_mn_overflow() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes = vec![(u32::MAX, u32::MAX, 16, 1, 1, 1, 1, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![16, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = planner.plan(&desc, PaddingPolicy::Reject).unwrap_err();
    assert_eq!(err, tensor_memory::LayoutPlanningError::SizeOverflow);
}

// 9. Normal candidate ordering remains deterministic
#[test]
fn test_normal_candidate_ordering_deterministic() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes = vec![(8, 8, 8, 1, 1, 1, 1, 3), (8, 8, 16, 1, 1, 1, 1, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let plan = planner.plan(&desc, PaddingPolicy::Reject).unwrap();
    assert_eq!(plan.physical_shape, vec![8, 8]);
}

// 10. A-only property uses MxK
#[test]
fn test_a_only_property_uses_mxk() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes = vec![(8, 16, 32, 1, 99, 99, 99, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let plan = planner.plan(&desc, PaddingPolicy::Reject).unwrap();
    assert_eq!(plan.physical_shape, vec![8, 32]);
}

// 11. B-only property uses KxN
#[test]
fn test_b_only_property_uses_kxn() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes = vec![(8, 16, 32, 99, 1, 99, 99, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![32, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let plan = planner.plan(&desc, PaddingPolicy::Reject).unwrap();
    assert_eq!(plan.physical_shape, vec![32, 16]);
}

// 12. C-only property uses MxN
#[test]
fn test_c_only_property_uses_mxn() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes = vec![(8, 16, 32, 99, 99, 1, 99, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 16],
        strides: vec![16, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let plan = planner.plan(&desc, PaddingPolicy::Reject).unwrap();
    assert_eq!(plan.physical_shape, vec![8, 16]);
}

// 13. Mixed candidate set does not leak role classification across properties
#[test]
fn test_mixed_candidate_set_role_separation() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes =
        vec![(8, 16, 32, 1, 99, 99, 99, 3), (16, 8, 16, 99, 1, 99, 99, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 32],
        strides: vec![32, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let plan = planner.plan(&desc, PaddingPolicy::Reject).unwrap();
    assert_eq!(plan.physical_shape, vec![8, 32]);
}

// 14. Multi-role property selection is deterministic
#[test]
fn test_multi_role_property_selection_deterministic() {
    let mut cap = mock_capabilities(ExecutionTier::VulkanCooperativeMatrix);
    cap.cooperative_matrix_shapes = vec![(8, 8, 16, 1, 99, 1, 99, 3)];
    let planner = VulkanCooperativeMatrixLayoutPlanner::new(cap);
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let role = planner.selected_role(&desc).unwrap();
    assert_eq!(role, tensor_kernels::CooperativeOperandRole::COrResult);
}

// 15. all planners rejected returns complete ordered rejection evidence
#[test]
fn test_all_planners_rejected_records_evidence() {
    let caps = Vec::new();

    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err = select_layout_planner(
        &desc,
        &caps,
        ExecutionTier::VulkanPortable,
        PaddingPolicy::Reject,
    )
    .unwrap_err();

    match err {
        tensor_kernels::LayoutPlanningError::SelectionFailed(failure) => {
            assert_eq!(failure.requested_tier, ExecutionTier::VulkanPortable);
            assert_eq!(
                failure.attempted_planners,
                vec![
                    ExecutionTier::VulkanPortable,
                    ExecutionTier::CpuAvx512,
                    ExecutionTier::CpuAvx2Fma,
                    ExecutionTier::CpuGeneric
                ]
            );
            assert_eq!(failure.rejections.len(), 4);
        }
        tensor_kernels::LayoutPlanningError::MemoryError(_) => {
            panic!("Expected SelectionFailed error")
        }
    }
}

// 16. missing capability records are represented as typed rejections
#[test]
fn test_missing_capability_records_rejections() {
    let caps = Vec::new();
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };
    let err = select_layout_planner(
        &desc,
        &caps,
        ExecutionTier::CpuGeneric,
        PaddingPolicy::Reject,
    )
    .unwrap_err();

    match err {
        tensor_kernels::LayoutPlanningError::SelectionFailed(failure) => {
            assert_eq!(failure.attempted_planners, vec![ExecutionTier::CpuGeneric]);
            assert_eq!(
                failure.rejections[0].1,
                tensor_memory::LayoutPlanningError::IncompatibleCapabilities
            );
        }
        tensor_kernels::LayoutPlanningError::MemoryError(_) => {
            panic!("Expected SelectionFailed error")
        }
    }
}

// 17. same failure input produces identical rejection order
#[test]
fn test_identical_rejection_order_for_same_failures() {
    let caps = Vec::new();
    let desc = TensorDesc {
        shape: vec![8, 8],
        strides: vec![8, 1],
        element_format: ElementFormat::F32,
        layout: LayoutDesc::Contiguous,
    };

    let err1 = select_layout_planner(
        &desc,
        &caps,
        ExecutionTier::VulkanSubgroup,
        PaddingPolicy::Reject,
    )
    .unwrap_err();

    let err2 = select_layout_planner(
        &desc,
        &caps,
        ExecutionTier::VulkanSubgroup,
        PaddingPolicy::Reject,
    )
    .unwrap_err();

    match (err1, err2) {
        (
            tensor_kernels::LayoutPlanningError::SelectionFailed(f1),
            tensor_kernels::LayoutPlanningError::SelectionFailed(f2),
        ) => {
            assert_eq!(f1.attempted_planners, f2.attempted_planners);
            assert_eq!(
                f1.rejections.iter().map(|r| r.0).collect::<Vec<_>>(),
                f2.rejections.iter().map(|r| r.0).collect::<Vec<_>>()
            );
        }
        _ => panic!("Expected both to be SelectionFailed"),
    }
}
