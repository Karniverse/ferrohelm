//! Standalone FerroHelm external module: `metrics-history`.
//!
//! Persists a fixed-size binary ring buffer (`fh_hist.bin`, <60 KB total) of
//! host telemetry samples (CPU %, RAM %, swap %, 1m load, network RX/TX KB/s).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"FHH1";
const FORMAT_VERSION: u32 = 1;
const HEADER_SIZE: usize = 16;
const RECORD_SIZE: usize = 20;
const CAPACITY: usize = 2880;
const TOTAL_BYTES: usize = HEADER_SIZE + CAPACITY * RECORD_SIZE; // 57,616 bytes (<60 KB)
const HIST_FILENAME: &str = "fh_hist.bin";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Sample {
    ts_secs: u32,
    cpu_x100: u16,
    mem_pct_x100: u16,
    swap_pct_x100: u16,
    load_x100: u16,
    net_rx_kb: u32,
    net_tx_kb: u32,
}

impl Sample {
    fn pack(self) -> [u8; RECORD_SIZE] {
        let mut buf = [0u8; RECORD_SIZE];
        buf[0..4].copy_from_slice(&self.ts_secs.to_le_bytes());
        buf[4..6].copy_from_slice(&self.cpu_x100.to_le_bytes());
        buf[6..8].copy_from_slice(&self.mem_pct_x100.to_le_bytes());
        buf[8..10].copy_from_slice(&self.swap_pct_x100.to_le_bytes());
        buf[10..12].copy_from_slice(&self.load_x100.to_le_bytes());
        buf[12..16].copy_from_slice(&self.net_rx_kb.to_le_bytes());
        buf[16..20].copy_from_slice(&self.net_tx_kb.to_le_bytes());
        buf
    }

    fn unpack(buf: &[u8; RECORD_SIZE]) -> Self {
        Self {
            ts_secs: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
            cpu_x100: u16::from_le_bytes([buf[4], buf[5]]),
            mem_pct_x100: u16::from_le_bytes([buf[6], buf[7]]),
            swap_pct_x100: u16::from_le_bytes([buf[8], buf[9]]),
            load_x100: u16::from_le_bytes([buf[10], buf[11]]),
            net_rx_kb: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
            net_tx_kb: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
        }
    }

    fn to_json(self) -> Value {
        json!({
            "ts": self.ts_secs,
            "cpu_pct": (self.cpu_x100 as f64) / 100.0,
            "mem_pct": (self.mem_pct_x100 as f64) / 100.0,
            "swap_pct": (self.swap_pct_x100 as f64) / 100.0,
            "load_1m": (self.load_x100 as f64) / 100.0,
            "net_rx_kb": self.net_rx_kb,
            "net_tx_kb": self.net_tx_kb,
        })
    }
}

#[derive(Debug, Clone)]
struct RingBuffer {
    write_idx: u32,
    count: u32,
    slots: Vec<Sample>,
}

impl RingBuffer {
    fn new() -> Self {
        Self {
            write_idx: 0,
            count: 0,
            slots: vec![Sample::default(); CAPACITY],
        }
    }

    fn push(&mut self, sample: Sample) {
        let idx = (self.write_idx as usize) % CAPACITY;
        self.slots[idx] = sample;
        self.write_idx = ((idx + 1) % CAPACITY) as u32;
        if (self.count as usize) < CAPACITY {
            self.count += 1;
        }
    }

    fn reset(&mut self) {
        self.write_idx = 0;
        self.count = 0;
        self.slots.fill(Sample::default());
    }

