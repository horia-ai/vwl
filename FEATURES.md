# VWL Feature Matrix — Built vs Ongoing

This document tracks what is **actually built and tested** on disk right now versus what is **in progress** or **planned**, plus known operational limitations.

---

## ✅ Built & Verified (`B0–B5` + `M0`)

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

### `M0 — Trustworthy WOW Proof` (Implemented & Ledger-Confirmed, `#265–#268`, `#287`, `#290`, `#291`, `#295`, `#299`)
- **`M0-TELEM-001` (`#299`, Confirmed)**:
  - `ExecutionRecipe` & secret-safe `CapabilityUse` DTOs (`TelemetryStore`, redacting Bearer/API keys/`SECRET=`/`TOKEN=` patterns and storing `"unknown"` when provider tokens/cost are unavailable).
  - Zero-backend ledger-derived `TelemetryProjector` & `vwl metrics [all|node|wu|skill|mcp|tool|model|roleplan] [--json]` strictly enforcing `USED_IN` / `ASSOCIATED_WITH` (`ASSOCIATION_ONLY_NOT_CAUSATION`).
  - `npx` launcher binary SHA-256 & `--version` verification (`inspectVwlBinary`, `verifyBinaryContract`, `vwl --npx-info` in `packages/vwl/bin/vwl.js`).
- **`M0-CRYPTO-001` (`#287`, Confirmed)**:
  - Multi-Node `PdkEpochManager` Git `KeyEnvelope` distribution, epoch rotation (`PDK-N -> PDK-(N+1)`) excluding revoked Nodes from future epochs while keeping prior epoch decryption, `OrgRecovery` key-loss drill, and signing/encryption domain separation checks.
  - Non-destructive declarative GitHub IaC planner & applier (`vwl github plan` / `vwl github apply`, including `--live` REST API mode for labels & rulesets) classifying `KEEP / ADOPT / EXTEND / CONFLICT / CREATE` without overwriting conflicts, plus drift detection.
- **`M0-EXT-001` (`#267`, Confirmed)**:
  - Signed base `RolePlan` policy packages (`spec/default`, `developer/default`, `validator/default`) verified via `PolicyPackageRegistry`, monotonic `ProjectPolicyExtensionConfig` enforcement blocking weakening of mandatory base steps, and `DoctorEngine` diagnostics for token scope least-privilege & recovery key custody.
- **`M0-AUTO-001` (`#265`, Confirmed)**:
  - Decoupled local Node autonomy (`vwl node autonomy <node> <manual|autonomous|paused>`, `vwl node run`) converging on segregated `TypedQueueStore` + atomic `ClaimLeaseStore` CAS without affecting cryptographic eligibility.
  - Hardened `GithubEventIngress` deduplicating webhook + poller deliveries, suppressing `vwl-bot` self-loops unless `DerivedIntent`, and resuming `Waiting` `EscalationEngine` questions from `vwl:needs-human` comments, plus `DoctorEngine` GitHub projection drift warnings.
- **`M0-REG-001` (`#290`, Confirmed)**:
  - `RegressionValidator` causal-tree search running strictly in isolated temporary `git worktree` sandboxes (`GitWorktreeProbeEvaluator`) — never mutating canonical Git refs (`agent-main`).
  - Precondition-checked `PASS` isolated subtree pruning (`FLAKY` / `DEPENDENCY_INVALID` / `PROBE_INVALID` never prune), leaf attribution (`INTRODUCED` / `CONTRIBUTED`), dependency- & shared-file-prioritized `COMPOSITION_INTERACTION` detection within probe budget (`UNKNOWN` on exhaustion), and tamper-evident `RegressionAttributionProof` persisted in `.vwl/ledger/regressions/` (`vwl regression analyze|list|show`).
- **`M0-OBS-001` (`#291`, Confirmed)**:
  - Role-scoped customer ledger projections (`vwl ledger`, `vwl audit`, `vwl why <commit>`) separating `OrgOwner`/`OrgAdmin`/`ProjectAdmin`/`ProjectAuditor`/`NodeOperator`/`Node` vs zero-authority `VendorSupport` while preserving access across hot/cold `RoleWorkLedgerStore` archival.
  - Object-scoped zero-backend causal-slice `/support` bundles (`vwl support <object> --level diagnostic|evidence|source --approve`) enforcing secret redaction, sensitive path exclusion, and explicit customer approval before export.
- **`M0-PAGES-001` (`#295`, Confirmed)**:
  - Non-destructive additive Repo Pages installer (`vwl pages install --namespace vwl`, `vwl pages sync`, `vwl pages status`) preserving existing customer `docs/` while serving parity-digested read-only projections (`/vwl/`).
  - Read-only localhost prototype bridge (`PagesBridge::handle_request`, `vwl pages bridge-query`) blocking all non-GET mutations (`405 PAGES_CANNOT_MUTATE_CANONICAL_AUTHORITY`), CSRF/Origin checks, `vwl login` capability mapping without storing raw tokens/PDKs, and `DoctorEngine` `PAGES_PROJECTION_DRIFT` checks.
