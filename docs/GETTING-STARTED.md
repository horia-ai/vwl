# Getting started with VWL (from the GitHub repo, step by step)

This guide is for someone who has never seen VWL. Every command below was run for real; where something does not work yet, it says so.

> **Status of distribution (honest):** the `@horia-ai/vwl` npm package and GitHub release binaries are **not published yet** (`npm view @horia-ai/vwl` returns 404; tracked in #390 M0-DIST-001). Until then the only working install is building from this repository. Any `npx @horia-ai/vwl ...` line you still see in older docs does not work for you yet; use `vwl ...`.

## 0. What you need
| Tool | Why | Check |
|---|---|---|
| Git >= 2.30 | worktrees, ledger | `git --version` |
| Rust (stable, via rustup) | build the `vwl` binary | `cargo --version` |
| Node 20+ and npm | only for repos whose acceptance commands use npm | `node --version` |
| One harness CLI (optional but recommended) | the agent that does the work: `opencode`, `claude`, `codex`, `gemini` or `copilot` | `opencode --version` |
| `gh` (optional) | GitHub issues/PRs | `gh auth status` |

## 1. Install VWL
**Fastest (once a release exists, #390):** `curl -fsSL https://raw.githubusercontent.com/horia-ai/vwl/main/scripts/install.sh | sh` downloads the binary for your OS/CPU, verifies its SHA-256 and installs it to `~/.local/bin` (no sudo, refuses on mismatch). If no release exists yet it falls back to `cargo install --git`.

**From a clone (works today):**
```bash
git clone https://github.com/horia-ai/vwl.git
cd vwl
cargo install --path crates/vwl-cli --force      # builds and installs the `vwl` binary into ~/.cargo/bin
vwl --version                                    # vwl 0.1.0
```
Make sure `~/.cargo/bin` is on your `PATH`. (`cargo install --git https://github.com/horia-ai/vwl vwl-cli` should work the same way; it is not yet in the tested install matrix, #383.)

Update later: `git pull && cargo install --path crates/vwl-cli --force`.

## 2. Look before you trust (60 seconds, no LLM, no network, no account)
```bash
vwl demo wow
```
It builds a throwaway repo, registers three Nodes, admits a task, hands work from one harness to another, rejects a bad candidate, confirms a good one on a clean checkout, replays the ledger from a fresh clone and prepares a sanitized report. It exits non-zero if any step breaks. Nothing touches your real repositories.

## 3. Put VWL into **your** project
```bash
cd /path/to/your-project            # an existing git repo, ideally with at least one commit
vwl setup --harness opencode        # or claude | codex | gemini | copilot | all (add --yes only if the folder is not a git repo yet)
vwl doctor                          # expect: READY_FOR_GOVERNED_WORK
```
`vwl setup` creates: `.vwl/` (gates, project config, ledger), a non-bypassable pre-commit hook, three Nodes (N001 spec writer, N101 developer, N201 validator) whose **private keys go to your OS keychain, never into git**, the harness files (slash commands, role subagents, MCP profiles) and the Pages projection. Commit the result (`git add -A .vwl AGENTS.md .opencode; git commit`): the ledger is part of your repo and a fresh clone can replay it.

Read-only checks you can run any time: `vwl doctor`, `vwl node list`, `vwl node keys status`, `vwl whoami`.

## 4. Do work: one harness session per Node
Open three terminals/windows once (or one at a time):
```bash
VWL_NODE=N001 opencode     # spec writer
VWL_NODE=N101 opencode     # developer
VWL_NODE=N201 opencode     # validator (must be a different Node than the developer)
```
| In the session | Type | What it does |
|---|---|---|
| N001 | `/spec <what you want>` | asks for the full scope and runnable acceptance commands, admits a task |
| N101 | `/next` then `/dev` | claims the task, opens an isolated worktree, you/the agent implement with tests, commit, `vwl finish` submits the candidate |
| N201 | `/next` then `/validate` | checks out the candidate in a clean directory, runs the acceptance commands, records the Decision (Confirmed / Rejected) |

`/next` always tells you the one thing to do. No harness? Same loop from a shell: `vwl spec new ...`, `vwl take`, `vwl finish`, `vwl validate`.

When a Decision is **Confirmed**, merge the task branch through your normal PR flow and commit the ledger changes (`git add -A .vwl`).

If your agent runs out of quota mid-task, start any developer session again and `/dev`: the ledger hands over the checkpoint (same Node on another harness, or another developer Node).

## 5. Report a problem
Two different things, never mixed up:
| Situation | Command | Where it goes |
|---|---|---|
| **VWL itself** is broken or confusing | `/report` (CLI: `vwl feedback prepare --category bug --summary "..."`) | a sanitized local report (`.vwl/reports/*.md`) you review; submission to the VWL support tracker is #327, destination logic #386 |
| **Your project's behaviour regressed** | `/regression` (CLI intake is #387; today use `vwl regression ...` / an Issue) | your own project's ledger and GitHub, never VWL support |

`/report` shows exactly what would be sent, excludes source code, ledger payloads, secrets and private keys, and never auto-sends in the default configuration. Use `some-command 2>&1 | vwl sanitize` before pasting any output anywhere.

## 6. Keys: read this once
Private keys live in the macOS Keychain / Linux Secret Service. Back them up: `VWL_BACKUP_PASSPHRASE=... vwl node keys backup --out ~/vwl-keys.vwlbackup`; restore on a new machine with `vwl node keys restore`. Never commit `*.key`.

## 7. Troubleshooting
| Symptom | Meaning / fix |
|---|---|
| `No active node` | start the session as `VWL_NODE=N101 ...` or `vwl node use N101` |
| `CLAIM_CONFLICT` / `STALE_FENCE` | someone else (or a newer execution) owns the task; run `vwl next` |
| `INDEPENDENCE_UNAVAILABLE` | validate with a different Node (and, with `--require-independence`, different account/host) |
| `INFRASTRUCTURE_ERROR` | the verification environment is broken (missing deps?); fix and re-run, it is not a verdict. Use `--setup "npm ci"` |
| doctor says not ready | follow the printed [FATAL]/[DEGRADED] lines |
| any error you do not understand | re-run with `VWL_DETAILS=1`, then `/report` |

More: `docs/USAGE.md` (daily use), `docs/INSTALL.md` (variants, keys, extensions), `docs/DOGFOODING.md` (how VWL builds VWL).
