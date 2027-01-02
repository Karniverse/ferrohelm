//! Standalone FerroHelm external module: `web-proxy`.
//!
//! Manages Nginx, Ferron (KDL v2/v3 & legacy YAML v1), Caddy, and Apache configs
//! with read-only CLI syntax checks (`nginx -t`, `ferron validate`, `ferron doctor`,
//! `caddy validate`, `apache2ctl -t`) and atomic helper-backed writes with rollback.

#[cfg(unix)]
use ferrohelm_sdk::helper::{
    ConfigValidator, HelperOp, MAX_CONFIG_BYTES, ServiceAction, validate_config_path,
};
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
const WEB_CONFIG_DIRS: &[&str] = &["/etc/nginx/", "/etc/ferron/", "/etc/caddy/", "/etc/apache2/"];
#[cfg(unix)]
const WEB_CONFIG_FILES: &[&str] = &["/etc/ferron.kdl", "/etc/ferron.yaml"];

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

#[cfg(unix)]
fn server_for_path(path: &str) -> Option<&'static str> {
    if path.starts_with("/etc/nginx/") {
        Some("nginx")
    } else if path == "/etc/ferron.kdl"
        || path == "/etc/ferron.yaml"
        || path.starts_with("/etc/ferron/")
    {
        Some("ferron")
    } else if path.starts_with("/etc/caddy/") {
        Some("caddy")
    } else if path.starts_with("/etc/apache2/") {
        Some("apache")
    } else {
        None
    }
}

#[cfg(unix)]
fn validate_web_path(path: &str) -> Result<&'static str, &'static str> {
    validate_config_path(path)?;
    if !(WEB_CONFIG_FILES.contains(&path) || WEB_CONFIG_DIRS.iter().any(|d| path.starts_with(d))) {
        return Err("path is outside web-proxy config allowlist");
    }
    server_for_path(path).ok_or("path does not match any supported web server")
}

#[cfg(unix)]
fn validator_for_server(server: &str) -> Option<ConfigValidator> {
    match server {
        "nginx" => Some(ConfigValidator::NginxTest),
        "ferron" => Some(ConfigValidator::FerronValidate),
        "caddy" => Some(ConfigValidator::CaddyValidate),
        "apache" => Some(ConfigValidator::ApacheTest),
        _ => None,
    }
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
fn helper_available() -> bool {
    helper_rpc(HelperOp::Ping, 2).is_ok()
}

#[cfg(unix)]
fn cmd_version(bin: &str, args: &[&str]) -> String {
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
    (units.first().copied().unwrap_or("").to_string(), "not-found".to_string(), "".to_string())
}

#[cfg(unix)]
fn file_format(path: &str) -> &'static str {
    if path.ends_with(".kdl") || path.ends_with(".ferron") {
        "kdl"
    } else if path.ends_with(".yaml") || path.ends_with(".yml") {
        "yaml"
    } else if path.ends_with(".conf") {
        "conf"
    } else if path.ends_with("Caddyfile") || path.ends_with(".caddy") {
        "caddyfile"
    } else {
        "text"
    }
}