- **`M0-ADV-001` (`#266`, Confirmed)**:
  - Comprehensive 8-vector adversarial integration suite (`crates/vwl-core/tests/m0_adv_tests.rs`): blocking bare PASS assertions, stale/missing/replayed/tampered `ExecutionReceipt`s, tampered encrypted `RuntimeLedgerStore` segments, ungrounded `SemanticProof`s, stale `ClaimLease` fencing tokens across simulated `SIGKILL` replacement recovery, sandbox out-of-worktree escapes, and GitHub/Pages authority bypass attempts.
- **`M0-DEMO-001` (`#268`, Confirmed)**:
  - Complete M0 External WOW end-to-end proof (`crates/vwl-core/tests/m0_demo_tests.rs`): fresh repo bootstrap (`READY_FOR_GOVERNED_WORK`, zero M1–M6 external dependencies) -> Issue #101 -> Triage -> Escalation -> Human comment resume -> Parallel Devs -> Bad candidate refused -> Repair verified with RED/GREEN/REFACTOR receipts -> Linear `agent-main` CAS + `STALE_PARENT` recovery -> Regression attribution -> Telemetry `/metrics` + `/ledger` + `/why` + `/vwl/` Pages parity -> bare clone `vwl replay` reconstruction.

---

### `M0` final build (this phase: real agents, harness-first loop, custody) — Implemented & Verified
Every item below was delivered through the governed loop (claim -> isolated worktree -> TDD -> candidate -> independent `vwl verify acceptance`/`vwl validate` on a clean checkout -> Confirmed); several were implemented by a real opencode agent (`vwl dev`).
- **Real verification**: `vwl verify acceptance <task> [--candidate] [--setup "npm ci"]` and the verifier worker run task acceptance commands on the candidate in a clean detached worktree (never the live tree), record real PASS/FAIL Proofs, treat a broken environment as `INFRASTRUCTURE_ERROR` (Pending) and record Inconclusive instead of fabricated Pass. VWL control env vars never leak into candidate commands.
- **Harness-first role loop**: `vwl next|whoami|use|take|finish|validate` + generated `/spec /next /dev /validate` slash commands for every harness; one session = one registered Node (`VWL_NODE`), the Node's mode picks the loop; the same Node cannot validate its own work.
- **Real-agent execution**: `vwl dev` spawns the harness in the task worktree (PWD fixed), role-scoped config isolation (opencode FULL, claude PARTIAL), credential scrubbing on every spawn, no fabricated candidates, task + objective + acceptance in the prompt; claim/lease/Execution bound to the Node.
- **Durable handoff**: `vwl wu begin|checkpoint|handoff|reconcile|lineage` (interruption classes, new generation + fence, receipt-backed reuse, UNKNOWN-effect hold) and automatic pickup by the same Node on another harness or another Node (`CLAIM_CONFLICT` for thieves).
- **Key custody**: `CredentialStore` (macOS Keychain, Linux Secret Service, dir store; file = dev-only fallback), no plaintext private keys with a secure store, `vwl node keys status|migrate [--purge]|backup|restore`, `.gitignore` guard on init, `CRITICAL_SECRET_EXPOSURE` doctor line.
- **Same-host independence**: `HostProvenance`, `IndependencePolicy node|account|domain`, `vwl independence check`, `--require-independence` on validation.
- **Reporting & privacy**: `vwl feedback prepare|verify` (`vwl.report/v1`, sanitized, previewed, local export), `vwl sanitize [--check]`, doctor sanitizer health.
- **Extensions**: `vwl skill add|registry|verify`, `vwl mcp add` (role allowlists, digest pins, env references only), rendered only into allowed role profiles.
- **Operations UX**: `vwl setup [--yes]` (one-command wizard, built by a real agent), `vwl ops list --json` + plain-language friendly errors (`VWL_DETAILS=1` for raw), `vwl demo wow` (10 asserted steps), `docs/INSTALL.md`, `docs/USAGE.md`.

### `M0` final build — In progress / next (wiki v7.4 + v7.5 + v7.6, issues `#375`–`#390`)
v7.7: scoped factory (`#410` scope, `#411` Node autonomy, `#412` wake sources, `#413` governed intake) and HARNESS_OBSERVED assurance (`#397`); M0 exit evidence is real dogfooding (`#414`), not a canned demo.

v7.7 Success Hardened (§598, §619–§668): adaptive assurance (`#424`), WorkAdmission/ChangeSurface (`#425`), WorkGraph/InterferenceGraph frontier (`#426`), validation backpressure + block reasons (`#427`), `vwl eval` suite E0–E5 (`#428`–`#430`), ops metrics (`#431`); D0 comparative benchmark (`#432`–`#435`).
v7.6 reporting isolation: support destination resolver independent of the Project (`#386`), `/regression` intake (`#387`), domain routing (`#388`), Project repo identity fix (`#389`), npm/release distribution (`#390`). Docs: `docs/GETTING-STARTED.md`, `docs/MIGRATION.md`.

