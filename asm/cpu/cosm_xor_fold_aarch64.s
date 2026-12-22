.text
.globl cosm_xor_fold_aarch64
.type cosm_xor_fold_aarch64, @function

cosm_xor_fold_aarch64:
    cbz x2, .Ldone          // words == 0 → return immediately
    mov x3, #0              // accumulator = 0
.Lloop:
    ldr x4, [x1], #8        // load src[i] and advance pointer
    eor x3, x3, x4          // accumulate XOR
    subs x2, x2, #1         // decrement word counter
    b.ne .Lloop             // continue while words > 0
    str x3, [x0]            // store result to dst[0]
.Ldone:
    ret
