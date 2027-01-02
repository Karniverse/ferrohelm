//! Live system telemetry over SSE (`/api/vitals/stream`) + one-shot snapshot fallback
//! (`/api/vitals/snapshot`). Zero polling when no client is connected.

use crate::state::{AppState, unix_ms};
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use serde::Serialize;
use std::convert::Infallible;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
#[cfg(not(unix))]
use sysinfo::Disks;
use sysinfo::{Components, CpuRefreshKind, MemoryRefreshKind, Networks, RefreshKind, System};
use tokio::sync::mpsc;

#[derive(Serialize)]
struct DiskEntry {
    name: String,
    mount_point: String,
    file_system: String,
    available_bytes: u64,
    total_bytes: u64,
}

#[derive(Clone, Serialize)]
struct ThermalSensor {
    id: String,
    label: String,
    category: &'static str,
    temp_c: f32,
    max_c: Option<f32>,
    crit_c: Option<f32>,
    source: &'static str,
}

#[derive(Clone, Serialize)]
struct FanSensor {
    id: String,
    label: String,
    category: &'static str,
    rpm: Option<u32>,
    percent: Option<u8>,
    source: &'static str,
}

#[derive(Serialize)]
struct VitalsPayload {
    timestamp_unix_ms: u64,
    cpu_usage_percent: f32,
    core_usage: Vec<f32>,
    memory_used_bytes: u64,
    memory_total_bytes: u64,
    swap_used_bytes: u64,
    swap_total_bytes: u64,
    load_avg: [f64; 3],
    uptime_secs: u64,
    net_rx_bps: u64,
    net_tx_bps: u64,
    disks: Vec<DiskEntry>,
    temperatures_c: Vec<(String, f32)>,
    thermal_sensors: Vec<ThermalSensor>,
    fans: Vec<FanSensor>,
}

fn classify_thermal(chip: &str, label: &str) -> &'static str {
    let hay = format!("{chip} {label}").to_ascii_lowercase();
    if ["gpu", "nvidia", "amdgpu", "radeon", "i915", "nouveau", "mali", "panfrost", "v3d", "video"]
        .iter()
        .any(|k| hay.contains(k))
        || chip.eq_ignore_ascii_case("xe")
    {
        "GPU"
    } else if ["nvme", "drivetemp", "hdd", "ssd", "sata", "ata", "disk", "composite"]
        .iter()
        .any(|k| hay.contains(k))
    {
        "Storage"
    } else if ["coretemp", "k10temp", "zenpower", "cpu", "package", "tctl", "tdie", "soc", "cluster", "core "]
        .iter()
        .any(|k| hay.contains(k))
    {
        "CPU"
    } else if ["bat", "power_supply", "charger"].iter().any(|k| hay.contains(k)) {
        "Battery"
    } else if [
        "pch", "chipset", "motherboard", "mainboard", "vrm", "mosfet", "ddr", "dimm", "ram",
        "mem", "acpitz", "thinkpad", "ambient", "system", "board", "wifi", "iwlwifi", "phy",
    ]
    .iter()
    .any(|k| hay.contains(k))
    {
        "Board"
    } else {
        "Other"
    }
}

fn classify_fan(chip: &str, label: &str) -> &'static str {
    let hay = format!("{chip} {label}").to_ascii_lowercase();
    if ["gpu", "nvidia", "amdgpu", "radeon", "nouveau", "i915", "video", "vga"]
        .iter()
        .any(|k| hay.contains(k))
        || chip.eq_ignore_ascii_case("xe")
    {
        "GPU"
    } else if ["cpu", "pump", "aio", "processor", "thinkpad", "dell_smm"]
        .iter()
        .any(|k| hay.contains(k))
    {
        "CPU"
    } else if ["sys", "case", "cha", "chassis", "rear", "front", "top", "bottom", "intake", "exhaust", "fan"]
        .iter()
        .any(|k| hay.contains(k))
    {
        "Chassis"
    } else {
        "Other"
    }
}

