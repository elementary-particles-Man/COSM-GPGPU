# CSE-Mail 正本取り込み — 2026-12-03

CSE-Mailの現行完成版をCOSM-OS向けCSE移植の正本として固定する。Mail側は周辺実装を独立して継続する。元Repositoryは変更しない。

- Source: https://github.com/elementary-particles-Man/COSM-CSE-Mail/tree/b460347aa4623f129498754c665459f44e232e83
- Source commit: `b460347aa4623f129498754c665459f44e232e83`
- Source tree: `a8f85b25a269dd313fdf3e64f6549d202a85e1c9`
- Imported path: `appendix/cosm-cse-mail` (Git submodule, exact commit)
- 503 tracked files, including all source, design, tests, vendored dependencies and evidence. See CSE-MAIL-SOURCE-MANIFEST.json for exact paths and Git blob identities.

## Materialize
```sh
git submodule update --init --checkout -- appendix/cosm-cse-mail
git -C appendix/cosm-cse-mail rev-parse HEAD
git -C appendix/cosm-cse-mail rev-parse HEAD^{tree}
```
The two IDs must match the source commit and tree above. The source is private; use existing authorized Git credentials. Do not expose credentials or use --remote. No branch tracking or implicit update.

## Authority and boundary
- CSE-Mail is the primary CSE implementation, including cryptographic engine, key lifecycle, fixed-length contracts, protected execution, memory-dump resistance and process integrity.
- CSE+TRUE GPU code is a separate historical asset; reconcile against CSE-Mail, never roll back Mail protections.
- Mail is a standalone CPU-oriented Linux/Windows product; do not insert a GPU dependency into Mail.
- COSM-GPGPU/COSM-OS own their port. Preserve all Mail source and tests unchanged; platform-specific peripherals are retained as references, not automatically linked into the OS.
- Before actual porting, read Mail AGENTS.md and its named normative documents and corresponding source/tests. Preserve wire, catalog IDs, 1280/4096, eight-layer chain, key hierarchy, secret lifetimes, integrity and authorization. OS-specific replacements require corresponding verification. No assumption that the GPU provides equivalent protection.
- Current import is a pinned source acquisition, not build/link integration or ASM transcription. Full content review, local checkout, build, hardware verification and independent acceptance have not been performed here.
- Existing ASM development branch and main are left untouched. This import branch starts from b701681fa60d26284cbc489dc7aa912edb4f244e; preserve any unpublished local ASM work when integrating.
