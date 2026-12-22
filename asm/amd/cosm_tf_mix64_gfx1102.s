.text
	.amdgcn_target "amdgcn-amd-amdhsa--gfx1102"
	.globl	cosm_tf_mix64_gfx1102
	.type	cosm_tf_mix64_gfx1102,@function
cosm_tf_mix64_gfx1102:
	s_load_b64	s[2:3], s[0:1], 0x0
	s_waitcnt	lgkmcnt(0)
	v_mov_b32	v0, s2
	v_mov_b32	v1, s3
	global_load_b64	v[2:3], v[0:1], off
	global_load_b64	v[4:5], v[0:1], off offset:8
	s_waitcnt	vmcnt(0)
	v_add_co_u32	v2, vcc_lo, v2, v4
	v_add_co_ci_u32_e32	v3, vcc_lo, v3, v5, vcc_lo
	v_alignbit_b32	v6, v5, v4, 13
	v_alignbit_b32	v7, v4, v5, 13
	v_xor_b32	v6, v6, v2
	v_xor_b32	v7, v7, v3
	global_store_b64	v[0:1], v[2:3], off
	global_store_b64	v[0:1], v[6:7], off offset:8
	s_endpgm
	.size	cosm_tf_mix64_gfx1102, .-cosm_tf_mix64_gfx1102
