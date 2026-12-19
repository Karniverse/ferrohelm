//! Cross-platform OS provider traits implemented separately for Linux and Windows.

use serde::{Deserialize, Serialize};
use std::io;

/// Point-in-time host telemetry snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetricsSnapshot {
    pub timestamp_unix_ms: u64,
    pub cpu_usage_percent: f32,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub uptime_secs: u64,
    pub temperatures_c: Vec<(String, f32)>,
}

/// Service runtime state normalized across `systemd` and Windows SCM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Active,
    Inactive,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    pub description: String,
    pub state: ServiceState,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp_unix_ms: u64,
    pub unit: String,
    pub priority: u8,
    pub message: String,
}

/// Host vitals collector (`/proc` & `/sys` on Linux, PDH/Win32 on Windows).
pub trait MetricsProvider: Send + Sync {
    fn snapshot(&mut self) -> io::Result<MetricsSnapshot>;
}

/// OS service manager (`systemd` D-Bus on Linux, SCM on Windows).
pub trait ServiceProvider: Send + Sync {
    fn list_services(&self) -> io::Result<Vec<ServiceInfo>>;
    fn set_running(&self, name: &str, running: bool) -> io::Result<()>;
}

/// System log reader (`journald` on Linux, Event Log on Windows).
pub trait LogProvider: Send + Sync {
    fn tail(&self, unit: Option<&str>, limit: usize) -> io::Result<Vec<LogEntry>>;
}

/// OS firewall manager (`nftables`/`ufw` on Linux, WFP/`netsh` on Windows).
pub trait FirewallProvider: Send + Sync {
    fn list_rules_raw(&self) -> io::Result<String>;
}

/// Interactive pseudo-terminal factory (POSIX PTY / Windows ConPTY via `portable-pty` in Phase 1).
pub trait PtyProvider: Send + Sync {
    fn spawn_shell(&self, cols: u16, rows: u16) -> io::Result<u64>;
}
