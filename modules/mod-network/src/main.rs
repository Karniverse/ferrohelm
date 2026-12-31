//! Standalone FerroHelm external module: `network`
//! Interfaces (speed, duplex, MAC, MTU, manufacturer, driver, RX/TX counters),
//! routes, real upstream DNS (incl. systemd-resolved), and pure-Rust Wake-on-LAN.

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::net::UdpSocket;
use std::process::Command;

fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = mac.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return Err("MAC address must have 6 hex octets (e.g. AA:BB:CC:DD:EE:FF)".into());
    }
    let mut out = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        out[i] = u8::from_str_radix(p, 16).map_err(|_| "invalid MAC hex octet")?;
    }
    Ok(out)
}

fn send_wol(mac_str: &str) -> Result<(), String> {
    let mac = parse_mac(mac_str)?;
    let mut packet = [0u8; 102];
    packet[..6].fill(0xFF);
    for i in 0..16 {
        packet[6 + i * 6..12 + i * 6].copy_from_slice(&mac);
    }
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("udp bind: {e}"))?;
    sock.set_broadcast(true).map_err(|e| format!("broadcast: {e}"))?;
    sock.send_to(&packet, "255.255.255.255:9")
        .map_err(|e| format!("wol send: {e}"))?;
    Ok(())
}

#[cfg(any(unix, test))]
fn pci_vendor_name(vendor_hex: &str) -> &'static str {
    match vendor_hex.trim().to_ascii_lowercase().as_str() {
        "0x1af4" | "1af4" => "Red Hat (VirtIO)",
        "0x8086" | "8086" => "Intel",
        "0x10ec" | "10ec" => "Realtek",
        "0x14e4" | "14e4" => "Broadcom",
        "0x168c" | "168c" => "Qualcomm Atheros",
        "0x17cb" | "17cb" => "Qualcomm",
        "0x14c3" | "14c3" => "MediaTek",
        "0x15b3" | "15b3" => "Mellanox / NVIDIA",
        "0x11ab" | "11ab" => "Marvell",
        "0x1d0f" | "1d0f" => "Amazon AWS (ENA)",
        "0x1ae0" | "1ae0" => "Google (gVNIC)",
        "0x15ad" | "15ad" => "VMware",
        "0x1414" | "1414" => "Microsoft (Hyper-V)",
        "0x106b" | "106b" => "Apple",
        "0x0b95" | "0b95" => "ASIX (USB)",
        "0x0424" | "0424" => "Microchip / SMSC",
        _ => "",
    }
}

#[cfg(any(unix, test))]
fn driver_vendor_fallback(driver: &str) -> &'static str {
    let d = driver.to_ascii_lowercase();
    if d.contains("virtio") { "Red Hat (VirtIO)" }
    else if d.contains("e1000") || d.contains("igb") || d.contains("ixgbe") || d.contains("iwlwifi") { "Intel" }
    else if d.contains("r8169") || d.contains("r8152") || d.contains("rtl") || d.contains("rtw") { "Realtek" }
    else if d.contains("brcm") || d.contains("tg3") || d.contains("bnx") || d.contains("genet") { "Broadcom" }
    else if d.contains("dwmac") || d.contains("sunxi") { "Allwinner / Synopsys" }
    else if d.contains("stmmac") { "Synopsys DesignWare" }
    else if d.contains("mt7") { "MediaTek" }
    else if d.contains("ath") { "Qualcomm Atheros" }
    else if d.contains("hv_netvsc") { "Microsoft (Hyper-V)" }
    else if d.contains("vmxnet") { "VMware" }
    else if d.contains("ena") { "Amazon AWS" }
    else { "" }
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
fn read_sys(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

#[cfg(unix)]
fn run_ip_json(args: &[&str]) -> Result<Value, String> {
    let bin = find_bin("ip");
    let out = Command::new(&bin)
        .args(args)
        .output()
        .map_err(|e| format!("{bin} exec failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("{bin} {} exited with {}", args.join(" "), out.status)
        } else {
            err
        });
    }
    serde_json::from_slice::<Value>(&out.stdout)
        .map_err(|e| format!("failed parsing {bin} JSON: {e}"))
}

