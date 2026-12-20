//! Standalone FerroHelm external module: `databases`.
//!
//! Auto-detects `sqlite3`, `psql`, `mysql`/`mariadb`, and `redis-cli` binaries,
//! reports versions and service status (`postgresql`, `mariadb`, `mysql`,
//! `redis-server`), never reads credentials or `.pgpass`, and offers strictly
//! validated read-only SQLite table inspection and 25-row previews.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const MAX_PATH_LEN: usize = 512;
const MAX_IDENT_LEN: usize = 128;
const MAX_CELL_CHARS: usize = 200;

fn find_tool(name: &str) -> Option<String> {
    #[cfg(unix)]
    {
        for prefix in ["/usr/local/bin", "/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
            let p = format!("{prefix}/{name}");
            if Path::new(&p).is_file() {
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
            text.lines()
                .next()
                .unwrap_or("")
                .trim()
                .chars()
                .take(120)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn systemd_unit_status(unit: &str) -> String {
    let Ok(out) = Command::new("systemctl")
        .args(["show", "-p", "LoadState", "-p", "ActiveState", unit])
        .output()
    else {
        return "unknown".into();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut load_state = "";
    let mut active_state = "";
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("LoadState=") {
            load_state = v.trim();
        } else if let Some(v) = line.strip_prefix("ActiveState=") {
            active_state = v.trim();
        }
    }
    if load_state == "not-found" || load_state.is_empty() {
        "not-found".into()
    } else if active_state.is_empty() {
        "unknown".into()
    } else {
        active_state.to_string()
    }
}

#[cfg(unix)]
fn detect_services() -> Vec<Value> {
    ["postgresql", "mariadb", "mysql", "redis-server"]
        .into_iter()
        .map(|unit| json!({ "unit": unit, "status": systemd_unit_status(unit) }))
        .collect()
}

#[cfg(windows)]
fn detect_services() -> Vec<Value> {
    let script = concat!(
        "$patterns = @{ postgresql='postgresql*'; mariadb='mariadb*'; mysql='mysql*'; 'redis-server'='redis*' }; ",
        "$res = foreach ($k in @('postgresql','mariadb','mysql','redis-server')) { ",
        "  $svc = Get-Service -Name $patterns[$k] -ErrorAction SilentlyContinue | Select-Object -First 1; ",
        "  if ($null -eq $svc) { @{ unit=$k; status='not-found' } } ",
        "  elseif ($svc.Status -eq 'Running') { @{ unit=$k; status='active' } } ",
        "  else { @{ unit=$k; status='inactive' } } ",
        "}; ",
        "$res | ConvertTo-Json -Compress"
    );
    Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_else(|| {
            ["postgresql", "mariadb", "mysql", "redis-server"]
                .into_iter()
                .map(|unit| json!({ "unit": unit, "status": "not-found" }))
                .collect()
        })
}

fn status_for_unit(services: &[Value], unit: &str) -> String {
    services
        .iter()
        .find(|s| s.get("unit").and_then(|u| u.as_str()) == Some(unit))
        .and_then(|s| s.get("status").and_then(|v| v.as_str()))
        .unwrap_or("not-found")
        .to_string()
}

fn overview() -> Value {
    let sqlite_bin = find_tool("sqlite3");
    let psql_bin = find_tool("psql");
    let mysql_bin = find_tool("mysql").or_else(|| find_tool("mariadb"));
    let redis_bin = find_tool("redis-cli");
    let services = detect_services();

    let pg_status = status_for_unit(&services, "postgresql");
    let mariadb_status = status_for_unit(&services, "mariadb");
    let mysql_status = status_for_unit(&services, "mysql");
    let my_combined_status = if mariadb_status == "active" || mysql_status == "active" {
        "active".to_string()
    } else if mariadb_status != "not-found" {
        mariadb_status.clone()
    } else {
        mysql_status.clone()
    };
    let redis_status = status_for_unit(&services, "redis-server");

    let engines = json!([
        {
            "id": "sqlite",
            "name": "SQLite",
            "installed": sqlite_bin.is_some(),
            "binary": sqlite_bin.clone().unwrap_or_default(),
            "version": sqlite_bin.as_deref().map(|b| tool_version(b, &["--version"])).unwrap_or_default(),
            "service_unit": "embedded",
            "service_status": if sqlite_bin.is_some() { "ready" } else { "not-found" },
            "detail": "Read-only CLI inspector supported (no credentials needed)",
        },
        {
            "id": "postgresql",
            "name": "PostgreSQL",
            "installed": psql_bin.is_some(),
            "binary": psql_bin.clone().unwrap_or_default(),
            "version": psql_bin.as_deref().map(|b| tool_version(b, &["--version"])).unwrap_or_default(),
            "service_unit": "postgresql",
            "service_status": pg_status,
            "detail": "Client detection only (.pgpass & passwords are never read)",
        },
        {
            "id": "mysql",
            "name": "MySQL / MariaDB",
            "installed": mysql_bin.is_some(),
            "binary": mysql_bin.clone().unwrap_or_default(),
            "version": mysql_bin.as_deref().map(|b| tool_version(b, &["--version"])).unwrap_or_default(),
            "service_unit": "mariadb / mysql",
            "service_status": my_combined_status,
            "detail": "Client detection only (credentials & .my.cnf are never read)",
        },
        {
            "id": "redis",
            "name": "Redis",
            "installed": redis_bin.is_some(),
            "binary": redis_bin.clone().unwrap_or_default(),
            "version": redis_bin.as_deref().map(|b| tool_version(b, &["--version"])).unwrap_or_default(),
            "service_unit": "redis-server",
            "service_status": redis_status,
            "detail": "Client detection only (passwords & redis.conf are never read)",
        }
    ]);

    json!({
        "source": if cfg!(windows) { "windows-databases" } else { "linux-databases" },
        "pid": std::process::id(),
        "engines": engines,
        "services": services,
    })
}

fn validate_sqlite_path_syntax(raw: &str) -> Result<&str, &'static str> {
    if raw.contains('\0') || raw.chars().any(|c| c.is_control()) {
        return Err("database path contains disallowed characters");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PATH_LEN {
        return Err("database path must be 1-512 characters");
    }
    if trimmed.starts_with('-') {
        return Err("database path contains disallowed characters");
    }
    if trimmed.contains("..") {
        return Err("parent directory traversal ('..') is not allowed");
    }
    let p = Path::new(trimmed);
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("parent directory traversal ('..') is not allowed");
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.ends_with(".db") || lower.ends_with(".sqlite") || lower.ends_with(".sqlite3")) {
        return Err("path must end with .db, .sqlite, or .sqlite3");
    }
    Ok(trimmed)
}

fn validate_sqlite_path(raw: &str) -> Result<PathBuf, (u16, &'static str)> {
    let clean = validate_sqlite_path_syntax(raw).map_err(|e| (400, e))?;
    let path = PathBuf::from(clean);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| (404, "database file not found"))?;
    if meta.file_type().is_symlink() {
        return Err((400, "symlinks are not allowed"));
    }
    if !meta.file_type().is_file() {
        return Err((400, "path must point to a regular file"));
    }
    Ok(path)
}

fn validate_sqlite_ident(raw: &str) -> Result<&str, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_IDENT_LEN {
        return Err("table name must be 1-128 characters");
    }
    if trimmed.starts_with('-') || trimmed.contains("..") {
        return Err("invalid table name");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("table name must contain only ASCII letters, digits, or '_'");
    }
    Ok(trimmed)
}

fn cap_cell_value(val: Value) -> Value {
    match val {
        Value::String(s) => {
            if s.chars().count() > MAX_CELL_CHARS {
                let mut truncated: String = s.chars().take(MAX_CELL_CHARS).collect();
                truncated.push('…');
                Value::String(truncated)
            } else {
                Value::String(s)
            }
        }
        other => other,
    }
}

fn run_sqlite_json(path: &Path, sql: &str) -> Result<Vec<Value>, (u16, String)> {
    let Some(bin) = find_tool("sqlite3") else {
        return Err((404, "sqlite3 binary is not installed".into()));
    };
    let path_str = path.to_string_lossy();
    let out = Command::new(&bin)
        .args(["-readonly", "-json", path_str.as_ref(), sql])
        .output()
        .map_err(|e| (500, format!("failed to run sqlite3: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let short: String = stderr.chars().take(240).collect();
        return Err((
            502,
            if short.is_empty() {
                "sqlite3 query failed".into()
            } else {
                short
            },
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| (502, format!("sqlite3 returned invalid JSON (requires sqlite3 >= 3.33): {e}")))?;
    match parsed {
        Value::Array(rows) => Ok(rows),
        _ => Err((502, "unexpected sqlite3 JSON output format".into())),
    }
}

fn sqlite_inspect(body: &Value) -> Value {
    let raw_path = body.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let path = match validate_sqlite_path(raw_path) {
        Ok(p) => p,
        Err((code, msg)) => return json!({ "status": code, "body": { "error": msg } }),
    };
    let sql = "SELECT name, type FROM sqlite_master WHERE type IN ('table','view') ORDER BY name LIMIT 100;";
    match run_sqlite_json(&path, sql) {
        Ok(tables) => json!({
            "status": 200,
            "body": {
                "path": path.to_string_lossy(),
                "tables": tables,
            }
        }),
        Err((code, msg)) => json!({ "status": code, "body": { "error": msg } }),
    }
}

fn sqlite_preview(body: &Value) -> Value {
    let raw_path = body.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let raw_table = body.get("table").and_then(|v| v.as_str()).unwrap_or("");
    let path = match validate_sqlite_path(raw_path) {
        Ok(p) => p,
        Err((code, msg)) => return json!({ "status": code, "body": { "error": msg } }),
    };
    let table = match validate_sqlite_ident(raw_table) {
        Ok(t) => t,
        Err(msg) => return json!({ "status": 400, "body": { "error": msg } }),
    };
    let sql = format!("SELECT * FROM \"{table}\" LIMIT 25;");
    match run_sqlite_json(&path, &sql) {
        Ok(raw_rows) => {
            let mut columns: Vec<String> = Vec::new();
            let mut rows = Vec::with_capacity(raw_rows.len());
            for row in raw_rows {
                if let Value::Object(map) = row {
                    let mut clean = serde_json::Map::with_capacity(map.len());
                    for (k, v) in map {
                        if !columns.iter().any(|c| c == &k) {
                            columns.push(k.clone());
                        }
                        clean.insert(k, cap_cell_value(v));
                    }
                    rows.push(Value::Object(clean));
                }
            }
            json!({
                "status": 200,
                "body": {
                    "path": path.to_string_lossy(),
                    "table": table,
                    "columns": columns,
                    "rows": rows,
                }
            })
        }
        Err((code, msg)) => json!({ "status": code, "body": { "error": msg } }),
    }
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        ("POST", "/sqlite/inspect") => sqlite_inspect(body),
        ("POST", "/sqlite/preview") => sqlite_preview(body),
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "databases",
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
                result: Some(handle_http(&req.params)),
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
    fn validates_sqlite_identifiers() {
        assert_eq!(validate_sqlite_ident("users"), Ok("users"));
        assert_eq!(validate_sqlite_ident("order_items_2"), Ok("order_items_2"));
        assert_eq!(validate_sqlite_ident("_meta"), Ok("_meta"));

        let long_name = "a".repeat(MAX_IDENT_LEN + 1);
        for bad in [
            "",
            "-flag",
            "users; DROP TABLE users",
            "a\"b",
            "a.b",
            "a-b",
            "../x",
            "table name",
            "t\0x",
            "café",
            long_name.as_str(),
        ] {
            assert!(validate_sqlite_ident(bad).is_err(), "expected reject: {bad}");
        }
    }

    #[test]
    fn validates_sqlite_path_syntax() {
        assert!(validate_sqlite_path_syntax("/var/lib/app/data.db").is_ok());
        assert!(validate_sqlite_path_syntax("C:\\data\\test.sqlite3").is_ok());
        assert!(validate_sqlite_path_syntax("relative/cache.SQLITE").is_ok());

        for bad in [
            "",
            "-readonly.db",
            "../secret.db",
            "/var/lib/../etc/app.db",
            "/etc/passwd",
            "/tmp/notes.txt",
            "/tmp/app.db\0.txt",
            "/tmp/app.db\n",
        ] {
            assert!(validate_sqlite_path_syntax(bad).is_err(), "expected reject: {bad}");
        }
    }

    #[test]
    fn validates_sqlite_path_checks_file_type() {
        let dir = std::env::temp_dir().join(format!("fh-db-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let db_file = dir.join("sample.db");
        std::fs::write(&db_file, b"").expect("write");
        assert!(validate_sqlite_path(&db_file.to_string_lossy()).is_ok());

        let subdir = dir.join("fake.db");
        std::fs::create_dir_all(&subdir).expect("mkdir sub");
        assert!(validate_sqlite_path(&subdir.to_string_lossy()).is_err());

        let missing = dir.join("missing.sqlite");
        assert_eq!(
            validate_sqlite_path(&missing.to_string_lossy()).unwrap_err().0,
            404
        );

        #[cfg(unix)]
        {
            let link = dir.join("link.db");
            std::os::unix::fs::symlink(&db_file, &link).expect("symlink");
            assert_eq!(
                validate_sqlite_path(&link.to_string_lossy()).unwrap_err().0,
                400
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_long_preview_cells() {
        let long = "x".repeat(MAX_CELL_CHARS + 50);
        let capped = cap_cell_value(Value::String(long));
        let s = capped.as_str().expect("string");
        assert_eq!(s.chars().count(), MAX_CELL_CHARS + 1);
        assert!(s.ends_with('…'));
        assert_eq!(cap_cell_value(json!(42)), json!(42));
    }
}
