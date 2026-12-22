#!/usr/bin/env python3
"""Exhaustive verification of GFX1102 v_alignbit_b32 64-bit rotation semantics
for all 64 shift amounts and all Threefish-512 rotation constants."""

def alignbit(src0: int, src1: int, imm: int) -> int:
    return (((src0 << 32) | src1) >> (imm & 31)) & 0xFFFFFFFF

def rol64(x: int, r: int) -> int:
    return x if r == 0 else ((x << r) | (x >> (64 - r))) & 0xFFFFFFFFFFFFFFFF

def tf_rot64_gfx1102(x: int, r: int) -> int:
    lo = x & 0xFFFFFFFF
    hi = (x >> 32) & 0xFFFFFFFF
    if r == 0:
        return x
    if r == 32:
        return (lo << 32) | hi
    if r < 32:
        s = 32 - r
        return (alignbit(hi, lo, s) << 32) | alignbit(lo, hi, s)
    s = 64 - r
    return (alignbit(lo, hi, s) << 32) | alignbit(hi, lo, s)

THREEFISH_512_ROTATIONS = [
    [46, 36, 19, 37],
    [33, 27, 14, 42],
    [17, 49, 36, 39],
    [44,  9, 54, 56],
    [39, 30, 34, 24],
    [13, 50, 10, 17],
    [25, 29, 39, 43],
    [ 8, 35, 56, 22],
]

TEST_VECTORS = [
    0x0123456789ABCDEF,
    0xFEDCBA9876543210,
    0x8000000000000001,
    0x00000000FFFFFFFF,
    0xFFFFFFFF00000000,
    0x5A5A5A5AA5A5A5A5,
]

def main() -> None:
    for r in range(64):
        for v in TEST_VECTORS:
            got = tf_rot64_gfx1102(v, r)
            exp = rol64(v, r)
            assert got == exp, f"mismatch r={r} v={hex(v)}: got={hex(got)} exp={hex(exp)}"
    for round_idx, row in enumerate(THREEFISH_512_ROTATIONS):
        for r in row:
            for v in TEST_VECTORS:
                assert tf_rot64_gfx1102(v, r) == rol64(v, r)
    print("GFX1102_ALIGNBIT_ALL_64_ROTATIONS: EXACT (384/384)")
    print("THREEFISH_512_ALL_8_ROUNDS_32_CONSTANTS: EXACT (192/192)")

if __name__ == "__main__":
    main()
