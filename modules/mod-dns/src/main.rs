//! Standalone FerroHelm external module: `dns`.
//!
//! Inspects `systemd-resolved`, BIND (`named`), Unbound, AdGuard Home, and Pi-hole
//! on Linux (read-only client DNS servers on Windows), and edits `/etc/bind/` and
//! `/etc/unbound/` configs atomically via `ferrohelm-helper` with `named-checkconf`
//! and `unbound-checkconf` validation and rollback.

#[cfg(any(unix, test))]
use ferrohelm_sdk::helper::{ConfigValidator, validate_config_path};
#[cfg(unix)]
use ferrohelm_sdk::helper::{HelperOp, MAX_CONFIG_BYTES};
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(any(unix, test))]
const DNS_CONFIG_DIRS: &[&str] = &["/etc/bind/", "/etc/unbound/"];
#[cfg(unix)]
const MAX_STATUS_BYTES: usize = 16 * 1024;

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
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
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
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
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
fn server_for_path(path: &str) -> Option<&'static str> {
    if path.starts_with("/etc/bind/") {
        Some("bind")
    } else if path.starts_with("/etc/unbound/") {
        Some("unbound")
    } else {
        None
    }
}

#[cfg(any(unix, test))]
fn validate_dns_path(path: &str) -> Result<&'static str, &'static str> {
    validate_config_path(path)?;
    if !DNS_CONFIG_DIRS.iter().any(|d| path.starts_with(d)) {
        return Err("path is outside DNS config allowlist (/etc/bind/, /etc/unbound/)");
    }
    server_for_path(path).ok_or("path does not match any supported DNS server")
}

#[cfg(any(unix, test))]
fn validator_for_server(server: &str) -> Option<ConfigValidator> {
    match server {
        "bind" => Some(ConfigValidator::NamedCheckConf),
        "unbound" => Some(ConfigValidator::UnboundCheckConf),
        _ => None,
    }
}

#[cfg(unix)]
fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n...(truncated)", &s[..end])
}

