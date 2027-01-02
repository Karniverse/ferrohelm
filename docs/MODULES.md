# FerroHelm — Module Catalog

Synthesized from **Cockpit** (zero-idle OS/`systemd`), **Webmin** (deep `/etc` coverage), **Netdata/Beszel** (real-time telemetry & alerts), **1Panel/CasaOS** (modern UX, files, reverse proxy, apps), **Portainer** (containers), and **Windows Admin Center** (SCM, Event Log, PowerShell).

> Every module carries a `manifest.json` declaring its supported OS (`linux`, `windows`), architectures (`x86_64`, `aarch64`), and required capabilities.
>
> **Build your own module:** Copy the ready-to-use starter template at [`templates/module-template/`](../templates/module-template/) (includes `Cargo.toml`, `manifest.json`, `src/main.rs`, `ui.js`, and signing/packaging instructions).

---

## Tier 1 — Default Built-in Modules (Cargo feature flags)

Shipped inside `ferrohelm-core` by default; toggleable at compile time via `--no-default-features` / `--features mod-<id>`.

| ID | Feature Flag | Platforms | Capabilities | Scope |
|---|---|---|---|---|
| `auth` | `mod-auth` | Linux, Windows | `SysPrivileged` (optional PAM) | OS/local login, RBAC, sessions, TOTP 2FA, API tokens, audit log |
| `vitals` | `mod-vitals` | Linux, Windows | `SysMetrics` | Live CPU (per-core, load), RAM/swap, disk I/O, network throughput, thermals, uptime |
| `processes` | `mod-processes` | Linux, Windows | `SysMetrics`, `ProcessControl` | Process list/tree, sort/filter, signal/kill, listening ports |
| `files` | `mod-files` | Linux, Windows | `FsRead`, `FsWrite` | File browser, permissions/ownership, chunked upload/download, editor w/ `.bak` backups & syntax check hooks |
| `terminal` | `mod-terminal` | Linux, Windows | `SysPty` | Multi-tab WebSocket PTY (`portable-pty` + `xterm.js`), POSIX + Windows ConPTY |
| `logs` | `mod-logs` | Linux, Windows | `FsRead`, `IpcDbus` | `journald` / Windows Event Log / custom file tail with unit & priority filters |
| `market` | `mod-market` | Linux, Windows | `NetOutbound`, `FsWrite` | Browse static registry, verify Ed25519 + SHA-256, inspect capabilities, install/update/remove modules |

---

## Tier 2 — Downloadable External Modules

Compiled as standalone static micro-binaries (`ferrohelm-mod-<id>`) + lazy-loaded UI chunk (`ui.js`). Spawned on demand and stopped after idle timeout (**0 MB idle RAM**).

