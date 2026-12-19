//! Length-prefixed JSON RPC envelope for Unix Domain Socket / Named Pipe IPC.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};

/// Upper bound for a single IPC frame (16 MiB) to protect low-RAM hosts.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

/// Encodes a serializable message as a 4-byte little-endian length prefix + JSON payload.
pub fn encode_frame<T: Serialize, W: Write>(writer: &mut W, msg: &T) -> io::Result<()> {
    let payload = serde_json::to_vec(msg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "RPC frame exceeds MAX_FRAME_BYTES",
        ));
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

/// Decodes a single length-prefixed JSON message, enforcing [`MAX_FRAME_BYTES`].
pub fn decode_frame<T: for<'de> Deserialize<'de>, R: Read>(reader: &mut R) -> io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incoming RPC frame exceeds MAX_FRAME_BYTES",
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn round_trip_request_frame() {
        let req = RpcRequest {
            id: 42,
            method: "core.hello".into(),
            params: serde_json::json!({ "client": "ferrohelm-core" }),
        };
        let mut buf = Vec::new();
        encode_frame(&mut buf, &req).expect("encode");
        let decoded: RpcRequest = decode_frame(&mut Cursor::new(buf)).expect("decode");
        assert_eq!(decoded, req);
    }

    #[test]
    fn rejects_oversized_frame_header() {
        let bad_len = (MAX_FRAME_BYTES as u32 + 1).to_le_bytes();
        let res: io::Result<RpcRequest> = decode_frame(&mut Cursor::new(bad_len));
        assert!(res.is_err());
    }
}
