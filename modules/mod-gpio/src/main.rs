//! Standalone FerroHelm external module: `gpio` (Linux-only SBC GPIO, PWM, Edge Watch, I2C, Thermal Rules).

use ferrohelm_sdk::helper::{validate_gpio_chip, validate_gpio_offset};
#[cfg(unix)]
use ferrohelm_sdk::helper::{
    GpioOp, HelperOp, validate_gpio_value, validate_pulse_ms, validate_pwm_params,
};
use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

const STATE_FILE: &str = "gpio-state.json";
const MAX_LABELS: usize = 128;
const MAX_RULES: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct ThermalRule {
    id: String,
    name: String,
    zone_type: String,
    threshold_c: f64,
    hysteresis_c: f64,
    chip: String,
    offset: u32,
    active_high: bool,
    enabled: bool,
    #[serde(default)]
    last_active: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct GpioState {
    #[serde(default)]
    labels: BTreeMap<String, String>,
    #[serde(default)]
    rules: Vec<ThermalRule>,
}

fn state_path() -> PathBuf {
    let dir = std::env::var("FH_STATE_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./state"));
    dir.join(STATE_FILE)
}

fn load_state() -> GpioState {
    let p = state_path();
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_state(state: &GpioState) -> Result<(), String> {
    let p = state_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir state dir failed: {e}"))?;
    }
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, &bytes).map_err(|e| format!("write state tmp failed: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &p).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename state failed: {e}")
    })
}

fn sanitize_label(raw: &str) -> Result<String, String> {
    let clean = raw.trim();
    if clean.len() > 48 {
        return Err("label must be at most 48 characters".into());
    }
    if clean.chars().any(|c| c.is_control()) {
        return Err("label must not contain control characters".into());
    }
    Ok(clean.to_string())
}

#[cfg(any(unix, test))]
fn evaluate_rule_action(rule: &ThermalRule, temp_c: f64) -> Option<bool> {
    if !rule.enabled {
        return None;
    }
    let off_temp = rule.threshold_c - rule.hysteresis_c;
    if temp_c >= rule.threshold_c {
        if rule.last_active != Some(true) {
            return Some(true);
        }
    } else if temp_c <= off_temp {
        if rule.last_active != Some(false) {
            return Some(false);
        }
    }
    None
}

#[cfg(unix)]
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

#[cfg(unix)]
fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key { Some(percent_decode(v)) } else { None }
    })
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
    let sock_path = std::env::var("FH_HELPER_SOCKET")
        .ok()
        .filter(|s| !s.trim().is_empty())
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
fn dispatch_gpio(action: GpioOp, timeout_secs: u64) -> Value {
    match call_helper(&HelperOp::GpioOp { action }, timeout_secs) {
        Ok(val) => json!({ "status": 200, "body": val }),
        Err(HelperErr::Unavailable(msg)) => json!({ "status": 503, "body": { "error": msg } }),
        Err(HelperErr::Rpc(msg)) => json!({ "status": 400, "body": { "error": msg } }),
    }
}

#[cfg(unix)]
fn handle_overview() -> Value {
    let state = load_state();
    match call_helper(&HelperOp::GpioOp { action: GpioOp::ListChips }, 8) {
        Ok(mut gpio) => {
            let pwm = call_helper(&HelperOp::GpioOp { action: GpioOp::ListPwm }, 5)
                .unwrap_or_else(|_| json!({ "available": false, "chips": [] }));
            let thermals = call_helper(&HelperOp::GpioOp { action: GpioOp::ReadThermals }, 5)
                .ok()
                .and_then(|v| v.get("zones").cloned())
                .unwrap_or_else(|| json!([]));
            if let Some(obj) = gpio.as_object_mut() {
                obj.insert("helper_available".into(), json!(true));
                obj.insert("pid".into(), json!(std::process::id()));
                obj.insert("labels".into(), json!(state.labels));
                obj.insert("rules".into(), json!(state.rules));
                obj.insert("pwm".into(), pwm);
                obj.insert("thermals".into(), thermals);
            }
            json!({ "status": 200, "body": gpio })
        }
        Err(e) => {
            let msg = match e {
                HelperErr::Unavailable(m) | HelperErr::Rpc(m) => m,
            };
            json!({
                "status": 200,
                "body": {
                    "ok": true,
                    "available": false,
                    "helper_available": false,
                    "pid": std::process::id(),
                    "chips": [],
                    "held": [],
                    "labels": state.labels,
                    "rules": state.rules,
                    "pwm": { "available": false, "chips": [] },
                    "thermals": [],
                    "note": msg,
                }
            })
        }
    }
}

