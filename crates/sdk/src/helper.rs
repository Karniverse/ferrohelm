//! Typed allowlist contract for the Linux privileged helper daemon (`ferrohelm-helper`).
//!
//! `ferrohelm-core` runs unprivileged and sends strictly typed [`HelperOp`] messages
//! over a mode-`0600` Unix Domain Socket. Arbitrary shell execution is intentionally
//! absent from this protocol.

use serde::{Deserialize, Serialize};

/// Default Unix Domain Socket path for `ferrohelm-helper`.
pub const DEFAULT_HELPER_SOCKET: &str = "/run/ferrohelm/helper.sock";

/// Maximum file size accepted by [`HelperOp::ConfigWrite`] (1 MiB).
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// Allowlisted `systemd` unit operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

impl ServiceAction {
    pub fn as_systemctl_verb(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Reload => "reload",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }
}

/// Optional pre-commit syntax validator executed after atomic config writes.
/// On validation failure, `ferrohelm-helper` rolls back from the `.bak` snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigValidator {
    NginxTest,
    FerronValidate,
    CaddyValidate,
    ApacheTest,
    SambaTestparm,
    NamedCheckConf,
    UnboundCheckConf,
    PostfixCheck,
    DoveconfCheck,
    QuadletDryRun,
}

/// Allowlisted Postfix queue actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailQueueVerb {
    Flush,
    Hold,
    Release,
    Delete,
}

/// Allowlisted KVM/libvirt VM lifecycle actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VmVerb {
    Start,
    Shutdown,
    Reboot,
    Pause,
    Resume,
}

/// Allowlisted host power actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerVerb {
    Reboot,
    Poweroff,
}

/// Firewall protocol selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallProto {
    Any,
    Tcp,
    Udp,
}

/// Firewall rule action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallRuleAction {
    Allow,
    Deny,
    Reject,
    Limit,
}

/// Firewall default policy direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallDirection {
    Incoming,
    Outgoing,
}

/// Allowlisted `ufw` firewall management operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum FirewallOp {
    Status,
    Enable,
    Disable,
    SetDefault {
        direction: FirewallDirection,
        action: FirewallRuleAction,
    },
    AddRule {
        port: String,
        proto: FirewallProto,
        action: FirewallRuleAction,
        #[serde(default)]
        from: Option<String>,
        #[serde(default)]
        comment: Option<String>,
    },
    DeleteRule {
        rule_num: u32,
    },
}

/// Async package manager job selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackageJobKind {
    Update,
    Upgrade {
        #[serde(default)]
        packages: Vec<String>,
    },
}

/// Maximum file chunk size returned by [`UserFsOp::ReadChunk`] / accepted by [`UserFsOp::UploadChunk`].
pub const USER_FS_CHUNK_BYTES: usize = 512 * 1024;

/// Allowlisted operations executed strictly dropped to a linked non-root OS user (`uid >= 1000`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum UserFsOp {
    List { path: String },
    ReadChunk { path: String, offset: u64, len: u32 },
    Write { path: String, content_b64: String, #[serde(default)] backup: bool },
    UploadChunk { path: String, offset: u64, data_b64: String },
    Mkdir { parent: String, name: String },
    Delete { path: String },
    DiffBackup { path: String },
    RestoreBackup { path: String },
}

/// Allowlisted crontab target managed via `ferrohelm-helper`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CronTarget {
    SystemCrontab,
    CronD { name: String },
    UserCrontab { user: String },
}

/// Validates a filename inside `/etc/cron.d/` (rejects dots, slashes, leading `-`).
pub fn validate_cron_d_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 64 {
        return Err("cron.d name must be 1-64 characters");
    }
    if name.starts_with('.') || name.starts_with('-') || name.contains("..") {
        return Err("cron.d name cannot start with '.' or '-' or contain '..'");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("cron.d name may only contain letters, digits, '_' and '-'");
    }
    Ok(())
}

