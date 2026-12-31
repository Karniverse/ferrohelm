//! Standalone FerroHelm external module: `firewall`.
//!
//! - On Linux, inspects and manages UFW rules, default policies, nftables ruleset,
//!   and fail2ban jails exclusively via typed `ferrohelm-helper` ops (zero shell).
//! - Falls back cleanly to legacy `HelperOp::FirewallList` or read-only local tools
//!   when the helper is older or unavailable.
//! - On Windows, provides fast read-only `netsh advfirewall` profile and inbound rule inspection.

use ferrohelm_sdk::helper::{
    FirewallDirection, FirewallOp, FirewallProto, FirewallRuleAction, validate_firewall_comment,
    validate_firewall_from, validate_firewall_port,
};
#[cfg(unix)]
use ferrohelm_sdk::helper::HelperOp;
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(any(unix, test))]
#[derive(Debug, Default, PartialEq, Eq)]
struct UfwVerboseInfo {
    active: bool,
    default_incoming: Option<String>,
    default_outgoing: Option<String>,
}

#[cfg(any(unix, test))]
fn parse_ufw_verbose(raw: &str) -> UfwVerboseInfo {
    let mut info = UfwVerboseInfo::default();
    for line in raw.lines() {
        let lower = line.trim().to_ascii_lowercase();
        if lower == "status: active" {
            info.active = true;
        } else if let Some(rest) = lower.strip_prefix("default:") {
            for part in rest.split(',') {
                let p = part.trim();
                if let Some(val) = p.strip_suffix("(incoming)") {
                    let v = val.trim();
                    if !v.is_empty() {
                        info.default_incoming = Some(v.to_string());
                    }
                } else if let Some(val) = p.strip_suffix("(outgoing)") {
                    let v = val.trim();
                    if !v.is_empty() {
                        info.default_outgoing = Some(v.to_string());
                    }
                }
            }
        }
    }
    info
}

#[cfg(any(unix, test))]
fn strip_v6_tag(s: &str) -> String {
    s.replace(" (v6)", "").replace("(v6)", "").trim().to_string()
}

#[cfg(any(unix, test))]
fn parse_ufw_numbered(raw: &str) -> Vec<Value> {
    let mut rules = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(after_bracket) = trimmed.strip_prefix('[') else {
            continue;
        };
        let Some((num_part, rest_part)) = after_bracket.split_once(']') else {
            continue;
        };
        let Ok(num) = num_part.trim().parse::<u32>() else {
            continue;
        };
        let rest = rest_part.trim();
        let (body, comment) = match rest.split_once('#') {
            Some((b, c)) => (b.trim(), c.trim().to_string()),
            None => (rest, String::new()),
        };

        // Tokenize with byte offsets so multi-word actions match on exact word boundaries.
        let mut tokens: Vec<(usize, usize, &str)> = Vec::new();
        let mut tok_start: Option<usize> = None;
        for (idx, ch) in body.char_indices() {
            if ch.is_whitespace() {
                if let Some(s) = tok_start.take() {
                    tokens.push((s, idx, &body[s..idx]));
                }
            } else if tok_start.is_none() {
                tok_start = Some(idx);
            }
        }
        if let Some(s) = tok_start {
            tokens.push((s, body.len(), &body[s..]));
        }

        // Scan right-to-left so an app profile name in `To` cannot shadow the action column.
        let mut action_span: Option<(usize, usize)> = None;
        for i in (0..tokens.len()).rev() {
            let tok = tokens[i].2;
            if matches!(tok, "ALLOW" | "DENY" | "REJECT" | "LIMIT") {
                let end = if i + 1 < tokens.len()
                    && matches!(tokens[i + 1].2, "IN" | "OUT" | "FWD")
                {
                    tokens[i + 1].1
                } else {
                    tokens[i].1
                };
                action_span = Some((tokens[i].0, end));
                break;
            }
        }

        let (to_raw, action, from_raw) = match action_span {
            Some((s, e)) => (
                body[..s].trim(),
                body[s..e].trim().to_string(),
                body[e..].trim(),
            ),
            None => (body, String::new(), ""),
        };
        let v6 = to_raw.contains("(v6)") || from_raw.contains("(v6)");
        rules.push(json!({
            "num": num,
            "to": strip_v6_tag(to_raw),
            "action": action,
            "from": strip_v6_tag(from_raw),
            "v6": v6,
            "comment": comment,
            "raw": trimmed,
        }));
    }
    rules
}

