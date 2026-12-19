//! Standalone FerroHelm external module: `scheduler` (systemd timers + cron | Windows tasks).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
fn scheduler_overview() -> Value {
    let timers = Command::new("systemctl")
        .args(["list-timers", "--all", "--no-pager", "--output=json"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();

    let mut cron_lines = Vec::new();
    let mut collect_cron = |src: &str, text: &str| {
        for line in text.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') || t.contains('=') && !t.contains(' ') {
                continue;
            }
            cron_lines.push(json!({ "source": src, "entry": t }));
        }
    };

    if let Ok(raw) = std::fs::read_to_string("/etc/crontab") {
        collect_cron("/etc/crontab", &raw);
    }
    if let Ok(rd) = std::fs::read_dir("/etc/cron.d") {
        for item in rd.flatten() {
            let p = item.path();
            if p.is_file() {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    collect_cron(&p.to_string_lossy(), &raw);
                }
            }
        }
    }
    if let Ok(o) = Command::new("crontab").arg("-l").output() {
        if o.status.success() {
            collect_cron("user-crontab", &String::from_utf8_lossy(&o.stdout));
        }
    }

    json!({ "source": "systemd-timers-cron", "pid": std::process::id(), "timers": timers, "cron": cron_lines })
}

#[cfg(windows)]
fn scheduler_overview() -> Value {
    let script = "Get-ScheduledTask | Where-Object { $_.TaskPath -notlike '\\Microsoft\\*' } | Select-Object -First 100 TaskName, TaskPath, @{n='State';e={$_.State.ToString()}} | ConvertTo-Json -Compress";
    let tasks = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, obj @ Value::Object(_) => vec![obj], _ => vec![] })
        .unwrap_or_default()
        .into_iter()
        .map(|t| json!({
            "unit": t.get("TaskName").and_then(|x| x.as_str()).unwrap_or(""),
            "activates": t.get("TaskPath").and_then(|x| x.as_str()).unwrap_or(""),
            "next": t.get("State").and_then(|x| x.as_str()).unwrap_or(""),
        }))
        .collect::<Vec<_>>();
    json!({ "source": "windows-task-scheduler", "pid": std::process::id(), "timers": tasks, "cron": [] })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": scheduler_overview() }),
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse { id: req.id, result: Some(json!({ "ok": true, "id": "scheduler", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })), error: None },
            "core.health" => RpcResponse { id: req.id, result: Some(json!({ "status": "ok" })), error: None },
            "core.shutdown" => { should_exit = true; RpcResponse { id: req.id, result: Some(json!({ "ok": true })), error: None } }
            "http" => RpcResponse { id: req.id, result: Some(handle_http(&req.params)), error: None },
            other => RpcResponse { id: req.id, result: None, error: Some(RpcError { code: -32601, message: format!("unknown method: {other}") }) },
        };
        if encode_frame(&mut writer, &resp).is_err() || should_exit {
            break;
        }
    }
}