#[cfg(unix)]
fn collect_files(exact: &[&str], dirs: &[&str], max_files: usize) -> Vec<Value> {
    let mut paths: Vec<String> = Vec::new();
    for p in exact {
        if std::path::Path::new(p).is_file() {
            paths.push((*p).to_string());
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
            if p.is_file() {
                let s = p.to_string_lossy().into_owned();
                if s.ends_with(".bak") || s.ends_with(".ferrohelm.tmp") {
                    continue;
                }
                if !paths.contains(&s) {
                    paths.push(s);
                }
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
                "format": file_format(&p),
            })
        })
        .collect()
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_available();

    let nginx_bin = find_bin_opt(&["nginx"]);
    let (nginx_unit, nginx_active, nginx_sub) = systemd_state(&["nginx.service"]);
    let nginx_configs = collect_files(
        &["/etc/nginx/nginx.conf"],
        &["/etc/nginx/sites-available", "/etc/nginx/conf.d"],
        40,
    );

    let ferron_bin = find_bin_opt(&["ferron", "ferron3"]);
    let (ferron_unit, ferron_active, ferron_sub) = systemd_state(&["ferron.service"]);
    let ferron_configs = collect_files(
        &["/etc/ferron.kdl", "/etc/ferron/ferron.kdl", "/etc/ferron.yaml"],
        &["/etc/ferron"],
        40,
    );

    let caddy_bin = find_bin_opt(&["caddy"]);
    let (caddy_unit, caddy_active, caddy_sub) = systemd_state(&["caddy.service"]);
    let caddy_configs = collect_files(&["/etc/caddy/Caddyfile"], &["/etc/caddy"], 30);

    let apache_bin = find_bin_opt(&["apache2ctl", "apachectl", "apache2", "httpd"]);
    let (apache_unit, apache_active, apache_sub) =
        systemd_state(&["apache2.service", "httpd.service"]);
    let apache_configs = collect_files(
        &["/etc/apache2/apache2.conf"],
        &["/etc/apache2/sites-available"],
        40,
    );

    let servers = vec![
        json!({
            "id": "nginx",
            "name": "Nginx",
            "installed": nginx_bin.is_some() || !nginx_configs.is_empty(),
            "binary": nginx_bin.clone().unwrap_or_default(),
            "version": nginx_bin.as_deref().map(|b| cmd_version(b, &["-v"])).unwrap_or_default(),
            "service_unit": nginx_unit,
            "active_state": nginx_active,
            "sub_state": nginx_sub,
            "supports_doctor": false,
            "configs": nginx_configs,
        }),
        json!({
            "id": "ferron",
            "name": "Ferron",
            "installed": ferron_bin.is_some() || !ferron_configs.is_empty(),
            "binary": ferron_bin.clone().unwrap_or_default(),
            "version": ferron_bin.as_deref().map(|b| cmd_version(b, &["--version"])).unwrap_or_default(),
            "service_unit": ferron_unit,
            "active_state": ferron_active,
            "sub_state": ferron_sub,
            "supports_doctor": true,
            "notes": "Supports KDL (v2/v3: /etc/ferron.kdl, /etc/ferron/*) and legacy YAML (v1: /etc/ferron.yaml). Runs ferron validate / ferron doctor.",
            "configs": ferron_configs,
        }),
        json!({
            "id": "caddy",
            "name": "Caddy",
            "installed": caddy_bin.is_some() || !caddy_configs.is_empty(),
            "binary": caddy_bin.clone().unwrap_or_default(),
            "version": caddy_bin.as_deref().map(|b| cmd_version(b, &["version"])).unwrap_or_default(),
            "service_unit": caddy_unit,
            "active_state": caddy_active,
            "sub_state": caddy_sub,
            "supports_doctor": false,
            "configs": caddy_configs,
        }),
        json!({
            "id": "apache",
            "name": "Apache",
            "installed": apache_bin.is_some() || !apache_configs.is_empty(),
            "binary": apache_bin.clone().unwrap_or_default(),
            "version": apache_bin.as_deref().map(|b| cmd_version(b, &["-v"])).unwrap_or_default(),
            "service_unit": apache_unit,
            "active_state": apache_active,
            "sub_state": apache_sub,
            "supports_doctor": false,
            "configs": apache_configs,
        }),
    ];

    json!({
        "source": "linux-web-proxy",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "servers": servers,
    })
}

#[cfg(unix)]
fn read_config(path: &str) -> Value {
    let server = match validate_web_path(path) {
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
                "format": file_format(path),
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
    let should_validate = body.get("validate").and_then(|v| v.as_bool()).unwrap_or(true);
    if content.len() > MAX_CONFIG_BYTES {
        return json!({ "status": 400, "body": { "error": "config exceeds 1 MiB limit" } });
    }

    let server = match validate_web_path(path) {
        Ok(s) => s,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    if let Some(req_server) = body.get("server").and_then(|v| v.as_str()) {
        if !req_server.is_empty() && req_server != server {
            return json!({
                "status": 400,
                "body": { "error": format!("path belongs to '{server}', not '{req_server}'") }
            });
        }
    }

    let validator = should_validate.then(|| validator_for_server(server)).flatten();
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

#[cfg(any(unix, test))]
fn validate_kdl_balanced(content: &str) -> Result<(), String> {
    let bytes = content.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut depth = 0i32;
    let mut open_line = 1usize;
    let mut in_str = false;
    let mut in_line_comment = false;
    let mut block_comment = 0i32;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            in_line_comment = false;
            i += 1;
            continue;
        }
        if in_line_comment {
            i += 1;
            continue;
        }
        if block_comment > 0 {
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                block_comment += 1;
                i += 2;
                continue;
            }
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                block_comment -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                if bytes[i + 1] == b'\n' {
                    line += 1;
                }
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            block_comment = 1;
            i += 2;
            continue;
        }
        if b == b'"' {
            in_str = true;
        } else if b == b'{' {
            if depth == 0 {
                open_line = line;
            }
            depth += 1;
        } else if b == b'}' {
            depth -= 1;
            if depth < 0 {
                return Err(format!("KDL syntax error: unexpected '}}' at line {line}"));
            }
        }
        i += 1;
    }
    if in_str {
        return Err("KDL syntax error: unclosed double-quoted string".into());
    }
    if block_comment > 0 {
        return Err("KDL syntax error: unclosed block comment /* ... */".into());
    }
    if depth != 0 {
        return Err(format!("KDL syntax error: unclosed '{{' opened at line {open_line}"));
    }
    Ok(())
}

