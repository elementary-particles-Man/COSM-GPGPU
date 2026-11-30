# Initial host evidence
2026-11-30 JST; x86_64 Linux container; gcc Debian 14.2.0-19.
Command: gcc -O2 -Wall -Wextra -Werror increment_u32.S parity.c -o parity && ./parity
Exit 0. PASS: 1025 lengths, wrapping, zero length, both guards.
SHA256 increment_u32.S 2a4a9c3820deb9656f76f680396f5b5716775f362c32755190e1adae3b14707b
SHA256 parity.c ab3d6442521e0d333f89ba4b97b88deb4895e922b861f9b7b012e44ae3651c37
objdump -d --disassemble=cosm_asm_increment_u32 parity: test rsi,rsi; je; addl $1,(rdi); add $4,rdi; dec rsi; jne; ret.
Independent C oracle only; NOT_RUN Rust parity, ABI integration, existing workspace tests, GPU, performance and boot. C is test only. No coverage percentage claimed.
