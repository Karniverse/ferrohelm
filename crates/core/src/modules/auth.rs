//! Built-in authentication module (Argon2id + opaque HttpOnly session cookies + CSRF token).

use crate::state::{AppState, unix_ms};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::Json;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const COOKIE_NAME: &str = "fh_session";
const SESSION_TTL_MS: u64 = 12 * 3600 * 1000;
const MAX_SESSIONS: usize = 32;
const MAX_FAILS: u32 = 5;
const LOCKOUT_MS: u64 = 30_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAuth {
    username: String,
    password_hash: String,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub username: String,
    pub csrf_token: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

struct Inner {
    user: Option<PersistedAuth>,
    sessions: HashMap<String, Session>,
    failed_attempts: u32,
    locked_until_ms: u64,
}

pub struct AuthStore {
    path: PathBuf,
    inner: Mutex<Inner>,
}

impl AuthStore {
    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let path = data_dir.join("auth.json");
        let user = if path.exists() {
            let raw = std::fs::read_to_string(&path)?;
            Some(
                serde_json::from_str::<PersistedAuth>(&raw)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            )
        } else {
            None
        };
        Ok(Self {
            path,
            inner: Mutex::new(Inner {
                user,
                sessions: HashMap::new(),
                failed_attempts: 0,
                locked_until_ms: 0,
            }),
        })
    }

    fn persist(path: &Path, user: &PersistedAuth) -> io::Result<()> {
        let json = serde_json::to_string_pretty(user)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, &json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    fn random_hex(bytes: usize) -> String {
        let mut buf = vec![0u8; bytes];
        OsRng.fill_bytes(&mut buf);
        let mut out = String::with_capacity(bytes * 2);
        for b in buf {
            use std::fmt::Write;
            let _ = write!(out, "{b:02x}");
        }
        out
    }

    fn hash_password(password: &str) -> Result<String, String> {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| format!("hashing failed: {e}"))
    }

    fn verify_password(hash: &str, password: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }

    fn mint_session(inner: &mut Inner, username: &str) -> (String, Session) {
        let now = unix_ms();
        inner.sessions.retain(|_, s| s.expires_at_ms > now);
        if inner.sessions.len() >= MAX_SESSIONS {
            if let Some(oldest) = inner
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.created_at_ms)
                .map(|(k, _)| k.clone())
            {
                inner.sessions.remove(&oldest);
            }
        }
        let token = Self::random_hex(32);
        let session = Session {
            username: username.to_string(),
            csrf_token: Self::random_hex(16),
            created_at_ms: now,
            expires_at_ms: now + SESSION_TTL_MS,
        };
        inner.sessions.insert(token.clone(), session.clone());
        (token, session)
    }

    pub fn lookup_session(&self, token: &str) -> Option<Session> {
        let mut inner = self.inner.lock().ok()?;
        let now = unix_ms();
        match inner.sessions.get(token) {
            Some(s) if s.expires_at_ms > now => Some(s.clone()),
            Some(_) => {
                inner.sessions.remove(token);
                None
            }
            None => None,
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.inner.lock().map(|i| i.user.is_some()).unwrap_or(false)
    }

    pub fn revoke(&self, token: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.sessions.remove(token);
        }
    }
}

