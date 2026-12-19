//! Standalone FerroHelm external module: `firewall` (read-only status & rules viewer).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
fn firewall_status() -> Value {
    let (backend, rules) = if let Ok(o) = Command::new("nft").args(["list", "ruleset"]).output() {
        if o.status.success() {
            ("nftables", String::from_utf8_lossy(&o.stdout).into_owned())
        } else {
            ("unavailable", String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
    } else if let Ok(o) = Command::new("ufw").args(["status", "verbose"]).output() {
        if o.status.success() {
            ("ufw", String::from_utf8_lossy(&o.stdout).into_owned())
        } else {
            ("unavailable", String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
    } else {
        ("unavailable", "Neither nft nor ufw available (or requires privileged helper).".into())
    };
    let fail2ban = Command::new("fail2ban-client")
        .arg("status")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    json!({ "source": backend, "pid": std::process::id(), "profiles": [], "rules_text": rules, "fail2ban": fail2ban })
}

#[cfg(windows)]
fn firewall_status() -> Value {
    let prof_script = "Get-NetFirewallProfile | Select-Object Name, Enabled, DefaultInboundAction, DefaultOutboundAction | ConvertTo-Json -Compress";
    let profiles = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", prof_script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, obj @ Value::Object(_) => vec![obj], _ => vec![] })
        .unwrap_or_default();

    let rule_script = "Get-NetFirewallRule -Enabled True -Direction Inbound -ErrorAction SilentlyContinue | Select-Object -First 80 DisplayName, @{n='Action';e={$_.Action.ToString()}}, @{n='Profile';e={$_.Profile.ToString()}} | ConvertTo-Json -Compress";
    let rules = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", rule_script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, obj @ Value::Object(_) => vec![obj], _ => vec![] })
        .unwrap_or_default();

    json!({ "source": "windows-firewall", "pid": std::process::id(), "profiles": profiles, "rules": rules, "rules_text": "" })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    match (method, path) {
        ("GET", "/") | ("GET", "/status") => json!({ "status": 200, "body": firewall_status() }),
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
            "core.hello" => RpcResponse { id: req.id, result: Some(json!({ "ok": true, "id": "firewall", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })), error: None },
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