`/factory start|pause|status` autonomous loop (`#375`), validation-obligation slots + assurance status (`#376`), raw/coarse Issue path (`#377`), progressive adoption profiles in setup (`#378`), mandatory Project kit + `vwl install status` + `vwl capabilities` + doctor severities (`#379`), namespaced encrypted WorkLedger extensions (`#380`), flexible entry points + ReviewTarget (`#381`), regression authority chain (`#382`), install-and-dogfood variant matrix (`#383`), one capability model with ceilings (`#368`), OS-level sandbox, key rotation/epochs (`#313`), CredentialBroker (`#329`), node recovery bundle (`#330`), `/recovery` (`#331`), report submission (`#327`).

---

## 🚧 Ongoing in `M1` (`Organization Governance`)
- **Started for `#271` / `#270` (Admitted WorkUnits & Priority Issues `#303`, `#304`, `#305`)**:
  - **`M1-HARNESS-REFRESH-001` (`#303`)**: Unified non-destructive `HarnessRefreshEngine` (`vwl harness refresh [--harness all|opencode|claude|gemini|antigravity|copilot|codex] [--role all|spec_writer|developer|validator]` and `vwl skill install all`) idempotently updating all 15 `SKILL.md` skills, role prompts & slash commands (`/spec`, `/triage`, `/doctor`, `/promote`), isolated subagents, merged `.agents/hooks.json` & `.git/hooks/pre-commit` hooks, and role-scoped secret-isolated `.vwl/mcp/*.json` + harness MCP files.
  - **`M1-HARNESS-COPILOT-001` (`#304`)**: Fenced `.github/copilot-instructions.md`, `.github/instructions/vwl-*.instructions.md`, `.github/agents/vwl-*.agent.md`, non-destructive `.vscode/mcp.json`, and `copilot` / `gh copilot` execution in `vwl-cli` & `packages/opencode-harness`.
  - **`M1-HARNESS-CODEX-001` (`#305`)**: `HarnessCapabilityMatrix::for_harness("codex")`, `.agents/skills/` + fenced `AGENTS.md`, non-destructive `.codex/config.toml` MCP merge, and `codex exec` / interactive `codex` worker spawning in `vwl-cli` & `packages/opencode-harness`.
  - **Node Registration (`vwl node init|list|autonomy|run`)**: Full Ed25519/X25519 registration across `spec_writer`, `developer`, and all 6 `validator` specialist roles (`triage, regression, integration, spec_drift, security, challenger`).

---

## 🗺️ Roadmap (wiki v7.3 numbering, supersedes earlier post-M4 numbering)
`B0–B5` foundation -> **`M0` WOW demo (current build target)** -> **`D0` dogfood/harden (release gate)** -> `M1` organization governance -> `M2` fleet autonomy -> `M3` scale + security -> `M4` quality intelligence / Outcomes / REP -> `M5` verified Jobs / Chat -> `M6` network / marketplace -> `M7` commercial licensing / economics -> `M8` industrial scale. Prototype economics (`contracts/`, Stripe MCP) stay behind non-production profiles until `M7`.

---

## ⚠️ Known Limitations & Recently Resolved Gaps
1. **Multi-OS Bundled Native Binaries in npm (`Resolved in CI`)**: `.github/workflows/publish-package.yml` now compiles `linux-x64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` binaries into `packages/vwl/bin/native/` + SHA-256 `manifest.json`, and `vwl.js` loads the bundled binary directly (`Node >= 18.0.0`) before falling back to `$PATH` / `cargo` / `runNodeFallback`. *(When developing locally from an unpublished checkout without a platform binary in `bin/native/`, `runNodeFallback` still only supports basic commands unless `vwl` or `cargo` is present.)*
2. **NPM `postinstall` Blocking (`Mitigated`)**: Package managers enforcing `allowScripts` block `postinstall` unless approved (`npm install-scripts approve @horia-ai/vwl`). Because `npx @horia-ai/vwl init` and the bundled binaries operate without requiring lifecycle scripts, skipped `postinstall` no longer blocks setup.
3. **GitHub Live API vs Offline Snapshot IaC (`Resolved for Labels/Rulesets`)**: `vwl github plan --live` and `vwl github apply --live` now query/apply repository labels & rulesets via GitHub REST API (`GithubClient::fetch_live_iac_state` / `apply_live_iac_plan`, using `GH_TOKEN`/`GITHUB_TOKEN` or `gh auth token`) while preserving `CONFLICT` non-overwrites. *(GitHub Projects v2 custom GraphQL field mutations still rely on `--offline` / snapshot unless configured.)*
4. **Antigravity IDE Skill & Hook Discovery (`Resolved`)**: `vwl init` creates `.agents/hooks.json` (`SessionStart`) and populates `.agents/skills/`; `vwl skill install --harness antigravity` (or `gemini` / `all`) installs into `.agents/skills/`.
