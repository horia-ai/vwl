# @horia-ai/vwl

Official npm distribution package for the **Virtual Work Ledger (VWL) CLI**.

* **Node.js Required**: **`>= 18.0.0`**
* **Zero-Postinstall Ready**: Bundled multi-OS native binaries (`bin/native/<platform>-<arch>/vwl`) mean `npx @horia-ai/vwl` works out of the box even if your package manager blocks `postinstall` (`allowScripts`). Run `npm install-scripts approve @horia-ai/vwl` only if you want `npm install` to run auto-init, or simply invoke `npx @horia-ai/vwl init` explicitly.

## 🚀 Quick Usage via NPX (OpenCode & Antigravity IDE)

```bash
# Unified command for OpenCode, Antigravity IDE, Gemini CLI, Claude Code, or Copilot:
npx @horia-ai/vwl init --harness <opencode|antigravity|gemini|claude|copilot|all> --org <your-org>

# Verify all 12 governance/crypto readiness predicates
npx @horia-ai/vwl doctor

# Refresh skills standalone anytime
npx @horia-ai/vwl skill install all --harness <harness>

# Inspect zero-backend telemetry, verification gates, and ledger report
npx @horia-ai/vwl verify precommit
npx @horia-ai/vwl metrics --json
npx @horia-ai/vwl report --gh-pages
```

## 🛠️ Install from Cloned Repository (`npx` Without External Setup)

```bash
npm install
(cd packages/vwl && npm link)
npx --no-install @horia-ai/vwl --npx-info
```

*(Contributors hacking on Rust crates can update `~/.cargo/bin/vwl` via `cargo install --path crates/vwl-cli --force`.)*

## 🚢 Publishing to npm (`@horia-ai/vwl`)

- **CI**: [`.github/workflows/publish-package.yml`](../../.github/workflows/publish-package.yml) compiles `linux-x64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` native binaries into `bin/native/` + `manifest.json`, runs full tests, and publishes with `--access public --provenance` on `v*.*.*` tags or GitHub Releases.
- **Local Dry-Run**:
  ```bash
  npm publish --workspace=@horia-ai/vwl --access public --dry-run
  ```
