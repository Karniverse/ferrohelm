//! Persistent FerroHelm instance settings (`<data_dir>/settings.json`).
//!
//! Live-tunable settings (telemetry/process intervals, idle timeouts, UI prefs,
//! cookie Secure flag, registry URL, doctor ignores, module categories) apply
//! immediately. Listener/path fields (bind host, port, file root) persist
//! atomically and signal `restart_required`.

use crate::state::AppState;
use axum::Json;
use axum::Router;
#[cfg(feature = "mod-auth")]
use axum::extract::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

pub const VALID_CATEGORIES: &[&str] = &[
    "Overview",
    "Observe",
    "System",
    "Server Stack",
    "Ops & Automation",
    "Admin",
];

fn default_accent() -> String {
    "orange".into()
}
fn default_font_size() -> String {
    "md".into()
}
fn default_density() -> String {
    "comfortable".into()
}
fn default_corner_radius() -> String {
    "default".into()
}
fn default_temp_unit() -> String {
    "c".into()
}
fn default_true() -> bool {
    true
}
fn default_session_idle_mins() -> u16 {
    30
}
fn default_chart_points() -> u16 {
    60
}
fn default_view() -> String {
    "overview".into()
}
fn default_sidebar_grouping() -> String {
    "category".into()
}
fn default_update_channel() -> String {
    "stable".into()
}
fn default_update_hours() -> u64 {
    24
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub bind_host: String,
    pub port: u16,
    pub file_root: String,
    pub vitals_interval_ms: u64,
    pub process_interval_ms: u64,
    pub idle_exit_secs: u64,
    pub mod_idle_secs: u64,
    pub secure_cookie: bool,
    pub theme: String,
    pub registry_url: String,
    // UI & experience settings (all backward-compatible via serde defaults)
    #[serde(default = "default_accent")]
    pub accent_color: String,
    #[serde(default = "default_font_size")]
    pub font_size: String,
    #[serde(default = "default_density")]
    pub density: String,
    #[serde(default = "default_corner_radius")]
    pub corner_radius: String,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default = "default_temp_unit")]
    pub temp_unit: String,
    #[serde(default = "default_true")]
    pub clock_24h: bool,
    #[serde(default = "default_chart_points")]
    pub chart_points: u16,
    #[serde(default = "default_session_idle_mins")]
    pub session_idle_mins: u16,
    #[serde(default = "default_view")]
    pub default_view: String,
    #[serde(default)]
    pub sidebar_compact: bool,
    #[serde(default = "default_sidebar_grouping")]
    pub sidebar_grouping: String,
    #[serde(default = "default_true")]
    pub highlight_external_modules: bool,
    #[serde(default)]
    pub ignored_doctor_checks: Vec<String>,
    #[serde(default)]
    pub module_categories: BTreeMap<String, String>,
    // Self-updater preferences (backward-compatible)
    #[serde(default = "default_true")]
    pub update_check_enabled: bool,
    #[serde(default = "default_update_channel")]
    pub update_channel: String,
    #[serde(default = "default_update_hours")]
    pub update_check_interval_hours: u64,
    #[serde(default)]
    pub update_auto_apply: bool,
    #[serde(default = "default_true")]
    pub update_notify_banner: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        let default_root = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .into_owned();
        Self {
            bind_host: "127.0.0.1".into(),
            port: 9090,
            file_root: default_root,
            vitals_interval_ms: 1500,
            process_interval_ms: 3000,
            idle_exit_secs: 0,
            mod_idle_secs: 180,
            secure_cookie: false,
            theme: "dark".into(),
            registry_url: String::new(),
            accent_color: default_accent(),
            font_size: default_font_size(),
            density: default_density(),
            corner_radius: default_corner_radius(),
            reduce_motion: false,
            temp_unit: default_temp_unit(),
            clock_24h: true,
            chart_points: 60,
            session_idle_mins: default_session_idle_mins(),
            default_view: default_view(),
            sidebar_compact: false,
            sidebar_grouping: default_sidebar_grouping(),
            highlight_external_modules: true,
            ignored_doctor_checks: Vec::new(),
            module_categories: BTreeMap::new(),
            update_check_enabled: true,
            update_channel: default_update_channel(),
            update_check_interval_hours: default_update_hours(),
            update_auto_apply: false,
            update_notify_banner: true,
        }
    }
}

