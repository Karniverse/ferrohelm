//! FerroHelm privileged helper daemon (Linux).
//!
//! Runs as `root` via `systemd` socket activation (`/run/ferrohelm/helper.sock`,
//! `SocketUser=ferrohelm`, `SocketMode=0600`) so `ferrohelm-core` stays unprivileged.
//! Executes **only** the explicit allowlisted [`HelperOp`] operations — never raw shells.

use ferrohelm_sdk::helper::DEFAULT_HELPER_SOCKET;
#[cfg(unix)]
use ferrohelm_sdk::helper::{
    ConfigValidator, CronTarget, DiskFsType, DiskOp, FirewallDirection, FirewallOp, FirewallProto,
    FirewallRuleAction, GpioOp, HelperOp, MAX_CONFIG_BYTES, MailQueueVerb, PackageJobKind,
    PowerVerb, SmartSelfTestKind, USER_FS_CHUNK_BYTES, UserFsOp, VmVerb, b64_decode, b64_encode,
    is_protected_mount_point, is_sensitive_key_path, split_partition_device, validate_block_device,
    validate_config_path, validate_cron_d_name, validate_cron_user, validate_editable_unit_name,
    validate_firewall_comment, validate_firewall_from, validate_firewall_port, validate_fs_label,
    validate_fstab_fs_type, validate_fstab_options, validate_fstab_uuid, validate_gpio_chip,
    validate_gpio_offset, validate_gpio_value, validate_governor, validate_i2c_bus,
    validate_mount_target, validate_os_user, validate_package_name, validate_pulse_ms,
    validate_pwm_params, validate_queue_id, validate_release_tag, validate_signal_pid,
    validate_sysctl, validate_unit_name, validate_user_fs_path, validate_vm_name,
    validate_whole_disk_device,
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
#[cfg(any(unix, test))]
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
fn validate_kdl_balanced(content: &str) -> Result<(), String> {
    let bytes = content.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut depth = 0i32;
    let mut open_line = 1usize;
    let mut in_str = false;
    let mut in_line_comment = false;
    let mut block_comment = 0i32;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            in_line_comment = false;
            i += 1;
            continue;
        }
        if in_line_comment {
            i += 1;
            continue;
        }
        if block_comment > 0 {
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                block_comment += 1;
                i += 2;
                continue;
            }
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                block_comment -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                if bytes[i + 1] == b'\n' {
                    line += 1;
                }
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            block_comment = 1;
            i += 2;
            continue;
        }
        if b == b'"' {
            in_str = true;
        } else if b == b'{' {
            if depth == 0 {
                open_line = line;
            }
            depth += 1;
        } else if b == b'}' {
            depth -= 1;
            if depth < 0 {
                return Err(format!("KDL syntax error: unexpected '}}' at line {line}"));
            }
        }
        i += 1;
    }
    if in_str {
        return Err("KDL syntax error: unclosed double-quoted string".into());
    }
    if block_comment > 0 {
        return Err("KDL syntax error: unclosed block comment /* ... */".into());
    }
    if depth != 0 {
        return Err(format!("KDL syntax error: unclosed '{{' opened at line {open_line}"));
    }
    Ok(())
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
            let res = Command::new(bin).args(["validate", "-c"]).arg(path).output();
            if let Ok(ref o) = res {
                if !o.status.success() {
                    let msg = format!(
                        "{}{}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    );
                    // Ferron 2.x (e.g. 2.8.1) lacks the `validate` subcommand (added in Ferron 3).
                    if msg.contains("unrecognized subcommand") {
                        let content = std::fs::read_to_string(path)
                            .map_err(|e| format!("failed to read config for KDL check: {e}"))?;
                        return validate_kdl_balanced(&content);
                    }
                }
            }
            res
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
        HelperOp::PortOwners { port, end_port, proto } => run_port_owners(port, end_port, proto),
        HelperOp::UnitRead { unit } => run_unit_read(&unit),
        HelperOp::UnitWrite { unit, content, as_dropin } => run_unit_write(&unit, &content, as_dropin),
        HelperOp::UserFs { os_user, writable, action } => run_user_fs(&os_user, writable, action),
        HelperOp::CronList => run_cron_list(),
        HelperOp::CronRead { target } => run_cron_read(target),
        HelperOp::CronWrite { target, content } => run_cron_write(target, &content),
        HelperOp::SelfUpdate { tag } => run_self_update(&tag),
        HelperOp::DiskOp { action } => run_disk_op(action),
        HelperOp::GpioOp { action } => run_gpio_op(action),
    }
}

#[cfg(unix)]
struct HeldGpioLine {
    fd: std::os::unix::io::RawFd,
    value: u8,
    active_low: bool,
}

#[cfg(unix)]
impl Drop for HeldGpioLine {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe { libc::close(self.fd) };
            self.fd = -1;
        }
    }
}

#[cfg(unix)]
fn gpio_hold_store() -> &'static Mutex<std::collections::BTreeMap<(String, u32), HeldGpioLine>> {
    static STORE: OnceLock<Mutex<std::collections::BTreeMap<(String, u32), HeldGpioLine>>> =
        OnceLock::new();
    STORE.get_or_init(|| Mutex::new(std::collections::BTreeMap::new()))
}

#[cfg(unix)]
fn gpio_has_held_lines() -> bool {
    gpio_hold_store()
        .lock()
        .map(|g| !g.is_empty())
        .unwrap_or(false)
}

// Pure-Rust Linux GPIO character device v1 UAPI (kernel >= 4.8, zero external libs).
#[cfg(target_os = "linux")]
mod gpio_uapi {
    pub const GPIO_GET_CHIPINFO_IOCTL: u32 = 0x8044_B401;
    pub const GPIO_GET_LINEINFO_IOCTL: u32 = 0xC048_B402;
    pub const GPIO_GET_LINEHANDLE_IOCTL: u32 = 0xC16C_B403;
    pub const GPIO_GET_LINEEVENT_IOCTL: u32 = 0xC030_B404;
    pub const GPIOHANDLE_GET_LINE_VALUES_IOCTL: u32 = 0xC040_B408;
    pub const GPIOHANDLE_SET_LINE_VALUES_IOCTL: u32 = 0xC040_B409;

    pub const GPIOLINE_FLAG_KERNEL: u32 = 1 << 0;
    pub const GPIOLINE_FLAG_IS_OUT: u32 = 1 << 1;
    pub const GPIOLINE_FLAG_ACTIVE_LOW: u32 = 1 << 2;

    pub const GPIOHANDLE_REQUEST_INPUT: u32 = 1 << 0;
    pub const GPIOHANDLE_REQUEST_OUTPUT: u32 = 1 << 1;
    pub const GPIOHANDLE_REQUEST_ACTIVE_LOW: u32 = 1 << 2;

