    .text
    .globl cosm_tf_mix64_batch_x86_64
    .type cosm_tf_mix64_batch_x86_64, @function
cosm_tf_mix64_batch_x86_64:
    test    %rcx, %rcx
    je      .Ldone
    mov     %rcx, %r8          # r8 = count
    mov     %rdx, %rcx         # cl = rot (rol uses %cl)
    mov     %r8, %r9
    and     $1, %r9            # r9 = odd tail flag
    shr     $1, %r8            # r8 = count / 2 (2-way unrolled iterations)

.Lloop:
    test    %r8, %r8
    je      .Ltail
    dec     %r8

    # pair 0: t = a[i] + b[i]; b[i] = rol64(b[i], rot) ^ t; a[i] = t
    mov     (%rdi), %rax       # a[i]
    mov     (%rsi), %r10       # b[i]
    add     %r10, %rax         # t0
    mov     %r10, %r11
    rol     %cl, %r11
    xor     %rax, %r11
    mov     %r11, (%rsi)
    mov     %rax, (%rdi)

    # pair 1: independent pair to break serial dependency chain
    mov     8(%rdi), %rax      # a[i+1]
    mov     8(%rsi), %r10      # b[i+1]
    add     %r10, %rax         # t1
    mov     %r10, %r11
    rol     %cl, %r11
    xor     %rax, %r11
    mov     %r11, 8(%rsi)
    mov     %rax, 8(%rdi)

    add     $16, %rdi
    add     $16, %rsi
    jmp     .Lloop

.Ltail:
    test    %r9, %r9
    je      .Ldone
    mov     (%rdi), %rax
    mov     (%rsi), %r10
    add     %r10, %rax
    mov     %r10, %r11
    rol     %cl, %r11
    xor     %rax, %r11
    mov     %r11, (%rsi)
    mov     %rax, (%rdi)

.Ldone:
    ret
    .size cosm_tf_mix64_batch_x86_64, .-cosm_tf_mix64_batch_x86_64
