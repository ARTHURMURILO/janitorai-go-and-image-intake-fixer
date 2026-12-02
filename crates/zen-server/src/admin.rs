//! Loopback-only admin/control plane: embedded vanilla HTML/CSS/JS panel plus
//! a read-only JSON API (`/api/state`, `/api/requests`, `/api/config`,
//! `/api/doctor`, `/api/store`).
//!
//! Sync model: no CORS, same-origin only, `X-Frame-Options: DENY`, optional
//! `ZEN_ADMIN_TOKEN`. The only mutation endpoint (`POST /api/doctor`) requires
//! a custom header a cross-origin page cannot send without a preflight, and
//! preflights are never granted here (CSRF-safe by construction).

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{Redirect, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Map, Value};
use zen_core::diagnostics::iso8601;
use zen_core::doctor;
use zen_core::net::constant_time_eq;
use zen_core::store::safe_image_name;

use crate::assets;
use crate::handlers::{peer_middleware, response_with};
use crate::state::{AppState, PeerAddr};

fn admin_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers
}

fn admin_static(content_type: &'static str, body: &'static str) -> Response {
    let mut headers = admin_headers();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if content_type != "text/html; charset=utf-8" {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    }
    response_with(StatusCode::OK, Body::from(body), headers)
}

fn admin_json(status: StatusCode, value: &Value) -> Response {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut headers = admin_headers();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response_with(status, Body::from(body), headers)
}

fn forbidden() -> Response {
    admin_json(
        StatusCode::FORBIDDEN,
        &json!({"ok": false, "error": "admin token required or non-loopback peer"}),
    )
}

fn token_from_request(headers: &HeaderMap, query: &HashMap<String, String>) -> String {
    headers
        .get("x-zen-admin-token")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string())
        .or_else(|| query.get("token").cloned())
        .unwrap_or_default()
}

fn admin_authorized(state: &AppState, peer: PeerAddr, _headers: &HeaderMap, token: &str) -> bool {
    if !state.cfg.admin_token.is_empty() {
        return constant_time_eq(token.as_bytes(), state.cfg.admin_token.as_bytes());
    }
    // No token configured: loopback only (the listener binds 127.0.0.1 by
    // default; this also protects an explicitly widened ADMIN_BIND).
    peer.0.is_loopback()
}

async fn admin_middleware(
    State(state): State<Arc<AppState>>,
    Extension(peer): Extension<PeerAddr>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    if path == "/control" || path == "/" || path.starts_with("/control/") {
        let mut response = next.run(req).await;
        for (name, value) in admin_headers().into_iter() {
            if let Some(name) = name {
                response.headers_mut().entry(name).or_insert(value);
            }
        }
        return response;
    }
    let query: HashMap<String, String> = req
        .uri()
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();
    let token = token_from_request(req.headers(), &query);
    if !admin_authorized(&state, peer, req.headers(), &token) {
        return forbidden();
    }
    let mut response = next.run(req).await;
    for (name, value) in admin_headers().into_iter() {
        if let Some(name) = name {
            response.headers_mut().entry(name).or_insert(value);
        }
    }
    response
}

// ---------------------------------------------------------------------------
// JSON builders shared with `/debug/config`
// ---------------------------------------------------------------------------

fn slots_json(state: &AppState) -> Value {
    let recent = state.diag.last(200, false);
    let mut slots = Vec::new();
    for slot in &state.cfg.upstreams {
        let last = recent
            .iter()
            .rev()
            .find(|entry| entry.slot.as_deref() == Some(slot.name.as_str()))
            .map(|entry| {
                json!({
                    "req_id": entry.req_id,
                    "ts": entry.ts,
                    "status": entry.upstream_status,
                    "model": entry.model,
                    "route_reason": entry.route_reason,
                })
            });
        slots.push(json!({
            "slot": slot.name,
            "base": slot.base,
            "label": slot.label,
            "paths": slot.paths,
            "key_prefix": slot.key_prefix,
            "model_prefixes": slot.model_prefixes,
            "session_header": slot.session_header,
            "compat": slot.compat,
            "last": last,
        }));
    }
    Value::Array(slots)
}

fn flags_json(state: &AppState) -> Value {
    let cfg = &state.cfg;
    json!({
        "MODEL_ROUTING": cfg.model_routing,
        "ERROR_ENRICH": cfg.error_enrich,
        "DEBUG_TOKEN_set": !cfg.debug_token.is_empty(),
        "DEBUG_RING": cfg.debug_ring,
        "IMAGE_INTAKE": cfg.image_intake,
        "IMAGE_INTAKE_MAX_IMAGES": cfg.image_intake_max_images,
        "IMAGE_INTAKE_MAX_DIM": cfg.image_intake_max_dim,
        "IMAGE_INTAKE_LAST_N": cfg.image_intake_last_n,
        "IMAGE_INTAKE_CACHE": cfg.image_intake_cache,
    })
}

