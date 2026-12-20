//! Standalone FerroHelm external module: `mail`.
//!
//! Inspects Postfix and Dovecot status, non-secret configuration summaries,
//! syntax checks, and Postfix mail queue entries on Linux. Queue mutations
//! execute strictly via `ferrohelm-helper` (`HelperOp::MailQueueAction`).

#[cfg(any(unix, test))]
use ferrohelm_sdk::helper::{MailQueueVerb, validate_queue_id};
#[cfg(unix)]
use ferrohelm_sdk::helper::HelperOp;
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
#[cfg(unix)]
use std::process::Command;

#[cfg(any(unix, test))]
const SAFE_POSTCONF_KEYS: &[&str] = &[
    "myhostname",
    "mydomain",
    "myorigin",
    "mydestination",
    "relayhost",
    "inet_interfaces",
    "inet_protocols",
    "mynetworks",
    "message_size_limit",
    "mailbox_size_limit",
    "smtpd_tls_security_level",
    "smtp_tls_security_level",
    "smtpd_sasl_auth_enable",
    "smtpd_sasl_type",
    "smtpd_banner",
    "home_mailbox",
    "virtual_transport",
    "compatibility_level",
];

#[cfg(any(unix, test))]
const SAFE_DOVECONF_KEYS: &[&str] = &[
    "protocols",
    "listen",
    "mail_location",
    "auth_mechanisms",
    "disable_plaintext_auth",
    "ssl",
    "ssl_min_protocol",
    "default_process_limit",
    "mail_privileged_group",
    "first_valid_uid",
    "postmaster_address",
    "hostname",
];

#[cfg(unix)]
const MAX_OUTPUT_BYTES: usize = 16 * 1024;
#[cfg(any(unix, test))]
const MAX_QUEUE_ITEMS: usize = 200;

#[cfg(any(unix, test))]
fn filter_postconf(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if SAFE_POSTCONF_KEYS.contains(&key) {
            out.push((key.to_string(), v.trim().to_string()));
        }
    }
    out
}

