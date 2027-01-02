//! Standalone FerroHelm external module: `storage`.

use ferrohelm_sdk::helper::{
    DiskFsType, DiskOp, SmartSelfTestKind, is_protected_mount_point, split_partition_device,
    validate_block_device, validate_fs_label, validate_fstab_fs_type, validate_fstab_options,
    validate_fstab_uuid, validate_mount_target, validate_whole_disk_device,
};
#[cfg(unix)]
use ferrohelm_sdk::helper::HelperOp;
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(any(unix, test))]
fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(any(unix, test))]
fn json_u64(v: Option<&Value>) -> u64 {
    v.and_then(|x| {
        x.as_u64()
            .or_else(|| x.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| x.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    })
    .unwrap_or(0)
}

#[cfg(any(unix, test))]
fn json_bool(v: Option<&Value>) -> Option<bool> {
    v.and_then(|x| {
        x.as_bool()
            .or_else(|| x.as_u64().map(|n| n != 0))
            .or_else(|| {
                x.as_str().and_then(|s| match s.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "yes" => Some(true),
                    "0" | "false" | "no" => Some(false),
                    _ => None,
                  })
            })
    })
}

#[cfg(any(unix, test))]
fn collect_mountpoints(node: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(mp) = node.get("mountpoint").and_then(|v| v.as_str()) {
        if !mp.is_empty() {
            out.push(mp.to_string());
        }
    }
    if let Some(arr) = node.get("mountpoints").and_then(|v| v.as_array()) {
        for entry in arr {
            if let Some(mp) = entry.as_str() {
                if !mp.is_empty() && !out.iter().any(|existing| existing == mp) {
                    out.push(mp.to_string());
                }
            }
        }
    }
    out
}

#[cfg(any(unix, test))]
struct InheritedDiskMeta<'a> {
    parent_disk: Option<&'a str>,
    model: Option<&'a str>,
    bus: Option<&'a str>,
    rotational: Option<bool>,
}

#[cfg(any(unix, test))]
fn process_lsblk_node(
    node: &Value,
    inherited: &InheritedDiskMeta<'_>,
    unmounted: &mut Vec<Value>,
) -> Value {
    let name = non_empty_str(node.get("name")).unwrap_or_default();
    let path = non_empty_str(node.get("path")).unwrap_or_else(|| {
        if name.is_empty() {
            String::new()
        } else {
            format!("/dev/{name}")
        }
    });
    let dev_type = non_empty_str(node.get("type"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let size_bytes = json_u64(node.get("size"));
    let fstype = non_empty_str(node.get("fstype"));
    let label = non_empty_str(node.get("label"));
    let uuid = non_empty_str(node.get("uuid"));
    let mountpoints = collect_mountpoints(node);
    let mountpoint = mountpoints.first().cloned();
    let model = non_empty_str(node.get("model"))
        .or_else(|| inherited.model.map(str::to_string));
    let bus = non_empty_str(node.get("tran"))
        .or_else(|| inherited.bus.map(str::to_string));
    let rotational = json_bool(node.get("rota")).or(inherited.rotational);
    let parent_disk = inherited.parent_disk.map(str::to_string);
    let pttype = non_empty_str(node.get("pttype"));
    let parttypename = non_empty_str(node.get("parttypename"));
    let start_bytes = node.get("start").and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    }).map(|sectors| sectors.saturating_mul(512));
    let fsavail = node.get("fsavail").map(|v| json_u64(Some(v))).filter(|&n| n > 0);
    let fsuse_pct = non_empty_str(node.get("fsuse%"));
    let readonly = json_bool(node.get("ro"));
    let removable = json_bool(node.get("rm"));

    let next_parent = inherited.parent_disk.or_else(|| {
        if !path.is_empty() {
            Some(path.as_str())
        } else if !name.is_empty() {
            Some(name.as_str())
        } else {
            None
        }
    });
    let child_meta = InheritedDiskMeta {
        parent_disk: next_parent,
        model: model.as_deref(),
        bus: bus.as_deref(),
        rotational,
    };

    let children: Vec<Value> = node
        .get("children")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|c| process_lsblk_node(c, &child_meta, unmounted))
                .collect()
        })
        .unwrap_or_default();

    let has_children = !children.is_empty();
    let is_mounted = !mountpoints.is_empty();
    let is_swap = fstype
        .as_deref()
        .map_or(false, |f| f.eq_ignore_ascii_case("swap"));
    let is_protected = mountpoints.iter().any(|mp| is_protected_mount_point(mp));
    let is_rom = dev_type == "rom";
    let is_loop = dev_type == "loop";
    let is_part_or_lv = matches!(dev_type.as_str(), "part" | "lvm" | "crypt");
    let has_fs = fstype.is_some();
    let is_unmounted = !is_rom
        && !is_swap
        && !has_children
        && !is_mounted
        && size_bytes > 0
        && (is_part_or_lv || (has_fs && !is_loop));

    if is_unmounted {
        unmounted.push(json!({
            "name": name,
            "path": path,
            "dev_type": dev_type,
            "size_bytes": size_bytes,
            "fstype": fstype,
            "label": label,
            "uuid": uuid,
            "model": model,
            "bus": bus,
            "rotational": rotational,
            "parent_disk": parent_disk,
        }));
    }

    json!({
        "name": name,
        "path": path,
        "dev_type": dev_type,
        "type": dev_type,
        "size_bytes": size_bytes,
        "size": size_bytes,
        "fstype": fstype,
        "label": label,
        "uuid": uuid,
        "mountpoint": mountpoint,
        "mountpoints": mountpoints,
        "model": model,
        "bus": bus,
        "rotational": rotational,
        "parent_disk": parent_disk,
        "pttype": pttype,
        "parttypename": parttypename,
        "start_bytes": start_bytes,
        "fsavail": fsavail,
        "fsuse_pct": fsuse_pct,
        "readonly": readonly,
        "removable": removable,
        "protected": is_protected,
        "unmounted": is_unmounted,
        "children": children,
    })
}

#[cfg(any(unix, test))]
fn process_lsblk_devices(raw_devices: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let mut unmounted = Vec::new();
    let root_meta = InheritedDiskMeta {
        parent_disk: None,
        model: None,
        bus: None,
        rotational: None,
    };
    let devices = raw_devices
        .iter()
        .map(|node| process_lsblk_node(node, &root_meta, &mut unmounted))
        .collect();
    (devices, unmounted)
}

#[cfg(any(unix, test))]
fn split_next_token(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    Some((&trimmed[..end], &trimmed[end..]))
}

#[cfg(any(unix, test))]
fn is_virtual_mount(device: &str, fs_type: &str, mount: &str) -> bool {
    let fs_lc = fs_type.to_ascii_lowercase();
    let virtual_fs = matches!(
        fs_lc.as_str(),
        "tmpfs"
            | "devtmpfs"
            | "devpts"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "overlay"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "pstore"
            | "bpf"
            | "configfs"
            | "ramfs"
            | "mqueue"
            | "hugetlbfs"
            | "fusectl"
    );
    if virtual_fs {
        return true;
    }
    if device.starts_with("/dev/") {
        return false;
    }
    let virtual_path = mount == "/dev"
        || mount.starts_with("/dev/")
        || mount == "/run"
        || mount.starts_with("/run/")
        || mount == "/sys"
        || mount.starts_with("/sys/")
        || mount == "/proc"
        || mount.starts_with("/proc/");
    virtual_path || device == "udev" || device == "none"
}

