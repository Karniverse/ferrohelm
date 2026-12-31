//! Standalone FerroHelm external module: `shares`.
//!
//! Linux: Samba (`/etc/samba/smb.conf` w/ `testparm` helper rollback) and NFS (`/etc/exports`).
//! Windows: read-only SMB share inventory (`Get-SmbShare`).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
use ferrohelm_sdk::helper::{ConfigValidator, HelperOp, MAX_CONFIG_BYTES, ServiceAction};

#[cfg(any(unix, test))]
const DANGEROUS_SMB_KEYS: &[&str] = &[
    "root preexec",
    "preexec",
    "postexec",
    "root postexec",
    "magic script",
    "include",
];

#[cfg(any(unix, test))]
const ALLOWED_NFS_BOOL_OPTS: &[&str] = &[
    "rw",
    "ro",
    "sync",
    "async",
    "subtree_check",
    "no_subtree_check",
    "root_squash",
    "no_root_squash",
    "all_squash",
    "no_all_squash",
    "crossmnt",
    "nocrossmnt",
    "nohide",
    "hide",
    "secure",
    "insecure",
    "wdelay",
    "no_wdelay",
    "secure_locks",
    "insecure_locks",
    "acl",
    "no_acl",
    "pnfs",
    "no_pnfs",
    "mountpoint",
    "mp",
];

#[cfg(any(unix, test))]
const ALLOWED_NFS_VALUE_OPTS: &[&str] = &["anonuid", "anongid", "fsid", "sec", "mountpoint", "mp"];

#[cfg(any(unix, test))]
#[derive(Debug)]
struct ShareErr {
    status: u16,
    message: String,
}

#[cfg(any(unix, test))]
impl ShareErr {
    fn bad_request(msg: impl Into<String>) -> Self {
        Self { status: 400, message: msg.into() }
    }
    fn not_found(msg: impl Into<String>) -> Self {
        Self { status: 404, message: msg.into() }
    }
    fn conflict(msg: impl Into<String>) -> Self {
        Self { status: 409, message: msg.into() }
    }
    #[cfg(unix)]
    fn from_helper(msg: String) -> Self {
        let status = if msg.contains("not configured") || msg.contains("unavailable") {
            503
        } else {
            400
        };
        Self { status, message: msg }
    }
    #[cfg(unix)]
    fn into_response(self) -> Value {
        json!({ "status": self.status, "body": { "error": self.message } })
    }
}

#[cfg(any(unix, test))]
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
                let h = (bytes[i + 1] as char).to_digit(16);
                let l = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (h, l) {
                    out.push(((h << 4) | l) as u8);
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

#[cfg(any(unix, test))]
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

#[cfg(any(unix, test))]
fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

#[cfg(any(unix, test))]
fn normalize_smb_key(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

#[cfg(any(unix, test))]
fn is_dangerous_smb_key(raw: &str) -> bool {
    let norm = normalize_smb_key(raw);
    DANGEROUS_SMB_KEYS.contains(&norm.as_str())
}

#[cfg(any(unix, test))]
fn validate_smb_raw_config(content: &str) -> Result<(), ShareErr> {
    if content.contains('\0') {
        return Err(ShareErr::bad_request("config contains null byte"));
    }
    for (idx, line) in content.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            continue;
        }
        if let Some((k, _)) = t.split_once('=') {
            if is_dangerous_smb_key(k) {
                return Err(ShareErr::bad_request(format!(
                    "line {}: disallowed Samba directive '{}'",
                    idx + 1,
                    normalize_smb_key(k)
                )));
            }
        }
    }
    Ok(())
}

#[cfg(any(unix, test))]
fn validate_smb_share_name(raw: &str) -> Result<String, ShareErr> {
    if raw.contains('\r')
        || raw.contains('\n')
        || raw.contains('\0')
        || raw.contains('[')
        || raw.contains(']')
    {
        return Err(ShareErr::bad_request("share name contains forbidden characters"));
    }
    let name = raw.trim();
    if name.is_empty() || name.len() > 64 {
        return Err(ShareErr::bad_request("share name must be 1-64 characters"));
    }
    if name.eq_ignore_ascii_case("global") {
        return Err(ShareErr::bad_request("share name 'global' is reserved"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'$' | b' ' | b'-'))
    {
        return Err(ShareErr::bad_request(
            "share name may only contain letters, digits, spaces, '.', '_', '-', '$'",
        ));
    }
    Ok(name.to_string())
}

#[cfg(any(unix, test))]
fn validate_smb_path(raw: &str) -> Result<String, ShareErr> {
    if has_control_chars(raw) {
        return Err(ShareErr::bad_request("path contains control characters or newlines"));
    }
    let p = raw.trim();
    if p.is_empty() || p.len() > 1024 {
        return Err(ShareErr::bad_request("path must be 1-1024 characters"));
    }
    if !p.starts_with('/') {
        return Err(ShareErr::bad_request("path must be absolute (start with '/')"));
    }
    if p.contains("..") {
        return Err(ShareErr::bad_request("path must not contain '..'"));
    }
    Ok(p.to_string())
}

#[cfg(any(unix, test))]
fn validate_smb_text_field(field: &str, raw: &str, max_len: usize) -> Result<String, ShareErr> {
    if has_control_chars(raw) {
        return Err(ShareErr::bad_request(format!(
            "{field} contains control characters or newlines"
        )));
    }
    let v = raw.trim();
    if v.len() > max_len {
        return Err(ShareErr::bad_request(format!(
            "{field} must be at most {max_len} characters"
        )));
    }
    Ok(v.to_string())
}

#[cfg(any(unix, test))]
fn validate_smb_valid_users(raw: &str) -> Result<String, ShareErr> {
    let v = validate_smb_text_field("valid_users", raw, 512)?;
    if !v.is_empty()
        && !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'+' | b',' | b'-' | b' '))
    {
        return Err(ShareErr::bad_request("valid_users contains disallowed characters"));
    }
    Ok(v)
}

#[cfg(any(unix, test))]
fn validate_smb_mask(field: &str, raw: &str) -> Result<String, ShareErr> {
    let v = validate_smb_text_field(field, raw, 8)?;
    if v.is_empty() {
        return Ok(String::new());
    }
    if !(3..=4).contains(&v.len()) || !v.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err(ShareErr::bad_request(format!(
            "{field} must be a 3-4 digit octal mask (e.g. 0664)"
        )));
    }
    Ok(v)
}