fn upstreams_map(state: &AppState) -> Value {
    let mut upstreams = Map::new();
    for slot in &state.cfg.upstreams {
        upstreams.insert(
            slot.name.clone(),
            json!({
                "base": slot.base,
                "label": slot.label,
                "paths": slot.paths,
                "key_prefix": slot.key_prefix,
                "model_prefixes": slot.model_prefixes,
                "session_header": slot.session_header,
            }),
        );
    }
    Value::Object(upstreams)
}

/// `/debug/config` body (shared with the admin Config panel).
pub fn config_json(state: &AppState) -> Value {
    let cfg = &state.cfg;
    json!({
        "ok": true,
        "v": zen_core::VERSION,
        "pid": std::process::id(),
        "uptime_s": state.diag.uptime_secs(),
        "started_at": iso8601(state.started_at),
        "flags": flags_json(state),
        "upstreams": upstreams_map(state),
        "default_provider": cfg.default_provider,
        "store": {
            "dir": cfg.image_dir.display().to_string(),
            "public_host": cfg.image_public_host,
            "quota_bytes": cfg.image_dir_max_bytes,
            "config_dir": cfg.zen_config_dir.display().to_string(),
        },
        "image": {
            "intake": cfg.image_intake,
            "max_images": cfg.image_intake_max_images,
            "max_dim": cfg.image_intake_max_dim,
            "max_bytes": cfg.image_intake_max_bytes,
            "cache_size": cfg.image_intake_cache,
            "hosts": cfg.image_intake_hosts,
        },
        "auth": state.auth.snapshot(),
        "admin": {
            "bind": cfg.admin_bind,
            "port": cfg.admin_port,
            "token_set": !cfg.admin_token.is_empty(),
        },
        "warnings": state.warnings,
    })
}