fn parse_nvidia_smi_csv(raw: &str) -> (Vec<ThermalSensor>, Vec<FanSensor>) {
    let mut temps = Vec::new();
    let mut fans = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 3 {
            continue;
        }
        let idx = cols[0];
        let name = if cols[1].is_empty() { "NVIDIA GPU" } else { cols[1] };
        if let Ok(t) = cols[2].parse::<f32>() {
            if t.is_finite() && t > 0.0 && t < 130.0 {
                temps.push(ThermalSensor {
                    id: format!("nvidia:{idx}:temp"),
                    label: name.to_string(),
                    category: "GPU",
                    temp_c: t,
                    max_c: Some(80.0),
                    crit_c: Some(90.0),
                    source: "nvidia-smi",
                });
            }
        }
        if let Some(fan_s) = cols.get(3) {
            if let Ok(pct) = fan_s.parse::<f32>() {
                if pct.is_finite() && (0.0..=100.0).contains(&pct) {
                    fans.push(FanSensor {
                        id: format!("nvidia:{idx}:fan"),
                        label: format!("{name} Fan"),
                        category: "GPU",
                        rpm: None,
                        percent: Some(pct.round() as u8),
                        source: "nvidia-smi",
                    });
                }
            }
        }
    }
    (temps, fans)
}

