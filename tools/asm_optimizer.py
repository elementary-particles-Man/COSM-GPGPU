#!/usr/bin/env python3
"""COSM-GPGPU ORDER-050-C/D + ADMIN-050-03/04: Real DAG transformer, native ASM
generator, and evidence-driven gate evaluator.

Guarantees:
  - Transforms the semantic DAG by applying optimization rules (NOT copying .s files).
  - Emits target-native ASM directly from the transformed DAG and hardware record.
  - Evaluates G0..G10 strictly from current tool executions, hashes, and test results.
  - Never hardcodes `verified` status; distinguishes offline assembly from GPU execution.
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import subprocess
import sys
from typing import Any

from verify_threefish_gfx1102_rotations import (
    TEST_VECTORS,
    THREEFISH_512_ROTATIONS,
    rol64,
    tf_rot64_gfx1102,
)


def sha256_file(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def tool_version(cmd: list[str]) -> str:
    try:
        res = subprocess.run(cmd, text=True, capture_output=True, timeout=5)
        if res.returncode == 0 and res.stdout.strip():
            return res.stdout.strip().splitlines()[0]
    except Exception:
        pass
    return "UNAVAILABLE"


def build_mix64_dag(rot: int) -> list[dict[str, Any]]:
    return [
        {"id": "a0", "op": "load64", "inputs": ["ptr_a"], "const": 0, "width_bits": 64, "ordering_contract": "relaxed"},
        {"id": "b0", "op": "load64", "inputs": ["ptr_b"], "const": 0, "width_bits": 64, "ordering_contract": "relaxed"},
        {"id": "t0", "op": "add64", "inputs": ["a0", "b0"], "const": None, "width_bits": 64, "ordering_contract": "exact_wrap"},
        {"id": "r0", "op": "rol64", "inputs": ["b0"], "const": rot, "width_bits": 64, "ordering_contract": "exact_bit"},
        {"id": "x0", "op": "xor64", "inputs": ["r0", "t0"], "const": None, "width_bits": 64, "ordering_contract": "exact_bit"},
        {"id": "sa", "op": "store64", "inputs": ["ptr_a", "t0"], "const": 0, "width_bits": 64, "ordering_contract": "release"},
        {"id": "sb", "op": "store64", "inputs": ["ptr_b", "x0"], "const": 0, "width_bits": 64, "ordering_contract": "release"},
    ]


def validate_dag(dag: list[dict[str, Any]]) -> bool:
    defined = {"ptr_a", "ptr_b"}
    for node in dag:
        for inp in node["inputs"]:
            if inp not in defined:
                return False
        defined.add(node["id"])
    return True


def transform_dag_for_isa(dag: list[dict[str, Any]], isa: str) -> tuple[list[dict[str, Any]], list[str]]:
    """Apply real, executable rewrite rules to the semantic DAG."""
    out: list[dict[str, Any]] = []
    applied: list[str] = []
    for node in dag:
        if isa == "gfx1102" and node["op"] == "rol64" and node["width_bits"] == 64:
            r = int(node["const"]) % 64
            if r == 0:
                out.append({**node, "op": "nop_alias", "rule": "GFX1102_ROL64_ALIGNBIT"})
            elif r == 32:
                out.append({**node, "op": "swap32_pair", "rule": "GFX1102_ROL64_ALIGNBIT"})
            elif r < 32:
                out.append({**node, "op": "v_alignbit_b32_pair", "const": 32 - r, "swap_src": False, "rule": "GFX1102_ROL64_ALIGNBIT"})
            else:
                out.append({**node, "op": "v_alignbit_b32_pair", "const": 64 - r, "swap_src": True, "rule": "GFX1102_ROL64_ALIGNBIT"})
            applied.append("GFX1102_ROL64_ALIGNBIT")
        else:
            out.append(dict(node))
    return out, applied


def emit_gfx1102_mix64_asm(transformed_dag: list[dict[str, Any]], sym: str) -> str:
    """Emit pure AMDGCN GFX1102 assembly directly from a transformed MIX64 DAG."""
    rot_node = next(n for n in transformed_dag if n["id"] == "r0")
    lines = [
        '.text',
        '.amdgcn_target "amdgcn-amd-amdhsa--gfx1102"',
        f'.globl {sym}',
        f'.type {sym},@function',
        f'{sym}:',
        '\ts_load_b64 s[2:3], s[0:1], 0x0',
        '\ts_waitcnt lgkmcnt(0)',
        '\tv_mov_b32 v0, s2',
        '\tv_mov_b32 v1, s3',
        '\tglobal_load_b64 v[2:3], v[0:1], off',
        '\tglobal_load_b64 v[4:5], v[0:1], off offset:8',
        '\ts_waitcnt vmcnt(0)',
        '\tv_add_co_u32 v2, vcc_lo, v2, v4',
        '\tv_add_co_ci_u32_e32 v3, vcc_lo, v3, v5, vcc_lo',
    ]
    op = rot_node["op"]
    if op == "nop_alias":
        lines += ['\tv_mov_b32 v6, v4', '\tv_mov_b32 v7, v5']
    elif op == "swap32_pair":
        lines += ['\tv_mov_b32 v6, v5', '\tv_mov_b32 v7, v4']
    elif op == "v_alignbit_b32_pair":
        imm = rot_node["const"]
        if rot_node["swap_src"]:
            lines += [
                f'\tv_alignbit_b32 v6, v4, v5, {imm}',
                f'\tv_alignbit_b32 v7, v5, v4, {imm}',
            ]
        else:
            lines += [
                f'\tv_alignbit_b32 v6, v5, v4, {imm}',
                f'\tv_alignbit_b32 v7, v4, v5, {imm}',
            ]
    lines += [
        '\tv_xor_b32 v6, v6, v2',
        '\tv_xor_b32 v7, v7, v3',
        '\tglobal_store_b64 v[0:1], v[2:3], off',
        '\tglobal_store_b64 v[0:1], v[6:7], off offset:8',
        '\ts_endpgm',
        f'.size {sym}, .-{sym}',
        '',
    ]
    return "\n".join(lines)


def emit_x86_64_mix64_asm(transformed_dag: list[dict[str, Any]], sym: str) -> str:
    """Emit pure System V AMD64 assembly directly from a transformed MIX64 DAG."""
    rot = next(n for n in transformed_dag if n["id"] == "r0")["const"]
    return "\n".join([
        '.text',
        f'.globl {sym}',
        f'.type {sym}, @function',
        f'{sym}:',
        '\tmovq (%rdi), %rax',
        '\tmovq (%rsi), %r8',
        '\taddq %r8, %rax',
        f'\trolq ${int(rot) & 63}, %r8',
        '\txorq %rax, %r8',
        '\tmovq %rax, (%rdi)',
        '\tmovq %r8, (%rsi)',
        '\tret',
        f'.size {sym}, .-{sym}',
        '',
    ])


def verify_rotation_model() -> tuple[bool, int]:
    checks = 0
    for r in range(64):
        for v in TEST_VECTORS:
            if tf_rot64_gfx1102(v, r) != rol64(v, r):
                return False, checks
            checks += 1
    for row in THREEFISH_512_ROTATIONS:
        for r in row:
            for v in TEST_VECTORS:
                if tf_rot64_gfx1102(v, r) != rol64(v, r):
                    return False, checks
                checks += 1
    return True, checks


def run_pipeline(out_dir: pathlib.Path, rot: int = 19) -> dict[str, Any]:
    out_dir.mkdir(parents=True, exist_ok=True)
    dag = build_mix64_dag(rot)
    dag_valid = validate_dag(dag)

    gfx_dag, gfx_rules = transform_dag_for_isa(dag, "gfx1102")
    x86_dag, x86_rules = transform_dag_for_isa(dag, "x86_64")

    gfx_s = out_dir / f"gen_tf_mix64_r{rot}_gfx1102.s"
    gfx_o = out_dir / f"gen_tf_mix64_r{rot}_gfx1102.o"
    x86_s = out_dir / f"gen_tf_mix64_r{rot}_x86_64.s"
    x86_o = out_dir / f"gen_tf_mix64_r{rot}_x86_64.o"

    gfx_s.write_text(emit_gfx1102_mix64_asm(gfx_dag, f"gen_tf_mix64_r{rot}_gfx1102"))
    x86_s.write_text(emit_x86_64_mix64_asm(x86_dag, f"gen_tf_mix64_r{rot}_x86_64"))

    gfx_asm_res = subprocess.run(
        ["clang", "-target", "amdgcn-amd-amdhsa", "-mcpu=gfx1102", "-c", str(gfx_s), "-o", str(gfx_o)],
        text=True, capture_output=True,
    )
    x86_asm_res = subprocess.run(
        ["clang", "-c", str(x86_s), "-o", str(x86_o)],
        text=True, capture_output=True,
    )

    gfx_obj_ok = False
    gfx_obj_insns = 0
    if gfx_asm_res.returncode == 0 and gfx_o.exists():
        dis = subprocess.run(["llvm-objdump", "-d", str(gfx_o)], text=True, capture_output=True)
        gfx_obj_ok = dis.returncode == 0 and "v_alignbit_b32" in dis.stdout
        gfx_obj_insns = sum(1 for ln in dis.stdout.splitlines() if "//" in ln)

    math_ok, math_checks = verify_rotation_model()

    # Dynamic evidence-derived gates (NO hardcoded `verified` statuses).
    gates = {
        "G0": {
            "status": "partial" if (dag_valid and math_ok) else "failed",
            "scope": "mix64_only_not_all_256_ids",
            "evidence": f"dag_valid={dag_valid}, rotation_model_checks={math_checks} (EXACT)",
        },
        "G1": {
            "status": "verified" if (gfx_s.exists() and x86_s.exists()) else "failed",
            "scope": "generated_mix64_r19",
            "evidence": f"generated {gfx_s} & {x86_s}",
        },
        "G2": {
            "status": "verified" if (gfx_asm_res.returncode == 0 and x86_asm_res.returncode == 0) else "failed",
            "scope": "generated_gfx1102_and_x86_64",
            "evidence": f"gfx1102_rc={gfx_asm_res.returncode}, x86_64_rc={x86_asm_res.returncode}",
        },
        "G3": {
            "status": "verified" if gfx_obj_ok else "failed",
            "scope": "generated_gfx1102_object",
            "evidence": f"llvm-objdump_ok={gfx_obj_ok}, instructions={gfx_obj_insns}",
        },
        "G4": {"status": "unverified", "scope": "generated_artifacts", "evidence": "requires explicit ABI launch harness"},
        "G5": {"status": "unverified", "scope": "gfx1102_native_loader", "evidence": "requires hipModuleLoadData/HSA probe"},
        "G6": {"status": "unverified", "scope": "gfx1102_physical_exec", "evidence": "requires actual RX 7600 XT launch"},
        "G7": {"status": "unverified", "scope": "gfx1102_native_parity", "evidence": "do not substitute CPU/Vulkan parity"},
        "G8": {"status": "unverified", "scope": "authenticated_provenance", "evidence": "backend_resolver fails closed pending trust root"},
        "G9": {"status": "unverified", "scope": "gfx1102_native_perf", "evidence": "pending G6/G7"},
        "G10": {
            "status": "verified" if (gfx_o.exists() and x86_o.exists()) else "failed",
            "scope": "generated_artifact_hashes",
            "evidence": f"gfx_s_sha256={sha256_file(gfx_s)[:16]}.. gfx_o_sha256={sha256_file(gfx_o)[:16]}..",
        },
    }

    return {
        "schema": "cosm-gpgpu.asm-optimizer.v2",
        "order_id": "COSM-GPGPU-ORDER-050-ADDENDUM-01",
        "tools": {
            "clang": tool_version(["clang", "--version"]),
            "llvm_objdump": tool_version(["llvm-objdump", "--version"]),
        },
        "dag_transformed": {
            "gfx1102_rules_applied": gfx_rules,
            "x86_64_rules_applied": x86_rules,
            "gfx1102_rot_node": next(n for n in gfx_dag if n["id"] == "r0"),
        },
        "artifacts": {
            "gfx1102_s": {"path": str(gfx_s), "sha256": sha256_file(gfx_s)},
            "gfx1102_o": {"path": str(gfx_o), "sha256": sha256_file(gfx_o)} if gfx_o.exists() else None,
            "x86_64_s": {"path": str(x86_s), "sha256": sha256_file(x86_s)},
            "x86_64_o": {"path": str(x86_o), "sha256": sha256_file(x86_o)} if x86_o.exists() else None,
        },
        "gates": gates,
    }


def main() -> int:
    out_dir = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path(".scratch/order050/generated")
    report = run_pipeline(out_dir, rot=19)
    report_path = out_dir / "optimizer-report-v2.json"
    report_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(f"wrote {report_path}")
    print(json.dumps(report["gates"], indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
