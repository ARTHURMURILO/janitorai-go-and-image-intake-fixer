//! Public HTTP surface: meta routes, capabilities, route preview, userscript,
//! image store, owner-only debug diagnostics and the catch-all proxy.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Extension, FromRequest, Multipart, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Map, Value};
use tracing::warn;
use zen_core::config::VERSION;
use zen_core::diagnostics::redact_text;
use zen_core::headers::{cors_headers, cors_headers_no_max_age};
use zen_core::net::constant_time_eq;
use zen_core::preview::{preview_input_from_payload, preview_route};
use zen_core::proxy::{IncomingProxyRequest, ProxyBody, ProxyResponse};

use crate::assets;
use crate::state::{userscript_bytes, AppState, PeerAddr};

// ---------------------------------------------------------------------------
// Response helpers
// ---------------------------------------------------------------------------

pub fn response_with(status: StatusCode, body: Body, headers: HeaderMap) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

fn copy_headers(dest: &mut HeaderMap, src: HeaderMap) {
    for (name, value) in src.into_iter() {
        if let Some(name) = name {
            dest.insert(name, value);
        }
    }
}

pub fn json_response(status: StatusCode, value: &Value, cors: bool) -> Response {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if cors {
        copy_headers(&mut headers, cors_headers_no_max_age());
    }
    response_with(status, Body::from(body), headers)
}

fn json_error(status: StatusCode, message: &str, error_type: &str, cors: bool) -> Response {
    json_response(
        status,
        &json!({"error": {"message": message, "type": error_type}}),
        cors,
    )
}

fn not_found_debug() -> Response {
    json_error(
        StatusCode::NOT_FOUND,
        "Not found",
        "invalid_request_error",
        false,
    )
}

fn too_large(cors: bool) -> Response {
    json_error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "Request body too large",
        "invalid_request_error",
        cors,
    )
}

fn proxy_response_to_axum(proxy: ProxyResponse) -> Response {
    let body = match proxy.body {
        ProxyBody::Full(bytes) => Body::from(bytes),
        ProxyBody::Stream(stream) => Body::from_stream(stream),
    };
    response_with(proxy.status, body, proxy.headers)
}

fn peer_of(req: &Request) -> PeerAddr {
    req.extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|c| PeerAddr(c.0.ip()))
        .unwrap_or_default()
}

async fn preflight(req: Request) -> Response {
    let is_img = req.uri().path().starts_with("/img/");
    let mut headers = HeaderMap::new();
    if !is_img {
        copy_headers(&mut headers, cors_headers());
        if let Some(requested) = req.headers().get("access-control-request-headers").cloned() {
            headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, requested);
        }
    }
    response_with(StatusCode::NO_CONTENT, Body::empty(), headers)
}

/// Middleware that makes the socket peer available to every handler and keeps
/// `oneshot` tests working (loopback when no ConnectInfo is present).
pub async fn peer_middleware(mut req: Request, next: axum::middleware::Next) -> Response {
    let peer = peer_of(&req);
    req.extensions_mut().insert(peer);
    next.run(req).await
}

// ---------------------------------------------------------------------------
// Meta routes
// ---------------------------------------------------------------------------

/// Slot table for the in-editor route harness. Names, labels and path aliases
/// are already public via `/`'s `upstreams` map + `/route/preview` reasons;
/// base URLs and keys stay out of `/capabilities`.
fn capability_slots(cfg: &zen_core::config::Config) -> Value {
    Value::Array(
        cfg.upstreams
            .iter()
            .map(|slot| {
                json!({
                    "name": slot.name,
                    "label": slot.label,
                    "paths": slot.paths,
                    "model_prefixes": slot.model_prefixes,
                    "compat": slot.compat,
                })
            })
            .collect(),
    )
}

