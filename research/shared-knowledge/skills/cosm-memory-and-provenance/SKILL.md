---
name: cosm-memory-and-provenance
description: Immutable source preservation, separation of active state from audit logs, and deterministic derived state reconstruction without loss.
---

# COSM Memory and Provenance Architecture

## Overview
Immutable source preservation, separation of active state from audit logs, and deterministic derived state reconstruction without loss.

## Mandatory Invariants
- Ground every decision in compiled Rust code and verified execution logs.
- Never weaken test assertions or remove regression checks.
- Prevent Cooperative Failure Models CS-01 through CS-10.
- Treat production code paths as primary; never test shadow duplicate implementations.

## Operational Workflow
1. Formulate testable hypothesis anchored in physical constraints.
2. Measure baseline performance or error state before modifying code.
3. Execute minimal, deterministic code changes.
4. Verify complete test suite and record bit-exact evidence.
5. Document outcome (PASS/FAIL/CONDITIONAL) in the permanent ledger.
