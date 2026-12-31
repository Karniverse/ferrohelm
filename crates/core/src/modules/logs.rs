//! Built-in log viewer (`journalctl` on Linux, Event Log on Windows, audit fallback).

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use ferrohelm_sdk::LogEntry;
use serde::Deserialize;
use std::process::Command;

#[derive(Deserialize)]
struct LogQuery {
    unit: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct LogDownloadQuery {
    unit: Option<String>,
    limit: Option<usize>,
    max_prio: Option<u8>,
    format: Option<String>,
}

fn prio_label(p: u8) -> &'static str {
    match p {
        0 => "EMERG",
        1 => "ALERT",
        2 => "CRIT",
        3 => "ERR",
        4 => "WARN",
        5 => "NOTICE",
        6 => "INFO",
        _ => "DEBUG",
    }
}

/// Converts Unix epoch milliseconds to ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`) without extra crates.
fn fmt_unix_ms_iso(ms: u64) -> String {
    let total_secs = ms / 1000;
    let rem_day = total_secs % 86_400;
    let z = (total_secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    let hh = rem_day / 3600;
    let mm = (rem_day % 3600) / 60;
    let ss = rem_day % 60;
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

fn safe_download_stem(unit: Option<&str>) -> String {
    let clean: String = unit
        .unwrap_or("")
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if clean.is_empty() || clean.starts_with('.') {
        "ferrohelm-logs".to_string()
    } else {
        format!("ferrohelm-logs-{clean}")
    }
}

fn format_logs_txt(entries: &[LogEntry]) -> String {
    let mut out = String::new();
    for e in entries {
        out.push_str(&fmt_unix_ms_iso(e.timestamp_unix_ms));
        out.push_str(" [");
        out.push_str(prio_label(e.priority));
        out.push_str("] ");
        out.push_str(&e.unit);
        out.push_str(": ");
        out.push_str(&e.message);
        out.push('\n');
    }
    out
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
        limit.min(1000)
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

async fn fetch_logs_data(
    state: &AppState,
    unit: Option<String>,
    limit: usize,
    timeout_secs: u64,
) -> (&'static str, Vec<LogEntry>) {
    let os_res = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        tokio::task::spawn_blocking(move || read_os_logs(unit.as_deref(), limit)),
    )
    .await
    .ok()
    .and_then(|r| r.ok())
    .flatten();

    if let Some(pair) = os_res {
        return pair;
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
    ("ferrohelm-audit-fallback", fallback)
}

async fn get_logs(State(state): State<AppState>, Query(q): Query<LogQuery>) -> Json<serde_json::Value> {
    let limit = q.limit.unwrap_or(120).clamp(1, 500);
    let (source, entries) = fetch_logs_data(&state, q.unit, limit, 10).await;
    Json(serde_json::json!({ "source": source, "entries": entries }))
}

async fn download_logs(State(state): State<AppState>, Query(q): Query<LogDownloadQuery>) -> Response {
    let limit = q.limit.unwrap_or(2000).clamp(1, 5000);
    let max_prio = q.max_prio.unwrap_or(7).min(7);
    let is_json = matches!(q.format.as_deref(), Some("json"));
    let stem = safe_download_stem(q.unit.as_deref());
    let (source, mut entries) = fetch_logs_data(&state, q.unit, limit, 15).await;
    entries.retain(|e| e.priority <= max_prio);

    let (ext, content_type, body) = if is_json {
        let payload = serde_json::json!({
            "source": source,
            "count": entries.len(),
            "entries": entries,
        });
        let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
        ("json", "application/json; charset=utf-8", text)
    } else {
        ("txt", "text/plain; charset=utf-8", format_logs_txt(&entries))
    };

    let filename = format!("{stem}.{ext}");
    let disposition = format!("attachment; filename=\"{filename}\"");
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/logs", get(get_logs))
        .route("/logs/download", get(download_logs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_iso_and_safe_filename() {
        assert_eq!(fmt_unix_ms_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(fmt_unix_ms_iso(1_767_175_200_000), "2025-12-31T10:00:00Z");
        assert_eq!(safe_download_stem(None), "ferrohelm-logs");
        assert_eq!(
            safe_download_stem(Some("sshd.service\";\r\nx")),
            "ferrohelm-logs-sshd.service____x"
        );
        assert_eq!(safe_download_stem(Some("../etc")), "ferrohelm-logs");
        let txt = format_logs_txt(&[LogEntry {
            timestamp_unix_ms: 0,
            unit: "test.service".into(),
            priority: 3,
            message: "boom".into(),
        }]);
        assert_eq!(txt, "1970-01-01T00:00:00Z [ERR] test.service: boom\n");
    }
}