fn probe_nvidia_smi_cached() -> (Vec<ThermalSensor>, Vec<FanSensor>) {
    static BIN: OnceLock<Option<String>> = OnceLock::new();
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<ThermalSensor>, Vec<FanSensor>)>>> =
        OnceLock::new();

    let bin_opt = BIN.get_or_init(|| {
        #[cfg(unix)]
        let candidates = ["/usr/bin/nvidia-smi", "/usr/local/bin/nvidia-smi", "nvidia-smi"];
        #[cfg(windows)]
        let candidates = [r"C:\Windows\System32\nvidia-smi.exe", "nvidia-smi.exe"];
        for c in candidates {
            if std::path::Path::new(c).is_file() {
                return Some(c.to_string());
            }
        }
        None
    });
    let Some(bin) = bin_opt else {
        return (Vec::new(), Vec::new());
    };

    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(g) = cache.lock() {
        if let Some((ts, ref t, ref f)) = *g {
            if ts.elapsed() < Duration::from_secs(5) {
                return (t.clone(), f.clone());
            }
        }
    }
    let res = Command::new(bin)
        .args([
            "--query-gpu=index,name,temperature.gpu,fan.speed",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_nvidia_smi_csv(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    if let Ok(mut g) = cache.lock() {
        *g = Some((Instant::now(), res.0.clone(), res.1.clone()));
    }
    res
}

#[cfg(unix)]
fn collect_sensors_unix(comps: &Components) -> (Vec<ThermalSensor>, Vec<FanSensor>) {
    let mut thermals: Vec<ThermalSensor> = Vec::new();
    let mut fans: Vec<FanSensor> = Vec::new();
    let mut seen_labels = std::collections::HashSet::<String>::new();

    let read_trim = |p: &std::path::Path| -> Option<String> {
        std::fs::read_to_string(p)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let read_mdeg = |p: &std::path::Path| -> Option<f32> {
        let v = read_trim(p)?.parse::<f32>().ok()?;
        let c = v / 1000.0;
        if c.is_finite() && c > 0.0 && c < 150.0 { Some(c) } else { None }
    };

    if let Ok(rd) = std::fs::read_dir("/sys/class/hwmon") {
        let mut hw_dirs: Vec<_> = rd.flatten().collect();
        hw_dirs.sort_by_key(|e| e.file_name());
        for ent in hw_dirs {
            let dir = ent.path();
            let hw_id = ent.file_name().to_string_lossy().into_owned();
            let chip = read_trim(&dir.join("name")).unwrap_or_else(|| hw_id.clone());
            let Ok(files) = std::fs::read_dir(&dir) else { continue };
            let mut names: Vec<String> = files
                .flatten()
                .map(|f| f.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();

            for fname in &names {
                if let Some(num) = fname.strip_prefix("temp").and_then(|s| s.strip_suffix("_input")) {
                    if !num.bytes().all(|b| b.is_ascii_digit()) { continue; }
                    let Some(temp_c) = read_mdeg(&dir.join(fname)) else { continue };
                    let sub_lbl = read_trim(&dir.join(format!("temp{num}_label")));
                    let label = match sub_lbl {
                        Some(ref s) if !s.is_empty() => format!("{chip} · {s}"),
                        _ => format!("{chip} temp{num}"),
                    };
                    let max_c = read_mdeg(&dir.join(format!("temp{num}_max")));
                    let crit_c = read_mdeg(&dir.join(format!("temp{num}_crit")));
                    let category = classify_thermal(&chip, &label);
                    seen_labels.insert(chip.to_ascii_lowercase());
                    seen_labels.insert(label.to_ascii_lowercase());
                    thermals.push(ThermalSensor {
                        id: format!("{hw_id}:temp{num}"),
                        label,
                        category,
                        temp_c,
                        max_c,
                        crit_c,
                        source: "hwmon",
                    });
                } else if let Some(num) = fname.strip_prefix("fan").and_then(|s| s.strip_suffix("_input")) {
                    if !num.bytes().all(|b| b.is_ascii_digit()) { continue; }
                    let Ok(rpm) = read_trim(&dir.join(fname)).and_then(|s| s.parse::<u32>().ok()).ok_or(()) else {
                        continue;
                    };
                    if rpm > 25_000 { continue; }
                    let sub_lbl = read_trim(&dir.join(format!("fan{num}_label")));
                    let label = match sub_lbl {
                        Some(ref s) if !s.is_empty() => format!("{chip} · {s}"),
                        _ => format!("{chip} Fan {num}"),
                    };
                    let pct = read_trim(&dir.join(format!("pwm{num}")))
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|&v| v <= 255)
                        .map(|v| ((v * 100) / 255) as u8);
                    let category = classify_fan(&chip, &label);
                    fans.push(FanSensor {
                        id: format!("{hw_id}:fan{num}"),
                        label,
                        category,
                        rpm: Some(rpm),
                        percent: pct,
                        source: "hwmon",
                    });
                }
            }
        }
    }

    // Supplement with /sys/class/thermal/thermal_zone* (essential on ARM SBCs like Orange Pi Zero 2W).
    if let Ok(rd) = std::fs::read_dir("/sys/class/thermal") {
        let mut zones: Vec<_> = rd
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
            .collect();
        zones.sort_by_key(|e| e.file_name());
        for ent in zones {
            let dir = ent.path();
            let zid = ent.file_name().to_string_lossy().into_owned();
            let ztype = read_trim(&dir.join("type")).unwrap_or_else(|| zid.clone());
            if seen_labels.contains(&ztype.to_ascii_lowercase()) {
                continue;
            }
            if let Some(temp_c) = read_mdeg(&dir.join("temp")) {
                let category = classify_thermal(&ztype, &ztype);
                thermals.push(ThermalSensor {
                    id: zid,
                    label: ztype,
                    category,
                    temp_c,
                    max_c: None,
                    crit_c: None,
                    source: "thermal_zone",
                });
            }
        }
    }

    let (nv_t, nv_f) = probe_nvidia_smi_cached();
    thermals.extend(nv_t);
    fans.extend(nv_f);

    if thermals.is_empty() {
        for (i, c) in comps.iter().enumerate() {
            if let Some(t) = c.temperature().filter(|t| t.is_finite() && *t > 0.0 && *t < 150.0) {
                let lbl = c.label().to_string();
                let cat = classify_thermal(&lbl, &lbl);
                thermals.push(ThermalSensor {
                    id: format!("sysinfo:{i}"),
                    label: lbl,
                    category: cat,
                    temp_c: t,
                    max_c: c.critical(),
                    crit_c: c.critical(),
                    source: "sysinfo",
                });
            }
        }
    }

    (thermals, fans)
}

#[cfg(not(unix))]
fn probe_windows_wmi_cached() -> (Vec<ThermalSensor>, Vec<FanSensor>) {
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<ThermalSensor>, Vec<FanSensor>)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(g) = cache.lock() {
        if let Some((ts, ref t, ref f)) = *g {
            if ts.elapsed() < Duration::from_secs(10) {
                return (t.clone(), f.clone());
            }
        }
    }

    // Check LibreHardwareMonitor / OpenHardwareMonitor (if running) + built-in ACPI thermal zones.
    let ps = r#"
$ErrorActionPreference = 'SilentlyContinue'
$temps = @()
$fans = @()
foreach ($ns in @('root\LibreHardwareMonitor', 'root\OpenHardwareMonitor')) {
  $sensors = Get-CimInstance -Namespace $ns -ClassName Sensor
  if ($sensors) {
    foreach ($s in $sensors) {
      if ($s.SensorType -eq 'Temperature' -and $null -ne $s.Value -and $s.Value -gt 0 -and $s.Value -lt 150) {
        $temps += [ordered]@{ id = "$($s.Identifier)"; label = "$($s.Name)"; parent = "$($s.Parent)"; value = [double]$s.Value; src = 'lhm' }
      } elseif ($s.SensorType -eq 'Fan' -and $null -ne $s.Value -and $s.Value -ge 0 -and $s.Value -lt 25000) {
        $fans += [ordered]@{ id = "$($s.Identifier)"; label = "$($s.Name)"; parent = "$($s.Parent)"; rpm = [int][math]::Round($s.Value); src = 'lhm' }
      }
    }
    break
  }
}
if ($temps.Count -eq 0) {
  foreach ($z in @(Get-CimInstance -Namespace 'root\wmi' -ClassName MSAcpi_ThermalZoneTemperature)) {
    if ($z.CurrentTemperature -gt 2732) {
      $c = ($z.CurrentTemperature / 10.0) - 273.15
      if ($c -gt 0 -and $c -lt 150) {
        $temps += [ordered]@{ id = "$($z.InstanceName)"; label = "$($z.InstanceName)"; parent = 'acpi'; value = [math]::Round($c, 1); src = 'acpi' }
      }
    }
  }
}
[ordered]@{ temps = $temps; fans = $fans } | ConvertTo-Json -Depth 4 -Compress
"#;
    let parsed = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<serde_json::Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .unwrap_or_default();

    let mut t_out = Vec::new();
    let mut f_out = Vec::new();
    if let Some(arr) = parsed.get("temps").and_then(|v| v.as_array()) {
        for item in arr {
            let lbl = item.get("label").and_then(|v| v.as_str()).unwrap_or("Temp");
            let parent = item.get("parent").and_then(|v| v.as_str()).unwrap_or("");
            let val = item.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let src = if item.get("src").and_then(|v| v.as_str()) == Some("lhm") { "lhm" } else { "acpi" };
            let cat = classify_thermal(parent, lbl);
            t_out.push(ThermalSensor {
                id: item.get("id").and_then(|v| v.as_str()).unwrap_or(lbl).to_string(),
                label: lbl.to_string(),
                category: cat,
                temp_c: val,
                max_c: None,
                crit_c: None,
                source: src,
            });
        }
    }
    if let Some(arr) = parsed.get("fans").and_then(|v| v.as_array()) {
        for item in arr {
            let lbl = item.get("label").and_then(|v| v.as_str()).unwrap_or("Fan");
            let parent = item.get("parent").and_then(|v| v.as_str()).unwrap_or("");
            let rpm = item.get("rpm").and_then(|v| v.as_u64()).map(|n| n as u32);
            let cat = classify_fan(parent, lbl);
            f_out.push(FanSensor {
                id: item.get("id").and_then(|v| v.as_str()).unwrap_or(lbl).to_string(),
                label: lbl.to_string(),
                category: cat,
                rpm,
                percent: None,
                source: "lhm",
            });
        }
    }
    if let Ok(mut g) = cache.lock() {
        *g = Some((Instant::now(), t_out.clone(), f_out.clone()));
    }
    (t_out, f_out)
}

#[cfg(not(unix))]
fn collect_sensors_windows(comps: &Components) -> (Vec<ThermalSensor>, Vec<FanSensor>) {
    let mut thermals = Vec::new();
    let mut fans = Vec::new();
    let (nv_t, nv_f) = probe_nvidia_smi_cached();
    let (wmi_t, wmi_f) = probe_windows_wmi_cached();
    thermals.extend(wmi_t);
    thermals.extend(nv_t);
    fans.extend(wmi_f);
    fans.extend(nv_f);
    if thermals.is_empty() {
        for (i, c) in comps.iter().enumerate() {
            if let Some(t) = c.temperature().filter(|t| t.is_finite() && *t > 0.0 && *t < 150.0) {
                let lbl = c.label().to_string();
                let cat = classify_thermal(&lbl, &lbl);
                thermals.push(ThermalSensor {
                    id: format!("sysinfo:{i}"),
                    label: lbl,
                    category: cat,
                    temp_c: t,
                    max_c: c.critical(),
                    crit_c: c.critical(),
                    source: "sysinfo",
                });
            }
        }
    }
    (thermals, fans)
}

#[inline]
fn fin32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[inline]
fn fin64(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

fn new_light_system() -> System {
    // Only refresh CPU + memory — avoids scanning every /proc/<pid> directory on Linux.
    System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything()),
    )
}

struct StreamGuard(AppState);
impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.active_streams.fetch_sub(1, Ordering::Relaxed);
        self.0.touch();
    }
}

