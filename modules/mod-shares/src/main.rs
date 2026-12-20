//! Standalone FerroHelm external module: `shares`.
//!
//! Linux: Samba (`/etc/samba/smb.conf` w/ `testparm` helper rollback) and NFS (`/etc/exports`).
//! Windows: read-only SMB share inventory (`Get-SmbShare`).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
use ferrohelm_sdk::helper::{ConfigValidator, HelperOp, MAX_CONFIG_BYTES, ServiceAction};

#[cfg(any(unix, test))]
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let h = (bytes[i + 1] as char).to_digit(16);
                let l = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (h, l) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(any(unix, test))]
fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(k) == key {
            return Some(percent_decode(v));
        }
    }
    None
}

#[cfg(any(unix, test))]
fn parse_smb_shares(raw: &str) -> Vec<Value> {
    let mut shares = Vec::new();
    let mut current: Option<(String, String, String, String, String)> = None;

    let flush = |cur: Option<(String, String, String, String, String)>, out: &mut Vec<Value>| {
        if let Some((name, path, ro, guest, browse)) = cur {
            if !name.eq_ignore_ascii_case("global") {
                out.push(json!({
                    "name": name,
                    "path": path,
                    "read_only": ro,
                    "guest_ok": guest,
                    "browseable": browse,
                }));
            }
        }
    };

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
            flush(current.take(), &mut shares);
            let name = t[1..t.len() - 1].trim().to_string();
            current = Some((name, String::new(), String::new(), String::new(), String::new()));
            continue;
        }
        if let Some(ref mut cur) = current {
            if let Some((k, v)) = t.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_string();
                match key.as_str() {
                    "path" => cur.1 = val,
                    "read only" => cur.2 = val,
                    "guest ok" => cur.3 = val,
                    "browseable" | "browsable" => cur.4 = val,
                    _ => {}
                }
            }
        }
    }
    flush(current, &mut shares);
    shares
}

#[cfg(any(unix, test))]
fn parse_nfs_exports(raw: &str) -> Vec<Value> {
    let mut rows = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let mut parts = t.split_whitespace();
        if let Some(export_path) = parts.next() {
            let clients: Vec<&str> = parts.collect();
            rows.push(json!({
                "path": export_path,
                "clients": clients.join(" "),
            }));
        }
    }
    rows
}

#[cfg(unix)]
fn find_bin_opt(names: &[&str]) -> Option<String> {
    for name in names {
        for prefix in ["/usr/local/bin", "/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
            let p = format!("{prefix}/{name}");
            if std::path::Path::new(&p).is_file() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(unix)]
fn helper_rpc(op: HelperOp, timeout_secs: u64) -> Result<Value, String> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let sock_path = std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ferrohelm-helper socket not configured (FH_HELPER_SOCKET unset)".to_string())?;
    let mut stream = UnixStream::connect(&sock_path)
        .map_err(|e| format!("ferrohelm-helper unavailable at {sock_path}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(timeout_secs)));
    let mut reader = stream.try_clone().map_err(|e| e.to_string())?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| e.to_string())?,
    };
    encode_frame(&mut stream, &req).map_err(|e| format!("helper write error: {e}"))?;
    let resp: RpcResponse = decode_frame(&mut reader).map_err(|e| format!("helper read error: {e}"))?;
    if let Some(err) = resp.error {
        return Err(err.message);
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(unix)]
fn systemd_state(units: &[&str]) -> (String, String) {
    for unit in units {
        if let Ok(out) = Command::new("systemctl")
            .args(["show", "--property=LoadState,ActiveState", unit])
            .output()
        {
            if !out.status.success() {
                continue;
            }
            let text = String::from_utf8_lossy(&out.stdout);
            let mut load = "";
            let mut active = "";
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("LoadState=") {
                    load = v;
                } else if let Some(v) = line.strip_prefix("ActiveState=") {
                    active = v;
                }
            }
            if load != "not-found" && !active.is_empty() {
                return (unit.to_string(), active.to_string());
            }
        }
    }
    (units.first().copied().unwrap_or("").to_string(), "not-found".to_string())
}

#[cfg(unix)]
fn target_path(target: &str) -> Option<(&'static str, Option<ConfigValidator>)> {
    match target {
        "samba" => Some(("/etc/samba/smb.conf", Some(ConfigValidator::SambaTestparm))),
        "nfs" => Some(("/etc/exports", None)),
        _ => None,
    }
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_rpc(HelperOp::Ping, 2).is_ok();
    let smb_bin = find_bin_opt(&["smbd", "testparm"]);
    let (smb_unit, smb_active) = systemd_state(&["smbd.service", "smb.service"]);
    let smb_exists = std::path::Path::new("/etc/samba/smb.conf").is_file();
    let smb_shares = std::fs::read_to_string("/etc/samba/smb.conf")
        .map(|raw| parse_smb_shares(&raw))
        .unwrap_or_default();

    let nfs_bin = find_bin_opt(&["exportfs"]);
    let (nfs_unit, nfs_active) = systemd_state(&["nfs-server.service", "nfs-kernel-server.service"]);
    let nfs_exists = std::path::Path::new("/etc/exports").is_file();
    let nfs_exports = std::fs::read_to_string("/etc/exports")
        .map(|raw| parse_nfs_exports(&raw))
        .unwrap_or_default();

    json!({
        "source": "linux-samba-nfs",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "samba": {
            "installed": smb_bin.is_some() || smb_exists,
            "binary": smb_bin.unwrap_or_default(),
            "config_path": "/etc/samba/smb.conf",
            "config_exists": smb_exists,
            "service_unit": smb_unit,
            "active_state": smb_active,
            "shares": smb_shares,
        },
        "nfs": {
            "installed": nfs_bin.is_some() || nfs_exists,
            "binary": nfs_bin.unwrap_or_default(),
            "config_path": "/etc/exports",
            "config_exists": nfs_exists,
            "service_unit": nfs_unit,
            "active_state": nfs_active,
            "exports": nfs_exports,
        }
    })
}

#[cfg(unix)]
fn read_config(target: &str) -> Value {
    let Some((path, _)) = target_path(target) else {
        return json!({ "status": 400, "body": { "error": "target must be 'samba' or 'nfs'" } });
    };
    match std::fs::read_to_string(path) {
        Ok(content) => json!({
            "status": 200,
            "body": { "target": target, "path": path, "content": content, "size": content.len(), "via_helper": false }
        }),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            match helper_rpc(HelperOp::ConfigRead { path: path.to_string() }, 6) {
                Ok(mut v) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("target".into(), json!(target));
                        obj.insert("via_helper".into(), json!(true));
                    }
                    json!({ "status": 200, "body": v })
                }
                Err(he) => json!({ "status": 403, "body": { "error": format!("permission denied ({he})") } }),
            }
        }
        Err(e) => json!({ "status": 404, "body": { "error": format!("cannot read {path}: {e}") } }),
    }
}

