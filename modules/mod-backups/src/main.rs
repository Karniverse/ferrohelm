//! Standalone FerroHelm external module: `backups`.
//!
//! Detects `rclone`, `restic`, and `borg`, lists `rclone` remote names only
//! (never exposes credentials/tokens), surfaces backup-related `systemd` timers,
//! and runs strictly validated read-only remote checks (`lsd` / `size`).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_RECENT_RUNS: usize = 20;

fn valid_rclone_remote(input: &str) -> Result<String, &'static str> {
    let trimmed = input.trim();
    let base = trimmed.strip_suffix(':').unwrap_or(trimmed);
    if base.is_empty() || base.len() > 64 {
        return Err("remote name must be 1-64 characters");
    }
    if base.starts_with('-') || base.contains("..") {
        return Err("invalid remote name");
    }
    if !base
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("remote name contains disallowed characters");
    }
    Ok(format!("{base}:"))
}

fn find_tool(name: &str) -> Option<String> {
    #[cfg(unix)]
    {
        for prefix in ["/usr/local/bin", "/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
            let p = format!("{prefix}/{name}");
            if std::path::Path::new(&p).is_file() {
                return Some(p);
            }
        }
        None
    }
    #[cfg(windows)]
    {
        let out = Command::new("where").arg(name).output().ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

fn tool_version(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .ok()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            let text = if stdout.trim().is_empty() { stderr } else { stdout };
            text.lines().next().unwrap_or("").trim().to_string()
        })
        .unwrap_or_default()
}

fn list_rclone_remotes(bin: &str) -> Vec<String> {
    Command::new(bin)
        .arg("listremotes")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn backup_timers() -> Vec<Value> {
    Command::new("systemctl")
        .args(["list-timers", "--all", "--no-pager", "--output=json"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            let u = t.get("unit").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
            let a = t.get("activates").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
            ["backup", "restic", "borg", "rclone", "rsnapshot"]
                .iter()
                .any(|kw| u.contains(kw) || a.contains(kw))
        })
        .collect()
}

#[cfg(windows)]
fn backup_timers() -> Vec<Value> {
    let script = "Get-ScheduledTask | Where-Object { $_.TaskName -match 'backup|restic|borg|rclone' } | Select-Object -First 40 TaskName, TaskPath, @{n='State';e={$_.State.ToString()}} | ConvertTo-Json -Compress";
    Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v {
            Value::Array(a) => a,
            obj @ Value::Object(_) => vec![obj],
            _ => vec![],
        })
        .unwrap_or_default()
        .into_iter()
        .map(|t| {
            json!({
                "unit": t.get("TaskName").and_then(|x| x.as_str()).unwrap_or(""),
                "activates": t.get("TaskPath").and_then(|x| x.as_str()).unwrap_or(""),
                "next": t.get("State").and_then(|x| x.as_str()).unwrap_or(""),
            })
        })
        .collect()
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn overview(runs: &[Value]) -> Value {
    let rclone_bin = find_tool("rclone");
    let rclone_remotes = rclone_bin
        .as_deref()
        .map(list_rclone_remotes)
        .unwrap_or_default();
    let restic_bin = find_tool("restic");
    let borg_bin = find_tool("borg");
    let restic_repo_set = std::env::var("RESTIC_REPOSITORY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let borg_repo_set = std::env::var("BORG_REPO")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    json!({
        "source": if cfg!(windows) { "windows-backups" } else { "linux-backups" },
        "pid": std::process::id(),
        "tools": [
            {
                "id": "rclone",
                "name": "rclone",
                "installed": rclone_bin.is_some(),
                "binary": rclone_bin.clone().unwrap_or_default(),
                "version": rclone_bin.as_deref().map(|b| tool_version(b, &["version"])).unwrap_or_default(),
                "detail": format!("{} remote(s) configured", rclone_remotes.len()),
            },
            {
                "id": "restic",
                "name": "restic",
                "installed": restic_bin.is_some(),
                "binary": restic_bin.clone().unwrap_or_default(),
                "version": restic_bin.as_deref().map(|b| tool_version(b, &["version"])).unwrap_or_default(),
                "detail": if restic_repo_set { "RESTIC_REPOSITORY env set (value hidden)" } else { "No RESTIC_REPOSITORY env set" },
            },
            {
                "id": "borg",
                "name": "borg",
                "installed": borg_bin.is_some(),
                "binary": borg_bin.clone().unwrap_or_default(),
                "version": borg_bin.as_deref().map(|b| tool_version(b, &["--version"])).unwrap_or_default(),
                "detail": if borg_repo_set { "BORG_REPO env set (value hidden)" } else { "No BORG_REPO env set" },
            }
        ],
        "rclone_remotes": rclone_remotes,
        "timers": backup_timers(),
        "runs": runs,
    })
}

