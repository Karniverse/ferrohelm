//! Enterprise authentication & RBAC module (zero new crates):
//! - Backward-compatible `auth.json` v2 (auto-upgrades v1 single-admin files)
//! - Multi-user RBAC (`admin` / `operator` / `viewer`)
//! - Pure-Rust RFC 6238 TOTP 2FA (Base32 + SHA-1 + HMAC) + recovery codes
//! - SHA-256-hashed sessions (list & revoke) + scoped `fh_...` API tokens (`Authorization: Bearer`)
//! - Per-IP sliding-window rate limiter + constant-time comparisons
//! - `Semaphore(1)` + `spawn_blocking` Argon2id (12 MiB `m_cost`, SBC-safe)
//! - Tamper-evident audit verify & JSON/CSV export

use crate::state::{AppState, unix_ms};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use axum::Json;
use axum::Router;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Mutex;
use tokio::sync::Semaphore;

const COOKIE_NAME: &str = "fh_session";
const HOST_COOKIE_NAME: &str = "__Host-fh_session";
const SESSION_TTL_MS: u64 = 12 * 3600 * 1000;
const MFA_CHALLENGE_TTL_MS: u64 = 2 * 60 * 1000;
const MAX_SESSIONS: usize = 64;
const MAX_RATE_ENTRIES: usize = 256;
const MAX_FAILS: u32 = 5;
const LOCKOUT_MS: u64 = 30_000;