#[cfg(unix)]
fn find_bin_opt(names: &[&str]) -> Option<String> {
    for name in names {
        for prefix in [
            "/usr/local/sbin",
            "/usr/local/bin",
            "/usr/sbin",
            "/sbin",
            "/usr/bin",
            "/bin",
        ] {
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
fn helper_available() -> bool {
    helper_rpc(HelperOp::Ping, 2).is_ok()
}

#[cfg(unix)]
fn cmd_first_line(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .ok()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            let text = if stdout.trim().is_empty() { stderr } else { stdout };
            text.lines().next().unwrap_or("").trim().to_string()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn cmd_capture(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| truncate_utf8(String::from_utf8_lossy(&o.stdout).trim(), MAX_STATUS_BYTES))
        .unwrap_or_default()
}

#[cfg(unix)]
fn systemd_state(units: &[&str]) -> (String, String, String) {
    for unit in units {
        if let Ok(out) = Command::new("systemctl")
            .args([
                "show",
                "--property=LoadState,ActiveState,SubState",
                unit,
            ])
            .output()
        {
            if !out.status.success() {
                continue;
            }
            let text = String::from_utf8_lossy(&out.stdout);
            let mut load = "";
            let mut active = "";
            let mut sub = "";
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("LoadState=") {
                    load = v;
                } else if let Some(v) = line.strip_prefix("ActiveState=") {
                    active = v;
                } else if let Some(v) = line.strip_prefix("SubState=") {
                    sub = v;
                }
            }
            if load != "not-found" && !active.is_empty() {
                return (unit.to_string(), active.to_string(), sub.to_string());
            }
        }
    }
    (
        units.first().copied().unwrap_or("").to_string(),
        "not-found".to_string(),
        String::new(),
    )
}

#[cfg(unix)]
fn collect_files(exact: &[&str], dirs: &[&str], max_files: usize) -> Vec<Value> {
    let mut paths: Vec<String> = Vec::new();
    for p in exact {
        if let Ok(meta) = std::fs::symlink_metadata(p) {
            if meta.file_type().is_file() {
                paths.push((*p).to_string());
            }
        }
    }
    for dir in dirs {
        if paths.len() >= max_files {
            break;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for item in entries {
            if paths.len() >= max_files {
                break;
            }
            let p = item.path();
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let s = p.to_string_lossy().into_owned();
            if s.ends_with(".bak") || s.ends_with(".ferrohelm.tmp") || s.ends_with(".key") {
                continue;
            }
            if !paths.contains(&s) {
                paths.push(s);
            }
        }
    }
    paths
        .into_iter()
        .map(|p| {
            let size = std::fs::symlink_metadata(&p).map(|m| m.len()).unwrap_or(0);
            json!({
                "path": p,
                "size": size,
            })
        })
        .collect()
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_available();

    let resolved_bin = find_bin_opt(&["resolvectl"]);
    let (resolved_unit, resolved_active, resolved_sub) =
        systemd_state(&["systemd-resolved.service"]);
    let resolved_status = resolved_bin
        .as_deref()
        .map(|b| cmd_capture(b, &["status"]))
        .unwrap_or_default();

    let bind_bin = find_bin_opt(&["named"]);
    let bind_rndc = find_bin_opt(&["rndc"]);
    let bind_check = find_bin_opt(&["named-checkconf"]);
    let (bind_unit, bind_active, bind_sub) = systemd_state(&["named.service", "bind9.service"]);
    let bind_status = bind_rndc
        .as_deref()
        .map(|b| cmd_capture(b, &["status"]))
        .unwrap_or_default();
    let bind_configs = collect_files(
        &[
            "/etc/bind/named.conf",
            "/etc/bind/named.conf.options",
            "/etc/bind/named.conf.local",
        ],
        &["/etc/bind"],
        40,
    );

    let unbound_bin = find_bin_opt(&["unbound"]);
    let unbound_ctl = find_bin_opt(&["unbound-control"]);
    let unbound_check = find_bin_opt(&["unbound-checkconf"]);
    let (unbound_unit, unbound_active, unbound_sub) = systemd_state(&["unbound.service"]);
    let unbound_status = unbound_ctl
        .as_deref()
        .map(|b| cmd_capture(b, &["stats_noreset"]))
        .unwrap_or_default();
    let unbound_configs = collect_files(
        &["/etc/unbound/unbound.conf"],
        &["/etc/unbound", "/etc/unbound/unbound.conf.d"],
        40,
    );

    let adguard_bin = find_bin_opt(&["AdGuardHome"]).or_else(|| {
        let opt_path = "/opt/AdGuardHome/AdGuardHome";
        std::path::Path::new(opt_path)
            .is_file()
            .then(|| opt_path.to_string())
    });
    let (adguard_unit, adguard_active, adguard_sub) =
        systemd_state(&["AdGuardHome.service", "adguardhome.service"]);

    let pihole_bin = find_bin_opt(&["pihole", "pihole-FTL"]);
    let (pihole_unit, pihole_active, pihole_sub) = systemd_state(&["pihole-FTL.service"]);
    let pihole_version = if let Some(b) = find_bin_opt(&["pihole"]) {
        cmd_first_line(&b, &["-v"])
    } else if let Some(b) = find_bin_opt(&["pihole-FTL"]) {
        cmd_first_line(&b, &["--version"])
    } else {
        String::new()
    };
    let pihole_status = find_bin_opt(&["pihole"])
        .as_deref()
        .map(|b| cmd_capture(b, &["status"]))
        .unwrap_or_default();

    let servers = vec![
        json!({
            "id": "systemd-resolved",
            "name": "systemd-resolved",
            "installed": resolved_bin.is_some() || resolved_active != "not-found",
            "binary": resolved_bin.unwrap_or_default(),
            "version": "",
            "service_unit": resolved_unit,
            "active_state": resolved_active,
            "sub_state": resolved_sub,
            "editable": false,
            "can_validate": false,
            "status_output": resolved_status,
            "configs": [],
        }),
        json!({
            "id": "bind",
            "name": "BIND (named)",
            "installed": bind_bin.is_some() || bind_active != "not-found" || !bind_configs.is_empty(),
            "binary": bind_bin.clone().unwrap_or_default(),
            "version": bind_bin.as_deref().map(|b| cmd_first_line(b, &["-v"])).unwrap_or_default(),
            "service_unit": bind_unit,
            "active_state": bind_active,
            "sub_state": bind_sub,
            "editable": true,
            "can_validate": bind_check.is_some(),
            "status_output": bind_status,
            "configs": bind_configs,
        }),
        json!({
            "id": "unbound",
            "name": "Unbound",
            "installed": unbound_bin.is_some() || unbound_active != "not-found" || !unbound_configs.is_empty(),
            "binary": unbound_bin.clone().unwrap_or_default(),
            "version": unbound_bin.as_deref().map(|b| cmd_first_line(b, &["-V"])).unwrap_or_default(),
            "service_unit": unbound_unit,
            "active_state": unbound_active,
            "sub_state": unbound_sub,
            "editable": true,
            "can_validate": unbound_check.is_some(),
            "status_output": unbound_status,
            "configs": unbound_configs,
        }),
        json!({
            "id": "adguard",
            "name": "AdGuard Home",
            "installed": adguard_bin.is_some() || adguard_active != "not-found",
            "binary": adguard_bin.clone().unwrap_or_default(),
            "version": adguard_bin.as_deref().map(|b| cmd_first_line(b, &["--version"])).unwrap_or_default(),
            "service_unit": adguard_unit,
            "active_state": adguard_active,
            "sub_state": adguard_sub,
            "editable": false,
            "can_validate": false,
            "status_output": "",
            "configs": [],
        }),
        json!({
            "id": "pihole",
            "name": "Pi-hole",
            "installed": pihole_bin.is_some() || pihole_active != "not-found",
            "binary": pihole_bin.unwrap_or_default(),
            "version": pihole_version,
            "service_unit": pihole_unit,
            "active_state": pihole_active,
            "sub_state": pihole_sub,
            "editable": false,
            "can_validate": false,
            "status_output": pihole_status,
            "configs": [],
        }),
    ];

    json!({
        "source": "linux-dns",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "servers": servers,
    })
}

#[cfg(unix)]
fn read_config(path: &str) -> Value {
    let server = match validate_dns_path(path) {
        Ok(s) => s,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };

    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            return match helper_rpc(HelperOp::ConfigRead { path: path.to_string() }, 6) {
                Ok(mut v) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("server".into(), json!(server));
                        obj.insert("via_helper".into(), json!(true));
                    }
                    json!({ "status": 200, "body": v })
                }
                Err(he) if he.contains("not configured") || he.contains("unavailable") => {
                    json!({ "status": 503, "body": { "error": he } })
                }
                Err(he) => json!({ "status": 403, "body": { "error": format!("permission denied ({he})") } }),
            };
        }
        Err(e) => return json!({ "status": 404, "body": { "error": format!("cannot stat {path}: {e}") } }),
    };

    if meta.file_type().is_symlink() {
        return json!({ "status": 400, "body": { "error": "refusing to read symlink" } });
    }
    if meta.len() > MAX_CONFIG_BYTES as u64 {
        return json!({ "status": 400, "body": { "error": "config exceeds 1 MiB limit" } });
    }

    match std::fs::read_to_string(path) {
        Ok(content) => json!({
            "status": 200,
            "body": {
                "path": path,
                "server": server,
                "size": content.len(),
                "content": content,
                "via_helper": false,
            }
        }),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            match helper_rpc(HelperOp::ConfigRead { path: path.to_string() }, 6) {
                Ok(mut v) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("server".into(), json!(server));
                        obj.insert("via_helper".into(), json!(true));
                    }
                    json!({ "status": 200, "body": v })
                }
                Err(he) if he.contains("not configured") || he.contains("unavailable") => {
                    json!({ "status": 503, "body": { "error": he } })
                }
                Err(he) => json!({ "status": 403, "body": { "error": format!("permission denied ({he})") } }),
            }
        }
        Err(e) => json!({ "status": 500, "body": { "error": format!("read failed: {e}") } }),
    }
}

