//! Built-in safe file browser & editor rooted at `config.file_root` with `.bak` snapshots.
//! On Linux, when a FerroHelm user is linked to a non-root local OS user (`uid >= 1000`),
//! permission-denied operations fall back cleanly to `ferrohelm-helper`'s `UserFs` worker,
//! which drops permanently to that user's UID/GID/groups (honoring RO vs RW per user).

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
#[cfg(all(unix, feature = "mod-auth"))]
use ferrohelm_sdk::helper::{HelperOp, USER_FS_CHUNK_BYTES, UserFsOp, b64_decode, b64_encode};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

#[cfg(feature = "mod-auth")]
use crate::modules::auth::{Role, Session, require_min_role};

const MAX_READ_BYTES: u64 = 4 * 1024 * 1024;
const MAX_UPLOAD_BYTES: usize = 64 * 1024 * 1024;

#[derive(Serialize)]
struct FileEntry {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    modified_unix_ms: u64,
}

fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    s.into_owned()
}

fn err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

fn resolve_inside_root(root: &Path, requested: Option<&str>) -> Result<PathBuf, &'static str> {
    let canon_root = std::fs::canonicalize(root).map_err(|_| "file root unavailable")?;
    let target = match requested.map(str::trim).filter(|s| !s.is_empty()) {
        None => canon_root.clone(),
        Some(raw) => {
            let p = PathBuf::from(raw);
            let joined = if p.is_absolute() { p } else { canon_root.join(p) };
            std::fs::canonicalize(&joined).map_err(|_| "path not found")?
        }
    };
    if !target.starts_with(&canon_root) {
        return Err("path escapes configured file root");
    }
    Ok(target)
}

#[cfg(all(unix, feature = "mod-auth"))]
fn linked_user_fs(sess: &Session) -> Option<(String, bool)> {
    if sess.via_token {
        return None;
    }
    let u = sess.os_user.as_deref()?.trim();
    if u.is_empty() {
        return None;
    }
    let writable = sess.role >= Role::Operator && sess.os_file_rw;
    Some((u.to_string(), writable))
}

#[cfg(all(unix, feature = "mod-auth"))]
fn validate_abs_inside_root(root: &Path, raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    ferrohelm_sdk::helper::validate_user_fs_path(trimmed)?;
    let canon_root = std::fs::canonicalize(root).map_err(|_| "file root unavailable")?;
    let p = Path::new(trimmed);
    if !p.starts_with(&canon_root) && canon_root != Path::new("/") {
        return Err("path escapes configured file root");
    }
    Ok(trimmed.to_string())
}

#[cfg(all(unix, feature = "mod-auth"))]
async fn call_user_fs(
    sock: String,
    os_user: String,
    writable: bool,
    action: UserFsOp,
) -> Result<serde_json::Value, String> {
    tokio::task::spawn_blocking(move || {
        crate::helper_client::call_helper(
            &sock,
            &HelperOp::UserFs {
                os_user,
                writable,
                action,
            },
        )
    })
    .await
    .map_err(|e| format!("user-fs task error: {e}"))?
}

fn validate_single_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 255 {
        return Err("invalid file or folder name");
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err("name must be a single path segment"),
    }
}

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