fn info_body(state: &AppState) -> Value {
    let mut upstreams = Map::new();
    for slot in &state.cfg.upstreams {
        upstreams.insert(slot.name.clone(), Value::String(slot.base.clone()));
    }
    json!({
        "status": "ok",
        "proxy": format!("janitorai-zen/{}", VERSION),
        "upstreams": upstreams,
        "usage": "Point JanitorAI base URL at /v1 (e.g. http://SERVER:8081/v1) and paste the provider's key — it is routed by key prefix and path slot.",
        "endpoints": ["/v1/models", "/v1/chat/completions", "/healthz", "/capabilities", "/route/preview"],
    })
}

async fn root(State(state): State<Arc<AppState>>) -> Response {
    json_response(StatusCode::OK, &info_body(&state), true)
}

async fn healthz() -> Response {
    json_response(StatusCode::OK, &json!({"ok": true, "v": VERSION}), true)
}

async fn base_info(State(state): State<Arc<AppState>>) -> Response {
    json_response(StatusCode::OK, &info_body(&state), true)
}

async fn capabilities(State(state): State<Arc<AppState>>) -> Response {
    let cfg = &state.cfg;
    json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "v": VERSION,
            "features": {
                "images": cfg.image_intake,
                "audio": cfg.media_audio,
                "files": cfg.media_files,
                "video": false,
                "model_routing": cfg.model_routing,
                "error_enrich": cfg.error_enrich,
                "diagnostics": true,
                "route_preview": true,
            },
            "slots": capability_slots(cfg),
            "limits": {
                "max_images": cfg.image_intake_max_images,
                "max_dim": cfg.image_intake_max_dim,
                "max_image_bytes": cfg.image_intake_max_bytes,
                "last_n": cfg.image_intake_last_n,
                "max_audio": cfg.media_max_audio,
                "max_files": cfg.media_max_files,
            },
            "store": {"open": state.auth.store_is_open()},
        }),
        true,
    )
}

async fn read_small_body(req: Request, limit: usize) -> Result<Vec<u8>, Response> {
    let (_, body) = req.into_parts();
    axum::body::to_bytes(body, limit)
        .await
        .map(|b| b.to_vec())
        .map_err(|_| too_large(true))
}

async fn route_preview(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let bytes = match read_small_body(req, 1 << 20).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let payload: Value = if bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}))
    };
    let input = preview_input_from_payload(&payload);
    json_response(StatusCode::OK, &preview_route(&state.cfg, &input), true)
}

async fn intake_user_js(State(state): State<Arc<AppState>>) -> Response {
    let Some(bytes) = userscript_bytes(&state) else {
        return json_error(
            StatusCode::NOT_FOUND,
            "Userscript file missing on server",
            "not_found",
            true,
        );
    };
    let mut headers = cors_headers_no_max_age();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"janitorai-image-intake.user.js\""),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate"),
    );
    response_with(StatusCode::OK, Body::from(bytes), headers)
}

async fn models_route(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
) -> Response {
    let incoming = IncomingProxyRequest {
        method: Method::GET,
        path: "/models".to_string(),
        query: None,
        headers,
        body: bytes::Bytes::new(),
        peer: peer.0,
    };
    proxy_response_to_axum(state.engine.handle(incoming).await)
}

// ---------------------------------------------------------------------------
// Image store routes
// ---------------------------------------------------------------------------

fn upload_token_matches(state: &AppState, headers: &HeaderMap) -> bool {
    if state.auth.store_is_open() {
        return true;
    }
    let provided = headers
        .get("x-upload-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    constant_time_eq(provided.as_bytes(), state.auth.upload_token().as_bytes())
}

fn upload_json_error(status: StatusCode, message: &str, error_type: &str) -> Response {
    json_error(status, message, error_type, false)
}

fn upload_success(state: &AppState, raw: &[u8], orig_name: &str) -> Response {
    match state.store.persist_bytes(orig_name, raw) {
        Ok(stored) => json_response(
            StatusCode::OK,
            &json!({
                "ok": true,
                "path": stored.path,
                "url": stored.url,
                "id": stored.name,
                "size": stored.size,
                "mime": stored.mime,
                "deduped": stored.deduped,
            }),
            false,
        ),
        Err(zen_core::store::StoreError::TooLarge(_)) => upload_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Image too large",
            "invalid_request_error",
        ),
        Err(e) => upload_json_error(
            StatusCode::BAD_REQUEST,
            &e.to_string(),
            "invalid_request_error",
        ),
    }
}

