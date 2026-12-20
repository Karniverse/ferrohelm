//! Standalone FerroHelm external module: `apps`.
//!
//! Provides curated Podman Quadlet + native systemd `.container` templates ONLY
//! (no Docker). Previews render safely in memory; deployments write strictly to
//! `/etc/containers/systemd/<name>.container` via `ferrohelm-helper` with
//! `ConfigValidator::QuadletDryRun` rollback protection.

#[cfg(unix)]
use ferrohelm_sdk::helper::{ConfigValidator, HelperOp, MAX_CONFIG_BYTES, validate_config_path};
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
const SYSTEM_QUADLET_DIR: &str = "/etc/containers/systemd";

struct AppTemplate {
    id: &'static str,
    name: &'static str,
    category: &'static str,
    description: &'static str,
    image: &'static str,
    default_port: u16,
    container_port: u16,
    volumes: &'static [&'static str],
    env: &'static [&'static str],
    extra_lines: &'static [&'static str],
    notes: &'static str,
}

const TEMPLATES: &[AppTemplate] = &[
    AppTemplate {
        id: "ferron",
        name: "Ferron Reverse Proxy",
        category: "Web & Proxy",
        description: "Fast Rust reverse proxy and web server configured via KDL.",
        image: "ghcr.io/ferronweb/ferron:latest",
        default_port: 80,
        container_port: 80,
        volumes: &[
            "/etc/ferron.kdl:/etc/ferron.kdl:ro,Z",
            "ferron-www:/var/www",
        ],
        env: &["FERRON_LOG_LEVEL=info"],
        extra_lines: &["# PublishPort=443:443"],
        notes: "Create /etc/ferron.kdl before starting the systemd unit.",
    },
    AppTemplate {
        id: "caddy",
        name: "Caddy",
        category: "Web & Proxy",
        description: "Modern reverse proxy with automatic HTTPS support.",
        image: "docker.io/library/caddy:2-alpine",
        default_port: 8080,
        container_port: 80,
        volumes: &[
            "caddy-data:/data",
            "caddy-config:/config",
            "/etc/caddy/Caddyfile:/etc/caddy/Caddyfile:ro,Z",
        ],
        env: &["CADDY_ADMIN=off"],
        extra_lines: &["# PublishPort=443:443"],
        notes: "Mount your Caddyfile at /etc/caddy/Caddyfile before enabling.",
    },
    AppTemplate {
        id: "vaultwarden",
        name: "Vaultwarden",
        category: "Security",
        description: "Lightweight Bitwarden-compatible password vault server.",
        image: "ghcr.io/dani-garcia/vaultwarden:latest",
        default_port: 8222,
        container_port: 80,
        volumes: &["vaultwarden-data:/data"],
        env: &[
            "DOMAIN=https://vault.example.com",
            "SIGNUPS_ALLOWED=false",
            "# Replace with a Podman secret (podman secret create vw_admin_token ...) or Argon2 hash",
            "ADMIN_TOKEN=CHANGE_ME_USE_PODMAN_SECRET",
        ],
        extra_lines: &[],
        notes: "Terminate TLS via Ferron or Caddy and disable public signups.",
    },
    AppTemplate {
        id: "adguard-home",
        name: "AdGuard Home",
        category: "Network & DNS",
        description: "Network-wide DNS ad/tracker blocker with web dashboard.",
        image: "docker.io/adguard/adguardhome:latest",
        default_port: 3000,
        container_port: 3000,
        volumes: &[
            "adguard-work:/opt/adguardhome/work",
            "adguard-conf:/opt/adguardhome/conf",
        ],
        env: &["TZ=UTC"],
        extra_lines: &[
            "# Uncomment after initial setup wizard on port 3000:",
            "# PublishPort=53:53/udp",
            "# PublishPort=53:53/tcp",
        ],
        notes: "Disable conflicting local stub listeners before binding port 53.",
    },
    AppTemplate {
        id: "uptime-kuma",
        name: "Uptime Kuma",
        category: "Monitoring",
        description: "Self-hosted service uptime monitor and status page.",
        image: "docker.io/louislam/uptime-kuma:1",
        default_port: 3001,
        container_port: 3001,
        volumes: &["uptime-kuma-data:/app/data"],
        env: &["TZ=UTC"],
        extra_lines: &[],
        notes: "Stores monitoring history in the named Podman volume uptime-kuma-data.",
    },
    AppTemplate {
        id: "postgresql-17",
        name: "PostgreSQL 17",
        category: "Database",
        description: "Relational SQL database server (Alpine build).",
        image: "docker.io/library/postgres:17-alpine",
        default_port: 5432,
        container_port: 5432,
        volumes: &["postgres17-data:/var/lib/postgresql/data"],
        env: &[
            "POSTGRES_USER=app",
            "POSTGRES_DB=app",
            "# Prefer Secret=pg_password,type=env,target=POSTGRES_PASSWORD",
            "POSTGRES_PASSWORD=CHANGE_ME_STRONG_PASSWORD",
        ],
        extra_lines: &[],
        notes: "Bind to localhost or an internal Podman network in production.",
    },
    AppTemplate {
        id: "redis-7",
        name: "Redis 7",
        category: "Database",
        description: "In-memory cache and data structure store with AOF enabled.",
        image: "docker.io/library/redis:7-alpine",
        default_port: 6379,
        container_port: 6379,
        volumes: &["redis7-data:/data"],
        env: &["TZ=UTC"],
        extra_lines: &["Exec=redis-server --appendonly yes"],
        notes: "Add --requirepass or ACL config before exposing beyond localhost.",
    },
    AppTemplate {
        id: "gitea",
        name: "Gitea",
        category: "Developer Tools",
        description: "Self-hosted lightweight Git service with issues and CI.",
        image: "docker.io/gitea/gitea:latest",
        default_port: 3002,
        container_port: 3000,
        volumes: &["gitea-data:/data"],
        env: &[
            "USER_UID=1000",
            "USER_GID=1000",
            "GITEA__security__INSTALL_LOCK=true",
        ],
        extra_lines: &["# PublishPort=2222:22"],
        notes: "Optionally uncomment port 2222 for Git over SSH.",
    },
];

