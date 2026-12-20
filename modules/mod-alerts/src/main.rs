//! Standalone FerroHelm external module: `alerts`.
//!
//! Stores threshold alert rules (`rules.json`, mode 0600 on Unix) and cooldown /
//! fired-alert history (`alerts_state.json`, mode 0600 on Unix). Evaluates real
//! host CPU, RAM, root disk, and 1m load metrics and dispatches log, HTTPS
//! webhook, or HTTPS ntfy notifications with strict SSRF checks.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const RULES_FILENAME: &str = "rules.json";
const STATE_FILENAME: &str = "alerts_state.json";
const MAX_HISTORY: usize = 50;
const MAX_RULES: usize = 64;
const MAX_ENDPOINT_LEN: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct AlertRule {
    id: String,
    name: String,
    metric: String,
    op: String,
    threshold: f64,
    cooldown_secs: u64,
    channel: String,
    endpoint: String,
    enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FiredAlert {
    ts: u64,
    rule_id: String,
    rule_name: String,
    metric: String,
    op: String,
    threshold: f64,
    value: f64,
    channel: String,
    target: String,
    ok: bool,
    delivery: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AlertsState {
    #[serde(default)]
    last_fired: BTreeMap<String, u64>,
    #[serde(default)]
    history: Vec<FiredAlert>,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct HostMetrics {
    cpu_pct: f64,
    mem_pct: f64,
    disk_root_pct: f64,
    load_1m: f64,
}

impl HostMetrics {
    fn get(self, metric: &str) -> Option<f64> {
        match metric {
            "cpu_pct" => Some(self.cpu_pct),
            "mem_pct" => Some(self.mem_pct),
            "disk_root_pct" => Some(self.disk_root_pct),
            "load_1m" => Some(self.load_1m),
            _ => None,
        }
    }
}

fn state_dir() -> PathBuf {
    match std::env::var("FH_STATE_DIR") {
        Ok(s) if !s.trim().is_empty() => PathBuf::from(s.trim()),
        _ => PathBuf::from("./state"),
    }
}

fn rules_path() -> PathBuf {
    state_dir().join(RULES_FILENAME)
}

fn alerts_state_path() -> PathBuf {
    state_dir().join(STATE_FILENAME)
}

fn write_file_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(content)?;
    let _ = f.sync_all();
    drop(f);
    std::fs::rename(&tmp, path)
}

fn load_rules(path: &Path) -> Vec<AlertRule> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<AlertRule>>(&s).ok())
        .unwrap_or_default()
}

fn save_rules(path: &Path, rules: &[AlertRule]) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(rules)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_file_atomic(path, &bytes)
}

fn load_state(path: &Path) -> AlertsState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<AlertsState>(&s).ok())
        .unwrap_or_default()
}

fn save_state(path: &Path, state: &AlertsState) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_file_atomic(path, &bytes)
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn round2(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (v * 100.0).round() / 100.0
}

fn validate_rule_id(raw: &str) -> Result<String, &'static str> {
    let id = raw.trim();
    if id.is_empty() || id.len() > 48 {
        return Err("rule id must be 1-48 characters");
    }
    if id.starts_with('-') || id.contains("..") {
        return Err("invalid rule id");
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err("rule id may only contain lowercase letters, digits, '-', and '_'");
    }
    Ok(id.to_string())
}

fn slugify_rule_id(name: &str, now_secs: u64) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for b in name.bytes() {
        if slug.len() >= 28 {
            break;
        }
        let lb = b.to_ascii_lowercase();
        if lb.is_ascii_alphanumeric() {
            slug.push(lb as char);
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let clean = slug.trim_matches('-');
    let suffix = now_secs % 1_000_000;
    if clean.is_empty() {
        format!("rule-{suffix}")
    } else {
        format!("{clean}-{suffix}")
    }
}

fn validate_rule_name(raw: &str) -> Result<String, &'static str> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 80 {
        return Err("rule name must be 1-80 characters");
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("rule name contains control characters");
    }
    Ok(name.to_string())
}