fn json_upload(state: &AppState, payload: &Value) -> Response {
    let b64 = payload
        .get("data")
        .and_then(|d| d.as_str())
        .unwrap_or("")
        .to_string();
    if b64.is_empty() {
        return upload_json_error(
            StatusCode::BAD_REQUEST,
            "No 'data' (base64) in JSON upload",
            "invalid_request_error",
        );
    }
    let max_bytes = state.cfg.image_intake_max_bytes;
    // Cap BEFORE decoding: base64 inflates 4/3 and decoding a huge string
    // first is exactly how a memory spike happens.
    if b64.len() > max_bytes * 4 / 3 + 4096 {
        return upload_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Image too large",
            "invalid_request_error",
        );
    }
    use base64::Engine;
    let raw = match base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) {
        Ok(raw) => raw,
        Err(e) => {
            return upload_json_error(
                StatusCode::BAD_REQUEST,
                &format!("Invalid base64 data: {}", e),
                "invalid_request_error",
            )
        }
    };
    if raw.is_empty() {
        // v3 intentional deviation: the old bridge stored 0-byte "images".
        return upload_json_error(
            StatusCode::BAD_REQUEST,
            "Decoded upload is empty",
            "invalid_request_error",
        );
    }
    let name = payload
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("image.png")
        .to_string();
    upload_success(state, &raw, &name)
}

async fn img_upload(State(state): State<Arc<AppState>>, req: Request) -> Response {
    if !upload_token_matches(&state, req.headers()) {
        warn!(
            "[imghost] upload rejected (bad/missing token) from {}",
            peer_of(&req).0
        );
        return upload_json_error(
            StatusCode::UNAUTHORIZED,
            "Invalid or missing X-Upload-Token",
            "auth_error",
        );
    }
    let limit = state.cfg.max_body_bytes();
    let max_bytes = state.cfg.image_intake_max_bytes;
    if let Some(len) = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
    {
        if len > limit {
            return too_large(false);
        }
    }
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if content_type.contains("application/json") {
        let body = match axum::body::to_bytes(req.into_body(), limit).await {
            Ok(body) => body,
            Err(_) => return too_large(false),
        };
        let payload: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
        return json_upload(&state, &payload);
    }

    // Multipart: prefer the `file` part, else the first file-ish part
    // (Python: files["file"] or the first file).
    let mut multipart = match Multipart::from_request(req, &state).await {
        Ok(multipart) => multipart,
        Err(_) => {
            return upload_json_error(
                StatusCode::BAD_REQUEST,
                "No file part in upload",
                "invalid_request_error",
            )
        }
    };
    let mut named: Option<(String, Vec<u8>)> = None;
    let mut first: Option<(String, Vec<u8>)> = None;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(e) => {
                return upload_json_error(
                    StatusCode::BAD_REQUEST,
                    &format!("Malformed multipart body: {}", e),
                    "invalid_request_error",
                )
            }
        };
        let field_name = field.name().map(|s| s.to_string());
        let file_name = field.file_name().map(|s| s.to_string());
        let data = match field.bytes().await {
            Ok(data) => data,
            Err(e) => {
                return upload_json_error(
                    StatusCode::BAD_REQUEST,
                    &format!("Could not read upload: {}", e),
                    "invalid_request_error",
                )
            }
        };
        if data.len() > max_bytes {
            return too_large(false);
        }
        if let Some(file_name) = file_name {
            let candidate = (file_name, data.to_vec());
            if field_name.as_deref() == Some("file") {
                named = Some(candidate);
                break;
            }
            if first.is_none() {
                first = Some(candidate);
            }
        }
    }
    let Some((orig_name, raw)) = named.or(first) else {
        return upload_json_error(
            StatusCode::BAD_REQUEST,
            "No file part in upload",
            "invalid_request_error",
        );
    };
    upload_success(&state, &raw, &orig_name)
}