fn validate_quadlet_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 48 {
        return Err("unit name must be 1-48 characters");
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Err("unit name must not start or end with '-'");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("unit name may only contain lowercase letters, digits, and '-' ([a-z0-9-]+)");
    }
    Ok(())
}

fn find_template(id: &str) -> Option<&'static AppTemplate> {
    TEMPLATES.iter().find(|t| t.id == id)
}

fn render_quadlet(template_id: &str, name: &str, port: Option<u16>) -> Result<(String, u16, String), &'static str> {
    validate_quadlet_name(name)?;
    let tpl = find_template(template_id).ok_or("unknown template_id")?;
    let host_port = port.unwrap_or(tpl.default_port);
    if host_port == 0 {
        return Err("port must be between 1 and 65535");
    }

    let mut lines = vec![
        format!("# Generated by FerroHelm Apps (Podman Quadlet)"),
        format!("# Template: {} ({})", tpl.name, tpl.id),
        String::from("[Unit]"),
        format!("Description={} ({})", tpl.name, name),
        String::from("After=network-online.target"),
        String::from("Wants=network-online.target"),
        String::new(),
        String::from("[Container]"),
        format!("Image={}", tpl.image),
        format!("ContainerName={name}"),
        format!("PublishPort={host_port}:{}", tpl.container_port),
        String::from("AutoUpdate=registry"),
    ];

    for vol in tpl.volumes {
        lines.push(format!("Volume={vol}"));
    }
    for env_line in tpl.env {
        if env_line.starts_with('#') {
            lines.push((*env_line).to_string());
        } else {
            lines.push(format!("Environment={env_line}"));
        }
    }
    for extra in tpl.extra_lines {
        lines.push((*extra).to_string());
    }

    lines.extend([
        String::new(),
        String::from("[Service]"),
        String::from("Restart=always"),
        String::from("TimeoutStartSec=900"),
        String::new(),
        String::from("[Install]"),
        String::from("WantedBy=multi-user.target default.target"),
        String::new(),
    ]);

    let filename = format!("{name}.container");
    Ok((filename, host_port, lines.join("\n")))
}

