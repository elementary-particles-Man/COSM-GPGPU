.text
	.amdgcn_target "amdgcn-amd-amdhsa--gfx1102"
	.globl	cosm_tf_mix64_lane_gfx1102
	.p2align	8
	.type	cosm_tf_mix64_lane_gfx1102,@function
cosm_tf_mix64_lane_gfx1102:
	// AMDHSA kernarg ABI:
	//   s[0:1] = kernarg ptr:
	//     +0x00: uint64_t *a
	//     +0x08: uint64_t *b
	//     +0x10: uint64_t  rot (0..63)
	//     +0x18: uint64_t  count
	//   s2 = workgroup_id_x (workgroup size = 32, wave32)
	//   v0 = workitem_id_x
	s_load_b128	s[4:7], s[0:1], 0x00
	s_load_b128	s[8:11], s[0:1], 0x10
	s_waitcnt	lgkmcnt(0)

	// Guard against silent truncation when upper 32 bits of uint64_t count are non-zero.
	s_cmp_eq_u32	s11, 0
	s_cbranch_scc0	.Ldone

	// tid = s2 * 32 + v0
	s_lshl_b32	s12, s2, 5
	v_add_nc_u32_e32	v1, s12, v0

	// if (tid >= count_lo) return;
	v_cmp_lt_u32_e64	vcc_lo, v1, s10
	s_and_saveexec_b32	s13, vcc_lo
	s_cbranch_execz	.Ldone

	// 64-bit byte_off = (uint64_t)tid << 3 -> v[2:3] (prevents 32-bit offset wrap)
	v_lshlrev_b32_e32	v2, 3, v1
	v_lshrrev_b32_e32	v3, 29, v1

	// addr_a = a + byte_off -> v[4:5]
	v_add_co_u32	v4, vcc_lo, s4, v2
	v_add_co_ci_u32_e32	v5, vcc_lo, s5, v3, vcc_lo

	// addr_b = b + byte_off -> v[6:7]
	v_add_co_u32	v6, vcc_lo, s6, v2
	v_add_co_ci_u32_e32	v7, vcc_lo, s7, v3, vcc_lo

	// load a[tid] -> v[8:9], b[tid] -> v[10:11]
	global_load_b64	v[8:9], v[4:5], off
	global_load_b64	v[10:11], v[6:7], off
	s_waitcnt	vmcnt(0)

	// t = a + b -> v[8:9]
	v_add_co_u32	v8, vcc_lo, v8, v10
	v_add_co_ci_u32_e32	v9, vcc_lo, v9, v11, vcc_lo

	// Uniform rotation count (SGPR s8 & 63 -> zero wave divergence)
	s_and_b32	s8, s8, 63
	s_cmp_eq_u32	s8, 0
	s_cbranch_scc1	.Lrot0
	s_cmp_eq_u32	s8, 32
	s_cbranch_scc1	.Lrot32
	s_cmp_lt_u32	s8, 32
	s_cbranch_scc1	.Lrot_lt32

.Lrot_gt32:
	s_sub_u32	s14, 64, s8
	v_alignbit_b32	v12, v11, v10, s14
	v_alignbit_b32	v13, v10, v11, s14
	s_branch	.Lxor

.Lrot_lt32:
	s_sub_u32	s14, 32, s8
	v_alignbit_b32	v12, v10, v11, s14
	v_alignbit_b32	v13, v11, v10, s14
	s_branch	.Lxor

.Lrot32:
	v_mov_b32_e32	v12, v11
	v_mov_b32_e32	v13, v10
	s_branch	.Lxor

.Lrot0:
	v_mov_b32_e32	v12, v10
	v_mov_b32_e32	v13, v11

.Lxor:
	// b_out = rol64(b, rot) ^ t -> v[12:13]
	v_xor_b32_e32	v12, v12, v8
	v_xor_b32_e32	v13, v13, v9

	// store a[tid] = t, b[tid] = b_out
	global_store_b64	v[4:5], v[8:9], off
	global_store_b64	v[6:7], v[12:13], off

.Ldone:
	s_endpgm
	.section	.rodata,"a",@progbits
	.p2align	6, 0x0
	.amdhsa_kernel cosm_tf_mix64_lane_gfx1102
		.amdhsa_group_segment_fixed_size 0
		.amdhsa_private_segment_fixed_size 0
		.amdhsa_kernarg_size 32
		.amdhsa_user_sgpr_count 2
		.amdhsa_user_sgpr_kernarg_segment_ptr 1
		.amdhsa_system_sgpr_workgroup_id_x 1
		.amdhsa_system_vgpr_workitem_id 0
		.amdhsa_next_free_vgpr 16
		.amdhsa_next_free_sgpr 16
		.amdhsa_wavefront_size32 1
	.end_amdhsa_kernel
	.text
.Lfunc_end0:
	.size	cosm_tf_mix64_lane_gfx1102, .Lfunc_end0-cosm_tf_mix64_lane_gfx1102

.amdgpu_metadata
---
amdhsa.kernels:
  - .args:
      - .address_space:  global
        .offset:         0
        .size:           8
        .value_kind:     global_buffer
      - .address_space:  global
        .offset:         8
        .size:           8
        .value_kind:     global_buffer
      - .offset:         16
        .size:           8
        .value_kind:     by_value
      - .offset:         24
        .size:           8
        .value_kind:     by_value
    .group_segment_fixed_size: 0
    .kernarg_segment_align: 8
    .kernarg_segment_size: 32
    .max_flat_workgroup_size: 32
    .name:           cosm_tf_mix64_lane_gfx1102
    .private_segment_fixed_size: 0
    .sgpr_count:     16
    .symbol:         cosm_tf_mix64_lane_gfx1102.kd
    .vgpr_count:     16
    .wavefront_size: 32
amdhsa.target:   amdgcn-amd-amdhsa--gfx1102
amdhsa.version:
  - 1
  - 2
...
.end_amdgpu_metadata
