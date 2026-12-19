//! Minimal client for the Linux socket-activated `ferrohelm-helper` daemon.

use ferrohelm_sdk::helper::HelperOp;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct HelperStatus {
    pub supported: bool,
    pub available: bool,
    pub socket_path: String,
    pub helper_version: Option<String>,
    pub detail: String,
}

#[cfg(unix)]
pub fn call_helper(socket_path: &str, op: &HelperOp) -> Result<serde_json::Value, String> {
    use ferrohelm_sdk::rpc::{RpcRequest, RpcResponse, decode_frame, encode_frame};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("helper socket unavailable ({socket_path}): {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut reader = stream
        .try_clone()
        .map_err(|e| format!("clone socket: {e}"))?;

    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| e.to_string())?,
    };
    encode_frame(&mut stream, &req).map_err(|e| format!("helper write: {e}"))?;
    let resp: RpcResponse =
        decode_frame(&mut reader).map_err(|e| format!("helper read: {e}"))?;
    if let Some(err) = resp.error {
        return Err(err.message);
    }
    Ok(resp.result.unwrap_or(serde_json::Value::Null))
}

#[cfg(not(unix))]
pub fn call_helper(_socket_path: &str, _op: &HelperOp) -> Result<serde_json::Value, String> {
    Err("ferrohelm-helper is Linux/Unix-only".into())
}

pub fn probe_status(socket_path: &str) -> HelperStatus {
    if !cfg!(unix) {
        return HelperStatus {
            supported: false,
            available: false,
            socket_path: socket_path.to_string(),
            helper_version: None,
            detail: "Linux-only privileged helper (not used on Windows).".into(),
        };
    }
    match call_helper(socket_path, &HelperOp::Ping) {
        Ok(val) => HelperStatus {
            supported: true,
            available: true,
            socket_path: socket_path.to_string(),
            helper_version: val
                .get("version")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            detail: "Connected to socket-activated ferrohelm-helper.".into(),
        },
        Err(e) => HelperStatus {
            supported: true,
            available: false,
            socket_path: socket_path.to_string(),
            helper_version: None,
            detail: e,
        },
    }
}