/// User RBAC role (ordered by privilege: Viewer < Operator < Admin).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer = 1,
    Operator = 2,
    Admin = 3,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Admin => "admin",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LegacyPersistedAuth {
    username: String,
    password_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TotpConfig {
    secret_base32: String,
    enabled: bool,
    #[serde(default)]
    last_used_step: u64,
    #[serde(default)]
    recovery_hashes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UserRecord {
    id: String,
    username: String,
    password_hash: String,
    role: Role,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    os_user: Option<String>,
    #[serde(default)]
    os_file_rw: bool,
    #[serde(default)]
    totp: Option<TotpConfig>,
    created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ApiTokenRecord {
    id: String,
    name: String,
    user_id: String,
    username: String,
    role: Role,
    prefix: String,
    token_hash_hex: String,
    created_at_ms: u64,
    #[serde(default)]
    expires_at_ms: u64,
    #[serde(default)]
    last_used_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuthConfigV2 {
    version: u32,
    users: Vec<UserRecord>,
    #[serde(default)]
    tokens: Vec<ApiTokenRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum AuthFile {
    V2(AuthConfigV2),
    V1(LegacyPersistedAuth),
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub user_id: String,
    pub username: String,
    pub role: Role,
    pub os_user: Option<String>,
    pub os_file_rw: bool,
    pub csrf_token: String,
    pub ip: String,
    pub ua_short: String,
    pub created_at_ms: u64,
    pub last_seen_ms: u64,
    pub expires_at_ms: u64,
    pub via_token: bool,
}

struct MfaChallenge {
    user_id: String,
    expires_at_ms: u64,
    ip: String,
}

#[derive(Default)]
struct RateEntry {
    fails: u32,
    locked_until_ms: u64,
    last_ms: u64,
}

struct Inner {
    config: AuthConfigV2,
    sessions: HashMap<[u8; 32], Session>,
    challenges: HashMap<[u8; 32], MfaChallenge>,
    rate_limit: HashMap<String, RateEntry>,
}

pub struct AuthStore {
    path: PathBuf,
    inner: Mutex<Inner>,
    argon_gate: Semaphore,
    dummy_hash: String,
}

fn hash_token_raw(raw: &str) -> [u8; 32] {
    #[cfg(feature = "mod-market")]
    {
        return ferrohelm_sdk::verify::sha256_bytes(raw.as_bytes());
    }
    #[cfg(not(feature = "mod-market"))]
    {
        let s1 = sha1(raw.as_bytes());
        let mut out = [0u8; 32];
        out[..20].copy_from_slice(&s1);
        let s2 = sha1(&s1);
        out[20..].copy_from_slice(&s2[..12]);
        out
    }
}

fn hex_encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn trim_heap() {
    #[cfg(all(unix, target_env = "gnu"))]
    unsafe {
        // Return freed Argon2id (12 MiB) arenas back to the Linux kernel under glibc.
        let _ = libc::malloc_trim(0);
    }
}

fn argon2_instance() -> Argon2<'static> {
    // 12 MiB m_cost keeps single-thread/low-RAM SBCs safe while staying OWASP-solid.
    let params = Params::new(12 * 1024, 2, 1, None).unwrap_or_default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

// --- Pure-Rust RFC 4648 Base32 + FIPS 180-4 SHA-1 + RFC 2104 HMAC + RFC 6238 TOTP ---
const B32_ALPHA: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8 + 4) / 5);
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for &b in data {
        buf = (buf << 8) | (b as u32);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32_ALPHA[((buf >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(B32_ALPHA[((buf << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

fn base32_decode(input: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for ch in input.bytes() {
        if ch == b'=' || ch == b' ' || ch == b'-' {
            continue;
        }
        let val = match ch.to_ascii_uppercase() {
            b'A'..=b'Z' => (ch.to_ascii_uppercase() - b'A') as u32,
            b'2'..=b'7' => (ch - b'2' + 26) as u32,
            _ => return Err("invalid base32 character"),
        };
        buf = (buf << 5) | val;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32),
                _ => (b ^ c ^ d, 0xca62c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k_pad = [0u8; 64];
    if key.len() > 64 {
        let kh = sha1(key);
        k_pad[..20].copy_from_slice(&kh);
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + msg.len());
    let mut outer = Vec::with_capacity(64 + 20);
    for b in &k_pad {
        inner.push(b ^ 0x36);
        outer.push(b ^ 0x5c);
    }
    inner.extend_from_slice(msg);
    let ih = sha1(&inner);
    outer.extend_from_slice(&ih);
    sha1(&outer)
}

fn totp_code_for_step(secret: &[u8], step: u64) -> String {
    let mac = hmac_sha1(secret, &step.to_be_bytes());
    let offset = (mac[19] & 0x0f) as usize;
    let bin = ((u32::from(mac[offset]) & 0x7f) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3]);
    format!("{:06}", bin % 1_000_000)
}

fn verify_totp(secret_b32: &str, code: &str, now_secs: u64, last_step: u64) -> Option<u64> {
    let clean: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    if clean.len() != 6 {
        return None;
    }
    let secret = base32_decode(secret_b32).ok()?;
    let cur_step = now_secs / 30;
    for delta in [-1i64, 0, 1] {
        let step = (cur_step as i64 + delta).max(0) as u64;
        if step <= last_step && last_step != 0 {
            continue;
        }
        let expected = totp_code_for_step(&secret, step);
        if ct_eq(expected.as_bytes(), clean.as_bytes()) {
            return Some(step);
        }
    }
    None
}

impl AuthStore {
    pub fn parse_role_cli(s: &str) -> Result<Role, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "admin" => Ok(Role::Admin),
            "operator" => Ok(Role::Operator),
            "viewer" => Ok(Role::Viewer),
            other => Err(format!("invalid role '{other}' (expected admin, operator, or viewer)")),
        }
    }

    /// Create a user directly in `<data_dir>/auth.json` for CLI / post-install provisioning.
    pub fn create_user_cli(
        data_dir: &FsPath,
        username: &str,
        password: &str,
        role: Role,
    ) -> Result<(), String> {
        let username = username.trim();
        if !valid_username(username) {
            return Err("invalid username (1-64 chars: letters, digits, ., _, -)".into());
        }
        if password.len() < 8 {
            return Err("password must be at least 8 characters".into());
        }
        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("failed to create data dir {}: {e}", data_dir.display()))?;
        let path = data_dir.join("auth.json");
        let mut config = if path.exists() {
            let raw = std::fs::read_to_string(&path)
                .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
            match serde_json::from_str::<AuthFile>(&raw)
                .map_err(|e| format!("invalid {}: {e}", path.display()))?
            {
                AuthFile::V2(v2) => v2,
                AuthFile::V1(v1) => AuthConfigV2 {
                    version: 2,
                    users: vec![UserRecord {
                        id: "u-admin".into(),
                        username: v1.username,
                        password_hash: v1.password_hash,
                        role: Role::Admin,
                        disabled: false,
                        os_user: None,
                        os_file_rw: false,
                        totp: None,
                        created_at_ms: unix_ms(),
                    }],
                    tokens: Vec::new(),
                },
            }
        } else {
            AuthConfigV2 {
                version: 2,
                users: Vec::new(),
                tokens: Vec::new(),
            }
        };
        if config.users.iter().any(|u| u.username == username) {
            return Err(format!("user '{username}' already exists"));
        }
        let hash = Self::hash_password_sync(password)?;
        config.users.push(UserRecord {
            id: Self::random_hex(8),
            username: username.to_string(),
            password_hash: hash,
            role,
            disabled: false,
            os_user: None,
            os_file_rw: false,
            totp: None,
            created_at_ms: unix_ms(),
        });
        Self::persist(&path, &config)
            .map_err(|e| format!("failed writing {}: {e}", path.display()))
    }

    pub fn load(data_dir: &FsPath) -> io::Result<Self> {
        let path = data_dir.join("auth.json");
        let config = if path.exists() {
            let raw = std::fs::read_to_string(&path)?;
            match serde_json::from_str::<AuthFile>(&raw)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
            {
                AuthFile::V2(v2) => v2,
                AuthFile::V1(v1) => AuthConfigV2 {
                    version: 2,
                    users: vec![UserRecord {
                        id: "u-admin".into(),
                        username: v1.username,
                        password_hash: v1.password_hash,
                        role: Role::Admin,
                        disabled: false,
                        os_user: None,
                        os_file_rw: false,
                        totp: None,
                        created_at_ms: unix_ms(),
                    }],
                    tokens: Vec::new(),
                },
            }
        } else {
            AuthConfigV2 {
                version: 2,
                users: Vec::new(),
                tokens: Vec::new(),
            }
        };
        let dummy_hash = Self::hash_password_sync("ferrohelm-dummy-timing-shield")
            .unwrap_or_else(|_| "$argon2id$v=19$m=12288,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
        Ok(Self {
            path,
            inner: Mutex::new(Inner {
                config,
                sessions: HashMap::new(),
                challenges: HashMap::new(),
                rate_limit: HashMap::new(),
            }),
            argon_gate: Semaphore::new(1),
            dummy_hash,
        })
    }

    fn persist(path: &FsPath, cfg: &AuthConfigV2) -> io::Result<()> {
        let json = serde_json::to_string_pretty(cfg)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(json.as_bytes())?;
        let _ = f.sync_all();
        drop(f);
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    fn random_hex(bytes: usize) -> String {
        let mut buf = vec![0u8; bytes];
        OsRng.fill_bytes(&mut buf);
        hex_encode_bytes(&buf)
    }

    fn hash_password_sync(password: &str) -> Result<String, String> {
        let salt = SaltString::generate(&mut OsRng);
        let res = argon2_instance()
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| format!("hashing failed: {e}"));
        trim_heap();
        res
    }

    fn verify_password_sync(hash: &str, password: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(hash) else {
            return false;
        };
        let ok = argon2_instance()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok();
        trim_heap();
        ok
    }

    async fn hash_password(&self, password: String) -> Result<String, String> {
        let _permit = self.argon_gate.acquire().await.map_err(|e| e.to_string())?;
        tokio::task::spawn_blocking(move || Self::hash_password_sync(&password))
            .await
            .map_err(|e| format!("hash task error: {e}"))?
    }

    async fn verify_password(&self, hash: String, password: String) -> bool {
        let Ok(_permit) = self.argon_gate.acquire().await else {
            return false;
        };
        tokio::task::spawn_blocking(move || Self::verify_password_sync(&hash, &password))
            .await
            .unwrap_or(false)
    }

    fn mint_session(inner: &mut Inner, user: &UserRecord, ip: String, ua: String) -> (String, Session) {
        let now = unix_ms();
        inner.sessions.retain(|_, s| s.expires_at_ms > now);
        if inner.sessions.len() >= MAX_SESSIONS {
            if let Some(oldest) = inner
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.created_at_ms)
                .map(|(k, _)| *k)
            {
                inner.sessions.remove(&oldest);
            }
        }
        let raw_token = Self::random_hex(32);
        let key = hash_token_raw(&raw_token);
        let session = Session {
            id: Self::random_hex(8),
            user_id: user.id.clone(),
            username: user.username.clone(),
            role: user.role,
            os_user: user.os_user.clone(),
            os_file_rw: user.os_file_rw,
            csrf_token: Self::random_hex(16),
            ip,
            ua_short: ua.chars().take(64).collect(),
            created_at_ms: now,
            last_seen_ms: now,
            expires_at_ms: now + SESSION_TTL_MS,
            via_token: false,
        };
        inner.sessions.insert(key, session.clone());
        (raw_token, session)
    }

    fn check_rate_limit(inner: &mut Inner, key: &str, now: u64) -> Option<u64> {
        if let Some(ent) = inner.rate_limit.get(key) {
            if ent.locked_until_ms > now {
                return Some((ent.locked_until_ms - now + 999) / 1000);
            }
        }
        None
    }

    fn record_fail(inner: &mut Inner, key: String, now: u64) {
        if inner.rate_limit.len() >= MAX_RATE_ENTRIES && !inner.rate_limit.contains_key(&key) {
            if let Some(oldest) = inner
                .rate_limit
                .iter()
                .min_by_key(|(_, e)| e.last_ms)
                .map(|(k, _)| k.clone())
            {
                inner.rate_limit.remove(&oldest);
            }
        }
        let ent = inner.rate_limit.entry(key).or_default();
        ent.last_ms = now;
        ent.fails += 1;
        if ent.fails >= MAX_FAILS {
            let mult = (ent.fails - MAX_FAILS + 1).min(6) as u64;
            ent.locked_until_ms = now + LOCKOUT_MS * mult;
        }
    }

    pub fn lookup_session(&self, raw_token: &str) -> Option<Session> {
        let key = hash_token_raw(raw_token);
        let mut inner = self.inner.lock().ok()?;
        let now = unix_ms();
        if let Some(s) = inner.sessions.get_mut(&key) {
            if s.expires_at_ms > now {
                s.last_seen_ms = now;
                return Some(s.clone());
            }
        }
        inner.sessions.remove(&key);
        None
    }

    pub fn lookup_bearer_token(&self, raw_token: &str) -> Option<Session> {
        if !raw_token.starts_with("fh_") {
            return None;
        }
        let hash_hex = hex_encode_bytes(&hash_token_raw(raw_token));
        let mut inner = self.inner.lock().ok()?;
        let now = unix_ms();
        let idx = inner.config.tokens.iter().position(|t| {
            ct_eq(t.token_hash_hex.as_bytes(), hash_hex.as_bytes())
                && (t.expires_at_ms == 0 || t.expires_at_ms > now)
        })?;
        let owner_id = inner.config.tokens[idx].user_id.clone();
        // Reject tokens belonging to deleted or disabled users.
        let owner_active = inner
            .config
            .users
            .iter()
            .any(|u| u.id == owner_id && !u.disabled);
        if !owner_active {
            return None;
        }
        let t = &mut inner.config.tokens[idx];
        t.last_used_ms = now;
        Some(Session {
            id: format!("tok-{}", t.id),
            user_id: t.user_id.clone(),
            username: format!("{} [token:{}]", t.username, t.prefix),
            role: t.role,
            os_user: None,
            os_file_rw: false,
            csrf_token: String::new(),
            ip: "api".into(),
            ua_short: "bearer-token".into(),
            created_at_ms: t.created_at_ms,
            last_seen_ms: now,
            expires_at_ms: t.expires_at_ms,
            via_token: true,
        })
    }

    pub fn is_initialized(&self) -> bool {
        self.inner
            .lock()
            .map(|i| !i.config.users.is_empty())
            .unwrap_or(false)
    }

    pub fn revoke(&self, raw_token: &str) {
        let key = hash_token_raw(raw_token);
        if let Ok(mut inner) = self.inner.lock() {
            inner.sessions.remove(&key);
        }
    }

    pub fn user_count(&self) -> usize {
        self.inner.lock().map(|i| i.config.users.len()).unwrap_or(0)
    }

    pub fn active_session_count(&self) -> usize {
        self.inner.lock().map(|i| i.sessions.len()).unwrap_or(0)
    }

    fn revoke_user_sessions(inner: &mut Inner, user_id: &str) {
        inner.sessions.retain(|_, s| s.user_id != user_id);
    }
}

fn cookie_name_for(tls_active: bool) -> &'static str {
    if tls_active { HOST_COOKIE_NAME } else { COOKIE_NAME }
}

fn extract_cookie(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        for prefix in ["__Host-fh_session=", "fh_session="] {
            if let Some(val) = trimmed.strip_prefix(prefix) {
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn extract_bearer(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let tok = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer "))?;
    let t = tok.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn set_session_cookie(token: &str, secure: bool, tls_active: bool, clear: bool) -> HeaderValue {
    let name = cookie_name_for(tls_active);
    let max_age = if clear { 0 } else { SESSION_TTL_MS / 1000 };
    let sec = if secure || tls_active { "; Secure" } else { "" };
    let val = format!("{name}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{sec}");
    HeaderValue::from_str(&val).unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

fn ua_short(headers: &HeaderMap) -> String {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(64)
        .collect()
}

pub fn require_min_role(session: &Session, needed: Role) -> Result<(), Response> {
    if session.role >= needed {
        Ok(())
    } else {
        Err(json_err(
            StatusCode::FORBIDDEN,
            format!("Requires '{}' role (current: '{}')", needed.as_str(), session.role.as_str()),
        ))
    }
}

pub async fn require_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Some(bearer) = extract_bearer(req.headers()) {
        if let Some(session) = state.auth.lookup_bearer_token(&bearer) {
            req.extensions_mut().insert(session);
            return next.run(req).await;
        }
        return json_err(StatusCode::UNAUTHORIZED, "Invalid or expired API token");
    }

    let Some(token) = extract_cookie(req.headers()) else {
        return json_err(StatusCode::UNAUTHORIZED, "Authentication required");
    };
    let Some(session) = state.auth.lookup_session(&token) else {
        return json_err(StatusCode::UNAUTHORIZED, "Session expired or invalid");
    };

    let method = req.method().clone();
    let is_ws = method == Method::GET
        && req
            .headers()
            .get(header::UPGRADE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.eq_ignore_ascii_case("websocket"))
            .unwrap_or(false);

    if is_ws {
        if let (Some(origin), Some(host)) = (
            req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()),
            req.headers().get(header::HOST).and_then(|v| v.to_str().ok()),
        ) {
            let ok = origin == format!("http://{host}") || origin == format!("https://{host}");
            if !ok {
                return json_err(StatusCode::FORBIDDEN, "WebSocket origin mismatch");
            }
        }
    } else if method != Method::GET && method != Method::HEAD && method != Method::OPTIONS {
        let csrf = req
            .headers()
            .get("x-ferrohelm-csrf")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !ct_eq(csrf.as_bytes(), session.csrf_token.as_bytes()) {
            return json_err(StatusCode::FORBIDDEN, "Missing or invalid CSRF token");
        }
    }

    req.extensions_mut().insert(session);
    next.run(req).await
}

#[derive(Deserialize)]
struct CredsPayload {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct TotpLoginPayload {
    mfa_challenge: String,
    code: String,
}

#[derive(Deserialize)]
struct TotpCodePayload {
    code: String,
}

#[derive(Deserialize)]
struct TotpDisablePayload {
    current_password: String,
    code: String,
}

#[derive(Deserialize)]
struct ChangePasswordPayload {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
struct CreateUserPayload {
    username: String,
    password: String,
    role: Role,
    #[serde(default)]
    os_user: Option<String>,
    #[serde(default)]
    os_file_rw: bool,
}

#[derive(Deserialize)]
struct UpdateUserPayload {
    role: Option<Role>,
    disabled: Option<bool>,
    password: Option<String>,
    #[serde(default)]
    os_user: Option<String>,
    #[serde(default)]
    os_file_rw: Option<bool>,
}

fn list_non_root_os_users() -> Vec<serde_json::Value> {
    #[cfg(unix)]
    {
        let mut out = Vec::new();
        if let Ok(raw) = std::fs::read_to_string("/etc/passwd") {
            for line in raw.lines() {
                if line.starts_with('#') || line.trim().is_empty() {
                    continue;
                }
                let cols: Vec<&str> = line.split(':').collect();
                if cols.len() < 7 {
                    continue;
                }
                let name = cols[0];
                let Ok(uid) = cols[2].parse::<u32>() else { continue };
                let Ok(gid) = cols[3].parse::<u32>() else { continue };
                let home = cols[5];
                if uid >= 1000
                    && uid < 65534
                    && gid != 0
                    && ferrohelm_sdk::helper::validate_os_user(name).is_ok()
                {
                    out.push(serde_json::json!({
                        "username": name,
                        "uid": uid,
                        "home": home,
                    }));
                }
            }
        }
        out.sort_by(|a, b| a["username"].as_str().cmp(&b["username"].as_str()));
        out
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}

fn validate_linkable_os_user(raw: &str) -> Result<Option<String>, String> {
    let u = raw.trim();
    if u.is_empty() {
        return Ok(None);
    }
    ferrohelm_sdk::helper::validate_os_user(u).map_err(str::to_string)?;
    #[cfg(unix)]
    {
        let found = list_non_root_os_users()
            .into_iter()
            .any(|item| item["username"].as_str() == Some(u));
        if !found {
            return Err(format!("user '{u}' is not a valid non-root local account (uid >= 1000)"));
        }
    }
    Ok(Some(u.to_string()))
}

#[derive(Deserialize)]
struct CreateTokenPayload {
    name: String,
    role: Option<Role>,
    expires_days: Option<u64>,
}

#[derive(Deserialize)]
struct ExportQuery {
    format: Option<String>,
}

fn valid_username(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 64
        && u.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

async fn status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let initialized = state.auth.is_initialized();
    if let Some(tok) = extract_cookie(&headers) {
        if let Some(s) = state.auth.lookup_session(&tok) {
            let totp_enabled = state
                .auth
                .inner
                .lock()
                .ok()
                .and_then(|i| {
                    i.config
                        .users
                        .iter()
                        .find(|u| u.id == s.user_id)
                        .and_then(|u| u.totp.as_ref().map(|t| t.enabled))
                })
                .unwrap_or(false);
            return Json(serde_json::json!({
                "initialized": initialized,
                "authenticated": true,
                "user_id": s.user_id,
                "username": s.username,
                "role": s.role,
                "os_user": s.os_user,
                "os_file_rw": s.os_file_rw,
                "totp_enabled": totp_enabled,
                "csrf_token": s.csrf_token,
                "created_at_ms": s.created_at_ms,
            }))
            .into_response();
        }
    }
    Json(serde_json::json!({
        "initialized": initialized,
        "authenticated": false,
    }))
    .into_response()
}

async fn setup(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<CredsPayload>,
) -> Response {
    let username = body.username.trim().to_string();
    if !valid_username(&username) {
        return json_err(StatusCode::BAD_REQUEST, "Username must be 1-64 ASCII alphanumeric/._- chars");
    }
    if body.password.len() < 8 {
        return json_err(StatusCode::BAD_REQUEST, "Password must be at least 8 characters");
    }
    if state.auth.is_initialized() {
        return json_err(StatusCode::CONFLICT, "Already initialized");
    }

    let hash = match state.auth.hash_password(body.password).await {
        Ok(h) => h,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let ip = addr.ip().to_string();
    let (token, session) = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        if !inner.config.users.is_empty() {
            return json_err(StatusCode::CONFLICT, "Already initialized");
        }
        let user = UserRecord {
            id: AuthStore::random_hex(8),
            username: username.clone(),
            password_hash: hash,
            role: Role::Admin,
            disabled: false,
            os_user: None,
            os_file_rw: false,
            totp: None,
            created_at_ms: unix_ms(),
        };
        inner.config.users.push(user.clone());
        if let Err(e) = AuthStore::persist(&state.auth.path, &inner.config) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Persist error: {e}"));
        }
        AuthStore::mint_session(&mut inner, &user, ip.clone(), ua_short(&headers))
    };

    state.record_audit(
        &username,
        "auth.setup",
        format!("Created initial admin account from {ip}"),
    );
    let mut resp = Json(serde_json::json!({
        "user_id": session.user_id,
        "username": session.username,
        "role": session.role,
        "totp_enabled": false,
        "csrf_token": session.csrf_token,
        "created_at_ms": session.created_at_ms,
    }))
    .into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        set_session_cookie(
            &token,
            state.secure_cookie.load(std::sync::atomic::Ordering::Relaxed),
            state.config.tls_active,
            false,
        ),
    );
    resp
}

async fn login(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<CredsPayload>,
) -> Response {
    let ip = addr.ip().to_string();
    let username = body.username.trim().to_string();
    let rate_key = format!("{ip}:{username}");
    let now = unix_ms();

    let maybe_user = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        if let Some(secs) = AuthStore::check_rate_limit(&mut inner, &rate_key, now) {
            let mut r = json_err(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Too many failed attempts. Retry in {secs}s."),
            );
            if let Ok(hv) = HeaderValue::from_str(&secs.to_string()) {
                r.headers_mut().insert(header::RETRY_AFTER, hv);
            }
            return r;
        }
        inner
            .config
            .users
            .iter()
            .find(|u| u.username == username && !u.disabled)
            .cloned()
    };

    let (ok, user_opt) = match maybe_user {
        Some(u) => {
            let valid = state.auth.verify_password(u.password_hash.clone(), body.password).await;
            (valid, valid.then_some(u))
        }
        None => {
            let _ = state.auth.verify_password(state.auth.dummy_hash.clone(), body.password).await;
            (false, None)
        }
    };

    if !ok {
        if let Ok(mut inner) = state.auth.inner.lock() {
            AuthStore::record_fail(&mut inner, rate_key, unix_ms());
        }
        state.record_audit(&username, "auth.login_failed", format!("Invalid credentials from {ip}"));
        return json_err(StatusCode::UNAUTHORIZED, "Invalid username or password");
    }

    let user = user_opt.unwrap();
    let totp_active = user.totp.as_ref().map(|t| t.enabled).unwrap_or(false);
    if totp_active {
        let challenge_raw = AuthStore::random_hex(24);
        let challenge_key = hash_token_raw(&challenge_raw);
        if let Ok(mut inner) = state.auth.inner.lock() {
            inner.challenges.retain(|_, c| c.expires_at_ms > now);
            inner.challenges.insert(
                challenge_key,
                MfaChallenge {
                    user_id: user.id.clone(),
                    expires_at_ms: now + MFA_CHALLENGE_TTL_MS,
                    ip,
                },
            );
        }
        return Json(serde_json::json!({
            "mfa_required": true,
            "mfa_challenge": challenge_raw,
        }))
        .into_response();
    }

    let (token, session) = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner.rate_limit.remove(&rate_key);
        AuthStore::mint_session(&mut inner, &user, ip.clone(), ua_short(&headers))
    };

    state.record_audit(&user.username, "auth.login", format!("Session opened from {ip}"));
    let mut resp = Json(serde_json::json!({
        "user_id": session.user_id,
        "username": session.username,
        "role": session.role,
        "totp_enabled": false,
        "csrf_token": session.csrf_token,
        "created_at_ms": session.created_at_ms,
    }))
    .into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        set_session_cookie(
            &token,
            state.secure_cookie.load(std::sync::atomic::Ordering::Relaxed),
            state.config.tls_active,
            false,
        ),
    );
    resp
}

async fn login_totp(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<TotpLoginPayload>,
) -> Response {
    let now = unix_ms();
    let req_ip = addr.ip().to_string();
    let mfa_rate_key = format!("mfa:{req_ip}");
    let challenge_key = hash_token_raw(body.mfa_challenge.trim());
    let (user, ch_ip) = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        if let Some(secs) = AuthStore::check_rate_limit(&mut inner, &mfa_rate_key, now) {
            let mut r = json_err(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Too many failed 2FA attempts. Retry in {secs}s."),
            );
            if let Ok(hv) = HeaderValue::from_str(&secs.to_string()) {
                r.headers_mut().insert(header::RETRY_AFTER, hv);
            }
            return r;
        }
        let Some(ch) = inner.challenges.remove(&challenge_key) else {
            AuthStore::record_fail(&mut inner, mfa_rate_key, now);
            return json_err(StatusCode::UNAUTHORIZED, "Invalid or expired MFA challenge");
        };
        if ch.expires_at_ms <= now || ch.ip != req_ip {
            AuthStore::record_fail(&mut inner, mfa_rate_key, now);
            return json_err(StatusCode::UNAUTHORIZED, "MFA challenge expired or IP mismatch");
        }
        let Some(u) = inner
            .config
            .users
            .iter()
            .find(|u| u.id == ch.user_id && !u.disabled)
            .cloned()
        else {
            return json_err(StatusCode::UNAUTHORIZED, "Account unavailable");
        };
        (u, ch.ip)
    };

    let Some(totp) = user.totp.clone() else {
        return json_err(StatusCode::BAD_REQUEST, "TOTP not enabled");
    };

    let mut matched_step = verify_totp(&totp.secret_base32, &body.code, now / 1000, totp.last_used_step);
    let mut used_recovery_idx: Option<usize> = None;

    if matched_step.is_none() {
        let code_clean = body.code.trim().to_string();
        for (i, rhash) in totp.recovery_hashes.iter().enumerate() {
            if state.auth.verify_password(rhash.clone(), code_clean.clone()).await {
                used_recovery_idx = Some(i);
                matched_step = Some(totp.last_used_step);
                break;
            }
        }
    }

    if matched_step.is_none() {
        if let Ok(mut inner) = state.auth.inner.lock() {
            AuthStore::record_fail(&mut inner, mfa_rate_key, unix_ms());
        }
        state.record_audit(&user.username, "auth.mfa_failed", format!("Invalid TOTP from {req_ip}"));
        return json_err(StatusCode::UNAUTHORIZED, "Invalid 2FA or recovery code");
    }

    let (token, session) = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner.rate_limit.remove(&mfa_rate_key);
        if let Some(u) = inner.config.users.iter_mut().find(|u| u.id == user.id) {
            if let Some(ref mut t) = u.totp {
                if let Some(st) = matched_step {
                    t.last_used_step = st;
                }
                if let Some(idx) = used_recovery_idx {
                    if idx < t.recovery_hashes.len() {
                        t.recovery_hashes.remove(idx);
                    }
                }
            }
        }
        let _ = AuthStore::persist(&state.auth.path, &inner.config);
        AuthStore::mint_session(&mut inner, &user, ch_ip.clone(), ua_short(&headers))
    };

    let note = if used_recovery_idx.is_some() {
        format!("Session opened with recovery code from {ch_ip}")
    } else {
        format!("Session opened with TOTP from {ch_ip}")
    };
    state.record_audit(&user.username, "auth.login", note);

    let mut resp = Json(serde_json::json!({
        "user_id": session.user_id,
        "username": session.username,
        "role": session.role,
        "totp_enabled": true,
        "csrf_token": session.csrf_token,
        "created_at_ms": session.created_at_ms,
    }))
    .into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        set_session_cookie(
            &token,
            state.secure_cookie.load(std::sync::atomic::Ordering::Relaxed),
            state.config.tls_active,
            false,
        ),
    );
    resp
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(tok) = extract_cookie(&headers) {
        if let Some(s) = state.auth.lookup_session(&tok) {
            state.record_audit(s.username, "auth.logout", "Session ended");
        }
        state.auth.revoke(&tok);
    }
    let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        set_session_cookie(
            "",
            state.secure_cookie.load(std::sync::atomic::Ordering::Relaxed),
            state.config.tls_active,
            true,
        ),
    );
    resp
}

async fn change_password(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "Password change requires an interactive session");
    }
    let bytes = match axum::body::to_bytes(req.into_body(), 16 * 1024).await {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "Invalid body"),
    };
    let body: ChangePasswordPayload = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")),
    };
    if body.new_password.len() < 8 {
        return json_err(StatusCode::BAD_REQUEST, "New password must be at least 8 characters");
    }

    let cur_hash = {
        let Ok(inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner
            .config
            .users
            .iter()
            .find(|u| u.id == sess.user_id)
            .map(|u| u.password_hash.clone())
    };
    let Some(hash) = cur_hash else {
        return json_err(StatusCode::NOT_FOUND, "User not found");
    };
    if !state.auth.verify_password(hash, body.current_password).await {
        state.record_audit(&sess.username, "auth.password_failed", "Wrong current password");
        return json_err(StatusCode::UNAUTHORIZED, "Current password is incorrect");
    }
    let new_hash = match state.auth.hash_password(body.new_password).await {
        Ok(h) => h,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if let Ok(mut inner) = state.auth.inner.lock() {
        if let Some(u) = inner.config.users.iter_mut().find(|u| u.id == sess.user_id) {
            u.password_hash = new_hash;
        }
        if let Err(e) = AuthStore::persist(&state.auth.path, &inner.config) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Persist error: {e}"));
        }
        AuthStore::revoke_user_sessions(&mut inner, &sess.user_id);
        inner.config.tokens.retain(|t| t.user_id != sess.user_id);
        let _ = AuthStore::persist(&state.auth.path, &inner.config);
    }
    state.record_audit(&sess.username, "auth.password_changed", "Password updated; sessions and API tokens revoked");
    Json(serde_json::json!({ "ok": true, "reauth_required": true })).into_response()
}

async fn totp_setup(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "2FA setup requires an interactive session");
    }
    let already_enabled = state
        .auth
        .inner
        .lock()
        .ok()
        .and_then(|inner| {
            inner
                .config
                .users
                .iter()
                .find(|u| u.id == sess.user_id)
                .and_then(|u| u.totp.as_ref().map(|t| t.enabled))
        })
        .unwrap_or(false);
    if already_enabled {
        return json_err(
            StatusCode::CONFLICT,
            "2FA is already enabled. Disable it with your password and current TOTP code first.",
        );
    }
    let mut raw = [0u8; 20];
    OsRng.fill_bytes(&mut raw);
    let secret_b32 = base32_encode(&raw);
    let issuer = "FerroHelm";
    let uri = format!(
        "otpauth://totp/{issuer}:{}?secret={secret_b32}&issuer={issuer}&digits=6&period=30",
        sess.username
    );
    if let Ok(mut inner) = state.auth.inner.lock() {
        if let Some(u) = inner.config.users.iter_mut().find(|u| u.id == sess.user_id) {
            u.totp = Some(TotpConfig {
                secret_base32: secret_b32.clone(),
                enabled: false,
                last_used_step: 0,
                recovery_hashes: Vec::new(),
            });
            let _ = AuthStore::persist(&state.auth.path, &inner.config);
        }
    }
    Json(serde_json::json!({ "secret_base32": secret_b32, "otpauth_uri": uri })).into_response()
}