#[cfg(unix)]
fn run_validate(body: &Value) -> Value {
    let server = body.get("server").and_then(|v| v.as_str()).unwrap_or("").trim();
    let mode = body.get("mode").and_then(|v| v.as_str()).unwrap_or("validate").trim();
    let path = body.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();

    if !path.is_empty() {
        match validate_web_path(path) {
            Ok(owner) if owner == server => {}
            Ok(owner) => {
                return json!({ "status": 400, "body": { "error": format!("path belongs to '{owner}', not '{server}'") } });
            }
            Err(e) => return json!({ "status": 400, "body": { "error": e } }),
        }
    }

    let (bin_candidates, args, label): (&[&str], Vec<String>, String) = match (server, mode) {
        ("nginx", _) => (&["nginx"], vec!["-t".into()], "nginx -t".into()),
        ("ferron", "doctor") => {
            if path.is_empty() {
                return json!({ "status": 400, "body": { "error": "ferron doctor requires a config path" } });
            }
            (&["ferron", "ferron3"], vec!["doctor".into(), "-c".into(), path.into()], format!("ferron doctor -c {path}"))
        }
        ("ferron", _) => {
            if path.is_empty() {
                return json!({ "status": 400, "body": { "error": "ferron validate requires a config path" } });
            }
            (&["ferron", "ferron3"], vec!["validate".into(), "-c".into(), path.into()], format!("ferron validate -c {path}"))
        }
        ("caddy", _) => {
            let p = if path.is_empty() { "/etc/caddy/Caddyfile" } else { path };
            (&["caddy"], vec!["validate".into(), "--config".into(), p.into()], format!("caddy validate --config {p}"))
        }
        ("apache", _) => (&["apache2ctl", "apachectl"], vec!["-t".into()], "apache2ctl -t".into()),
        _ => return json!({ "status": 400, "body": { "error": "unsupported server or mode" } }),
    };

    let Some(bin) = find_bin_opt(bin_candidates) else {
        return json!({
            "status": 404,
            "body": { "ok": false, "command": label, "output": format!("{server} binary not installed") }
        });
    };

    match Command::new(&bin).args(&args).output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{stdout}{stderr}").trim().to_string();
            // Ferron 2.x (e.g. 2.8.1) lacks `validate`/`doctor` subcommands (added in Ferron 3).
            if server == "ferron" && !out.status.success() && combined.contains("unrecognized subcommand") {
                let raw_cfg = std::fs::read_to_string(path)
                    .or_else(|_| {
                        helper_rpc(HelperOp::ConfigRead { path: path.to_string() }, 6)
                            .map(|v| v.get("content").and_then(Value::as_str).unwrap_or("").to_string())
                    });
                return match raw_cfg {
                    Ok(content) => match validate_kdl_balanced(&content) {
                        Ok(()) if mode == "doctor" => json!({
                            "status": 200,
                            "body": {
                                "ok": true,
                                "exit_code": 0,
                                "command": format!("KDL check ({path})"),
                                "output": "Ferron 2.x does not include the 'doctor' subcommand (added in Ferron 3).\nBuilt-in KDL brace/string check passed.",
                            }
                        }),
                        Ok(()) => json!({
                            "status": 200,
                            "body": {
                                "ok": true,
                                "exit_code": 0,
                                "command": format!("KDL check ({path})"),
                                "output": "Ferron 2.x lacks the 'validate' subcommand (added in Ferron 3).\nBuilt-in KDL brace/string/comment check passed.",
                            }
                        }),
                        Err(err) => json!({
                            "status": 200,
                            "body": {
                                "ok": false,
                                "exit_code": 1,
                                "command": format!("KDL check ({path})"),
                                "output": err,
                            }
                        }),
                    },
                    Err(e) => json!({
                        "status": 200,
                        "body": {
                            "ok": false,
                            "exit_code": 1,
                            "command": label,
                            "output": format!("Ferron 2.x lacks '{mode}' and config could not be read: {e}"),
                        }
                    }),
                };
            }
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
        Err(e) => json!({ "status": 500, "body": { "ok": false, "command": label, "output": format!("exec failed: {e}") } }),
    }
}

