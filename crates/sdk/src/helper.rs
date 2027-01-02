//! Typed allowlist contract for the Linux privileged helper daemon (`ferrohelm-helper`).
//!
//! `ferrohelm-core` runs unprivileged and sends strictly typed [`HelperOp`] messages
//! over a mode-`0600` Unix Domain Socket. Arbitrary shell execution is intentionally
//! absent from this protocol.

use serde::{Deserialize, Serialize};

/// Default Unix Domain Socket path for `ferrohelm-helper`.
pub const DEFAULT_HELPER_SOCKET: &str = "/run/ferrohelm/helper.sock";

/// Maximum file size accepted by [`HelperOp::ConfigWrite`] (1 MiB).
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// Allowlisted `systemd` unit operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

impl ServiceAction {
    pub fn as_systemctl_verb(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Reload => "reload",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }
}

/// Optional pre-commit syntax validator executed after atomic config writes.
/// On validation failure, `ferrohelm-helper` rolls back from the `.bak` snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigValidator {
    NginxTest,
    FerronValidate,
    CaddyValidate,
    ApacheTest,
    SambaTestparm,
    NamedCheckConf,
    UnboundCheckConf,
    PostfixCheck,
    DoveconfCheck,
    QuadletDryRun,
}

/// Allowlisted Postfix queue actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailQueueVerb {
    Flush,
    Hold,
    Release,
    Delete,
}

/// Allowlisted KVM/libvirt VM lifecycle actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VmVerb {
    Start,
    Shutdown,
    Reboot,
    Pause,
    Resume,
}

/// Allowlisted host power actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerVerb {
    Reboot,
    Poweroff,
}

/// Firewall protocol selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallProto {
    Any,
    Tcp,
    Udp,
}

/// Firewall rule action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallRuleAction {
    Allow,
    Deny,
    Reject,
    Limit,
}

/// Firewall default policy direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallDirection {
    Incoming,
    Outgoing,
}

/// Allowlisted `ufw` firewall management operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum FirewallOp {
    Status,
    Enable,
    Disable,
    SetDefault {
        direction: FirewallDirection,
        action: FirewallRuleAction,
    },
    AddRule {
        port: String,
        proto: FirewallProto,
        action: FirewallRuleAction,
        #[serde(default)]
        from: Option<String>,
        #[serde(default)]
        comment: Option<String>,
    },
    DeleteRule {
        rule_num: u32,
    },
}

/// Async package manager job selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PackageJobKind {
    Update,
    Upgrade {
        #[serde(default)]
        packages: Vec<String>,
    },
}

/// Maximum file chunk size returned by [`UserFsOp::ReadChunk`] / accepted by [`UserFsOp::UploadChunk`].
pub const USER_FS_CHUNK_BYTES: usize = 512 * 1024;

/// Allowlisted operations executed strictly dropped to a linked non-root OS user (`uid >= 1000`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum UserFsOp {
    List { path: String },
    ReadChunk { path: String, offset: u64, len: u32 },
    Write { path: String, content_b64: String, #[serde(default)] backup: bool },
    UploadChunk { path: String, offset: u64, data_b64: String },
    Mkdir { parent: String, name: String },
    Delete { path: String },
    DiffBackup { path: String },
    RestoreBackup { path: String },
}

/// Allowlisted crontab target managed via `ferrohelm-helper`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CronTarget {
    SystemCrontab,
    CronD { name: String },
    UserCrontab { user: String },
}

/// Validates a filename inside `/etc/cron.d/` (rejects dots, slashes, leading `-`).
pub fn validate_cron_d_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 64 {
        return Err("cron.d name must be 1-64 characters");
    }
    if name.starts_with('.') || name.starts_with('-') || name.contains("..") {
        return Err("cron.d name cannot start with '.' or '-' or contain '..'");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("cron.d name may only contain letters, digits, '_' and '-'");
    }
    Ok(())
}

/// Validates a username for per-user crontab inspection/editing (strict POSIX syntax).
pub fn validate_cron_user(user: &str) -> Result<(), &'static str> {
    if user.is_empty() || user.len() > 32 {
        return Err("cron user must be 1-32 characters");
    }
    let bytes = user.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err("cron user must start with an ASCII letter or '_'");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("cron user contains disallowed characters");
    }
    Ok(())
}

/// Filesystem choices allowed when formatting a partition through `ferrohelm-helper`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskFsType {
    Ext4,
    Btrfs,
    Xfs,
    Exfat,
    Vfat,
    Swap,
}

impl DiskFsType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ext4 => "ext4",
            Self::Btrfs => "btrfs",
            Self::Xfs => "xfs",
            Self::Exfat => "exfat",
            Self::Vfat => "vfat",
            Self::Swap => "swap",
        }
    }

    pub fn parted_fs_type(self) -> &'static str {
        match self {
            Self::Ext4 => "ext4",
            Self::Btrfs => "btrfs",
            Self::Xfs => "xfs",
            Self::Exfat | Self::Vfat => "fat32",
            Self::Swap => "linux-swap",
        }
    }
}

/// Non-destructive SMART self-test duration selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmartSelfTestKind {
    Short,
    Long,
}

impl SmartSelfTestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Long => "long",
        }
    }
}

