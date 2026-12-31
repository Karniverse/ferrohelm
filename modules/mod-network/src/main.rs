//! Standalone FerroHelm external module: `network` (interfaces, routes, DNS, Wake-on-LAN).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::net::UdpSocket;
use std::process::Command;

fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = mac.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return Err("MAC address must have 6 hex octets (e.g. AA:BB:CC:DD:EE:FF)".into());
    }
    let mut out = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        out[i] = u8::from_str_radix(p, 16).map_err(|_| "invalid MAC hex octet")?;
    }
    Ok(out)
}

fn send_wol(mac_str: &str) -> Result<(), String> {
    let mac = parse_mac(mac_str)?;
    let mut packet = [0u8; 102];
    packet[..6].fill(0xFF);
    for i in 0..16 {
        packet[6 + i * 6..12 + i * 6].copy_from_slice(&mac);
    }
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("udp bind: {e}"))?;
    sock.set_broadcast(true).map_err(|e| format!("broadcast: {e}"))?;
    sock.send_to(&packet, "255.255.255.255:9")
        .map_err(|e| format!("wol send: {e}"))?;
    Ok(())
}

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
fn run_ip_json(args: &[&str]) -> Result<Value, String> {
    let bin = find_bin("ip");
    let out = Command::new(&bin)
        .args(args)
        .output()
        .map_err(|e| format!("{bin} exec failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("{bin} {} exited with {}", args.join(" "), out.status)
        } else {
            err
        });
    }
    serde_json::from_slice::<Value>(&out.stdout)
        .map_err(|e| format!("failed parsing {bin} JSON: {e}"))
}

#[cfg(unix)]
fn network_overview() -> Value {
    let mut warnings = Vec::new();
    let ifaces = match run_ip_json(&["-j", "addr"]) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("interfaces unavailable: {e}"));
            json!([])
        }
    };
    let routes = match run_ip_json(&["-j", "route"]) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("routes unavailable: {e}"));
            json!([])
        }
    };
    let dns: Vec<String> = std::fs::read_to_string("/etc/resolv.conf")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver ").map(|s| s.trim().to_string()))
        .collect();
    json!({
        "source": "linux-iproute2",
        "pid": std::process::id(),
        "interfaces": ifaces,
        "routes": routes,
        "dns": dns,
        "warnings": warnings,
    })
}

#[cfg(windows)]
fn network_overview() -> Value {
    let ip_script = "Get-NetIPAddress | Where-Object { $_.IPAddress -notlike 'fe80*' } | Select-Object InterfaceAlias, @{n='family';e={$_.AddressFamily.ToString()}}, IPAddress, PrefixLength | ConvertTo-Json -Compress";
    let ifaces = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ip_script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, obj @ Value::Object(_) => vec![obj], _ => vec![] })
        .unwrap_or_default();

    let dns_script = "(Get-DnsClientServerAddress | Where-Object { $_.ServerAddresses.Count -gt 0 } | ForEach-Object { $_.ServerAddresses }) | Select-Object -Unique | ConvertTo-Json -Compress";
    let dns = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", dns_script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, s @ Value::String(_) => vec![s], _ => vec![] })
        .unwrap_or_default();

    json!({ "source": "windows-net", "pid": std::process::id(), "interfaces": ifaces, "routes": [], "dns": dns })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": network_overview() }),
        ("POST", "/wol") => {
            let mac = body.get("mac").and_then(|v| v.as_str()).unwrap_or("");
            match send_wol(mac) {
                Ok(()) => json!({ "status": 200, "body": { "ok": true, "mac": mac } }),
                Err(e) => json!({ "status": 400, "body": { "error": e } }),
            }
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
            "core.hello" => RpcResponse { id: req.id, result: Some(json!({ "ok": true, "id": "network", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })), error: None },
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_mac() {
        assert_eq!(parse_mac("AA:bb:CC:11:22:33").unwrap(), [0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33]);
        assert!(parse_mac("bad").is_err());
    }
}
