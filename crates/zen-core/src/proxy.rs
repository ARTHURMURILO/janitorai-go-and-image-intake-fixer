//! The proxy engine: routing → intake → upstream call → streaming/buffered
//! passthrough, with diagnostics, retry, error enrichment and CORS.
//!
//! This is the heart of the bridge; it is independent of axum so it can be
//! tested against a mock upstream and reused by the CLI/self-test.

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures::stream::BoxStream;
use futures::{Stream, StreamExt};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use serde_json::{json, Value};

use crate::auth::AuthState;
use crate::config::Config;
use crate::diagnostics::{
    body_facts, enrich_error_object, key_fingerprint, redact_text, DiagEntry, Diagnostics,
};
use crate::headers::{build_upstream_headers, cors_headers_no_max_age, zen_headers};
use crate::intake::maybe_transform_body;
use crate::media::MediaFetcher;
use crate::net::{is_fetchable_public_url, HostResolver};
use crate::routing::resolve_route;

pub type ByteStream = BoxStream<'static, Result<Bytes, std::io::Error>>;

/// Default upstream idle budget for streamed responses (`ZEN_STREAM_IDLE_TIMEOUT`).
/// Mirrors the legacy bridge's requests read timeout (10s connect, 300s read):
/// it is an *idle* budget, not a cap on total generation time. reqwest's
/// `.timeout()` is a total deadline (it wraps the response body), which used to
/// cut long streamed generations at 5 minutes mid-reasoning.
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Total budget for a non-streamed response (legacy bridge: 120s read).
pub const BUFFERED_TIMEOUT: Duration = Duration::from_secs(120);

enum SendOutcome {
    Response(reqwest::Response),
    Failed(reqwest::Error),
    HeaderTimeout,
}

/// Incoming public request, extracted from the axum handler.
#[derive(Debug)]
pub struct IncomingProxyRequest {
    pub method: Method,
    pub path: String,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub peer: IpAddr,
}

/// Response body: either a full buffer or a passthrough stream.
pub enum ProxyBody {
    Full(Bytes),
    Stream(ByteStream),
}

/// Outgoing response from the proxy engine.
pub struct ProxyResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: ProxyBody,
}

/// The proxy engine. Cloning shares the underlying diagnostics/auth state.
pub struct ProxyEngine {
    pub cfg: Arc<Config>,
    pub diag: Arc<Diagnostics>,
    pub auth: Arc<AuthState>,
    pub fetcher: Arc<dyn MediaFetcher>,
    pub client: reqwest::Client,
    pub default_session: String,
    pub resolver: Arc<dyn HostResolver>,
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn accept_wants_stream(headers: &HeaderMap) -> bool {
    header_value(headers, "accept")
        .map(|v| v.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false)
}

/// Validate `X-Zen-Forward-Origin`; mirrors Python `_validated_forward_origin`.
pub fn validate_forward_origin(resolver: &dyn HostResolver, raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(String::new());
    }
    if raw.contains(',') {
        return Err("duplicated X-Zen-Forward-Origin header".to_string());
    }
    let parsed = url::Url::parse(raw).map_err(|_| "unparsable target URL".to_string())?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err("target must be a public https origin (OpenAI compatible)".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("target must not embed credentials".to_string());
    }
    if !is_fetchable_public_url(resolver, raw) {
        return Err(
            "target is not a public host (private/loopback/link-local refused)".to_string(),
        );
    }
    Ok(raw.trim_end_matches('/').to_string())
}

const DIAG_UPSTREAM_HEADERS: &[&str] = &[
    "content-type",
    "www-authenticate",
    "retry-after",
    "x-request-id",
    "cf-ray",
    "x-opencode-endpoint-id",
];

fn upstream_header_subset(headers: &HeaderMap) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for (name, value) in headers.iter() {
        let lk = name.as_str().to_ascii_lowercase();
        if DIAG_UPSTREAM_HEADERS.contains(&lk.as_str()) {
            if let Ok(v) = value.to_str() {
                out.insert(lk, v.to_string());
            }
        }
    }
    out
}

fn content_type_of(headers: &HeaderMap) -> String {
    header_value(headers, "content-type")
        .unwrap_or("")
        .to_string()
}

fn add_intake_skip_header(headers: &mut HeaderMap, skipped: &[String]) {
    if skipped.is_empty() {
        return;
    }
    if let Ok(value) = HeaderValue::from_str(&skipped.join(", ")) {
        headers.insert(HeaderName::from_static("x-zen-intake-skipped"), value);
    }
}