#[cfg_attr(not(unix), allow(unused_variables))]
async fn list_dir(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<PathQuery>,
) -> Response {
    let root = state.config.file_root.clone();
    let raw_req = q.path.clone().unwrap_or_default();
    let resolved = resolve_inside_root(&root, q.path.as_deref());
    let canon_root = match std::fs::canonicalize(&root) {
        Ok(r) => r,
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "file root unavailable"),
    };

    #[cfg(all(unix, feature = "mod-auth"))]
    let user_fs = linked_user_fs(&session);

    let dir = match resolved {
        Ok(d) => d,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = user_fs {
                if !raw_req.is_empty() {
                    if let Ok(clean) = validate_abs_inside_root(&root, &raw_req) {
                        if let Ok(mut val) = call_user_fs(
                            state.config.helper_socket.clone(),
                            os_user.clone(),
                            writable,
                            UserFsOp::List { path: clean },
                        )
                        .await
                        {
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("via_os_user".into(), serde_json::json!(os_user));
                                obj.insert("os_file_rw".into(), serde_json::json!(writable));
                            }
                            return Json(val).into_response();
                        }
                    }
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };

    let mut entries = Vec::new();
    let rd_res = tokio::fs::read_dir(&dir).await;
    let mut rd = match rd_res {
        Ok(r) => r,
        Err(_) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = user_fs {
                match call_user_fs(
                    state.config.helper_socket.clone(),
                    os_user.clone(),
                    writable,
                    UserFsOp::List {
                        path: display_path(&dir),
                    },
                )
                .await
                {
                    Ok(mut val) => {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("via_os_user".into(), serde_json::json!(os_user));
                            obj.insert("os_file_rw".into(), serde_json::json!(writable));
                        }
                        return Json(val).into_response();
                    }
                    Err(e) => return err(StatusCode::FORBIDDEN, e),
                }
            }
            return err(StatusCode::BAD_REQUEST, "cannot read directory");
        }
    };
    while let Ok(Some(item)) = rd.next_entry().await {
        let Ok(meta) = item.metadata().await else {
            continue;
        };
        let modified_unix_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        entries.push(FileEntry {
            name: item.file_name().to_string_lossy().into_owned(),
            path: display_path(&item.path()),
            is_dir: meta.is_dir(),
            size: meta.len(),
            modified_unix_ms,
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));

    let parent = if dir != canon_root {
        dir.parent()
            .filter(|p| p.starts_with(&canon_root))
            .map(display_path)
    } else {
        None
    };

    #[cfg(all(unix, feature = "mod-auth"))]
    let (linked_name, linked_rw) = match user_fs {
        Some((u, w)) => (Some(u), w),
        None => (None, false),
    };
    #[cfg(not(all(unix, feature = "mod-auth")))]
    let (linked_name, linked_rw): (Option<String>, bool) = (None, false);

    let _ = raw_req;
    Json(serde_json::json!({
        "path": display_path(&dir),
        "parent": parent,
        "entries": entries,
        "linked_os_user": linked_name,
        "os_file_rw": linked_rw,
    }))
    .into_response()
}

#[cfg(all(unix, feature = "mod-auth"))]
async fn read_via_user_fs(
    sock: String,
    os_user: String,
    writable: bool,
    path: String,
) -> Result<Vec<u8>, (StatusCode, String)> {
    let mut out = Vec::new();
    let mut offset = 0u64;
    loop {
        let val = call_user_fs(
            sock.clone(),
            os_user.clone(),
            writable,
            UserFsOp::ReadChunk {
                path: path.clone(),
                offset,
                len: USER_FS_CHUNK_BYTES as u32,
            },
        )
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e))?;
        let total = val["total_size"].as_u64().unwrap_or(0);
        if total > MAX_READ_BYTES {
            return Err((StatusCode::PAYLOAD_TOO_LARGE, "file exceeds 4 MiB editor limit".into()));
        }
        let b64 = val["data_b64"].as_str().unwrap_or("");
        let chunk = b64_decode(b64).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.into()))?;
        offset = offset.saturating_add(chunk.len() as u64);
        out.extend_from_slice(&chunk);
        if val["eof"].as_bool().unwrap_or(true) || chunk.is_empty() {
            break;
        }
    }
    Ok(out)
}

