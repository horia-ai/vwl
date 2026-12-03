# Moving a repository: what changes, what does not, and `/report`

VWL keeps two things apart (wiki v7.6): **your project** (code, ledger, regressions) and **VWL the product** (where `/report` support feedback goes). Moving either one has different consequences.

## A. You move *your project* repository (rename, new org, GitHub -> other host)
Nothing about `/report` changes: the VWL support destination is decided by the VWL distribution you installed, never by your project's `origin`, `.vwl/project.yaml` or any file in your tree (wiki §537; resolver tracked in #386). A project cannot redirect `/report`, and moving it cannot break it.

What to do:
1. Move the repo with its full history. The ledger (`.vwl/ledger/`, `.vwl/tasks/`, ...) is inside it, so the history moves with it and a fresh clone replays it.
2. Point the clone at the new URL: `git remote set-url origin <new-url>` (store credentials in your git credential helper, **not** in the URL: a tokenised URL is a leak).
3. Update `repository:` in `.vwl/project.yaml` to the new URL. (Known gap #389: several `vwl` commands (`spec from-issue`, `dev --sync`, `gh sync`) still default to `horia-ai/vwl` instead of your project; pass `--repo <owner/repo>` explicitly until #389 lands.)
4. Re-create what lives outside git: GitHub labels/milestones/Issues (`vwl gh plan` then `vwl gh apply` is non-destructive; `vwl gh sync` syncs ledger tasks with Issues), branch protection, GitHub Pages (Settings -> Pages -> Source: GitHub Actions; the workflow `.github/workflows/vwl-pages.yml` moves with the repo), CI secrets.
5. Keys do not move with git. On each machine that works on the project: `vwl node keys status`; if Nodes are missing, restore with `VWL_BACKUP_PASSPHRASE=... vwl node keys restore <file>`.
6. `vwl doctor` must print `READY_FOR_GOVERNED_WORK`; run `vwl pages sync`.
7. Your project's `/regression` records and any `[VWL Regression]` GitHub Issues are project state: GitHub Issues do not transfer between hosts, but the regression records in the ledger are the authority and survive.

## B. The *VWL source/support* repository moves (this one, `horia-ai/vwl`)
This is the case that can affect `/report`. In this repository the things that name the location are:

| Where | What to change |
|---|---|
| `packages/vwl/package.json` (`name`, `repository.url`), `packages/vwl/README.md` | npm scope/name and repo URL |
| `.github/workflows/publish-package.yml`, `gh-pages.yml` | package scope, secrets (`NPM_TOKEN`), Pages URL |
| `README.md` badges and links, `iac/README.md` project board URL | URLs |
| `.vwl/project.yaml` (`repository:`), `.vwl/github_iac_plan.yaml`, `scripts/setup_github_issues.py` | repository and org |
| `crates/vwl-cli/src/main.rs` clap defaults `default_value = "horia-ai/vwl"` and literals in `handle_gh_sync`/`handle_spec_from_issue` calls | tracked in #389: replaced by the Project repo resolver |
| generated text containing `npx @horia-ai/vwl` (AGENTS.md templates, hook text in `main.rs`, `git.rs`, `harness_refresh.rs`, `packages/vwl/bin/vwl.js`) | new package name (tracked in #390) |
| **`/report` support target** | **#386**: ships in the distribution/release metadata. After moving, cut a new release whose metadata names the new support repo; already-installed older binaries keep pointing at the old one until upgraded, so keep the old repo's Issues enabled (or redirected) for one release cycle. |

Checklist: (1) transfer the repo (GitHub redirects the old URL for git/web; Issues, Pages and npm do not follow automatically); (2) update the table above in one PR; (3) release a new version; (4) test `/report` end to end with `vwl feedback prepare` then check the preview's **Destination** line shows the new location; (5) announce the minimum version.

## C. Users with a private mirror / air gap
Save and export instead: `vwl feedback prepare ...` writes `.vwl/reports/<id>.md|json` locally; submit it by hand to whichever support channel you were given. Support reporting is never required for VWL to operate (wiki §540, §549).