fn add_compat_header(headers: &mut HeaderMap, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    if let Ok(value) = HeaderValue::from_str(&notes.join(", ")) {
        headers.insert(HeaderName::from_static("x-zen-compat"), value);
    }
}

fn has_missing_session(body: &[u8]) -> bool {
    body.windows("MissingSessionID".len())
        .any(|w| w == b"MissingSessionID")
}

impl ProxyEngine {
    pub fn new(
        cfg: Arc<Config>,
        diag: Arc<Diagnostics>,
        auth: Arc<AuthState>,
        fetcher: Arc<dyn MediaFetcher>,
        resolver: Arc<dyn HostResolver>,
    ) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .expect("proxy client");
        let default_session = crate::session::get_default_session(&cfg.session_file);
        tracing::info!("Default session ID: {}", default_session);
        for slot in &cfg.upstreams {
            tracing::info!("Upstream[{}]: {}", slot.name, slot.base);
        }
        Self {
            cfg,
            diag,
            auth,
            fetcher,
            client,
            default_session,
            resolver,
        }
    }

    fn json_headers(
        &self,
        req_id: &str,
        slot: &str,
        reason: &str,
        key_fp: &str,
        upstream_status: Option<i64>,
    ) -> HeaderMap {
        let mut headers = cors_headers_no_max_age();
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let zen = zen_headers(req_id, slot, reason, key_fp, upstream_status);
        for (name, value) in zen.into_iter() {
            if let Some(name) = name {
                headers.insert(name, value);
            }
        }
        headers
    }

    fn json_response(
        &self,
        status: StatusCode,
        payload: Value,
        headers: HeaderMap,
    ) -> ProxyResponse {
        let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
        ProxyResponse {
            status,
            headers,
            body: ProxyBody::Full(Bytes::from(body)),
        }
    }

    /// Main entry point: resolve, transform, forward.
    pub async fn handle(&self, request: IncomingProxyRequest) -> ProxyResponse {
        let started = Instant::now();
        let req_id = self.diag.new_request_id();
        let method = request.method.as_str().to_string();
        let path = request.path.clone();
        let auth_value = header_value(&request.headers, "authorization")
            .unwrap_or("")
            .to_string();
        let keyfp = key_fingerprint(&auth_value);
        let (model, body_stream, nmsgs) = body_facts(&request.body);

        let mut entry = DiagEntry::new(req_id.clone(), method.clone(), path.clone());
        entry.model = model.clone();
        entry.stream = body_stream;
        entry.messages = nmsgs;
        entry.key_fp = keyfp.clone();
        entry.request_bytes = request.body.len();

        // --- 1) Forward mode validation comes before any outbound fetch.
        let forward_header = header_value(&request.headers, "x-zen-forward-origin")
            .unwrap_or("")
            .trim()
            .to_string();
        let mut neutral = false;
        let slot_name: String;
        let reason: String;
        let suffix: String;
        let upstream_url: String;
        let query = request.query.clone().unwrap_or_default();

        if !forward_header.is_empty() {
            match validate_forward_origin(self.resolver.as_ref(), &forward_header) {
                Err(refusal) => {
                    tracing::warn!(
                        "[forward] refused ({}) from {} req={}",
                        refusal,
                        request.peer,
                        req_id
                    );
                    let headers = self.json_headers(&req_id, "", "forward-refused", &keyfp, None);
                    return self.json_response(
                        StatusCode::FORBIDDEN,
                        json!({"error": {
                            "message": format!("Forward refused: {}", refusal),
                            "type": "proxy_error",
                        }}),
                        headers,
                    );
                }
                Ok(origin) => {
                    neutral = true;
                    slot_name = "forward".to_string();
                    reason = "forward".to_string();
                    suffix = path.clone();
                    upstream_url = format!("{}{}", origin, path);
                    entry.forward = true;
                    entry.forward_origin = Some(origin);
                    tracing::info!(
                        "[forward] {} {} -> {} req={}",
                        method,
                        path,
                        entry.forward_origin.as_deref().unwrap_or(""),
                        req_id
                    );
                }
            }
        } else {
            let decision = resolve_route(
                &self.cfg,
                &path,
                &method,
                &auth_value,
                &request.headers,
                &request.body,
            );
            let Some(decision) = decision else {
                tracing::info!("404 {} {} req={}", method, path, req_id);
                let headers = self.json_headers(&req_id, "", "no-route", &keyfp, None);
                return self.json_response(
                    StatusCode::NOT_FOUND,
                    json!({"error": {
                        "message": format!("Not found: {}. Use /v1/... ", path),
                        "type": "invalid_request_error",
                    }}),
                    headers,
                );
            };
            slot_name = decision.slot;
            reason = decision.reason;
            suffix = decision.upstream_suffix;
            let base = self
                .cfg
                .slot(&slot_name)
                .map(|s| s.base.clone())
                .unwrap_or_default();
            upstream_url = format!("{}{}", base, suffix);
        }

        // --- 2) Image intake runs only after the destination is known.
        let intake =
            maybe_transform_body(&self.cfg, self.fetcher.as_ref(), &request.body, &path).await;
        let slot_cfg = self
            .cfg
            .slot(&slot_name)
            .cloned()
            .unwrap_or_else(|| self.cfg.default_slot().clone());
        // --- 2b) Provider quirk profile (SubQ/InferX) on the transformed body.
        let (body, compat_notes) = crate::compat::adapt_body(&slot_cfg, &intake.body);
        entry.slot = Some(slot_name.clone());
        entry.route_reason = Some(reason.clone());
        entry.upstream_url = Some(upstream_url.clone());
        entry.upstream_suffix = Some(suffix.clone());
        entry.intake_images = intake.attached;
        entry.intake_skipped = intake.skipped_strings();
        entry.compat_notes = compat_notes;

        let slot_cfg = self
            .cfg
            .slot(&slot_name)
            .cloned()
            .unwrap_or_else(|| self.cfg.default_slot().clone());
        let upstream = build_upstream_headers(
            &slot_cfg,
            &self.cfg.proxy_user_agent,
            neutral,
            &request.headers,
            &body,
            &auth_value,
            &self.default_session,
        );
        let wants_stream = body_stream || accept_wants_stream(&request.headers);
        entry.stream = wants_stream;

        tracing::info!(
            "req={} {} {} -> {} [{} reason={} model={} keyfp={} session:{}... via {}] stream={} {}b",
            req_id,
            method,
            path,
            upstream_url,
            slot_name,
            reason,
            if model.is_empty() { "-" } else { &model },
            keyfp,
            upstream.session_id.chars().take(8).collect::<String>(),
            upstream.session_source,
            wants_stream,
            body.len()
        );

        let parsed_url = match reqwest::Url::parse(&upstream_url) {
            Ok(mut url) => {
                if !query.is_empty() {
                    url.set_query(Some(&query));
                }
                url
            }
            Err(e) => {
                return self.transport_error(
                    started,
                    entry,
                    req_id,
                    slot_name,
                    reason,
                    keyfp,
                    -3,
                    format!("{} [{}]", e, ""),
                    &[],
                );
            }
        };

        let send = |headers: HeaderMap| {
            let client = self.client.clone();
            let url = parsed_url.clone();
            let method = request.method.clone();
            let body = body.clone();
            let idle_timeout = Duration::from_secs(self.cfg.stream_idle_timeout.max(1));
            async move {
                let request = client.request(method, url).headers(headers).body(body);
                if wants_stream {
                    // No total timeout for streams: only the wait for headers
                    // is bounded, then the body gets an idle timeout.
                    match tokio::time::timeout(idle_timeout, request.send()).await {
                        Ok(Ok(response)) => SendOutcome::Response(response),
                        Ok(Err(e)) => SendOutcome::Failed(e),
                        Err(_) => SendOutcome::HeaderTimeout,
                    }
                } else {
                    match request.timeout(BUFFERED_TIMEOUT).send().await {
                        Ok(response) => SendOutcome::Response(response),
                        Err(e) => SendOutcome::Failed(e),
                    }
                }
            }
        };

        let mut response: Option<reqwest::Response> = match send(upstream.headers.clone()).await {
            SendOutcome::Response(response) => Some(response),
            SendOutcome::Failed(e) => {
                return self.transport_error_from_reqwest(
                    started, entry, req_id, slot_name, reason, keyfp, e,
                )
            }
            SendOutcome::HeaderTimeout => {
                return self.transport_error(
                    started,
                    entry,
                    req_id,
                    slot_name,
                    reason,
                    keyfp,
                    -2,
                    format!(
                        "no response headers after {}s",
                        self.cfg.stream_idle_timeout
                    ),
                    &[],
                )
            }
        };

        // --- 3) OpenCode MissingSessionID self-heal (opencode slot only).
        let session_required = !neutral
            && self
                .cfg
                .slot(&slot_name)
                .map(|s| s.session_header)
                .unwrap_or(false);
        let mut retried = false;
        let mut preconsumed: Option<(StatusCode, HeaderMap, Bytes)> = None;
        if session_required
            && response
                .as_ref()
                .map(|r| r.status().as_u16() == 400)
                .unwrap_or(false)
        {
            let resp = response.take().expect("checked above");
            let status = resp.status();
            let headers = resp.headers().clone();
            let bytes = match resp.bytes().await {
                Ok(bytes) => bytes,
                Err(e) => {
                    return self.transport_error_from_reqwest(
                        started, entry, req_id, slot_name, reason, keyfp, e,
                    )
                }
            };
            if has_missing_session(&bytes) {
                tracing::warn!(
                    "req={} upstream still reports MissingSessionID, retrying with default session",
                    req_id
                );
                let mut retry_headers = upstream.headers.clone();
                if let Ok(v) = HeaderValue::from_str(&self.default_session) {
                    retry_headers.insert(HeaderName::from_static("x-opencode-session"), v);
                }
                retried = true;
                match send(retry_headers).await {
                    SendOutcome::Response(retry_response) => response = Some(retry_response),
                    SendOutcome::Failed(e) => {
                        return self.transport_error_from_reqwest(
                            started, entry, req_id, slot_name, reason, keyfp, e,
                        )
                    }
                    SendOutcome::HeaderTimeout => {
                        return self.transport_error(
                            started,
                            entry,
                            req_id,
                            slot_name,
                            reason,
                            keyfp,
                            -2,
                            format!(
                                "no response headers after {}s",
                                self.cfg.stream_idle_timeout
                            ),
                            &[],
                        )
                    }
                }
            } else {
                preconsumed = Some((status, headers, bytes));
            }
        }
        entry.retried = retried;

        let status = preconsumed
            .as_ref()
            .map(|(s, _, _)| *s)
            .or_else(|| response.as_ref().map(|r| r.status()))
            .expect("response present unless preconsumed");
        let upstream_headers = preconsumed
            .as_ref()
            .map(|(_, h, _)| h.clone())
            .or_else(|| response.as_ref().map(|r| r.headers().clone()))
            .expect("response present unless preconsumed");

        // --- 4) Success bookkeeping (key affinity + owner IP binding).
        if status.as_u16() < 400 {
            self.auth.remember_auth_ip(
                request.peer,
                header_value(&request.headers, "x-forwarded-for"),
                &auth_value,
            );
            self.diag.note_success(&slot_name, &keyfp, &model);
        }

        if wants_stream {
            // Real chat traffic streams; a 4xx error body is small JSON and
            // must still get the in-chat [zen: ...] routing explanation.
            if status.as_u16() >= 400 && response.is_some() {
                let response = response.take().expect("error response present");
                let too_large = content_type_of(&upstream_headers)
                    .to_ascii_lowercase()
                    .contains("text/event-stream");
                if !too_large {
                    match response.bytes().await {
                        Ok(raw) => {
                            return self.finish_buffered(
                                started,
                                entry,
                                req_id,
                                slot_name,
                                reason,
                                keyfp,
                                status,
                                &upstream_headers,
                                raw,
                                &model,
                                &suffix,
                                &upstream_url,
                            );
                        }
                        Err(e) => {
                            return self.transport_error_from_reqwest(
                                started, entry, req_id, slot_name, reason, keyfp, e,
                            );
                        }
                    }
                }
            }
            if let Some((_, _, bytes)) = preconsumed {
                // The 400 body was consumed for the retry check; return it
                // verbatim with stream-style headers (Python behaves likewise).
                return self.finish_stream_buffered(
                    started,
                    entry,
                    req_id,
                    slot_name,
                    reason,
                    keyfp,
                    status,
                    &upstream_headers,
                    bytes,
                );
            }
            let mut headers = cors_headers_no_max_age();
            for (name, value) in upstream_headers.iter() {
                let lk = name.as_str().to_ascii_lowercase();
                if matches!(
                    lk.as_str(),
                    "transfer-encoding" | "content-encoding" | "content-length" | "connection"
                ) {
                    continue;
                }
                headers.insert(name.clone(), value.clone());
            }
            let ct = content_type_of(&upstream_headers);
            let ct = if ct.is_empty() {
                "text/event-stream".to_string()
            } else {
                ct
            };
            if let Ok(v) = HeaderValue::from_str(&ct) {
                headers.insert(http::header::CONTENT_TYPE, v);
            }
            let zen = zen_headers(
                &req_id,
                &slot_name,
                &reason,
                &keyfp,
                Some(status.as_u16() as i64),
            );
            for (name, value) in zen.into_iter() {
                if let Some(name) = name {
                    headers.insert(name, value);
                }
            }
            add_intake_skip_header(&mut headers, &entry.intake_skipped);
            add_compat_header(&mut headers, &entry.compat_notes);
            tracing::info!(
                "<- req={} {} {} (stream, {:.1}s)",
                req_id,
                status.as_u16(),
                upstream_url,
                started.elapsed().as_secs_f64()
            );
            let hints = if status.as_u16() >= 400 {
                self.diag.error_hints(
                    &slot_name,
                    &reason,
                    &model,
                    &keyfp,
                    status.as_u16() as i64,
                    &suffix,
                )
            } else {
                Vec::new()
            };
            entry.upstream_status = Some(status.as_u16() as i64);
            entry.upstream_content_type = Some(ct);
            entry.upstream_headers = upstream_header_subset(&upstream_headers);
            let response = response.take().expect("streaming response present");
            let stream = CapturedStream {
                inner: response
                    .bytes_stream()
                    .map(|item| {
                        item.map_err(|e| {
                            std::io::Error::new(
                                std::io::ErrorKind::ConnectionAborted,
                                e.to_string(),
                            )
                        })
                    })
                    .boxed(),
                captured: Vec::new(),
                idle: Box::pin(tokio::time::sleep(Duration::from_secs(
                    self.cfg.stream_idle_timeout.max(1),
                ))),
                idle_timeout: Duration::from_secs(self.cfg.stream_idle_timeout.max(1)),
                entry: Some(entry),
                diag: self.diag.clone(),
                started,
                status: status.as_u16() as i64,
                hints,
            };
            return ProxyResponse {
                status,
                headers,
                body: ProxyBody::Stream(Box::pin(stream)),
            };
        }

        // --- 5) Buffered response.
        let raw = match preconsumed {
            Some((_, _, bytes)) => bytes,
            None => {
                let response = response.take().expect("buffered response present");
                match response.bytes().await {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        return self.transport_error_from_reqwest(
                            started, entry, req_id, slot_name, reason, keyfp, e,
                        )
                    }
                }
            }
        };
        self.finish_buffered(
            started,
            entry,
            req_id,
            slot_name,
            reason,
            keyfp,
            status,
            &upstream_headers,
            raw,
            &model,
            &suffix,
            &upstream_url,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_buffered(
        &self,
        started: Instant,
        mut entry: DiagEntry,
        req_id: String,
        slot_name: String,
        reason: String,
        keyfp: String,
        status: StatusCode,
        upstream_headers: &HeaderMap,
        raw: Bytes,
        model: &str,
        suffix: &str,
        upstream_url: &str,
    ) -> ProxyResponse {
        let status_code = status.as_u16() as i64;
        let skipped = entry.intake_skipped.clone();
        let compat = entry.compat_notes.clone();
        let mut content_type = content_type_of(upstream_headers);
        let mut body = raw;

        entry.duration_ms = Some(started.elapsed().as_millis() as i64);
        entry.upstream_status = Some(status_code);
        entry.upstream_content_type = if content_type.is_empty() {
            None
        } else {
            Some(content_type.clone())
        };
        entry.upstream_headers = upstream_header_subset(upstream_headers);

        if status_code >= 400 {
            entry.hints =
                self.diag
                    .error_hints(&slot_name, &reason, model, &keyfp, status_code, suffix);
            entry.upstream_body = Some(redact_text(&String::from_utf8_lossy(&body), 4096));
            if self.cfg.error_enrich {
                let lowered = content_type.to_ascii_lowercase();
                let looks_json = lowered.contains("application/json")
                    || body
                        .iter()
                        .position(|b| !b.is_ascii_whitespace())
                        .map(|idx| body[idx] == b'{')
                        .unwrap_or(false);
                if looks_json {
                    if let Ok(mut parsed) = serde_json::from_slice::<Value>(&body) {
                        if enrich_error_object(
                            &mut parsed,
                            &slot_name,
                            &reason,
                            model,
                            status_code,
                            &req_id,
                            upstream_url,
                            suffix,
                            &entry.hints,
                        ) {
                            if let Ok(bytes) = serde_json::to_vec(&parsed) {
                                body = Bytes::from(bytes);
                                content_type = "application/json".to_string();
                            }
                        }
                    }
                } else if lowered.contains("text/html") {
                    // Never relabel an HTML/WAF page as "invalid API path";
                    // say what actually happened, keep the status.
                    let message = format!(
                        "Upstream returned an HTML page (status {}) for the {} slot — usually a WAF/portal page or a wrong API path. req {}. [zen: routed to {} because {}]",
                        status_code, slot_name, req_id, slot_name, reason
                    );
                    let payload = json!({"error": {
                        "message": message,
                        "type": "proxy_error",
                        "code": status_code,
                    }});
                    body = Bytes::from(serde_json::to_vec(&payload).unwrap_or_default());
                    content_type = "application/json".to_string();
                }
            }
            tracing::warn!(
                "req={} <- {} {} ({}b, {:.1}s) hints={}",
                req_id,
                status_code,
                upstream_url,
                body.len(),
                started.elapsed().as_secs_f64(),
                if entry.hints.is_empty() {
                    "-".to_string()
                } else {
                    entry.hints.join("; ")
                }
            );
        } else {
            tracing::info!(
                "<- req={} {} {} ({}b, {:.1}s)",
                req_id,
                status_code,
                upstream_url,
                body.len(),
                started.elapsed().as_secs_f64()
            );
        }
        self.diag.record(entry);

        let mut headers = cors_headers_no_max_age();
        if !content_type.is_empty() {
            if let Ok(v) = HeaderValue::from_str(&content_type) {
                headers.insert(http::header::CONTENT_TYPE, v);
            }
        }
        let zen = zen_headers(&req_id, &slot_name, &reason, &keyfp, Some(status_code));
        for (name, value) in zen.into_iter() {
            if let Some(name) = name {
                headers.insert(name, value);
            }
        }
        add_intake_skip_header(&mut headers, &skipped);
        add_compat_header(&mut headers, &compat);
        ProxyResponse {
            status,
            headers,
            body: ProxyBody::Full(body),
        }
    }

    /// Stream headers + already-buffered body (400 retry-check path).
    #[allow(clippy::too_many_arguments)]
    fn finish_stream_buffered(
        &self,
        started: Instant,
        mut entry: DiagEntry,
        req_id: String,
        slot_name: String,
        reason: String,
        keyfp: String,
        status: StatusCode,
        upstream_headers: &HeaderMap,
        raw: Bytes,
    ) -> ProxyResponse {
        let status_code = status.as_u16() as i64;
        let skipped = entry.intake_skipped.clone();
        let compat = entry.compat_notes.clone();
        let content_type = content_type_of(upstream_headers);
        let mut headers = cors_headers_no_max_age();
        for (name, value) in upstream_headers.iter() {
            let lk = name.as_str().to_ascii_lowercase();
            if matches!(
                lk.as_str(),
                "transfer-encoding" | "content-encoding" | "content-length" | "connection"
            ) {
                continue;
            }
            headers.insert(name.clone(), value.clone());
        }
        if let Ok(v) = HeaderValue::from_str(if content_type.is_empty() {
            "text/event-stream"
        } else {
            &content_type
        }) {
            headers.insert(http::header::CONTENT_TYPE, v);
        }
        let zen = zen_headers(&req_id, &slot_name, &reason, &keyfp, Some(status_code));
        for (name, value) in zen.into_iter() {
            if let Some(name) = name {
                headers.insert(name, value);
            }
        }
        add_intake_skip_header(&mut headers, &skipped);
        add_compat_header(&mut headers, &compat);
        entry.duration_ms = Some(started.elapsed().as_millis() as i64);
        entry.upstream_status = Some(status_code);
        entry.upstream_content_type = Some(content_type);
        entry.upstream_headers = upstream_header_subset(upstream_headers);
        if status_code >= 400 {
            entry.upstream_body = Some(redact_text(&String::from_utf8_lossy(&raw), 4096));
            entry.hints = self
                .diag
                .error_hints(&slot_name, &reason, "", &keyfp, status_code, "");
        }
        self.diag.record(entry);
        ProxyResponse {
            status,
            headers,
            body: ProxyBody::Full(raw),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn transport_error(
        &self,
        started: Instant,
        mut entry: DiagEntry,
        req_id: String,
        slot_name: String,
        reason: String,
        keyfp: String,
        upstream_status: i64,
        message: String,
        hints: &[String],
    ) -> ProxyResponse {
        let (http_status, payload_message) = match upstream_status {
            -2 => (
                StatusCode::GATEWAY_TIMEOUT,
                format!("Upstream request timed out [{}]", req_id),
            ),
            -1 => (
                StatusCode::BAD_GATEWAY,
                format!("Connection to upstream failed: {} [{}]", message, req_id),
            ),
            _ => (StatusCode::BAD_GATEWAY, format!("{} [{}]", message, req_id)),
        };
        tracing::error!("req={} upstream error: {}", req_id, message);
        entry.duration_ms = Some(started.elapsed().as_millis() as i64);
        entry.upstream_status = Some(upstream_status);
        entry.hints = hints.to_vec();
        if !message.is_empty() {
            entry.upstream_body = Some(redact_text(&message, 512));
        }
        let skipped = entry.intake_skipped.clone();
        let compat = entry.compat_notes.clone();
        self.diag.record(entry);
        let mut headers =
            self.json_headers(&req_id, &slot_name, &reason, &keyfp, Some(upstream_status));
        add_intake_skip_header(&mut headers, &skipped);
        add_compat_header(&mut headers, &compat);
        self.json_response(
            http_status,
            json!({"error": {"message": payload_message, "type": "proxy_error"}}),
            headers,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn transport_error_from_reqwest(
        &self,
        started: Instant,
        entry: DiagEntry,
        req_id: String,
        slot_name: String,
        reason: String,
        keyfp: String,
        error: reqwest::Error,
    ) -> ProxyResponse {
        let detail = format!("{}", error);
        if error.is_timeout() {
            return self.transport_error(
                started,
                entry,
                req_id,
                slot_name,
                reason,
                keyfp,
                -2,
                detail,
                &[
                    "upstream timed out; large image payloads or a slow provider can cause this"
                        .to_string(),
                ],
            );
        }
        if error.is_connect() {
            return self.transport_error(
                started,
                entry,
                req_id,
                slot_name,
                reason,
                keyfp,
                -1,
                detail,
                &["connection to upstream failed; check network/tunnel/provider host".to_string()],
            );
        }
        self.transport_error(
            started,
            entry,
            req_id,
            slot_name,
            reason,
            keyfp,
            -3,
            detail,
            &[],
        )
    }
}

/// Stream wrapper that captures the first 4 KiB of an error body and records
/// the exchange when the stream ends (or the client disconnects).
struct CapturedStream {
    inner: ByteStream,
    captured: Vec<u8>,
    /// Reset on every chunk; fires only when the upstream goes silent.
    idle: Pin<Box<tokio::time::Sleep>>,
    idle_timeout: Duration,
    entry: Option<DiagEntry>,
    diag: Arc<Diagnostics>,
    started: Instant,
    status: i64,
    hints: Vec<String>,
}

impl CapturedStream {
    fn finalize(&mut self) {
        let Some(mut entry) = self.entry.take() else {
            return;
        };
        entry.duration_ms = Some(self.started.elapsed().as_millis() as i64);
        if self.status >= 400 {
            entry.upstream_body = Some(redact_text(&String::from_utf8_lossy(&self.captured), 4096));
            entry.hints = self.hints.clone();
            tracing::warn!(
                "req={} <- {} stream error hints={}",
                entry.req_id,
                self.status,
                if entry.hints.is_empty() {
                    "-".to_string()
                } else {
                    entry.hints.join("; ")
                }
            );
        }
        self.diag.record(entry);
    }
}

impl Stream for CapturedStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        match Pin::new(&mut this.inner).poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if this.captured.len() < 4096 {
                    let room = 4096 - this.captured.len();
                    let take = room.min(chunk.len());
                    this.captured.extend_from_slice(&chunk[..take]);
                }
                this.idle
                    .as_mut()
                    .reset(tokio::time::Instant::now() + this.idle_timeout);
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(e))) => {
                this.finalize();
                Poll::Ready(Some(Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionAborted,
                    e.to_string(),
                ))))
            }
            Poll::Ready(None) => {
                this.finalize();
                Poll::Ready(None)
            }
            Poll::Pending => {
                if this.idle.as_mut().poll(cx).is_ready() {
                    let req = this
                        .entry
                        .as_ref()
                        .map(|e| e.req_id.clone())
                        .unwrap_or_default();
                    tracing::warn!(
                        "req={} upstream idle for {}s, closing stream",
                        req,
                        this.idle_timeout.as_secs()
                    );
                    this.finalize();
                    return Poll::Ready(None);
                }
                Poll::Pending
            }
        }
    }
}

