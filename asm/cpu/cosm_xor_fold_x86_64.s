.globl cosm_xor_fold_x86_64
.type cosm_xor_fold_x86_64, @function

cosm_xor_fold_x86_64:
    # words == 0 -> return immediately (no-op)
    testq %rdx, %rdx
    je    .Lret

    # rax = 0 ; rcx = 0
    xorq  %rax, %rax
    xorq  %rcx, %rcx

.Lloop:
    xorq  (%rsi,%rcx,8), %rax   # fold src[i] into accumulator
    addq  $1, %rcx              # i++
    cmpq  %rdx, %rcx            # compare with words
    jb    .Lloop                # continue while i < words

    movq  %rax, (%rdi)          # store folded value to dst[0] only

.Lret:
    ret
