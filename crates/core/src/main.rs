//! FerroHelm core host binary.
//!
//! Single-threaded Tokio runtime + persistent `settings.json` (with CLI overrides)
//! + feature-flagged built-in modules + idle-exit watchdog + Linux `systemd` socket activation.

mod helper_client;
mod modules;
mod state;
mod static_ui;
#[cfg(feature = "tls")]
mod tls;

use modules::settings::AppSettings;
use state::{AppState, Config, enabled_builtin_modules};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::net::TcpListener;

#[cfg(feature = "mod-auth")]
fn read_password_prompt(prompt: &str) -> Result<String, String> {
    use std::io::{self, BufRead, Write};
    eprint!("{prompt}");
    let _ = io::stderr().flush();
    #[cfg(unix)]
    let saved_term = unsafe {
        if libc::isatty(libc::STDIN_FILENO) == 1 {
            let mut term: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut term) == 0 {
                let mut quiet = term;
                quiet.c_lflag &= !libc::ECHO;
                let _ = libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &quiet);
                Some(term)
            } else {
                None
            }
        } else {
            None
        }
    };
    let mut line = String::new();
    let res = io::stdin().lock().read_line(&mut line);
    #[cfg(unix)]
    if let Some(term) = saved_term {
        unsafe {
            let _ = libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &term);
        }
        eprintln!();
    }
    res.map_err(|e| format!("failed reading password: {e}"))?;
    Ok(line.trim_end_matches(&['\r', '\n'][..]).to_string())
}

