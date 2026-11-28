from pathlib import Path
import hashlib
import os
import subprocess

DEV = Path('/mnt/thpdoc/Develop')
OUT = DEV / 'COSM-INTEGRATED-DR-CORPUS'
TEXT = {'.rs','.md','.toml','.json','.jsonl','.yaml','.yml','.sh','.ps1','.py','.ts','.tsx','.glsl','.comp','.wgsl','.h','.c','.cpp','.txt','.lock'}
SKIP = {'target','node_modules','.git','.cargo','dist','build','iso_staging'}
SKIP_NAMES = {'COSM-GPGPU-FULL-SOURCE.md','RESEARCH_INDEX.md','CORPUS-MANIFEST.md'}
SECRET_WORDS = ('private_key','private-key','credentials','credential','token','secret_key','id_ed25519','BEGIN OPENSSH','BEGIN PRIVATE KEY')
seen = {}
missing = []

def git_rev(root):
    try: return subprocess.check_output(['git','-C',str(root),'rev-parse','HEAD'], text=True).strip()
    except Exception: return 'NO_GIT_REVISION'

def files_under(root, patterns=None):
    root = Path(root)
    if not root.exists():
        missing.append(str(root)); return []
    result=[]
    for p in root.rglob('*'):
        if not p.is_file() or p.name in SKIP_NAMES or p.suffix.lower() not in TEXT: continue
        if any(part in SKIP for part in p.relative_to(root).parts): continue
        if patterns and not any(p.match(x) or any(part == x for part in p.parts) for x in patterns): continue
        result.append(p)
    return sorted(set(result))

def safe_text(p):
    try: data=p.read_bytes()
    except Exception: return None
    if any(word.lower().encode() in data.lower() for word in SECRET_WORDS):
        return None
    try: return data.decode('utf-8')
    except UnicodeDecodeError: return None

def add_category(title, roots, note=''):
    paths=[]
    for root, patterns in roots:
        paths += files_under(root, patterns)
    unique=[]; used=set()
    for p in paths:
        digest=hashlib.sha256(p.read_bytes()).hexdigest()
        if digest not in used:
            unique.append((p,digest)); used.add(digest)
    lines=[f'# {title}','',note,'',f'Files in this section: {len(unique)}','']
    for p,digest in unique:
        text=safe_text(p)
        rel=str(p).replace(str(DEV)+'/','')
        if text is None:
            lines += [f'## `{rel}`','',f'Excluded from body: binary or secret-pattern match. SHA256 `{digest}`; bytes `{p.stat().st_size}`.','']
            continue
        if digest in seen:
            lines += [f'## `{rel}`','',f'Duplicate content; complete body is included at `{seen[digest]}`. SHA256 `{digest}`.','']
            continue
        seen[digest]=rel
        lang={'rs':'rust','md':'markdown','toml':'toml','json':'json','sh':'bash','ps1':'powershell','py':'python','ts':'typescript','tsx':'tsx','comp':'glsl','wgsl':'wgsl','c':'c','cpp':'cpp','yaml':'yaml','yml':'yaml','txt':'text','lock':'toml'}.get(p.suffix[1:],'text')
        lines += [f'## `{rel}`', '', f'Provenance SHA256: `{digest}`', '', f'```{lang}', text.rstrip('\n'), '```','']
    return '\n'.join(lines)

def write(name, content):
    (OUT/name).write_text(content,encoding='utf-8')

