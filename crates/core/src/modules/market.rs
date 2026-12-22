//! Built-in module catalog, signed installer, trusted keys & external module proxy.

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Path, Query, State};
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use ferrohelm_sdk::verify::RegistryIndex;
use serde::{Deserialize, Serialize};
use std::process::Command;

#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

const MAX_BUNDLE_BYTES: usize = 32 * 1024 * 1024;

fn validate_https_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://")
        || trimmed.len() > 1024
        || trimmed.contains(['\r', '\n', '\0', ' '])
    {
        return Err("registry/bundle URL must be a valid https:// URL".into());
    }
    let host_part = trimmed["https://".len()..]
        .split(&['/', '?', '#', ':'][..])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host_part.is_empty()
        || host_part == "localhost"
        || host_part.starts_with("127.")
        || host_part.starts_with("169.254.")
        || host_part.starts_with('[')
    {
        return Err("registry/bundle URL host is blocked for SSRF safety".into());
    }
    Ok(trimmed.to_string())
}

fn fetch_https_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let clean = validate_https_url(url)?;
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsSL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-time",
        "20",
        "--max-filesize",
        &max_bytes.to_string(),
        &clean,
    ]);
    let out = cmd
        .output()
        .map_err(|e| format!("curl unavailable for HTTPS fetch: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "download failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if out.stdout.len() > max_bytes {
        return Err("downloaded payload exceeds size limit".into());
    }
    Ok(out.stdout)
}

#[derive(Serialize)]
struct BuiltinStatus {
    id: &'static str,
    name: &'static str,
    version: &'static str,
    enabled: bool,
    description: &'static str,
}

#[derive(Serialize)]
struct CatalogItem {
    id: &'static str,
    category: &'static str,
    os: &'static [&'static str],
    capabilities: &'static [&'static str],
    description: &'static str,
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

