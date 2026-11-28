"""Export the complete text source corpus without build artifacts or secrets."""
from pathlib import Path
import hashlib
import subprocess

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "COSM-GPGPU-FULL-SOURCE.md"
TEXT_EXTENSIONS = {".rs", ".comp", ".wgsl", ".toml", ".md", ".json", ".sh", ".py", ".lock"}
SKIP_PARTS = {".git", "target", "node_modules"}

def tracked_files():
    result = subprocess.run(["git", "ls-files"], cwd=ROOT, check=True, text=True, capture_output=True)
    return [ROOT / line for line in result.stdout.splitlines() if Path(line).suffix in TEXT_EXTENSIONS]

def main():
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    files = sorted(path for path in tracked_files() if not any(part in SKIP_PARTS for part in path.relative_to(ROOT).parts))
    lines = ["# COSM-GPGPU-FULL-SOURCE", "", f"Source snapshot commit: `{commit}`", "", "This export contains complete text source bodies. Binary SPIR-V files are represented by provenance, size and SHA256 because they are not text source.", "", "## File inventory", ""]
    for path in files:
        rel = path.relative_to(ROOT)
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        lines.append(f"- `{rel}` ({path.stat().st_size} bytes, SHA256 `{digest}`)")
    lines += ["", "## Complete source", ""]
    for path in files:
        rel = path.relative_to(ROOT)
        text = path.read_text(encoding="utf-8")
        language = {".rs": "rust", ".toml": "toml", ".comp": "glsl", ".md": "markdown", ".sh": "bash", ".py": "python", ".json": "json"}.get(path.suffix, "text")
        lines += [f"### `{rel}`", "", f"```{language}", text.rstrip("\n"), "```", ""]
    lines += ["## Binary shader provenance", ""]
    for path in sorted(ROOT.rglob("*.spv")):
        if any(part in SKIP_PARTS for part in path.relative_to(ROOT).parts):
            continue
        lines.append(f"- `{path.relative_to(ROOT)}`: {path.stat().st_size} bytes, SHA256 `{hashlib.sha256(path.read_bytes()).hexdigest()}`")
    lines += ["", "`spirv-dis` was not available during export; no disassembly is claimed.", ""]
    OUT.write_text("\n".join(lines), encoding="utf-8")
    print(f"exported {len(files)} text files to {OUT} ({OUT.stat().st_size} bytes)")

if __name__ == "__main__":
    main()