#[cfg(unix)]
fn write_config(body: &Value) -> Value {
    let path = body.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();
    let content = match body.get("content").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => return json!({ "status": 400, "body": { "error": "missing 'content' field" } }),
    };
    if content.len() > MAX_CONFIG_BYTES {
        return json!({ "status": 400, "body": { "error": "config exceeds 1 MiB limit" } });
    }

    let server = match validate_dns_path(path) {
        Ok(s) => s,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    if let Some(req_server) = body.get("server").and_then(|v| v.as_str()) {
        let req_server = req_server.trim();
        if !req_server.is_empty() && req_server != server {
            return json!({
                "status": 400,
                "body": { "error": format!("path belongs to '{server}', not '{req_server}'") }
            });
        }
    }

    let validator = validator_for_server(server);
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
fn run_validate(body: &Value) -> Value {
    let server = body.get("server").and_then(|v| v.as_str()).unwrap_or("").trim();
    let path = body.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();

    let (bin_name, default_path) = match server {
        "bind" => ("named-checkconf", "/etc/bind/named.conf"),
        "unbound" => ("unbound-checkconf", "/etc/unbound/unbound.conf"),
        _ => return json!({ "status": 400, "body": { "error": "unsupported DNS server (expected 'bind' or 'unbound')" } }),
    };

    let target = if path.is_empty() { default_path } else { path };
    match validate_dns_path(target) {
        Ok(owner) if owner == server => {}
        Ok(owner) => {
            return json!({
                "status": 400,
                "body": { "error": format!("path belongs to '{owner}', not '{server}'") }
            });
        }
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    }

    let label = format!("{bin_name} {target}");
    let Some(bin) = find_bin_opt(&[bin_name]) else {
        return json!({
            "status": 404,
            "body": { "ok": false, "command": label, "output": format!("{bin_name} not installed") }
        });
    };

    match Command::new(&bin).arg(target).output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = truncate_utf8(format!("{stdout}{stderr}").trim(), MAX_STATUS_BYTES);
            json!({
                "status": 200,
                "body": {
                    "ok": out.status.success(),
                    "exit_code": out.status.code(),
                    "command": label,
                    "output": combined,
                }
            })
        }
        Err(e) => json!({
            "status": 500,
            "body": { "ok": false, "command": label, "output": format!("exec failed: {e}") }
        }),
    }
}