async fn img_token(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
) -> Response {
    if state.auth.store_is_open() {
        return json_response(
            StatusCode::OK,
            &json!({"ok": true, "token": "", "auth": "disabled"}),
            false,
        );
    }
    let xff = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok());
    let has_xff = headers.contains_key("x-forwarded-for");
    if state.auth.client_is_bound(peer.0, xff, has_xff) {
        return json_response(
            StatusCode::OK,
            &json!({"ok": true, "token": state.auth.upload_token()}),
            false,
        );
    }
    let raw_auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !raw_auth.is_empty() && state.auth.has_known_owners() && state.auth.key_is_owner(raw_auth) {
        state.auth.remember_auth_ip(peer.0, xff, raw_auth);
        tracing::info!(
            "[imghost] token bootstrap by owner key from {} (no chat needed)",
            peer.0
        );
        return json_response(
            StatusCode::OK,
            &json!({"ok": true, "token": state.auth.upload_token()}),
            false,
        );
    }
    tracing::info!(
        "[imghost] token bootstrap refused for non-private client {} (xff={:?})",
        peer.0,
        xff
    );
    json_error(
        StatusCode::FORBIDDEN,
        "Not on the owner's network",
        "auth_error",
        false,
    )
}

async fn img_get(State(state): State<Arc<AppState>>, Path(name): Path<String>) -> Response {
    let Some(file) = state.store.read(&name) else {
        return json_error(
            StatusCode::NOT_FOUND,
            "Not found",
            "invalid_request_error",
            false,
        );
    };
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&file.mime) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response_with(StatusCode::OK, Body::from(file.bytes), headers)
}

// ---------------------------------------------------------------------------
// Owner-only debug routes
// ---------------------------------------------------------------------------

fn owner_ok(state: &AppState, headers: &HeaderMap, peer: PeerAddr) -> bool {
    let has_xff = headers.contains_key("x-forwarded-for");
    let debug_header = headers
        .get("x-zen-debug-token")
        .and_then(|v| v.to_str().ok());
    state.auth.debug_owner_ok(peer.0, has_xff, debug_header)
}

async fn debug_ping(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
) -> Response {
    if !owner_ok(&state, &headers, peer) {
        return not_found_debug();
    }
    json_response(
        StatusCode::OK,
        &json!({"ok": true, "v": VERSION, "uptime_s": state.diag.uptime_secs()}),
        false,
    )
}

async fn debug_last(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !owner_ok(&state, &headers, peer) {
        return not_found_debug();
    }
    let n = query
        .get("n")
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.clamp(1, 100))
        .unwrap_or(20);
    let errors_only = matches!(
        query.get("errors").map(|s| s.as_str()),
        Some("1" | "true" | "yes")
    );
    let mut entries = state.diag.last(usize::MAX, errors_only);
    let count = entries.len();
    if entries.len() > n {
        entries = entries.split_off(entries.len() - n);
    }
    json_response(
        StatusCode::OK,
        &json!({"ok": true, "count": count, "entries": entries}),
        false,
    )
}

async fn debug_request(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
    Path(req_id): Path<String>,
) -> Response {
    if !owner_ok(&state, &headers, peer) {
        return not_found_debug();
    }
    match state.diag.get(&req_id) {
        Some(entry) => json_response(StatusCode::OK, &json!({"ok": true, "entry": entry}), false),
        None => json_response(
            StatusCode::NOT_FOUND,
            &json!({"ok": false, "error": "unknown req_id"}),
            false,
        ),
    }
}