#[cfg(unix)]
fn unescape_mount_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            if let Ok(oct) = std::str::from_utf8(&bytes[i + 1..i + 4]) {
                if let Ok(code) = u8::from_str_radix(oct, 8) {
                    out.push(code as char);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Lists real local Linux mounts by parsing `/proc/self/mounts` and **skipping**
/// `autofs`, network, and virtual filesystems so `statvfs()` never blocks in `autofs_wait`.
#[cfg(unix)]
fn collect_disks_unix() -> Vec<DiskEntry> {
    use std::ffi::CString;
    let Ok(raw) = std::fs::read_to_string("/proc/self/mounts") else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let (Some(dev), Some(raw_mp), Some(fstype)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let skip_fs = matches!(
            fstype,
            "autofs"
                | "proc"
                | "sysfs"
                | "devtmpfs"
                | "devpts"
                | "cgroup"
                | "cgroup2"
                | "pstore"
                | "bpf"
                | "tracefs"
                | "debugfs"
                | "securityfs"
                | "mqueue"
                | "hugetlbfs"
                | "configfs"
                | "fusectl"
                | "nsfs"
                | "efivarfs"
                | "ramfs"
                | "rpc_pipefs"
                | "nfs"
                | "nfs4"
                | "cifs"
                | "smbfs"
                | "sshfs"
                | "fuse.gvfsd-fuse"
                | "fuse.portal"
                | "squashfs"
                | "overlay"
                | "binfmt_misc"
                | "tmpfs"
        );
        if skip_fs {
            continue;
        }
        let mp = unescape_mount_path(raw_mp);
        if mp.starts_with("/proc/")
            || mp.starts_with("/sys/")
            || mp.starts_with("/run/credentials/")
            || !seen.insert(mp.clone())
        {
            continue;
        }
        let Ok(c_mp) = CString::new(mp.as_str()) else {
            continue;
        };
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c_mp.as_ptr(), &mut stat) } != 0 {
            continue;
        }
        let frsize = stat.f_frsize as u64;
        let total = (stat.f_blocks as u64).saturating_mul(frsize);
        let avail = (stat.f_bavail as u64).saturating_mul(frsize);
        if total == 0 {
            continue;
        }
        out.push(DiskEntry {
            name: dev.to_string(),
            mount_point: mp,
            file_system: fstype.to_string(),
            available_bytes: avail,
            total_bytes: total,
        });
    }
    out
}

