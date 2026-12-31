# Contributing to FerroHelm

Thanks for helping improve FerroHelm! Our guiding rule is simple: **stay ultra-light, fast, secure, and cross-platform (Linux + Windows)** with minimal dependencies and zero idle overhead.

## Local Development

### Prerequisites
- Rust stable (`1.85+`; tested on `1.92.0`)
- Node.js (`20+`) for the Svelte 5 UI shell (`ui/`) and static docs site (`site/`)

### Build & Test Commands
```bash
# Build & pre-gzip the embedded Svelte 5 UI
cd ui && npm install && npm run build && cd ..

# Run workspace tests (including Ed25519 bundle verification)
cargo test --workspace --features ferrohelm-sdk/verify

# Verify feature flags compile cleanly with zero warnings
cargo check -p ferrohelm-core --no-default-features
cargo check -p ferrohelm-core --features tls

# Build the docs & downloads site (https://ferrohelm.karmukil.in)
node site/build.mjs
```

## Building a Custom External Module

Copy [`templates/module-template/`](templates/module-template/) — it includes a standalone `Cargo.toml`, `manifest.json`, JSON-RPC `src/main.rs`, XSS-safe `ui.js`, and signing instructions with `fh-sign`.

## Commit Messages & Releases

Releases are automated on every push to `main` via Conventional Commits:
- `fix:`, `chore:`, `docs:`, `perf:` → **patch** bump (`v1.0.x`)
- `feat:` → **minor** bump (`v1.x.0`)
- `BREAKING CHANGE:` or `feat!:` → **major** bump (`vX.0.0`)

## Guidelines
- Avoid adding heavy crates to `ferrohelm-core` — prefer `std`, OS primitives, or an external on-demand module.
- Never execute raw user-supplied shell strings inside `ferrohelm-helper`; add typed, validated `HelperOp` variants.
- Escape untrusted output in module `ui.js` files and avoid native `alert()`/`confirm()`/`prompt()`.
- License: contributions are dual-licensed under `MIT OR Apache-2.0`.
