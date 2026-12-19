//! Standalone FerroHelm external module: `users` (read-only accounts, groups, SSH key count).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;

#[cfg(unix)]
fn users_overview() -> Value {
    let mut users = Vec::new();
    if let Ok(raw) = std::fs::read_to_string("/etc/passwd") {
        for line in raw.lines() {
            let cols: Vec<&str> = line.split(':').collect();
            if cols.len() < 7 {
                continue;
            }
            let uid = cols[2].parse::<u32>().unwrap_or(0);
            let gid = cols[3].parse::<u32>().unwrap_or(0);
            let is_system = uid != 0 && uid < 1000;
            users.push(json!({
                "name": cols[0],
                "uid": uid,
                "gid": gid,
                "home": cols[5],
                "shell": cols[6],
                "system": is_system,
            }));
        }
    }

    let mut admin_members = Vec::new();
    let mut groups_count = 0usize;
    if let Ok(raw) = std::fs::read_to_string("/etc/group") {
        for line in raw.lines() {
            let cols: Vec<&str> = line.split(':').collect();
            if cols.len() < 4 {
                continue;
            }
            groups_count += 1;
            if matches!(cols[0], "sudo" | "wheel" | "adm" | "docker") && !cols[3].is_empty() {
                admin_members.push(json!({ "group": cols[0], "members": cols[3].split(',').collect::<Vec<_>>() }));
            }
        }
    }

    // Only report current user's authorized_keys count & comments (never private keys).
    let ssh_keys = std::env::var("HOME")
        .ok()
        .and_then(|h| std::fs::read_to_string(format!("{h}/.ssh/authorized_keys")).ok())
        .map(|raw| {
            raw.lines()
                .filter(|l| {
                    let t = l.trim();
                    !t.is_empty() && !t.starts_with('#')
                })
                .map(|l| {
                    let parts: Vec<&str> = l.split_whitespace().collect();
                    json!({
                        "type": parts.first().copied().unwrap_or("key"),
                        "comment": parts.get(2).copied().unwrap_or(""),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    json!({
        "source": "linux-passwd-group",
        "pid": std::process::id(),
        "users": users,
        "groups_count": groups_count,
        "privileged_groups": admin_members,
        "ssh_keys": ssh_keys,
    })
}

#[cfg(windows)]
fn users_overview() -> Value {
    use std::process::Command;
    let script = "Get-LocalUser | Select-Object Name, Enabled, Description, @{n='uid';e={0}}, @{n='system';e={$false}} | ConvertTo-Json -Compress";
    let users = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, obj @ Value::Object(_) => vec![obj], _ => vec![] })
        .unwrap_or_default()
        .into_iter()
        .map(|u| json!({
            "name": u.get("Name").and_then(|x| x.as_str()).unwrap_or(""),
            "uid": 0,
            "home": "",
            "shell": if u.get("Enabled").and_then(|x| x.as_bool()).unwrap_or(false) { "enabled" } else { "disabled" },
            "system": false,
        }))
        .collect::<Vec<_>>();
    json!({
        "source": "windows-local-users",
        "pid": std::process::id(),
        "users": users,
        "groups_count": 0,
        "privileged_groups": [],
        "ssh_keys": [],
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": users_overview() }),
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
            "core.hello" => RpcResponse { id: req.id, result: Some(json!({ "ok": true, "id": "users", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })), error: None },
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
