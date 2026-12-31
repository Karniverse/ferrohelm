//! On-demand external module runner, signed installer, and UI chunk server.
//!
//! Each external module runs as an isolated child process communicating via
//! length-prefixed JSON RPC over private `stdin`/`stdout` pipes. Idle modules
//! exit automatically after `idle_timeout_secs` (0 MB RSS at rest).

use crate::state::unix_ms;
use ferrohelm_sdk::rpc::{RpcRequest, RpcResponse, decode_frame, encode_frame};
use ferrohelm_sdk::verify::{hex_decode, safe_extract_tar_gz, verify_bundle_signature};
use ferrohelm_sdk::{Arch, Capability, ModuleManifest, ModuleTier, PlatformOs};
use serde::Serialize;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Debug, Clone, Serialize)]
pub struct InstalledModuleStatus {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub capabilities: Vec<ferrohelm_sdk::Capability>,
    pub os: Vec<PlatformOs>,
    pub arch: Vec<Arch>,
    pub ui_entry: Option<String>,
    pub idle_timeout_secs: u64,
    pub running: bool,
    pub pid: Option<u32>,
    pub last_activity_ms: Option<u64>,
}

struct RunningChild {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    next_id: u64,
    last_activity_ms: u64,
    idle_timeout_secs: u64,
}

impl RunningChild {
    fn rpc(&mut self, method: &str, params: serde_json::Value) -> Result<RpcResponse, String> {
        let id = self.next_id;
        self.next_id += 1;
        let req = RpcRequest {
            id,
            method: method.into(),
            params,
        };
        encode_frame(&mut self.stdin, &req).map_err(|e| format!("module write error: {e}"))?;
        let resp: RpcResponse =
            decode_frame(&mut self.stdout).map_err(|e| format!("module read error: {e}"))?;
        self.last_activity_ms = unix_ms();
        Ok(resp)
    }