#[cfg_attr(not(unix), allow(unused_variables))]
async fn read_file(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<PathQuery>,
) -> Response {
    let raw_req = q.path.clone().unwrap_or_default();
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if let Ok(clean) = validate_abs_inside_root(&state.config.file_root, &raw_req) {
                    return match read_via_user_fs(state.config.helper_socket.clone(), os_user.clone(), writable, clean.clone()).await {
                        Ok(bytes) => match String::from_utf8(bytes) {
                            Ok(content) => Json(serde_json::json!({ "path": clean, "content": content, "via_os_user": os_user })).into_response(),
                            Err(_) => err(StatusCode::BAD_REQUEST, "file is not valid UTF-8 text"),
                        },
                        Err((c, e)) => err(c, e),
                    };
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    let Ok(meta) = tokio::fs::metadata(&target).await else {
        return err(StatusCode::NOT_FOUND, "file not found");
    };
    if !meta.is_file() {
        return err(StatusCode::BAD_REQUEST, "path is not a file");
    }
    if meta.len() > MAX_READ_BYTES {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "file exceeds 4 MiB editor limit");
    }
    match tokio::fs::read_to_string(&target).await {
        Ok(content) => Json(serde_json::json!({
            "path": display_path(&target),
            "content": content,
        }))
        .into_response(),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                let clean = display_path(&target);
                return match read_via_user_fs(state.config.helper_socket.clone(), os_user.clone(), writable, clean.clone()).await {
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Ok(content) => Json(serde_json::json!({ "path": clean, "content": content, "via_os_user": os_user })).into_response(),
                        Err(_) => err(StatusCode::BAD_REQUEST, "file is not valid UTF-8 text"),
                    },
                    Err((c, em)) => err(c, em),
                };
            }
            let _ = raw_req;
            err(StatusCode::FORBIDDEN, "permission denied")
        }
        Err(_) => err(StatusCode::BAD_REQUEST, "file is not valid UTF-8 text"),
    }
}

#[derive(Deserialize)]
struct WritePayload {
    path: String,
    content: String,
}

fn write_no_follow(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "refusing to write through a symlink",
            ));
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = opts.open(path)?;
    f.write_all(data)?;
    let _ = f.sync_all();
    Ok(())
}