    fn ordered(&self) -> Vec<Sample> {
        let cnt = (self.count as usize).min(CAPACITY);
        let start = ((self.write_idx as usize) + CAPACITY - cnt) % CAPACITY;
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            out.push(self.slots[(start + i) % CAPACITY]);
        }
        out
    }

    fn filtered(&self, window_secs: u64, now_secs: u64) -> Vec<Sample> {
        let cutoff = now_secs.saturating_sub(window_secs) as u32;
        self.ordered()
            .into_iter()
            .filter(|s| s.ts_secs >= cutoff)
            .collect()
    }

    fn encode(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(TOTAL_BYTES);
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        buf.extend_from_slice(&self.write_idx.to_le_bytes());
        buf.extend_from_slice(&self.count.to_le_bytes());
        for s in &self.slots {
            buf.extend_from_slice(&s.pack());
        }
        buf
    }

    fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() != TOTAL_BYTES {
            return Err("invalid ring buffer file length");
        }
        if &bytes[0..4] != MAGIC {
            return Err("invalid ring buffer magic");
        }
        let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if version != FORMAT_VERSION {
            return Err("unsupported ring buffer version");
        }
        let write_idx = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        if (write_idx as usize) >= CAPACITY || (count as usize) > CAPACITY {
            return Err("ring buffer indices out of range");
        }
        let mut slots = Vec::with_capacity(CAPACITY);
        for i in 0..CAPACITY {
            let off = HEADER_SIZE + i * RECORD_SIZE;
            let rec: [u8; RECORD_SIZE] = bytes[off..off + RECORD_SIZE]
                .try_into()
                .map_err(|_| "truncated record")?;
            slots.push(Sample::unpack(&rec));
        }
        Ok(Self {
            write_idx,
            count,
            slots,
        })
    }

    fn stats_json(&self) -> Value {
        let all = self.ordered();
        let oldest_ts = all.first().map(|s| s.ts_secs);
        let newest_ts = all.last().map(|s| s.ts_secs);
        let used_pct = ((self.count as f64) / (CAPACITY as f64) * 1000.0).round() / 10.0;
        json!({
            "capacity": CAPACITY,
            "count": self.count,
            "write_idx": self.write_idx,
            "file_bytes": TOTAL_BYTES,
            "record_bytes": RECORD_SIZE,
            "used_pct": used_pct,
            "oldest_ts": oldest_ts,
            "newest_ts": newest_ts,
        })
    }
}

fn state_dir() -> PathBuf {
    match std::env::var("FH_STATE_DIR") {
        Ok(s) if !s.trim().is_empty() => PathBuf::from(s.trim()),
        _ => PathBuf::from("./state"),
    }
}

fn hist_path() -> PathBuf {
    state_dir().join(HIST_FILENAME)
}

fn load_ring(path: &Path) -> RingBuffer {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| RingBuffer::decode(&bytes).ok())
        .unwrap_or_else(RingBuffer::new)
}

