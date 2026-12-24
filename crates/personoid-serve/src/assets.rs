//! Embedded web console. The `demo/web/` folder is plain HTML, CSS and ES
//! modules with no build step; it is compiled into the binary.

use axum::body::Body;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../demo/web"]
struct WebAssets;

/// Serve a file from `demo/web/`, falling back to `index.html` for app routes.
pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(response) = serve(path) {
        return response;
    }
    // Asset-looking paths 404; extension-less paths are SPA routes.
    if path.contains('.') {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    serve("index.html").unwrap_or_else(|| (StatusCode::NOT_FOUND, "not found").into_response())
}

fn serve(path: &str) -> Option<Response> {
    let file = WebAssets::get(path)?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(file.data.into_owned()))
        .ok()
}