#[cfg(any(unix, test))]
fn parse_df_line(line: &str) -> Option<Value> {
    let (device, rest) = split_next_token(line)?;
    let (fs_type, rest) = split_next_token(rest)?;
    let (total_s, rest) = split_next_token(rest)?;
    let (used_s, rest) = split_next_token(rest)?;
    let (avail_s, rest) = split_next_token(rest)?;
    let (_cap_s, rest) = split_next_token(rest)?;
    let mount = rest
        .trim_start_matches(|c: char| c == ' ' || c == '\t')
        .trim_end();
    if mount.is_empty() {
        return None;
    }
    let total_bytes = total_s.parse::<u64>().ok()?;
    let used_bytes = used_s.parse::<u64>().ok()?;
    let free_bytes = avail_s.parse::<u64>().ok()?;
    let is_virtual = is_virtual_mount(device, fs_type, mount);
    Some(json!({
        "device": device,
        "fs_type": fs_type,
        "total_bytes": total_bytes,
        "used_bytes": used_bytes,
        "free_bytes": free_bytes,
        "mount": mount,
        "virtual": is_virtual,
    }))
}

#[cfg(any(unix, test))]
fn parse_df_output(output: &str) -> Vec<Value> {
    output.lines().skip(1).filter_map(parse_df_line).collect()
}

#[cfg(unix)]
fn run_lsblk() -> Vec<Value> {
    const COLS_EXTENDED: &str =
        "NAME,PATH,TYPE,SIZE,FSTYPE,LABEL,UUID,MOUNTPOINT,MOUNTPOINTS,MODEL,ROTA,TRAN,PTTYPE,PARTTYPENAME,START,FSAVAIL,FSUSE%,RO,RM";
    const COLS_FULL: &str =
        "NAME,PATH,TYPE,SIZE,FSTYPE,LABEL,UUID,MOUNTPOINT,MOUNTPOINTS,MODEL,ROTA,TRAN";
    const COLS_FALLBACK: &str =
        "NAME,PATH,TYPE,SIZE,FSTYPE,LABEL,UUID,MOUNTPOINT,MODEL,ROTA,TRAN";

    let query = |cols: &str| {
        Command::new("lsblk")
            .args(["-J", "-b", "-o", cols])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
            .and_then(|v| v.get("blockdevices").and_then(|b| b.as_array()).cloned())
    };

    query(COLS_EXTENDED)
        .or_else(|| query(COLS_FULL))
        .or_else(|| query(COLS_FALLBACK))
        .unwrap_or_default()
}

#[cfg(unix)]
fn parse_fstab_entries(raw: &str) -> Vec<Value> {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 4 {
                return None;
            }
            let uuid = cols[0].strip_prefix("UUID=").map(str::to_string);
            Some(json!({
                "spec": cols[0],
                "uuid": uuid,
                "target": cols[1],
                "fs_type": cols[2],
                "options": cols[3],
                "protected": is_protected_mount_point(cols[1]),
            }))
        })
        .collect()
}

#[cfg(unix)]
fn helper_socket() -> Option<String> {
    std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.trim().is_empty())
}

#[cfg(unix)]
enum HelperErr {
    Unavailable(String),
    Rpc(String),
}

#[cfg(unix)]
fn call_helper(op: &HelperOp, timeout_secs: u64) -> Result<Value, HelperErr> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let sock_path = helper_socket()
        .ok_or_else(|| HelperErr::Unavailable("FH_HELPER_SOCKET is not configured".into()))?;
    let mut stream = UnixStream::connect(&sock_path)
        .map_err(|e| HelperErr::Unavailable(format!("helper socket unavailable ({sock_path}): {e}")))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(6)));
    let mut reader = stream
        .try_clone()
        .map_err(|e| HelperErr::Unavailable(format!("clone helper socket: {e}")))?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| HelperErr::Rpc(e.to_string()))?,
    };
    encode_frame(&mut stream, &req)
        .map_err(|e| HelperErr::Unavailable(format!("helper write: {e}")))?;
    let resp: RpcResponse = decode_frame(&mut reader)
        .map_err(|e| HelperErr::Unavailable(format!("helper read: {e}")))?;
    if let Some(err) = resp.error {
        return Err(HelperErr::Rpc(err.message));
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(unix)]
fn probe_helper_available() -> bool {
    call_helper(&HelperOp::Ping, 2).is_ok()
}

