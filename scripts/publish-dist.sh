#!/usr/bin/env bash
# Publish @aep/vwl (internal, Adobe Artifactory) or @horia-ai/vwl (external, npmjs) FROM YOUR MACHINE.
#   scripts/publish-dist.sh <internal|external> [--dry-run] [--skip-build] [--version <semver>] [--tag <dist-tag>]
# Builds the native binary for THIS platform with the distribution's /report support target baked in, verifies
# it, stages packages/vwl (working tree untouched), packs, and publishes.
# Auth (never printed, never written into the repo): internal uses $ARTIFACTORY_API_TOKEN (else ~/.npmrc);
# external uses $NPM_TOKEN (or $ATRIFAN_NPM_TOKEN). External publish is only allowed from a horia-ai/vwl checkout.
set -euo pipefail
[ -n "${BASH_VERSION:-}" ] || exec bash "$0" "$@"
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"

DIST="${1:-}"; shift || true
DRY=0; SKIP_BUILD=0; VERSION=""; TAG=""
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) DRY=1 ;;
    --skip-build) SKIP_BUILD=1 ;;
    --version) shift; VERSION="${1:-}" ;;
    --tag) shift; TAG="${1:-}" ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
  shift
done
case "$DIST" in internal|external) ;; *) echo "usage: $0 <internal|external> [--dry-run] [--skip-build] [--version v] [--tag t]" >&2; exit 2 ;; esac

cfg() { node -e 'const c=require(process.argv[1])[process.argv[2]];console.log(c[process.argv[3]])' "$here/distributions.json" "$DIST" "$1"; }
PKG="$(cfg package)"; REG="$(cfg publishRegistry)"; SUPPORT="$(cfg supportRepo)"; ACCESS="$(cfg access)"

if [ "$DIST" = external ]; then
  origin="$(git -C "$root" remote get-url origin 2>/dev/null | sed -E 's|//[^@/]*@|//|')"
  case "$origin" in *horia-ai/vwl*) ;; *) echo "REFUSING: external distribution may only be published from the horia-ai/vwl repo (origin is '$origin')." >&2; exit 1 ;; esac
fi
if [ "$DRY" = 0 ] && [ -n "$(git -C "$root" status --porcelain --untracked-files=no)" ]; then
  echo "REFUSING: working tree has uncommitted changes." >&2; exit 1
fi

case "$(uname -s)" in Darwin) os=darwin ;; Linux) os=linux ;; *) echo "unsupported build OS $(uname -s)" >&2; exit 1 ;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64 ;; x86_64|amd64) arch=x64 ;; *) echo "unsupported CPU" >&2; exit 1 ;; esac
platarch="$os-$arch"

bin="$root/target/release/vwl"
if [ "$SKIP_BUILD" = 0 ]; then
  echo "[build] cargo build --release -p vwl-cli (support target baked: $SUPPORT)"
  ( cd "$root" && VWL_SUPPORT_REPO="$SUPPORT" cargo build --release -p vwl-cli )
fi

have_bin=0
if [ -x "$bin" ]; then
  have_bin=1
  tmpd="$(mktemp -d)"; trap 'rm -rf "$tmpd"' EXIT
  got="$(cd "$tmpd" && git init -q . && VWL_HOME="$tmpd/h" env -u VWL_SUPPORT_REPO "$bin" feedback target --json | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).support_repo))')"
  if [ "$got" != "$SUPPORT" ]; then
    echo "REFUSING: binary support target is '$got' but the $DIST distribution requires '$SUPPORT'. Rebuild without --skip-build." >&2; exit 1
  fi
  echo "[verify] binary support target = $got"
elif [ "$DRY" = 1 ]; then
  echo "[warn] no release binary at target/release/vwl; dry run continues without one"
else
  echo "REFUSING: no release binary at target/release/vwl (drop --skip-build)." >&2; exit 1
fi

stage="$(mktemp -d)"; trap 'rm -rf "${tmpd:-}" "$stage"' EXIT
node "$here/prepare-dist.mjs" "$DIST" --out "$stage/pkg" >/dev/null
if [ "$have_bin" = 1 ]; then
  mkdir -p "$stage/pkg/bin/native/$platarch"
  cp "$bin" "$stage/pkg/bin/native/$platarch/vwl"; chmod 755 "$stage/pkg/bin/native/$platarch/vwl"
  sum="$( (sha256sum "$bin" 2>/dev/null || shasum -a 256 "$bin") | cut -d' ' -f1)"
  printf '{ "generatedAt": "%s", "binaries": { "%s": { "file": "vwl", "sha256": "sha256:%s" } } }\n' "$(date -u +%FT%TZ)" "$platarch" "$sum" > "$stage/pkg/bin/native/manifest.json"
fi
[ -z "$VERSION" ] || ( cd "$stage/pkg" && npm pkg set "version=$VERSION" >/dev/null )
VER="$(node -p "require('$stage/pkg/package.json').version")"
[ -n "$TAG" ] || { case "$VER" in *-*) TAG=next ;; *) TAG=latest ;; esac }

( cd "$stage/pkg" && npm pack --silent --pack-destination "$stage" >/dev/null )
tgz="$(ls "$stage"/*.tgz | head -n1)"
echo "[pack] $(basename "$tgz") ($PKG@$VER, platforms: ${platarch}$([ "$have_bin" = 1 ] || echo ' NONE'))"

if [ "$DRY" = 1 ]; then
  echo "DRY RUN: would publish $PKG@$VER to $REG with tag '$TAG' (access: $ACCESS). Nothing was published."
  exit 0
fi

rc="$stage/npmrc"; : > "$rc"; chmod 600 "$rc"
host="${REG#https://}"; host="${host%%/*}"
if [ "$DIST" = external ]; then
  tok="${NPM_TOKEN:-${ATRIFAN_NPM_TOKEN:-}}"; [ -n "$tok" ] || { echo "REFUSING: set NPM_TOKEN" >&2; exit 1; }
  printf '//%s/:_authToken=%s\n' "$host" "$tok" > "$rc"
elif [ -n "${ARTIFACTORY_API_TOKEN:-}" ]; then
  # Artifactory needs the token on the registry path itself (a host-level ~/.npmrc entry is not matched).
  printf '//%s:_authToken=%s\n' "${REG#https://}" "$ARTIFACTORY_API_TOKEN" > "$rc"
else
  cp "$HOME/.npmrc" "$rc" 2>/dev/null || true
fi

if npm view "$PKG@$VER" version --registry "$REG" --userconfig "$rc" >/dev/null 2>&1; then
  echo "REFUSING: $PKG@$VER already exists in $REG (bump --version)." >&2; exit 1
fi
npm publish "$tgz" --registry "$REG" --access "$ACCESS" --tag "$TAG" --userconfig "$rc"
echo "published $PKG@$VER ($TAG). Install: see docs/GETTING-STARTED.md"
