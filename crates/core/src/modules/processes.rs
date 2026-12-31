//! Built-in process inspection and termination module (Windows Task Manager–style).
//! - Excludes Linux OS threads (`LWP`s) by default so `VmRSS` is never duplicated across threads.
//! - Normalizes `cpu_percent` to total system capacity (`0–100%` across all logical cores).
//! - Resolves Linux 15-char `/proc/<pid>/comm` truncation via cached executable basename.

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path as FsPath;
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(not(unix))]
use sysinfo::Pid;
use sysinfo::{CpuRefreshKind, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

#[derive(Deserialize, Default)]
struct ListQuery {
    threads: Option<u8>,
}

#[derive(Deserialize, Default)]
struct KillQuery {
    force: Option<u8>,
}

#[derive(Serialize)]
struct ProcessEntry {
    pid: u32,
    parent_pid: Option<u32>,
    name: String,
    cpu_percent: f32,
    memory_bytes: u64,
    memory_percent: f32,
    thread_count: u32,
    status: String,
    is_thread: bool,
}

fn proc_sys() -> Arc<Mutex<System>> {
    static SYS: OnceLock<Arc<Mutex<System>>> = OnceLock::new();
    SYS.get_or_init(|| {
        let mut sys = System::new();
        sys.refresh_cpu_list(CpuRefreshKind::nothing().with_cpu_usage());
        sys.refresh_memory();
        Arc::new(Mutex::new(sys))
    })
    .clone()
}

fn normalize_cpu_pct(raw_cpu: f32, logical_cpus: usize) -> f32 {
    if !raw_cpu.is_finite() || raw_cpu <= 0.0 {
        return 0.0;
    }
    let norm = raw_cpu / (logical_cpus.max(1) as f32);
    norm.clamp(0.0, 100.0)
}

fn preferred_proc_name(comm: &str, exe_path: Option<&FsPath>) -> String {
    // Linux truncates /proc/<pid>/comm to 15 bytes (e.g. "xdg-permission-") and some
    // daemons set comm to a path prefix (e.g. "/opt/lampp/bin/"). Use the cached
    // executable basename when truncated or path-like.
    if let Some(base) = exe_path.and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
        let clean = base.trim_end_matches(" (deleted)").trim();
        if !clean.is_empty() {
            if comm.contains('/') && comm.len() >= 15 {
                return clean.to_string();
            }
            if comm.len() >= 15 && clean.len() > comm.len() && clean.starts_with(comm) {
                return clean.to_string();
            }
        }
    }
    comm.to_string()
}

