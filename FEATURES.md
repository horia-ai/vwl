# VWL Feature Matrix — Built vs Ongoing

This document tracks what is **actually built and tested** on disk right now versus what is **in progress** or **planned**, plus known operational limitations.

---

## ✅ Built & Verified (`B0–B5` + Early `M0`)

### Bootstrap Foundations (`B0–B5`, Closed Issues `#248–#264`, `#283–#286`, `#289`)
- **Core Git & Proof-Carrying Task DAG (`vwl-core`)**:
  - Immutable `Task` admission with `TaskSkeptic` rejection of conversational/subjective acceptance criteria (`vwl spec new`, `vwl spec from-issue`, `vwl spec repair`, `vwl spec split`).
  - Deterministic `ReplayEngine::replay` reconstructing confirmed WorkUnits and canonical head strictly from Git + `.vwl/ledger/`.
  - Content-addressed `Proof`, atomic `WorkUnit`, and `DecisionEngine` verdicts (`Confirmed`, `Rejected`, `Pending`).
  - Non-bypassable static validator gates via `.vwl/gates.yaml` and `.git/hooks/pre-commit` (`vwl verify precommit`).
- **Cryptographic Identity & Fencing (`B1–B2`)**:
  - Ed25519 `NodeKeypair`, X25519 `EncryptionKeypair`, domain-separated `KeyDomain`, `KeyEnvelope`, and ChaCha20-Poly1305 encrypted `RuntimeLedgerStore` with `CheckpointRecovery` & tamper/chain-break detection.
  - Atomic `ClaimLeaseStore` (`CAS` locking + `fencing_token` checks blocking stale submissions).
  - Bounded agent isolation (`PdkSession`, `ContextBuilder`, `SandboxProfile`, `TreeStabilityGuard`, scrubbing `SCRUBBED_SENSITIVE_ENV_VARS` — verifier receives **0** implementer chat tokens).
  - Signed `ExecutionReceipt` supervision via `ExecutionSupervisor`.
- **Hardened Verification (`B3`)**:
  - `ReceiptVerifier` & `ReceiptQuarantineStore` (`Valid`, `ResultFailure`, `EvidenceFailure`, `IntegrityFailure`).
  - 8 versioned base `RolePlan` workflows (`vwl.developer/v1` requiring `tdd_red -> tdd_green -> refactor_precommit` unless `docs_only` exception applies), monotonic `RolePlanExtension` validation, `WaiverRecord`, and `LedgerVerifier`.
  - `IndependentVerifier` dual-path recomputation over raw Git `ls-tree`, raw receipt digests, leases, `RolePlan` steps, and `Proof`s (`vwl verify independent <candidate>`).
- **Governed Autonomous Runtime Pipeline (`B4–B5`)**:
  - `TriageEngine` (10 `TriageOutcome`s, grounded `IssueIntakeProof`, segregated routing into `TypedQueueStore`).
  - `SemanticProofGroundingChecker` (rejects bare `"PASS"` or ungrounded file/receipt citations).
  -Isolated `ChallengerEngine` loop (`vwl verifier --specialist challenger`).
  - Deduplicated `HumanQueue` escalations & `ResumeToken` continuity (`vwl escalate {raise, list, answer}`).
  - Stale-base/conflict-aware `CompositionEngine` (`vwl compose`) and linear CAS `Canonicalizer` targeting `agent-main` by default (`STALE_PARENT` rejection, explicit human `vwl promote main`, `vwl branch`).
  - Idempotent `InitPipeline` (`vwl init`) + 12-predicate `DoctorEngine` (`vwl doctor` -> `READY_FOR_GOVERNED_WORK`, `funds_moved=0`).
  - Multi-harness skill installer (`vwl skill list|install` across `.vwl`, `.opencode`, `.claude`, `.gemini`, `.github/copilot-instructions.md`) — 15 built-in skills.
  - End-to-end B5 self-hosting proof test (`crates/vwl-core/tests/b5_selfhost_e2e_tests.rs`).

### Early `M0 — Trustworthy WOW Proof` (Implemented & Ledger-Confirmed)
- **`M0-TELEM-001` (`#299`, Confirmed)**:
  - `ExecutionRecipe` & secret-safe `CapabilityUse` DTOs (`TelemetryStore`, redacting Bearer/API keys/`SECRET=`/`TOKEN=` patterns and storing `"unknown"` when provider tokens/cost are unavailable).
  - Zero-backend ledger-derived `TelemetryProjector` & `vwl metrics [all|node|wu|skill|mcp|tool|model|roleplan] [--json]` strictly enforcing `USED_IN` / `ASSOCIATED_WITH` (`ASSOCIATION_ONLY_NOT_CAUSATION`).
  - `npx` launcher binary SHA-256 & `--version` verification (`inspectVwlBinary`, `verifyBinaryContract`, `vwl --npx-info` in `packages/vwl/bin/vwl.js`).
