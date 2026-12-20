//! Built-in safe file browser & editor rooted at `config.file_root` with `.bak` snapshots.

use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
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

async fn list_dir(State(state): State<AppState>, Query(q): Query<PathQuery>) -> Response {
    let root = state.config.file_root.clone();
    let dir = match resolve_inside_root(&root, q.path.as_deref()) {
        Ok(d) => d,
        Err(m) => return err(StatusCode::FORBIDDEN, m),
    };
    let canon_root = match std::fs::canonicalize(&root) {
        Ok(r) => r,
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "file root unavailable"),
    };

    let mut entries = Vec::new();
    let Ok(mut rd) = tokio::fs::read_dir(&dir).await else {
        return err(StatusCode::BAD_REQUEST, "cannot read directory");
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

    Json(serde_json::json!({
        "path": display_path(&dir),
        "parent": parent,
        "entries": entries,
    }))
    .into_response()
}

async fn read_file(State(state): State<AppState>, Query(q): Query<PathQuery>) -> Response {
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => return err(StatusCode::FORBIDDEN, m),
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
        Err(m) => return err(StatusCode::FORBIDDEN, m),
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
    let wres = tokio::task::spawn_blocking(move || write_no_follow(&target_w, content.as_bytes())).await;
    match wres {
        Ok(Ok(())) => {
            state.record_audit(&actor, "files.write", display_path(&target));
            Json(serde_json::json!({ "ok": true, "backup": backup_path })).into_response()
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
        Err(m) => return err(StatusCode::FORBIDDEN, m),
    };
    let dest = parent.join(&body.name);
    if let Err(e) = tokio::fs::create_dir(&dest).await {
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
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => return err(StatusCode::FORBIDDEN, m),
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
        Err(e) => err(StatusCode::BAD_REQUEST, format!("delete failed: {e}")),
    }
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
        Err(m) => return err(StatusCode::FORBIDDEN, m),
    };
    let dest = dir.join(&q.name);
    let dest_w = dest.clone();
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
        Ok(Err(e)) => err(StatusCode::FORBIDDEN, format!("upload failed: {e}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("upload task failed: {e}")),
    }
}

async fn download_file(State(state): State<AppState>, Query(q): Query<PathQuery>) -> Response {
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => return err(StatusCode::FORBIDDEN, m),
    };
    let Ok(meta) = tokio::fs::metadata(&target).await else {
        return err(StatusCode::NOT_FOUND, "file not found");
    };
    if !meta.is_file() {
        return err(StatusCode::NOT_FOUND, "file not found");
    }
    // Stream in 64 KiB chunks when futures-util is available (prevents OOM on large downloads).
    let Ok(file) = tokio::fs::File::open(&target).await else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "cannot open file");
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

async fn diff_backup(State(state): State<AppState>, Query(q): Query<PathQuery>) -> Response {
    let target = match resolve_inside_root(&state.config.file_root, q.path.as_deref()) {
        Ok(p) => p,
        Err(m) => return err(StatusCode::FORBIDDEN, m),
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

    let target = match resolve_inside_root(&state.config.file_root, body.path.as_deref()) {
        Ok(p) => p,
        Err(m) => return err(StatusCode::FORBIDDEN, m),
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