async fn totp_confirm(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "2FA confirmation requires an interactive session");
    }
    let bytes = match axum::body::to_bytes(req.into_body(), 4096).await {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "Invalid body"),
    };
    let body: TotpCodePayload = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")),
    };
    let secret = {
        let Ok(inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner
            .config
            .users
            .iter()
            .find(|u| u.id == sess.user_id)
            .and_then(|u| u.totp.as_ref().map(|t| t.secret_base32.clone()))
    };
    let Some(secret_b32) = secret else {
        return json_err(StatusCode::BAD_REQUEST, "Call /api/auth/totp/setup first");
    };
    let Some(step) = verify_totp(&secret_b32, &body.code, unix_ms() / 1000, 0) else {
        return json_err(StatusCode::BAD_REQUEST, "Invalid TOTP verification code");
    };

    let mut plain_codes = Vec::with_capacity(8);
    let mut hashes = Vec::with_capacity(8);
    for _ in 0..8 {
        let raw = AuthStore::random_hex(5);
        let code = format!("{}-{}", &raw[..5], &raw[5..10]).to_ascii_uppercase();
        if let Ok(h) = state.auth.hash_password(code.clone()).await {
            plain_codes.push(code);
            hashes.push(h);
        }
    }
    if let Ok(mut inner) = state.auth.inner.lock() {
        if let Some(u) = inner.config.users.iter_mut().find(|u| u.id == sess.user_id) {
            u.totp = Some(TotpConfig {
                secret_base32: secret_b32,
                enabled: true,
                last_used_step: step,
                recovery_hashes: hashes,
            });
        }
        let _ = AuthStore::persist(&state.auth.path, &inner.config);
    }
    state.record_audit(&sess.username, "auth.totp_enabled", "2FA enabled with 8 recovery codes");
    Json(serde_json::json!({ "ok": true, "recovery_codes": plain_codes })).into_response()
}