    pub const GPIOEVENT_REQUEST_BOTH_EDGES: u32 = 0x3;
    pub const GPIOEVENT_EVENT_RISING_EDGE: u32 = 0x1;
    pub const GPIOEVENT_EVENT_FALLING_EDGE: u32 = 0x2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct GpioChipInfo {
        pub name: [u8; 32],
        pub label: [u8; 32],
        pub lines: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct GpioLineInfo {
        pub line_offset: u32,
        pub flags: u32,
        pub name: [u8; 32],
        pub consumer: [u8; 32],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct GpioHandleRequest {
        pub lineoffsets: [u32; 64],
        pub flags: u32,
        pub default_values: [u8; 64],
        pub consumer_label: [u8; 32],
        pub lines: u32,
        pub fd: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct GpioHandleData {
        pub values: [u8; 64],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct GpioEventRequest {
        pub lineoffset: u32,
        pub handleflags: u32,
        pub eventflags: u32,
        pub consumer_label: [u8; 32],
        pub fd: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct GpioEventData {
        pub timestamp: u64,
        pub id: u32,
        pub _pad: u32,
    }

    pub fn c_bytes_to_str(bytes: &[u8]) -> String {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).trim().to_string()
    }

    pub fn ferrohelm_consumer_label() -> [u8; 32] {
        let mut buf = [0u8; 32];
        let src = b"ferrohelm";
        buf[..src.len()].copy_from_slice(src);
        buf
    }
}

#[cfg(any(unix, test))]
fn known_i2c_hint(addr: u8) -> &'static str {
    match addr {
        0x20..=0x27 => "PCF8574 I/O / LCD / MCP23017",
        0x38 => "AHT10/AHT20 Temp/Humidity",
        0x3c | 0x3d => "SSD1306/SH1106 OLED",
        0x40 => "INA219 / PCA9685 / HTU21D",
        0x44 | 0x45 => "SHT30/SHT31 Temp/Humidity",
        0x48..=0x4b => "ADS1115 ADC / TMP102 / LM75",
        0x50..=0x57 => "AT24Cxx EEPROM",
        0x5a => "MLX90614 / MPR121",
        0x68 => "DS3231 RTC / MPU6050 IMU",
        0x69 => "MPU6050 / ICM20948",
        0x76 | 0x77 => "BME280 / BMP280 / BMP180",
        _ => "",
    }
}

#[cfg(any(unix, test))]
fn parse_i2cdetect_output(raw: &str) -> Vec<serde_json::Value> {
    let mut found = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some((_row, rest)) = trimmed.split_once(':') else { continue };
        for tok in rest.split_whitespace() {
            if tok == "--" || tok == "UU" {
                continue;
            }
            if tok.len() == 2 && tok.bytes().all(|b| b.is_ascii_hexdigit()) {
                if let Ok(addr) = u8::from_str_radix(tok, 16) {
                    let hint = known_i2c_hint(addr);
                    found.push(json!({
                        "addr": format!("0x{addr:02x}"),
                        "addr_num": addr,
                        "hint": hint,
                    }));
                }
            }
        }
    }
    found
}

#[cfg(target_os = "linux")]
fn open_gpio_chip_fd(chip: &str) -> Result<std::fs::File, String> {
    validate_gpio_chip(chip)?;
    let path = format!("/dev/{chip}");
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("failed to open {path}: {e}"))
}

#[cfg(target_os = "linux")]
fn read_gpio_line_info(chip_fd: std::os::unix::io::RawFd, offset: u32) -> Result<gpio_uapi::GpioLineInfo, String> {
    let mut info = gpio_uapi::GpioLineInfo {
        line_offset: offset,
        flags: 0,
        name: [0; 32],
        consumer: [0; 32],
    };
    let rc = unsafe {
        libc::ioctl(chip_fd, gpio_uapi::GPIO_GET_LINEINFO_IOCTL as _, &mut info)
    };
    if rc < 0 {
        return Err(format!("GPIO_GET_LINEINFO failed: {}", std::io::Error::last_os_error()));
    }
    Ok(info)
}

#[cfg(target_os = "linux")]
fn read_gpio_line_value_once(chip: &str, offset: u32) -> Result<u8, String> {
    use std::os::unix::io::AsRawFd;
    validate_gpio_chip(chip)?;
    validate_gpio_offset(offset)?;
    // Return latched value if we already hold this output line.
    if let Ok(guard) = gpio_hold_store().lock() {
        if let Some(held) = guard.get(&(chip.to_string(), offset)) {
            return Ok(held.value);
        }
    }
    let chip_file = open_gpio_chip_fd(chip)?;
    let mut req = gpio_uapi::GpioHandleRequest {
        lineoffsets: [0; 64],
        flags: gpio_uapi::GPIOHANDLE_REQUEST_INPUT,
        default_values: [0; 64],
        consumer_label: gpio_uapi::ferrohelm_consumer_label(),
        lines: 1,
        fd: -1,
    };
    req.lineoffsets[0] = offset;
    let rc = unsafe {
        libc::ioctl(chip_file.as_raw_fd(), gpio_uapi::GPIO_GET_LINEHANDLE_IOCTL as _, &mut req)
    };
    if rc < 0 || req.fd < 0 {
        return Err(format!("cannot read {chip}:{offset}: {}", std::io::Error::last_os_error()));
    }
    let line_fd = req.fd;
    let mut data = gpio_uapi::GpioHandleData { values: [0; 64] };
    let r2 = unsafe {
        libc::ioctl(line_fd, gpio_uapi::GPIOHANDLE_GET_LINE_VALUES_IOCTL as _, &mut data)
    };
    let err = if r2 < 0 { Some(std::io::Error::last_os_error()) } else { None };
    unsafe { libc::close(line_fd) };
    if let Some(e) = err {
        return Err(format!("GPIOHANDLE_GET_LINE_VALUES failed: {e}"));
    }
    Ok(if data.values[0] != 0 { 1 } else { 0 })
}

#[cfg(target_os = "linux")]
fn set_held_gpio_output(chip: &str, offset: u32, value: u8, active_low: bool) -> Result<u8, String> {
    use std::os::unix::io::AsRawFd;
    validate_gpio_chip(chip)?;
    validate_gpio_offset(offset)?;
    validate_gpio_value(value)?;

    let key = (chip.to_string(), offset);
    let mut guard = gpio_hold_store().lock().map_err(|_| "gpio store lock error")?;

    // If already held by us with same polarity, just update value in place.
    if let Some(held) = guard.get_mut(&key) {
        if held.active_low == active_low && held.fd >= 0 {
            let mut data = gpio_uapi::GpioHandleData { values: [0; 64] };
            data.values[0] = value;
            let rc = unsafe {
                libc::ioctl(held.fd, gpio_uapi::GPIOHANDLE_SET_LINE_VALUES_IOCTL as _, &mut data)
            };
            if rc < 0 {
                return Err(format!("failed to update {chip}:{offset}: {}", std::io::Error::last_os_error()));
            }
            held.value = value;
            return Ok(value);
        }
    }
    // Release old handle first if changing active_low.
    guard.remove(&key);

    let chip_file = open_gpio_chip_fd(chip)?;
    let info = read_gpio_line_info(chip_file.as_raw_fd(), offset)?;
    if (info.flags & gpio_uapi::GPIOLINE_FLAG_KERNEL) != 0 {
        let cons = gpio_uapi::c_bytes_to_str(&info.consumer);
        if cons != "ferrohelm" {
            return Err(format!(
                "refusing to drive {chip}:{offset}: pin is locked by kernel/consumer '{}'",
                if cons.is_empty() { "kernel" } else { &cons }
            ));
        }
    }

    let mut req = gpio_uapi::GpioHandleRequest {
        lineoffsets: [0; 64],
        flags: gpio_uapi::GPIOHANDLE_REQUEST_OUTPUT
            | if active_low { gpio_uapi::GPIOHANDLE_REQUEST_ACTIVE_LOW } else { 0 },
        default_values: [0; 64],
        consumer_label: gpio_uapi::ferrohelm_consumer_label(),
        lines: 1,
        fd: -1,
    };
    req.lineoffsets[0] = offset;
    req.default_values[0] = value;
    let rc = unsafe {
        libc::ioctl(chip_file.as_raw_fd(), gpio_uapi::GPIO_GET_LINEHANDLE_IOCTL as _, &mut req)
    };
    if rc < 0 || req.fd < 0 {
        return Err(format!("failed to claim {chip}:{offset} as output: {}", std::io::Error::last_os_error()));
    }
    guard.insert(key, HeldGpioLine { fd: req.fd, value, active_low });
    Ok(value)
}

#[cfg(unix)]
fn read_sysfs_thermals() -> Vec<serde_json::Value> {
    let mut zones = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/thermal") else { return zones };
    let mut names: Vec<_> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
        .collect();
    names.sort_by_key(|e| e.file_name());
    for ent in names {
        let p = ent.path();
        let ztype = std::fs::read_to_string(p.join("type"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| ent.file_name().to_string_lossy().into_owned());
        if let Ok(raw) = std::fs::read_to_string(p.join("temp")) {
            if let Ok(mdeg) = raw.trim().parse::<i64>() {
                if mdeg > -40_000 && mdeg < 150_000 {
                    zones.push(json!({
                        "zone": ent.file_name().to_string_lossy(),
                        "type": ztype,
                        "temp_c": ((mdeg as f64) / 100.0).round() / 10.0,
                    }));
                }
            }
        }
    }
    zones
}

#[cfg(unix)]
fn list_pwm_channels() -> serde_json::Value {
    let mut chips = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/pwm") else {
        return json!({ "ok": true, "available": false, "chips": [] });
    };
    let mut entries: Vec<_> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("pwmchip"))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for ent in entries {
        let name = ent.file_name().to_string_lossy().into_owned();
        let Ok(chip_idx) = name.trim_start_matches("pwmchip").parse::<u32>() else { continue };
        let base = ent.path();
        let npwm = std::fs::read_to_string(base.join("npwm"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let mut channels = Vec::new();
        for ch in 0..npwm.min(16) {
            let ch_dir = base.join(format!("pwm{ch}"));
            if ch_dir.is_dir() {
                let period_ns = std::fs::read_to_string(ch_dir.join("period")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
                let duty_ns = std::fs::read_to_string(ch_dir.join("duty_cycle")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
                let enabled = std::fs::read_to_string(ch_dir.join("enable")).ok().map(|s| s.trim() == "1").unwrap_or(false);
                let polarity = std::fs::read_to_string(ch_dir.join("polarity")).ok().map(|s| s.trim().to_string()).unwrap_or_default();
                let freq_hz = if period_ns > 0 { 1_000_000_000u64 / period_ns } else { 0 };
                let duty_pct = if period_ns > 0 { ((duty_ns * 100) / period_ns).min(100) } else { 0 };
                channels.push(json!({
                    "channel": ch,
                    "exported": true,
                    "enabled": enabled,
                    "period_ns": period_ns,
                    "duty_cycle_ns": duty_ns,
                    "freq_hz": freq_hz,
                    "duty_pct": duty_pct,
                    "polarity": polarity,
                }));
            } else {
                channels.push(json!({
                    "channel": ch,
                    "exported": false,
                    "enabled": false,
                    "freq_hz": 1000,
                    "duty_pct": 0,
                }));
            }
        }
        chips.push(json!({ "chip": chip_idx, "name": name, "npwm": npwm, "channels": channels }));
    }
    json!({ "ok": true, "available": !chips.is_empty(), "chips": chips })
}

#[cfg(unix)]
fn run_gpio_op(action: GpioOp) -> Result<serde_json::Value, String> {
    match action {
        GpioOp::ListChips => {
            #[cfg(not(target_os = "linux"))]
            {
                return Ok(json!({ "ok": true, "available": false, "chips": [], "held": [], "note": "GPIO character devices require Linux." }));
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::io::AsRawFd;
                let held_snapshot: std::collections::BTreeMap<(String, u32), (u8, bool)> = gpio_hold_store()
                    .lock()
                    .map(|g| g.iter().map(|(k, v)| (k.clone(), (v.value, v.active_low))).collect())
                    .unwrap_or_default();

                let mut chip_names = Vec::new();
                if let Ok(rd) = std::fs::read_dir("/dev") {
                    for ent in rd.flatten() {
                        let name = ent.file_name().to_string_lossy().into_owned();
                        if validate_gpio_chip(&name).is_ok() {
                            chip_names.push(name);
                        }
                    }
                }
                chip_names.sort_by_key(|n| validate_gpio_chip(n).unwrap_or(99));

                let mut chips = Vec::new();
                for name in chip_names {
                    let Ok(file) = open_gpio_chip_fd(&name) else { continue };
                    let mut cinfo = gpio_uapi::GpioChipInfo { name: [0; 32], label: [0; 32], lines: 0 };
                    let rc = unsafe {
                        libc::ioctl(file.as_raw_fd(), gpio_uapi::GPIO_GET_CHIPINFO_IOCTL as _, &mut cinfo)
                    };
                    if rc < 0 { continue; }
                    let num_lines = cinfo.lines.min(512);
                    let mut lines = Vec::with_capacity(num_lines as usize);
                    for offset in 0..num_lines {
                        let Ok(li) = read_gpio_line_info(file.as_raw_fd(), offset) else { continue };
                        let used = (li.flags & gpio_uapi::GPIOLINE_FLAG_KERNEL) != 0;
                        let is_out = (li.flags & gpio_uapi::GPIOLINE_FLAG_IS_OUT) != 0;
                        let active_low = (li.flags & gpio_uapi::GPIOLINE_FLAG_ACTIVE_LOW) != 0;
                        let consumer = gpio_uapi::c_bytes_to_str(&li.consumer);
                        let held_entry = held_snapshot.get(&(name.clone(), offset));
                        let held_by_us = held_entry.is_some();
                        let locked = used && !held_by_us;
                        lines.push(json!({
                            "offset": offset,
                            "name": gpio_uapi::c_bytes_to_str(&li.name),
                            "consumer": consumer,
                            "used": used,
                            "locked": locked,
                            "held_by_us": held_by_us,
                            "held_value": held_entry.map(|x| x.0),
                            "direction": if is_out { "out" } else { "in" },
                            "active_low": held_entry.map(|x| x.1).unwrap_or(active_low),
                        }));
                    }
                    chips.push(json!({
                        "chip": name,
                        "label": gpio_uapi::c_bytes_to_str(&cinfo.label),
                        "lines_count": num_lines,
                        "lines": lines,
                    }));
                }

                let held_list: Vec<serde_json::Value> = held_snapshot
                    .into_iter()
                    .map(|((chip, offset), (value, active_low))| {
                        json!({ "chip": chip, "offset": offset, "value": value, "active_low": active_low })
                    })
                    .collect();

                let note = if chips.is_empty() {
                    "No /dev/gpiochip* controllers detected on this host."
                } else {
                    ""
                };
                Ok(json!({
                    "ok": true,
                    "available": !chips.is_empty(),
                    "chips": chips,
                    "held": held_list,
                    "note": note,
                }))
            }
        }
        GpioOp::ReadLine { chip, offset } => {
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (chip, offset);
                return Err("GPIO is Linux-only".into());
            }
            #[cfg(target_os = "linux")]
            {
                let val = read_gpio_line_value_once(&chip, offset)?;
                Ok(json!({ "ok": true, "chip": chip, "offset": offset, "value": val }))
            }
        }
        GpioOp::SetOutput { chip, offset, value, active_low } => {
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (chip, offset, value, active_low);
                return Err("GPIO is Linux-only".into());
            }
            #[cfg(target_os = "linux")]
            {
                let v = set_held_gpio_output(&chip, offset, value, active_low)?;
                Ok(json!({ "ok": true, "chip": chip, "offset": offset, "value": v, "active_low": active_low, "held": true }))
            }
        }
        GpioOp::PulseOutput { chip, offset, value, duration_ms, active_low } => {
            validate_pulse_ms(duration_ms)?;
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (chip, offset, value, active_low);
                return Err("GPIO is Linux-only".into());
            }
            #[cfg(target_os = "linux")]
            {
                let v = set_held_gpio_output(&chip, offset, value, active_low)?;
                std::thread::sleep(Duration::from_millis(duration_ms as u64));
                let rest = if v == 1 { 0 } else { 1 };
                let _ = set_held_gpio_output(&chip, offset, rest, active_low)?;
                Ok(json!({ "ok": true, "chip": chip, "offset": offset, "pulsed_to": v, "rest_value": rest, "duration_ms": duration_ms }))
            }
        }
        GpioOp::ReleaseLine { chip, offset } => {
            validate_gpio_chip(&chip)?;
            validate_gpio_offset(offset)?;
            let removed = gpio_hold_store()
                .lock()
                .map_err(|_| "gpio store lock error")?
                .remove(&(chip.clone(), offset))
                .is_some();
            Ok(json!({ "ok": true, "chip": chip, "offset": offset, "released": removed }))
        }
        GpioOp::ListHeld => {
            let held: Vec<serde_json::Value> = gpio_hold_store()
                .lock()
                .map_err(|_| "gpio store lock error")?
                .iter()
                .map(|((chip, offset), h)| json!({ "chip": chip, "offset": offset, "value": h.value, "active_low": h.active_low }))
                .collect();
            Ok(json!({ "ok": true, "held": held }))
        }
        GpioOp::ReleaseAll => {
            let mut guard = gpio_hold_store().lock().map_err(|_| "gpio store lock error")?;
            let count = guard.len();
            guard.clear();
            Ok(json!({ "ok": true, "released_count": count }))
        }
        GpioOp::ListPwm => Ok(list_pwm_channels()),
        GpioOp::SetPwm { chip, channel, enabled, freq_hz, duty_pct } => {
            validate_pwm_params(chip, channel, freq_hz, duty_pct)?;
            let base = PathBuf::from(format!("/sys/class/pwm/pwmchip{chip}"));
            if !base.is_dir() {
                return Err(format!("pwmchip{chip} not found on this host"));
            }
            let ch_dir = base.join(format!("pwm{channel}"));
            if !ch_dir.is_dir() {
                std::fs::write(base.join("export"), format!("{channel}\n"))
                    .map_err(|e| format!("failed exporting pwm{channel}: {e}"))?;
                // Allow kernel udev to create sysfs attributes briefly.
                std::thread::sleep(Duration::from_millis(50));
            }
            let period_ns = 1_000_000_000u64 / (freq_hz as u64);
            let duty_ns = (period_ns.saturating_mul(duty_pct as u64)) / 100;
            // Disable first before lowering period below old duty_cycle.
            let _ = std::fs::write(ch_dir.join("enable"), "0\n");
            let _ = std::fs::write(ch_dir.join("duty_cycle"), "0\n");
            std::fs::write(ch_dir.join("period"), format!("{period_ns}\n"))
                .map_err(|e| format!("failed setting PWM period: {e}"))?;
            std::fs::write(ch_dir.join("duty_cycle"), format!("{duty_ns}\n"))
                .map_err(|e| format!("failed setting PWM duty_cycle: {e}"))?;
            std::fs::write(ch_dir.join("enable"), if enabled { "1\n" } else { "0\n" })
                .map_err(|e| format!("failed setting PWM enable: {e}"))?;
            Ok(json!({
                "ok": true,
                "chip": chip,
                "channel": channel,
                "enabled": enabled,
                "freq_hz": freq_hz,
                "duty_pct": duty_pct,
                "period_ns": period_ns,
                "duty_cycle_ns": duty_ns,
            }))
        }
        GpioOp::PollEdge { chip, offset, timeout_ms } => {
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (chip, offset, timeout_ms);
                return Err("GPIO edge watching is Linux-only".into());
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::io::AsRawFd;
                validate_gpio_chip(&chip)?;
                validate_gpio_offset(offset)?;
                let tmo = timeout_ms.clamp(100, 3000) as libc::c_int;
                let chip_file = open_gpio_chip_fd(&chip)?;
                let info = read_gpio_line_info(chip_file.as_raw_fd(), offset)?;
                if (info.flags & gpio_uapi::GPIOLINE_FLAG_KERNEL) != 0 {
                    let cons = gpio_uapi::c_bytes_to_str(&info.consumer);
                    return Err(format!(
                        "cannot watch {chip}:{offset}: locked by '{}'",
                        if cons.is_empty() { "kernel" } else { &cons }
                    ));
                }
                let mut req = gpio_uapi::GpioEventRequest {
                    lineoffset: offset,
                    handleflags: gpio_uapi::GPIOHANDLE_REQUEST_INPUT,
                    eventflags: gpio_uapi::GPIOEVENT_REQUEST_BOTH_EDGES,
                    consumer_label: gpio_uapi::ferrohelm_consumer_label(),
                    fd: -1,
                };
                let rc = unsafe {
                    libc::ioctl(chip_file.as_raw_fd(), gpio_uapi::GPIO_GET_LINEEVENT_IOCTL as _, &mut req)
                };
                if rc < 0 || req.fd < 0 {
                    return Err(format!("failed requesting edge watch: {}", std::io::Error::last_os_error()));
                }
                let ev_fd = req.fd;
                let mut pfd = libc::pollfd { fd: ev_fd, events: libc::POLLIN, revents: 0 };
                let prc = unsafe { libc::poll(&mut pfd, 1, tmo) };
                let result = if prc > 0 && (pfd.revents & libc::POLLIN) != 0 {
                    let mut ev = gpio_uapi::GpioEventData { timestamp: 0, id: 0, _pad: 0 };
                    let n = unsafe {
                        libc::read(ev_fd, &mut ev as *mut _ as *mut libc::c_void, std::mem::size_of::<gpio_uapi::GpioEventData>())
                    };
                    if n == std::mem::size_of::<gpio_uapi::GpioEventData>() as isize {
                        let edge = match ev.id {
                            gpio_uapi::GPIOEVENT_EVENT_RISING_EDGE => "rising",
                            gpio_uapi::GPIOEVENT_EVENT_FALLING_EDGE => "falling",
                            _ => "unknown",
                        };
                        Ok(json!({ "ok": true, "edge": edge, "timestamp_ns": ev.timestamp, "value": if edge == "rising" { 1 } else { 0 } }))
                    } else {
                        Ok(json!({ "ok": true, "edge": "none" }))
                    }
                } else {
                    Ok(json!({ "ok": true, "edge": "none" }))
                };
                unsafe { libc::close(ev_fd) };
                result
            }
        }
        GpioOp::ScanI2c => {
            let mut buses = Vec::new();
            if let Ok(rd) = std::fs::read_dir("/dev") {
                for ent in rd.flatten() {
                    let name = ent.file_name().to_string_lossy().into_owned();
                    if let Some(num_s) = name.strip_prefix("i2c-") {
                        if let Ok(num) = num_s.parse::<u32>() {
                            if validate_i2c_bus(num).is_ok() {
                                buses.push(num);
                            }
                        }
                    }
                }
            }
            buses.sort_unstable();
            if buses.is_empty() {
                return Ok(json!({
                    "ok": true,
                    "available": false,
                    "i2cdetect_installed": Path::new(&find_bin("i2cdetect")).is_file(),
                    "buses": [],
                    "note": "No /dev/i2c-* buses detected (enable I2C overlay in boot config if your SBC has one).",
                }));
            }
            let i2c_bin = find_bin("i2cdetect");
            if !Path::new(&i2c_bin).is_file() {
                let bus_stubs: Vec<serde_json::Value> = buses.into_iter().map(|b| json!({ "bus": b, "devices": [] })).collect();
                return Ok(json!({
                    "ok": true,
                    "available": true,
                    "i2cdetect_installed": false,
                    "install_hint": "sudo apt install i2c-tools",
                    "buses": bus_stubs,
                }));
            }
            let mut results = Vec::new();
            for bus in buses {
                let bus_s = bus.to_string();
                let out = Command::new(&i2c_bin)
                    .args(["-y", "-r", &bus_s])
                    .output();
                let devices = match out {
                    Ok(o) if o.status.success() => parse_i2cdetect_output(&String::from_utf8_lossy(&o.stdout)),
                    _ => Vec::new(),
                };
                results.push(json!({ "bus": bus, "devices": devices }));
            }
            Ok(json!({
                "ok": true,
                "available": true,
                "i2cdetect_installed": true,
                "buses": results,
            }))
        }
        GpioOp::ReadThermals => Ok(json!({
            "ok": true,
            "zones": read_sysfs_thermals(),
        })),
    }
}