#[cfg(unix)]
fn collect_dns_info() -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut stub_dns = Vec::new();
    let mut domains = Vec::new();
    for line in std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default().lines() {
        let t = line.trim();
        if let Some(ns) = t.strip_prefix("nameserver ") {
            let s = ns.trim().to_string();
            if !s.is_empty() && !stub_dns.contains(&s) {
                stub_dns.push(s);
            }
        } else if let Some(dom) = t.strip_prefix("search ") {
            for d in dom.split_whitespace() {
                let s = d.trim().to_string();
                if !s.is_empty() && !domains.contains(&s) {
                    domains.push(s);
                }
            }
        }
    }
    let mut upstream = Vec::new();
    let resolvectl = find_bin("resolvectl");
    if std::path::Path::new(&resolvectl).is_file() {
        if let Ok(out) = Command::new(&resolvectl).arg("status").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let t = line.trim();
                    if let Some(rest) = t.strip_prefix("DNS Servers:")
                        .or_else(|| t.strip_prefix("Current DNS Server:"))
                    {
                        for tok in rest.split_whitespace() {
                            let s = tok.trim().to_string();
                            if !s.is_empty() && !upstream.contains(&s) {
                                upstream.push(s);
                            }
                        }
                    } else if let Some(rest) = t.strip_prefix("DNS Domain:") {
                        for tok in rest.split_whitespace() {
                            let s = tok.trim_start_matches('~').to_string();
                            if !s.is_empty() && s != "." && !domains.contains(&s) {
                                domains.push(s);
                            }
                        }
                    }
                }
            }
        }
    }
    (stub_dns, upstream, domains)
}

#[cfg(unix)]
fn network_overview() -> Value {
    let mut warnings = Vec::new();
    let mut ifaces = match run_ip_json(&["-j", "addr"]) {
        Ok(Value::Array(arr)) => arr,
        Ok(_) => Vec::new(),
        Err(e) => {
            warnings.push(format!("interfaces unavailable: {e}"));
            Vec::new()
        }
    };
    let routes = match run_ip_json(&["-j", "route"]) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("routes unavailable: {e}"));
            json!([])
        }
    };

    for iface in &mut ifaces {
        let Some(obj) = iface.as_object_mut() else { continue };
        let name = obj.get("ifname").and_then(Value::as_str).unwrap_or("").to_string();
        if name.is_empty() { continue; }
        let base = format!("/sys/class/net/{name}");
        let speed = read_sys(&format!("{base}/speed")).parse::<i64>().ok().filter(|&v| v > 0);
        let duplex = read_sys(&format!("{base}/duplex"));
        let mac = read_sys(&format!("{base}/address"));
        let mtu = read_sys(&format!("{base}/mtu")).parse::<u64>().ok();
        let rx_bytes = read_sys(&format!("{base}/statistics/rx_bytes")).parse::<u64>().unwrap_or(0);
        let tx_bytes = read_sys(&format!("{base}/statistics/tx_bytes")).parse::<u64>().unwrap_or(0);
        let rx_errors = read_sys(&format!("{base}/statistics/rx_errors")).parse::<u64>().unwrap_or(0);
        let tx_errors = read_sys(&format!("{base}/statistics/tx_errors")).parse::<u64>().unwrap_or(0);
        let driver = std::fs::read_link(format!("{base}/device/driver"))
            .ok()
            .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let vendor_hex = read_sys(&format!("{base}/device/vendor"));
        let mut manufacturer = pci_vendor_name(&vendor_hex).to_string();
        if manufacturer.is_empty() {
            manufacturer = driver_vendor_fallback(&driver).to_string();
        }
        if manufacturer.is_empty() && !vendor_hex.is_empty() {
            manufacturer = vendor_hex.clone();
        }
        let wireless = std::path::Path::new(&format!("{base}/wireless")).is_dir();

        obj.insert("speed_mbps".into(), speed.map(Value::from).unwrap_or(Value::Null));
        obj.insert("duplex".into(), json!(duplex));
        if !mac.is_empty() { obj.insert("mac".into(), json!(mac)); }
        if let Some(m) = mtu { obj.insert("mtu".into(), json!(m)); }
        obj.insert("driver".into(), json!(driver));
        obj.insert("manufacturer".into(), json!(manufacturer));
        obj.insert("rx_bytes".into(), json!(rx_bytes));
        obj.insert("tx_bytes".into(), json!(tx_bytes));
        obj.insert("rx_errors".into(), json!(rx_errors));
        obj.insert("tx_errors".into(), json!(tx_errors));
        obj.insert("wireless".into(), json!(wireless));
    }

    let (dns, upstream_dns, dns_domains) = collect_dns_info();
    let default_gw = routes
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|r| r.get("dst").and_then(Value::as_str) == Some("default"))
                .map(|r| {
                    json!({
                        "gateway": r.get("gateway").and_then(Value::as_str).unwrap_or(""),
                        "dev": r.get("dev").and_then(Value::as_str).unwrap_or(""),
                    })
                })
        })
        .unwrap_or(Value::Null);

    json!({
        "source": "linux-iproute2",
        "pid": std::process::id(),
        "interfaces": ifaces,
        "routes": routes,
        "default_gateway": default_gw,
        "dns": dns,
        "upstream_dns": upstream_dns,
        "dns_domains": dns_domains,
        "warnings": warnings,
    })
}

