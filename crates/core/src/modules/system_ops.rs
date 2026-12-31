//! Built-in enterprise diagnostics & observability endpoints:
//! - `GET /api/system/doctor` — 0–100 health score + actionable checks
//! - `GET /api/system/sockets` — live TCP/UDP listening port ↔ PID/process map
//! - `GET /api/system/diagnostics` — core RSS, VmSize, threads, uptime, helper & audit state
//! - `GET /api/system/support-bundle` — redacted `.tar.gz` incident bundle (when `mod-market` enabled)

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::State;
#[cfg(feature = "mod-market")]
use axum::http::StatusCode;
#[cfg(feature = "mod-market")]
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;

#[cfg(feature = "mod-auth")]
use axum::extract::Extension;
#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

const KNOWN_DOCTOR_IDS: &[&str] = &[
    "audit_chain",
    "transport",
    "helper",
    "root_disk",
    "systemd_failed",
    "reboot",
    "core_rss",
];

#[derive(Serialize)]
struct DoctorCheck {
    id: &'static str,
    title: &'static str,
    status: &'static str, // "ok" | "warn" | "fail"
    detail: String,
    fix: String,
    description: &'static str,
    impact: &'static str,
    ignored: bool,
}

fn read_core_mem_kb() -> (u64, u64, u64) {
    #[cfg(unix)]
    {
        let mut rss = 0u64;
        let mut vm = 0u64;
        let mut threads = 0u64;
        if let Ok(raw) = std::fs::read_to_string("/proc/self/status") {
            for line in raw.lines() {
                if let Some(v) = line.strip_prefix("VmRSS:") {
                    rss = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                } else if let Some(v) = line.strip_prefix("VmSize:") {
                    vm = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                } else if let Some(v) = line.strip_prefix("Threads:") {
                    threads = v.trim().parse().unwrap_or(0);
                }
            }
        }
        (rss, vm, threads)
    }
    #[cfg(not(unix))]
    {
        (0, 0, 0)
    }
}