/// Validates a username for per-user crontab inspection/editing (strict POSIX syntax).
pub fn validate_cron_user(user: &str) -> Result<(), &'static str> {
    if user.is_empty() || user.len() > 32 {
        return Err("cron user must be 1-32 characters");
    }
    let bytes = user.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err("cron user must start with an ASCII letter or '_'");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("cron user contains disallowed characters");
    }
    Ok(())
}

/// Explicit allowlisted operations executable by `ferrohelm-helper`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HelperOp {
    Ping,
    SystemdAction {
        unit: String,
        action: ServiceAction,
    },
    SystemdStatus {
        unit: String,
    },
    ConfigRead {
        path: String,
    },
    ConfigWrite {
        path: String,
        content: String,
        #[serde(default)]
        validator: Option<ConfigValidator>,
    },
    FirewallList,
    FirewallAction {
        action: FirewallOp,
    },
    MailQueueAction {
        queue_id: String,
        action: MailQueueVerb,
    },
    SetCpuGovernor {
        policy: String,
    },
    SysctlSet {
        key: String,
        value: String,
    },
    VmAction {
        name: String,
        action: VmVerb,
    },
    PowerAction {
        action: PowerVerb,
    },
    PackageUpdate,
    PackageUpgrade {
        #[serde(default)]
        packages: Vec<String>,
    },
    PackageJobStart {
        job: PackageJobKind,
    },
    PackageJobStatus {
        #[serde(default)]
        job_id: Option<String>,
    },
    ProcessSignal {
        pid: u32,
        #[serde(default)]
        force: bool,
    },
    PortOwners {
        port: u16,
        #[serde(default)]
        end_port: Option<u16>,
        proto: FirewallProto,
    },
    UnitRead {
        unit: String,
    },
    UnitWrite {
        unit: String,
        content: String,
        #[serde(default)]
        as_dropin: bool,
    },
    UserFs {
        os_user: String,
        #[serde(default)]
        writable: bool,
        action: UserFsOp,
    },
    CronList,
    CronRead {
        target: CronTarget,
    },
    CronWrite {
        target: CronTarget,
        content: String,
    },
    SelfUpdate {
        tag: String,
    },
}

/// Validates a non-root local OS username linkable to a FerroHelm account.
pub fn validate_os_user(user: &str) -> Result<(), &'static str> {
    if user.is_empty() || user.len() > 32 {
        return Err("os_user must be 1-32 characters");
    }
    let lower = user.to_ascii_lowercase();
    if matches!(lower.as_str(), "root" | "nobody" | "ferrohelm") {
        return Err("cannot link root, nobody, or ferrohelm system accounts");
    }
    let bytes = user.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err("os_user must start with an ASCII letter or '_'");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("os_user contains disallowed characters");
    }
    Ok(())
}

/// Validates an absolute path for `UserFs` operations (kernel UID/GID enforces real access).
pub fn validate_user_fs_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() || path.contains('\0') || path.contains('\\') {
        return Err("path contains invalid characters");
    }
    if !path.starts_with('/') {
        return Err("path must be absolute");
    }
    if path.split('/').any(|s| s == "..") {
        return Err("path must not contain '..' traversal");
    }
    Ok(())
}