pub fn is_valid_category(cat: &str) -> bool {
    VALID_CATEGORIES.contains(&cat)
}

impl AppSettings {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("settings.json");
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<AppSettings>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        let path = data_dir.join("settings.json");
        let tmp = data_dir.join("settings.json.tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let _ = std::fs::remove_file(&tmp);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(json.as_bytes())?;
        let _ = f.sync_all();
        drop(f);
        std::fs::rename(&tmp, &path)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.bind_host
            .trim()
            .parse::<IpAddr>()
            .map_err(|_| format!("invalid bind IP address '{}'", self.bind_host))?;
        if self.port == 0 {
            return Err("port must be between 1 and 65535".into());
        }
        if !(500..=30_000).contains(&self.vitals_interval_ms) {
            return Err("vitals_interval_ms must be between 500 and 30000".into());
        }
        if !(1000..=60_000).contains(&self.process_interval_ms) {
            return Err("process_interval_ms must be between 1000 and 60000".into());
        }
        if self.idle_exit_secs > 86_400 {
            return Err("idle_exit_secs must be 0..=86400".into());
        }
        if self.mod_idle_secs > 86_400 {
            return Err("mod_idle_secs must be 0..=86400".into());
        }
        if !matches!(self.theme.as_str(), "dark" | "light" | "system") {
            return Err("theme must be 'dark', 'light', or 'system'".into());
        }
        if !matches!(
            self.accent_color.as_str(),
            "orange" | "blue" | "emerald" | "violet" | "rose" | "amber"
        ) {
            return Err("invalid accent_color".into());
        }
        if !matches!(self.font_size.as_str(), "sm" | "md" | "lg" | "xl" | "2xl" | "3xl") {
            return Err("font_size must be 'sm', 'md', 'lg', 'xl', '2xl', or '3xl'".into());
        }
        if !matches!(self.density.as_str(), "comfortable" | "compact") {
            return Err("density must be 'comfortable' or 'compact'".into());
        }
        if !matches!(self.corner_radius.as_str(), "sharp" | "default" | "rounded") {
            return Err("corner_radius must be 'sharp', 'default', or 'rounded'".into());
        }
        if !matches!(self.temp_unit.as_str(), "c" | "f") {
            return Err("temp_unit must be 'c' or 'f'".into());
        }
        if !matches!(self.chart_points, 30 | 60 | 120) {
            return Err("chart_points must be 30, 60, or 120".into());
        }
        if self.session_idle_mins > 720 {
            return Err("session_idle_mins must be 0..=720".into());
        }
        if !matches!(
            self.default_view.as_str(),
            "overview" | "specs" | "fleet" | "vitals" | "processes" | "logs" | "files" | "terminal" | "market" | "auth" | "settings"
        ) {
            return Err("invalid default_view".into());
        }
        if !matches!(self.sidebar_grouping.as_str(), "category" | "separate") {
            return Err("sidebar_grouping must be 'category' or 'separate'".into());
        }
        for (mod_id, cat) in &self.module_categories {
            if mod_id.is_empty()
                || mod_id.len() > 64
                || !mod_id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(format!("invalid module id '{mod_id}' in module_categories"));
            }
            if !cat.is_empty() && !is_valid_category(cat) {
                return Err(format!("invalid category '{cat}' for module '{mod_id}'"));
            }
        }
        let root = Path::new(self.file_root.trim());
        if self.file_root.trim().is_empty() || !root.is_dir() {
            return Err("file_root must point to an existing directory".into());
        }
        let reg = self.registry_url.trim();
        if !reg.is_empty() && !reg.starts_with("https://") {
            return Err("registry_url must be empty or start with https://".into());
        }
        Ok(())
    }
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