/// Typed, allowlisted Linux GPIO / PWM / I2C hardware operations (zero raw shell).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GpioOp {
    ListChips,
    ReadLine {
        chip: String,
        offset: u32,
    },
    SetOutput {
        chip: String,
        offset: u32,
        value: u8,
        #[serde(default)]
        active_low: bool,
    },
    PulseOutput {
        chip: String,
        offset: u32,
        value: u8,
        duration_ms: u32,
        #[serde(default)]
        active_low: bool,
    },
    ReleaseLine {
        chip: String,
        offset: u32,
    },
    ListHeld,
    ReleaseAll,
    ListPwm,
    SetPwm {
        chip: u32,
        channel: u32,
        enabled: bool,
        freq_hz: u32,
        duty_pct: u8,
    },
    PollEdge {
        chip: String,
        offset: u32,
        timeout_ms: u32,
    },
    ScanI2c,
    ReadThermals,
}

/// Typed, allowlisted GParted-style disk & partition operations (zero raw shell).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DiskOp {
    ProbeFreeSpace {
        device: String,
    },
    Mount {
        device: String,
        target: String,
    },
    Unmount {
        target: String,
    },
    FstabAdd {
        uuid: String,
        target: String,
        fs_type: String,
        #[serde(default)]
        options: Option<String>,
    },
    FstabRemove {
        uuid_or_target: String,
    },
    SetLabel {
        device: String,
        fs_type: String,
        label: String,
    },
    CreatePartition {
        disk: String,
        start_bytes: u64,
        end_bytes: u64,
        #[serde(default)]
        fs_type: Option<DiskFsType>,
    },
    FormatPartition {
        device: String,
        fs_type: DiskFsType,
        #[serde(default)]
        label: Option<String>,
    },
    DeletePartition {
        device: String,
    },
    SmartInfo {
        device: String,
    },
    SmartSelfTest {
        device: String,
        kind: SmartSelfTestKind,
    },
}

/// Explicit allowlisted operations executable by `ferrohelm-helper`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HelperOp {
    Ping,
    SystemdAction {
        unit: String,
        action: ServiceAction,
    },
    SystemdStatus {
        unit: String,
    },
    ConfigRead {
        path: String,
    },
    ConfigWrite {
        path: String,
        content: String,
        #[serde(default)]
        validator: Option<ConfigValidator>,
    },
    FirewallList,
    FirewallAction {
        action: FirewallOp,
    },
    MailQueueAction {
        queue_id: String,
        action: MailQueueVerb,
    },
    SetCpuGovernor {
        policy: String,
    },
    SysctlSet {
        key: String,
        value: String,
    },
    VmAction {
        name: String,
        action: VmVerb,
    },
    PowerAction {
        action: PowerVerb,
    },
    PackageUpdate,
    PackageUpgrade {
        #[serde(default)]
        packages: Vec<String>,
    },
    PackageJobStart {
        job: PackageJobKind,
    },
    PackageJobStatus {
        #[serde(default)]
        job_id: Option<String>,
    },
    ProcessSignal {
        pid: u32,
        #[serde(default)]
        force: bool,
    },
    PortOwners {
        port: u16,
        #[serde(default)]
        end_port: Option<u16>,
        proto: FirewallProto,
    },
    UnitRead {
        unit: String,
    },
    UnitWrite {
        unit: String,
        content: String,
        #[serde(default)]
        as_dropin: bool,
    },
    UserFs {
        os_user: String,
        #[serde(default)]
        writable: bool,
        action: UserFsOp,
    },
    CronList,
    CronRead {
        target: CronTarget,
    },
    CronWrite {
        target: CronTarget,
        content: String,
    },
    SelfUpdate {
        tag: String,
    },
    DiskOp {
        action: DiskOp,
    },
    GpioOp {
        action: GpioOp,
    },
}

/// Validates a Linux GPIO character device name (strictly `gpiochip0`..`gpiochip31`).
pub fn validate_gpio_chip(chip: &str) -> Result<u32, &'static str> {
    let Some(rest) = chip.strip_prefix("gpiochip") else {
        return Err("gpio chip must match 'gpiochip<N>'");
    };
    if rest.is_empty() || rest.len() > 3 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return Err("gpio chip number must be digits only");
    }
    let num: u32 = rest.parse().map_err(|_| "invalid gpio chip number")?;
    if num > 31 {
        return Err("gpio chip index out of range (0-31)");
    }
    Ok(num)
}

/// Validates a GPIO line offset inside a chip (`0..=511`).
pub fn validate_gpio_offset(offset: u32) -> Result<(), &'static str> {
    if offset > 511 {
        return Err("gpio line offset out of range (0-511)");
    }
    Ok(())
}

/// Validates a GPIO logic level (`0` or `1`).
pub fn validate_gpio_value(val: u8) -> Result<(), &'static str> {
    if val <= 1 {
        Ok(())
    } else {
        Err("gpio logic value must be 0 or 1")
    }
}

/// Validates a momentary GPIO pulse duration (`10..=5000` ms).
pub fn validate_pulse_ms(ms: u32) -> Result<(), &'static str> {
    if (10..=5000).contains(&ms) {
        Ok(())
    } else {
        Err("pulse duration must be 10-5000 ms")
    }
}