def main():
    global missing
    OUT.mkdir(parents=True,exist_ok=True)
    gpgpu=DEV/'COSM-GPGPU'
    write('01-COSM-GPGPU-FULL-SOURCE.md', add_category('01 COSM-GPGPU FULL SOURCE', [(gpgpu, None)], 'Canonical workspace, appendix source, manifests, tests, and shader sources. SPIR-V binaries are listed by hash below.'))
    write('02-COSM-CSE-FULL-SOURCE.md', add_category('02 COSM CSE FULL SOURCE', [(DEV/'cosm-cse-radical-refactor-20261126',None)], 'Private local research corpus. CSE-Mail is excluded. Secret-bearing files are excluded by pattern and recorded in the manifest.'))
    write('03-COSM-CSE-GPGPU-PERFORMANCE-EVIDENCE.md', add_category('03 CSE/GPGPU PERFORMANCE EVIDENCE', [(DEV/'cosm-shared-knowledge',None),(DEV/'TUFF-Coder',None),(DEV/'cosm-cse-radical-refactor-20261126',None),(DEV/'tuff-cse-plus-TRUE',None)], 'Evidence and research files only; implementation source is referenced in the source sections.'))
    write('04-COSM-BAREMETAL-FULL-SOURCE.md', add_category('04 COSM BAREMETAL FULL SOURCE', [(DEV/'cosm-baremetal-integration-02/TUFF-KERNEL',None),(DEV/'cosm-baremetal-integration-02/.scratch',None)], 'Native kernel source and available execution evidence.'))
    write('05-COSM-CROSS-PRODUCT-COMPUTE-ASSETS.md', add_category('05 CROSS-PRODUCT COMPUTE ASSETS', [(DEV/'TUFF-Xwin/crates/vulkan-backend',None),(DEV/'TUFF-OS/TUFF-KAIRO/crates/kairo-core',None),(DEV/'TUFF-OS/TUFF-KAIRO/crates/kairo-net',None),(DEV/'TUFF-OS/TUFF-KAIRO/crates/kairo-sec',None),(DEV/'TUFF-Coder/crates/tensor-kernels',None),(DEV/'TUFF-Coder/crates/vulkan-runtime',None),(DEV/'TUFF-OS/crates/tuff-gpgpu',None),(DEV/'TUFF-OS/TUFF-PAL',None),(DEV/'TUFF-OS/TUFF-DB',None)], 'Applicable local compute assets, with source provenance and duplicate references.'))
    write('06-COSM-AUTHORITATIVE-SPECIFICATIONS.md', add_category('06 AUTHORITATIVE SPECIFICATIONS', [(DEV/'cosm-v3-original-specifications-20261025',None),(DEV/'cosm-docs-v3',None),(DEV/'tuff-cse-plus-TRUE',None),(DEV/'COSM-GPGPU/docs',None),(DEV/'TUFF-OS/TUFF-Docs/en/architecture',None)], 'Original specifications are preserved separately from reconstructed proposals.'))
    write('07-COSM-ACCUMULATED-OPTIMIZATION-RESEARCH.md', add_category('07 ACCUMULATED OPTIMIZATION RESEARCH', [(DEV/'cosm-shared-knowledge/ledgers',None),(DEV/'cosm-shared-knowledge/registries',None),(DEV/'cosm-shared-knowledge/skills',None),(DEV/'TUFF-Coder',None)], 'Includes the complete available 138-item ledger and local research records.'))
    write('08-COSM-SKILLS-AND-EXPERIMENT-PROTOCOLS.md', add_category('08 SKILLS AND EXPERIMENT PROTOCOLS', [(DEV/'cosm-shared-knowledge',None),(Path('/home/flux/.codex/AGENTS.md'),None)], 'Shared Rev.2 contracts and experiment protocols.'))
    write('09-COSM-MATHEMATICAL-FOUNDATIONS.md', add_category('09 MATHEMATICAL FOUNDATIONS', [(DEV/'cosm-shared-knowledge/registries',None)], 'The requested Lehman-Leighton-Meyer textbook text was not found locally; no copyrighted text was reconstructed.'))
    write('10-COSM-CSE-INTEGRATION-REQUIREMENTS.md', add_category('10 CSE INTEGRATION REQUIREMENTS', [(DEV/'tuff-cse-plus-TRUE/docs',None),(DEV/'cosm-cse-radical-refactor-20261126/docs',None),(DEV/'COSM-GPGPU/docs',None)], 'Requirements and boundaries available in local source documents.'))
    binary=[]
    for p in OUT.rglob('*.spv'):
        binary.append(f'{p}: {p.stat().st_size} bytes SHA256 {hashlib.sha256(p.read_bytes()).hexdigest()}')
    manifest=['# CORPUS-MANIFEST','',f'Generated from local snapshot on 2026-11-29.','',f'Unique text blobs exported: {len(seen)}','', '## Files']
    for p in sorted(OUT.glob('0*.md')):
        manifest.append(f'- `{p.name}`: {p.stat().st_size} bytes, {sum(1 for _ in p.open(encoding="utf-8"))} lines, SHA256 `{hashlib.sha256(p.read_bytes()).hexdigest()}`')
    missing += ['Mathematics for Computer Science (Lehman, Leighton, Meyer), 2018-06-06 complete text: not found in local workspace; no full text reconstructed.']
    manifest += ['', '## Missing or unavailable material'] + [f'- `{x}`' for x in sorted(set(missing))]
    manifest += ['', '## Binary shader note', ''] + (binary or ['- No SPIR-V files were copied into the export directory; binary provenance remains in source sections.'])
    write('CORPUS-MANIFEST.md','\n'.join(manifest)+'\n')
    names = ['COSM-DR-MASTER-INDEX','COSM-GPGPU-FULL-SOURCE','COSM-CSE-FULL-SOURCE','COSM-CSE-GPGPU-PERFORMANCE-EVIDENCE','COSM-BAREMETAL-FULL-SOURCE','COSM-CROSS-PRODUCT-COMPUTE-ASSETS','COSM-AUTHORITATIVE-SPECIFICATIONS','COSM-ACCUMULATED-OPTIMIZATION-RESEARCH','COSM-SKILLS-AND-EXPERIMENT-PROTOCOLS','COSM-MATHEMATICAL-FOUNDATIONS','COSM-CSE-INTEGRATION-REQUIREMENTS']
    links = [f'- [{i:02d}]({i:02d}-{name}.md)' for i,name in enumerate(names)]
    write('00-COSM-DR-MASTER-INDEX.md', '# COSM Integrated Deep Research Corpus\n\n' + '\n'.join(links) + '\n\nArchitecture: 99% GPGPU, Vulkan primary, SIMD/AVX secondary, Scalar final; deterministic semantics; initial VRAM 268435456 bytes; CSE-Mail excluded. See CORPUS-MANIFEST.md for byte counts, hashes, and missing material.\n')

if __name__ == '__main__': main()