#[cfg(any(unix, test))]
fn parse_fail2ban(raw: &str) -> (Option<Value>, Vec<String>) {
    if raw.trim().is_empty() {
        return (None, Vec::new());
    }
    let mut active = false;
    let mut jails = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        if lower == "status" || lower.contains("number of jail:") {
            active = true;
        }
        if let Some(idx) = lower.find("jail list:") {
            active = true;
            let list_part = &t[idx + "jail list:".len()..];
            for item in list_part.split(',') {
                let j = item.trim();
                if !j.is_empty() {
                    jails.push(j.to_string());
                }
            }
        }
    }
    if active {
        (Some(json!({ "active": true, "jails": jails })), jails)
    } else {
        (None, Vec::new())
    }
}

fn parse_toggle_body(body: &Value) -> Result<FirewallOp, String> {
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| "missing or invalid boolean field 'enabled'".to_string())?;
    Ok(if enabled {
        FirewallOp::Enable
    } else {
        FirewallOp::Disable
    })
}

fn parse_default_body(body: &Value) -> Result<FirewallOp, String> {
    let dir_s = body
        .get("direction")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| "missing string field 'direction'".to_string())?;
    let direction = match dir_s.as_str() {
        "incoming" => FirewallDirection::Incoming,
        "outgoing" => FirewallDirection::Outgoing,
        _ => return Err("direction must be 'incoming' or 'outgoing'".into()),
    };
    let act_s = body
        .get("action")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| "missing string field 'action'".to_string())?;
    let action = match act_s.as_str() {
        "allow" => FirewallRuleAction::Allow,
        "deny" => FirewallRuleAction::Deny,
        "reject" => FirewallRuleAction::Reject,
        _ => return Err("action must be 'allow', 'deny', or 'reject'".into()),
    };
    Ok(FirewallOp::SetDefault { direction, action })
}

fn parse_add_rule_body(body: &Value) -> Result<FirewallOp, String> {
    let port = body
        .get("port")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| "missing string field 'port'".to_string())?;
    validate_firewall_port(port).map_err(str::to_string)?;

    let proto = match body.get("proto") {
        None | Some(Value::Null) => FirewallProto::Any,
        Some(v) => {
            let p = v
                .as_str()
                .map(|s| s.trim().to_ascii_lowercase())
                .ok_or_else(|| "field 'proto' must be a string".to_string())?;
            match p.as_str() {
                "tcp" => FirewallProto::Tcp,
                "udp" => FirewallProto::Udp,
                "any" => FirewallProto::Any,
                _ => return Err("proto must be 'tcp', 'udp', or 'any'".into()),
            }
        }
    };

    let act_s = body
        .get("action")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| "missing string field 'action'".to_string())?;
    let action = match act_s.as_str() {
        "allow" => FirewallRuleAction::Allow,
        "deny" => FirewallRuleAction::Deny,
        "reject" => FirewallRuleAction::Reject,
        "limit" => FirewallRuleAction::Limit,
        _ => return Err("action must be 'allow', 'deny', 'reject', or 'limit'".into()),
    };

    let from = match body.get("from") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let f = v
                .as_str()
                .map(str::trim)
                .ok_or_else(|| "field 'from' must be a string".to_string())?;
            if f.is_empty() || f.eq_ignore_ascii_case("any") {
                None
            } else {
                validate_firewall_from(f).map_err(str::to_string)?;
                Some(f.to_string())
            }
        }
    };

    let comment = match body.get("comment") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let c = v
                .as_str()
                .map(str::trim)
                .ok_or_else(|| "field 'comment' must be a string".to_string())?;
            if c.is_empty() {
                None
            } else {
                validate_firewall_comment(c).map_err(str::to_string)?;
                Some(c.to_string())
            }
        }
    };

    Ok(FirewallOp::AddRule {
        port: port.to_string(),
        proto,
        action,
        from,
        comment,
    })
}

