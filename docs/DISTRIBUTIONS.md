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
Both repos hold the same `main` and tags. A commit or PR merged in either repo must reach the other:
```bash
scripts/sync-remotes.sh --dry-run     # show what would move
scripts/sync-remotes.sh               # fast-forward the repo that is behind (main + tags)
```
It refuses (`DIVERGED`) when both sides have new commits, so nothing is silently overwritten: merge one into the other locally, test, then run it again. Things that legitimately differ between the repos are only `scripts/distributions.json` consumers: the npm package name/registry and the `/report` target. Issues, labels and PR discussions are per-repo.

## Publish (maintainers, from your own machine, never from CI secrets in the repo)
```bash
scripts/publish-dist.sh internal --version 0.1.0-adobe.1 --dry-run   # build, verify, stage, pack; prints the plan, publishes nothing
scripts/publish-dist.sh internal --version 0.1.0-adobe.1             # real publish to npm-aep-release-local (tag next for prereleases)
scripts/publish-dist.sh external --dry-run                           # npmjs; only allowed from a horia-ai/vwl checkout
```
What it does: builds the release binary for your platform with the distribution's support target baked in; runs the binary and refuses if `vwl feedback target` is not the distribution's target; stages `packages/vwl` in a temp dir (your working tree is untouched) with the right name/registry and the binary + SHA-256 manifest; `npm pack`; checks the version does not already exist; publishes with a temporary `.npmrc` (internal uses your `~/.npmrc` or `$ARTIFACTORY_API_TOKEN`; external uses `$NPM_TOKEN`). Tokens are never printed or written into the repo. The package contains only the binary for the platform you built on; publish from each platform you want to support, or users on other platforms install from a clone.
Verify after publishing: `npm view @aep/vwl --registry https://artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release/`.
