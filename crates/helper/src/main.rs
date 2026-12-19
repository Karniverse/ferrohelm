//! FerroHelm privileged helper daemon (Linux).
//!
//! Runs as `root` via `systemd` socket activation (`/run/ferrohelm/helper.sock`,
//! `SocketUser=ferrohelm`, `SocketMode=0600`) so `ferrohelm-core` stays unprivileged.
//! Executes **only** the explicit allowlisted [`HelperOp`] operations — never raw shells.

use ferrohelm_sdk::helper::DEFAULT_HELPER_SOCKET;
#[cfg(unix)]
use ferrohelm_sdk::helper::{
    ConfigValidator, HelperOp, MAX_CONFIG_BYTES, PowerVerb, validate_config_path,
    validate_unit_name,
};
#[cfg(unix)]
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
#[cfg(unix)]
use serde_json::json;
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::io::FromRawFd;
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[derive(Debug)]
struct HelperArgs {
    #[allow(dead_code)]
    socket_path: String,
    #[allow(dead_code)]
    idle_exit_secs: u64,
}

fn parse_args() -> Result<Option<HelperArgs>, String> {
    let mut socket_path = DEFAULT_HELPER_SOCKET.to_string();
    let mut idle_exit_secs: u64 = 120;

    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "-h" | "--help" => {
                println!(
                    "ferrohelm-helper v{}\n\n\
                     Socket-activated Linux privileged helper for FerroHelm.\n\n\
                     OPTIONS:\n  \
                     --socket <path>      Unix socket path (default: {DEFAULT_HELPER_SOCKET})\n  \
                     --idle-exit <secs>   Exit after N seconds idle, 0=never (default: 120)\n  \
                     --version            Print version and exit"
                    , env!("CARGO_PKG_VERSION")
                );
                return Ok(None);
            }
            "--version" => {
                println!(
                    "ferrohelm-helper v{} (sdk protocol v{}, {}-{})",
                    env!("CARGO_PKG_VERSION"),
                    ferrohelm_sdk::PROTOCOL_VERSION,
                    std::env::consts::OS,
                    std::env::consts::ARCH
                );
                return Ok(None);
            }
            "--socket" => {
                socket_path = args.next().ok_or("--socket requires a path")?;
            }
            "--idle-exit" => {
                let v = args.next().ok_or("--idle-exit requires seconds")?;
                idle_exit_secs = v
                    .parse()
                    .map_err(|e| format!("invalid --idle-exit '{v}': {e}"))?;
            }
            other => return Err(format!("unknown flag: {other}")),
        }
    }
    Ok(Some(HelperArgs {
        socket_path,
        idle_exit_secs,
    }))
}

#[cfg(unix)]
fn systemd_unix_listener() -> std::io::Result<Option<UnixListener>> {
    let Ok(fds) = std::env::var("LISTEN_FDS") else {
        return Ok(None);
    };
    if fds.parse::<u32>().unwrap_or(0) == 0 {
        return Ok(None);
    }
    if let Ok(pid_str) = std::env::var("LISTEN_PID") {
        if pid_str.parse::<u32>().ok() != Some(std::process::id()) {
            return Ok(None);
        }
    }
    // SAFETY: systemd passes the first socket-activated FD at fd 3 when LISTEN_FDS >= 1.
    let listener = unsafe { UnixListener::from_raw_fd(3) };
    Ok(Some(listener))
}

#[cfg(unix)]
fn find_bin(name: &str) -> String {
    for prefix in ["/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
        let p = format!("{prefix}/{name}");
        if std::path::Path::new(&p).is_file() {
            return p;
        }
    }
    name.to_string()
}

#[cfg(unix)]
fn run_validator(v: ConfigValidator, path: &Path) -> Result<(), String> {
    let out = match v {
        ConfigValidator::NginxTest => Command::new(find_bin("nginx")).arg("-t").output(),
        ConfigValidator::CaddyValidate => Command::new(find_bin("caddy"))
            .args(["validate", "--config"])
            .arg(path)
            .output(),
        ConfigValidator::SambaTestparm => Command::new(find_bin("testparm"))
            .args(["-s"])
            .arg(path)
            .output(),
    }
    .map_err(|e| format!("validator exec failed: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        Err(format!("validation failed: {detail}"))
    }
}

#[cfg(unix)]
fn write_config_atomic(
    raw_path: &str,
    content: &str,
    validator: Option<ConfigValidator>,
) -> Result<serde_json::Value, String> {
    validate_config_path(raw_path)?;
    if content.len() > MAX_CONFIG_BYTES {
        return Err("config content exceeds 1 MiB limit".into());
    }

    let path = Path::new(raw_path);
    let parent = path.parent().ok_or("config path missing parent directory")?;
    let canon_parent =
        std::fs::canonicalize(parent).map_err(|e| format!("parent directory error: {e}"))?;
    let file_name = path.file_name().ok_or("config path missing file name")?;
    let resolved = canon_parent.join(file_name);
    let resolved_str = resolved.to_string_lossy();
    // Re-check allowlist after canonicalizing parent to block symlink escapes.
    validate_config_path(&resolved_str)?;
    if let Ok(meta) = std::fs::symlink_metadata(&resolved) {
        if meta.file_type().is_symlink() {
            return Err("refusing to write through a symlink".into());
        }
    }

    let bak_path = PathBuf::from(format!("{}.bak", resolved.display()));
    let tmp_path = PathBuf::from(format!("{}.ferrohelm.tmp", resolved.display()));
    let had_existing = resolved.is_file();

    if had_existing {
        std::fs::copy(&resolved, &bak_path).map_err(|e| format!("backup failed: {e}"))?;
    }

    {
        let mut f =
            std::fs::File::create(&tmp_path).map_err(|e| format!("temp create failed: {e}"))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("temp write failed: {e}"))?;
        let _ = f.sync_all();
    }
    if had_existing {
        if let Ok(meta) = std::fs::metadata(&resolved) {
            let _ = std::fs::set_permissions(&tmp_path, meta.permissions());
        }
    }
    std::fs::rename(&tmp_path, &resolved).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("atomic rename failed: {e}")
    })?;

    if let Some(v) = validator {
        if let Err(err_msg) = run_validator(v, &resolved) {
            // Roll back immediately so bad configs never break live daemons.
            if had_existing && bak_path.is_file() {
                let _ = std::fs::copy(&bak_path, &resolved);
            }
            return Err(format!("{err_msg} (rolled back from backup)"));
        }
    }

    Ok(json!({
        "ok": true,
        "path": resolved_str,
        "backup": had_existing.then(|| bak_path.to_string_lossy().into_owned()),
    }))
}