#[cfg(unix)]
fn root_disk_used_pct() -> Option<f64> {
    use std::ffi::CString;
    let mp = CString::new("/").ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(mp.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let total = (stat.f_blocks as u64).saturating_mul(stat.f_frsize as u64);
    let avail = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
    if total == 0 {
        return None;
    }
    Some(((total.saturating_sub(avail)) as f64 / total as f64) * 100.0)
}

#[cfg(unix)]
fn count_failed_units() -> usize {
    std::process::Command::new("systemctl")
        .args(["--failed", "--no-legend", "--no-pager", "--plain"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        })
        .unwrap_or(0)
}

async fn doctor(State(state): State<AppState>) -> Json<Value> {
    let helper_sock = state.config.helper_socket.clone();
    let tls_active = state.config.tls_active;
    let secure_cookie = state.secure_cookie.load(Ordering::Relaxed);
    let (chain_ok, chain_count, chain_err) = state.verify_audit_chain();
    let ignored_ids = state.settings_snapshot().ignored_doctor_checks;

    #[cfg(feature = "mod-auth")]
    let user_count = state.auth.user_count();
    #[cfg(not(feature = "mod-auth"))]
    let user_count = 0usize;

    let res = tokio::task::spawn_blocking(move || {
        let mut score: i32 = 100;
        let mut checks = Vec::new();
        let is_ignored = |id: &str| ignored_ids.iter().any(|x| x == id);

        // 1. Audit chain integrity
        {
            let ig = is_ignored("audit_chain");
            if chain_ok {
                checks.push(DoctorCheck {
                    id: "audit_chain",
                    title: "Audit Log Hash Chain",
                    status: "ok",
                    detail: format!("{chain_count} event(s) verified intact"),
                    fix: String::new(),
                    description: "Verifies the cryptographic SHA-256 hash link across security audit entries in data/audit.jsonl.",
                    impact: "Ignoring a broken chain hides potential tampering or corruption in your security audit history.",
                    ignored: ig,
                });
            } else {
                if !ig {
                    score -= 25;
                }
                checks.push(DoctorCheck {
                    id: "audit_chain",
                    title: "Audit Log Hash Chain",
                    status: "fail",
                    detail: chain_err.unwrap_or_else(|| "Chain verification failed".into()),
                    fix: "Inspect data/audit.jsonl for external tampering.".into(),
                    description: "Verifies the cryptographic SHA-256 hash link across security audit entries in data/audit.jsonl.",
                    impact: "Ignoring a broken chain hides potential tampering or corruption in your security audit history.",
                    ignored: ig,
                });
            }
        }

        // 2. TLS / Cookie security
        {
            let ig = is_ignored("transport");
            if tls_active || secure_cookie {
                checks.push(DoctorCheck {
                    id: "transport",
                    title: "Transport & Cookie Protection",
                    status: "ok",
                    detail: if tls_active { "TLS active + __Host- cookie + HSTS".into() } else { "Secure cookie enabled".into() },
                    fix: String::new(),
                    description: "Ensures dashboard traffic uses HTTPS/TLS and session cookies carry the Secure flag.",
                    impact: "Ignoring this means passwords and session cookies travel in plaintext HTTP — safe only on localhost, SSH tunnels, or private VPNs like WireGuard/Tailscale.",
                    ignored: ig,
                });
            } else {
                if !ig {
                    score -= 10;
                }
                checks.push(DoctorCheck {
                    id: "transport",
                    title: "Transport & Cookie Protection",
                    status: "warn",
                    detail: "HTTP plaintext mode (no TLS / Secure flag)".into(),
                    fix: "Terminate HTTPS via Ferron/Nginx/Caddy or pass --tls-cert/--tls-key, then enable Secure cookies in Settings.".into(),
                    description: "Ensures dashboard traffic uses HTTPS/TLS and session cookies carry the Secure flag.",
                    impact: "Ignoring this means passwords and session cookies travel in plaintext HTTP — safe only on localhost, SSH tunnels, or private VPNs like WireGuard/Tailscale.",
                    ignored: ig,
                });
            }
        }

        // 3. Privileged helper connectivity
        {
            let ig = is_ignored("helper");
            let helper = crate::helper_client::probe_status(&helper_sock);
            if !helper.supported {
                checks.push(DoctorCheck {
                    id: "helper",
                    title: "Privileged Helper",
                    status: "ok",
                    detail: "Not required on Windows".into(),
                    fix: String::new(),
                    description: "Checks connectivity to ferrohelm-helper over its Unix socket for allowlisted privileged actions.",
                    impact: "Ignoring this keeps FerroHelm unprivileged; system config writes, firewall changes, and service restarts will stay read-only.",
                    ignored: ig,
                });
            } else if helper.available {
                checks.push(DoctorCheck {
                    id: "helper",
                    title: "Privileged Helper",
                    status: "ok",
                    detail: format!("Connected ({})", helper.helper_version.unwrap_or_else(|| "ok".into())),
                    fix: String::new(),
                    description: "Checks connectivity to ferrohelm-helper over its Unix socket for allowlisted privileged actions.",
                    impact: "Ignoring this keeps FerroHelm unprivileged; system config writes, firewall changes, and service restarts will stay read-only.",
                    ignored: ig,
                });
            } else {
                if !ig {
                    score -= 10;
                }
                checks.push(DoctorCheck {
                    id: "helper",
                    title: "Privileged Helper",
                    status: "warn",
                    detail: format!("Socket not reachable ({})", helper.detail),
                    fix: "Run: sudo systemctl restart ferrohelm-helper.socket (socket must be owned by ferrohelm:ferrohelm, mode 0600).".into(),
                    description: "Checks connectivity to ferrohelm-helper over its Unix socket for allowlisted privileged actions.",
                    impact: "Ignoring this keeps FerroHelm unprivileged; system config writes, firewall changes, and service restarts will stay read-only.",
                    ignored: ig,
                });
            }
        }

        // 4. Linux root disk, failed units & pending reboot
        #[cfg(unix)]
        {
            if let Some(pct) = root_disk_used_pct() {
                let ig = is_ignored("root_disk");
                let (st, fix, pen) = if pct >= 90.0 {
                    ("fail", "Free disk space on / immediately.", 25)
                } else if pct >= 80.0 {
                    ("warn", "Root filesystem is above 80% capacity.", 10)
                } else {
                    ("ok", "", 0)
                };
                if !ig {
                    score -= pen;
                }
                checks.push(DoctorCheck {
                    id: "root_disk",
                    title: "Root Filesystem Capacity",
                    status: st,
                    detail: format!("{pct:.1}% used"),
                    fix: fix.into(),
                    description: "Tracks free capacity on the root (/) filesystem so logs, updates, and databases do not fill disk.",
                    impact: "Ignoring low disk space can cause service crashes, failed package upgrades, and corrupted databases when / hits 100%.",
                    ignored: ig,
                });
            }

            let ig_units = is_ignored("systemd_failed");
            let failed = count_failed_units();
            if failed == 0 {
                checks.push(DoctorCheck {
                    id: "systemd_failed",
                    title: "systemd Unit Health",
                    status: "ok",
                    detail: "0 failed units".into(),
                    fix: String::new(),
                    description: "Counts systemd services, timers, or sockets currently stuck in a failed state.",
                    impact: "Ignoring failed units may leave background daemons, backups, or scheduled jobs silently offline.",
                    ignored: ig_units,
                });
            } else {
                if !ig_units {
                    score -= (failed as i32 * 5).min(20);
                }
                checks.push(DoctorCheck {
                    id: "systemd_failed",
                    title: "systemd Unit Health",
                    status: "warn",
                    detail: format!("{failed} failed unit(s)"),
                    fix: "Open Logs or Services to inspect failed units.".into(),
                    description: "Counts systemd services, timers, or sockets currently stuck in a failed state.",
                    impact: "Ignoring failed units may leave background daemons, backups, or scheduled jobs silently offline.",
                    ignored: ig_units,
                });
            }

            let ig_reb = is_ignored("reboot");
            let reboot_req = std::path::Path::new("/var/run/reboot-required").exists()
                || std::path::Path::new("/run/reboot-required").exists();
            if reboot_req {
                if !ig_reb {
                    score -= 10;
                }
                checks.push(DoctorCheck {
                    id: "reboot",
                    title: "Pending Reboot",
                    status: "warn",
                    detail: "Kernel or system update requires a reboot".into(),
                    fix: "Schedule a reboot from Power module or terminal.".into(),
                    description: "Detects whether a kernel or core library update is waiting for a system reboot.",
                    impact: "Ignoring a pending reboot leaves older unpatched kernel/library code running in memory until restart.",
                    ignored: ig_reb,
                });
            } else {
                checks.push(DoctorCheck {
                    id: "reboot",
                    title: "Pending Reboot",
                    status: "ok",
                    detail: "No reboot required".into(),
                    fix: String::new(),
                    description: "Detects whether a kernel or core library update is waiting for a system reboot.",
                    impact: "Ignoring a pending reboot leaves older unpatched kernel/library code running in memory until restart.",
                    ignored: ig_reb,
                });
            }
        }

        // 5. Core RSS footprint
        let (rss_kb, _, _) = read_core_mem_kb();
        if rss_kb > 0 {
            let ig = is_ignored("core_rss");
            let status = if rss_kb <= 16_384 { "ok" } else { "warn" };
            if !ig && rss_kb > 32_768 {
                score -= 10;
            }
            checks.push(DoctorCheck {
                id: "core_rss",
                title: "Core Memory Budget",
                status,
                detail: format!("{:.2} MB RSS", rss_kb as f64 / 1024.0),
                fix: if status == "ok" { String::new() } else { "Check active streams or switch to static musl build.".into() },
                description: "Monitors FerroHelm core resident RAM against its ultra-light target budget (<= 16 MB RSS).",
                impact: "Ignoring excessive core RSS may indicate leaked streams or allocator growth on memory-constrained SBCs.",
                ignored: ig,
            });
        }

        let _ = user_count;
        json!({
            "score": score.clamp(0, 100),
            "checks": checks,
            "ignored_count": checks.iter().filter(|c| c.ignored).count(),
        })
    })
    .await
    .unwrap_or_else(|e| json!({ "score": 0, "checks": [], "error": e.to_string() }));

    Json(res)
}

#[cfg(unix)]
fn parse_hex_ip_port(token: &str, ipv6: bool) -> (String, u16) {
    let Some((ip_hex, port_hex)) = token.split_once(':') else {
        return (token.into(), 0);
    };
    let port = u16::from_str_radix(port_hex, 16).unwrap_or(0);
    if !ipv6 && ip_hex.len() == 8 {
        if let Ok(v) = u32::from_str_radix(ip_hex, 16) {
            let b = v.to_le_bytes();
            return (format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]), port);
        }
    } else if ipv6 && ip_hex.len() == 32 {
        if ip_hex == "00000000000000000000000000000000" {
            return ("::".into(), port);
        }
        if ip_hex == "00000000000000000000000001000000" {
            return ("::1".into(), port);
        }
        return (format!("[v6:{}]", &ip_hex[..8]), port);
    }
    (ip_hex.into(), port)
}

