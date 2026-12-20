//! Standalone FerroHelm external module: `power`.
//!
//! Reads CPU scaling governors, allowlisted `sysctl` parameters, watchdog devices,
//! and pending-reboot markers on Linux (active power scheme and last boot time on
//! Windows). Privileged tuning and hostname-confirmed reboot/poweroff go strictly
//! via `ferrohelm-helper`.

#[cfg(any(unix, test))]
use ferrohelm_sdk::helper::{ALLOWED_SYSCTL_KEYS, PowerVerb};
#[cfg(unix)]
use ferrohelm_sdk::helper::{HelperOp, validate_governor, validate_sysctl};
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(any(unix, test))]
fn sysctl_proc_path(key: &str) -> Option<String> {
    if !ALLOWED_SYSCTL_KEYS.contains(&key) {
        return None;
    }
    Some(format!("/proc/sys/{}", key.replace('.', "/")))
}

#[cfg(any(unix, test))]
fn verify_hostname_confirm(actual: &str, provided: &str) -> Result<(), &'static str> {
    let a = actual.trim();
    let p = provided.trim();
    if a.is_empty() {
        return Err("unable to determine host hostname");
    }
    if p.is_empty() {
        return Err("confirm_hostname is required");
    }
    if a != p {
        return Err("confirm_hostname does not match current hostname");
    }
    Ok(())
}

#[cfg(any(unix, test))]
fn parse_power_action(action: &str) -> Result<PowerVerb, &'static str> {
    match action {
        "reboot" => Ok(PowerVerb::Reboot),
        "poweroff" => Ok(PowerVerb::Poweroff),
        _ => Err("unsupported power action (expected 'reboot' or 'poweroff')"),
    }
}