#[cfg(unix)]
fn write_config(body: &Value) -> Value {
    let target = body.get("target").and_then(|v| v.as_str()).unwrap_or("").trim();
    let content = match body.get("content").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => return json!({ "status": 400, "body": { "error": "missing 'content' field" } }),
    };
    if content.len() > MAX_CONFIG_BYTES {
        return json!({ "status": 400, "body": { "error": "config exceeds 1 MiB limit" } });
    }
    let Some((path, validator)) = target_path(target) else {
        return json!({ "status": 400, "body": { "error": "target must be 'samba' or 'nfs'" } });
    };
    match helper_rpc(
        HelperOp::ConfigWrite {
            path: path.to_string(),
            content: content.to_string(),
            validator,
        },
        12,
    ) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
}

#[cfg(unix)]
fn reload_target(body: &Value) -> Value {
    let target = body.get("target").and_then(|v| v.as_str()).unwrap_or("").trim();
    let unit = match target {
        "samba" => {
            let (u, _) = systemd_state(&["smbd.service", "smb.service"]);
            if u == "smb.service" { "smb.service" } else { "smbd.service" }
        }
        "nfs" => {
            let (u, _) = systemd_state(&["nfs-server.service", "nfs-kernel-server.service"]);
            if u == "nfs-kernel-server.service" { "nfs-kernel-server.service" } else { "nfs-server.service" }
        }
        _ => return json!({ "status": 400, "body": { "error": "target must be 'samba' or 'nfs'" } }),
    };
    match helper_rpc(
        HelperOp::SystemdAction {
            unit: unit.to_string(),
            action: ServiceAction::Reload,
        },
        10,
    ) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

#[cfg(windows)]
fn overview() -> Value {
    let script = "Get-SmbShare | Select-Object Name, Path, Description, CurrentUsers | ConvertTo-Json -Compress";
    let shares = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v {
            Value::Array(a) => a,
            obj @ Value::Object(_) => vec![obj],
            _ => vec![],
        })
        .unwrap_or_default();
    json!({
        "source": "windows-smb",
        "pid": std::process::id(),
        "helper_available": false,
        "smb_shares": shares,
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let _body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        #[cfg(unix)]
        ("GET", "/config") => read_config(&query_param(_query, "target").unwrap_or_default()),
        #[cfg(unix)]
        ("POST", "/config") => write_config(_body),
        #[cfg(unix)]
        ("POST", "/reload") => reload_target(_body),
        #[cfg(not(unix))]
        ("GET", "/config") | ("POST", "/config") | ("POST", "/reload") => {
            json!({ "status": 501, "body": { "error": "share config editing via helper is Linux-only" } })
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
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "shares",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_smb_and_nfs() {
        let smb = "\
# comment
[global]
  workgroup = WORKGROUP
[media]
  path = /srv/media
  read only = yes
  guest ok = no
  browseable = yes
";
        let shares = parse_smb_shares(smb);
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0]["name"], "media");
        assert_eq!(shares[0]["path"], "/srv/media");
        assert_eq!(shares[0]["read_only"], "yes");

        let nfs = "\
# /etc/exports
/srv/data 192.168.1.0/24(rw,sync,no_subtree_check)
";
        let ex = parse_nfs_exports(nfs);
        assert_eq!(ex.len(), 1);
        assert_eq!(ex[0]["path"], "/srv/data");
        assert_eq!(query_param("target=samba", "target"), Some("samba".into()));
    }
}
