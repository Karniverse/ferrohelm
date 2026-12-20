//! Standalone FerroHelm external module: `scripts`.
//!
//! Runs strictly allowlisted, Ed25519-verified `argv` runbooks only — NEVER arbitrary
//! shell commands. Every runbook signature is verified against the compact canonical
//! JSON encoding of `argv` (`serde_json::to_vec(&runbook.argv)`) using
//! `ferrohelm_sdk::verify::verify_bundle_signature` both at registration and immediately
//! before execution.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use ferrohelm_sdk::verify::verify_bundle_signature;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_RUNBOOKS: usize = 100;
const MAX_RECENT_RUNS: usize = 25;
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 300;

const FORBIDDEN_INTERPRETERS: &[&str] = &[
    "sh",
    "bash",
    "dash",
    "ash",
    "zsh",
    "ksh",
    "csh",
    "tcsh",
    "fish",
    "powershell",
    "pwsh",
    "cmd",
    "command",
    "wscript",
    "cscript",
    "mshta",
    "env",
    "busybox",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Runbook {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    argv: Vec<String>,
    sha256_hex: String,
    signature_hex: String,
    #[serde(default = "default_timeout_secs")]
    timeout_secs: u64,
}

fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RunRecord {
    ts: u64,
    id: String,
    name: String,
    ok: bool,
    exit_code: Option<i32>,
    timed_out: bool,
    duration_ms: u64,
    stdout: String,
    stderr: String,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(k) == key {
            return Some(percent_decode(v));
        }
    }
    None
}

fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FH_STATE_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    std::env::temp_dir().join("ferrohelm-scripts")
}

fn runbooks_path() -> PathBuf {
    state_dir().join("runbooks.json")
}

fn trusted_keys_path() -> PathBuf {
    state_dir().join("trusted_keys.json")
}

fn load_trusted_keys() -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(trusted_keys_path()) else {
        return Vec::new();
    };
    if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) {
        return list
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Ok(obj) = serde_json::from_str::<Value>(&raw) {
        if let Some(arr) = obj.get("keys").and_then(|v| v.as_array()) {
            return arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    Vec::new()
}

fn load_runbooks() -> Vec<Runbook> {
    let Ok(raw) = std::fs::read_to_string(runbooks_path()) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<Runbook>>(&raw).unwrap_or_default()
}

fn save_runbooks(items: &[Runbook]) -> Result<(), String> {
    let dir = state_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed creating state dir: {e}"))?;
    let target = runbooks_path();
    let tmp = dir.join("runbooks.json.tmp");
    let encoded = serde_json::to_vec_pretty(items).map_err(|e| format!("serialize error: {e}"))?;
    std::fs::write(&tmp, encoded).map_err(|e| format!("write temp runbooks failed: {e}"))?;
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename runbooks failed: {e}")
    })
}

fn validate_runbook_id(id: &str) -> Result<(), &'static str> {
    if id.is_empty() || id.len() > 64 || id.starts_with('-') {
        return Err("runbook id must be 1-64 chars and not start with '-'");
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("runbook id may only contain lowercase letters, digits, '-', and '_'");
    }
    Ok(())
}

fn is_forbidden_interpreter(exe: &str) -> bool {
    let base = exe.rsplit(['/', '\\']).next().unwrap_or(exe);
    let lower = base.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .or_else(|| lower.strip_suffix(".com"))
        .unwrap_or(&lower);
    FORBIDDEN_INTERPRETERS.contains(&stem)
}

fn has_shell_metachar(s: &str) -> bool {
    s.bytes().any(|b| {
        matches!(
            b,
            b'\0'
                | b'\r'
                | b'\n'
                | b';'
                | b'&'
                | b'|'
                | b'`'
                | b'$'
                | b'<'
                | b'>'
                | b'('
                | b')'
                | b'{'
                | b'}'
                | b'*'
                | b'?'
                | b'\''
                | b'"'
        )
    })
}