#[cfg(unix)]
fn map_inodes_to_pids() -> std::collections::HashMap<String, (u32, String)> {
    let mut map = std::collections::HashMap::new();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return map;
    };
    for ent in procs.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        let fd_dir = ent.path().join("fd");
        let Ok(fds) = std::fs::read_dir(&fd_dir) else {
            continue;
        };
        let mut comm: Option<String> = None;
        for fd in fds.flatten() {
            if let Ok(link) = std::fs::read_link(fd.path()) {
                let s = link.to_string_lossy();
                if let Some(rest) = s.strip_prefix("socket:[") {
                    if let Some(inode) = rest.strip_suffix(']') {
                        let proc_name = comm.get_or_insert_with(|| {
                            std::fs::read_to_string(ent.path().join("comm"))
                                .map(|c| c.trim().to_string())
                                .unwrap_or_default()
                        });
                        map.insert(inode.to_string(), (pid, proc_name.clone()));
                    }
                }
            }
        }
    }
    map
}

#[cfg(unix)]
fn collect_sockets() -> Value {
    let inodes = map_inodes_to_pids();
    let mut rows = Vec::new();
    for (proto, path, is_v6, listen_state) in [
        ("tcp", "/proc/net/tcp", false, "0A"),
        ("tcp6", "/proc/net/tcp6", true, "0A"),
        ("udp", "/proc/net/udp", false, "07"),
        ("udp6", "/proc/net/udp6", true, "07"),
    ] {
        let Ok(raw) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 || cols[3] != listen_state {
                continue;
            }
            let (addr, port) = parse_hex_ip_port(cols[1], is_v6);
            let owner = inodes.get(cols[9]);
            rows.push(json!({
                "proto": proto,
                "addr": addr,
                "port": port,
                "pid": owner.map(|o| o.0),
                "process": owner.map(|o| o.1.as_str()).unwrap_or(""),
                "inode": cols[9],
            }));
        }
    }
    rows.sort_by_key(|r| r.get("port").and_then(|v| v.as_u64()).unwrap_or(0));
    json!({ "source": "proc-net", "sockets": rows })
}

#[cfg(windows)]
fn collect_sockets() -> Value {
    let script = "Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Select-Object -First 120 LocalAddress, LocalPort, OwningProcess | ConvertTo-Json -Compress";
    let rows = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v {
            Value::Array(a) => a,
            obj @ Value::Object(_) => vec![obj],
            _ => vec![],
        })
        .unwrap_or_default()
        .into_iter()
        .map(|r| {
            json!({
                "proto": "tcp",
                "addr": r.get("LocalAddress").and_then(|x| x.as_str()).unwrap_or(""),
                "port": r.get("LocalPort").and_then(|x| x.as_u64()).unwrap_or(0),
                "pid": r.get("OwningProcess").and_then(|x| x.as_u64()),
                "process": "",
            })
        })
        .collect::<Vec<_>>();
    json!({ "source": "windows-net-tcp", "sockets": rows })
}

async fn sockets() -> Json<Value> {
    let data = tokio::task::spawn_blocking(collect_sockets)
        .await
        .unwrap_or_else(|_| json!({ "source": "error", "sockets": [] }));
    Json(data)
}

async fn diagnostics(State(state): State<AppState>) -> Json<Value> {
    let sock = state.config.helper_socket.clone();
    let helper = tokio::task::spawn_blocking(move || crate::helper_client::probe_status(&sock))
        .await
        .unwrap_or_else(|e| crate::helper_client::HelperStatus {
            supported: cfg!(unix),
            available: false,
            socket_path: state.config.helper_socket.clone(),
            helper_version: None,
            detail: e.to_string(),
        });
    let (rss_kb, vm_kb, threads) = read_core_mem_kb();
    let (chain_ok, chain_count, chain_err) = state.verify_audit_chain();

    #[cfg(feature = "mod-auth")]
    let (users, sessions) = (state.auth.user_count(), state.auth.active_session_count());
    #[cfg(not(feature = "mod-auth"))]
    let (users, sessions) = (0usize, 0usize);

    #[cfg(feature = "mod-market")]
    let (ext_installed, ext_running) = {
        let list = state.modules.list_installed();
        let running = list.iter().filter(|m| m.running).count();
        (list.len(), running)
    };
    #[cfg(not(feature = "mod-market"))]
    let (ext_installed, ext_running) = (0usize, 0usize);

    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "pid": std::process::id(),
        "uptime_ms": crate::state::unix_ms().saturating_sub(state.started_at_ms),
        "rss_kb": rss_kb,
        "vm_size_kb": vm_kb,
        "threads": threads,
        "active_requests": state.active_requests.load(Ordering::Relaxed),
        "active_streams": state.active_streams.load(Ordering::Relaxed),
        "socket_activated": state.config.socket_activated,
        "tls_active": state.config.tls_active,
        "secure_cookie": state.secure_cookie.load(Ordering::Relaxed),
        "users": users,
        "active_sessions": sessions,
        "external_installed": ext_installed,
        "external_running": ext_running,
        "audit_chain": { "ok": chain_ok, "count": chain_count, "error": chain_err },
        "helper": helper,
    }))
}

