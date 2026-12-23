#include <hip/hip_runtime.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static uint64_t rol64(uint64_t v, uint64_t n) {
    n &= 63;
    return n ? (v << n) | (v >> (64 - n)) : v;
}

static int validate_launch_count(uint64_t count, int max_grid_x) {
    const uint64_t max_supported = 0xFFFFFFFFULL;
    if (count > max_supported) {
        return 0;
    }
    uint64_t grid_x = (count + 31ULL) / 32ULL;
    if (grid_x > (uint64_t)max_grid_x) {
        return 0;
    }
    return 1;
}

#define HIP_CHECK(expr) do { \
    hipError_t _e = (expr); \
    if (_e != hipSuccess) { \
        fprintf(stderr, "HIP_ERROR %s:%d: %s (%d)\n", __FILE__, __LINE__, hipGetErrorString(_e), (int)_e); \
        rc = 1; \
        goto cleanup; \
    } \
} while (0)

static int dispatch_mix64(hipFunction_t fn, uint64_t *da, uint64_t *db, uint64_t rot, uint64_t count, int max_grid_x, uint64_t *launches) {
    if (!validate_launch_count(count, max_grid_x)) {
        return -1;
    }
    if (count == 0) {
        return 0; // explicit host no-op; does NOT increment *launches
    }
    struct {
        uint64_t a;
        uint64_t b;
        uint64_t rot;
        uint64_t count;
    } args = { (uint64_t)da, (uint64_t)db, rot, count };
    size_t arg_size = sizeof(args);
    void *cfg[] = { HIP_LAUNCH_PARAM_BUFFER_POINTER, &args, HIP_LAUNCH_PARAM_BUFFER_SIZE, &arg_size, HIP_LAUNCH_PARAM_END };
    unsigned int grid_x = (unsigned int)((count + 31) / 32);
    hipError_t e = hipModuleLaunchKernel(fn, grid_x, 1, 1, 32, 1, 1, 0, 0, NULL, cfg);
    if (e != hipSuccess) {
        fprintf(stderr, "HIP_LAUNCH_ERROR: %s (%d)\n", hipGetErrorString(e), (int)e);
        return 1;
    }
    if (launches) (*launches)++;
    return 0;
}

