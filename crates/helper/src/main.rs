//! FerroHelm privileged helper daemon (Linux).
//!
//! Runs as `root` via `systemd` socket activation (`/run/ferrohelm/helper.sock`,
//! `SocketUser=ferrohelm`, `SocketMode=0600`) so `ferrohelm-core` stays unprivileged.
//! Executes **only** the explicit allowlisted [`HelperOp`] operations — never raw shells.

use ferrohelm_sdk::helper::DEFAULT_HELPER_SOCKET;
#[cfg(unix)]
use ferrohelm_sdk::helper::{
    ConfigValidator, FirewallDirection, FirewallOp, FirewallProto, FirewallRuleAction, HelperOp,
    MAX_CONFIG_BYTES, MailQueueVerb, PackageJobKind, PowerVerb, VmVerb, is_sensitive_key_path,
    validate_config_path, validate_firewall_comment, validate_firewall_from,
    validate_firewall_port, validate_governor, validate_package_name, validate_queue_id,
    validate_release_tag, validate_signal_pid, validate_sysctl, validate_unit_name,
    validate_vm_name,
};
#[cfg(unix)]
use std::collections::VecDeque;
#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use std::sync::{Arc, Mutex, OnceLock};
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
    if is_sensitive_key_path(raw_path) {
        return Err("refusing to read private key or credential file".into());
    }
    let path = Path::new(raw_path);
    let parent = path.parent().ok_or("config path missing parent directory")?;
    let canon_parent =
        std::fs::canonicalize(parent).map_err(|e| format!("parent directory error: {e}"))?;
    let file_name = path.file_name().ok_or("config path missing file name")?;
    let resolved = canon_parent.join(file_name);
    let resolved_str = resolved.to_string_lossy();
    validate_config_path(&resolved_str)?;
    if is_sensitive_key_path(&resolved_str) {
        return Err("refusing to read private key or credential file".into());
    }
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
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create parent dir failed: {e}"))?;
    }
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
    } else {
        // New service configs must be readable by unprivileged daemons (nginx/ferron/caddy/bind).
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o644));
    }
    std::fs::rename(&tmp_path, &resolved).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("atomic rename failed: {e}")
    })?;

    if let Some(v) = validator {
        if let Err(err_msg) = run_validator(v, &resolved) {
            // Roll back atomically and restore original ownership/permissions.
            if had_existing && bak_path.is_file() {
                if let Some(ref meta) = orig_meta {
                    let _ = std::fs::set_permissions(&bak_path, meta.permissions());
                    use std::os::unix::fs::MetadataExt;
                    if let Ok(c_path) = std::ffi::CString::new(bak_path.to_string_lossy().as_bytes()) {
                        unsafe {
                            let _ = libc::chown(c_path.as_ptr(), meta.uid(), meta.gid());
                        }
                    }
                }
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
        HelperOp::FirewallAction { action } => run_firewall_action(action),
        HelperOp::MailQueueAction { queue_id, action } => {
            validate_queue_id(&queue_id)?;
            if queue_id == "ALL" && !matches!(action, MailQueueVerb::Flush) {
                return Err("queue_id 'ALL' is only allowed for flush".into());
            }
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
        HelperOp::PackageJobStart { job } => start_pkg_job(job),
        HelperOp::PackageJobStatus { job_id } => get_pkg_job_status(job_id.as_deref()),
        HelperOp::ProcessSignal { pid, force } => run_process_signal(pid, force, peer_pid),
        HelperOp::SelfUpdate { tag } => run_self_update(&tag),
    }
}

#[cfg(unix)]
fn run_self_update(tag: &str) -> Result<serde_json::Value, String> {
    validate_release_tag(tag)?;
    let curl_bin = find_bin("curl");
    if !Path::new(&curl_bin).is_file() {
        return Err("curl is required for self-update".into());
    }
    let install_url = "https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh";
    let systemd_run = find_bin("systemd-run");
    if Path::new(&systemd_run).is_file() && Path::new("/run/systemd/system").is_dir() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let unit = format!("ferrohelm-self-update-{ts}");
        // Run in a transient systemd unit outside ferrohelm-helper.service's cgroup & PrivateTmp
        // so stopping ferrohelm-helper during upgrade never kills the updater mid-flight.
        let script = r#"sleep 2
TMP="$(mktemp /tmp/ferrohelm-upd.XXXXXX)" || exit 1
trap 'rm -f "$TMP"' EXIT
"$2" --proto '=https' --tlsv1.2 --proto-redir '=https' --connect-timeout 10 --max-time 30 -fsSL "$3" -o "$TMP" || exit 1
head -n 1 "$TMP" | grep -q '^#!/bin/sh' || exit 1
/bin/sh "$TMP" --version "$1" --yes"#;
        let out = Command::new(&systemd_run)
            .args([
                &format!("--unit={unit}"),
                "--description=FerroHelm Self-Update",
                "--collect",
                "/bin/sh",
                "-c",
                script,
                "_",
                tag,
                &curl_bin,
                install_url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("systemd-run failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "failed to schedule update unit: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        return Ok(json!({ "ok": true, "mode": "systemd-run", "unit": unit, "tag": tag }));
    }

    // Fallback for non-systemd hosts: fetch to private root temp file and spawn detached shell.
    let tmp_path = format!("/tmp/ferrohelm-self-update-{}.sh", std::process::id());
    let dl = Command::new(&curl_bin)
        .args([
            "--proto", "=https", "--tlsv1.2", "--proto-redir", "=https",
            "--connect-timeout", "10", "--max-time", "30",
            "-fsSL", install_url, "-o", &tmp_path,
        ])
        .output()
        .map_err(|e| format!("curl download failed: {e}"))?;
    if !dl.status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to download install.sh: {}",
            String::from_utf8_lossy(&dl.stderr).trim()
        ));
    }
    let content = std::fs::read_to_string(&tmp_path).unwrap_or_default();
    if !content.starts_with("#!/bin/sh") {
        let _ = std::fs::remove_file(&tmp_path);
        return Err("downloaded install.sh failed header validation".into());
    }
    let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o700));
    Command::new("/bin/sh")
        .args([
            "-c",
            "sleep 2; /bin/sh \"$1\" --version \"$2\" --yes >/var/log/ferrohelm-update.log 2>&1; rc=$?; rm -f \"$1\"; exit $rc",
            "_",
            &tmp_path,
            tag,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("failed to launch updater: {e}")
        })?;
    Ok(json!({ "ok": true, "mode": "detached", "tag": tag }))
}

