//! FerroHelm core host binary.
//!
//! Single-threaded Tokio runtime + feature-flagged built-in modules + idle-exit
//! watchdog + Linux `systemd` socket activation for ultra-low memory usage.

mod modules;
mod state;
mod static_ui;

use state::{AppState, Config, enabled_builtin_modules};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::TcpListener;

fn parse_args() -> Result<Option<Config>, String> {
    let mut bind: SocketAddr = "127.0.0.1:9090"
        .parse()
        .map_err(|_| "invalid default bind".to_string())?;
    let mut data_dir = PathBuf::from("data");
    let mut file_root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut idle_exit_secs: u64 = 0;
    let mut secure_cookie = false;

    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "-h" | "--help" => {
                println!(
                    "FerroHelm v{}\n\n\
                     USAGE:\n  ferrohelm [OPTIONS]\n\n\
                     OPTIONS:\n  \
                     --bind <addr:port>    HTTP bind address (default: 127.0.0.1:9090)\n  \
                     --data-dir <path>     State/auth directory (default: ./data)\n  \
                     --file-root <path>    Root jail for Files module (default: current dir)\n  \
                     --idle-exit <secs>    Exit after N seconds idle, 0=never (default: 0)\n  \
                     --secure-cookie       Mark session cookie Secure (enable behind HTTPS)\n  \
                     --version             Print version and enabled modules",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(None);
            }
            "--version" => {
                let mods = enabled_builtin_modules();
                println!(
                    "FerroHelm v{} (sdk v{}, {}-{}) modules=[{}]",
                    env!("CARGO_PKG_VERSION"),
                    ferrohelm_sdk::PROTOCOL_VERSION,
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    mods.join(", ")
                );
                return Ok(None);
            }
            "--bind" => {
                let v = args.next().ok_or("--bind requires addr:port")?;
                bind = v.parse().map_err(|e| format!("invalid --bind '{v}': {e}"))?;
            }
            "--data-dir" => {
                data_dir = PathBuf::from(args.next().ok_or("--data-dir requires a path")?);
            }
            "--file-root" => {
                file_root = PathBuf::from(args.next().ok_or("--file-root requires a path")?);
            }
            "--idle-exit" => {
                let v = args.next().ok_or("--idle-exit requires seconds")?;
                idle_exit_secs = v.parse().map_err(|e| format!("invalid --idle-exit '{v}': {e}"))?;
            }
            "--secure-cookie" => {
                secure_cookie = true;
            }
            other => return Err(format!("unknown flag: {other} (try --help)")),
        }
    }

    Ok(Some(Config {
        bind,
        data_dir,
        file_root,
        idle_exit_secs,
        secure_cookie,
    }))
}

#[cfg(unix)]
fn systemd_listener() -> std::io::Result<Option<std::net::TcpListener>> {
    use std::os::unix::io::FromRawFd;
    let Ok(fds) = std::env::var("LISTEN_FDS") else {
        return Ok(None);
    };
    let count: u32 = fds.parse().unwrap_or(0);
    if count == 0 {
        return Ok(None);
    }
    if let Ok(pid_str) = std::env::var("LISTEN_PID") {
        if pid_str.parse::<u32>().ok() != Some(std::process::id()) {
            return Ok(None);
        }
    }
    // SAFETY: systemd passes the first socket-activated FD at fd 3 when LISTEN_FDS >= 1.
    let listener = unsafe { std::net::TcpListener::from_raw_fd(3) };
    listener.set_nonblocking(true)?;
    Ok(Some(listener))
}

#[cfg(not(unix))]
fn systemd_listener() -> std::io::Result<Option<std::net::TcpListener>> {
    Ok(None)
}

async fn wait_for_shutdown(state: AppState) {
    let idle_secs = state.config.idle_exit_secs;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            println!("Shutting down FerroHelm (signal received)…");
        }
        _ = async move {
            if idle_secs == 0 {
                std::future::pending::<()>().await;
            } else {
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    if state.is_idle_expired() {
                        println!("No active clients for {idle_secs}s — exiting cleanly (zero idle).");
                        break;
                    }
                }
            }
        } => {}
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let config = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(msg) => {
            eprintln!("error: {msg}");
            std::process::exit(2);
        }
    };

    let state = match AppState::new(config.clone()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to initialize state: {e}");
            std::process::exit(1);
        }
    };

    let listener = match systemd_listener() {
        Ok(Some(std_l)) => {
            println!("FerroHelm: using systemd socket-activated listener.");
            TcpListener::from_std(std_l).expect("convert systemd listener")
        }
        Ok(None) => TcpListener::bind(config.bind)
            .await
            .unwrap_or_else(|e| {
                eprintln!("error: failed to bind {}: {e}", config.bind);
                std::process::exit(1);
            }),
        Err(e) => {
            eprintln!("error: socket activation failed: {e}");
            std::process::exit(1);
        }
    };

    let local_addr = listener.local_addr().unwrap_or(config.bind);
    let mods = enabled_builtin_modules();
    println!(
        "FerroHelm v{} listening on http://{} (modules: {})",
        env!("CARGO_PKG_VERSION"),
        local_addr,
        if mods.is_empty() { "none".into() } else { mods.join(", ") }
    );

    let app = modules::build_router(state.clone());
    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(wait_for_shutdown(state))
        .await
    {
        eprintln!("server error: {e}");
        std::process::exit(1);
    }
}