fn validate_metric(raw: &str) -> Result<&'static str, &'static str> {
    match raw.trim() {
        "cpu_pct" => Ok("cpu_pct"),
        "mem_pct" => Ok("mem_pct"),
        "disk_root_pct" => Ok("disk_root_pct"),
        "load_1m" => Ok("load_1m"),
        _ => Err("metric must be cpu_pct, mem_pct, disk_root_pct, or load_1m"),
    }
}

fn validate_op(raw: &str) -> Result<&'static str, &'static str> {
    match raw.trim() {
        "gt" => Ok("gt"),
        "lt" => Ok("lt"),
        _ => Err("op must be gt or lt"),
    }
}

fn validate_channel(raw: &str) -> Result<&'static str, &'static str> {
    match raw.trim() {
        "log" => Ok("log"),
        "webhook" => Ok("webhook"),
        "ntfy" => Ok("ntfy"),
        _ => Err("channel must be log, webhook, or ntfy"),
    }
}

fn validate_threshold(metric: &str, value: f64) -> Result<f64, &'static str> {
    if !value.is_finite() {
        return Err("threshold must be a finite number");
    }
    match metric {
        "load_1m" if (0.0..=10_000.0).contains(&value) => Ok(round2(value)),
        "load_1m" => Err("load_1m threshold must be between 0 and 10000"),
        _ if (0.0..=100.0).contains(&value) => Ok(round2(value)),
        _ => Err("percentage threshold must be between 0 and 100"),
    }
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_private()
        || ip.is_broadcast()
        || ip.is_multicast()
        || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT 100.64.0.0/10
        || o[0] >= 240 // reserved
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg0 & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (seg0 & 0xffc0) == 0xfe80 // fe80::/10 link-local
}

fn is_obfuscated_ip(host: &str) -> bool {
    // Reject single-token integer/hex/octal IPs and partial dotted numeric forms.
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return true;
    }
    parts.iter().all(|p| {
        if let Some(hex) = p.strip_prefix("0x").or_else(|| p.strip_prefix("0X")) {
            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
        } else {
            p.bytes().all(|b| b.is_ascii_digit())
        }
    })
}

fn validate_endpoint(raw: &str) -> Result<String, &'static str> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("https:// endpoint URL is required for webhook/ntfy");
    }
    if url.len() > MAX_ENDPOINT_LEN {
        return Err("endpoint URL exceeds maximum length");
    }
    if url.starts_with('-') || url.contains('\\') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("endpoint URL contains disallowed characters");
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return Err("endpoint URL must use https://");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err("endpoint URL missing host");
    }
    if authority.contains('@') {
        return Err("endpoint URL must not contain userinfo");
    }

    let host_raw = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ip_str, tail)) = after_open.split_once(']') else {
            return Err("invalid bracketed IPv6 host");
        };
        if !tail.is_empty() {
            let Some(port_str) = tail.strip_prefix(':') else {
                return Err("invalid host suffix after IPv6 address");
            };
            let port = port_str.parse::<u16>().map_err(|_| "invalid port")?;
            if port == 0 {
                return Err("invalid port");
            }
        }
        let ip: Ipv6Addr = ip_str.parse().map_err(|_| "invalid IPv6 address")?;
        if is_blocked_ipv6(ip) {
            return Err("endpoint host is blocked (SSRF protection)");
        }
        ip_str
    } else {
        let (h, maybe_port) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if let Some(port_str) = maybe_port {
            let port = port_str.parse::<u16>().map_err(|_| "invalid port")?;
            if port == 0 {
                return Err("invalid port");
            }
        }
        let lower = h.to_ascii_lowercase();
        if lower.is_empty()
            || lower == "localhost"
            || lower.ends_with(".localhost")
            || lower == "ip6-localhost"
            || lower == "ip6-loopback"
            || lower == "metadata"
            || lower == "metadata.google.internal"
        {
            return Err("endpoint host is blocked (SSRF protection)");
        }
        if let Ok(ip4) = lower.parse::<Ipv4Addr>() {
            if is_blocked_ipv4(ip4) {
                return Err("endpoint host is blocked (SSRF protection)");
            }
        } else {
            if is_obfuscated_ip(&lower) {
                return Err("obfuscated numeric IP hosts are blocked");
            }
            if !lower.contains('.')
                || lower.starts_with('.')
                || lower.ends_with('.')
                || lower.starts_with('-')
                || lower.ends_with('-')
                || lower.contains("..")
                || !lower
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                return Err("endpoint host must be a valid public domain or IP");
            }
        }
        h
    };

    if host_raw.is_empty() {
        return Err("endpoint URL missing host");
    }
    Ok(url.to_string())
}

