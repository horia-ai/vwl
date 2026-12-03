# VWL Architecture: Separation of Concerns

The Virtual Work Ledger (VWL) is structured around strict separation between the **Mutable Discovery Plane**, the **Cryptographic Authoritative Plane**, and the **Financial Settlement Plane**.

```
┌────────────────────────────────────────────────────────┐
│             Mutable Discovery Plane (GitHub)           │
│  - Issues / Topics (topic:vwl-project, vwl-role)      │
│  - PRs, Comments, Projections                          │
│  * ZERO Financial or Authoritative Execution Power     │
└───────────────────────────┬────────────────────────────┘
                            │ Projections & Events
                            ▼
┌────────────────────────────────────────────────────────┐
│           Authoritative Cryptographic Plane            │
│  - Local Append-Only Ledger (.vwl/ledger/)             │
│  - Immutable Task, WorkUnit, Proof, Decision DTOs      │
│  - Ed25519 Signed Objects & Replay Engine              │
└───────────────────────────┬────────────────────────────┘
                            │ Dual-Signed Attestations
                            ▼
┌────────────────────────────────────────────────────────┐
│               Financial Settlement Plane               │
│  - Local Economic State Machine (Gate 5)               │
│  - Smart Contracts: NodeRegistry, Escrow, Vesting      │
│  - Stripe / Fiat Onramp Provider (Gate 9 MCP)          │
└────────────────────────────────────────────────────────┘
```

## 1. Plane Separation Guarantees

1. **GitHub is Projection, Not Authority**:
   - Anyone can edit an issue title or add a label on GitHub.
   - However, GitHub has **zero authority** over VWL state transitions or smart contract escrows.
   - All state transitions require signed cryptographic objects stored in the append-only ledger (`.vwl/ledger/`).

2. **Zero Model Authority**:
   - AI models and LLMs cannot confirm or reject a Work Unit directly.
   - Verification proofs are generated deterministically by running acceptance commands.
   - The Decision Engine evaluates proofs against explicit policy (all required PASS $\to$ CONFIRMED; any FAIL $\to$ REJECTED).

3. **Replay Portability**:
   - Every state transition is reproducible. Running `vwl replay` from a fresh checkout derives the exact canonical state.

## 2. Hardened Bootstrap Runtime Architecture (B0–B5)

- **In-Memory PDK & Bounded Projections (`PdkSession`, `ContextBuilder`)**: Project Data Keys are unwrapped via `KeyEnvelope::unwrap_pdk` strictly in process memory, never serialized to agent prompts, and invalidated immediately on revocation or epoch advance. Developers never see held-out validator tests or other nodes' keys; Verifiers receive 0 implementer chat tokens.
- **RolePlans, Receipts & Independent Recomputation**: Every supervised command emits an Ed25519-signed `ExecutionReceipt` (`ReceiptVerifier` classifies `Valid`, `ResultFailure`, `EvidenceFailure`, and `IntegrityFailure`). `LedgerVerifier` enforces 8 immutable base `RolePlan`s (including `vwl.developer/v1` `RED -> GREEN -> REFACTOR`), while `IndependentVerifier` recomputes predicates directly over raw Git trees and receipts.
- **Role Pipeline & Linear Canonical Git**: `/triage` emits `IssueIntakeProof` -> `SPEC_QUEUE` -> atomic `ClaimLease` CAS -> supervised WorkUnits -> grounded `SemanticProof` + blind `ChallengerEngine` -> `CompositionEngine` -> linear expected-parent CAS onto `agent-main` (`STALE_PARENT` triggers `RE_EXECUTE`, zero silent rebase/merge/force-push) -> human `vwl promote` (`agent-main -> main`).