async fn write_file(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<WritePayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let target = match resolve_inside_root(&state.config.file_root, Some(&body.path)) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                if let Ok(clean) = validate_abs_inside_root(&state.config.file_root, &body.path) {
                    return match call_user_fs(
                        state.config.helper_socket.clone(),
                        os_user.clone(),
                        writable,
                        UserFsOp::Write { path: clean.clone(), content_b64: b64_encode(body.content.as_bytes()), backup: true },
                    ).await {
                        Ok(val) => {
                            state.record_audit(&actor, "files.write", format!("{clean} (as {os_user})"));
                            Json(val).into_response()
                        }
                        Err(e) => err(StatusCode::FORBIDDEN, e),
                    };
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    let backup_path = if target.is_file() {
        let bak = target.with_file_name(format!(
            "{}.bak",
            target.file_name().unwrap_or_default().to_string_lossy()
        ));
        let bak_safe = std::fs::symlink_metadata(&bak)
            .map(|m| !m.file_type().is_symlink())
            .unwrap_or(true);
        if bak_safe && tokio::fs::copy(&target, &bak).await.is_ok() {
            Some(display_path(&bak))
        } else {
            None
        }
    } else {
        None
    };

    let target_w = target.clone();
    let content = body.content;
    let content_copy = content.clone();
    let wres = tokio::task::spawn_blocking(move || write_no_follow(&target_w, content.as_bytes())).await;
    match wres {
        Ok(Ok(())) => {
            state.record_audit(&actor, "files.write", display_path(&target));
            Json(serde_json::json!({ "ok": true, "backup": backup_path })).into_response()
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                let clean = display_path(&target);
                return match call_user_fs(
                    state.config.helper_socket.clone(),
                    os_user.clone(),
                    writable,
                    UserFsOp::Write { path: clean.clone(), content_b64: b64_encode(content_copy.as_bytes()), backup: true },
                ).await {
                    Ok(val) => {
                        state.record_audit(&actor, "files.write", format!("{clean} (as {os_user})"));
                        Json(val).into_response()
                    }
                    Err(he) => err(StatusCode::FORBIDDEN, he),
                };
            }
            let _ = content_copy;
            err(StatusCode::FORBIDDEN, format!("write failed: {e}"))
        }
        Ok(Err(e)) => err(StatusCode::FORBIDDEN, format!("write failed: {e}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("write task failed: {e}")),
    }
}

#[derive(Deserialize)]
struct MkdirPayload {
    parent: String,
    name: String,
}

async fn mkdir(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<MkdirPayload>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    if let Err(m) = validate_single_name(&body.name) {
        return err(StatusCode::BAD_REQUEST, m);
    }
    let parent = match resolve_inside_root(&state.config.file_root, Some(&body.parent)) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                if let Ok(clean) = validate_abs_inside_root(&state.config.file_root, &body.parent) {
                    return match call_user_fs(
                        state.config.helper_socket.clone(),
                        os_user.clone(),
                        writable,
                        UserFsOp::Mkdir { parent: clean.clone(), name: body.name.clone() },
                    ).await {
                        Ok(val) => {
                            state.record_audit(&actor, "files.mkdir", format!("{clean}/{} (as {os_user})", body.name));
                            Json(val).into_response()
                        }
                        Err(he) => err(StatusCode::FORBIDDEN, he),
                    };
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    let dest = parent.join(&body.name);
    if let Err(e) = tokio::fs::create_dir(&dest).await {
        #[cfg(all(unix, feature = "mod-auth"))]
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                return match call_user_fs(
                    state.config.helper_socket.clone(),
                    os_user.clone(),
                    writable,
                    UserFsOp::Mkdir { parent: display_path(&parent), name: body.name.clone() },
                ).await {
                    Ok(val) => {
                        state.record_audit(&actor, "files.mkdir", format!("{} (as {os_user})", display_path(&dest)));
                        Json(val).into_response()
                    }
                    Err(he) => err(StatusCode::FORBIDDEN, he),
                };
            }
        }
        return err(StatusCode::BAD_REQUEST, format!("mkdir failed: {e}"));
    }
    state.record_audit(&actor, "files.mkdir", display_path(&dest));
    Json(serde_json::json!({ "ok": true, "path": display_path(&dest) })).into_response()
}

async fn delete_entry(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<PathQuery>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let canon_root = match std::fs::canonicalize(&state.config.file_root) {
        Ok(r) => r,
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "file root unavailable"),
    };
    let raw_req = q.path.clone().unwrap_or_default();
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                if let Ok(clean) = validate_abs_inside_root(&state.config.file_root, &raw_req) {
                    if Path::new(&clean) == canon_root {
                        return err(StatusCode::FORBIDDEN, "refusing to delete configured file root");
                    }
                    return match call_user_fs(
                        state.config.helper_socket.clone(),
                        os_user.clone(),
                        writable,
                        UserFsOp::Delete { path: clean.clone() },
                    ).await {
                        Ok(val) => {
                            state.record_audit(&actor, "files.delete", format!("{clean} (as {os_user})"));
                            Json(val).into_response()
                        }
                        Err(he) => err(StatusCode::FORBIDDEN, he),
                    };
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    if target == canon_root {
        return err(StatusCode::FORBIDDEN, "refusing to delete configured file root");
    }
    let res = if target.is_dir() {
        tokio::fs::remove_dir_all(&target).await
    } else {
        tokio::fs::remove_file(&target).await
    };
    match res {
        Ok(()) => {
            state.record_audit(&actor, "files.delete", display_path(&target));
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                let clean = display_path(&target);
                return match call_user_fs(
                    state.config.helper_socket.clone(),
                    os_user.clone(),
                    writable,
                    UserFsOp::Delete { path: clean.clone() },
                ).await {
                    Ok(val) => {
                        state.record_audit(&actor, "files.delete", format!("{clean} (as {os_user})"));
                        Json(val).into_response()
                    }
                    Err(he) => err(StatusCode::FORBIDDEN, he),
                };
            }
            let _ = raw_req;
            err(StatusCode::BAD_REQUEST, format!("delete failed: {e}"))
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("delete failed: {e}")),
    }
}