fn parse_args() -> Result<Option<(Config, AppSettings)>, String> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();

    // First pass: check --help / --version / --data-dir so settings.json loads from the right place.
    let mut data_dir = PathBuf::from("data");
    let mut create_user: Option<String> = None;
    let mut create_role = String::from("admin");
    let mut create_password: Option<String> = None;
    let mut password_stdin = false;
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "-h" | "--help" => {
                println!(
                    "FerroHelm v{}\n\n\
                     USAGE:\n  ferrohelm [OPTIONS]\n\n\
                     OPTIONS:\n  \
                     --bind <addr:port>    Override bind address (settings.json default: 127.0.0.1:9090)\n  \
                     --data-dir <path>     State/auth/settings directory (default: ./data)\n  \
                     --file-root <path>    Override Files module root jail\n  \
                     --idle-exit <secs>    Override core idle exit, 0=never\n  \
                     --secure-cookie       Force Secure cookie flag\n  \
                     --trusted-key <hex>   Trusted Ed25519 module pubkey (repeatable)\n  \
                     --mod-idle-secs <n>   Override default external module idle exit\n  \
                     --helper-socket <p>   Linux helper Unix socket path\n  \
                     --create-user <name>  Create a user in <data-dir>/auth.json and exit\n  \
                     --role <role>         Role for --create-user: admin | operator | viewer (default: admin)\n  \
                     --password <pw>       Password for --create-user (prefer --password-stdin)\n  \
                     --password-stdin      Read --create-user password from stdin\n  \
                     --tls-cert <pem>      TLS cert PEM (requires --features tls)\n  \
                     --tls-key <pem>       TLS private key PEM (requires --features tls)\n  \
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
            "--data-dir" => {
                data_dir = PathBuf::from(
                    raw_args
                        .get(i + 1)
                        .ok_or("--data-dir requires a path")?,
                );
                i += 1;
            }
            "--create-user" => {
                create_user = Some(
                    raw_args
                        .get(i + 1)
                        .ok_or("--create-user requires a username")?
                        .clone(),
                );
                i += 1;
            }
            "--role" => {
                create_role = raw_args
                    .get(i + 1)
                    .ok_or("--role requires admin, operator, or viewer")?
                    .clone();
                i += 1;
            }
            "--password" => {
                create_password = Some(
                    raw_args
                        .get(i + 1)
                        .ok_or("--password requires a value")?
                        .clone(),
                );
                i += 1;
            }
            "--password-stdin" => {
                password_stdin = true;
            }
            _ => {}
        }
        i += 1;
    }

    if let Some(username) = create_user {
        #[cfg(feature = "mod-auth")]
        {
            use std::io::BufRead;
            let role = modules::auth::AuthStore::parse_role_cli(&create_role)?;
            let pw = if let Some(p) = create_password {
                p
            } else if password_stdin {
                let mut line = String::new();
                std::io::stdin()
                    .lock()
                    .read_line(&mut line)
                    .map_err(|e| format!("failed reading password from stdin: {e}"))?;
                line.trim_start_matches('\u{feff}')
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string()
            } else {
                let p1 = read_password_prompt("New password (min 8 chars): ")?;
                let p2 = read_password_prompt("Confirm password: ")?;
                if p1 != p2 {
                    return Err("passwords do not match".into());
                }
                p1
            };
            modules::auth::AuthStore::create_user_cli(&data_dir, &username, &pw, role)?;
            println!(
                "Created user '{}' (role: {}) in {}",
                username.trim(),
                role.as_str(),
                data_dir.join("auth.json").display()
            );
            return Ok(None);
        }
        #[cfg(not(feature = "mod-auth"))]
        {
            let _ = (username, create_role, create_password, password_stdin);
            return Err("--create-user requires building with the 'mod-auth' feature".into());
        }
    }

    let settings = AppSettings::load(&data_dir);
    let mut bind: SocketAddr = settings
        .bind_host
        .parse::<std::net::IpAddr>()
        .map(|ip| SocketAddr::new(ip, settings.port))
        .unwrap_or_else(|_| "127.0.0.1:9090".parse().expect("valid default bind"));
    let mut file_root = PathBuf::from(&settings.file_root);
    let mut idle_exit_secs = settings.idle_exit_secs;
    let mut secure_cookie = settings.secure_cookie;
    let mut trusted_keys = Vec::new();
    let mut mod_idle_secs = settings.mod_idle_secs;
    let mut helper_socket = ferrohelm_sdk::DEFAULT_HELPER_SOCKET.to_string();
    let mut cli_overrides = Vec::new();
    #[cfg(feature = "tls")]
    let mut tls_cert: Option<PathBuf> = None;
    #[cfg(feature = "tls")]
    let mut tls_key: Option<PathBuf> = None;

    let mut args = raw_args.into_iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--data-dir" => {
                let _ = args.next();
            }
            "--bind" => {
                let v = args.next().ok_or("--bind requires addr:port")?;
                bind = v.parse().map_err(|e| format!("invalid --bind '{v}': {e}"))?;
                cli_overrides.push("bind".into());
            }
            "--file-root" => {
                file_root = PathBuf::from(args.next().ok_or("--file-root requires a path")?);
                cli_overrides.push("file_root".into());
            }
            "--idle-exit" => {
                let v = args.next().ok_or("--idle-exit requires seconds")?;
                idle_exit_secs = v.parse().map_err(|e| format!("invalid --idle-exit '{v}': {e}"))?;
                cli_overrides.push("idle_exit_secs".into());
            }
            "--secure-cookie" => {
                secure_cookie = true;
                cli_overrides.push("secure_cookie".into());
            }
            "--trusted-key" => {
                trusted_keys.push(args.next().ok_or("--trusted-key requires a 64-char hex key")?);
            }
            "--mod-idle-secs" => {
                let v = args.next().ok_or("--mod-idle-secs requires seconds")?;
                mod_idle_secs = v.parse().map_err(|e| format!("invalid --mod-idle-secs '{v}': {e}"))?;
                cli_overrides.push("mod_idle_secs".into());
            }
            "--helper-socket" => {
                helper_socket = args.next().ok_or("--helper-socket requires a socket path")?;
            }
            #[cfg(feature = "tls")]
            "--tls-cert" => {
                tls_cert = Some(PathBuf::from(args.next().ok_or("--tls-cert requires a path")?));
            }
            #[cfg(feature = "tls")]
            "--tls-key" => {
                tls_key = Some(PathBuf::from(args.next().ok_or("--tls-key requires a path")?));
            }
            #[cfg(not(feature = "tls"))]
            "--tls-cert" | "--tls-key" => {
                return Err("TLS flags require building with --features tls".into());
            }
            other => return Err(format!("unknown flag: {other} (try --help)")),
        }
    }

    #[allow(unused_mut)]
    let mut tls_active = false;
    #[cfg(feature = "tls")]
    {
        if tls_cert.is_some() != tls_key.is_some() {
            return Err("both --tls-cert and --tls-key must be provided together".into());
        }
        if tls_cert.is_some() {
            secure_cookie = true;
            tls_active = true;
        }
    }

    Ok(Some((
        Config {
            bind,
            data_dir,
            file_root,
            idle_exit_secs,
            secure_cookie,
            socket_activated: false,
            tls_active,
            cli_overrides,
            helper_socket,
            #[cfg(feature = "tls")]
            tls_cert,
            #[cfg(feature = "tls")]
            tls_key,
            trusted_keys,
            mod_idle_secs,
        },
        settings,
    )))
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
    // Clear activation env vars so child processes never inherit them.
    unsafe {
        std::env::remove_var("LISTEN_FDS");
        std::env::remove_var("LISTEN_PID");
    }
    listener.set_nonblocking(true)?;
    Ok(Some(listener))
}