#[cfg(unix)]
fn real_hostname() -> String {
    for path in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
        if let Ok(text) = std::fs::read_to_string(path) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    Command::new("hostname")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[cfg(windows)]
fn real_hostname() -> String {
    if let Ok(h) = std::env::var("COMPUTERNAME") {
        let trimmed = h.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    Command::new("hostname")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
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
fn helper_available() -> bool {
    helper_rpc(HelperOp::Ping, 2).is_ok()
}

#[cfg(unix)]
fn read_governors() -> Value {
    let base = "/sys/devices/system/cpu/cpu0/cpufreq";
    let available: Vec<String> = std::fs::read_to_string(format!("{base}/scaling_available_governors"))
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    let current = std::fs::read_to_string(format!("{base}/scaling_governor"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let mut cpu_count: usize = 0;
    let mut in_use: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/devices/system/cpu") {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name.starts_with("cpu") && name.len() > 3 && name[3..].bytes().all(|b| b.is_ascii_digit()) {
                let p = ent.path().join("cpufreq/scaling_governor");
                if let Ok(val) = std::fs::read_to_string(&p) {
                    cpu_count += 1;
                    let g = val.trim().to_string();
                    if !g.is_empty() && !in_use.contains(&g) {
                        in_use.push(g);
                    }
                }
            }
        }
    }

    let supported = !available.is_empty() || !current.is_empty();
    json!({
        "supported": supported,
        "available": available,
        "current": current,
        "cpu_count": cpu_count,
        "policies_in_use": in_use,
    })
}

#[cfg(unix)]
fn read_sysctls() -> Vec<Value> {
    ALLOWED_SYSCTL_KEYS
        .iter()
        .map(|key| {
            let proc_path = sysctl_proc_path(key).unwrap_or_default();
            match std::fs::read_to_string(&proc_path) {
                Ok(val) => json!({
                    "key": key,
                    "path": proc_path,
                    "value": val.trim(),
                    "readable": true,
                }),
                Err(_) => json!({
                    "key": key,
                    "path": proc_path,
                    "value": "",
                    "readable": false,
                }),
            }
        })
        .collect()
}

#[cfg(unix)]
fn read_watchdogs() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/dev") {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name.starts_with("watchdog") {
                out.push(format!("/dev/{name}"));
            }
        }
    }
    out.sort();
    out
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_available();
    let hostname = real_hostname();
    let reboot_required = std::path::Path::new("/var/run/reboot-required").exists();
    let reboot_packages: Vec<String> = if reboot_required {
        std::fs::read_to_string("/var/run/reboot-required.pkgs")
            .map(|s| {
                s.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .take(50)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let uptime_secs = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());

    json!({
        "source": "linux-power",
        "pid": std::process::id(),
        "hostname": hostname,
        "helper_available": helper_ok,
        "uptime_secs": uptime_secs,
        "governor": read_governors(),
        "sysctl": read_sysctls(),
        "watchdogs": read_watchdogs(),
        "reboot_required": reboot_required,
        "reboot_packages": reboot_packages,
    })
}

#[cfg(unix)]
fn set_governor(body: &Value) -> Value {
    let policy = body.get("policy").and_then(|v| v.as_str()).unwrap_or("").trim();
    if let Err(e) = validate_governor(policy) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    match helper_rpc(
        HelperOp::SetCpuGovernor {
            policy: policy.to_string(),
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

#[cfg(unix)]
fn set_sysctl(body: &Value) -> Value {
    let key = body.get("key").and_then(|v| v.as_str()).unwrap_or("").trim();
    let value = body.get("value").and_then(|v| v.as_str()).unwrap_or("").trim();
    if let Err(e) = validate_sysctl(key, value) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    match helper_rpc(
        HelperOp::SysctlSet {
            key: key.to_string(),
            value: value.to_string(),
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

#[cfg(unix)]
fn power_action(body: &Value) -> Value {
    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();
    let confirm = body
        .get("confirm_hostname")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let verb = match parse_power_action(action) {
        Ok(v) => v,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };

    let actual = real_hostname();
    if let Err(e) = verify_hostname_confirm(&actual, confirm) {
        return json!({ "status": 400, "body": { "error": e } });
    }

    match helper_rpc(HelperOp::PowerAction { action: verb }, 10) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

#[cfg(windows)]
fn overview() -> Value {
    let active_scheme = Command::new("powercfg")
        .args(["/getactivescheme"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let last_boot_time = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToString('o')",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    json!({
        "source": "windows-power",
        "pid": std::process::id(),
        "hostname": real_hostname(),
        "helper_available": false,
        "note": "Read-only Windows power overview via powercfg and Win32_OperatingSystem. CPU governor, sysctl tuning, and guarded power actions run on Linux with ferrohelm-helper.",
        "active_scheme": active_scheme,
        "last_boot_time": last_boot_time,
        "governor": {
            "supported": false,
            "available": [],
            "current": "",
            "cpu_count": 0,
            "policies_in_use": [],
        },
        "sysctl": [],
        "watchdogs": [],
        "reboot_required": false,
        "reboot_packages": [],
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        #[cfg(unix)]
        ("POST", "/governor") => set_governor(_body),
        #[cfg(unix)]
        ("POST", "/sysctl") => set_sysctl(_body),
        #[cfg(unix)]
        ("POST", "/action") => power_action(_body),
        #[cfg(not(unix))]
        ("POST", "/governor") | ("POST", "/sysctl") | ("POST", "/action") => {
            json!({ "status": 501, "body": { "error": "power controls and sysctl tuning are Linux-only" } })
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
                    "id": "power",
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
    fn hostname_confirm_guard() {
        assert_eq!(verify_hostname_confirm("node01", "node01"), Ok(()));
        assert_eq!(verify_hostname_confirm("node01\n", " node01 "), Ok(()));
        assert!(verify_hostname_confirm("node01", "").is_err());
        assert!(verify_hostname_confirm("node01", "node02").is_err());
        assert!(verify_hostname_confirm("node01", "NODE01").is_err());
        assert!(verify_hostname_confirm("", "").is_err());
    }

    #[test]
    fn sysctl_key_conversion() {
        assert_eq!(
            sysctl_proc_path("vm.swappiness"),
            Some("/proc/sys/vm/swappiness".to_string())
        );
        assert_eq!(
            sysctl_proc_path("net.ipv4.tcp_congestion_control"),
            Some("/proc/sys/net/ipv4/tcp_congestion_control".to_string())
        );
        for key in ALLOWED_SYSCTL_KEYS {
            let p = sysctl_proc_path(key).expect("allowlisted key must resolve");
            assert!(p.starts_with("/proc/sys/"));
            assert!(!p["/proc/sys/".len()..].contains('.'));
        }
        assert_eq!(sysctl_proc_path("kernel.core_pattern"), None);
        assert_eq!(sysctl_proc_path("vm.swappiness/../foo"), None);
        assert_eq!(sysctl_proc_path(""), None);
    }

    #[test]
    fn power_action_validation() {
        assert_eq!(parse_power_action("reboot"), Ok(PowerVerb::Reboot));
        assert_eq!(parse_power_action("poweroff"), Ok(PowerVerb::Poweroff));
        assert!(parse_power_action("halt").is_err());
        assert!(parse_power_action("shutdown").is_err());
        assert!(parse_power_action("").is_err());
    }
}