impl Drop for CapturedStream {
    fn drop(&mut self) {
        self.finalize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::media::MockFetcher;
    use crate::net::StaticResolver;
    use std::collections::HashMap as StdHashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Arc<Config> {
        let mut map = StdHashMap::new();
        map.insert("HOME".to_string(), "/tmp/zen-home".to_string());
        for (k, v) in pairs {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Arc::new(Config::from_map(&map).expect("config"))
    }

    fn engine(cfg: Arc<Config>) -> ProxyEngine {
        let diag = Arc::new(Diagnostics::new(50));
        let token = cfg.resolve_upload_token();
        let auth = Arc::new(AuthState::new(&cfg, token));
        ProxyEngine::new(
            cfg,
            diag,
            auth,
            Arc::new(MockFetcher::failing()),
            Arc::new(StaticResolver::default()),
        )
    }

    fn request(method: &str, path: &str, body: &str) -> IncomingProxyRequest {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer sk-test".parse().unwrap());
        headers.insert("content-type", "application/json".parse().unwrap());
        IncomingProxyRequest {
            method: Method::from_bytes(method.as_bytes()).unwrap(),
            path: path.to_string(),
            query: None,
            headers,
            body: Bytes::from(body.to_string()),
            peer: "127.0.0.1".parse().unwrap(),
        }
    }

    #[test]
    fn forward_refusals_never_contact_anything() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let eng = engine(cfg(&[]));
        for origin in [
            "http://127.0.0.1:9",
            "http://169.254.169.254/latest",
            "https://user:pass@example.com",
            "not a url",
        ] {
            let mut req = request("POST", "/v1/chat/completions", "{}");
            req.headers.insert(
                HeaderName::from_static("x-zen-forward-origin"),
                HeaderValue::from_str(origin).unwrap(),
            );
            let response = rt.block_on(eng.handle(req));
            assert_eq!(response.status, StatusCode::FORBIDDEN, "origin {origin}");
            let body = match response.body {
                ProxyBody::Full(b) => String::from_utf8_lossy(&b).to_string(),
                _ => String::new(),
            };
            assert!(body.contains("Forward refused"), "{origin}: {body}");
        }
    }

    #[test]
    fn unroutable_path_is_404_with_python_shape_and_no_fetch() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let cfg = cfg(&[]);
        let fetcher = Arc::new(MockFetcher::always_ok());
        let diag = Arc::new(Diagnostics::new(50));
        let auth = Arc::new(AuthState::new(&cfg, String::new()));
        let eng = ProxyEngine::new(
            cfg,
            diag,
            auth,
            fetcher.clone(),
            Arc::new(StaticResolver::default()),
        );
        let body = r#"{"messages":[{"role":"user","content":"![x](https://example.com/a.png)"}]}"#;
        let response =
            rt.block_on(eng.handle(request("POST", "/not-an-api/chat/completions", body)));
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert_eq!(
            fetcher.call_count(),
            0,
            "intake must not run before routing"
        );
        let bytes = match response.body {
            ProxyBody::Full(b) => b,
            _ => unreachable!(),
        };
        let parsed: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["error"]["type"], "invalid_request_error");
        assert!(parsed["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("Not found: /not-an-api/chat/completions."));
        assert_eq!(
            response.headers.get("x-zen-route-reason").unwrap(),
            "no-route"
        );
        // 404s are not recorded (Python parity: no upstream attempt happened).
        assert!(eng.diag.last(10, false).is_empty());
    }

    #[tokio::test]
    async fn missing_session_retry_recovers() {
        use axum::routing::post;
        use axum::Router;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let hits = Arc::new(AtomicUsize::new(0));
        let handler_hits = hits.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |headers: HeaderMap| {
                let hits = handler_hits.clone();
                async move {
                    let _ = headers;
                    let hit = hits.fetch_add(1, Ordering::SeqCst) + 1;
                    if hit == 1 {
                        // First attempt fails with OpenCode's retryable error.
                        (
                            StatusCode::BAD_REQUEST,
                            "{\"error\":{\"message\":\"MissingSessionID\",\"type\":\"invalid_request_error\"}}",
                        )
                    } else {
                        (StatusCode::OK, "{\"choices\":[]}")
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut base_cfg = (*cfg(&[("UPSTREAM_URL", &format!("http://{}/v1", addr))])).clone();
        // Mock upstream is not on an "opencode" hostname; force the OpenCode
        // session-header behaviour the retry path depends on.
        base_cfg.upstreams[0].session_header = true;
        let eng = engine(Arc::new(base_cfg));
        let response = eng
            .handle(request(
                "POST",
                "/v1/chat/completions",
                r#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#,
            ))
            .await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(hits.load(Ordering::SeqCst), 2, "must retry exactly once");
        let entry = &eng.diag.last(1, false)[0];
        assert!(entry.retried);
    }
}