fn collect(
    sys: &mut System,
    #[cfg(not(unix))] disks: &mut Disks,
    nets: &mut Networks,
    comps: &mut Components,
    prev_net: &mut Option<(u64, u64, Instant)>,
) -> VitalsPayload {
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    #[cfg(not(unix))]
    disks.refresh(true);
    nets.refresh(true);
    comps.refresh(true);

    let now_inst = Instant::now();
    let (rx_tot, tx_tot) = nets
        .iter()
        .fold((0u64, 0u64), |(rx, tx), (_, d)| (rx + d.total_received(), tx + d.total_transmitted()));
    let (rx_bps, tx_bps) = match *prev_net {
        Some((prx, ptx, t0)) => {
            let dt = now_inst.duration_since(t0).as_secs_f64().max(0.1);
            (
                (rx_tot.saturating_sub(prx) as f64 / dt) as u64,
                (tx_tot.saturating_sub(ptx) as f64 / dt) as u64,
            )
        }
        None => (0, 0),
    };
    *prev_net = Some((rx_tot, tx_tot, now_inst));

    let load = System::load_average();
    #[cfg(unix)]
    let disk_entries = collect_disks_unix();
    #[cfg(not(unix))]
    let disk_entries = disks
        .iter()
        .map(|d| DiskEntry {
            name: d.name().to_string_lossy().into_owned(),
            mount_point: d.mount_point().to_string_lossy().into_owned(),
            file_system: d.file_system().to_string_lossy().into_owned(),
            available_bytes: d.available_space(),
            total_bytes: d.total_space(),
        })
        .collect();

    #[cfg(unix)]
    let (thermal_sensors, fans) = collect_sensors_unix(comps);
    #[cfg(not(unix))]
    let (thermal_sensors, fans) = collect_sensors_windows(comps);

    let temps: Vec<(String, f32)> = thermal_sensors
        .iter()
        .map(|s| (s.label.clone(), s.temp_c))
        .collect();

    VitalsPayload {
        timestamp_unix_ms: unix_ms(),
        cpu_usage_percent: fin32(sys.global_cpu_usage()),
        core_usage: sys.cpus().iter().map(|c| fin32(c.cpu_usage())).collect(),
        memory_used_bytes: sys.used_memory(),
        memory_total_bytes: sys.total_memory(),
        swap_used_bytes: sys.used_swap(),
        swap_total_bytes: sys.total_swap(),
        load_avg: [fin64(load.one), fin64(load.five), fin64(load.fifteen)],
        uptime_secs: System::uptime(),
        net_rx_bps: rx_bps,
        net_tx_bps: tx_bps,
        disks: disk_entries,
        temperatures_c: temps,
        thermal_sensors,
        fans,
    }
}

