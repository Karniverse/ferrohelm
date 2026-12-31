//! Shared runtime state, config, audit ring buffer, and idle-exit tracking.

use crate::modules::settings::AppSettings;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const AUDIT_CAPACITY: usize = 200;
const MAX_AUDIT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub timestamp_unix_ms: u64,
    pub actor: String,
    pub action: String,
    pub detail: String,
    #[serde(default)]
    pub prev_hash: String,
    #[serde(default)]
    pub hash: String,
}

#[derive(Default)]
pub struct AuditState {
    events: VecDeque<AuditEvent>,
    last_hash: String,
    path: Option<PathBuf>,
}

fn compute_audit_hash(prev_hash: &str, ts: u64, actor: &str, action: &str, detail: &str) -> String {
    let canonical = format!("{prev_hash}|{ts}|{actor}|{action}|{detail}");
    #[cfg(feature = "mod-market")]
    {
        return ferrohelm_sdk::verify::sha256_hex(canonical.as_bytes());
    }
    #[cfg(not(feature = "mod-market"))]
    {
        // Minimal FNV-1a 64-bit fallback only when building without crypto/market feature.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in canonical.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{h:016x}")
    }
}

fn csv_escape(field: &str) -> String {
    // Neutralize spreadsheet formula injection (=, +, -, @, tab, CR).
    let needs_prefix = field
        .chars()
        .next()
        .map(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'))
        .unwrap_or(false);
    let safe = if needs_prefix {
        format!("'{field}")
    } else {
        field.to_string()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

#[allow(dead_code)]
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub audit: Arc<Mutex<AuditState>>,
    pub active_requests: Arc<AtomicUsize>,
    pub active_streams: Arc<AtomicUsize>,
    pub last_activity_ms: Arc<AtomicU64>,
    pub started_at_ms: u64,
    pub settings: Arc<Mutex<AppSettings>>,
    pub vitals_interval_ms: Arc<AtomicU64>,
    pub idle_exit_secs: Arc<AtomicU64>,
    pub idle_notify: Arc<tokio::sync::Notify>,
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
        let audit_path = config.data_dir.join("audit.jsonl");
        let mut audit_state = AuditState {
            events: VecDeque::with_capacity(AUDIT_CAPACITY),
            last_hash: GENESIS_HASH.to_string(),
            path: Some(audit_path.clone()),
        };
        if let Ok(raw) = std::fs::read_to_string(&audit_path) {
            for line in raw.lines() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                if let Ok(ev) = serde_json::from_str::<AuditEvent>(t) {
                    if !ev.hash.is_empty() {
                        audit_state.last_hash = ev.hash.clone();
                    }
                    if audit_state.events.len() >= AUDIT_CAPACITY {
                        audit_state.events.pop_front();
                    }
                    audit_state.events.push_back(ev);
                }
            }
        }
        Ok(Self {
            config: Arc::new(config),
            audit: Arc::new(Mutex::new(audit_state)),
            active_requests: Arc::new(AtomicUsize::new(0)),
            active_streams: Arc::new(AtomicUsize::new(0)),
            last_activity_ms: Arc::new(AtomicU64::new(now)),
            started_at_ms: now,
            settings: Arc::new(Mutex::new(settings)),
            vitals_interval_ms: Arc::new(AtomicU64::new(vitals_ms)),
            idle_exit_secs: Arc::new(AtomicU64::new(idle_secs)),
            idle_notify: Arc::new(tokio::sync::Notify::new()),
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
        self.idle_notify.notify_one();
        let cli_secure = self.config.cli_overrides.iter().any(|c| c == "secure_cookie");
        self.secure_cookie.store(
            s.secure_cookie || self.config.tls_active || cli_secure,
            Ordering::Relaxed,
        );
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
        let ts = unix_ms();
        let actor_s = actor.into();
        let action_s = action.into();
        let detail_s = detail.into();
        if let Ok(mut st) = self.audit.lock() {
            let prev = if st.last_hash.is_empty() {
                GENESIS_HASH.to_string()
            } else {
                st.last_hash.clone()
            };
            let hash = compute_audit_hash(&prev, ts, &actor_s, &action_s, &detail_s);
            let ev = AuditEvent {
                timestamp_unix_ms: ts,
                actor: actor_s,
                action: action_s,
                detail: detail_s,
                prev_hash: prev,
                hash: hash.clone(),
            };
            st.last_hash = hash;
            if let Some(ref p) = st.path {
                append_audit_jsonl(p, &ev);
            }
            if st.events.len() >= AUDIT_CAPACITY {
                st.events.pop_front();
            }
            st.events.push_back(ev);
        }
    }

    #[allow(dead_code)]
    pub fn audit_snapshot(&self) -> Vec<AuditEvent> {
        self.audit
            .lock()
            .map(|st| st.events.iter().rev().cloned().collect())
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn verify_audit_chain(&self) -> (bool, usize, Option<String>) {
        let Ok(st) = self.audit.lock() else {
            return (false, 0, Some("audit lock poisoned".into()));
        };
        let events: Vec<&AuditEvent> = st.events.iter().collect();
        if events.is_empty() {
            return (true, 0, None);
        }
        let mut expected_prev: Option<&str> = None;
        for (i, ev) in events.iter().enumerate() {
            if let Some(prev) = expected_prev {
                if ev.prev_hash != prev {
                    return (false, i, Some(format!("chain break at entry {i}: prev_hash mismatch")));
                }
            }
            let recomputed = compute_audit_hash(
                &ev.prev_hash,
                ev.timestamp_unix_ms,
                &ev.actor,
                &ev.action,
                &ev.detail,
            );
            if !ev.hash.is_empty() && recomputed != ev.hash {
                return (false, i, Some(format!("tampered hash at entry {i}")));
            }
            expected_prev = Some(&ev.hash);
        }
        (true, events.len(), None)
    }

    #[allow(dead_code)]
    pub fn audit_export_csv(&self) -> String {
        let mut out = String::from("timestamp_unix_ms,actor,action,detail,prev_hash,hash\n");
        for ev in self.audit_snapshot() {
            out.push_str(&format!(
                "{},{},{},{},{},{}\n",
                ev.timestamp_unix_ms,
                csv_escape(&ev.actor),
                csv_escape(&ev.action),
                csv_escape(&ev.detail),
                csv_escape(&ev.prev_hash),
                csv_escape(&ev.hash),
            ));
        }
        out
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

fn append_audit_jsonl(path: &Path, ev: &AuditEvent) {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() >= MAX_AUDIT_FILE_BYTES {
            let rotated = path.with_extension("jsonl.1");
            let _ = std::fs::rename(path, rotated);
        }
    }
    if let Ok(line) = serde_json::to_string(ev) {
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut f) = opts.open(path) {
            let _ = writeln!(f, "{line}");
        }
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