#[cfg(unix)]
fn storage_overview() -> Value {
    let raw_devices = run_lsblk();
    let (devices, unmounted) = process_lsblk_devices(&raw_devices);

    let fstab = std::fs::read_to_string("/etc/fstab").unwrap_or_default();
    let fstab_entries = parse_fstab_entries(&fstab);
    let helper_available = probe_helper_available();

    let mounts = Command::new("df")
        .args([
            "-P",
            "-T",
            "-B1",
            "-l",
            "-x",
            "autofs",
            "-x",
            "fuse.gvfsd-fuse",
            "-x",
            "fuse.portal",
            "-x",
            "efivarfs",
            "-x",
            "squashfs",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_df_output(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();

    json!({
        "source": "linux-lsblk-df",
        "pid": std::process::id(),
        "helper_available": helper_available,
        "volumes": mounts,
        "unmounted": unmounted,
        "devices": devices,
        "fstab": fstab,
        "fstab_entries": fstab_entries,
    })
}

#[cfg(windows)]
fn storage_overview() -> Value {
    let ps_script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$vols = @(Get-Volume)
$volByPath = @{}
foreach ($v in $vols) {
  if ($v.Path) { $volByPath[$v.Path] = $v }
}
$mounted = @(
  $vols | Where-Object { $_.DriveLetter } | ForEach-Object {
    $t = [int64]$_.Size
    $f = [int64]$_.SizeRemaining
    [ordered]@{
      mount = "$($_.DriveLetter):\"
      device = if ($_.UniqueId) { $_.UniqueId } else { "$($_.DriveLetter):" }
      label = if ($_.FileSystemLabel) { $_.FileSystemLabel } else { $null }
      fs_type = if ($_.FileSystemType) { "$($_.FileSystemType)" } else { '' }
      health = if ($_.HealthStatus) { $_.HealthStatus.ToString() } else { $null }
      total_bytes = $t
      free_bytes = $f
      used_bytes = [math]::Max([int64]0, $t - $f)
      virtual = $false
    }
  }
)
$physMap = @{}
foreach ($pd in @(Get-PhysicalDisk)) {
  if ($null -ne $pd.DeviceId) { $physMap["$($pd.DeviceId)"] = $pd }
}
$partsByDisk = @{}
$unmounted = @()
$parts = @(Get-Partition)
foreach ($p in $parts) {
  $diskKey = "$($p.DiskNumber)"
  $pd = $physMap[$diskKey]
  $vol = $null
  if ($p.AccessPaths) {
    foreach ($ap in $p.AccessPaths) {
      if ($ap -and $volByPath.ContainsKey($ap)) { $vol = $volByPath[$ap]; break }
    }
  }
  if (-not $vol) { $vol = $p | Get-Volume -ErrorAction SilentlyContinue }
  $letter = if ($p.DriveLetter) { "$($p.DriveLetter)".Trim([char]0) } else { '' }
  $mp = if ($letter) { "${letter}:\" } else { $null }
  $size = [int64]$p.Size
  $fstype = if ($vol -and $vol.FileSystemType -and "$($vol.FileSystemType)" -ne 'Unknown') { "$($vol.FileSystemType)" } elseif ($p.Type) { "$($p.Type)" } else { $null }
  $label = if ($vol -and $vol.FileSystemLabel) { "$($vol.FileSystemLabel)" } else { $null }
  $uuid = if ($p.Guid) { "$($p.Guid)" } elseif ($vol -and $vol.UniqueId) { "$($vol.UniqueId)" } else { $null }
  $model = if ($pd -and $pd.FriendlyName) { "$($pd.FriendlyName)" } else { $null }
  $bus = if ($pd -and $pd.BusType) { "$($pd.BusType)".ToLowerInvariant() } else { $null }
  $rot = if ($pd -and $pd.MediaType -eq 'HDD') { $true } elseif ($pd -and $pd.MediaType -eq 'SSD') { $false } else { $null }
  $isUnmounted = (-not $mp) -and ($size -gt 0)
  $childName = "disk$($p.DiskNumber)p$($p.PartitionNumber)"
  $childPath = "Disk$($p.DiskNumber)p$($p.PartitionNumber)"
  $parentDisk = "Disk $($p.DiskNumber)"
  $child = [ordered]@{
    name = $childName
    path = $childPath
    dev_type = 'part'
    type = 'part'
    size_bytes = $size
    size = $size
    fstype = $fstype
    label = $label
    uuid = $uuid
    mountpoint = $mp
    mountpoints = if ($mp) { @($mp) } else { @() }
    model = $model
    bus = $bus
    rotational = $rot
    parent_disk = $parentDisk
    unmounted = $isUnmounted
    children = @()
  }
  if (-not $partsByDisk.ContainsKey($diskKey)) { $partsByDisk[$diskKey] = @() }
  $partsByDisk[$diskKey] += $child
  if ($isUnmounted) {
    $unmounted += [ordered]@{
      name = $childName
      path = $childPath
      dev_type = 'part'
      size_bytes = $size
      fstype = $fstype
      label = $label
      uuid = $uuid
      model = $model
      bus = $bus
      rotational = $rot
      parent_disk = $parentDisk
    }
  }
}
if ($parts.Count -eq 0) {
  foreach ($v in $vols) {
    if (-not $v.DriveLetter -and [int64]$v.Size -gt 0) {
      $unmounted += [ordered]@{
        name = if ($v.FileSystemLabel) { "$($v.FileSystemLabel)" } else { 'volume' }
        path = if ($v.Path) { "$($v.Path)" } else { '' }
        dev_type = 'part'
        size_bytes = [int64]$v.Size
        fstype = if ($v.FileSystemType) { "$($v.FileSystemType)" } else { $null }
        label = if ($v.FileSystemLabel) { "$($v.FileSystemLabel)" } else { $null }
        uuid = if ($v.UniqueId) { "$($v.UniqueId)" } else { $null }
        model = $null
        bus = $null
        rotational = $null
        parent_disk = $null
      }
    }
  }
}
$disks = @(Get-Disk)
$devices = @()
if ($disks.Count -gt 0) {
  foreach ($d in $disks) {
    $diskKey = "$($d.Number)"
    $pd = $physMap[$diskKey]
    $bus = if ($d.BusType) { "$($d.BusType)".ToLowerInvariant() } elseif ($pd -and $pd.BusType) { "$($pd.BusType)".ToLowerInvariant() } else { $null }
    $media = if ($pd -and $pd.MediaType) { "$($pd.MediaType)" } else { $null }
    $rot = if ($media -eq 'HDD') { $true } elseif ($media -eq 'SSD') { $false } else { $null }
    $children = if ($partsByDisk.ContainsKey($diskKey)) { @($partsByDisk[$diskKey]) } else { @() }
    $size = [int64]$d.Size
    $devices += [ordered]@{
      name = "disk$($d.Number)"
      path = "Disk $($d.Number)"
      dev_type = 'disk'
      type = 'disk'
      size_bytes = $size
      size = $size
      FriendlyName = "$($d.FriendlyName)"
      model = "$($d.FriendlyName)"
      MediaType = $media
      HealthStatus = if ($d.HealthStatus) { "$($d.HealthStatus)" } else { $null }
      bus = $bus
      rotational = $rot
      mountpoint = $null
      mountpoints = @()
      unmounted = $false
      children = $children
    }
  }
} else {
  foreach ($pd in @(Get-PhysicalDisk)) {
    $size = [int64]$pd.Size
    $bus = if ($pd.BusType) { "$($pd.BusType)".ToLowerInvariant() } else { $null }
    $media = if ($pd.MediaType) { "$($pd.MediaType)" } else { $null }
    $rot = if ($media -eq 'HDD') { $true } elseif ($media -eq 'SSD') { $false } else { $null }
    $devices += [ordered]@{
      name = "disk$($pd.DeviceId)"
      path = "Disk $($pd.DeviceId)"
      dev_type = 'disk'
      type = 'disk'
      size_bytes = $size
      size = $size
      FriendlyName = "$($pd.FriendlyName)"
      model = "$($pd.FriendlyName)"
      MediaType = $media
      HealthStatus = if ($pd.HealthStatus) { "$($pd.HealthStatus)" } else { $null }
      bus = $bus
      rotational = $rot
      mountpoint = $null
      mountpoints = @()
      unmounted = $false
      children = @()
    }
  }
}
[ordered]@{
  volumes = $mounted
  unmounted = $unmounted
  devices = $devices
} | ConvertTo-Json -Depth 6 -Compress
"#;

    let parsed = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps_script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok()
        })
        .unwrap_or_else(|| json!({}));

    let volumes = parsed.get("volumes").cloned().unwrap_or_else(|| json!([]));
    let unmounted = parsed.get("unmounted").cloned().unwrap_or_else(|| json!([]));
    let devices = parsed.get("devices").cloned().unwrap_or_else(|| json!([]));

    json!({
        "source": "windows-storage",
        "pid": std::process::id(),
        "helper_available": false,
        "volumes": volumes,
        "unmounted": unmounted,
        "devices": devices,
        "fstab": "",
        "fstab_entries": [],
    })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h = (bytes[i + 1] as char).to_digit(16);
            let l = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (h, l) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key { Some(percent_decode(v)) } else { None }
    })
}

fn parse_fs_type(raw: &str) -> Result<DiskFsType, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ext4" => Ok(DiskFsType::Ext4),
        "btrfs" => Ok(DiskFsType::Btrfs),
        "xfs" => Ok(DiskFsType::Xfs),
        "exfat" => Ok(DiskFsType::Exfat),
        "vfat" | "fat32" => Ok(DiskFsType::Vfat),
        "swap" => Ok(DiskFsType::Swap),
        _ => Err("fs_type must be one of: ext4, btrfs, xfs, exfat, vfat, swap".into()),
    }
}

fn require_confirm_name(device: &str, confirm: &str) -> Result<(), String> {
    let expected = device.rsplit('/').next().unwrap_or(device);
    if confirm.trim() != expected {
        return Err(format!("confirmation mismatch: type exact partition name '{expected}'"));
    }
    Ok(())
}

#[cfg(unix)]
fn dispatch_disk_op(action: DiskOp, timeout_secs: u64) -> Value {
    match call_helper(&HelperOp::DiskOp { action }, timeout_secs) {
        Ok(val) => json!({ "status": 200, "body": val }),
        Err(HelperErr::Unavailable(msg)) => json!({ "status": 503, "body": { "error": msg } }),
        Err(HelperErr::Rpc(msg)) => json!({ "status": 400, "body": { "error": msg } }),
    }
}

#[cfg(windows)]
fn dispatch_disk_op(_action: DiskOp, _timeout_secs: u64) -> Value {
    json!({
        "status": 501,
        "body": { "error": "Partition & mount actions require Linux with ferrohelm-helper. Use Disk Management (diskmgmt.msc) on Windows." }
    })
}

fn handle_layout(query: &str) -> Value {
    let dev = query_param(query, "device").unwrap_or_default();
    if let Err(e) = validate_whole_disk_device(&dev) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    #[cfg(unix)]
    {
        match call_helper(&HelperOp::DiskOp { action: DiskOp::ProbeFreeSpace { device: dev.clone() } }, 10) {
            Ok(mut val) => {
                if let Some(o) = val.as_object_mut() {
                    o.insert("source".into(), json!("parted"));
                }
                json!({ "status": 200, "body": val })
            }
            Err(e) => {
                let msg = match e {
                    HelperErr::Unavailable(m) | HelperErr::Rpc(m) => m,
                };
                json!({ "status": 200, "body": { "ok": false, "source": "lsblk", "device": dev, "error": msg, "segments": [] } })
            }
        }
    }
    #[cfg(windows)]
    {
        json!({ "status": 200, "body": { "ok": false, "source": "windows", "device": dev, "error": "read-only on Windows", "segments": [] } })
    }
}