#[cfg(unix)]
fn dispatch(op: HelperOp) -> Result<serde_json::Value, String> {
    match op {
        HelperOp::Ping => Ok(json!({
            "ok": true,
            "version": env!("CARGO_PKG_VERSION"),
            "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION,
            "pid": std::process::id(),
        })),
        HelperOp::SystemdAction { unit, action } => {
            validate_unit_name(&unit)?;
            let out = Command::new("systemctl")
                .args([action.as_systemctl_verb(), &unit])
                .output()
                .map_err(|e| format!("systemctl exec failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "unit": unit, "action": action }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        HelperOp::SystemdStatus { unit } => {
            validate_unit_name(&unit)?;
            let out = Command::new("systemctl")
                .args([
                    "show",
                    "--property=Id,ActiveState,SubState,Description,UnitFileState",
                    &unit,
                ])
                .output()
                .map_err(|e| format!("systemctl exec failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            let mut map = serde_json::Map::new();
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if let Some((k, v)) = line.split_once('=') {
                    map.insert(k.to_string(), json!(v));
                }
            }
            Ok(serde_json::Value::Object(map))
        }
        HelperOp::ConfigWrite {
            path,
            content,
            validator,
        } => write_config_atomic(&path, &content, validator),
        HelperOp::FirewallList => {
            if let Ok(out) = Command::new(find_bin("nft")).args(["list", "ruleset"]).output() {
                if out.status.success() {
                    return Ok(json!({
                        "backend": "nftables",
                        "rules": String::from_utf8_lossy(&out.stdout),
                    }));
                }
            }
            if let Ok(out) = Command::new(find_bin("ufw")).args(["status", "verbose"]).output() {
                if out.status.success() {
                    return Ok(json!({
                        "backend": "ufw",
                        "rules": String::from_utf8_lossy(&out.stdout),
                    }));
                }
            }
            Err("neither nft nor ufw returned rules".into())
        }
        HelperOp::PowerAction { action } => {
            let verb = match action {
                PowerVerb::Reboot => "reboot",
                PowerVerb::Poweroff => "poweroff",
            };
            let out = Command::new("systemctl")
                .arg(verb)
                .output()
                .map_err(|e| format!("systemctl {verb} failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "action": verb }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
    }
}

#[cfg(unix)]
fn handle_client(mut stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let mut reader = match stream.try_clone() {
        Ok(r) => r,
        Err(_) => return,
    };

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let resp = match req.method.as_str() {
            "core.hello" | "core.health" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "service": "ferrohelm-helper",
                    "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION,
                })),
                error: None,
            },
            "helper.op" => match serde_json::from_value::<HelperOp>(req.params) {
                Ok(op) => match dispatch(op) {
                    Ok(result) => RpcResponse {
                        id: req.id,
                        result: Some(result),
                        error: None,
                    },
                    Err(msg) => RpcResponse {
                        id: req.id,
                        result: None,
                        error: Some(RpcError {
                            code: -32000,
                            message: msg,
                        }),
                    },
                },
                Err(e) => RpcResponse {
                    id: req.id,
                    result: None,
                    error: Some(RpcError {
                        code: -32602,
                        message: format!("invalid helper op: {e}"),
                    }),
                },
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
        if encode_frame(&mut stream, &resp).is_err() {
            break;
        }
    }
}

#[cfg(unix)]
fn run_daemon(args: HelperArgs) -> Result<(), String> {
    let listener = match systemd_unix_listener().map_err(|e| format!("LISTEN_FDS error: {e}"))? {
        Some(l) => l,
        None => {
            let p = Path::new(&args.socket_path);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create socket dir {}: {e}", parent.display()))?;
            }
            if p.exists() {
                let _ = std::fs::remove_file(p);
            }
            let l = UnixListener::bind(p)
                .map_err(|e| format!("bind {}: {e}", p.display()))?;
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
            l
        }
    };

    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking failed: {e}"))?;

    let mut last_activity = Instant::now();
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                handle_client(stream);
                last_activity = Instant::now();
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if args.idle_exit_secs > 0
                    && last_activity.elapsed() >= Duration::from_secs(args.idle_exit_secs)
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn run_daemon(_args: HelperArgs) -> Result<(), String> {
    Err("ferrohelm-helper is Linux/Unix-only (socket-activated root helper over Unix Domain Socket)".into())
}

fn main() {
    let args = match parse_args() {
        Ok(Some(a)) => a,
        Ok(None) => return,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run_daemon(args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
