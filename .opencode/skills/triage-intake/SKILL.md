---
name: triage-intake
description: Validator:Triage front-door protocol (/triage) for grounded IssueIntakeProof classification and segregated queue routing
---

# Validator:Triage Front-Door (/triage)

1. Never route external issues straight to Development.
2. Claim a `TriageSlot` via `vwl triage <issue> [--file ...] [--repro ...]`.
3. Ground classification against existing repository files or reproducer commands and emit `IssueIntakeProof` + `vwl.triage/v1` `RoleWorkLedger`.
4. Route `READY_FOR_SPEC` strictly to `SPEC_QUEUE` and ambiguous intent to `HUMAN_QUEUE` (`HumanEscalation`).
