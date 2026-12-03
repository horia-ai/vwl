#!/usr/bin/env bash
# Keep `main` (and tags) identical in both repos: origin (horia-ai/vwl) and adobe (Adobe-Experience-Platform/vwl).
#   scripts/sync-remotes.sh [--dry-run] [--a origin] [--b adobe] [--branch main]
# Fast-forward only: whichever remote is behind gets the other's commits. If both have new commits (diverged) it
# refuses and tells you to merge by hand, so a PR merged in one repo never silently overwrites the other.
# The only intended differences between the repos live in scripts/distributions.json (npm target, /report target).
set -euo pipefail
[ -n "${BASH_VERSION:-}" ] || exec bash "$0" "$@"
A=origin; B=adobe; BRANCH=main; DRY=0
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) DRY=1 ;; --a) shift; A="$1" ;; --b) shift; B="$1" ;; --branch) shift; BRANCH="$1" ;;
    *) echo "unknown arg $1" >&2; exit 2 ;;
  esac
  shift
done
git fetch -q "$A" "$BRANCH" --tags
git fetch -q "$B" "$BRANCH" --tags 2>/dev/null || true
sa="$(git rev-parse --verify --quiet "$A/$BRANCH" || echo none)"
sb="$(git rev-parse --verify --quiet "$B/$BRANCH" || echo none)"
[ "$sa" != none ] || { echo "$A has no $BRANCH" >&2; exit 1; }
push() { # remote, sha
  if [ "$DRY" = 1 ]; then echo "DRY RUN: would push ${2:0:10} to $1/$BRANCH (+ tags)"; else git push -q "$1" "$2:refs/heads/$BRANCH" && git push -q "$1" --tags && echo "pushed ${2:0:10} to $1/$BRANCH"; fi
}
if [ "$sa" = "$sb" ]; then echo "in sync at ${sa:0:10}"; exit 0; fi
if [ "$sb" = none ]; then push "$B" "$sa"; exit 0; fi
if git merge-base --is-ancestor "$sb" "$sa"; then push "$B" "$sa"
elif git merge-base --is-ancestor "$sa" "$sb"; then push "$A" "$sb"
else
  echo "DIVERGED: $A/$BRANCH (${sa:0:10}) and $B/$BRANCH (${sb:0:10}) both have commits the other lacks." >&2
  echo "Merge one into the other locally (git merge $B/$BRANCH), run the tests, push to both." >&2
  exit 1
fi