#[cfg(all(unix, feature = "mod-auth"))]
async fn upload_via_user_fs(
    sock: String,
    os_user: String,
    writable: bool,
    dest: String,
    data: &[u8],
) -> Result<(), String> {
    if data.is_empty() {
        let _ = call_user_fs(
            sock,
            os_user,
            writable,
            UserFsOp::UploadChunk { path: dest, offset: 0, data_b64: String::new() },
        ).await?;
        return Ok(());
    }
    let mut offset = 0u64;
    for chunk in data.chunks(USER_FS_CHUNK_BYTES) {
        call_user_fs(
            sock.clone(),
            os_user.clone(),
            writable,
            UserFsOp::UploadChunk { path: dest.clone(), offset, data_b64: b64_encode(chunk) },
        ).await?;
        offset = offset.saturating_add(chunk.len() as u64);
    }
    Ok(())
}

#[derive(Deserialize)]
struct UploadQuery {
    dir: String,
    name: String,
}

async fn upload_file(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    if let Err(m) = validate_single_name(&q.name) {
        return err(StatusCode::BAD_REQUEST, m);
    }
    let dir = match resolve_inside_root(&state.config.file_root, Some(&q.dir)) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                if let Ok(clean_dir) = validate_abs_inside_root(&state.config.file_root, &q.dir) {
                    let dest = format!("{}/{}", clean_dir.trim_end_matches('/'), q.name);
                    return match upload_via_user_fs(state.config.helper_socket.clone(), os_user.clone(), writable, dest.clone(), &body).await {
                        Ok(()) => {
                            state.record_audit(&actor, "files.upload", format!("{dest} ({} B, as {os_user})", body.len()));
                            Json(serde_json::json!({ "ok": true, "path": dest })).into_response()
                        }
                        Err(he) => err(StatusCode::FORBIDDEN, he),
                    };
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    let dest = dir.join(&q.name);
    let dest_w = dest.clone();
    let body_c = body.clone();
    let len = body.len();
    let wres = tokio::task::spawn_blocking(move || write_no_follow(&dest_w, &body)).await;
    match wres {
        Ok(Ok(())) => {
            state.record_audit(
                &actor,
                "files.upload",
                format!("{} ({} B)", display_path(&dest), len),
            );
            Json(serde_json::json!({ "ok": true, "path": display_path(&dest) })).into_response()
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                let dest_s = display_path(&dest);
                return match upload_via_user_fs(state.config.helper_socket.clone(), os_user.clone(), writable, dest_s.clone(), &body_c).await {
                    Ok(()) => {
                        state.record_audit(&actor, "files.upload", format!("{dest_s} ({len} B, as {os_user})"));
                        Json(serde_json::json!({ "ok": true, "path": dest_s })).into_response()
                    }
                    Err(he) => err(StatusCode::FORBIDDEN, he),
                };
            }
            let _ = body_c;
            err(StatusCode::FORBIDDEN, format!("upload failed: {e}"))
        }
        Ok(Err(e)) => err(StatusCode::FORBIDDEN, format!("upload failed: {e}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("upload task failed: {e}")),
    }
}

#[cfg(all(unix, feature = "mod-auth"))]
async fn stream_download_via_user_fs(
    sock: String,
    os_user: String,
    writable: bool,
    path: String,
) -> Response {
    let first = match call_user_fs(
        sock.clone(),
        os_user.clone(),
        writable,
        UserFsOp::ReadChunk {
            path: path.clone(),
            offset: 0,
            len: USER_FS_CHUNK_BYTES as u32,
        },
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return err(StatusCode::FORBIDDEN, e),
    };
    let total_size = first["total_size"].as_u64().unwrap_or(0);
    let first_bytes = match b64_decode(first["data_b64"].as_str().unwrap_or("")) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let first_eof = first["eof"].as_bool().unwrap_or(true) || first_bytes.is_empty();
    let next_off = first_bytes.len() as u64;

    let fname = Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().replace('"', "_"))
        .unwrap_or_else(|| "download".into());
    let disp = format!("attachment; filename=\"{fname}\"");

    #[cfg(feature = "mod-vitals")]
    {
        let state_tuple = (sock, os_user, writable, path, Some(first_bytes), next_off, first_eof);
        let stream = futures_util::stream::unfold(state_tuple, |(sk, u, w, p, pending, off, done)| async move {
            if let Some(buf) = pending {
                return Some((Ok::<_, std::io::Error>(Bytes::from(buf)), (sk, u, w, p, None, off, done)));
            }
            if done {
                return None;
            }
            match call_user_fs(
                sk.clone(),
                u.clone(),
                w,
                UserFsOp::ReadChunk {
                    path: p.clone(),
                    offset: off,
                    len: USER_FS_CHUNK_BYTES as u32,
                },
            )
            .await
            {
                Ok(v) => {
                    let b = b64_decode(v["data_b64"].as_str().unwrap_or("")).unwrap_or_default();
                    let eof = v["eof"].as_bool().unwrap_or(true) || b.is_empty();
                    let n_off = off.saturating_add(b.len() as u64);
                    Some((Ok::<_, std::io::Error>(Bytes::from(b)), (sk, u, w, p, None, n_off, eof)))
                }
                Err(e) => Some((Err(std::io::Error::other(e)), (sk, u, w, p, None, off, true))),
            }
        });
        let mut resp = (StatusCode::OK, axum::body::Body::from_stream(stream)).into_response();
        resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
        if let Ok(hv) = HeaderValue::from_str(&disp) {
            resp.headers_mut().insert(header::CONTENT_DISPOSITION, hv);
        }
        if let Ok(cl) = HeaderValue::from_str(&total_size.to_string()) {
            resp.headers_mut().insert(header::CONTENT_LENGTH, cl);
        }
        resp
    }
    #[cfg(not(feature = "mod-vitals"))]
    {
        let _ = (sock, os_user, writable, path, total_size, first_eof, next_off, disp, first_bytes);
        err(StatusCode::NOT_IMPLEMENTED, "streaming downloads require mod-vitals feature")
    }
}

#[cfg_attr(not(unix), allow(unused_variables))]
async fn download_file(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<PathQuery>,
) -> Response {
    let raw_req = q.path.clone().unwrap_or_default();
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if let Ok(clean) = validate_abs_inside_root(&state.config.file_root, &raw_req) {
                    return stream_download_via_user_fs(state.config.helper_socket.clone(), os_user, writable, clean).await;
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    let Ok(meta) = tokio::fs::metadata(&target).await else {
        return err(StatusCode::NOT_FOUND, "file not found");
    };
    if !meta.is_file() {
        return err(StatusCode::NOT_FOUND, "file not found");
    }
    // Stream in 64 KiB chunks when futures-util is available (prevents OOM on large downloads).
    let file = match tokio::fs::File::open(&target).await {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                return stream_download_via_user_fs(state.config.helper_socket.clone(), os_user, writable, display_path(&target)).await;
            }
            let _ = raw_req;
            return err(StatusCode::FORBIDDEN, "permission denied (link an OS user in Security -> Users)");
        }
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "cannot open file"),
    };
    let fname = target
        .file_name()
        .map(|n| n.to_string_lossy().replace('"', "_"))
        .unwrap_or_else(|| "download".into());
    let disp = format!("attachment; filename=\"{fname}\"");

    #[cfg(feature = "mod-vitals")]
    {
        use tokio::io::AsyncReadExt;
        let stream = futures_util::stream::unfold(file, |mut f| async move {
            let mut buf = vec![0u8; 64 * 1024];
            match f.read(&mut buf).await {
                Ok(0) | Err(_) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok::<_, std::io::Error>(Bytes::from(buf)), f))
                }
            }
        });
        let mut resp = (StatusCode::OK, axum::body::Body::from_stream(stream)).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        if let Ok(hv) = HeaderValue::from_str(&disp) {
            resp.headers_mut().insert(header::CONTENT_DISPOSITION, hv);
        }
        if let Ok(cl) = HeaderValue::from_str(&meta.len().to_string()) {
            resp.headers_mut().insert(header::CONTENT_LENGTH, cl);
        }
        return resp;
    }
    #[cfg(not(feature = "mod-vitals"))]
    {
        drop(file);
        if meta.len() > 16 * 1024 * 1024 {
            return err(StatusCode::PAYLOAD_TOO_LARGE, "file exceeds 16 MiB limit");
        }
        match tokio::fs::read(&target).await {
            Ok(bytes) => {
                let mut resp = (StatusCode::OK, bytes).into_response();
                resp.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                );
                if let Ok(hv) = HeaderValue::from_str(&disp) {
                    resp.headers_mut().insert(header::CONTENT_DISPOSITION, hv);
                }
                resp
            }
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("download failed: {e}")),
        }
    }
}