int main(int argc, char **argv) {
    const char *co_path = (argc > 1) ? argv[1] : ".scratch/order051/cosm_tf_mix64_lane_gfx1102.co";
    const char *sym_name = (argc > 2) ? argv[2] : "cosm_tf_mix64_lane_gfx1102";
    int dev_id = 0;
    int rc = 0;
    hipModule_t mod = NULL;
    hipFunction_t fn = NULL;
    uint64_t *ha = NULL, *hb = NULL, *ra = NULL, *rb = NULL;
    uint64_t *da_alloc = NULL, *db_alloc = NULL;

    HIP_CHECK(hipSetDevice(dev_id));
    hipDeviceProp_t prop;
    HIP_CHECK(hipGetDeviceProperties(&prop, dev_id));
    if (strncmp(prop.gcnArchName, "gfx1102", 7) != 0) {
        fprintf(stderr, "UNEXPECTED_DEVICE_ISA: expected=gfx1102 actual=%s\n", prop.gcnArchName);
        return 4;
    }
    printf("DEVICE: %s (id=%d, gcnArchName=%s, maxGridSizeX=%d, kernel=%s)\n",
           prop.name, dev_id, prop.gcnArchName, prop.maxGridSize[0], sym_name);

    // Verify host launch boundary rejects invalid >32-bit counts.
    if (validate_launch_count(0x100000000ULL, prop.maxGridSize[0]) != 0) {
        fprintf(stderr, "INVALID_COUNT_NOT_REJECTED\n");
        return 3;
    }
    printf("HOST_INVALID_COUNT_REJECTION: PASS (count=0x100000000 rejected)\n");

    HIP_CHECK(hipModuleLoad(&mod, co_path));
    HIP_CHECK(hipModuleGetFunction(&fn, mod, sym_name));

    const uint64_t counts[] = {1, 31, 32, 33, 63, 64, 65, 257, 4096};
    const size_t num_counts = sizeof(counts) / sizeof(counts[0]);
    const uint64_t max_count = 4096;
    const uint64_t guard_words = 32; // sentinel canary before & after each device buffer
    const uint64_t sentinel = 0xDEADC0DECAFEBABEULL;
    const uint64_t alloc_words = max_count + 2 * guard_words;

    ha = (uint64_t *)malloc(alloc_words * sizeof(uint64_t));
    hb = (uint64_t *)malloc(alloc_words * sizeof(uint64_t));
    ra = (uint64_t *)malloc(max_count * sizeof(uint64_t));
    rb = (uint64_t *)malloc(max_count * sizeof(uint64_t));
    if (!ha || !hb || !ra || !rb) {
        fprintf(stderr, "HOST_ALLOC_FAILED\n");
        rc = 1;
        goto cleanup;
    }
    HIP_CHECK(hipMalloc((void **)&da_alloc, alloc_words * sizeof(uint64_t)));
    HIP_CHECK(hipMalloc((void **)&db_alloc, alloc_words * sizeof(uint64_t)));

    uint64_t *da = da_alloc + guard_words;
    uint64_t *db = db_alloc + guard_words;
    uint64_t total_checks = 0;
    uint64_t total_launches = 0;

    // Exercise actual zero-count host execution path and verify zero GPU launches.
    if (dispatch_mix64(fn, da, db, 19, 0, prop.maxGridSize[0], &total_launches) != 0 || total_launches != 0) {
        fprintf(stderr, "ZERO_COUNT_PATH_FAILED\n");
        rc = 1;
        goto cleanup;
    }
    printf("ZERO_COUNT_HOST_NOOP: VERIFIED (launches=%lu)\n", total_launches);

    for (size_t ci = 0; ci < num_counts; ci++) {
        uint64_t count = counts[ci];
        if (!validate_launch_count(count, prop.maxGridSize[0])) {
            fprintf(stderr, "COUNT_VALIDATION_FAILED count=%lu\n", count);
            rc = 1;
            goto cleanup;
        }
        // Full 0..63 rotations for EVERY count including count=4096.
        for (uint64_t rot = 0; rot < 64; rot++) {
            for (uint64_t g = 0; g < guard_words; g++) {
                ha[g] = hb[g] = sentinel;
                ha[guard_words + count + g] = hb[guard_words + count + g] = sentinel;
            }
            for (uint64_t i = 0; i < count; i++) {
                if (i == 0) {
                    ha[guard_words + i] = ra[i] = 0ULL;
                    hb[guard_words + i] = rb[i] = 0ULL;
                } else if (i == 1 && count > 1) {
                    ha[guard_words + i] = ra[i] = UINT64_MAX;
                    hb[guard_words + i] = rb[i] = 1ULL;
                } else if (i == 2 && count > 2) {
                    ha[guard_words + i] = ra[i] = UINT64_MAX;
                    hb[guard_words + i] = rb[i] = UINT64_MAX;
                } else {
                    ha[guard_words + i] = ra[i] = 0x0123456789abcdefULL ^ (i * 0x9e3779b97f4a7c15ULL) ^ (rot * 131ULL);
                    hb[guard_words + i] = rb[i] = 0xfedcba9876543210ULL + (i * 0xbf58476d1ce4e5b9ULL) + (rot << 7);
                }
            }
            size_t span_bytes = (count + 2 * guard_words) * sizeof(uint64_t);
            HIP_CHECK(hipMemcpy(da_alloc, ha, span_bytes, hipMemcpyHostToDevice));
            HIP_CHECK(hipMemcpy(db_alloc, hb, span_bytes, hipMemcpyHostToDevice));

            if (dispatch_mix64(fn, da, db, rot, count, prop.maxGridSize[0], &total_launches) != 0) {
                rc = 1;
                goto cleanup;
            }
            HIP_CHECK(hipDeviceSynchronize());
            HIP_CHECK(hipMemcpy(ha, da_alloc, span_bytes, hipMemcpyDeviceToHost));
            HIP_CHECK(hipMemcpy(hb, db_alloc, span_bytes, hipMemcpyDeviceToHost));

            // Verify guard sentinels untouched (no OOB writes).
            for (uint64_t g = 0; g < guard_words; g++) {
                if (ha[g] != sentinel || hb[g] != sentinel ||
                    ha[guard_words + count + g] != sentinel ||
                    hb[guard_words + count + g] != sentinel) {
                    fprintf(stderr, "GUARD_CORRUPTION count=%lu rot=%lu g=%lu\n", count, rot, g);
                    rc = 2;
                    goto cleanup;
                }
            }
            for (uint64_t i = 0; i < count; i++) {
                uint64_t t = ra[i] + rb[i];
                uint64_t x = rol64(rb[i], rot) ^ t;
                if (ha[guard_words + i] != t || hb[guard_words + i] != x) {
                    fprintf(stderr, "PARITY_MISMATCH count=%lu rot=%lu i=%lu: got=(%016lx,%016lx) exp=(%016lx,%016lx)\n",
                            count, rot, i, ha[guard_words + i], hb[guard_words + i], t, x);
                    rc = 2;
                    goto cleanup;
                }
                total_checks++;
            }
        }
    }
    printf("GFX1102_NATIVE_ASM_PHYSICAL_PARITY: EXACT (counts=1,31,32,33,63,64,65,257,4096, all_rotations=0..63, guard_words=%lu, launches=%lu, total_checks=%lu)\n",
           guard_words, total_launches, total_checks);

cleanup:
    if (da_alloc) {
        hipError_t _fe = hipFree(da_alloc);
        if (_fe != hipSuccess) {
            fprintf(stderr, "CLEANUP_ERROR hipFree(da): %s (%d)\n", hipGetErrorString(_fe), (int)_fe);
            if (rc == 0) rc = 5;
        }
    }
    if (db_alloc) {
        hipError_t _fe = hipFree(db_alloc);
        if (_fe != hipSuccess) {
            fprintf(stderr, "CLEANUP_ERROR hipFree(db): %s (%d)\n", hipGetErrorString(_fe), (int)_fe);
            if (rc == 0) rc = 5;
        }
    }
    if (mod) {
        hipError_t _ue = hipModuleUnload(mod);
        if (_ue != hipSuccess) {
            fprintf(stderr, "CLEANUP_ERROR hipModuleUnload: %s (%d)\n", hipGetErrorString(_ue), (int)_ue);
            if (rc == 0) rc = 5;
        }
    }
    free(ha); free(hb); free(ra); free(rb);
    return rc;
}