#[cfg(unix)]
fn reload_server(body: &Value) -> Value {
    let server = body.get("server").and_then(|v| v.as_str()).unwrap_or("").trim();
    let unit = match server {
        "nginx" => "nginx.service",
        "ferron" => "ferron.service",
        "caddy" => "caddy.service",
        "apache" => {
            let (u, _, _) = systemd_state(&["apache2.service", "httpd.service"]);
            if u == "httpd.service" { "httpd.service" } else { "apache2.service" }
        }
        _ => return json!({ "status": 400, "body": { "error": "unsupported server" } }),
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
fn find_win_server(names: &[&str], extra_dirs: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(out) = Command::new("where").arg(name).output() {
            if out.status.success() {
                if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                    let t = line.trim();
                    if !t.is_empty() {
                        return Some(t.to_string());
                    }
                }
            }
        }
        for dir in extra_dirs {
            let p = format!("{dir}\\{name}");
            if std::path::Path::new(&p).is_file() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(windows)]
fn overview() -> Value {
    let entries = [
        ("nginx", "Nginx", &["nginx.exe"][..], &["C:\\nginx"][..], false),
        ("ferron", "Ferron", &["ferron.exe"][..], &["C:\\ferron"][..], true),
        ("caddy", "Caddy", &["caddy.exe"][..], &["C:\\caddy"][..], false),
        ("apache", "Apache", &["httpd.exe"][..], &["C:\\Apache24\\bin"][..], false),
    ];
    let servers: Vec<Value> = entries
        .into_iter()
        .map(|(id, name, bins, dirs, doctor)| {
            let bin = find_win_server(bins, dirs);
            json!({
                "id": id,
                "name": name,
                "installed": bin.is_some(),
                "binary": bin.unwrap_or_default(),
                "version": "",
                "service_unit": id,
                "active_state": "unknown",
                "sub_state": "",
                "supports_doctor": doctor,
                "configs": [],
            })
        })
        .collect();
    json!({
        "source": "windows-web-proxy",
        "pid": std::process::id(),
        "helper_available": false,
        "note": "Config editing with atomic rollback uses the Linux ferrohelm-helper daemon; Windows reports installed binaries.",
        "servers": servers,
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
        #[cfg(unix)]
        ("POST", "/reload") => reload_server(_body),
        #[cfg(not(unix))]
        ("GET", "/config") | ("POST", "/config") | ("POST", "/validate") | ("POST", "/reload") => {
            json!({ "status": 501, "body": { "error": "config editing/validation via helper is Linux-only" } })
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
                    "id": "web-proxy",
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
            query_param("path=%2Fetc%2Fferron.kdl&foo=bar", "path"),
            Some("/etc/ferron.kdl".to_string())
        );
        assert_eq!(query_param("a=1+2", "a"), Some("1 2".to_string()));
        assert_eq!(query_param("a=1", "missing"), None);
    }

    #[cfg(unix)]
    #[test]
    fn web_proxy_path_allowlist() {
        assert_eq!(validate_web_path("/etc/ferron.kdl"), Ok("ferron"));
        assert_eq!(validate_web_path("/etc/ferron.yaml"), Ok("ferron"));
        assert_eq!(validate_web_path("/etc/ferron/site.kdl"), Ok("ferron"));
        assert_eq!(validate_web_path("/etc/nginx/sites-available/app.conf"), Ok("nginx"));
        assert_eq!(validate_web_path("/etc/caddy/Caddyfile"), Ok("caddy"));
        assert_eq!(validate_web_path("/etc/apache2/sites-available/default.conf"), Ok("apache"));

        // Narrower than global helper allowlist: refuse samba/exports/fstab/shadow here
        assert!(validate_web_path("/etc/samba/smb.conf").is_err());
        assert!(validate_web_path("/etc/exports").is_err());
        assert!(validate_web_path("/etc/fstab").is_err());
        assert!(validate_web_path("/etc/shadow").is_err());
        assert!(validate_web_path("/etc/ferron/../shadow").is_err());
    }

    #[test]
    fn kdl_balance_checker() {
        assert!(validate_kdl_balanced("app.example.com {\n  proxy \"http://127.0.0.1:8080\" // }\n}\n").is_ok());
        assert!(validate_kdl_balanced("/* { unclosed */ a { b \"{}\" }\n").is_ok());
        assert!(validate_kdl_balanced("a {\n  proxy \"x\"\n").is_err());
        assert!(validate_kdl_balanced("a { }\n}\n").is_err());
        assert!(validate_kdl_balanced("a { b \"unterminated }\n").is_err());
    }
}
