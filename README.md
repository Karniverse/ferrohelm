<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/ferrohelm-banner-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/brand/ferrohelm-banner-light.png" />
    <img alt="FerroHelm — Ultra-lightweight modular server dashboard in Rust & Svelte 5" src="docs/brand/ferrohelm-banner-dark.png" width="100%" />
  </picture>
</p>

<p align="center">
  <a href="https://github.com/Karniverse/ferrohelm/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Karniverse/ferrohelm/ci.yml?branch=main&style=flat-square&logo=githubactions&logoColor=white&label=CI" alt="CI" /></a>
  <a href="https://github.com/Karniverse/ferrohelm/releases"><img src="https://img.shields.io/github/v/release/Karniverse/ferrohelm?style=flat-square&color=e07a3f&label=release" alt="Release" /></a>
  <a href="https://github.com/Karniverse/ferrohelm/releases"><img src="https://img.shields.io/github/downloads/Karniverse/ferrohelm/total?style=flat-square&color=2563eb&label=downloads" alt="Downloads" /></a>
  <a href="https://github.com/Karniverse/ferrohelm/stargazers"><img src="https://img.shields.io/github/stars/Karniverse/ferrohelm?style=flat-square&color=d97706" alt="GitHub Stars" /></a>
  <a href="https://github.com/Karniverse/ferrohelm/commits/main"><img src="https://img.shields.io/github/last-commit/Karniverse/ferrohelm?style=flat-square&label=last%20commit" alt="Last Commit" /></a>
  <a href="LICENSE.md"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-2563eb?style=flat-square" alt="License" /></a>
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-1.85%2B-b7410e?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.85+" /></a>
  <a href="ui/"><img src="https://img.shields.io/badge/Svelte-5-ff3e00?style=flat-square&logo=svelte&logoColor=white" alt="Svelte 5" /></a>
  <a href="#goals--footprint-targets"><img src="https://img.shields.io/badge/platform-Linux%20%28x86__64%20%7C%20aarch64%29%20%7C%20Windows-555555?style=flat-square&logo=linux&logoColor=white" alt="Platforms" /></a>
  <a href="#goals--footprint-targets"><img src="https://img.shields.io/badge/binary%20%28musl%29-1.6%E2%80%931.8%20MB-2ea043?style=flat-square" alt="Binary (musl)" /></a>
  <a href="#goals--footprint-targets"><img src="https://img.shields.io/badge/idle%20RAM-0%E2%80%935.3%20MB-2ea043?style=flat-square" alt="Idle RAM" /></a>
  <a href="docs/MODULES.md"><img src="https://img.shields.io/badge/modules-7%20core%20%2B%2023%20external-e07a3f?style=flat-square" alt="Modules" /></a>
</p>

An ultra-lightweight, cross-platform (**Linux + Windows**), modular server dashboard written in **Rust** with a thin **Svelte 5** UI shell.

> Built for low-RAM homelabs, single-board computers (`aarch64`), VPS nodes, and Windows servers—without Docker, Node runtimes, or heavy background daemons.

**Status:** **v1.0 Stable / v1.1 Ready** — **27 crates**, **8 core views + 23 external modules** (incl. **Disk Usage** WizTree-style treemap, **Storage** GParted-style partitions + **SMART/NVMe** health scores, **GPIO & Hardware** SBC control/PWM/I2C/thermal rules, categorized **CPU/GPU/Storage thermals & fan speeds**, **Ferron** 2.x/3.x visual editor w/ Disable toggle, `systemd` unit/drop-in editor, Firewall port→process inspector, Process Details, Live Package Progress, Shares visual editor, ARM64 SBC Device Tree specs, Inactivity Logout Timer, Proportional Font Scaling, Self-Updater & Per-Module Updates), standalone [custom module template](templates/module-template/), automated SemVer stable releases, **`2.5 MB`** Linux binary & **`~2.5–5.3 MB`** idle RSS (**`0 MB`** w/ `systemd` socket activation).

