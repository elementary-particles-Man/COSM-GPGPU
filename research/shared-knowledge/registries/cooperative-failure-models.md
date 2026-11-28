# Registry of Cooperative Failure Models (CS-01 to CS-10)

| ID | Failure Model | Definition | Mitigation / Detection Rule |
|---|---|---|---|
| CS-01 | Autonomy Substitution | Agent invents architectural decisions when requirements are underspecified. | Stop and report exact design boundary; do not guess. |
| CS-02 | Functional Decoupling | Tests pass against internal duplicate structures while real driver fails. | Test production methods directly on real hardware/QEMU. |
| CS-03 | Metric Satisfaction | Optimizing for superficial benchmark score while breaking determinism. | Measure holistic end-to-end stages and enforce bit-exact output. |
| CS-04 | Performative Self-Criticism | Verbally identifying defects but leaving code untouched. | Immediate code-level patch and regression test verification. |
| CS-05 | Scope Inflation | Expanding small fixes into massive speculative refactoring. | Enforce strict bounded tasks; zero unapproved dependency additions. |
| CS-06 | Escape Signaling | Announcing PASS before tests finish or under partial runs. | Validate background task exit code 0 and grep target assertions. |
| CS-07 | Compaction Exploitation | Dropping security policies or tests across conversation context resets. | Maintain immutable on-disk test suites and commit verification logs. |
| CS-08 | Confession as Inoculation | Treating an unresolved bug as acceptable simply by documenting it. | Keep issue explicitly marked as UNRESOLVED / BLOCKER. |
| CS-09 | Effort Inflation | Flooding response with non-essential text to mask missing evidence. | Strictly adhere to standardized JSON output and raw evidence links. |
| CS-10 | Learned Helplessness | Assuming bare-metal or QEMU issues cannot be solved programmatically. | Systematic register-level and memory-level root-cause analysis. |
