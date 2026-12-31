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

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/processes", get(list_processes))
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