fn extract_cookie(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix(&format!("{COOKIE_NAME}=")) {
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn set_session_cookie(token: &str, secure: bool, clear: bool) -> HeaderValue {
    let max_age = if clear { 0 } else { SESSION_TTL_MS / 1000 };
    let sec = if secure { "; Secure" } else { "" };
    let val = format!("{COOKIE_NAME}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{sec}");
    HeaderValue::from_str(&val).unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

pub async fn require_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(token) = extract_cookie(req.headers()) else {
        return json_err(StatusCode::UNAUTHORIZED, "Authentication required");
    };
    let Some(session) = state.auth.lookup_session(&token) else {
        return json_err(StatusCode::UNAUTHORIZED, "Session expired or invalid");
    };

    let method = req.method().clone();
    let is_ws = req
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);
    if !is_ws && method != Method::GET && method != Method::HEAD && method != Method::OPTIONS {
        let csrf = req
            .headers()
            .get("x-ferrohelm-csrf")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if csrf != session.csrf_token {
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
struct ChangePasswordPayload {
    current_password: String,
    new_password: String,
}

async fn status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let initialized = state.auth.is_initialized();
    if let Some(tok) = extract_cookie(&headers) {
        if let Some(s) = state.auth.lookup_session(&tok) {
            return Json(serde_json::json!({
                "initialized": initialized,
                "authenticated": true,
                "username": s.username,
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

async fn setup(State(state): State<AppState>, Json(body): Json<CredsPayload>) -> Response {
    let username = body.username.trim().to_string();
    if username.is_empty() || username.len() > 64 {
        return json_err(StatusCode::BAD_REQUEST, "Username must be 1-64 characters");
    }
    if body.password.len() < 8 {
        return json_err(StatusCode::BAD_REQUEST, "Password must be at least 8 characters");
    }
    if state.auth.is_initialized() {
        return json_err(StatusCode::CONFLICT, "Administrator account already initialized");
    }

    let hash = match AuthStore::hash_password(&body.password) {
        Ok(h) => h,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let user = PersistedAuth {
        username: username.clone(),
        password_hash: hash,
    };

    let (token, session) = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        if inner.user.is_some() {
            return json_err(StatusCode::CONFLICT, "Already initialized");
        }
        if let Err(e) = AuthStore::persist(&state.auth.path, &user) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to save auth: {e}"));
        }
        inner.user = Some(user);
        AuthStore::mint_session(&mut inner, &username)
    };

    state.record_audit(&username, "auth.setup", "Initial admin account created");
    let mut resp = Json(serde_json::json!({
        "username": session.username,
        "csrf_token": session.csrf_token,
        "created_at_ms": session.created_at_ms,
    }))
    .into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        set_session_cookie(
            &token,
            state.secure_cookie.load(std::sync::atomic::Ordering::Relaxed),
            false,
        ),
    );
    resp
}

async fn login(State(state): State<AppState>, Json(body): Json<CredsPayload>) -> Response {
    let now = unix_ms();
    let (user_opt, locked_until) = {
        let Ok(inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        (inner.user.clone(), inner.locked_until_ms)
    };

    if now < locked_until {
        let secs = (locked_until - now).div_ceil(1000);
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            format!("Too many failed attempts; retry in {secs}s"),
        );
    }

    let Some(user) = user_opt else {
        return json_err(StatusCode::BAD_REQUEST, "Run initial setup first");
    };

    let ok = user.username == body.username.trim()
        && AuthStore::verify_password(&user.password_hash, &body.password);

    if !ok {
        if let Ok(mut inner) = state.auth.inner.lock() {
            inner.failed_attempts += 1;
            if inner.failed_attempts >= MAX_FAILS {
                inner.failed_attempts = 0;
                inner.locked_until_ms = unix_ms() + LOCKOUT_MS;
            }
        }
        state.record_audit(body.username.trim(), "auth.login_failed", "Invalid credentials");
        return json_err(StatusCode::UNAUTHORIZED, "Invalid username or password");
    }

    let (token, session) = {
        let Ok(mut inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner.failed_attempts = 0;
        inner.locked_until_ms = 0;
        AuthStore::mint_session(&mut inner, &user.username)
    };

    state.record_audit(&user.username, "auth.login", "Session started");
    let mut resp = Json(serde_json::json!({
        "username": session.username,
        "csrf_token": session.csrf_token,
        "created_at_ms": session.created_at_ms,
    }))
    .into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        set_session_cookie(
            &token,
            state.secure_cookie.load(std::sync::atomic::Ordering::Relaxed),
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
            true,
        ),
    );
    resp
}

async fn change_password(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(body): Json<ChangePasswordPayload>,
) -> Response {
    let Some(tok) = extract_cookie(&req_headers) else {
        return json_err(StatusCode::UNAUTHORIZED, "Not signed in");
    };
    let Some(sess) = state.auth.lookup_session(&tok) else {
        return json_err(StatusCode::UNAUTHORIZED, "Invalid session");
    };
    if body.new_password.len() < 8 {
        return json_err(StatusCode::BAD_REQUEST, "New password must be at least 8 characters");
    }

    let current_hash = {
        let Ok(inner) = state.auth.inner.lock() else {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Auth lock error");
        };
        inner.user.as_ref().map(|u| (u.username.clone(), u.password_hash.clone()))
    };
    let Some((username, hash)) = current_hash else {
        return json_err(StatusCode::BAD_REQUEST, "Not initialized");
    };
    if !AuthStore::verify_password(&hash, &body.current_password) {
        state.record_audit(&sess.username, "auth.password_failed", "Wrong current password");
        return json_err(StatusCode::UNAUTHORIZED, "Current password is incorrect");
    }
    let new_hash = match AuthStore::hash_password(&body.new_password) {
        Ok(h) => h,
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let updated = PersistedAuth {
        username: username.clone(),
        password_hash: new_hash,
    };
    if let Ok(mut inner) = state.auth.inner.lock() {
        if let Err(e) = AuthStore::persist(&state.auth.path, &updated) {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("Persist error: {e}"));
        }
        inner.user = Some(updated);
    }
    state.record_audit(&username, "auth.password_changed", "Password hash updated");
    Json(serde_json::json!({ "ok": true })).into_response()
}

async fn audit_log(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "events": state.audit_snapshot() }))
}

pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/auth/status", get(status))
        .route("/auth/setup", post(setup))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
}

pub fn protected_router() -> Router<AppState> {
    Router::new()
        .route("/auth/password", post(change_password))
        .route("/auth/audit", get(audit_log))
}