#[cfg(not(unix))]
fn handle_overview() -> Value {
    let state = load_state();
    json!({
        "status": 200,
        "body": {
            "ok": true,
            "available": false,
            "helper_available": false,
            "pid": std::process::id(),
            "chips": [],
            "held": [],
            "labels": state.labels,
            "rules": state.rules,
            "pwm": { "available": false, "chips": [] },
            "thermals": [],
            "note": "GPIO / PWM / I2C controllers are Linux-only.",
        }
    })
}

fn handle_save_label(body: &Value) -> Value {
    let chip = body.get("chip").and_then(Value::as_str).unwrap_or("").trim();
    let offset = body.get("offset").and_then(Value::as_u64).unwrap_or(u64::MAX) as u32;
    let raw_lbl = body.get("label").and_then(Value::as_str).unwrap_or("");
    if let Err(e) = validate_gpio_chip(chip).and_then(|_| validate_gpio_offset(offset)) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    let clean = match sanitize_label(raw_lbl) {
        Ok(s) => s,
        Err(e) => return json!({ "status": 400, "body": { "error": e } }),
    };
    let mut state = load_state();
    let key = format!("{chip}:{offset}");
    if clean.is_empty() {
        state.labels.remove(&key);
    } else {
        if !state.labels.contains_key(&key) && state.labels.len() >= MAX_LABELS {
            return json!({ "status": 400, "body": { "error": "maximum of 128 pin labels reached" } });
        }
        state.labels.insert(key, clean);
    }
    if let Err(e) = save_state(&state) {
        return json!({ "status": 500, "body": { "error": e } });
    }
    json!({ "status": 200, "body": { "ok": true, "labels": state.labels } })
}

