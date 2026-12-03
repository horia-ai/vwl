# Installing VWL in a project (verified on a fresh repo)

> New to VWL? Read `docs/GETTING-STARTED.md` first. Install routes (internal `@aep/vwl`, public, from a clone) and where `/report` goes: `docs/GETTING-STARTED.md` and `docs/DISTRIBUTIONS.md`. `npx @horia-ai/vwl` is not published yet (#390).

**Daily use is harness-first (no terminals to juggle).** Register your Nodes once (`vwl setup --yes` does it), start each harness session as one Node, and use the slash commands:
```bash
VWL_NODE=N001 opencode     # spec writer session    -> /spec   (admit tasks with runnable acceptance commands)
VWL_NODE=N101 opencode     # developer session      -> /dev    (vwl take ... work in the worktree ... vwl finish)
VWL_NODE=N201 opencode     # validator session      -> /validate (vwl validate: real acceptance, never your own work)
```
In any session `/next` (= `vwl next`, `vwl whoami`) tells you which loop you are in and the one thing to do. The Node decides the role: a developer Node gets the `/dev` loop, a validator Node the `/validate` loop. Identity resolution: `--node`, then `VWL_NODE`, then `vwl node use <alias>`, then the only registered Node. The same Node cannot validate its own work (`INDEPENDENCE_UNAVAILABLE`). If a harness runs out of quota, start another session as the same Node (or another developer Node) and `/dev` again: the ledger hands the work over with notes.


**See it work first (60 seconds, no LLM, no network, no account):**
```bash
vwl demo wow          # 10 asserted steps; transcript in docs/demo/WOW.md; non-zero exit if anything regresses
```
It installs VWL into a throwaway repo, registers three nodes (keys stay out of git), admits a task, lets a harness run out of quota and hands off to another one (STALE_FENCE on the old harness), rejects a bad candidate and confirms the fix with real acceptance proofs, canonicalizes to `agent-main`, replays the state from a fresh clone, explains it (`why`, lineage, Pages) and prepares a sanitized `/report`.


```bash
cargo install --path crates/vwl-cli --force        # or: npx @horia-ai/vwl <cmd> (wrapper delegates to the native binary)
cd <your-repo>
vwl init --harness opencode --validate             # gates (.vwl/gates.yaml), pre-commit hook, skills, AGENTS.md
vwl node init --role spec_writer --name "SpecWriter" --alias N001
vwl node init --role developer   --name "Developer"  --alias N101
vwl node init --role validator   --name "Validator"  --alias N201 --validator-role integration,security
vwl harness refresh --harness opencode             # or claude|gemini|copilot|codex|all: agents, commands, hooks, role MCP profiles
vwl pages install --with-workflow && vwl pages sync   # docs/vwl/ projection + .github/workflows/vwl-pages.yml
vwl doctor                                         # READY_FOR_GOVERNED_WORK
```
Enable GitHub Pages (Settings -> Pages -> Source: GitHub Actions) so the generated workflow publishes `docs/vwl/`. `vwl pages status` shows parity; re-run `vwl pages sync` after ledger changes.

`vwl init`, `vwl node init` and `vwl harness refresh` also add a managed block to `.gitignore` (`*.key`, `.vwl/org/`, `.vwl/worktrees/`, ...) so `git add -A` cannot commit private keys; `vwl doctor` prints `CRITICAL_SECRET_EXPOSURE` if a key file is tracked anyway. This is a convenience guard, not the security boundary: keep keys in the key home and back them up.

## Telemetry / metrics
Zero-backend: ExecutionRecipes and secret-free CapabilityUse events are written to the ledger when Executions run. Read with `vwl metrics [all|node|wu|skill|mcp|tool|model|roleplan] [id] [--json]` (association, not causation; cost/tokens are `UNKNOWN` unless the provider exposes them). No server or collector to install.

## Secret sanitization
`some-command 2>&1 | vwl sanitize` redacts credentials (GitHub/AWS/provider tokens, PEM private keys, Authorization headers, `key=value` secrets, seed phrases) and pseudonymizes home paths; `vwl sanitize --check` exits non-zero if credential material is present. Acceptance-runner output is sanitized before it is stored as Proof, and `vwl doctor` reports sanitizer health. Defense in depth, not a guarantee: always read previews.

## Reporting a problem
`vwl feedback prepare --category bug --command "<what you ran>" --error-code <CODE> --harness opencode --summary "<what happened>"` builds a `vwl.report/v1` envelope from local state (version/build digest, OS/arch, harness, `/doctor` findings), sanitizes it, prints a preview (included/excluded/redacted counts) and writes `.vwl/reports/<ReportID>.{md,json}`. Nothing is uploaded. Source code, raw ledger, prompts, private issues, tokens and keys are never included; `security` reports are marked private (never post them publicly). `vwl feedback verify <file>` detects edits after preview. Submitting to the trusted tracker, ReportID de-duplication and the harness `/report` suggestion are #327; for now attach the exported markdown to an issue at the project repository yourself.

## Keys
Private keys never go in git and, with an OS secure store, never touch disk in plaintext. `VWL_CREDENTIAL_STORE=auto` (default) uses the macOS Keychain (`security`) or Linux Secret Service (`secret-tool`) when present; otherwise it falls back to files under `~/.vwl/keys/<project-id>` (0600) and says so (`file (dev-only fallback)`). Force one with `VWL_CREDENTIAL_STORE=keychain|secret-service|file|dir:<path>`. Each Node has its own account (`nodes/<node-id>/signing.key`, `.../encryption.key`) under service `vwl/<project-id>`.
```bash
vwl node keys status                  # backend + where each key is (secure-store / key-home / repo-only)
vwl node keys migrate                 # copy keys into the active store (non-destructive)
vwl node keys migrate --purge         # after a verified copy, delete the plaintext files (back up first!)
VWL_BACKUP_PASSPHRASE=... vwl node keys backup --out keys.vwlbackup   # encrypted, reads from the store
VWL_BACKUP_PASSPHRASE=... vwl node keys restore keys.vwlbackup        # writes into the active store
```
The Org recovery key (`.vwl/org/recovery_encryption.key`) is still a file; `vwl doctor` warns about it. Tests and `cargo run` force the file store via `.cargo/config.toml` so they never touch your Keychain.

## Your own skills and MCPs (project-scoped, role-allowlisted)
```bash
vwl skill add .opencode/skills/my-skill/SKILL.md --roles developer,validator     # sha256-pinned, repo-local only
vwl mcp add my-mcp --roles developer --command "node tools/my-mcp.js --stdio" --env 'TOKEN=${MY_TOKEN}'
vwl harness refresh --harness opencode      # renders them ONLY into .vwl/mcp/<role>.json for the allowed roles
vwl skill registry                          # list with roles + digests
vwl skill verify                            # non-zero exit if a pinned skill/MCP changed (also a vwl doctor warning)
```
Rules: roles are an explicit allowlist (no role = no grant); a built-in skill or the reserved `github`/`vwl-stripe` MCPs cannot be shadowed; MCP env values must be `${VAR}` references (literal secrets are rejected); re-registering a different definition under the same name is refused. `harness refresh` keeps preserving your own harness files. The manifest is `.vwl/extensions.yaml` (commit it). Runtime enforcement of the role profiles when VWL spawns an agent is #322.

## Scope and isolation (what is and is not enforced)
- Project-scoped files: skills, agents, commands, hooks and MCP entries from `harness refresh` live in the repo (`.opencode/`, `.agents/`, `opencode.json`, ...). Do not use `scripts/install-opencode-user.sh` unless you want them in every project (`--uninstall` removes it).
- Worktree + bounded context: tasks run in a separate git worktree (`vwl work <task>`), TASK.md is bounded by ContextBuilder (no PDK/held-out tests), claims use fenced leases, pre-commit gates are non-bypassable.
- Spawn isolation (#322): when `vwl dev|verifier|worker` launches a harness it builds a per-role plan (`vwl-core::spawn_isolation`) and prints `[VWL isolation] harness=... role=... level=FULL|PARTIAL|NONE`.
  - All harnesses: ambient credentials (`GH_TOKEN`, `GITHUB_TOKEN`, `STRIPE_SECRET_KEY`, `PRIVATE_KEY`, ...) are removed from the child environment, except variables the role's own MCPs reference as `${VAR}`.
  - opencode (FULL): your user-global opencode config dir is replaced by an isolated one (`XDG_CONFIG_HOME`) that contains only the role's MCP servers; project-level MCP servers the role may not use are explicitly disabled; Claude-Code-compat skills are disabled.
  - claude (PARTIAL): `--strict-mcp-config` with only the role's servers; user-global `~/.claude` skills/agents still load.
  - gemini/copilot/codex (NONE): only credential scrubbing; they may still load user-global skills/MCPs. `VWL_STRICT_ISOLATION=1` makes VWL refuse to spawn anything below FULL.
  - Validators: the candidate tree is hashed before the spawn and a mutation is reported as `VIOLATION` afterwards.
- NOT enforced: this is configuration isolation, not an OS sandbox. A harness that ignores these contracts, or an agent running shell commands, is not network/filesystem confined (`SandboxProfile` write/command/network limits and container drivers are still not wired; follow-up on #322).
- Real verification (#321): `vwl verify acceptance <task> [--candidate <sha>] [--setup "npm ci"]` checks the candidate out in a throwaway detached worktree, runs every acceptance command with sensitive env scrubbed and a timeout, records real PASS/FAIL Proofs and a Decision, and exits non-zero on failure. `vwl verify run` is still a placeholder and says so. The validator worker (`vwl verifier`, `vwl worker verifier|run`) now uses the same runner: it judges the candidate sha in a clean worktree (never the live tree), records Inconclusive (never Pass) for anything it did not run, and reports `INFRASTRUCTURE_ERROR` (decision stays Pending) when the environment is broken. Environment knobs: `VWL_VERIFY_SETUP` (commands separated by `;;`, e.g. `npm ci`) and `VWL_VERIFY_TIMEOUT_SECS`. Acceptance entries must be runnable shell commands.

## Install variants (what to exercise when dogfooding)
| Dimension | Options | How |
|---|---|---|
| Profile | start simple (1 developer Node) / small factory (spec writer + developer + validator) / advanced | today `vwl setup --yes` creates the small factory; profile selection is #378 |
| Harness | opencode, claude, codex, gemini, copilot | `vwl setup --yes --harness <name>` or `vwl harness refresh --harness <name>`; isolation: opencode FULL, claude PARTIAL, others none |
| Key storage | macOS Keychain, Linux Secret Service, dir store, file (dev-only) | `VWL_CREDENTIAL_STORE=auto|keychain|secret-service|dir:<path>|file`; check with `vwl node keys status` |
| Validation independence | `--require-independence node|account|domain` | `vwl independence check`; same-host Nodes are one trust domain |
| Connectivity | online, offline after a verified install | offline cache/kit install is #379 |
| Where VWL runs | project-scoped files in the repo (recommended), user-level scripts (`scripts/install-opencode-user.sh`, `--uninstall`) | project-scoped keeps skills/MCPs out of other repos |

Scripted matrix (#383): `scripts/install-matrix.sh [--quick] [--write docs/INSTALL-MATRIX.md]` runs `vwl setup` per harness in clean temp repos (temp `VWL_HOME`, file key store) and asserts doctor READY, hook, slash commands, no tracked keys, node list, `vwl next`; result table in `docs/INSTALL-MATRIX.md`. Found and fixed by it: Copilot had no `/next /dev /validate /spec` (now `.github/prompts/*.prompt.md`). Not yet covered: offline cache, Linux Secret Service, profiles other than solo. To try a variant by hand in a throwaway repo:
```bash
d=$(mktemp -d) && cd $d && git init -q -b main && git commit -q --allow-empty -m init
VWL_HOME=$d/.home VWL_CREDENTIAL_STORE=file vwl setup --yes --harness claude && vwl install status 2>/dev/null; vwl doctor
```