#[cfg(any(unix, test))]
fn parse_bool_flag(val: Option<&Value>, field: &str, default: bool) -> Result<bool, ShareErr> {
    match val {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(s)) => {
            if has_control_chars(s) {
                return Err(ShareErr::bad_request(format!("{field} contains control characters")));
            }
            match s.trim().to_ascii_lowercase().as_str() {
                "" => Ok(default),
                "yes" | "true" | "1" | "on" => Ok(true),
                "no" | "false" | "0" | "off" => Ok(false),
                _ => Err(ShareErr::bad_request(format!("{field} must be a boolean or yes/no"))),
            }
        }
        _ => Err(ShareErr::bad_request(format!("{field} must be a boolean or yes/no"))),
    }
}

#[cfg(any(unix, test))]
fn invert_smb_bool(val: &str) -> String {
    match val.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" | "on" => "no".into(),
        "no" | "false" | "0" | "off" => "yes".into(),
        _ => val.trim().to_string(),
    }
}

#[cfg(any(unix, test))]
#[derive(Default)]
struct ParsedSmbShare {
    name: String,
    path: String,
    comment: String,
    read_only: String,
    guest_ok: String,
    browseable: String,
    valid_users: String,
    create_mask: String,
    directory_mask: String,
    has_read_only: bool,
    has_guest_ok: bool,
}

#[cfg(any(unix, test))]
fn parse_smb_shares(raw: &str) -> Vec<Value> {
    let mut shares = Vec::new();
    let mut current: Option<ParsedSmbShare> = None;

    let flush = |cur: Option<ParsedSmbShare>, out: &mut Vec<Value>| {
        if let Some(s) = cur {
            if !s.name.eq_ignore_ascii_case("global") {
                out.push(json!({
                    "name": s.name,
                    "path": s.path,
                    "comment": s.comment,
                    "read_only": s.read_only,
                    "guest_ok": s.guest_ok,
                    "browseable": s.browseable,
                    "valid_users": s.valid_users,
                    "create_mask": s.create_mask,
                    "directory_mask": s.directory_mask,
                }));
            }
        }
    };

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
            flush(current.take(), &mut shares);
            let name = t[1..t.len() - 1].trim().to_string();
            current = Some(ParsedSmbShare { name, ..Default::default() });
            continue;
        }
        if let Some(ref mut cur) = current {
            if let Some((k, v)) = t.split_once('=') {
                let key = normalize_smb_key(k);
                let val = v.trim().to_string();
                match key.as_str() {
                    "path" => cur.path = val,
                    "comment" => cur.comment = val,
                    "read only" => {
                        cur.read_only = val;
                        cur.has_read_only = true;
                    }
                    "writable" | "writeable" | "write ok" if !cur.has_read_only => {
                        cur.read_only = invert_smb_bool(&val);
                    }
                    "guest ok" => {
                        cur.guest_ok = val;
                        cur.has_guest_ok = true;
                    }
                    "public" if !cur.has_guest_ok => cur.guest_ok = val,
                    "browseable" | "browsable" => cur.browseable = val,
                    "valid users" => cur.valid_users = val,
                    "create mask" => cur.create_mask = val,
                    "directory mask" => cur.directory_mask = val,
                    _ => {}
                }
            }
        }
    }
    flush(current, &mut shares);
    shares
}

#[cfg(any(unix, test))]
#[derive(Debug)]
struct SmbShareInput {
    old_name: Option<String>,
    name: String,
    path: String,
    comment: String,
    read_only: bool,
    guest_ok: bool,
    browseable: bool,
    valid_users: String,
    create_mask: String,
    directory_mask: String,
}

#[cfg(any(unix, test))]
impl SmbShareInput {
    fn from_json(body: &Value) -> Result<Self, ShareErr> {
        let old_name = match body.get("old_name").and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() => Some(validate_smb_share_name(s)?),
            _ => None,
        };
        let name = validate_smb_share_name(
            body.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        )?;
        let path = validate_smb_path(
            body.get("path").and_then(|v| v.as_str()).unwrap_or(""),
        )?;
        let comment = validate_smb_text_field(
            "comment",
            body.get("comment").and_then(|v| v.as_str()).unwrap_or(""),
            256,
        )?;
        let read_only = parse_bool_flag(body.get("read_only"), "read_only", true)?;
        let guest_ok = parse_bool_flag(body.get("guest_ok"), "guest_ok", false)?;
        let browseable = parse_bool_flag(body.get("browseable"), "browseable", true)?;
        let valid_users = validate_smb_valid_users(
            body.get("valid_users").and_then(|v| v.as_str()).unwrap_or(""),
        )?;
        let create_mask = validate_smb_mask(
            "create_mask",
            body.get("create_mask").and_then(|v| v.as_str()).unwrap_or(""),
        )?;
        let directory_mask = validate_smb_mask(
            "directory_mask",
            body.get("directory_mask").and_then(|v| v.as_str()).unwrap_or(""),
        )?;
        Ok(Self {
            old_name,
            name,
            path,
            comment,
            read_only,
            guest_ok,
            browseable,
            valid_users,
            create_mask,
            directory_mask,
        })
    }

    fn managed_entries(&self) -> Vec<(&'static str, String)> {
        vec![
            ("path", self.path.clone()),
            ("comment", self.comment.clone()),
            ("read only", if self.read_only { "yes" } else { "no" }.into()),
            ("guest ok", if self.guest_ok { "yes" } else { "no" }.into()),
            ("browseable", if self.browseable { "yes" } else { "no" }.into()),
            ("valid users", self.valid_users.clone()),
            ("create mask", self.create_mask.clone()),
            ("directory mask", self.directory_mask.clone()),
        ]
    }
}

#[cfg(any(unix, test))]
fn split_lines_preserve(raw: &str) -> (Vec<String>, &'static str) {
    let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = raw
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    if raw.ends_with('\n') {
        lines.pop();
    }
    (lines, eol)
}

#[cfg(any(unix, test))]
fn parse_section_header(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
        Some(t[1..t.len() - 1].trim())
    } else {
        None
    }
}