async fn list_processes(Query(q): Query<ListQuery>) -> Response {
    let include_threads = q.threads.unwrap_or(0) != 0;
    let sys_arc = proc_sys();
    let self_pid = std::process::id();

    let res = tokio::task::spawn_blocking(move || {
        let Ok(mut sys) = sys_arc.lock() else {
            return serde_json::json!({
                "processes": [],
                "total_processes": 0,
                "total_threads": 0,
                "total_cpu_percent": 0.0,
                "total_memory_bytes": 0,
                "used_memory_bytes": 0,
                "memory_percent": 0.0,
                "cpu_count": 1,
                "self_pid": self_pid,
            });
        };

        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_exe(UpdateKind::OnlyIfNotSet),
        );

        let cpu_count = sys.cpus().len().max(1);
        let total_cpu_raw = sys.global_cpu_usage();
        let total_cpu_percent = if total_cpu_raw.is_finite() {
            total_cpu_raw.clamp(0.0, 100.0)
        } else {
            0.0
        };
        let total_memory_bytes = sys.total_memory();
        let used_memory_bytes = sys.used_memory();
        let memory_percent = if total_memory_bytes > 0 {
            ((used_memory_bytes as f64 / total_memory_bytes as f64) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };

        // Count real OS threads per parent TGID so every process shows its real thread count.
        let mut child_threads: HashMap<u32, u32> = HashMap::new();
        let mut total_processes: u32 = 0;
        let mut total_threads: u32 = 0;
        for p in sys.processes().values() {
            total_threads += 1;
            if p.thread_kind().is_some() {
                if let Some(tgid) = p.parent() {
                    *child_threads.entry(tgid.as_u32()).or_insert(0) += 1;
                }
            } else {
                total_processes += 1;
            }
        }

        let mut procs: Vec<ProcessEntry> = sys
            .processes()
            .iter()
            .filter(|(_, p)| include_threads || p.thread_kind().is_none())
            .map(|(pid, p)| {
                let pid_u32 = pid.as_u32();
                let is_thread = p.thread_kind().is_some();
                let comm = p.name().to_string_lossy();
                let name = if is_thread {
                    comm.into_owned()
                } else {
                    preferred_proc_name(&comm, p.exe())
                };
                let mem_bytes = p.memory();
                let mem_pct = if total_memory_bytes > 0 {
                    ((mem_bytes as f64 / total_memory_bytes as f64) * 100.0) as f32
                } else {
                    0.0
                };
                let thread_count = if is_thread {
                    1
                } else {
                    1 + child_threads.get(&pid_u32).copied().unwrap_or(0)
                };
                ProcessEntry {
                    pid: pid_u32,
                    parent_pid: p.parent().map(|pp| pp.as_u32()),
                    name,
                    cpu_percent: normalize_cpu_pct(p.cpu_usage(), cpu_count),
                    memory_bytes: mem_bytes,
                    memory_percent: mem_pct,
                    thread_count,
                    status: format!("{:?}", p.status()),
                    is_thread,
                }
            })
            .collect();

        procs.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes));

        serde_json::json!({
            "processes": procs,
            "total_processes": total_processes,
            "total_threads": total_threads,
            "total_cpu_percent": total_cpu_percent,
            "total_memory_bytes": total_memory_bytes,
            "used_memory_bytes": used_memory_bytes,
            "memory_percent": memory_percent,
            "cpu_count": cpu_count,
            "self_pid": self_pid,
        })
    })
    .await;

    match res {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Process scan failed: {e}") })),
        )
            .into_response(),
    }
}

async fn kill_process(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Path(pid): Path<u32>,
    Query(q): Query<KillQuery>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    if pid <= 1 || pid == std::process::id() || pid > i32::MAX as u32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Refusing to kill invalid, PID <= 1, or FerroHelm's own PID" })),
        )
            .into_response();
    }

    let force = q.force.unwrap_or(0) != 0;
    let sig_name = if force { "SIGKILL" } else { "SIGTERM" };

    #[cfg(unix)]
    {
        let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
        let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
        if rc == 0 {
            state.record_audit(&actor, "process.kill", format!("Sent {sig_name} to PID {pid} (direct)"));
            return Json(serde_json::json!({ "ok": true, "pid": pid, "signal": sig_name, "via": "direct" }))
                .into_response();
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::ESRCH) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({ "error": format!("PID {pid} not found (already exited)") })),
                )
                    .into_response();
            }
            Some(libc::EPERM) => {
                #[cfg(feature = "mod-auth")]
                if let Err(r) = require_min_role(&session, Role::Admin) {
                    return r;
                }
                let sock = state.config.helper_socket.clone();
                let res = tokio::task::spawn_blocking(move || {
                    crate::helper_client::call_helper(
                        &sock,
                        &ferrohelm_sdk::helper::HelperOp::ProcessSignal { pid, force },
                    )
                })
                .await;
                return match res {
                    Ok(Ok(_)) => {
                        state.record_audit(
                            &actor,
                            "process.kill",
                            format!("Sent {sig_name} to PID {pid} (via helper)"),
                        );
                        Json(serde_json::json!({ "ok": true, "pid": pid, "signal": sig_name, "via": "helper" }))
                            .into_response()
                    }
                    Ok(Err(msg)) => {
                        let status = if msg.contains("not found") {
                            StatusCode::NOT_FOUND
                        } else if msg.contains("helper socket unavailable") {
                            StatusCode::BAD_GATEWAY
                        } else {
                            StatusCode::INTERNAL_SERVER_ERROR
                        };
                        (
                            status,
                            Json(serde_json::json!({ "error": format!("Unable to end PID {pid}: {msg}") })),
                        )
                            .into_response()
                    }
                    Err(e) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({ "error": format!("Helper task failed: {e}") })),
                    )
                        .into_response(),
                };
            }
            _ => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": format!("Unable to send {sig_name} to PID {pid}: {err}") })),
                )
                    .into_response();
            }
        }
    }

    #[cfg(not(unix))]
    {
        let ok = tokio::task::spawn_blocking(move || {
            let mut sys = System::new();
            let target = Pid::from_u32(pid);
            sys.refresh_processes(ProcessesToUpdate::Some(&[target]), true);
            sys.process(target).map(|p| p.kill()).unwrap_or(false)
        })
        .await
        .unwrap_or(false);

        if ok {
            state.record_audit(&actor, "process.kill", format!("Killed PID {pid}"));
            Json(serde_json::json!({ "ok": true, "pid": pid, "signal": sig_name, "via": "direct" }))
                .into_response()
        } else {
            (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": format!("Unable to kill PID {pid} (missing or insufficient privilege)") })),
            )
                .into_response()
        }
    }
}

