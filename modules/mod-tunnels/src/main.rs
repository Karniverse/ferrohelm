//! Standalone FerroHelm external module: `tunnels`.
//!
//! Read-only inspection for WireGuard (strictly omitting private and preshared keys),
//! Tailscale status summaries, Cloudflared daemon status, and active SSH/autossh
//! port-forwarding tunnels. Privileged service actions are strictly allowlisted to
//! `tailscaled.service`, `cloudflared.service`, and `wg-quick@<safe-iface>.service`
//! via `ferrohelm-helper`.

#[cfg(unix)]
use ferrohelm_sdk::helper::{HelperOp, ServiceAction};
#[cfg(any(unix, test))]
use ferrohelm_sdk::helper::validate_unit_name;
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::io;
use std::process::Command;

#[cfg(unix)]
fn helper_rpc(op: HelperOp, timeout_secs: u64) -> Result<Value, String> {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let sock_path = std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ferrohelm-helper socket not configured (FH_HELPER_SOCKET unset)".to_string())?;
    let mut stream = UnixStream::connect(&sock_path)
        .map_err(|e| format!("ferrohelm-helper unavailable at {sock_path}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(timeout_secs)));
    let mut reader = stream.try_clone().map_err(|e| e.to_string())?;
    let req = RpcRequest {
        id: 1,
        method: "helper.op".into(),
        params: serde_json::to_value(op).map_err(|e| e.to_string())?,
    };
    encode_frame(&mut stream, &req).map_err(|e| format!("helper write error: {e}"))?;
    let resp: RpcResponse = decode_frame(&mut reader).map_err(|e| format!("helper read error: {e}"))?;
    if let Some(err) = resp.error {
        return Err(err.message);
    }
    Ok(resp.result.unwrap_or(Value::Null))
}

#[cfg(unix)]
fn helper_available() -> bool {
    helper_rpc(HelperOp::Ping, 2).is_ok()
}

#[cfg(unix)]
fn find_bin_opt(names: &[&str]) -> Option<String> {
    for name in names {
        for prefix in ["/usr/local/bin", "/usr/sbin", "/sbin", "/usr/bin", "/bin"] {
            let p = format!("{prefix}/{name}");
            if std::path::Path::new(&p).is_file() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(unix)]
fn cmd_version(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .ok()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            let text = if stdout.trim().is_empty() { stderr } else { stdout };
            text.lines().next().unwrap_or("").trim().to_string()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn systemd_state(unit: &str) -> (String, String, String) {
    if let Ok(out) = Command::new("systemctl")
        .args(["show", "--property=LoadState,ActiveState,SubState", unit])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut load = "";
            let mut active = "";
            let mut sub = "";
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("LoadState=") {
                    load = v;
                } else if let Some(v) = line.strip_prefix("ActiveState=") {
                    active = v;
                } else if let Some(v) = line.strip_prefix("SubState=") {
                    sub = v;
                }
            }
            if load != "not-found" && !active.is_empty() {
                return (unit.to_string(), active.to_string(), sub.to_string());
            }
        }
    }
    (unit.to_string(), "not-found".to_string(), String::new())
}

#[cfg(any(unix, test))]
fn is_safe_wg_iface(iface: &str) -> bool {
    if iface.is_empty() || iface.len() > 15 {
        return false;
    }
    let mut bytes = iface.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[cfg(any(unix, test))]
fn validate_tunnel_unit(unit: &str) -> Result<(), &'static str> {
    validate_unit_name(unit)?;
    if matches!(unit, "tailscaled.service" | "cloudflared.service") {
        return Ok(());
    }
    if let Some(iface) = unit
        .strip_prefix("wg-quick@")
        .and_then(|rest| rest.strip_suffix(".service"))
    {
        if is_safe_wg_iface(iface) {
            return Ok(());
        }
        return Err("invalid WireGuard interface name in unit");
    }
    Err("unit is outside the tunnels allowlist")
}

#[cfg(unix)]
fn parse_tunnel_action(raw: &str) -> Result<ServiceAction, &'static str> {
    match raw {
        "start" => Ok(ServiceAction::Start),
        "stop" => Ok(ServiceAction::Stop),
        "restart" => Ok(ServiceAction::Restart),
        _ => Err("action must be one of: start, stop, restart"),
    }
}

/// Parses `wg show all dump` output while strictly omitting the private-key column
/// (column 1 on interface lines) and preshared-key column (column 2 on peer lines).
#[cfg(any(unix, test))]
fn parse_wg_dump(output: &str) -> (Vec<Value>, Vec<Value>) {
    let mut interfaces = Vec::new();
    let mut peers = Vec::new();

    for line in output.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        match cols.len() {
            // interface, [OMITTED: private-key], public-key, listen-port, fwmark
            5 => {
                if !is_safe_wg_iface(cols[0]) {
                    continue;
                }
                interfaces.push(json!({
                    "interface": cols[0],
                    "public_key": cols[2],
                    "listen_port": cols[3].parse::<u16>().unwrap_or(0),
                    "fwmark": cols[4],
                }));
            }
            // interface, public-key, [OMITTED: preshared-key], endpoint, allowed-ips,
            // latest-handshake, transfer-rx, transfer-tx, persistent-keepalive
            9 => {
                if !is_safe_wg_iface(cols[0]) {
                    continue;
                }
                peers.push(json!({
                    "interface": cols[0],
                    "public_key": cols[1],
                    "endpoint": if cols[3] == "(none)" { "" } else { cols[3] },
                    "allowed_ips": cols[4],
                    "latest_handshake": cols[5].parse::<u64>().unwrap_or(0),
                    "transfer_rx": cols[6].parse::<u64>().unwrap_or(0),
                    "transfer_tx": cols[7].parse::<u64>().unwrap_or(0),
                    "persistent_keepalive": cols[8],
                }));
            }
            // Ignore malformed rows so columns can never shift and leak secret fields.
            _ => {}
        }
    }

    (interfaces, peers)
}