/// Validates Linux hardware PWM parameters.
pub fn validate_pwm_params(chip: u32, channel: u32, freq_hz: u32, duty_pct: u8) -> Result<(), &'static str> {
    if chip > 15 {
        return Err("pwm chip index out of range (0-15)");
    }
    if channel > 15 {
        return Err("pwm channel index out of range (0-15)");
    }
    if !(1..=100_000).contains(&freq_hz) {
        return Err("pwm frequency must be 1-100000 Hz");
    }
    if duty_pct > 100 {
        return Err("pwm duty cycle must be 0-100%");
    }
    Ok(())
}

/// Validates an I2C bus index (`0..=31`).
pub fn validate_i2c_bus(bus: u32) -> Result<(), &'static str> {
    if bus <= 31 {
        Ok(())
    } else {
        Err("i2c bus index out of range (0-31)")
    }
}

/// Validates a whole-disk Linux block device path (e.g. `/dev/sda`, `/dev/nvme0n1`, `/dev/mmcblk0`).
pub fn validate_whole_disk_device(dev: &str) -> Result<(), &'static str> {
    let Some(name) = dev.strip_prefix("/dev/") else {
        return Err("device must start with /dev/");
    };
    if name.is_empty() || name.contains('/') || name.contains("..") {
        return Err("invalid block device path");
    }
    for prefix in ["xvd", "sd", "vd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            if !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_lowercase()) {
                return Ok(());
            }
            return Err("whole-disk name must not include a partition number");
        }
    }
    if let Some(rest) = name.strip_prefix("nvme") {
        let Some((ctrl, ns)) = rest.split_once('n') else {
            return Err("invalid nvme disk path");
        };
        if !ctrl.is_empty()
            && !ns.is_empty()
            && ctrl.bytes().all(|c| c.is_ascii_digit())
            && ns.bytes().all(|c| c.is_ascii_digit())
        {
            return Ok(());
        }
        return Err("invalid nvme whole-disk path");
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        if !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_digit()) {
            return Ok(());
        }
        return Err("invalid mmcblk whole-disk path");
    }
    Err("unsupported or disallowed block device")
}

/// Splits a partition device path into `(whole_disk, partition_number)`.
/// Strictly rejects whole disks (e.g. `/dev/sda` fails, `/dev/sda3` -> `("/dev/sda", 3)`).
pub fn split_partition_device(dev: &str) -> Result<(String, u32), &'static str> {
    let Some(name) = dev.strip_prefix("/dev/") else {
        return Err("partition device must start with /dev/");
    };
    if name.is_empty() || name.contains('/') || name.contains("..") {
        return Err("invalid partition device path");
    }
    for prefix in ["xvd", "sd", "vd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            let letter_end = rest.bytes().take_while(|c| c.is_ascii_lowercase()).count();
            let letters = &rest[..letter_end];
            let digits = &rest[letter_end..];
            if !letters.is_empty()
                && !digits.is_empty()
                && digits.bytes().all(|c| c.is_ascii_digit())
            {
                let num: u32 = digits.parse().map_err(|_| "invalid partition number")?;
                if (1..=128).contains(&num) {
                    return Ok((format!("/dev/{prefix}{letters}"), num));
                }
            }
            return Err("expected a numbered partition (e.g. /dev/sda3), not a whole disk");
        }
    }
    for prefix in ["nvme", "mmcblk"] {
        if name.starts_with(prefix) {
            if let Some((disk_part, num_part)) = name.rsplit_once('p') {
                let full_disk = format!("/dev/{disk_part}");
                if validate_whole_disk_device(&full_disk).is_ok()
                    && !num_part.is_empty()
                    && num_part.bytes().all(|c| c.is_ascii_digit())
                {
                    let num: u32 = num_part.parse().map_err(|_| "invalid partition number")?;
                    if (1..=128).contains(&num) {
                        return Ok((full_disk, num));
                    }
                }
            }
            return Err("expected a numbered partition (e.g. /dev/nvme0n1p2), not a whole disk");
        }
    }
    Err("unsupported or disallowed partition device")
}

/// Validates either a whole-disk device or a numbered partition device.
pub fn validate_block_device(dev: &str) -> Result<(), &'static str> {
    if validate_whole_disk_device(dev).is_ok() || split_partition_device(dev).is_ok() {
        Ok(())
    } else {
        Err("unsupported or disallowed block device path")
    }
}

/// Validates a mount target strictly inside `/mnt/`, `/media/`, or `/srv/`.
pub fn validate_mount_target(path: &str) -> Result<(), &'static str> {
    if path.is_empty() || path.len() > 128 {
        return Err("mount target must be 1-128 characters");
    }
    if !(path.starts_with("/mnt/") || path.starts_with("/media/") || path.starts_with("/srv/")) {
        return Err("mount target must be under /mnt/, /media/, or /srv/");
    }
    if path.ends_with('/') || path.contains("//") {
        return Err("mount target must not contain empty path segments or trailing '/'");
    }
    if path.split('/').any(|s| s == "." || s == "..") {
        return Err("mount target must not contain '.' or '..'");
    }
    if !path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.'))
    {
        return Err("mount target contains disallowed characters (no spaces or shell characters)");
    }
    Ok(())
}

