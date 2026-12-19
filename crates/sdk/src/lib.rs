//! Shared contracts for FerroHelm core and downloadable modules.
//!
//! Keeps module manifests, capability declarations, length-prefixed RPC framing,
//! and cross-platform OS traits in one lightweight, dependency-minimal crate.

pub mod helper;
pub mod manifest;
pub mod rpc;
pub mod traits;
#[cfg(feature = "verify")]
pub mod verify;

pub use helper::{
    ConfigValidator, DEFAULT_HELPER_SOCKET, HelperOp, MAX_CONFIG_BYTES, PowerVerb, ServiceAction,
    validate_config_path, validate_unit_name,
};

pub use manifest::{Arch, Capability, ModuleManifest, ModuleTier, PlatformOs};
pub use rpc::{MAX_FRAME_BYTES, RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
pub use traits::{
    FirewallProvider, LogEntry, LogProvider, MetricsProvider, MetricsSnapshot, PtyProvider,
    ServiceInfo, ServiceProvider, ServiceState,
};

/// Current SDK / RPC protocol version.
pub const PROTOCOL_VERSION: u32 = 1;