#[cfg(feature = "mod-market")]
async fn support_bundle(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    let sock = state.config.helper_socket.clone();
    let audit = state.audit_snapshot();
    let chain = state.verify_audit_chain();
    let settings = state.settings_snapshot();
    let mods = state.modules.list_installed();
    let (rss_kb, vm_kb, threads) = read_core_mem_kb();

    let built = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let diag = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "rss_kb": rss_kb,
            "vm_size_kb": vm_kb,
            "threads": threads,
            "helper": crate::helper_client::probe_status(&sock),
            "settings_redacted": {
                "bind_host": settings.bind_host,
                "port": settings.port,
                "vitals_interval_ms": settings.vitals_interval_ms,
                "process_interval_ms": settings.process_interval_ms,
                "idle_exit_secs": settings.idle_exit_secs,
                "mod_idle_secs": settings.mod_idle_secs,
                "secure_cookie": settings.secure_cookie,
                "theme": settings.theme,
            },
            "audit_chain": { "ok": chain.0, "verified_count": chain.1, "error": chain.2 },
            "modules": mods,
        });
        let socks = collect_sockets();
        let diag_bytes = serde_json::to_vec_pretty(&diag).unwrap_or_default();
        let socks_bytes = serde_json::to_vec_pretty(&socks).unwrap_or_default();
        let audit_bytes = serde_json::to_vec_pretty(&audit).unwrap_or_default();
        ferrohelm_sdk::verify::build_tar_gz(&[
            ("diagnostics.json", &diag_bytes),
            ("sockets.json", &socks_bytes),
            ("audit-tail.json", &audit_bytes),
        ])
    })
    .await;

    match built {
        Ok(Ok(bytes)) => (
            StatusCode::OK,
            [
                (axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/gzip")),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    axum::http::HeaderValue::from_static("attachment; filename=\"ferrohelm-support-bundle.tar.gz\""),
                ),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[cfg(any(unix, test))]
fn arm_implementer_name(hex_id: &str) -> &'static str {
    match hex_id.trim().to_ascii_lowercase().as_str() {
        "0x41" => "ARM",
        "0x42" => "Broadcom",
        "0x43" => "Cavium",
        "0x44" => "DEC",
        "0x46" => "Fujitsu",
        "0x48" => "HiSilicon",
        "0x49" => "Infineon",
        "0x4e" => "NVIDIA",
        "0x50" => "APM",
        "0x51" => "Qualcomm",
        "0x53" => "Samsung",
        "0x56" => "Marvell",
        "0x61" => "Apple",
        "0x69" => "Intel",
        "0xc0" => "Ampere",
        _ => "",
    }
}

#[cfg(any(unix, test))]
fn arm_part_name(implementer: &str, part: &str) -> &'static str {
    let imp = implementer.trim().to_ascii_lowercase();
    let p = part.trim().to_ascii_lowercase();
    match (imp.as_str(), p.as_str()) {
        ("0x41", "0xc05") => "Cortex-A5",
        ("0x41", "0xc07") => "Cortex-A7",
        ("0x41", "0xc08") => "Cortex-A8",
        ("0x41", "0xc09") => "Cortex-A9",
        ("0x41", "0xc0f") => "Cortex-A15",
        ("0x41", "0xc0e") => "Cortex-A17",
        ("0x41", "0xd03") => "Cortex-A53",
        ("0x41", "0xd04") => "Cortex-A35",
        ("0x41", "0xd05") => "Cortex-A55",
        ("0x41", "0xd07") => "Cortex-A57",
        ("0x41", "0xd08") => "Cortex-A72",
        ("0x41", "0xd09") => "Cortex-A73",
        ("0x41", "0xd0a") => "Cortex-A75",
        ("0x41", "0xd0b") => "Cortex-A76",
        ("0x41", "0xd0c") => "Neoverse-N1",
        ("0x41", "0xd0d") => "Cortex-A77",
        ("0x41", "0xd40") => "Neoverse-V1",
        ("0x41", "0xd41") => "Cortex-A78",
        ("0x41", "0xd44") => "Cortex-X1",
        ("0x41", "0xd46") => "Cortex-A510",
        ("0x41", "0xd47") => "Cortex-A710",
        ("0x41", "0xd48") => "Cortex-X2",
        ("0x41", "0xd49") => "Neoverse-N2",
        ("0x41", "0xd4b") => "Cortex-A78C",
        ("0x41", "0xd4d") => "Cortex-A715",
        ("0x41", "0xd4e") => "Cortex-X3",
        ("0x41", "0xd80") => "Cortex-A520",
        ("0x41", "0xd81") => "Cortex-A720",
        ("0x41", "0xd82") => "Cortex-X4",
        ("0x42", "0x516") => "ThunderX2",
        ("0x43", "0x0a1") => "ThunderX",
        ("0x43", "0x0af") => "ThunderX2",
        ("0x51", "0x800") => "Kryo 260 Gold",
        ("0x51", "0x801") => "Kryo 260 Silver",
        ("0xc0", "0xac3") => "AmpereOne",
        _ => "",
    }
}

