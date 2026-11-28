# COSM Engineering Development & Independent Acceptance Protocol

## 1. Hierarchy of Truth
1. Machine-executed code & hardware registers.
2. Verified serial logs & host SHA-256 binary readbacks.
3. Automated test suites executing production code paths.
4. Formal specification and architectural documentation.
5. Agent explanations and design proposals (provisional until compiled and verified).

## 2. Independent Acceptance Criteria
- Implementation authority cannot self-certify completion.
- Tests must execute production functions, never test-only mocks or duplicated shadow algorithms.
- Full end-to-end dataflow must be demonstrated (e.g. UEFI handoff -> Kernel Token -> Storage Gate -> VirtIO hardware -> Host image readback).
- Negative tests and boundary fault injection must be present.
- Every PASS claim must be anchored to concrete file paths, git commit SHAs, and raw execution logs.
