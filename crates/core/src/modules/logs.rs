//! Built-in log viewer (`journalctl` on Linux, Event Log on Windows, audit fallback).

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::routing::get;
use ferrohelm_sdk::LogEntry;
use serde::Deserialize;
use std::process::Command;

#[derive(Deserialize)]
struct LogQuery {
    unit: Option<String>,
    limit: Option<usize>,
}

#[cfg(unix)]
fn read_os_logs(unit: Option<&str>, limit: usize) -> Option<(&'static str, Vec<LogEntry>)> {
    let mut cmd = Command::new("journalctl");
    cmd.args(["-o", "json", "--no-pager", "-n", &limit.to_string()]);
    if let Some(u) = unit
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':')))
    {
        cmd.args(["-u", u]);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let mut entries = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let ts_us = val
            .get("__REALTIME_TIMESTAMP")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let priority = val
            .get("PRIORITY")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or(6);
        let unit_name = val
            .get("_SYSTEMD_UNIT")
            .or_else(|| val.get("SYSLOG_IDENTIFIER"))
            .and_then(|v| v.as_str())
            .unwrap_or("system")
            .to_string();
        let message = match val.get("MESSAGE") {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Array(bytes)) => {
                let raw: Vec<u8> = bytes
                    .iter()
                    .filter_map(|b| b.as_u64().map(|n| n as u8))
                    .collect();
                String::from_utf8_lossy(&raw).into_owned()
            }
            _ => String::new(),
        };
        entries.push(LogEntry {
            timestamp_unix_ms: ts_us / 1000,
            unit: unit_name,
            priority,
            message,
        });
    }
    entries.reverse();
    Some(("journald", entries))
}

#[cfg(windows)]
fn read_os_logs(unit: Option<&str>, limit: usize) -> Option<(&'static str, Vec<LogEntry>)> {
    let script = format!(
        "Get-WinEvent -LogName System -MaxEvents {} -ErrorAction SilentlyContinue | Select-Object @{{n='ts';e={{[int64](([datetimeoffset]$_.TimeCreated).ToUnixTimeMilliseconds())}}}}, @{{n='unit';e={{$_.ProviderName}}}}, @{{n='lvl';e={{$_.Level}}}}, @{{n='msg';e={{$_.Message}}}} | ConvertTo-Json -Compress",
        limit.min(300)
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let val: serde_json::Value = serde_json::from_str(raw.trim()).ok()?;
    let items = match val {
        serde_json::Value::Array(arr) => arr,
        obj @ serde_json::Value::Object(_) => vec![obj],
        _ => return None,
    };
    let needle = unit.map(|u| u.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    let entries = items
        .into_iter()
        .filter_map(|v| {
            let unit_name = v.get("unit").and_then(|x| x.as_str()).unwrap_or("System").to_string();
            if let Some(ref f) = needle {
                if !unit_name.to_ascii_lowercase().contains(f) {
                    return None;
                }
            }
            let win_lvl = v.get("lvl").and_then(|x| x.as_u64()).unwrap_or(4);
            let priority = match win_lvl {
                1 => 2,
                2 => 3,
                3 => 4,
                5 => 7,
                _ => 6,
            };
            Some(LogEntry {
                timestamp_unix_ms: v.get("ts").and_then(|x| x.as_u64()).unwrap_or(0),
                unit: unit_name,
                priority,
                message: v
                    .get("msg")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .replace(['\r', '\n'], " "),
            })
        })
        .collect();
    Some(("windows-event-log", entries))
}

async fn get_logs(State(state): State<AppState>, Query(q): Query<LogQuery>) -> Json<serde_json::Value> {
    let limit = q.limit.unwrap_or(120).clamp(1, 500);
    let unit = q.unit.clone();
    let os_res = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::task::spawn_blocking(move || read_os_logs(unit.as_deref(), limit)),
    )
    .await
    .ok()
    .and_then(|r| r.ok())
    .flatten();

    if let Some((source, entries)) = os_res {
        return Json(serde_json::json!({ "source": source, "entries": entries }));
    }

    let fallback: Vec<LogEntry> = state
        .audit_snapshot()
        .into_iter()
        .take(limit)
        .map(|ev| LogEntry {
            timestamp_unix_ms: ev.timestamp_unix_ms,
            unit: "ferrohelm".into(),
            priority: 6,
            message: format!("[{}] {}: {}", ev.actor, ev.action, ev.detail),
        })
        .collect();
    Json(serde_json::json!({ "source": "ferrohelm-audit-fallback", "entries": fallback }))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/logs", get(get_logs))
}
