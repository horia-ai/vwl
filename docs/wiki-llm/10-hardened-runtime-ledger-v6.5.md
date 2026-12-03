# VWL Hardened Runtime Ledger & Capability Telemetry (v6.5 Architecture)

> Canonical synthesis of **VWL v6.5** Sections `0–327`: Runtime Ledger, Adversarial Hardening (`B0–B5`), Trustworthy WOW Proof (`M0`), and Post-M0 Economic/Network Phases (`M1–M7`).

---

## 1. Canonical Milestone Boundaries (`B0–B5`, `M0–M7`)

| Milestone | Scope & Exit Criteria |
|---|---|
| **B0–B1** | Canonical Git/Ledger integrity, Proof-Carrying Task DAGs, deterministic Replay, `ClaimLease` fencing, P2P verification basics. |
| **B2** | Bounded PDK-style agent execution (`ExecutionSupervisor`, Ed25519 receipts, `Sandbox`, `ContextBuilder` hard token/byte/slice budgets, path-scoped worktree isolation). |
| **B3** | Receipt integrity verification & quarantine (`ReceiptVerifier`), ordered `RolePlan` workflows & monotonic extensions (`tdd_red -> tdd_green -> refactor_precommit`), `IndependentVerifier` dual-path recomputation. |
| **B4** | Bounded `TriageEngine` & typed queues, grounded `SemanticProof`, `ChallengerEngine`, deduplicated `HumanQueue` escalations, stale-base-aware `CompositionEngine`, `Canonicalizer` (`agent-main` default, linear CAS `STALE_PARENT`, explicit `promote`), `InitPipeline` + 12-predicate `DoctorEngine` (`READY_FOR_GOVERNED_WORK`). |
| **B5** | **Self-Hosting Exit**: Complete local autonomous governed loop end-to-end across OpenCode / Gemini / Claude / Copilot harnesses with synced docs, skills, and ledger proofs — zero M1–M6 dependency. |
| **M0** | **Trustworthy WOW Proof**: Public demo (`READY_FOR_GOVERNED_REPO_WORK`), zero-token `TelemetryProjector` + `/metrics`, secret-safe `ExecutionRecipe` & `CapabilityUse`, `npx @horia-ai/vwl` launcher, cryptographic proof receipts, GitHub Pages evidence dashboard, adversarial verification proofs. **Zero blockchain, Stripe, WORK, licensing, or Org ACL required.** |
| **M1** | Open-Source / Private Team Distribution, GitHub App & CI attestation, external maintainer adoption. |
| **M2–M4** | Cross-node reputation (`REP`), federated P2P verification routing, escrow & bounty marketplace. |
| **M5–M7** | Tokenized settlement (`WORK`/USDC), DEX liquidity, incident ripple SLA enforcement, full DAO/network autonomy. |

---

## 2. Hardened Execution & Verification Contracts (`B2–B5`)

- **Fail-Closed Agent Boundaries**: Implementers and Verifiers only see bounded projections built by `ContextBuilder` (`PdkSession`), execute inside cleanroom `Sandbox` environments with scrubbed secrets, and emit signed `ExecutionReceipt` artifacts via `ExecutionSupervisor`.
- **No Unfounded "PASS" Claims**: `SemanticProofGroundingChecker` rejects bare assertions and verifies every acceptance item binds to real workspace files and valid cryptographic execution receipts. `ChallengerEngine` attempts structured falsification before confirmation.
- **RolePlan Ordering & Exceptions**: `vwl.developer/v1` enforces `tdd_red -> tdd_green -> refactor_precommit` unless a declared `docs_only` waiver applies; `RolePlanExtension` checks guarantee monotonic safety guarantees.
- **Independent Parity**: `IndependentVerifier` (`vwl verify independent <candidate>`) recomputes raw Git `ls-tree` digests, raw receipt signatures, lease validity, and `RolePlan` compliance independently of the primary decision engine.
- **Linear Canonicalization**: `Canonicalizer` updates `agent-main` (never pushing to `main` silently), rejects out-of-date bases with `STALE_PARENT`, routes composition conflicts to `RepairQueue`, and records signed `PromotionEvent` lineage on explicit `vwl promote`.
- **Readiness & Self-Checks**: `vwl init` and `vwl doctor` validate 12 predicates with `funds_moved=0`, transitioning repositories to `READY_FOR_GOVERNED_WORK`.

---

## 3. Capability Provenance & Zero-Backend Telemetry (`M0`)

- **`ExecutionRecipe`**: Records deterministic execution provenance (`model`, `provider`, `reasoning_effort`, active `skills`, `mcps`, `tools`, wall-clock duration, and `tokens`/`cost` marked `"unknown"` whenever provider telemetry is unavailable — never fabricated).
- **Secret-Safe `CapabilityUse`**: Idempotent capability usage records scrubbed against environment secrets and credential patterns before hitting disk.
- **Ledger-Derived `TelemetryProjector` & `/metrics`**: Zero-backend aggregation over confirmed ledger events across `node`, `WU`, `skill`, `mcp`, `tool`, `model`, and `roleplan` dimensions.
- **Epistemic Guardrail**: Associations strictly report `USED_IN` / `ASSOCIATED_WITH`; correlation never falsely asserts `CAUSED`.
- **`npx`-First Distribution**: `@horia-ai/vwl` npm wrapper orchestrates local binary discovery/execution while preserving Rust (`vwl-core`) as single authoritative state engine.

---

## 4. Multi-Harness Refresh, Node Registration & Role-Scoped MCP Isolation (`M1 #271 / #303–#305`)

