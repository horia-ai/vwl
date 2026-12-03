# @horia-ai/vwl

Official npm distribution package for the **Virtual Work Ledger (VWL) CLI**.

## 🚀 Quick Usage via NPX

Run any VWL command immediately without manual installation:

```bash
# Initialize VWL in your repo (detects languages, sets up .vwl/gates.yaml & pre-commit hook)
npx @horia-ai/vwl init

# Run pre-commit validator gates
npx @horia-ai/vwl verify precommit

# Check repository ledger status
npx @horia-ai/vwl status

# Replay canonical state
npx @horia-ai/vwl replay

# Generate contributor effectiveness & cost allocation report
npx @horia-ai/vwl report

# Install skills into target agent harnesses
npx @horia-ai/vwl skill install tdd-mutation-testing --harness all
```

## 📦 Global Installation

```bash
# Install globally
npm install -g @horia-ai/vwl

# Execute directly
vwl status
vwl doctor
vwl metrics --json
vwl report --gh-pages
```

## 🛠️ Install from Cloned Repository

```bash
cargo install --path crates/vwl-cli --force
npm install && (cd packages/vwl && npm link)
npx --no-install @horia-ai/vwl --npx-info
```

> Without a native `vwl` binary or `cargo` toolchain on `$PATH`, `vwl.js` falls back to its Node.js subset (`--help`, `status`, `spec`, `wu`, `wallet`, `rep`, `init`, `bootstrap`, `verify precommit`). Full cryptographic ledger commands require the compiled Rust binary.

## 🚢 Publishing to npm (`@horia-ai/vwl`)

- **CI**: Publishing runs automatically in `.github/workflows/publish-package.yml` on `v*.*.*` tags or published GitHub Releases (`npm publish --access public --provenance` using `secrets.NPM_TOKEN`), or manually via `workflow_dispatch` with `dry_run=true`.
- **Local Dry-Run**:
  ```bash
  npm publish --workspace=@horia-ai/vwl --access public --dry-run
  ```