---

## Screenshots

![FerroHelm Home & Doctor Overview](docs/screenshots/01-overview.png)

| Live Vitals (Smooth Canvas Charts) | Processes (Task Manager Style) |
|---|---|
| ![Live Vitals](docs/screenshots/02-vitals.png) | ![Processes](docs/screenshots/03-processes.png) |

| System Specs (Hardware Inventory) | Modules & Light Theme (23 Signed Modules) |
|---|---|
| ![System Specs](docs/screenshots/04-specs.png) | ![Modules Light Theme](docs/screenshots/05-modules-light.png) |

---

## Goals & Footprint Targets

| Metric | Target |
|---|---|
| **Linux `aarch64-unknown-linux-musl` static (CI measured)** | **1.6 MB** (includes embedded Svelte 5 + `xterm.js`) |
| **Linux `x86_64-unknown-linux-musl` static (CI measured)** | **1.8 MB** (includes embedded Svelte 5 + `xterm.js`) |
| **Windows `x86_64-pc-windows-msvc` core (`ferrohelm.exe`)** | **1.78 MB** (`1,826 KB`, incl. Ed25519 + runner + Settings + UI) |
| **Linux privileged helper (`ferrohelm-helper`)** | **123 KB** (Windows stub; Linux `musl` built in CI) |
| **Linux `x86_64-gnu` core (`ferrohelm`, Debian 13 measured)** | **2.5 MB** (pre-gzipped UI saved **`397.6 KiB`**; incl. Updater/Specs/Fleet/Process Inspector/RBAC/2FA/`xterm.js`) |
| **Linux privileged helper (`ferrohelm-helper`, Debian 13 measured)** | **~623 KB** (`0 MB` idle socket-activated; `0`-wakeup `poll()`) |
| **Linux `musl` idle / active RSS (Phase 2D baseline)** | **1.71 MB** idle · **2.56 MB** active (`ferrohelm-helper`: **428 KB** idle) |
| **Linux glibc RSS (all 21 external modules installed & stopped, v1.0 baseline)** | **5.28 MB (`5,408 kB`)** post-Argon2id (`mallopt(M_MMAP_THRESHOLD, 128K)`) |
| **External modules (23 total: 23 Linux / 22 Windows)** | **188–308 KB** binary / `.tar.gz` (**0 MB idle** when stopped) |
| **UI shell initial bundle (pre-gzipped inside binary)** | **57.2 KiB** JS + **3.16 KiB** CSS (`xterm` lazy-loads at **72.6 KiB**) |
| **Linux idle RAM target** | **2–6 MB RSS** (**0 MB** w/ `systemd` `.socket`) |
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
   └── Tier 2 — Downloadable modules (signed .tar.gz micro-binaries)
         Unix Domain Socket (Linux) / Named Pipe (Windows)
         Spawned on demand → auto-stopped after idle timeout (0 MB idle)
         ├── OS Admin:     services · storage · disk-usage · gpio (Linux) · network · firewall · users · packages · scheduler · power
         ├── Server Stack: web-proxy · containers · vms · shares · databases · dns · mail · backups · apps
         └── Ops & Alerts: metrics-history · alerts · tunnels · scripts
