#!/usr/bin/env python3
"""Summarize ORDER 011 physical host observations; no GPU time inference."""
import argparse
import csv
import hashlib
import json
import math
from collections import defaultdict
from pathlib import Path

CAPS = [0, 1, 2, 4, 8, 16, 32, 64]
PATTERNS = ["same1280", "mixed1280_4096"]
WIDTHS = [4, 16, 64]


def load(path, prefix, key, expected):
    raw = path.read_bytes()
    lines = [line[len(prefix)+1:] for line in raw.decode("utf-8").splitlines()
             if line.startswith(prefix + ",")]
    if not lines:
        raise ValueError(f"no {prefix} rows")
    rows = list(csv.DictReader(lines))
    keys = [tuple(row[k] for k in key) for row in rows]
    if len(keys) != len(set(keys)) or set(keys) != expected:
        raise ValueError(f"{prefix}: missing, duplicate or unexpected rows: {len(keys)}")
    if any(None in row or any(v is None for v in row.values()) for row in rows):
        raise ValueError(f"{prefix}: malformed CSV")
    return rows, hashlib.sha256(raw).hexdigest()


def stats(values, count):
    v = sorted(values)
    if not v:
        return {"n": 0, "not_executed": count}
    return {"n": len(v), "not_executed": count-len(v),
            **{f"p{p}": v[max(0, math.ceil(len(v)*p/100)-1)] for p in (50,95,99)},
            "max": v[-1]}


def group(rows, keys, metrics, width=False):
    groups = defaultdict(list)
    for row in rows:
        groups[tuple(row[k] for k in keys)].append(row)
    result = []
    for key, rr in sorted(groups.items()):
        item = dict(zip(keys, key))
        item["samples"] = len(rr)
        item["metrics"] = {}
        for m in metrics:
            values = [int(r[m]) for r in rr if r[m] != ""]
            if any(v < 0 for v in values):
                raise ValueError(f"negative observation {m}")
            item["metrics"][m] = stats(values, len(rr))
        if width:
            # Host-observed completions, not kernel throughput. One wave
            # includes submit overhead; excludes readback and retirement.
            total = sum(int(r["first_submit_to_all_observed_ns"]) for r in rr)
            item["host_observed_dispatches_per_second"] = (
                len(rr)*int(item["width"])*1e9/total if total else None
            )
            item["fully_checked_dispatches_per_second"] = (
                len(rr)*int(item["width"])*1e9/(total+sum(
                    int(r["readback_oracle_ns"])+int(r["cleanup_wave_ns"]) for r in rr
                )) if total else None
            )
        result.append(item)
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("stage_stdout", type=Path)
    p.add_argument("wave_stdout", type=Path)
    a = p.parse_args()
    stage_keys = ["repeat","capacity","pattern","iteration"]
    wave_keys = ["repeat","capacity","width","wave"]
    expected_s = {(str(r),str(c),p,str(i)) for r in range(3) for c in CAPS
                  for p in PATTERNS for i in range(145)}
    expected_w = {(str(r),str(c),str(w),str(i)) for r in range(2) for c in CAPS
                  for w in WIDTHS for i in range(11)}
    s, sh = load(a.stage_stdout, "FT02_STAGE_CSV", stage_keys, expected_s)
    w, wh = load(a.wave_stdout, "FT02_WAVE_CSV", wave_keys, expected_w)
    for row in s:
        i = int(row["iteration"])
        phase = "cold" if i == 0 else "warmup" if i <= 16 else "warm"
        size = 1280 if row["pattern"] == "same1280" or i%2 == 0 else 4096
        if row["phase"] != phase or int(row["bytes"]) != size:
            raise ValueError("stage phase/size mismatch")
    for row in w:
        i = int(row["wave"])
        phase = "cold" if i == 0 else "warmup" if i <= 2 else "warm"
        if row["phase"] != phase:
            raise ValueError("wave phase mismatch")
    stage_fields = [k for k in s[0] if k.endswith("_ns")]
    wave_fields = [k for k in w[0] if k.endswith("_ns") or k.endswith("_delta")
                   or k in ("idle_sets","idle_fences","total_owned_bytes")]
    result = {
        "schema":"ft02-order011-summary/1",
        "evidence":"HOST_OBSERVATIONS_FROM_WORKER_LOGS",
        "gpu_timestamp":"NOT_MEASURED",
        "percentile_method":"nearest_rank; no zero imputation",
        "source_sha256":{"stage":sh,"wave":wh},
        "counts":{"stage":len(s),"wave":len(w),
                  "wave_dispatches":sum(int(r["width"]) for r in w)},
        "stage":group(s,["capacity","pattern","bytes","phase"],stage_fields),
        "wave":group(w,["capacity","width","phase"],wave_fields,True),
        "notes":["Do not sum percentiles or equate host fence observations with GPU kernel timing.",
                 "Cold/warmup/warm are independent groups; repeated runs are pooled.",
                 "Choose capacity by measured workload tradeoff; no automatic policy change."]
    }
    print(json.dumps(result,indent=2,allow_nan=False))

if __name__ == "__main__":
    main()