#[cfg(any(unix, test))]
fn unescape_proc_mount_field(s: &str) -> String {
    s.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

#[cfg(any(unix, test))]
fn parse_proc_mounts(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut cols = line.split_whitespace();
        let Some(dev) = cols.next() else { continue };
        let Some(mp) = cols.next() else { continue };
        out.push((unescape_proc_mount_field(dev), unescape_proc_mount_field(mp)));
    }
    out
}

#[cfg(any(unix, test))]
fn parse_proc_swaps(raw: &str) -> Vec<String> {
    raw.lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}

#[cfg(any(unix, test))]
fn parse_parted_free_output(raw: &str) -> serde_json::Value {
    let mut pttype = String::new();
    let mut disk_size_bytes: u64 = 0;
    let mut model = String::new();
    let mut segments: Vec<serde_json::Value> = Vec::new();

    for line in raw.lines() {
        let clean = line.trim().trim_end_matches(';');
        if clean.is_empty() || clean == "BYT" || clean == "CHS" || clean == "CYL" {
            continue;
        }
        let parts: Vec<&str> = clean.split(':').collect();
        if parts.len() >= 7 && parts[0].starts_with("/dev/") {
            disk_size_bytes = parts[1].trim_end_matches('B').parse::<u64>().unwrap_or(0);
            pttype = parts[5].to_string();
            model = parts[6].to_string();
        } else if parts.len() >= 5 {
            let start_b = parts[1].trim_end_matches('B').parse::<u64>().unwrap_or(0);
            let end_b = parts[2].trim_end_matches('B').parse::<u64>().unwrap_or(0);
            let size_b = parts[3].trim_end_matches('B').parse::<u64>().unwrap_or(0);
            if parts[4] == "free" {
                if size_b > 0 {
                    segments.push(json!({
                        "kind": "free",
                        "number": null,
                        "start_bytes": start_b,
                        "end_bytes": end_b,
                        "size_bytes": size_b,
                        "fs": null,
                        "name": null,
                        "flags": [],
                    }));
                }
            } else {
                let num = parts[0].parse::<u32>().ok();
                let fs = if parts[4].is_empty() { None } else { Some(parts[4]) };
                let name = parts.get(5).copied().filter(|s| !s.is_empty());
                let flags: Vec<&str> = parts
                    .get(6)
                    .map(|s| s.split(',').map(str::trim).filter(|f| !f.is_empty()).collect())
                    .unwrap_or_default();
                segments.push(json!({
                    "kind": "part",
                    "number": num,
                    "start_bytes": start_b,
                    "end_bytes": end_b,
                    "size_bytes": size_b,
                    "fs": fs,
                    "name": name,
                    "flags": flags,
                }));
            }
        }
    }

    json!({
        "ok": true,
        "pttype": pttype,
        "size_bytes": disk_size_bytes,
        "model": model,
        "segments": segments,
    })
}