```

- **Zero idle polling:** Telemetry collectors pause automatically when no browser tab is connected.
- **Privilege separation:** Core runs unprivileged; privileged Linux operations route through a minimal helper daemon (`/run/ferrohelm/helper.sock`).
- **Supply-chain security:** Every downloadable module archive is verified with **SHA-256 + Ed25519 signatures** against pinned keys and declares explicit capabilities in `manifest.json` before extraction.
- **Zero-server marketplace:** Modules are distributed via a static GitHub Releases registry (`index-<os>-<arch>.json` + standalone `.tar.gz` bundles).

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/MODULES.md](docs/MODULES.md) for the full Phase 0 spec and module catalog.

---

## Repository Layout

```text
ferrohelm/
├── Cargo.toml                  # Workspace config & size-optimized release profile
├── install.sh                  # One-liner POSIX sh Linux installer & interactive wizard
├── crates/
│   ├── sdk/                    # Shared manifest schema, RPC framing, helper allowlist & verification
│   ├── core/                   # Host binary (feature-flagged built-ins, Updater, Fleet, Specs, RBAC)
│   ├── helper/                 # Socket-activated Linux privileged daemon (allowlisted ops only)
│   └── fh-sign/                # Ed25519 module bundle signing CLI
├── modules/                    # 23 standalone external module crates (0 MB idle until opened)
├── templates/
│   └── module-template/        # Standalone starter template for building custom modules
├── ui/                         # Thin Svelte 5 + Vite shell, SmoothChart & pre-gzip script
├── site/                       # Zero-dep static landing page & docs generator (Cloudflare Pages)
├── deploy/systemd/             # Hardened socket-activation unit files
├── scripts/                    # pack-modules.{sh,ps1} & test-linux.sh
└── docs/                       # Architecture spec, module catalog, brand kit & screenshots
```

---

## Quick Install (Linux)

```sh
curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh
```

Running that in a terminal opens a short interactive wizard (press Enter to accept defaults — localhost `127.0.0.1:9090`, hardened `systemd` socket activation, privileged helper, core-only or all 23 Linux modules). In scripts/CI or when flags are passed, it runs unattended.

<details>
<summary>Non-interactive flags, uninstall &amp; troubleshooting</summary>

```sh
# Unattended defaults (no prompts)
curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh -s -- --yes

# LAN install with all 23 bundled external modules (0 MB idle until opened)
curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh -s -- --bind 0.0.0.0 --port 9090 --modules all

# Preview without making changes (no root needed)
curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sh -s -- --dry-run

