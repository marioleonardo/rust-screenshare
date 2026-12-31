use axum::http::{header, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

static FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/files.rs"));

const MISSING: &str = "<!doctype html><meta charset=utf-8><title>Relay</title>\
<p>Il relay funziona, ma la pagina web non è inclusa: esegui <code>scripts/web.sh</code> e ricompila.";

/// Nella pagina girano solo i nostri file: un testo o un nome non può diventare codice.
const RULES: &str = "script-src 'self' 'wasm-unsafe-eval'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

pub async fn file(uri: Uri) -> Response {
    let path = match uri.path().trim_start_matches('/') {
        "" => "index.html",
        p => p,
    };
    let Some((name, data)) = FILES.iter().find(|(n, _)| *n == path) else {
        return if path == "index.html" {
            Html(MISSING).into_response()
        } else {
            StatusCode::NOT_FOUND.into_response()
        };
    };
    let kind = match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("webmanifest") => "application/manifest+json",
        _ => "application/octet-stream",
    };
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "no-cache"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::CONTENT_SECURITY_POLICY, RULES),
    ];
    (headers, *data).into_response()
}