- **Registered Node Modes (`vwl node init`)**:
  - `spec_writer` (`vwl.spec/v1`), `developer` (`vwl.developer/v1`), and `validator` (`vwl.validator_review/v1` with specialist roles `triage`, `regression`, `integration`, `spec_drift`, `security`, `challenger`).
- **Unified Non-Destructive Refresh (`vwl harness refresh` / `vwl skill install all`)**:
  - Supports `opencode`, `claude`, `gemini`, `antigravity`, `copilot`, `codex`, and `all`.
  - Refreshes all 15 `SKILL.md` modules, slash-command prompts (`/spec`, `/triage`, `/doctor`, `/promote`), isolated subagents, merged `.agents/hooks.json` & `.git/hooks/pre-commit` hooks (fenced `# VWL:PRECOMMIT:START..END`), and fenced markdown instructions (`.github/copilot-instructions.md`, `AGENTS.md`) without overwriting user entries.
- **Role-Scoped Secret Isolation (`.vwl/mcp/*.json` & Harness MCPs)**:
  - Generates separate profiles for `spec-writer.json` (`github` MCP via `${GH_TOKEN}`), `developer.json` (zero payment/recovery secrets), `validator.json` (zero implementer memory/payment secrets), and `operator-treasury.json` (`vwl-stripe`, isolated for Treasury/Operator profiles only).
  - Merges non-destructively into `.mcp.json` (Claude), `opencode.json` (OpenCode), `.vscode/mcp.json` (Copilot), `.codex/config.toml` (Codex), and `.vwl/mcp/gemini-mcp.json` (Gemini/Antigravity).

## 5. Node Key Custody & Linked Worktrees

- **Never committed**: `.vwl/identity/node.key`, `.vwl/nodes/*/signing.key`, `.vwl/nodes/*/encryption.key`, and `.vwl/org/` (recovery key) are gitignored. Public `credential.yaml` / `profile.yaml` stay tracked so other nodes can verify signatures.
- **Worktree reuse**: a linked worktree (e.g. `.vwl/worktrees/<task>`) does not contain ignored files. Key lookups (`NodeRegistryStore::load_keypair`, `vwl node sign`, treasury/engagement signing) fall back to the main checkout resolved via `git rev-parse --git-common-dir` (`GitInspector::main_checkout_root`) only when the local key is absent. Never run `vwl node init` inside a worktree; it would mint a different identity.
- **Permanent key home (`M1-KEYS-001` #309)**: new nodes write their keys to `$VWL_HOME/keys/<project-id>/` (default `~/.vwl/keys/<project-id>/`, dirs 0700, files 0600; `<project-id>` = hash of the repo's root commit, identical for every clone/worktree). Lookup order: key home -> repo-local `.vwl/` -> main checkout. `VWL_HOME=off` restores repo-local-only behavior.
- **`vwl node keys`**: `status` (where each key lives + risks, also surfaced as `[WARN]` in `vwl doctor`), `migrate` (copy existing repo-local keys into the key home), `backup --out <file>` (Argon2id + ChaCha20-Poly1305 bundle, passphrase from `VWL_BACKUP_PASSPHRASE` only), `restore <file>` (never overwrites existing keys). VWL cannot recover lost keys; keep the encrypted bundle offline.
- **Isolation unchanged**: `ContextBuilder` still strips `signing.key` paths from sandboxed/verifier contexts; the fallback applies only to the operator's own trusted CLI process.

## 6. Durable WorkUnit Handoff (`M0-HANDOFF-001` #308, spec v6.6 §328–339)

A WorkUnit is durable; an Execution (`<WU>-EX-<n>`) is one bounded attempt; model/harness sessions are disposable. Quota, context or process loss interrupts an Execution, never the WorkUnit.

- **Records**: `.vwl/ledger/handoffs/<WU>/<WU>-EX-<n>.yaml` (`ExecutionCheckpoint`): node, harness, model, base sha, fence, per-predicate status, outstanding external effects, context notes, interruption class (`QUOTA_EXHAUSTED`, `RATE_LIMITED`, `CONTEXT_EXHAUSTED`, `MODEL_UNAVAILABLE`, `HARNESS_EXITED`, `NODE_OFFLINE`, `PROCESS_CRASHED`, `MANUAL_PAUSE`, `POLICY_BUDGET_EXHAUSTED`, `UNKNOWN_EXTERNAL_EFFECT`).
- **CLI**: `vwl claim` -> `vwl wu begin <wu> --node N --harness H` -> `vwl wu checkpoint <wu> --reason QUOTA_EXHAUSTED --verified name=receipt --partial name --unknown-effect op=desc --note ...` -> `vwl wu handoff <wu> --node N --harness H2 [--model M]` -> `vwl wu reconcile <wu> <op> --status applied|not-applied` -> `vwl wu lineage <wu>`.
- **Rules enforced**: `VERIFIED` requires a receipt digest (no prose trust); verified evidence is reused only when the canonical base is unchanged (else `stale_parent` and everything re-executes); `PARTIAL` is context only; any `UNKNOWN` effect holds the resume (`UNKNOWN_EFFECT_HOLD`) until reconciled; a resume takes a new fenced lease so late writes from the old fence fail with `STALE_FENCE`; an active Execution cannot be handed off; a stale executor cannot interrupt its successor; REP/credentials are not transferred.
- **Telemetry**: `vwl wu lineage` prints handoff count, interruption reasons, verified steps reused, steps re-executed, stale-parent handoffs.
- **Still open** (tracked in #308): auto-detecting quota exhaustion from harness stderr, `vwl worker` automatic fallback harness policy, model/provider eligibility policy, task-graph claim transfer for cross-Node handoff, M0 end-to-end demo (§337).