async fn market_index(State(state): State<AppState>) -> Json<serde_json::Value> {
    let ver = env!("CARGO_PKG_VERSION");
    let builtin = vec![
        BuiltinStatus { id: "auth", name: "Security & Auth", version: ver, enabled: cfg!(feature = "mod-auth"), description: "Argon2id login, HttpOnly sessions, CSRF guard, and audit log." },
        BuiltinStatus { id: "vitals", name: "System Vitals", version: ver, enabled: cfg!(feature = "mod-vitals"), description: "Live SSE telemetry (CPU, RAM, swap, disks, net, thermals); zero polling when idle." },
        BuiltinStatus { id: "processes", name: "Processes", version: ver, enabled: cfg!(feature = "mod-processes"), description: "Searchable, sortable process inspector and safe signal/kill." },
        BuiltinStatus { id: "files", name: "File Manager", version: ver, enabled: cfg!(feature = "mod-files"), description: "Root-jailed browser, editor with .bak backups, upload/download, and mkdir/delete." },
        BuiltinStatus { id: "terminal", name: "PTY Terminal", version: ver, enabled: cfg!(feature = "mod-terminal"), description: "Multi-tab WebSocket PTY (POSIX & Windows ConPTY) with lazy-loaded xterm.js." },
        BuiltinStatus { id: "logs", name: "System Logs", version: ver, enabled: cfg!(feature = "mod-logs"), description: "journald / Windows Event Log tail with unit filtering and audit fallback." },
        BuiltinStatus { id: "market", name: "Modules", version: ver, enabled: cfg!(feature = "mod-market"), description: "Built-in module status, Ed25519 key trust, signed bundle installer, and lifecycle control." },
    ];

    let catalog = vec![
        CatalogItem { id: "services", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["ipc_dbus", "sys_privileged"], description: "systemd units & timers or Windows SCM services (available in modules/mod-services)." },
        CatalogItem { id: "storage", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged", "fs_write"], description: "Disks, mounts/fstab/autofs, LVM/Btrfs/ZFS, SMART, RAID." },
        CatalogItem { id: "network", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "NICs, IP/DNS/routes (ip -j), Wi-Fi, Wake-on-LAN." },
        CatalogItem { id: "firewall", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "nftables / ufw / fail2ban or Windows Firewall." },
        CatalogItem { id: "users", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "Users, groups, SSH keys, sudoers." },
        CatalogItem { id: "packages", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["package_manage"], description: "apt / dnf / pacman / apk or winget / Windows Update." },
        CatalogItem { id: "scheduler", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "cron / systemd timers or Windows Task Scheduler." },
        CatalogItem { id: "power", category: "Core OS Admin", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "Reboot, watchdog, CPU governor, sysctl tuning." },
        CatalogItem { id: "web-proxy", category: "Server Stack", os: &["linux", "windows"], capabilities: &["fs_write", "sys_privileged"], description: "Nginx / Ferron (KDL/YAML) / Caddy / Apache configs, validate & doctor checks, atomic helper rollback." },
        CatalogItem { id: "containers", category: "Server Stack", os: &["linux", "windows"], capabilities: &["container_socket"], description: "Podman / Docker via native socket API." },
        CatalogItem { id: "vms", category: "Server Stack", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "KVM / libvirt or Hyper-V." },
        CatalogItem { id: "shares", category: "Server Stack", os: &["linux", "windows"], capabilities: &["fs_write", "sys_privileged"], description: "Samba (smb.conf w/ testparm rollback) / NFS (/etc/exports) or Windows SMB shares." },
        CatalogItem { id: "databases", category: "Server Stack", os: &["linux", "windows"], capabilities: &["net_outbound", "fs_read"], description: "SQLite / PostgreSQL / MySQL / Redis browser & backups." },
        CatalogItem { id: "dns", category: "Server Stack", os: &["linux"], capabilities: &["fs_read", "fs_write", "sys_privileged"], description: "BIND / Unbound / AdGuard / Pi-hole / systemd-resolved with rollback validators." },
        CatalogItem { id: "mail", category: "Server Stack", os: &["linux"], capabilities: &["fs_read", "fs_write", "sys_privileged"], description: "Postfix / Dovecot status, queue viewer, and allowlisted queue controls." },
        CatalogItem { id: "backups", category: "Server Stack", os: &["linux", "windows"], capabilities: &["net_outbound"], description: "rclone / restic / borg detection, backup timers, and safe remote checks (never reads secrets)." },
        CatalogItem { id: "apps", category: "Server Stack", os: &["linux"], capabilities: &["container_socket", "fs_write", "sys_privileged"], description: "Podman Quadlet & native systemd template gallery (no Docker required)." },
        CatalogItem { id: "metrics-history", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_metrics", "fs_write"], description: "Fixed-size <64 KB binary ring-buffer storage for 24h / 7d / 30d graphs." },
        CatalogItem { id: "alerts", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_metrics", "net_outbound"], description: "Threshold alerts -> Webhook, Telegram, Discord, ntfy (cooldown deduped)." },
        CatalogItem { id: "tunnels", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_privileged", "net_outbound"], description: "WireGuard (keys redacted), Tailscale, Cloudflare & SSH tunnels." },
        CatalogItem { id: "scripts", category: "Ops & Alerts", os: &["linux", "windows"], capabilities: &["sys_privileged"], description: "Allowlisted Ed25519-verified one-click runbooks (never arbitrary shells)." },
    ];

    Json(serde_json::json!({
        "builtin": builtin,
        "installed": state.modules.list_installed(),
        "trusted_keys": state.modules.all_trusted_keys(),
        "catalog": catalog,
        "module_categories": state.settings_snapshot().module_categories,
        "sidebar_categories": crate::modules::settings::VALID_CATEGORIES,
        "registry_note": "Upload a signed .tar.gz bundle (built with fh-sign pack) below. Every bundle is SHA-256 + Ed25519 verified against trusted public keys before extraction. Modules spawn on demand and auto-exit when idle (0 MB RSS)."
    }))
}

async fn list_installed(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "modules": state.modules.list_installed() }))
}

#[derive(Deserialize)]
struct InstallQuery {
    sha256: String,
    sig: String,
    category: Option<String>,
}

async fn install_bundle(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<InstallQuery>,
    body: Bytes,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let requested_cat = q.category.as_deref().map(str::trim).unwrap_or("").to_string();
    if !requested_cat.is_empty() && !crate::modules::settings::is_valid_category(&requested_cat) {
        return json_err(StatusCode::BAD_REQUEST, "invalid category override");
    }

    let mgr = state.modules.clone();
    let res = tokio::task::spawn_blocking(move || mgr.install_bundle(&body, &q.sha256, &q.sig))
        .await
        .map_err(|e| format!("install task failed: {e}"))
        .and_then(|r| r);

    match res {
        Ok(manifest) => {
            if !requested_cat.is_empty() {
                let mut s = state.settings_snapshot();
                s.module_categories.insert(manifest.id.clone(), requested_cat);
                if s.save(&state.config.data_dir).is_ok() {
                    state.apply_live_settings(&s);
                }
            }
            state.record_audit(
                &actor,
                "market.install",
                format!("Installed {} v{}", manifest.id, manifest.version),
            );
            Json(serde_json::json!({ "ok": true, "manifest": manifest })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

async fn stop_module(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let mgr = state.modules.clone();
    let id_c = id.clone();
    let stopped = tokio::task::spawn_blocking(move || mgr.stop(&id_c))
        .await
        .unwrap_or(false);
    if stopped {
        state.record_audit(&actor, "market.stop", format!("Stopped module {id}"));
    }
    Json(serde_json::json!({ "ok": true, "stopped": stopped })).into_response()
}

async fn uninstall_module(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let mgr = state.modules.clone();
    let id_c = id.clone();
    let res = tokio::task::spawn_blocking(move || mgr.uninstall(&id_c))
        .await
        .map_err(|e| format!("uninstall task error: {e}"))
        .and_then(|r| r);
    match res {
        Ok(()) => {
            state.record_audit(&actor, "market.uninstall", format!("Removed module {id}"));
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct KeyPayload {
    public_key_hex: String,
}

async fn get_keys(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "keys": state.modules.all_trusted_keys() }))
}

async fn add_key(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<KeyPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    match state.modules.add_trusted_key(&body.public_key_hex) {
        Ok(()) => {
            let prefix: String = body.public_key_hex.trim().chars().take(12).collect();
            state.record_audit(&actor, "market.key_add", format!("Trusted Ed25519 key {prefix}..."));
            Json(serde_json::json!({ "ok": true, "keys": state.modules.all_trusted_keys() })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

async fn delete_key(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<KeyPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    match state.modules.remove_trusted_key(&body.public_key_hex) {
        Ok(()) => {
            let prefix: String = body.public_key_hex.trim().chars().take(12).collect();
            state.record_audit(&actor, "market.key_remove", format!("Removed Ed25519 key {prefix}..."));
            Json(serde_json::json!({ "ok": true, "keys": state.modules.all_trusted_keys() })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

async fn proxy_module(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Path((id, subpath)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    body: Bytes,
) -> Response {
    let is_mutating = !matches!(method, Method::GET | Method::HEAD);
    #[cfg(feature = "mod-auth")]
    if is_mutating {
        let min_role = if id == "packages" { Role::Admin } else { Role::Operator };
        if let Err(r) = require_min_role(&session, min_role) {
            return r;
        }
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let query = uri.query().unwrap_or("").to_string();
    let body_json: serde_json::Value = if body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null)
    };
    let clean_path = format!("/{}", subpath.trim_start_matches('/'));
    let mgr = state.modules.clone();
    let method_str = method.to_string();
    let id_log = id.clone();
    let path_log = clean_path.clone();
    let res = tokio::task::spawn_blocking(move || {
        mgr.invoke_http(&id, method_str, clean_path, query, body_json)
    })
    .await
    .map_err(|e| format!("module proxy error: {e}"))
    .and_then(|r| r);

    match res {
        Ok(val) => {
            let code = val
                .get("status")
                .and_then(|v| v.as_u64())
                .and_then(|c| StatusCode::from_u16(c as u16).ok())
                .unwrap_or(StatusCode::OK);
            if is_mutating && id_log == "packages" && code.is_success() {
                state.record_audit(&actor, format!("packages.{}", path_log.trim_start_matches('/')), "Executed via ferrohelm-helper");
            }
            let payload = val.get("body").cloned().unwrap_or(val);
            (code, Json(payload)).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e),
    }
}

pub async fn serve_module_ui(
    State(state): State<AppState>,
    Path((id, asset)): Path<(String, String)>,
) -> Response {
    match state.modules.read_ui_asset(&id, &asset) {
        Ok((bytes, mime)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => json_err(StatusCode::NOT_FOUND, e),
    }
}

async fn fetch_registry(State(state): State<AppState>) -> Response {
    let reg_url = state.settings_snapshot().registry_url;
    if reg_url.trim().is_empty() {
        return json_err(
            StatusCode::BAD_REQUEST,
            "Configure an HTTPS Registry URL in Settings first.",
        );
    }
    let res = tokio::task::spawn_blocking(move || {
        let bytes = fetch_https_bytes(&reg_url, 1024 * 1024)?;
        serde_json::from_slice::<RegistryIndex>(&bytes)
            .map_err(|e| format!("invalid registry index.json: {e}"))
    })
    .await
    .map_err(|e| format!("registry task failed: {e}"))
    .and_then(|r| r);

    match res {
        Ok(idx) => {
            let os = crate::modules::runner::current_os();
            let arch = crate::modules::runner::current_arch();
            let compatible: Vec<_> = idx
                .modules
                .into_iter()
                .filter(|m| m.os == os && m.arch == arch)
                .collect();
            Json(serde_json::json!({
                "schema_version": idx.schema_version,
                "modules": compatible,
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct RemoteInstallPayload {
    url: String,
    sha256: String,
    signature: String,
    category: Option<String>,
}

#[derive(Deserialize)]
struct SetCategoryPayload {
    id: String,
    category: String,
}

async fn set_module_category(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<SetCategoryPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let id = body.id.trim();
    if !crate::modules::runner::is_valid_id(id) {
        return json_err(StatusCode::BAD_REQUEST, "invalid module id");
    }
    let cat = body.category.trim();
    if !cat.is_empty() && !crate::modules::settings::is_valid_category(cat) {
        return json_err(StatusCode::BAD_REQUEST, "invalid sidebar category");
    }
    let mut s = state.settings_snapshot();
    if cat.is_empty() {
        s.module_categories.remove(id);
    } else {
        s.module_categories.insert(id.to_string(), cat.to_string());
    }
    if let Err(e) = s.save(&state.config.data_dir) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("failed to save settings: {e}"));
    }
    state.apply_live_settings(&s);
    state.record_audit(
        &actor,
        "market.category",
        format!("Set category for '{id}' -> '{}'", if cat.is_empty() { "default" } else { cat }),
    );
    Json(serde_json::json!({ "ok": true, "module_categories": s.module_categories })).into_response()
}

async fn install_remote(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<RemoteInstallPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let requested_cat = body.category.as_deref().map(str::trim).unwrap_or("").to_string();
    if !requested_cat.is_empty() && !crate::modules::settings::is_valid_category(&requested_cat) {
        return json_err(StatusCode::BAD_REQUEST, "invalid category override");
    }

    let mgr = state.modules.clone();
    let res = tokio::task::spawn_blocking(move || {
        let bytes = fetch_https_bytes(&body.url, MAX_BUNDLE_BYTES)?;
        mgr.install_bundle(&bytes, &body.sha256, &body.signature)
    })
    .await
    .map_err(|e| format!("remote install task failed: {e}"))
    .and_then(|r| r);

    match res {
        Ok(manifest) => {
            if !requested_cat.is_empty() {
                let mut s = state.settings_snapshot();
                s.module_categories.insert(manifest.id.clone(), requested_cat);
                if s.save(&state.config.data_dir).is_ok() {
                    state.apply_live_settings(&s);
                }
            }
            state.record_audit(
                &actor,
                "market.install_remote",
                format!("Installed {} v{} from registry", manifest.id, manifest.version),
            );
            Json(serde_json::json!({ "ok": true, "manifest": manifest })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/market", get(market_index))
        .route("/market/registry", get(fetch_registry))
        .route("/market/install-remote", post(install_remote))
        .route("/market/category", post(set_module_category))
        .route("/modules/installed", get(list_installed))
        .route(
            "/market/install",
            post(install_bundle).layer(DefaultBodyLimit::max(MAX_BUNDLE_BYTES)),
        )
        .route("/market/stop/{id}", post(stop_module))
        .route("/market/uninstall/{id}", post(uninstall_module))
        .route("/market/keys", get(get_keys).post(add_key).delete(delete_key))
        .route("/m/{id}/{*subpath}", any(proxy_module))
}
