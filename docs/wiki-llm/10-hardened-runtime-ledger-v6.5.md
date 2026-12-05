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

## 7. v6.7 Key Custody & Multi-Node: Coverage Map (§340–353)

| v6.7 requirement | Status | Tracked in |
|---|---|---|
| Multiple Nodes per machine, separate keys per Node (§340, §347) | Done (M0) | #265 (closed); `vwl node init` per-Node keys |
| Domain-separated signing/encryption/PDK keys, KeyEnvelopes, PDK epoch rotation (§210, §342) | Done | #283, #287 (closed) |
| Keys outside git, shared by worktrees/clones (interim file key home, `vwl node keys`) | Interim | #309 (#311) — a dev-only fallback under v6.7, not the target store |
| Per-Node secure-store namespace (OS keychain/secret-service), no private keys under `.vwl/`, explicit dev-only fallback (§341, §349) | **Gap** | #312 M0-KEYSTORE-001 |
| Key epochs + governed rotation preserving NodeID; rotate instead of restoring lost signing key (§345, §346) | **Gap** | #313 M0-KEYEPOCH-001 |
| `/node keys <id>`, `/credentials status`, `/node list` epochs, secret-free init report, recovery status (§350) | **Gap** | #314 M0-KEYUX-001 |
| `/doctor` key checks, secret scanning, `CRITICAL_SECRET_EXPOSURE` (§349, §351) | **Gap** (warnings only today) | #315 M0-DOCTOR-KEYS-001 |
| Same-host provenance + independence policy (§347) | **Gap** | #316 M0-SAMEHOST-001 (extends #273) |
| Migration/clone safety, host generations, duplicate-epoch security event (§348) | **Gap** | #317 M1-MIGRATE-001 |
| GitHub/provider/MCP credential lifecycle, headless/CI sources, HSM/KMS, ODK recovery adapters (§342, §346) | **Gap** (partial: #299 secret-safe telemetry, #296 ODK, #292 secret scanner) | #318 M1-CREDS-001 |
| Wallet/custody domain, chain credential references in Git, finality reconciliation, REP storage boundary (§342–344) | Planned | #319 M6-CUSTODY-001 (with #279, #280, #277) |

Reconciliation with earlier work: v6.7 rejects private keys stored under `.vwl/` and treats key-file backup as optional/profile-gated. The legacy repo-local writes in `vwl node init` and `vwl node keys backup/restore` (#309) are therefore transitional and are replaced by #312/#313/#314.

M0 exit gate additions (§353): multiple local Nodes with unique IDs and separate keys/namespaces, public keys/epochs ledgered, no private material in Git, `/node list`, `/node keys`, `/credentials status`, doctor key/secret checks, signing-key rotation preserving NodeID, same-host provenance visible to independence policy. No wallet, NFT or chain is required for M0.

## 8. Deterministic Acceptance Runner (`M1-VERIFY-ACCEPT-001` #321)

`vwl verify acceptance <task> [--candidate <sha>] [--timeout-secs N] [--json]` (`vwl-core::acceptance::AcceptanceRunner`): detached `git worktree` at the candidate (never the live working tree), each acceptance command run via `sh -c` with `SCRUBBED_SENSITIVE_ENV_VARS` and `GIT_*` removed, per-command timeout with process-group kill, real exit codes, `stdout_sha256`, stderr tail, temp worktree always removed. One `Proof` per command (gate `acceptance`, deterministic plane, verdict from exit code) plus a `Decision`; any failure/timeout/empty acceptance list rejects. `vwl verify run` remains a placeholder and prints that.

## 9. v6.9 Customer Custody, Recovery & `/report` — Coverage and M0 Exit Checklist (§354–381)

New in v6.9 (all M0-required unless noted):

| v6.9 requirement | Status | Tracked in |
|---|---|---|
| `/report`: `vwl.report/v1` envelope, authoritative diagnostics, sanitizer, preview, local export (§354, §356, §377) | **Gap** | #326 M0-REPORT-001 |
| `/report` submission: trusted distribution target, GitHub issue, private security route, ReportID idempotency, harness discovery (§355, §357, §359–361) | **Gap** | #327 M0-REPORT-002 |
| Runtime secret sanitization + scanner at every disclosure boundary (§376) | **Gap** | #328 M0-SANITIZE-001 |
| `CredentialStore` native adapters + `CredentialBroker`: agents never get private keys; scoped bearer injection (§374, §375) | **Gap** | #329 M0-BROKER-001 (#312 narrowed) |
| `vwl.node-recovery/v1`, `/node backup|restore|migrate`, host-generation fencing, hardware = migrate by rotation (§365–367) | **Gap** (interim: project-wide encrypted bundle, #309) | #330 M0-NODE-RECOVERY-001 (#317 narrowed to fleet scale) |
| `/recovery` map + ODK/PDK recovery export/verify/rotate (§368, §369, §378) | **Gap** | #331 M0-RECOVERY-001 |
| Additional `/doctor` checks (§379) | **Gap** | #315 (extended) |
| Org/Project/Node wallet custody, Engagement refs (§370–373) | M6 | #319 |

Name collision: the existing `vwl report` command is the Gate 4/5 contributor-effectiveness report; the product-feedback command is `vwl report issue`/`vwl feedback` and the harness slash command stays `/report`.

### M0 exit checklist (what "people can easily start, run, report, extend" needs)
| Capability | State |
|---|---|
| Install, init, nodes, harness refresh, Pages, doctor (docs/INSTALL.md) | Works (verified on fresh repo) |
| Governed loop claim -> begin -> work -> submit | Works |
| Real verification (`vwl verify acceptance`) | Works (#321, merged); first dogfood run on our own candidate: REJECTED on a clean checkout (missing deps), then CONFIRMED with `--setup` |
| Durable handoff on quota exhaustion | Core done (#308 remaining: auto-detect/fallback policy/§337 demo) |
| Key custody | Interim file store (#309); target #312/#329/#330/#331 |
| `/report` | Open (#326, #327) |
| Own skills / prompts / MCPs registry | Open (#323) |
| Sandbox / project-scoped spawn | Open (#322) |
| Pages + metrics | Works; Pages reporting UI M1-M3 |
| One-command onboarding | Open (#324) |

### Dogfood findings recorded in the ledger
- `vwl verify acceptance` in a clean checkout needs dependency bootstrap (`--setup "npm ci"`): without it node-tests fail with `vitest: not found`.
- Gates run from a pre-commit hook must scrub `GIT_*`: in a linked worktree the inherited absolute `GIT_DIR` let tests corrupt the real repo (`core.bare=true`, junk commits, `user.name`); fixed in #321's PR (`m1_gate_env_hermetic_tests`).
- Host contention (other tooling forking heavily, sccache failures) produces spurious verifier rejections; verifier infrastructure should distinguish INFRASTRUCTURE_ERROR from task FAIL (follow-up on #321).

## 10. Runtime Secret Sanitizer (`M0-SANITIZE-001` #328, spec v6.9 §376)

`vwl-core::sanitizer::Sanitizer`: in-memory registered-secret redaction (never persisted), PEM private-key blocks, Authorization/Bearer headers, GitHub/AWS/provider/JWT token formats, `key=value` secrets (digests like `sha256:<hex>` are preserved), seed phrases after a context word, home-path pseudonymization (`~`). `assert_clean` refuses disclosure with `SECRET_DETECTED`; `self_test` feeds `/doctor` sanitizer health. Wired in: acceptance-runner output tails, `vwl sanitize [--check]`, `vwl doctor`. To wire next: `/report` (#326), `/support` bundles, Pages projection, GitHub comment/issue writers, WorkLedger writes, MCP/tool traces.

## 11. `/report` Core (`M0-REPORT-001` #326, spec v6.9 §354/§356/§358/§377)

`vwl-core::report`: `ReportBuilder::build` assembles a `vwl.report/v1` `ReportEnvelope` only from local state (version, protocol-profile digest, distribution digest = sha256 of the running binary, OS/arch, harness, command/error code/summary, `/doctor` findings with volatile fields stripped), sanitizes every string with the §10 sanitizer, records redaction findings, and binds `report_id` (`RPT-<12 hex>`) and `digest` to the sanitized content; identical inputs give identical ids. `export` refuses if credential material survives and writes `.vwl/reports/<id>.{json,md}`; `verify_digest` makes post-preview edits fail with `REPORT_DIGEST_MISMATCH`. Security reports set `public_issue_allowed=false` and render a PRIVATE banner. Skill/MCP/tool names are excluded by default. CLI: `vwl feedback prepare|verify` (named `feedback` to avoid colliding with the Gate 4/5 `vwl report`). Not yet: trusted-destination submission, idempotent GitHub issue, harness `/report` suggestion (#327).

## 12. Project Extension Registry (`M1-EXTREG-001` #323)

`.vwl/extensions.yaml` (`vwl-core::extensions`): `vwl skill add <SKILL.md> --roles ...`, `vwl mcp add <name> --roles ... --command ... --env K=${VAR}`, `vwl skill registry|verify`. Skills are repo-local and sha256-pinned; MCP definitions are digest-pinned; roles are an explicit allowlist; built-in skills and `github`/`vwl-stripe` cannot be shadowed; literal secrets rejected (env references only); conflicting redefinition refused (monotonic). `vwl harness refresh` renders each role profile (`.vwl/mcp/<role>.json`: `mcpServers`, `extensionSkills`) from the registry only for allowed roles, idempotently; `vwl doctor` warns on digest drift. Runtime enforcement at spawn time is #322; org/repo-level monotonic layering is #270.

## 13. Role-Scoped Spawn Isolation (`M1-SANDBOX-001` #322)

`vwl-core::spawn_isolation::SpawnIsolation::plan(project, harness, role)` returns a `SpawnPlan` (env set/remove, args, allowed MCPs, level, notes) applied by `try_spawn_harness_cli`. Fixes a gap found while dogfooding: harness spawns previously inherited ALL ambient credentials (only `supervisor.run_command` scrubbed). Now every spawn removes `SCRUBBED_SENSITIVE_ENV_VARS` (minus the `${VAR}`s that the role's own MCPs reference). opencode: isolated `XDG_CONFIG_HOME` with only role MCPs + explicit `enabled:false` for project servers outside the role + `OPENCODE_DISABLE_CLAUDE_CODE=1` => FULL. claude: `--strict-mcp-config --mcp-config` => PARTIAL. Others NONE (reported, refused under `VWL_STRICT_ISOLATION=1`). Validators run under `TreeStabilityGuard`. Not an OS sandbox: network/filesystem confinement via `SandboxProfile`/containers remains open.

## 14. WOW Demo and Private-Key Guard (`M0-WOW-001` #340)

`vwl demo wow [--dir D] [--keep]` (`crates/vwl-cli/src/demo.rs`) drives the real binary through 10 asserted steps with scripted agents: project with failing test -> init + 3 nodes (keys in key home, none staged) -> spec admitted -> claim fence 1, RED proven by the verifier, QUOTA_EXHAUSTED checkpoint -> handoff generation 2 / fence 2 reusing verified evidence, STALE_FENCE on the old harness -> bad candidate REJECTED, fix Confirmed by `verify acceptance` -> compose + canonicalize onto agent-main -> fresh-clone replay -> why/lineage/Pages parity -> sanitized `feedback prepare`. Exit non-zero on any failed assertion; transcript in `docs/demo/WOW.md`.

Found while building it: a fresh `vwl init` created no `.gitignore`, so `git add -A` committed `.vwl/**/*.key` and `.vwl/worktrees` (private keys!). Fix: `key_custody::ensure_private_material_ignored` (fenced idempotent block) called by init/bootstrap, node init and harness refresh; `tracked_private_material` feeds `vwl doctor` `CRITICAL_SECRET_EXPOSURE`. Also found: the canonical line `agent-main` is created at the init commit and the linear CAS requires candidates to descend from its head, so a project must not move `main` between init and the first task.

## 15. Real-Agent Dogfood Findings and Fixes (`M0-DEV-001` #355)

First real `vwl dev --task` run (opencode, FULL isolation) exposed three defects that scripted tests could not: (1) the child inherited `PWD` of the main checkout, so the agent worked in the main repo, not the task worktree (fixed: `PWD` is set to the worktree; test uses a non-shell fake harness because shells re-derive PWD); (2) when the agent produced no commit VWL fabricated `cand_<task>_<base8>` and reported "Candidate WorkUnit produced" (fixed: `NO_CANDIDATE` error, no WorkUnit); (3) the prompt only said "implement TASK.md" (fixed: task id, objective, acceptance and absolute TASK.md path are in the prompt). Open follow-ups: the `worker verifier` loop still emits Pass proofs when no gates are configured and does not run task acceptance (use `vwl verify acceptance`); `vwl dev` GitHub sync imports every issue as a ledger task and dirties tracked ledger files.

## 16. Verifier Worker Runs Real Acceptance (`M0-VERIFY-002` #358)

`execute_bounded_verifier` previously ran the configured gates in the MAIN checkout (not the candidate), recorded Pass when no gates existed, recorded specialist Pass unconditionally and could settle economics on that. Now: task acceptance commands run on the candidate sha via `AcceptanceRunner` (clean detached worktree, `VWL_VERIFY_SETUP`/`VWL_VERIFY_TIMEOUT_SECS`); results become Work proofs; a broken environment is an `INFRASTRUCTURE_ERROR` Inconclusive proof (decision Pending, not Rejected); specialist profiles record Inconclusive "not executed". Prose acceptance ("tests pass cleanly") now fails because acceptance must be a runnable command. Test: `test_cli_worker_verifier_runs_real_acceptance_on_candidate` (the main tree satisfies the acceptance but the candidate does not -> Rejected).

## 17. Node-Bound Dev Sessions and Cross-Harness/Node Pickup (`M0-DEV-003` #359, #308)

`vwl dev` now binds the claim, fenced lease and Execution lineage to the Node alias (not the harness name) via `crates/vwl-cli/src/dev_session.rs`. If the agent ends without a candidate the Execution is interrupted (`HARNESS_EXITED`, context note recorded) and the lease released; a later `vwl dev --task X --node N --harness H` resumes it as a new generation (reused verified steps, a "Handoff Context (unverified)" section in TASK.md) for the same Node on another harness or for another Node (graph claim moves too). A Node that does not hold an active lease gets `CLAIM_CONFLICT` and cannot steal the work. GitHub sync is opt-in (`--sync`; it was hard-wired to horia-ai/vwl).

## 18. CredentialStore: OS Secure Store for Node Keys (`M0-KEYSTORE-001` #312, spec v6.7 §341/§342, v6.9 §364)

`vwl-core::credential_store`: `CredentialStore` trait with `MacKeychain` (`security -i`, secret via stdin, hex-encoded), `SecretService` (`secret-tool`, stdin), `DirStore` (secure-labelled directory store for tests/headless mounts) and `FileStore` (dev-only fallback). `select_store` honours `VWL_CREDENTIAL_STORE`. `key_custody` now reads/writes through it (`read_key_bytes`, `mirror_to_key_home`, `collect_keys`, `migrate_to_secure_store(purge)`); `register_node`, `vwl init`, `vwl node init` and `vwl dev` stop writing plaintext key files under `.vwl/` or the key home when a secure store is active; backup/restore operate on the store; `vwl node keys status` reports the backend and per-key location. Verified against the real macOS Keychain (node init, status, sign, zero key files on disk, cleaned up). Open: Windows adapter, Org recovery key into the store, key epochs/rotation (#313), per-process CredentialBroker (#329).

## 19. Roadmap v7.3: Milestone Renumbering and New Layers (§430–§463)

`B0-B5 -> M0 (WOW demo) -> D0 (dogfood/harden, a release gate, not an authority layer) -> M1 org governance -> M2 fleet autonomy -> M3 scale+security -> M4 quality/Outcomes/REP -> M5 VERIFIED JOBS / CHAT (new) -> M6 network/marketplace -> M7 commercial licensing/economics -> M8 industrial scale`. This supersedes all earlier post-M4 numbering. GitHub milestones/labels/issue titles were renumbered accordingly (old -> new): M5 -> M6, M6 -> M7, M7 -> M8; `phase:m5|m6|m7` -> `phase:m6|m7|m8`; new `D0` and `M5` milestones. Immutable ledger task ids keep their original names (`M6-ECONUX-001`, `M6-CARD-001`, `M6-MOBILE-001`, `M6-ADMIN-UX-001`, `M6-CUSTODY-001` are now issues #342/#343/#353/#354/#319 under M7).

| v7.3 requirement | Tracked in |
|---|---|
| One capability model (Skill/MCP/Tool), sources, ceiling resolution, semantic WU requirements, CapabilityRequest, global Skills stay available per policy (§433–§438) | #368 M0-CAPS-001 (extends #323/#322) |
| D0 dogfood/harden phase (§430–§432) | #369 D0-DOGFOOD-001 (milestone D0) |
| Project-contributed Skills through validated proposals (§435) | #370 D0-PROJSKILL-001 |
| Verified Jobs on the same primitives, local JobLedger (§439–§442) | #371 M5-JOBS-001 |
| Chat plugin shape, MCP surface (`vwl.execution.*`, `vwl.ledger.read`, `vwl.why`), isolation, egress (§443–§455) | #372 M5-CHATPLUGIN-001; local form = #367 harness-first loop (`vwl next|take|finish|validate`) |
| Chat monetization / locally verifiable entitlement (§457–§462) | #373 M5-MONETIZE-001 |

Finding from this review: today's opencode FULL spawn isolation drops ALL global Skills/MCPs, whereas §436 wants permitted global capabilities available in the Factory; M0-CAPS-001 adds the ceiling resolver that admits only the authorized ones.

## 20. Harness-First Role Loop (`M0-LOOP-001` #367, v7.3 §444)

`crates/vwl-cli/src/loop_cmds.rs`: `vwl next|whoami|use|take|finish|validate`. A session is a registered Node (`--node` > `VWL_NODE` > `.vwl/active_node` > the only Node); the Node's mode picks the loop: developer `/dev` (`take` = lease + Execution + claim + isolated worktree + TASK.md with handoff notes; `finish` = submit the commits as the candidate WorkUnit, refuses without a commit), validator `/validate` (`validate` = real acceptance on the candidate in a clean checkout, refuses when the validator Node produced the work), `/next` for the single recommended action. Slash commands `/next /dev /validate` are generated for every harness by `harness refresh` next to `/spec`. This is the local-CLI form of the conceptual chat MCP operations (`vwl.execution.next/start/complete`, `vwl.ledger.read`) so M5 can expose the same operations over MCP. Refactor: `prepare_task_worktree` and `finalize_candidate` are shared by `vwl dev` and the loop; the candidate's commit actor is now the Node (it was the harness name).

## 21. v7.4 Progressive Autonomous Factory and v7.5 Installable, Extensible Factory — Coverage and M0 Final Scope

v7.4 (§464–§487) and v7.5 (§488–§533) add to the M0 exit gate (still no blockchain, wallet, marketplace or Chat plugin). Issues are in milestone **M0** (specs admitted in the ledger):

| Wiki requirement | Issue / WU | State |
|---|---|---|
| Progressive adoption profiles A–D, setup "start simple / small factory / advanced", upgrade without losing history, honest assurance statements (§464, §465, §480) | #378 M0-PROFILES-001 | open (`vwl setup` itself done, #351) |
| `/factory start|pause|status`, autonomous harness loop, state-driven role selection, claims, crash/restart, fairness (§466–§470, §481–§484) | #375 M0-FACTORY-001 | open; local-CLI base done (`vwl next|take|finish|validate`, #367) |
| Validation obligations as slots, per-slot atomic Claims, competing external claimant, stale validator fenced, explicit assurance level (§470–§472, §479) | #376 M0-SLOTS-001 | open; independence policy done (#316) |
| Raw/coarse Issues, developer self-spec with derived-acceptance provenance, decomposition, stronger validation (§473–§478) | #377 M0-COARSE-001 | open |
| Installation contract: mandatory Project VWL kit, `vwl install status`, `vwl capabilities`, doctor FATAL/DEGRADED/OPTIONAL, kit upgrade, offline cache, HISTORY REPLAYABLE vs EXECUTION REPRODUCTION BLOCKED (§488–§493, §509, §522–§525) | #379 M0-KIT-001 (real agent run: M0-KIT-002) | in progress |
| One capability model, ceilings, global Skills/MCPs stay first-class, Project Skills, capability requests (§433–§438, §494–§498) | #368 M0-CAPS-001 | open |
| Stable WorkLedger core + namespaced encrypted extensions, opaque replay of unknown extensions, extensions never forge authority, `/why` across core + extensions (§499–§511) | #380 M0-EXTLEDGER-001 | open |
| Flexible entry points, immutable ReviewTarget (PR base/head/diff digest), stale on moving head, review-time acceptance contract, governed triage (§512–§515, §530) | #381 M0-ENTRY-001 | open |
| Regression authority chain, roll-forward repair, GitHub regression Issue as projection only (§516–§521) | #382 M0-REGRESS-001 | open |
| Install-and-dogfood of every variant (user request) | #383 M0-VARIANTS-001 | open |
| D0 dogfood uses the autonomous loop and all entry points (§485, §533) | #369 D0-DOGFOOD-001 | open |

Install variants to exercise while dogfooding: profile (start-simple, small-factory, advanced) x harness (opencode, claude, codex, gemini, copilot) x credential backend (Keychain / Secret Service / file) x connectivity (online / offline cache). See `docs/INSTALL.md` (variants) and `docs/USAGE.md`.

## 22. v7.6 Reporting and Regression Isolation — Coverage and Gaps

v7.6 (§534–§552) adds two hard-separated reporting domains: `/report` (VWL product/support feedback, may leave the Project boundary only with consent/policy) and `/regression` (customer Project regression, stays in Project/customer GitHub). They are never aliases. No VWL backend is needed for either.

| Wiki requirement | Issue / WU | State |
|---|---|---|
| ReportEnvelope, structural sanitization, preview, local receipt (§535, §536, §539) | #326, #328 | done (`vwl feedback prepare|verify`, `vwl sanitize`) |
| Support destination resolved from the distribution, not the customer Project; Project config cannot override; repo moves cannot redirect `/report` (§537, §551) | #386 M0-SUPPORT-001 | open (today the envelope says `local-export`; nothing is sent) |
| Consent UX (Submit/Review/Save locally/Cancel), Org pre-authorization bounded, failure => SUBMISSION_FAILED, no recursion, offline save, idempotent fingerprint, sanitizer version recorded, attachments opt-in (§538–§540, §551) | #327 M0-REPORT-002 (re-scoped) | open |
| `/regression` intake -> RegressionSignal; automatic CI/test/outcome sources create signals directly and never call `/report`; typed cross-reference when one event is both (§541–§544, §551) | #387 M0-REGRESSION-002 | open |
| Signal -> Triage -> Regression -> RepairSpec/WU -> roll-forward; projection Issue optional (§543, §544) | #382 M0-REGRESS-001 (+ comment) | open |
| Natural-language routing, ambiguity asks, no silent upload; `/report` and `/regression` harness commands (§546–§548) | #388 M0-ROUTE-001 | open |
| Chat keeps support-vs-work distinction (§548) | #372 (comment) | M5 |
| `/report` not an entitlement gate, license expiry never uploads data (§549) | #373 (comment) | M7 |
| D0 dogfoods both paths, measures false routing/sanitizer catches/dedupe (§552) | #369 (comment) | D0 |

Findings made while mapping v7.6 to the code (not in the wiki):
- **Isolation bug:** `vwl spec from-issue`, `vwl dev --sync` and `vwl gh ...` default/hardcode `horia-ai/vwl`; a customer Project would read/sync the VWL source repo's issues. Fix: #389 M0-PROJREPO-001 (single repo resolver, no silent default).
- **Distribution gap:** `@horia-ai/vwl` is not on npm (404) and there is no GitHub Release, so every `npx @horia-ai/vwl` line fails for other people; generated AGENTS.md/hooks/CI embed it. Fix: #390 M0-DIST-001. Until then install from the repo (`docs/GETTING-STARTED.md`).
- Docs: `docs/GETTING-STARTED.md` (step by step for newcomers) and `docs/MIGRATION.md` (what changes when the Project repo or the VWL source repo moves, and why `/report` keeps working).

## 23. v7.7 Multi-OS Sandboxed Provenance and Scoped Factory — Coverage and M0 Scope

Two v7.7 files exist: `...Multi_OS_Sandboxed_Provenance...` (§553–§597: assurance, sandbox backends, M0 = HARNESS_OBSERVED) and `VWL_v7.7_Canonical_System_Wiki_Scoped_Factory.md` (same base plus **factory scope**: the autonomous loop is driven by governed *demand scopes*, not by "starting Nodes").

### Assurance / sandbox (§553–§597)
| Requirement | Issue | Milestone |
|---|---|---|
| HARNESS_OBSERVED record: Git base/candidate/delta provenance, observable receipts, `/why` gaps, no overclaim (§569, §570, §587, §588) | #397 M0-ASSURE-001 (core: M0-ASSURE-002 by a real agent) | M0 |
| Org/Project/work-type minimum assurance profile | #398 | M1 |
| Portable SandboxBackend/ExecutionObserver (Linux/macOS/Windows/OCI), probe, EvidenceChunks/root, backpressure | #399 | M2 |
| Adversarial + performance gate | #400 | M3 |
| D0 compares harness telemetry with experimental runtime observations | #369 | D0 |

### Scoped factory (v7.7 §466 and related sections)
| Requirement | Issue |
|---|---|
| `/factory start|status|pause|resume` with typed selectors issue/milestone/project/wu + configured default; scope = demand; pause closes NEW autonomous Claims, in-flight drains; admission predicate rechecked inside the atomic Claim; overlapping scopes; lineage not text decides membership | #410 M0-SCOPE-001 (base loop: #375 / M0-FACTORY-002) |
| Node autonomy + states MANUAL_ONLY / ACTIVE_AUTONOMOUS / PAUSED_DRAIN / PAUSED_NOW; capacity; slot counted once | #411 M0-NODEAUTO-001 |
| Wake sources (schedule, CI, alert, custom, daemon poll), dedupe, no self-loop on VWL projections | #412 M0-WAKE-001 |
| Governed GitHub intake, Triage/Spec/Developer/Validation/Composition slots, `/review` alias | #413 M0-INTAKE-001 |
| M0 exit evidence: real dogfood on this repo, not a canned demo | #414 M0-WOW-002 |
| Distributed scope/Claim ordering across hosts | #274 (M2) |

Rules worth remembering: manual `/dev` `/validate` never auto-start a scope (§467); manual and autonomous work compete for the same slot under the same Claim/lease/fence; scope pause and Node pause are separate controls; a Node in ACTIVE_AUTONOMOUS still needs matching active demand; GitHub is intake/projection only.

### Status of the v7.x M0 build (this repo, dogfooded)
Merged and validated: harness-first loop, same-host independence, kit/capabilities, project repo identity, support target + feedback target, validation slots (core), ReviewTarget (core), install matrix, two distributions (`@aep/vwl` published to Artifactory, `docs/DISTRIBUTIONS.md`), runner auto-setup. In progress (real agents): factory base loop, regression chain, assurance record.

## 24. v7.7 Success Hardened — Coverage and M0/D0 Scope (§598–§599, §619–§680)

Source: `VWL_v7.7_Final_Canonical_Success_Hardened.md` (supersedes the Scoped Factory file as the design baseline; sections 467–597 are unchanged). Rule §652: design freeze — no new major M0 authority/planning primitive unless implementation or an M0/D0 evaluation shows a failure the existing primitives cannot address. §653: an evaluation never resolves a risk, architecture does; no `/vwl eval risks` user command.

| Requirement | Issue | Milestone |
|---|---|---|
| AssuranceClass LOW..CRITICAL, deterministic minimum floor (semantic may only raise), inheritance through ancestry (no laundering by decomposition), applicability-gated evidence reuse (§598.1–.2, E3) | #424 M0-ADAPT-001 | M0 |
| WorkAdmission (fast path vs architecture path), planned vs measured ChangeSurface, `CHANGE_SURFACE_EXCEEDED` (§598.3, .5, .9) | #425 M0-ADMIT-001 | M0 |
| Project WorkGraph/ArchitectureGraph/InterferenceGraph, parallel-safe DevelopmentFrontier, `admitted_parallelism`, CAS graph deltas; planner never authority (§598.4, .6, .7, .11) | #426 M0-GRAPH-001 | M0 |
| Validation backpressure in admission + `FactoryBlockReason` + status that explains non-action (§598.8, .13, .14, E5) | #427 M0-BACKPRESSURE-001 | M0 |
| `vwl eval` framework, EvalSpec, `.vwl/evals/`, benchmark_run, hidden seeds, UNKNOWN never imputed (§619–§620, §631) | #428 M0-EVAL-001 | M0 |
| 20–50 task controlled suite, seeded defect taxonomy, E1 blind validator confusion matrix (§622) | #429 M0-EVAL-002 | M0 |
| E0 authority/replay, E2 planning, E3 assurance, E4 handoff, E5 backpressure + M0→D0 interlock report (§622.2, §649) | #430 M0-EVAL-003 | M0 |
| Ops metrics: governance cost classes, human time/interventions, cost + pricing snapshot, context size, stale/re-exec/composition counters (§598.18, §620–§621) | #431 M0-OPSMETRICS-001 | M0 |
| Direct-harness vs VWL_SINGLE vs VWL_FACTORY benchmark; negative result blocks marketplace/economics (§598.19, §623) | #432 D0-BENCH-001 | D0 |
| Planner as fallible predictor, scale ladder (§624) | #433 D0-PLANEVAL-001 | D0 |
| Validator effectiveness: controlled + historical + forward, independence ablations (§625) | #434 D0-VALEVAL-001 | D0 |
| Governance tax, context scale, intervention taxonomy, adoption (§626, §629, §657, §662) | #435 D0-TAX-001 | D0 |
| Org/Repo assurance floors, architecture triggers, context boundaries (§598.21) | #436 M1-POLICY-001 | M1 |
| Non-author, 3–5 Project generalization (§629, §632) | #437 M1-EVAL-001 | M1 |
| Distributed WorkGraph reconciliation, fairness, drain (§661, §627) | #438 M2-WORKGRAPH-001 | M2 |
| Hierarchical composition cells on strict linear Git (§659) | #439 M2-COMPOSE-001 | M2 |
| Fleet ladder, recovery under churn (§627–§628) | #440 M2-EVAL-001 | M2 |
| Incremental impact indexes, sparse context (§660) | #441 M3-IMPACT-001 | M3 |
| 100–1000 Node stress; no 100x claim from activity (§624.3, §649) | #442 M3-EVAL-001 | M3 |
| Outcome-calibrated planner/assurance/routing with held-out evidence (§598.21, §649) | #443 M4-CALIBRATE-001 | M4 |

Promotion interlocks (§649): M0→D0 needs authority/replay green, real unique validator catches, planner instrumentation, ChangeSurface recorded, governance cost classes, intervention log, backpressure observable, simple install→doctor→governed work. D0→M1 needs the full benchmark evidence package with no hidden failed runs. M1→M2 needs a non-author team. M2→M3 needs real multi-machine fleet with zero dual authority. 100x claims need measured confirmed/surviving throughput, never raw activity.

### First dogfood evidence and what it changed (§669–§680, 2026-12-05)

§669 records the first sustained dogfood run: about 15 WorkUnits through Claim → Candidate → independent N201 validation of the exact commit → Decision, and real autonomous agent work (Sonnet 5.5 fixed the CI flakiness and a role-file contradiction without help). It also records what is NOT shown: no speed or cost advantage (one comparison: about 2x wall time, about parity cost), no cross-host independence, M0 acceptance incomplete, npm not release-ready. No later section may read that sample as proof of product advantage.

M0 now also needs these correctness gates (§670–§672, §674, §677):

| Requirement | Issue | Task |
|---|---|---|
| Scope-local pause/resume: pausing one scope never pauses the factory; resume only removes the pause (§670.1) | #527 | M0-SCOPEPAUSE-001 |
| Automatic governed stale-claim recovery: reconcile effects, new fence generation, no manual cleanup (§670.2) | #526 | M0-CLAIMRECOVER-001 |
| Resolved model/provider enforcement: requested vs resolved, `MODEL_ROUTE_UNSATISFIED`, recorded fallback, `UNKNOWN` (§670.3); first slice `VWL_HARNESS_MODEL` is merged | #497 | M0-MODEL-001 |
| Gate outcome classes and gate health: a flaky mandatory gate never silently passes or blames the Developer (§671) | #535 | M0-GATEHEALTH-001 |
| Agent closes the Issue when authorized (§674, §677) | #523 | M0-INTAKE-CLOSE-001 |
| `SAME_HOST_INDEPENDENT_NODE` shown honestly in status, `vwl why` and demo evidence; M2 owns cross-host proof (§672) | #397, #440 | M0-ASSURE-001 |

M0 completion does not require beating the direct harness on speed (§674).

Distribution is a separate release gate, not protocol M0 (§673, §677), tracked in the milestone "Distribution Release Gate (npm)": #390 and #401 moved there, plus #536 DIST-GATE-001 (the packed-artifact disposable install suite is the gate; CI green is supporting evidence) and #537 DIST-INSTALL-001 (install must not modify the user's repository; the LICENSE must be in the package).

D0 first priorities (§675–§677, §680): #538 D0-PERF-001 (split the wall-time gap into accidental overhead vs assurance cost on a pinned, contemporary baseline; never delete required assurance to win), #539 D0-DEFECTS-001 (which layer found each defect; counts are not a KPI). #499 and #503 moved from M0 to D0 with #488.

Both remotes carry the same milestones (descriptions updated) and issues: `horia-ai/vwl` is the source, `Adobe-Experience-Platform/vwl` is mirrored with `scripts/sync-github-meta.py --apply` (map in `.vwl/mirror/adobe-issues.json`).
