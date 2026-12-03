# CSE XOR exploratory microbenchmark — 2026-12-03

Source oracle contract: CSE-Mail b460347aa4623f129498754c665459f44e232e83, crates/tuff-cse-core/src/cse/constructions/full_unit_xor_keystream.rs (blob 494a50f5c005716fcacc84f290c5fa80cc94833d); bytewise XOR only, not full construction or protection. Also used by permutation_plus_whitening. Test uses generated non-secret bytes; independent C oracle, not Rust production acceptance.

Host: virtualized Intel Xeon Platinum 8573C, x86-64, 5 vCPU, AVX2/AVX512F supported. GCC Debian 14.2.0-19. GPU absent, rustc/cargo/spirv-as/dis/val absent. No energy/counter data. Hot-cache repeated buffers, 2000 warmup, 200000 iterations, 9 samples, rotating order; CLOCK_MONOTONIC_RAW. 4097 lengths x 10 offsets x 3 paths (122910 cases), roundtrip, canaries and immutable source, NULL zero length passed in each run. Register clearing on return is candidate behavior, not evidence of complete secret lifetime or interrupt/context-switch protection. Not production-linked.

Commands (from this directory):
gcc -O3 -march=native -Wall -Wextra -Werror probe.c xor_unit.S -o probe
./probe
taskset -c 0 ./probe
gcc -O3 -march=native -mprefer-vector-width=512 -Wall -Wextra -Werror probe.c xor_unit.S -o probe512
taskset -c 0 ./probe512
All exit 0. Unpinned and pinned runs differ; do not pool samples or infer production speedup. Default compiler emitted 256-bit vector loop; 512-bit baseline significantly narrowed the gap.

SHA256 probe.c 0552d24d772269628e93a15969673f571531a51e61634710748530ef234a9455
SHA256 xor_unit.S 1c32c23ece7b5cc103a383204588d467ae04d9f9bf5227d1ed3bf85dbf1e9203
SHA256 probe cbb738b882a54044ef159ff5da34fd6bba8481eb724db58f35f1cde598e55636
SHA256 probe512 a66c92afcd1ffc7a51e7a59aa45c4d01717077bede4a21b91b408f627eec80d8

# Unpinned default compiler width (ns/call)
1280,compiler_c_native,39.979,36.494,37.050,48.213,18.732,19.886,19.577,18.947,19.367,median=19.886
1280,avx2_asm,27.914,21.335,16.131,16.763,18.852,18.298,18.837,16.801,15.922,median=18.298
1280,avx512_asm,17.881,9.437,10.517,13.046,9.292,9.825,11.507,9.610,10.899,median=10.517
4096,compiler_c_native,61.628,69.565,66.757,59.873,64.382,67.762,72.303,65.779,67.582,median=66.757
4096,avx2_asm,59.298,53.997,58.141,57.015,60.584,59.940,54.707,53.293,56.166,median=57.015
4096,avx512_asm,30.570,34.682,36.395,33.395,33.548,37.423,29.632,29.988,33.001,median=33.395

# Pinned default compiler width
1280,compiler_c_native,43.461,25.908,28.820,32.843,30.539,29.443,26.930,34.102,26.980,median=29.443
1280,avx2_asm,21.927,27.266,20.740,24.059,27.079,23.030,27.362,30.830,30.644,median=27.079
1280,avx512_asm,14.874,13.453,26.566,18.415,21.467,17.005,20.310,10.607,23.652,median=18.415
4096,compiler_c_native,95.420,102.200,102.236,105.973,99.041,92.828,108.906,105.207,95.835,median=102.200
4096,avx2_asm,79.156,90.417,82.687,91.505,83.893,76.030,77.707,102.265,96.705,median=83.893
4096,avx512_asm,46.934,48.761,67.312,49.025,52.906,62.436,46.125,52.574,48.754,median=49.025

# Pinned compiler 512-bit preferred width
1280,compiler_c_native,11.114,11.026,10.886,10.924,10.681,10.953,12.352,10.561,11.436,median=10.953
1280,avx2_asm,18.583,17.523,18.038,16.990,17.508,19.934,19.576,17.572,16.182,median=17.572
1280,avx512_asm,9.765,10.102,11.562,10.073,9.297,9.617,13.112,9.678,9.616,median=9.765
4096,compiler_c_native,34.524,36.911,34.086,38.763,35.729,36.171,35.414,36.885,33.495,median=35.729
4096,avx2_asm,56.252,59.977,55.620,53.779,57.606,56.690,57.502,66.166,53.303,median=56.690
4096,avx512_asm,32.762,38.164,34.697,30.526,29.287,32.762,29.994,37.386,33.861,median=32.762

Conclusion: AVX512 candidate remains worth target-hardware retest; not a production adoption decision. AVX2 necessary on Zen3-class host, benchmark there. Compare Rust optimized native and identical register-scrubbing policies, full chain and cold/streaming working sets, secret cleanup and context-switch boundaries. Do not extrapolate this probe to CSE throughput or GPU speed.
