from pathlib import Path
import hashlib

root = Path(__file__).resolve().parents[1]
out = root / "RESEARCH_INDEX.md"
rows = []
for path in sorted((root / "research").rglob("*")):
    if not path.is_file():
        continue
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    rel = path.relative_to(root)
    if "authoritative-specifications" in rel.parts:
        role = "V3.0 authoritative design source / supplied original archive"
        revision = "V3.0 / 2026-10-25"
    elif "shared-knowledge" in rel.parts:
        role = "Rev.2 operating contract, skill, registry, or optimization research"
        revision = "shared knowledge snapshot; no git revision supplied"
    elif "cosm-baremetal" in rel.parts:
        role = "verified physical I/O or native acceptance evidence"
        revision = "COSM-OS-BAREMETAL fad35b0df978fd244908e59d9cb910f5cf13a964"
    else:
        role = "public computation benchmark evidence"
        revision = "COSM-Coder 2ba61cd1277472dd809a9ae18cbf2c461679ee1f"
    rows.append(f"| `{rel}` | `{revision}` | `{digest}` | {role} |")

header = [
    "# COSM-GPGPU Research Index", "",
    "All materials below are committed to this private repository so research tools can read them without manual attachments. Original source bytes are preserved; this index does not replace them with summaries. CSE-Mail, credentials, private keys, and confidential CSE implementation are excluded.", "",
    "| Repository path | Source revision / exact commit | SHA256 | Role |",
    "|---|---|---|---|",
]
out.write_text("\n".join(header + rows) + "\n", encoding="utf-8")
print(f"indexed {len(rows)} materials")