const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Zero-dependency standard Base64 encoder (used for binary IPC chunks).
pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_STD[((n >> 18) & 63) as usize] as char);
        out.push(B64_STD[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64_STD[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_STD[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Zero-dependency standard Base64 decoder.
pub fn b64_decode(input: &str) -> Result<Vec<u8>, &'static str> {
    fn val(b: u8) -> Result<u32, &'static str> {
        match b {
            b'A'..=b'Z' => Ok((b - b'A') as u32),
            b'a'..=b'z' => Ok((b - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((b - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 character"),
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length");
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = if chunk[2] == b'=' { 0 } else { val(chunk[2])? };
        let d = if chunk[3] == b'=' { 0 } else { val(chunk[3])? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

/// Validates a systemd unit name editable through `UnitRead` / `UnitWrite`.
pub fn validate_editable_unit_name(unit: &str) -> Result<(), &'static str> {
    validate_unit_name(unit)?;
    if unit.ends_with(".service") || unit.ends_with(".timer") || unit.ends_with(".socket") {
        Ok(())
    } else {
        Err("unit must end with .service, .timer, or .socket")
    }
}

/// Validates a GitHub release tag for self-update (`beta`, `auto`, or `vX.Y.Z[-pre]`).
pub fn validate_release_tag(tag: &str) -> Result<(), &'static str> {
    if tag.is_empty() || tag.len() > 64 || tag != tag.trim() {
        return Err("release tag must be 1-64 characters with no surrounding whitespace");
    }
    if tag == "beta" || tag == "auto" {
        return Ok(());
    }
    if !tag.starts_with('v') || tag.contains("..") {
        return Err("release tag must be 'beta', 'auto', or start with 'v' (e.g. v0.2.0)");
    }
    if !tag
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    {
        return Err("release tag contains disallowed characters");
    }
    Ok(())
}

/// Validates a firewall port or port range (`1..=65535` or `start:end`).
pub fn validate_firewall_port(port: &str) -> Result<(), &'static str> {
    let p = port.trim();
    if p.is_empty() || p.len() > 11 {
        return Err("port must be 1-65535 or start:end");
    }
    if let Some((a, b)) = p.split_once(':') {
        if b.contains(':') {
            return Err("invalid port range");
        }
        let sa: u16 = a.parse().map_err(|_| "invalid start port")?;
        let sb: u16 = b.parse().map_err(|_| "invalid end port")?;
        if sa == 0 || sb == 0 || sa >= sb {
            return Err("port range must satisfy 1 <= start < end <= 65535");
        }
        Ok(())
    } else {
        let n: u16 = p.parse().map_err(|_| "invalid port number")?;
        if n == 0 {
            return Err("port must be 1-65535");
        }
        Ok(())
    }
}

/// Validates an optional firewall source address (`any`, IP, or IP/CIDR).
pub fn validate_firewall_from(from: &str) -> Result<(), &'static str> {
    let f = from.trim();
    if f.is_empty() || f.eq_ignore_ascii_case("any") {
        return Ok(());
    }
    if let Some((ip_s, mask_s)) = f.split_once('/') {
        let ip: std::net::IpAddr = ip_s.parse().map_err(|_| "invalid source IP in CIDR")?;
        let mask: u8 = mask_s.parse().map_err(|_| "invalid CIDR prefix length")?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        if mask > max {
            return Err("CIDR prefix out of range");
        }
        Ok(())
    } else {
        let _: std::net::IpAddr = f.parse().map_err(|_| "invalid source IP address")?;
        Ok(())
    }
}

/// Validates an optional firewall rule comment (safe printable ASCII, max 64 chars).
pub fn validate_firewall_comment(comment: &str) -> Result<(), &'static str> {
    if comment.len() > 64 {
        return Err("comment must be at most 64 characters");
    }
    if !comment
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'-' | b':' | b'/' | b'(' | b')'))
    {
        return Err("comment contains disallowed characters");
    }
    Ok(())
}

/// Rejects reading sensitive private key / credential files inside allowlisted config dirs.
pub fn is_sensitive_key_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".key")
        || lower.ends_with(".pem")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.ends_with("/rndc.key")
        || lower.contains("/private/")
        || lower.ends_with(".secret")
}

/// Validates a PID before sending `SIGTERM`/`SIGKILL` from `ferrohelm-helper`.
pub fn validate_signal_pid(pid: u32, helper_pid: u32, caller_pid: u32) -> Result<(), &'static str> {
    if pid <= 1 {
        return Err("refusing to signal PID <= 1");
    }
    if pid == helper_pid {
        return Err("refusing to signal ferrohelm-helper itself");
    }
    if caller_pid > 0 && pid == caller_pid {
        return Err("refusing to signal the calling process");
    }
    Ok(())
}