fn simple_line_diff(old_text: &str, new_text: &str) -> Vec<serde_json::Value> {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let mut out = Vec::new();
    let max_len = old_lines.len().max(new_lines.len()).min(400);
    for i in 0..max_len {
        match (old_lines.get(i), new_lines.get(i)) {
            (Some(o), Some(n)) if o == n => out.push(serde_json::json!({ "op": "eq", "line": i + 1, "text": o })),
            (o, n) => {
                if let Some(ov) = o {
                    out.push(serde_json::json!({ "op": "del", "line": i + 1, "text": ov }));
                }
                if let Some(nv) = n {
                    out.push(serde_json::json!({ "op": "add", "line": i + 1, "text": nv }));
                }
            }
        }
    }
    out
}

#[cfg_attr(not(unix), allow(unused_variables))]
async fn diff_backup(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Query(q): Query<PathQuery>,
) -> Response {
    let raw_req = q.path.clone().unwrap_or_default();
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if let Ok(clean) = validate_abs_inside_root(&state.config.file_root, &raw_req) {
                    return match call_user_fs(state.config.helper_socket.clone(), os_user, writable, UserFsOp::DiffBackup { path: clean }).await {
                        Ok(val) => Json(val).into_response(),
                        Err(e) => err(StatusCode::NOT_FOUND, e),
                    };
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    if !target.is_file() {
        return err(StatusCode::NOT_FOUND, "file not found");
    }
    let bak = target.with_file_name(format!(
        "{}.bak",
        target.file_name().unwrap_or_default().to_string_lossy()
    ));
    let bak_ok = std::fs::symlink_metadata(&bak)
        .map(|m| m.is_file() && !m.file_type().is_symlink())
        .unwrap_or(false);
    if !bak_ok {
        return err(StatusCode::NOT_FOUND, "no .bak snapshot found for this file");
    }
    let (Ok(cur), Ok(old)) = (tokio::fs::read_to_string(&target).await, tokio::fs::read_to_string(&bak).await) else {
        #[cfg(all(unix, feature = "mod-auth"))]
        if let Some((os_user, writable)) = linked_user_fs(&session) {
            return match call_user_fs(state.config.helper_socket.clone(), os_user, writable, UserFsOp::DiffBackup { path: display_path(&target) }).await {
                Ok(val) => Json(val).into_response(),
                Err(e) => err(StatusCode::BAD_REQUEST, e),
            };
        }
        let _ = raw_req;
        return err(StatusCode::BAD_REQUEST, "file or backup is not valid UTF-8 text");
    };
    let diff = simple_line_diff(&old, &cur);
    let changed = diff.iter().filter(|r| r["op"] != "eq").count();
    Json(serde_json::json!({
        "path": display_path(&target),
        "backup": display_path(&bak),
        "changed_lines": changed,
        "lines": diff,
    }))
    .into_response()
}

async fn restore_backup(
    State(state): State<AppState>,
    #[cfg(feature = "mod-auth")] Extension(session): Extension<Session>,
    Json(body): Json<PathQuery>,
) -> Response {
    #[cfg(feature = "mod-auth")]
    if let Err(r) = require_min_role(&session, Role::Operator) {
        return r;
    }
    #[cfg(feature = "mod-auth")]
    let actor = session.username.clone();
    #[cfg(not(feature = "mod-auth"))]
    let actor = "local".to_string();

    let raw_req = body.path.clone().unwrap_or_default();
    let target = match resolve_inside_root(&state.config.file_root, body.path.as_deref()) {
        Ok(p) => p,
        Err(m) => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                if let Ok(clean) = validate_abs_inside_root(&state.config.file_root, &raw_req) {
                    return match call_user_fs(state.config.helper_socket.clone(), os_user.clone(), writable, UserFsOp::RestoreBackup { path: clean.clone() }).await {
                        Ok(val) => {
                            state.record_audit(&actor, "files.restore", format!("Restored {clean} from .bak (as {os_user})"));
                            Json(val).into_response()
                        }
                        Err(e) => err(StatusCode::FORBIDDEN, e),
                    };
                }
            }
            return err(StatusCode::FORBIDDEN, m);
        }
    };
    let bak = target.with_file_name(format!(
        "{}.bak",
        target.file_name().unwrap_or_default().to_string_lossy()
    ));
    let bak_ok = std::fs::symlink_metadata(&bak)
        .map(|m| m.is_file() && !m.file_type().is_symlink())
        .unwrap_or(false);
    if !bak_ok {
        return err(StatusCode::NOT_FOUND, "no .bak snapshot found for this file");
    }
    let bak_bytes = match tokio::fs::read(&bak).await {
        Ok(b) => b,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, format!("read backup failed: {e}")),
    };
    let target_w = target.clone();
    match tokio::task::spawn_blocking(move || write_no_follow(&target_w, &bak_bytes)).await {
        Ok(Ok(())) => {
            state.record_audit(&actor, "files.restore", format!("Restored {} from .bak", display_path(&target)));
            Json(serde_json::json!({ "ok": true, "path": display_path(&target) })).into_response()
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(all(unix, feature = "mod-auth"))]
            if let Some((os_user, writable)) = linked_user_fs(&session) {
                if !writable {
                    return err(StatusCode::FORBIDDEN, format!("file access for linked user '{os_user}' is read-only"));
                }
                let clean = display_path(&target);
                return match call_user_fs(state.config.helper_socket.clone(), os_user.clone(), writable, UserFsOp::RestoreBackup { path: clean.clone() }).await {
                    Ok(val) => {
                        state.record_audit(&actor, "files.restore", format!("Restored {clean} from .bak (as {os_user})"));
                        Json(val).into_response()
                    }
                    Err(he) => err(StatusCode::FORBIDDEN, he),
                };
            }
            let _ = raw_req;
            err(StatusCode::FORBIDDEN, format!("restore failed: {e}"))
        }
        Ok(Err(e)) => err(StatusCode::FORBIDDEN, format!("restore failed: {e}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("restore task error: {e}")),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/files/list", get(list_dir))
        .route("/files/read", get(read_file))
        .route("/files/write", post(write_file))
        .route("/files/diff", get(diff_backup))
        .route("/files/restore", post(restore_backup))
        .route("/files/mkdir", post(mkdir))
        .route("/files/delete", delete(delete_entry))
        .route("/files/download", get(download_file))
        .route(
            "/files/upload",
            post(upload_file).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
        )
}
