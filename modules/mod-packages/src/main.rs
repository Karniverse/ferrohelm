//! Standalone FerroHelm external module: `packages`
//! - Read-only package inventory + 60s-cached `apt list --upgradable` (with `timeout 15`).
//! - Safe package update & upgrade routed through allowlisted `ferrohelm-helper` ops
//!   (`HelperOp::PackageUpdate` / `HelperOp::PackageUpgrade`).

#[cfg(unix)]
use ferrohelm_sdk::helper::{HelperOp, validate_package_name};
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;
#[cfg(unix)]
use std::sync::{Mutex, OnceLock};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
static APT_CACHE: OnceLock<Mutex<Option<(Instant, Vec<Value>)>>> = OnceLock::new();

#[cfg(unix)]
fn invalidate_apt_cache() {
    if let Some(lock) = APT_CACHE.get() {
        if let Ok(mut g) = lock.lock() {
            *g = None;
        }
    }
}

#[cfg(unix)]
fn helper_socket() -> Option<String> {
    std::env::var("FH_HELPER_SOCKET").ok().filter(|s| !s.trim().is_empty())
}

#[cfg(unix)]
fn call_helper(op: &HelperOp, timeout_secs: u64) -> Result<Value, String> {
    use std::os::unix::net::UnixStream;
    let sock = helper_socket()
        .ok_or_else(|| "privileged helper not configured (FH_HELPER_SOCKET unset)".to_string())?;
    let mut stream = UnixStream::connect(&sock)
        .map_err(|e| format!("helper socket unavailable ({sock}): {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut reader = stream.try_clone().map_err(|e| format!("clone socket: {e}"))?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| e.to_string())?,
    };
    encode_frame(&mut stream, &req).map_err(|e| format!("helper write: {e}"))?;
    let resp: RpcResponse = decode_frame(&mut reader).map_err(|e| format!("helper read: {e}"))?;
    if let Some(err) = resp.error {
        return Err(err.message);
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(unix)]
fn helper_status() -> (bool, String) {
    match call_helper(&HelperOp::Ping, 2) {
        Ok(_) => (true, "connected".into()),
        Err(e) => (false, e),
    }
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
fn cached_apt_upgradable() -> Vec<Value> {
    // Cache `apt list --upgradable` for 60s so filter queries never re-spawn ~95 MB `apt` processes.
    const TTL: Duration = Duration::from_secs(60);
    let lock = APT_CACHE.get_or_init(|| Mutex::new(None));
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
        Command::new(&apt).args(["list", "--upgradable"]).output().ok()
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
fn query_packages(filter: &str) -> Value {
    let needle = filter.trim().to_ascii_lowercase();
    let (helper_ok, helper_detail) = helper_status();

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
            "helper_available": helper_ok,
            "helper_detail": helper_detail,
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
                    return json!({
                        "source": label,
                        "pid": std::process::id(),
                        "helper_available": helper_ok,
                        "helper_detail": helper_detail,
                        "total_matched": total,
                        "upgradable": [],
                        "packages": list,
                    });
                }
            }
        }
    }

    json!({
        "source": "unavailable",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "helper_detail": helper_detail,
        "total_matched": 0,
        "upgradable": [],
        "packages": [],
    })
}

#[cfg(unix)]
fn handle_update() -> Value {
    match call_helper(&HelperOp::PackageUpdate, 200) {
        Ok(res) => {
            invalidate_apt_cache();
            json!({ "status": 200, "body": res })
        }
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
}

#[cfg(unix)]
fn handle_upgrade(body: &Value) -> Value {
    let packages: Vec<String> = if body.get("all").and_then(|v| v.as_bool()).unwrap_or(false) {
        Vec::new()
    } else if let Some(arr) = body.get("packages").and_then(|v| v.as_array()) {
        let mut out = Vec::new();
        for item in arr {
            let Some(name) = item.as_str() else {
                return json!({ "status": 400, "body": { "error": "package names must be strings" } });
            };
            if let Err(e) = validate_package_name(name) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            out.push(name.to_string());
        }
        if out.is_empty() {
            return json!({ "status": 400, "body": { "error": "specify packages[] or all=true" } });
        }
        out
    } else {
        return json!({ "status": 400, "body": { "error": "specify packages[] or all=true" } });
    };

    match call_helper(&HelperOp::PackageUpgrade { packages }, 200) {
        Ok(res) => {
            invalidate_apt_cache();
            json!({ "status": 200, "body": res })
        }
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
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
    json!({
        "source": "winget",
        "pid": std::process::id(),
        "helper_available": false,
        "helper_detail": "Package updates require Linux ferrohelm-helper.",
        "total_matched": total,
        "upgradable": [],
        "packages": list,
    })
}

#[cfg(windows)]
fn handle_update() -> Value {
    json!({ "status": 400, "body": { "error": "Package update via helper is Linux-only." } })
}

#[cfg(windows)]
fn handle_upgrade(_body: &Value) -> Value {
    json!({ "status": 400, "body": { "error": "Package upgrade via helper is Linux-only." } })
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
    let body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => {
            let q = query_param(qs, "q");
            json!({ "status": 200, "body": query_packages(&q) })
        }
        ("POST", "/update") => handle_update(),
        ("POST", "/upgrade") => handle_upgrade(body),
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
