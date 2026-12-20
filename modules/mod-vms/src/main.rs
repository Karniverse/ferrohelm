//! Standalone FerroHelm external module: `vms`.
//!
//! Lists KVM/libvirt domains on Linux (`virsh -r list --all`) and Hyper-V VMs on Windows
//! (`Get-VM`). Lifecycle operations (`start`, `shutdown`, `reboot`, `pause`, `resume`)
//! are strictly validated and executed via `ferrohelm-helper` (`HelperOp::VmAction`).

#[cfg(unix)]
use ferrohelm_sdk::helper::HelperOp;
#[cfg(any(unix, test))]
use ferrohelm_sdk::helper::{VmVerb, validate_vm_name};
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

#[cfg(any(unix, test))]
fn parse_vm_action(raw: &str) -> Result<VmVerb, &'static str> {
    match raw {
        "start" => Ok(VmVerb::Start),
        "shutdown" => Ok(VmVerb::Shutdown),
        "reboot" => Ok(VmVerb::Reboot),
        "pause" => Ok(VmVerb::Pause),
        "resume" => Ok(VmVerb::Resume),
        _ => Err("action must be one of: start, shutdown, reboot, pause, resume"),
    }
}

/// Parses `virsh -r list --all` tabular output into structured `{ id, name, state }` rows.
#[cfg(any(unix, test))]
fn parse_virsh_list(output: &str) -> Vec<Value> {
    let mut vms = Vec::new();
    let mut past_sep = false;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !past_sep {
            if trimmed.bytes().all(|b| b == b'-') && trimmed.len() >= 3 {
                past_sep = true;
            }
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(id) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let state_parts: Vec<&str> = parts.collect();
        let state = if state_parts.is_empty() {
            "unknown".to_string()
        } else {
            state_parts.join(" ")
        };
        vms.push(json!({
            "id": id,
            "name": name,
            "state": state,
            "cpu_usage": Value::Null,
            "memory_assigned": Value::Null,
        }));
    }

    vms
}

#[cfg(unix)]
fn overview() -> Value {
    let helper_ok = helper_available();
    let kvm_present = std::path::Path::new("/dev/kvm").exists();
    let virsh_bin = find_bin_opt(&["virsh"]);
    let qemu_x86 = find_bin_opt(&["qemu-system-x86_64"]);
    let qemu_arm = find_bin_opt(&["qemu-system-aarch64"]);

    let (vms, note) = match virsh_bin.as_deref() {
        Some(bin) => match Command::new(bin).args(["-r", "list", "--all"]).output() {
            Ok(out) if out.status.success() => {
                (parse_virsh_list(&String::from_utf8_lossy(&out.stdout)), String::new())
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                (
                    Vec::new(),
                    if stderr.is_empty() {
                        "virsh -r list --all failed (is libvirtd running?)".into()
                    } else {
                        stderr
                    },
                )
            }
            Err(e) => (Vec::new(), format!("virsh exec failed: {e}")),
        },
        None => (Vec::new(), "virsh not installed; install libvirt-clients to list KVM domains.".into()),
    };

    json!({
        "source": "linux-libvirt",
        "pid": std::process::id(),
        "helper_available": helper_ok,
        "note": note,
        "capabilities": {
            "kvm": kvm_present,
            "virsh": virsh_bin.unwrap_or_default(),
            "qemu_x86_64": qemu_x86.unwrap_or_default(),
            "qemu_aarch64": qemu_arm.unwrap_or_default(),
        },
        "vms": vms,
    })
}

#[cfg(unix)]
fn vm_action(body: &Value) -> Value {
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
    let raw_action = body.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();

    if let Err(e) = validate_vm_name(name) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    let action = match parse_vm_action(raw_action) {
        Ok(a) => a,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };

    match helper_rpc(
        HelperOp::VmAction {
            name: name.to_string(),
            action,
        },
        15,
    ) {
        Ok(res) => json!({ "status": 200, "body": res }),
        Err(e) if e.contains("not configured") || e.contains("unavailable") => {
            json!({ "status": 503, "body": { "error": e } })
        }
        Err(e) => json!({ "status": 500, "body": { "error": e } }),
    }
}

#[cfg(windows)]
fn hyperv_state_label(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_ascii_lowercase();
    }
    match v.as_i64() {
        Some(1) => "other",
        Some(2) => "running",
        Some(3) => "off",
        Some(4) => "stopping",
        Some(6) => "saved",
        Some(9) => "paused",
        Some(10) => "starting",
        Some(11) => "reset",
        _ => "unknown",
    }
    .to_string()
}