fn push_run(runs: &mut Vec<Value>, entry: Value) {
    runs.insert(0, entry);
    if runs.len() > MAX_RECENT_RUNS {
        runs.truncate(MAX_RECENT_RUNS);
    }
}

fn run_rclone_check(subcmd: &str, body: &Value, runs: &mut Vec<Value>) -> Value {
    let raw_remote = body.get("remote").and_then(|v| v.as_str()).unwrap_or("");
    let remote = match valid_rclone_remote(raw_remote) {
        Ok(r) => r,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    let Some(bin) = find_tool("rclone") else {
        return json!({ "status": 404, "body": { "error": "rclone binary not installed" } });
    };

    let started = Instant::now();
    let args: Vec<&str> = match subcmd {
        "lsd" => vec!["lsd", "--contimeout", "5s", "--timeout", "8s", "--retries", "1", &remote],
        "size" => vec!["size", "--json", "--contimeout", "5s", "--timeout", "8s", "--retries", "1", &remote],
        _ => return json!({ "status": 400, "body": { "error": "unsupported check" } }),
    };
    match Command::new(&bin).args(&args).output() {
        Ok(out) => {
            let duration_ms = started.elapsed().as_millis() as u64;
            let ok = out.status.success();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let output = if stdout.is_empty() { stderr } else { stdout };
            let capped: String = output.lines().take(60).collect::<Vec<_>>().join("\n");
            push_run(
                runs,
                json!({
                    "ts": unix_secs(),
                    "tool": "rclone",
                    "action": subcmd,
                    "target": remote,
                    "ok": ok,
                    "duration_ms": duration_ms,
                }),
            );
            json!({
                "status": if ok { 200 } else { 502 },
                "body": {
                    "ok": ok,
                    "remote": remote,
                    "action": subcmd,
                    "duration_ms": duration_ms,
                    "output": capped,
                }
            })
        }
        Err(e) => json!({ "status": 500, "body": { "error": format!("rclone exec failed: {e}") } }),
    }
}

fn handle_http(params: &Value, runs: &mut Vec<Value>) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview(runs) }),
        ("POST", "/rclone-ls") => run_rclone_check("lsd", body, runs),
        ("POST", "/rclone-size") => run_rclone_check("size", body, runs),
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let mut runs: Vec<Value> = Vec::new();

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "backups",
                    "version": env!("CARGO_PKG_VERSION"),
                    "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION
                })),
                error: None,
            },
            "core.health" => RpcResponse {
                id: req.id,
                result: Some(json!({ "status": "ok" })),
                error: None,
            },
            "core.shutdown" => {
                should_exit = true;
                RpcResponse {
                    id: req.id,
                    result: Some(json!({ "ok": true })),
                    error: None,
                }
            }
            "http" => RpcResponse {
                id: req.id,
                result: Some(handle_http(&req.params, &mut runs)),
                error: None,
            },
            other => RpcResponse {
                id: req.id,
                result: None,
                error: Some(RpcError {
                    code: -32601,
                    message: format!("unknown method: {other}"),
                }),
            },
        };
        if encode_frame(&mut writer, &resp).is_err() || should_exit {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_rclone_remote_names() {
        assert_eq!(valid_rclone_remote("b2_prod:"), Ok("b2_prod:".into()));
        assert_eq!(valid_rclone_remote("gdrive-01"), Ok("gdrive-01:".into()));
        assert!(valid_rclone_remote("").is_err());
        assert!(valid_rclone_remote("--config").is_err());
        assert!(valid_rclone_remote("remote/path").is_err());
        assert!(valid_rclone_remote("foo;id").is_err());
        assert!(valid_rclone_remote("a..b:").is_err());
    }
}