fn classify_process_safety(
    pid: u32,
    self_pid: u32,
    parent_pid: Option<u32>,
    name: &str,
    cmdline: &str,
    uid: Option<u32>,
    unit: &str,
) -> (&'static str, &'static str, String) {
    let lower = name.to_ascii_lowercase();
    if pid <= 1 {
        return ("critical", "System init (PID 1)", "Killing PID 1 crashes or reboots the operating system.".into());
    }
    if self_pid > 0 && pid == self_pid {
        return ("critical", "FerroHelm core", "This is the dashboard process itself.".into());
    }
    if cmdline.is_empty() && matches!(parent_pid, Some(0) | Some(2)) && !unit.ends_with(".service") {
        return ("critical", "Kernel thread", "Managed directly by the kernel; do not terminate.".into());
    }
    const CRITICAL_NAMES: &[&str] = &[
        "systemd", "systemd-journald", "systemd-udevd", "systemd-logind", "systemd-resolved",
        "systemd-networkd", "dbus-daemon", "sshd", "ferrohelm", "ferrohelm-helper",
        "networkmanager", "init", "csrss.exe", "wininit.exe", "lsass.exe", "services.exe", "smss.exe",
    ];
    if CRITICAL_NAMES.contains(&lower.as_str()) {
        return (
            "critical",
            "Core system daemon",
            format!("Stopping '{name}' can cut off remote access, networking, or system stability."),
        );
    }
    const CAUTION_NAMES: &[&str] = &[
        "dockerd", "containerd", "podman", "postgres", "mysqld", "mariadbd", "redis-server",
        "mongod", "nginx", "ferron", "caddy", "apache2", "httpd", "smbd", "nmbd", "fail2ban-server",
        "snapd", "unattended-upgr", "unattended-upgrade", "libvirtd", "qemu-system-x86_64", "qemu-system-aarch64",
    ];
    if CAUTION_NAMES.contains(&lower.as_str()) {
        return (
            "caution",
            "Infrastructure service",
            if !unit.is_empty() {
                format!("Active server component ({unit}). Prefer stopping/restarting via Services or verifying active clients/writes first.")
            } else {
                "Active server/infrastructure daemon. Ending it may interrupt live connections or corrupt in-flight writes.".into()
            },
        );
    }
    if unit.ends_with(".service") {
        return (
            "service",
            "Managed systemd service",
            format!("Belongs to {unit}. Killing it may trigger an automatic restart — manage it in Services if you want it stopped cleanly."),
        );
    }
    if uid == Some(0) {
        return (
            "caution",
            "Root-owned process",
            "Runs with elevated root privileges. Verify the command line and owning unit before terminating.".into(),
        );
    }
    (
        "safe",
        "User application",
        "Appears to be a standard non-critical process. Confirm the command line has no unsaved work before ending.".into(),
    )
}

