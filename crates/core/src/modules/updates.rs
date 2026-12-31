//! Built-in FerroHelm self-update checker, release history viewer, scheduler & updater.
//!
//! Fetches release metadata from GitHub Releases (`Karniverse/ferrohelm`) using `curl`,
//! caches state in `<data_dir>/update_state.json` (mode `0600` on Unix), runs an optional
//! scheduled background checker, and triggers safe verified updates via `ferrohelm-helper`
//! (`HelperOp::SelfUpdate { tag }`).

use crate::state::{AppState, unix_ms};
use axum::Json;
use axum::Router;
#[cfg(feature = "mod-auth")]
use axum::extract::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use ferrohelm_sdk::helper::{HelperOp, validate_release_tag};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

const RELEASES_API: &str = "https://api.github.com/repos/Karniverse/ferrohelm/releases?per_page=25";
const INSTALL_CMD_PREFIX: &str =
    "curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh -s -- --version";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: String,
    pub prerelease: bool,
    pub draft: bool,
    pub published_at: String,
    pub body: String,
    pub html_url: String,
    pub target_commitish: String,
    pub asset_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateState {
    pub last_checked_ms: u64,
    pub latest_tag: String,
    pub latest_name: String,
    pub latest_published_at: String,
    pub installed_tag: String,
    pub installed_published_at: String,
    pub update_available: bool,
    pub releases: Vec<ReleaseInfo>,
    pub last_error: Option<String>,
    pub last_apply_message: Option<String>,
}

fn state_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("update_state.json")
}

pub fn load_state(data_dir: &Path) -> UpdateState {
    std::fs::read_to_string(state_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_state(data_dir: &Path, st: &UpdateState) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("mkdir: {e}"))?;
    let path = state_path(data_dir);
    let tmp = data_dir.join(format!("update_state.json.tmp.{}", std::process::id()));
    let json = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| format!("write tmp: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename: {e}")
    })
}

fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let clean = tag.trim().trim_start_matches('v');
    let base = clean.split('-').next()?;
    let mut parts = base.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

fn compute_update_available(
    current_ver: &str,
    channel: &str,
    installed_published_at: &str,
    releases: &[ReleaseInfo],
) -> (Option<ReleaseInfo>, bool) {
    let candidate = if channel == "stable" {
        releases.iter().find(|r| !r.draft && !r.prerelease && r.tag != "beta")
    } else {
        releases.iter().find(|r| !r.draft && (r.tag == "beta" || !r.prerelease))
            .or_else(|| releases.iter().find(|r| !r.draft))
    };
    let Some(latest) = candidate.cloned() else {
        return (None, false);
    };
    if let (Some(cur), Some(lat)) = (parse_semver(current_ver), parse_semver(&latest.tag)) {
        return (Some(latest), lat > cur);
    }
    if latest.tag == "beta" {
        let avail = !installed_published_at.is_empty()
            && !latest.published_at.is_empty()
            && latest.published_at > installed_published_at.to_string();
        return (Some(latest), avail);
    }
    let avail = latest.tag.trim_start_matches('v') != current_ver.trim_start_matches('v');
    (Some(latest), avail)
}