fn save_ring(path: &Path, ring: &RingBuffer) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("bin.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(&ring.encode())?;
    let _ = f.sync_all();
    drop(f);
    std::fs::rename(&tmp, path)
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn clamp_pct_x100(pct: f64) -> u16 {
    if !pct.is_finite() {
        return 0;
    }
    (pct.clamp(0.0, 100.0) * 100.0).round() as u16
}

fn clamp_load_x100(load: f64) -> u16 {
    if !load.is_finite() {
        return 0;
    }
    (load.clamp(0.0, 655.35) * 100.0).round() as u16
}

fn query_param(query: &str, key: &str) -> Option<String> {
    let q = query.strip_prefix('?').unwrap_or(query);
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        if k == key {
            return Some(url_decode(v));
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_range(raw: Option<&str>) -> Result<(&'static str, u64), &'static str> {
    match raw.unwrap_or("24h").trim() {
        "" | "24h" => Ok(("24h", 86_400)),
        "7d" => Ok(("7d", 7 * 86_400)),
        "30d" => Ok(("30d", 30 * 86_400)),
        _ => Err("range must be one of: 24h, 7d, 30d"),
    }
}

#[cfg(any(unix, test))]
fn parse_proc_stat(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let nums: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|t| t.parse::<u64>().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3].saturating_add(nums.get(4).copied().unwrap_or(0));
    let total: u64 = nums.iter().take(8).copied().sum();
    Some((idle, total))
}

#[cfg(any(unix, test))]
fn parse_proc_meminfo(text: &str) -> (f64, f64) {
    let mut mem_total = 0u64;
    let mut mem_avail: Option<u64> = None;
    let mut mem_free = 0u64;
    let mut buffers = 0u64;
    let mut cached = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;

    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(k), Some(v_str)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(v) = v_str.parse::<u64>() else {
            continue;
        };
        match k {
            "MemTotal:" => mem_total = v,
            "MemAvailable:" => mem_avail = Some(v),
            "MemFree:" => mem_free = v,
            "Buffers:" => buffers = v,
            "Cached:" => cached = v,
            "SwapTotal:" => swap_total = v,
            "SwapFree:" => swap_free = v,
            _ => {}
        }
    }

    let avail = mem_avail.unwrap_or_else(|| mem_free.saturating_add(buffers).saturating_add(cached));
    let mem_pct = if mem_total > 0 {
        (mem_total.saturating_sub(avail) as f64) / (mem_total as f64) * 100.0
    } else {
        0.0
    };
    let swap_pct = if swap_total > 0 {
        (swap_total.saturating_sub(swap_free) as f64) / (swap_total as f64) * 100.0
    } else {
        0.0
    };
    (mem_pct, swap_pct)
}

#[cfg(any(unix, test))]
fn parse_proc_loadavg(text: &str) -> f64 {
    text.split_whitespace()
        .next()
        .and_then(|t| t.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}

#[cfg(any(unix, test))]
fn parse_proc_net_dev(text: &str) -> (u64, u64) {
    let mut rx_total = 0u64;
    let mut tx_total = 0u64;
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        if iface.trim() == "lo" {
            continue;
        }
        let cols: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|t| t.parse::<u64>().ok())
            .collect();
        if cols.len() >= 9 {
            rx_total = rx_total.saturating_add(cols[0]);
            tx_total = tx_total.saturating_add(cols[8]);
        }
    }
    (rx_total, tx_total)
}

#[cfg(unix)]
struct SamplerState {
    prev_cpu: Option<(u64, u64)>,
    prev_net: Option<(u64, u64, std::time::Instant)>,
}

#[cfg(unix)]
impl SamplerState {
    fn new() -> Self {
        Self {
            prev_cpu: None,
            prev_net: None,
        }
    }
}

#[cfg(windows)]
struct SamplerState;

#[cfg(windows)]
impl SamplerState {
    fn new() -> Self {
        Self
    }
}

#[cfg(unix)]
fn collect_sample(sampler: &mut SamplerState) -> Sample {
    use std::time::{Duration, Instant};

    let cpu1 = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| parse_proc_stat(&s));
    let net1 = std::fs::read_to_string("/proc/net/dev")
        .ok()
        .map(|s| parse_proc_net_dev(&s));
    let now_inst = Instant::now();

    let need_sleep = match (&sampler.prev_cpu, &sampler.prev_net) {
        (Some(prev_c), Some((_, _, t0))) => {
            let dt = now_inst.duration_since(*t0).as_secs_f64();
            dt < 0.1 || cpu1.map(|c| c.1 <= prev_c.1).unwrap_or(true)
        }
        _ => true,
    };

    let (cpu_pct, net_rx_kb, net_tx_kb) = if need_sleep {
        std::thread::sleep(Duration::from_millis(150));
        let cpu2 = std::fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|s| parse_proc_stat(&s));
        let net2 = std::fs::read_to_string("/proc/net/dev")
            .ok()
            .map(|s| parse_proc_net_dev(&s));
        let t2 = Instant::now();
        let dt = t2.duration_since(now_inst).as_secs_f64().max(0.05);

        let cpu_val = match (cpu1, cpu2) {
            (Some((i1, tot1)), Some((i2, tot2))) if tot2 > tot1 => {
                let d_tot = (tot2 - tot1) as f64;
                let d_idle = i2.saturating_sub(i1) as f64;
                ((d_tot - d_idle) / d_tot * 100.0).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };
        let (rx_rate, tx_rate) = match (net1, net2) {
            (Some((r1, tx1)), Some((r2, tx2))) => (
                ((r2.saturating_sub(r1) as f64) / 1024.0 / dt).round().min(u32::MAX as f64) as u32,
                ((tx2.saturating_sub(tx1) as f64) / 1024.0 / dt).round().min(u32::MAX as f64) as u32,
            ),
            _ => (0, 0),
        };
        sampler.prev_cpu = cpu2.or(cpu1);
        sampler.prev_net = net2.or(net1).map(|(r, t)| (r, t, t2));
        (cpu_val, rx_rate, tx_rate)
    } else {
        let prev_c = sampler.prev_cpu.unwrap_or((0, 0));
        let (pr, ptx, t0) = sampler.prev_net.unwrap_or((0, 0, now_inst));
        let dt = now_inst.duration_since(t0).as_secs_f64().max(0.05);
        let cpu_val = match cpu1 {
            Some((i2, tot2)) if tot2 > prev_c.1 => {
                let d_tot = (tot2 - prev_c.1) as f64;
                let d_idle = i2.saturating_sub(prev_c.0) as f64;
                ((d_tot - d_idle) / d_tot * 100.0).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };
        let (rx_rate, tx_rate) = match net1 {
            Some((r2, tx2)) => (
                ((r2.saturating_sub(pr) as f64) / 1024.0 / dt).round().min(u32::MAX as f64) as u32,
                ((tx2.saturating_sub(ptx) as f64) / 1024.0 / dt).round().min(u32::MAX as f64) as u32,
            ),
            None => (0, 0),
        };
        sampler.prev_cpu = cpu1;
        sampler.prev_net = net1.map(|(r, t)| (r, t, now_inst));
        (cpu_val, rx_rate, tx_rate)
    };

    let (mem_pct, swap_pct) = std::fs::read_to_string("/proc/meminfo")
        .map(|s| parse_proc_meminfo(&s))
        .unwrap_or((0.0, 0.0));
    let load_1m = std::fs::read_to_string("/proc/loadavg")
        .map(|s| parse_proc_loadavg(&s))
        .unwrap_or(0.0);

    Sample {
        ts_secs: unix_secs().min(u32::MAX as u64) as u32,
        cpu_x100: clamp_pct_x100(cpu_pct),
        mem_pct_x100: clamp_pct_x100(mem_pct),
        swap_pct_x100: clamp_pct_x100(swap_pct),
        load_x100: clamp_load_x100(load_1m),
        net_rx_kb,
        net_tx_kb,
    }
}

#[cfg(windows)]
fn collect_sample(_sampler: &mut SamplerState) -> Sample {
    use std::process::Command;

    let script = concat!(
        "$cpu = 0; $mem = 0; $swap = 0; $load = 0; $rx = 0; $tx = 0; ",
        "try { $cpu = (Get-Counter '\\Processor(_Total)\\% Processor Time' -ErrorAction Stop).CounterSamples[0].CookedValue } catch {}; ",
        "try { $os = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop; if ($os.TotalVisibleMemorySize -gt 0) { $mem = (($os.TotalVisibleMemorySize - $os.FreePhysicalMemory) / $os.TotalVisibleMemorySize) * 100 } } catch {}; ",
        "try { $swap = (Get-Counter '\\Paging File(_Total)\\% Usage' -ErrorAction Stop).CounterSamples[0].CookedValue } catch {}; ",
        "try { $load = (Get-Counter '\\System\\Processor Queue Length' -ErrorAction Stop).CounterSamples[0].CookedValue } catch {}; ",
        "try { $rx = ((Get-Counter '\\Network Interface(*)\\Bytes Received/sec' -ErrorAction Stop).CounterSamples | Measure-Object CookedValue -Sum).Sum / 1024 } catch {}; ",
        "try { $tx = ((Get-Counter '\\Network Interface(*)\\Bytes Sent/sec' -ErrorAction Stop).CounterSamples | Measure-Object CookedValue -Sum).Sum / 1024 } catch {}; ",
        "@{ cpu=[double]$cpu; mem=[double]$mem; swap=[double]$swap; load=[double]$load; rx=[double]$rx; tx=[double]$tx } | ConvertTo-Json -Compress"
    );

    let parsed = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok());

    let get_f64 = |k: &str| {
        parsed
            .as_ref()
            .and_then(|v| v.get(k))
            .and_then(|x| x.as_f64())
            .filter(|x| x.is_finite())
            .unwrap_or(0.0)
    };

    Sample {
        ts_secs: unix_secs().min(u32::MAX as u64) as u32,
        cpu_x100: clamp_pct_x100(get_f64("cpu")),
        mem_pct_x100: clamp_pct_x100(get_f64("mem")),
        swap_pct_x100: clamp_pct_x100(get_f64("swap")),
        load_x100: clamp_load_x100(get_f64("load")),
        net_rx_kb: get_f64("rx").max(0.0).min(u32::MAX as f64).round() as u32,
        net_tx_kb: get_f64("tx").max(0.0).min(u32::MAX as f64).round() as u32,
    }
}