#[cfg(any(unix, test))]
fn find_smb_section(lines: &[String], target: &str) -> Option<(usize, usize)> {
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(sec) = parse_section_header(line) {
            if let Some(s) = start {
                return Some((s, i));
            }
            if sec.eq_ignore_ascii_case(target) {
                start = Some(i);
            }
        }
    }
    start.map(|s| (s, lines.len()))
}

/// Splits trailing blank lines and (if separated by a blank line) comment-only lines
/// belonging to the next `[section]` header out of a section's body span.
#[cfg(any(unix, test))]
fn split_trailing_section_suffix(body: &[String], has_next_section: bool) -> (&[String], &[String]) {
    let mut cut = body.len();
    while cut > 0 && body[cut - 1].trim().is_empty() {
        cut -= 1;
    }
    if has_next_section {
        let mut c_start = cut;
        while c_start > 0 {
            let t = body[c_start - 1].trim();
            if t.starts_with('#') || t.starts_with(';') {
                c_start -= 1;
            } else {
                break;
            }
        }
        if c_start < cut && c_start > 0 && body[c_start - 1].trim().is_empty() {
            cut = c_start;
            while cut > 0 && body[cut - 1].trim().is_empty() {
                cut -= 1;
            }
        }
    }
    (&body[..cut], &body[cut..])
}

#[cfg(any(unix, test))]
fn upsert_smb_share(raw: &str, input: &SmbShareInput) -> Result<String, ShareErr> {
    let (lines, eol) = split_lines_preserve(raw);
    let lookup_name = input.old_name.as_deref().unwrap_or(&input.name);
    let renaming = input
        .old_name
        .as_deref()
        .is_some_and(|old| !old.eq_ignore_ascii_case(&input.name));

    if renaming && find_smb_section(&lines, &input.name).is_some() {
        return Err(ShareErr::conflict(format!(
            "Samba share '{}' already exists",
            input.name
        )));
    }

    let managed = input.managed_entries();
    let is_alias = |k: &str| {
        matches!(
            k,
            "browsable" | "writable" | "writeable" | "write ok" | "public" | "only guest"
        )
    };

    let existing = find_smb_section(&lines, lookup_name);
    if existing.is_none() && input.old_name.is_some() {
        return Err(ShareErr::not_found(format!(
            "Samba share '{lookup_name}' not found"
        )));
    }

    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 12);

    if let Some((start, end)) = existing {
        let has_next_section = end < lines.len();
        out.extend_from_slice(&lines[..start]);
        out.push(if renaming {
            format!("[{}]", input.name)
        } else {
            lines[start].clone()
        });

        let (body, suffix) = split_trailing_section_suffix(&lines[start + 1..end], has_next_section);
        let indent = body
            .iter()
            .find_map(|l| {
                let t = l.trim();
                if !t.is_empty() && !t.starts_with('#') && !t.starts_with(';') && t.contains('=') {
                    let ws_len = l.len() - l.trim_start().len();
                    Some(l[..ws_len].to_string())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| "   ".to_string());

        let mut written = vec![false; managed.len()];
        for line in body {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
                out.push(line.clone());
                continue;
            }
            if let Some((k, _)) = t.split_once('=') {
                let key = normalize_smb_key(k);
                if is_dangerous_smb_key(&key) {
                    return Err(ShareErr::bad_request(format!(
                        "existing share contains disallowed directive '{key}'"
                    )));
                }
                if is_alias(&key) {
                    continue;
                }
                if let Some(pos) = managed.iter().position(|(mk, _)| *mk == key) {
                    if !written[pos] {
                        written[pos] = true;
                        let (mk, ref mv) = managed[pos];
                        if !mv.is_empty() {
                            let ws_len = line.len() - line.trim_start().len();
                            let line_indent = &line[..ws_len];
                            out.push(format!("{line_indent}{mk} = {mv}"));
                        }
                    }
                    continue;
                }
            }
            out.push(line.clone());
        }

        for (pos, (mk, mv)) in managed.iter().enumerate() {
            if !written[pos] && !mv.is_empty() {
                out.push(format!("{indent}{mk} = {mv}"));
            }
        }

        out.extend_from_slice(suffix);
        out.extend_from_slice(&lines[end..]);
    } else {
        out.extend_from_slice(&lines);
        if let Some(last) = out.last() {
            if !last.trim().is_empty() {
                out.push(String::new());
            }
        }
        out.push(format!("[{}]", input.name));
        for (mk, mv) in &managed {
            if !mv.is_empty() {
                out.push(format!("   {mk} = {mv}"));
            }
        }
    }

    let mut result = out.join(eol);
    if !result.is_empty() {
        result.push_str(eol);
    }
    Ok(result)
}

#[cfg(any(unix, test))]
fn delete_smb_share(raw: &str, name: &str) -> Result<String, ShareErr> {
    let (lines, eol) = split_lines_preserve(raw);
    let Some((start, end)) = find_smb_section(&lines, name) else {
        return Err(ShareErr::not_found(format!("Samba share '{name}' not found")));
    };
    let has_next_section = end < lines.len();
    let (_, suffix) = split_trailing_section_suffix(&lines[start + 1..end], has_next_section);

    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    out.extend_from_slice(&lines[..start]);
    // Trim extra blank lines at the seam so deleting a share doesn't leave stacked gaps.
    if suffix.iter().any(|l| l.trim().is_empty()) || !has_next_section {
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
    }
    out.extend_from_slice(suffix);
    if has_next_section && !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
        out.push(String::new());
    }
    out.extend_from_slice(&lines[end..]);
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }

    let mut result = out.join(eol);
    if !result.is_empty() {
        result.push_str(eol);
    }
    Ok(result)
}

#[cfg(any(unix, test))]
fn parse_nfs_client_spec(tok: &str) -> (String, String) {
    if let Some((client, rest)) = tok.split_once('(') {
        let opts = rest.strip_suffix(')').unwrap_or(rest).to_string();
        (client.to_string(), opts)
    } else {
        (tok.to_string(), String::new())
    }
}