> **Direct Downloads & Installation:**
> - **Web catalog:** [ferrohelm.karmukil.in/downloads/](https://ferrohelm.karmukil.in/downloads/) — categorized direct binary & standalone `.tar.gz` downloads by platform (`linux-x86_64`, `linux-aarch64`, `windows-x86_64`).
> - **Marketplace indexes (always latest stable):**
>   - `https://github.com/Karniverse/ferrohelm/releases/latest/download/index-linux-x86_64.json`
>   - `https://github.com/Karniverse/ferrohelm/releases/latest/download/index-linux-aarch64.json`
>   - `https://github.com/Karniverse/ferrohelm/releases/latest/download/index-windows-x86_64.json`
> - **Standalone `.tar.gz` bundles:** published on companion `modules-vX.Y.Z` GitHub Releases (keeping main `vX.Y.Z` releases clean at 8 files); Ed25519 signatures are embedded directly in `index-*.json`.
> - **Install options:** 1-click inside **Modules / Updates**, `install.sh --modules all` (or `id1,id2`), or manual `.tar.gz` upload/drag-and-drop.

### Core OS Administration

| ID | Platforms | Key Capabilities | Scope |
|---|---|---|---|
| `services` | Linux, Windows | `IpcDbus` / `SysPrivileged` | `systemd` units & timers + drop-in/unit file editor w/ `systemd-analyze verify` rollback \| Windows SCM services |
| `storage` | Linux, Windows | `SysPrivileged`, `FsRead`, `FsWrite` | Disks, SMART/NVMe health scores & attributes, GParted-style partition bars, mount/unmount/`fstab`, label, create/format/delete (Admin + type-to-confirm) \| Disk Management |
| `disk-usage` | Linux, Windows | `FsRead` | WizTree-style disk space analyzer with single-pass squarified treemap, top 50 largest files, and extension breakdown (read-only) |
| `gpio` | Linux | `SysPrivileged`, `FsWrite` | SBC GPIO control (persistent latching, pulse, labels, Orange Pi Zero 2W & Pi pinouts), hardware PWM, edge watch, I2C scanner, and thermal fan rules |
| `network` | Linux, Windows | `SysPrivileged`, `NetOutbound` | NICs (link speed, duplex, MAC, MTU, manufacturer, driver, RX/TX), routes, upstream `resolvectl` DNS, Wake-on-LAN |
| `firewall` | Linux, Windows | `SysPrivileged` | Interactive `ufw` rules, default policies, Fail2ban jails, raw `nftables`, click-rule port → process inspector \| Windows Firewall |
| `users` | Linux, Windows | `SysPrivileged` | Local users, groups, SSH `authorized_keys`, `sudoers` \| Local Users/Groups |
| `packages` | Linux, Windows | `PackageManage`, `SysPrivileged` | `apt` / `dnf` / `pacman` / `apk` updates & upgrades w/ live progress bar & streaming log \| `winget` / Windows Update |
| `scheduler` | Linux, Windows | `SysPrivileged`, `FsWrite` | `cron` / `systemd` timers \| Windows Task Scheduler |
| `power` | Linux, Windows | `SysPrivileged` | Reboot/shutdown, watchdog, CPU governor, `sysctl` |

### Server & Self-Hosting Stack

| ID | Platforms | Key Capabilities | Scope |
|---|---|---|---|
| `web-proxy` | Linux, Windows | `FsRead`, `FsWrite`, `SysPrivileged` | Visual site/route editor + Raw tab for **Ferron** (KDL/YAML + `doctor`), Nginx, Caddy, Apache w/ rollback |
| `containers` | Linux, Windows | `ContainerSocket` | Podman / Docker via native socket API (no bloated CLI wrappers) |
| `vms` | Linux, Windows | `SysPrivileged` | KVM / `libvirt` \| Hyper-V |
| `shares` | Linux, Windows | `FsRead`, `FsWrite`, `SysPrivileged` | Visual Samba (`smb.conf` w/ `testparm` rollback) & NFS (`/etc/exports`) CRUD + Raw tab \| SMB shares |
| `databases` | Linux, Windows | `NetOutbound`, `FsRead` | SQLite / PostgreSQL / MySQL / Redis browser & backups |
| `dns` | Linux | `FsRead`, `FsWrite`, `SysPrivileged` | BIND / Unbound / AdGuard / Pi-hole |
| `mail` | Linux | `FsRead`, `FsWrite`, `SysPrivileged` | Postfix / Dovecot status, queue, basic config |
| `backups` | Linux, Windows | `FsRead`, `FsWrite`, `NetOutbound` | `rclone` / `restic` / `borg` scheduled snapshots |
| `apps` | Linux | `ContainerSocket`, `SysPrivileged` | One-click native / Podman app templates & service installers |

### Observability & Operations

| ID | Platforms | Key Capabilities | Scope |
|---|---|---|---|
| `metrics-history` | Linux, Windows | `SysMetrics`, `FsWrite` | Fixed-size ring-buffer / RRD-style storage for 24h / 7d / 30d graphs |
| `alerts` | Linux, Windows | `SysMetrics`, `NetOutbound` | Threshold rules → Webhook, Telegram, Discord, `ntfy`, email |
| `tunnels` | Linux, Windows | `SysPrivileged`, `NetOutbound` | WireGuard, Tailscale, Cloudflare Tunnel, SSH reverse tunnels |
| `scripts` | Linux, Windows | `SysPrivileged` (explicit opt-in) | Saved one-click runbooks & webhook triggers |