- **`M0-CRYPTO-001` (`#287`, Confirmed)**:
  - Multi-Node `PdkEpochManager` Git `KeyEnvelope` distribution, epoch rotation (`PDK-N -> PDK-(N+1)`) excluding revoked Nodes from future epochs while keeping prior epoch decryption, `OrgRecovery` key-loss drill, and signing/encryption domain separation checks.
  - Non-destructive declarative GitHub IaC planner & applier (`vwl github plan` / `vwl github apply`) classifying `KEEP / ADOPT / EXTEND / CONFLICT / CREATE` without overwriting conflicts, plus drift detection.

---

## 🚧 Ongoing in `M0 — Trustworthy WOW Proof`
Tracked on [GitHub Project #1](https://github.com/orgs/horia-ai/projects/1) under milestone `M0 — Trustworthy WOW Proof`:
- **`M0-EXT-001` (`#267`)**: Signed base RolePlan policy packages (`spec/default`, `developer/default`, `validator/default`), monotonic Project extension rejection on weakening, `vwl doctor` token scope & recovery custody warnings.
- **`M0-AUTO-001` (`#265`)**: Multi-Node single-host autonomous execution (`vwl node run`), manual/autonomous queue convergence, GitHub `vwl:needs-human` comment escalation polling, webhook/poll deduplication, self-loop suppression.
- **`M0-REG-001` (`#290`)**: Hierarchical causal-tree `Validator:Regression` engine in isolated sandboxes (`PASS` subtree pruning, leaf attribution, `COMPOSITION_INTERACTION` detection, `RegressionAttributionProof`).
- **`M0-OBS-001` (`#291`)**: Customer ledger projections (`vwl ledger`, `vwl audit`, `vwl why <commit>`) with role-scoped visibility + zero-backend causal-slice `/support` redaction bundles.
- **`M0-PAGES-001` (`#295`)**: Additive `/vwl/` Repo Pages projection template, read-only local bridge, `vwl login` (`GitHubPrincipal` capability filtering), CLI/Pages deterministic parity.
- **`M0-ADV-001` (`#266`)**: Automated M0 Adversarial Attack & Recovery suite (8 security/recovery vectors).
- **`M0-DEMO-001` (`#268`)**: Complete M0 External WOW live proof walkthrough (with zero blockchain/licensing/Stripe/`WORK`/Org ACL prerequisites).

---

## 🗺️ Planned Post-`M0` Milestones (`M1–M7`)
*Note: Prototype economic state machine, Foundry EVM differential tests (`contracts/`), Stripe MCP service (`packages/stripe-mcp`), DEX UI guide, and v2.3 incident ripple commands exist in early bootstrap form, while production network/settlement rollout is gated after M0:*
- **`M1`**: OSS / Private Team distribution, GitHub App & CI attestation.
- **`M2–M4`**: Cross-node `REP` scoring, federated P2P verification routing, escrow & bounty marketplace.
- **`M5–M7`**: `WORK`/USDC settlement, DEX liquidity, incident ripple SLA enforcement, autonomous network settlement.

---

## ⚠️ Known Limitations & Honest Gaps Right Now
1. **NPX Standalone Fallback vs Native Rust Binary**: `@horia-ai/vwl` (`packages/vwl/bin/vwl.js`) delegates to the compiled Rust `vwl` binary (`$PATH`, `target/release/vwl`, `target/debug/vwl`, or `cargo run`). If a machine has neither a `vwl` binary nor `cargo` toolchain installed, `runNodeFallback` only covers basic commands (`--help`, `status`, `spec`, `wu`, `wallet`/`rep`, `init`/`bootstrap`, `verify precommit`) — advanced Rust commands (`doctor`, `metrics`, `verify independent`, `github plan|apply`, encrypted `RuntimeLedgerStore`) require native Rust `vwl` (`.github/workflows/publish-package.yml` does not yet bundle multi-OS native binaries inside the npm tarball).
2. **GitHub Live API vs Snapshot IaC**: `vwl github plan` / `vwl github apply` currently operate against `.vwl/github_state_snapshot.yaml` offline unless live GitHub API sync is wired for rulesets/Project fields.
3. **Antigravity IDE Skill Discovery**: Antigravity discovers workspace skills under `.agents/skills/` (in addition to `AGENTS.md` and `.agents/hooks.json`), whereas `vwl skill install --harness gemini` historically targeted `.gemini/skills/` (Gemini CLI).