#[cfg(any(unix, test))]
fn parse_arm_cpuinfo(raw: &str) -> (String, String) {
    let mut vendors: Vec<&str> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    let mut cur_imp = String::new();
    let flush = |imp: &str, part: &str, vendors: &mut Vec<&str>, parts: &mut Vec<String>| {
        if imp.is_empty() && part.is_empty() {
            return;
        }
        let v = arm_implementer_name(imp);
        if !v.is_empty() && !vendors.contains(&v) {
            vendors.push(v);
        }
        let p = arm_part_name(imp, part);
        let label = if !p.is_empty() {
            if !v.is_empty() { format!("{v} {p}") } else { p.to_string() }
        } else if !part.is_empty() {
            format!("{} part {part}", if v.is_empty() { "ARM" } else { v })
        } else {
            String::new()
        };
        if !label.is_empty() && !parts.contains(&label) {
            parts.push(label);
        }
    };
    let mut cur_part = String::new();
    for line in raw.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "CPU implementer" => {
                if !cur_imp.is_empty() && !cur_part.is_empty() {
                    flush(&cur_imp, &cur_part, &mut vendors, &mut parts);
                    cur_part.clear();
                }
                cur_imp = val.to_string();
            }
            "CPU part" => {
                cur_part = val.to_string();
                flush(&cur_imp, &cur_part, &mut vendors, &mut parts);
                cur_part.clear();
            }
            _ => {}
        }
    }
    flush(&cur_imp, &cur_part, &mut vendors, &mut parts);
    (parts.join(" + "), vendors.join(" / "))
}

#[cfg(any(unix, test))]
fn dt_vendor_pretty(token: &str) -> &'static str {
    match token.trim().to_ascii_lowercase().as_str() {
        "xunlong" => "Xunlong (Orange Pi)",
        "raspberrypi" => "Raspberry Pi",
        "radxa" => "Radxa",
        "friendlyarm" | "friendlyelec" => "FriendlyELEC",
        "pine64" => "PINE64",
        "hardkernel" => "Hardkernel (ODROID)",
        "sinovoip" => "Banana Pi (SinoVoip)",
        "librecomputer" => "Libre Computer",
        "khadas" => "Khadas",
        "beagle" | "beagleboard" => "BeagleBoard",
        "allwinner" => "Allwinner",
        "rockchip" => "Rockchip",
        "amlogic" => "Amlogic",
        "brcm" | "broadcom" => "Broadcom",
        "ti" => "Texas Instruments",
        "nxp" | "fsl" => "NXP",
        "mediatek" => "MediaTek",
        "qcom" => "Qualcomm",
        "nvidia" => "NVIDIA",
        _ => "",
    }
}

#[cfg(any(unix, test))]
fn parse_dt_compatible(compat_items: &[String]) -> (String, String) {
    let mut board_vendor = String::new();
    let mut soc = String::new();
    for item in compat_items {
        let Some((v_raw, chip_raw)) = item.split_once(',') else {
            continue;
        };
        let v_lower = v_raw.trim().to_ascii_lowercase();
        if board_vendor.is_empty() {
            let pretty = dt_vendor_pretty(&v_lower);
            if !pretty.is_empty() {
                board_vendor = pretty.to_string();
            }
        }
        // Prefer SoC entries (allwinner/rockchip/amlogic/brcm/etc.) for the platform label.
        if matches!(
            v_lower.as_str(),
            "allwinner" | "rockchip" | "amlogic" | "brcm" | "broadcom" | "ti" | "nxp" | "mediatek" | "qcom" | "nvidia"
        ) && soc.is_empty()
        {
            let v_pretty = dt_vendor_pretty(&v_lower);
            soc = if v_pretty.is_empty() {
                item.clone()
            } else {
                format!("{v_pretty} {}", chip_raw.trim().to_ascii_uppercase())
            };
        }
    }
    (board_vendor, soc)
}

#[cfg(unix)]
fn read_trimmed(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string())
        .unwrap_or_default()
}