fn is_supported_absolute_exe(exe: &str) -> bool {
    if exe.starts_with('/') && !exe.starts_with("//") {
        return true;
    }
    let bytes = exe.as_bytes();
    if bytes.len() >= 4
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    false
}

fn validate_runbook_argv(argv: &[String]) -> Result<(), &'static str> {
    if argv.is_empty() {
        return Err("argv must be non-empty");
    }
    if argv.len() > 64 {
        return Err("argv exceeds 64 arguments");
    }
    let exe = argv[0].trim();
    if exe.is_empty() || exe != argv[0] {
        return Err("executable path must be non-empty without leading/trailing whitespace");
    }
    if !is_supported_absolute_exe(exe) {
        return Err("executable path must be absolute");
    }
    if has_shell_metachar(exe) {
        return Err("executable path contains forbidden shell metacharacters");
    }
    if exe.split(['/', '\\']).any(|seg| seg == "..") {
        return Err("executable path must not contain '..' traversal");
    }
    if is_forbidden_interpreter(exe) {
        return Err("shell interpreters (sh, bash, powershell, cmd, etc.) are strictly forbidden");
    }
    for arg in &argv[1..] {
        if arg.contains('\0') {
            return Err("argv entries must not contain NUL bytes");
        }
    }
    Ok(())
}

fn is_hex_len(s: &str, expected_len: usize) -> bool {
    let t = s.trim();
    t.len() == expected_len && t.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_runbook(rb: &Runbook) -> Result<(), &'static str> {
    validate_runbook_id(&rb.id)?;
    if rb.name.trim().is_empty() || rb.name.len() > 80 {
        return Err("runbook name must be 1-80 characters");
    }
    if rb.description.len() > 240 {
        return Err("runbook description exceeds 240 characters");
    }
    if rb.timeout_secs == 0 || rb.timeout_secs > MAX_TIMEOUT_SECS {
        return Err("timeout_secs must be between 1 and 300");
    }
    validate_runbook_argv(&rb.argv)?;
    if !is_hex_len(&rb.sha256_hex, 64) {
        return Err("sha256_hex must be 64 hex characters");
    }
    if !is_hex_len(&rb.signature_hex, 128) {
        return Err("signature_hex must be 128 hex characters (Ed25519 signature)");
    }
    Ok(())
}

fn canonical_argv_bytes(argv: &[String]) -> Result<Vec<u8>, String> {
    serde_json::to_vec(argv).map_err(|e| format!("canonical argv serialization error: {e}"))
}

fn verify_runbook(rb: &Runbook, trusted_keys: &[String]) -> Result<String, String> {
    validate_runbook(rb).map_err(str::to_string)?;
    let payload = canonical_argv_bytes(&rb.argv)?;
    verify_bundle_signature(&payload, &rb.sha256_hex, &rb.signature_hex, trusted_keys)
}

fn read_capped<R: Read>(mut reader: R, limit: usize) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < limit {
                    let keep = (limit - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..keep]);
                    if keep < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if truncated {
        text.push_str("\n...[output truncated at 64 KiB]");
    }
    text
}

fn execute_runbook(rb: &Runbook) -> Result<RunRecord, String> {
    let exe_path = Path::new(&rb.argv[0]);
    let started = Instant::now();
    let mut child = Command::new(exe_path)
        .args(&rb.argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed executing '{}': {e}", rb.argv[0]))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let out_thread = stdout_pipe.map(|p| std::thread::spawn(move || read_capped(p, MAX_OUTPUT_BYTES)));
    let err_thread = stderr_pipe.map(|p| std::thread::spawn(move || read_capped(p, MAX_OUTPUT_BYTES)));

    let timeout = Duration::from_secs(rb.timeout_secs.clamp(1, MAX_TIMEOUT_SECS));
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break None,
        }
    };

    let duration_ms = started.elapsed().as_millis() as u64;
    let stdout = out_thread
        .and_then(|t| t.join().ok())
        .unwrap_or_default();
    let stderr = err_thread
        .and_then(|t| t.join().ok())
        .unwrap_or_default();
    let exit_code = status.and_then(|s| s.code());
    let ok = !timed_out && status.is_some_and(|s| s.success());

    Ok(RunRecord {
        ts: now_unix_secs(),
        id: rb.id.clone(),
        name: rb.name.clone(),
        ok,
        exit_code,
        timed_out,
        duration_ms,
        stdout,
        stderr,
    })
}