#[cfg(any(unix, test))]
fn split_nfs_line(line: &str) -> Option<(String, Vec<(String, String)>, String)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let mut parts = t.split_whitespace();
    let path = parts.next()?.to_string();
    let mut clients = Vec::new();
    let mut comment = String::new();
    let mut offset = 0usize;
    let bytes = t.as_bytes();
    // Advance past path token
    while offset < bytes.len() && !bytes[offset].is_ascii_whitespace() {
        offset += 1;
    }
    while offset < bytes.len() {
        while offset < bytes.len() && bytes[offset].is_ascii_whitespace() {
            offset += 1;
        }
        if offset >= bytes.len() {
            break;
        }
        if bytes[offset] == b'#' {
            comment = t[offset..].to_string();
            break;
        }
        let tok_start = offset;
        while offset < bytes.len() && !bytes[offset].is_ascii_whitespace() {
            offset += 1;
        }
        let tok = &t[tok_start..offset];
        clients.push(parse_nfs_client_spec(tok));
    }
    Some((path, clients, comment))
}

#[cfg(any(unix, test))]
fn parse_nfs_exports(raw: &str) -> Vec<Value> {
    let mut rows = Vec::new();
    for (line_idx, line) in raw.lines().enumerate() {
        let Some((export_path, clients, _)) = split_nfs_line(line) else {
            continue;
        };
        if clients.is_empty() {
            rows.push(json!({
                "line_idx": line_idx,
                "path": export_path,
                "client": "",
                "options": "",
                "raw": line,
            }));
        } else {
            for (client, options) in clients {
                rows.push(json!({
                    "line_idx": line_idx,
                    "path": export_path,
                    "client": client,
                    "options": options,
                    "raw": line,
                }));
            }
        }
    }
    rows
}

#[cfg(any(unix, test))]
fn validate_nfs_path(raw: &str) -> Result<String, ShareErr> {
    if has_control_chars(raw) || raw.chars().any(char::is_whitespace) {
        return Err(ShareErr::bad_request(
            "export path must not contain whitespace or control characters",
        ));
    }
    let p = raw.trim();
    if p.is_empty() || p.len() > 512 {
        return Err(ShareErr::bad_request("export path must be 1-512 characters"));
    }
    if !p.starts_with('/') {
        return Err(ShareErr::bad_request("export path must be absolute (start with '/')"));
    }
    if p.contains("..") {
        return Err(ShareErr::bad_request("export path must not contain '..'"));
    }
    if !p
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'@' | b':' | b'+' | b'-'))
    {
        return Err(ShareErr::bad_request("export path contains disallowed characters"));
    }
    Ok(p.to_string())
}

#[cfg(any(unix, test))]
fn validate_nfs_client(raw: &str) -> Result<String, ShareErr> {
    if has_control_chars(raw) || raw.chars().any(char::is_whitespace) {
        return Err(ShareErr::bad_request(
            "client must not contain whitespace or control characters",
        ));
    }
    let c = raw.trim();
    if c.is_empty() || c.len() > 256 {
        return Err(ShareErr::bad_request("client must be 1-256 characters"));
    }
    if c.starts_with('-') || c.contains("..") || c.contains("//") {
        return Err(ShareErr::bad_request("invalid client/CIDR specification"));
    }
    if c != "*"
        && !c.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'/' | b'-' | b'_' | b'*' | b'[' | b']')
        })
    {
        return Err(ShareErr::bad_request(
            "client must be '*' or contain only safe hostname/IP/CIDR characters",
        ));
    }
    Ok(c.to_string())
}

#[cfg(any(unix, test))]
fn build_nfs_options(
    rw: bool,
    sync: bool,
    no_subtree_check: bool,
    root_squash: bool,
    extra_opts: &str,
) -> Result<String, ShareErr> {
    if has_control_chars(extra_opts) {
        return Err(ShareErr::bad_request(
            "extra_opts contains control characters or newlines",
        ));
    }

    let rw_tok = if rw { "rw" } else { "ro" };
    let sync_tok = if sync { "sync" } else { "async" };
    let subtree_tok = if no_subtree_check { "no_subtree_check" } else { "subtree_check" };
    let squash_tok = if root_squash { "root_squash" } else { "no_root_squash" };

    let mut opts = vec![
        rw_tok.to_string(),
        sync_tok.to_string(),
        subtree_tok.to_string(),
        squash_tok.to_string(),
    ];

    let trimmed = extra_opts.trim();
    if !trimmed.is_empty() {
        for raw_tok in trimmed.split(',') {
            let tok = raw_tok.trim();
            if tok.is_empty() || tok.len() > 64 {
                return Err(ShareErr::bad_request("invalid empty or oversized NFS option"));
            }
            if !tok
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'=')
            {
                return Err(ShareErr::bad_request(format!(
                    "NFS option '{tok}' must match [a-z0-9_=]+"
                )));
            }
            let eq_count = tok.bytes().filter(|&b| b == b'=').count();
            if eq_count > 1 || tok.starts_with('=') || tok.ends_with('=') {
                return Err(ShareErr::bad_request(format!("malformed NFS option '{tok}'")));
            }
            let (key, val) = match tok.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (tok, None),
            };
            if let Some(v) = val {
                if !ALLOWED_NFS_VALUE_OPTS.contains(&key) {
                    return Err(ShareErr::bad_request(format!(
                        "NFS option '{key}' is not allowlisted with a value"
                    )));
                }
                if matches!(key, "anonuid" | "anongid") && !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(ShareErr::bad_request(format!(
                        "NFS option '{key}' requires a numeric ID"
                    )));
                }
            } else if !ALLOWED_NFS_BOOL_OPTS.contains(&key) {
                return Err(ShareErr::bad_request(format!(
                    "NFS option '{key}' is not in the safe allowlist"
                )));
            }

            // Avoid contradicting toggle options; skip exact duplicates of toggle options.
            let conflict = matches!(
                (key, rw, sync, no_subtree_check, root_squash),
                ("rw", false, _, _, _)
                    | ("ro", true, _, _, _)
                    | ("sync", _, false, _, _)
                    | ("async", _, true, _, _)
                    | ("no_subtree_check", _, _, false, _)
                    | ("subtree_check", _, _, true, _)
                    | ("root_squash", _, _, _, false)
                    | ("no_root_squash", _, _, _, true)
            );
            if conflict {
                return Err(ShareErr::bad_request(format!(
                    "extra_opts '{tok}' conflicts with the selected toggle"
                )));
            }
            if !opts.iter().any(|existing| existing == tok) {
                opts.push(tok.to_string());
            }
        }
    }

    Ok(opts.join(","))
}