#[cfg(windows)]
fn overview() -> Value {
    let ps_cmd = "Get-VM | Select-Object Name, State, CPUUsage, MemoryAssigned | ConvertTo-Json -Compress";
    let (hyperv_ok, vms, note) = match Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps_cmd])
        .output()
    {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if text.is_empty() {
                (true, Vec::new(), String::new())
            } else {
                match serde_json::from_str::<Value>(&text) {
                    Ok(parsed) => {
                        let items = match parsed {
                            Value::Array(arr) => arr,
                            obj @ Value::Object(_) => vec![obj],
                            _ => Vec::new(),
                        };
                        let mapped = items
                            .into_iter()
                            .map(|vm| {
                                let state = vm.get("State").map(hyperv_state_label).unwrap_or_else(|| "unknown".into());
                                json!({
                                    "id": "—",
                                    "name": vm.get("Name").and_then(|v| v.as_str()).unwrap_or(""),
                                    "state": state,
                                    "cpu_usage": vm.get("CPUUsage").cloned().unwrap_or(Value::Null),
                                    "memory_assigned": vm.get("MemoryAssigned").cloned().unwrap_or(Value::Null),
                                })
                            })
                            .collect();
                        (true, mapped, String::new())
                    }
                    Err(e) => (true, Vec::new(), format!("failed to parse Get-VM JSON: {e}")),
                }
            }
        }
        Ok(_) => (
            false,
            Vec::new(),
            "Hyper-V PowerShell module unavailable or requires elevation.".into(),
        ),
        Err(e) => (false, Vec::new(), format!("powershell unavailable: {e}")),
    };

    json!({
        "source": "windows-hyperv",
        "pid": std::process::id(),
        "helper_available": false,
        "note": note,
        "capabilities": {
            "hyperv": hyperv_ok,
        },
        "vms": vms,
    })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("/");
    let _body = params.get("body").unwrap_or(&Value::Null);

    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => json!({ "status": 200, "body": overview() }),
        #[cfg(unix)]
        ("POST", "/action") => vm_action(_body),
        #[cfg(not(unix))]
        ("POST", "/action") => json!({
            "status": 501,
            "body": { "error": "VM lifecycle actions via ferrohelm-helper are Linux-only" }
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
                    "id": "vms",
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
    fn virsh_list_parser_handles_multiword_states() {
        let out = " Id   Name           State\n\
                   ---------------------------------\n\
                    1    debian-lab     running\n\
                    2    win-test       paused\n\
                    -    alpine-base    shut off\n\
                    3    db-node        in shutdown\n";
        let vms = parse_virsh_list(out);
        assert_eq!(vms.len(), 4);
        assert_eq!(vms[0]["id"], "1");
        assert_eq!(vms[0]["name"], "debian-lab");
        assert_eq!(vms[0]["state"], "running");
        assert_eq!(vms[1]["state"], "paused");
        assert_eq!(vms[2]["id"], "-");
        assert_eq!(vms[2]["name"], "alpine-base");
        assert_eq!(vms[2]["state"], "shut off");
        assert_eq!(vms[3]["state"], "in shutdown");

        let empty = " Id   Name   State\n-------------------\n";
        assert!(parse_virsh_list(empty).is_empty());
    }

    #[test]
    fn vm_action_and_name_validation() {
        assert_eq!(parse_vm_action("start"), Ok(VmVerb::Start));
        assert_eq!(parse_vm_action("shutdown"), Ok(VmVerb::Shutdown));
        assert_eq!(parse_vm_action("reboot"), Ok(VmVerb::Reboot));
        assert_eq!(parse_vm_action("pause"), Ok(VmVerb::Pause));
        assert_eq!(parse_vm_action("resume"), Ok(VmVerb::Resume));
        assert!(parse_vm_action("destroy").is_err());
        assert!(parse_vm_action("delete").is_err());
        assert!(parse_vm_action("").is_err());

        assert!(validate_vm_name("debian-12_lab.01").is_ok());
        assert!(validate_vm_name("").is_err());
        assert!(validate_vm_name("-bad").is_err());
        assert!(validate_vm_name("a..b").is_err());
        assert!(validate_vm_name("vm;id").is_err());
        assert!(validate_vm_name("vm name").is_err());
    }
}
