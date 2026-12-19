//! Shared runtime state, config, audit ring buffer, and idle-exit tracking.

use crate::modules::settings::AppSettings;
use serde::Serialize;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const AUDIT_CAPACITY: usize = 200;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    pub file_root: PathBuf,
    pub idle_exit_secs: u64,
    pub secure_cookie: bool,
    pub socket_activated: bool,
    pub tls_active: bool,
    pub cli_overrides: Vec<String>,
    pub helper_socket: String,
    #[cfg(feature = "tls")]
    pub tls_cert: Option<PathBuf>,
    #[cfg(feature = "tls")]
    pub tls_key: Option<PathBuf>,
    pub trusted_keys: Vec<String>,
    pub mod_idle_secs: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize)]
pub struct AuditEvent {
    pub timestamp_unix_ms: u64,
    pub actor: String,
    pub action: String,
    pub detail: String,
}

#[allow(dead_code)]
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub audit: Arc<Mutex<VecDeque<AuditEvent>>>,
    pub active_requests: Arc<AtomicUsize>,
    pub active_streams: Arc<AtomicUsize>,
    pub last_activity_ms: Arc<AtomicU64>,
    pub settings: Arc<Mutex<AppSettings>>,
    pub vitals_interval_ms: Arc<AtomicU64>,
    pub idle_exit_secs: Arc<AtomicU64>,
    pub secure_cookie: Arc<AtomicBool>,
    #[cfg(feature = "mod-auth")]
    pub auth: Arc<crate::modules::auth::AuthStore>,
    #[cfg(feature = "mod-market")]
    pub modules: Arc<crate::modules::runner::ModuleManager>,
}

impl AppState {
    pub fn new(config: Config, settings: AppSettings) -> std::io::Result<Self> {
        std::fs::create_dir_all(&config.data_dir)?;
        let now = unix_ms();
        let vitals_ms = settings.vitals_interval_ms;
        let idle_secs = config.idle_exit_secs;
        let sec_cookie = config.secure_cookie;
        #[cfg(feature = "mod-auth")]
        let auth = Arc::new(crate::modules::auth::AuthStore::load(&config.data_dir)?);
        #[cfg(feature = "mod-market")]
        let modules = Arc::new(crate::modules::runner::ModuleManager::new(
            &config.data_dir,
            config.trusted_keys.clone(),
            config.mod_idle_secs,
            config.helper_socket.clone(),
        )?);
        Ok(Self {
            config: Arc::new(config),
            audit: Arc::new(Mutex::new(VecDeque::with_capacity(AUDIT_CAPACITY))),
            active_requests: Arc::new(AtomicUsize::new(0)),
            active_streams: Arc::new(AtomicUsize::new(0)),
            last_activity_ms: Arc::new(AtomicU64::new(now)),
            settings: Arc::new(Mutex::new(settings)),
            vitals_interval_ms: Arc::new(AtomicU64::new(vitals_ms)),
            idle_exit_secs: Arc::new(AtomicU64::new(idle_secs)),
            secure_cookie: Arc::new(AtomicBool::new(sec_cookie)),
            #[cfg(feature = "mod-auth")]
            auth,
            #[cfg(feature = "mod-market")]
            modules,
        })
    }

    pub fn settings_snapshot(&self) -> AppSettings {
        self.settings
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    pub fn apply_live_settings(&self, s: &AppSettings) {
        self.vitals_interval_ms
            .store(s.vitals_interval_ms, Ordering::Relaxed);
        self.idle_exit_secs
            .store(s.idle_exit_secs, Ordering::Relaxed);
        self.secure_cookie
            .store(s.secure_cookie || self.config.tls_active, Ordering::Relaxed);
        #[cfg(feature = "mod-market")]
        self.modules.set_default_idle_secs(s.mod_idle_secs);
        if let Ok(mut guard) = self.settings.lock() {
            *guard = s.clone();
        }
    }

    pub fn touch(&self) {
        self.last_activity_ms.store(unix_ms(), Ordering::Relaxed);
    }

    #[allow(dead_code)]
    pub fn record_audit(&self, actor: impl Into<String>, action: impl Into<String>, detail: impl Into<String>) {
        let ev = AuditEvent {
            timestamp_unix_ms: unix_ms(),
            actor: actor.into(),
            action: action.into(),
            detail: detail.into(),
        };
        if let Ok(mut buf) = self.audit.lock() {
            if buf.len() >= AUDIT_CAPACITY {
                buf.pop_front();
            }
            buf.push_back(ev);
        }
    }

    #[allow(dead_code)]
    pub fn audit_snapshot(&self) -> Vec<AuditEvent> {
        self.audit
            .lock()
            .map(|b| b.iter().rev().cloned().collect())
            .unwrap_or_default()
    }

    pub fn is_idle_expired(&self) -> bool {
        let limit = self.idle_exit_secs.load(Ordering::Relaxed);
        if limit == 0 {
            return false;
        }
        if self.active_requests.load(Ordering::Relaxed) > 0
            || self.active_streams.load(Ordering::Relaxed) > 0
        {
            return false;
        }
        let elapsed_ms = unix_ms().saturating_sub(self.last_activity_ms.load(Ordering::Relaxed));
        elapsed_ms >= limit.saturating_mul(1000)
    }
}

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn enabled_builtin_modules() -> Vec<&'static str> {
    let mut mods = Vec::new();
    if cfg!(feature = "mod-vitals") {
        mods.push("vitals");
    }
    if cfg!(feature = "mod-processes") {
        mods.push("processes");
    }
    if cfg!(feature = "mod-files") {
        mods.push("files");
    }
    if cfg!(feature = "mod-terminal") {
        mods.push("terminal");
    }
    if cfg!(feature = "mod-logs") {
        mods.push("logs");
    }
    if cfg!(feature = "mod-market") {
        mods.push("market");
    }
    if cfg!(feature = "mod-auth") {
        mods.push("auth");
    }
    mods
}