async fn totp_disable(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "Disabling 2FA requires an interactive session");
    }
    let bytes = match axum::body::to_bytes(req.into_body(), 4096).await {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "Invalid body"),
    };
    let body: TotpDisablePayload = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")),
    };
    let user = {
        let Ok(inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner.config.users.iter().find(|u| u.id == sess.user_id).cloned()
    };
    let Some(u) = user else {
        return json_err(StatusCode::NOT_FOUND, "User not found");
    };
    if !state.auth.verify_password(u.password_hash.clone(), body.current_password).await {
        return json_err(StatusCode::UNAUTHORIZED, "Current password is incorrect");
    }
    if let Some(ref t) = u.totp {
        if t.enabled && verify_totp(&t.secret_base32, &body.code, unix_ms() / 1000, t.last_used_step).is_none() {
            return json_err(StatusCode::UNAUTHORIZED, "Invalid TOTP code");
        }
    }
    if let Ok(mut inner) = state.auth.inner.lock() {
        if let Some(rec) = inner.config.users.iter_mut().find(|x| x.id == sess.user_id) {
            rec.totp = None;
        }
        let _ = AuthStore::persist(&state.auth.path, &inner.config);
    }
    state.record_audit(&sess.username, "auth.totp_disabled", "2FA disabled");
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn list_sessions(State(state): State<AppState>, req: Request) -> Response {
    let Some(cur) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    let Ok(inner) = state.auth.inner.lock() else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
    };
    let items: Vec<_> = inner
        .sessions
        .values()
        .filter(|s| cur.role == Role::Admin || s.user_id == cur.user_id)
        .map(|s| {
            serde_json::json!({
                "id": s.id,
                "username": s.username,
                "role": s.role,
                "ip": s.ip,
                "ua": s.ua_short,
                "created_at_ms": s.created_at_ms,
                "last_seen_ms": s.last_seen_ms,
                "is_current": s.id == cur.id,
            })
        })
        .collect();
    Json(serde_json::json!({ "sessions": items })).into_response()
}