    fn shutdown(mut self) {
        let _ = self.rpc("core.shutdown", serde_json::json!({}));
        for _ in 0..10 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Built-in official FerroHelm Ed25519 release-signing public key (private key stored only in GitHub Secret `FERROHELM_SIGNING_KEY`).
pub const OFFICIAL_SIGNING_PUBKEY: &str =
    "f7743cde5d11e1f6d28252d69da1ff25a10012b69b2fb99f269a3ec04fd49f19";

pub struct ModuleManager {
    modules_dir: PathBuf,
    keys_path: PathBuf,
    cli_keys: Vec<String>,
    default_idle_secs: AtomicU64,
    helper_socket: String,
    running: Mutex<HashMap<String, Arc<Mutex<RunningChild>>>>,
    wake_reaper: Notify,
}

pub fn current_os() -> PlatformOs {
    if cfg!(windows) {
        PlatformOs::Windows
    } else {
        PlatformOs::Linux
    }
}

pub fn current_arch() -> Arch {
    if cfg!(target_arch = "aarch64") {
        Arch::Aarch64
    } else {
        Arch::X86_64
    }
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn module_binary_name(id: &str) -> String {
    if cfg!(windows) {
        format!("ferrohelm-mod-{id}.exe")
    } else {
        format!("ferrohelm-mod-{id}")
    }
}

impl ModuleManager {
    pub fn new(
        data_dir: &Path,
        cli_keys: Vec<String>,
        default_idle_secs: u64,
        helper_socket: String,
    ) -> io::Result<Self> {
        let modules_dir = data_dir.join("modules");
        std::fs::create_dir_all(&modules_dir)?;
        let keys_path = data_dir.join("trusted_keys.json");
        Ok(Self {
            modules_dir,
            keys_path,
            cli_keys,
            default_idle_secs: AtomicU64::new(default_idle_secs),
            helper_socket,
            running: Mutex::new(HashMap::new()),
            wake_reaper: Notify::new(),
        })
    }

    pub fn set_default_idle_secs(&self, secs: u64) {
        self.default_idle_secs.store(secs, Ordering::Relaxed);
    }

    pub fn persisted_keys(&self) -> Vec<String> {
        std::fs::read_to_string(&self.keys_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
    }

    pub fn all_trusted_keys(&self) -> Vec<String> {
        let mut out = vec![OFFICIAL_SIGNING_PUBKEY.to_string()];
        for k in &self.cli_keys {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(k)) {
                out.push(k.clone());
            }
        }
        for k in self.persisted_keys() {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(&k)) {
                out.push(k);
            }
        }
        out
    }

    pub fn add_trusted_key(&self, key_hex: &str) -> Result<(), String> {
        let clean = key_hex.trim().to_ascii_lowercase();
        let raw = hex_decode(&clean)?;
        if raw.len() != 32 {
            return Err("Ed25519 public key must be 32 bytes (64 hex chars)".into());
        }
        let mut keys = self.persisted_keys();
        if !keys.iter().any(|k| k.eq_ignore_ascii_case(&clean)) {
            keys.push(clean);
            self.write_keys_atomic(&keys)?;
        }
        Ok(())
    }

    pub fn remove_trusted_key(&self, key_hex: &str) -> Result<(), String> {
        let clean = key_hex.trim().to_ascii_lowercase();
        let mut keys = self.persisted_keys();
        keys.retain(|k| !k.eq_ignore_ascii_case(&clean));
        self.write_keys_atomic(&keys)
    }

    fn write_keys_atomic(&self, keys: &[String]) -> Result<(), String> {
        use std::io::Write;
        let json = serde_json::to_string_pretty(keys).map_err(|e| e.to_string())?;
        let tmp = self.keys_path.with_extension("json.tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
        let _ = f.sync_all();
        drop(f);
        std::fs::rename(&tmp, &self.keys_path).map_err(|e| e.to_string())
    }

    pub fn load_manifest(&self, id: &str) -> Result<ModuleManifest, String> {
        if !is_valid_id(id) {
            return Err("invalid module id".into());
        }
        let path = self.modules_dir.join(id).join("manifest.json");
        let raw = std::fs::read_to_string(&path)
            .map_err(|_| format!("module '{id}' is not installed"))?;
        let m: ModuleManifest =
            serde_json::from_str(&raw).map_err(|e| format!("corrupt manifest: {e}"))?;
        m.validate().map_err(str::to_string)?;
        if m.id != id {
            return Err("manifest id does not match directory name".into());
        }
        Ok(m)
    }

    pub fn list_installed(&self) -> Vec<InstalledModuleStatus> {
        let Ok(rd) = std::fs::read_dir(&self.modules_dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for item in rd.flatten() {
            let Ok(ft) = item.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let id = item.file_name().to_string_lossy().into_owned();
            let Ok(m) = self.load_manifest(&id) else {
                continue;
            };
            let (running, pid, last_activity_ms) = self
                .running
                .lock()
                .ok()
                .and_then(|map| map.get(&id).cloned())
                .and_then(|rc| {
                    rc.lock().ok().map(|mut r| {
                        let alive = r.child.try_wait().ok().flatten().is_none();
                        (alive, alive.then_some(r.child.id()), Some(r.last_activity_ms))
                    })
                })
                .unwrap_or((false, None, None));
            let idle_timeout_secs = m
                .idle_timeout_secs
                .unwrap_or_else(|| self.default_idle_secs.load(Ordering::Relaxed));
            out.push(InstalledModuleStatus {
                id: m.id,
                name: m.name,
                version: m.version,
                description: m.description,
                capabilities: m.capabilities,
                os: m.os,
                arch: m.arch,
                ui_entry: m.ui_entry,
                idle_timeout_secs,
                running,
                pid,
                last_activity_ms,
            });
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    fn spawn_child(&self, id: &str) -> Result<RunningChild, String> {
        let manifest = self.load_manifest(id)?;
        if manifest.tier != ModuleTier::External {
            return Err("module is not an external module".into());
        }
        if !manifest.os.contains(&current_os()) || !manifest.arch.contains(&current_arch()) {
            return Err(format!("module '{id}' does not support this OS/arch"));
        }

        let mod_dir = self.modules_dir.join(id);
        let bin_path = mod_dir.join(module_binary_name(id));
        if !bin_path.is_file() {
            return Err(format!("module binary missing: {}", bin_path.display()));
        }
        // Anti-tamper attestation: fail closed if pinned binary SHA-256 is missing, empty, or mismatched.
        let pin_path = mod_dir.join(".bin.sha256");
        let expected = std::fs::read_to_string(&pin_path).map_err(|_| {
            format!("missing binary integrity pin (.bin.sha256) for module '{id}' — reinstall module")
        })?;
        let expected_trim = expected.trim();
        if expected_trim.len() != 64 || !expected_trim.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "invalid binary integrity pin for module '{id}' — refusing to spawn (reinstall module)"
            ));
        }
        let bytes = std::fs::read(&bin_path)
            .map_err(|e| format!("failed reading module binary for attestation: {e}"))?;
        let actual = ferrohelm_sdk::verify::sha256_hex(&bytes);
        if !ferrohelm_sdk::verify::const_time_eq(
            expected_trim.to_ascii_lowercase().as_bytes(),
            actual.as_bytes(),
        ) {
            return Err(format!(
                "binary integrity mismatch for module '{id}' — refusing to spawn (reinstall module)"
            ));
        }

        let state_dir = mod_dir.join("state");
        let _ = std::fs::create_dir_all(&state_dir);

        let mut cmd = Command::new(&bin_path);
        cmd.current_dir(&mod_dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("FH_STATE_DIR", &state_dir);
        for var in ["PATH", "HOME", "USER", "LANG", "XDG_RUNTIME_DIR", "SYSTEMROOT", "WINDIR", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "COMSPEC"] {
            if let Ok(val) = std::env::var(var) {
                cmd.env(var, val);
            }
        }
        // Only grant the privileged helper socket path to modules that explicitly declare SysPrivileged.
        if manifest.capabilities.contains(&Capability::SysPrivileged) {
            cmd.env("FH_HELPER_SOCKET", &self.helper_socket);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn '{id}': {e}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or("failed to attach module stdin")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("failed to attach module stdout")?;

        let mut rc = RunningChild {
            child,
            stdin,
            stdout,
            next_id: 1,
            last_activity_ms: unix_ms(),
            idle_timeout_secs: manifest
                .idle_timeout_secs
                .unwrap_or_else(|| self.default_idle_secs.load(Ordering::Relaxed)),
        };

        let hello = rc.rpc(
            "core.hello",
            serde_json::json!({ "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION }),
        )?;
        if let Some(e) = hello.error {
            rc.shutdown();
            return Err(format!("module handshake failed: {}", e.message));
        }
        Ok(rc)
    }

    fn get_or_spawn(&self, id: &str) -> Result<Arc<Mutex<RunningChild>>, String> {
        if let Ok(mut map) = self.running.lock() {
            if let Some(existing) = map.get(id).cloned() {
                let alive = existing
                    .lock()
                    .ok()
                    .map(|mut r| r.child.try_wait().ok().flatten().is_none())
                    .unwrap_or(false);
                if alive {
                    return Ok(existing);
                }
                map.remove(id);
            }
        }

        let spawned = Arc::new(Mutex::new(self.spawn_child(id)?));
        if let Ok(mut map) = self.running.lock() {
            map.insert(id.to_string(), spawned.clone());
        }
        self.wake_reaper.notify_one();
        Ok(spawned)
    }

    pub fn invoke_http(
        &self,
        id: &str,
        method: String,
        path: String,
        query: String,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let rc_arc = self.get_or_spawn(id)?;
        let mut guard = rc_arc.lock().map_err(|_| "module lock poisoned".to_string())?;
        let resp = guard.rpc(
            "http",
            serde_json::json!({
                "method": method,
                "path": path,
                "query": query,
                "body": body,
            }),
        )?;
        if let Some(e) = resp.error {
            return Err(e.message);
        }
        Ok(resp.result.unwrap_or(serde_json::json!({ "status": 200, "body": {} })))
    }

    pub fn stop(&self, id: &str) -> bool {
        let removed = self.running.lock().ok().and_then(|mut map| map.remove(id));
        if let Some(rc_arc) = removed {
            match Arc::try_unwrap(rc_arc) {
                Ok(rc) => {
                    if let Ok(inner) = rc.into_inner() {
                        inner.shutdown();
                        return true;
                    }
                }
                Err(rc_arc) => {
                    if let Ok(mut r) = rc_arc.lock() {
                        let _ = r.child.kill();
                        let _ = r.child.wait();
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn reap_idle(&self) -> usize {
        let now = unix_ms();
        let mut to_stop = Vec::new();
        let still_running = {
            let Ok(map) = self.running.lock() else {
                return 0;
            };
            for (id, rc_arc) in map.iter() {
                if let Ok(mut r) = rc_arc.try_lock() {
                    let exited = r.child.try_wait().ok().flatten().is_some();
                    let expired = r.idle_timeout_secs > 0
                        && now.saturating_sub(r.last_activity_ms)
                            >= r.idle_timeout_secs.saturating_mul(1000);
                    if exited || expired {
                        to_stop.push(id.clone());
                    }
                }
            }
            map.len()
        };
        for id in to_stop {
            let _ = self.stop(&id);
        }
        still_running
    }

    pub fn install_bundle(
        &self,
        archive_bytes: &[u8],
        expected_sha256: &str,
        signature_hex: &str,
    ) -> Result<ModuleManifest, String> {
        let keys = self.all_trusted_keys();
        verify_bundle_signature(archive_bytes, expected_sha256, signature_hex, &keys)?;
        self.install_verified_bytes(archive_bytes)
    }

    pub fn install_bundle_sha256_only(
        &self,
        archive_bytes: &[u8],
        expected_sha256: &str,
    ) -> Result<ModuleManifest, String> {
        let want = expected_sha256.trim().to_ascii_lowercase();
        if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("expected SHA-256 must be 64 hex characters".into());
        }
        let actual = ferrohelm_sdk::verify::sha256_hex(archive_bytes);
        if !ferrohelm_sdk::verify::const_time_eq(want.as_bytes(), actual.as_bytes()) {
            return Err(format!("SHA-256 mismatch: expected {want}, got {actual}"));
        }
        self.install_verified_bytes(archive_bytes)
    }

    fn install_verified_bytes(&self, archive_bytes: &[u8]) -> Result<ModuleManifest, String> {

        let stage = self
            .modules_dir
            .join(format!(".staging-{}-{}", std::process::id(), unix_ms()));
        if stage.exists() {
            let _ = std::fs::remove_dir_all(&stage);
        }

        let extract_res = safe_extract_tar_gz(archive_bytes, &stage);
        if let Err(e) = extract_res {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(e);
        }

        let manifest_res = (|| -> Result<ModuleManifest, String> {
            let raw = std::fs::read_to_string(stage.join("manifest.json"))
                .map_err(|_| "bundle missing manifest.json".to_string())?;
            let m: ModuleManifest =
                serde_json::from_str(&raw).map_err(|e| format!("invalid manifest.json: {e}"))?;
            m.validate().map_err(str::to_string)?;
            if m.tier != ModuleTier::External {
                return Err("bundle tier must be 'external'".into());
            }
            if !m.os.contains(&current_os()) || !m.arch.contains(&current_arch()) {
                return Err(format!("module '{}' does not match host OS/arch", m.id));
            }
            let bin = stage.join(module_binary_name(&m.id));
            if !bin.is_file() {
                return Err(format!("bundle missing executable {}", module_binary_name(&m.id)));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755));
            }
            // Pin binary SHA-256 for on-spawn tamper attestation.
            let bin_bytes = std::fs::read(&bin).map_err(|e| format!("read bin hash: {e}"))?;
            let bin_hash = ferrohelm_sdk::verify::sha256_hex(&bin_bytes);
            std::fs::write(stage.join(".bin.sha256"), format!("{bin_hash}\n"))
                .map_err(|e| format!("write bin hash pin: {e}"))?;
            Ok(m)
        })();

        let manifest = match manifest_res {
            Ok(m) => m,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&stage);
                return Err(e);
            }
        };

        // Atomic replace-then-cleanup so failed rename never leaves module deleted.
        let _ = self.stop(&manifest.id);
        let dest = self.modules_dir.join(&manifest.id);
        let backup = self
            .modules_dir
            .join(format!(".old-{}-{}", manifest.id, unix_ms()));
        let had_old = dest.exists();
        if had_old {
            // Preserve per-module state directory across upgrades.
            let old_state = dest.join("state");
            if old_state.is_dir() {
                let _ = std::fs::rename(&old_state, stage.join("state"));
            }
            std::fs::rename(&dest, &backup).map_err(|e| {
                let _ = std::fs::remove_dir_all(&stage);
                format!("backup old module: {e}")
            })?;
        }
        if let Err(e) = std::fs::rename(&stage, &dest) {
            if had_old {
                let _ = std::fs::rename(&backup, &dest);
            }
            let _ = std::fs::remove_dir_all(&stage);
            return Err(format!("finalize install: {e}"));
        }
        if had_old {
            let _ = std::fs::remove_dir_all(&backup);
        }
        #[cfg(all(unix, target_env = "gnu"))]
        unsafe {
            let _ = libc::malloc_trim(0);
        }
        Ok(manifest)
    }

    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        if !is_valid_id(id) {
            return Err("invalid module id".into());
        }
        let _ = self.stop(id);
        let dir = self.modules_dir.join(id);
        if !dir.exists() {
            return Err(format!("module '{id}' not installed"));
        }
        std::fs::remove_dir_all(&dir).map_err(|e| format!("uninstall failed: {e}"))
    }

    pub fn read_ui_asset(&self, id: &str, rel_path: &str) -> Result<(Vec<u8>, &'static str), String> {
        if !is_valid_id(id) {
            return Err("invalid module id".into());
        }
        let clean = rel_path.trim_start_matches('/');
        if clean.is_empty()
            || clean.contains("..")
            || clean.contains('\\')
            || clean.starts_with('/')
            || clean.starts_with("state/")
            || clean == "state"
            || clean.starts_with('.')
            || clean.ends_with(".exe")
            || clean.ends_with(".sig")
            || clean.starts_with("ferrohelm-mod-")
        {
            return Err("disallowed asset path".into());
        }
        let mod_dir = std::fs::canonicalize(self.modules_dir.join(id))
            .map_err(|_| "module not found".to_string())?;
        let target = std::fs::canonicalize(mod_dir.join(clean))
            .map_err(|_| "asset not found".to_string())?;
        if !target.starts_with(&mod_dir) || !target.is_file() {
            return Err("asset path denied".into());
        }
        let mime = match target
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "js" | "mjs" => "application/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "svg" => "image/svg+xml",
            "json" => "application/json",
            "png" => "image/png",
            _ => return Err("unsupported ui asset type".into()),
        };
        let bytes = std::fs::read(&target).map_err(|e| format!("read error: {e}"))?;
        Ok((bytes, mime))
    }
}

impl Drop for ModuleManager {
    fn drop(&mut self) {
        if let Ok(mut map) = self.running.lock() {
            let drained: Vec<_> = map.drain().map(|(_, v)| v).collect();
            drop(map);
            for rc_arc in drained {
                if let Ok(mut r) = rc_arc.lock() {
                    let _ = r.child.kill();
                    let _ = r.child.wait();
                }
            }
        }
    }
}

pub fn spawn_idle_reaper(mgr: Arc<ModuleManager>) {
    tokio::spawn(async move {
        loop {
            let m = mgr.clone();
            let count = tokio::task::spawn_blocking(move || m.reap_idle())
                .await
                .unwrap_or(0);
            if count == 0 {
                // Sleep until a module actually starts (zero idle polling wakeups).
                mgr.wake_reaper.notified().await;
            } else {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    });
}