#[cfg(unix)]
fn parse_proc_status_details(pid: u32) -> (Option<u32>, u64, u64, u64, u64, u64, u64, u32, String) {
    let mut uid: Option<u32> = None;
    let mut vm_size_kb = 0u64;
    let mut vm_rss_kb = 0u64;
    let mut vm_swap_kb = 0u64;
    let mut rss_anon_kb = 0u64;
    let mut rss_file_kb = 0u64;
    let mut rss_shmem_kb = 0u64;
    let mut threads = 1u32;
    let mut state = String::new();
    if let Ok(raw) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
        for line in raw.lines() {
            let val_kb = |v: &str| v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
            if let Some(v) = line.strip_prefix("Uid:") {
                uid = v.split_whitespace().next().and_then(|s| s.parse().ok());
            } else if let Some(v) = line.strip_prefix("VmSize:") {
                vm_size_kb = val_kb(v);
            } else if let Some(v) = line.strip_prefix("VmRSS:") {
                vm_rss_kb = val_kb(v);
            } else if let Some(v) = line.strip_prefix("VmSwap:") {
                vm_swap_kb = val_kb(v);
            } else if let Some(v) = line.strip_prefix("RssAnon:") {
                rss_anon_kb = val_kb(v);
            } else if let Some(v) = line.strip_prefix("RssFile:") {
                rss_file_kb = val_kb(v);
            } else if let Some(v) = line.strip_prefix("RssShmem:") {
                rss_shmem_kb = val_kb(v);
            } else if let Some(v) = line.strip_prefix("Threads:") {
                threads = v.trim().parse().unwrap_or(1);
            } else if let Some(v) = line.strip_prefix("State:") {
                state = v.trim().to_string();
            }
        }
    }
    (uid, vm_size_kb, vm_rss_kb, vm_swap_kb, rss_anon_kb, rss_file_kb, rss_shmem_kb, threads, state)
}

#[cfg(unix)]
fn lookup_username(uid: u32) -> String {
    unsafe {
        let pw = libc::getpwuid(uid);
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            return std::ffi::CStr::from_ptr((*pw).pw_name)
                .to_string_lossy()
                .into_owned();
        }
    }
    format!("uid:{uid}")
}

#[cfg(unix)]
fn read_systemd_unit(pid: u32) -> String {
    let Ok(raw) = std::fs::read_to_string(format!("/proc/{pid}/cgroup")) else {
        return String::new();
    };
    for line in raw.lines() {
        let path = line.split(':').nth(2).unwrap_or("");
        for seg in path.split('/').rev() {
            if seg.ends_with(".service") || seg.ends_with(".scope") || seg.ends_with(".slice") {
                return seg.to_string();
            }
        }
    }
    String::new()
}

#[cfg(unix)]
fn read_proc_ports(pid: u32) -> (Option<usize>, Vec<serde_json::Value>) {
    let fd_dir = format!("/proc/{pid}/fd");
    let Ok(rd) = std::fs::read_dir(&fd_dir) else {
        return (None, Vec::new());
    };
    let mut count = 0usize;
    let mut inodes = std::collections::HashSet::<String>::new();
    for ent in rd.flatten() {
        count += 1;
        if let Ok(link) = std::fs::read_link(ent.path()) {
            let s = link.to_string_lossy();
            if let Some(rest) = s.strip_prefix("socket:[") {
                if let Some(ino) = rest.strip_suffix(']') {
                    inodes.insert(ino.to_string());
                }
            }
        }
    }
    if inodes.is_empty() {
        return (Some(count), Vec::new());
    }
    let mut ports = Vec::new();
    let mut seen = std::collections::HashSet::<(String, u16)>::new();
    for (proto, path, listen_state) in [
        ("tcp", "/proc/net/tcp", "0A"),
        ("tcp6", "/proc/net/tcp6", "0A"),
        ("udp", "/proc/net/udp", "07"),
        ("udp6", "/proc/net/udp6", "07"),
    ] {
        let Ok(raw) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 || cols[3] != listen_state || !inodes.contains(cols[9]) {
                continue;
            }
            if let Some((_, port_hex)) = cols[1].split_once(':') {
                if let Ok(port) = u16::from_str_radix(port_hex, 16) {
                    if seen.insert((proto.to_string(), port)) {
                        ports.push(serde_json::json!({ "proto": proto, "port": port }));
                    }
                }
            }
        }
    }
    ports.sort_by_key(|v| v["port"].as_u64().unwrap_or(0));
    (Some(count), ports)
}

