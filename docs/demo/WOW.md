```text
# VWL WOW demo - zero backend, no network, no LLM, every line asserted
project: <demo-dir>

[1/10] A small project with a bug and a falsifiable test
  ok  vwl binary runs
  ok  test.sh FAILS on the base commit (RED)

[2/10] Install VWL, register SpecWriter / Developer / Validator nodes, keep keys out of git
  ok  vwl init completed
  ok  node N001 registered
  ok  node N101 registered
  ok  node N201 registered
  ok  3 distinct signing keys live in the key home <demo-dir>/.demo-home (not in git)
  ok  git add -A staged NO private key file (init protects them)
  ok  transient worktrees are not tracked
  ok  canonical line agent-main starts at the project base commit

[3/10] SpecWriter admits a falsifiable task into the ledger
  ok  task DEMO-1 admitted with acceptance `sh test.sh`

[4/10] Developer claims DEMO-1 on harness A; harness A runs out of quota mid-way
  ok  claim granted at fence 1
  ok  independent acceptance run proves RED on the base (verifier exits non-zero)
  ok  RED receipt digest captured from the real run
  ok  EX-1 interrupted with QUOTA_EXHAUSTED; lease released

[5/10] Another harness continues: new generation, new fence, only receipt-backed work reused
  ok  EX-2 started: generation 2 at fence 2 on harness claude
  ok  verified RED evidence reused (not re-done)
  ok  partial work is context only, never evidence
  ok  late write from the old harness is rejected: STALE_FENCE

[6/10] Independent verification on a clean checkout: a bad candidate is REJECTED, the fix is CONFIRMED
  ok  candidate 1 REJECTED by real acceptance proof (exit 1)
  ok  candidate 2 Confirmed with a real PASS proof

[7/10] Compose and canonicalize onto agent-main (strict linear CAS)
  ok  agent-main advanced atomically to the confirmed candidate

[8/10] Delete everything but git: a fresh clone replays the same authoritative state
  ok  ledger committed without any private key
  ok  fresh clone replay reconstructs the Confirmed WorkUnit (no chat, cache or keys needed)

[9/10] Explain it: why / lineage / Pages projection
  ok  `vwl why` shows the commit became canonical because of a CONFIRMED decision
  ok  execution lineage EX-1 -> EX-2 with handoff telemetry
  ok  Repo Pages projection is in parity with the ledger

[10/10] Something went wrong? /report prepares a sanitized, local, previewable report
  ok  seeded token and home path are gone from the preview
  ok  preview shows REDACTED markers; nothing was uploaded
  ok  report exported locally under .vwl/reports/

WOW DEMO PASSED (10/10 steps) - zero backend, no network, no LLM; project kept at <demo-dir>
```