fn parse_delete_rule_body(body: &Value) -> Result<FirewallOp, String> {
    let n = body
        .get("rule_num")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing or invalid integer field 'rule_num'".to_string())?;
    if n == 0 || n > 9999 {
        return Err("rule_num must be between 1 and 9999".into());
    }
    Ok(FirewallOp::DeleteRule { rule_num: n as u32 })
}

#[cfg(unix)]
enum HelperErr {
    Unavailable(String),
    Rpc(String),
}

#[cfg(unix)]
fn helper_socket() -> Option<String> {
    std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.trim().is_empty())
}

#[cfg(unix)]
fn call_helper(op: &HelperOp, timeout_secs: u64) -> Result<Value, HelperErr> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let sock_path = helper_socket()
        .ok_or_else(|| HelperErr::Unavailable("FH_HELPER_SOCKET is not configured".into()))?;
    let mut stream = UnixStream::connect(&sock_path)
        .map_err(|e| HelperErr::Unavailable(format!("helper socket unavailable ({sock_path}): {e}")))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(6)));
    let mut reader = stream
        .try_clone()
        .map_err(|e| HelperErr::Unavailable(format!("clone helper socket: {e}")))?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| HelperErr::Rpc(e.to_string()))?,
    };
    encode_frame(&mut stream, &req)
        .map_err(|e| HelperErr::Unavailable(format!("helper write: {e}")))?;
    let resp: RpcResponse = decode_frame(&mut reader)
        .map_err(|e| HelperErr::Unavailable(format!("helper read: {e}")))?;
    if let Some(err) = resp.error {
        return Err(HelperErr::Rpc(err.message));
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(unix)]
fn is_legacy_helper_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("unknown")
        || lower.contains("firewall_action")
        || lower.contains("variant")
        || lower.contains("deserialize")
        || lower.contains("invalid param")
}

#[cfg(unix)]
fn find_bin(name: &str) -> String {
    for prefix in ["/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
        let p = format!("{prefix}/{name}");
        if std::path::Path::new(&p).is_file() {
            return p;
        }
    }
    name.to_string()
}

#[cfg(unix)]
fn read_local_fail2ban() -> String {
    Command::new(find_bin("fail2ban-client"))
        .arg("status")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(unix)]
fn build_status_json(
    source: &str,
    helper_available: bool,
    can_manage: bool,
    helper_detail: &str,
    ufw_installed: bool,
    ufw_active_hint: bool,
    ufw_verbose: &str,
    ufw_numbered: &str,
    nft_ruleset: &str,
    ruleset_label: &str,
    fail2ban_raw: &str,
) -> Value {
    let parsed_verbose = parse_ufw_verbose(ufw_verbose);
    let active = ufw_active_hint || parsed_verbose.active;
    let rules = parse_ufw_numbered(ufw_numbered);
    let (fail2ban, fail2ban_jails) = parse_fail2ban(fail2ban_raw);
    json!({
        "source": source,
        "pid": std::process::id(),
        "helper_available": helper_available,
        "can_manage": can_manage,
        "helper_detail": helper_detail,
        "ufw_installed": ufw_installed,
        "active": active,
        "default_incoming": parsed_verbose.default_incoming,
        "default_outgoing": parsed_verbose.default_outgoing,
        "rules": rules,
        "nft_ruleset": nft_ruleset,
        "ruleset_label": ruleset_label,
        "fail2ban": fail2ban,
        "fail2ban_jails": fail2ban_jails,
        "profiles": [],
    })
}

