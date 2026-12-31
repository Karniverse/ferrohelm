//! Standalone FerroHelm external module: `services`.
//!
//! Speaks length-prefixed JSON RPC over `stdin`/`stdout` with zero async runtime
//! or HTTP stack — staying ultra-light and exiting cleanly on `core.shutdown`.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde::Serialize;
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[derive(Debug, Serialize)]
struct ServiceRow {
    name: String,
    display_name: String,
    state: String,
    sub_state: String,
    start_type: String,
}

fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b' '))
}

#[cfg(unix)]
fn list_services() -> Result<(String, Vec<ServiceRow>), String> {
    let out = Command::new("systemctl")
        .args(["list-units", "--type=service", "--all", "--no-pager", "--output=json"])
        .output()
        .map_err(|e| format!("systemctl unavailable: {e}"))?;
    if out.status.success() {
        let raw = String::from_utf8_lossy(&out.stdout);
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw) {
            let rows = items
                .into_iter()
                .filter_map(|v| {
                    let name = v.get("unit")?.as_str()?.to_string();
                    let active = v.get("active").and_then(|x| x.as_str()).unwrap_or("unknown");
                    let sub = v.get("sub").and_then(|x| x.as_str()).unwrap_or("");
                    let desc = v.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    Some(ServiceRow {
                        name,
                        display_name: desc,
                        state: active.to_string(),
                        sub_state: sub.to_string(),
                        start_type: "systemd".to_string(),
                    })
                })
                .collect();
            return Ok(("systemd".into(), rows));
        }
    }
    Err("unable to query systemctl units".into())
}

#[cfg(windows)]
fn list_services() -> Result<(String, Vec<ServiceRow>), String> {
    let script = "Get-Service | Select-Object Name, DisplayName, @{n='Status';e={$_.Status.ToString()}}, @{n='StartType';e={$_.StartType.ToString()}} | ConvertTo-Json -Compress";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .map_err(|e| format!("PowerShell unavailable: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Get-Service failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let parsed: Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("parse Get-Service JSON: {e}"))?;
    let items = match parsed {
        Value::Array(arr) => arr,
        obj @ Value::Object(_) => vec![obj],
        _ => Vec::new(),
    };
    let rows = items
        .into_iter()
        .filter_map(|v| {
            let name = v.get("Name")?.as_str()?.to_string();
            let display_name = v
                .get("DisplayName")
                .and_then(|x| x.as_str())
                .unwrap_or(&name)
                .to_string();
            let status = v
                .get("Status")
                .and_then(|x| x.as_str())
                .unwrap_or("Unknown")
                .to_ascii_lowercase();
            let state = match status.as_str() {
                "running" => "active",
                "stopped" => "inactive",
                other => other,
            }
            .to_string();
            let start_type = v
                .get("StartType")
                .and_then(|x| x.as_str())
                .unwrap_or("Unknown")
                .to_string();
            Some(ServiceRow {
                name,
                display_name,
                state,
                sub_state: status,
                start_type,
            })
        })
        .collect();
    Ok(("windows-scm".into(), rows))
}

#[cfg(unix)]
fn control_service(name: &str, action: &str) -> Result<(), String> {
    use ferrohelm_sdk::helper::{HelperOp, ServiceAction};
    let verb = match action {
        "start" => ServiceAction::Start,
        "stop" => ServiceAction::Stop,
        "restart" => ServiceAction::Restart,
        _ => return Err("unsupported action".into()),
    };
    if let Ok(sock_path) = std::env::var("FH_HELPER_SOCKET") {
        if !sock_path.is_empty() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&sock_path) {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(10)));
                if let Ok(mut reader) = stream.try_clone() {
                    let req = RpcRequest {
                        id: 1,
                        method: "helper.op".into(),
                        params: serde_json::to_value(HelperOp::SystemdAction {
                            unit: name.to_string(),
                            action: verb,
                        })
                        .map_err(|e| e.to_string())?,
                    };
                    if encode_frame(&mut stream, &req).is_ok() {
                        if let Ok(resp) = decode_frame::<RpcResponse, _>(&mut reader) {
                            return match resp.error {
                                None => Ok(()),
                                Some(e) => Err(e.message),
                            };
                        }
                    }
                }
            }
        }
    }
    let out = Command::new("systemctl")
        .args([verb.as_systemctl_verb(), name])
        .output()
        .map_err(|e| format!("systemctl exec failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(windows)]
fn control_service(name: &str, action: &str) -> Result<(), String> {
    let cmdlet = match action {
        "start" => "Start-Service",
        "stop" => "Stop-Service",
        "restart" => "Restart-Service",
        _ => return Err("unsupported action".into()),
    };
    // Pass service name via environment variable so it is never interpolated into script text.
    let script = format!("{cmdlet} -Name $env:FH_SVC_NAME -ErrorAction Stop");
    let out = Command::new("powershell")
        .env("FH_SVC_NAME", name)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map_err(|e| format!("PowerShell exec failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(unix)]
fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v.replace("%2F", "/").replace("%40", "@").replace('+', " "));
            }
        }
    }
    None
}

