# `vwl intake` — governed GitHub intake + Triage/Spec slot chain

CLI wiring (crate `vwl-cli`) over `vwl-core::intake::IntakeStore`
(VWL wiki v7.7 sections 474, 484, 512-515; GitHub horia-ai/vwl#413).

## Admit an issue

```
vwl intake issue <n> [--from-json <file>] [--wake-id <id>]
```

- Without `--from-json`, fetch the issue through
  `gh api repos/<project repo identity>/issues/<n>`. The project repo identity
  is the same source `vwl project repo` prints (`vwl project repo set
  <owner/repo>`, `.vwl/project.yaml`, or the `origin` remote). Requires the
  GitHub CLI (`gh`) and authentication.
- With `--from-json <file>`, read a recorded GitHub REST issue fixture instead;
  no network is touched (tests use this path).
- `--wake-id <id>` records a provenance wake id on the intake.
- Prints `Admitted`, `Duplicate`, `SkippedClosed`, or `SkippedSelfProjection`.
  Closed issues and VWL projection markers (`<!-- vwl:projection -->` body
  line or `vwl:projection` label) are skipped; projections never re-admit.

## Inspect

```
vwl intake status <n>
```

Shows the intake stage (`Admitted` / `Triaging` / `Triaged` / `Specifying` /
`Specified` / `Closed`), routing / tasks, and the Triage (`TRI-<n>`) and Spec
(`SPEC-<n>`) slot states with holder and fence.

## Triage slot

```
vwl intake triage claim <n> [--node <alias>]
vwl intake triage submit <n> [--routing spec|direct|human|not-actionable] [--reason <text>] [--fence <n>] [--node <alias>]
```

- `spec` routes to the Spec slot; `direct` routes DirectDeveloper (raw issue
  body is the contract, `derived_by: developer`); `human` needs a human;
  `not-actionable` closes triage. Default routing: `spec`.
- The acting Node is `--node`, then `$VWL_NODE`, then `vwl node use`, then
  `vwl whoami` registry rules.
- Claim prints the fence; submit uses it. Pass `--fence` to supply it
  explicitly. Stale fence -> `STALE_FENCE`; slot held by another node ->
  `SLOT_CLAIMED`, in plain language.

## Spec slot

```
vwl intake spec claim <n> [--node <alias>]
vwl intake spec submit <n> [--task <ID> ...] [--fence <n>] [--node <alias>]
```

- Spec is claimable only after Triage routed to `spec`.
- `--task <ID>` may be repeated; produced tasks are linked to the issue
  (lineage is the only scope-membership source). Stage becomes `Specified`.

## `vwl review` gap

`vwl review <pr|branch|sha>` is NOT wired. `vwl validate` has no review-target
path (it validates pending candidate WorkUnits by task id / candidate sha, not
arbitrary PRs, branches or commits), and vwl-core `ReviewTarget` is not exposed
on the CLI. See `vwl intake --help`.
