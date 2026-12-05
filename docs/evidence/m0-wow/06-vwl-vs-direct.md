# M0 dogfood: VWL path vs direct harness on the same issue (exploratory, n=1 per arm)

Issue: horia-ai/vwl#490 "vwl worktree list --json". Same base commit (89b60f3), same objective text, same model (copilot_api/azure/gpt-5.4, OpenCode), scored on the same hidden contract test (never shown to either arm), the existing vwl-cli suite and clippy.

| | VWL arm (governed factory loop) | Direct run 1 | Direct run 2 |
|---|---|---|---|
| Hidden contract test | 2/2 | 2/2 | 2/2 |
| Existing vwl-cli suite | green | green | green |
| Clippy | clean | clean | clean |
| Wall time | 26.4 min | 9.0 min | 11.0 min |
| Agent model (verified per-model in opencode stats) | copilot_api/azure/gpt-5.4 | copilot_api/azure/gpt-5.4 (pinned, usage not captured) | copilot_api/azure/gpt-5.4 (pinned) |
| Agent steps | 44 | not captured | 27 |
| Agent cost | $5.14 | not captured | $1.30 |
| Agent fresh input / output / reasoning tokens | 1,577,610 / 13,378 / 32,496 | not captured | 330,493 / 8,943 / 10,519 |
| Agent cache-read tokens | 2,043,520 | not captured | 740,736 |
| Independent validation | N201, clean checkout, 1 proof | none | none |
| Audit trail | claim, candidate, proof, Decision in the ledger | git commit | git commit |
| Quality-gate bypass | no | no | yes (`--no-verify`: Node tests missing vitest) |
| Unrelated code changed | no | yes (gh issues --offline; artifact of the stripped copy) | no |

CORRECTION (same day): the first version of this table used `opencode stats --project .` deltas, which also contained the orchestrating Claude Sonnet 5.5 session (github-copilot/claude-sonnet-5.5, variant high), not only the agent. The per-model breakdown separates them. Orchestrator spend inside the windows (not an agent cost): VWL window +24 steps / +$4.47, direct run 2 window +5 steps / +$1.94. Tool-call counts could not be split per model and are therefore omitted.

