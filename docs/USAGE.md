# Using VWL day to day

VWL turns a repository into a governed factory: **Spec -> WorkUnit -> Developer -> Validator -> Decision -> linear canonical Git**, with every step recorded in an append-only ledger (`.vwl/ledger/`) that a fresh clone can replay. No VWL server, account or telemetry backend is involved.

## 1. Set up (once per repository)
```bash
vwl setup --yes              # init, 3 Nodes (spec writer / developer / validator), harness files, Pages, doctor
vwl demo wow                 # 60-second asserted tour (no LLM, no network)
vwl doctor                   # READY_FOR_GOVERNED_WORK
```
See `docs/INSTALL.md` for install variants (profiles, harnesses, key storage, offline).

## 2. Work from the harness (recommended)
One harness session = one registered Node. Start each session as its Node and use only slash commands:

| Session | Start | Slash commands | What happens |
|---|---|---|---|
| Spec writer | `VWL_NODE=N001 opencode` | `/spec` | admit tasks: full scope in the objective, acceptance = runnable commands |
| Developer | `VWL_NODE=N101 opencode` | `/next`, `/dev` | `vwl take` (claim + isolated worktree) -> work + commit -> `vwl finish` (submit candidate) |
| Validator | `VWL_NODE=N201 opencode` | `/next`, `/validate` | `vwl validate`: real acceptance on a clean checkout, records the Decision |

`vwl whoami` shows which Node/loop a session is; `vwl next` shows the one thing to do. The same Node cannot validate its own work. Claude/Codex/Gemini/Copilot get the same commands via `vwl harness refresh --harness <name>`.

If a harness runs out of quota: start another session as the same Node (or another developer Node) and `/dev` again; the ledger hands over the checkpoint with notes.

## 3. Command cheat-sheet
```bash
vwl spec new --id T-1 --objective "..." -a "<command that must pass>"   # admit a task
vwl next | take [--task T-1] | finish | validate [--task T-1]            # the role loop
vwl dev --task T-1 --harness opencode                                    # spawn a real agent in the worktree
vwl verify acceptance T-1 --candidate <sha> --setup "npm ci"             # explicit independent verification
vwl wu lineage T-1 | wu checkpoint | wu handoff                          # execution lineage / manual handoff
vwl why <sha> | ledger | metrics [--json]                                # explain / inspect / telemetry
vwl ops list --json                                                       # operation catalog for harnesses
```

## 4. Keys, reports, privacy
- Keys: `vwl node keys status|migrate [--purge]|backup|restore` (OS secure store by default; back up before `--purge`).
- Reports: `vwl feedback prepare --category bug --command "..."` builds a sanitized, previewed, local report; nothing is uploaded.
- `some-command 2>&1 | vwl sanitize` redacts secrets; `vwl sanitize --check` fails if any are present.
- Your own skills/MCPs: `vwl skill add`, `vwl mcp add` (role allowlists, digest pins); `vwl skill verify`.

## 5. When something fails
Errors are explained in plain language with the next safe action. `VWL_DETAILS=1` (or `--details`) shows the raw technical error. Common ones: `STALE_FENCE` (another execution owns the task now), `CLAIM_CONFLICT`, `NO_CANDIDATE` (the agent made no commit), `INDEPENDENCE_UNAVAILABLE` (validate with a different Node), `INFRASTRUCTURE_ERROR` (the verification environment is broken; not a task verdict), `SECRET_DETECTED`.

## 6. Dogfooding runbook (VWL builds VWL)
1. Operator opens the three sessions above (or runs `vwl dev` for a real agent).
2. Every spec carries its full scope in the objective (the agent cannot read the GitHub issue) and runnable acceptance commands.
3. Validate with a different Node; for explicit proof use `vwl verify acceptance`.
4. Merge PRs and commit the ledger (`git add -A .vwl`) as the operator; the ledger is part of the repo.
5. File findings as issues; `vwl feedback prepare` for VWL defects.
Known gaps: no OS-level sandbox (config isolation only; opencode FULL, claude PARTIAL), no autonomous `/factory` loop yet (#375), report submission is local-only (#327).