fn templates_json() -> Vec<Value> {
    TEMPLATES
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "category": t.category,
                "description": t.description,
                "image": t.image,
                "default_port": t.default_port,
                "container_port": t.container_port,
                "notes": t.notes,
            })
        })
        .collect()
}

fn preview_quadlet(body: &Value) -> Value {
    let template_id = body.get("template_id").and_then(|v| v.as_str()).unwrap_or("").trim();
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(template_id);
    let port = match body.get("port") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64() {
            Some(p) if (1..=65535).contains(&p) => Some(p as u16),
            _ => return json!({ "status": 400, "body": { "error": "port must be an integer between 1 and 65535" } }),
        },
    };

    match render_quadlet(template_id, name, port) {
        Ok((filename, host_port, content)) => json!({
            "status": 200,
            "body": {
                "template_id": template_id,
                "name": name,
                "port": host_port,
                "filename": filename,
                "target_path": format!("/etc/containers/systemd/{filename}"),
                "content": content,
            }
        }),
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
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
fn find_quadlet_bin() -> Option<String> {
    for exact in ["/usr/libexec/podman/quadlet", "/usr/lib/podman/quadlet"] {
        if std::path::Path::new(exact).is_file() {
            return Some(exact.to_string());
        }
    }
    find_bin_opt(&["quadlet"])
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
fn list_quadlet_dir(dir: &str, scope: &str, out: &mut Vec<Value>, limit: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_quadlet = name.ends_with(".container")
            || name.ends_with(".kube")
            || name.ends_with(".network")
            || name.ends_with(".volume")
            || name.ends_with(".image")
            || name.ends_with(".pod");
        if !is_quadlet {
            continue;
        }
        out.push(json!({
            "scope": scope,
            "name": name,
            "path": path.to_string_lossy(),
            "size": meta.len(),
        }));
    }
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_available();
    let podman_bin = find_bin_opt(&["podman"]);
    let podman_ver = podman_bin
        .as_deref()
        .map(|b| cmd_version(b, &["--version"]))
        .unwrap_or_default();
    let quadlet_bin = find_quadlet_bin();
    let quadlet_ver = quadlet_bin
        .as_deref()
        .map(|b| cmd_version(b, &["--version"]))
        .unwrap_or_default();

    let mut existing = Vec::new();
    list_quadlet_dir(SYSTEM_QUADLET_DIR, "system", &mut existing, 100);
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            let user_dir = format!("{home}/.config/containers/systemd");
            list_quadlet_dir(&user_dir, "user", &mut existing, 100);
        }
    }

    json!({
        "source": "linux-quadlet",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "podman": {
            "installed": podman_bin.is_some(),
            "binary": podman_bin.unwrap_or_default(),
            "version": podman_ver,
        },
        "quadlet": {
            "installed": quadlet_bin.is_some(),
            "binary": quadlet_bin.unwrap_or_default(),
            "version": quadlet_ver,
        },
        "templates": templates_json(),
        "existing_quadlets": existing,
    })
}

#[cfg(unix)]
fn deploy_quadlet(body: &Value) -> Value {
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
    let content = match body.get("content").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => return json!({ "status": 400, "body": { "error": "missing 'content' field" } }),
    };

    if let Err(e) = validate_quadlet_name(name) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    if content.trim().is_empty() || content.contains('\0') {
        return json!({ "status": 400, "body": { "error": "Quadlet content is empty or contains NUL bytes" } });
    }
    if content.len() > MAX_CONFIG_BYTES.min(64 * 1024) {
        return json!({ "status": 400, "body": { "error": "Quadlet unit exceeds 64 KiB limit" } });
    }
    if !content.contains("[Container]") {
        return json!({ "status": 400, "body": { "error": "Quadlet .container unit must include a [Container] section" } });
    }

    let path = format!("{SYSTEM_QUADLET_DIR}/{name}.container");
    if let Err(e) = validate_config_path(&path) {
        return json!({ "status": 400, "body": { "error": e } });
    }

    match helper_rpc(
        HelperOp::ConfigWrite {
            path,
            content: content.to_string(),
            validator: Some(ConfigValidator::QuadletDryRun),
        },
        15,
    ) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 400, "body": { "error": e } }),
    }
}

