#!/usr/bin/env bash
# Keep the CONTENT of `main` identical in both repos: origin (horia-ai/vwl) and adobe (Adobe-Experience-Platform/vwl).
#   scripts/sync-remotes.sh [--dry-run] [--a origin] [--b adobe] [--branch main] [--no-merge]
# Content-based, not SHA-based: Adobe's main is protected (changes only via pull request, merge-commit merges), so its
# history gains sync merge commits that origin does not have. Rules:
#   same tree                         -> in sync
#   B has no unique content vs. base  -> push A's content to B (direct push; if the branch is protected: sync branch + PR,
#                                        merged with a merge commit unless --no-merge)
#   A has no unique content vs. base  -> fast-forward A to B (only when A is an ancestor of B), else ask for a manual merge
#   both have unique content          -> DIVERGED, refuse (merge by hand, test, then run again)
# For the PR path run from a shell whose gh auth is the account that can write to B (login shell: GH_TOKEN).
# Intended differences between the repos live only in scripts/distributions.json consumers (npm target, /report target).
set -euo pipefail
[ -n "${BASH_VERSION:-}" ] || exec bash "$0" "$@"
A=origin; B=adobe; BRANCH=main; DRY=0; MERGE=1
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) DRY=1 ;; --no-merge) MERGE=0 ;; --a) shift; A="$1" ;; --b) shift; B="$1" ;; --branch) shift; BRANCH="$1" ;;
    *) echo "unknown arg $1" >&2; exit 2 ;;
  esac
  shift
done
git fetch -q "$A" --tags
git fetch -q "$B" --tags 2>/dev/null || true
sa="$(git rev-parse --verify --quiet "$A/$BRANCH" || echo none)"
sb="$(git rev-parse --verify --quiet "$B/$BRANCH" || echo none)"
[ "$sa" != none ] || { echo "$A has no $BRANCH" >&2; exit 1; }

push_tags() { [ "$DRY" = 1 ] || git push -q "$1" --tags 2>/dev/null || true; }

push_content() { # remote sha
  local remote="$1" sha="$2"
  if [ "$DRY" = 1 ]; then echo "DRY RUN: would update $remote/$BRANCH to the content of ${sha:0:10}"; return 0; fi
  if git push -q "$remote" "$sha:refs/heads/$BRANCH" 2>/dev/null; then
    push_tags "$remote"; echo "pushed ${sha:0:10} to $remote/$BRANCH"; return 0
  fi
  local br="sync/$BRANCH-${sha:0:10}"
  git push -q "$remote" "$sha:refs/heads/$br" -f
  local url
  url="$(gh pr create -R "$(git remote get-url "$remote" | sed -E 's#^.*github.com[:/]##; s#\.git$##')" --base "$BRANCH" --head "$br" \
        --title "sync: $A/$BRANCH ${sha:0:10}" --body "Content sync from $A (scripts/sync-remotes.sh)." 2>&1 | tail -1)"
  echo "$BRANCH is protected on $remote; opened $url"
  if [ "$MERGE" = 1 ]; then gh pr merge "$url" --merge >/dev/null && echo "merged (merge commit)"; push_tags "$remote"; fi
}

if [ "$sb" = none ]; then push_content "$B" "$sa"; exit 0; fi
if [ "$(git rev-parse "$sa^{tree}")" = "$(git rev-parse "$sb^{tree}")" ]; then echo "in sync (same content at ${sa:0:10} / ${sb:0:10})"; exit 0; fi

mb="$(git merge-base "$sa" "$sb" 2>/dev/null || echo none)"
unique() { # sha: does it carry content not in the merge base?
  [ "$mb" != none ] && git diff --quiet "$mb" "$1" -- 2>/dev/null && return 1 || return 0
}
if ! unique "$sb"; then push_content "$B" "$sa"
elif ! unique "$sa" && git merge-base --is-ancestor "$sa" "$sb"; then
  if [ "$DRY" = 1 ]; then echo "DRY RUN: would fast-forward $A/$BRANCH to ${sb:0:10}"; else git push -q "$A" "$sb:refs/heads/$BRANCH" && push_tags "$A" && echo "fast-forwarded $A/$BRANCH to ${sb:0:10}"; fi
else
  echo "DIVERGED: $A/$BRANCH (${sa:0:10}) and $B/$BRANCH (${sb:0:10}) both have content the other lacks." >&2
  echo "Merge one into the other locally (git merge $B/$BRANCH), run the tests, push to both." >&2
  exit 1
fi