fn compute_ata_health(
    passed: Option<bool>,
    reallocated: u64,
    uncorrectable: u64,
    pending: u64,
    offline_uncorr: u64,
    crc_errors: u64,
    wear_pct_used: Option<u64>,
) -> (u8, &'static str) {
    let mut score: i64 = 100;
    if reallocated > 0 {
        score -= (10 + reallocated as i64).min(50);
    }
    if pending > 0 {
        score -= (15 + pending as i64 * 3).min(60);
    }
    if offline_uncorr > 0 {
        score -= (15 + offline_uncorr as i64 * 4).min(60);
    }
    if uncorrectable > 0 {
        score -= (uncorrectable as i64 * 2).min(30);
    }
    if crc_errors >= 5 {
        score -= ((crc_errors / 5) as i64).min(15);
    }
    if let Some(wear) = wear_pct_used {
        let remain = 100i64 - (wear.min(100) as i64);
        score = score.min(remain);
    }
    if passed == Some(false) {
        score = score.min(15);
    }
    let final_score = score.clamp(0, 100) as u8;
    let status = if passed == Some(false) || final_score < 45 {
        "bad"
    } else if final_score < 80 {
        "caution"
    } else {
        "good"
    };
    (final_score, status)
}

fn compute_nvme_health(
    passed: Option<bool>,
    pct_used: u64,
    media_errors: u64,
    crit_warn: u64,
    spare: Option<u64>,
    spare_thresh: Option<u64>,
) -> (u8, &'static str) {
    let mut score: i64 = 100 - (pct_used.min(100) as i64);
    if media_errors > 0 {
        score -= (media_errors as i64 * 10).min(40);
    }
    if crit_warn != 0 {
        score -= 50;
    }
    if let (Some(sp), Some(th)) = (spare, spare_thresh) {
        if sp <= th {
            score -= 30;
        }
    }
    if passed == Some(false) {
        score = score.min(15);
    }
    let final_score = score.clamp(0, 100) as u8;
    let status = if passed == Some(false) || final_score < 45 {
        "bad"
    } else if final_score < 80 {
        "caution"
    } else {
        "good"
    };
    (final_score, status)
}

fn extract_sata_attr_temp(raw_str: &str, raw_val: u64) -> Option<i64> {
    if let Some(tok) = raw_str.split_whitespace().next() {
        if let Ok(t) = tok.parse::<i64>() {
            if t > 0 && t < 150 {
                return Some(t);
            }
        }
    }
    let low = (raw_val & 0xFF) as i64;
    if low > 0 && low < 150 { Some(low) } else { None }
}

