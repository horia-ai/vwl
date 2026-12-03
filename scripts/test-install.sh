#!/bin/sh
# Offline test of scripts/install.sh against a fake release directory (file:// base).
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
case "$(uname -s)" in Darwin) os=darwin ;; *) os=linux ;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64 ;; *) arch=x64 ;; esac
asset="vwl-$os-$arch"
rel="$tmp/release"; mkdir -p "$rel"
printf '#!/bin/sh\necho "vwl 9.9.9-test"\n' > "$rel/$asset"
if command -v sha256sum >/dev/null 2>&1; then sum="$(sha256sum "$rel/$asset" | cut -d' ' -f1)"; else sum="$(shasum -a 256 "$rel/$asset" | cut -d' ' -f1)"; fi
echo "$sum  $asset" > "$rel/$asset.sha256"

# 1. good checksum installs and the binary runs
VWL_INSTALL_DIR="$tmp/bin" VWL_RELEASE_BASE="file://$rel" sh "$here/install.sh" >"$tmp/out1" 2>&1 || { cat "$tmp/out1"; echo "FAIL: good install"; exit 1; }
[ "$("$tmp/bin/vwl")" = "vwl 9.9.9-test" ] || { echo "FAIL: installed binary does not run"; exit 1; }
[ -x "$tmp/bin/vwl" ] || { echo "FAIL: not executable"; exit 1; }

# 2. tampered binary is refused and nothing is installed
echo "0000000000000000000000000000000000000000000000000000000000000000  $asset" > "$rel/$asset.sha256"
if VWL_INSTALL_DIR="$tmp/bin2" VWL_RELEASE_BASE="file://$rel" sh "$here/install.sh" >"$tmp/out2" 2>&1; then echo "FAIL: tampered binary was accepted"; exit 1; fi
grep -q "CHECKSUM MISMATCH" "$tmp/out2" || { cat "$tmp/out2"; echo "FAIL: no mismatch message"; exit 1; }
[ ! -e "$tmp/bin2/vwl" ] || { echo "FAIL: tampered binary installed"; exit 1; }

# 3. missing release: no silent success
rm -f "$rel/$asset" "$rel/$asset.sha256"
if VWL_INSTALL_DIR="$tmp/bin3" VWL_RELEASE_BASE="file://$rel" sh "$here/install.sh" >"$tmp/out3" 2>&1; then echo "FAIL: missing release reported success"; exit 1; fi
[ ! -e "$tmp/bin3/vwl" ] || { echo "FAIL: installed from nothing"; exit 1; }
echo "install.sh: 3/3 checks passed"