/// Returns true for OS-critical mount points that must never be unmounted or modified.
pub fn is_protected_mount_point(mp: &str) -> bool {
    let clean = if mp.len() > 1 { mp.trim_end_matches('/') } else { mp };
    matches!(
        clean,
        "/" | "/boot"
            | "/boot/efi"
            | "/efi"
            | "/var"
            | "/usr"
            | "/etc"
            | "/home"
            | "/lib"
            | "/lib64"
            | "/bin"
            | "/sbin"
            | "/opt"
            | "/root"
            | "/run"
            | "/dev"
            | "/proc"
            | "/sys"
            | "/snap"
    ) || clean.starts_with("/boot/")
        || clean.starts_with("/usr/")
        || clean.starts_with("/etc/")
        || clean.starts_with("/lib/")
        || clean.starts_with("/lib64/")
        || clean.starts_with("/bin/")
        || clean.starts_with("/sbin/")
        || clean.starts_with("/run/")
        || clean.starts_with("/dev/")
        || clean.starts_with("/proc/")
        || clean.starts_with("/sys/")
        || clean.starts_with("/var/lib/ferrohelm")
}

/// Validates a filesystem UUID for `/etc/fstab`.
pub fn validate_fstab_uuid(uuid: &str) -> Result<(), &'static str> {
    if uuid.len() < 4 || uuid.len() > 64 {
        return Err("UUID must be 4-64 characters");
    }
    if !uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("UUID contains disallowed characters");
    }
    Ok(())
}

/// Validates a filesystem type written to `/etc/fstab` or used for labeling.
pub fn validate_fstab_fs_type(fs: &str) -> Result<(), &'static str> {
    match fs.to_ascii_lowercase().as_str() {
        "ext4" | "ext3" | "ext2" | "btrfs" | "xfs" | "ntfs" | "ntfs3" | "exfat" | "vfat"
        | "swap" | "auto" => Ok(()),
        _ => Err("unsupported filesystem type"),
    }
}

/// Validates comma-separated `/etc/fstab` mount options.
pub fn validate_fstab_options(opts: &str) -> Result<(), &'static str> {
    if opts.is_empty() || opts.len() > 128 || opts.starts_with('-') {
        return Err("mount options must be 1-128 characters");
    }
    if !opts
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'=' | b'.' | b',' | b'-'))
    {
        return Err("mount options contain disallowed characters");
    }
    if opts.split(',').any(str::is_empty) {
        return Err("mount options contain an empty token");
    }
    Ok(())
}

/// Validates a filesystem label with filesystem-specific length limits.
pub fn validate_fs_label(fs: &str, label: &str) -> Result<(), &'static str> {
    if label.is_empty() {
        return Ok(());
    }
    if label.starts_with('-') {
        return Err("label must not start with '-'");
    }
    let max_len = match fs.to_ascii_lowercase().as_str() {
        "vfat" | "fat32" | "fat" => 11,
        "xfs" => 12,
        "exfat" => 15,
        "ext4" | "ext3" | "ext2" | "swap" => 16,
        "ntfs" | "ntfs3" => 32,
        "btrfs" => 255,
        _ => return Err("unsupported filesystem for labeling"),
    };
    if label.len() > max_len {
        return Err("label exceeds maximum length for this filesystem");
    }
    if !label
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b' '))
    {
        return Err("label may only contain ASCII letters, digits, spaces, '_', '.', or '-'");
    }
    Ok(())
}

/// Validates a non-root local OS username linkable to a FerroHelm account.
pub fn validate_os_user(user: &str) -> Result<(), &'static str> {
    if user.is_empty() || user.len() > 32 {
        return Err("os_user must be 1-32 characters");
    }
    let lower = user.to_ascii_lowercase();
    if matches!(lower.as_str(), "root" | "nobody" | "ferrohelm") {
        return Err("cannot link root, nobody, or ferrohelm system accounts");
    }
    let bytes = user.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err("os_user must start with an ASCII letter or '_'");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("os_user contains disallowed characters");
    }
    Ok(())
}

/// Validates an absolute path for `UserFs` operations (kernel UID/GID enforces real access).
pub fn validate_user_fs_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() || path.contains('\0') || path.contains('\\') {
        return Err("path contains invalid characters");
    }
    if !path.starts_with('/') {
        return Err("path must be absolute");
    }
    if path.split('/').any(|s| s == "..") {
        return Err("path must not contain '..' traversal");
    }
    Ok(())
}