#[cfg(unix)]
fn run_firewall_action(action: FirewallOp) -> Result<serde_json::Value, String> {
    let ufw = find_bin("ufw");
    let ufw_exists = Path::new(&ufw).is_file();
    match action {
        FirewallOp::Status => {
            let mut ufw_active = false;
            let mut verbose_raw = String::new();
            let mut numbered_raw = String::new();
            if ufw_exists {
                if let Ok(out) = Command::new(&ufw).args(["status", "verbose"]).output() {
                    verbose_raw = String::from_utf8_lossy(&out.stdout).to_string();
                    ufw_active = verbose_raw.lines().any(|l| {
                        let t = l.trim().to_ascii_lowercase();
                        t == "status: active"
                    });
                }
                if let Ok(out) = Command::new(&ufw).args(["status", "numbered"]).output() {
                    numbered_raw = String::from_utf8_lossy(&out.stdout).to_string();
                }
            }
            let nft_raw = Command::new(find_bin("nft"))
                .args(["list", "ruleset"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            let f2b_raw = Command::new(find_bin("fail2ban-client"))
                .arg("status")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "ufw_installed": ufw_exists,
                "ufw_active": ufw_active,
                "ufw_verbose": verbose_raw,
                "ufw_numbered": numbered_raw,
                "nft_ruleset": nft_raw,
                "fail2ban": f2b_raw,
            }))
        }
        FirewallOp::Enable => {
            if !ufw_exists {
                return Err("ufw is not installed on this host".into());
            }
            let out = Command::new(&ufw)
                .args(["--force", "enable"])
                .output()
                .map_err(|e| format!("ufw enable failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "output": String::from_utf8_lossy(&out.stdout).trim() }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        FirewallOp::Disable => {
            if !ufw_exists {
                return Err("ufw is not installed on this host".into());
            }
            let out = Command::new(&ufw)
                .arg("disable")
                .output()
                .map_err(|e| format!("ufw disable failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "output": String::from_utf8_lossy(&out.stdout).trim() }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        FirewallOp::SetDefault { direction, action } => {
            if !ufw_exists {
                return Err("ufw is not installed on this host".into());
            }
            let dir_s = match direction {
                FirewallDirection::Incoming => "incoming",
                FirewallDirection::Outgoing => "outgoing",
            };
            let act_s = match action {
                FirewallRuleAction::Allow => "allow",
                FirewallRuleAction::Deny => "deny",
                FirewallRuleAction::Reject => "reject",
                FirewallRuleAction::Limit => {
                    return Err("'limit' is not valid for default policy".into());
                }
            };
            let out = Command::new(&ufw)
                .args(["default", act_s, dir_s])
                .output()
                .map_err(|e| format!("ufw default failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "output": String::from_utf8_lossy(&out.stdout).trim() }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        FirewallOp::AddRule {
            port,
            proto,
            action,
            from,
            comment,
        } => {
            if !ufw_exists {
                return Err("ufw is not installed on this host".into());
            }
            validate_firewall_port(&port)?;
            if let Some(ref f) = from {
                validate_firewall_from(f)?;
            }
            if let Some(ref c) = comment {
                if !c.is_empty() {
                    validate_firewall_comment(c)?;
                }
            }
            let act_s = match action {
                FirewallRuleAction::Allow => "allow",
                FirewallRuleAction::Deny => "deny",
                FirewallRuleAction::Reject => "reject",
                FirewallRuleAction::Limit => "limit",
            };
            let port_clean = port.trim();
            let from_clean = from
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("any"));
            let mut args: Vec<String> = vec![act_s.into()];
            if let Some(src) = from_clean {
                args.extend(["from".into(), src.into(), "to".into(), "any".into(), "port".into(), port_clean.into()]);
                match proto {
                    FirewallProto::Tcp => args.extend(["proto".into(), "tcp".into()]),
                    FirewallProto::Udp => args.extend(["proto".into(), "udp".into()]),
                    FirewallProto::Any => {}
                }
            } else {
                match proto {
                    FirewallProto::Tcp => args.push(format!("{port_clean}/tcp")),
                    FirewallProto::Udp => args.push(format!("{port_clean}/udp")),
                    FirewallProto::Any => args.push(port_clean.into()),
                }
            }
            if let Some(ref c) = comment {
                let ct = c.trim();
                if !ct.is_empty() {
                    args.extend(["comment".into(), ct.into()]);
                }
            }
            let out = Command::new(&ufw)
                .args(&args)
                .output()
                .map_err(|e| format!("ufw add failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "output": String::from_utf8_lossy(&out.stdout).trim() }))
            } else {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
                Err(if err.is_empty() { std_o } else { err })
            }
        }
        FirewallOp::DeleteRule { rule_num } => {
            if !ufw_exists {
                return Err("ufw is not installed on this host".into());
            }
            if rule_num == 0 || rule_num > 9999 {
                return Err("rule_num must be 1..=9999".into());
            }
            let out = Command::new(&ufw)
                .args(["--force", "delete", &rule_num.to_string()])
                .output()
                .map_err(|e| format!("ufw delete failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "output": String::from_utf8_lossy(&out.stdout).trim() }))
            } else {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
                Err(if err.is_empty() { std_o } else { err })
            }
        }
    }
}

#[cfg(unix)]
#[derive(Clone)]
struct PkgJobState {
    job_id: String,
    manager: String,
    running: bool,
    ok: Option<bool>,
    exit_code: Option<i32>,
    phase: String,
    percent: u8,
    current_pkg: String,
    lines: VecDeque<String>,
    started_at: Instant,
    finished_elapsed_secs: Option<u64>,
    error: Option<String>,
}

#[cfg(unix)]
fn pkg_job_store() -> &'static Arc<Mutex<Option<PkgJobState>>> {
    static STORE: OnceLock<Arc<Mutex<Option<PkgJobState>>>> = OnceLock::new();
    STORE.get_or_init(|| Arc::new(Mutex::new(None)))
}

#[cfg(unix)]
fn update_pkg_progress(st: &mut PkgJobState, line: &str) {
    let t = line.trim();
    if t.is_empty() {
        return;
    }
    if st.lines.len() >= 400 {
        st.lines.pop_front();
    }
    st.lines.push_back(t.chars().take(512).collect());

    let lower = t.to_ascii_lowercase();
    if lower.starts_with("get:") || lower.starts_with("hit:") || lower.starts_with("ign:") {
        st.phase = "Fetching packages".into();
        st.percent = st.percent.max(15).min(45).saturating_add(1).min(45);
        if let Some(tok) = t.split_whitespace().nth(2) {
            st.current_pkg = tok.chars().take(48).collect();
        }
    } else if lower.contains("reading package lists") {
        st.phase = "Reading package lists".into();
        st.percent = st.percent.max(10);
    } else if lower.contains("building dependency tree") || lower.contains("reading state information") {
        st.phase = "Resolving dependencies".into();
        st.percent = st.percent.max(20);
    } else if lower.starts_with("unpacking ") {
        st.phase = "Unpacking".into();
        st.percent = st.percent.max(50).saturating_add(2).min(78);
        if let Some(pkg) = t.split_whitespace().nth(1) {
            st.current_pkg = pkg.chars().take(64).collect();
        }
    } else if lower.starts_with("preparing to unpack ") {
        st.phase = "Preparing unpack".into();
        st.percent = st.percent.max(48);
    } else if lower.starts_with("setting up ") {
        st.phase = "Configuring".into();
        st.percent = st.percent.max(78).saturating_add(2).min(95);
        if let Some(pkg) = t.split_whitespace().nth(2) {
            st.current_pkg = pkg.chars().take(64).collect();
        }
    } else if lower.starts_with("processing triggers") {
        st.phase = "Processing triggers".into();
        st.percent = st.percent.max(95);
    } else if lower.starts_with("upgrading ") || lower.starts_with("installing ") {
        st.phase = "Installing".into();
        st.percent = st.percent.max(55).saturating_add(2).min(92);
        if let Some(pkg) = t.split_whitespace().nth(1) {
            st.current_pkg = pkg.chars().take(64).collect();
        }
    } else if lower.contains("already the newest version") || lower.contains("0 upgraded, 0 newly installed") {
        st.phase = "Up to date".into();
        st.percent = 98;
    } else if lower.starts_with("downloaded ") || lower.starts_with("fetched ") {
        st.phase = "Download complete".into();
        st.percent = st.percent.max(48);
    }
}

#[cfg(unix)]
fn pkg_job_to_json(st: &PkgJobState) -> serde_json::Value {
    let elapsed = st
        .finished_elapsed_secs
        .unwrap_or_else(|| st.started_at.elapsed().as_secs());
    let mut output = String::new();
    for l in &st.lines {
        output.push_str(l);
        output.push('\n');
    }
    json!({
        "ok": st.ok.unwrap_or(true),
        "job_id": st.job_id,
        "manager": st.manager,
        "running": st.running,
        "finished": !st.running,
        "exit_code": st.exit_code,
        "phase": st.phase,
        "percent": st.percent,
        "current_pkg": st.current_pkg,
        "line_count": st.lines.len(),
        "output": output.trim_end(),
        "elapsed_secs": elapsed,
        "error": st.error,
    })
}

#[cfg(unix)]
fn resolve_pkg_job_cmd(job: &PackageJobKind) -> Result<(String, String, Vec<String>), String> {
    match job {
        PackageJobKind::Update => {
            if Path::new("/usr/bin/apt-get").is_file() {
                Ok(("apt".into(), "/usr/bin/apt-get".into(), vec!["update".into()]))
            } else if Path::new("/usr/bin/pacman").is_file() {
                Ok(("pacman".into(), "/usr/bin/pacman".into(), vec!["-Sy".into(), "--noconfirm".into()]))
            } else if Path::new("/sbin/apk").is_file() {
                Ok(("apk".into(), "/sbin/apk".into(), vec!["update".into()]))
            } else if Path::new("/usr/bin/dnf").is_file() {
                Ok(("dnf".into(), "/usr/bin/dnf".into(), vec!["makecache".into(), "-y".into()]))
            } else {
                Err("no supported package manager (apt/pacman/apk/dnf) found".into())
            }
        }
        PackageJobKind::Upgrade { packages } => {
            if packages.len() > 50 {
                return Err("at most 50 explicit packages per request".into());
            }
            for p in packages {
                validate_package_name(p)?;
            }
            if Path::new("/usr/bin/apt-get").is_file() {
                let mut v: Vec<String> = if packages.is_empty() {
                    vec!["upgrade".into(), "-y".into()]
                } else {
                    let mut x = vec!["install".into(), "--only-upgrade".into(), "-y".into(), "--".into()];
                    x.extend(packages.iter().cloned());
                    x
                };
                v.push("-o".into());
                v.push("Dpkg::Progress-Fancy=0".into());
                Ok(("apt".into(), "/usr/bin/apt-get".into(), v))
            } else if Path::new("/usr/bin/pacman").is_file() {
                let v: Vec<String> = if packages.is_empty() {
                    vec!["-Syu".into(), "--noconfirm".into()]
                } else {
                    let mut x = vec!["-S".into(), "--needed".into(), "--noconfirm".into(), "--".into()];
                    x.extend(packages.iter().cloned());
                    x
                };
                Ok(("pacman".into(), "/usr/bin/pacman".into(), v))
            } else if Path::new("/sbin/apk").is_file() {
                let mut v = vec!["upgrade".into()];
                if !packages.is_empty() {
                    v.push("--".into());
                    v.extend(packages.iter().cloned());
                }
                Ok(("apk".into(), "/sbin/apk".into(), v))
            } else if Path::new("/usr/bin/dnf").is_file() {
                let mut v = vec!["upgrade".into(), "-y".into()];
                if !packages.is_empty() {
                    v.push("--".into());
                    v.extend(packages.iter().cloned());
                }
                Ok(("dnf".into(), "/usr/bin/dnf".into(), v))
            } else {
                Err("no supported package manager (apt/pacman/apk/dnf) found".into())
            }
        }
    }
}

#[cfg(unix)]
fn start_pkg_job(job: PackageJobKind) -> Result<serde_json::Value, String> {
    let (manager, bin, args) = resolve_pkg_job_cmd(&job)?;
    let store = pkg_job_store().clone();
    let job_id = format!(
        "pkg-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    {
        let mut guard = store.lock().map_err(|_| "job store lock error")?;
        if let Some(ref cur) = *guard {
            if cur.running {
                return Err(format!("another package job ({}) is already running", cur.job_id));
            }
        }
        *guard = Some(PkgJobState {
            job_id: job_id.clone(),
            manager: manager.clone(),
            running: true,
            ok: None,
            exit_code: None,
            phase: "Starting…".into(),
            percent: 5,
            current_pkg: String::new(),
            lines: VecDeque::with_capacity(64),
            started_at: Instant::now(),
            finished_elapsed_secs: None,
            error: None,
        });
    }

    let job_id_t = job_id.clone();
    let manager_t = manager.clone();
    std::thread::spawn(move || {
        let timeout_bin = find_bin("timeout");
        let mut cmd = if Path::new(&timeout_bin).is_file() {
            let mut c = Command::new(timeout_bin);
            c.arg("180").arg(&bin);
            c
        } else {
            Command::new(&bin)
        };
        cmd.args(&args)
            .env("DEBIAN_FRONTEND", "noninteractive")
            .env("LC_ALL", "C")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                if let Ok(mut g) = store.lock() {
                    if let Some(ref mut st) = *g {
                        if st.job_id == job_id_t {
                            st.running = false;
                            st.ok = Some(false);
                            st.exit_code = Some(-1);
                            st.phase = "Failed to start".into();
                            st.error = Some(format!("failed to start {bin}: {e}"));
                            st.finished_elapsed_secs = Some(st.started_at.elapsed().as_secs());
                        }
                    }
                }
                return;
            }
        };

        let store_out = store.clone();
        let id_out = job_id_t.clone();
        let stdout_handle = child.stdout.take().map(|out| {
            std::thread::spawn(move || {
                let reader = BufReader::new(out);
                for line in reader.lines().flatten() {
                    if let Ok(mut g) = store_out.lock() {
                        if let Some(ref mut st) = *g {
                            if st.job_id == id_out {
                                update_pkg_progress(st, &line);
                            }
                        }
                    }
                }
            })
        });

        let store_err = store.clone();
        let id_err = job_id_t.clone();
        let stderr_handle = child.stderr.take().map(|err| {
            std::thread::spawn(move || {
                let reader = BufReader::new(err);
                for line in reader.lines().flatten() {
                    if let Ok(mut g) = store_err.lock() {
                        if let Some(ref mut st) = *g {
                            if st.job_id == id_err {
                                update_pkg_progress(st, &line);
                            }
                        }
                    }
                }
            })
        });

        let status = child.wait();
        if let Some(h) = stdout_handle {
            let _ = h.join();
        }
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }

        if let Ok(mut g) = store.lock() {
            if let Some(ref mut st) = *g {
                if st.job_id == job_id_t {
                    let (ok, code, err_msg) = match status {
                        Ok(s) => {
                            let c = s.code().unwrap_or(-1);
                            if s.success() {
                                (true, c, None)
                            } else {
                                (false, c, Some(format!("{manager_t} exited with code {c}")))
                            }
                        }
                        Err(e) => (false, -1, Some(format!("wait failed: {e}"))),
                    };
                    st.running = false;
                    st.ok = Some(ok);
                    st.exit_code = Some(code);
                    st.percent = 100;
                    st.phase = if ok { "Complete".into() } else { "Failed".into() };
                    st.error = err_msg;
                    st.finished_elapsed_secs = Some(st.started_at.elapsed().as_secs());
                }
            }
        }
    });

    Ok(json!({
        "ok": true,
        "job_id": job_id,
        "manager": manager,
        "running": true,
    }))
}

#[cfg(unix)]
fn get_pkg_job_status(job_id: Option<&str>) -> Result<serde_json::Value, String> {
    let guard = pkg_job_store().lock().map_err(|_| "job store lock error")?;
    let Some(ref st) = *guard else {
        return Ok(json!({ "ok": true, "running": false, "finished": false, "job_id": null }));
    };
    if let Some(want) = job_id {
        if !want.is_empty() && st.job_id != want {
            return Err(format!("unknown package job '{want}'"));
        }
    }
    Ok(pkg_job_to_json(st))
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
fn peer_cred_info(stream: &UnixStream) -> (u32, u32) {
    use std::os::unix::io::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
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
    if rc == 0 {
        (cred.pid.max(0) as u32, cred.uid)
    } else {
        (0, u32::MAX)
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn peer_cred_info(_stream: &UnixStream) -> (u32, u32) {
    (0, unsafe { libc::geteuid() })
}

#[cfg(unix)]
fn allowed_peer_uid(uid: u32) -> bool {
    if uid == 0 {
        return true;
    }
    let euid = unsafe { libc::geteuid() };
    if uid == euid {
        return true;
    }
    static FH_UID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let fh_uid = *FH_UID.get_or_init(|| unsafe {
        let name = std::ffi::CString::new("ferrohelm").ok()?;
        let pw = libc::getpwnam(name.as_ptr());
        if pw.is_null() { None } else { Some((*pw).pw_uid) }
    });
    fh_uid == Some(uid)
}

#[cfg(unix)]
fn handle_client(mut stream: UnixStream) {
    let (peer_pid, peer_uid) = peer_cred_info(&stream);
    if !allowed_peer_uid(peer_uid) {
        return;
    }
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
            let job_busy = pkg_job_store()
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.running))
                .unwrap_or(false);
            if job_busy {
                last_activity = Instant::now();
                continue;
            }
            if args.idle_exit_secs > 0
                && last_activity.elapsed() >= Duration::from_secs(args.idle_exit_secs)
            {
                break;
            }
            continue;
        }
        if rc < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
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