fn handle_http(
    params: &Value,
    ring: &mut RingBuffer,
    sampler: &mut SamplerState,
    path_on_disk: &Path,
) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => {
            let raw_range = query_param(query, "range");
            let (label, window_secs) = match parse_range(raw_range.as_deref()) {
                Ok(r) => r,
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            };
            let samples: Vec<Value> = ring
                .filtered(window_secs, unix_secs())
                .into_iter()
                .map(Sample::to_json)
                .collect();
            json!({
                "status": 200,
                "body": {
                    "source": if cfg!(windows) { "windows-ring-buffer" } else { "linux-ring-buffer" },
                    "pid": std::process::id(),
                    "file": HIST_FILENAME,
                    "range": label,
                    "stats": ring.stats_json(),
                    "samples": samples,
                }
            })
        }
        ("GET", "/series") => {
            let raw_range = query_param(query, "range");
            let (label, window_secs) = match parse_range(raw_range.as_deref()) {
                Ok(r) => r,
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            };
            let samples: Vec<Value> = ring
                .filtered(window_secs, unix_secs())
                .into_iter()
                .map(Sample::to_json)
                .collect();
            json!({
                "status": 200,
                "body": {
                    "range": label,
                    "stats": ring.stats_json(),
                    "samples": samples,
                }
            })
        }
        ("POST", "/sample") => {
            let sample = collect_sample(sampler);
            ring.push(sample);
            if let Err(e) = save_ring(path_on_disk, ring) {
                return json!({ "status": 500, "body": { "error": format!("failed to persist ring buffer: {e}") } });
            }
            json!({
                "status": 200,
                "body": {
                    "ok": true,
                    "sample": sample.to_json(),
                    "stats": ring.stats_json(),
                }
            })
        }
        ("POST", "/reset") => {
            ring.reset();
            if let Err(e) = save_ring(path_on_disk, ring) {
                return json!({ "status": 500, "body": { "error": format!("failed to reset ring buffer: {e}") } });
            }
            json!({
                "status": 200,
                "body": {
                    "ok": true,
                    "stats": ring.stats_json(),
                }
            })
        }
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    let path = hist_path();
    let mut ring = load_ring(&path);
    let mut sampler = SamplerState::new();

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "metrics-history",
                    "version": env!("CARGO_PKG_VERSION"),
                    "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION
                })),
                error: None,
            },
            "core.health" => RpcResponse {
                id: req.id,
                result: Some(json!({ "status": "ok" })),
                error: None,
            },
            "core.shutdown" => {
                should_exit = true;
                RpcResponse {
                    id: req.id,
                    result: Some(json!({ "ok": true })),
                    error: None,
                }
            }
            "http" => RpcResponse {
                id: req.id,
                result: Some(handle_http(&req.params, &mut ring, &mut sampler, &path)),
                error: None,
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
        if encode_frame(&mut writer, &resp).is_err() || should_exit {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_pack_unpack_roundtrip() {
        let s = Sample {
            ts_secs: 1_760_000_123,
            cpu_x100: 4285,
            mem_pct_x100: 7120,
            swap_pct_x100: 550,
            load_x100: 137,
            net_rx_kb: 12_345,
            net_tx_kb: 67_890,
        };
        let packed = s.pack();
        assert_eq!(packed.len(), 20);
        assert_eq!(Sample::unpack(&packed), s);

        let max_s = Sample {
            ts_secs: u32::MAX,
            cpu_x100: 10_000,
            mem_pct_x100: 10_000,
            swap_pct_x100: 10_000,
            load_x100: u16::MAX,
            net_rx_kb: u32::MAX,
            net_tx_kb: u32::MAX,
        };
        assert_eq!(Sample::unpack(&max_s.pack()), max_s);
    }

    #[test]
    fn ring_buffer_wrap_around_and_binary_codec() {
        let mut ring = RingBuffer::new();
        assert!(TOTAL_BYTES < 60 * 1024);

        for i in 0..(CAPACITY + 5) {
            ring.push(Sample {
                ts_secs: 1_000 + i as u32,
                cpu_x100: (i % 10_000) as u16,
                mem_pct_x100: 5000,
                swap_pct_x100: 0,
                load_x100: 50,
                net_rx_kb: i as u32,
                net_tx_kb: (i * 2) as u32,
            });
        }

        assert_eq!(ring.count as usize, CAPACITY);
        assert_eq!(ring.write_idx, 5);
        let ordered = ring.ordered();
        assert_eq!(ordered.len(), CAPACITY);
        assert_eq!(ordered[0].ts_secs, 1_005);
        assert_eq!(ordered[CAPACITY - 1].ts_secs, 1_000 + (CAPACITY as u32) + 4);

        let encoded = ring.encode();
        assert_eq!(encoded.len(), TOTAL_BYTES);
        assert_eq!(&encoded[0..4], b"FHH1");

        let decoded = RingBuffer::decode(&encoded).expect("decode valid ring");
        assert_eq!(decoded.count, ring.count);
        assert_eq!(decoded.write_idx, ring.write_idx);
        assert_eq!(decoded.ordered(), ordered);

        let mut bad_magic = encoded.clone();
        bad_magic[0] = b'X';
        assert!(RingBuffer::decode(&bad_magic).is_err());

        let mut bad_ver = encoded;
        bad_ver[4] = 99;
        assert!(RingBuffer::decode(&bad_ver).is_err());
    }

    #[test]
    fn ring_buffer_reset_and_range_filter() {
        let mut ring = RingBuffer::new();
        let now = 10_000_000u64;
        ring.push(Sample { ts_secs: (now - 10 * 86_400) as u32, ..Sample::default() });
        ring.push(Sample { ts_secs: (now - 2 * 86_400) as u32, ..Sample::default() });
        ring.push(Sample { ts_secs: (now - 3600) as u32, ..Sample::default() });

        assert_eq!(ring.filtered(86_400, now).len(), 1);
        assert_eq!(ring.filtered(7 * 86_400, now).len(), 2);
        assert_eq!(ring.filtered(30 * 86_400, now).len(), 3);

        ring.reset();
        assert_eq!(ring.count, 0);
        assert_eq!(ring.write_idx, 0);
        assert!(ring.ordered().is_empty());
    }

    #[test]
    fn parses_linux_proc_files() {
        let stat = "cpu  100 20 30 800 50 0 0 0 0 0\n";
        assert_eq!(parse_proc_stat(stat), Some((850, 1000)));

        let mem = "\
MemTotal:       1000000 kB
MemFree:         100000 kB
MemAvailable:    250000 kB
SwapTotal:       500000 kB
SwapFree:        400000 kB
";
        let (mp, sp) = parse_proc_meminfo(mem);
        assert!((mp - 75.0).abs() < 0.01);
        assert!((sp - 20.0).abs() < 0.01);

        assert!((parse_proc_loadavg("1.42 1.10 0.95 2/312 4512\n") - 1.42).abs() < 0.001);

        let net = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 99999 1 0 0 0 0 0 0 99999 1 0 0 0 0 0 0
  eth0: 2048 10 0 0 0 0 0 0 4096 20 0 0 0 0 0 0
 wlan0: 1024 5 0 0 0 0 0 0 512 4 0 0 0 0 0 0
";
        assert_eq!(parse_proc_net_dev(net), (3072, 4608));
    }
}