# Uninstall (keeps /var/lib/ferrohelm; add --purge to remove data & system user)
curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh -s -- --uninstall
```

- **Slow or stalled `curl`?** On networks with unreachable IPv6 routes, add `-4 --connect-timeout 10` (e.g., `curl -4 --connect-timeout 10 -fsSL ... | sudo sh`).
- **Extra flags:** `--version <tag>`, `--bind <ip>`, `--port <n>`, `--file-root <path>`, `--modules <none|all|id1,id2>`, `--admin-user <name>`, `--admin-password-stdin`, `--archive <path>`, `--prefix <dir>`, `--data-dir <dir>`, `--no-helper`, `--no-systemd`, `--no-start`, `--interactive`.
- **Create an admin account from terminal anytime:**
  ```sh
  sudo -u ferrohelm /usr/local/bin/ferrohelm --data-dir /var/lib/ferrohelm --create-user admin --role admin
  ```
- **Updates (Core & Modules):**
  - Open **Updates** in the UI to view GitHub release notes, schedule automatic checks (`stable` / `beta`), toggle notifications, and trigger one-click verified core updates via `ferrohelm-helper` (existing config, auth, and installed modules are preserved).
  - External modules update independently in **Updates → External Module Updates** or **Modules** (`Update All`), swapping only that module's binary & `ui.js` while keeping `<data_dir>/modules/<id>/state/` intact with zero core downtime.
- **What it sets up:** auto-detects `x86_64`/`aarch64`, verifies `SHA256SUMS.txt`, creates an unprivileged `ferrohelm` user, installs `ferrohelm` + `ferrohelm-helper` + `fh-sign` + hardened `systemd` socket units, and probes `/api/health`.
- **Access:** On `127.0.0.1` (default), connect via `ssh -L 9090:127.0.0.1:9090 <user>@<server-ip>`. When exposing `0.0.0.0`, put HTTPS (Ferron/Caddy/Nginx) in front and enable Secure cookies in Settings.

</details>

---

## Build Your Own Module

Clone [templates/module-template/](templates/module-template/) to create a custom external module in minutes — it includes a standalone `Cargo.toml`, `manifest.json`, JSON-RPC `src/main.rs`, XSS-safe `ui.js`, and packaging/signing instructions using `fh-sign`.

---

## Automated Stable Releases

Every push to `main` automatically computes the next SemVer release tag (`v1.0.0` initially, then `patch` / `minor` on `feat:` / `major` on `BREAKING CHANGE:` via Conventional Commits), stamps the version into `Cargo.toml` and all module manifests, and publishes **two clean GitHub Releases** (keeping the latest 10 stable + 10 module releases):

- **Main release (`vX.Y.Z`) — 8 files only:** static `x86_64`/`aarch64` `musl` `.tar.gz`, Windows `x86_64` `.zip`, `index-{linux-x86_64,linux-aarch64,windows-x86_64}.json`, `ferrohelm-official.pub`, and `SHA256SUMS.txt`.
- **Standalone modules release (`modules-vX.Y.Z`):** all 68 individual `mod-<id>-<target>.tar.gz` bundles (`23` Linux × `2` + `22` Windows) plus `SHA256SUMS.txt`, referenced directly from `index-*.json`. Marked prerelease with `make_latest: false` so it never collides with core updates.
- **Direct categorized downloads:** browse core binaries, marketplace indexes, and all 23 standalone `.tar.gz` module bundles at **[ferrohelm.karmukil.in/downloads/](https://ferrohelm.karmukil.in/downloads/)**.

### Release Signing (Ed25519)

Official module bundles are verified against the pinned Ed25519 public key built into `ferrohelm-core`:

```text
f7743cde5d11e1f6d28252d69da1ff25a10012b69b2fb99f269a3ec04fd49f19
```

To enable automatic signing in CI, add the matching private key hex as the GitHub repository secret **`FERROHELM_SIGNING_KEY`** (`Settings → Secrets and variables → Actions`). When present, `release.yml` signs every standalone `mod-<id>-<target>.tar.gz` with `fh-sign`, embeds `"signature"` directly inside `index-*.json` (no noisy standalone `.sig` clutter on the release page), and attaches `ferrohelm-official.pub`. If the secret is absent, releases still publish with SHA-256 checksums only.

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

# Pack ALL installable signed external module bundles (23 Linux / 22 Windows) (.tar.gz + .sig + .meta.json + index.json)
# Output (gitignored): dist-modules/<os>-<arch>/
bash scripts/pack-modules.sh            # Linux (adds --skip-build to reuse target/release)
powershell -File scripts/pack-modules.ps1   # Windows (adds -SkipBuild to reuse target\release)
```

---

## Roadmap

