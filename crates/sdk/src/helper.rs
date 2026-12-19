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
    CaddyValidate,
    SambaTestparm,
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
    ConfigWrite {
        path: String,
        content: String,
        #[serde(default)]
        validator: Option<ConfigValidator>,
    },
    FirewallList,
    PowerAction {
        action: PowerVerb,
    },
}

/// Directory prefixes allowed for [`HelperOp::ConfigWrite`].
pub const ALLOWED_CONFIG_DIRS: &[&str] = &[
    "/etc/nginx/",
    "/etc/caddy/",
    "/etc/apache2/",
    "/etc/samba/",
    "/etc/ferrohelm/",
];

/// Exact single files allowed for [`HelperOp::ConfigWrite`].
pub const ALLOWED_CONFIG_FILES: &[&str] = &["/etc/nftables.conf", "/etc/fstab"];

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
        assert!(validate_config_path("/etc/caddy/Caddyfile").is_ok());
        assert!(validate_config_path("/etc/samba/smb.conf").is_ok());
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
        assert!(validate_config_path("/etc/nginx/").is_err());
        assert!(validate_config_path("relative/nginx.conf").is_err());
        assert!(validate_config_path("/etc/auto.dir/evil").is_err());
    }
}
