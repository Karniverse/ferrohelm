//! Built-in WebSocket PTY terminal (`portable-pty` — POSIX PTY & Windows ConPTY).

use crate::state::AppState;
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::Deserialize;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::mpsc;

#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

const MAX_PTY_SESSIONS: usize = 8;
static ACTIVE_PTYS: AtomicUsize = AtomicUsize::new(0);

#[derive(Deserialize)]
struct TermQuery {
    cols: Option<u16>,
    rows: Option<u16>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ClientMsg {
    Input { data: String },
    Resize { cols: u16, rows: u16 },
}

fn default_shell() -> CommandBuilder {
    #[cfg(windows)]
    {
        let shell = std::env::var("COMSPEC")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "powershell.exe".into());
        let mut cmd = CommandBuilder::new(shell);
        if let Ok(cwd) = std::env::current_dir() {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd
    }
    #[cfg(unix)]
    {
        let env_shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty() && !s.contains("nologin") && !s.contains("/false") && std::path::Path::new(s).is_file());
        let shell = env_shell.unwrap_or_else(|| {
            if std::path::Path::new("/bin/bash").is_file() {
                "/bin/bash".into()
            } else {
                "/bin/sh".into()
            }
        });
        let mut cmd = CommandBuilder::new(shell);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let home = std::env::var("HOME")
            .ok()
            .filter(|s| !s.is_empty() && std::path::Path::new(s).is_dir())
            .unwrap_or_else(|| "/tmp".into());
        cmd.env("HOME", &home);
        cmd.cwd(&home);
        cmd
    }
}

struct StreamGuard {
    state: AppState,
    child: Option<Box<dyn portable_pty::Child + Send + Sync>>,
}
impl Drop for StreamGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        ACTIVE_PTYS.fetch_sub(1, Ordering::Relaxed);
        self.state.active_streams.fetch_sub(1, Ordering::Relaxed);
        self.state.touch();
    }
}

async fn send_err(socket: &mut WebSocket, msg: &str) {
    let _ = socket
        .send(Message::Text(format!("\r\n\x1b[31m[terminal error] {msg}\x1b[0m\r\n").into()))
        .await;
}

async fn handle_socket(mut socket: WebSocket, state: AppState, actor: String, cols: u16, rows: u16) {
    state.active_streams.fetch_add(1, Ordering::Relaxed);
    ACTIVE_PTYS.fetch_add(1, Ordering::Relaxed);
    state.touch();
    let mut guard = StreamGuard {
        state: state.clone(),
        child: None,
    };
    state.record_audit(&actor, "terminal.open", format!("PTY session opened ({cols}x{rows})"));

    let pty_system = native_pty_system();
    let pair = match pty_system.openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(p) => p,
        Err(e) => {
            send_err(&mut socket, &format!("openpty failed: {e}")).await;
            return;
        }
    };

    let child = match tokio::task::spawn_blocking(move || pair.slave.spawn_command(default_shell())).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            send_err(&mut socket, &format!("spawn shell failed: {e}")).await;
            return;
        }
        Err(e) => {
            send_err(&mut socket, &format!("spawn task failed: {e}")).await;
            return;
        }
    };
    guard.child = Some(child);

    let mut reader = match pair.master.try_clone_reader() {
        Ok(r) => r,
        Err(e) => {
            send_err(&mut socket, &format!("pty reader failed: {e}")).await;
            return;
        }
    };
    let mut writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(e) => {
            send_err(&mut socket, &format!("pty writer failed: {e}")).await;
            return;
        }
    };

    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Dedicated blocking writer task prevents full PTY buffer from stalling single-thread Tokio.
    let (in_tx, mut in_rx) = mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        while let Some(data) = in_rx.blocking_recv() {
            if writer.write_all(&data).is_err() {
                break;
            }
            let _ = writer.flush();
        }
    });

    let (mut ws_tx, mut ws_rx) = socket.split();
    let send_task = tokio::spawn(async move {
        while let Some(chunk) = out_rx.recv().await {
            if ws_tx.send(Message::Binary(chunk.into())).await.is_err() {
                break;
            }
        }
        let _ = ws_tx.close().await;
    });

    let master = pair.master;
    while let Some(Ok(msg)) = ws_rx.next().await {
        state.touch();
        match msg {
            Message::Text(text) => {
                if let Ok(parsed) = serde_json::from_str::<ClientMsg>(&text) {
                    match parsed {
                        ClientMsg::Input { data } => {
                            let _ = in_tx.try_send(data.into_bytes());
                        }
                        ClientMsg::Resize { cols, rows } => {
                            let _ = master.resize(PtySize {
                                rows: rows.clamp(2, 300),
                                cols: cols.clamp(2, 500),
                                pixel_width: 0,
                                pixel_height: 0,
                            });
                        }
                    }
                }
            }
            Message::Binary(bytes) => {
                let _ = in_tx.try_send(bytes.to_vec());
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    send_task.abort();
    if let Some(mut c) = guard.child.take() {
        let _ = tokio::task::spawn_blocking(move || {
            let _ = c.kill();
            let _ = c.wait();
        })
        .await;
    }
    state.record_audit(&actor, "terminal.close", "PTY session closed");
}

async fn ws_upgrade(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<TermQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Admin) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    if ACTIVE_PTYS.load(Ordering::Relaxed) >= MAX_PTY_SESSIONS {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(serde_json::json!({ "error": "Max concurrent PTY sessions reached (8)" })),
        )
            .into_response();
    }
    let cols = q.cols.unwrap_or(80).clamp(20, 500);
    let rows = q.rows.unwrap_or(24).clamp(5, 300);
    ws.on_upgrade(move |socket| handle_socket(socket, state, actor, cols, rows))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/terminal/ws", get(ws_upgrade))
}
