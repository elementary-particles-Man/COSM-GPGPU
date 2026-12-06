# CSE-Mail final authority — 2026-12-06

Supersedes the 2026-12-03 pin and older Mail references for COSM-GPGPU/COSM-OS porting. User confirmed COSM-CSE-Mail is the final CSE encryption/decryption implementation. Mail itself remains a standalone independent product.

- Source commit: `e3835dfd887f4dbe15844778edc64cd9ab0f2b7d`
- Source tree: `c5731275e3767efdff415d65733b90928abd76b9`
- Previous pin: `b460347aa4623f129498754c665459f44e232e83`
- Import path: `appendix/cosm-cse-mail` (pinned private Git submodule)
- 533 tracked blobs; exact metadata in CSE-MAIL-SOURCE-MANIFEST.json. No private file contents copied to public repository.

Preserve all unpublished local work, including submodule work. Check clean submodule status before switching its checkout. Integrate only the authority update commit, not wholesale replacement of the local branch. Use existing authorized Git credentials; never use --remote or force checkout.

```sh
git submodule update --init --checkout -- appendix/cosm-cse-mail
git -C appendix/cosm-cse-mail rev-parse HEAD
git -C appendix/cosm-cse-mail rev-parse HEAD^{tree}
```

Both IDs must match above. Read Mail AGENTS.md and named current normative documents, current source and tests. Distinguish design statements from physically accepted implementation. The current pin is authoritative for CSE algorithm/crypt/decrypt behavior and protection contracts; do not treat every Mail peripheral as required OS implementation. Never change Mail to fit older GPU assets. Historical CSE+TRUE source/experiments remain private read-only technology references. Preserve fixed units, eight layers, exact key/context/chain/catalog semantics, authorization, isolation and cleanup; no unapproved wire or cryptographic change. Old KATs cannot stand in for current KATs. This update changes only metadata and gitlink, not Mail source, GPGPU executable code, or implementation coverage.

Current order: FT03-CSE-MAIL-013.json. It supersedes 012-B as a development destination; 012-A result collection remains valid.