#[cfg(any(unix, test))]
fn format_nfs_line(path: &str, clients: &[(String, String)], comment: &str) -> String {
    let mut parts = Vec::with_capacity(clients.len() + 1);
    parts.push(path.to_string());
    for (c, o) in clients {
        if o.is_empty() {
            parts.push(c.clone());
        } else {
            parts.push(format!("{c}({o})"));
        }
    }
    let mut line = parts.join(" ");
    if !comment.is_empty() {
        line.push(' ');
        line.push_str(comment);
    }
    line
}

#[cfg(any(unix, test))]
fn find_nfs_entry(lines: &[String], path: &str, client: &str) -> Option<(usize, usize)> {
    for (li, line) in lines.iter().enumerate() {
        let Some((p, clients, _)) = split_nfs_line(line) else {
            continue;
        };
        if p == path {
            if let Some(ci) = clients.iter().position(|(c, _)| c == client) {
                return Some((li, ci));
            }
        }
    }
    None
}

#[cfg(any(unix, test))]
fn upsert_nfs_export(
    raw: &str,
    old_target: Option<(&str, &str)>,
    path: &str,
    client: &str,
    options: &str,
) -> Result<String, ShareErr> {
    let (mut lines, eol) = split_lines_preserve(raw);

    if let Some((old_path, old_client)) = old_target {
        let Some((old_li, old_ci)) = find_nfs_entry(&lines, old_path, old_client) else {
            return Err(ShareErr::not_found(format!(
                "NFS export '{old_path}' for '{old_client}' not found"
            )));
        };
        if (old_path != path || old_client != client) && find_nfs_entry(&lines, path, client).is_some() {
            return Err(ShareErr::conflict(format!(
                "NFS export '{path}' for '{client}' already exists"
            )));
        }

        let (p, mut clients, comment) = split_nfs_line(&lines[old_li]).expect("matched line");
        if old_path == path {
            clients[old_ci] = (client.to_string(), options.to_string());
            lines[old_li] = format_nfs_line(&p, &clients, &comment);
        } else if clients.len() == 1 {
            lines[old_li] = format_nfs_line(path, &[(client.to_string(), options.to_string())], &comment);
        } else {
            clients.remove(old_ci);
            lines[old_li] = format_nfs_line(&p, &clients, &comment);
            lines.push(format_nfs_line(path, &[(client.to_string(), options.to_string())], ""));
        }
    } else if let Some((li, ci)) = find_nfs_entry(&lines, path, client) {
        let (p, mut clients, comment) = split_nfs_line(&lines[li]).expect("matched line");
        clients[ci] = (client.to_string(), options.to_string());
        lines[li] = format_nfs_line(&p, &clients, &comment);
    } else {
        lines.push(format_nfs_line(path, &[(client.to_string(), options.to_string())], ""));
    }

    let mut result = lines.join(eol);
    if !result.is_empty() {
        result.push_str(eol);
    }
    Ok(result)
}

#[cfg(any(unix, test))]
fn delete_nfs_export(raw: &str, path: &str, client: &str) -> Result<String, ShareErr> {
    let (mut lines, eol) = split_lines_preserve(raw);
    let Some((li, ci)) = find_nfs_entry(&lines, path, client) else {
        return Err(ShareErr::not_found(format!(
            "NFS export '{path}' for '{client}' not found"
        )));
    };
    let (p, mut clients, comment) = split_nfs_line(&lines[li]).expect("matched line");
    if clients.len() <= 1 {
        lines.remove(li);
    } else {
        clients.remove(ci);
        lines[li] = format_nfs_line(&p, &clients, &comment);
    }

    let mut result = lines.join(eol);
    if !result.is_empty() {
        result.push_str(eol);
    }
    Ok(result)
}

#[cfg(unix)]
fn find_bin_opt(names: &[&str]) -> Option<String> {
    for name in names {
        for prefix in ["/usr/local/bin", "/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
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
fn helper_read_config(path: &str, allow_missing: bool) -> Result<String, ShareErr> {
    match helper_rpc(HelperOp::ConfigRead { path: path.to_string() }, 6) {
        Ok(v) => v
            .get("content")
            .and_then(|c| c.as_str())
            .map(str::to_string)
            .ok_or_else(|| ShareErr {
                status: 502,
                message: "helper returned malformed config response".into(),
            }),
        Err(e) if allow_missing && (e.contains("No such file") || e.contains("os error 2")) => {
            Ok(String::new())
        }
        Err(e) if e.contains("No such file") || e.contains("os error 2") => {
            Err(ShareErr::not_found(format!("config file {path} not found")))
        }
        Err(e) => Err(ShareErr::from_helper(e)),
    }
}

#[cfg(unix)]
fn read_for_overview(path: &str) -> String {
    match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            helper_read_config(path, true).unwrap_or_default()
        }
        Err(_) => String::new(),
    }
}

#[cfg(unix)]
fn helper_write_config(
    path: &str,
    content: String,
    validator: Option<ConfigValidator>,
) -> Result<Value, ShareErr> {
    if content.len() > MAX_CONFIG_BYTES {
        return Err(ShareErr::bad_request("config exceeds 1 MiB limit"));
    }
    helper_rpc(
        HelperOp::ConfigWrite {
            path: path.to_string(),
            content,
            validator,
        },
        12,
    )
    .map_err(ShareErr::from_helper)
}

#[cfg(unix)]
fn systemd_state(units: &[&str]) -> (String, String) {
    for unit in units {
        if let Ok(out) = Command::new("systemctl")
            .args(["show", "--property=LoadState,ActiveState", unit])
            .output()
        {
            if !out.status.success() {
                continue;
            }
            let text = String::from_utf8_lossy(&out.stdout);
            let mut load = "";
            let mut active = "";
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("LoadState=") {
                    load = v;
                } else if let Some(v) = line.strip_prefix("ActiveState=") {
                    active = v;
                }
            }
            if load != "not-found" && !active.is_empty() {
                return (unit.to_string(), active.to_string());
            }
        }
    }
    (units.first().copied().unwrap_or("").to_string(), "not-found".to_string())
}