## Reading
- Correctness: a tie on this task.
- Speed: direct was about 2.4-2.9x faster. Agent cost: VWL about 4x ($5.14 vs $1.30); steps 1.6x; output tokens 1.5x; fresh input 4.8x.
- About a third of the VWL arm's extra effort was self-inflicted: the harness inherited CARGO_TARGET_DIR from M0-DISK-001's shared cache and the agent had to fix it (commit 9708d6a); three scope bugs had to be fixed before the loop would run (#491, #493, #495); intake, triage and spec were driven by hand because the loop does not drive them yet (human minutes were not measured).
- Found by the run: the Decision certified 898f70f, not the final HEAD 9708d6a (#498).

## Threats to validity
One task, one model, one run per VWL arm and two direct runs; no variance estimate. The VWL agent read AGENTS.md, the direct agents did not. The direct arms had no independent reviewer (the hidden test is the only external check). Provider inferred from OpenCode's recent-model state (the banner shows only the model id). The default model is the most recently used model in OpenCode's state (#497). Direct run 1 ran outside the project so its usage was not attributed; run 2 fixes that. Small clear task: governance pays least here.

## What would make it conclusive (wiki sections 619-623, 630)
Several tasks stratified by size and risk chosen before seeing results, at least 5 runs per arm with medians and spread, pinned and recorded model route, human minutes in both arms, seeded defects neither arm can see to measure what independent validation catches. Tracked as D0-BENCH-001 (#432).

## After the cost levers (#499) — partial re-run, stopped by the owner (exploratory, n=1, NOT a finished benchmark)

Twin issue #510 (same objective as #490, same pinned model copilot_api/azure/gpt-5.4), run through the factory loop on a base containing M0-COST-001/003/004 and M0-TARGETDIR-001. The owner stopped the run after the agent's first commit, so the loop's own finish + N201 validation of that HEAD were NOT run (no Decision of record for it). Correctness of the agent's commit 2dba0ce was scored afterwards, in a throwaway worktree, exactly like the other arms. Figures are read from the OpenCode session DB with `scripts/agent-trace-report.py`.

| Agent session | VWL before (#490) | VWL after (#510, partial) | Direct run 2 |
|---|---|---|---|
| Sessions | 2 (resume after a self-inflicted gate failure) | 1 main + 1 short follow-up | 1 |
| Steps | 28 + 16 = 44 | 28 (+6 follow-up) | 27 |
| Agent cost | $4.07 + $1.07 = $5.14 | $1.28 (+$0.11) | $1.30 |
| Fresh input tokens | 1,282,223 + 295,387 | 227,672 (+18,921) | 330,493 |
| Reads of main.rs | 9 windows of ~59,000 chars | 6 | 6 windows of ~15,000 chars |
| Wall (agent session) | ~23.5 min | 21.2 min (1,269 s) | ~10-11 min |

Correctness of 2dba0ce (scored after the fact): hidden contract test 2/2 (never shown to the agent), the agent's own acceptance test 3/3, full vwl-cli suite green (19 test binaries, 164 tests, 0 failed), clippy `-D warnings` clean. Same result as the earlier VWL arm and both direct runs.

Reading: agent COST reached parity with the direct arm (about 4x -> about 1.0x) and the second agent session disappeared; agent WALL TIME did not improve (21 min vs 11 min). The trace shows why: the agent ran `vwl verify precommit` before its first commit and it came out as `scope: full (no usable diff)` (331 s), re-ran it after a flaky vwl-core test failed (#455), then the commit hook ran the gates again. Threats to validity: n=1, no independent N201 Decision on this HEAD, the code map missed main.rs in this run (fixed after, M0-COST-006), no same-session direct arm, provider latency varies per step (24-45 s).

Levers landed AFTER that run (each N201-Confirmed on the exact HEAD, none re-measured end to end yet):
- M0-COST-006 (#512, PR #513): code map resolves partial paths (`src/main.rs`) and unbackticked `A::b` symbols.
- M0-FLAKY-001 (#455, PR #516): root cause of the flaky gate (two same-pid tests raced); original fails 12/20 runs, fixed 0/20.
- M0-GATES-003 (#514, PR #517): `verify precommit` before the first commit sees uncommitted and untracked work, so it is scoped instead of FULL (331 s).
- M0-COST-007 (#515, PR #518): the Developer is no longer told to run `vwl verify precommit`; the commit hook runs the gates once.
Not yet implemented: leaf-level test selection beyond the new test-file scope (#488), splitting the 10k-line main.rs (#503), run-budget enforcement of step counts, model routing (#497).

## Dogfood #522 with claude-sonnet-5.5#high (a debugging task, not the #490 feature; exploratory, n=1)

Issue #522 (CI red: cli_tests flaky) -> intake -> `M0-CI-001` -> factory loop -> Developer = github-copilot/claude-sonnet-5.5 variant high (banner confirmed, pinned with the new VWL_HARNESS_MODEL, M0-MODEL-002) -> N201 Confirmed on 93452cf959a5 -> merged (PR #525). Not comparable to the #490 numbers: different task, different model, different pricing basis (Copilot subscription vs the azure/gpt-5.4 gateway).

| Developer session (ses_dbbf4e16...) | value |
|---|---|
| Steps / agent wall | 23 / 868 s (14.5 min) |
| Reported cost | $0.28 (Copilot accounting; not comparable with the gateway's $) |
| Tokens | fresh input 48, output 4,987, reasoning 3,313, cache read 847,488 |
| Tools | 22 shell calls (sed -n windows, grep) + 1 bash, zero full-file reads, zero repeated reads |
| Loop wall (start -> Confirmed) | 1,137 s (19 min) = agent 868 s + finish/N201 validation (acceptance runs the stress script, 2 rounds x 4 parallel suites) about 270 s |
| Human interventions needed | 3 (resume the globally paused loop, release stale claims from the abandoned benchmark, pin the model); all three traced to VWL gaps, filed as #526, #527, #529; the model pin is fixed (M0-MODEL-002) |

Outcome: root cause found and fixed for the failure that reproduced locally (a fixed 1 s sleep in test_cli_factory_pause_then_resume_starts_work raced the child process under CPU load; replaced by a wait on the observable effect) + scripts/stress-cli-tests.sh. NOT fully fixed: the CI-only failures (test_cli_spec_writer_and_role_nodes cli_tests.rs:1595, test_cli_dev_binds_node_...) did not reproduce locally and still fail the publish workflow's `cargo test --workspace`; #522 stays open. Publish dry-run (run 47462067078): all 4 native binaries build (linux-x64, darwin-arm64, darwin-x64, win32-x64); the publish job failed on that flaky test.
