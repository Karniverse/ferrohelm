//! Standalone FerroHelm external module: `packages`
//! - Read-only package inventory + 60s-cached `apt list --upgradable` (with `timeout 15` and explicit error surfacing).
//! - Safe live-streaming package update & upgrade routed through allowlisted `ferrohelm-helper` ops
//!   (`HelperOp::PackageJobStart` / `HelperOp::PackageJobStatus`).

#[cfg(unix)]
use ferrohelm_sdk::helper::{HelperOp, PackageJobKind, validate_package_name};
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;
#[cfg(unix)]
use std::sync::{Mutex, OnceLock};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
type AptCacheEntry = (Instant, Vec<Value>, Option<String>);

#[cfg(unix)]
static APT_CACHE: OnceLock<Mutex<Option<AptCacheEntry>>> = OnceLock::new();

#[cfg(unix)]
static LAST_INVALIDATED_JOB: OnceLock<Mutex<Option<String>>> = OnceLock::new();

#[cfg(unix)]
fn invalidate_apt_cache() {
    if let Some(lock) = APT_CACHE.get() {
        if let Ok(mut g) = lock.lock() {
            *g = None;
        }
    }
}

#[cfg(unix)]
fn maybe_invalidate_for_finished_job(job: &Value) {
    if !job.get("finished").and_then(|v| v.as_bool()).unwrap_or(false) {
        return;
    }
    let Some(job_id) = job.get("job_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
        return;
    };
    let lock = LAST_INVALIDATED_JOB.get_or_init(|| Mutex::new(None));
    let should_invalidate = if let Ok(mut g) = lock.lock() {
        if g.as_deref() != Some(job_id) {
            *g = Some(job_id.to_string());
            true
        } else {
            false
        }
    } else {
        false
    };
    if should_invalidate {
        invalidate_apt_cache();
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
fn fetch_active_job_best_effort() -> Value {
    match call_helper(&HelperOp::PackageJobStatus { job_id: None }, 2) {
        Ok(val) => {
            if val.get("job_id").and_then(|v| v.as_str()).is_some() {
                maybe_invalidate_for_finished_job(&val);
                val
            } else {
                Value::Null
            }
        }
        Err(_) => Value::Null,
    }
}

#[cfg(unix)]
fn is_unsupported_job_op(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("invalid helper op")
        && (lower.contains("unknown variant")
            || lower.contains("package_job_start")
            || lower.contains("package_job_status"))
}

#[cfg(unix)]
fn map_job_error(err: String) -> Value {
    if is_unsupported_job_op(&err) {
        json!({
            "status": 501,
            "body": {
                "error": "Running ferrohelm-helper does not support live package jobs (PackageJobStart/PackageJobStatus). Please update and restart ferrohelm-helper."
            }
        })
    } else if err.to_ascii_lowercase().contains("already running") {
        json!({ "status": 409, "body": { "error": err } })
    } else if err.to_ascii_lowercase().contains("unknown package job") {
        json!({ "status": 404, "body": { "error": err } })
    } else {
        json!({ "status": 400, "body": { "error": err } })
    }
}

#[cfg(unix)]
fn compact_err_detail(stderr: &[u8], stdout: &[u8]) -> String {
    let raw = if !stderr.is_empty() { stderr } else { stdout };
    let text = String::from_utf8_lossy(raw);
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() > 240 {
        let mut s: String = joined.chars().take(240).collect();
        s.push('…');
        s
    } else {
        joined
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
fn cached_apt_upgradable() -> (Vec<Value>, Option<String>) {
    // Cache `apt list --upgradable` for 60s (15s on error) so filter queries never re-spawn ~95 MB `apt` processes.
    const OK_TTL: Duration = Duration::from_secs(60);
    const ERR_TTL: Duration = Duration::from_secs(15);
    let lock = APT_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock() {
        if let Some((at, ref rows, ref warn)) = *guard {
            let ttl = if warn.is_some() { ERR_TTL } else { OK_TTL };
            if at.elapsed() < ttl {
                return (rows.clone(), warn.clone());
            }
        }
    }

    let Some(apt) = find_bin("apt") else {
        let warn = Some("apt binary not found; cannot check upgradable packages".to_string());
        if let Ok(mut guard) = lock.lock() {
            *guard = Some((Instant::now(), Vec::new(), warn.clone()));
        }
        return (Vec::new(), warn);
    };
    let timeout_bin = find_bin("timeout");
    let used_timeout = timeout_bin.is_some();
    let result = if let Some(tb) = timeout_bin {
        Command::new(tb)
            .args(["15", &apt, "list", "--upgradable"])
            .output()
    } else {
        Command::new(&apt).args(["list", "--upgradable"]).output()
    };

    let (rows, warning) = match result {
        Err(e) => (
            Vec::new(),
            Some(format!("failed to execute apt list --upgradable: {e}")),
        ),
        Ok(out) if !out.status.success() => {
            let code = out.status.code();
            let msg = if used_timeout && code == Some(124) {
                "apt list --upgradable timed out after 15s".to_string()
            } else {
                let detail = compact_err_detail(&out.stderr, &out.stdout);
                let code_str = code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
                if detail.is_empty() {
                    format!("apt list --upgradable failed (exit {code_str})")
                } else {
                    format!("apt list --upgradable failed (exit {code_str}): {detail}")
                }
            };
            (Vec::new(), Some(msg))
        }
        Ok(ok_out) => {
            let parsed: Vec<Value> = String::from_utf8_lossy(&ok_out.stdout)
                .lines()
                .skip(1)
                .filter_map(|l| {
                    let (name_repo, rest) = l.split_once(' ')?;
                    let name = name_repo.split('/').next()?;
                    let next_ver = rest.split_whitespace().next().unwrap_or("");
                    Some(json!({ "name": name, "available": next_ver, "detail": rest.trim() }))
                })
                .collect();
            (parsed, None)
        }
    };

    if let Ok(mut guard) = lock.lock() {
        *guard = Some((Instant::now(), rows.clone(), warning.clone()));
    }
    (rows, warning)
}

#[cfg(unix)]
fn query_packages(filter: &str) -> Value {
    let needle = filter.trim().to_ascii_lowercase();
    let (helper_ok, helper_detail) = helper_status();
    // Check active/last job before reading apt cache so a newly finished job invalidates stale counts immediately.
    let job = if helper_ok {
        fetch_active_job_best_effort()
    } else {
        Value::Null
    };

    if let Some(dpkg) = find_bin("dpkg-query") {
        let mut all = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        match Command::new(dpkg)
            .args(["-W", "-f=${Package}\t${Version}\t${Architecture}\n"])
            .output()
        {
            Ok(o) if o.status.success() => {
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
            Ok(o) => {
                let code_str = o.status.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
                let detail = compact_err_detail(&o.stderr, &o.stdout);
                if detail.is_empty() {
                    warnings.push(format!("dpkg-query failed (exit {code_str})"));
                } else {
                    warnings.push(format!("dpkg-query failed (exit {code_str}): {detail}"));
                }
            }
            Err(e) => warnings.push(format!("failed to execute dpkg-query: {e}")),
        }
        let total = all.len();
        all.truncate(200);
        let (upgradable, apt_warn) = cached_apt_upgradable();
        if let Some(w) = apt_warn {
            warnings.push(w);
        }
        let warning = if warnings.is_empty() {
            Value::Null
        } else {
            Value::String(warnings.join("; "))
        };

        return json!({
            "source": "apt-dpkg",
            "pid": std::process::id(),
            "helper_available": helper_ok,
            "helper_detail": helper_detail,
            "total_matched": total,
            "upgradable": upgradable,
            "warning": warning,
            "job": job,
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
                        "warning": Value::Null,
                        "job": job,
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
        "warning": Value::Null,
        "job": job,
        "packages": [],
    })
}

#[cfg(unix)]
fn handle_update() -> Value {
    match call_helper(
        &HelperOp::PackageJobStart {
            job: PackageJobKind::Update,
        },
        10,
    ) {
        Ok(res) => json!({
            "status": 202,
            "body": {
                "ok": res.get("ok").and_then(|v| v.as_bool()).unwrap_or(true),
                "job_id": res.get("job_id").cloned().unwrap_or(Value::Null),
                "manager": res.get("manager").cloned().unwrap_or(Value::Null),
                "running": res.get("running").and_then(|v| v.as_bool()).unwrap_or(true),
            }
        }),
        Err(e) => map_job_error(e),
    }
}

#[cfg(unix)]
fn handle_upgrade(body: &Value) -> Value {
    let packages: Vec<String> = if body.get("all").and_then(|v| v.as_bool()).unwrap_or(false) {
        Vec::new()
    } else if let Some(arr) = body.get("packages").and_then(|v| v.as_array()) {
        if arr.len() > 50 {
            return json!({ "status": 400, "body": { "error": "at most 50 explicit packages per request" } });
        }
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

    match call_helper(
        &HelperOp::PackageJobStart {
            job: PackageJobKind::Upgrade { packages },
        },
        10,
    ) {
        Ok(res) => json!({
            "status": 202,
            "body": {
                "ok": res.get("ok").and_then(|v| v.as_bool()).unwrap_or(true),
                "job_id": res.get("job_id").cloned().unwrap_or(Value::Null),
                "manager": res.get("manager").cloned().unwrap_or(Value::Null),
                "running": res.get("running").and_then(|v| v.as_bool()).unwrap_or(true),
            }
        }),
        Err(e) => map_job_error(e),
    }
}

#[cfg(unix)]
fn handle_job(qs: &str) -> Value {
    let id = query_param(qs, "id");
    let job_id = (!id.is_empty()).then_some(id);
    match call_helper(&HelperOp::PackageJobStatus { job_id }, 5) {
        Ok(res) => {
            maybe_invalidate_for_finished_job(&res);
            json!({ "status": 200, "body": res })
        }
        Err(e) => map_job_error(e),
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
        "warning": Value::Null,
        "job": Value::Null,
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

#[cfg(windows)]
fn handle_job(_qs: &str) -> Value {
    json!({ "status": 200, "body": { "ok": true, "running": false, "finished": false, "job_id": null } })
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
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

fn query_param(qs: &str, key: &str) -> String {
    for pair in qs.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if percent_decode(k) == key {
                return percent_decode(v);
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
        ("GET", "/job") => handle_job(qs),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_param_percent_decodes_utf8_and_plus() {
        assert_eq!(query_param("q=g%2B%2B", "q"), "g++");
        assert_eq!(query_param("q=libssl%203+dev", "q"), "libssl 3 dev");
        assert_eq!(query_param("foo=1&q=caf%C3%A9", "q"), "café");
        assert_eq!(query_param("q=100%ZZ%2", "q"), "100%ZZ%2");
        assert_eq!(query_param("q=ok&id=pkg-1-2", "id"), "pkg-1-2");
    }
}
