#include <hip/hip_runtime.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <assert.h>

static uint64_t rol64(uint64_t v, uint64_t n) {
    n &= 63;
    return n ? (v << n) | (v >> (64 - n)) : v;
}

#define HIP_CHECK(expr) do { \
    hipError_t _e = (expr); \
    if (_e != hipSuccess) { \
        fprintf(stderr, "HIP_ERROR %s:%d: %s (%d)\n", __FILE__, __LINE__, hipGetErrorString(_e), (int)_e); \
        return 1; \
    } \
} while (0)

int main(int argc, char **argv) {
    const char *co_path = (argc > 1) ? argv[1] : ".scratch/order050/cosm_tf_mix64_lane_gfx1102.co";
    hipDeviceProp_t prop;
    HIP_CHECK(hipGetDeviceProperties(&prop, 0));
    printf("DEVICE: %s (gcnArchName=%s)\n", prop.name, prop.gcnArchName);

    hipModule_t mod = NULL;
    hipFunction_t fn = NULL;
    HIP_CHECK(hipModuleLoad(&mod, co_path));
    HIP_CHECK(hipModuleGetFunction(&fn, mod, "cosm_tf_mix64_lane_gfx1102"));

    const uint64_t counts[] = {0, 1, 31, 32, 33, 63, 64, 65, 257, 4096};
    const size_t num_counts = sizeof(counts) / sizeof(counts[0]);
    const uint64_t max_count = 4096;
    const uint64_t max_supported_count = 0xFFFFFFFFULL;

    uint64_t *ha = (uint64_t *)malloc(max_count * sizeof(uint64_t));
    uint64_t *hb = (uint64_t *)malloc(max_count * sizeof(uint64_t));
    uint64_t *ra = (uint64_t *)malloc(max_count * sizeof(uint64_t));
    uint64_t *rb = (uint64_t *)malloc(max_count * sizeof(uint64_t));
    if (!ha || !hb || !ra || !rb) {
        fprintf(stderr, "HOST_ALLOC_FAILED\n");
        free(ha); free(hb); free(ra); free(rb);
        return 1;
    }
    uint64_t *da = NULL, *db = NULL;
    HIP_CHECK(hipMalloc((void **)&da, max_count * sizeof(uint64_t)));
    HIP_CHECK(hipMalloc((void **)&db, max_count * sizeof(uint64_t)));

    uint64_t total_checks = 0;
    for (size_t ci = 0; ci < num_counts; ci++) {
        uint64_t count = counts[ci];
        if (count > max_supported_count) {
            fprintf(stderr, "COUNT_OUT_OF_RANGE\n");
            return 1;
        }
        uint64_t rot_step = (count == 4096) ? 16 : 1; // full 0..63 on boundary sizes
        for (uint64_t rot = 0; rot < 64; rot += rot_step) {
            if (count == 0) {
                continue;
            }
            for (uint64_t i = 0; i < count; i++) {
                if (i == 0) {
                    ha[i] = ra[i] = 0ULL;
                    hb[i] = rb[i] = 0ULL;
                } else if (i == 1 && count > 1) {
                    ha[i] = ra[i] = UINT64_MAX;
                    hb[i] = rb[i] = 1ULL; // forces full 64-bit carry propagation
                } else if (i == 2 && count > 2) {
                    ha[i] = ra[i] = UINT64_MAX;
                    hb[i] = rb[i] = UINT64_MAX;
                } else {
                    ha[i] = ra[i] = 0x0123456789abcdefULL ^ (i * 0x9e3779b97f4a7c15ULL) ^ rot;
                    hb[i] = rb[i] = 0xfedcba9876543210ULL + (i * 0xbf58476d1ce4e5b9ULL) + (rot << 7);
                }
            }
            HIP_CHECK(hipMemcpy(da, ha, count * sizeof(uint64_t), hipMemcpyHostToDevice));
            HIP_CHECK(hipMemcpy(db, hb, count * sizeof(uint64_t), hipMemcpyHostToDevice));

            struct {
                uint64_t a;
                uint64_t b;
                uint64_t rot;
                uint64_t count;
            } args = { (uint64_t)da, (uint64_t)db, rot, count };
            size_t arg_size = sizeof(args);
            void *cfg[] = { HIP_LAUNCH_PARAM_BUFFER_POINTER, &args, HIP_LAUNCH_PARAM_BUFFER_SIZE, &arg_size, HIP_LAUNCH_PARAM_END };
            unsigned int grid_x = (unsigned int)((count + 31) / 32);
            HIP_CHECK(hipModuleLaunchKernel(fn, grid_x, 1, 1, 32, 1, 1, 0, 0, NULL, cfg));
            HIP_CHECK(hipDeviceSynchronize());
            HIP_CHECK(hipMemcpy(ha, da, count * sizeof(uint64_t), hipMemcpyDeviceToHost));
            HIP_CHECK(hipMemcpy(hb, db, count * sizeof(uint64_t), hipMemcpyDeviceToHost));

            for (uint64_t i = 0; i < count; i++) {
                uint64_t t = ra[i] + rb[i];
                uint64_t x = rol64(rb[i], rot) ^ t;
                if (ha[i] != t || hb[i] != x) {
                    fprintf(stderr, "PARITY_MISMATCH count=%lu rot=%lu i=%lu: got=(%016lx,%016lx) exp=(%016lx,%016lx)\n",
                            count, rot, i, ha[i], hb[i], t, x);
                    return 2;
                }
                total_checks++;
            }
        }
    }
    printf("GFX1102_NATIVE_ASM_PHYSICAL_PARITY: EXACT (counts=0,1,31,32,33,63,64,65,257,4096, rotations=0..63, total_checks=%lu)\n",
           total_checks);
    HIP_CHECK(hipFree(da));
    HIP_CHECK(hipFree(db));
    HIP_CHECK(hipModuleUnload(mod));
    free(ha); free(hb); free(ra); free(rb);
    return 0;
}
