#!/usr/bin/env python3
"""COSM-GPGPU ORDER-050-B: Hardware Researcher foundation.

Collects reproducible, machine-readable hardware capability records while
explicitly distinguishing:
  - measured: directly probed on this host
  - documented: known from hardware/ISA specification
  - inferred: derived from vendor/device/OS metadata
  - unknown: could not be verified locally

Never infers executable native support from vendor identity alone.
"""

from __future__ import annotations

import json
import os
import pathlib
import platform
import shutil
import subprocess
import sys
from typing import Any


def _run_cmd(cmd: list[str], timeout: int = 5) -> str | None:
    try:
        res = subprocess.run(cmd, text=True, capture_output=True, timeout=timeout)
        if res.returncode == 0:
            return res.stdout.strip()
        return None
    except Exception:
        return None


def _probe_cpu() -> dict[str, Any]:
    flags: set[str] = set()
    model = platform.processor() or "unknown"
    cpuinfo = pathlib.Path("/proc/cpuinfo")
    if cpuinfo.exists():
        for line in cpuinfo.read_text(errors="replace").splitlines():
            if line.startswith("model name") and model == "unknown":
                model = line.split(":", 1)[1].strip()
            elif line.startswith("flags"):
                flags.update(line.split(":", 1)[1].strip().split())
    interesting = sorted(f for f in flags if f in {
        "avx2", "avx512f", "avx512bw", "avx512vl", "aes", "sha_ni",
        "pclmulqdq", "bmi2", "adx", "fma", "neon", "sha2", "sha3",
    })
    return {
        "evidence_class": "measured",
        "arch": platform.machine(),
        "model": model,
        "logical_cores": os.cpu_count() or 1,
        "isa_flags": interesting,
    }


def _probe_gpus() -> list[dict[str, Any]]:
    devices: list[dict[str, Any]] = []
    drm = pathlib.Path("/sys/class/drm")
    if not drm.exists():
        return devices
    for entry in sorted(drm.iterdir()):
        if not entry.name.startswith("renderD"):
            continue
        dev_dir = entry / "device"
        vendor_p = dev_dir / "vendor"
        device_p = dev_dir / "device"
        if not (vendor_p.exists() and device_p.exists()):
            continue
        vendor = vendor_p.read_text().strip()
        device = device_p.read_text().strip()
        bus_id = os.path.basename(os.path.realpath(dev_dir))
        vendor_name = {
            "0x1002": "AMD",
            "0x10de": "NVIDIA",
            "0x8086": "Intel",
        }.get(vendor.lower(), "UNKNOWN")
        devices.append({
            "unique_id": bus_id,
            "render_node": f"/dev/dri/{entry.name}",
            "vendor_id": vendor,
            "device_id": device,
            "vendor_name_inferred": vendor_name,
            "evidence_class": "measured_pci_identity",
            "executable_native_support": "unverified_requires_loader_probe",
        })
    return devices


def _probe_toolchains() -> dict[str, Any]:
    names = [
        "clang", "clang-17", "clang-19", "amdclang", "llc", "opt", "llvm-as",
        "llvm-objdump", "ld.lld", "hipcc", "rocminfo", "rocm-smi", "clinfo",
        "glslc", "spirv-dis", "vulkaninfo", "amdgpu-arch-19",
    ]
    found: dict[str, str | None] = {n: shutil.which(n) for n in names}
    kfd_exists = pathlib.Path("/dev/kfd").exists()
    kfd_rw = os.access("/dev/kfd", os.R_OK | os.W_OK) if kfd_exists else False
    libs = {}
    for lib_name in [
        "libhsa-runtime64.so.1",
        "libhsakmt.so.1",
        "libOpenCL.so.1",
        "libdrm_amdgpu.so.1",
        "libvulkan.so.1",
    ]:
        p = pathlib.Path("/usr/lib/x86_64-linux-gnu") / lib_name
        libs[lib_name] = str(p) if p.exists() else None

    hsa_agents: list[str] = []
    if found.get("rocminfo"):
        out = _run_cmd(["rocminfo"], timeout=10)
        if out:
            for line in out.splitlines():
                s = line.strip()
                if s.startswith("Name:") and ("gfx" in s or "CPU" in s):
                    hsa_agents.append(s.split(":", 1)[1].strip())

    return {
        "evidence_class": "measured",
        "binaries": found,
        "libraries": libs,
        "kfd_device": {"exists": kfd_exists, "rw_accessible": kfd_rw},
        "rocminfo_agents": hsa_agents,
    }


def collect_report() -> dict[str, Any]:
    toolchains = _probe_toolchains()
    gpus = _probe_gpus()
    return {
        "schema": "cosm-gpgpu.hardware-capability.v1",
        "order_id": "COSM-GPGPU-ORDER-050",
        "workstream": "050-B",
        "os": platform.platform(),
        "cpu": _probe_cpu(),
        "gpus": gpus,
        "toolchains": toolchains,
        "capability_classification": {
            "measured": ["cpu.isa_flags", "cpu.logical_cores", "gpus[].unique_id", "toolchains.binaries", "toolchains.libraries", "toolchains.kfd_device"],
            "inferred": ["gpus[].vendor_name_inferred"],
            "documented": ["RDNA3 L1 I-cache = 32 KiB", "GFX1102 wave32 / v_alignbit_b32"],
            "unknown_or_unverified": ["gpus[].executable_native_support (until G5/G6 probe passes)"],
        },
    }


def main() -> int:
    report = collect_report()
    out_path = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
    text = json.dumps(report, indent=2, ensure_ascii=False)
    if out_path:
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(text + "\n")
        print(f"wrote {out_path}")
    else:
        print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