#[cfg(unix)]
fn helper_unit_call(op: ferrohelm_sdk::helper::HelperOp) -> Result<Value, String> {
    let sock_path = std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ferrohelm-helper socket not configured".to_string())?;
    let mut stream = std::os::unix::net::UnixStream::connect(&sock_path)
        .map_err(|e| format!("ferrohelm-helper unavailable: {e}"))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(12)));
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
fn read_unit_file(name: &str) -> Value {
    use ferrohelm_sdk::helper::{HelperOp, validate_editable_unit_name};
    if let Err(e) = validate_editable_unit_name(name) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    if let Ok(val) = helper_unit_call(HelperOp::UnitRead { unit: name.to_string() }) {
        return json!({ "status": 200, "body": val });
    }
    // Read-only fallback via systemctl show/cat
    let fp = Command::new("systemctl")
        .args(["show", "--property=FragmentPath", "--value", name])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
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
            "fragment_path": fp,
            "editable_direct": false,
            "dropin_path": format!("/etc/systemd/system/{name}.d/override.conf"),
            "content": content,
            "dropin_content": "",
            "read_only": true,
        }
    })
}

#[cfg(unix)]
fn write_unit_file(body: &Value) -> Value {
    use ferrohelm_sdk::helper::{HelperOp, validate_editable_unit_name};
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
    let content = match body.get("content").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => return json!({ "status": 400, "body": { "error": "missing content" } }),
    };
    let as_dropin = body.get("as_dropin").and_then(|v| v.as_bool()).unwrap_or(true);
    let restart = body.get("restart").and_then(|v| v.as_bool()).unwrap_or(false);
    if let Err(e) = validate_editable_unit_name(name) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    match helper_unit_call(HelperOp::UnitWrite {
        unit: name.to_string(),
        content: content.to_string(),
        as_dropin,
    }) {
        Ok(mut res) => {
            if restart {
                if let Err(re) = control_service(name, "restart") {
                    if let Some(obj) = res.as_object_mut() {
                        obj.insert("restart_error".into(), json!(re));
                    }
                } else if let Some(obj) = res.as_object_mut() {
                    obj.insert("restarted".into(), json!(true));
                }
            }
            json!({ "status": 200, "body": res })
        }
        Err(e) if e.contains("unavailable") || e.contains("not configured") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
}

#[cfg(unix)]
fn read_service_logs(name: &str) -> Value {
    if !valid_service_name(name) {
        return json!({ "status": 400, "body": { "error": "invalid service name" } });
    }
    let out = Command::new("journalctl")
        .args(["-u", name, "-n", "15", "--no-pager", "-o", "short-iso"])
        .output();
    match out {
        Ok(o) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
            .trim()
            .to_string();
            json!({
                "status": 200,
                "body": { "ok": o.status.success(), "unit": name, "output": text }
            })
        }
        Err(e) => json!({ "status": 500, "body": { "error": format!("journalctl unavailable: {e}") } }),
    }
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/list") | ("GET", "/") => match list_services() {
            Ok((source, services)) => json!({
                "status": 200,
                "body": { "source": source, "pid": std::process::id(), "services": services }
            }),
            Err(e) => json!({
                "status": 500,
                "body": { "error": e }
            }),
        },
        ("POST", "/action") => {
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
            let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();
            if !valid_service_name(name) {
                return json!({ "status": 400, "body": { "error": "invalid service name" } });
            }
            match control_service(name, action) {
                Ok(()) => json!({ "status": 200, "body": { "ok": true, "name": name, "action": action } }),
                Err(e) => json!({ "status": 500, "body": { "error": e } }),
            }
        }
        #[cfg(unix)]
        ("GET", "/unit") => {
            let name = query_param(_query, "name").unwrap_or_default();
            read_unit_file(&name)
        }
        #[cfg(unix)]
        ("GET", "/logs") => {
            let name = query_param(_query, "unit").unwrap_or_default();
            read_service_logs(&name)
        }
        #[cfg(unix)]
        ("POST", "/unit") => write_unit_file(body),
        #[cfg(not(unix))]
        ("GET", "/unit") | ("GET", "/logs") | ("POST", "/unit") => json!({
            "status": 501,
            "body": { "error": "Service unit editing and logs are Linux/systemd only." }
        }),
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
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "services",
                    "version": env!("CARGO_PKG_VERSION"),
                    "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION
                })),
                error: None,
            },
            "core.health" => RpcResponse {
                id: req.id,
                result: Some(json!({ "status": "ok" })),
                error: None,
            },
            "core.shutdown" => {
                should_exit = true;
                RpcResponse {
                    id: req.id,
                    result: Some(json!({ "ok": true })),
                    error: None,
                }
            }
            "http" => RpcResponse {
                id: req.id,
                result: Some(handle_http(&req.params)),
                error: None,
            },
            other => RpcResponse {
                id: req.id,
                result: None,
                error: Some(RpcError {
                    code: -32601,
                    message: format!("unknown method: {other}"),
                }),
            },
        };

        if encode_frame(&mut writer, &resp).is_err() || should_exit {
            break;
        }
    }
}