fn fetch_releases() -> Result<Vec<ReleaseInfo>, String> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            "--max-filesize",
            "2097152",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: FerroHelm-Updater",
            RELEASES_API,
        ])
        .output()
        .map_err(|e| format!("curl unavailable: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "GitHub API request failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let raw: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("invalid GitHub releases JSON: {e}"))?;
    let Some(arr) = raw.as_array() else {
        return Err("unexpected GitHub releases response".into());
    };
    let mut list = Vec::new();
    for item in arr {
        let tag = item.get("tag_name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if tag.is_empty() || tag.starts_with("modules-") {
            continue;
        }
        let body_raw = item.get("body").and_then(|v| v.as_str()).unwrap_or("");
        let body: String = body_raw.chars().take(6000).collect();
        let asset_count = item
            .get("assets")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        list.push(ReleaseInfo {
            tag,
            name: item.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            prerelease: item.get("prerelease").and_then(|v| v.as_bool()).unwrap_or(false),
            draft: item.get("draft").and_then(|v| v.as_bool()).unwrap_or(false),
            published_at: item.get("published_at").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            body,
            html_url: item.get("html_url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            target_commitish: item
                .get("target_commitish")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .chars()
                .take(12)
                .collect(),
            asset_count,
        });
    }
    Ok(list)
}

pub fn perform_check(data_dir: &Path, channel: &str) -> UpdateState {
    let mut st = load_state(data_dir);
    st.last_checked_ms = unix_ms();
    match fetch_releases() {
        Ok(releases) => {
            let (latest, avail) = compute_update_available(
                env!("CARGO_PKG_VERSION"),
                channel,
                &st.installed_published_at,
                &releases,
            );
            if let Some(lat) = latest {
                st.latest_tag = lat.tag;
                st.latest_name = lat.name;
                st.latest_published_at = lat.published_at;
                st.update_available = avail;
            } else {
                st.update_available = false;
            }
            st.releases = releases;
            st.last_error = None;
        }
        Err(e) => {
            st.last_error = Some(e);
        }
    }
    let _ = save_state(data_dir, &st);
    st
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

fn build_status_payload(state: &AppState, st: UpdateState) -> serde_json::Value {
    let s = state.settings_snapshot();
    let helper_available = if cfg!(unix) {
        crate::helper_client::probe_status(&state.config.helper_socket).available
    } else {
        false
    };
    let recommended_tag = if !st.latest_tag.is_empty() {
        st.latest_tag.clone()
    } else if s.update_channel == "stable" {
        "auto".into()
    } else {
        "beta".into()
    };
    serde_json::json!({
        "current_version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "helper_available": helper_available,
        "can_auto_apply": cfg!(unix) && helper_available,
        "settings": {
            "update_check_enabled": s.update_check_enabled,
            "update_channel": s.update_channel,
            "update_check_interval_hours": s.update_check_interval_hours,
            "update_auto_apply": s.update_auto_apply,
            "update_notify_banner": s.update_notify_banner,
        },
        "state": st,
        "manual_command": format!("{INSTALL_CMD_PREFIX} {recommended_tag}"),
    })
}

async fn get_status(State(state): State<AppState>) -> Response {
    let data_dir = state.config.data_dir.clone();
    let st = tokio::task::spawn_blocking(move || load_state(&data_dir))
        .await
        .unwrap_or_default();
    let payload = tokio::task::spawn_blocking({
        let s = state.clone();
        move || build_status_payload(&s, st)
    })
    .await
    .unwrap_or_else(|_| serde_json::json!({ "error": "status error" }));
    Json(payload).into_response()
}

async fn check_now(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    let data_dir = state.config.data_dir.clone();
    let channel = state.settings_snapshot().update_channel;
    let st = tokio::task::spawn_blocking(move || perform_check(&data_dir, &channel))
        .await
        .unwrap_or_default();
    let payload = tokio::task::spawn_blocking({
        let s = state.clone();
        move || build_status_payload(&s, st)
    })
    .await
    .unwrap_or_else(|_| serde_json::json!({ "error": "status error" }));
    Json(payload).into_response()
}

#[derive(Deserialize)]
struct UpdateSettingsPayload {
    update_check_enabled: bool,
    update_channel: String,
    update_check_interval_hours: u64,
    update_auto_apply: bool,
    update_notify_banner: bool,
}

async fn save_update_settings(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<UpdateSettingsPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    {
        if session.via_token {
            return json_err(
                StatusCode::FORBIDDEN,
                "Update settings require an interactive admin session",
            );
        }
        if let Err(r) = require_min_role(&session, Role::Admin) {
            return r;
        }
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    if !matches!(body.update_channel.as_str(), "stable" | "beta") {
        return json_err(StatusCode::BAD_REQUEST, "update_channel must be 'stable' or 'beta'");
    }
    if !matches!(body.update_check_interval_hours, 0 | 1 | 6 | 12 | 24 | 168) {
        return json_err(StatusCode::BAD_REQUEST, "interval must be 0, 1, 6, 12, 24, or 168 hours");
    }
    let mut s = state.settings_snapshot();
    s.update_check_enabled = body.update_check_enabled;
    s.update_channel = body.update_channel;
    s.update_check_interval_hours = body.update_check_interval_hours;
    s.update_auto_apply = body.update_auto_apply;
    s.update_notify_banner = body.update_notify_banner;
    if let Err(e) = s.save(&state.config.data_dir) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("failed saving settings: {e}"));
    }
    state.apply_live_settings(&s);
    state.record_audit(
        &actor,
        "updates.settings",
        format!(
            "channel={} interval={}h auto_apply={} notify={}",
            s.update_channel,
            s.update_check_interval_hours,
            s.update_auto_apply,
            s.update_notify_banner
        ),
    );
    let st = load_state(&state.config.data_dir);
    Json(build_status_payload(&state, st)).into_response()
}

#[derive(Deserialize)]
struct ApplyPayload {
    tag: String,
}

async fn apply_update(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<ApplyPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    {
        if session.via_token {
            return json_err(
                StatusCode::FORBIDDEN,
                "Applying a self-update requires an interactive admin session",
            );
        }
        if let Err(r) = require_min_role(&session, Role::Admin) {
            return r;
        }
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let tag = body.tag.trim().to_string();
    if let Err(msg) = validate_release_tag(&tag) {
        return json_err(StatusCode::BAD_REQUEST, msg);
    }
    if !cfg!(unix) {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "One-click self-update is currently Linux-only; download the Windows zip from GitHub Releases.",
        );
    }
    let sock = state.config.helper_socket.clone();
    let tag_c = tag.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::helper_client::call_helper(&sock, &HelperOp::SelfUpdate { tag: tag_c })
    })
    .await
    .map_err(|e| format!("updater task failed: {e}"))
    .and_then(|r| r);

    match res {
        Ok(val) => {
            let mut st = load_state(&state.config.data_dir);
            st.installed_tag = tag.clone();
            if let Some(rel) = st.releases.iter().find(|r| r.tag == tag) {
                st.installed_published_at = rel.published_at.clone();
            }
            st.update_available = false;
            st.last_apply_message = Some(format!("Update to '{tag}' started via ferrohelm-helper."));
            let _ = save_state(&state.config.data_dir, &st);
            state.record_audit(&actor, "updates.apply", format!("Triggered self-update to {tag}"));
            Json(serde_json::json!({
                "ok": true,
                "tag": tag,
                "message": format!("Update to '{tag}' started. FerroHelm will restart briefly — reload in ~10 seconds."),
                "detail": val,
            }))
            .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, format!("Helper self-update failed: {e}")),
    }
}