/// Validates a package name (rejects leading `-`, slashes, spaces, and shell chars).
pub fn validate_package_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 128 {
        return Err("package name must be 1-128 characters");
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return Err("package name must start with an ASCII letter or digit");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b':' | b'~' | b'_' | b'-'))
    {
        return Err("package name contains disallowed characters");
    }
    Ok(())
}

/// Directory prefixes allowed for [`HelperOp::ConfigWrite`] / [`HelperOp::ConfigRead`].
pub const ALLOWED_CONFIG_DIRS: &[&str] = &[
    "/etc/nginx/",
    "/etc/ferron/",
    "/etc/caddy/",
    "/etc/apache2/",
    "/etc/samba/",
    "/etc/bind/",
    "/etc/unbound/",
    "/etc/postfix/",
    "/etc/dovecot/",
    "/etc/containers/systemd/",
    "/etc/ferrohelm/",
];

/// Exact single files allowed for [`HelperOp::ConfigWrite`] / [`HelperOp::ConfigRead`].
pub const ALLOWED_CONFIG_FILES: &[&str] = &[
    "/etc/ferron.kdl",
    "/etc/ferron.yaml",
    "/etc/exports",
    "/etc/nftables.conf",
    "/etc/fstab",
];

/// Strict allowlist of tunable `sysctl` keys (no arbitrary kernel writes).
pub const ALLOWED_SYSCTL_KEYS: &[&str] = &[
    "vm.swappiness",
    "vm.vfs_cache_pressure",
    "vm.dirty_ratio",
    "vm.dirty_background_ratio",
    "net.core.rmem_max",
    "net.core.wmem_max",
    "net.core.default_qdisc",
    "net.ipv4.tcp_congestion_control",
    "net.ipv4.ip_forward",
    "net.ipv6.conf.all.forwarding",
    "fs.inotify.max_user_watches",
];

/// Validates a Postfix queue ID (hex uppercase or `"ALL"` for flush).
pub fn validate_queue_id(id: &str) -> Result<(), &'static str> {
    if id == "ALL" {
        return Ok(());
    }
    if id.is_empty() || id.len() > 24 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("invalid mail queue id");
    }
    Ok(())
}

/// Validates a safe `sysctl` key and value.
pub fn validate_sysctl(key: &str, value: &str) -> Result<(), &'static str> {
    if !ALLOWED_SYSCTL_KEYS.contains(&key) {
        return Err("sysctl key is outside allowlist");
    }
    if value.is_empty()
        || value.len() > 32
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("sysctl value contains disallowed characters");
    }
    Ok(())
}

/// Validates a safe CPU scaling governor name.
pub fn validate_governor(policy: &str) -> Result<(), &'static str> {
    const ALLOWED: &[&str] = &[
        "performance",
        "powersave",
        "ondemand",
        "conservative",
        "schedutil",
        "userspace",
    ];
    if ALLOWED.contains(&policy) {
        Ok(())
    } else {
        Err("unsupported CPU governor policy")
    }
}

/// Validates a KVM/libvirt VM domain name.
pub fn validate_vm_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 64 || name.starts_with('-') || name.contains("..") {
        return Err("invalid VM name");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("VM name contains disallowed characters");
    }
    Ok(())
}

/// Validates a `systemd` unit name (rejects leading `-`, slashes, spaces, shell chars).
pub fn validate_unit_name(unit: &str) -> Result<(), &'static str> {
    if unit.is_empty() || unit.len() > 128 {
        return Err("unit name must be 1-128 characters");
    }
    if unit.starts_with('-') || unit.contains("..") {
        return Err("invalid unit name prefix or sequence");
    }
    if !unit
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':'))
    {
        return Err("unit name contains disallowed characters");
    }
    Ok(())
}

