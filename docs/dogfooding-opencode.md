# Dogfooding VWL with OpenCode

OpenCode runs governed WorkUnits in this repo through the generated `.opencode/` agents/commands/skills, `opencode.json` (role-scoped MCP) and the `.agents/hooks.json` readiness hook.

## One-time setup
```bash
cargo install --path crates/vwl-cli --force     # puts vwl in ~/.cargo/bin (ensure it precedes other vwl on PATH)
vwl harness refresh --harness opencode          # idempotent; commit the generated files
vwl node keys status && vwl node keys migrate   # keys live in ~/.vwl/keys/<project-id>, never in git
VWL_BACKUP_PASSPHRASE=... vwl node keys backup --out ~/vwl-keys.vwlbackup   # keep offline
vwl doctor                                      # READY_FOR_GOVERNED_WORK
```
OpenCode-generated agents: `vwl-spec-writer`, `vwl-developer`, `vwl-validator` (`.opencode/agent/`), slash commands `/spec /triage /doctor /promote` (`.opencode/command/`). Role MCP profiles are in `.vwl/mcp/*.json`; the developer and validator profiles never carry payment/recovery secrets.

## User-level install (all repos)
```bash
scripts/install-opencode-user.sh   # idempotent: skills, vwl-* subagents, /vwl-* commands, fenced AGENTS.md block in ~/.config/opencode
```
It backs up `AGENTS.md` before the first edit, never overwrites user-owned skills of the same name, and uses a `<!-- BEGIN VWL -->` fenced block that re-runs replace in place.

## Governed loop
```bash
vwl frontier                                   # pick a READY task
vwl claim <TASK> --actor N101                  # fenced lease
vwl wu begin <TASK> --node N101 --harness opencode
vwl work <TASK>                                # isolated worktree .vwl/worktrees/<TASK> (keys resolve from the key home)
# RED -> GREEN -> refactor, then:
vwl verify precommit && vwl wu submit <TASK> --candidate <sha> --fence <n> --actor N101
vwl verifier --task <TASK>                     # independent zero-chat verification
```

## When OpenCode runs out of quota
```bash
vwl wu checkpoint <TASK> --reason QUOTA_EXHAUSTED --verified prove_RED=sha256:<receipt> --partial implement --note "where I stopped"
vwl wu handoff <TASK> --node N101 --harness claude    # or codex / copilot / gemini; new generation + new fence
vwl wu lineage <TASK>
```
Only receipt-backed steps are reused, and only if the canonical base did not move; partial work is context.

## Not yet automated
Quota detection from harness output, automatic fallback-harness policy, and task-graph claim transfer across Nodes (tracked in #308).
