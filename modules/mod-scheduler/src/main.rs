//! Standalone FerroHelm external module: `scheduler`
//! Manages systemd timers (edit/drop-in, Run Now, Last Log), all crontabs
//! (`/etc/crontab`, `/etc/cron.d/*`, per-user crontabs), and Windows scheduled tasks.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
use ferrohelm_sdk::helper::{
    CronTarget, HelperOp, ServiceAction, validate_cron_d_name, validate_cron_user,
    validate_editable_unit_name, validate_unit_name,
};

#[cfg(unix)]
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(unix)]
fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

#[cfg(unix)]
fn helper_call(op: HelperOp, timeout_secs: u64) -> Result<Value, String> {
    let sock_path = std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ferrohelm-helper socket not configured".to_string())?;
    let mut stream = std::os::unix::net::UnixStream::connect(&sock_path)
        .map_err(|e| format!("ferrohelm-helper unavailable: {e}"))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(timeout_secs)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(6)));
    let mut reader = stream.try_clone().map_err(|e| e.to_string())?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| e.to_string())?,
    };
    encode_frame(&mut stream, &req).map_err(|e| format!("helper write: {e}"))?;
    let resp: RpcResponse = decode_frame(&mut reader).map_err(|e| format!("helper read: {e}"))?;
    if let Some(e) = resp.error {
        return Err(e.message);
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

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

    let (helper_ok, cron_files, cron_entries) = match helper_call(HelperOp::CronList, 6) {
        Ok(val) => (
            true,
            val.get("files").and_then(Value::as_array).cloned().unwrap_or_default(),
            val.get("entries").and_then(Value::as_array).cloned().unwrap_or_default(),
        ),
        Err(_) => {
            let mut files = Vec::new();
            let mut entries = Vec::new();
            let mut collect = |kind: &str, name: &str, src: &str, text: &str| {
                let mut count = 0usize;
                for line in text.lines().map(str::trim) {
                    if line.is_empty() || line.starts_with('#') || (line.contains('=') && !line.contains(' ')) {
                        continue;
                    }
                    count += 1;
                    entries.push(json!({ "source": src, "kind": kind, "name": name, "entry": line }));
                }
                files.push(json!({ "kind": kind, "name": name, "label": src, "entry_count": count, "size": text.len() }));
            };
            if let Ok(raw) = std::fs::read_to_string("/etc/crontab") {
                collect("system", "crontab", "/etc/crontab", &raw);
            }
            if let Ok(rd) = std::fs::read_dir("/etc/cron.d") {
                for item in rd.flatten() {
                    let p = item.path();
                    if p.is_file() {
                        let name = item.file_name().to_string_lossy().into_owned();
                        if validate_cron_d_name(&name).is_ok() {
                            if let Ok(raw) = std::fs::read_to_string(&p) {
                                collect("crond", &name, &p.to_string_lossy(), &raw);
                            }
                        }
                    }
                }
            }
            if let Ok(o) = Command::new("crontab").arg("-l").output() {
                if o.status.success() {
                    let raw = String::from_utf8_lossy(&o.stdout).into_owned();
                    collect("user", "ferrohelm", "user-crontab", &raw);
                }
            }
            (false, files, entries)
        }
    };

    json!({
        "source": if helper_ok { "systemd-timers-cron (helper)" } else { "systemd-timers-cron" },
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "timers": timers,
        "cron_files": cron_files,
        "cron": cron_entries,
    })
}

#[cfg(unix)]
fn parse_cron_target(kind: &str, name: &str) -> Result<CronTarget, String> {
    match kind {
        "system" => Ok(CronTarget::SystemCrontab),
        "crond" => {
            validate_cron_d_name(name).map_err(str::to_string)?;
            Ok(CronTarget::CronD { name: name.to_string() })
        }
        "user" => {
            validate_cron_user(name).map_err(str::to_string)?;
            Ok(CronTarget::UserCrontab { user: name.to_string() })
        }
        _ => Err("cron target kind must be 'system', 'crond', or 'user'".into()),
    }
}

#[cfg(unix)]
fn timer_unit_read(name: &str) -> Value {
    if let Err(e) = validate_editable_unit_name(name) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    match helper_call(HelperOp::UnitRead { unit: name.to_string() }, 6) {
        Ok(val) => json!({ "status": 200, "body": val }),
        Err(_) => {
            let content = Command::new("systemctl")
                .args(["cat", name])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            json!({
                "status": 200,
                "body": {
                    "ok": true,
                    "unit": name,
                    "fragment_path": "",
                    "editable_direct": false,
                    "dropin_path": format!("/etc/systemd/system/{name}.d/override.conf"),
                    "content": content,
                    "dropin_content": "",
                    "read_only": true,
                }
            })
        }
    }
}