fn mask_endpoint(channel: &str, endpoint: &str) -> String {
    if channel == "log" || endpoint.trim().is_empty() {
        return String::new();
    }
    let Some(rest) = endpoint.trim().strip_prefix("https://") else {
        return "https://•••".into();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_only = authority.rsplit('@').next().unwrap_or(authority);
    if host_only.is_empty() {
        "https://•••".into()
    } else {
        format!("https://{host_only}/•••")
    }
}

fn rule_to_public_json(rule: &AlertRule) -> Value {
    json!({
        "id": rule.id,
        "name": rule.name,
        "metric": rule.metric,
        "op": rule.op,
        "threshold": rule.threshold,
        "cooldown_secs": rule.cooldown_secs,
        "channel": rule.channel,
        "endpoint_masked": mask_endpoint(&rule.channel, &rule.endpoint),
        "has_endpoint": !rule.endpoint.is_empty(),
        "enabled": rule.enabled,
    })
}

fn check_condition(op: &str, value: f64, threshold: f64) -> bool {
    match op {
        "gt" => value > threshold,
        "lt" => value < threshold,
        _ => false,
    }
}

fn should_fire(rule: &AlertRule, value: f64, last_fired_ts: Option<u64>, now_ts: u64) -> bool {
    if !rule.enabled || !value.is_finite() {
        return false;
    }
    if !check_condition(&rule.op, value, rule.threshold) {
        return false;
    }
    match last_fired_ts {
        Some(prev) => now_ts.saturating_sub(prev) >= rule.cooldown_secs,
        None => true,
    }
}

fn sanitize_header_value(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control())
        .take(80)
        .collect()
}