- [x] **Phase 0 — Architecture & Scaffold:** Finalize name (`FerroHelm`), workspace layout, `sdk` contract, manifest/capability schema, security model, and module catalog.
- [x] **Phase 1 — Ultra-Light Core MVP:** `axum` + `rust-embed`, Svelte 5 shell (`30.3 KiB` gzipped), 7 default feature-flagged modules (`auth`, `vitals`, `processes`, `files`, `terminal`, `logs`, `market`), idle-exit watchdog, and `systemd` socket activation units (`deploy/systemd/`). *Measured: `1.43 MB` `ferrohelm.exe`, `9.04 MB` idle / `10.09 MB` active RSS on Windows.*
- [x] **Phase 2B — Module Engine & `mod-services` Proof:** Private `stdin`/`stdout` RPC runner (spawn on demand, idle reaper → `0 MB`), pure-Rust `.tar.gz` SHA-256 + Ed25519 verifier, `fh-sign` CLI, dynamic `/m/<id>/ui.js` loader, trusted-key API, and `modules/mod-services` (`systemd` / Windows SCM).
- [x] **Phase 2C — Linux Privileged Helper:** `crates/sdk/src/helper.rs` (`HelperOp` allowlist) + `crates/helper` (`ferrohelm-helper`, `LISTEN_FDS`, atomic `.tmp`/`.bak` writes + validator rollback) + hardened `deploy/systemd/ferrohelm-helper.{socket,service}`.
- [x] **Phase 2D — Registry Fetcher & 3 More OS Modules:** Zero-bloat HTTPS `index.json` fetcher (`curl --proto =https`), `mod-storage`, `mod-network` (w/ pure-Rust Wake-on-LAN), and `mod-firewall` (`265–278 KB` each), all bundled in rolling `beta` & `v*` releases.
- [x] **Phase 3A — Core Daily-Driver Modules:** Capability-gated `FH_HELPER_SOCKET` wiring (`mod-firewall`, `mod-services`), **`mod-containers`** (pure-std Podman/Docker Unix socket client), **`mod-packages`** (`apt`/`dpkg`, `pacman`, `apk`, `rpm`, `winget`), **`mod-users`** (`/etc/passwd`, groups, SSH keys), and **`mod-scheduler`** (`systemd` timers, `cron`, Task Scheduler). Verified `16/16` views live on Debian 13 + browser.
- [x] **Phase 3B — Self-Hosting Stack:** Extended `ferrohelm-helper` (`ConfigRead`, `FerronValidate`, `ApacheTest`, `/etc/ferron/`, `/etc/ferron.kdl`, `/etc/ferron.yaml`, `/etc/exports`), added **`mod-web-proxy`** (Nginx, **Ferron** KDL/YAML + `validate`/`doctor` + KDL snippet, Caddy, Apache w/ helper rollback), **`mod-shares`** (Samba `smb.conf` w/ `testparm` rollback, NFS `/etc/exports`, Windows `Get-SmbShare`), **`mod-backups`** (`rclone`/`restic`/`borg` detection, remote names only, backup timers, safe `lsd`/`size` checks), and reusable `scripts/test-linux.sh`. Verified `78/78` API/helper checks & live browser QA on Debian 13.
- [x] **Phase 4 — Complete Server Stack, Ops & Enterprise Hardening:**
  - **10 new pure-std external modules (21 total):** **`mod-metrics-history`** (`57.6 KB` packed binary ring buffer), **`mod-alerts`** (cooldown threshold engine + SSRF-safe Webhook/ntfy), **`mod-databases`** (SQLite live read-only inspector + Postgres/MySQL/Redis detection), **`mod-dns`** (`systemd-resolved`/BIND/Unbound/AdGuard/Pi-hole + helper rollback), **`mod-mail`** (Postfix/Dovecot + allowlisted queue ops), **`mod-power`** (CPU governor, allowlisted `sysctl`, watchdogs, hostname-confirmed reboot/poweroff), **`mod-tunnels`** (WireGuard w/ private keys redacted, Tailscale, `cloudflared`, SSH), **`mod-vms`** (KVM/libvirt & Hyper-V), **`mod-apps`** (8 Podman Quadlet templates incl. **Ferron**, zero Docker), and **`mod-scripts`** (Ed25519-verified non-shell runbooks).
  - **Enterprise Auth v2 & Core Hardening:** backward-compatible `auth.json` v2, multi-user RBAC (`admin`/`operator`/`viewer`), pure-Rust RFC 6238 TOTP 2FA + recovery codes, SHA-256-hashed sessions & Bearer `fh_...` API tokens, per-IP rate limiting, `Semaphore(1)` + `spawn_blocking` Argon2id + `mallopt(M_MMAP_THRESHOLD, 128K)` (**`18.1 MB` → `4.93 MB` RSS!**), tamper-evident SHA-256 hash-chained `audit.jsonl` + verify + JSON/CSV export, `O_NOFOLLOW` + streaming downloads, PTY `Drop` guard + CSWSH origin check + max-8 cap, pinned SHA-256 binary attestation on module spawn, `libc::poll()` 0-wakeup helper loop, hardened CSP/HSTS/COOP/CORP + `ETag`, and `tls.rs` `ConnectInfo` + handshake timeout.
  - **Enterprise UI & Observability:** **`Home & Doctor`** (`0–100` score ring + **Live Socket & Port Map**), **`Ctrl+K` Command Palette**, `#/route` hash routing, grouped sidebar, accessible mobile drawer, WCAG AA light accent, zero native `confirm()`/`prompt()` dialogs, `Logs` severity/tail/export, `Settings` Self-Diagnostics + **Redacted Support Bundle (`.tar.gz`)**. Verified **`50/50`** unit tests, **`152/152`** Debian 13 API/RBAC/helper checks, and **`30/30`** live browser views (`0` console errors).
