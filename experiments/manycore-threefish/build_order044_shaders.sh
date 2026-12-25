#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SRC="$ROOT/experiments/manycore-threefish/cse_genuine_chain8_order044.comp"
OUT="$ROOT/.scratch/order044"
VAL="$ROOT/.scratch/spirv-tools/unpacked/usr/bin/spirv-val"

mkdir -p "$OUT"

build_one() {
    local name="$1"
    shift
    echo "[ORDER044] Building $name..."
    glslc -fshader-stage=compute --target-env=vulkan1.3 \
        -DWG_SIZE=32 -DPERSISTENT_WORKGROUP=1 "$@" \
        "$SRC" -o "$OUT/$name.spv"
    "$VAL" "$OUT/$name.spv"
}

build_one "native64-fixed" -DORDER041_NATIVE64_OUTPUT=1
build_one "hkdf-precomputed-1280" -DORDER041_ID164_FIXED_1280=1 -DORDER042_HKDF_PRECOMPUTED=1
build_one "hkdf-precomputed-4096" -DORDER041_ID164_FIXED_4096=1 -DORDER042_HKDF_PRECOMPUTED=1
build_one "combined-1280" -DORDER041_ID164_FIXED_1280=1 -DORDER042_HKDF_PRECOMPUTED=1 -DORDER041_NATIVE64_OUTPUT=1
build_one "combined-4096" -DORDER041_ID164_FIXED_4096=1 -DORDER042_HKDF_PRECOMPUTED=1 -DORDER041_NATIVE64_OUTPUT=1
echo "[ORDER044] All shaders built and validated."
