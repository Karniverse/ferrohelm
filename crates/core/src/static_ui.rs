//! Embedded static Svelte 5 UI shell with strict security headers and SPA fallback.

#[cfg(feature = "embed-ui")]
use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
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

pub fn apply_security_headers_with_tls(resp: &mut Response, tls_active: bool) {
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
        header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=()"),
    );
    h.insert(
        header::HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    let csp = if tls_active {
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' wss:; object-src 'none'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
    } else {
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws: wss:; object-src 'none'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
    };
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(csp),
    );
    if tls_active {
        h.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
}

#[cfg(feature = "embed-ui")]
pub async fn serve(uri: Uri, req_headers: HeaderMap) -> Response {
    let raw = uri.path().trim_start_matches('/');
    let req_path = if raw.is_empty() { "index.html" } else { raw };

    if req_path.starts_with("api/") {
        return (StatusCode::NOT_FOUND, "API route not found").into_response();
    }

    let (served_path, asset, is_gz) = match Assets::get(req_path) {
        Some(file) => (req_path, file, false),
        None => {
            let gz_key = format!("{req_path}.gz");
            if let Some(gz_file) = Assets::get(&gz_key) {
                (req_path, gz_file, true)
            } else if req_path.contains('.') {
                return (StatusCode::NOT_FOUND, "Not found").into_response();
            } else if let Some(index) = Assets::get("index.html") {
                ("index.html", index, false)
            } else if let Some(index_gz) = Assets::get("index.html.gz") {
                ("index.html", index_gz, true)
            } else {
                return (StatusCode::NOT_FOUND, "UI bundle missing").into_response();
            }
        }
    };

    let sha = asset.metadata.sha256_hash();
    let cache = if served_path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };

    let accepts_gz = req_headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            s.split(',').any(|part| {
                let mut segs = part.split(';');
                let enc = segs.next().unwrap_or("").trim();
                if !enc.eq_ignore_ascii_case("gzip") {
                    return false;
                }
                !segs.any(|p| {
                    let t = p.trim().to_ascii_lowercase().replace(' ', "");
                    matches!(t.as_str(), "q=0" | "q=0.0" | "q=0.00" | "q=0.000")
                })
            })
        })
        .unwrap_or(false);

    let etag_suffix = if is_gz && accepts_gz { "-gz" } else { "" };
    let etag = format!(
        "\"{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{etag_suffix}\"",
        sha[0], sha[1], sha[2], sha[3], sha[4], sha[5], sha[6], sha[7]
    );
    if req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim() == etag)
        .unwrap_or(false)
    {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(ev) = HeaderValue::from_str(&etag) {
            resp.headers_mut().insert(header::ETAG, ev);
        }
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        if is_gz {
            resp.headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        return resp;
    }

    let (body, send_gz) = if is_gz && !accepts_gz {
        #[cfg(feature = "mod-market")]
        {
            match ferrohelm_sdk::verify::gunzip_bytes(&asset.data) {
                Some(raw) => (Bytes::from(raw), false),
                None => (
                    match asset.data {
                        std::borrow::Cow::Borrowed(slice) => Bytes::from_static(slice),
                        std::borrow::Cow::Owned(vec) => Bytes::from(vec),
                    },
                    true,
                ),
            }
        }
        #[cfg(not(feature = "mod-market"))]
        {
            (
                match asset.data {
                    std::borrow::Cow::Borrowed(slice) => Bytes::from_static(slice),
                    std::borrow::Cow::Owned(vec) => Bytes::from(vec),
                },
                true,
            )
        }
    } else {
        (
            match asset.data {
                std::borrow::Cow::Borrowed(slice) => Bytes::from_static(slice),
                std::borrow::Cow::Owned(vec) => Bytes::from(vec),
            },
            is_gz,
        )
    };

    let mut resp = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime_for(served_path))),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        ],
        body,
    )
        .into_response();
    if send_gz {
        resp.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    if is_gz {
        resp.headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if let Ok(ev) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, ev);
    }
    resp
}

#[cfg(not(feature = "embed-ui"))]
pub async fn serve(_uri: Uri, _req_headers: HeaderMap) -> Response {
    (
        StatusCode::OK,
        "FerroHelm core running without embedded UI (build with --features embed-ui).",
    )
        .into_response()
}