#[cfg_attr(not(unix), allow(unused_mut))]
async fn process_details(Path(pid): Path<u32>) -> Response {
    if pid == 0 || pid > i32::MAX as u32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Invalid PID" })),
        )
            .into_response();
    }
    let self_pid = std::process::id();
    let res = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, (StatusCode, String)> {
        let mut sys = System::new();
        sys.refresh_memory();
        sys.refresh_cpu_list(CpuRefreshKind::nothing().with_cpu_usage());
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_disk_usage()
                .with_exe(UpdateKind::Always)
                .with_cmd(UpdateKind::Always)
                .with_cwd(UpdateKind::Always),
        );
        let target = sysinfo::Pid::from_u32(pid);
        let Some(p) = sys.process(target) else {
            return Err((StatusCode::NOT_FOUND, format!("PID {pid} not found (already exited)")));
        };
        let comm = p.name().to_string_lossy().into_owned();
        let name = preferred_proc_name(&comm, p.exe());
        let parent_pid = p.parent().map(|pp| pp.as_u32());
        let parent_info = parent_pid.and_then(|ppid| {
            sys.process(sysinfo::Pid::from_u32(ppid)).map(|pp| {
                let pc = pp.name().to_string_lossy();
                serde_json::json!({
                    "pid": ppid,
                    "name": preferred_proc_name(&pc, pp.exe()),
                })
            })
        });
        let mut children: Vec<_> = sys
            .processes()
            .iter()
            .filter(|(_, c)| c.thread_kind().is_none() && c.parent().map(|pp| pp.as_u32()) == Some(pid))
            .map(|(cpid, c)| {
                let cc = c.name().to_string_lossy();
                serde_json::json!({
                    "pid": cpid.as_u32(),
                    "name": preferred_proc_name(&cc, c.exe()),
                    "memory_bytes": c.memory(),
                })
            })
            .collect();
        children.sort_by(|a, b| {
            b["memory_bytes"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&a["memory_bytes"].as_u64().unwrap_or(0))
        });
        children.truncate(24);

        let sysinfo_cmd = p
            .cmd()
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        let mut cmdline = sysinfo_cmd;
        let mut exe = p.exe().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        let mut cwd = p.cwd().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        let mut user = String::new();
        let mut vm_size_bytes = p.virtual_memory();
        let mut rss_bytes = p.memory();
        let mut state_text = format!("{:?}", p.status());

        #[cfg(unix)]
        let (
            uid,
            unit,
            open_fds,
            listening_ports,
            swap_bytes,
            anon_bytes,
            file_bytes,
            shmem_bytes,
            thread_count,
        ) = {
            if cmdline.is_empty() {
                if let Ok(bytes) = std::fs::read(format!("/proc/{pid}/cmdline")) {
                    let parts: Vec<String> = bytes
                        .split(|&b| b == 0)
                        .filter(|s| !s.is_empty())
                        .map(|s| String::from_utf8_lossy(s).into_owned())
                        .collect();
                    if !parts.is_empty() {
                        cmdline = parts.join(" ");
                    }
                }
            }
            if exe.is_empty() {
                if let Ok(link) = std::fs::read_link(format!("/proc/{pid}/exe")) {
                    exe = link.to_string_lossy().into_owned();
                }
            }
            if cwd.is_empty() {
                if let Ok(link) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
                    cwd = link.to_string_lossy().into_owned();
                }
            }
            let (u, vms, rss, swp, anon, fil, shm, thr, st) = parse_proc_status_details(pid);
            if let Some(id) = u {
                user = lookup_username(id);
            }
            if vms > 0 { vm_size_bytes = vms * 1024; }
            if rss > 0 { rss_bytes = rss * 1024; }
            if !st.is_empty() {
                state_text = st;
            }
            let unit_val = read_systemd_unit(pid);
            let (fds, ports) = read_proc_ports(pid);
            (u, unit_val, fds, ports, swp * 1024, anon * 1024, fil * 1024, shm * 1024, thr)
        };
        #[cfg(not(unix))]
        let (
            uid,
            unit,
            open_fds,
            listening_ports,
            swap_bytes,
            anon_bytes,
            file_bytes,
            shmem_bytes,
            thread_count,
        ): (Option<u32>, String, Option<usize>, Vec<serde_json::Value>, u64, u64, u64, u64, u32) =
            (None, String::new(), None, Vec::new(), 0, 0, 0, 0, 1);

        let (safety_level, safety_label, safety_reason) =
            classify_process_safety(pid, self_pid, parent_pid, &name, &cmdline, uid, &unit);
        let du = p.disk_usage();
        let cpu_count = sys.cpus().len().max(1);
        let start_time_secs = p.start_time();
        let run_time_secs = p.run_time();

        Ok(serde_json::json!({
            "pid": pid,
            "name": name,
            "comm": comm,
            "status": state_text,
            "exe": exe,
            "exe_deleted": exe.ends_with(" (deleted)"),
            "cmdline": cmdline,
            "cwd": cwd,
            "user": user,
            "uid": uid,
            "systemd_unit": unit,
            "parent": parent_info,
            "children": children,
            "thread_count": thread_count,
            "open_fds": open_fds,
            "listening_ports": listening_ports,
            "cpu_percent": normalize_cpu_pct(p.cpu_usage(), cpu_count),
            "memory": {
                "rss_bytes": rss_bytes,
                "virtual_bytes": vm_size_bytes,
                "swap_bytes": swap_bytes,
                "anon_bytes": anon_bytes,
                "file_bytes": file_bytes,
                "shared_bytes": shmem_bytes,
            },
            "io": {
                "read_bytes": du.total_read_bytes,
                "write_bytes": du.total_written_bytes,
            },
            "start_time_secs": start_time_secs,
            "run_time_secs": run_time_secs,
            "protected": pid <= 1 || pid == self_pid,
            "safety": {
                "level": safety_level,
                "label": safety_label,
                "reason": safety_reason,
            },
        }))
    })
    .await;

    match res {
        Ok(Ok(payload)) => Json(payload).into_response(),
        Ok(Err((code, msg))) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Details lookup failed: {e}") })),
        )
            .into_response(),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/processes", get(list_processes))
        .route("/processes/{pid}/details", get(process_details))
        .route("/processes/{pid}/kill", post(kill_process))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_cpu_across_logical_cores() {
        assert!((normalize_cpu_pct(400.0, 8) - 50.0).abs() < 0.01);
        assert!((normalize_cpu_pct(800.0, 8) - 100.0).abs() < 0.01);
        assert!((normalize_cpu_pct(1200.0, 8) - 100.0).abs() < 0.01);
        assert_eq!(normalize_cpu_pct(f32::NAN, 8), 0.0);
        assert_eq!(normalize_cpu_pct(-5.0, 4), 0.0);
    }

    #[test]
    fn restores_truncated_linux_comm_from_exe_basename() {
        assert_eq!(
            preferred_proc_name(
                "xdg-permission-",
                Some(FsPath::new("/usr/libexec/xdg-permission-store"))
            ),
            "xdg-permission-store"
        );
        // Short names (e.g. script names under python3) stay untouched.
        assert_eq!(
            preferred_proc_name("my-worker", Some(FsPath::new("/usr/bin/python3.13"))),
            "my-worker"
        );
        assert_eq!(
            preferred_proc_name("/opt/lampp/bin/", Some(FsPath::new("/opt/lampp/bin/httpd"))),
            "httpd"
        );
    }
}