async fn revoke_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let Some(cur) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    let removed = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        let target_key = inner
            .sessions
            .iter()
            .find(|(_, s)| s.id == id && (cur.role == Role::Admin || s.user_id == cur.user_id))
            .map(|(k, _)| *k);
        if let Some(k) = target_key {
            inner.sessions.remove(&k);
            true
        } else {
            false
        }
    };
    if removed {
        state.record_audit(&cur.username, "auth.session_revoked", format!("Revoked session {id}"));
        Json(serde_json::json!({ "ok": true })).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Session not found")
    }
}

#[derive(Deserialize, Default)]
struct RevokeOthersReq {
    #[serde(default)]
    scope: String, // "mine" (default) | "all" (admin only)
}

async fn revoke_other_sessions(
    State(state): State<AppState>,
    req: Request,
) -> Response {
    let Some(cur) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if cur.via_token {
        return json_err(StatusCode::FORBIDDEN, "Bearer API tokens cannot revoke browser sessions");
    }
    let body_bytes = axum::body::to_bytes(req.into_body(), 4096).await.unwrap_or_default();
    let payload: RevokeOthersReq = if body_bytes.is_empty() {
        RevokeOthersReq::default()
    } else {
        serde_json::from_slice(&body_bytes).unwrap_or_default()
    };
    let all_users = payload.scope == "all";
    if all_users {
        if let Err(r) = require_min_role(&cur, Role::Admin) {
            return r;
        }
    }
    let removed = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        let before = inner.sessions.len();
        inner.sessions.retain(|_, s| {
            if s.id == cur.id {
                return true;
            }
            if all_users {
                false
            } else {
                s.user_id != cur.user_id
            }
        });
        before.saturating_sub(inner.sessions.len())
    };
    state.record_audit(
        &cur.username,
        "auth.sessions_revoked",
        format!(
            "Revoked {removed} other session(s) (scope={})",
            if all_users { "all" } else { "mine" }
        ),
    );
    Json(serde_json::json!({ "ok": true, "revoked": removed })).into_response()
}

