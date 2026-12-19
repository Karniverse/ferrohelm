# FerroHelm

An ultra-lightweight, cross-platform (**Linux + Windows**), modular server dashboard written in **Rust** with a thin **Svelte 5** UI shell.

> Built for low-RAM homelabs, single-board computers (`aarch64`), VPS nodes, and Windows servers—without Docker, Node runtimes, or heavy background daemons.

**Status:** Phase 1 — Ultra-Light Core MVP complete (Windows verified; Linux `musl` ready via `cargo-zigbuild` / CI)

---

## Goals & Footprint Targets

| Metric | Target |
|---|---|
| **Windows `x86_64` release (`ferrohelm.exe`, measured)** | **1.43 MB** (includes embedded Svelte 5 + `xterm.js`) |
| **Windows idle / active WorkingSet (measured)** | **9.04 MB** idle · **10.09 MB** active |
| **UI shell initial bundle (measured, gzipped)** | **30.3 KiB** JS + **2.4 KiB** CSS (`xterm` lazy-loads at 74.3 KiB) |
| **Linux static `musl` target** | **2–5 MB** binary · **2–6 MB** idle RSS (**0 MB** w/ `systemd` `.socket`) |
| **Unloaded downloadable module RAM** | **0 MB RSS** |

*(Avoid UPX compression on ultra-low-RAM boards—it shrinks disk size but decompresses into RAM at startup.)*

---

## Architecture Overview

FerroHelm uses a **two-tier hybrid module model** so you get full Webmin/Cockpit-class coverage without paying for features you don't use:

```text
Browser (Svelte 5 shell · lazy-loads /m/<id>/ui.js only on visit)
   │  SSE (telemetry) · WebSocket (PTY / live logs) · REST
   ▼
ferrohelm-core (Rust · axum + rustls + rust-embed)
   ├── Tier 1 — Built-in modules (Cargo feature flags; zero IPC overhead)
   │     auth · vitals · processes · files · terminal · logs · market
   └── Tier 2 — Downloadable modules (signed .tar.zst micro-binaries)
         Unix Domain Socket (Linux) / Named Pipe (Windows)
         Spawned on demand → auto-stopped after idle timeout (0 MB idle)
         ├── OS Admin:     services · storage · network · firewall · users · packages · scheduler · power
         ├── Server Stack: web-proxy · containers · vms · shares · databases · dns · mail · backups · apps
         └── Ops & Alerts: metrics-history · alerts · tunnels · scripts
```

- **Zero idle polling:** Telemetry collectors pause automatically when no browser tab is connected.
- **Privilege separation:** Core runs unprivileged; privileged Linux operations route through a minimal helper daemon (`/run/ferrohelm.sock`).
- **Supply-chain security:** Every downloadable module archive is verified with **SHA-256 + Ed25519 signatures** against pinned keys and declares explicit capabilities in `manifest.json` before extraction.
- **Zero-server marketplace:** Modules are distributed via a static GitHub Releases registry (`index.json` + signed `.tar.zst` bundles).

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/MODULES.md](docs/MODULES.md) for the full Phase 0 spec and module catalog.

---

## Repository Layout

```text
ferrohelm/
├── Cargo.toml                  # Workspace config & size-optimized release profile
├── crates/
│   ├── sdk/                    # Shared manifest schema, RPC framing, capabilities & OS traits
│   └── core/                   # Host binary skeleton (feature-flagged built-in modules)
├── docs/
│   ├── ARCHITECTURE.md         # Phase 0 design spec, IPC, security & budget targets
│   └── MODULES.md              # Full Tier 1 & Tier 2 module catalog
├── ui/                         # (Phase 1) Thin Svelte 5 + Vite shell & CSS design tokens
└── modules/                    # (Phase 2) External downloadable module crates
```

---

## Build & Cross-Compilation

### Prerequisites
- **Rust** (stable, `1.85+`; tested on `1.92.0`)
- **Targets** (for static Linux + native Windows builds):
  ```bash
  rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl x86_64-pc-windows-msvc
  ```
- **Node.js** (for the Phase 1 Svelte 5 UI shell)

### Quick Commands
```bash
# Check & test workspace
cargo check
cargo test

# Size-optimized release build (host target)
cargo build --release

# Ultra-minimal core build (disable all default built-in modules)
cargo build --release --no-default-features

# Enable optional direct HTTPS (rustls + ring)
cargo build --release --features tls
# Run with: ferrohelm --tls-cert cert.pem --tls-key key.pem

# Static Linux cross-builds (configure linker / zigbuild for your host)
cargo build --release --target x86_64-unknown-linux-musl
cargo build --release --target aarch64-unknown-linux-musl
```

---

## Roadmap

- [x] **Phase 0 — Architecture & Scaffold:** Finalize name (`FerroHelm`), workspace layout, `sdk` contract, manifest/capability schema, security model, and module catalog.
- [x] **Phase 1 — Ultra-Light Core MVP:** `axum` + `rust-embed`, Svelte 5 shell (`30.3 KiB` gzipped), 7 default feature-flagged modules (`auth`, `vitals`, `processes`, `files`, `terminal`, `logs`, `market`), idle-exit watchdog, and `systemd` socket activation units (`deploy/systemd/`). *Measured: `1.43 MB` `ferrohelm.exe`, `9.04 MB` idle / `10.09 MB` active RSS on Windows.*
- [ ] **Phase 2 — Module Engine & Marketplace:** On-demand runner (spawn / healthcheck / idle-kill), Ed25519 + SHA-256 verification, dynamic UI lazy-loading, static GitHub Releases registry, plus first external modules (`services`, `storage`, `network`, `firewall`).
- [ ] **Phase 3 — Server Stack Modules:** `web-proxy`, `containers` (Podman/Docker), `shares`, `users`, `packages`, `scheduler`, `backups`.
- [ ] **Phase 4 — Observability & Multi-Node:** `metrics-history`, `alerts`, `databases`, `vms`, `tunnels`, and optional lightweight multi-node agent mode.

---

## License

Dual-licensed under [MIT OR Apache-2.0](LICENSE.md).