/// Optional low-overhead background update checker (sleeps for full interval hours; 0 CPU at idle).
pub fn spawn_update_checker(state: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            let s = state.settings_snapshot();
            if !s.update_check_enabled || s.update_check_interval_hours == 0 {
                tokio::time::sleep(Duration::from_secs(300)).await;
                continue;
            }
            let data_dir = state.config.data_dir.clone();
            let channel = s.update_channel.clone();
            let auto_apply = s.update_auto_apply;
            let sock = state.config.helper_socket.clone();
            let interval_ms = s.update_check_interval_hours.saturating_mul(3_600_000);
            let existing = load_state(&data_dir);
            if unix_ms().saturating_sub(existing.last_checked_ms) >= interval_ms {
                let checked = tokio::task::spawn_blocking(move || perform_check(&data_dir, &channel))
                    .await
                    .ok();
                if let Some(st) = checked {
                    if auto_apply && st.update_available && !st.latest_tag.is_empty() && cfg!(unix) {
                        let tag = st.latest_tag.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            crate::helper_client::call_helper(&sock, &HelperOp::SelfUpdate { tag })
                        })
                        .await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(s.update_check_interval_hours.min(24) * 3600))
                .await;
        }
    });
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/updates/status", get(get_status))
        .route("/updates/check", post(check_now))
        .route("/updates/settings", post(save_update_settings))
        .route("/updates/apply", post(apply_update))
}