fn handle_save_rule(body: &Value) -> Value {
    let name = match sanitize_label(body.get("name").and_then(Value::as_str).unwrap_or("")) {
        Ok(s) if !s.is_empty() => s,
        _ => return json!({ "status": 400, "body": { "error": "rule name is required (1-48 chars)" } }),
    };
    let zone_type = body.get("zone_type").and_then(Value::as_str).unwrap_or("").trim();
    if zone_type.is_empty() || zone_type.len() > 64 {
        return json!({ "status": 400, "body": { "error": "thermal zone type is required" } });
    }
    let threshold_c = body.get("threshold_c").and_then(Value::as_f64).unwrap_or(-1.0);
    let hysteresis_c = body.get("hysteresis_c").and_then(Value::as_f64).unwrap_or(5.0);
    if !(20.0..=105.0).contains(&threshold_c) || !(0.5..=25.0).contains(&hysteresis_c) {
        return json!({ "status": 400, "body": { "error": "threshold must be 20-105°C and hysteresis 0.5-25°C" } });
    }
    let chip = body.get("chip").and_then(Value::as_str).unwrap_or("").trim();
    let offset = body.get("offset").and_then(Value::as_u64).unwrap_or(u64::MAX) as u32;
    if let Err(e) = validate_gpio_chip(chip).and_then(|_| validate_gpio_offset(offset)) {
        return json!({ "status": 400, "body": { "error": e } });
    }
    let active_high = body.get("active_high").and_then(Value::as_bool).unwrap_or(true);
    let enabled = body.get("enabled").and_then(Value::as_bool).unwrap_or(true);

    let mut state = load_state();
    let req_id = body.get("id").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if !req_id.is_empty() {
        if let Some(existing) = state.rules.iter_mut().find(|r| r.id == req_id) {
            existing.name = name;
            existing.zone_type = zone_type.into();
            existing.threshold_c = threshold_c;
            existing.hysteresis_c = hysteresis_c;
            existing.chip = chip.into();
            existing.offset = offset;
            existing.active_high = active_high;
            existing.enabled = enabled;
        } else {
            return json!({ "status": 404, "body": { "error": "rule not found" } });
        }
    } else {
        if state.rules.len() >= MAX_RULES {
            return json!({ "status": 400, "body": { "error": "maximum of 16 thermal rules reached" } });
        }
        let id = format!(
            "r-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        );
        state.rules.push(ThermalRule {
            id,
            name,
            zone_type: zone_type.into(),
            threshold_c,
            hysteresis_c,
            chip: chip.into(),
            offset,
            active_high,
            enabled,
            last_active: None,
        });
    }
    if let Err(e) = save_state(&state) {
        return json!({ "status": 500, "body": { "error": e } });
    }
    json!({ "status": 200, "body": { "ok": true, "rules": state.rules } })
}

fn handle_delete_rule(body: &Value) -> Value {
    let id = body.get("id").and_then(Value::as_str).unwrap_or("").trim();
    if id.is_empty() {
        return json!({ "status": 400, "body": { "error": "rule id is required" } });
    }
    let mut state = load_state();
    let before = state.rules.len();
    state.rules.retain(|r| r.id != id);
    if state.rules.len() == before {
        return json!({ "status": 404, "body": { "error": "rule not found" } });
    }
    if let Err(e) = save_state(&state) {
        return json!({ "status": 500, "body": { "error": e } });
    }
    json!({ "status": 200, "body": { "ok": true, "rules": state.rules } })
}

#[cfg(unix)]
fn handle_eval_rules() -> Value {
    let thermals = match call_helper(&HelperOp::GpioOp { action: GpioOp::ReadThermals }, 5) {
        Ok(v) => v.get("zones").and_then(Value::as_array).cloned().unwrap_or_default(),
        Err(e) => {
            let msg = match e { HelperErr::Unavailable(m) | HelperErr::Rpc(m) => m };
            return json!({ "status": 503, "body": { "error": msg } });
        }
    };
    let mut state = load_state();
    let mut actions = Vec::new();
    let mut dirty = false;
    for rule in &mut state.rules {
        let Some(temp_c) = thermals
            .iter()
            .find(|z| z.get("type").and_then(Value::as_str) == Some(rule.zone_type.as_str()))
            .and_then(|z| z.get("temp_c").and_then(Value::as_f64))
        else {
            continue;
        };
        if let Some(activate) = evaluate_rule_action(rule, temp_c) {
            let target_val = if activate {
                if rule.active_high { 1 } else { 0 }
            } else if rule.active_high { 0 } else { 1 };
            match call_helper(
                &HelperOp::GpioOp {
                    action: GpioOp::SetOutput {
                        chip: rule.chip.clone(),
                        offset: rule.offset,
                        value: target_val,
                        active_low: false,
                    },
                },
                5,
            ) {
                Ok(_) => {
                    rule.last_active = Some(activate);
                    dirty = true;
                    actions.push(json!({
                        "rule": rule.name,
                        "temp_c": temp_c,
                        "active": activate,
                        "pin": format!("{}:{}", rule.chip, rule.offset),
                        "value": target_val,
                    }));
                }
                Err(e) => {
                    let msg = match e { HelperErr::Unavailable(m) | HelperErr::Rpc(m) => m };
                    actions.push(json!({ "rule": rule.name, "error": msg }));
                }
            }
        }
    }
    if dirty {
        let _ = save_state(&state);
    }
    json!({ "status": 200, "body": { "ok": true, "thermals": thermals, "actions": actions, "rules": state.rules } })
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(Value::as_str).unwrap_or("GET");
    let path = params.get("path").and_then(Value::as_str).unwrap_or("/");
    #[cfg(unix)]
    let query = params.get("query").and_then(Value::as_str).unwrap_or("");
    let body = params.get("body").unwrap_or(&Value::Null);
    match (method, path) {
        ("GET", "/") | ("GET", "/overview") => handle_overview(),
        ("POST", "/label") => handle_save_label(body),
        ("POST", "/rules") => handle_save_rule(body),
        ("POST", "/rules/delete") => handle_delete_rule(body),
        #[cfg(not(unix))]
        ("GET", "/line") | ("GET", "/pwm") | ("GET", "/watch") | ("GET", "/i2c") | ("GET", "/thermals")
        | ("POST", "/output") | ("POST", "/pulse") | ("POST", "/release") | ("POST", "/pwm") | ("POST", "/rules/eval") => {
            json!({ "status": 501, "body": { "error": "GPIO / PWM / I2C hardware operations require Linux." } })
        }
        #[cfg(unix)]
        ("GET", "/line") => {
            let chip = query_param(query, "chip").unwrap_or_default();
            let offset = query_param(query, "offset").and_then(|s| s.parse::<u32>().ok()).unwrap_or(u32::MAX);
            if let Err(e) = validate_gpio_chip(&chip).and_then(|_| validate_gpio_offset(offset)) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_gpio(GpioOp::ReadLine { chip, offset }, 5)
        }
        #[cfg(unix)]
        ("POST", "/output") => {
            let chip = body.get("chip").and_then(Value::as_str).unwrap_or("").trim();
            let offset = body.get("offset").and_then(Value::as_u64).unwrap_or(u64::MAX) as u32;
            let value = body.get("value").and_then(Value::as_u64).unwrap_or(u64::MAX) as u8;
            let active_low = body.get("active_low").and_then(Value::as_bool).unwrap_or(false);
            if let Err(e) = validate_gpio_chip(chip)
                .and_then(|_| validate_gpio_offset(offset))
                .and_then(|_| validate_gpio_value(value))
            {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_gpio(GpioOp::SetOutput { chip: chip.into(), offset, value, active_low }, 6)
        }
        #[cfg(unix)]
        ("POST", "/pulse") => {
            let chip = body.get("chip").and_then(Value::as_str).unwrap_or("").trim();
            let offset = body.get("offset").and_then(Value::as_u64).unwrap_or(u64::MAX) as u32;
            let value = body.get("value").and_then(Value::as_u64).unwrap_or(1) as u8;
            let duration_ms = body.get("duration_ms").and_then(Value::as_u64).unwrap_or(500) as u32;
            let active_low = body.get("active_low").and_then(Value::as_bool).unwrap_or(false);
            if let Err(e) = validate_gpio_chip(chip)
                .and_then(|_| validate_gpio_offset(offset))
                .and_then(|_| validate_gpio_value(value))
                .and_then(|_| validate_pulse_ms(duration_ms))
            {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_gpio(
                GpioOp::PulseOutput { chip: chip.into(), offset, value, duration_ms, active_low },
                12,
            )
        }
        #[cfg(unix)]
        ("POST", "/release") => {
            if body.get("all").and_then(Value::as_bool).unwrap_or(false) {
                return dispatch_gpio(GpioOp::ReleaseAll, 5);
            }
            let chip = body.get("chip").and_then(Value::as_str).unwrap_or("").trim();
            let offset = body.get("offset").and_then(Value::as_u64).unwrap_or(u64::MAX) as u32;
            if let Err(e) = validate_gpio_chip(chip).and_then(|_| validate_gpio_offset(offset)) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_gpio(GpioOp::ReleaseLine { chip: chip.into(), offset }, 5)
        }
        #[cfg(unix)]
        ("GET", "/pwm") => dispatch_gpio(GpioOp::ListPwm, 5),
        #[cfg(unix)]
        ("POST", "/pwm") => {
            let chip = body.get("chip").and_then(Value::as_u64).unwrap_or(u64::MAX) as u32;
            let channel = body.get("channel").and_then(Value::as_u64).unwrap_or(u64::MAX) as u32;
            let enabled = body.get("enabled").and_then(Value::as_bool).unwrap_or(false);
            let freq_hz = body.get("freq_hz").and_then(Value::as_u64).unwrap_or(0) as u32;
            let duty_pct = body.get("duty_pct").and_then(Value::as_u64).unwrap_or(255) as u8;
            if let Err(e) = validate_pwm_params(chip, channel, freq_hz, duty_pct) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_gpio(GpioOp::SetPwm { chip, channel, enabled, freq_hz, duty_pct }, 6)
        }
        #[cfg(unix)]
        ("GET", "/watch") => {
            let chip = query_param(query, "chip").unwrap_or_default();
            let offset = query_param(query, "offset").and_then(|s| s.parse::<u32>().ok()).unwrap_or(u32::MAX);
            let timeout_ms = query_param(query, "timeout_ms").and_then(|s| s.parse::<u32>().ok()).unwrap_or(1500).clamp(100, 3000);
            if let Err(e) = validate_gpio_chip(&chip).and_then(|_| validate_gpio_offset(offset)) {
                return json!({ "status": 400, "body": { "error": e } });
            }
            dispatch_gpio(GpioOp::PollEdge { chip, offset, timeout_ms }, 6)
        }
        #[cfg(unix)]
        ("GET", "/i2c") => dispatch_gpio(GpioOp::ScanI2c, 15),
        #[cfg(unix)]
        ("GET", "/thermals") => dispatch_gpio(GpioOp::ReadThermals, 5),
        #[cfg(unix)]
        ("POST", "/rules/eval") => handle_eval_rules(),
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
                    "id": "gpio",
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
    fn thermal_rule_hysteresis_transitions_cleanly() {
        let mut rule = ThermalRule {
            id: "r1".into(),
            name: "Fan".into(),
            zone_type: "cpu-thermal".into(),
            threshold_c: 60.0,
            hysteresis_c: 5.0,
            chip: "gpiochip0".into(),
            offset: 73,
            active_high: true,
            enabled: true,
            last_active: None,
        };
        assert_eq!(evaluate_rule_action(&rule, 58.0), None);
        assert_eq!(evaluate_rule_action(&rule, 60.0), Some(true));
        rule.last_active = Some(true);
        assert_eq!(evaluate_rule_action(&rule, 57.0), None); // inside hysteresis band
        assert_eq!(evaluate_rule_action(&rule, 55.0), Some(false));
        rule.last_active = Some(false);
        assert_eq!(evaluate_rule_action(&rule, 59.9), None);
        rule.enabled = false;
        assert_eq!(evaluate_rule_action(&rule, 90.0), None);
    }

    #[test]
    fn sanitizes_labels_and_rejects_bad_rules() {
        assert_eq!(sanitize_label("  Rack Fan  ").unwrap(), "Rack Fan");
        assert!(sanitize_label(&"x".repeat(49)).is_err());
        assert!(sanitize_label("bad\nline").is_err());
        let bad = handle_save_rule(&json!({
            "name": "Bad",
            "zone_type": "cpu-thermal",
            "threshold_c": 150.0,
            "chip": "gpiochip0",
            "offset": 1
        }));
        assert_eq!(bad["status"], 400);
    }
}