#[cfg(any(unix, test))]
fn filter_doveconf(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut depth: usize = 0;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if depth == 0 && !trimmed.contains('{') && !trimmed.contains('}') {
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                if SAFE_DOVECONF_KEYS.contains(&key) {
                    out.push((key.to_string(), v.trim().to_string()));
                }
            }
        }
        for ch in trimmed.chars() {
            match ch {
                '{' => depth = depth.saturating_add(1),
                '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    out
}

#[cfg(any(unix, test))]
fn parse_postqueue_json(raw: &str) -> Vec<Value> {
    let mut items = Vec::new();
    for line in raw.lines() {
        if items.len() >= MAX_QUEUE_ITEMS {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if !v.is_object() {
            continue;
        }
        let queue_id = v.get("queue_id").and_then(|x| x.as_str()).unwrap_or("");
        if queue_id.is_empty() {
            continue;
        }
        let recipients: Vec<Value> = v
            .get("recipients")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|r| {
                        json!({
                            "address": r.get("address").and_then(|x| x.as_str()).unwrap_or(""),
                            "delay_reason": r.get("delay_reason").and_then(|x| x.as_str()).unwrap_or(""),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        items.push(json!({
            "queue_id": queue_id,
            "queue_name": v.get("queue_name").and_then(|x| x.as_str()).unwrap_or(""),
            "arrival_time": v.get("arrival_time").and_then(|x| x.as_i64()).unwrap_or(0),
            "message_size": v.get("message_size").and_then(|x| x.as_u64()).unwrap_or(0),
            "sender": v.get("sender").and_then(|x| x.as_str()).unwrap_or(""),
            "recipients": recipients,
        }));
    }
    items
}

#[cfg(any(unix, test))]
fn parse_queue_action(queue_id: &str, action: &str) -> Result<(String, MailQueueVerb), &'static str> {
    let verb = match action {
        "flush" => MailQueueVerb::Flush,
        "hold" => MailQueueVerb::Hold,
        "release" => MailQueueVerb::Release,
        "delete" => MailQueueVerb::Delete,
        _ => return Err("unsupported queue action (expected flush, hold, release, or delete)"),
    };
    let effective_id = if verb == MailQueueVerb::Flush && queue_id.is_empty() {
        "ALL"
    } else {
        queue_id
    };
    validate_queue_id(effective_id)?;
    if verb != MailQueueVerb::Flush && effective_id == "ALL" {
        return Err("'ALL' queue id is only permitted for flush");
    }
    Ok((effective_id.to_string(), verb))
}

#[cfg(unix)]
fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n...(truncated)", &s[..end])
}

#[cfg(unix)]
fn find_bin_opt(names: &[&str]) -> Option<String> {
    for name in names {
        for prefix in [
            "/usr/local/sbin",
            "/usr/local/bin",
            "/usr/sbin",
            "/sbin",
            "/usr/bin",
            "/bin",
        ] {
            let p = format!("{prefix}/{name}");
            if std::path::Path::new(&p).is_file() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(unix)]
fn helper_rpc(op: HelperOp, timeout_secs: u64) -> Result<Value, String> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let sock_path = std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ferrohelm-helper socket not configured (FH_HELPER_SOCKET unset)".to_string())?;
    let mut stream = UnixStream::connect(&sock_path)
        .map_err(|e| format!("ferrohelm-helper unavailable at {sock_path}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(timeout_secs)));
    let mut reader = stream.try_clone().map_err(|e| e.to_string())?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| e.to_string())?,
    };
    encode_frame(&mut stream, &req).map_err(|e| format!("helper write error: {e}"))?;
    let resp: RpcResponse = decode_frame(&mut reader).map_err(|e| format!("helper read error: {e}"))?;
    if let Some(err) = resp.error {
        return Err(err.message);
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(unix)]
fn helper_available() -> bool {
    helper_rpc(HelperOp::Ping, 2).is_ok()
}

#[cfg(unix)]
fn cmd_first_line(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn systemd_state(units: &[&str]) -> (String, String, String) {
    for unit in units {
        if let Ok(out) = Command::new("systemctl")
            .args([
                "show",
                "--property=LoadState,ActiveState,SubState",
                unit,
            ])
            .output()
        {
            if !out.status.success() {
                continue;
            }
            let text = String::from_utf8_lossy(&out.stdout);
            let mut load = "";
            let mut active = "";
            let mut sub = "";
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("LoadState=") {
                    load = v;
                } else if let Some(v) = line.strip_prefix("ActiveState=") {
                    active = v;
                } else if let Some(v) = line.strip_prefix("SubState=") {
                    sub = v;
                }
            }
            if load != "not-found" && !active.is_empty() {
                return (unit.to_string(), active.to_string(), sub.to_string());
            }
        }
    }
    (
        units.first().copied().unwrap_or("").to_string(),
        "not-found".to_string(),
        String::new(),
    )
}

#[cfg(unix)]
fn kv_json(pairs: Vec<(String, String)>) -> Vec<Value> {
    pairs
        .into_iter()
        .map(|(k, v)| json!({ "key": k, "value": v }))
        .collect()
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_available();

    let postfix_bin = find_bin_opt(&["postfix"]);
    let postconf_bin = find_bin_opt(&["postconf"]);
    let postqueue_bin = find_bin_opt(&["postqueue"]);
    let (pf_unit, pf_active, pf_sub) = systemd_state(&["postfix.service"]);
    let pf_version = postconf_bin
        .as_deref()
        .map(|b| cmd_first_line(b, &["-d", "mail_version"]))
        .unwrap_or_default();
    let pf_config = postconf_bin
        .as_deref()
        .and_then(|b| Command::new(b).arg("-n").output().ok())
        .filter(|o| o.status.success())
        .map(|o| kv_json(filter_postconf(&String::from_utf8_lossy(&o.stdout))))
        .unwrap_or_default();

    let (queue_items, queue_error) = match postqueue_bin.as_deref() {
        Some(b) => match Command::new(b).arg("-j").output() {
            Ok(o) if o.status.success() => (
                parse_postqueue_json(&String::from_utf8_lossy(&o.stdout)),
                String::new(),
            ),
            Ok(o) => (
                Vec::new(),
                String::from_utf8_lossy(&o.stderr).trim().to_string(),
            ),
            Err(e) => (Vec::new(), format!("postqueue exec failed: {e}")),
        },
        None => (Vec::new(), String::new()),
    };

    let dovecot_bin = find_bin_opt(&["dovecot"]);
    let doveconf_bin = find_bin_opt(&["doveconf"]);
    let doveadm_bin = find_bin_opt(&["doveadm"]);
    let (dc_unit, dc_active, dc_sub) = systemd_state(&["dovecot.service"]);
    let dc_version = dovecot_bin
        .as_deref()
        .map(|b| cmd_first_line(b, &["--version"]))
        .unwrap_or_default();
    let dc_config = doveconf_bin
        .as_deref()
        .and_then(|b| Command::new(b).arg("-n").output().ok())
        .filter(|o| o.status.success())
        .map(|o| kv_json(filter_doveconf(&String::from_utf8_lossy(&o.stdout))))
        .unwrap_or_default();
    let dc_sessions = doveadm_bin
        .as_deref()
        .and_then(|b| Command::new(b).arg("who").output().ok())
        .filter(|o| o.status.success())
        .map(|o| truncate_utf8(String::from_utf8_lossy(&o.stdout).trim(), MAX_OUTPUT_BYTES))
        .unwrap_or_default();

    json!({
        "source": "linux-mail",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "postfix": {
            "installed": postfix_bin.is_some() || postqueue_bin.is_some() || pf_active != "not-found",
            "binary": postfix_bin.unwrap_or_default(),
            "version": pf_version,
            "service_unit": pf_unit,
            "active_state": pf_active,
            "sub_state": pf_sub,
            "config": pf_config,
            "queue": queue_items,
            "queue_error": queue_error,
        },
        "dovecot": {
            "installed": dovecot_bin.is_some() || doveconf_bin.is_some() || dc_active != "not-found",
            "binary": dovecot_bin.unwrap_or_default(),
            "version": dc_version,
            "service_unit": dc_unit,
            "active_state": dc_active,
            "sub_state": dc_sub,
            "config": dc_config,
            "sessions": dc_sessions,
        },
    })
}

#[cfg(unix)]
fn queue_action(body: &Value) -> Value {
    let raw_id = body.get("queue_id").and_then(|v| v.as_str()).unwrap_or("").trim();
    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();

    let (queue_id, verb) = match parse_queue_action(raw_id, action) {
        Ok(pair) => pair,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };

    match helper_rpc(HelperOp::MailQueueAction { queue_id, action: verb }, 12) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

#[cfg(unix)]
fn run_validate(body: &Value) -> Value {
    let server = body.get("server").and_then(|v| v.as_str()).unwrap_or("").trim();
    match server {
        "postfix" => {
            let label = "postfix check";
            let Some(bin) = find_bin_opt(&["postfix"]) else {
                return json!({
                    "status": 404,
                    "body": { "ok": false, "command": label, "output": "postfix not installed" }
                });
            };
            match Command::new(&bin).arg("check").output() {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let combined = truncate_utf8(format!("{stdout}{stderr}").trim(), MAX_OUTPUT_BYTES);
                    json!({
                        "status": 200,
                        "body": {
                            "ok": out.status.success(),
                            "exit_code": out.status.code(),
                            "command": label,
                            "output": combined,
                        }
                    })
                }
                Err(e) => json!({
                    "status": 500,
                    "body": { "ok": false, "command": label, "output": format!("exec failed: {e}") }
                }),
            }
        }
        "dovecot" => {
            let label = "doveconf -n";
            let Some(bin) = find_bin_opt(&["doveconf"]) else {
                return json!({
                    "status": 404,
                    "body": { "ok": false, "command": label, "output": "doveconf not installed" }
                });
            };
            match Command::new(&bin).arg("-n").output() {
                Ok(out) => {
                    let output = if out.status.success() {
                        let safe = filter_doveconf(&String::from_utf8_lossy(&out.stdout));
                        let summary: Vec<String> = safe
                            .iter()
                            .map(|(k, v)| format!("{k} = {v}"))
                            .collect();
                        if summary.is_empty() {
                            "syntax OK (no safe top-level keys reported)".to_string()
                        } else {
                            format!(
                                "syntax OK ({} safe top-level keys shown)\n{}",
                                summary.len(),
                                summary.join("\n")
                            )
                        }
                    } else {
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        let stdout = String::from_utf8_lossy(&out.stdout);
                        let detail = if stderr.trim().is_empty() { stdout } else { stderr };
                        truncate_utf8(detail.trim(), MAX_OUTPUT_BYTES)
                    };
                    json!({
                        "status": 200,
                        "body": {
                            "ok": out.status.success(),
                            "exit_code": out.status.code(),
                            "command": label,
                            "output": output,
                        }
                    })
                }
                Err(e) => json!({
                    "status": 500,
                    "body": { "ok": false, "command": label, "output": format!("exec failed: {e}") }
                }),
            }
        }
        _ => json!({
            "status": 400,
            "body": { "error": "unsupported server (expected 'postfix' or 'dovecot')" }
        }),
    }
}

#[cfg(windows)]
fn overview() -> Value {
    json!({
        "source": "windows-mail",
        "pid": std::process::id(),
        "helper_available": false,
        "note": "Postfix and Dovecot are Linux MTA/IMAP services. Safe config inspection, syntax checks, and mail queue actions run on Linux hosts with ferrohelm-helper.",
        "postfix": {
            "installed": false,
            "binary": "",
            "version": "",
            "service_unit": "postfix.service",
            "active_state": "unsupported",
            "sub_state": "",
            "config": [],
            "queue": [],
            "queue_error": "",
        },
        "dovecot": {
            "installed": false,
            "binary": "",
            "version": "",
            "service_unit": "dovecot.service",
            "active_state": "unsupported",
            "sub_state": "",
            "config": [],
            "sessions": "",
        },
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        #[cfg(unix)]
        ("POST", "/queue-action") => queue_action(_body),
        #[cfg(unix)]
        ("POST", "/validate") => run_validate(_body),
        #[cfg(not(unix))]
        ("POST", "/queue-action") | ("POST", "/validate") => {
            json!({ "status": 501, "body": { "error": "mail queue and MTA validation are Linux-only" } })
        }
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
                    "id": "mail",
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
    fn safe_postconf_key_filter() {
        let sample = "\
myhostname = mail.example.org
mydomain = example.org
relayhost = [smtp.upstream.test]:587
inet_interfaces = all
smtpd_tls_security_level = may
smtp_sasl_password_maps = hash:/etc/postfix/sasl_passwd
smtpd_tls_key_file = /etc/letsencrypt/live/mail/privkey.pem
virtual_mailbox_maps = pgsql:/etc/postfix/pgsql-mail.cf
mysecret_token = supersecret
";
        let filtered = filter_postconf(sample);
        assert_eq!(
            filtered,
            vec![
                ("myhostname".to_string(), "mail.example.org".to_string()),
                ("mydomain".to_string(), "example.org".to_string()),
                ("relayhost".to_string(), "[smtp.upstream.test]:587".to_string()),
                ("inet_interfaces".to_string(), "all".to_string()),
                ("smtpd_tls_security_level".to_string(), "may".to_string()),
            ]
        );
    }

    #[test]
    fn safe_doveconf_key_filter() {
        let sample = "\
protocols = imap lmtp
listen = *, ::
ssl = required
ssl_key = </etc/ssl/private/dovecot.key
passdb {
  driver = sql
  args = /etc/dovecot/dovecot-sql.conf.ext
  protocols = secret_nested
}
hostname = imap.example.org
";
        let filtered = filter_doveconf(sample);
        assert_eq!(
            filtered,
            vec![
                ("protocols".to_string(), "imap lmtp".to_string()),
                ("listen".to_string(), "*, ::".to_string()),
                ("ssl".to_string(), "required".to_string()),
                ("hostname".to_string(), "imap.example.org".to_string()),
            ]
        );
    }

    #[test]
    fn mail_queue_id_validation() {
        assert_eq!(
            parse_queue_action("4XYZ12abC", "hold"),
            Ok(("4XYZ12abC".to_string(), MailQueueVerb::Hold))
        );
        assert_eq!(
            parse_queue_action("4XYZ12abC", "release"),
            Ok(("4XYZ12abC".to_string(), MailQueueVerb::Release))
        );
        assert_eq!(
            parse_queue_action("4XYZ12abC", "delete"),
            Ok(("4XYZ12abC".to_string(), MailQueueVerb::Delete))
        );
        assert_eq!(
            parse_queue_action("ALL", "flush"),
            Ok(("ALL".to_string(), MailQueueVerb::Flush))
        );
        assert_eq!(
            parse_queue_action("", "flush"),
            Ok(("ALL".to_string(), MailQueueVerb::Flush))
        );

        // Reject destructive ALL outside flush, invalid IDs, and unknown verbs
        assert!(parse_queue_action("ALL", "delete").is_err());
        assert!(parse_queue_action("ALL", "hold").is_err());
        assert!(parse_queue_action("", "delete").is_err());
        assert!(parse_queue_action("BAD;id", "hold").is_err());
        assert!(parse_queue_action("../evil", "release").is_err());
        assert!(parse_queue_action("-f", "delete").is_err());
        assert!(parse_queue_action("A1B2C3D4E5F6G7H8I9J0K1L2M", "hold").is_err());
        assert!(parse_queue_action("4XYZ12abC", "purge").is_err());
    }

    #[test]
    fn parse_postqueue_jsonl() {
        let sample = "\
not-json
{\"queue_name\":\"deferred\",\"queue_id\":\"4ABCD123\",\"arrival_time\":1700000000,\"message_size\":1024,\"sender\":\"alice@example.org\",\"recipients\":[{\"address\":\"bob@example.net\",\"delay_reason\":\"connection timed out\"}]}
";
        let items = parse_postqueue_json(sample);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["queue_id"], "4ABCD123");
        assert_eq!(items[0]["queue_name"], "deferred");
        assert_eq!(items[0]["recipients"][0]["address"], "bob@example.net");
    }
}
