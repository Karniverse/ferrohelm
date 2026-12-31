//! Standalone FerroHelm external module: `storage`.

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

    query(COLS_FULL)
        .or_else(|| query(COLS_FALLBACK))
        .unwrap_or_default()
}

#[cfg(unix)]
fn storage_overview() -> Value {
    let raw_devices = run_lsblk();
    let (devices, unmounted) = process_lsblk_devices(&raw_devices);

    let fstab = std::fs::read_to_string("/etc/fstab").unwrap_or_default();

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
        "volumes": mounts,
        "unmounted": unmounted,
        "devices": devices,
        "fstab": fstab,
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
        "volumes": volumes,
        "unmounted": unmounted,
        "devices": devices,
        "fstab": "",
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": storage_overview() }),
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
}