const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Zero-dependency standard Base64 encoder (used for binary IPC chunks).
pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_STD[((n >> 18) & 63) as usize] as char);
        out.push(B64_STD[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64_STD[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_STD[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Zero-dependency standard Base64 decoder.
pub fn b64_decode(input: &str) -> Result<Vec<u8>, &'static str> {
    fn val(b: u8) -> Result<u32, &'static str> {
        match b {
            b'A'..=b'Z' => Ok((b - b'A') as u32),
            b'a'..=b'z' => Ok((b - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((b - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 character"),
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length");
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = if chunk[2] == b'=' { 0 } else { val(chunk[2])? };
        let d = if chunk[3] == b'=' { 0 } else { val(chunk[3])? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

/// Validates a systemd unit name editable through `UnitRead` / `UnitWrite`.
pub fn validate_editable_unit_name(unit: &str) -> Result<(), &'static str> {
    validate_unit_name(unit)?;
    if unit.ends_with(".service") || unit.ends_with(".timer") || unit.ends_with(".socket") {
        Ok(())
    } else {
        Err("unit must end with .service, .timer, or .socket")
    }
}

/// Validates a GitHub release tag for self-update (`beta`, `auto`, or `vX.Y.Z[-pre]`).
pub fn validate_release_tag(tag: &str) -> Result<(), &'static str> {
    if tag.is_empty() || tag.len() > 64 || tag != tag.trim() {
        return Err("release tag must be 1-64 characters with no surrounding whitespace");
    }
    if tag == "beta" || tag == "auto" {
        return Ok(());
    }
    if !tag.starts_with('v') || tag.contains("..") {
        return Err("release tag must be 'beta', 'auto', or start with 'v' (e.g. v0.2.0)");
    }
    if !tag
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    {
        return Err("release tag contains disallowed characters");
    }
    Ok(())
}

/// Validates a firewall port or port range (`1..=65535` or `start:end`).
pub fn validate_firewall_port(port: &str) -> Result<(), &'static str> {
    let p = port.trim();
    if p.is_empty() || p.len() > 11 {
        return Err("port must be 1-65535 or start:end");
    }
    if let Some((a, b)) = p.split_once(':') {
        if b.contains(':') {
            return Err("invalid port range");
        }
        let sa: u16 = a.parse().map_err(|_| "invalid start port")?;
        let sb: u16 = b.parse().map_err(|_| "invalid end port")?;
        if sa == 0 || sb == 0 || sa >= sb {
            return Err("port range must satisfy 1 <= start < end <= 65535");
        }
        Ok(())
    } else {
        let n: u16 = p.parse().map_err(|_| "invalid port number")?;
        if n == 0 {
            return Err("port must be 1-65535");
        }
        Ok(())
    }
}

/// Validates an optional firewall source address (`any`, IP, or IP/CIDR).
pub fn validate_firewall_from(from: &str) -> Result<(), &'static str> {
    let f = from.trim();
    if f.is_empty() || f.eq_ignore_ascii_case("any") {
        return Ok(());
    }
    if let Some((ip_s, mask_s)) = f.split_once('/') {
        let ip: std::net::IpAddr = ip_s.parse().map_err(|_| "invalid source IP in CIDR")?;
        let mask: u8 = mask_s.parse().map_err(|_| "invalid CIDR prefix length")?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        if mask > max {
            return Err("CIDR prefix out of range");
        }
        Ok(())
    } else {
        let _: std::net::IpAddr = f.parse().map_err(|_| "invalid source IP address")?;
        Ok(())
    }
}

/// Validates an optional firewall rule comment (safe printable ASCII, max 64 chars).
pub fn validate_firewall_comment(comment: &str) -> Result<(), &'static str> {
    if comment.len() > 64 {
        return Err("comment must be at most 64 characters");
    }
    if !comment
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'-' | b':' | b'/' | b'(' | b')'))
    {
        return Err("comment contains disallowed characters");
    }
    Ok(())
}

/// Rejects reading sensitive private key / credential files inside allowlisted config dirs.
pub fn is_sensitive_key_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".key")
        || lower.ends_with(".pem")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.ends_with("/rndc.key")
        || lower.contains("/private/")
        || lower.ends_with(".secret")
}

/// Validates a PID before sending `SIGTERM`/`SIGKILL` from `ferrohelm-helper`.
pub fn validate_signal_pid(pid: u32, helper_pid: u32, caller_pid: u32) -> Result<(), &'static str> {
    if pid <= 1 {
        return Err("refusing to signal PID <= 1");
    }
    if pid == helper_pid {
        return Err("refusing to signal ferrohelm-helper itself");
    }
    if caller_pid > 0 && pid == caller_pid {
        return Err("refusing to signal the calling process");
    }
    Ok(())
}

/// Validates a package name (rejects leading `-`, slashes, spaces, and shell chars).
pub fn validate_package_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 128 {
        return Err("package name must be 1-128 characters");
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return Err("package name must start with an ASCII letter or digit");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b':' | b'~' | b'_' | b'-'))
    {
        return Err("package name contains disallowed characters");
    }
    Ok(())
}

/// Directory prefixes allowed for [`HelperOp::ConfigWrite`] / [`HelperOp::ConfigRead`].
pub const ALLOWED_CONFIG_DIRS: &[&str] = &[
    "/etc/nginx/",
    "/etc/ferron/",
    "/etc/caddy/",
    "/etc/apache2/",
    "/etc/samba/",
    "/etc/bind/",
    "/etc/unbound/",
    "/etc/postfix/",
    "/etc/dovecot/",
    "/etc/containers/systemd/",
    "/etc/ferrohelm/",
];

/// Exact single files allowed for [`HelperOp::ConfigWrite`] / [`HelperOp::ConfigRead`].
pub const ALLOWED_CONFIG_FILES: &[&str] = &[
    "/etc/ferron.kdl",
    "/etc/ferron.yaml",
    "/etc/exports",
    "/etc/nftables.conf",
    "/etc/fstab",
];