/// Extracts only safe, non-secret summary fields from `tailscale status --json`.
#[cfg(any(unix, test))]
fn parse_tailscale_status(raw: &str) -> Option<Value> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let backend_state = val
        .get("BackendState")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let tailnet = val
        .get("CurrentTailnet")
        .and_then(|t| t.get("Name"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let self_node = val.get("Self");
    let self_dns = self_node
        .and_then(|n| n.get("DNSName"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('.'))
        .unwrap_or("");
    let self_host = self_node
        .and_then(|n| n.get("HostName"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let self_ips: Vec<String> = self_node
        .and_then(|n| n.get("TailscaleIPs"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut peers: Vec<Value> = val
        .get("Peer")
        .and_then(|v| v.as_object())
        .map(|map| {
            map.values()
                .take(200)
                .map(|p| {
                    let ips: Vec<String> = p
                        .get("TailscaleIPs")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    json!({
                        "host_name": p.get("HostName").and_then(|v| v.as_str()).unwrap_or(""),
                        "dns_name": p.get("DNSName").and_then(|v| v.as_str()).unwrap_or("").trim_end_matches('.'),
                        "ips": ips,
                        "os": p.get("OS").and_then(|v| v.as_str()).unwrap_or(""),
                        "online": p.get("Online").and_then(|v| v.as_bool()).unwrap_or(false),
                        "active": p.get("Active").and_then(|v| v.as_bool()).unwrap_or(false),
                        "exit_node": p.get("ExitNode").and_then(|v| v.as_bool()).unwrap_or(false),
                        "rx_bytes": p.get("RxBytes").and_then(|v| v.as_u64()).unwrap_or(0),
                        "tx_bytes": p.get("TxBytes").and_then(|v| v.as_u64()).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    peers.sort_by(|a, b| {
        let ha = a.get("host_name").and_then(|v| v.as_str()).unwrap_or("");
        let hb = b.get("host_name").and_then(|v| v.as_str()).unwrap_or("");
        ha.cmp(hb)
    });

    Some(json!({
        "backend_state": backend_state,
        "tailnet": tailnet,
        "self_host": self_host,
        "self_dns": self_dns,
        "self_ips": self_ips,
        "peer_count": peers.len(),
        "peers": peers,
    }))
}

/// Parses `ps -eo pid=,comm=,args=` output for active `ssh`/`autossh` tunnels using
/// `-L`, `-R`, or `-D`. Emits only safe summary fields (never raw option values like `-i`).
#[cfg(any(unix, test))]
fn parse_ssh_tunnels(ps_output: &str) -> Vec<Value> {
    let mut tunnels = Vec::new();
    for line in ps_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(pid_str) = parts.next() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        let Some(comm) = parts.next() else {
            continue;
        };
        let base_comm = comm.rsplit('/').next().unwrap_or(comm);
        if !matches!(base_comm, "ssh" | "autossh") {
            continue;
        }

        let args: Vec<&str> = parts.collect();
        let mut forwards: Vec<String> = Vec::new();
        let mut destination = String::new();
        let mut i = 1; // skip argv[0]
        while i < args.len() {
            let tok = args[i];
            if matches!(tok, "-L" | "-R" | "-D") {
                if let Some(spec) = args.get(i + 1) {
                    forwards.push(format!("{tok} {spec}"));
                    i += 2;
                    continue;
                }
            } else if tok.len() > 2
                && (tok.starts_with("-L") || tok.starts_with("-R") || tok.starts_with("-D"))
            {
                let (flag, spec) = tok.split_at(2);
                forwards.push(format!("{flag} {spec}"));
                i += 1;
                continue;
            } else if matches!(
                tok,
                "-b" | "-c"
                    | "-E"
                    | "-e"
                    | "-F"
                    | "-I"
                    | "-i"
                    | "-J"
                    | "-l"
                    | "-M"
                    | "-m"
                    | "-O"
                    | "-o"
                    | "-p"
                    | "-Q"
                    | "-S"
                    | "-W"
                    | "-w"
            ) {
                // Skip option argument so config/key paths aren't echoed or mistaken for destination.
                i += 2;
                continue;
            } else if tok == "--" {
                if let Some(dest) = args.get(i + 1) {
                    destination = (*dest).to_string();
                }
                break;
            } else if !tok.starts_with('-') && destination.is_empty() {
                destination = tok.to_string();
            }
            i += 1;
        }

        if !forwards.is_empty() {
            tunnels.push(json!({
                "pid": pid,
                "program": base_comm,
                "forwards": forwards,
                "destination": destination,
            }));
        }
    }
    tunnels
}

#[cfg(unix)]
fn list_wg_quick_units() -> Vec<String> {
    let mut units = Vec::new();
    if let Ok(out) = Command::new("systemctl")
        .args([
            "list-units",
            "--type=service",
            "--all",
            "--no-legend",
            "--plain",
            "wg-quick@*.service",
        ])
        .output()
    {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if let Some(unit) = line.split_whitespace().next() {
                    if validate_tunnel_unit(unit).is_ok() && !units.contains(&unit.to_string()) {
                        units.push(unit.to_string());
                    }
                }
            }
        }
    }
    units.sort();
    units
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_available();

    // WireGuard
    let wg_bin = find_bin_opt(&["wg"]);
    let wg_version = wg_bin
        .as_deref()
        .map(|b| cmd_version(b, &["--version"]))
        .unwrap_or_default();
    let (wg_interfaces, wg_peers, wg_note) = match wg_bin.as_deref() {
        Some(bin) => match Command::new(bin).args(["show", "all", "dump"]).output() {
            Ok(out) if out.status.success() => {
                let (ifaces, peers) = parse_wg_dump(&String::from_utf8_lossy(&out.stdout));
                (ifaces, peers, String::new())
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                (
                    Vec::new(),
                    Vec::new(),
                    if stderr.is_empty() {
                        "wg show all dump exited non-zero (may require root/CAP_NET_ADMIN).".into()
                    } else {
                        stderr
                    },
                )
            }
            Err(e) => (Vec::new(), Vec::new(), format!("wg exec failed: {e}")),
        },
        None => (Vec::new(), Vec::new(), String::new()),
    };

    // Build allowlisted wg-quick@ units list from systemd + live interfaces.
    let mut wg_unit_names = list_wg_quick_units();
    for iface in &wg_interfaces {
        if let Some(name) = iface.get("interface").and_then(|v| v.as_str()) {
            let unit = format!("wg-quick@{name}.service");
            if validate_tunnel_unit(&unit).is_ok() && !wg_unit_names.contains(&unit) {
                wg_unit_names.push(unit);
            }
        }
    }
    wg_unit_names.sort();

    // Tailscale
    let ts_bin = find_bin_opt(&["tailscale"]);
    let ts_version = ts_bin
        .as_deref()
        .map(|b| cmd_version(b, &["version"]))
        .unwrap_or_default();
    let (ts_unit, ts_active, ts_sub) = systemd_state("tailscaled.service");
    let (ts_status, ts_note) = match ts_bin.as_deref() {
        Some(bin) => match Command::new(bin).args(["status", "--json"]).output() {
            Ok(out) if out.status.success() => {
                match parse_tailscale_status(&String::from_utf8_lossy(&out.stdout)) {
                    Some(summary) => (summary, String::new()),
                    None => (Value::Null, "failed to parse tailscale JSON status".into()),
                }
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                (
                    Value::Null,
                    if stderr.is_empty() {
                        "tailscale status unavailable".into()
                    } else {
                        stderr
                    },
                )
            }
            Err(e) => (Value::Null, format!("tailscale exec failed: {e}")),
        },
        None => (Value::Null, String::new()),
    };

    // Cloudflared
    let cf_bin = find_bin_opt(&["cloudflared"]);
    let cf_version = cf_bin
        .as_deref()
        .map(|b| cmd_version(b, &["--version"]))
        .unwrap_or_default();
    let (cf_unit, cf_active, cf_sub) = systemd_state("cloudflared.service");

    // SSH / autossh tunnels (read-only)
    let ssh_tunnels = Command::new("ps")
        .args(["-eo", "pid=,comm=,args="])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_ssh_tunnels(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();

    let mut services: Vec<Value> = wg_unit_names
        .into_iter()
        .map(|u| {
            let (unit, active, sub) = systemd_state(&u);
            json!({
                "label": format!("WireGuard ({})", u.trim_start_matches("wg-quick@").trim_end_matches(".service")),
                "unit": unit,
                "active_state": active,
                "sub_state": sub,
                "installed": true,
            })
        })
        .collect();
    services.push(json!({
        "label": "Tailscale",
        "unit": ts_unit,
        "active_state": ts_active,
        "sub_state": ts_sub,
        "installed": ts_bin.is_some() || ts_active != "not-found",
    }));
    services.push(json!({
        "label": "Cloudflared",
        "unit": cf_unit,
        "active_state": cf_active,
        "sub_state": cf_sub,
        "installed": cf_bin.is_some() || cf_active != "not-found",
    }));

    json!({
        "source": "linux-tunnels",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "providers": [
            {
                "id": "wireguard",
                "name": "WireGuard",
                "installed": wg_bin.is_some(),
                "binary": wg_bin.unwrap_or_default(),
                "version": wg_version,
                "detail": if wg_note.is_empty() {
                    format!("{} interface(s), {} peer(s) (private & preshared keys omitted)", wg_interfaces.len(), wg_peers.len())
                } else {
                    wg_note
                },
            },
            {
                "id": "tailscale",
                "name": "Tailscale",
                "installed": ts_bin.is_some() || ts_active != "not-found",
                "binary": ts_bin.unwrap_or_default(),
                "version": ts_version,
                "detail": if ts_note.is_empty() {
                    format!("systemd: {ts_active}")
                } else {
                    ts_note
                },
            },
            {
                "id": "cloudflared",
                "name": "Cloudflared",
                "installed": cf_bin.is_some() || cf_active != "not-found",
                "binary": cf_bin.unwrap_or_default(),
                "version": cf_version,
                "detail": format!("systemd: {cf_active}"),
            },
            {
                "id": "ssh",
                "name": "SSH / autossh Tunnels",
                "installed": true,
                "binary": find_bin_opt(&["ssh"]).unwrap_or_default(),
                "version": "",
                "detail": format!("{} active forward process(es) (read-only)", ssh_tunnels.len()),
            },
        ],
        "services": services,
        "wireguard": {
            "interfaces": wg_interfaces,
            "peers": wg_peers,
        },
        "tailscale": ts_status,
        "ssh_tunnels": ssh_tunnels,
    })
}

#[cfg(unix)]
fn service_action(body: &Value) -> Value {
    let unit = body.get("unit").and_then(|v| v.as_str()).unwrap_or("").trim();
    let raw_action = body.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();

    if let Err(e) = validate_tunnel_unit(unit) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    let action = match parse_tunnel_action(raw_action) {
        Ok(a) => a,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };

    match helper_rpc(
        HelperOp::SystemdAction {
            unit: unit.to_string(),
            action,
        },
        12,
    ) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

#[cfg(windows)]
fn find_win_bin(name: &str, extra_dirs: &[&str]) -> Option<String> {
    if let Ok(out) = Command::new("where").arg(name).output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let t = line.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    for dir in extra_dirs {
        let p = format!("{dir}\\{name}");
        if std::path::Path::new(&p).is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(windows)]
fn overview() -> Value {
    let ts_bin = find_win_bin("tailscale.exe", &["C:\\Program Files\\Tailscale"]);
    let cf_bin = find_win_bin(
        "cloudflared.exe",
        &[
            "C:\\Program Files (x86)\\cloudflared",
            "C:\\Program Files\\cloudflared",
        ],
    );
    let wg_bin = find_win_bin("wireguard.exe", &["C:\\Program Files\\WireGuard"]);

    json!({
        "source": "windows-tunnels",
        "pid": std::process::id(),
        "helper_available": false,
        "note": "Windows detects installed tunnel clients. Live WireGuard/Tailscale/SSH inspection and systemd service actions run on Linux.",
        "providers": [
            {
                "id": "wireguard",
                "name": "WireGuard",
                "installed": wg_bin.is_some(),
                "binary": wg_bin.unwrap_or_default(),
                "version": "",
                "detail": "Desktop client detection",
            },
            {
                "id": "tailscale",
                "name": "Tailscale",
                "installed": ts_bin.is_some(),
                "binary": ts_bin.unwrap_or_default(),
                "version": "",
                "detail": "Client detection",
            },
            {
                "id": "cloudflared",
                "name": "Cloudflared",
                "installed": cf_bin.is_some(),
                "binary": cf_bin.unwrap_or_default(),
                "version": "",
                "detail": "Client detection",
            },
        ],
        "services": [],
        "wireguard": { "interfaces": [], "peers": [] },
        "tailscale": Value::Null,
        "ssh_tunnels": [],
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        #[cfg(unix)]
        ("POST", "/service-action") => service_action(_body),
        #[cfg(not(unix))]
        ("POST", "/service-action") => json!({
            "status": 501,
            "body": { "error": "tunnel service actions via ferrohelm-helper are Linux-only" }
        }),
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
                result: Some(json!({
                    "ok": true,
                    "id": "tunnels",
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
                result: Some(handle_http(&req.params)),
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
    fn wg_dump_omits_private_and_preshared_keys() {
        let secret_priv = "SUPER_SECRET_PRIVATE_KEY_BASE64_VALUE_12345=";
        let secret_psk = "SUPER_SECRET_PRESHARED_KEY_BASE64_67890=";
        let dump = format!(
            "wg0\t{secret_priv}\tPUBKEY_IFACE_ABC=\t51820\toff\n\
             wg0\tPUBKEY_PEER_XYZ=\t{secret_psk}\t198.51.100.1:51820\t10.0.0.2/32\t1700000000\t1024\t2048\t25\n\
             wg0\tmalformed\tonly-three\n"
        );
        let (ifaces, peers) = parse_wg_dump(&dump);
        assert_eq!(ifaces.len(), 1);
        assert_eq!(peers.len(), 1);

        let serialized = serde_json::to_string(&json!({ "interfaces": ifaces, "peers": peers })).unwrap();
        assert!(!serialized.contains(secret_priv));
        assert!(!serialized.contains(secret_psk));
        assert!(!serialized.contains("private_key"));
        assert!(!serialized.contains("preshared_key"));

        assert_eq!(ifaces[0]["interface"], "wg0");
        assert_eq!(ifaces[0]["public_key"], "PUBKEY_IFACE_ABC=");
        assert_eq!(ifaces[0]["listen_port"], 51820);
        assert_eq!(peers[0]["public_key"], "PUBKEY_PEER_XYZ=");
        assert_eq!(peers[0]["endpoint"], "198.51.100.1:51820");
        assert_eq!(peers[0]["transfer_rx"], 1024);
        assert_eq!(peers[0]["transfer_tx"], 2048);
    }

    #[test]
    fn tunnel_unit_allowlist() {
        assert!(validate_tunnel_unit("tailscaled.service").is_ok());
        assert!(validate_tunnel_unit("cloudflared.service").is_ok());
        assert!(validate_tunnel_unit("wg-quick@wg0.service").is_ok());
        assert!(validate_tunnel_unit("wg-quick@home-vpn_1.service").is_ok());

        assert!(validate_tunnel_unit("sshd.service").is_err());
        assert!(validate_tunnel_unit("nginx.service").is_err());
        assert!(validate_tunnel_unit("wg-quick@.service").is_err());
        assert!(validate_tunnel_unit("wg-quick@-wg0.service").is_err());
        assert!(validate_tunnel_unit("wg-quick@../x.service").is_err());
        assert!(validate_tunnel_unit("wg-quick@wg0;id.service").is_err());
        assert!(validate_tunnel_unit("wg-quick@iface_name_way_too_long.service").is_err());
    }

    #[test]
    fn tailscale_and_ssh_parsers() {
        let ts = json!({
            "BackendState": "Running",
            "CurrentTailnet": { "Name": "example.ts.net" },
            "Self": {
                "HostName": "pi-node",
                "DNSName": "pi-node.example.ts.net.",
                "TailscaleIPs": ["100.64.0.1"],
                "NodeKey": "nodekey:SECRET"
            },
            "Peer": {
                "k1": {
                    "HostName": "laptop",
                    "DNSName": "laptop.example.ts.net.",
                    "TailscaleIPs": ["100.64.0.2"],
                    "OS": "linux",
                    "Online": true,
                    "Active": false,
                    "ExitNode": false,
                    "RxBytes": 100,
                    "TxBytes": 200
                }
            }
        });
        let summary = parse_tailscale_status(&ts.to_string()).unwrap();
        let text = summary.to_string();
        assert!(!text.contains("nodekey:SECRET"));
        assert_eq!(summary["backend_state"], "Running");
        assert_eq!(summary["self_dns"], "pi-node.example.ts.net");
        assert_eq!(summary["peer_count"], 1);

        let ps = "1234 ssh /usr/bin/ssh -i /home/u/.ssh/id_ed25519 -N -L 8080:127.0.0.1:80 user@host.example\n\
                  2345 autossh /usr/bin/autossh -M 0 -R9000:localhost:9000 ops@bastion\n\
                  3456 ssh /usr/bin/ssh user@no-forward\n";
        let tunnels = parse_ssh_tunnels(ps);
        assert_eq!(tunnels.len(), 2);
        assert_eq!(tunnels[0]["forwards"][0], "-L 8080:127.0.0.1:80");
        assert_eq!(tunnels[0]["destination"], "user@host.example");
        assert!(!serde_json::to_string(&tunnels).unwrap().contains("id_ed25519"));
    }
}
