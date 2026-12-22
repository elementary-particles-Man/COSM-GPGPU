.text
.globl cosm_tf_mix64_x86_64
.type cosm_tf_mix64_x86_64, @function
cosm_tf_mix64_x86_64:
    # System V AMD64 ABI: %rdi = a, %rsi = b, %rdx = rot
    movq (%rdi), %rax        # rax = *a
    movq (%rsi), %r8         # r8  = *b
    addq %r8, %rax           # rax = *a + *b
    movq %rdx, %rcx          # cl  = rot (masked mod 64 by hardware rolq)
    rolq %cl, %r8            # r8  = rol64(*b, rot)
    xorq %rax, %r8           # r8 ^= t
    movq %rax, (%rdi)        # *a  = t
    movq %r8, (%rsi)         # *b  = r8
    ret
.size cosm_tf_mix64_x86_64, .-cosm_tf_mix64_x86_64