#[cfg(unix)]
fn target_path(target: &str) -> Option<(&'static str, Option<ConfigValidator>)> {
    match target {
        "samba" => Some(("/etc/samba/smb.conf", Some(ConfigValidator::SambaTestparm))),
        "nfs" => Some(("/etc/exports", None)),
        _ => None,
    }
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_rpc(HelperOp::Ping, 2).is_ok();
    let smb_bin = find_bin_opt(&["smbd", "testparm"]);
    let (smb_unit, smb_active) = systemd_state(&["smbd.service", "smb.service"]);
    let smb_exists = std::path::Path::new("/etc/samba/smb.conf").is_file();
    let smb_shares = parse_smb_shares(&read_for_overview("/etc/samba/smb.conf"));

    let nfs_bin = find_bin_opt(&["exportfs"]);
    let (nfs_unit, nfs_active) = systemd_state(&["nfs-kernel-server.service", "nfs-server.service"]);
    let nfs_exists = std::path::Path::new("/etc/exports").is_file();
    let nfs_exports = parse_nfs_exports(&read_for_overview("/etc/exports"));

    json!({
        "source": "linux-samba-nfs",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "samba": {
            "installed": smb_bin.is_some() || smb_exists,
            "binary": smb_bin.unwrap_or_default(),
            "config_path": "/etc/samba/smb.conf",
            "config_exists": smb_exists,
            "service_unit": smb_unit,
            "active_state": smb_active,
            "shares": smb_shares,
        },
        "nfs": {
            "installed": nfs_bin.is_some() || nfs_exists,
            "binary": nfs_bin.unwrap_or_default(),
            "config_path": "/etc/exports",
            "config_exists": nfs_exists,
            "service_unit": nfs_unit,
            "active_state": nfs_active,
            "exports": nfs_exports,
        }
    })
}

#[cfg(unix)]
fn read_config(target: &str) -> Value {
    let Some((path, _)) = target_path(target) else {
        return json!({ "status": 400, "body": { "error": "target must be 'samba' or 'nfs'" } });
    };
    match std::fs::read_to_string(path) {
        Ok(content) => json!({
            "status": 200,
            "body": { "target": target, "path": path, "content": content, "size": content.len(), "via_helper": false }
        }),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            match helper_rpc(HelperOp::ConfigRead { path: path.to_string() }, 6) {
                Ok(mut v) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("target".into(), json!(target));
                        obj.insert("via_helper".into(), json!(true));
                    }
                    json!({ "status": 200, "body": v })
                }
                Err(he) => json!({ "status": 403, "body": { "error": format!("permission denied ({he})") } }),
            }
        }
        Err(e) => json!({ "status": 404, "body": { "error": format!("cannot read {path}: {e}") } }),
    }
}

#[cfg(unix)]
fn write_config(body: &Value) -> Value {
    let target = body.get("target").and_then(|v| v.as_str()).unwrap_or("").trim();
    let content = match body.get("content").and_then(|v| v.as_str()) {
        Some(c) => c,
        None => return json!({ "status": 400, "body": { "error": "missing 'content' field" } }),
    };
    if content.len() > MAX_CONFIG_BYTES {
        return json!({ "status": 400, "body": { "error": "config exceeds 1 MiB limit" } });
    }
    if content.contains('\0') {
        return json!({ "status": 400, "body": { "error": "config contains null byte" } });
    }
    let Some((path, validator)) = target_path(target) else {
        return json!({ "status": 400, "body": { "error": "target must be 'samba' or 'nfs'" } });
    };
    if target == "samba" {
        if let Err(err) = validate_smb_raw_config(content) {
            return err.into_response();
        }
    }
    match helper_write_config(path, content.to_string(), validator) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(err) => err.into_response(),
    }
}