#[cfg(not(unix))]
fn systemd_listener() -> std::io::Result<Option<std::net::TcpListener>> {
    Ok(None)
}

#[cfg(unix)]
async fn terminate_signal() {
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = async {
            if let Some(ref mut s) = sigterm {
                s.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        } => {}
    }
}

#[cfg(not(unix))]
async fn terminate_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn wait_for_shutdown(state: AppState) {
    tokio::select! {
        _ = terminate_signal() => {
            println!("Shutting down FerroHelm (signal received)…");
        }
        _ = async move {
            loop {
                let limit = state.idle_exit_secs.load(Ordering::Relaxed);
                if limit == 0 {
                    // Sleep until settings change or process exits (no frequent wakeups at idle).
                    state.idle_notify.notified().await;
                    continue;
                }
                tokio::time::sleep(Duration::from_secs(limit.clamp(5, 30))).await;
                if state.is_idle_expired() {
                    let secs = state.idle_exit_secs.load(Ordering::Relaxed);
                    println!("No active clients for {secs}s — exiting cleanly (zero idle).");
                    break;
                }
            }
        } => {}
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Under glibc, force allocations >= 128 KiB to use mmap() so freed Argon2id (12 MiB)
    // and large buffers are immediately unmapped back to the kernel instead of trapped
    // in per-thread heap arenas.
    #[cfg(all(unix, target_env = "gnu"))]
    unsafe {
        let _ = libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }

    let (mut config, settings) = match parse_args() {
        Ok(Some(pair)) => pair,
        Ok(None) => return,
        Err(msg) => {
            eprintln!("error: {msg}");
            std::process::exit(2);
        }
    };

    let listener = match systemd_listener() {
        Ok(Some(std_l)) => {
            println!("FerroHelm: using systemd socket-activated listener.");
            config.socket_activated = true;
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
    config.bind = local_addr;

    let state = match AppState::new(config.clone(), settings) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: failed to initialize state: {e}");
            std::process::exit(1);
        }
    };

    let mods = enabled_builtin_modules();
    let app = modules::build_router(state.clone());

    #[cfg(feature = "mod-market")]
    crate::modules::runner::spawn_idle_reaper(state.modules.clone());
    modules::updates::spawn_update_checker(state.clone());

    #[cfg(feature = "tls")]
    if let (Some(cert), Some(key)) = (&config.tls_cert, &config.tls_key) {
        let acceptor = tls::load_acceptor(cert, key).unwrap_or_else(|e| {
            eprintln!("error: failed to load TLS cert/key: {e}");
            std::process::exit(1);
        });
        println!(
            "FerroHelm v{} listening on https://{} (modules: {})",
            env!("CARGO_PKG_VERSION"),
            local_addr,
            if mods.is_empty() { "none".into() } else { mods.join(", ") }
        );
        if let Err(e) = tls::serve_tls(listener, acceptor, app, state).await {
            eprintln!("server error: {e}");
            std::process::exit(1);
        }
        return;
    }

    println!(
        "FerroHelm v{} listening on http://{} (modules: {})",
        env!("CARGO_PKG_VERSION"),
        local_addr,
        if mods.is_empty() { "none".into() } else { mods.join(", ") }
    );

    if let Err(e) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(wait_for_shutdown(state))
    .await
    {
        eprintln!("server error: {e}");
        std::process::exit(1);
    }
}
