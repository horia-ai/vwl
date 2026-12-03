#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@x GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@x
git init -q --bare "$t/a.git"; git init -q --bare "$t/b.git"
git clone -q "$t/a.git" "$t/w" 2>/dev/null; cd "$t/w"; git checkout -q -b main
echo 1 > f; git add f; git commit -qm one; git push -q origin main
git remote add adobe "$t/b.git"
bash "$here/sync-remotes.sh" >/dev/null                       # B empty -> pushed
[ "$(git ls-remote "$t/b.git" main | cut -f1)" = "$(git rev-parse main)" ] || { echo "FAIL: initial sync"; exit 1; }
echo 2 > f; git commit -qam two; git push -q adobe main        # adobe gets ahead
bash "$here/sync-remotes.sh" >/dev/null                       # origin fast-forwarded
[ "$(git ls-remote "$t/a.git" main | cut -f1)" = "$(git rev-parse main)" ] || { echo "FAIL: reverse ff"; exit 1; }
git tag v1; bash "$here/sync-remotes.sh" >/dev/null || true
echo 3 > f; git commit -qam three; git push -q origin main    # origin ahead again
git checkout -q -b other adobe/main; echo 4 > g; git add g; git commit -qm four; git push -q adobe other:main -f
if bash "$here/sync-remotes.sh" >"$t/out" 2>&1; then echo "FAIL: diverged accepted"; exit 1; fi
grep -q DIVERGED "$t/out" || { cat "$t/out"; echo "FAIL: no DIVERGED message"; exit 1; }
# adobe gains an extra merge commit with identical content (protected-branch PR merges): still in sync
git checkout -q main; git reset -q --hard origin/main; git fetch -q adobe; git push -q -f adobe main
git checkout -q -b m2 main; git commit -q --allow-empty -m "merge-ish"; git push -q -f adobe m2:main
bash "$here/sync-remotes.sh" >"$t/out2" 2>&1 || { cat "$t/out2"; echo "FAIL: same-content history difference"; exit 1; }
grep -q "in sync" "$t/out2" || { cat "$t/out2"; echo "FAIL: expected in sync"; exit 1; }
echo "sync-remotes: 4/4 checks passed"