#[cfg(unix)]
fn firewall_status() -> Value {
    let (helper_available, helper_detail) = match call_helper(
        &HelperOp::FirewallAction {
            action: FirewallOp::Status,
        },
        8,
    ) {
        Ok(res) => {
            let ufw_installed = res
                .get("ufw_installed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let ufw_active = res
                .get("ufw_active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let ufw_verbose = res.get("ufw_verbose").and_then(Value::as_str).unwrap_or("");
            let ufw_numbered = res.get("ufw_numbered").and_then(Value::as_str).unwrap_or("");
            let nft_ruleset = res.get("nft_ruleset").and_then(Value::as_str).unwrap_or("");
            let fail2ban_raw = res.get("fail2ban").and_then(Value::as_str).unwrap_or("");
            let source = if ufw_installed {
                "ufw (via helper)"
            } else if !nft_ruleset.is_empty() {
                "nftables (via helper)"
            } else {
                "helper (no firewall)"
            };
            let detail = if ufw_installed {
                "connected"
            } else {
                "ufw is not installed; showing nftables ruleset read-only"
            };
            return build_status_json(
                source,
                true,
                ufw_installed,
                detail,
                ufw_installed,
                ufw_active,
                ufw_verbose,
                ufw_numbered,
                nft_ruleset,
                "nftables",
                fail2ban_raw,
            );
        }
        Err(HelperErr::Rpc(msg)) if is_legacy_helper_error(&msg) => {
            // Older ferrohelm-helper without FirewallAction: fall back cleanly to FirewallList.
            if let Ok(res) = call_helper(&HelperOp::FirewallList, 6) {
                let backend = res
                    .get("backend")
                    .and_then(Value::as_str)
                    .unwrap_or("helper");
                let raw_rules = res.get("rules").and_then(Value::as_str).unwrap_or("");
                let fail2ban_raw = read_local_fail2ban();
                let is_ufw = backend.eq_ignore_ascii_case("ufw");
                return build_status_json(
                    &format!("{backend} (via helper)"),
                    true,
                    false,
                    "Legacy ferrohelm-helper detected (read-only FirewallList). Upgrade helper to manage UFW rules.",
                    is_ufw,
                    false,
                    if is_ufw { raw_rules } else { "" },
                    "",
                    if is_ufw { "" } else { raw_rules },
                    if backend.eq_ignore_ascii_case("iptables") {
                        "iptables"
                    } else {
                        "nftables"
                    },
                    &fail2ban_raw,
                );
            }
            (
                true,
                format!("Helper FirewallAction unsupported and FirewallList failed: {msg}"),
            )
        }
        Err(HelperErr::Rpc(msg)) => (true, format!("Helper returned error: {msg}")),
        Err(HelperErr::Unavailable(msg)) => (false, msg),
    };

    // Fallback: direct read-only inspection via local binaries.
    let fail2ban_raw = read_local_fail2ban();
    let ufw_bin = find_bin("ufw");
    let nft_bin = find_bin("nft");
    let ipt_bin = find_bin("iptables");

    let mut ufw_installed = std::path::Path::new(&ufw_bin).is_file();
    let mut ufw_verbose = String::new();
    let mut ufw_numbered = String::new();
    let mut nft_ruleset = String::new();
    let mut ruleset_label = "nftables";
    let mut errors = Vec::new();

    if ufw_installed {
        match Command::new(&ufw_bin).args(["status", "verbose"]).output() {
            Ok(o) if o.status.success() => {
                ufw_verbose = String::from_utf8_lossy(&o.stdout).into_owned();
            }
            Ok(o) => {
                let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                errors.push(format!(
                    "{ufw_bin}: {}",
                    if msg.is_empty() {
                        "permission denied or inactive".into()
                    } else {
                        msg
                    }
                ));
            }
            Err(_) => ufw_installed = false,
        }
        if !ufw_verbose.is_empty() {
            if let Ok(o) = Command::new(&ufw_bin).args(["status", "numbered"]).output() {
                if o.status.success() {
                    ufw_numbered = String::from_utf8_lossy(&o.stdout).into_owned();
                }
            }
        }
    }

    match Command::new(&nft_bin).args(["list", "ruleset"]).output() {
        Ok(o) if o.status.success() => {
            nft_ruleset = String::from_utf8_lossy(&o.stdout).into_owned();
        }
        Ok(o) => {
            let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            errors.push(format!(
                "{nft_bin}: {}",
                if msg.is_empty() {
                    "permission denied or inactive".into()
                } else {
                    msg
                }
            ));
        }
        Err(_) => {}
    }

    if nft_ruleset.is_empty() && ufw_verbose.is_empty() {
        match Command::new(&ipt_bin).args(["-S"]).output() {
            Ok(o) if o.status.success() => {
                nft_ruleset = String::from_utf8_lossy(&o.stdout).into_owned();
                ruleset_label = "iptables";
            }
            Ok(o) => {
                let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                errors.push(format!(
                    "{ipt_bin}: {}",
                    if msg.is_empty() {
                        "permission denied or inactive".into()
                    } else {
                        msg
                    }
                ));
            }
            Err(_) => {}
        }
    }

    let source = if !ufw_verbose.is_empty() {
        "ufw"
    } else if !nft_ruleset.is_empty() {
        ruleset_label
    } else if !errors.is_empty() {
        "requires-privilege"
    } else {
        "unavailable"
    };

    let detail = if !helper_detail.is_empty() {
        helper_detail
    } else if !errors.is_empty() {
        errors.join(" | ")
    } else {
        "Read-only fallback".into()
    };

    if nft_ruleset.is_empty() && !errors.is_empty() && source == "requires-privilege" {
        nft_ruleset = format!(
            "Firewall tools detected, but reading rules requires root or ferrohelm-helper:\n{}",
            errors.join("\n")
        );
    }

    build_status_json(
        source,
        helper_available,
        false,
        &detail,
        ufw_installed && !ufw_verbose.is_empty(),
        false,
        &ufw_verbose,
        &ufw_numbered,
        &nft_ruleset,
        ruleset_label,
        &fail2ban_raw,
    )
}

#[cfg(unix)]
fn dispatch_firewall_op(op: FirewallOp) -> Value {
    match call_helper(&HelperOp::FirewallAction { action: op }, 12) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(HelperErr::Unavailable(e)) => json!({ "status": 503, "body": { "error": e } }),
        Err(HelperErr::Rpc(e)) => json!({ "status": 400, "body": { "error": e } }),
    }
}

#[cfg(windows)]
fn parse_netsh_profiles(raw: &str) -> Vec<Value> {
    let mut profiles = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_enabled = false;
    let mut cur_in = String::new();
    let mut cur_out = String::new();

    let flush = |out: &mut Vec<Value>,
                 name: &mut Option<String>,
                 enabled: &mut bool,
                 def_in: &mut String,
                 def_out: &mut String| {
        if let Some(n) = name.take() {
            out.push(json!({
                "Name": n,
                "Enabled": *enabled,
                "DefaultInboundAction": std::mem::take(def_in),
                "DefaultOutboundAction": std::mem::take(def_out),
            }));
            *enabled = false;
        }
    };

    for line in raw.lines() {
        let t = line.trim();
        if let Some(prefix) = t.strip_suffix("Profile Settings:") {
            flush(
                &mut profiles,
                &mut cur_name,
                &mut cur_enabled,
                &mut cur_in,
                &mut cur_out,
            );
            cur_name = Some(prefix.trim().to_string());
        } else if cur_name.is_some() {
            if let Some(rest) = t.strip_prefix("State") {
                cur_enabled = rest.trim().eq_ignore_ascii_case("ON");
            } else if let Some(rest) = t.strip_prefix("Firewall Policy") {
                for tok in rest.trim().split(',') {
                    let s = tok.trim();
                    if let Some(v) = s.strip_suffix("Inbound") {
                        cur_in = v.to_string();
                    } else if let Some(v) = s.strip_suffix("Outbound") {
                        cur_out = v.to_string();
                    }
                }
            }
        }
    }
    flush(
        &mut profiles,
        &mut cur_name,
        &mut cur_enabled,
        &mut cur_in,
        &mut cur_out,
    );
    profiles
}

#[cfg(windows)]
fn parse_netsh_rules(raw: &str, limit: usize) -> Vec<Value> {
    let mut rules = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut enabled = false;
    let mut dir_in = false;
    let mut profile = String::new();
    let mut action = String::new();
    let mut proto = String::new();
    let mut local_port = String::new();
    let mut remote_ip = String::new();

    let flush = |out: &mut Vec<Value>,
                 name: &mut Option<String>,
                 en: &mut bool,
                 di: &mut bool,
                 prof: &mut String,
                 act: &mut String,
                 pr: &mut String,
                 lp: &mut String,
                 rip: &mut String| {
        if let Some(n) = name.take() {
            if *en && *di && out.len() < limit {
                out.push(json!({
                    "DisplayName": n,
                    "Action": std::mem::take(act),
                    "Profile": std::mem::take(prof),
                    "Protocol": std::mem::take(pr),
                    "LocalPort": std::mem::take(lp),
                    "RemoteIP": std::mem::take(rip),
                }));
            } else {
                prof.clear();
                act.clear();
                pr.clear();
                lp.clear();
                rip.clear();
            }
            *en = false;
            *di = false;
        }
    };

    for line in raw.lines() {
        let t = line.trim();
        if let Some((k, v)) = t.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "Rule Name" => {
                    flush(
                        &mut rules,
                        &mut cur_name,
                        &mut enabled,
                        &mut dir_in,
                        &mut profile,
                        &mut action,
                        &mut proto,
                        &mut local_port,
                        &mut remote_ip,
                    );
                    if rules.len() >= limit {
                        break;
                    }
                    cur_name = Some(val.to_string());
                }
                "Enabled" => enabled = val.eq_ignore_ascii_case("Yes"),
                "Direction" => dir_in = val.eq_ignore_ascii_case("In"),
                "Profiles" => profile = val.to_string(),
                "Action" => action = val.to_string(),
                "Protocol" => proto = val.to_string(),
                "LocalPort" => local_port = val.to_string(),
                "RemoteIP" => remote_ip = val.to_string(),
                _ => {}
            }
        }
    }
    flush(
        &mut rules,
        &mut cur_name,
        &mut enabled,
        &mut dir_in,
        &mut profile,
        &mut action,
        &mut proto,
        &mut local_port,
        &mut remote_ip,
    );
    rules
}