#[cfg(unix)]
fn read_nul_list(path: &str) -> Vec<String> {
    std::fs::read(path)
        .ok()
        .map(|bytes| {
            bytes
                .split(|&b| b == 0)
                .filter(|seg| !seg.is_empty())
                .map(|seg| String::from_utf8_lossy(seg).trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn read_arm_cache_summary() -> String {
    let mut parts: Vec<String> = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/devices/system/cpu/cpu0/cache") else {
        return String::new();
    };
    let mut idxs: Vec<_> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("index"))
        .collect();
    idxs.sort_by_key(|e| e.file_name());
    for ent in idxs {
        let p = ent.path();
        let level = std::fs::read_to_string(p.join("level")).unwrap_or_default();
        let ctype = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        let size = std::fs::read_to_string(p.join("size")).unwrap_or_default();
        let lv = level.trim();
        let sz = size.trim();
        if lv.is_empty() || sz.is_empty() {
            continue;
        }
        let tag = match ctype.trim() {
            "Data" => format!("L{lv}d"),
            "Instruction" => format!("L{lv}i"),
            _ => format!("L{lv}"),
        };
        parts.push(format!("{tag} {sz}"));
    }
    parts.join(", ")
}

#[cfg(unix)]
fn read_cpufreq_mhz(file: &str) -> f64 {
    let mut max_khz = 0.0f64;
    for cpu in 0..16 {
        let path = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/{file}");
        let v = read_trimmed(&path).parse::<f64>().unwrap_or(0.0);
        if v > max_khz {
            max_khz = v;
        }
    }
    max_khz / 1000.0
}

#[cfg(unix)]
fn collect_specs() -> Value {
    let mut os_name = String::new();
    let mut os_id = String::new();
    if let Ok(raw) = std::fs::read_to_string("/etc/os-release") {
        for line in raw.lines() {
            if let Some(v) = line.strip_prefix("PRETTY_NAME=") {
                os_name = v.trim_matches('"').to_string();
            } else if let Some(v) = line.strip_prefix("ID=") {
                os_id = v.trim_matches('"').to_string();
            }
        }
    }
    let hostname = read_trimmed("/etc/hostname");
    let kernel = read_trimmed("/proc/sys/kernel/osrelease");
    let kernel_ver = read_trimmed("/proc/sys/kernel/version");
    let uptime_secs = read_trimmed("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;
    let timezone = std::fs::read_link("/etc/localtime")
        .ok()
        .map(|p| {
            let s = p.to_string_lossy();
            s.split("zoneinfo/").nth(1).unwrap_or(&s).to_string()
        })
        .unwrap_or_else(|| read_trimmed("/etc/timezone"));

    let virt = std::process::Command::new("systemd-detect-virt")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty() && s != "none")
        .unwrap_or_else(|| "bare-metal".into());

    // CPU & cache info from /proc/cpuinfo (plus ARM64 implementer/part fallback for SBCs)
    let mut cpu_model = String::new();
    let mut cpu_vendor = String::new();
    let mut cpu_threads = 0u32;
    let mut cpu_mhz = 0.0f64;
    let mut cache_size = String::new();
    let mut flags_all = String::new();
    let mut phys_cores = std::collections::HashSet::<String>::new();
    let cpuinfo_raw = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    if !cpuinfo_raw.is_empty() {
        let mut cur_phys = "0".to_string();
        for line in cpuinfo_raw.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "processor" => cpu_threads += 1,
                "model name" | "Hardware" | "Model" if cpu_model.is_empty() => cpu_model = val.to_string(),
                "vendor_id" if cpu_vendor.is_empty() => cpu_vendor = val.to_string(),
                "cache size" if cache_size.is_empty() => cache_size = val.to_string(),
                "cpu MHz" => {
                    if let Ok(f) = val.parse::<f64>() {
                        if f > cpu_mhz {
                            cpu_mhz = f;
                        }
                    }
                }
                "flags" | "Features" if flags_all.is_empty() => flags_all = val.to_string(),
                "physical id" => cur_phys = val.to_string(),
                "core id" => {
                    phys_cores.insert(format!("{cur_phys}:{val}"));
                }
                _ => {}
            }
        }
    }
    if cpu_model.is_empty() || cpu_vendor.is_empty() {
        let (arm_model, arm_vendor) = parse_arm_cpuinfo(&cpuinfo_raw);
        if cpu_model.is_empty() {
            cpu_model = arm_model;
        }
        if cpu_vendor.is_empty() {
            cpu_vendor = arm_vendor;
        }
    }
    if cache_size.is_empty() {
        cache_size = read_arm_cache_summary();
    }
    let want_flags = ["aes", "avx", "avx2", "avx512f", "vmx", "svm", "sse4_2", "sha_ni", "neon", "asimd", "pmull", "sha1", "sha2", "crc32"];
    let flags: Vec<&str> = flags_all
        .split_whitespace()
        .filter(|f| want_flags.contains(f))
        .collect();
    let governor = read_trimmed("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor");
    let max_freq_mhz = read_cpufreq_mhz("cpuinfo_max_freq");
    if cpu_mhz <= 0.0 {
        let cur = read_cpufreq_mhz("scaling_cur_freq");
        cpu_mhz = if cur > 0.0 { cur } else { read_cpufreq_mhz("cpuinfo_cur_freq") };
    }

    // Hardware / DMI (x86 laptops/servers) with Device Tree fallback (ARM/RISC-V SBCs)
    let mut vendor = read_trimmed("/sys/devices/virtual/dmi/id/sys_vendor");
    let mut product = read_trimmed("/sys/devices/virtual/dmi/id/product_name");
    let mut board = read_trimmed("/sys/devices/virtual/dmi/id/board_name");
    let mut bios_vendor = read_trimmed("/sys/devices/virtual/dmi/id/bios_vendor");
    let bios_version = read_trimmed("/sys/devices/virtual/dmi/id/bios_version");
    let bios_date = read_trimmed("/sys/devices/virtual/dmi/id/bios_date");
    let is_dmi_empty = vendor.is_empty() && product.is_empty() && board.is_empty();
    let (dt_compatible, soc_name, firmware_kind) = if is_dmi_empty {
        let mut model = read_trimmed("/proc/device-tree/model");
        if model.is_empty() {
            model = read_trimmed("/sys/firmware/devicetree/base/model");
        }
        let mut compat = read_nul_list("/proc/device-tree/compatible");
        if compat.is_empty() {
            compat = read_nul_list("/sys/firmware/devicetree/base/compatible");
        }
        let (dt_vendor, dt_soc) = parse_dt_compatible(&compat);
        let soc_family = read_trimmed("/sys/devices/soc0/family");
        let soc_machine = read_trimmed("/sys/devices/soc0/machine");
        let soc_rev = read_trimmed("/sys/devices/soc0/revision");
        let mut soc = if !soc_machine.is_empty() {
            if !soc_family.is_empty() && soc_family != soc_machine {
                format!("{soc_family} {soc_machine}")
            } else {
                soc_machine
            }
        } else if !dt_soc.is_empty() {
            dt_soc
        } else {
            soc_family
        };
        if !soc_rev.is_empty() && !soc.is_empty() {
            soc = format!("{soc} (rev {soc_rev})");
        }
        let fk = if !model.is_empty() || !compat.is_empty() || !soc.is_empty() {
            if vendor.is_empty() {
                vendor = dt_vendor;
            }
            if product.is_empty() {
                product = model.clone();
            }
            if board.is_empty() {
                board = model.clone();
            }
            if bios_vendor.is_empty() {
                bios_vendor = "Device Tree".to_string();
            }
            "Device Tree".to_string()
        } else {
            "UEFI/BIOS".to_string()
        };
        // On SBCs where SoC name is known and CPU model is generic (e.g. ARM Cortex-A53), append SoC.
        if !soc.is_empty() && !cpu_model.is_empty() && !cpu_model.contains(&soc) {
            cpu_model = format!("{cpu_model} ({soc})");
        } else if cpu_model.is_empty() && !soc.is_empty() {
            cpu_model = soc.clone();
        }
        (compat, soc, fk)
    } else {
        (Vec::new(), String::new(), "UEFI/BIOS".to_string())
    };

    // Memory & Swap
    let mut mem_total_kb = 0u64;
    let mut mem_avail_kb = 0u64;
    let mut swap_total_kb = 0u64;
    let mut swap_free_kb = 0u64;
    let mut hugepages_total = 0u64;
    let mut hugepage_size_kb = 0u64;
    if let Ok(raw) = std::fs::read_to_string("/proc/meminfo") {
        for line in raw.lines() {
            let mut it = line.split_whitespace();
            let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
            let n = v.parse::<u64>().unwrap_or(0);
            match k {
                "MemTotal:" => mem_total_kb = n,
                "MemAvailable:" => mem_avail_kb = n,
                "SwapTotal:" => swap_total_kb = n,
                "SwapFree:" => swap_free_kb = n,
                "HugePages_Total:" => hugepages_total = n,
                "Hugepagesize:" => hugepage_size_kb = n,
                _ => {}
            }
        }
    }

    // Block storage devices
    let mut block_devices = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/block") {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") || name.starts_with("dm-") {
                continue;
            }
            let base = ent.path();
            let sectors = std::fs::read_to_string(base.join("size"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(0);
            let size_bytes = sectors.saturating_mul(512);
            if size_bytes == 0 {
                continue;
            }
            let rot = std::fs::read_to_string(base.join("queue/rotational"))
                .ok()
                .map(|s| s.trim() == "1")
                .unwrap_or(false);
            let model = std::fs::read_to_string(base.join("device/model"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let kind = if name.starts_with("nvme") {
                "NVMe"
            } else if name.starts_with("mmcblk") {
                "eMMC/SD"
            } else if rot {
                "HDD"
            } else {
                "SSD"
            };
            block_devices.push(json!({
                "name": name,
                "kind": kind,
                "model": model,
                "size_bytes": size_bytes,
            }));
        }
    }
    block_devices.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));

    // Network adapters
    let mut nics = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name == "lo" {
                continue;
            }
            let p = ent.path();
            let state = std::fs::read_to_string(p.join("operstate")).map(|s| s.trim().to_string()).unwrap_or_default();
            let mac = std::fs::read_to_string(p.join("address")).map(|s| s.trim().to_string()).unwrap_or_default();
            let mtu = std::fs::read_to_string(p.join("mtu")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
            let speed_mbps = std::fs::read_to_string(p.join("speed")).ok().and_then(|s| s.trim().parse::<i64>().ok()).filter(|&v| v > 0);
            let driver = std::fs::read_link(p.join("device/driver"))
                .ok()
                .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            nics.push(json!({
                "name": name,
                "state": state,
                "mac": mac,
                "mtu": mtu,
                "speed_mbps": speed_mbps,
                "driver": driver,
            }));
        }
    }
    nics.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));

    // Security & Acceleration
    let apparmor = read_trimmed("/sys/module/apparmor/parameters/enabled");
    let selinux = read_trimmed("/sys/fs/selinux/enforce");
    let mut gpus = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/dev/dri") {
        for ent in rd.flatten() {
            let n = ent.file_name().to_string_lossy().into_owned();
            if n.starts_with("renderD") || n.starts_with("card") {
                gpus.push(format!("/dev/dri/{n}"));
            }
        }
    }
    gpus.sort();

    let (rss_kb, vm_kb, _) = read_core_mem_kb();

    json!({
        "source": "linux-proc-sys",
        "os": {
            "hostname": hostname,
            "pretty_name": if os_name.is_empty() { "Linux" } else { &os_name },
            "id": os_id,
            "kernel": kernel,
            "kernel_version": kernel_ver,
            "arch": std::env::consts::ARCH,
            "virtualization": virt,
            "timezone": timezone,
            "uptime_secs": uptime_secs,
        },
        "hardware": {
            "vendor": vendor,
            "product": product,
            "board": board,
            "soc": soc_name,
            "compatible": dt_compatible,
            "firmware_kind": firmware_kind,
            "bios_vendor": bios_vendor,
            "bios_version": bios_version,
            "bios_date": bios_date,
        },
        "cpu": {
            "model": cpu_model,
            "vendor": cpu_vendor,
            "physical_cores": if phys_cores.is_empty() { cpu_threads } else { phys_cores.len() as u32 },
            "logical_threads": cpu_threads,
            "current_mhz": cpu_mhz.round(),
            "max_mhz": max_freq_mhz.round(),
            "cache": cache_size,
            "governor": governor,
            "flags": flags,
        },
        "memory": {
            "total_bytes": mem_total_kb.saturating_mul(1024),
            "available_bytes": mem_avail_kb.saturating_mul(1024),
            "swap_total_bytes": swap_total_kb.saturating_mul(1024),
            "swap_free_bytes": swap_free_kb.saturating_mul(1024),
            "hugepages_total": hugepages_total,
            "hugepage_size_kb": hugepage_size_kb,
        },
        "storage": block_devices,
        "network": nics,
        "security": {
            "apparmor": if apparmor.is_empty() { "n/a".to_string() } else { apparmor },
            "selinux": match selinux.as_str() { "1" => "enforcing", "0" => "permissive", _ => "n/a" },
            "dri_devices": gpus,
            "ferrohelm_version": env!("CARGO_PKG_VERSION"),
            "ferrohelm_rss_kb": rss_kb,
            "ferrohelm_vm_kb": vm_kb,
        },
    })
}