fn find_curl() -> Option<String> {
    #[cfg(unix)]
    {
        for prefix in ["/usr/local/bin", "/usr/bin", "/bin"] {
            let p = format!("{prefix}/curl");
            if Path::new(&p).is_file() {
                return Some(p);
            }
        }
        None
    }
    #[cfg(windows)]
    {
        let out = Command::new("where").arg("curl.exe").output().ok()?;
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

fn dispatch_alert(rule: &AlertRule, value: f64, now_ts: u64) -> (bool, String) {
    if rule.channel == "log" {
        return (true, "logged".into());
    }
    let endpoint = match validate_endpoint(&rule.endpoint) {
        Ok(u) => u,
        Err(e) => return (false, format!("blocked: {e}")),
    };
    let Some(curl_bin) = find_curl() else {
        return (false, "curl binary not found".into());
    };

    let op_sym = if rule.op == "gt" { ">" } else { "<" };
    let msg = format!(
        "FerroHelm alert '{}': {} = {:.2} {} {:.2}",
        rule.name, rule.metric, value, op_sym, rule.threshold
    );

    let out = if rule.channel == "webhook" {
        let payload = json!({
            "source": "ferrohelm-alerts",
            "ts": now_ts,
            "rule_id": rule.id,
            "rule_name": rule.name,
            "metric": rule.metric,
            "op": rule.op,
            "threshold": rule.threshold,
            "value": round2(value),
            "message": msg,
        })
        .to_string();
        Command::new(&curl_bin)
            .args([
                "--silent",
                "--show-error",
                "--fail",
                "--max-time",
                "5",
                "--connect-timeout",
                "3",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "0",
                "-X",
                "POST",
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                &payload,
                "--",
                &endpoint,
            ])
            .output()
    } else {
        let title_hdr = format!("Title: FerroHelm: {}", sanitize_header_value(&rule.name));
        Command::new(&curl_bin)
            .args([
                "--silent",
                "--show-error",
                "--fail",
                "--max-time",
                "5",
                "--connect-timeout",
                "3",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "0",
                "-X",
                "POST",
                "-H",
                &title_hdr,
                "-H",
                "Priority: default",
                "--data-binary",
                &msg,
                "--",
                &endpoint,
            ])
            .output()
    };

    match out {
        Ok(res) if res.status.success() => (true, "delivered".into()),
        Ok(res) => {
            let err_txt = String::from_utf8_lossy(&res.stderr).trim().to_string();
            let short: String = err_txt.chars().take(120).collect();
            (
                false,
                if short.is_empty() {
                    format!("curl exited {}", res.status.code().unwrap_or(-1))
                } else {
                    short
                },
            )
        }
        Err(e) => (false, format!("exec failed: {e}")),
    }
}

#[cfg(unix)]
fn parse_proc_stat(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let nums: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|t| t.parse::<u64>().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3].saturating_add(nums.get(4).copied().unwrap_or(0));
    let total: u64 = nums.iter().take(8).copied().sum();
    Some((idle, total))
}

#[cfg(unix)]
fn parse_proc_meminfo(text: &str) -> f64 {
    let mut mem_total = 0u64;
    let mut mem_avail: Option<u64> = None;
    let mut mem_free = 0u64;
    let mut buffers = 0u64;
    let mut cached = 0u64;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(k), Some(v_str)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(v) = v_str.parse::<u64>() else {
            continue;
        };
        match k {
            "MemTotal:" => mem_total = v,
            "MemAvailable:" => mem_avail = Some(v),
            "MemFree:" => mem_free = v,
            "Buffers:" => buffers = v,
            "Cached:" => cached = v,
            _ => {}
        }
    }
    let avail = mem_avail.unwrap_or_else(|| mem_free.saturating_add(buffers).saturating_add(cached));
    if mem_total > 0 {
        round2((mem_total.saturating_sub(avail) as f64) / (mem_total as f64) * 100.0)
    } else {
        0.0
    }
}

#[cfg(unix)]
fn parse_proc_loadavg(text: &str) -> f64 {
    text.split_whitespace()
        .next()
        .and_then(|t| t.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(round2)
        .unwrap_or(0.0)
}

#[cfg(any(unix, test))]
fn parse_df_root_pct(text: &str) -> f64 {
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 5 {
            if let Some(pct_str) = cols[4].strip_suffix('%') {
                if let Ok(v) = pct_str.parse::<f64>() {
                    return round2(v.clamp(0.0, 100.0));
                }
            }
        }
    }
    0.0
}

