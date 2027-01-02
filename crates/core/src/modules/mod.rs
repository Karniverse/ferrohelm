//! Feature-gated module routers and system metadata endpoint.

use crate::state::{AppState, enabled_builtin_modules};
use crate::static_ui;
use axum::Json;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use ferrohelm_sdk::PROTOCOL_VERSION;
use serde::Serialize;
use std::sync::atomic::Ordering;

#[cfg(feature = "mod-auth")]
pub mod auth;
#[cfg(feature = "mod-files")]
pub mod files;
pub mod fleet;
#[cfg(feature = "mod-logs")]
pub mod logs;
#[cfg(feature = "mod-market")]
pub mod market;
#[cfg(feature = "mod-market")]
pub mod runner;
#[cfg(feature = "mod-processes")]
pub mod processes;
pub mod settings;
pub mod system_ops;
pub mod updates;
#[cfg(feature = "mod-terminal")]
pub mod terminal;
#[cfg(feature = "mod-vitals")]
pub mod vitals;

#[derive(Serialize)]
struct SystemInfo {
    hostname: String,
    os: &'static str,
    arch: &'static str,
    version: &'static str,
    protocol_version: u32,
    modules: Vec<&'static str>,
    vitals_interval_ms: u64,
    process_interval_ms: u64,
    theme: String,
    accent_color: String,
    font_size: String,
    density: String,
    corner_radius: String,
    reduce_motion: bool,
    temp_unit: String,
    clock_24h: bool,
    chart_points: u16,
    session_idle_mins: u16,
    default_view: String,
    sidebar_compact: bool,
    sidebar_grouping: String,
    highlight_external_modules: bool,
    module_categories: std::collections::BTreeMap<String, String>,
    socket_activated: bool,
    update_available: bool,
    update_latest_tag: String,
    update_notify_banner: bool,
}

fn read_hostname() -> String {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        if let Ok(h) = std::env::var("HOSTNAME") {
            if !h.trim().is_empty() {
                return h;
            }
        }
        if let Ok(h) = std::env::var("COMPUTERNAME") {
            if !h.trim().is_empty() {
                return h;
            }
        }
        #[cfg(unix)]
        if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
            let t = h.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
        "ferrohelm-node".to_string()
    })
    .clone()
}

async fn system_info(State(state): State<AppState>) -> Json<SystemInfo> {
    let s = state.settings_snapshot();
    let upd = updates::load_state(&state.config.data_dir);
    Json(SystemInfo {
        hostname: read_hostname(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        version: env!("CARGO_PKG_VERSION"),
        protocol_version: PROTOCOL_VERSION,
        modules: enabled_builtin_modules(),
        vitals_interval_ms: s.vitals_interval_ms,
        process_interval_ms: s.process_interval_ms,
        theme: s.theme,
        accent_color: s.accent_color,
        font_size: s.font_size,
        density: s.density,
        corner_radius: s.corner_radius,
        reduce_motion: s.reduce_motion,
        temp_unit: s.temp_unit,
        clock_24h: s.clock_24h,
        chart_points: s.chart_points,
        session_idle_mins: s.session_idle_mins,
        default_view: s.default_view,
        sidebar_compact: s.sidebar_compact,
        sidebar_grouping: s.sidebar_grouping,
        highlight_external_modules: s.highlight_external_modules,
        module_categories: s.module_categories,
        socket_activated: state.config.socket_activated,
        update_available: upd.update_available,
        update_latest_tag: upd.latest_tag,
        update_notify_banner: s.update_notify_banner,
    })
}

async fn health() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
        })),
    )
}

async fn helper_status(State(state): State<AppState>) -> Json<crate::helper_client::HelperStatus> {
    let sock = state.config.helper_socket.clone();
    let status = tokio::task::spawn_blocking(move || crate::helper_client::probe_status(&sock))
        .await
        .unwrap_or_else(|e| crate::helper_client::HelperStatus {
            supported: cfg!(unix),
            available: false,
            socket_path: state.config.helper_socket.clone(),
            helper_version: None,
            detail: format!("probe task error: {e}"),
        });
    Json(status)
}

struct RequestGuard(AppState);
impl Drop for RequestGuard {
    fn drop(&mut self) {
        self.0.active_requests.fetch_sub(1, Ordering::Relaxed);
        self.0.touch();
    }
}

async fn track_activity(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let tls_active = state.config.tls_active;
    state.active_requests.fetch_add(1, Ordering::Relaxed);
    state.touch();
    let _guard = RequestGuard(state);
    let mut resp = next.run(req).await;
    static_ui::apply_security_headers_with_tls(&mut resp, tls_active);
    resp
}

pub fn build_router(state: AppState) -> Router {
    #[allow(unused_mut)]
    let mut protected = Router::new()
        .route("/system/info", get(system_info))
        .route("/helper/status", get(helper_status))
        .merge(system_ops::router())
        .merge(fleet::router())
        .merge(settings::router())
        .merge(updates::router());

    #[cfg(feature = "mod-vitals")]
    {
        protected = protected.merge(vitals::router());
    }
    #[cfg(feature = "mod-processes")]
    {
        protected = protected.merge(processes::router());
    }
    #[cfg(feature = "mod-files")]
    {
        protected = protected.merge(files::router());
    }
    #[cfg(feature = "mod-terminal")]
    {
        protected = protected.merge(terminal::router());
    }
    #[cfg(feature = "mod-logs")]
    {
        protected = protected.merge(logs::router());
    }
    #[cfg(feature = "mod-market")]
    {
        protected = protected.merge(market::router());
    }
    #[cfg(feature = "mod-auth")]
    {
        protected = protected
            .merge(auth::protected_router())
            .route_layer(middleware::from_fn_with_state(
                state.clone(),
                auth::require_auth,
            ));
    }

    #[allow(unused_mut)]
    let mut api = Router::new()
        .route("/health", get(health))
        .merge(protected);

    #[cfg(feature = "mod-auth")]
    {
        api = api.merge(auth::public_router());
    }

    #[allow(unused_mut)]
    let mut root = Router::new().nest("/api", api);
    #[cfg(feature = "mod-market")]
    {
        let mut ui_mods = Router::new()
            .route("/m/{id}/{*asset}", get(market::serve_module_ui));
        #[cfg(feature = "mod-auth")]
        {
            ui_mods = ui_mods.route_layer(middleware::from_fn_with_state(
                state.clone(),
                auth::require_auth,
            ));
        }
        root = root.merge(ui_mods);
    }

    root.fallback(static_ui::serve)
        .layer(middleware::from_fn_with_state(state.clone(), track_activity))
        .with_state(state)
}
