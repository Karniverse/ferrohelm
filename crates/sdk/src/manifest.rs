//! Module manifest schema and capability declarations.

use serde::{Deserialize, Serialize};

/// Supported operating systems for a module binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatformOs {
    Linux,
    Windows,
}

/// Supported CPU architectures for a module binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    X86_64,
    Aarch64,
}

/// Whether a module is compiled into core or distributed as a standalone binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleTier {
    Builtin,
    External,
}

/// Explicit permission capability declared in `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Capability {
    FsRead { path: String },
    FsWrite { path: String },
    NetListen,
    NetOutbound,
    IpcDbus,
    SysMetrics,
    SysPty,
    SysPrivileged,
    ProcessControl,
    PackageManage,
    ContainerSocket,
}

/// Metadata describing a FerroHelm module and its security boundaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub protocol_version: u32,
    pub tier: ModuleTier,
    pub os: Vec<PlatformOs>,
    pub arch: Vec<Arch>,
    pub capabilities: Vec<Capability>,
    /// Optional module-specific idle timeout override in seconds.
    #[serde(default)]
    pub idle_timeout_secs: Option<u64>,
    /// Optional UI entrypoint relative to the module directory (e.g. `ui.js`).
    #[serde(default)]
    pub ui_entry: Option<String>,
}

impl ModuleManifest {
    /// Checks basic structural validity of a manifest before loading or installing.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("module id must be non-empty lowercase ASCII alphanumeric or '-'");
        }
        if self.name.trim().is_empty() {
            return Err("module name must not be empty");
        }
        if self.version.trim().is_empty() {
            return Err("module version must not be empty");
        }
        if self.protocol_version != crate::PROTOCOL_VERSION {
            return Err("unsupported protocol_version");
        }
        if self.os.is_empty() || self.arch.is_empty() {
            return Err("module must declare at least one supported os and arch");
        }
        if let Some(entry) = &self.ui_entry {
            if entry.is_empty() || entry.contains("..") || entry.starts_with('/') || entry.starts_with('\\') {
                return Err("ui_entry must be a safe relative path");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_manifest_passes() {
        let m = ModuleManifest {
            id: "services".into(),
            name: "Services".into(),
            version: "0.1.0".into(),
            description: "Manage systemd units and Windows SCM services.".into(),
            protocol_version: crate::PROTOCOL_VERSION,
            tier: ModuleTier::External,
            os: vec![PlatformOs::Linux, PlatformOs::Windows],
            arch: vec![Arch::X86_64, Arch::Aarch64],
            capabilities: vec![Capability::IpcDbus],
            idle_timeout_secs: Some(180),
            ui_entry: Some("ui.js".into()),
        };
        assert_eq!(m.validate(), Ok(()));
    }

    #[test]
    fn rejects_traversal_in_ui_entry() {
        let m = ModuleManifest {
            id: "bad-mod".into(),
            name: "Bad".into(),
            version: "0.1.0".into(),
            description: String::new(),
            protocol_version: crate::PROTOCOL_VERSION,
            tier: ModuleTier::External,
            os: vec![PlatformOs::Linux],
            arch: vec![Arch::X86_64],
            capabilities: vec![],
            idle_timeout_secs: None,
            ui_entry: Some("../escape.js".into()),
        };
        assert!(m.validate().is_err());
    }
}
