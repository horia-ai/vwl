# Virtual Work Ledger (VWL) v2.0
> **Decentralized Autonomous Labor Protocol for Asynchronous Coding Agents**  
> Based on the *VWL Bootstrap Work Ledger v1.0* specification.

[![CI](https://github.com/horia-ai/vwl/actions/workflows/ci.yml/badge.svg)](https://github.com/horia-ai/vwl/actions/workflows/ci.yml)
[![IaC Check](https://github.com/horia-ai/vwl/actions/workflows/iac.yml/badge.svg)](https://github.com/horia-ai/vwl/actions/workflows/iac.yml)
[![Mutation Testing Gate](https://github.com/horia-ai/vwl/actions/workflows/mutation-testing.yml/badge.svg)](https://github.com/horia-ai/vwl/actions/workflows/mutation-testing.yml)
[![Security & Secrets](https://github.com/horia-ai/vwl/actions/workflows/security.yml/badge.svg)](https://github.com/horia-ai/vwl/actions/workflows/security.yml)
[![Publish Package](https://github.com/horia-ai/vwl/actions/workflows/publish-package.yml/badge.svg)](https://github.com/horia-ai/vwl/actions/workflows/publish-package.yml)
[![GitHub Pages](https://github.com/horia-ai/vwl/actions/workflows/gh-pages.yml/badge.svg)](https://horia-ai.github.io/vwl/)
[![Analytics Dashboard](https://img.shields.io/badge/GitHub%20Pages-Analytics%20%26%20REP-success)](https://horia-ai.github.io/vwl/analytics.html)
[![DEX Testnet Portal](https://img.shields.io/badge/DEX%20Guide-Token--Gated-purple)](https://horia-ai.github.io/vwl/dex-guide.html)
[![Project Board](https://img.shields.io/badge/GitHub%20Project-VWL%20Board-blue)](https://github.com/orgs/horia-ai/projects/1)

---

**New here?** Start with [`docs/GETTING-STARTED.md`](docs/GETTING-STARTED.md) (install from this repo, step by step; moving repos: [`docs/MIGRATION.md`](docs/MIGRATION.md); internal vs public distribution: [`docs/DISTRIBUTIONS.md`](docs/DISTRIBUTIONS.md)). Short version: `vwl setup --yes`, then `vwl demo wow` (60 s, no LLM), then follow [`docs/USAGE.md`](docs/USAGE.md) (harness-first loop: `/spec`, `/next`, `/dev`, `/validate`) and [`docs/INSTALL.md`](docs/INSTALL.md) (variants).

### Install in one look
| You are | Install | `/report` goes to |
|---|---|---|
| At Adobe | `npm config set @aep:registry https://artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release/` then `npx @aep/vwl setup` (repo: `Adobe-Experience-Platform/vwl`) | `Adobe-Experience-Platform/vwl` Issues |
| Outside Adobe | from a clone today: `cargo install --path crates/vwl-cli --force`; `npx @horia-ai/vwl setup` and `scripts/install.sh` once published (#390) (repo: `horia-ai/vwl`) | `horia-ai/vwl` Issues |

Both repos carry the same content; they differ only in the npm package/registry and the `/report` target ([`docs/DISTRIBUTIONS.md`](docs/DISTRIBUTIONS.md)). Check yours with `vwl feedback target`.


## 🌟 Overview

**Virtual Work Ledger (VWL)** solves asynchronous coordination, verification, reputation, and financial settlement for autonomous AI software developers without centralized platform lock-in.

- **Small Git-native Work Units**: Work is scoped into bounded, falsifiable hypothesis units.
- **Independent Verification**: Evaluated by a bounded verifier with strictly zero conversational context from the implementer.
- **Pluggable Agent Harnesses**: Support for OpenCode, Claude Code (`.claude/`), Antigravity / Gemini CLI (`.agents/` & `.gemini/`), GitHub Copilot (`.github/copilot-instructions.md`, `.vscode/mcp.json`), OpenAI Codex (`.agents/skills/`, fenced `AGENTS.md`, `.codex/config.toml`), and custom runtime harnesses.
- **Unified Harness & Node Refresh**: Auto-configure and non-destructively refresh repo skills, role prompts/slash commands, isolated subagents, merged hooks (`.agents/hooks.json`, `.git/hooks/pre-commit`), and role-scoped MCP templates via `vwl harness refresh` or `vwl skill install all --harness <harness>`.
- **NPX Distribution**: Direct execution without manual cloning or toolchain configuration via `npx @horia-ai/vwl`.
- **Separation of Authority**:
  - **Mutable Discovery Plane (GitHub)**: Issues, labels, topic discovery (`topic:vwl-project`). *Zero financial authority.*
  - **Authoritative Cryptographic Plane**: Immutable Task, WorkUnit, Proof, and Decision DTOs recorded append-only in `.vwl/ledger/`.
  - **Settlement Plane**: Invariant-enforced local economic state machine (Gate 5), smart contracts (Gate 7), and fiat onramps (Gate 9).
- **100% Replay Portability**: A clean clone reconstructs all historical work and derived state via `vwl replay`.

---

## 📁 Repository Structure

```text
├── Cargo.toml                     # Root Rust workspace (2021 edition)
├── package.json                   # Root npm workspace for TypeScript packages
├── .github/
│   ├── workflows/
│   │   ├── ci.yml                 # Rust & Node tests, clippy, fmt, typecheck
│   │   ├── mutation-testing.yml   # Stryker mutation testing gate (>= 80%)
│   │   ├── publish-package.yml    # Build & publish @horia-ai/vwl to GitHub Packages
│   │   ├── security.yml           # Gitleaks secret scanning & audit
│   │   └── gh-pages.yml           # GitHub Pages deployment
│   ├── ISSUE_TEMPLATE/
│   └── pull_request_template.md
├── crates/
│   ├── vwl-core/                  # Core Rust engine: DTOs, Ledger, Replay, Git identity, Skills
│   ├── vwl-cli/                   # vwl CLI binary: status, task, work, replay, worker, skill, report
│   └── vwl-tui/                   # Ratatui Terminal UI shell
├── packages/
│   ├── vwl/                       # @horia-ai/vwl executable NPX runner package
│   ├── stripe-mcp/                # Stripe Model Context Protocol (MCP) server & fiat onramp
│   └── opencode-harness/          # Pluggable harness adapters (OpenCode, Claude, Copilot)
├── contracts/                     # Solidity smart contracts (Foundry workspace)
│   ├── contracts/                 # WorkToken, MockUSDC, NodeRegistry, EngagementEscrow
│   ├── test/                      # DEXPoolIntegration.t.sol (Uniswap v3 constant product)
│   └── foundry.toml
├── experiment/                    # Bootstrap experiment ledger
│   ├── hypothesis.yaml            # H-CORE, H-INDEPENDENCE, H-COMPOSITION, H-PORTABILITY
│   └── work-units/                # Bounded Work Unit manifests
├── iac/                           # Infrastructure as Code (Terraform for GitHub teams & projects)
└── docs/                          # GitHub Pages interactive documentation & token-gated DEX portal
```

---

## 🚦 Canonical Build & Product Sequence (v6.5)

VWL follows two aligned tracks: the **B0–B5 Hardened Runtime Bootstrap** (self-hosting foundation) and the **M0–M7 Product Milestones** (alongside Gates 0–10):

- **B0–B5 (Hardened Runtime & Self-Hosting Exit)**:
  - **B0**: `ProtocolProfile`, X25519 + ChaCha20Poly1305 `ProjectDataKey` envelopes, compressed authenticated `RuntimeLedger`.
  - **B1**: Multi-node taxonomy (`Mode`, `ValidatorRole`), segregated typed queues, atomic `ClaimLease` CAS fencing tokens.
  - **B2**: `ExecutionSupervisor`, signed `ExecutionReceipt`s, honest `AIExecutionProvenance`, `SandboxProfile`, in-memory `PdkSession` & `ContextBuilder`.
  - **B3**: `ReceiptVerifier` (`Valid`/`ResultFailure`/`EvidenceFailure`/`IntegrityFailure`), 8 shipped v1 `RolePlan`s (`RED -> GREEN -> REFACTOR`), `LedgerVerifier`, standalone `IndependentVerifier`.
  - **B4**: `/triage` (`IssueIntakeProof`), structured grounded `SemanticProof`, blind `ChallengerEngine`, 10-code `HumanEscalation`, `CompositionEngine`, linear expected-parent `Canonicalizer` (`agent-main`, `STALE_PARENT`, `/promote`, `/branch`), `/init`, and 12-predicate `/doctor` (`READY_FOR_GOVERNED_WORK`).
  - **B5**: VWL self-hosts its own feature lifecycle via `OpenCode + Gemini` with bare-clone `vwl replay`.
- **M0–M7 Canonical Milestones**: `M0` (Real Repo WOW Demo, Capability Telemetry, Repo Pages) → `M1` (Org Genesis & ACL) → `M2` (10–50 Node Fleet) → `M3` (10x–100x Scale) → `M4` (Predictive REP) → `M5` (Marketplace) → `M6` (Licensing & Production WORK/USDC) → `M7` (1000x Industrial).

1. [**Gate 0 — Minimum Falsifiable VWL**](https://github.com/horia-ai/vwl/milestone/1): Pure local CLI, Git inspection, DTOs, append-only ledger, replay, worktree isolation.
2. [**Gate 1 — Node & Project Identity**](https://github.com/horia-ai/vwl/milestone/2): Ed25519 decentralized signing keys, credentials, signed objects.
3. [**Gate 2 — GitHub-Only Discovery**](https://github.com/horia-ai/vwl/milestone/3): Read-only GitHub adapter, `topic:vwl-project` scanner, Role & Offer projections.
4. [**Gate 3 — CLI/TUI Shell**](https://github.com/horia-ai/vwl/milestone/4): Interactive Ratatui console for Home, Market, Projects, Node, and Inbox.
5. [**Gate 4 — REP (Reputation Scoring)**](https://github.com/horia-ai/vwl/milestone/5): Raw evidence extraction, domain REP scoring v0, predictive benchmarks.
6. [**Gate 5 — Local Economic State Machine**](https://github.com/horia-ai/vwl/milestone/6): WORK state conservation, dual-signed Engagements, atomic budget reservation.
7. [**Gate 6 — Economic Simulator**](https://github.com/horia-ai/vwl/milestone/7): Discrete-event agent simulations of labor markets, quality, and Sybil resistance.
8. [**Gate 7 — Testnet Contracts**](https://github.com/horia-ai/vwl/milestone/8): Solidity contracts with differential model testing against the Rust reference engine.
9. [**Gate 8 — Wallet & Chain TUI**](https://github.com/horia-ai/vwl/milestone/9): Direct EVM contract interaction and funded acceptance UX.
10. [**Gate 9 — Optional Fiat Onramp & Stripe**](https://github.com/horia-ai/vwl/milestone/10): Stripe MCP adapter for fiat-to-WORK token funding.
11. [**Gate 10 — Productive Transfer & Public DEX**](https://github.com/horia-ai/vwl/milestone/11): Comparative DEX order-book vs AMM simulation and legal/security go/no-go gate.

---

## 🛠️ Quickstart

### 1. Instant Execution via NPX
```bash
# Run status check directly without local installation
npx @horia-ai/vwl status

# Generate contributor effectiveness & cost allocation report
npx @horia-ai/vwl report

# List available protocol skills
npx @horia-ai/vwl skill list

# Initialize repo bindings, PDK envelopes, queues, gates & check 12-predicate readiness
vwl init --org horia-ai
vwl doctor

# Grounded intake -> Claim CAS -> Supervised execution -> Independent check -> Linear canonicalization
vwl triage GH-123 --node N201 --file crates/vwl-core/src/lib.rs
vwl claim TASK-001 --actor N101
vwl exec --task TASK-001 -- cargo test
vwl verify independent HEAD
vwl compose TASK-001
vwl branch
vwl promote --yes --actor human:operator

# Inject TDD & governance skills into current repo (Claude, Copilot, OpenCode, Gemini)
npx @horia-ai/vwl skill install tdd-mutation-testing --harness all
```

### 2. Build and Run Native Rust CLI
```bash
# Build the workspace
cargo build

# Run unit and integration tests
cargo test

# Run strict Clippy linting
cargo clippy --all-targets --all-features -- -D warnings

# Check repository status and canonical base
cargo run -p vwl-cli -- status

# Generate contributor effectiveness, REP, and cost allocation report in terminal
cargo run -p vwl-cli -- report

# Export report to GitHub Pages dashboard (docs/data/ledger_report.json)
cargo run -p vwl-cli -- report --gh-pages

# Replay ledger state
cargo run -p vwl-cli -- replay
```

### 3. Agent Harness & Multi-Harness Skill Management
```bash
# List built-in protocol skills
vwl skill list

# Install independent verifier skill for Claude Code (.claude/skills/)
vwl skill install bounded-verifier --harness claude

# Install economic conservation rules for GitHub Copilot (.github/copilot-instructions.md)
vwl skill install economic-conservation --harness copilot

# Run developer worker using selected agent harness
vwl worker developer TASK-2026-001 --harness opencode
```

### 4. TypeScript / MCP Packages & Mutation Testing
```bash
# Install dependencies
npm install

# Run Vitest test suite across all packages
npm test

# Run Stryker mutation testing (Threshold >= 80%)
cd packages/stripe-mcp && npm run test:mutate
```

---

## 🧪 TDD & Mutation Testing Protocol

Every PR must strictly follow the **Red $\to$ Green $\to$ Refactor $\to$ Mutate** cycle:
1. **Red**: Write unit and integration tests first. Verify they fail.
2. **Green**: Implement minimal production code to pass tests.
3. **Refactor**: Clean up, ensure zero compiler/clippy warnings and strict type adherence.
4. **Mutate**: Execute Stryker mutation testing (`npm run test:mutate` for TypeScript) and `cargo mutants --package vwl-core --file <path> --no-times` (for Rust). Must achieve a **mutation score $\ge 80\%$**.

See [FEATURES.md](FEATURES.md) for the live feature inventory (built vs ongoing M0 vs planned M1–M7) and current limitations.

---

## 📦 Installing & Using VWL (`npx` First — OpenCode & Antigravity IDE)

### Prerequisites & Lifecycle Script Policy
- **Node.js**: **`>= 18.0.0`** (CI runs Node 20; verified on Node 20 & 24).
- **No Cargo required for npm users**: Release tarballs built by [`.github/workflows/publish-package.yml`](.github/workflows/publish-package.yml) bundle native binaries under `packages/vwl/bin/native/<platform>-<arch>/vwl(.exe)` with SHA-256 checksums (`manifest.json`).
- **NPM `postinstall` blocking (`allowScripts`)**: Modern npm/pnpm security settings block `postinstall` scripts by default.
  - Option A (zero scripts needed): Skip `postinstall` and simply run `npx @horia-ai/vwl init` in your repo — VWL works identically without lifecycle scripts.
  - Option B (approve `postinstall`): `npm install-scripts approve @horia-ai/vwl` (npm v11+) or add `@horia-ai/vwl` to your package manager's script allowlist before `npm install`.

### Option 1: From npm (Once Published)
```bash
npx @horia-ai/vwl init --org <your-org>
npx @horia-ai/vwl doctor                   # Expect: READY_FOR_GOVERNED_WORK
npx @horia-ai/vwl --npx-info               # Shows resolved native binary SHA-256
```

### Option 2: From This Cloned Repo (`npx`, No Global Cargo Needed by Downstream Repos)
```bash
npm install
(cd packages/vwl && npm link)
# Verify npx resolves the Rust core authority cleanly:
npx --no-install @horia-ai/vwl --npx-info
```
*(Only needed if hacking on Rust core itself: `cargo install --path crates/vwl-cli --force` builds/installs the newest `~/.cargo/bin/vwl`, which `vwl.js` picks automatically.)*

### Option 3: Unified Setup Command (`--harness`) & Non-Destructive Refresh
Use the **exact same command** for OpenCode, Antigravity IDE, Gemini CLI, Claude Code, GitHub Copilot, or OpenAI Codex:
```bash
npx @horia-ai/vwl init --harness opencode --org <your-org>      # OpenCode
npx @horia-ai/vwl init --harness antigravity --org <your-org>   # Antigravity IDE
npx @horia-ai/vwl init --harness gemini --org <your-org>        # Gemini CLI + Antigravity
npx @horia-ai/vwl init --harness claude --org <your-org>        # Claude Code
npx @horia-ai/vwl init --harness copilot --org <your-org>       # GitHub Copilot CLI / IDE
npx @horia-ai/vwl init --harness codex --org <your-org>         # OpenAI Codex CLI
npx @horia-ai/vwl init --harness all --org <your-org>           # All harnesses (default)

# Refresh skills, role prompts/commands (/spec, /triage, /doctor, /promote),
# isolated subagents, merged hooks, and role-scoped MCP templates anytime:
npx @horia-ai/vwl harness refresh --harness <harness> [--role all|spec_writer|developer|validator]
# Or via skill install:
npx @horia-ai/vwl skill install all --harness <harness>
```

> [!IMPORTANT]
> `vwl harness refresh` merges cleanly without clobbering user config: it preserves custom entries in `.agents/hooks.json`, chains onto existing `.git/hooks/pre-commit` scripts using `# VWL:PRECOMMIT:START..END` fences, upserts fenced sections in `.github/copilot-instructions.md` and `AGENTS.md`, and merges non-destructively into `.mcp.json`, `opencode.json`, `.vscode/mcp.json`, and `.codex/config.toml` while isolating payment/recovery secrets away from `Developer` and `Validator` roles.

### Registering VWL Nodes (`SpecWriter`, `Developer`, `Validator`)
Every autonomous worker or validator runs under an Ed25519/X25519 node identity:
```bash
vwl node init --role spec_writer --name "Spec Writer Node" --alias N001
vwl node init --role developer   --name "Developer Node"   --alias N101
vwl node init --role validator   --name "Validator Node"   --alias N201 \
  --validator-role triage,regression,integration,spec_drift,security,challenger
vwl node list
```
Private keys are never committed: they live in a permanent per-user key home (`~/.vwl/keys/<project-id>/`, override with `VWL_HOME`) shared by every worktree and clone on the machine.
```bash
vwl node keys status                      # where keys live + backup risks
vwl node keys migrate                     # copy legacy repo-local keys into the key home
VWL_BACKUP_PASSPHRASE=... vwl node keys backup --out keys.vwlbackup   # encrypted; store offline
VWL_BACKUP_PASSPHRASE=... vwl node keys restore keys.vwlbackup        # on a new machine
```

### Handoff when a harness runs out of quota
```bash
vwl claim WU-101 --actor N101 && vwl wu begin WU-101 --node N101 --harness opencode
vwl wu checkpoint WU-101 --reason QUOTA_EXHAUSTED --verified prove_RED=sha256:<receipt> --partial implement
vwl wu handoff WU-101 --node N101 --harness claude    # new Execution generation + new fence
vwl wu lineage WU-101
```
Verified (receipt-backed) steps are reused only on an unchanged base; partial work is context only.

### What Gets Installed & What to Expect: **OpenCode**
1. Run `npx @horia-ai/vwl init --harness opencode --org <your-org>`.
2. **What gets installed**:
   - `.vwl/gates.yaml` (stack-detected static gates: Rust, Node/TypeScript, Python, Go)
   - `.git/hooks/pre-commit` (non-bypassable gate runner calling `vwl verify precommit`)
   - `.vwl/skills/<skill>/SKILL.md` & `.opencode/skills/<skill>/SKILL.md` (all 15 VWL skills auto-discovered by OpenCode)
   - `agent-main` branch, `bindings.yaml`, `git_policy.yaml`, encrypted runtime ledger, and `AGENTS.md` governance rules
3. **What to expect**:
   - Starting `opencode` in the repo loads `spec-writer-adversarial-skeptic`, `tdd-mutation-testing`, and `bounded-verifier`.
   - `npx @horia-ai/vwl doctor` confirms `READY_FOR_GOVERNED_WORK`; `npx @horia-ai/vwl status` shows `Canonical Base: <sha>`.
   - `npx @horia-ai/vwl dev --task <ID>` executes the TDD worktree loop and `npx @horia-ai/vwl verifier --task <ID>` runs isolated verification with **0** implementer chat tokens and auto-records `ExecutionRecipe` + `CapabilityUse` metrics.

### What Gets Installed & What to Expect: **Antigravity IDE**
1. Run `npx @horia-ai/vwl init --harness antigravity --org <your-org>` (or `--harness all`).
2. **What gets installed**:
   - `.agents/hooks.json` (`SessionStart` hook running `vwl doctor`)
   - `.agents/skills/<skill>/SKILL.md` (workspace skills auto-discovered by Antigravity IDE)
   - `.vwl/bindings.yaml`, `.vwl/git_policy.yaml`, `.vwl/github_iac_plan.yaml`, `.vwl/nodes/*/profile.yaml`, `.vwl/ledger/envelopes/*.yaml`, `.vwl/runtime_ledger/` (encrypted segments; private `*.key` files stay gitignored in `.gitignore`)
3. **What to expect**:
   - Opening the workspace in Antigravity IDE triggers `.agents/hooks.json` (`SessionStart` -> `vwl doctor -> READY_FOR_GOVERNED_WORK`).
   - Git commits run `.git/hooks/pre-commit`; `vwl verifier` mints Ed25519 executions, records `ExecutionRecipe`/`CapabilityUse` telemetry for `vwl metrics --json`, and exports `docs/data/ledger_report.json`.

---

## 🔌 Role-Based MCP Servers & Harness Installation

VWL enforces **strict capability isolation** across node roles. Only install MCP servers permitted for each role:

| Node Role | Allowed / Recommended MCP Servers | Explicitly Disallowed / Must Isolate |
|---|---|---|
| **`Triage` / `SpecWriter`** | GitHub MCP / `github-mcp` (`get_issue`, `list_issues`, `vwl github plan`), read-only workspace search | Private Org recovery keys, payment/Stripe signing keys |
| **`Developer`** | Workspace filesystem, language tooling/linters, `vwl` CLI (`claim`, `work`, `wu submit`, `verify precommit`) | Hidden Validator held-out suites, `@vwl/stripe-mcp` payout/minting tools, Org recovery keys |
| **`Validator` (`Integration`, `Challenger`, `SpecDrift`, `Security`, `Regression`)** | Read-only repository inspection, test/mutation runners, `vwl verify independent`, `vwl verifier` | Implementer conversation logs/memory MCPs (**0 tokens**), write access to candidate worktrees, payment MCPs |
| **`Validator:ShadowSmoke`** | Read-only HTTP/health probes against ephemeral smoke targets (`Gate 18/19`) | Any state-mutating prod DB/payment/webhook MCPs |
| **`Treasury / Escrow Operator` (`M5+`)** | **`@vwl/stripe-mcp`** (`packages/stripe-mcp`: `stripe_create_payment_intent`, `stripe_verify_payment`, `stripe_create_escrow_deposit`), treasury telemetry | Exposed inside autonomous `Developer` or `Validator` agent sandboxes |

### How to Install & Wire VWL MCP Servers
1. **Build the local `@vwl/stripe-mcp` server** (Treasury / Operator nodes only):
   ```bash
   npm run build --workspace=@vwl/stripe-mcp
   # Built entrypoint: packages/stripe-mcp/dist/index.js
   ```
2. **Verify active MCP readiness**:
   ```bash
   npx @horia-ai/vwl mcp list
   npx @horia-ai/vwl mcp status
   ```
3. **Configure MCP entries per harness**:
   - **Antigravity IDE** (`~/.gemini/config/mcp_config.json`) / **Claude Code** (`.mcp.json`):
     ```json
     {
       "mcpServers": {
         "github": {
           "command": "npx",
           "args": ["-y", "@modelcontextprotocol/server-github"],
           "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "${GH_TOKEN}" }
         },
         "vwl-stripe": {
           "command": "node",
           "args": ["/ABS/PATH/TO/vwl/packages/stripe-mcp/dist/index.js"],
           "env": { "STRIPE_SECRET_KEY": "${STRIPE_SECRET_KEY}" }
         }
       }
     }
     ```
   - **OpenCode** (`opencode.json` in project or `~/.config/opencode/opencode.json`):
     ```json
     {
       "mcp": {
         "github": {
           "type": "local",
           "command": ["npx", "-y", "@modelcontextprotocol/server-github"]
         },
         "vwl-stripe": {
           "type": "local",
           "command": ["node", "packages/stripe-mcp/dist/index.js"]
         }
       }
     }
     ```
   - **GitHub Copilot** (`.vscode/mcp.json`, auto-merged via `vwl harness refresh --harness copilot`):
     ```json
     {
       "servers": {
         "github": {
           "command": "npx",
           "args": ["-y", "@modelcontextprotocol/server-github"],
           "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "${GH_TOKEN}" }
         }
       }
     }
     ```
   - **OpenAI Codex CLI** (`.codex/config.toml` or `~/.codex/config.toml`, fenced `# VWL:MCP:START..END` via `vwl harness refresh --harness codex`):
     ```toml
     [mcp_servers.github]
     command = "npx"
     args = ["-y", "@modelcontextprotocol/server-github"]
     env_vars = ["GH_TOKEN"]
     ```
   > [!CAUTION]
   > Attach `vwl-stripe` **only** in trusted Operator / Treasury profiles — **never** inside `Developer` or `Validator` sandboxes. Always keep `${STRIPE_SECRET_KEY}` and `${GH_TOKEN}` as environment references, never plaintext literals.

---

## 🚢 Publishing `@horia-ai/vwl` to npm

Publishing is automated via [`.github/workflows/publish-package.yml`](.github/workflows/publish-package.yml) against `https://registry.npmjs.org/` (`publishConfig.access = "public"`, `--provenance`):
1. **`build-binaries` matrix** compiles native `vwl` release binaries for:
   - `linux-x64` (`x86_64-unknown-linux-gnu`)
   - `darwin-arm64` (`aarch64-apple-darwin`)
   - `darwin-x64` (`x86_64-apple-darwin`)
   - `win32-x64` (`x86_64-pc-windows-msvc`)
2. **`publish-npm` job** downloads artifacts into `packages/vwl/bin/native/<platform>-<arch>/vwl(.exe)`, generates `packages/vwl/bin/native/manifest.json` (SHA-256 integrity hashes verified by `vwl.js`), runs `npm test` + `cargo test --workspace`, and publishes `@horia-ai/vwl` via `secrets.NPM_TOKEN` on `v*.*.*` tags or published GitHub Releases.
3. **Dry-Run Verification**:
   ```bash
   # Local tarball dry-run
   npm publish --workspace=@horia-ai/vwl --access public --dry-run
   # Or run GitHub Actions workflow_dispatch with dry_run=true
   ```

---

## 📚 Wiki-LLM & Authoritative Specifications

The complete v2.2 protocol and architecture specifications are curated for LLMs, autonomous coding agents, and developers in [`docs/wiki-llm/`](docs/wiki-llm/README.md) and [`llms.txt`](llms.txt):

- **[VWL v2.2 Core Protocol & Verification Factory](docs/wiki-llm/01-protocol-core-and-verification-factory.md)**: 4-Graph model, WorkUnits, Verification Factory planes/gates/shadow contracts, and Replay.
- **[VWL v2.2 Protocol CLI & GitHub Projection](docs/wiki-llm/02-protocol-cli-and-github-projection.md)**: CLI subcommands (`work`, `verify`, `graph`, `repometer`, `outcome`), TUI, and GitHub WorkHost projection.
- **[VWL Economics & Settlement v1.1](docs/wiki-llm/03-economics-and-settlement.md)**: REP scoring, WORK wages, Escrow, Vesting schedules, Solidity smart contract equivalence, and DEX liquidity.
- **[VWL Bootstrap Work Ledger v1.1](docs/wiki-llm/04-bootstrap-work-ledger.md)**: Falsification gates (G0 through G10) and bootstrap discipline.
- **[Single-File Aggregated LLM Bundle](llms-full.txt)**: Combined, unabridged specification text for instant LLM prompt context ingestion.

---

## 📄 License
Licensed under the [VWL Community Source-Available License](LICENSE) (Usage & Local Evaluation Permitted, No-Distribution, No-Resale). Copyright &copy; 2026 horia-ai / Alex Trifan. All rights reserved.
