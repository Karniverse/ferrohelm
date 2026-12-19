//! Built-in process inspection and termination module.
//! Caches a lightweight `System` instance so consecutive polls report real per-process CPU%.

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Serialize;
use std::sync::{Arc, Mutex, OnceLock};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Serialize)]
struct ProcessEntry {
    pid: u32,
    name: String,
    cpu_percent: f32,
    memory_bytes: u64,
    status: String,
}

fn proc_sys() -> Arc<Mutex<System>> {
    static SYS: OnceLock<Arc<Mutex<System>>> = OnceLock::new();
    SYS.get_or_init(|| Arc::new(Mutex::new(System::new()))).clone()
}

async fn list_processes() -> Response {
    let sys_arc = proc_sys();
    let res = tokio::task::spawn_blocking(move || {
        let Ok(mut sys) = sys_arc.lock() else {
            return Vec::new();
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let mut procs: Vec<ProcessEntry> = sys
            .processes()
            .iter()
            .map(|(pid, p)| {
                let cpu = p.cpu_usage();
                ProcessEntry {
                    pid: pid.as_u32(),
                    name: p.name().to_string_lossy().into_owned(),
                    cpu_percent: if cpu.is_finite() { cpu } else { 0.0 },
                    memory_bytes: p.memory(),
                    status: format!("{:?}", p.status()),
                }
            })
            .collect();
        procs.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes));
        procs
    })
    .await;

    match res {
        Ok(processes) => Json(serde_json::json!({ "processes": processes })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Process scan failed: {e}") })),
        )
            .into_response(),
    }
}

async fn kill_process(State(state): State<AppState>, Path(pid): Path<u32>) -> Response {
    if pid == std::process::id() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Refusing to kill FerroHelm's own PID" })),
        )
            .into_response();
    }

    let ok = tokio::task::spawn_blocking(move || {
        let mut sys = System::new();
        let target = Pid::from_u32(pid);
        sys.refresh_processes(ProcessesToUpdate::Some(&[target]), true);
        sys.process(target).map(|p| p.kill()).unwrap_or(false)
    })
    .await
    .unwrap_or(false);

    if ok {
        state.record_audit("admin", "process.kill", format!("Killed PID {pid}"));
        Json(serde_json::json!({ "ok": true, "pid": pid })).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("Unable to kill PID {pid} (missing or insufficient privilege)") })),
        )
            .into_response()
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/processes", get(list_processes))
        .route("/processes/{pid}/kill", post(kill_process))
}