#[cfg(unix)]
fn handle_samba_share_upsert(body: &Value) -> Value {
    let input = match SmbShareInput::from_json(body) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let raw = match helper_read_config("/etc/samba/smb.conf", false) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let updated = match upsert_smb_share(&raw, &input) {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    let res = match helper_write_config(
        "/etc/samba/smb.conf",
        updated,
        Some(ConfigValidator::SambaTestparm),
    ) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    json!({
        "status": 200,
        "body": {
            "ok": true,
            "name": input.name,
            "path": res.get("path").cloned().unwrap_or(json!("/etc/samba/smb.conf")),
            "backup": res.get("backup").cloned().unwrap_or(Value::Null),
            "overview": overview(),
        }
    })
}

#[cfg(unix)]
fn handle_samba_share_delete(body: &Value) -> Value {
    let name = match validate_smb_share_name(
        body.get("name").and_then(|v| v.as_str()).unwrap_or(""),
    ) {
        Ok(n) => n,
        Err(e) => return e.into_response(),
    };
    let raw = match helper_read_config("/etc/samba/smb.conf", false) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let updated = match delete_smb_share(&raw, &name) {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    let res = match helper_write_config(
        "/etc/samba/smb.conf",
        updated,
        Some(ConfigValidator::SambaTestparm),
    ) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    json!({
        "status": 200,
        "body": {
            "ok": true,
            "name": name,
            "path": res.get("path").cloned().unwrap_or(json!("/etc/samba/smb.conf")),
            "backup": res.get("backup").cloned().unwrap_or(Value::Null),
            "overview": overview(),
        }
    })
}

#[cfg(unix)]
fn handle_nfs_export_upsert(body: &Value) -> Value {
    let old_path = match body.get("old_path").and_then(|v| v.as_str()) {
        Some(s) if !s.trim().is_empty() => match validate_nfs_path(s) {
            Ok(p) => Some(p),
            Err(e) => return e.into_response(),
        },
        _ => None,
    };
    let old_client = match body.get("old_client").and_then(|v| v.as_str()) {
        Some(s) if !s.trim().is_empty() => match validate_nfs_client(s) {
            Ok(c) => Some(c),
            Err(e) => return e.into_response(),
        },
        _ => None,
    };
    let old_target = match (&old_path, &old_client) {
        (Some(p), Some(c)) => Some((p.as_str(), c.as_str())),
        (None, None) => None,
        _ => return ShareErr::bad_request("old_path and old_client must both be provided").into_response(),
    };

    let path = match validate_nfs_path(body.get("path").and_then(|v| v.as_str()).unwrap_or("")) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let client = match validate_nfs_client(body.get("client").and_then(|v| v.as_str()).unwrap_or("")) {
        Ok(c) => c,
        Err(e) => return e.into_response(),
    };
    let rw = match parse_bool_flag(body.get("rw"), "rw", false) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let sync = match parse_bool_flag(body.get("sync"), "sync", true) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let no_subtree_check = match parse_bool_flag(body.get("no_subtree_check"), "no_subtree_check", true) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let root_squash = match parse_bool_flag(body.get("root_squash"), "root_squash", true) {
        Ok(v) => v,
        Err(e) => return e.into_response(),
    };
    let extra_opts = body.get("extra_opts").and_then(|v| v.as_str()).unwrap_or("");
    let options = match build_nfs_options(rw, sync, no_subtree_check, root_squash, extra_opts) {
        Ok(o) => o,
        Err(e) => return e.into_response(),
    };

    let raw = match helper_read_config("/etc/exports", true) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let updated = match upsert_nfs_export(&raw, old_target, &path, &client, &options) {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    let res = match helper_write_config("/etc/exports", updated, None) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    json!({
        "status": 200,
        "body": {
            "ok": true,
            "export_path": path,
            "client": client,
            "options": options,
            "path": res.get("path").cloned().unwrap_or(json!("/etc/exports")),
            "backup": res.get("backup").cloned().unwrap_or(Value::Null),
            "overview": overview(),
        }
    })
}

#[cfg(unix)]
fn handle_nfs_export_delete(body: &Value) -> Value {
    let path = match validate_nfs_path(body.get("path").and_then(|v| v.as_str()).unwrap_or("")) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let client = match validate_nfs_client(body.get("client").and_then(|v| v.as_str()).unwrap_or("")) {
        Ok(c) => c,
        Err(e) => return e.into_response(),
    };
    let raw = match helper_read_config("/etc/exports", false) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let updated = match delete_nfs_export(&raw, &path, &client) {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    let res = match helper_write_config("/etc/exports", updated, None) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    json!({
        "status": 200,
        "body": {
            "ok": true,
            "export_path": path,
            "client": client,
            "path": res.get("path").cloned().unwrap_or(json!("/etc/exports")),
            "backup": res.get("backup").cloned().unwrap_or(Value::Null),
            "overview": overview(),
        }
    })
}

#[cfg(unix)]
fn reload_target(body: &Value) -> Value {
    let target = body.get("target").and_then(|v| v.as_str()).unwrap_or("").trim();
    let unit = match target {
        "samba" => {
            let (u, _) = systemd_state(&["smbd.service", "smb.service"]);
            if u == "smb.service" { "smb.service" } else { "smbd.service" }
        }
        "nfs" => {
            let (u, _) = systemd_state(&["nfs-kernel-server.service", "nfs-server.service"]);
            if u == "nfs-server.service" { "nfs-server.service" } else { "nfs-kernel-server.service" }
        }
        _ => return json!({ "status": 400, "body": { "error": "target must be 'samba' or 'nfs'" } }),
    };
    match helper_rpc(
        HelperOp::SystemdAction {
            unit: unit.to_string(),
            action: ServiceAction::Reload,
        },
        10,
    ) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

#[cfg(windows)]
fn overview() -> Value {
    let script = "Get-SmbShare | Select-Object Name, Path, Description, CurrentUsers | ConvertTo-Json -Compress";
    let shares = Command::new("powershell")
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
        .unwrap_or_default();
    json!({
        "source": "windows-smb",
        "pid": std::process::id(),
        "helper_available": false,
        "smb_shares": shares,
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let _body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        #[cfg(unix)]
        ("GET", "/config") => read_config(&query_param(_query, "target").unwrap_or_default()),
        #[cfg(unix)]
        ("POST", "/config") => write_config(_body),
        #[cfg(unix)]
        ("POST", "/samba/share") => handle_samba_share_upsert(_body),
        #[cfg(unix)]
        ("POST", "/samba/share/delete") => handle_samba_share_delete(_body),
        #[cfg(unix)]
        ("POST", "/nfs/export") => handle_nfs_export_upsert(_body),
        #[cfg(unix)]
        ("POST", "/nfs/export/delete") => handle_nfs_export_delete(_body),
        #[cfg(unix)]
        ("POST", "/reload") => reload_target(_body),
        #[cfg(not(unix))]
        ("GET", "/config")
        | ("POST", "/config")
        | ("POST", "/samba/share")
        | ("POST", "/samba/share/delete")
        | ("POST", "/nfs/export")
        | ("POST", "/nfs/export/delete")
        | ("POST", "/reload") => {
            json!({ "status": 501, "body": { "error": "share config editing via helper is Linux-only" } })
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
                    "id": "shares",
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
    fn parses_smb_and_nfs() {
        let smb = "\
# comment
[global]
  workgroup = WORKGROUP
[media]
  path = /srv/media
  comment = Media Library
  read only = yes
  guest ok = no
  browseable = yes
  valid users = alice @staff
  create mask = 0664
  directory mask = 0775
";
        let shares = parse_smb_shares(smb);
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0]["name"], "media");
        assert_eq!(shares[0]["path"], "/srv/media");
        assert_eq!(shares[0]["comment"], "Media Library");
        assert_eq!(shares[0]["read_only"], "yes");
        assert_eq!(shares[0]["guest_ok"], "no");
        assert_eq!(shares[0]["browseable"], "yes");
        assert_eq!(shares[0]["valid_users"], "alice @staff");
        assert_eq!(shares[0]["create_mask"], "0664");
        assert_eq!(shares[0]["directory_mask"], "0775");

        let nfs = "\
# /etc/exports
/srv/data 192.168.1.0/24(rw,sync,no_subtree_check) *(ro,sync)
";
        let ex = parse_nfs_exports(nfs);
        assert_eq!(ex.len(), 2);
        assert_eq!(ex[0]["line_idx"], 1);
        assert_eq!(ex[0]["path"], "/srv/data");
        assert_eq!(ex[0]["client"], "192.168.1.0/24");
        assert_eq!(ex[0]["options"], "rw,sync,no_subtree_check");
        assert_eq!(ex[1]["client"], "*");
        assert_eq!(ex[1]["options"], "ro,sync");
        assert_eq!(query_param("target=samba", "target"), Some("samba".into()));
    }

    #[test]
    fn validates_smb_security_guards() {
        assert_eq!(validate_smb_share_name("global").unwrap_err().status, 400);
        assert!(validate_smb_share_name("GLOBAL").unwrap_err().message.contains("reserved"));
        assert!(validate_smb_share_name("bad[name]").is_err());
        assert!(validate_smb_share_name("bad\nname").is_err());
        assert!(validate_smb_share_name("bad;name").is_err());
        assert!(validate_smb_share_name("Media_2026$").is_ok());

        assert!(validate_smb_path("srv/media").is_err());
        assert!(validate_smb_path("/srv/../etc").is_err());
        assert!(validate_smb_path("/srv/a\nb").is_err());
        assert!(validate_smb_path("/srv/My Media").is_ok());

        assert!(validate_smb_raw_config("[s]\n  root preexec = /bin/sh\n").is_err());
        assert!(validate_smb_raw_config("[s]\n  PreExec = id\n").is_err());
        assert!(validate_smb_raw_config("[s]\n  postexec = id\n").is_err());
        assert!(validate_smb_raw_config("[s]\n  root\tpostexec = id\n").is_err());
        assert!(validate_smb_raw_config("[s]\n  magic script = foo\n").is_err());
        assert!(validate_smb_raw_config("[global]\n  include = /tmp/evil\n").is_err());
        assert!(validate_smb_raw_config("[global]\n  # include = /tmp/ok\n[ok]\n  path = /srv/ok\n").is_ok());

        assert!(validate_smb_mask("create_mask", "0664").is_ok());
        assert!(validate_smb_mask("create_mask", "0999").is_err());
        assert!(validate_smb_valid_users("alice @staff").is_ok());
        assert!(validate_smb_valid_users("alice\nroot").is_err());
    }

    #[test]
    fn upserts_and_deletes_smb_shares_preserving_global_and_comments() {
        let initial = "\
# Main Samba config
[global]
   workgroup = WORKGROUP
   server string = NAS

# Media share comment
[media]
   path = /srv/media
   writable = yes
   force user = media
   read only = yes

# Backup comment
[backup]
   path = /srv/backup
   read only = yes
";
        let edit = SmbShareInput::from_json(&json!({
            "old_name": "media",
            "name": "movies",
            "path": "/srv/movies",
            "comment": "HD Movies",
            "read_only": false,
            "guest_ok": false,
            "browseable": true,
            "valid_users": "alice",
            "create_mask": "0664",
            "directory_mask": "0775",
        }))
        .unwrap();
        let after_edit = upsert_smb_share(initial, &edit).unwrap();
        assert!(after_edit.contains("# Main Samba config"));
        assert!(after_edit.contains("workgroup = WORKGROUP"));
        assert!(after_edit.contains("force user = media"));
        assert!(!after_edit.contains("writable = yes"));
        assert!(after_edit.contains("# Backup comment"));
        assert!(after_edit.contains("[movies]"));
        assert!(!after_edit.contains("[media]"));
        let parsed = parse_smb_shares(&after_edit);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0]["name"], "movies");
        assert_eq!(parsed[0]["read_only"], "no");
        assert_eq!(parsed[0]["valid_users"], "alice");

        let add = SmbShareInput::from_json(&json!({
            "name": "public",
            "path": "/srv/public",
            "read_only": true,
            "guest_ok": true,
            "browseable": true,
        }))
        .unwrap();
        let after_add = upsert_smb_share(&after_edit, &add).unwrap();
        assert_eq!(parse_smb_shares(&after_add).len(), 3);

        let after_del = delete_smb_share(&after_add, "movies").unwrap();
        assert!(after_del.contains("# Backup comment"));
        assert!(after_del.contains("[backup]"));
        assert!(after_del.contains("[public]"));
        assert!(!after_del.contains("[movies]"));
        assert_eq!(parse_smb_shares(&after_del).len(), 2);
    }

    #[test]
    fn validates_and_mutates_nfs_exports() {
        assert!(validate_nfs_path("/srv/data").is_ok());
        assert!(validate_nfs_path("/srv/../etc").is_err());
        assert!(validate_nfs_path("/srv/my data").is_err());
        assert!(validate_nfs_path("relative/path").is_err());

        assert!(validate_nfs_client("*").is_ok());
        assert!(validate_nfs_client("192.168.1.0/24").is_ok());
        assert!(validate_nfs_client("host.local").is_ok());
        assert!(validate_nfs_client("192.168.1.0/24;id").is_err());
        assert!(validate_nfs_client("192.168.1.1(rw)").is_err());

        assert_eq!(
            build_nfs_options(true, true, true, true, "all_squash,anonuid=1000").unwrap(),
            "rw,sync,no_subtree_check,root_squash,all_squash,anonuid=1000"
        );
        assert!(build_nfs_options(true, true, true, true, "bad;opt").is_err());
        assert!(build_nfs_options(true, true, true, true, "ro").is_err());
        assert!(build_nfs_options(true, true, true, true, "unknown_flag").is_err());
        assert!(build_nfs_options(true, true, true, true, "anonuid=abc").is_err());

        let initial = "\
# managed exports
/srv/data 192.168.1.0/24(rw,sync,no_subtree_check,root_squash) 10.0.0.2(ro,sync)
";
        let added = upsert_nfs_export(
            initial,
            None,
            "/srv/media",
            "*",
            "ro,sync,no_subtree_check,root_squash",
        )
        .unwrap();
        assert!(added.contains("# managed exports"));
        assert_eq!(parse_nfs_exports(&added).len(), 3);

        let edited = upsert_nfs_export(
            &added,
            Some(("/srv/data", "192.168.1.0/24")),
            "/srv/data",
            "192.168.2.0/24",
            "rw,sync,no_subtree_check,no_root_squash",
        )
        .unwrap();
        assert!(edited.contains("192.168.2.0/24(rw,sync,no_subtree_check,no_root_squash)"));
        assert!(edited.contains("10.0.0.2(ro,sync)"));

        let del_one = delete_nfs_export(&edited, "/srv/data", "10.0.0.2").unwrap();
        assert!(del_one.contains("192.168.2.0/24"));
        assert!(!del_one.contains("10.0.0.2"));

        let del_all = delete_nfs_export(&del_one, "/srv/media", "*").unwrap();
        assert!(del_all.contains("# managed exports"));
        assert_eq!(parse_nfs_exports(&del_all).len(), 1);
    }
}