#[cfg(unix)]
fn timer_unit_write(body: &Value) -> Value {
    let name = body.get("name").and_then(Value::as_str).unwrap_or("").trim();
    let content = match body.get("content").and_then(Value::as_str) {
        Some(c) => c,
        None => return json!({ "status": 400, "body": { "error": "missing content" } }),
    };
    let as_dropin = body.get("as_dropin").and_then(Value::as_bool).unwrap_or(true);
    if let Err(e) = validate_editable_unit_name(name) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    match helper_call(HelperOp::UnitWrite { unit: name.to_string(), content: content.to_string(), as_dropin }, 12) {
        Ok(val) => json!({ "status": 200, "body": val }),
        Err(e) if e.contains("unavailable") || e.contains("not configured") => json!({ "status": 503, "body": { "error": e } }),
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
}

#[cfg(unix)]
fn timer_run_now(body: &Value) -> Value {
    let unit = body.get("unit").and_then(Value::as_str).unwrap_or("").trim();
    if let Err(e) = validate_unit_name(unit) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    match helper_call(HelperOp::SystemdAction { unit: unit.to_string(), action: ServiceAction::Start }, 15) {
        Ok(val) => json!({ "status": 200, "body": val }),
        Err(e) if e.contains("unavailable") || e.contains("not configured") => json!({ "status": 503, "body": { "error": e } }),
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

#[cfg(unix)]
fn timer_logs(unit: &str) -> Value {
    if let Err(e) = validate_unit_name(unit) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    let out = Command::new("journalctl")
        .args(["-u", unit, "-n", "25", "--no-pager", "-o", "short-iso"])
        .output();
    match out {
        Ok(o) => json!({
            "status": 200,
            "body": {
                "ok": o.status.success(),
                "unit": unit,
                "output": format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string(),
            }
        }),
        Err(e) => json!({ "status": 500, "body": { "error": format!("journalctl unavailable: {e}") } }),
    }
}

#[cfg(unix)]
fn cron_file_read(query: &str) -> Value {
    let kind = query_param(query, "kind").unwrap_or_default();
    let name = query_param(query, "name").unwrap_or_default();
    let target = match parse_cron_target(&kind, &name) {
        Ok(t) => t,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    match helper_call(HelperOp::CronRead { target }, 8) {
        Ok(val) => json!({ "status": 200, "body": val }),
        Err(e) if e.contains("unavailable") || e.contains("not configured") => json!({ "status": 503, "body": { "error": e } }),
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
}

#[cfg(unix)]
fn cron_file_write(body: &Value) -> Value {
    let kind = body.get("kind").and_then(Value::as_str).unwrap_or("").trim();
    let name = body.get("name").and_then(Value::as_str).unwrap_or("").trim();
    let content = match body.get("content").and_then(Value::as_str) {
        Some(c) => c,
        None => return json!({ "status": 400, "body": { "error": "missing content" } }),
    };
    let target = match parse_cron_target(kind, name) {
        Ok(t) => t,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    match helper_call(HelperOp::CronWrite { target, content: content.to_string() }, 10) {
        Ok(val) => json!({ "status": 200, "body": val }),
        Err(e) if e.contains("unavailable") || e.contains("not configured") => json!({ "status": 503, "body": { "error": e } }),
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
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
    json!({ "source": "windows-task-scheduler", "pid": std::process::id(), "helper_available": false, "timers": tasks, "cron_files": [], "cron": [] })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let _body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": scheduler_overview() }),
        #[cfg(unix)]
        ("GET", "/timer/unit") => timer_unit_read(&query_param(_query, "name").unwrap_or_default()),
        #[cfg(unix)]
        ("POST", "/timer/unit") => timer_unit_write(_body),
        #[cfg(unix)]
        ("POST", "/timer/run") => timer_run_now(_body),
        #[cfg(unix)]
        ("GET", "/timer/logs") => timer_logs(&query_param(_query, "unit").unwrap_or_default()),
        #[cfg(unix)]
        ("GET", "/cron/file") => cron_file_read(_query),
        #[cfg(unix)]
        ("POST", "/cron/file") => cron_file_write(_body),
        #[cfg(not(unix))]
        ("GET", "/timer/unit") | ("POST", "/timer/unit") | ("POST", "/timer/run") | ("GET", "/timer/logs") | ("GET", "/cron/file") | ("POST", "/cron/file") => {
            json!({ "status": 501, "body": { "error": "Timer/crontab editing is Linux-only." } })
        }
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