#[cfg(windows)]
fn firewall_status() -> Value {
    let profiles_raw = Command::new("netsh")
        .args(["advfirewall", "show", "allprofiles"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let profiles = parse_netsh_profiles(&profiles_raw);

    let rules_raw = Command::new("netsh")
        .args(["advfirewall", "firewall", "show", "rule", "name=all", "dir=in"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let rules = parse_netsh_rules(&rules_raw, 80);

    let active = profiles
        .iter()
        .any(|p| p.get("Enabled").and_then(Value::as_bool).unwrap_or(false));
    let default_incoming = profiles
        .first()
        .and_then(|p| p.get("DefaultInboundAction"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let default_outgoing = profiles
        .first()
        .and_then(|p| p.get("DefaultOutboundAction"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    json!({
        "source": "windows-firewall",
        "pid": std::process::id(),
        "helper_available": false,
        "can_manage": false,
        "helper_detail": "Firewall mutations via ferrohelm-helper are Linux-only (read-only netsh inspection).",
        "ufw_installed": false,
        "active": active,
        "default_incoming": default_incoming,
        "default_outgoing": default_outgoing,
        "profiles": profiles,
        "rules": rules,
        "nft_ruleset": "",
        "ruleset_label": "netsh",
        "fail2ban": null,
        "fail2ban_jails": [],
    })
}

#[cfg(windows)]
fn dispatch_firewall_op(_op: FirewallOp) -> Value {
    json!({
        "status": 400,
        "body": { "error": "Firewall management via ferrohelm-helper is Linux-only." }
    })
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v.replace("%2F", "/").replace("%3A", ":").replace("%2C", ",").replace('+', " "));
            }
        }
    }
    None
}

#[cfg(unix)]
fn parse_port_spec(spec: &str, proto_hint: &str) -> (Vec<(u16, Option<u16>)>, FirewallProto) {
    let s = spec.trim().to_ascii_lowercase();
    let (ports_part, proto_part) = match s.split_once('/') {
        Some((p, pr)) => (p.trim(), pr.trim()),
        None => (s.as_str(), proto_hint),
    };
    let proto = match proto_part {
        "tcp" => FirewallProto::Tcp,
        "udp" => FirewallProto::Udp,
        _ => FirewallProto::Any,
    };
    let mut ranges = Vec::new();
    for tok in ports_part.split(',') {
        let t = tok.trim();
        if let Some((a, b)) = t.split_once(':') {
            if let (Ok(sa), Ok(sb)) = (a.parse::<u16>(), b.parse::<u16>()) {
                if sa > 0 && sb >= sa {
                    ranges.push((sa, Some(sb)));
                }
            }
        } else if let Ok(p) = t.parse::<u16>() {
            if p > 0 {
                ranges.push((p, None));
            }
        }
    }
    (ranges, proto)
}

#[cfg(unix)]
fn port_info(query: &str) -> Value {
    let raw_port = query_param(query, "port").unwrap_or_default();
    let raw_proto = query_param(query, "proto").unwrap_or_else(|| "any".into());
    let (ranges, proto) = parse_port_spec(&raw_port, &raw_proto);
    if ranges.is_empty() {
        return json!({
            "status": 200,
            "body": {
                "ok": true,
                "port": raw_port,
                "proto": raw_proto,
                "is_any": true,
                "owners": [],
                "note": "Rule targets all ports / IP-wide traffic (e.g. Fail2ban block rule) rather than a single listening port."
            }
        });
    }
    let mut owners = Vec::new();
    let mut via_helper = false;
    let mut last_err = String::new();
    for (start, end) in ranges.into_iter().take(6) {
        match call_helper(
            &HelperOp::PortOwners {
                port: start,
                end_port: end,
                proto,
            },
            8,
        ) {
            Ok(res) => {
                via_helper = true;
                if let Some(arr) = res.get("owners").and_then(Value::as_array) {
                    owners.extend(arr.clone());
                }
            }
            Err(e) => {
                last_err = match e {
                    HelperErr::Unavailable(m) | HelperErr::Rpc(m) => m,
                };
            }
        }
    }
    json!({
        "status": 200,
        "body": {
            "ok": true,
            "port": raw_port,
            "proto": raw_proto,
            "is_any": false,
            "via_helper": via_helper,
            "owners": owners,
            "warning": if !via_helper && !last_err.is_empty() { last_err } else { String::new() },
        }
    })
}

#[cfg(windows)]
fn port_info(query: &str) -> Value {
    let raw_port = query_param(query, "port").unwrap_or_default();
    let raw_proto = query_param(query, "proto").unwrap_or_else(|| "any".into());
    json!({
        "status": 200,
        "body": {
            "ok": true,
            "port": raw_port,
            "proto": raw_proto,
            "is_any": false,
            "via_helper": false,
            "owners": [],
            "note": "Process-to-port mapping for firewall rules uses ferrohelm-helper on Linux. Check Overview -> Live Sockets on Windows."
        }
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(Value::as_str).unwrap_or("GET");
    let path = params.get("path").and_then(Value::as_str).unwrap_or("/");
    let query = params.get("query").and_then(Value::as_str).unwrap_or("");
    let body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/status") | ("GET", "/overview") => {
            json!({ "status": 200, "body": firewall_status() })
        }
        ("GET", "/port-info") => port_info(query),
        ("POST", "/toggle") => match parse_toggle_body(body) {
            Ok(op) => dispatch_firewall_op(op),
            Err(e) => json!({ "status": 400, "body": { "error": e } }),
        },
        ("POST", "/default") => match parse_default_body(body) {
            Ok(op) => dispatch_firewall_op(op),
            Err(e) => json!({ "status": 400, "body": { "error": e } }),
        },
        ("POST", "/rule") => match parse_add_rule_body(body) {
            Ok(op) => dispatch_firewall_op(op),
            Err(e) => json!({ "status": 400, "body": { "error": e } }),
        },
        ("POST", "/rule/delete") => match parse_delete_rule_body(body) {
            Ok(op) => dispatch_firewall_op(op),
            Err(e) => json!({ "status": 400, "body": { "error": e } }),
        },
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
                    "id": "firewall",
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
    fn parses_ufw_verbose_policy() {
        let raw = "\
Status: active
Logging: on (low)
Default: deny (incoming), allow (outgoing), disabled (routed)
New profiles: skip
";
        let info = parse_ufw_verbose(raw);
        assert!(info.active);
        assert_eq!(info.default_incoming.as_deref(), Some("deny"));
        assert_eq!(info.default_outgoing.as_deref(), Some("allow"));
    }

    #[test]
    fn parses_ufw_numbered_rules() {
        let raw = "\
Status: active

     To                         Action      From
     --                         ------      ----
[ 1] 22/tcp                     ALLOW IN    Anywhere                   # SSH access
[ 2] 80,443/tcp (Nginx Full)    DENY IN     192.168.1.0/24
[ 3] 22/tcp (v6)                LIMIT IN    Anywhere (v6)              # rate limit
[12] 53/udp                     REJECT OUT  10.0.0.5
";
        let rules = parse_ufw_numbered(raw);
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0]["num"], 1);
        assert_eq!(rules[0]["to"], "22/tcp");
        assert_eq!(rules[0]["action"], "ALLOW IN");
        assert_eq!(rules[0]["from"], "Anywhere");
        assert_eq!(rules[0]["v6"], false);
        assert_eq!(rules[0]["comment"], "SSH access");
        assert_eq!(rules[1]["action"], "DENY IN");
        assert_eq!(rules[1]["from"], "192.168.1.0/24");
        assert_eq!(rules[2]["num"], 3);
        assert_eq!(rules[2]["to"], "22/tcp");
        assert_eq!(rules[2]["from"], "Anywhere");
        assert_eq!(rules[2]["v6"], true);
        assert_eq!(rules[2]["action"], "LIMIT IN");
        assert_eq!(rules[2]["comment"], "rate limit");
        assert_eq!(rules[3]["num"], 12);
        assert_eq!(rules[3]["action"], "REJECT OUT");
    }

    #[test]
    fn parses_fail2ban_output() {
        assert_eq!(parse_fail2ban(""), (None, Vec::new()));
        let raw = "Status\n|- Number of jail:\t2\n`- Jail list:\tsshd, nginx-http-auth\n";
        let (obj, jails) = parse_fail2ban(raw);
        assert_eq!(jails, vec!["sshd", "nginx-http-auth"]);
        assert_eq!(
            obj,
            Some(json!({ "active": true, "jails": ["sshd", "nginx-http-auth"] }))
        );
    }

    #[test]
    fn validates_mutating_payloads() {
        assert!(parse_toggle_body(&json!({ "enabled": true })).is_ok());
        assert!(parse_toggle_body(&json!({ "enabled": "yes" })).is_err());

        assert!(parse_default_body(&json!({ "direction": "incoming", "action": "deny" })).is_ok());
        assert!(parse_default_body(&json!({ "direction": "incoming", "action": "limit" })).is_err());
        assert!(parse_default_body(&json!({ "direction": "routed", "action": "deny" })).is_err());

        assert!(parse_add_rule_body(&json!({
            "port": "8000:8010",
            "proto": "tcp",
            "action": "allow",
            "from": "192.168.1.0/24",
            "comment": "LAN app"
        }))
        .is_ok());
        assert!(parse_add_rule_body(&json!({ "port": "22;id", "proto": "tcp", "action": "allow" })).is_err());
        assert!(parse_add_rule_body(&json!({ "port": "22", "proto": "icmp", "action": "allow" })).is_err());
        assert!(parse_add_rule_body(&json!({ "port": "22", "proto": "tcp", "action": "allow", "comment": "bad\"quote" })).is_err());

        assert!(parse_delete_rule_body(&json!({ "rule_num": 1 })).is_ok());
        assert!(parse_delete_rule_body(&json!({ "rule_num": 0 })).is_err());
        assert!(parse_delete_rule_body(&json!({ "rule_num": 10000 })).is_err());
    }
}
