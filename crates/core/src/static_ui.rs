//! Embedded static Svelte 5 UI shell with strict security headers and SPA fallback.

use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

#[cfg(feature = "embed-ui")]
#[derive(rust_embed::Embed)]
#[folder = "../../ui/dist"]
struct Assets;

#[cfg(feature = "embed-ui")]
fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "woff2" => "font/woff2",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

pub fn apply_security_headers(resp: &mut Response) {
    let h = resp.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws: wss:; frame-ancestors 'none'; base-uri 'self'",
        ),
    );
}

#[cfg(feature = "embed-ui")]
pub async fn serve(uri: Uri) -> Response {
    let raw = uri.path().trim_start_matches('/');
    let req_path = if raw.is_empty() { "index.html" } else { raw };

    if req_path.starts_with("api/") {
        return (StatusCode::NOT_FOUND, "API route not found").into_response();
    }

    let (served_path, asset) = match Assets::get(req_path) {
        Some(file) => (req_path, file),
        None => {
            if req_path.contains('.') {
                return (StatusCode::NOT_FOUND, "Not found").into_response();
            }
            match Assets::get("index.html") {
                Some(index) => ("index.html", index),
                None => return (StatusCode::NOT_FOUND, "UI bundle missing").into_response(),
            }
        }
    };

    let cache = if served_path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };

    let mut resp = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime_for(served_path))),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        ],
        asset.data.into_owned(),
    )
        .into_response();
    apply_security_headers(&mut resp);
    resp
}

#[cfg(not(feature = "embed-ui"))]
pub async fn serve(_uri: Uri) -> Response {
    let mut resp = (
        StatusCode::OK,
        "FerroHelm core running without embedded UI (build with --features embed-ui).",
    )
        .into_response();
    apply_security_headers(&mut resp);
    resp
}
