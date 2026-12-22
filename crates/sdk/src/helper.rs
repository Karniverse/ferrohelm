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
    ProcessSignal {
        pid: u32,
        #[serde(default)]
        force: bool,
    },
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
}
