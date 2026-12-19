//! Standalone FerroHelm external module: `firewall` (read-only status & rules viewer).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
fn find_bin(name: &str) -> String {
    for prefix in ["/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
        let p = format!("{prefix}/{name}");
        if std::path::Path::new(&p).is_file() {
            return p;
        }
    }
    name.to_string()
}

#[cfg(unix)]
fn helper_firewall_list() -> Option<(String, String)> {
    use ferrohelm_sdk::helper::HelperOp;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let sock_path = std::env::var("FH_HELPER_SOCKET").ok().filter(|s| !s.is_empty())?;
    let mut stream = UnixStream::connect(&sock_path).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(6)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(6)));
    let mut reader = stream.try_clone().ok()?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(HelperOp::FirewallList).ok()?,
    };
    encode_frame(&mut stream, &req).ok()?;
    let resp: RpcResponse = decode_frame(&mut reader).ok()?;
    let res = resp.result?;
    let backend = res.get("backend").and_then(|v| v.as_str()).unwrap_or("helper").to_string();
    let rules = res.get("rules").and_then(|v| v.as_str()).unwrap_or("").to_string();
    Some((format!("{backend} (via helper)"), rules))
}

#[cfg(unix)]
fn firewall_status() -> Value {
    let f2b_bin = find_bin("fail2ban-client");
    let fail2ban = Command::new(f2b_bin)
        .arg("status")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    if let Some((source, rules)) = helper_firewall_list() {
        return json!({ "source": source, "pid": std::process::id(), "profiles": [], "rules_text": rules, "fail2ban": fail2ban });
    }

    let nft_bin = find_bin("nft");
    let ufw_bin = find_bin("ufw");
    let ipt_bin = find_bin("iptables");

    let mut errors = Vec::new();
    let (backend, rules) = 'pick: {
        for (label, bin, args) in [
            ("nftables", nft_bin.as_str(), &["list", "ruleset"][..]),
            ("ufw", ufw_bin.as_str(), &["status", "verbose"][..]),
            ("iptables", ipt_bin.as_str(), &["-S"][..]),
        ] {
            match Command::new(bin).args(args).output() {
                Ok(o) if o.status.success() => {
                    break 'pick (label, String::from_utf8_lossy(&o.stdout).into_owned());
                }
                Ok(o) => {
                    let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    errors.push(format!("{bin}: {}", if msg.is_empty() { "permission denied or inactive".into() } else { msg }));
                }
                Err(_) => {}
            }
        }
        if !errors.is_empty() {
            (
                "requires-privilege",
                format!(
                    "Firewall tools detected, but reading rules requires root or ferrohelm-helper:\n{}",
                    errors.join("\n")
                ),
            )
        } else {
            ("unavailable", "No nft, ufw, or iptables binary found.".into())
        }
    };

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
