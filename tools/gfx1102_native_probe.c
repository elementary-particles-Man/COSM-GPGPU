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

    const uint64_t count = 257; // tests multi-wave + non-multiple-of-32 tail
    uint64_t *ha = (uint64_t *)malloc(count * sizeof(uint64_t));
    uint64_t *hb = (uint64_t *)malloc(count * sizeof(uint64_t));
    uint64_t *ra = (uint64_t *)malloc(count * sizeof(uint64_t));
    uint64_t *rb = (uint64_t *)malloc(count * sizeof(uint64_t));
    uint64_t *da = NULL, *db = NULL;
    HIP_CHECK(hipMalloc((void **)&da, count * sizeof(uint64_t)));
    HIP_CHECK(hipMalloc((void **)&db, count * sizeof(uint64_t)));

    uint64_t total_checks = 0;
    for (uint64_t rot = 0; rot < 64; rot++) {
        for (uint64_t i = 0; i < count; i++) {
            ha[i] = ra[i] = 0x0123456789abcdefULL ^ (i * 0x9e3779b97f4a7c15ULL) ^ rot;
            hb[i] = rb[i] = 0xfedcba9876543210ULL + (i * 0xbf58476d1ce4e5b9ULL) + (rot << 7);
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
                fprintf(stderr, "PARITY_MISMATCH rot=%lu i=%lu: got=(%016lx,%016lx) exp=(%016lx,%016lx)\n",
                        rot, i, ha[i], hb[i], t, x);
                return 2;
            }
            total_checks++;
        }
    }
    printf("GFX1102_NATIVE_ASM_PHYSICAL_PARITY: EXACT (rotations=0..63, lanes=%lu, total_checks=%lu)\n",
           count, total_checks);
    HIP_CHECK(hipFree(da));
    HIP_CHECK(hipFree(db));
    HIP_CHECK(hipModuleUnload(mod));
    free(ha); free(hb); free(ra); free(rb);
    return 0;
}