#[cfg(windows)]
fn overview() -> Value {
    let script = "Get-DnsClientServerAddress | Select-Object InterfaceAlias, AddressFamily, ServerAddresses | ConvertTo-Json -Compress";
    let (interfaces, note) = match Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
    {
        Ok(out) if out.status.success() => {
            let raw = String::from_utf8_lossy(&out.stdout);
            let rows = match serde_json::from_str::<Value>(raw.trim()) {
                Ok(Value::Array(arr)) => arr,
                Ok(obj @ Value::Object(_)) => vec![obj],
                _ => Vec::new(),
            };
            let list: Vec<Value> = rows
                .into_iter()
                .filter_map(|v| {
                    let alias = v.get("InterfaceAlias")?.as_str()?.to_string();
                    let fam_num = v.get("AddressFamily").and_then(|x| x.as_i64()).unwrap_or(0);
                    let family = match fam_num {
                        2 => "IPv4",
                        23 => "IPv6",
                        _ => "Other",
                    };
                    let addrs: Vec<String> = v
                        .get("ServerAddresses")
                        .and_then(|x| x.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|item| item.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    if addrs.is_empty() {
                        return None;
                    }
                    Some(json!({
                        "interface": alias,
                        "family": family,
                        "servers": addrs,
                    }))
                })
                .collect();
            (
                list,
                "Read-only Windows DNS client overview via Get-DnsClientServerAddress. BIND/Unbound config management runs on Linux with ferrohelm-helper.".to_string(),
            )
        }
        Ok(out) => (
            Vec::new(),
            format!(
                "Get-DnsClientServerAddress failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ),
        Err(e) => (Vec::new(), format!("PowerShell unavailable: {e}")),
    };

    json!({
        "source": "windows-dns",
        "pid": std::process::id(),
        "helper_available": false,
        "note": note,
        "servers": [],
        "interfaces": interfaces,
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
        ("GET", "/config") => {
            let cfg_path = query_param(_query, "path").unwrap_or_default();
            read_config(&cfg_path)
        }
        #[cfg(unix)]
        ("POST", "/config") => write_config(_body),
        #[cfg(unix)]
        ("POST", "/validate") => run_validate(_body),
        #[cfg(not(unix))]
        ("GET", "/config") | ("POST", "/config") | ("POST", "/validate") => {
            json!({ "status": 501, "body": { "error": "DNS config editing/validation is Linux-only" } })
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
                    "id": "dns",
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
    fn query_parsing_and_decode() {
        assert_eq!(
            query_param("path=%2Fetc%2Fbind%2Fnamed.conf&foo=bar", "path"),
            Some("/etc/bind/named.conf".to_string())
        );
        assert_eq!(query_param("a=1+2", "a"), Some("1 2".to_string()));
        assert_eq!(query_param("a=1", "missing"), None);
    }

    #[test]
    fn dns_config_path_allowlist() {
        assert_eq!(validate_dns_path("/etc/bind/named.conf"), Ok("bind"));
        assert_eq!(validate_dns_path("/etc/bind/named.conf.local"), Ok("bind"));
        assert_eq!(validate_dns_path("/etc/unbound/unbound.conf"), Ok("unbound"));
        assert_eq!(
            validate_dns_path("/etc/unbound/unbound.conf.d/lan.conf"),
            Ok("unbound")
        );

        // Strict refusal of traversal, sensitive files, directories, and other modules' paths
        assert!(validate_dns_path("/etc/shadow").is_err());
        assert!(validate_dns_path("/etc/passwd").is_err());
        assert!(validate_dns_path("/etc/nginx/nginx.conf").is_err());
        assert!(validate_dns_path("/etc/postfix/main.cf").is_err());
        assert!(validate_dns_path("/etc/bind/../shadow").is_err());
        assert!(validate_dns_path("/etc/unbound/../../etc/shadow").is_err());
        assert!(validate_dns_path("/etc/bind/").is_err());
        assert!(validate_dns_path("/etc/unbound/").is_err());
        assert!(validate_dns_path("/etc/bindish/named.conf").is_err());
        assert!(validate_dns_path("relative/named.conf").is_err());
        assert!(validate_dns_path("/etc/bind/bad\0.conf").is_err());
    }

    #[test]
    fn dns_validator_mapping() {
        assert_eq!(validator_for_server("bind"), Some(ConfigValidator::NamedCheckConf));
        assert_eq!(
            validator_for_server("unbound"),
            Some(ConfigValidator::UnboundCheckConf)
        );
        assert_eq!(validator_for_server("nginx"), None);
        assert_eq!(validator_for_server("adguard"), None);
    }
}