/// Validates a target config path against the explicit deny-by-default allowlist.
pub fn validate_config_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() || path.contains('\0') || path.contains('\\') {
        return Err("config path contains invalid characters");
    }
    if !path.starts_with('/') {
        return Err("config path must be absolute");
    }
    if path.split('/').any(|seg| seg == "..") {
        return Err("config path must not contain '..' traversal");
    }
    if path.ends_with('/') {
        return Err("config path must refer to a file, not a directory");
    }
    if ALLOWED_CONFIG_FILES.contains(&path) {
        return Ok(());
    }
    if ALLOWED_CONFIG_DIRS.iter().any(|dir| path.starts_with(dir)) {
        return Ok(());
    }
    if let Some(name) = path.strip_prefix("/etc/") {
        if !name.contains('/') && name.starts_with("auto.") && name.len() > 5 {
            return Ok(());
        }
    }
    Err("config path is outside the helper allowlist")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_name_validation() {
        assert!(validate_unit_name("nginx.service").is_ok());
        assert!(validate_unit_name("smbd").is_ok());
        assert!(validate_unit_name("user@1000.service").is_ok());
        assert!(validate_unit_name("").is_err());
        assert!(validate_unit_name("--force").is_err());
        assert!(validate_unit_name("foo;id").is_err());
        assert!(validate_unit_name("../ssh.service").is_err());
        assert!(validate_unit_name("a/b.service").is_err());
    }

    #[test]
    fn config_path_allowlist() {
        assert!(validate_config_path("/etc/nginx/sites-available/app.conf").is_ok());
        assert!(validate_config_path("/etc/ferron.kdl").is_ok());
        assert!(validate_config_path("/etc/ferron.yaml").is_ok());
        assert!(validate_config_path("/etc/ferron/ferron.kdl").is_ok());
        assert!(validate_config_path("/etc/caddy/Caddyfile").is_ok());
        assert!(validate_config_path("/etc/apache2/sites-available/000-default.conf").is_ok());
        assert!(validate_config_path("/etc/samba/smb.conf").is_ok());
        assert!(validate_config_path("/etc/exports").is_ok());
        assert!(validate_config_path("/etc/ferrohelm/config.toml").is_ok());
        assert!(validate_config_path("/etc/nftables.conf").is_ok());
        assert!(validate_config_path("/etc/fstab").is_ok());
        assert!(validate_config_path("/etc/auto.usb").is_ok());

        // Deny everything sensitive or traversing
        assert!(validate_config_path("/etc/shadow").is_err());
        assert!(validate_config_path("/etc/passwd").is_err());
        assert!(validate_config_path("/etc/sudoers").is_err());
        assert!(validate_config_path("/etc/ssh/sshd_config").is_err());
        assert!(validate_config_path("/etc/nginx/../../etc/shadow").is_err());
        assert!(validate_config_path("/etc/ferron/../../etc/shadow").is_err());
        assert!(validate_config_path("/etc/nginx/").is_err());
        assert!(validate_config_path("/etc/ferron/").is_err());
        assert!(validate_config_path("relative/nginx.conf").is_err());
        assert!(validate_config_path("/etc/auto.dir/evil").is_err());
    }

    #[test]
    fn package_name_validation() {
        assert!(validate_package_name("curl").is_ok());
        assert!(validate_package_name("libssl3t64:amd64").is_ok());
        assert!(validate_package_name("g++-14").is_ok());
        assert!(validate_package_name("python3.13_minimal").is_ok());
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("--force-yes").is_err());
        assert!(validate_package_name("curl;id").is_err());
        assert!(validate_package_name("../pkg").is_err());
        assert!(validate_package_name("a b").is_err());
    }

    #[test]
    fn signal_pid_validation() {
        assert!(validate_signal_pid(125715, 200, 100).is_ok());
        assert!(validate_signal_pid(0, 200, 100).is_err());
        assert!(validate_signal_pid(1, 200, 100).is_err());
        assert!(validate_signal_pid(200, 200, 100).is_err());
        assert!(validate_signal_pid(100, 200, 100).is_err());
        assert!(validate_signal_pid(42, 200, 0).is_ok());
    }

    #[test]
    fn firewall_and_key_path_validation() {
        assert!(validate_firewall_port("22").is_ok());
        assert!(validate_firewall_port("8000:8010").is_ok());
        assert!(validate_firewall_port("0").is_err());
        assert!(validate_firewall_port("9000:8000").is_err());
        assert!(validate_firewall_port("22;id").is_err());
        assert!(validate_firewall_from("any").is_ok());
        assert!(validate_firewall_from("192.168.1.0/24").is_ok());
        assert!(validate_firewall_from("::1").is_ok());
        assert!(validate_firewall_from("192.168.1.0/33").is_err());
        assert!(validate_firewall_from("1.2.3.4;rm").is_err());
        assert!(validate_firewall_comment("Allow LAN SSH (v4)").is_ok());
        assert!(validate_firewall_comment("bad\"quote").is_err());
        assert!(is_sensitive_key_path("/etc/bind/rndc.key"));
        assert!(is_sensitive_key_path("/etc/nginx/ssl/privkey.pem"));
        assert!(!is_sensitive_key_path("/etc/nginx/nginx.conf"));
    }

    #[test]
    fn release_tag_validation() {
        assert!(validate_release_tag("beta").is_ok());
        assert!(validate_release_tag("auto").is_ok());
        assert!(validate_release_tag("v0.2.0").is_ok());
        assert!(validate_release_tag("v1.0.0-rc.1+build.4").is_ok());
        assert!(validate_release_tag("").is_err());
        assert!(validate_release_tag(" beta ").is_err());
        assert!(validate_release_tag("beta;id").is_err());
        assert!(validate_release_tag("v1..2").is_err());
        assert!(validate_release_tag("../x").is_err());
        assert!(validate_release_tag("0.2.0").is_err());

        assert!(validate_editable_unit_name("aria2.service").is_ok());
        assert!(validate_editable_unit_name("backup.timer").is_ok());
        assert!(validate_editable_unit_name("ferrohelm.socket").is_ok());
        assert!(validate_editable_unit_name("nginx").is_err());
        assert!(validate_editable_unit_name("../ssh.service").is_err());

        assert!(validate_os_user("ubuntu").is_ok());
        assert!(validate_os_user("KarMukil").is_ok());
        assert!(validate_os_user("kar_mukil-1").is_ok());
        assert!(validate_os_user("root").is_err());
        assert!(validate_os_user("Root").is_err());
        assert!(validate_os_user("nobody").is_err());
        assert!(validate_os_user("ferrohelm").is_err());
        assert!(validate_os_user("-bad").is_err());
        assert!(validate_user_fs_path("/home/ubuntu/notes.txt").is_ok());
        assert!(validate_user_fs_path("/home/ubuntu/../etc/shadow").is_err());
        assert!(validate_user_fs_path("relative/path").is_err());

        let sample = b"FerroHelm chunk!\x00\xff\x01";
        let enc = b64_encode(sample);
        assert_eq!(b64_decode(&enc).unwrap(), sample);

        assert!(validate_cron_d_name("nightly-backup").is_ok());
        assert!(validate_cron_d_name("my_job2").is_ok());
        assert!(validate_cron_d_name(".hidden").is_err());
        assert!(validate_cron_d_name("a/b").is_err());
        assert!(validate_cron_d_name("job.bak").is_err());
        assert!(validate_cron_user("root").is_ok());
        assert!(validate_cron_user("KarMukil").is_ok());
        assert!(validate_cron_user("bad;id").is_err());
    }
}