struct RxStream {
    rx: mpsc::Receiver<Result<Event, Infallible>>,
    _guard: StreamGuard,
}

impl futures_util::Stream for RxStream {
    type Item = Result<Event, Infallible>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

async fn snapshot() -> Json<VitalsPayload> {
    let payload = tokio::task::spawn_blocking(|| {
        let mut sys = new_light_system();
        #[cfg(not(unix))]
        let mut disks = Disks::new_with_refreshed_list();
        let mut nets = Networks::new_with_refreshed_list();
        let mut comps = Components::new_with_refreshed_list();
        let mut prev_net = None;
        #[cfg(unix)]
        let _ = collect(&mut sys, &mut nets, &mut comps, &mut prev_net);
        #[cfg(not(unix))]
        let _ = collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net);
        std::thread::sleep(Duration::from_millis(220));
        #[cfg(unix)]
        { collect(&mut sys, &mut nets, &mut comps, &mut prev_net) }
        #[cfg(not(unix))]
        { collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net) }
    })
    .await
    .unwrap_or_else(|_| VitalsPayload {
        timestamp_unix_ms: unix_ms(),
        cpu_usage_percent: 0.0,
        core_usage: vec![],
        memory_used_bytes: 0,
        memory_total_bytes: 0,
        swap_used_bytes: 0,
        swap_total_bytes: 0,
        load_avg: [0.0, 0.0, 0.0],
        uptime_secs: 0,
        net_rx_bps: 0,
        net_tx_bps: 0,
        disks: vec![],
        temperatures_c: vec![],
        thermal_sensors: vec![],
        fans: vec![],
    });
    Json(payload)
}

