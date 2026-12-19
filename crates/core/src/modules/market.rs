//! Built-in module catalog & status view (Phase 2 adds signed `.tar.zst` installer).

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::routing::get;
use serde::Serialize;

#[derive(Serialize)]
struct BuiltinStatus {
    id: &'static str,
    name: &'static str,
    version: &'static str,
    enabled: bool,
    description: &'static str,
}

#[derive(Serialize)]
struct CatalogItem {
    id: &'static str,
    category: &'static str,
    os: &'static [&'static str],
    capabilities: &'static [&'static str],
    description: &'static str,
}

async fn market_index() -> Json<serde_json::Value> {
    let ver = env!("CARGO_PKG_VERSION");
    let builtin = vec![
        BuiltinStatus { id: "auth", name: "Security & Auth", version: ver, enabled: cfg!(feature = "mod-auth"), description: "Argon2id login, HttpOnly sessions, CSRF guard, and audit log." },
        BuiltinStatus { id: "vitals", name: "System Vitals", version: ver, enabled: cfg!(feature = "mod-vitals"), description: "Live SSE telemetry (CPU, RAM, swap, disks, net, thermals); zero polling when idle." },
        BuiltinStatus { id: "processes", name: "Processes", version: ver, enabled: cfg!(feature = "mod-processes"), description: "Searchable, sortable process inspector and safe signal/kill." },
        BuiltinStatus { id: "files", name: "File Manager", version: ver, enabled: cfg!(feature = "mod-files"), description: "Root-jailed browser, editor with .bak backups, upload/download, and mkdir/delete." },
        BuiltinStatus { id: "terminal", name: "PTY Terminal", version: ver, enabled: cfg!(feature = "mod-terminal"), description: "Multi-tab WebSocket PTY (POSIX & Windows ConPTY) with lazy-loaded xterm.js." },
        BuiltinStatus { id: "logs", name: "System Logs", version: ver, enabled: cfg!(feature = "mod-logs"), description: "journald / Windows Event Log tail with unit filtering and audit fallback." },
        BuiltinStatus { id: "market", name: "Modules", version: ver, enabled: cfg!(feature = "mod-market"), description: "Built-in module status and Tier 2 signed downloadable module catalog." },
    ];

    let catalog = vec![
        // Core OS Admin
        CatalogItem { id: "services", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["ipc_dbus", "sys_privileged"], description: "systemd units & timers (zbus) or Windows SCM services." },
        CatalogItem { id: "storage", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged", "fs_write"], description: "Disks, mounts/fstab/autofs, LVM/Btrfs/ZFS, SMART, RAID." },
        CatalogItem { id: "network", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "NICs, IP/DNS/routes (ip -j), Wi-Fi, Wake-on-LAN." },
        CatalogItem { id: "firewall", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "nftables / ufw / fail2ban or Windows Firewall." },
        CatalogItem { id: "users", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "Users, groups, SSH keys, sudoers." },
        CatalogItem { id: "packages", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["package_manage"], description: "apt / dnf / pacman / apk or winget / Windows Update." },
        CatalogItem { id: "scheduler", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "cron / systemd timers or Windows Task Scheduler." },
        CatalogItem { id: "power", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "Reboot, watchdog, CPU governor, sysctl tuning." },
        // Server & Self-Hosting Stack
        CatalogItem { id: "web-proxy", category: "Server Stack", os: &["linux"], capabilities: &["fs_write", "sys_privileged"], description: "Nginx / Caddy / Apache vhosts, ACME SSL, pre-reload check." },
        CatalogItem { id: "containers", category: "Server Stack", os: &["linux", "windows"], capabilities: &["container_socket"], description: "Podman / Docker via native socket API." },
        CatalogItem { id: "vms", category: "Server Stack", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "KVM / libvirt or Hyper-V." },
        CatalogItem { id: "shares", category: "Server Stack", os: &["linux", "windows"], capabilities: &["fs_write", "sys_privileged"], description: "Samba / NFS / WebDAV / FTP or SMB shares." },
        CatalogItem { id: "databases", category: "Server Stack", os: &["linux", "windows"], capabilities: &["net_outbound", "fs_read"], description: "SQLite / PostgreSQL / MySQL / Redis browser & backups." },
        CatalogItem { id: "dns", category: "Server Stack", os: &["linux"], capabilities: &["fs_write", "sys_privileged"], description: "BIND / Unbound / AdGuard / Pi-hole." },
        CatalogItem { id: "mail", category: "Server Stack", os: &["linux"], capabilities: &["fs_write", "sys_privileged"], description: "Postfix / Dovecot status, queue, and basics." },
        CatalogItem { id: "backups", category: "Server Stack", os: &["linux", "windows"], capabilities: &["fs_read", "net_outbound"], description: "rclone / restic / borg scheduled snapshots." },
        CatalogItem { id: "apps", category: "Server Stack", os: &["linux"], capabilities: &["container_socket", "sys_privileged"], description: "One-click native / Podman templates." },
        // Ops & Alerts
        CatalogItem { id: "metrics-history", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_metrics", "fs_write"], description: "Fixed-size ring-buffer storage for 24h / 7d / 30d graphs." },
        CatalogItem { id: "alerts", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_metrics", "net_outbound"], description: "Threshold alerts -> Webhook, Telegram, Discord, ntfy, email." },
        CatalogItem { id: "tunnels", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_privileged", "net_outbound"], description: "WireGuard, Tailscale, Cloudflare & SSH tunnels." },
        CatalogItem { id: "scripts", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "Saved one-click runbooks and webhook triggers." },
    ];

    Json(serde_json::json!({
        "builtin": builtin,
        "catalog": catalog,
        "registry_note": "Phase 2 wires the static GitHub Releases index.json installer with SHA-256 + Ed25519 signature verification and on-demand Unix socket / Named Pipe spawning (0 MB idle RSS)."
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/market", get(market_index))
}
