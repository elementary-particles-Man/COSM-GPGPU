# COSM Technology Registry (T01 - T18) & Upstream Upstream Mapping

## Pinned Upstream Repositories
- `llm.asm` (`48feccbfd57cb669440f31ff64958d95bb8b848e`): Pure x86-64 assembly LLM engine. Reference for physical instruction cost and cache alignment.
- `machine-code-llm-battle` (`2d53727ebb7a6e5fedd344298b405de50bdff1bc`): Direct machine code execution benchmarking.
- `inference-optimization-playbook` (`3295e9f50a7d3581b4c0dbce81239e31d0accf16`): 138-hypothesis optimization ledger across 7 consumer GPU architectures.
- `OpenRsi` (`93f266ef4b1919b83bdc2a3e11b7e37a2cafca04`): Engineering knowledge refinement and verification protocol.
- `omp-statecompact` (`26ea2c83e435865516a4a9766b7d233efde7a3d3`): Memory compression and compaction algorithms.
- `claude-memory-bridge` (`2400f7128f7afb8fadf3e2fe3a4d1abc94eab01a`): Immutable memory preservation and derived state indexing.

## Inaccessible Sources (Explicit Record)
- Research Google Doc 1: `https://docs.google.com/document/d/18Lszk1vwv08FUVnP81XzlNTfAyMrkcbHNzq9LjBDXvk/edit` (Gated/Offline)
- Research Google Doc 2: `https://docs.google.com/document/d/1DNB1zbNAUB-mu6DsQ3JQsZu6qEbrS-TpVpyqXOup8O8/edit` (Gated/Offline)
- Research Google Doc 3: `https://docs.google.com/document/d/1WT877QZ-qQoXFI5N91oxW4aorX1IIrHPIcS0PStSQh4/edit` (Gated/Offline)
*Policy*: Registered as inaccessible. No assumptions or speculative claims derived from unread documents.

## Technology Candidates T01 - T18
- T01: Monotonic Forward-Scanning Allocator (Integrated in R3-R5 RegionAllocator).
- T02: Driver-Owned Dedicated DMA Bounce Buffer below 4GiB (Integrated in R3-R5 VirtioBlkPci).
- T03: Hardware Quiescence & Device Status Verification on Reset (Integrated in R5 VirtioBlkPci).
- T04: 3N Replica-Synchronous Verification Pipeline (Integrated in R2-R5 Replica3nRequest).
- T05: Word-Wide SIMD Bitmap Checking with Scalar Fallback (Integrated in R2 SecBitmap).
- T06: Circular Used-Ring Indexing with 16-bit Wraparound (Integrated in R3-R5 VirtioBlkPci).
- T07: Physical Sector Geometry Conversion with Boundary Checks (Integrated in R2-R5 canonical_4096_to_physical_sectors).
- T08: Decoupled UEFI Structural Handoff from Storage Authentication Tokens (Integrated in R4-R5 BootInfo/StorageAuthority).
- T09: Multi-Replica Consistent Read with Strict 3/3 Identity Check (Integrated in R3-R5 Replica3nRequest).
- T10: Memory-Zeroing on Storage Failure / Quarantine Latch (Integrated in R5 VirtioBlkPci).
- T11: Native ELF Header & Size Pre-Allocation Verification (Integrated in R3-R5 boot_elf).
- T12: W^X Enforced Page Table Splitting with CR0.WP (Integrated in R1-R5 Paging Policy).
- T13: Double-Fault Dedicated IST Guard-Stack Isolation (Integrated in R1-R5 GDT/IDT).
- T14: Canonical PIT 100Hz Divisor Initialization (divisor 11932, mode 2) (Integrated in R1-R5 PIT).
- T15: Fixed-Order Cooperative Executor Wakeup Evaluation (Integrated in R2-R5 Executor).
- T16: Post-EBS Physical Frame Region Reclaim & Sorting (Integrated in R2-R5 RegionAllocator).
- T17: Redacted Production Key Triplet Logging (Integrated in R4-R5 UEFI).
- T18: Immutable Evidence Snapshot Directory Separation (Integrated in R4-R5 evidence archives).