async fn list_os_users(req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    Json(serde_json::json!({
        "supported": cfg!(unix),
        "users": list_non_root_os_users(),
    }))
    .into_response()
}

async fn list_users(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    let Ok(inner) = state.auth.inner.lock() else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
    };
    let users: Vec<_> = inner
        .config
        .users
        .iter()
        .map(|u| {
            serde_json::json!({
                "id": u.id,
                "username": u.username,
                "role": u.role,
                "disabled": u.disabled,
                "os_user": u.os_user,
                "os_file_rw": u.os_file_rw,
                "totp_enabled": u.totp.as_ref().map(|t| t.enabled).unwrap_or(false),
                "created_at_ms": u.created_at_ms,
            })
        })
        .collect();
    Json(serde_json::json!({ "users": users })).into_response()
}

async fn create_user(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "User creation requires an interactive admin session");
    }
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    let bytes = match axum::body::to_bytes(req.into_body(), 8192).await {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "Invalid body"),
    };
    let body: CreateUserPayload = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")),
    };
    let username = body.username.trim().to_string();
    if !valid_username(&username) {
        return json_err(StatusCode::BAD_REQUEST, "Invalid username");
    }
    if body.password.len() < 8 {
        return json_err(StatusCode::BAD_REQUEST, "Password must be at least 8 characters");
    }
    let os_user = match body.os_user.as_deref() {
        Some(raw) => match validate_linkable_os_user(raw) {
            Ok(v) => v,
            Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
        },
        None => None,
    };
    let os_file_rw = if os_user.is_some() { body.os_file_rw } else { false };
    let hash = match state.auth.hash_password(body.password).await {
        Ok(h) => h,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let id = AuthStore::random_hex(8);
    {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        if inner.config.users.iter().any(|u| u.username == username) {
            return json_err(StatusCode::CONFLICT, "Username already exists");
        }
        inner.config.users.push(UserRecord {
            id: id.clone(),
            username: username.clone(),
            password_hash: hash,
            role: body.role,
            disabled: false,
            os_user: os_user.clone(),
            os_file_rw,
            totp: None,
            created_at_ms: unix_ms(),
        });
        if let Err(e) = AuthStore::persist(&state.auth.path, &inner.config) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Persist error: {e}"));
        }
    }
    state.record_audit(&sess.username, "auth.user_create", format!("Created {username} ({})", body.role.as_str()));
    Json(serde_json::json!({ "ok": true, "id": id, "username": username, "role": body.role, "os_user": os_user, "os_file_rw": os_file_rw })).into_response()
}