fn overview(recent_runs: &[RunRecord]) -> Value {
    let trusted = load_trusted_keys();
    let fingerprints: Vec<String> = trusted
        .iter()
        .map(|k| {
            let short: String = k.chars().take(12).collect();
            format!("{short}...")
        })
        .collect();
    let runbooks = load_runbooks();

    json!({
        "source": if cfg!(unix) { "linux-scripts" } else { "windows-scripts" },
        "pid": std::process::id(),
        "state_dir": state_dir().to_string_lossy(),
        "trusted_keys_path": trusted_keys_path().to_string_lossy(),
        "trusted_keys_count": trusted.len(),
        "trusted_key_fingerprints": fingerprints,
        "runbooks": runbooks,
        "recent_runs": recent_runs,
    })
}

fn register_runbook(body: &Value) -> Value {
    let rb: Runbook = match serde_json::from_value(body.clone()) {
        Ok(r) => r,
        Err(e) => return json!({ "status": 400, "body": { "error": format!("invalid runbook payload: {e}") } }),
    };

    if let Err(e) = validate_runbook(&rb) {
        return json!({ "status": 400, "body": { "error": e } });
    }

    let trusted = load_trusted_keys();
    if let Err(e) = verify_runbook(&rb, &trusted) {
        return json!({ "status": 403, "body": { "error": format!("signature verification rejected: {e}") } });
    }

    let mut items = load_runbooks();
    if items.len() >= MAX_RUNBOOKS {
        return json!({ "status": 400, "body": { "error": "maximum runbook limit reached (100)" } });
    }
    if items.iter().any(|existing| existing.id == rb.id) {
        return json!({ "status": 409, "body": { "error": format!("runbook '{}' already exists; delete it first to replace", rb.id) } });
    }

    items.push(rb.clone());
    match save_runbooks(&items) {
        Ok(()) => json!({ "status": 200, "body": { "ok": true, "runbook": rb } }),
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

fn delete_runbook(query: &str) -> Value {
    let id = query_param(query, "id").unwrap_or_default();
    if let Err(e) = validate_runbook_id(&id) {
        return json!({ "status": 400, "body": { "error": e } });
    }

    let mut items = load_runbooks();
    let before = items.len();
    items.retain(|r| r.id != id);
    if items.len() == before {
        return json!({ "status": 404, "body": { "error": format!("runbook '{id}' not found") } });
    }

    match save_runbooks(&items) {
        Ok(()) => json!({ "status": 200, "body": { "ok": true, "deleted": id } }),
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

fn run_runbook(body: &Value, recent_runs: &mut Vec<RunRecord>) -> Value {
    let id = body.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
    if let Err(e) = validate_runbook_id(id) {
        return json!({ "status": 400, "body": { "error": e } });
    }

    let items = load_runbooks();
    let Some(rb) = items.into_iter().find(|r| r.id == id) else {
        return json!({ "status": 404, "body": { "error": format!("runbook '{id}' not found") } });
    };

    let trusted = load_trusted_keys();
    if let Err(e) = verify_runbook(&rb, &trusted) {
        return json!({ "status": 403, "body": { "error": format!("refusing to execute unverified runbook: {e}") } });
    }

    match execute_runbook(&rb) {
        Ok(record) => {
            recent_runs.insert(0, record.clone());
            recent_runs.truncate(MAX_RECENT_RUNS);
            json!({ "status": 200, "body": { "ok": true, "run": record } })
        }
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

fn handle_http(params: &Value, recent_runs: &mut Vec<RunRecord>) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview(recent_runs) }),
        ("POST", "/runbooks") => register_runbook(body),
        ("DELETE", "/runbooks") => delete_runbook(query),
        ("POST", "/run") => run_runbook(body, recent_runs),
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let mut recent_runs: Vec<RunRecord> = Vec::new();

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "scripts",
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
                result: Some(handle_http(&req.params, &mut recent_runs)),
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
    fn rejects_shell_interpreters_and_unsafe_paths() {
        let bad_cases: &[&[&str]] = &[
            &[],
            &["sh", "-c", "id"],
            &["/bin/sh", "-c", "id"],
            &["/bin/bash", "-c", "id"],
            &["/usr/bin/dash", "-c", "id"],
            &["/usr/bin/zsh", "-c", "id"],
            &["/usr/bin/pwsh", "-Command", "Get-Date"],
            &["C:\\Windows\\System32\\cmd.exe", "/c", "whoami"],
            &["C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", "-c", "ls"],
            &["/usr/bin/env", "sh", "-c", "id"],
            &["/usr/bin/busybox", "sh"],
            &["uptime"],
            &["/bin/echo;id"],
            &["/bin/ec|ho"],
            &["/usr/bin/../bin/sh"],
            &["/usr/bin/../bin/echo"],
        ];
        for case in bad_cases {
            let argv: Vec<String> = case.iter().map(|s| (*s).to_string()).collect();
            assert!(
                validate_runbook_argv(&argv).is_err(),
                "expected rejection for argv={argv:?}"
            );
        }

        assert!(validate_runbook_argv(&["/bin/echo".into(), "hello".into()]).is_ok());
        assert!(validate_runbook_argv(&["/usr/bin/uptime".into()]).is_ok());
        assert!(validate_runbook_argv(&["C:\\Program Files\\Ops\\check.exe".into()]).is_ok());
    }

    #[test]
    fn verifies_ed25519_signed_runbook_and_rejects_tamper() {
        // Test vector for canonical argv JSON `["/bin/echo","hello"]` signed with Ed25519.
        let pk = "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c".to_string();
        let sha = "55632886bde43a1a89f4d8e929780b99aec8075bdff68d5c0d40a24da3009456".to_string();
        let sig = "d36e5b66c7455978134b54b648acccc7adad3d60c59995be5e6344eea69825f136a418996521182ecec869b86b5760cbf3348df19d9a76c7b0fa956cd9a56201".to_string();

        let rb = Runbook {
            id: "echo-hello".into(),
            name: "Echo Hello".into(),
            description: "Signed smoke test runbook".into(),
            argv: vec!["/bin/echo".into(), "hello".into()],
            sha256_hex: sha.clone(),
            signature_hex: sig.clone(),
            timeout_secs: 15,
        };
        assert_eq!(canonical_argv_bytes(&rb.argv).unwrap(), br#"["/bin/echo","hello"]"#);
        assert!(verify_runbook(&rb, std::slice::from_ref(&pk)).is_ok());

        // Reject missing trusted keys.
        assert!(verify_runbook(&rb, &[]).is_err());

        // Reject tampered argv.
        let mut tampered = rb.clone();
        tampered.argv = vec!["/bin/echo".into(), "evil".into()];
        assert!(verify_runbook(&tampered, std::slice::from_ref(&pk)).is_err());

        // Reject wrong trusted key.
        let wrong_pk = "0000000000000000000000000000000000000000000000000000000000000000".to_string();
        assert!(verify_runbook(&rb, &[wrong_pk]).is_err());

        // Reject shell interpreter even if a signature/hash field is provided.
        let mut shell_rb = rb;
        shell_rb.argv = vec!["/bin/sh".into(), "-c".into(), "id".into()];
        assert!(verify_runbook(&shell_rb, &[pk]).is_err());
    }

    #[test]
    fn id_and_query_parsing() {
        assert!(validate_runbook_id("health-check_1").is_ok());
        assert!(validate_runbook_id("").is_err());
        assert!(validate_runbook_id("../evil").is_err());
        assert!(validate_runbook_id("BadCase").is_err());
        assert_eq!(query_param("id=echo-hello&x=1", "id"), Some("echo-hello".to_string()));
        assert_eq!(query_param("a=1", "id"), None);
    }
}