/// Strict allowlist of tunable `sysctl` keys (no arbitrary kernel writes).
pub const ALLOWED_SYSCTL_KEYS: &[&str] = &[
    "vm.swappiness",
    "vm.vfs_cache_pressure",
    "vm.dirty_ratio",
    "vm.dirty_background_ratio",
    "net.core.rmem_max",
    "net.core.wmem_max",
    "net.core.default_qdisc",
    "net.ipv4.tcp_congestion_control",
    "net.ipv4.ip_forward",
    "net.ipv6.conf.all.forwarding",
    "fs.inotify.max_user_watches",
];

/// Validates a Postfix queue ID (hex uppercase or `"ALL"` for flush).
pub fn validate_queue_id(id: &str) -> Result<(), &'static str> {
    if id == "ALL" {
        return Ok(());
    }
    if id.is_empty() || id.len() > 24 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("invalid mail queue id");
    }
    Ok(())
}

/// Validates a safe `sysctl` key and value.
pub fn validate_sysctl(key: &str, value: &str) -> Result<(), &'static str> {
    if !ALLOWED_SYSCTL_KEYS.contains(&key) {
        return Err("sysctl key is outside allowlist");
    }
    if value.is_empty()
        || value.len() > 32
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("sysctl value contains disallowed characters");
    }
    Ok(())
}

/// Validates a safe CPU scaling governor name.
pub fn validate_governor(policy: &str) -> Result<(), &'static str> {
    const ALLOWED: &[&str] = &[
        "performance",
        "powersave",
        "ondemand",
        "conservative",
        "schedutil",
        "userspace",
    ];
    if ALLOWED.contains(&policy) {
        Ok(())
    } else {
        Err("unsupported CPU governor policy")
    }
}

/// Validates a KVM/libvirt VM domain name.
pub fn validate_vm_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 64 || name.starts_with('-') || name.contains("..") {
        return Err("invalid VM name");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("VM name contains disallowed characters");
    }
    Ok(())
}

/// Validates a `systemd` unit name (rejects leading `-`, slashes, spaces, shell chars).
pub fn validate_unit_name(unit: &str) -> Result<(), &'static str> {
    if unit.is_empty() || unit.len() > 128 {
        return Err("unit name must be 1-128 characters");
    }
    if unit.starts_with('-') || unit.contains("..") {
        return Err("invalid unit name prefix or sequence");
    }
    if !unit
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':'))
    {
        return Err("unit name contains disallowed characters");
    }
    Ok(())
}

