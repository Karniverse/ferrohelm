//! Minimal starter template for a custom FerroHelm external module.
//!
//! Protocol: length-prefixed JSON-RPC 2.0 over stdin/stdout (see `ferrohelm_sdk::rpc`).
//! FerroHelm spawns this binary on demand when a user opens the module tab or calls
//! `/api/m/<id>/*`, and stops it cleanly via `core.shutdown` after `idle_timeout_secs`.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

const MODULE_ID: &str = "example";

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Optional helper call snippet (only works when `manifest.json` declares `sys_privileged`
/// and `ferrohelm-helper` is connected on Linux):
///
/// ```ignore
/// #[cfg(unix)]
/// fn helper_rpc(op: ferrohelm_sdk::helper::HelperOp) -> Result<Value, String> {
///     use std::os::unix::net::UnixStream;
///     let sock = std::env::var("FH_HELPER_SOCKET").map_err(|_| "FH_HELPER_SOCKET unset")?;
///     let mut stream = UnixStream::connect(sock).map_err(|e| e.to_string())?;
///     let mut reader = stream.try_clone().map_err(|e| e.to_string())?;
///     let req = RpcRequest {
///         id: 1,
///         method: "helper.op".into(),
///         params: serde_json::to_value(op).map_err(|e| e.to_string())?,
///     };
///     encode_frame(&mut stream, &req).map_err(|e| e.to_string())?;
///     let resp: RpcResponse = decode_frame(&mut reader).map_err(|e| e.to_string())?;
///     if let Some(err) = resp.error { return Err(err.message); }
///     Ok(resp.result.unwrap_or(Value::Null))
/// }
/// ```

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({
            "status": 200,
            "body": {
                "module": MODULE_ID,
                "version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "pid": std::process::id(),
                "timestamp": unix_secs(),
                "message": "Hello from your custom FerroHelm module!"
            }
        }),
        ("POST", "/echo") => {
            let text = body
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if text.is_empty() {
                return json!({ "status": 400, "body": { "error": "text is required" } });
            }
            if text.len() > 256 {
                return json!({ "status": 400, "body": { "error": "text must be <= 256 chars" } });
            }
            json!({
                "status": 200,
                "body": {
                    "ok": true,
                    "echo": text,
                    "timestamp": unix_secs()
                }
            })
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
                    "id": MODULE_ID,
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
