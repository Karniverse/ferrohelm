//! FerroHelm privileged helper daemon (Linux).
//!
//! Runs as `root` via `systemd` socket activation (`/run/ferrohelm/helper.sock`,
//! `SocketUser=ferrohelm`, `SocketMode=0600`) so `ferrohelm-core` stays unprivileged.
//! Executes **only** the explicit allowlisted [`HelperOp`] operations — never raw shells.

use ferrohelm_sdk::helper::DEFAULT_HELPER_SOCKET;
#[cfg(unix)]
use ferrohelm_sdk::helper::{
    ConfigValidator, HelperOp, MAX_CONFIG_BYTES, MailQueueVerb, PowerVerb, VmVerb,
    validate_config_path, validate_governor, validate_package_name, validate_queue_id,
    validate_signal_pid, validate_sysctl, validate_unit_name, validate_vm_name,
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
    unsafe {
        std::env::remove_var("LISTEN_FDS");
        std::env::remove_var("LISTEN_PID");
    }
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
        ConfigValidator::FerronValidate => {
            let bin = if std::path::Path::new("/usr/bin/ferron").is_file()
                || std::path::Path::new("/usr/local/bin/ferron").is_file()
            {
                if std::path::Path::new("/usr/local/bin/ferron").is_file() {
                    "/usr/local/bin/ferron".to_string()
                } else {
                    "/usr/bin/ferron".to_string()
                }
            } else {
                let b = find_bin("ferron");
                if b == "ferron" && std::path::Path::new(&find_bin("ferron3")).is_file() {
                    find_bin("ferron3")
                } else {
                    b
                }
            };
            Command::new(bin).args(["validate", "-c"]).arg(path).output()
        }
        ConfigValidator::CaddyValidate => Command::new(find_bin("caddy"))
            .args(["validate", "--config"])
            .arg(path)
            .output(),
        ConfigValidator::ApacheTest => {
            let bin = find_bin("apache2ctl");
            let chosen = if std::path::Path::new(&bin).is_file() {
                bin
            } else {
                find_bin("apachectl")
            };
            Command::new(chosen).arg("-t").output()
        }
        ConfigValidator::SambaTestparm => Command::new(find_bin("testparm"))
            .args(["-s"])
            .arg(path)
            .output(),
        ConfigValidator::NamedCheckConf => Command::new(find_bin("named-checkconf"))
            .arg(path)
            .output(),
        ConfigValidator::UnboundCheckConf => Command::new(find_bin("unbound-checkconf"))
            .arg(path)
            .output(),
        ConfigValidator::PostfixCheck => Command::new(find_bin("postfix")).arg("check").output(),
        ConfigValidator::DoveconfCheck => Command::new(find_bin("doveconf")).arg("-n").output(),
        ConfigValidator::QuadletDryRun => {
            let bin = if Path::new("/usr/libexec/podman/quadlet").is_file() {
                "/usr/libexec/podman/quadlet".to_string()
            } else if Path::new("/usr/lib/podman/quadlet").is_file() {
                "/usr/lib/podman/quadlet".to_string()
            } else {
                find_bin("quadlet")
            };
            Command::new(bin).arg("--dryrun").output()
        }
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
fn read_config_safe(raw_path: &str) -> Result<serde_json::Value, String> {
    validate_config_path(raw_path)?;
    let path = Path::new(raw_path);
    let parent = path.parent().ok_or("config path missing parent directory")?;
    let canon_parent =
        std::fs::canonicalize(parent).map_err(|e| format!("parent directory error: {e}"))?;
    let file_name = path.file_name().ok_or("config path missing file name")?;
    let resolved = canon_parent.join(file_name);
    let resolved_str = resolved.to_string_lossy();
    validate_config_path(&resolved_str)?;
    let meta = std::fs::symlink_metadata(&resolved)
        .map_err(|e| format!("config stat failed: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("refusing to read through a symlink".into());
    }
    if !meta.file_type().is_file() {
        return Err("config path is not a regular file".into());
    }
    if meta.len() > MAX_CONFIG_BYTES as u64 {
        return Err("config file exceeds 1 MiB limit".into());
    }
    let content = std::fs::read_to_string(&resolved)
        .map_err(|e| format!("config read failed: {e}"))?;
    Ok(json!({
        "path": resolved_str,
        "size": content.len(),
        "content": content,
    }))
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
    // Refuse symlinked backup or staging files to prevent arbitrary file truncation.
    for guard_path in [&bak_path, &tmp_path] {
        if let Ok(meta) = std::fs::symlink_metadata(guard_path) {
            if meta.file_type().is_symlink() {
                return Err("refusing to write through a symlinked backup/temp path".into());
            }
        }
    }
    let had_existing = resolved.is_file();
    let orig_meta = had_existing.then(|| std::fs::metadata(&resolved).ok()).flatten();

    if had_existing {
        std::fs::copy(&resolved, &bak_path).map_err(|e| format!("backup failed: {e}"))?;
    }

    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&tmp_path);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp_path)
            .map_err(|e| format!("temp create failed: {e}"))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("temp write failed: {e}"))?;
        let _ = f.sync_all();
    }
    if let Some(ref meta) = orig_meta {
        let _ = std::fs::set_permissions(&tmp_path, meta.permissions());
        // Preserve original uid:gid when running as root.
        use std::os::unix::fs::MetadataExt;
        if let Ok(c_path) = std::ffi::CString::new(tmp_path.to_string_lossy().as_bytes()) {
            unsafe {
                let _ = libc::chown(c_path.as_ptr(), meta.uid(), meta.gid());
            }
        }
    }
    std::fs::rename(&tmp_path, &resolved).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("atomic rename failed: {e}")
    })?;

    if let Some(v) = validator {
        if let Err(err_msg) = run_validator(v, &resolved) {
            // Roll back atomically so bad configs never break live daemons.
            if had_existing && bak_path.is_file() {
                let _ = std::fs::rename(&bak_path, &resolved);
            } else if !had_existing {
                let _ = std::fs::remove_file(&resolved);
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
fn dispatch(op: HelperOp, peer_pid: u32) -> Result<serde_json::Value, String> {
    match op {
        HelperOp::Ping => Ok(json!({
            "ok": true,
            "version": env!("CARGO_PKG_VERSION"),
            "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION,
            "pid": std::process::id(),
        })),
        HelperOp::SystemdAction { unit, action } => {
            validate_unit_name(&unit)?;
            let out = Command::new(find_bin("systemctl"))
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
            let out = Command::new(find_bin("systemctl"))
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
        HelperOp::ConfigRead { path } => read_config_safe(&path),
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
        HelperOp::MailQueueAction { queue_id, action } => {
            validate_queue_id(&queue_id)?;
            let out = match action {
                MailQueueVerb::Flush => Command::new(find_bin("postqueue")).arg("-f").output(),
                MailQueueVerb::Hold => Command::new(find_bin("postsuper")).args(["-h", &queue_id]).output(),
                MailQueueVerb::Release => Command::new(find_bin("postsuper")).args(["-H", &queue_id]).output(),
                MailQueueVerb::Delete => Command::new(find_bin("postsuper")).args(["-d", &queue_id]).output(),
            }
            .map_err(|e| format!("mail queue command failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "queue_id": queue_id, "action": action }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        HelperOp::SetCpuGovernor { policy } => {
            validate_governor(&policy)?;
            let mut updated = 0usize;
            if let Ok(rd) = std::fs::read_dir("/sys/devices/system/cpu") {
                for ent in rd.flatten() {
                    let name = ent.file_name().to_string_lossy().into_owned();
                    if name.starts_with("cpu") && name[3..].bytes().all(|b| b.is_ascii_digit()) {
                        let gov_path = ent.path().join("cpufreq/scaling_governor");
                        if gov_path.is_file() {
                            std::fs::write(&gov_path, format!("{policy}\n"))
                                .map_err(|e| format!("failed writing {}: {e}", gov_path.display()))?;
                            updated += 1;
                        }
                    }
                }
            }
            if updated == 0 {
                return Err("no cpufreq scaling_governor files found".into());
            }
            Ok(json!({ "ok": true, "policy": policy, "cpus_updated": updated }))
        }
        HelperOp::SysctlSet { key, value } => {
            validate_sysctl(&key, &value)?;
            let out = Command::new(find_bin("sysctl"))
                .args(["-w", &format!("{key}={value}")])
                .output()
                .map_err(|e| format!("sysctl exec failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "key": key, "value": value }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        HelperOp::VmAction { name, action } => {
            validate_vm_name(&name)?;
            let verb = match action {
                VmVerb::Start => "start",
                VmVerb::Shutdown => "shutdown",
                VmVerb::Reboot => "reboot",
                VmVerb::Pause => "suspend",
                VmVerb::Resume => "resume",
            };
            let out = Command::new(find_bin("virsh"))
                .args([verb, &name])
                .output()
                .map_err(|e| format!("virsh exec failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "name": name, "action": action }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        HelperOp::PowerAction { action } => {
            let verb = match action {
                PowerVerb::Reboot => "reboot",
                PowerVerb::Poweroff => "poweroff",
            };
            let out = Command::new(find_bin("systemctl"))
                .arg(verb)
                .output()
                .map_err(|e| format!("systemctl {verb} failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "action": verb }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        HelperOp::PackageUpdate => run_pkg_update(),
        HelperOp::PackageUpgrade { packages } => run_pkg_upgrade(&packages),
        HelperOp::ProcessSignal { pid, force } => run_process_signal(pid, force, peer_pid),
    }
}

#[cfg(unix)]
fn run_process_signal(pid: u32, force: bool, peer_pid: u32) -> Result<serde_json::Value, String> {
    validate_signal_pid(pid, std::process::id(), peer_pid)?;
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    let sig_name = if force { "SIGKILL" } else { "SIGTERM" };
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if rc == 0 {
        Ok(json!({ "ok": true, "pid": pid, "signal": sig_name }))
    } else {
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::ESRCH) => Err(format!("PID {pid} not found (already exited)")),
            Some(libc::EPERM) => Err(format!("Permission denied sending {sig_name} to PID {pid}")),
            _ => Err(format!("Failed sending {sig_name} to PID {pid}: {err}")),
        }
    }
}

#[cfg(unix)]
fn tail_bytes(bytes: &[u8], limit: usize) -> String {
    let slice = if bytes.len() > limit {
        &bytes[bytes.len() - limit..]
    } else {
        bytes
    };
    String::from_utf8_lossy(slice).trim().to_string()
}

#[cfg(unix)]
fn run_pkg_cmd(bin: &str, args: &[&str], env_pairs: &[(&str, &str)]) -> Result<(bool, i32, String), String> {
    let timeout_bin = find_bin("timeout");
    let use_timeout = Path::new(&timeout_bin).is_file();
    let mut cmd = if use_timeout {
        let mut c = Command::new(timeout_bin);
        c.arg("180").arg(bin);
        c
    } else {
        Command::new(bin)
    };
    cmd.args(args);
    for (k, v) in env_pairs {
        cmd.env(k, v);
    }
    let out = cmd.output().map_err(|e| format!("failed to run {bin}: {e}"))?;
    let mut combined = Vec::new();
    combined.extend_from_slice(&out.stdout);
    if !out.stderr.is_empty() {
        if !combined.is_empty() {
            combined.push(b'\n');
        }
        combined.extend_from_slice(&out.stderr);
    }
    let code = out.status.code().unwrap_or(-1);
    Ok((out.status.success(), code, tail_bytes(&combined, 8192)))
}

#[cfg(unix)]
fn run_pkg_update() -> Result<serde_json::Value, String> {
    let (manager, bin, args): (&str, String, &[&str]) = if Path::new("/usr/bin/apt-get").is_file() {
        ("apt", "/usr/bin/apt-get".into(), &["update"])
    } else if Path::new("/usr/bin/pacman").is_file() {
        ("pacman", "/usr/bin/pacman".into(), &["-Sy", "--noconfirm"])
    } else if Path::new("/sbin/apk").is_file() {
        ("apk", "/sbin/apk".into(), &["update"])
    } else if Path::new("/usr/bin/dnf").is_file() {
        ("dnf", "/usr/bin/dnf".into(), &["makecache", "-y"])
    } else {
        return Err("no supported package manager (apt/pacman/apk/dnf) found".into());
    };
    let (ok, code, output) = run_pkg_cmd(&bin, args, &[("DEBIAN_FRONTEND", "noninteractive")])?;
    if !ok {
        return Err(format!("{manager} update failed (exit {code}): {output}"));
    }
    Ok(json!({ "ok": true, "manager": manager, "exit_code": code, "output": output }))
}

#[cfg(unix)]
fn run_pkg_upgrade(packages: &[String]) -> Result<serde_json::Value, String> {
    if packages.len() > 50 {
        return Err("at most 50 explicit packages per request".into());
    }
    for p in packages {
        validate_package_name(p)?;
    }

    let (manager, ok, code, output) = if Path::new("/usr/bin/apt-get").is_file() {
        let mut owned: Vec<String> = if packages.is_empty() {
            vec!["upgrade".into(), "-y".into()]
        } else {
            let mut v = vec!["install".into(), "--only-upgrade".into(), "-y".into(), "--".into()];
            v.extend(packages.iter().cloned());
            v
        };
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let (ok, code, out) = run_pkg_cmd(
            "/usr/bin/apt-get",
            &refs,
            &[("DEBIAN_FRONTEND", "noninteractive")],
        )?;
        owned.clear();
        ("apt", ok, code, out)
    } else if Path::new("/usr/bin/pacman").is_file() {
        let mut owned: Vec<String> = if packages.is_empty() {
            vec!["-Syu".into(), "--noconfirm".into()]
        } else {
            let mut v = vec!["-S".into(), "--needed".into(), "--noconfirm".into(), "--".into()];
            v.extend(packages.iter().cloned());
            v
        };
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let (ok, code, out) = run_pkg_cmd("/usr/bin/pacman", &refs, &[])?;
        owned.clear();
        ("pacman", ok, code, out)
    } else if Path::new("/sbin/apk").is_file() {
        let mut owned: Vec<String> = vec!["upgrade".into()];
        if !packages.is_empty() {
            owned.extend(packages.iter().cloned());
        }
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let (ok, code, out) = run_pkg_cmd("/sbin/apk", &refs, &[])?;
        owned.clear();
        ("apk", ok, code, out)
    } else if Path::new("/usr/bin/dnf").is_file() {
        let mut owned: Vec<String> = vec!["upgrade".into(), "-y".into()];
        if !packages.is_empty() {
            owned.push("--".into());
            owned.extend(packages.iter().cloned());
        }
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let (ok, code, out) = run_pkg_cmd("/usr/bin/dnf", &refs, &[])?;
        owned.clear();
        ("dnf", ok, code, out)
    } else {
        return Err("no supported package manager (apt/pacman/apk/dnf) found".into());
    };

    if !ok {
        return Err(format!("{manager} upgrade failed (exit {code}): {output}"));
    }
    Ok(json!({ "ok": true, "manager": manager, "exit_code": code, "output": output, "upgraded": packages }))
}

#[cfg(target_os = "linux")]
fn peer_cred_pid(stream: &UnixStream) -> u32 {
    use std::os::unix::io::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut libc::ucred as *mut libc::c_void,
            &mut len,
        )
    };
    if rc == 0 && cred.pid > 0 {
        cred.pid as u32
    } else {
        0
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn peer_cred_pid(_stream: &UnixStream) -> u32 {
    0
}

#[cfg(unix)]
fn handle_client(mut stream: UnixStream) {
    let peer_pid = peer_cred_pid(&stream);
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
                Ok(op) => match dispatch(op, peer_pid) {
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

    use std::os::unix::io::AsRawFd;
    let fd = listener.as_raw_fd();
    let mut last_activity = Instant::now();
    loop {
        // Block in kernel poll() until a client connects or idle_exit elapses (0 wakeups at idle).
        let timeout_ms: libc::c_int = if args.idle_exit_secs == 0 {
            -1
        } else {
            let rem = Duration::from_secs(args.idle_exit_secs)
                .saturating_sub(last_activity.elapsed());
            if rem.is_zero() {
                break;
            }
            rem.as_millis().min(i32::MAX as u128) as libc::c_int
        };
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc == 0 {
            if args.idle_exit_secs > 0
                && last_activity.elapsed() >= Duration::from_secs(args.idle_exit_secs)
            {
                break;
            }
            continue;
        }
        if rc < 0 {
            continue;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                handle_client(stream);
                last_activity = Instant::now();
            }
            Err(_) => {}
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