async fn get_settings(State(state): State<AppState>) -> Json<serde_json::Value> {
    let settings = state.settings_snapshot();
    Json(serde_json::json!({
        "settings": settings,
        "categories": VALID_CATEGORIES,
        "runtime": {
            "bind_host": state.config.bind.ip().to_string(),
            "port": state.config.bind.port(),
            "file_root": state.config.file_root.to_string_lossy(),
            "socket_activated": state.config.socket_activated,
            "data_dir": state.config.data_dir.to_string_lossy(),
            "cli_overrides": state.config.cli_overrides,
            "tls_active": state.config.tls_active,
        }
    }))
}

async fn update_settings(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(mut incoming): Json<AppSettings>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();
    incoming.bind_host = incoming.bind_host.trim().to_string();
    incoming.file_root = incoming.file_root.trim().to_string();
    incoming.registry_url = incoming.registry_url.trim().to_string();
    incoming.module_categories.retain(|_, v| !v.is_empty());
    incoming.ignored_doctor_checks.sort();
    incoming.ignored_doctor_checks.dedup();

    if let Err(e) = incoming.validate() {
        return json_err(StatusCode::BAD_REQUEST, e);
    }

    if let Err(e) = incoming.save(&state.config.data_dir) {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to save settings.json: {e}"),
        );
    }

    state.apply_live_settings(&incoming);

    let mut restart_fields = Vec::new();
    if incoming.bind_host != state.config.bind.ip().to_string() {
        restart_fields.push("bind_host");
    }
    if incoming.port != state.config.bind.port() {
        restart_fields.push("port");
    }
    if Path::new(&incoming.file_root) != state.config.file_root.as_path() {
        restart_fields.push("file_root");
    }

    state.record_audit(
        &actor,
        "settings.update",
        format!(
            "port={}, theme={}, accent={}, font={}, density={}, vitals={}ms, proc={}ms",
            incoming.port,
            incoming.theme,
            incoming.accent_color,
            incoming.font_size,
            incoming.density,
            incoming.vitals_interval_ms,
            incoming.process_interval_ms,
        ),
    );

    Json(serde_json::json!({
        "ok": true,
        "settings": incoming,
        "restart_required": !restart_fields.is_empty(),
        "restart_fields": restart_fields,
    }))
    .into_response()
}

pub fn router() -> Router<AppState> {
    Router::new().route("/settings", get(get_settings).post(update_settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bounds_and_ip() {
        let mut s = AppSettings::default();
        assert!(s.validate().is_ok());
        s.bind_host = "not-an-ip".into();
        assert!(s.validate().is_err());
        s.bind_host = "0.0.0.0".into();
        s.port = 0;
        assert!(s.validate().is_err());
        s.port = 8080;
        s.vitals_interval_ms = 100;
        assert!(s.validate().is_err());
        s.vitals_interval_ms = 1000;
        s.registry_url = "http://insecure.example/index.json".into();
        assert!(s.validate().is_err());
        s.registry_url = "https://example.com/index.json".into();
        assert!(s.validate().is_ok());
        s.accent_color = "neon".into();
        assert!(s.validate().is_err());
        s.accent_color = "emerald".into();
        s.chart_points = 45;
        assert!(s.validate().is_err());
        s.chart_points = 120;
        s.session_idle_mins = 999;
        assert!(s.validate().is_err());
        s.session_idle_mins = 30;
        s.module_categories.insert("services".into(), "System".into());
        assert!(s.validate().is_ok());
        s.module_categories.insert("../evil".into(), "System".into());
        assert!(s.validate().is_err());
    }
}
