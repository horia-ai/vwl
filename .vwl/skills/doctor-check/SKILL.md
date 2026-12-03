---
name: doctor-check
description: 12-predicate VWL operational readiness diagnostic gate (/doctor -> READY_FOR_GOVERNED_WORK)
---

# VWL /doctor Readiness Gate (/doctor)

Run `vwl doctor` before autonomous execution to verify all 12 readiness predicates (ProtocolProfile, CryptoSuite/PDK, OrgRecovery unwrap, encrypted RuntimeLedger, Checkpoint replay, Queues/FSM, Claims/CAS, 8 Base RolePlans, GitHub IaC projection-is-not-authority, Escalations, Harness adapters, Node eligibility) report `READY_FOR_GOVERNED_WORK`.