async fn debug_last401(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
) -> Response {
    if !owner_ok(&state, &headers, peer) {
        return not_found_debug();
    }
    let items = state.diag.last401();
    json_response(
        StatusCode::OK,
        &json!({"ok": true, "count": items.len(), "items": items}),
        false,
    )
}

async fn debug_config(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
) -> Response {
    if !owner_ok(&state, &headers, peer) {
        return not_found_debug();
    }
    json_response(StatusCode::OK, &crate::admin::config_json(&state), false)
}

async fn debug_route(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    headers: HeaderMap,
    req: Request,
) -> Response {
    if !owner_ok(&state, &headers, peer) {
        return not_found_debug();
    }
    let bytes = match read_small_body(req, 1 << 20).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let payload: Value = if bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}))
    };
    let input = preview_input_from_payload(&payload);
    json_response(StatusCode::OK, &preview_route(&state.cfg, &input), false)
}

// ---------------------------------------------------------------------------
// Catch-all proxy
// ---------------------------------------------------------------------------

async fn proxy_handler(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let limit = state.cfg.max_body_bytes();
    if let Some(len) = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
    {
        if len > limit {
            return too_large(true);
        }
    }
    let bytes = match axum::body::to_bytes(body, limit).await {
        Ok(bytes) => bytes,
        Err(_) => return too_large(true),
    };
    let incoming = IncomingProxyRequest {
        method: parts.method,
        path: parts.uri.path().to_string(),
        query: parts.uri.query().map(|q| q.to_string()),
        headers: parts.headers,
        body: bytes,
        peer: peer.0,
    };
    proxy_response_to_axum(state.engine.handle(incoming).await)
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

/// Build the public API router (JanitorAI talks to this one).
pub fn public_router(state: Arc<AppState>) -> Router {
    let router = Router::new()
        .route("/", get(root).options(preflight))
        .route("/healthz", get(healthz).options(preflight))
        .route("/v1", get(base_info).options(preflight))
        .route("/zen/v1", get(base_info).options(preflight))
        .route("/capabilities", get(capabilities).options(preflight))
        .route(
            "/route/preview",
            get(route_preview).post(route_preview).options(preflight),
        )
        .route("/models", get(models_route).options(preflight))
        .route("/intake.user.js", get(intake_user_js).options(preflight))
        .route("/img/token", get(img_token).options(preflight))
        .route("/img/upload", post(img_upload).options(preflight))
        .route("/img/{name}", get(img_get).options(preflight))
        .route("/debug/ping", get(debug_ping).options(preflight))
        .route("/debug/last", get(debug_last).options(preflight))
        .route(
            "/debug/requests/{req_id}",
            get(debug_request).options(preflight),
        )
        .route("/debug/last401", get(debug_last401).options(preflight))
        .route("/debug/config", get(debug_config).options(preflight))
        .route(
            "/debug/route",
            get(debug_route).post(debug_route).options(preflight),
        )
        .route(
            "/{*path}",
            get(proxy_handler)
                .post(proxy_handler)
                .put(proxy_handler)
                .delete(proxy_handler)
                .patch(proxy_handler)
                .options(preflight),
        )
        .fallback(fallback)
        .layer(axum::middleware::from_fn(peer_middleware));
    router.with_state(state)
}

async fn fallback(req: Request) -> Response {
    let _ = req;
    json_error(
        StatusCode::NOT_FOUND,
        "Not found",
        "invalid_request_error",
        true,
    )
}

/// Re-exported for integration tests / docs: redaction helper alias.
pub fn redacted(text: &str) -> String {
    redact_text(text, 4096)
}

/// Include the embedded asset module in this crate's public surface.
pub fn control_html() -> &'static str {
    assets::CONTROL_HTML
}