#[cfg(any(unix, test))]
fn remove_fstab_matching_lines(raw: &str, needle: &str) -> (String, usize) {
    let target_uuid = format!("UUID={needle}");
    let mut kept = Vec::new();
    let mut removed = 0usize;
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            kept.push(line);
            continue;
        }
        let cols: Vec<&str> = t.split_whitespace().collect();
        if cols.len() >= 2 && (cols[0] == needle || cols[0] == target_uuid || cols[1] == needle) {
            removed += 1;
        } else {
            kept.push(line);
        }
    }
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    (out, removed)
}

#[cfg(unix)]
fn canonical_or_self(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string())
}

#[cfg(unix)]
fn check_device_unmounted_and_not_swap(device: &str) -> Result<(), String> {
    let target_canon = canonical_or_self(device);
    let mounts_raw = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    for (dev, mp) in parse_proc_mounts(&mounts_raw) {
        if dev == device || (dev.starts_with('/') && canonical_or_self(&dev) == target_canon) {
            return Err(format!(
                "refusing operation: {device} is currently mounted at '{mp}' (unmount first)"
            ));
        }
    }
    let swaps_raw = std::fs::read_to_string("/proc/swaps").unwrap_or_default();
    for sw in parse_proc_swaps(&swaps_raw) {
        if sw == device || (sw.starts_with('/') && canonical_or_self(&sw) == target_canon) {
            return Err(format!(
                "refusing operation: {device} is active swap space (swapoff first)"
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn write_fstab_atomic_verified(new_content: &str, check_token: &str) -> Result<(), String> {
    let fstab = Path::new("/etc/fstab");
    if fstab.exists() {
        let meta = std::fs::symlink_metadata(fstab).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err("refusing to modify symlink /etc/fstab".into());
        }
    }
    let bak = Path::new("/etc/fstab.bak");
    if fstab.is_file() {
        let _ = std::fs::copy(fstab, bak);
    }
    let tmp = Path::new("/etc/fstab.ferrohelm.tmp");
    let _ = std::fs::remove_file(tmp);
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW)
            .open(tmp)
            .map_err(|e| format!("create /etc/fstab tmp failed: {e}"))?;
        f.write_all(new_content.as_bytes())
            .map_err(|e| format!("write /etc/fstab tmp failed: {e}"))?;
        let _ = f.sync_all();
    }
    std::fs::rename(tmp, fstab).map_err(|e| {
        let _ = std::fs::remove_file(tmp);
        format!("rename /etc/fstab failed: {e}")
    })?;

    let findmnt = find_bin("findmnt");
    if Path::new(&findmnt).is_file() {
        if let Ok(out) = Command::new(&findmnt)
            .args(["--verify", "--tab-file", "/etc/fstab"])
            .output()
        {
            if !out.status.success() {
                let msg = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                )
                .trim()
                .to_string();
                let lower = msg.to_ascii_lowercase();
                if lower.contains("parse error")
                    || lower.contains("unresolvable")
                    || msg.contains(check_token)
                {
                    if bak.is_file() {
                        let _ = std::fs::rename(bak, fstab);
                    }
                    return Err(format!("findmnt --verify failed (rolled back /etc/fstab): {msg}"));
                }
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn verify_no_symlink_under_mount_target(target: &str) -> Result<(), String> {
    let mut cur = PathBuf::from("/");
    for part in target.trim_start_matches('/').split('/') {
        cur.push(part);
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing to mount through symlink component '{}'",
                    cur.display()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn run_disk_op(action: DiskOp) -> Result<serde_json::Value, String> {
    match action {
        DiskOp::ProbeFreeSpace { device } => {
            validate_whole_disk_device(&device)?;
            let parted = find_bin("parted");
            if !Path::new(&parted).is_file() {
                return Err("parted is not installed on this host".into());
            }
            let out = Command::new(&parted)
                .args(["-m", "-s", &device, "unit", "B", "print", "free"])
                .output()
                .map_err(|e| format!("parted exec failed: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return Err(if err.is_empty() { std_o } else { err });
            }
            let mut parsed = parse_parted_free_output(&String::from_utf8_lossy(&out.stdout));
            if let Some(obj) = parsed.as_object_mut() {
                obj.insert("device".into(), json!(device));
            }
            Ok(parsed)
        }
        DiskOp::Mount { device, target } => {
            validate_block_device(&device)?;
            validate_mount_target(&target)?;
            verify_no_symlink_under_mount_target(&target)?;
            let mounts_raw = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
            for (_, mp) in parse_proc_mounts(&mounts_raw) {
                if mp == target {
                    return Err(format!("mount target '{target}' is already mounted"));
                }
            }
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("mkdir '{target}' failed: {e}"))?;
            let out = Command::new(find_bin("mount"))
                .args([&device, &target])
                .output()
                .map_err(|e| format!("mount exec failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "device": device, "target": target }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        DiskOp::Unmount { target } => {
            let clean = target.trim();
            if clean.is_empty() || clean.len() > 256 || !clean.starts_with('/') || clean.contains('\0') {
                return Err("invalid unmount target".into());
            }
            if is_protected_mount_point(clean) {
                return Err(format!(
                    "refusing to unmount protected system mount point '{clean}'"
                ));
            }
            let mounts_raw = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
            let mounts = parse_proc_mounts(&mounts_raw);
            let matched = mounts.iter().find(|(_, mp)| mp == clean);
            if matched.is_none() {
                return Err(format!("'{clean}' is not currently mounted"));
            }
            let out = Command::new(find_bin("umount"))
                .arg(clean)
                .output()
                .map_err(|e| format!("umount exec failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "target": clean }))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
            }
        }
        DiskOp::FstabAdd {
            uuid,
            target,
            fs_type,
            options,
        } => {
            validate_fstab_uuid(&uuid)?;
            validate_mount_target(&target)?;
            validate_fstab_fs_type(&fs_type)?;
            let opts = options
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("defaults,nofail,noatime");
            validate_fstab_options(opts)?;
            let fs_clean = fs_type.to_ascii_lowercase();
            let existing = std::fs::read_to_string("/etc/fstab").unwrap_or_default();
            let uuid_key = format!("UUID={uuid}");
            for line in existing.lines().map(str::trim) {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 2 && (cols[0] == uuid_key || cols[1] == target) {
                    return Err("an /etc/fstab entry for this UUID or mount target already exists".into());
                }
            }
            let mut updated = existing;
            if !updated.is_empty() && !updated.ends_with('\n') {
                updated.push('\n');
            }
            updated.push_str(&format!("{uuid_key} {target} {fs_clean} {opts} 0 2\n"));
            write_fstab_atomic_verified(&updated, &target)?;
            Ok(json!({ "ok": true, "uuid": uuid, "target": target, "fs_type": fs_clean, "options": opts }))
        }
        DiskOp::FstabRemove { uuid_or_target } => {
            let needle = uuid_or_target.trim();
            if needle.is_empty() || needle.contains(char::is_whitespace) || needle.contains('\0') {
                return Err("invalid fstab identifier".into());
            }
            if needle.starts_with('/') && is_protected_mount_point(needle) {
                return Err(format!("refusing to remove protected mount '{needle}' from /etc/fstab"));
            }
            let existing = std::fs::read_to_string("/etc/fstab")
                .map_err(|e| format!("read /etc/fstab failed: {e}"))?;
            // Guard against removing root/boot/EFI by UUID too.
            let target_uuid = format!("UUID={needle}");
            for line in existing.lines().map(str::trim) {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 2
                    && (cols[0] == needle || cols[0] == target_uuid || cols[1] == needle)
                    && is_protected_mount_point(cols[1])
                {
                    return Err(format!(
                        "refusing to remove protected mount '{}' from /etc/fstab",
                        cols[1]
                    ));
                }
            }
            let (updated, removed) = remove_fstab_matching_lines(&existing, needle);
            if removed == 0 {
                return Err("no matching /etc/fstab entry found".into());
            }
            write_fstab_atomic_verified(&updated, needle)?;
            Ok(json!({ "ok": true, "removed": removed }))
        }
        DiskOp::SetLabel {
            device,
            fs_type,
            label,
        } => {
            let _ = split_partition_device(&device)?;
            let fs_lc = fs_type.trim().to_ascii_lowercase();
            validate_fstab_fs_type(&fs_lc)?;
            validate_fs_label(&fs_lc, &label)?;
            check_device_unmounted_and_not_swap(&device)?;
            let out = match fs_lc.as_str() {
                "ext4" | "ext3" | "ext2" => Command::new(find_bin("e2label"))
                    .args([&device, &label])
                    .output(),
                "vfat" => Command::new(find_bin("fatlabel"))
                    .args([&device, &label])
                    .output(),
                "exfat" => Command::new(find_bin("exfatlabel"))
                    .args([&device, &label])
                    .output(),
                "ntfs" | "ntfs3" => Command::new(find_bin("ntfslabel"))
                    .args([&device, &label])
                    .output(),
                "xfs" => Command::new(find_bin("xfs_admin"))
                    .args(["-L", if label.is_empty() { "--" } else { &label }, &device])
                    .output(),
                "btrfs" => Command::new(find_bin("btrfs"))
                    .args(["filesystem", "label", &device, &label])
                    .output(),
                "swap" => Command::new(find_bin("swaplabel"))
                    .args(["-L", &label, &device])
                    .output(),
                _ => return Err("unsupported filesystem for label change".into()),
            }
            .map_err(|e| format!("label tool failed: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "device": device, "label": label }))
            } else {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
                Err(if err.is_empty() { std_o } else { err })
            }
        }
        DiskOp::CreatePartition {
            disk,
            start_bytes,
            end_bytes,
            fs_type,
        } => {
            validate_whole_disk_device(&disk)?;
            const MIB: u64 = 1024 * 1024;
            if end_bytes <= start_bytes.saturating_add(MIB) {
                return Err("partition size must be at least 1 MiB".into());
            }
            let parted = find_bin("parted");
            if !Path::new(&parted).is_file() {
                return Err("parted is not installed on this host".into());
            }
            // Verify requested bounds sit strictly inside an unallocated `free` gap.
            let probe = Command::new(&parted)
                .args(["-m", "-s", &disk, "unit", "B", "print", "free"])
                .output()
                .map_err(|e| format!("parted probe failed: {e}"))?;
            if !probe.status.success() {
                return Err("failed to inspect partition table (is disk initialized as GPT/MBR?)".into());
            }
            let parsed = parse_parted_free_output(&String::from_utf8_lossy(&probe.stdout));
            let segs = parsed["segments"].as_array().cloned().unwrap_or_default();
            let matching_gap = segs.iter().find(|s| {
                s["kind"] == "free"
                    && s["start_bytes"].as_u64().unwrap_or(u64::MAX) <= start_bytes
                    && s["end_bytes"].as_u64().unwrap_or(0) >= end_bytes
            });
            if matching_gap.is_none() {
                return Err("requested byte range does not fall cleanly inside an unallocated gap".into());
            }
            // Align inward to 1 MiB boundaries for optimal SSD/4K alignment and zero overlap.
            let aligned_start = start_bytes.div_ceil(MIB).saturating_mul(MIB);
            let aligned_end = (end_bytes / MIB).saturating_mul(MIB);
            if aligned_end <= aligned_start.saturating_add(MIB) {
                return Err("aligned partition range is smaller than 1 MiB".into());
            }
            let s_arg = format!("{aligned_start}B");
            let e_arg = format!("{aligned_end}B");
            let mut args = vec!["-s", &disk, "mkpart", "primary"];
            if let Some(ft) = fs_type {
                args.push(ft.parted_fs_type());
            }
            args.push(&s_arg);
            args.push(&e_arg);
            let out = Command::new(&parted)
                .args(&args)
                .output()
                .map_err(|e| format!("parted mkpart failed: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return Err(if err.is_empty() { std_o } else { err });
            }
            let pp = find_bin("partprobe");
            if Path::new(&pp).is_file() {
                let _ = Command::new(pp).arg(&disk).output();
            }
            let ua = find_bin("udevadm");
            if Path::new(&ua).is_file() {
                let _ = Command::new(ua).args(["settle", "--timeout=5"]).output();
            }
            Ok(json!({
                "ok": true,
                "disk": disk,
                "start_bytes": aligned_start,
                "end_bytes": aligned_end,
            }))
        }
        DiskOp::FormatPartition {
            device,
            fs_type,
            label,
        } => {
            let _ = split_partition_device(&device)?;
            check_device_unmounted_and_not_swap(&device)?;
            let lbl = label.as_deref().map(str::trim).unwrap_or("");
            if !lbl.is_empty() {
                validate_fs_label(fs_type.as_str(), lbl)?;
            }
            let out = match fs_type {
                DiskFsType::Ext4 => {
                    let mut cmd = Command::new(find_bin("mkfs.ext4"));
                    cmd.arg("-F");
                    if !lbl.is_empty() {
                        cmd.args(["-L", lbl]);
                    }
                    cmd.arg(&device).output()
                }
                DiskFsType::Btrfs => {
                    let mut cmd = Command::new(find_bin("mkfs.btrfs"));
                    cmd.arg("-f");
                    if !lbl.is_empty() {
                        cmd.args(["-L", lbl]);
                    }
                    cmd.arg(&device).output()
                }
                DiskFsType::Xfs => {
                    let mut cmd = Command::new(find_bin("mkfs.xfs"));
                    cmd.arg("-f");
                    if !lbl.is_empty() {
                        cmd.args(["-L", lbl]);
                    }
                    cmd.arg(&device).output()
                }
                DiskFsType::Exfat => {
                    let mut cmd = Command::new(find_bin("mkfs.exfat"));
                    if !lbl.is_empty() {
                        cmd.args(["-n", lbl]);
                    }
                    cmd.arg(&device).output()
                }
                DiskFsType::Vfat => {
                    let mut cmd = Command::new(find_bin("mkfs.vfat"));
                    cmd.args(["-F", "32"]);
                    if !lbl.is_empty() {
                        cmd.args(["-n", lbl]);
                    }
                    cmd.arg(&device).output()
                }
                DiskFsType::Swap => {
                    let mut cmd = Command::new(find_bin("mkswap"));
                    if !lbl.is_empty() {
                        cmd.args(["-L", lbl]);
                    }
                    cmd.arg(&device).output()
                }
            }
            .map_err(|e| format!("mkfs failed: {e}"))?;
            if out.status.success() {
                let ua = find_bin("udevadm");
                if Path::new(&ua).is_file() {
                    let _ = Command::new(ua).args(["settle", "--timeout=5"]).output();
                }
                Ok(json!({
                    "ok": true,
                    "device": device,
                    "fs_type": fs_type.as_str(),
                    "label": lbl,
                    "output": String::from_utf8_lossy(&out.stdout).trim(),
                }))
            } else {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
                Err(if err.is_empty() { std_o } else { err })
            }
        }
        DiskOp::DeletePartition { device } => {
            let (disk, part_num) = split_partition_device(&device)?;
            check_device_unmounted_and_not_swap(&device)?;
            let parted = find_bin("parted");
            if !Path::new(&parted).is_file() {
                return Err("parted is not installed on this host".into());
            }
            let out = Command::new(&parted)
                .args(["-s", &disk, "rm", &part_num.to_string()])
                .output()
                .map_err(|e| format!("parted rm failed: {e}"))?;
            if out.status.success() {
                let pp = find_bin("partprobe");
                if Path::new(&pp).is_file() {
                    let _ = Command::new(pp).arg(&disk).output();
                }
                let ua = find_bin("udevadm");
                if Path::new(&ua).is_file() {
                    let _ = Command::new(ua).args(["settle", "--timeout=5"]).output();
                }
                Ok(json!({ "ok": true, "disk": disk, "deleted_partition": part_num, "device": device }))
            } else {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let std_o = String::from_utf8_lossy(&out.stdout).trim().to_string();
                Err(if err.is_empty() { std_o } else { err })
            }
        }
        DiskOp::SmartInfo { device } => {
            validate_whole_disk_device(&device)?;
            let smartctl = find_bin("smartctl");
            if Path::new(&smartctl).is_file() {
                if let Some((raw_json, via_sat)) = try_smartctl_json(&smartctl, &device) {
                    return Ok(json!({
                        "ok": true,
                        "backend": "smartctl",
                        "smartctl_installed": true,
                        "via_sat_bridge": via_sat,
                        "device": device,
                        "raw": raw_json,
                    }));
                }
            }
            if device.contains("nvme") {
                let nvme_bin = find_bin("nvme");
                if Path::new(&nvme_bin).is_file() {
                    if let Ok(out) = Command::new(&nvme_bin)
                        .args(["smart-log", &device, "-o", "json"])
                        .output()
                    {
                        if out.status.success() {
                            if let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                                return Ok(json!({
                                    "ok": true,
                                    "backend": "nvme-cli",
                                    "smartctl_installed": Path::new(&smartctl).is_file(),
                                    "device": device,
                                    "nvme_log": parsed,
                                }));
                            }
                        }
                    }
                }
            }
            let basic = read_sysfs_disk_basic(&device);
            Ok(json!({
                "ok": true,
                "backend": "sysfs-basic",
                "smartctl_installed": Path::new(&smartctl).is_file(),
                "install_hint": "sudo apt install smartmontools",
                "device": device,
                "basic": basic,
            }))
        }
        DiskOp::SmartSelfTest { device, kind } => {
            validate_whole_disk_device(&device)?;
            let smartctl = find_bin("smartctl");
            if !Path::new(&smartctl).is_file() {
                return Err("smartmontools (smartctl) is not installed on this host".into());
            }
            let verb = match kind {
                SmartSelfTestKind::Short => "short",
                SmartSelfTestKind::Long => "long",
            };
            let run = |extra_sat: bool| {
                let mut cmd = Command::new(&smartctl);
                if extra_sat {
                    cmd.args(["-d", "sat"]);
                }
                cmd.args(["-t", verb, &device]).output()
            };
            let mut out = run(false).map_err(|e| format!("smartctl failed: {e}"))?;
            let mut combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if !out.status.success()
                && (combined.contains("Unknown USB bridge") || combined.contains("specify device type"))
            {
                out = run(true).map_err(|e| format!("smartctl -d sat failed: {e}"))?;
                combined = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            let started = combined.to_ascii_lowercase().contains("testing has begun")
                || combined.to_ascii_lowercase().contains("self-test")
                || out.status.success();
            if started {
                Ok(json!({
                    "ok": true,
                    "device": device,
                    "kind": kind.as_str(),
                    "output": combined.trim(),
                }))
            } else {
                Err(combined.trim().to_string())
            }
        }
    }
}

#[cfg(unix)]
fn try_smartctl_json(smartctl: &str, device: &str) -> Option<(serde_json::Value, bool)> {
    let fetch = |use_sat: bool| -> Option<serde_json::Value> {
        let mut cmd = Command::new(smartctl);
        cmd.args(["-j", "-a"]);
        if use_sat {
            cmd.args(["-d", "sat"]);
        }
        cmd.arg(device);
        let out = cmd.output().ok()?;
        let parsed = serde_json::from_slice::<serde_json::Value>(&out.stdout).ok()?;
        // smartctl uses bitmask exit codes (errors/prefail still return full JSON).
        let has_data = parsed.get("smart_status").is_some()
            || parsed.get("ata_smart_attributes").is_some()
            || parsed.get("nvme_smart_health_information_log").is_some()
            || parsed.get("model_name").is_some();
        if has_data { Some(parsed) } else { None }
    };
    if let Some(v) = fetch(false) {
        return Some((v, false));
    }
    fetch(true).map(|v| (v, true))
}

#[cfg(unix)]
fn read_sysfs_disk_basic(device: &str) -> serde_json::Value {
    let name = device.strip_prefix("/dev/").unwrap_or(device);
    let dev_dir = PathBuf::from(format!("/sys/block/{name}/device"));
    let read_trim = |p: PathBuf| std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let model = read_trim(dev_dir.join("model"));
    let vendor = read_trim(dev_dir.join("vendor"));
    let firmware = read_trim(dev_dir.join("rev")).or_else(|| read_trim(dev_dir.join("firmware_rev")));
    let rot = read_trim(PathBuf::from(format!("/sys/block/{name}/queue/rotational")))
        .and_then(|s| s.parse::<u8>().ok())
        .map(|v| v != 0);

    let mut temp_c: Option<i64> = None;
    let hwmon_roots = [
        dev_dir.join("hwmon"),
        PathBuf::from(format!("/sys/block/{name}/device/nvme")).join(name),
    ];
    for root in hwmon_roots {
        if let Ok(rd) = std::fs::read_dir(&root) {
            for ent in rd.flatten() {
                if let Some(t) = read_trim(ent.path().join("temp1_input"))
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    if t > 0 && t < 150_000 {
                        temp_c = Some(t / 1000);
                        break;
                    }
                }
            }
        }
        if temp_c.is_some() {
            break;
        }
    }
    json!({
        "model": model,
        "vendor": vendor,
        "firmware": firmware,
        "rotational": rot,
        "temperature_c": temp_c,
    })
}

#[cfg(unix)]
fn count_cron_active_lines(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !(l.contains('=') && !l.contains(' ')))
        .count()
}

#[cfg(unix)]
fn run_cron_list() -> Result<serde_json::Value, String> {
    let mut files = Vec::new();
    let mut entries = Vec::new();

    if let Ok(raw) = std::fs::read_to_string("/etc/crontab") {
        files.push(json!({
            "kind": "system",
            "name": "crontab",
            "label": "/etc/crontab",
            "entry_count": count_cron_active_lines(&raw),
            "size": raw.len(),
        }));
        for line in raw.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') || (line.contains('=') && !line.contains(' ')) {
                continue;
            }
            entries.push(json!({ "source": "/etc/crontab", "kind": "system", "name": "crontab", "entry": line }));
        }
    }

    if let Ok(rd) = std::fs::read_dir("/etc/cron.d") {
        let mut list: Vec<_> = rd.flatten().collect();
        list.sort_by_key(|e| e.file_name());
        for item in list {
            let p = item.path();
            if !std::fs::symlink_metadata(&p).map(|m| m.file_type().is_file()).unwrap_or(false) { continue; }
            let name = item.file_name().to_string_lossy().into_owned();
            if validate_cron_d_name(&name).is_err() { continue; }
            if let Ok(raw) = std::fs::read_to_string(&p) {
                files.push(json!({
                    "kind": "crond",
                    "name": name,
                    "label": format!("/etc/cron.d/{name}"),
                    "entry_count": count_cron_active_lines(&raw),
                    "size": raw.len(),
                }));
                for line in raw.lines().map(str::trim) {
                    if line.is_empty() || line.starts_with('#') || (line.contains('=') && !line.contains(' ')) {
                        continue;
                    }
                    entries.push(json!({ "source": format!("/etc/cron.d/{name}"), "kind": "crond", "name": name, "entry": line }));
                }
            }
        }
    }

    // Enumerate all user crontabs across Debian/Ubuntu and RHEL/Alpine spool dirs.
    let mut users_seen = std::collections::BTreeSet::<String>::new();
    for spool in ["/var/spool/cron/crontabs", "/var/spool/cron"] {
        if let Ok(rd) = std::fs::read_dir(spool) {
            for item in rd.flatten() {
                let p = item.path();
                if std::fs::symlink_metadata(&p).map(|m| m.file_type().is_file()).unwrap_or(false) {
                    let u = item.file_name().to_string_lossy().into_owned();
                    if validate_cron_user(&u).is_ok() {
                        users_seen.insert(u);
                    }
                }
            }
        }
    }
    let crontab_bin = find_bin("crontab");
    for user in users_seen {
        let raw = Command::new(&crontab_bin)
            .args(["-u", &user, "-l"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        files.push(json!({
            "kind": "user",
            "name": user,
            "label": format!("User crontab: {user}"),
            "entry_count": count_cron_active_lines(&raw),
            "size": raw.len(),
        }));
        for line in raw.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') || (line.contains('=') && !line.contains(' ')) {
                continue;
            }
            entries.push(json!({ "source": format!("crontab ({user})"), "kind": "user", "name": user, "entry": line }));
        }
    }

    Ok(json!({ "ok": true, "files": files, "entries": entries }))
}

#[cfg(unix)]
fn verify_cron_user_exists(user: &str) -> Result<(), String> {
    validate_cron_user(user)?;
    let c = std::ffi::CString::new(user).map_err(|_| "invalid user")?;
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    if pw.is_null() {
        return Err(format!("user '{user}' does not exist"));
    }
    Ok(())
}

#[cfg(unix)]
fn run_cron_read(target: CronTarget) -> Result<serde_json::Value, String> {
    match target {
        CronTarget::SystemCrontab => {
            let content = std::fs::read_to_string("/etc/crontab").unwrap_or_default();
            Ok(json!({ "ok": true, "kind": "system", "name": "crontab", "label": "/etc/crontab", "has_user_col": true, "content": content }))
        }
        CronTarget::CronD { name } => {
            validate_cron_d_name(&name)?;
            let path = format!("/etc/cron.d/{name}");
            let content = if Path::new(&path).is_file() {
                let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
                if meta.file_type().is_symlink() {
                    return Err("refusing to read symlink in /etc/cron.d".into());
                }
                std::fs::read_to_string(&path).map_err(|e| e.to_string())?
            } else {
                String::new()
            };
            Ok(json!({ "ok": true, "kind": "crond", "name": name, "label": path, "has_user_col": true, "content": content }))
        }
        CronTarget::UserCrontab { user } => {
            verify_cron_user_exists(&user)?;
            let out = Command::new(find_bin("crontab"))
                .args(["-u", &user, "-l"])
                .output()
                .map_err(|e| format!("crontab exec failed: {e}"))?;
            let content = if out.status.success() {
                String::from_utf8_lossy(&out.stdout).into_owned()
            } else {
                String::new()
            };
            Ok(json!({
                "ok": true,
                "kind": "user",
                "name": user,
                "label": format!("User crontab: {user}"),
                "has_user_col": false,
                "content": content,
            }))
        }
    }
}

#[cfg(unix)]
fn run_cron_write(target: CronTarget, content: &str) -> Result<serde_json::Value, String> {
    if content.len() > 256 * 1024 {
        return Err("crontab exceeds 256 KiB limit".into());
    }
    // POSIX cron silently ignores the last line unless terminated by '\n'.
    let normalized = if content.is_empty() || content.ends_with('\n') {
        content.to_string()
    } else {
        format!("{content}\n")
    };
    match target {
        CronTarget::SystemCrontab => write_cron_file("/etc/crontab", &normalized),
        CronTarget::CronD { name } => {
            validate_cron_d_name(&name)?;
            let path = format!("/etc/cron.d/{name}");
            write_cron_file(&path, &normalized)
        }
        CronTarget::UserCrontab { user } => {
            verify_cron_user_exists(&user)?;
            let bin = find_bin("crontab");
            let mut child = Command::new(&bin)
                .args(["-u", &user, "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("crontab spawn failed: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(normalized.as_bytes()).map_err(|e| format!("crontab write: {e}"))?;
            }
            let out = child.wait_with_output().map_err(|e| format!("crontab wait: {e}"))?;
            if out.status.success() {
                Ok(json!({ "ok": true, "kind": "user", "name": user, "label": format!("User crontab: {user}") }))
            } else {
                Err(format!(
                    "crontab validation failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
            }
        }
    }
}

#[cfg(unix)]
fn write_cron_file(path_str: &str, content: &str) -> Result<serde_json::Value, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let target = Path::new(path_str);
    let existed = target.is_file();
    if existed {
        if std::fs::symlink_metadata(target)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("refusing to overwrite symlink crontab".into());
        }
    }
    let backup_path = format!("{path_str}.bak");
    if existed {
        std::fs::copy(target, &backup_path).map_err(|e| format!("backup failed: {e}"))?;
    }
    let tmp_path = format!("{path_str}.ferrohelm.tmp");
    let _ = std::fs::remove_file(&tmp_path);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp_path)
        .map_err(|e| format!("create tmp failed: {e}"))?;
    f.write_all(content.as_bytes()).map_err(|e| format!("write tmp failed: {e}"))?;
    let _ = f.sync_all();
    drop(f);
    std::fs::rename(&tmp_path, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("rename failed: {e}")
    })?;
    Ok(json!({
        "ok": true,
        "path": path_str,
        "backup": if existed { Some(backup_path) } else { None },
    }))
}

#[cfg(unix)]
fn is_user_fs_mutating(op: &UserFsOp) -> bool {
    matches!(
        op,
        UserFsOp::Write { .. }
            | UserFsOp::UploadChunk { .. }
            | UserFsOp::Mkdir { .. }
            | UserFsOp::Delete { .. }
            | UserFsOp::RestoreBackup { .. }
    )
}

#[cfg(unix)]
fn resolve_non_root_os_user(username: &str) -> Result<(u32, u32, Vec<libc::gid_t>), String> {
    validate_os_user(username)?;
    let c_name = std::ffi::CString::new(username).map_err(|_| "invalid os_user")?;
    unsafe {
        let pw = libc::getpwnam(c_name.as_ptr());
        if pw.is_null() {
            return Err(format!("local user '{username}' does not exist"));
        }
        let uid = (*pw).pw_uid;
        let gid = (*pw).pw_gid;
        if uid < 1000 || uid >= 65534 || gid == 0 {
            return Err(format!("refusing to link privileged/system user '{username}' (uid={uid}, gid={gid})"));
        }
        let mut ngroups: libc::c_int = 32;
        let mut groups = vec![0 as libc::gid_t; ngroups as usize];
        let rc = libc::getgrouplist(c_name.as_ptr(), gid, groups.as_mut_ptr(), &mut ngroups);
        if rc < 0 && ngroups > 32 && ngroups <= 256 {
            groups.resize(ngroups as usize, 0);
            let _ = libc::getgrouplist(c_name.as_ptr(), gid, groups.as_mut_ptr(), &mut ngroups);
        }
        let count = ngroups.max(0).min(groups.len() as libc::c_int) as usize;
        groups.truncate(count);
        groups.retain(|&g| g != 0);
        if !groups.contains(&gid) {
            groups.push(gid);
        }
        Ok((uid, gid, groups))
    }
}

#[cfg(unix)]
fn run_user_fs(os_user: &str, writable: bool, action: UserFsOp) -> Result<serde_json::Value, String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;

    if is_user_fs_mutating(&action) && !writable {
        return Err(format!("file access for linked user '{os_user}' is set to read-only"));
    }
    let (uid, gid, supp_groups) = resolve_non_root_os_user(os_user)?;
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let payload = serde_json::to_vec(&action).map_err(|e| e.to_string())?;

    let mut cmd = Command::new(exe);
    cmd.arg("--user-fs-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Permanently drop real/effective/saved UID, GID, and supplementary groups before exec.
    let euid = unsafe { libc::geteuid() };
    if euid == 0 {
        cmd.uid(uid).gid(gid);
        let gids = supp_groups;
        unsafe {
            cmd.pre_exec(move || {
                if libc::setgroups(gids.len(), gids.as_ptr()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    } else if euid != uid {
        return Err("ferrohelm-helper must run as root to impersonate a linked OS user".into());
    }

    let mut child = cmd.spawn().map_err(|e| format!("spawn user-fs worker failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&payload).map_err(|e| format!("worker write failed: {e}"))?;
    }
    let mut out_buf = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(4 * 1024 * 1024)
            .read_to_end(&mut out_buf)
            .map_err(|e| format!("worker read failed: {e}"))?;
    }
    let mut err_buf = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr.take(4096).read_to_end(&mut err_buf);
    }
    let status = child.wait().map_err(|e| format!("worker wait failed: {e}"))?;
    if !status.success() {
        let msg = String::from_utf8_lossy(&err_buf).trim().to_string();
        return Err(if msg.is_empty() {
            format!("user-fs worker exited with {status}")
        } else {
            msg
        });
    }
    serde_json::from_slice(&out_buf).map_err(|e| format!("invalid worker response: {e}"))
}

#[cfg(unix)]
fn simple_diff_lines(old_text: &str, new_text: &str) -> Vec<serde_json::Value> {
    let old_l: Vec<&str> = old_text.lines().collect();
    let new_l: Vec<&str> = new_text.lines().collect();
    let max_len = old_l.len().max(new_l.len()).min(400);
    let mut out = Vec::new();
    for i in 0..max_len {
        match (old_l.get(i), new_l.get(i)) {
            (Some(o), Some(n)) if o == n => out.push(json!({ "op": "eq", "line": i + 1, "text": o })),
            (o, n) => {
                if let Some(ov) = o { out.push(json!({ "op": "del", "line": i + 1, "text": ov })); }
                if let Some(nv) = n { out.push(json!({ "op": "add", "line": i + 1, "text": nv })); }
            }
        }
    }
    out
}

#[cfg(unix)]
fn exec_user_fs_op(action: UserFsOp) -> Result<serde_json::Value, String> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::UNIX_EPOCH;

    match action {
        UserFsOp::List { path } => {
            validate_user_fs_path(&path)?;
            let dir = Path::new(&path);
            let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read directory: {e}"))?;
            let mut entries = Vec::new();
            for item in rd.flatten().take(1000) {
                let Ok(meta) = item.metadata() else { continue };
                let modified_unix_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                entries.push(json!({
                    "name": item.file_name().to_string_lossy(),
                    "path": item.path().to_string_lossy(),
                    "is_dir": meta.is_dir(),
                    "size": meta.len(),
                    "modified_unix_ms": modified_unix_ms,
                }));
            }
            entries.sort_by(|a, b| {
                let ad = a["is_dir"].as_bool().unwrap_or(false);
                let bd = b["is_dir"].as_bool().unwrap_or(false);
                bd.cmp(&ad).then_with(|| {
                    a["name"].as_str().unwrap_or("").to_lowercase()
                        .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
                })
            });
            let parent = if path != "/" {
                dir.parent().map(|p| p.to_string_lossy().into_owned())
            } else {
                None
            };
            Ok(json!({ "path": path, "parent": parent, "entries": entries }))
        }
        UserFsOp::ReadChunk { path, offset, len } => {
            validate_user_fs_path(&path)?;
            let want = (len as usize).clamp(1, USER_FS_CHUNK_BYTES);
            let mut f = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path)
                .map_err(|e| format!("cannot open file: {e}"))?;
            let meta = f.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() {
                return Err("path is not a regular file".into());
            }
            let total_size = meta.len();
            f.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; want];
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            buf.truncate(n);
            let eof = offset.saturating_add(n as u64) >= total_size || n == 0;
            Ok(json!({
                "total_size": total_size,
                "offset": offset,
                "data_b64": b64_encode(&buf),
                "eof": eof,
            }))
        }
        UserFsOp::Write { path, content_b64, backup } => {
            validate_user_fs_path(&path)?;
            let bytes = b64_decode(&content_b64).map_err(str::to_string)?;
            if bytes.len() > 4 * 1024 * 1024 {
                return Err("content exceeds 4 MiB editor limit".into());
            }
            let target = Path::new(&path);
            let mut bak_out: Option<String> = None;
            if backup && target.is_file() {
                let is_link = std::fs::symlink_metadata(target)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(true);
                if is_link {
                    return Err("refusing to write through a symlink".into());
                }
                let bak = target.with_file_name(format!(
                    "{}.bak",
                    target.file_name().unwrap_or_default().to_string_lossy()
                ));
                let bak_safe = std::fs::symlink_metadata(&bak)
                    .map(|m| !m.file_type().is_symlink())
                    .unwrap_or(true);
                if bak_safe && std::fs::copy(target, &bak).is_ok() {
                    bak_out = Some(bak.to_string_lossy().into_owned());
                }
            }
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o644)
                .custom_flags(libc::O_NOFOLLOW)
                .open(target)
                .map_err(|e| format!("write failed: {e}"))?;
            f.write_all(&bytes).map_err(|e| format!("write failed: {e}"))?;
            let _ = f.sync_all();
            Ok(json!({ "ok": true, "backup": bak_out }))
        }
        UserFsOp::UploadChunk { path, offset, data_b64 } => {
            validate_user_fs_path(&path)?;
            let bytes = b64_decode(&data_b64).map_err(str::to_string)?;
            if bytes.len() > USER_FS_CHUNK_BYTES {
                return Err("upload chunk exceeds 512 KiB".into());
            }
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).mode(0o644).custom_flags(libc::O_NOFOLLOW);
            if offset == 0 {
                opts.truncate(true);
            }
            let mut f = opts.open(&path).map_err(|e| format!("upload failed: {e}"))?;
            if offset > 0 {
                f.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
            }
            f.write_all(&bytes).map_err(|e| format!("upload write failed: {e}"))?;
            Ok(json!({ "ok": true, "written": bytes.len() }))
        }
        UserFsOp::Mkdir { parent, name } => {
            validate_user_fs_path(&parent)?;
            if name.is_empty() || name.len() > 255 || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
                return Err("invalid folder name".into());
            }
            let dest = Path::new(&parent).join(&name);
            std::fs::create_dir(&dest).map_err(|e| format!("mkdir failed: {e}"))?;
            Ok(json!({ "ok": true, "path": dest.to_string_lossy() }))
        }
        UserFsOp::Delete { path } => {
            validate_user_fs_path(&path)?;
            if path == "/" {
                return Err("refusing to delete root '/'".into());
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("delete failed: {e}"))?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                std::fs::remove_dir_all(&path).map_err(|e| format!("delete failed: {e}"))?;
            } else {
                std::fs::remove_file(&path).map_err(|e| format!("delete failed: {e}"))?;
            }
            Ok(json!({ "ok": true }))
        }
        UserFsOp::DiffBackup { path } => {
            validate_user_fs_path(&path)?;
            let target = Path::new(&path);
            let bak = target.with_file_name(format!(
                "{}.bak",
                target.file_name().unwrap_or_default().to_string_lossy()
            ));
            let cur = std::fs::read_to_string(target).map_err(|_| "file is not readable UTF-8 text".to_string())?;
            let old = std::fs::read_to_string(&bak).map_err(|_| "no .bak snapshot found for this file".to_string())?;
            let lines = simple_diff_lines(&old, &cur);
            let changed = lines.iter().filter(|r| r["op"] != "eq").count();
            Ok(json!({
                "path": path,
                "backup": bak.to_string_lossy(),
                "changed_lines": changed,
                "lines": lines,
            }))
        }
        UserFsOp::RestoreBackup { path } => {
            validate_user_fs_path(&path)?;
            let target = Path::new(&path);
            let bak = target.with_file_name(format!(
                "{}.bak",
                target.file_name().unwrap_or_default().to_string_lossy()
            ));
            let bak_meta = std::fs::symlink_metadata(&bak).map_err(|_| "no .bak snapshot found".to_string())?;
            if bak_meta.file_type().is_symlink() || !bak_meta.is_file() {
                return Err("backup path is not a regular file".into());
            }
            let bytes = std::fs::read(&bak).map_err(|e| format!("read backup failed: {e}"))?;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o644)
                .custom_flags(libc::O_NOFOLLOW)
                .open(target)
                .map_err(|e| format!("restore failed: {e}"))?;
            f.write_all(&bytes).map_err(|e| format!("restore failed: {e}"))?;
            let _ = f.sync_all();
            Ok(json!({ "ok": true, "path": path }))
        }
    }
}

#[cfg(unix)]
fn run_user_fs_worker_stdin() -> ! {
    use std::io::Read;
    let uid = unsafe { libc::getuid() };
    let euid = unsafe { libc::geteuid() };
    if uid < 1000 || euid < 1000 {
        eprintln!("refusing to run user-fs worker with privileged uid={uid} euid={euid}");
        std::process::exit(1);
    }
    unsafe {
        libc::umask(0o022);
    }
    let mut input = Vec::new();
    if std::io::stdin().take(4 * 1024 * 1024).read_to_end(&mut input).is_err() {
        eprintln!("failed reading worker request");
        std::process::exit(1);
    }
    let action: UserFsOp = match serde_json::from_slice(&input) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("invalid worker request: {e}");
            std::process::exit(1);
        }
    };
    match exec_user_fs_op(action) {
        Ok(val) => {
            let _ = serde_json::to_writer(std::io::stdout().lock(), &val);
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

#[cfg(unix)]
fn parse_hex_addr_port(token: &str, ipv6: bool) -> (String, u16) {
    let Some((ip_hex, port_hex)) = token.split_once(':') else {
        return (token.into(), 0);
    };
    let port = u16::from_str_radix(port_hex, 16).unwrap_or(0);
    if !ipv6 && ip_hex.len() == 8 {
        if let Ok(v) = u32::from_str_radix(ip_hex, 16) {
            let b = v.to_le_bytes();
            return (format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]), port);
        }
    } else if ipv6 && ip_hex.len() == 32 {
        if ip_hex == "00000000000000000000000000000000" {
            return ("::".into(), port);
        }
        if ip_hex == "00000000000000000000000001000000" {
            return ("::1".into(), port);
        }
        return (format!("[v6:{}]", &ip_hex[..8]), port);
    }
    (ip_hex.into(), port)
}

#[cfg(unix)]
fn helper_lookup_user(pid: u32) -> String {
    let Ok(raw) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
        return String::new();
    };
    let uid = raw
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|s| s.parse::<u32>().ok());
    let Some(id) = uid else { return String::new(); };
    unsafe {
        let pw = libc::getpwuid(id);
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            return std::ffi::CStr::from_ptr((*pw).pw_name)
                .to_string_lossy()
                .into_owned();
        }
    }
    format!("uid:{id}")
}

