//! Shared runtime state, config, audit ring buffer, and idle-exit tracking.

use serde::Serialize;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
    #[cfg(feature = "mod-auth")]
    pub auth: Arc<crate::modules::auth::AuthStore>,
    #[cfg(feature = "mod-market")]
    pub modules: Arc<crate::modules::runner::ModuleManager>,
}

impl AppState {
    pub fn new(config: Config) -> std::io::Result<Self> {
        std::fs::create_dir_all(&config.data_dir)?;
        let now = unix_ms();
        #[cfg(feature = "mod-auth")]
        let auth = Arc::new(crate::modules::auth::AuthStore::load(&config.data_dir)?);
        #[cfg(feature = "mod-market")]
        let modules = Arc::new(crate::modules::runner::ModuleManager::new(
            &config.data_dir,
            config.trusted_keys.clone(),
            config.mod_idle_secs,
        )?);
        Ok(Self {
            config: Arc::new(config),
            audit: Arc::new(Mutex::new(VecDeque::with_capacity(AUDIT_CAPACITY))),
            active_requests: Arc::new(AtomicUsize::new(0)),
            active_streams: Arc::new(AtomicUsize::new(0)),
            last_activity_ms: Arc::new(AtomicU64::new(now)),
            #[cfg(feature = "mod-auth")]
            auth,
            #[cfg(feature = "mod-market")]
            modules,
        })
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
        if self.config.idle_exit_secs == 0 {
            return false;
        }
        if self.active_requests.load(Ordering::Relaxed) > 0
            || self.active_streams.load(Ordering::Relaxed) > 0
        {
            return false;
        }
        let elapsed_ms = unix_ms().saturating_sub(self.last_activity_ms.load(Ordering::Relaxed));
        elapsed_ms >= self.config.idle_exit_secs.saturating_mul(1000)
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