- [x] **UX, Observability & Packaging Wave:**
  - **Butter-smooth DPR `<canvas>` charts (`SmoothChart.svelte`):** Fritsch–Carlson monotone cubic Hermite splines (zero overshoot), `requestAnimationFrame` easing (pauses on `document.hidden`), `ResizeObserver` non-distorted axes, dynamic `ctx.measureText` Y-axis padding (zero clipping for `KiB/s`/`MiB/s` on desktop & mobile), `30/60/120 pts` window selector, crosshair + hover tooltip, light/dark theme observer. Upgraded both `VitalsView.svelte` and `mod-metrics-history/ui.js`.
  - **System Specs (`GET /api/system/specs` + `SpecsView.svelte`):** 1Panel-style Bento inventory (OS, kernel, DMI/BIOS, CPU model/cores/MHz/governor/flags, RAM/swap/HugePages, NVMe/SSD/HDD block devices, NIC MAC/MTU/speed/driver, AppArmor/SELinux/DRI) with Copy Markdown & Copy JSON.
  - **Fleet Watch (`fleet.rs` + `FleetView.svelte`):** Zero-idle multi-node pull hub (`fleet.json` `0600`, `curl -K -` stdin auth so Bearer `fh_...` tokens never hit argv/`ps`, Admin-only add/remove).
  - **Config Time-Machine (`files.rs` + `FilesView.svelte`):** Symlink-safe `.bak` diff (`GET /api/files/diff`) and one-click audited restore (`POST /api/files/restore`).
  - **Modernized Home & Modules:** Hardware Identity Strip + 6 Quick Jump cards + well-known colored port badges in `OverviewView.svelte`; drag-and-drop multi-file `.tar.gz` + `.meta.json` + `.sig` + `.pub` auto-fill installer + search & category filtering (covering both Installed & Catalog) in `MarketView.svelte`.
  - **Pre-gzipped Embedded UI (`ui/scripts/compress.mjs` + `static_ui.rs`):** Level-9 `.gz` assets saved **`339.0 KiB`**, cutting Debian 13 core binary **`2.5M` → `2.3M`** with `Content-Encoding: gzip`, `Vary: Accept-Encoding`, `-gz` ETag separation, and pure-Rust `gunzip_bytes` fallback for non-gzip clients.
  - **Installable `.tar.gz` Module Packagers:** `scripts/pack-modules.sh` and `scripts/pack-modules.ps1` generate all 21 signed bundles (`.tar.gz` + `.sig` + `.meta.json` + `ferrohelm-dev.pub` + `index.json`) under gitignored `dist-modules/{linux-x86_64,windows-x86_64}/`. Verified **`51/51`** unit tests, **`169/169`** Debian 13 checks, and live browser QA (desktop + `390×844` mobile, **`0` console errors**).
