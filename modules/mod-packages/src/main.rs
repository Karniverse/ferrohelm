//! Standalone FerroHelm external module: `packages` (read-only package inventory & updates).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;
#[cfg(unix)]
use std::sync::{Mutex, OnceLock};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
fn cached_apt_upgradable() -> Vec<Value> {
    // Cache `apt list --upgradable` for 60s so filter queries never re-spawn ~95 MB `apt` processes.
    const TTL: Duration = Duration::from_secs(60);
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<Value>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock() {
        if let Some((at, ref rows)) = *guard {
            if at.elapsed() < TTL {
                return rows.clone();
            }
        }
    }

    let Some(apt) = find_bin("apt") else {
        return Vec::new();
    };
    let output = if let Some(timeout_bin) = find_bin("timeout") {
        Command::new(timeout_bin)
            .args(["15", &apt, "list", "--upgradable"])
            .output()
            .ok()
    } else {
        Command::new(&apt)
            .args(["list", "--upgradable"])
            .output()
            .ok()
    };
    let Some(ok_out) = output.filter(|o| o.status.success()) else {
        return Vec::new();
    };
    let rows: Vec<Value> = String::from_utf8_lossy(&ok_out.stdout)
        .lines()
        .skip(1)
        .filter_map(|l| {
            let (name_repo, rest) = l.split_once(' ')?;
            let name = name_repo.split('/').next()?;
            let next_ver = rest.split_whitespace().next().unwrap_or("");
            Some(json!({ "name": name, "available": next_ver, "detail": rest.trim() }))
        })
        .collect();

    if let Ok(mut guard) = lock.lock() {
        *guard = Some((Instant::now(), rows.clone()));
    }
    rows
}

#[cfg(unix)]
fn find_bin(name: &str) -> Option<String> {
    for prefix in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        let p = format!("{prefix}/{name}");
        if std::path::Path::new(&p).is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(unix)]
fn query_packages(filter: &str) -> Value {
    let needle = filter.trim().to_ascii_lowercase();
    if let Some(dpkg) = find_bin("dpkg-query") {
        let out = Command::new(dpkg)
            .args(["-W", "-f=${Package}\t${Version}\t${Architecture}\n"])
            .output()
            .ok();
        let mut all = Vec::new();
        if let Some(o) = out.filter(|x| x.status.success()) {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                let mut parts = line.split('\t');
                let (Some(name), Some(ver), arch) = (parts.next(), parts.next(), parts.next().unwrap_or("")) else {
                    continue;
                };
                if needle.is_empty() || name.to_ascii_lowercase().contains(&needle) {
                    all.push(json!({ "name": name, "version": ver, "arch": arch }));
                }
            }
        }
        let total = all.len();
        all.truncate(200);

        let upgradable = cached_apt_upgradable();

        return json!({
            "source": "apt-dpkg",
            "pid": std::process::id(),
            "total_matched": total,
            "upgradable": upgradable,
            "packages": all,
        });
    }

    for (label, bin, args) in [
        ("pacman", "pacman", &["-Q"][..]),
        ("apk", "apk", &["info", "-v"][..]),
        ("rpm", "rpm", &["-qa", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\t%{ARCH}\n"][..]),
    ] {
        if let Some(path) = find_bin(bin) {
            if let Ok(o) = Command::new(path).args(args).output() {
                if o.status.success() {
                    let mut list = Vec::new();
                    for line in String::from_utf8_lossy(&o.stdout).lines() {
                        if needle.is_empty() || line.to_ascii_lowercase().contains(&needle) {
                            let cols: Vec<&str> = line.split(['\t', ' ']).collect();
                            list.push(json!({
                                "name": cols.first().copied().unwrap_or(line),
                                "version": cols.get(1).copied().unwrap_or(""),
                                "arch": cols.get(2).copied().unwrap_or(""),
                            }));
                        }
                    }
                    let total = list.len();
                    list.truncate(200);
                    return json!({ "source": label, "pid": std::process::id(), "total_matched": total, "upgradable": [], "packages": list });
                }
            }
        }
    }

    json!({ "source": "unavailable", "pid": std::process::id(), "total_matched": 0, "upgradable": [], "packages": [] })
}

#[cfg(windows)]
fn query_packages(filter: &str) -> Value {
    let needle = filter.trim().to_ascii_lowercase();
    let mut list = Vec::new();
    if let Ok(o) = Command::new("winget")
        .args(["list", "--accept-source-agreements"])
        .output()
    {
        if o.status.success() {
            for line in String::from_utf8_lossy(&o.stdout).lines().skip(2) {
                let t = line.trim();
                if t.is_empty() || t.starts_with('-') {
                    continue;
                }
                if needle.is_empty() || t.to_ascii_lowercase().contains(&needle) {
                    let mut parts = t.split_whitespace();
                    let name = parts.next().unwrap_or("").to_string();
                    list.push(json!({ "name": name, "version": t, "arch": "win" }));
                }
            }
        }
    }
    let total = list.len();
    list.truncate(200);
    json!({ "source": "winget", "pid": std::process::id(), "total_matched": total, "upgradable": [], "packages": list })
}

fn query_param(qs: &str, key: &str) -> String {
    for pair in qs.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return v.replace('+', " ").replace("%20", " ");
            }
        }
    }
    String::new()
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let qs = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => {
            let q = query_param(qs, "q");
            json!({ "status": 200, "body": query_packages(&q) })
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
            "core.hello" => RpcResponse { id: req.id, result: Some(json!({ "ok": true, "id": "packages", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })), error: None },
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