async fn update_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "User updates require an interactive admin session");
    }
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    let bytes = match axum::body::to_bytes(req.into_body(), 8192).await {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "Invalid body"),
    };
    let body: UpdateUserPayload = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")),
    };
    let reset_pw = body.password.is_some();
    let new_role = body.role;
    let new_disabled = body.disabled;
    let new_os_user = match body.os_user.as_deref() {
        Some(raw) => match validate_linkable_os_user(raw) {
            Ok(v) => Some(v),
            Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
        },
        None => None,
    };
    let new_os_file_rw = body.os_file_rw;
    let new_hash = if let Some(pw) = body.password {
        if pw.len() < 8 {
            return json_err(StatusCode::BAD_REQUEST, "Password must be at least 8 characters");
        }
        match state.auth.hash_password(pw).await {
            Ok(h) => Some(h),
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
        }
    } else {
        None
    };

    let (target_name, changes) = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        let active_admins = inner
            .config
            .users
            .iter()
            .filter(|u| u.role == Role::Admin && !u.disabled)
            .count();
        let Some(idx) = inner.config.users.iter().position(|u| u.id == id) else {
            return json_err(StatusCode::NOT_FOUND, "User not found");
        };
        let cur_is_admin = inner.config.users[idx].role == Role::Admin && !inner.config.users[idx].disabled;
        let would_remove_admin = cur_is_admin
            && (new_role.map(|r| r != Role::Admin).unwrap_or(false)
                || new_disabled.unwrap_or(false));
        if would_remove_admin && active_admins <= 1 {
            return json_err(StatusCode::BAD_REQUEST, "Cannot demote or disable the last active admin");
        }
        let mut parts = Vec::new();
        let u = &mut inner.config.users[idx];
        if let Some(r) = new_role {
            if u.role != r {
                parts.push(format!("role {} -> {}", u.role.as_str(), r.as_str()));
                u.role = r;
            }
        }
        if let Some(d) = new_disabled {
            if u.disabled != d {
                parts.push(if d { "disabled".into() } else { "enabled".into() });
                u.disabled = d;
            }
        }
        let mut revoke = new_role.is_some() || new_disabled.is_some() || new_hash.is_some();
        if let Some(ou) = new_os_user {
            if u.os_user != ou {
                parts.push(format!(
                    "os_user {} -> {}",
                    u.os_user.as_deref().unwrap_or("none"),
                    ou.as_deref().unwrap_or("none")
                ));
                u.os_user = ou;
                if u.os_user.is_none() {
                    u.os_file_rw = false;
                }
                revoke = true;
            }
        }
        if let Some(rw) = new_os_file_rw {
            let eff_rw = if u.os_user.is_some() { rw } else { false };
            if u.os_file_rw != eff_rw {
                parts.push(format!("file_access {}", if eff_rw { "rw" } else { "ro" }));
                u.os_file_rw = eff_rw;
                revoke = true;
            }
        }
        if let Some(h) = new_hash {
            parts.push("password reset".into());
            u.password_hash = h;
        }
        let name = u.username.clone();
        if revoke {
            AuthStore::revoke_user_sessions(&mut inner, &id);
            inner.config.tokens.retain(|t| t.user_id != id);
        }
        if let Err(e) = AuthStore::persist(&state.auth.path, &inner.config) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Persist error: {e}"));
        }
        (name, parts)
    };
    let action = if reset_pw && new_role.is_none() && new_disabled.is_none() {
        "auth.user_password_reset"
    } else if new_role.is_some() && !reset_pw && new_disabled.is_none() {
        "auth.user_role_change"
    } else {
        "auth.user_update"
    };
    let detail = if changes.is_empty() {
        format!("Updated {target_name}")
    } else {
        format!("Updated {target_name}: {}", changes.join(", "))
    };
    state.record_audit(&sess.username, action, detail);
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn delete_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "User deletion requires an interactive admin session");
    }
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    let deleted_name = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        let active_admins = inner
            .config
            .users
            .iter()
            .filter(|u| u.role == Role::Admin && !u.disabled)
            .count();
        let Some(idx) = inner.config.users.iter().position(|u| u.id == id) else {
            return json_err(StatusCode::NOT_FOUND, "User not found");
        };
        if inner.config.users[idx].role == Role::Admin
            && !inner.config.users[idx].disabled
            && active_admins <= 1
        {
            return json_err(StatusCode::BAD_REQUEST, "Cannot delete the last active admin");
        }
        let name = inner.config.users.remove(idx).username;
        AuthStore::revoke_user_sessions(&mut inner, &id);
        inner.config.tokens.retain(|t| t.user_id != id);
        if let Err(e) = AuthStore::persist(&state.auth.path, &inner.config) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Persist error: {e}"));
        }
        name
    };
    state.record_audit(&sess.username, "auth.user_delete", format!("Deleted {deleted_name}"));
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn list_tokens(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    let Ok(inner) = state.auth.inner.lock() else {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
    };
    let items: Vec<_> = inner
        .config
        .tokens
        .iter()
        .filter(|t| sess.role == Role::Admin || t.user_id == sess.user_id)
        .map(|t| {
            serde_json::json!({
                "id": t.id,
                "name": t.name,
                "username": t.username,
                "role": t.role,
                "prefix": t.prefix,
                "created_at_ms": t.created_at_ms,
                "expires_at_ms": t.expires_at_ms,
                "last_used_ms": t.last_used_ms,
            })
        })
        .collect();
    Json(serde_json::json!({ "tokens": items })).into_response()
}