fn store_recent_images(state: &AppState) -> Vec<Value> {
    let mut images: Vec<(std::time::SystemTime, Value)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(&state.cfg.image_dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !safe_image_name(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        images.push((
            meta.modified().unwrap_or(std::time::UNIX_EPOCH),
            json!({
                "name": name,
                "path": format!("/img/{}", name),
                "size": meta.len(),
                "mtime": iso8601(meta.modified().unwrap_or(std::time::UNIX_EPOCH)),
            }),
        ));
    }
    images.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    images
        .into_iter()
        .take(50)
        .map(|(_, value)| value)
        .collect()
}

fn state_json(state: &AppState) -> Value {
    let (requests, errors) = state.diag.counts();
    let stats = state.store.stats();
    let recent = state.diag.last(1, false);
    let last = recent.first().map(|entry| {
        json!({
            "req_id": entry.req_id,
            "ts": entry.ts,
            "path": entry.path,
            "slot": entry.slot,
            "status": entry.upstream_status,
        })
    });
    json!({
        "ok": true,
        "v": zen_core::VERSION,
        "protocol": zen_core::PROTOCOL,
        "uptime_s": state.diag.uptime_secs(),
        "started_at": iso8601(state.started_at),
        "flags": flags_json(state),
        "warnings": state.warnings,
        "slots": slots_json(state),
        "store": {
            "dir": stats.dir,
            "files": stats.files,
            "images": stats.images,
            "bytes": stats.bytes,
            "quota_bytes": stats.quota_bytes,
            "public_host": state.cfg.image_public_host,
            "open": state.auth.store_is_open(),
            "dedupe": state.store.dedupe_stats(),
        },
        "requests": {
            "total": requests,
            "errors": errors,
            "ring_size": state.diag.ring_size(),
        },
        "auth": state.auth.snapshot(),
        "last": last,
        "admin": {
            "bind": state.cfg.admin_bind,
            "port": state.cfg.admin_port,
            "token_set": !state.cfg.admin_token.is_empty(),
        },
    })
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn control_html() -> Response {
    admin_static("text/html; charset=utf-8", assets::CONTROL_HTML)
}

async fn control_css() -> Response {
    admin_static("text/css; charset=utf-8", assets::CONTROL_CSS)
}

async fn control_js() -> Response {
    admin_static("text/javascript; charset=utf-8", assets::CONTROL_JS)
}

async fn api_state(State(state): State<Arc<AppState>>) -> Response {
    admin_json(StatusCode::OK, &state_json(&state))
}

async fn api_config(State(state): State<Arc<AppState>>) -> Response {
    admin_json(StatusCode::OK, &config_json(&state))
}

async fn api_requests(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let n = query
        .get("n")
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.clamp(1, 200))
        .unwrap_or(50);
    let errors_only = matches!(
        query.get("errors").map(|s| s.as_str()),
        Some("1" | "true" | "yes")
    );
    let mut entries = state.diag.last(usize::MAX, errors_only);
    let count = entries.len();
    if entries.len() > n {
        entries = entries.split_off(entries.len() - n);
    }
    admin_json(
        StatusCode::OK,
        &json!({"ok": true, "count": count, "entries": entries}),
    )
}

async fn api_request(State(state): State<Arc<AppState>>, Path(req_id): Path<String>) -> Response {
    match state.diag.get(&req_id) {
        Some(entry) => admin_json(StatusCode::OK, &json!({"ok": true, "entry": entry})),
        None => admin_json(
            StatusCode::NOT_FOUND,
            &json!({"ok": false, "error": "unknown req_id"}),
        ),
    }
}

async fn api_store(State(state): State<Arc<AppState>>) -> Response {
    let stats = state.store.stats();
    let dedupe = state.store.dedupe_stats();
    admin_json(
        StatusCode::OK,
        &json!({
            "ok": true,
            "dir": stats.dir,
            "files": stats.files,
            "images": stats.images,
            "bytes": stats.bytes,
            "quota_bytes": stats.quota_bytes,
            "public_host": state.cfg.image_public_host,
            "dedupe": dedupe,
            "recent": store_recent_images(&state),
        }),
    )
}

/// Placeholder for the future capture vault (probe uploads are owner-only and
/// intentionally not implemented in v3.0).
async fn api_captures() -> Response {
    admin_json(
        StatusCode::OK,
        &json!({"ok": true, "captures": [], "note": "capture vault not implemented in v3.0"}),
    )
}

fn run_doctor_json(state: &AppState) -> Value {
    let checks = doctor::local_checks(&state.cfg);
    let passed = checks.iter().filter(|c| c.ok).count();
    let failed = checks.len() - passed;
    let preview = zen_core::preview::preview_route(
        &state.cfg,
        &zen_core::preview::preview_input_from_payload(&json!({
            "path": "/v1/chat/completions",
            "model": "doctor",
            "authorization": "Bearer doctor-key",
        })),
    );
    let value = json!({
        "ok": failed == 0,
        "v": zen_core::VERSION,
        "ran_at": iso8601(std::time::SystemTime::now()),
        "checks": checks,
        "summary": {"total": passed + failed, "passed": passed, "failed": failed},
        "route_preview": preview,
        "note": "local checks only (config/store/transform/routing); provider probes run from `zen doctor --key`",
    });
    *state.doctor_cache.lock() = Some(value.clone());
    value
}

async fn api_doctor_get(State(state): State<Arc<AppState>>) -> Response {
    let cached = state.doctor_cache.lock().clone();
    admin_json(StatusCode::OK, &json!({"ok": true, "last": cached}))
}

async fn api_doctor_post(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    // CSRF defence: require a custom header a cross-origin page cannot send
    // without a preflight, and admin routes never grant preflights.
    if headers.get("x-zen-admin").and_then(|v| v.to_str().ok()) != Some("1") {
        return admin_json(
            StatusCode::BAD_REQUEST,
            &json!({"ok": false, "error": "missing X-Zen-Admin: 1 header (CSRF guard)"}),
        );
    }
    let value = run_doctor_json(&state);
    admin_json(StatusCode::OK, &value)
}

async fn api_stats(State(state): State<Arc<AppState>>) -> Response {
    let (requests, errors) = state.diag.counts();
    let mut by_slot: Map<String, Value> = Map::new();
    for entry in state.diag.last(usize::MAX, false) {
        if let Some(slot) = entry.slot {
            let count = by_slot.get(&slot).and_then(|v| v.as_u64()).unwrap_or(0) + 1;
            by_slot.insert(slot, json!(count));
        }
    }
    admin_json(
        StatusCode::OK,
        &json!({
            "ok": true,
            "requests": {"total": requests, "errors": errors},
            "by_slot": by_slot,
            "uptime_s": state.diag.uptime_secs(),
        }),
    )
}

async fn root_redirect() -> Redirect {
    Redirect::temporary("/control")
}

/// Build the loopback admin router.
pub fn admin_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(root_redirect))
        .route("/control", get(control_html))
        .route("/control/app.css", get(control_css))
        .route("/control/app.js", get(control_js))
        .route("/api/state", get(api_state))
        .route("/api/config", get(api_config))
        .route("/api/requests", get(api_requests))
        .route("/api/requests/{req_id}", get(api_request))
        .route("/api/store", get(api_store))
        .route("/api/doctor", get(api_doctor_get).post(api_doctor_post))
        .route("/api/stats", get(api_stats))
        .route("/api/captures", get(api_captures))
        .fallback(admin_not_found)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            admin_middleware,
        ))
        .layer(axum::middleware::from_fn(peer_middleware))
        .with_state(state)
}

async fn admin_not_found() -> Response {
    admin_json(
        StatusCode::NOT_FOUND,
        &json!({"ok": false, "error": "not found"}),
    )
}
