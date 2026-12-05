# Two distributions, one source

VWL is built from one source tree and shipped as two distributions. They differ **only** by the values in `scripts/distributions.json`; there is no code fork.

| | Internal | External |
|---|---|---|
| Repo | `Adobe-Experience-Platform/vwl` (git remote `adobe`) | `horia-ai/vwl` (git remote `origin`) |
| npm package | `@aep/vwl` | `@horia-ai/vwl` |
| Publish registry | `https://artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release-local/` | `https://registry.npmjs.org/` |
| Install registry | `.../api/npm/npm-aep-release/` (virtual: local + npmjs) | npmjs |
| `/report` goes to | `Adobe-Experience-Platform/vwl` Issues | `horia-ai/vwl` Issues |

The `/report` target is baked into the binary at build time (`VWL_SUPPORT_REPO`). A project's own `origin` or `project.yaml` can never change it; only `$VWL_HOME/support.yaml` on the user's machine can. Check with `vwl feedback target`.

## Install (users)
Internal: `npm config set @aep:registry https://artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release/` then `npx @aep/vwl setup`.
Public: `npx @horia-ai/vwl setup` (after the first npmjs publish) or `scripts/install.sh`. From a clone: `cargo install --path crates/vwl-cli --force`. Details: `docs/GETTING-STARTED.md`.

## Keep the two repos identical (maintainers)
Both repos hold the same **content** on `main`, plus the same tags. A commit or PR merged in either repo must reach the other. The Adobe `main` is protected (changes only through a pull request, ruleset "Branch Protection - Adobe Source Code Standard"), so Adobe's history also contains sync merge commits that `horia-ai/vwl` does not have; the sync therefore compares content (git trees), not SHAs.
```bash
zsh -l                                 # login shell so GH_TOKEN is your Adobe account (needed for the PR path)
scripts/sync-remotes.sh --dry-run      # show what would move
scripts/sync-remotes.sh                # push content to the repo that is behind (Adobe: sync branch + PR + merge commit)
```
README: the root `README.md` is the public one. The Adobe repo shows its own `.github/README.md`, rendered by `scripts/render-readme.py` from the root README using `scripts/readme-dist.json` (regions marked `<!-- dist:NAME -->`), so each repo shows only its own install and wording. `sync-remotes.sh` adds that one file when it syncs to Adobe, ignores it when comparing content, and never pushes it back. Edit the wording in `readme-dist.json` or the marked regions, then run `python3 scripts/test-render-readme.py`.
Rules: same tree = in sync; one side has no unique content = the other side's content is pushed to it; both have unique content = `DIVERGED`, refused (merge by hand, test, run again). So a PR merged on Adobe reaches `horia-ai/vwl` as a fast-forward when possible, and nothing is silently overwritten. The only intended differences are the `scripts/distributions.json` consumers: npm package name/registry and the `/report` target. Issues, labels and PR discussions stay per repo.

## Issues, labels, milestones in both repos
Planning lives in `horia-ai/vwl` (source of truth). The Adobe repo gets a one-way mirror of labels, milestones and **open** issues:
```bash
zsh -l                                              # DST token = your Adobe GH_TOKEN; SRC token = the PAT in the origin URL
python3 scripts/sync-github-meta.py                 # dry run (counts only)
python3 scripts/sync-github-meta.py --apply         # create what is missing; close mirrored issues whose source closed
```
It keeps `.vwl/mirror/adobe-issues.json` (source number -> Adobe number), never creates an issue twice, never touches issues that exist only on Adobe (e.g. `/report` feedback filed by Adobe users), and appends a footer `Mirrored from horia-ai/vwl#N`. Numbers written inside a mirrored body still refer to `horia-ai/vwl`. Re-run it after creating issues in the source repo.
IaC (`vwl gh plan|apply --repo <owner/repo> --live`): safe parts (the `vwl:*` labels) apply to both repos. The `VWL Verification Gates` ruleset is intentionally NOT applied to the Adobe repo: its required checks do not exist there and would block merges; Adobe's org ruleset ("Branch Protection - Adobe Source Code Standard") already protects `main`.

## Publish (maintainers, from your own machine, never from CI secrets in the repo)
```bash
scripts/publish-dist.sh internal --version 0.1.0-adobe.1 --dry-run   # build, verify, stage, pack; prints the plan, publishes nothing
scripts/publish-dist.sh internal --version 0.1.0-adobe.1             # real publish to npm-aep-release-local (tag next for prereleases)
scripts/publish-dist.sh external --dry-run                           # npmjs; only allowed from a horia-ai/vwl checkout
```
What it does: builds the release binary for your platform with the distribution's support target baked in; runs the binary and refuses if `vwl feedback target` is not the distribution's target; stages `packages/vwl` in a temp dir (your working tree is untouched) with the right name/registry and the binary + SHA-256 manifest; `npm pack`; checks the version does not already exist; publishes with a temporary `.npmrc` (internal uses `$ARTIFACTORY_API_TOKEN` written on the registry path, else your `~/.npmrc`; external uses `$NPM_TOKEN`). Tokens are never printed or written into the repo. The package contains only the binary for the platform you built on; publish from each platform you want to support, or users on other platforms install from a clone.
Verify after publishing: `npm view @aep/vwl --registry https://artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release/`.

## One-time maintainer setup and troubleshooting
- Environment: `ARTIFACTORY_API_TOKEN` (internal) and `NPM_TOKEN` (external, from the horia-ai account) must be exported in your login shell; run the scripts from `zsh -l` / a login shell.
- Optional, so plain `npm publish`/`npm i` also work: add these two lines to `~/.npmrc` (the token is read from the environment, never stored), then check with `npm whoami --registry <registry>`:
```
//artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release/:_authToken=${ARTIFACTORY_API_TOKEN}
//artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release-local/:_authToken=${ARTIFACTORY_API_TOKEN}
```
- `ENEEDAUTH` on `npm publish`: the token is not set for the registry path (see above) or `ARTIFACTORY_API_TOKEN` is not exported.
- `REFUSING: working tree has uncommitted changes`: commit or stash tracked changes (validation runs modify `.vwl/ledger/*`).
- `REFUSING: binary support target ...`: you used `--skip-build` with a binary built for the other distribution; rebuild without it.
- `already exists`: bump `--version` (registries are immutable).
- Current internal release: `@aep/vwl@0.1.0-adobe.1` (tag `next`, darwin-arm64 binary).
