/* CSE-Mail b460347a: bytewise XOR candidate. SysV x86-64, nonoverlapping
 * valid buffers, public length, caller verifies AVX/XCR0 and protection. */
.text
.globl cosm_cse_xor_avx2
.type cosm_cse_xor_avx2,@function
cosm_cse_xor_avx2:
    cmp $128,%rdx
    jb 2f
1:
    vmovdqu 0(%rdi),%ymm0
    vmovdqu 32(%rdi),%ymm1
    vmovdqu 64(%rdi),%ymm2
    vmovdqu 96(%rdi),%ymm3
    vpxor 0(%rsi),%ymm0,%ymm0
    vpxor 32(%rsi),%ymm1,%ymm1
    vpxor 64(%rsi),%ymm2,%ymm2
    vpxor 96(%rsi),%ymm3,%ymm3
    vmovdqu %ymm0,0(%rdi)
    vmovdqu %ymm1,32(%rdi)
    vmovdqu %ymm2,64(%rdi)
    vmovdqu %ymm3,96(%rdi)
    add $128,%rdi
    add $128,%rsi
    sub $128,%rdx
    cmp $128,%rdx
    jae 1b
2:
    test %rdx,%rdx
    jz 4f
3:
    movb (%rsi),%al
    xorb %al,(%rdi)
    inc %rsi
    inc %rdi
    dec %rdx
    jnz 3b
4:
    xor %eax,%eax
    vpxor %ymm0,%ymm0,%ymm0
    vpxor %ymm1,%ymm1,%ymm1
    vpxor %ymm2,%ymm2,%ymm2
    vpxor %ymm3,%ymm3,%ymm3
    vzeroupper
    ret
.size cosm_cse_xor_avx2,.-cosm_cse_xor_avx2
.globl cosm_cse_xor_avx512
.type cosm_cse_xor_avx512,@function
cosm_cse_xor_avx512:
    cmp $256,%rdx
    jb 2f
1:
    vmovdqu64 0(%rdi),%zmm0
    vmovdqu64 64(%rdi),%zmm1
    vmovdqu64 128(%rdi),%zmm2
    vmovdqu64 192(%rdi),%zmm3
    vpxord 0(%rsi),%zmm0,%zmm0
    vpxord 64(%rsi),%zmm1,%zmm1
    vpxord 128(%rsi),%zmm2,%zmm2
    vpxord 192(%rsi),%zmm3,%zmm3
    vmovdqu64 %zmm0,0(%rdi)
    vmovdqu64 %zmm1,64(%rdi)
    vmovdqu64 %zmm2,128(%rdi)
    vmovdqu64 %zmm3,192(%rdi)
    add $256,%rdi
    add $256,%rsi
    sub $256,%rdx
    cmp $256,%rdx
    jae 1b
2:
    test %rdx,%rdx
    jz 4f
3:
    movb (%rsi),%al
    xorb %al,(%rdi)
    inc %rsi
    inc %rdi
    dec %rdx
    jnz 3b
4:
    xor %eax,%eax
    vpxord %zmm0,%zmm0,%zmm0
    vpxord %zmm1,%zmm1,%zmm1
    vpxord %zmm2,%zmm2,%zmm2
    vpxord %zmm3,%zmm3,%zmm3
    vzeroupper
    ret
.size cosm_cse_xor_avx512,.-cosm_cse_xor_avx512
.section .note.GNU-stack,"",@progbits