#[cfg(unix)]
fn helper_read_unit(pid: u32) -> String {
    let Ok(raw) = std::fs::read_to_string(format!("/proc/{pid}/cgroup")) else {
        return String::new();
    };
    for line in raw.lines() {
        let path = line.split(':').nth(2).unwrap_or("");
        for seg in path.split('/').rev() {
            if seg.ends_with(".service") || seg.ends_with(".scope") || seg.ends_with(".socket") {
                return seg.to_string();
            }
        }
    }
    String::new()
}

#[cfg(unix)]
fn load_socket_activations() -> Vec<(u16, String, String)> {
    // Returns (port, socket_unit, activates_service) from `systemctl list-sockets --output=json`.
    let out = match Command::new(find_bin("systemctl"))
        .args(["list-sockets", "--all", "--no-pager", "--output=json"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    let Ok(arr) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return Vec::new();
    };
    let Some(items) = arr.as_array() else {
        return Vec::new();
    };
    let mut res = Vec::new();
    for item in items {
        let listen = item.get("listen").and_then(|v| v.as_str()).unwrap_or("");
        let sock_unit = item.get("unit").and_then(|v| v.as_str()).unwrap_or("");
        let activates = item.get("activates").and_then(|v| v.as_str()).unwrap_or("");
        if sock_unit.is_empty() || activates.is_empty() {
            continue;
        }
        if let Some((_, p_str)) = listen.rsplit_once(':') {
            let clean = p_str.trim_end_matches(']').split_whitespace().next().unwrap_or("");
            if let Ok(p_num) = clean.parse::<u16>() {
                res.push((p_num, sock_unit.to_string(), activates.to_string()));
            }
        }
    }
    res
}

#[cfg(unix)]
fn run_port_owners(port: u16, end_port: Option<u16>, proto: FirewallProto) -> Result<serde_json::Value, String> {
    if port == 0 {
        return Err("port must be 1..=65535".into());
    }
    let end = end_port.unwrap_or(port);
    if end < port {
        return Err("end_port must be >= port".into());
    }

    let mut targets: Vec<(&str, &str, bool, &str)> = Vec::new();
    if matches!(proto, FirewallProto::Tcp | FirewallProto::Any) {
        targets.push(("tcp", "/proc/net/tcp", false, "0A"));
        targets.push(("tcp6", "/proc/net/tcp6", true, "0A"));
    }
    if matches!(proto, FirewallProto::Udp | FirewallProto::Any) {
        targets.push(("udp", "/proc/net/udp", false, "07"));
        targets.push(("udp6", "/proc/net/udp6", true, "07"));
    }

    // Collect matching socket inodes first so we only inspect PIDs holding relevant ports.
    let mut sockets: Vec<(String, String, u16, String)> = Vec::new();
    let mut want_inodes = std::collections::HashSet::<String>::new();
    for (p_label, path, is_v6, state) in targets {
        let Ok(raw) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 || cols[3] != state {
                continue;
            }
            let (addr, p_num) = parse_hex_addr_port(cols[1], is_v6);
            if p_num >= port && p_num <= end {
                want_inodes.insert(cols[9].to_string());
                sockets.push((p_label.to_string(), addr, p_num, cols[9].to_string()));
            }
        }
    }

    let mut inode_map: std::collections::HashMap<String, (u32, String, String, String, String)> =
        std::collections::HashMap::new();
    if !want_inodes.is_empty() {
        if let Ok(procs) = std::fs::read_dir("/proc") {
            for ent in procs.flatten() {
                let Ok(pid) = ent.file_name().to_string_lossy().parse::<u32>() else {
                    continue;
                };
                let Ok(fds) = std::fs::read_dir(ent.path().join("fd")) else {
                    continue;
                };
                for fd in fds.flatten() {
                    if let Ok(link) = std::fs::read_link(fd.path()) {
                        let s = link.to_string_lossy();
                        if let Some(ino) = s.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']')) {
                            if want_inodes.contains(ino) && !inode_map.contains_key(ino) {
                                let name = std::fs::read_to_string(ent.path().join("comm"))
                                    .map(|c| c.trim().to_string())
                                    .unwrap_or_default();
                                let cmd = std::fs::read(ent.path().join("cmdline"))
                                    .ok()
                                    .map(|b| {
                                        b.split(|&c| c == 0)
                                            .filter(|seg| !seg.is_empty())
                                            .map(|seg| String::from_utf8_lossy(seg).into_owned())
                                            .collect::<Vec<_>>()
                                            .join(" ")
                                            .chars()
                                            .take(240)
                                            .collect::<String>()
                                    })
                                    .unwrap_or_default();
                                let user = helper_lookup_user(pid);
                                let unit = helper_read_unit(pid);
                                inode_map.insert(ino.to_string(), (pid, name, user, unit, cmd));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut owners = Vec::new();
    let mut seen = std::collections::HashSet::<(String, u16, Option<u32>)>::new();
    let socket_units = if sockets
        .iter()
        .any(|(_, _, _, ino)| inode_map.get(ino).map(|x| x.0 == 1).unwrap_or(false))
    {
        load_socket_activations()
    } else {
        Vec::new()
    };
    for (p_label, addr, p_num, ino) in sockets {
        let info = inode_map.get(&ino);
        let pid = info.map(|x| x.0);
        if !seen.insert((p_label.clone(), p_num, pid)) {
            continue;
        }
        let raw_unit = info.map(|x| x.3.as_str()).unwrap_or("");
        let (systemd_unit, socket_unit) = if pid == Some(1) {
            if let Some((_, sock_u, svc_u)) = socket_units.iter().find(|(p, _, _)| *p == p_num) {
                (svc_u.as_str(), Some(sock_u.as_str()))
            } else {
                (raw_unit, None)
            }
        } else {
            (raw_unit, None)
        };
        owners.push(json!({
            "proto": p_label,
            "addr": addr,
            "port": p_num,
            "pid": pid,
            "process": info.map(|x| x.1.as_str()).unwrap_or(""),
            "user": info.map(|x| x.2.as_str()).unwrap_or(""),
            "systemd_unit": systemd_unit,
            "socket_unit": socket_unit,
            "cmdline": info.map(|x| x.4.as_str()).unwrap_or(""),
        }));
    }
    owners.sort_by_key(|v| v["port"].as_u64().unwrap_or(0));
    Ok(json!({ "ok": true, "port": port, "end_port": end, "owners": owners }))
}

#[cfg(unix)]
fn run_unit_read(unit: &str) -> Result<serde_json::Value, String> {
    validate_editable_unit_name(unit)?;
    let out = Command::new(find_bin("systemctl"))
        .args(["show", "--property=FragmentPath", "--value", unit])
        .output()
        .map_err(|e| format!("systemctl show failed: {e}"))?;
    let fragment_path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let dropin_path = format!("/etc/systemd/system/{unit}.d/override.conf");

    let content = if !fragment_path.is_empty() && Path::new(&fragment_path).is_file() {
        let meta = std::fs::symlink_metadata(&fragment_path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_CONFIG_BYTES as u64 {
            return Err("unit file exceeds 1 MiB limit".into());
        }
        std::fs::read_to_string(&fragment_path).map_err(|e| format!("read unit failed: {e}"))?
    } else {
        String::new()
    };
    let dropin_content = if Path::new(&dropin_path).is_file() {
        std::fs::read_to_string(&dropin_path).unwrap_or_default()
    } else {
        String::new()
    };
    let editable_direct = fragment_path.starts_with("/etc/systemd/system/");
    Ok(json!({
        "ok": true,
        "unit": unit,
        "fragment_path": fragment_path,
        "editable_direct": editable_direct,
        "dropin_path": dropin_path,
        "content": content,
        "dropin_content": dropin_content,
    }))
}

#[cfg(unix)]
fn run_unit_write(unit: &str, content: &str, as_dropin: bool) -> Result<serde_json::Value, String> {
    validate_editable_unit_name(unit)?;
    if content.len() > MAX_CONFIG_BYTES {
        return Err("unit content exceeds 1 MiB limit".into());
    }
    let target_str = if as_dropin {
        format!("/etc/systemd/system/{unit}.d/override.conf")
    } else {
        let out = Command::new(find_bin("systemctl"))
            .args(["show", "--property=FragmentPath", "--value", unit])
            .output()
            .map_err(|e| format!("systemctl show failed: {e}"))?;
        let fp = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !fp.starts_with("/etc/systemd/system/") {
            return Err("vendor unit files under /lib or /usr/lib must be edited as a drop-in override".into());
        }
        fp
    };
    let target = Path::new(&target_str);
    if target.exists() {
        if std::fs::symlink_metadata(target)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("refusing to overwrite symlink unit file".into());
        }
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }

    let existed = target.is_file();
    let backup_path = format!("{target_str}.bak");
    if existed {
        std::fs::copy(target, &backup_path).map_err(|e| format!("backup failed: {e}"))?;
    }
    let tmp_path = format!("{target_str}.ferrohelm.tmp");
    let _ = std::fs::remove_file(&tmp_path);
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp_path)
            .map_err(|e| format!("create tmp failed: {e}"))?;
        f.write_all(content.as_bytes()).map_err(|e| format!("write tmp failed: {e}"))?;
        let _ = f.sync_all();
    }
    std::fs::rename(&tmp_path, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("atomic rename failed: {e}")
    })?;

    // Validate with systemd-analyze verify before reloading daemon.
    let mut verify_output = String::new();
    let sa = find_bin("systemd-analyze");
    if Path::new(&sa).is_file() {
        let verify_arg = if as_dropin { unit } else { &target_str };
        // Reload first only after checking dropin/unit syntax; for drop-ins reload so verify sees it.
        if as_dropin {
            let _ = Command::new(find_bin("systemctl")).arg("daemon-reload").output();
        }
        if let Ok(vout) = Command::new(&sa).args(["verify", verify_arg]).output() {
            let msg = format!(
                "{}{}",
                String::from_utf8_lossy(&vout.stdout),
                String::from_utf8_lossy(&vout.stderr)
            )
            .trim()
            .to_string();
            // Roll back if systemd-analyze reports an actual syntax/assignment error inside our file.
            let bad = msg.lines().any(|l| {
                (l.contains(&target_str) || l.contains(unit))
                    && (l.contains("Failed to parse")
                        || l.contains("Unknown key")
                        || l.contains("Invalid")
                        || l.contains("Missing"))
            });
            if bad {
                if existed {
                    let _ = std::fs::rename(&backup_path, target);
                } else {
                    let _ = std::fs::remove_file(target);
                }
                let _ = Command::new(find_bin("systemctl")).arg("daemon-reload").output();
                return Err(format!("systemd-analyze verify failed (rolled back): {msg}"));
            }
            verify_output = msg;
        }
    }

    let reload = Command::new(find_bin("systemctl"))
        .arg("daemon-reload")
        .output()
        .map_err(|e| format!("systemctl daemon-reload failed: {e}"))?;
    if !reload.status.success() {
        if existed {
            let _ = std::fs::rename(&backup_path, target);
        } else {
            let _ = std::fs::remove_file(target);
        }
        let _ = Command::new(find_bin("systemctl")).arg("daemon-reload").output();
        return Err(format!(
            "daemon-reload failed (rolled back): {}",
            String::from_utf8_lossy(&reload.stderr).trim()
        ));
    }

    Ok(json!({
        "ok": true,
        "unit": unit,
        "path": target_str,
        "backup": if existed { Some(backup_path) } else { None },
        "verify_output": verify_output,
    }))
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
            if job_busy || gpio_has_held_lines() {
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
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("--user-fs-worker") {
        run_user_fs_worker_stdin();
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_parted_free_machine_output() {
        let sample = "\
BYT;
/dev/sda:240057409536B:scsi:512:512:gpt:ATA KINGSTON SA400:;
1:1048576B:537919487B:536870912B:fat32:EFI:boot, esp;
1:537919488B:2000000000B:1462080512B:free;
2:2000000001B:49520571392B:47520571392B:ext4:root:;
";
        let out = parse_parted_free_output(sample);
        assert_eq!(out["pttype"], "gpt");
        assert_eq!(out["size_bytes"], 240057409536u64);
        assert_eq!(out["model"], "ATA KINGSTON SA400");
        let segs = out["segments"].as_array().unwrap();
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0]["kind"], "part");
        assert_eq!(segs[0]["number"], 1);
        assert_eq!(segs[0]["fs"], "fat32");
        assert_eq!(segs[0]["flags"], json!(["boot", "esp"]));
        assert_eq!(segs[1]["kind"], "free");
        assert_eq!(segs[1]["size_bytes"], 1462080512u64);
        assert_eq!(segs[2]["kind"], "part");
        assert_eq!(segs[2]["number"], 2);
    }

    #[test]
    fn parses_mounts_swaps_and_removes_fstab_entries() {
        let mounts = "/dev/sda3 /media/user/ExTra\\040Storage ntfs3 rw 0 0\n/dev/sda4 / ext4 rw 0 0\n";
        let parsed = parse_proc_mounts(mounts);
        assert_eq!(parsed[0], ("/dev/sda3".into(), "/media/user/ExTra Storage".into()));
        assert_eq!(parsed[1], ("/dev/sda4".into(), "/".into()));

        let swaps = "Filename\tType\tSize\n/dev/sda2\tpartition\t4194300\n";
        assert_eq!(parse_proc_swaps(swaps), vec!["/dev/sda2"]);

        let fstab = "# comment\nUUID=AAA / ext4 defaults 0 1\nUUID=BBB /mnt/data ext4 defaults,nofail 0 2\n";
        let (updated, removed) = remove_fstab_matching_lines(fstab, "BBB");
        assert_eq!(removed, 1);
        assert!(updated.contains("UUID=AAA"));
        assert!(!updated.contains("UUID=BBB"));
    }

    #[test]
    fn parses_i2cdetect_grid_and_checks_gpio_abi_sizes() {
        let grid = "\
     0  1  2  3  4  5  6  7  8  9  a  b  c  d  e  f
00:                         -- -- -- -- -- -- -- --
30: -- -- -- -- -- -- -- -- -- -- -- -- 3c -- -- --
40: -- -- -- -- -- -- -- -- UU -- -- -- -- -- -- --
70: -- -- -- -- -- -- 76 --
";
        let devs = parse_i2cdetect_output(grid);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0]["addr"], "0x3c");
        assert!(devs[0]["hint"].as_str().unwrap().contains("OLED"));
        assert_eq!(devs[1]["addr"], "0x76");
        assert!(devs[1]["hint"].as_str().unwrap().contains("BME280"));

        #[cfg(target_os = "linux")]
        {
            assert_eq!(std::mem::size_of::<gpio_uapi::GpioChipInfo>(), 68);
            assert_eq!(std::mem::size_of::<gpio_uapi::GpioLineInfo>(), 72);
            assert_eq!(std::mem::size_of::<gpio_uapi::GpioHandleRequest>(), 364);
            assert_eq!(std::mem::size_of::<gpio_uapi::GpioHandleData>(), 64);
            assert_eq!(std::mem::size_of::<gpio_uapi::GpioEventRequest>(), 48);
            assert_eq!(std::mem::size_of::<gpio_uapi::GpioEventData>(), 16);
        }
    }
}