/// Validates a target config path against the explicit deny-by-default allowlist.
pub fn validate_config_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() || path.contains('\0') || path.contains('\\') {
        return Err("config path contains invalid characters");
    }
    if !path.starts_with('/') {
        return Err("config path must be absolute");
    }
    if path.split('/').any(|seg| seg == "..") {
        return Err("config path must not contain '..' traversal");
    }
    if path.ends_with('/') {
        return Err("config path must refer to a file, not a directory");
    }
    if ALLOWED_CONFIG_FILES.contains(&path) {
        return Ok(());
    }
    if ALLOWED_CONFIG_DIRS.iter().any(|dir| path.starts_with(dir)) {
        return Ok(());
    }
    if let Some(name) = path.strip_prefix("/etc/") {
        if !name.contains('/') && name.starts_with("auto.") && name.len() > 5 {
            return Ok(());
        }
    }
    Err("config path is outside the helper allowlist")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_name_validation() {
        assert!(validate_unit_name("nginx.service").is_ok());
        assert!(validate_unit_name("smbd").is_ok());
        assert!(validate_unit_name("user@1000.service").is_ok());
        assert!(validate_unit_name("").is_err());
        assert!(validate_unit_name("--force").is_err());
        assert!(validate_unit_name("foo;id").is_err());
        assert!(validate_unit_name("../ssh.service").is_err());
        assert!(validate_unit_name("a/b.service").is_err());
    }

    #[test]
    fn config_path_allowlist() {
        assert!(validate_config_path("/etc/nginx/sites-available/app.conf").is_ok());
        assert!(validate_config_path("/etc/ferron.kdl").is_ok());
        assert!(validate_config_path("/etc/ferron.yaml").is_ok());
        assert!(validate_config_path("/etc/ferron/ferron.kdl").is_ok());
        assert!(validate_config_path("/etc/caddy/Caddyfile").is_ok());
        assert!(validate_config_path("/etc/apache2/sites-available/000-default.conf").is_ok());
        assert!(validate_config_path("/etc/samba/smb.conf").is_ok());
        assert!(validate_config_path("/etc/exports").is_ok());
        assert!(validate_config_path("/etc/ferrohelm/config.toml").is_ok());
        assert!(validate_config_path("/etc/nftables.conf").is_ok());
        assert!(validate_config_path("/etc/fstab").is_ok());
        assert!(validate_config_path("/etc/auto.usb").is_ok());

        // Deny everything sensitive or traversing
        assert!(validate_config_path("/etc/shadow").is_err());
        assert!(validate_config_path("/etc/passwd").is_err());
        assert!(validate_config_path("/etc/sudoers").is_err());
        assert!(validate_config_path("/etc/ssh/sshd_config").is_err());
        assert!(validate_config_path("/etc/nginx/../../etc/shadow").is_err());
        assert!(validate_config_path("/etc/ferron/../../etc/shadow").is_err());
        assert!(validate_config_path("/etc/nginx/").is_err());
        assert!(validate_config_path("/etc/ferron/").is_err());
        assert!(validate_config_path("relative/nginx.conf").is_err());
        assert!(validate_config_path("/etc/auto.dir/evil").is_err());
    }

    #[test]
    fn package_name_validation() {
        assert!(validate_package_name("curl").is_ok());
        assert!(validate_package_name("libssl3t64:amd64").is_ok());
        assert!(validate_package_name("g++-14").is_ok());
        assert!(validate_package_name("python3.13_minimal").is_ok());
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("--force-yes").is_err());
        assert!(validate_package_name("curl;id").is_err());
        assert!(validate_package_name("../pkg").is_err());
        assert!(validate_package_name("a b").is_err());
    }

    #[test]
    fn signal_pid_validation() {
        assert!(validate_signal_pid(125715, 200, 100).is_ok());
        assert!(validate_signal_pid(0, 200, 100).is_err());
        assert!(validate_signal_pid(1, 200, 100).is_err());
        assert!(validate_signal_pid(200, 200, 100).is_err());
        assert!(validate_signal_pid(100, 200, 100).is_err());
        assert!(validate_signal_pid(42, 200, 0).is_ok());
    }

    #[test]
    fn firewall_and_key_path_validation() {
        assert!(validate_firewall_port("22").is_ok());
        assert!(validate_firewall_port("8000:8010").is_ok());
        assert!(validate_firewall_port("0").is_err());
        assert!(validate_firewall_port("9000:8000").is_err());
        assert!(validate_firewall_port("22;id").is_err());
        assert!(validate_firewall_from("any").is_ok());
        assert!(validate_firewall_from("192.168.1.0/24").is_ok());
        assert!(validate_firewall_from("::1").is_ok());
        assert!(validate_firewall_from("192.168.1.0/33").is_err());
        assert!(validate_firewall_from("1.2.3.4;rm").is_err());
        assert!(validate_firewall_comment("Allow LAN SSH (v4)").is_ok());
        assert!(validate_firewall_comment("bad\"quote").is_err());
        assert!(is_sensitive_key_path("/etc/bind/rndc.key"));
        assert!(is_sensitive_key_path("/etc/nginx/ssl/privkey.pem"));
        assert!(!is_sensitive_key_path("/etc/nginx/nginx.conf"));
    }

    #[test]
    fn release_tag_validation() {
        assert!(validate_release_tag("beta").is_ok());
        assert!(validate_release_tag("auto").is_ok());
        assert!(validate_release_tag("v0.2.0").is_ok());
        assert!(validate_release_tag("v1.0.0-rc.1+build.4").is_ok());
        assert!(validate_release_tag("").is_err());
        assert!(validate_release_tag(" beta ").is_err());
        assert!(validate_release_tag("beta;id").is_err());
        assert!(validate_release_tag("v1..2").is_err());
        assert!(validate_release_tag("../x").is_err());
        assert!(validate_release_tag("0.2.0").is_err());

        assert!(validate_editable_unit_name("aria2.service").is_ok());
        assert!(validate_editable_unit_name("backup.timer").is_ok());
        assert!(validate_editable_unit_name("ferrohelm.socket").is_ok());
        assert!(validate_editable_unit_name("nginx").is_err());
        assert!(validate_editable_unit_name("../ssh.service").is_err());

        assert!(validate_os_user("ubuntu").is_ok());
        assert!(validate_os_user("KarMukil").is_ok());
        assert!(validate_os_user("kar_mukil-1").is_ok());
        assert!(validate_os_user("root").is_err());
        assert!(validate_os_user("Root").is_err());
        assert!(validate_os_user("nobody").is_err());
        assert!(validate_os_user("ferrohelm").is_err());
        assert!(validate_os_user("-bad").is_err());
        assert!(validate_user_fs_path("/home/ubuntu/notes.txt").is_ok());
        assert!(validate_user_fs_path("/home/ubuntu/../etc/shadow").is_err());
        assert!(validate_user_fs_path("relative/path").is_err());

        let sample = b"FerroHelm chunk!\x00\xff\x01";
        let enc = b64_encode(sample);
        assert_eq!(b64_decode(&enc).unwrap(), sample);

        assert!(validate_cron_d_name("nightly-backup").is_ok());
        assert!(validate_cron_d_name("my_job2").is_ok());
        assert!(validate_cron_d_name(".hidden").is_err());
        assert!(validate_cron_d_name("a/b").is_err());
        assert!(validate_cron_d_name("job.bak").is_err());
        assert!(validate_cron_user("root").is_ok());
        assert!(validate_cron_user("KarMukil").is_ok());
        assert!(validate_cron_user("bad;id").is_err());
    }

    #[test]
    fn disk_op_validators_block_unsafe_targets() {
        assert!(validate_whole_disk_device("/dev/sda").is_ok());
        assert!(validate_whole_disk_device("/dev/sdb").is_ok());
        assert!(validate_whole_disk_device("/dev/nvme0n1").is_ok());
        assert!(validate_whole_disk_device("/dev/mmcblk0").is_ok());
        assert!(validate_whole_disk_device("/dev/vda").is_ok());
        assert!(validate_whole_disk_device("/dev/sda1").is_err());
        assert!(validate_whole_disk_device("/dev/nvme0n1p2").is_err());
        assert!(validate_whole_disk_device("/dev/loop0").is_err());
        assert!(validate_whole_disk_device("/dev/sda;id").is_err());
        assert!(validate_whole_disk_device("sda").is_err());

        assert_eq!(split_partition_device("/dev/sda3").unwrap(), ("/dev/sda".into(), 3));
        assert_eq!(split_partition_device("/dev/nvme0n1p2").unwrap(), ("/dev/nvme0n1".into(), 2));
        assert_eq!(split_partition_device("/dev/mmcblk0p1").unwrap(), ("/dev/mmcblk0".into(), 1));
        assert_eq!(split_partition_device("/dev/vdb12").unwrap(), ("/dev/vdb".into(), 12));
        assert!(split_partition_device("/dev/sda").is_err());
        assert!(split_partition_device("/dev/nvme0n1").is_err());
        assert!(split_partition_device("/dev/sda0").is_err());
        assert!(split_partition_device("/dev/sda999").is_err());
        assert!(split_partition_device("/dev/../sda1").is_err());

        assert!(validate_mount_target("/mnt/data").is_ok());
        assert!(validate_mount_target("/media/extra_drive").is_ok());
        assert!(validate_mount_target("/srv/backups/disk1").is_ok());
        assert!(validate_mount_target("/mnt/").is_err());
        assert!(validate_mount_target("/etc").is_err());
        assert!(validate_mount_target("/").is_err());
        assert!(validate_mount_target("/mnt/../etc").is_err());
        assert!(validate_mount_target("/mnt/bad space").is_err());
        assert!(validate_mount_target("/mnt/a;id").is_err());

        assert!(is_protected_mount_point("/"));
        assert!(is_protected_mount_point("/boot/efi"));
        assert!(is_protected_mount_point("/boot/efi/"));
        assert!(is_protected_mount_point("/home"));
        assert!(is_protected_mount_point("/var/lib/ferrohelm"));
        assert!(!is_protected_mount_point("/mnt/extra"));
        assert!(!is_protected_mount_point("/media/KarMukil/ExTra Storage"));

        assert!(validate_fstab_uuid("ABCD-1234").is_ok());
        assert!(validate_fstab_uuid("a1b2c3d4-e5f6-7890-abcd-ef1234567890").is_ok());
        assert!(validate_fstab_uuid("bad uuid").is_err());
        assert!(validate_fstab_fs_type("ext4").is_ok());
        assert!(validate_fstab_fs_type("ntfs3").is_ok());
        assert!(validate_fstab_fs_type("tmpfs").is_err());
        assert!(validate_fstab_options("defaults,nofail,noatime").is_ok());
        assert!(validate_fstab_options("uid=1000,gid=1000").is_ok());
        assert!(validate_fstab_options("defaults\n#evil").is_err());
        assert!(validate_fstab_options("-bad").is_err());
        assert!(validate_fs_label("ext4", "Media_01").is_ok());
        assert!(validate_fs_label("ext4", "waytoolongext4label").is_err());
        assert!(validate_fs_label("vfat", "EFI").is_ok());
        assert!(validate_fs_label("vfat", "TOO_LONG_FAT").is_err());
        assert!(validate_fs_label("ext4", "-flag").is_err());
        assert!(validate_fs_label("ext4", "bad;cmd").is_err());
    }

    #[test]
    fn gpio_and_pwm_validators_reject_unsafe_inputs() {
        assert_eq!(validate_gpio_chip("gpiochip0").unwrap(), 0);
        assert_eq!(validate_gpio_chip("gpiochip3").unwrap(), 3);
        assert!(validate_gpio_chip("/dev/gpiochip0").is_err());
        assert!(validate_gpio_chip("gpiochip99").is_err());
        assert!(validate_gpio_chip("gpiochip../x").is_err());
        assert!(validate_gpio_chip("gpio0").is_err());
        assert!(validate_gpio_offset(0).is_ok());
        assert!(validate_gpio_offset(511).is_ok());
        assert!(validate_gpio_offset(512).is_err());
        assert!(validate_gpio_value(0).is_ok());
        assert!(validate_gpio_value(1).is_ok());
        assert!(validate_gpio_value(2).is_err());
        assert!(validate_pulse_ms(10).is_ok());
        assert!(validate_pulse_ms(500).is_ok());
        assert!(validate_pulse_ms(5000).is_ok());
        assert!(validate_pulse_ms(5).is_err());
        assert!(validate_pulse_ms(6000).is_err());
        assert!(validate_pwm_params(0, 0, 25_000, 50).is_ok());
        assert!(validate_pwm_params(0, 0, 0, 50).is_err());
        assert!(validate_pwm_params(0, 0, 1000, 101).is_err());
        assert!(validate_pwm_params(16, 0, 1000, 50).is_err());
        assert!(validate_i2c_bus(1).is_ok());
        assert!(validate_i2c_bus(32).is_err());
    }
}