#[cfg(windows)]
fn network_overview() -> Value {
    let script = r#"
$stats = @{}; Get-NetAdapterStatistics -ErrorAction SilentlyContinue | ForEach-Object { $stats[$_.Name] = $_ }
$ips = @{}; Get-NetIPAddress -ErrorAction SilentlyContinue | Where-Object { $_.IPAddress -notlike 'fe80*' } | ForEach-Object {
  if (-not $ips.ContainsKey($_.InterfaceAlias)) { $ips[$_.InterfaceAlias] = @() }
  $ips[$_.InterfaceAlias] += "$($_.IPAddress)/$($_.PrefixLength)"
}
$dnsMap = @{}; Get-DnsClientServerAddress -ErrorAction SilentlyContinue | Where-Object { $_.ServerAddresses.Count -gt 0 } | ForEach-Object {
  if (-not $dnsMap.ContainsKey($_.InterfaceAlias)) { $dnsMap[$_.InterfaceAlias] = @() }
  $dnsMap[$_.InterfaceAlias] += $_.ServerAddresses
}
Get-NetAdapter -ErrorAction SilentlyContinue | ForEach-Object {
  $n = $_.Name; $st = $stats[$n]
  [pscustomobject]@{
    ifname = $n
    operstate = $_.Status.ToUpper()
    addr_info = @($ips[$n])
    mac = $_.MacAddress
    speed_text = $_.LinkSpeed
    duplex = $(if ($_.FullDuplex) { 'full' } else { '' })
    mtu = $_.MtuSize
    manufacturer = $_.InterfaceDescription
    driver = $_.DriverDescription
    rx_bytes = $(if ($st) { [int64]$st.ReceivedBytes } else { 0 })
    tx_bytes = $(if ($st) { [int64]$st.SentBytes } else { 0 })
    dns = @($dnsMap[$n] | Select-Object -Unique)
  }
} | ConvertTo-Json -Compress -Depth 4
"#;
    let ifaces = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, obj @ Value::Object(_) => vec![obj], _ => vec![] })
        .unwrap_or_default();

    let dns_script = "(Get-DnsClientServerAddress | Where-Object { $_.ServerAddresses.Count -gt 0 } | ForEach-Object { $_.ServerAddresses }) | Select-Object -Unique | ConvertTo-Json -Compress";
    let dns = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", dns_script])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v { Value::Array(a) => a, s @ Value::String(_) => vec![s], _ => vec![] })
        .unwrap_or_default();

    json!({
        "source": "windows-net",
        "pid": std::process::id(),
        "interfaces": ifaces,
        "routes": [],
        "default_gateway": Value::Null,
        "dns": dns,
        "upstream_dns": [],
        "dns_domains": [],
        "warnings": [],
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": network_overview() }),
        ("POST", "/wol") => {
            let mac = body.get("mac").and_then(|v| v.as_str()).unwrap_or("");
            match send_wol(mac) {
                Ok(()) => json!({ "status": 200, "body": { "ok": true, "mac": mac } }),
                Err(e) => json!({ "status": 400, "body": { "error": e } }),
            }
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
            "core.hello" => RpcResponse { id: req.id, result: Some(json!({ "ok": true, "id": "network", "version": env!("CARGO_PKG_VERSION"), "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION })), error: None },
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
    fn parses_mac() {
        assert_eq!(parse_mac("AA:bb:CC:11:22:33").unwrap(), [0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33]);
        assert!(parse_mac("bad").is_err());
    }

    #[test]
    fn maps_nic_vendors() {
        assert_eq!(pci_vendor_name("0x1af4"), "Red Hat (VirtIO)");
        assert_eq!(pci_vendor_name("0x8086"), "Intel");
        assert_eq!(driver_vendor_fallback("virtio_net"), "Red Hat (VirtIO)");
        assert_eq!(driver_vendor_fallback("dwmac-sun8i"), "Allwinner / Synopsys");
    }
}