fn normalize_smartctl_json(raw: &Value, device: &str, backend: &str, via_sat: bool) -> Value {
    let protocol = raw
        .get("device")
        .and_then(|d| d.get("protocol"))
        .and_then(Value::as_str)
        .unwrap_or("Unknown");
    let model = raw.get("model_name").and_then(Value::as_str).unwrap_or("");
    let serial = raw.get("serial_number").and_then(Value::as_str).unwrap_or("");
    let firmware = raw.get("firmware_version").and_then(Value::as_str).unwrap_or("");
    let capacity_bytes = raw
        .get("user_capacity")
        .and_then(|u| u.get("bytes"))
        .and_then(Value::as_u64);
    let rotation_rate = raw.get("rotation_rate").and_then(Value::as_u64);
    let smart_passed = raw
        .get("smart_status")
        .and_then(|s| s.get("passed"))
        .and_then(Value::as_bool);
    let mut temp_c = raw
        .get("temperature")
        .and_then(|t| t.get("current"))
        .and_then(Value::as_i64);
    let mut poh = raw
        .get("power_on_time")
        .and_then(|p| p.get("hours"))
        .and_then(Value::as_u64);
    let mut power_cycles = raw.get("power_cycle_count").and_then(Value::as_u64);

    if let Some(nv) = raw.get("nvme_smart_health_information_log") {
        let pct_used = nv.get("percentage_used").and_then(Value::as_u64).unwrap_or(0);
        let spare = nv.get("available_spare").and_then(Value::as_u64);
        let spare_thresh = nv.get("available_spare_threshold").and_then(Value::as_u64);
        let media_errors = nv.get("media_errors").and_then(Value::as_u64).unwrap_or(0);
        let crit_warn = nv.get("critical_warning").and_then(Value::as_u64).unwrap_or(0);
        let unsafe_shutdowns = nv.get("unsafe_shutdowns").and_then(Value::as_u64).unwrap_or(0);
        let data_read_units = nv.get("data_units_read").and_then(Value::as_u64);
        let data_written_units = nv.get("data_units_written").and_then(Value::as_u64);
        let tbw_read = data_read_units.map(|u| u.saturating_mul(512_000));
        let tbw_written = data_written_units.map(|u| u.saturating_mul(512_000));
        if temp_c.is_none() {
            temp_c = nv.get("temperature").and_then(Value::as_i64);
        }
        if poh.is_none() {
            poh = nv.get("power_on_hours").and_then(Value::as_u64);
        }
        if power_cycles.is_none() {
            power_cycles = nv.get("power_cycles").and_then(Value::as_u64);
        }
        let (health_score, health_status) =
            compute_nvme_health(smart_passed, pct_used, media_errors, crit_warn, spare, spare_thresh);

        let selftests: Vec<Value> = raw
            .get("nvme_self_test_log")
            .and_then(|l| l.get("table"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .take(15)
                    .enumerate()
                    .map(|(idx, e)| {
                        json!({
                            "num": idx + 1,
                            "type_desc": e.get("self_test_code").and_then(|c| c.get("string")).and_then(Value::as_str).unwrap_or("Self-test"),
                            "status": e.get("self_test_result").and_then(|r| r.get("string")).and_then(Value::as_str).unwrap_or("Unknown"),
                            "lifetime_hours": e.get("power_on_hours").and_then(Value::as_u64),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        return json!({
            "ok": true,
            "backend": backend,
            "smartctl_installed": true,
            "via_sat_bridge": via_sat,
            "device": device,
            "protocol": "NVMe",
            "model": model,
            "serial": serial,
            "firmware": firmware,
            "capacity_bytes": capacity_bytes,
            "is_ssd": true,
            "rotation_rate": 0,
            "smart_passed": smart_passed,
            "health_score": health_score,
            "health_status": health_status,
            "temperature_c": temp_c,
            "power_on_hours": poh,
            "power_cycles": power_cycles,
            "bytes_read": tbw_read,
            "bytes_written": tbw_written,
            "critical": {
                "percentage_used": pct_used,
                "available_spare_pct": spare,
                "available_spare_thresh": spare_thresh,
                "media_errors": media_errors,
                "critical_warning": crit_warn,
                "unsafe_shutdowns": unsafe_shutdowns,
            },
            "attributes": [],
            "selftests": selftests,
            "supports_selftest": backend == "smartctl",
        });
    }

    // SATA / ATA attribute parsing
    let mut reallocated: u64 = 0;
    let mut uncorrectable: u64 = 0;
    let mut cmd_timeout: u64 = 0;
    let mut realloc_events: u64 = 0;
    let mut pending: u64 = 0;
    let mut offline_uncorr: u64 = 0;
    let mut crc_errors: u64 = 0;
    let mut wear_pct_used: Option<u64> = None;
    let mut attributes: Vec<Value> = Vec::new();

    if let Some(table) = raw
        .get("ata_smart_attributes")
        .and_then(|a| a.get("table"))
        .and_then(Value::as_array)
    {
        for attr in table {
            let id = attr.get("id").and_then(Value::as_u64).unwrap_or(0);
            let name = attr.get("name").and_then(Value::as_str).unwrap_or("");
            let value = attr.get("value").and_then(Value::as_u64).unwrap_or(0);
            let worst = attr.get("worst").and_then(Value::as_u64).unwrap_or(0);
            let thresh = attr.get("thresh").and_then(Value::as_u64).unwrap_or(0);
            let raw_val = attr.get("raw").and_then(|r| r.get("value")).and_then(Value::as_u64).unwrap_or(0);
            let raw_str = attr.get("raw").and_then(|r| r.get("string")).and_then(Value::as_str).unwrap_or("");
            let when_failed = attr.get("when_failed").and_then(Value::as_str).unwrap_or("");
            let mut status = "ok";
            if !when_failed.is_empty() && when_failed != "-" {
                status = if when_failed == "now" { "crit" } else { "warn" };
            } else if thresh > 0 && value > 0 && value <= thresh {
                status = "crit";
            }

            match id {
                5 => {
                    reallocated = raw_val;
                    if raw_val > 0 { status = "warn"; }
                }
                9 => {
                    if poh.is_none() { poh = Some(raw_val); }
                }
                12 => {
                    if power_cycles.is_none() { power_cycles = Some(raw_val); }
                }
                177 | 231 | 233 => {
                    // SSD wear / life left: smartctl `value` is typically remaining % (100 -> 0).
                    if wear_pct_used.is_none() && value <= 100 && name.to_ascii_lowercase().contains("life") {
                        wear_pct_used = Some(100 - value);
                    } else if wear_pct_used.is_none() && id == 177 && value <= 100 && rotation_rate == Some(0) {
                        wear_pct_used = Some(100 - value);
                    }
                }
                187 => {
                    uncorrectable = raw_val;
                    if raw_val > 0 { status = "warn"; }
                }
                188 => {
                    cmd_timeout = raw_val & 0xFFFF;
                    if cmd_timeout > 0 && status == "ok" { status = "warn"; }
                }
                190 | 194 => {
                    if temp_c.is_none() {
                        temp_c = extract_sata_attr_temp(raw_str, raw_val);
                    }
                }
                196 => {
                    realloc_events = raw_val;
                    if raw_val > 0 && status == "ok" { status = "warn"; }
                }
                197 => {
                    pending = raw_val;
                    if raw_val > 0 { status = "crit"; }
                }
                198 => {
                    offline_uncorr = raw_val;
                    if raw_val > 0 { status = "crit"; }
                }
                199 => {
                    crc_errors = raw_val;
                    if raw_val > 0 && status == "ok" { status = "warn"; }
                }
                _ => {}
            }

            attributes.push(json!({
                "id": id,
                "name": name,
                "value": value,
                "worst": worst,
                "thresh": thresh,
                "raw_value": raw_val,
                "raw_str": raw_str,
                "when_failed": when_failed,
                "status": status,
            }));
        }
    }

    let selftests: Vec<Value> = raw
        .get("ata_smart_self_test_log")
        .and_then(|l| l.get("standard"))
        .and_then(|s| s.get("table"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(15)
                .enumerate()
                .map(|(idx, e)| {
                    json!({
                        "num": idx + 1,
                        "type_desc": e.get("type").and_then(|t| t.get("string")).and_then(Value::as_str).unwrap_or("Self-test"),
                        "status": e.get("status").and_then(|s| s.get("string")).and_then(Value::as_str).unwrap_or("Unknown"),
                        "remaining_pct": e.get("status").and_then(|s| s.get("remaining_percent")).and_then(Value::as_u64),
                        "lifetime_hours": e.get("lifetime_hours").and_then(Value::as_u64),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let (health_score, health_status) = compute_ata_health(
        smart_passed,
        reallocated,
        uncorrectable,
        pending,
        offline_uncorr,
        crc_errors,
        wear_pct_used,
    );

    json!({
        "ok": true,
        "backend": backend,
        "smartctl_installed": true,
        "via_sat_bridge": via_sat,
        "device": device,
        "protocol": protocol,
        "model": model,
        "serial": serial,
        "firmware": firmware,
        "capacity_bytes": capacity_bytes,
        "is_ssd": rotation_rate == Some(0),
        "rotation_rate": rotation_rate,
        "smart_passed": smart_passed,
        "health_score": health_score,
        "health_status": health_status,
        "temperature_c": temp_c,
        "power_on_hours": poh,
        "power_cycles": power_cycles,
        "critical": {
            "reallocated_sectors": reallocated,
            "reported_uncorrectable": uncorrectable,
            "command_timeout": cmd_timeout,
            "reallocated_events": realloc_events,
            "pending_sectors": pending,
            "offline_uncorrectable": offline_uncorr,
            "udma_crc_errors": crc_errors,
            "percentage_used": wear_pct_used,
        },
        "attributes": attributes,
        "selftests": selftests,
        "supports_selftest": backend == "smartctl",
    })
}

#[cfg(unix)]
fn normalize_nvme_cli_log(nv: &Value, device: &str) -> Value {
    let pct_used = nv.get("percent_used").or_else(|| nv.get("percentage_used")).and_then(Value::as_u64).unwrap_or(0);
    let spare = nv.get("avail_spare").or_else(|| nv.get("available_spare")).and_then(Value::as_u64);
    let spare_thresh = nv.get("spare_thresh").or_else(|| nv.get("available_spare_threshold")).and_then(Value::as_u64);
    let media_errors = nv.get("media_errors").and_then(Value::as_u64).unwrap_or(0);
    let crit_warn = nv.get("critical_warning").and_then(Value::as_u64).unwrap_or(0);
    let unsafe_shutdowns = nv.get("unsafe_shutdowns").and_then(Value::as_u64).unwrap_or(0);
    // nvme-cli reports Kelvin in `temperature` (e.g. 310 -> 37 C) unless already Celsius.
    let temp_raw = nv.get("temperature").and_then(Value::as_i64);
    let temp_c = temp_raw.map(|t| if t > 200 { t - 273 } else { t });
    let poh = nv.get("power_on_hours").and_then(Value::as_u64);
    let power_cycles = nv.get("power_cycles").and_then(Value::as_u64);
    let bytes_read = nv.get("data_units_read").and_then(Value::as_u64).map(|u| u.saturating_mul(512_000));
    let bytes_written = nv.get("data_units_written").and_then(Value::as_u64).map(|u| u.saturating_mul(512_000));
    let (health_score, health_status) =
        compute_nvme_health(Some(crit_warn == 0), pct_used, media_errors, crit_warn, spare, spare_thresh);

    json!({
        "ok": true,
        "backend": "nvme-cli",
        "smartctl_installed": false,
        "install_hint": "sudo apt install smartmontools",
        "device": device,
        "protocol": "NVMe",
        "is_ssd": true,
        "smart_passed": crit_warn == 0,
        "health_score": health_score,
        "health_status": health_status,
        "temperature_c": temp_c,
        "power_on_hours": poh,
        "power_cycles": power_cycles,
        "bytes_read": bytes_read,
        "bytes_written": bytes_written,
        "critical": {
            "percentage_used": pct_used,
            "available_spare_pct": spare,
            "available_spare_thresh": spare_thresh,
            "media_errors": media_errors,
            "critical_warning": crit_warn,
            "unsafe_shutdowns": unsafe_shutdowns,
        },
        "attributes": [],
        "selftests": [],
        "supports_selftest": false,
    })
}

#[cfg(unix)]
fn handle_smart(query: &str) -> Value {
    let dev = query_param(query, "device").unwrap_or_default();
    if let Err(e) = validate_whole_disk_device(&dev) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    match call_helper(&HelperOp::DiskOp { action: DiskOp::SmartInfo { device: dev.clone() } }, 15) {
        Ok(res) => {
            let backend = res.get("backend").and_then(Value::as_str).unwrap_or("");
            if backend == "smartctl" {
                let via_sat = res.get("via_sat_bridge").and_then(Value::as_bool).unwrap_or(false);
                if let Some(raw) = res.get("raw") {
                    return json!({ "status": 200, "body": normalize_smartctl_json(raw, &dev, "smartctl", via_sat) });
                }
            }
            if backend == "nvme-cli" {
                if let Some(nl) = res.get("nvme_log") {
                    return json!({ "status": 200, "body": normalize_nvme_cli_log(nl, &dev) });
                }
            }
            let basic = res.get("basic").cloned().unwrap_or(json!({}));
            json!({
                "status": 200,
                "body": {
                    "ok": true,
                    "backend": "sysfs-basic",
                    "smartctl_installed": res.get("smartctl_installed").and_then(Value::as_bool).unwrap_or(false),
                    "install_hint": res.get("install_hint").and_then(Value::as_str).unwrap_or("sudo apt install smartmontools"),
                    "device": dev,
                    "protocol": "Unknown",
                    "model": basic.get("model").and_then(Value::as_str).unwrap_or(""),
                    "firmware": basic.get("firmware").and_then(Value::as_str).unwrap_or(""),
                    "is_ssd": basic.get("rotational").and_then(Value::as_bool).map(|r| !r),
                    "temperature_c": basic.get("temperature_c").and_then(Value::as_i64),
                    "smart_passed": null,
                    "health_score": null,
                    "health_status": "unknown",
                    "critical": {},
                    "attributes": [],
                    "selftests": [],
                    "supports_selftest": false,
                }
            })
        }
        Err(HelperErr::Unavailable(msg)) => json!({ "status": 503, "body": { "error": msg } }),
        Err(HelperErr::Rpc(msg)) => json!({ "status": 400, "body": { "error": msg } }),
    }
}

#[cfg(windows)]
fn handle_smart(query: &str) -> Value {
    let dev_raw = query_param(query, "device").unwrap_or_default();
    let num_str: String = dev_raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let disk_idx: u32 = num_str.parse().unwrap_or(0);

    // Optional full SMART via smartctl.exe if user installed smartmontools.
    let smartctl_candidates = [
        "smartctl.exe",
        r"C:\Program Files\smartmontools\bin\smartctl.exe",
    ];
    let pd_dev = format!("/dev/pd{disk_idx}");
    for bin in smartctl_candidates {
        if let Ok(out) = Command::new(bin).args(["-j", "-a", &pd_dev]).output() {
            if let Ok(raw) = serde_json::from_slice::<Value>(&out.stdout) {
                if raw.get("smart_status").is_some()
                    || raw.get("ata_smart_attributes").is_some()
                    || raw.get("nvme_smart_health_information_log").is_some()
                {
                    return json!({ "status": 200, "body": normalize_smartctl_json(&raw, &format!("Disk {disk_idx}"), "smartctl", false) });
                }
            }
        }
    }

    // Zero-install Windows fallback via Get-PhysicalDisk + Get-StorageReliabilityCounter.
    let ps = format!(r#"
$ErrorActionPreference = 'SilentlyContinue'
$pd = Get-PhysicalDisk | Where-Object {{ "$($_.DeviceId)" -eq '{disk_idx}' }} | Select-Object -First 1
if (-not $pd) {{ $pd = Get-PhysicalDisk | Select-Object -Index {disk_idx} }}
if (-not $pd) {{ '{{}}' | Write-Output; exit 0 }}
$rel = $pd | Get-StorageReliabilityCounter
[ordered]@{{
  model = "$($pd.FriendlyName)"
  serial = "$($pd.SerialNumber)"
  firmware = "$($pd.FirmwareVersion)"
  bus = "$($pd.BusType)"
  media = "$($pd.MediaType)"
  size_bytes = [int64]$pd.Size
  health = "$($pd.HealthStatus)"
  temp_c = if ($rel -and $rel.Temperature -gt 0) {{ [int]$rel.Temperature }} else {{ $null }}
  wear = if ($rel -and $null -ne $rel.Wear) {{ [int]$rel.Wear }} else {{ $null }}
  poh = if ($rel -and $null -ne $rel.PowerOnHours) {{ [int64]$rel.PowerOnHours }} else {{ $null }}
  read_errors = if ($rel -and $null -ne $rel.ReadErrorsTotal) {{ [int64]$rel.ReadErrorsTotal }} else {{ $null }}
  write_errors = if ($rel -and $null -ne $rel.WriteErrorsTotal) {{ [int64]$rel.WriteErrorsTotal }} else {{ $null }}
  read_uncorr = if ($rel -and $null -ne $rel.ReadErrorsUncorrected) {{ [int64]$rel.ReadErrorsUncorrected }} else {{ $null }}
}} | ConvertTo-Json -Compress
"#);
    let parsed = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .unwrap_or_else(|| json!({}));

    let health_str = parsed.get("health").and_then(Value::as_str).unwrap_or("");
    let wear = parsed.get("wear").and_then(Value::as_u64);
    let uncorr = parsed.get("read_uncorr").and_then(Value::as_u64).unwrap_or(0);
    let passed = if health_str.eq_ignore_ascii_case("Healthy") {
        Some(true)
    } else if health_str.eq_ignore_ascii_case("Unhealthy") {
        Some(false)
    } else {
        None
    };
    let (score, status) = if passed.is_some() || wear.is_some() {
        compute_ata_health(passed, 0, uncorr, 0, 0, 0, wear)
    } else {
        (0, "unknown")
    };
    let media = parsed.get("media").and_then(Value::as_str).unwrap_or("");

    json!({
        "status": 200,
        "body": {
            "ok": true,
            "backend": "windows-storage",
            "smartctl_installed": false,
            "install_hint": "winget install smartmontools",
            "device": format!("Disk {disk_idx}"),
            "protocol": parsed.get("bus").and_then(Value::as_str).unwrap_or("Unknown"),
            "model": parsed.get("model").and_then(Value::as_str).unwrap_or(""),
            "serial": parsed.get("serial").and_then(Value::as_str).unwrap_or(""),
            "firmware": parsed.get("firmware").and_then(Value::as_str).unwrap_or(""),
            "capacity_bytes": parsed.get("size_bytes").and_then(Value::as_u64),
            "is_ssd": media.eq_ignore_ascii_case("SSD"),
            "smart_passed": passed,
            "health_score": if status == "unknown" { Value::Null } else { json!(score) },
            "health_status": status,
            "temperature_c": parsed.get("temp_c").and_then(Value::as_i64),
            "power_on_hours": parsed.get("poh").and_then(Value::as_u64),
            "power_cycles": null,
            "critical": {
                "percentage_used": wear,
                "reported_uncorrectable": parsed.get("read_uncorr").and_then(Value::as_u64),
                "read_errors_total": parsed.get("read_errors").and_then(Value::as_u64),
                "write_errors_total": parsed.get("write_errors").and_then(Value::as_u64),
            },
            "attributes": [],
            "selftests": [],
            "supports_selftest": false,
        }
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": storage_overview() }),
        ("GET", "/layout") => handle_layout(query),
        ("GET", "/smart") => handle_smart(query),
        ("POST", "/smart/selftest") => {
            let device = body.get("device").and_then(Value::as_str).unwrap_or("").trim();
            let kind_s = body.get("kind").and_then(Value::as_str).unwrap_or("short").trim().to_ascii_lowercase();
            if let Err(e) = validate_whole_disk_device(device) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            let kind = match kind_s.as_str() {
                "short" => SmartSelfTestKind::Short,
                "long" => SmartSelfTestKind::Long,
                _ => return json!({ "status": 400, "body": { "error": "kind must be 'short' or 'long'" } }),
            };
            dispatch_disk_op(DiskOp::SmartSelfTest { device: device.into(), kind }, 20)
        }
        ("POST", "/mount") => {
            let device = body.get("device").and_then(Value::as_str).unwrap_or("").trim();
            let target = body.get("target").and_then(Value::as_str).unwrap_or("").trim();
            if let Err(e) = validate_block_device(device).and_then(|_| validate_mount_target(target)) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_disk_op(DiskOp::Mount { device: device.into(), target: target.into() }, 20)
        }
        ("POST", "/unmount") => {
            let target = body.get("target").and_then(Value::as_str).unwrap_or("").trim();
            if target.is_empty() || is_protected_mount_point(target) {
                return json!({ "status": 400, "body": { "error": "refusing to unmount protected or empty mount point" } });
            }
            dispatch_disk_op(DiskOp::Unmount { target: target.into() }, 20)
        }
        ("POST", "/fstab/add") => {
            let uuid = body.get("uuid").and_then(Value::as_str).unwrap_or("").trim();
            let target = body.get("target").and_then(Value::as_str).unwrap_or("").trim();
            let fs_type = body.get("fs_type").and_then(Value::as_str).unwrap_or("").trim();
            let options = body.get("options").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            if let Err(e) = validate_fstab_uuid(uuid)
                .and_then(|_| validate_mount_target(target))
                .and_then(|_| validate_fstab_fs_type(fs_type))
                .and_then(|_| if let Some(o) = options { validate_fstab_options(o) } else { Ok(()) })
            {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_disk_op(
                DiskOp::FstabAdd {
                    uuid: uuid.into(),
                    target: target.into(),
                    fs_type: fs_type.into(),
                    options: options.map(str::to_string),
                },
                15,
            )
        }
        ("POST", "/fstab/remove") => {
            let needle = body.get("uuid_or_target").and_then(Value::as_str).unwrap_or("").trim();
            if needle.is_empty() || needle.contains(char::is_whitespace) || (needle.starts_with('/') && is_protected_mount_point(needle)) {
                return json!({ "status": 400, "body": { "error": "invalid or protected fstab target" } });
            }
            dispatch_disk_op(DiskOp::FstabRemove { uuid_or_target: needle.into() }, 15)
        }
        ("POST", "/label") => {
            let device = body.get("device").and_then(Value::as_str).unwrap_or("").trim();
            let fs_type = body.get("fs_type").and_then(Value::as_str).unwrap_or("").trim();
            let label = body.get("label").and_then(Value::as_str).unwrap_or("");
            if let Err(e) = split_partition_device(device)
                .and_then(|_| validate_fstab_fs_type(fs_type))
                .and_then(|_| validate_fs_label(fs_type, label))
            {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_disk_op(
                DiskOp::SetLabel {
                    device: device.into(),
                    fs_type: fs_type.into(),
                    label: label.into(),
                },
                20,
            )
        }
        ("POST", "/partition/create") => {
            let disk = body.get("disk").and_then(Value::as_str).unwrap_or("").trim();
            let start_bytes = body.get("start_bytes").and_then(Value::as_u64).unwrap_or(0);
            let end_bytes = body.get("end_bytes").and_then(Value::as_u64).unwrap_or(0);
            if let Err(e) = validate_whole_disk_device(disk) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            let fs_type = match body.get("fs_type").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                Some(raw) => match parse_fs_type(raw) {
                    Ok(ft) => Some(ft),
                    Err(e) => return json!({ "status": 400, "body": { "error": e } }),
                },
                None => None,
            };
            dispatch_disk_op(
                DiskOp::CreatePartition {
                    disk: disk.into(),
                    start_bytes,
                    end_bytes,
                    fs_type,
                },
                30,
            )
        }
        ("POST", "/partition/format") => {
            let device = body.get("device").and_then(Value::as_str).unwrap_or("").trim();
            let confirm = body.get("confirm_name").and_then(Value::as_str).unwrap_or("");
            let fs_raw = body.get("fs_type").and_then(Value::as_str).unwrap_or("");
            let label = body.get("label").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            if let Err(e) = split_partition_device(device) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            if let Err(e) = require_confirm_name(device, confirm) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            let fs_type = match parse_fs_type(fs_raw) {
                Ok(ft) => ft,
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            };
            if let Some(l) = label {
                if let Err(e) = validate_fs_label(fs_type.as_str(), l) {
                    return json!({ "status": 400, "body": { "error": e } });
                }
            }
            dispatch_disk_op(
                DiskOp::FormatPartition {
                    device: device.into(),
                    fs_type,
                    label: label.map(str::to_string),
                },
                90,
            )
        }
        ("POST", "/partition/delete") => {
            let device = body.get("device").and_then(Value::as_str).unwrap_or("").trim();
            let confirm = body.get("confirm_name").and_then(Value::as_str).unwrap_or("");
            if let Err(e) = split_partition_device(device) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            if let Err(e) = require_confirm_name(device, confirm) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_disk_op(DiskOp::DeletePartition { device: device.into() }, 30)
        }
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({ "ok": true, "id": "storage", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })),
                error: None,
            },
            "core.health" => RpcResponse { id: req.id, result: Some(json!({ "status": "ok" })), error: None },
            "core.shutdown" => { should_exit = true; RpcResponse { id: req.id, result: Some(json!({ "ok": true })), error: None } }
            "http" => RpcResponse { id: req.id, result: Some(handle_http(&req.params)), error: None },
            other => RpcResponse { id: req.id, result: None, error: Some(RpcError { code: -32601, message: format!("unknown method: {other}") }) },
        };
        if encode_frame(&mut writer, &resp).is_err() || should_exit {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsblk_flattens_unmounted_ntfs_and_preserves_tree() {
        let sample = json!([
            {
                "name": "sda",
                "path": "/dev/sda",
                "type": "disk",
                "size": 240057409536u64,
                "fstype": null,
                "label": null,
                "uuid": null,
                "mountpoint": null,
                "mountpoints": [null],
                "model": "KINGSTON SA400",
                "rota": false,
                "tran": "sata",
                "children": [
                    {
                        "name": "sda1",
                        "path": "/dev/sda1",
                        "type": "part",
                        "size": 536870912u64,
                        "fstype": "vfat",
                        "label": "EFI",
                        "uuid": "ABCD-1234",
                        "mountpoint": "/boot/efi",
                        "mountpoints": ["/boot/efi"],
                        "model": null,
                        "rota": false,
                        "tran": null
                    },
                    {
                        "name": "sda2",
                        "path": "/dev/sda2",
                        "type": "part",
                        "size": 4294967296u64,
                        "fstype": "swap",
                        "label": null,
                        "uuid": "SWAP-1",
                        "mountpoint": null,
                        "mountpoints": [null],
                        "model": null,
                        "rota": false,
                        "tran": null
                    },
                    {
                        "name": "sda3",
                        "path": "/dev/sda3",
                        "type": "part",
                        "size": 185000000000u64,
                        "fstype": "ntfs",
                        "label": "ExTra Storage",
                        "uuid": "NTFS-UUID-1",
                        "mountpoint": null,
                        "mountpoints": [null],
                        "model": null,
                        "rota": null,
                        "tran": null
                    },
                    {
                        "name": "sda4",
                        "path": "/dev/sda4",
                        "type": "part",
                        "size": 49520571392u64,
                        "fstype": "ext4",
                        "label": "root",
                        "uuid": "EXT4-1",
                        "mountpoint": "/",
                        "mountpoints": ["/"],
                        "model": null,
                        "rota": false,
                        "tran": null
                    }
                ]
            },
            {
                "name": "sr0",
                "path": "/dev/sr0",
                "type": "rom",
                "size": 1073741312u64,
                "fstype": null,
                "label": null,
                "uuid": null,
                "mountpoint": null,
                "mountpoints": [null],
                "model": "DVD-RW",
                "rota": true,
                "tran": "sata"
            }
        ]);

        let (devices, unmounted) = process_lsblk_devices(sample.as_array().unwrap());
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0]["children"].as_array().unwrap().len(), 4);
        assert_eq!(devices[0]["unmounted"], false);
        assert_eq!(devices[0]["children"][0]["unmounted"], false);
        assert_eq!(devices[0]["children"][1]["unmounted"], false);
        assert_eq!(devices[0]["children"][2]["unmounted"], true);
        assert_eq!(devices[0]["children"][2]["label"], "ExTra Storage");

        assert_eq!(unmounted.len(), 1);
        let u = &unmounted[0];
        assert_eq!(u["path"], "/dev/sda3");
        assert_eq!(u["name"], "sda3");
        assert_eq!(u["dev_type"], "part");
        assert_eq!(u["size_bytes"], 185000000000u64);
        assert_eq!(u["fstype"], "ntfs");
        assert_eq!(u["label"], "ExTra Storage");
        assert_eq!(u["uuid"], "NTFS-UUID-1");
        assert_eq!(u["model"], "KINGSTON SA400");
        assert_eq!(u["bus"], "sata");
        assert_eq!(u["rotational"], false);
        assert_eq!(u["parent_disk"], "/dev/sda");
    }

    #[test]
    fn lsblk_handles_nested_crypt_lvm_and_missing_mountpoints_col() {
        let sample = json!([
            {
                "name": "nvme0n1",
                "type": "disk",
                "size": "500107862016",
                "rota": "0",
                "tran": "nvme",
                "children": [
                    {
                        "name": "nvme0n1p1",
                        "type": "part",
                        "size": 500000000000u64,
                        "fstype": "crypto_LUKS",
                        "mountpoint": null,
                        "children": [
                            {
                                "name": "cryptdata",
                                "type": "crypt",
                                "size": 499990000000u64,
                                "fstype": "ext4",
                                "label": "Archive",
                                "mountpoint": null
                            }
                        ]
                    }
                ]
            },
            {
                "name": "sdb",
                "path": "/dev/sdb",
                "type": "disk",
                "size": 64000000000u64,
                "fstype": "exfat",
                "label": "USB Drive",
                "mountpoint": null,
                "tran": "usb"
            }
        ]);

        let (_devices, unmounted) = process_lsblk_devices(sample.as_array().unwrap());
        assert_eq!(unmounted.len(), 2);
        assert_eq!(unmounted[0]["path"], "/dev/cryptdata");
        assert_eq!(unmounted[0]["parent_disk"], "/dev/nvme0n1");
        assert_eq!(unmounted[0]["bus"], "nvme");
        assert_eq!(unmounted[0]["rotational"], false);
        assert_eq!(unmounted[1]["path"], "/dev/sdb");
        assert_eq!(unmounted[1]["fstype"], "exfat");
        assert_eq!(unmounted[1]["bus"], "usb");
    }

    #[test]
    fn df_preserves_spaces_and_classifies_virtual_mounts() {
        let sample = "\
Filesystem     Type     1B-blocks        Used    Available Capacity Mounted on
/dev/sda4      ext4   49520571392 20000000000  27000000000      43% /
/dev/sda3      ntfs3 185000000000 50000000000 135000000000      28% /run/media/user/ExTra Storage
tmpfs          tmpfs   8000000000     1000000   7999000000       1% /run
udev           devtmpfs 7900000000          0   7900000000       0% /dev
";
        let rows = parse_df_output(sample);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["mount"], "/");
        assert_eq!(rows[0]["virtual"], false);
        assert_eq!(rows[1]["mount"], "/run/media/user/ExTra Storage");
        assert_eq!(rows[1]["virtual"], false);
        assert_eq!(rows[2]["mount"], "/run");
        assert_eq!(rows[2]["virtual"], true);
        assert_eq!(rows[3]["mount"], "/dev");
        assert_eq!(rows[3]["virtual"], true);
    }

    #[test]
    fn normalizes_nvme_and_degrading_sata_smartctl_json() {
        let nvme = json!({
            "device": { "protocol": "NVMe" },
            "model_name": "Samsung SSD 980 PRO 1TB",
            "serial_number": "S5P2NG0R",
            "firmware_version": "5B2QGXA7",
            "user_capacity": { "bytes": 1000204886016u64 },
            "smart_status": { "passed": true },
            "temperature": { "current": 38 },
            "power_on_time": { "hours": 4210 },
            "power_cycle_count": 312,
            "nvme_smart_health_information_log": {
                "critical_warning": 0,
                "temperature": 38,
                "available_spare": 100,
                "available_spare_threshold": 10,
                "percentage_used": 4,
                "data_units_read": 100000,
                "data_units_written": 80000,
                "power_cycles": 312,
                "power_on_hours": 4210,
                "unsafe_shutdowns": 3,
                "media_errors": 0
            },
            "nvme_self_test_log": { "table": [] }
        });
        let n = normalize_smartctl_json(&nvme, "/dev/nvme0n1", "smartctl", false);
        assert_eq!(n["health_score"], 96);
        assert_eq!(n["health_status"], "good");
        assert_eq!(n["protocol"], "NVMe");
        assert_eq!(n["temperature_c"], 38);
        assert_eq!(n["bytes_written"], 80000u64 * 512_000u64);

        let sata_bad = json!({
            "device": { "protocol": "ATA" },
            "model_name": "WDC WD10EZEX",
            "rotation_rate": 7200,
            "smart_status": { "passed": true },
            "ata_smart_attributes": {
                "table": [
                    { "id": 5, "name": "Reallocated_Sector_Ct", "value": 195, "worst": 195, "thresh": 140, "raw": { "value": 8, "string": "8" } },
                    { "id": 9, "name": "Power_On_Hours", "value": 80, "worst": 80, "thresh": 0, "raw": { "value": 14500, "string": "14500" } },
                    { "id": 12, "name": "Power_Cycle_Count", "value": 99, "worst": 99, "thresh": 0, "raw": { "value": 900, "string": "900" } },
                    { "id": 194, "name": "Temperature_Celsius", "value": 112, "worst": 95, "thresh": 0, "raw": { "value": 36, "string": "36 (Min/Max 20/48)" } },
                    { "id": 197, "name": "Current_Pending_Sector", "value": 199, "worst": 199, "thresh": 0, "raw": { "value": 4, "string": "4" } },
                    { "id": 199, "name": "UDMA_CRC_Error_Count", "value": 200, "worst": 200, "thresh": 0, "raw": { "value": 10, "string": "10" } }
                ]
            }
        });
        let s = normalize_smartctl_json(&sata_bad, "/dev/sda", "smartctl", true);
        // 100 - (10+8) [realloc] - (15+12) [pending] - 2 [10 crc] = 53 (caution)
        assert_eq!(s["health_score"], 53);
        assert_eq!(s["health_status"], "caution");
        assert_eq!(s["temperature_c"], 36);
        assert_eq!(s["power_on_hours"], 14500);
        assert_eq!(s["via_sat_bridge"], true);
        assert_eq!(s["attributes"].as_array().unwrap().len(), 6);
        let pend = s["attributes"].as_array().unwrap().iter().find(|a| a["id"] == 197).unwrap();
        assert_eq!(pend["status"], "crit");
    }
}