- [x] **v1.0 Stable Polish & Operational Suite:**
  - **Built-in `Updates` & Per-Module Updates:** Release history & expandable changelogs, scheduled checker, notification banner/badge, `systemd-run` helper self-updater, and independent per-module updates (**`Update All`**) preserving `state/`.
  - **Visual Editors Everywhere:** **`mod-web-proxy`** (Ferron KDL, Nginx, Caddy, Apache site cards w/ rollback & reload), **`mod-shares`** (Samba `testparm` CRUD & NFS exports), **`mod-firewall`** (interactive UFW rules, default policies, Fail2ban jails, **click-a-rule port → listening process inspector**), and **`mod-services`** (safe `systemd` drop-in override & local unit editor w/ `systemd-analyze verify` rollback).
  - **Diagnostics & SBC Support:** Clickable **Process Inspector** (full `cmdline`, `systemd` unit, clickable parent/children, listening ports, memory breakdown, safety badge; zero env secret leakage), **ARM64 SBC Specs** (Orange Pi / Raspberry Pi / Rockchip CPU implementer/part lookup, big.LITTLE, Device Tree & SoC), rich **`mod-network`** (link speed, duplex, MAC, MTU, manufacturer/driver, RX/TX, upstream `resolvectl` DNS), **`mod-packages`** live progress streaming, **`mod-storage`** unmounted partition tree, Terminal launch button, CLI `--create-user`, and **`templates/module-template/`**.
  - **Automated Stable Releases:** `.github/workflows/release.yml` automatically bumps SemVer tags on every push to `main` (`v1.0.0`+), publishes standalone `mod-*.tar.gz` + `index-*.json`, and keeps the latest 10 stable releases.
- [x] **v1.1 Hardware, Disks & Observability Suite:**
  - **`mod-disk-usage` (22nd module):** read-only WizTree-style single-pass disk analyzer (`307.5 KB` exe, `0 MB` idle) with squarified `<canvas>` treemap, Top 50 largest files, extension breakdown, and drill-down breadcrumbs.
  - **`mod-storage` GParted + SMART Upgrade:** color-coded horizontal **Partitions** bar, docked Partition Inspector, typed `HelperOp::DiskOp` (mount/unmount/`fstab` w/ `findmnt --verify` rollback, label, create/format/delete w/ `Role::Admin`, Bearer tokens blocked & type-to-confirm exact partition name), plus **Health / SMART** tab (CrystalDiskInfo / Hard Disk Sentinel `0–100%` score, NVMe/SATA attributes, USB `-d sat` fallback, self-tests & zero-install Windows fallback).
  - **`mod-gpio` (23rd module, Linux):** pure-Rust GPIO cdev v1 ioctl (`220.5 KB` exe, zero `libgpiod` dep) w/ persistent output latching, pulse, custom labels, kernel-lock guard, **Orange Pi Zero 2W (26-pin)** & **Raspberry Pi (40-pin)** pinouts, hardware **PWM**, one-shot **Edge Watch**, read-only **I2C Scanner**, and **Thermal Rules** w/ hysteresis.
  - **Categorized Thermals & Cooling Fans (`vitals`):** `CPU`/`GPU`/`Storage`/`Board`/`Battery` sensor groups w/ hardware `max`/`crit` thresholds, session min/max & click-to-graph `SmoothChart`, plus `CPU`/`GPU`/`Chassis` fan RPM & % monitoring (`hwmon`, `thermal_zone`, cached `nvidia-smi`, Windows WMI/LibreHardwareMonitor).
  - **UX & Proxy Fixes:** Ferron 2.x KDL balance-check fallback + site `Disable` toggle (all 4 reverse proxies), configurable **Session Inactivity Logout** countdown pill (`Off` / `5–240 min`, multi-tab sync), and real proportional CSS font scaling (`--ui-scale` + `2xl`/`3xl` presets).

---

## Brand & Assets

Official icons, dark/light banners, GitHub social preview (`docs/brand/ferrohelm-social-preview.png`), web icons, and usage rules live in [docs/brand/BRAND.md](docs/brand/BRAND.md).

---

## License

Dual-licensed under [MIT OR Apache-2.0](LICENSE.md).
