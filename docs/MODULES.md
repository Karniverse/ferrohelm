# FerroHelm — Module Catalog

Synthesized from **Cockpit** (zero-idle OS/`systemd`), **Webmin** (deep `/etc` coverage), **Netdata/Beszel** (real-time telemetry & alerts), **1Panel/CasaOS** (modern UX, files, reverse proxy, apps), **Portainer** (containers), and **Windows Admin Center** (SCM, Event Log, PowerShell).

> Every module carries a `manifest.json` declaring its supported OS (`linux`, `windows`), architectures (`x86_64`, `aarch64`), and required capabilities.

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

### Core OS Administration

| ID | Platforms | Key Capabilities | Scope |
|---|---|---|---|
| `services` | Linux, Windows | `IpcDbus` / `SysPrivileged` | `systemd` units & timers (via `zbus`) \| Windows SCM services |
| `storage` | Linux, Windows | `SysPrivileged`, `FsRead`, `FsWrite` | Disks, partitions, mounts/`fstab`/`autofs`, LVM/Btrfs/ZFS, SMART (`smartctl -j`), RAID \| Disk Management |
| `network` | Linux, Windows | `SysPrivileged`, `NetOutbound` | NICs, IP/DNS/routes (`ip -j`), Wi-Fi, Wake-on-LAN |
| `firewall` | Linux, Windows | `SysPrivileged` | `nftables` / `ufw` / `iptables` + `fail2ban` \| Windows Firewall |
| `users` | Linux, Windows | `SysPrivileged` | Local users, groups, SSH `authorized_keys`, `sudoers` \| Local Users/Groups |
| `packages` | Linux, Windows | `PackageManage`, `SysPrivileged` | `apt` / `dnf` / `pacman` / `apk` updates \| `winget` / Windows Update |
| `scheduler` | Linux, Windows | `SysPrivileged`, `FsWrite` | `cron` / `systemd` timers \| Windows Task Scheduler |
| `power` | Linux, Windows | `SysPrivileged` | Reboot/shutdown, watchdog, CPU governor, `sysctl` |

### Server & Self-Hosting Stack

| ID | Platforms | Key Capabilities | Scope |
|---|---|---|---|
| `web-proxy` | Linux | `FsRead`, `FsWrite`, `SysPrivileged` | Nginx / Caddy / Apache vhosts, ACME SSL, pre-reload syntax test |
| `containers` | Linux, Windows | `ContainerSocket` | Podman / Docker via native socket API (no bloated CLI wrappers) |
| `vms` | Linux, Windows | `SysPrivileged` | KVM / `libvirt` \| Hyper-V |
| `shares` | Linux, Windows | `FsRead`, `FsWrite`, `SysPrivileged` | Samba / NFS / WebDAV / FTP \| SMB shares |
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