#[cfg(windows)]
fn collect_specs() -> Value {
    let script = "$os=Get-CimInstance Win32_OperatingSystem; $cs=Get-CimInstance Win32_ComputerSystem; $cpu=Get-CimInstance Win32_Processor | Select-Object -First 1; $bios=Get-CimInstance Win32_BIOS; @{hostname=$env:COMPUTERNAME;os=$os.Caption;kernel=$os.Version;vendor=$cs.Manufacturer;product=$cs.Model;bios_vendor=$bios.Manufacturer;bios_version=$bios.SMBIOSBIOSVersion;cpu_model=$cpu.Name;cores=$cpu.NumberOfCores;threads=$cpu.NumberOfLogicalProcessors;max_mhz=$cpu.MaxClockSpeed;mem_bytes=[int64]$cs.TotalPhysicalMemory} | ConvertTo-Json -Compress";
    let parsed = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .unwrap_or_else(|| json!({}));

    json!({
        "source": "windows-cim",
        "os": {
            "hostname": parsed["hostname"].as_str().unwrap_or("windows-host"),
            "pretty_name": parsed["os"].as_str().unwrap_or("Windows"),
            "id": "windows",
            "kernel": parsed["kernel"].as_str().unwrap_or(""),
            "kernel_version": "",
            "arch": std::env::consts::ARCH,
            "virtualization": "unknown",
            "timezone": "",
            "uptime_secs": 0,
        },
        "hardware": {
            "vendor": parsed["vendor"].as_str().unwrap_or(""),
            "product": parsed["product"].as_str().unwrap_or(""),
            "board": "",
            "bios_vendor": parsed["bios_vendor"].as_str().unwrap_or(""),
            "bios_version": parsed["bios_version"].as_str().unwrap_or(""),
            "bios_date": "",
        },
        "cpu": {
            "model": parsed["cpu_model"].as_str().unwrap_or(""),
            "vendor": "",
            "physical_cores": parsed["cores"].as_u64().unwrap_or(0),
            "logical_threads": parsed["threads"].as_u64().unwrap_or(0),
            "current_mhz": 0,
            "max_mhz": parsed["max_mhz"].as_u64().unwrap_or(0),
            "cache": "",
            "governor": "",
            "flags": [],
        },
        "memory": {
            "total_bytes": parsed["mem_bytes"].as_u64().unwrap_or(0),
            "available_bytes": 0,
            "swap_total_bytes": 0,
            "swap_free_bytes": 0,
            "hugepages_total": 0,
            "hugepage_size_kb": 0,
        },
        "storage": [],
        "network": [],
        "security": {
            "apparmor": "n/a",
            "selinux": "n/a",
            "dri_devices": [],
            "ferrohelm_version": env!("CARGO_PKG_VERSION"),
            "ferrohelm_rss_kb": 0,
            "ferrohelm_vm_kb": 0,
        },
    })
}