async fn create_token(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if sess.via_token {
        return json_err(StatusCode::FORBIDDEN, "Minting tokens requires an interactive session");
    }
    if let Err(r) = require_min_role(&sess, Role::Operator) {
        return r;
    }
    let bytes = match axum::body::to_bytes(req.into_body(), 4096).await {
        Ok(b) => b,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "Invalid body"),
    };
    let body: CreateTokenPayload = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")),
    };
    let name = body.name.trim().to_string();
    if name.is_empty() || name.len() > 64 {
        return json_err(StatusCode::BAD_REQUEST, "Token name must be 1-64 characters");
    }
    let role = body.role.unwrap_or(Role::Viewer).min(sess.role);
    let raw = format!("fh_{}", AuthStore::random_hex(24));
    let prefix: String = raw.chars().take(11).collect();
    let hash_hex = hex_encode_bytes(&hash_token_raw(&raw));
    let now = unix_ms();
    let expires_at_ms = body
        .expires_days
        .filter(|&d| d > 0)
        .map(|d| now + d.min(3650) * 86_400_000)
        .unwrap_or(0);
    let id = AuthStore::random_hex(8);
    {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner.config.tokens.push(ApiTokenRecord {
            id: id.clone(),
            name: name.clone(),
            user_id: sess.user_id.clone(),
            username: sess.username.clone(),
            role,
            prefix: prefix.clone(),
            token_hash_hex: hash_hex,
            created_at_ms: now,
            expires_at_ms,
            last_used_ms: 0,
        });
        if let Err(e) = AuthStore::persist(&state.auth.path, &inner.config) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Persist error: {e}"));
        }
    }
    state.record_audit(&sess.username, "auth.token_create", format!("Created API token {name} ({prefix}…)"));
    Json(serde_json::json!({
        "ok": true,
        "id": id,
        "name": name,
        "role": role,
        "prefix": prefix,
        "token": raw,
        "expires_at_ms": expires_at_ms,
    }))
    .into_response()
}

async fn delete_token(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    let removed = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        let pos = inner
            .config
            .tokens
            .iter()
            .position(|t| t.id == id && (sess.role == Role::Admin || t.user_id == sess.user_id));
        if let Some(i) = pos {
            inner.config.tokens.remove(i);
            let _ = AuthStore::persist(&state.auth.path, &inner.config);
            true
        } else {
            false
        }
    };
    if removed {
        state.record_audit(&sess.username, "auth.token_delete", format!("Deleted API token {id}"));
        Json(serde_json::json!({ "ok": true })).into_response()
    } else {
        json_err(StatusCode::NOT_FOUND, "Token not found")
    }
}

async fn audit_log(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    Json(serde_json::json!({ "events": state.audit_snapshot() })).into_response()
}

async fn audit_verify(State(state): State<AppState>, req: Request) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    let (ok, count, detail) = state.verify_audit_chain();
    Json(serde_json::json!({ "ok": ok, "verified_count": count, "error": detail })).into_response()
}

async fn audit_export(
    State(state): State<AppState>,
    Query(q): Query<ExportQuery>,
    req: Request,
) -> Response {
    let Some(sess) = req.extensions().get::<Session>().cloned() else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    if let Err(r) = require_min_role(&sess, Role::Admin) {
        return r;
    }
    match q.format.as_deref().unwrap_or("json") {
        "csv" => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("text/csv; charset=utf-8")),
                (
                    header::CONTENT_DISPOSITION,
                    HeaderValue::from_static("attachment; filename=\"ferrohelm-audit.csv\""),
                ),
            ],
            state.audit_export_csv(),
        )
            .into_response(),
        _ => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
                (
                    header::CONTENT_DISPOSITION,
                    HeaderValue::from_static("attachment; filename=\"ferrohelm-audit.json\""),
                ),
            ],
            serde_json::to_string_pretty(&state.audit_snapshot()).unwrap_or_else(|_| "[]".into()),
        )
            .into_response(),
    }
}

pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/auth/status", get(status))
        .route("/auth/setup", post(setup))
        .route("/auth/login", post(login))
        .route("/auth/login/totp", post(login_totp))
}

pub fn protected_router() -> Router<AppState> {
    Router::new()
        .route("/auth/logout", post(logout))
        .route("/auth/password", post(change_password))
        .route("/auth/totp/setup", post(totp_setup))
        .route("/auth/totp/confirm", post(totp_confirm))
        .route("/auth/totp/disable", post(totp_disable))
        .route("/auth/sessions", get(list_sessions))
        .route("/auth/sessions/revoke-others", post(revoke_other_sessions))
        .route("/auth/sessions/{id}", delete(revoke_session))
        .route("/auth/users", get(list_users).post(create_user))
        .route("/auth/users/{id}", patch(update_user).delete(delete_user))
        .route("/auth/os-users", get(list_os_users))
        .route("/auth/tokens", get(list_tokens).post(create_token))
        .route("/auth/tokens/{id}", delete(delete_token))
        .route("/auth/audit", get(audit_log))
        .route("/auth/audit/verify", get(audit_verify))
        .route("/auth/audit/export", get(audit_export))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_and_rfc6238_totp() {
        let encoded = base32_encode(b"12345678901234567890");
        assert_eq!(encoded, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        let decoded = base32_decode(&encoded).unwrap();
        assert_eq!(decoded, b"12345678901234567890");

        let code = totp_code_for_step(b"12345678901234567890", 1);
        assert_eq!(code, "287082");
        assert_eq!(verify_totp(&encoded, "287082", 59, 0), Some(1));
        assert_eq!(verify_totp(&encoded, "287082", 59, 1), None);
    }

    #[test]
    fn upgrades_v1_auth_json_cleanly() {
        let v1_json = r#"{"username":"legacyadmin","password_hash":"$argon2id$v=19$m=12288,t=2,p=1$abc$def"}"#;
        let parsed: AuthFile = serde_json::from_str(v1_json).unwrap();
        assert!(matches!(parsed, AuthFile::V1(_)));
        assert!(Role::Admin > Role::Operator && Role::Operator > Role::Viewer);
    }
}