#[cfg(unix)]
fn read_host_metrics() -> HostMetrics {
    use std::time::Duration;

    let c1 = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| parse_proc_stat(&s));
    std::thread::sleep(Duration::from_millis(120));
    let c2 = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| parse_proc_stat(&s));
    let cpu_pct = match (c1, c2) {
        (Some((i1, tot1)), Some((i2, tot2))) if tot2 > tot1 => {
            let d_tot = (tot2 - tot1) as f64;
            let d_idle = i2.saturating_sub(i1) as f64;
            round2(((d_tot - d_idle) / d_tot * 100.0).clamp(0.0, 100.0))
        }
        _ => 0.0,
    };

    let mem_pct = std::fs::read_to_string("/proc/meminfo")
        .map(|s| parse_proc_meminfo(&s))
        .unwrap_or(0.0);
    let load_1m = std::fs::read_to_string("/proc/loadavg")
        .map(|s| parse_proc_loadavg(&s))
        .unwrap_or(0.0);
    let disk_root_pct = Command::new("df")
        .args(["-P", "/"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_df_root_pct(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(0.0);

    HostMetrics {
        cpu_pct,
        mem_pct,
        disk_root_pct,
        load_1m,
    }
}

#[cfg(windows)]
fn read_host_metrics() -> HostMetrics {
    let script = concat!(
        "$cpu = 0; $mem = 0; $disk = 0; $load = 0; ",
        "try { $cpu = (Get-Counter '\\Processor(_Total)\\% Processor Time' -ErrorAction Stop).CounterSamples[0].CookedValue } catch {}; ",
        "try { $os = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop; if ($os.TotalVisibleMemorySize -gt 0) { $mem = (($os.TotalVisibleMemorySize - $os.FreePhysicalMemory) / $os.TotalVisibleMemorySize) * 100 } } catch {}; ",
        "try { $d = Get-CimInstance Win32_LogicalDisk -Filter \"DeviceID='C:'\" -ErrorAction Stop; if ($d.Size -gt 0) { $disk = (($d.Size - $d.FreeSpace) / $d.Size) * 100 } } catch {}; ",
        "try { $load = (Get-Counter '\\System\\Processor Queue Length' -ErrorAction Stop).CounterSamples[0].CookedValue } catch {}; ",
        "@{ cpu=[double]$cpu; mem=[double]$mem; disk=[double]$disk; load=[double]$load } | ConvertTo-Json -Compress"
    );

    let parsed = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok());

    let get_f64 = |k: &str| {
        parsed
            .as_ref()
            .and_then(|v| v.get(k))
            .and_then(|x| x.as_f64())
            .filter(|x| x.is_finite())
            .unwrap_or(0.0)
    };

    HostMetrics {
        cpu_pct: round2(get_f64("cpu").clamp(0.0, 100.0)),
        mem_pct: round2(get_f64("mem").clamp(0.0, 100.0)),
        disk_root_pct: round2(get_f64("disk").clamp(0.0, 100.0)),
        load_1m: round2(get_f64("load").max(0.0)),
    }
}

fn query_param(query: &str, key: &str) -> Option<String> {
    let q = query.strip_prefix('?').unwrap_or(query);
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        if k == key {
            return Some(url_decode(v));
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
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

fn upsert_rule(body: &Value, rules: &mut Vec<AlertRule>, rpath: &Path) -> Value {
    let existing_id = body
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let existing_idx = if let Some(raw_id) = existing_id {
        let id = match validate_rule_id(raw_id) {
            Ok(v) => v,
            Err(e) => return json!({ "status": 400, "body": { "error": e } }),
        };
        rules.iter().position(|r| r.id == id)
    } else {
        None
    };

    // Fast toggle path when updating an existing rule without resending all fields.
    if let Some(idx) = existing_idx {
        let prev = rules[idx].clone();
        let name = match body.get("name").and_then(|v| v.as_str()) {
            Some(s) => match validate_rule_name(s) {
                Ok(v) => v,
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            },
            None => prev.name.clone(),
        };
        let metric = match body.get("metric").and_then(|v| v.as_str()) {
            Some(s) => match validate_metric(s) {
                Ok(v) => v.to_string(),
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            },
            None => prev.metric.clone(),
        };
        let op = match body.get("op").and_then(|v| v.as_str()) {
            Some(s) => match validate_op(s) {
                Ok(v) => v.to_string(),
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            },
            None => prev.op.clone(),
        };
        let threshold_raw = body
            .get("threshold")
            .and_then(|v| v.as_f64())
            .unwrap_or(prev.threshold);
        let threshold = match validate_threshold(&metric, threshold_raw) {
            Ok(v) => v,
            Err(e) => return json!({ "status": 400, "body": { "error": e } }),
        };
        let cooldown_secs = body
            .get("cooldown_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(prev.cooldown_secs)
            .min(604_800);
        let channel = match body.get("channel").and_then(|v| v.as_str()) {
            Some(s) => match validate_channel(s) {
                Ok(v) => v.to_string(),
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            },
            None => prev.channel.clone(),
        };
        let endpoint = if channel == "log" {
            String::new()
        } else {
            let incoming = body
                .get("endpoint")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if incoming.is_empty() && prev.channel == channel && !prev.endpoint.is_empty() {
                prev.endpoint.clone()
            } else {
                match validate_endpoint(incoming) {
                    Ok(u) => u,
                    Err(e) => return json!({ "status": 400, "body": { "error": e } }),
                }
            }
        };
        let enabled = body
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(prev.enabled);

        let updated = AlertRule {
            id: prev.id,
            name,
            metric,
            op,
            threshold,
            cooldown_secs,
            channel,
            endpoint,
            enabled,
        };
        rules[idx] = updated.clone();
        if let Err(e) = save_rules(rpath, rules) {
            return json!({ "status": 500, "body": { "error": format!("failed to persist rules: {e}") } });
        }
        return json!({ "status": 200, "body": { "ok": true, "rule": rule_to_public_json(&updated) } });
    }

    if rules.len() >= MAX_RULES {
        return json!({ "status": 400, "body": { "error": "maximum rule limit reached (64)" } });
    }

    let name = match validate_rule_name(body.get("name").and_then(|v| v.as_str()).unwrap_or("")) {
        Ok(v) => v,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    let id = match existing_id {
        Some(raw) => match validate_rule_id(raw) {
            Ok(v) => v,
            Err(e) => return json!({ "status": 400, "body": { "error": e } }),
        },
        None => {
            let candidate = slugify_rule_id(&name, unix_secs());
            if rules.iter().any(|r| r.id == candidate) {
                format!("{}-{}", candidate.chars().take(40).collect::<String>(), rules.len() + 1)
            } else {
                candidate
            }
        }
    };
    let metric = match validate_metric(body.get("metric").and_then(|v| v.as_str()).unwrap_or("")) {
        Ok(v) => v.to_string(),
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    let op = match validate_op(body.get("op").and_then(|v| v.as_str()).unwrap_or("gt")) {
        Ok(v) => v.to_string(),
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    let threshold_raw = match body.get("threshold").and_then(|v| v.as_f64()) {
        Some(v) => v,
        None => return json!({ "status": 400, "body": { "error": "threshold number is required" } }),
    };
    let threshold = match validate_threshold(&metric, threshold_raw) {
        Ok(v) => v,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    let cooldown_secs = body
        .get("cooldown_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(300)
        .min(604_800);
    let channel = match validate_channel(body.get("channel").and_then(|v| v.as_str()).unwrap_or("log")) {
        Ok(v) => v.to_string(),
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    let endpoint = if channel == "log" {
        String::new()
    } else {
        match validate_endpoint(body.get("endpoint").and_then(|v| v.as_str()).unwrap_or("")) {
            Ok(u) => u,
            Err(e) => return json!({ "status": 400, "body": { "error": e } }),
        }
    };
    let enabled = body.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);

    let rule = AlertRule {
        id,
        name,
        metric,
        op,
        threshold,
        cooldown_secs,
        channel,
        endpoint,
        enabled,
    };
    rules.push(rule.clone());
    if let Err(e) = save_rules(rpath, rules) {
        return json!({ "status": 500, "body": { "error": format!("failed to persist rules: {e}") } });
    }
    json!({ "status": 200, "body": { "ok": true, "rule": rule_to_public_json(&rule) } })
}

fn delete_rule(
    body: &Value,
    query: &str,
    rules: &mut Vec<AlertRule>,
    state: &mut AlertsState,
    rpath: &Path,
    spath: &Path,
) -> Value {
    let raw_id = body
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| query_param(query, "id"))
        .unwrap_or_default();

    let id = match validate_rule_id(&raw_id) {
        Ok(v) => v,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };

    let before = rules.len();
    rules.retain(|r| r.id != id);
    if rules.len() == before {
        return json!({ "status": 404, "body": { "error": "rule not found" } });
    }
    state.last_fired.remove(&id);
    if let Err(e) = save_rules(rpath, rules) {
        return json!({ "status": 500, "body": { "error": format!("failed to persist rules: {e}") } });
    }
    let _ = save_state(spath, state);
    json!({ "status": 200, "body": { "ok": true, "id": id } })
}

fn evaluate_rules(rules: &[AlertRule], state: &mut AlertsState, spath: &Path) -> Value {
    let metrics = read_host_metrics();
    let now = unix_secs();
    let mut fired_now = Vec::new();
    let mut evaluated_count = 0usize;

    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let Some(value) = metrics.get(&rule.metric) else {
            continue;
        };
        evaluated_count += 1;
        let last = state.last_fired.get(&rule.id).copied();
        if should_fire(rule, value, last, now) {
            let (ok, delivery) = dispatch_alert(rule, value, now);
            let entry = FiredAlert {
                ts: now,
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                metric: rule.metric.clone(),
                op: rule.op.clone(),
                threshold: rule.threshold,
                value: round2(value),
                channel: rule.channel.clone(),
                target: mask_endpoint(&rule.channel, &rule.endpoint),
                ok,
                delivery,
            };
            state.last_fired.insert(rule.id.clone(), now);
            state.history.insert(0, entry.clone());
            if state.history.len() > MAX_HISTORY {
                state.history.truncate(MAX_HISTORY);
            }
            fired_now.push(entry);
        }
    }

    if !fired_now.is_empty() {
        if let Err(e) = save_state(spath, state) {
            return json!({ "status": 500, "body": { "error": format!("failed to persist alert state: {e}") } });
        }
    }

    json!({
        "status": 200,
        "body": {
            "ok": true,
            "metrics": metrics,
            "evaluated_count": evaluated_count,
            "fired": fired_now,
            "history": state.history,
        }
    })
}

fn handle_http(
    params: &Value,
    rules: &mut Vec<AlertRule>,
    state: &mut AlertsState,
    rpath: &Path,
    spath: &Path,
) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => {
            let metrics = read_host_metrics();
            let public_rules: Vec<Value> = rules.iter().map(rule_to_public_json).collect();
            json!({
                "status": 200,
                "body": {
                    "source": if cfg!(windows) { "windows-alerts" } else { "linux-alerts" },
                    "pid": std::process::id(),
                    "metrics": metrics,
                    "rules": public_rules,
                    "fired": state.history,
                }
            })
        }
        ("POST", "/rules") => upsert_rule(body, rules, rpath),
        ("DELETE", "/rules") => delete_rule(body, query, rules, state, rpath, spath),
        ("POST", "/evaluate") => evaluate_rules(rules, state, spath),
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    let rpath = rules_path();
    let spath = alerts_state_path();
    let mut rules = load_rules(&rpath);
    let mut state = load_state(&spath);

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "alerts",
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
                result: Some(handle_http(&req.params, &mut rules, &mut state, &rpath, &spath)),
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

    fn sample_rule(op: &str, threshold: f64, cooldown_secs: u64, enabled: bool) -> AlertRule {
        AlertRule {
            id: "cpu-high".into(),
            name: "High CPU".into(),
            metric: "cpu_pct".into(),
            op: op.into(),
            threshold,
            cooldown_secs,
            channel: "log".into(),
            endpoint: String::new(),
            enabled,
        }
    }

    #[test]
    fn rule_evaluation_threshold_and_op() {
        let gt_rule = sample_rule("gt", 80.0, 60, true);
        assert!(!should_fire(&gt_rule, 79.9, None, 1000));
        assert!(!should_fire(&gt_rule, 80.0, None, 1000));
        assert!(should_fire(&gt_rule, 80.1, None, 1000));

        let lt_rule = sample_rule("lt", 20.0, 60, true);
        assert!(should_fire(&lt_rule, 19.5, None, 1000));
        assert!(!should_fire(&lt_rule, 20.0, None, 1000));
        assert!(!should_fire(&lt_rule, 25.0, None, 1000));

        let disabled = sample_rule("gt", 10.0, 60, false);
        assert!(!should_fire(&disabled, 99.0, None, 1000));
        assert!(!should_fire(&gt_rule, f64::NAN, None, 1000));
    }

    #[test]
    fn rule_cooldown_logic() {
        let rule = sample_rule("gt", 80.0, 300, true);
        assert!(should_fire(&rule, 90.0, None, 1000));
        assert!(!should_fire(&rule, 90.0, Some(1000), 1000));
        assert!(!should_fire(&rule, 90.0, Some(1000), 1299));
        assert!(should_fire(&rule, 90.0, Some(1000), 1300));
        assert!(should_fire(&rule, 90.0, Some(1000), 1500));
    }

    #[test]
    fn ssrf_url_validation() {
        assert!(validate_endpoint("https://ntfy.sh/ferrohelm-alerts").is_ok());
        assert!(validate_endpoint("https://hooks.example.com:8443/hook?token=abc").is_ok());
        assert!(validate_endpoint("https://93.184.216.34/webhook").is_ok());

        for bad in [
            "",
            "http://ntfy.sh/topic",
            "file:///etc/passwd",
            "https://localhost/hook",
            "https://sub.localhost/hook",
            "https://127.0.0.1/hook",
            "https://127.5.5.5:443/hook",
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.1/hook",
            "https://172.16.0.5/hook",
            "https://192.168.1.10/hook",
            "https://0.0.0.0/hook",
            "https://100.64.0.1/hook",
            "https://[::1]/hook",
            "https://[fe80::1]/hook",
            "https://[fc00::1]/hook",
            "https://[::ffff:127.0.0.1]/hook",
            "https://safe.example.com@127.0.0.1/hook",
            "https://2130706433/hook",
            "https://0x7f000001/hook",
            "https://redis/hook",
            "https://metadata.google.internal/computeMetadata/v1/",
            "-https://ntfy.sh/topic",
            "https://ntfy.sh/bad\nheader",
        ] {
            assert!(validate_endpoint(bad).is_err(), "expected reject for: {bad}");
        }
    }

    #[test]
    fn masks_secret_endpoints() {
        assert_eq!(mask_endpoint("log", ""), "");
        assert_eq!(
            mask_endpoint("webhook", "https://hooks.example.com/services/T0/B0/SECRET?sig=1"),
            "https://hooks.example.com/•••"
        );
        assert_eq!(
            mask_endpoint("ntfy", "https://ntfy.sh/my-private-topic-xyz"),
            "https://ntfy.sh/•••"
        );
    }

    #[test]
    fn validates_rule_ids_and_metrics() {
        assert_eq!(validate_rule_id("cpu-warn_1"), Ok("cpu-warn_1".into()));
        assert!(validate_rule_id("-bad").is_err());
        assert!(validate_rule_id("a..b").is_err());
        assert!(validate_rule_id("UPPER").is_err());
        assert!(validate_metric("cpu_pct").is_ok());
        assert!(validate_metric("disk_root_pct").is_ok());
        assert!(validate_metric("swap_pct").is_err());
    }

    #[test]
    fn parses_df_root_output() {
        let sample = "\
Filesystem     1024-blocks     Used Available Capacity Mounted on
/dev/sda1        100000000 62000000  33000000      65% /
";
        assert!((parse_df_root_pct(sample) - 65.0).abs() < 0.01);
    }
}
