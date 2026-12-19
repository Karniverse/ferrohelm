//! Standalone FerroHelm external module: `containers` (Podman & Docker).
//!
//! Uses a tiny pure-std HTTP/1.1 client over Unix Domain Sockets on Linux
//! (zero `reqwest`/`bollard`/`tokio` bloat), with rootless Podman support.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;

fn valid_container_id(id: &str) -> bool {
    (12..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(unix)]
fn decode_chunked(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let line = String::from_utf8_lossy(&raw[pos..pos + rel_end]);
        let hex = line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(hex, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        pos += rel_end + 2;
        if pos + size > raw.len() {
            break;
        }
        out.extend_from_slice(&raw[pos..pos + size]);
        pos += size + 2;
    }
    out
}

#[cfg(unix)]
fn unix_http(sock: &str, method: &str, path: &str) -> Result<(u16, Vec<u8>), String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let mut stream = UnixStream::connect(sock).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).map_err(|e| e.to_string())?;

    let Some(split) = resp.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("invalid HTTP response from container socket".into());
    };
    let headers = String::from_utf8_lossy(&resp[..split]);
    let status = headers
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(500);
    let body = if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(&resp[split + 4..])
    } else {
        resp[split + 4..].to_vec()
    };
    Ok((status, body))
}

#[cfg(unix)]
fn candidate_sockets() -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let p = format!("{xdg}/podman/podman.sock");
        if std::path::Path::new(&p).exists() {
            out.push(("podman-rootless", p));
        }
    }
    if let Ok(uid_out) = std::process::Command::new("id").arg("-u").output() {
        let uid = String::from_utf8_lossy(&uid_out.stdout).trim().to_string();
        let p = format!("/run/user/{uid}/podman/podman.sock");
        if !uid.is_empty() && std::path::Path::new(&p).exists() && !out.iter().any(|(_, x)| x == &p) {
            out.push(("podman-rootless", p));
        }
    }
    if std::path::Path::new("/run/podman/podman.sock").exists() {
        out.push(("podman", "/run/podman/podman.sock".into()));
    }
    if std::path::Path::new("/var/run/docker.sock").exists() {
        out.push(("docker", "/var/run/docker.sock".into()));
    }
    out
}

#[cfg(unix)]
fn list_containers() -> Value {
    for (runtime, sock) in candidate_sockets() {
        if let Ok((200, body)) = unix_http(&sock, "GET", "/containers/json?all=true") {
            if let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&body) {
                let rows: Vec<Value> = items
                    .into_iter()
                    .map(|c| {
                        let id = c.get("Id").and_then(|v| v.as_str()).unwrap_or("").chars().take(12).collect::<String>();
                        let names = c.get("Names").and_then(|v| v.as_array()).and_then(|a| a.first()).and_then(|x| x.as_str()).unwrap_or("").trim_start_matches('/').to_string();
                        json!({
                            "id": id,
                            "name": names,
                            "image": c.get("Image").and_then(|v| v.as_str()).unwrap_or(""),
                            "state": c.get("State").and_then(|v| v.as_str()).unwrap_or("unknown"),
                            "status": c.get("Status").and_then(|v| v.as_str()).unwrap_or(""),
                            "runtime": runtime,
                        })
                    })
                    .collect();
                return json!({ "source": runtime, "socket": sock, "pid": std::process::id(), "containers": rows });
            }
        }
    }
    json!({
        "source": "none",
        "socket": "",
        "pid": std::process::id(),
        "containers": [],
        "note": "No Podman or Docker socket found (checked rootless Podman, /run/podman/podman.sock, /var/run/docker.sock)."
    })
}

#[cfg(unix)]
fn container_action(id: &str, action: &str) -> Result<(), String> {
    if !valid_container_id(id) {
        return Err("invalid container id".into());
    }
    let verb = match action {
        "start" | "stop" | "restart" => action,
        _ => return Err("unsupported action".into()),
    };
    for (_, sock) in candidate_sockets() {
        if let Ok((code, body)) = unix_http(&sock, "POST", &format!("/containers/{id}/{verb}")) {
            if (200..300).contains(&code) || code == 304 {
                return Ok(());
            }
            return Err(String::from_utf8_lossy(&body).trim().to_string());
        }
    }
    Err("no accessible container socket".into())
}

#[cfg(windows)]
fn list_containers() -> Value {
    for bin in ["podman", "docker"] {
        if let Ok(out) = std::process::Command::new(bin)
            .args(["ps", "-a", "--format", "json"])
            .output()
        {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                let mut rows = Vec::new();
                if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw.trim()) {
                    for c in arr {
                        rows.push(json!({
                            "id": c.get("Id").or_else(|| c.get("ID")).and_then(|v| v.as_str()).unwrap_or("").chars().take(12).collect::<String>(),
                            "name": c.get("Names").and_then(|v| v.as_str().or_else(|| v.as_array().and_then(|a| a.first()).and_then(|x| x.as_str()))).unwrap_or(""),
                            "image": c.get("Image").and_then(|v| v.as_str()).unwrap_or(""),
                            "state": c.get("State").and_then(|v| v.as_str()).unwrap_or("unknown"),
                            "status": c.get("Status").and_then(|v| v.as_str()).unwrap_or(""),
                            "runtime": bin,
                        }));
                    }
                } else {
                    for line in raw.lines() {
                        if let Ok(c) = serde_json::from_str::<Value>(line) {
                            rows.push(json!({
                                "id": c.get("ID").and_then(|v| v.as_str()).unwrap_or("").chars().take(12).collect::<String>(),
                                "name": c.get("Names").and_then(|v| v.as_str()).unwrap_or(""),
                                "image": c.get("Image").and_then(|v| v.as_str()).unwrap_or(""),
                                "state": c.get("State").and_then(|v| v.as_str()).unwrap_or("unknown"),
                                "status": c.get("Status").and_then(|v| v.as_str()).unwrap_or(""),
                                "runtime": bin,
                            }));
                        }
                    }
                }
                return json!({ "source": bin, "socket": "cli", "pid": std::process::id(), "containers": rows });
            }
        }
    }
    json!({
        "source": "none",
        "socket": "",
        "pid": std::process::id(),
        "containers": [],
        "note": "Neither Podman nor Docker CLI detected."
    })
}

#[cfg(windows)]
fn container_action(id: &str, action: &str) -> Result<(), String> {
    if !valid_container_id(id) {
        return Err("invalid container id".into());
    }
    let verb = match action {
        "start" | "stop" | "restart" => action,
        _ => return Err("unsupported action".into()),
    };
    for bin in ["podman", "docker"] {
        if let Ok(out) = std::process::Command::new(bin).args([verb, id]).output() {
            if out.status.success() {
                return Ok(());
            }
        }
    }
    Err("container action failed".into())
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": list_containers() }),
        ("POST", "/action") => {
            let id = body.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();
            match container_action(id, action) {
                Ok(()) => json!({ "status": 200, "body": { "ok": true, "id": id, "action": action } }),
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
            "core.hello" => RpcResponse { id: req.id, result: Some(json!({ "ok": true, "id": "containers", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })), error: None },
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
    fn validates_container_id() {
        assert!(valid_container_id("a1b2c3d4e5f6"));
        assert!(!valid_container_id("../bad"));
        assert!(!valid_container_id("short"));
    }
}
