//! Standalone FerroHelm external module: `storage`.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
fn storage_overview() -> Value {
    let block_devices = Command::new("lsblk")
        .args(["-J", "-b", "-o", "NAME,SIZE,TYPE,FSTYPE,MOUNTPOINT,MODEL,STATE"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .and_then(|v| v.get("blockdevices").cloned())
        .unwrap_or(json!([]));

    let fstab = std::fs::read_to_string("/etc/fstab").unwrap_or_default();

    let mounts = Command::new("df")
        .args([
            "-B1",
            "-PT",
            "-l",
            "-x",
            "autofs",
            "-x",
            "fuse.gvfsd-fuse",
            "-x",
            "fuse.portal",
            "-x",
            "efivarfs",
            "-x",
            "squashfs",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .skip(1)
                .filter_map(|line| {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if cols.len() < 7 {
                        return None;
                    }
                    let total = cols[2].parse::<u64>().unwrap_or(0);
                    let used = cols[3].parse::<u64>().unwrap_or(0);
                    let avail = cols[4].parse::<u64>().unwrap_or(0);
                    Some(json!({
                        "device": cols[0],
                        "fs_type": cols[1],
                        "total_bytes": total,
                        "used_bytes": used,
                        "free_bytes": avail,
                        "mount": cols[6],
                    }))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    json!({
        "source": "linux-lsblk-df",
        "pid": std::process::id(),
        "volumes": mounts,
        "devices": block_devices,
        "fstab": fstab,
    })
}

#[cfg(windows)]
fn storage_overview() -> Value {
    let vol_script = "Get-Volume | Where-Object { $_.DriveLetter -or $_.FileSystemLabel } | Select-Object @{n='mount';e={if($_.DriveLetter){$_.DriveLetter+':\\'}else{$_.Path}}}, @{n='label';e={$_.FileSystemLabel}}, @{n='fs_type';e={$_.FileSystemType}}, @{n='health';e={$_.HealthStatus.ToString()}}, @{n='total_bytes';e={[int64]$_.Size}}, @{n='free_bytes';e={[int64]$_.SizeRemaining}} | ConvertTo-Json -Compress";
    let volumes = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", vol_script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v {
            Value::Array(a) => a,
            obj @ Value::Object(_) => vec![obj],
            _ => vec![],
        })
        .unwrap_or_default()
        .into_iter()
        .map(|mut v| {
            let total = v.get("total_bytes").and_then(|x| x.as_u64()).unwrap_or(0);
            let free = v.get("free_bytes").and_then(|x| x.as_u64()).unwrap_or(0);
            if let Some(m) = v.as_object_mut() {
                m.insert("used_bytes".into(), json!(total.saturating_sub(free)));
            }
            v
        })
        .collect::<Vec<_>>();

    let disk_script = "Get-PhysicalDisk | Select-Object FriendlyName, MediaType, HealthStatus, @{n='Size';e={[int64]$_.Size}} | ConvertTo-Json -Compress";
    let devices = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", disk_script])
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
        "source": "windows-storage",
        "pid": std::process::id(),
        "volumes": volumes,
        "devices": devices,
        "fstab": "",
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": storage_overview() }),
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
                result: Some(json!({ "ok": true, "id": "storage", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })),
                error: None,
            },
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