async fn specs() -> Json<Value> {
    let data = tokio::task::spawn_blocking(collect_specs)
        .await
        .unwrap_or_else(|_| json!({ "source": "error" }));
    Json(data)
}

#[derive(Deserialize)]
struct IgnoreDoctorPayload {
    id: String,
    ignore: bool,
}

async fn set_doctor_ignore(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<IgnoreDoctorPayload>,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    if !KNOWN_DOCTOR_IDS.contains(&body.id.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "unknown doctor check id" })),
        )
            .into_response();
    }
    let mut s = state.settings_snapshot();
    if body.ignore {
        if !s.ignored_doctor_checks.contains(&body.id) {
            s.ignored_doctor_checks.push(body.id.clone());
            s.ignored_doctor_checks.sort();
        }
    } else {
        s.ignored_doctor_checks.retain(|x| x != &body.id);
    }
    if let Err(e) = s.save(&state.config.data_dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("failed to persist settings: {e}") })),
        )
            .into_response();
    }
    state.apply_live_settings(&s);
    state.record_audit(
        &actor,
        if body.ignore { "doctor.ignore" } else { "doctor.restore" },
        format!("{} doctor check '{}'", if body.ignore { "Ignored" } else { "Restored" }, body.id),
    );
    Json(json!({ "ok": true, "ignored_doctor_checks": s.ignored_doctor_checks })).into_response()
}

pub fn router() -> Router<AppState> {
    #[allow(unused_mut)]
    let mut r = Router::new()
        .route("/system/doctor", get(doctor))
        .route("/system/doctor/ignore", post(set_doctor_ignore))
        .route("/system/specs", get(specs))
        .route("/system/sockets", get(sockets))
        .route("/system/diagnostics", get(diagnostics));
    #[cfg(feature = "mod-market")]
    {
        r = r.route("/system/support-bundle", get(support_bundle));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_orange_pi_and_big_little_arm_cpuinfo() {
        let opi = "\
processor\t: 0
Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32
CPU implementer\t: 0x41
CPU architecture: 8
CPU variant\t: 0x0
CPU part\t: 0xd03
CPU revision\t: 4
";
        let (model, vendor) = parse_arm_cpuinfo(opi);
        assert_eq!(model, "ARM Cortex-A53");
        assert_eq!(vendor, "ARM");

        let rk = "\
CPU implementer\t: 0x41
CPU part\t: 0xd05
CPU implementer\t: 0x41
CPU part\t: 0xd0b
";
        let (m2, v2) = parse_arm_cpuinfo(rk);
        assert_eq!(m2, "ARM Cortex-A55 + ARM Cortex-A76");
        assert_eq!(v2, "ARM");
    }

    #[test]
    fn parses_device_tree_compatible_for_sbcs() {
        let compat = vec![
            "xunlong,orangepi-zero2w".to_string(),
            "allwinner,sun50i-h618".to_string(),
        ];
        let (vendor, soc) = parse_dt_compatible(&compat);
        assert_eq!(vendor, "Xunlong (Orange Pi)");
        assert_eq!(soc, "Allwinner SUN50I-H618");
    }
}