#[cfg(windows)]
fn find_win_podman() -> Option<String> {
    if let Ok(out) = Command::new("where").arg("podman.exe").output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let t = line.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    let fallback = "C:\\Program Files\\RedHat\\Podman\\podman.exe";
    std::path::Path::new(fallback).is_file().then(|| fallback.to_string())
}

#[cfg(windows)]
fn overview() -> Value {
    let podman_bin = find_win_podman();
    let podman_ver = podman_bin
        .as_deref()
        .and_then(|b| {
            Command::new(b)
                .arg("--version")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string())
        })
        .unwrap_or_default();

    json!({
        "source": "windows-quadlet-preview",
        "pid": std::process::id(),
        "helper_available": false,
        "note": "Template preview works on Windows. Deploying Quadlet units to /etc/containers/systemd/ requires Linux + ferrohelm-helper.",
        "podman": {
            "installed": podman_bin.is_some(),
            "binary": podman_bin.unwrap_or_default(),
            "version": podman_ver,
        },
        "quadlet": {
            "installed": false,
            "binary": "",
            "version": "",
        },
        "templates": templates_json(),
        "existing_quadlets": [],
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        ("POST", "/preview") => preview_quadlet(body),
        #[cfg(unix)]
        ("POST", "/deploy") => deploy_quadlet(body),
        #[cfg(not(unix))]
        ("POST", "/deploy") => json!({
            "status": 501,
            "body": { "error": "deploying Quadlet units to /etc/containers/systemd/ is Linux-only" }
        }),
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
                    "id": "apps",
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
    fn unit_name_validation_is_strict() {
        assert!(validate_quadlet_name("ferron").is_ok());
        assert!(validate_quadlet_name("my-vault-1").is_ok());
        assert!(validate_quadlet_name("a").is_ok());

        assert!(validate_quadlet_name("").is_err());
        assert!(validate_quadlet_name("MyApp").is_err());
        assert!(validate_quadlet_name("app_1").is_err());
        assert!(validate_quadlet_name("-lead").is_err());
        assert!(validate_quadlet_name("trail-").is_err());
        assert!(validate_quadlet_name("../escape").is_err());
        assert!(validate_quadlet_name("foo/bar").is_err());
        assert!(validate_quadlet_name("app.container").is_err());
        assert!(validate_quadlet_name("a;id").is_err());
        assert!(validate_quadlet_name(&"a".repeat(49)).is_err());
    }

    #[test]
    fn all_templates_render_valid_quadlet_units() {
        assert_eq!(TEMPLATES.len(), 8);
        for tpl in TEMPLATES {
            let (filename, port, content) = render_quadlet(tpl.id, tpl.id, None).unwrap();
            assert_eq!(filename, format!("{}.container", tpl.id));
            assert_eq!(port, tpl.default_port);
            assert!(content.contains("[Unit]"));
            assert!(content.contains("[Container]"));
            assert!(content.contains("[Service]"));
            assert!(content.contains("[Install]"));
            assert!(content.contains(&format!("Image={}", tpl.image)));
            assert!(content.contains(&format!("PublishPort={}:{}", tpl.default_port, tpl.container_port)));
            assert!(!content.to_ascii_lowercase().contains("docker compose"));
            assert!(!content.to_ascii_lowercase().contains("docker.sock"));
        }

        let (filename, port, custom) = render_quadlet("caddy", "edge-proxy", Some(8443)).unwrap();
        assert_eq!(filename, "edge-proxy.container");
        assert_eq!(port, 8443);
        assert!(custom.contains("ContainerName=edge-proxy"));
        assert!(custom.contains("PublishPort=8443:80"));
        assert!(render_quadlet("nonexistent", "app", None).is_err());
        assert!(render_quadlet("caddy", "Bad_Name", None).is_err());
        assert!(render_quadlet("caddy", "edge", Some(0)).is_err());
    }
}
