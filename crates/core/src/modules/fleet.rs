//! Fleet Watch — zero-idle, read-only multi-node pull hub using scoped Bearer `fh_...` tokens.
//! Polls peers **only** when requested (`GET /api/fleet/poll`); zero background threads or timers.

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path as FsPath;
use std::process::{Command, Stdio};

#[cfg(feature = "mod-auth")]
use axum::extract::Extension;
#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetPeer {
    pub id: String,
    pub name: String,
    pub url: String,
    pub token: String,
}

fn validate_peer_url(raw: &str) -> Result<String, &'static str> {
    let t = raw.trim().trim_end_matches('/');
    if !(t.starts_with("http://") || t.starts_with("https://")) {
        return Err("peer URL must start with http:// or https://");
    }
    if t.len() > 256 || t.contains(['\r', '\n', '\0', ' ', '"', '\'']) {
        return Err("peer URL contains disallowed characters");
    }
    let after_scheme = t.split_once("://").map(|x| x.1).unwrap_or("");
    let host = after_scheme
        .split(&['/', '?', '#', ':'][..])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.is_empty() || host.starts_with("169.254.") {
        return Err("peer host is invalid or blocked");
    }
    Ok(t.to_string())
}

fn load_peers(data_dir: &FsPath) -> Vec<FleetPeer> {
    let p = data_dir.join("fleet.json");
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<FleetPeer>>(&s).ok())
        .unwrap_or_default()
}

fn save_peers(data_dir: &FsPath, peers: &[FleetPeer]) -> std::io::Result<()> {
    let p = data_dir.join("fleet.json");
    let tmp = data_dir.join("fleet.json.tmp");
    let raw = serde_json::to_string_pretty(peers)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(raw.as_bytes())?;
    let _ = f.sync_all();
    drop(f);
    std::fs::rename(&tmp, &p)
}

fn curl_json_bearer(url: &str, token: &str) -> Result<Value, String> {
    // Pass Authorization header via curl stdin (-K -) so bearer tokens never appear in process argv.
    let mut child = Command::new("curl")
        .args(["-fsS", "--max-time", "4", "-K", "-", "--", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl unavailable: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "header = \"Authorization: Bearer {token}\"");
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { "peer unreachable".into() } else { err });
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid JSON: {e}"))
}

fn mask_peer(p: &FleetPeer) -> Value {
    let tok_hint: String = p.token.chars().take(10).collect();
    json!({
        "id": p.id,
        "name": p.name,
        "url": p.url,
        "token_hint": if p.token.is_empty() { String::new() } else { format!("{tok_hint}…") },
    })
}

async fn list_peers(State(state): State<AppState>) -> Json<Value> {
    let peers: Vec<Value> = load_peers(&state.config.data_dir)
        .iter()
        .map(mask_peer)
        .collect();
    Json(json!({ "peers": peers }))
}

#[derive(Deserialize)]
struct AddPeerPayload {
    name: String,
    url: String,
    token: String,
}

async fn add_peer(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<AddPeerPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let name = body.name.trim().to_string();
    if name.is_empty() || name.len() > 64 {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "name must be 1-64 chars" }))).into_response();
    }
    let url = match validate_peer_url(&body.url) {
        Ok(u) => u,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    };
    let token = body.token.trim().to_string();
    if token.contains(['\r', '\n', '"', '\\']) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid token characters" }))).into_response();
    }

    let mut peers = load_peers(&state.config.data_dir);
    let id = format!("node-{}", crate::state::unix_ms());
    peers.push(FleetPeer { id: id.clone(), name: name.clone(), url: url.clone(), token });
    if let Err(e) = save_peers(&state.config.data_dir, &peers) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response();
    }
    state.record_audit(&actor, "fleet.add", format!("Added peer {name} ({url})"));
    Json(json!({ "ok": true, "id": id })).into_response()
}

async fn remove_peer(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let mut peers = load_peers(&state.config.data_dir);
    let before = peers.len();
    peers.retain(|p| p.id != id);
    if peers.len() == before {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "peer not found" }))).into_response();
    }
    if let Err(e) = save_peers(&state.config.data_dir, &peers) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response();
    }
    state.record_audit(&actor, "fleet.remove", format!("Removed peer {id}"));
    Json(json!({ "ok": true })).into_response()
}

async fn poll_fleet(State(state): State<AppState>) -> Json<Value> {
    let peers = load_peers(&state.config.data_dir);
    let results = tokio::task::spawn_blocking(move || {
        peers
            .into_iter()
            .map(|p| {
                let diag = curl_json_bearer(&format!("{}/api/system/diagnostics", p.url), &p.token);
                let doc = curl_json_bearer(&format!("{}/api/system/doctor", p.url), &p.token);
                let vit = curl_json_bearer(&format!("{}/api/vitals/snapshot", p.url), &p.token);
                match (diag, doc, vit) {
                    (Ok(d), Ok(dr), Ok(v)) => {
                        let mem_t = v["memory_total_bytes"].as_f64().unwrap_or(0.0);
                        let mem_u = v["memory_used_bytes"].as_f64().unwrap_or(0.0);
                        json!({
                            "id": p.id,
                            "name": p.name,
                            "url": p.url,
                            "online": true,
                            "cpu_pct": v["cpu_usage_percent"].as_f64().unwrap_or(0.0),
                            "mem_pct": if mem_t > 0.0 { (mem_u / mem_t) * 100.0 } else { 0.0 },
                            "uptime_secs": v["uptime_secs"].as_u64().unwrap_or(0),
                            "doctor_score": dr["score"].as_i64().unwrap_or(0),
                            "rss_kb": d["rss_kb"].as_u64().unwrap_or(0),
                            "os": d["os"].as_str().unwrap_or(""),
                            "arch": d["arch"].as_str().unwrap_or(""),
                            "helper_ok": d["helper"]["available"].as_bool().unwrap_or(false),
                            "audit_ok": d["audit_chain"]["ok"].as_bool().unwrap_or(false),
                            "external_running": d["external_running"].as_u64().unwrap_or(0),
                            "external_installed": d["external_installed"].as_u64().unwrap_or(0),
                        })
                    }
                    (e1, e2, e3) => {
                        let msg = e1.err().or(e2.err()).or(e3.err()).unwrap_or_else(|| "poll failed".into());
                        json!({
                            "id": p.id,
                            "name": p.name,
                            "url": p.url,
                            "online": false,
                            "error": msg,
                        })
                    }
                }
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Json(json!({ "nodes": results }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/fleet/peers", get(list_peers).post(add_peer))
        .route("/fleet/peers/{id}", delete(remove_peer))
        .route("/fleet/poll", get(poll_fleet))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_url_validation() {
        assert!(validate_peer_url("http://192.168.1.4:9090").is_ok());
        assert!(validate_peer_url("https://node1.example.com/").is_ok());
        assert!(validate_peer_url("file:///etc/passwd").is_err());
        assert!(validate_peer_url("http://169.254.169.254").is_err());
        assert!(validate_peer_url("http://evil.com\nheader=x").is_err());
    }
}
