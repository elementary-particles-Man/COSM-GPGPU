.amdgcn_target "amdgcn-amd-amdhsa--gfx1102"

.text
.globl cosm_xor_fold_gfx1102
cosm_xor_fold_gfx1102:
    s_load_b64 s[2:3], s[0:1], 0x0
    s_waitcnt lgkmcnt(0)
    v_mov_b32 v0, s2
    v_mov_b32 v1, s3
    global_load_b64 v[2:3], v[0:1], off
    s_waitcnt vmcnt(0)
    v_xor_b32 v2, v2, v3
    global_store_b64 v[0:1], v[2:3], off
    s_endpgm