const MAX_SSE_STREAMS: usize = 16;

async fn stream(State(state): State<AppState>) -> Response {
    if state.active_streams.load(Ordering::Relaxed) >= MAX_SSE_STREAMS {
        return (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "Max concurrent SSE streams reached (16)" })),
        )
            .into_response();
    }
    state.active_streams.fetch_add(1, Ordering::Relaxed);
    state.touch();
    let guard = StreamGuard(state.clone());

    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(4);
    let task_state = state.clone();
    std::thread::spawn(move || {
        // Flush headers immediately for browsers and reverse proxies (Nginx/Caddy).
        let _ = tx.blocking_send(Ok(Event::default().comment("connected")));

        let mut sys = new_light_system();
        #[cfg(not(unix))]
        let mut disks = Disks::new_with_refreshed_list();
        let mut nets = Networks::new_with_refreshed_list();
        let mut comps = Components::new_with_refreshed_list();
        let mut prev_net = None;

        // Prime CPU/network counters for meaningful first delta.
        #[cfg(unix)]
        let _ = collect(&mut sys, &mut nets, &mut comps, &mut prev_net);
        #[cfg(not(unix))]
        let _ = collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net);
        std::thread::sleep(Duration::from_millis(220));

        loop {
            if tx.is_closed() {
                break;
            }
            #[cfg(unix)]
            let payload = collect(&mut sys, &mut nets, &mut comps, &mut prev_net);
            #[cfg(not(unix))]
            let payload = collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net);
            if let Ok(json) = serde_json::to_string(&payload) {
                if tx.blocking_send(Ok(Event::default().data(json))).is_err() {
                    break;
                }
                task_state.touch();
            }
            let wait_ms = task_state.vitals_interval_ms.load(Ordering::Relaxed).clamp(500, 30_000);
            let mut waited = 0u64;
            while waited < wait_ms {
                if tx.is_closed() {
                    return;
                }
                let step = (wait_ms - waited).min(250);
                std::thread::sleep(Duration::from_millis(step));
                waited += step;
            }
        }
    });

    let mut resp = Sse::new(RxStream { rx, _guard: guard })
        .keep_alive(KeepAlive::default())
        .into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    h.insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    resp
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/vitals/snapshot", get(snapshot))
        .route("/vitals/stream", get(stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_thermals_and_fans_accurately() {
        assert_eq!(classify_thermal("coretemp", "Package id 0"), "CPU");
        assert_eq!(classify_thermal("k10temp", "Tctl"), "CPU");
        assert_eq!(classify_thermal("cpu-thermal", "cpu-thermal"), "CPU");
        assert_eq!(classify_thermal("amdgpu", "edge"), "GPU");
        assert_eq!(classify_thermal("gpu-thermal", "gpu-thermal"), "GPU");
        assert_eq!(classify_thermal("nvme", "Composite"), "Storage");
        assert_eq!(classify_thermal("drivetemp", "sda"), "Storage");
        assert_eq!(classify_thermal("BAT0", "temp"), "Battery");
        assert_eq!(classify_thermal("iwlwifi_1", "temp1"), "Board");

        assert_eq!(classify_fan("amdgpu", "fan1"), "GPU");
        assert_eq!(classify_fan("thinkpad", "fan1"), "CPU");
        assert_eq!(classify_fan("nct6775", "CPU Fan"), "CPU");
        assert_eq!(classify_fan("nct6775", "Chassis Fan 1"), "Chassis");
    }

    #[test]
    fn parses_nvidia_smi_temp_and_fan_csv() {
        let raw = "0, NVIDIA GeForce RTX 4070, 58, 42\n1, Tesla T4, 49, [N/A]\n";
        let (t, f) = parse_nvidia_smi_csv(raw);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].category, "GPU");
        assert_eq!(t[0].temp_c, 58.0);
        assert_eq!(t[1].temp_c, 49.0);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].percent, Some(42));
        assert_eq!(f[0].rpm, None);
    }
}
