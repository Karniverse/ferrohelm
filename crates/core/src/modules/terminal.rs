//! Built-in WebSocket PTY terminal (`portable-pty` — POSIX PTY & Windows ConPTY).

use crate::state::AppState;
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::Deserialize;
use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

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

struct StreamGuard(AppState);
impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.active_streams.fetch_sub(1, Ordering::Relaxed);
        self.0.touch();
    }
}

async fn send_err(socket: &mut WebSocket, msg: &str) {
    let _ = socket
        .send(Message::Text(format!("\r\n\x1b[31m[terminal error] {msg}\x1b[0m\r\n").into()))
        .await;
}

async fn handle_socket(mut socket: WebSocket, state: AppState, cols: u16, rows: u16) {
    state.active_streams.fetch_add(1, Ordering::Relaxed);
    state.touch();
    let _guard = StreamGuard(state.clone());
    state.record_audit("admin", "terminal.open", format!("PTY session opened ({cols}x{rows})"));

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

    let mut child = match pair.slave.spawn_command(default_shell()) {
        Ok(c) => c,
        Err(e) => {
            send_err(&mut socket, &format!("spawn shell failed: {e}")).await;
            return;
        }
    };
    drop(pair.slave);

    let mut reader = match pair.master.try_clone_reader() {
        Ok(r) => r,
        Err(e) => {
            let _ = child.kill();
            send_err(&mut socket, &format!("pty reader failed: {e}")).await;
            return;
        }
    };
    let mut writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(e) => {
            let _ = child.kill();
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
                            let _ = writer.write_all(data.as_bytes());
                            let _ = writer.flush();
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
                let _ = writer.write_all(&bytes);
                let _ = writer.flush();
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    send_task.abort();
    state.record_audit("admin", "terminal.close", "PTY session closed");
}

async fn ws_upgrade(
    State(state): State<AppState>,
    Query(q): Query<TermQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let cols = q.cols.unwrap_or(80).clamp(20, 500);
    let rows = q.rows.unwrap_or(24).clamp(5, 300);
    ws.on_upgrade(move |socket| handle_socket(socket, state, cols, rows))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/terminal/ws", get(ws_upgrade))
}
