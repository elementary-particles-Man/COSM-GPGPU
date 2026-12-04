#!/usr/bin/env python3
"""Calculated ceilings and measured-stage input model; never a benchmark runner."""
import argparse
import json
import math
from fractions import Fraction

# LLVM D134522 and AMDGPUTargetParser.cpp at a86b58566a2581160938db41fa258ff84457b80c.
# Register-only Wave32 model. LDS, workgroup, SGPR and hardware limits may lower it.
VGPR_MODELS = {"gfx1100": (1536, 24), "gfx1101": (1536, 24),
               "gfx1102": (1024, 16), "gfx1103": (1024, 16)}


def occupancy(arch, requested, wave=32):
    if arch not in VGPR_MODELS or wave != 32:
        raise ValueError("unsupported architecture/wave: no extrapolation")
    if not isinstance(requested, int) or isinstance(requested, bool) or not 1 <= requested <= 256:
        raise ValueError("requested VGPR count must be an integer in 1..256")
    pool, granule = VGPR_MODELS[arch]
    slots = 16
    allocated = ((requested + granule - 1) // granule) * granule
    waves = min(slots, pool // allocated)
    return {"evidence": "CALCULATED_VGPR_ONLY", "arch": arch, "wave": wave,
            "requested": requested, "allocated": allocated, "pool": pool,
            "waves_per_simd": waves, "wave_slot_limit_assumed": slots,
            "occupancy_upper_pct": 100 * waves / slots}


def crossing(cpu_ns, fixed_ns, gpu_ns, h2d_ns, d2h_ns, stage_ns, mode):
    """All inputs are stage costs per independent unit except fixed_ns per batch.
    Ideal overlap is an optimistic lower bound, not measured throughput.
    The CPU comparison must use the same unit, concurrency and cleanup policy.
    No routing decision is emitted and no queue delay is introduced.
    """
    vals = [cpu_ns, fixed_ns, gpu_ns, h2d_ns, d2h_ns, stage_ns]
    if any(isinstance(x, bool) or not isinstance(x, (int, float)) or
           not math.isfinite(x) or x < 0 for x in vals) or cpu_ns == 0:
        raise ValueError("invalid stage cost")
    cpu, fixed, gpu, h2d, d2h, stage = (Fraction(str(x)) for x in vals)
    if mode == "serial":
        per_unit = gpu + h2d + d2h + stage
    elif mode == "ideal_overlap":
        per_unit = max(gpu, h2d, d2h, stage)
    else:
        raise ValueError("unknown overlap model")
    margin = cpu - per_unit
    # Strictly faster: equality is not a speedup. Correct for floating rounding.
    first = None
    if margin > 0:
        first = max(1, math.floor(fixed / margin) + 1)
    return {"evidence": "CALCULATED_FROM_CALLER_INPUTS", "mode": mode,
            "gpu_per_unit_ns": float(per_unit), "cpu_per_unit_ns": cpu_ns,
            "fixed_ns": fixed_ns, "margin_ns": float(margin),
            "first_strictly_faster_batch_model": first,
            "warning": "No execution proof. Ideal overlap omits fill/drain, contention and dependencies. Never use as an automatic dispatch threshold."}


def selftest():
    assert occupancy("gfx1102", 64)["occupancy_upper_pct"] == 100
    assert occupancy("gfx1102", 65)["allocated"] == 80
    assert occupancy("gfx1102", 96)["occupancy_upper_pct"] == 62.5
    assert occupancy("gfx1100", 96)["occupancy_upper_pct"] == 100
    assert occupancy("gfx1102", 256)["waves_per_simd"] == 4
    assert crossing(0.3, 0.2, 0.1, 0, 0, 0, "serial")["first_strictly_faster_batch_model"] == 2
    assert crossing(10, 20, 2, 1, 1, 1, "serial")["first_strictly_faster_batch_model"] == 5
    assert crossing(4, 20, 2, 1, 1, 1, "serial")["first_strictly_faster_batch_model"] is None
    assert crossing(10, 20, 2, 1, 1, 1, "ideal_overlap")["first_strictly_faster_batch_model"] == 3
    for fn in [lambda: occupancy("unknown", 64), lambda: occupancy("gfx1102", 0), lambda: occupancy("gfx1102", 64, 64),
               lambda: crossing(10, 20, 2, -1, 1, 1, "serial"),
               lambda: crossing(10, 20, float("nan"), 1, 1, 1, "serial")]:
        try:
            fn()
        except ValueError:
            continue
        raise AssertionError("invalid inputs were accepted")
    return {"selftest": "PASS", "cases": 14, "physical_execution": "NOT_RUN"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    occ = sub.add_parser("occupancy")
    occ.add_argument("arch", choices=VGPR_MODELS)
    occ.add_argument("vgpr", type=int, nargs="+")
    occ.add_argument("--wave", type=int, choices=(32,), default=32)
    cross = sub.add_parser("crossing")
    for field in ("cpu", "fixed", "gpu", "h2d", "d2h", "stage"):
        cross.add_argument("--" + field + "-ns", type=float, required=True)
    sub.add_parser("selftest")
    a = parser.parse_args()
    if a.command == "occupancy":
        result = [occupancy(a.arch, n, a.wave) for n in a.vgpr]
    elif a.command == "crossing":
        result = [crossing(a.cpu_ns, a.fixed_ns, a.gpu_ns, a.h2d_ns, a.d2h_ns,
                           a.stage_ns, m) for m in ("serial", "ideal_overlap")]
    else:
        result = selftest()
    print(json.dumps(result, ensure_ascii=False, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
