/* COSM-GPGPU-ASM-FULL-001: x86-64 SysV, u32 wrapping increment. */
.text
.globl cosm_asm_increment_u32
.type cosm_asm_increment_u32,@function
cosm_asm_increment_u32:
    test %rsi,%rsi
    je .Ldone
.Lloop:
    addl $1,(%rdi)
    add $4,%rdi
    dec %rsi
    jne .Lloop
.Ldone:
    ret
.size cosm_asm_increment_u32,.-cosm_asm_increment_u32
.section .note.GNU-stack,"",@progbits
