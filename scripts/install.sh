#!/bin/sh
# Install the vwl binary without a Rust toolchain: download the release asset for this platform, verify its SHA-256, install it.
#   curl -fsSL https://raw.githubusercontent.com/horia-ai/vwl/main/scripts/install.sh | sh
# Env: VWL_INSTALL_DIR (default ~/.local/bin), VWL_VERSION (default latest), VWL_RELEASE_BASE (override download base, used by tests),
#      VWL_REPO (default horia-ai/vwl). No sudo. Refuses to install when the checksum does not match.
set -eu
REPO="${VWL_REPO:-horia-ai/vwl}"
DEST="${VWL_INSTALL_DIR:-$HOME/.local/bin}"
if [ -n "${VWL_RELEASE_BASE:-}" ]; then BASE="$VWL_RELEASE_BASE"
elif [ -n "${VWL_VERSION:-}" ]; then BASE="https://github.com/$REPO/releases/download/$VWL_VERSION"
else BASE="https://github.com/$REPO/releases/latest/download"; fi

case "$(uname -s)" in
  Darwin) os=darwin ;; Linux) os=linux ;;
  *) echo "vwl: unsupported OS $(uname -s). Build from source: cargo install --git https://github.com/$REPO vwl-cli" >&2; exit 1 ;;
esac
case "$(uname -m)" in
  arm64|aarch64) arch=arm64 ;; x86_64|amd64) arch=x64 ;;
  *) echo "vwl: unsupported CPU $(uname -m)" >&2; exit 1 ;;
esac
asset="vwl-$os-$arch"

sha256() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }

tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
if curl -fsSL "$BASE/$asset" -o "$tmp/vwl" 2>/dev/null && curl -fsSL "$BASE/$asset.sha256" -o "$tmp/vwl.sha256" 2>/dev/null; then
  want="$(cut -d' ' -f1 "$tmp/vwl.sha256" | tr -d '\r\n')"
  got="$(sha256 "$tmp/vwl")"
  if [ "$want" != "$got" ]; then
    echo "vwl: CHECKSUM MISMATCH for $asset (expected $want, got $got). Refusing to install." >&2
    exit 1
  fi
  mkdir -p "$DEST"
  install -m 0755 "$tmp/vwl" "$DEST/vwl"
  echo "vwl installed to $DEST/vwl (sha256 $got)"
  case ":$PATH:" in *":$DEST:"*) ;; *) echo "Add $DEST to your PATH." ;; esac
  exit 0
fi

echo "vwl: no release binary found at $BASE/$asset." >&2
if command -v cargo >/dev/null 2>&1 && [ -z "${VWL_RELEASE_BASE:-}" ]; then
  echo "Falling back to building from source with cargo (a few minutes)..." >&2
  cargo install --git "https://github.com/$REPO" vwl-cli --locked --force
  exit 0
fi
echo "Install Rust (https://rustup.rs) and run: cargo install --git https://github.com/$REPO vwl-cli --locked" >&2
exit 1
