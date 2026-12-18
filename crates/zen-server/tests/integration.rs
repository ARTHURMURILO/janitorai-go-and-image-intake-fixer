//! End-to-end integration tests for the public API and the loopback admin
//! plane. Everything runs on ephemeral loopback ports against local mock
//! upstreams: no external network, no real provider keys.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::routing::{post, Router};
use bytes::Bytes;
use http_body_util::BodyExt;
use std::sync::Mutex;
use tower::ServiceExt;
use zen_core::config::Config;
use zen_core::media::MockFetcher;
use zen_server::admin::admin_router;
use zen_server::handlers::public_router;
use zen_server::AppState;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn test_config(pairs: &[(&str, &str)]) -> (Config, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut map: HashMap<String, String> = HashMap::new();
    map.insert("HOME".to_string(), dir.path().display().to_string());
    map.insert(
        "IMAGE_DIR".to_string(),
        dir.path().join("images").display().to_string(),
    );
    map.insert(
        "ZEN_CONFIG_DIR".to_string(),
        dir.path().join("config").display().to_string(),
    );
    map.insert(
        "SESSION_FILE".to_string(),
        dir.path().join("session").display().to_string(),
    );
    for (key, value) in pairs {
        map.insert((*key).to_string(), (*value).to_string());
    }
    (Config::from_map(&map).expect("config"), dir)
}

fn state_with(cfg: Config, fetcher: Arc<MockFetcher>) -> Arc<AppState> {
    AppState::build(cfg, 18081, Some(fetcher), None).expect("state")
}

async fn spawn_upstream(router: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock upstream");
    let addr = listener.local_addr().expect("upstream addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

struct Captured {
    requests: Mutex<Vec<(HeaderMap, Bytes)>>,
}

impl Captured {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
        })
    }
    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
    fn push(&self, headers: HeaderMap, body: Bytes) {
        self.requests.lock().unwrap().push((headers, body));
    }
}

async fn call(
    router: Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: impl Into<Body>,
) -> (StatusCode, HeaderMap, Bytes) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder.body(body.into()).expect("request");
    let response = router.oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (status, headers, bytes)
}

fn json_body(bytes: &Bytes) -> serde_json::Value {
    serde_json::from_slice(bytes).expect("valid JSON response")
}

fn upstream_body_router(
    captured: Arc<Captured>,
    status: StatusCode,
    content_type: &'static str,
    body_text: &'static str,
) -> Router {
    let captured_post = captured.clone();
    let captured_get = captured;
    Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap, body: Bytes| {
            let captured = captured_post.clone();
            async move {
                captured.push(headers, body);
                (
                    status,
                    [(header::CONTENT_TYPE, content_type)],
                    body_text.to_string(),
                )
            }
        })
        .get(move |headers: HeaderMap| {
            let captured = captured_get.clone();
            async move {
                captured.push(headers, Bytes::new());
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "application/json")],
                    "{}".to_string(),
                )
            }
        }),
    )
}

// ---------------------------------------------------------------------------
// Meta / capability shapes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn healthz_and_capabilities_shapes() {
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));

    let (status, headers, body) =
        call(router.clone(), Method::GET, "/healthz", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    let parsed = json_body(&body);
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["v"], zen_core::VERSION);

    let (status, _, body) = call(
        router.clone(),
        Method::GET,
        "/capabilities",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let caps = json_body(&body);
    assert_eq!(caps["v"], zen_core::VERSION);
    assert_eq!(caps["features"]["images"], true);
    assert_eq!(caps["features"]["model_routing"], false);
    assert_eq!(caps["features"]["route_preview"], true);
    assert_eq!(caps["limits"]["max_images"], 4);
    assert_eq!(caps["store"]["open"], true);
    let slots = caps["slots"].as_array().expect("capabilities slots array");
    let opencode = slots
        .iter()
        .find(|s| s["name"] == "opencode")
        .expect("opencode slot advertised");
    assert_eq!(opencode["label"], "OpenCode Go");
    assert_eq!(opencode["paths"][0], "/zen/go");

    let (status, _, body) = call(router.clone(), Method::GET, "/", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    let info = json_body(&body);
    assert_eq!(info["status"], "ok");
    assert!(info["upstreams"]["opencode"]
        .as_str()
        .unwrap()
        .contains("opencode.ai"));

    let (status, _, body) = call(router, Method::GET, "/v1", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_body(&body)["status"], "ok");
}

#[tokio::test]
async fn route_preview_is_public_and_explains_the_401_fix() {
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let payload = serde_json::json!({
        "path": "/v1/chat/completions",
        "model": "MiMo-V2.6-Flash",
        "authorization": "Bearer sk-testkey-123456"
    });
    let (status, headers, body) = call(
        router,
        Method::POST,
        "/route/preview",
        &[("content-type", "application/json")],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    let preview = json_body(&body);
    assert_eq!(preview["slot"], "opencode");
    assert_eq!(preview["reason"], "default");
    assert_eq!(preview["upstream_suffix"], "/chat/completions");
    assert_eq!(preview["model_prefix_match"]["slot"], "xiaomi");
    assert!(
        preview["warnings"].as_array().unwrap().is_empty(),
        "disabled model routing must not warn; the route line is enough"
    );
    let text = body_text(&body);
    assert!(
        !text.contains("sk-testkey-123456"),
        "preview must not echo keys"
    );
}

fn body_text(body: &Bytes) -> String {
    String::from_utf8_lossy(body).to_string()
}

// ---------------------------------------------------------------------------
// Proxy: buffered, streaming, errors, headers, CORS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn proxy_buffered_passthrough_and_diagnostics_headers() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured.clone(),
        StatusCode::OK,
        "application/json",
        r#"{"choices":[{"message":{"content":"hi"}}]}"#,
    ))
    .await;
    let (cfg, _dir) = test_config(&[("UPSTREAM_URL", &format!("http://{}/v1", addr))]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));

    let response = call(
        router.clone(),
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer sk-opencode-key"),
            ("content-type", "application/json"),
        ],
        r#"{"model":"gpt-x","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(response.0, StatusCode::OK);
    let (_, headers, body) = response;
    assert_eq!(json_body(&body)["choices"][0]["message"]["content"], "hi");
    assert_eq!(headers.get("x-zen-slot").unwrap(), "opencode");
    assert_eq!(headers.get("x-zen-route-reason").unwrap(), "default");
    assert!(headers.get("x-zen-request-id").is_some());
    assert_eq!(headers.get("x-zen-upstream-status").unwrap(), "200");
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    let exposure = headers
        .get("access-control-expose-headers")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(exposure.contains("X-Zen-Request-Id"), "{exposure}");

    // The mock upstream saw the Authorization header untouched.
    let requests = captured.requests.lock().unwrap();
    assert_eq!(
        requests[0].0.get("authorization").unwrap(),
        "Bearer sk-opencode-key"
    );
    // ... and did NOT see bridge-internal/privacy headers.
    assert!(requests[0].0.get("x-forwarded-for").is_none());
}

#[tokio::test]
async fn subq_and_inferx_compat_shims_rewrite_the_upstream_body() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured.clone(),
        StatusCode::OK,
        "application/json",
        r#"{"choices":[]}"#,
    ))
    .await;
    let (cfg, _dir) = test_config(&[
        ("SUBQ_URL", &format!("http://{}/v1", addr)),
        ("INFERX_URL", &format!("http://{}/v1", addr)),
    ]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));

    let (status, headers, _) = call(
        router.clone(),
        Method::POST,
        "/subq/v1/chat/completions",
        &[
            ("authorization", "Bearer sk-subq-key"),
            ("content-type", "application/json"),
        ],
        r#"{"model":"subq-savant-1.4","temperature":0.3,"logprobs":true,
            "top_logprobs":4,"max_completion_tokens":0,"reasoning_effort":"none",
            "messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("x-zen-slot").unwrap(), "subq");
    let compat = headers.get("x-zen-compat").unwrap().to_str().unwrap();
    assert!(compat.contains("subq:temperature=1"), "{compat}");

    // InferX/vLLM: developer role + thinking control + max_tokens field.
    let (status, _, _) = call(
        router,
        Method::POST,
        "/inferx/v1/chat/completions",
        &[
            ("authorization", "Bearer sk-inferx-key"),
            ("content-type", "application/json"),
        ],
        r#"{"model":"deepseek-v4-flash","reasoning_effort":"high",
            "max_completion_tokens":64,
            "messages":[{"role":"developer","content":"be nice"}]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let requests = captured.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);

    let subq: serde_json::Value = serde_json::from_slice(&requests[0].1).unwrap();
    assert_eq!(subq["temperature"], 1);
    assert!(subq.get("logprobs").is_none());
    assert!(subq.get("top_logprobs").is_none());
    assert_eq!(subq["max_tokens"], 1);
    assert_eq!(subq["reasoning_effort"], "low");

    let inferx: serde_json::Value = serde_json::from_slice(&requests[1].1).unwrap();
    assert_eq!(inferx["messages"][0]["role"], "system");
    assert_eq!(inferx["max_tokens"], 64);
    assert!(inferx.get("max_completion_tokens").is_none());
    assert!(inferx.get("reasoning_effort").is_none());
    assert_eq!(inferx["chat_template_kwargs"]["thinking"]["enabled"], true);
}

#[tokio::test]
async fn proxy_stream_idle_timeout_cuts_a_stalled_upstream() {
    use futures::{stream, StreamExt};
    use std::time::Duration;

    // One chunk, then silence forever: the idle budget must end the stream
    // instead of hanging the client.
    let addr = spawn_upstream(Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let chunks: Vec<Result<Bytes, std::io::Error>> =
                vec![Ok(Bytes::from_static(b"data: a\n\n"))];
            let first = stream::iter(chunks);
            let stalled = stream::once(async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok::<Bytes, std::io::Error>(Bytes::from_static(b"data: late\n\n"))
            });
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/event-stream")],
                Body::from_stream(first.chain(stalled)),
            )
        }),
    ))
    .await;
    let (cfg, _dir) = test_config(&[
        ("UPSTREAM_URL", &format!("http://{}/v1", addr)),
        ("ZEN_STREAM_IDLE_TIMEOUT", "1"),
    ]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let started = std::time::Instant::now();
    let (status, _, body) = call(
        router,
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("content-type", "application/json"),
            ("accept", "text/event-stream"),
        ],
        r#"{"model":"m","stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body_text(&body), "data: a\n\n");
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "idle timeout must close the stream, took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn proxy_stream_trickling_past_the_idle_budget_is_not_cut() {
    use futures::{stream, StreamExt};
    use std::time::Duration;

    // Chunks every 400 ms for ~2.4 s with a 1 s idle budget: a total deadline
    // would cut this; an idle deadline must not (the regression: long
    // generations died at the 5-minute total timeout).
    let addr = spawn_upstream(Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let chunks = stream::iter(0..6).then(|i| async move {
                tokio::time::sleep(Duration::from_millis(400)).await;
                Ok::<Bytes, std::io::Error>(Bytes::from(format!("data: {}\n\n", i)))
            });
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/event-stream")],
                Body::from_stream(chunks),
            )
        }),
    ))
    .await;
    let (cfg, _dir) = test_config(&[
        ("UPSTREAM_URL", &format!("http://{}/v1", addr)),
        ("ZEN_STREAM_IDLE_TIMEOUT", "1"),
    ]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, _, body) = call(
        router,
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("content-type", "application/json"),
            ("accept", "text/event-stream"),
        ],
        r#"{"model":"m","stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let text = body_text(&body);
    assert!(
        text.contains("data: 5"),
        "all chunks must arrive, got: {text}"
    );
    assert!(!text.contains("late"));
}

#[tokio::test]
async fn proxy_stream_passthrough_is_unbuffered_sse() {
    use futures::stream;
    let addr = spawn_upstream(Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
                Ok(Bytes::from_static(b"data: a\n\n")),
                Ok(Bytes::from_static(b"data: b\n\n")),
                Ok(Bytes::from_static(b"data: [DONE]\n\n")),
            ];
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/event-stream")],
                Body::from_stream(stream::iter(chunks)),
            )
        }),
    ))
    .await;
    let (cfg, _dir) = test_config(&[("UPSTREAM_URL", &format!("http://{}/v1", addr))]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));

    let (status, headers, body) = call(
        router,
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("content-type", "application/json"),
            ("accept", "text/event-stream"),
        ],
        r#"{"model":"m","stream":true,"messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/event-stream"));
    assert!(
        headers.get(header::CONTENT_LENGTH).is_none(),
        "stream must not be content-length framed"
    );
    let text = body_text(&body);
    assert_eq!(text, "data: a\n\ndata: b\n\ndata: [DONE]\n\n");
    assert!(headers.get("x-zen-request-id").is_some());
}

#[tokio::test]
async fn proxy_401_error_is_enriched_and_recorded_with_hints() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured,
        StatusCode::UNAUTHORIZED,
        "application/json",
        r#"{"error":{"message":"Invalid credential","type":"authentication_error"}}"#,
    ))
    .await;
    let (cfg, _dir) = test_config(&[("UPSTREAM_URL", &format!("http://{}/v1", addr))]);
    let state = state_with(cfg, Arc::new(MockFetcher::failing()));
    let router = public_router(state.clone());

    let (status, headers, body) = call(
        router.clone(),
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer sk-opencode-key"),
            ("content-type", "application/json"),
        ],
        r#"{"model":"MiMo-V2.6-Flash","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers.get("x-zen-upstream-status").unwrap(), "401");
    let parsed = json_body(&body);
    let message = parsed["error"]["message"].as_str().unwrap();
    assert!(message.contains("Invalid credential"), "{message}");
    assert!(
        message.contains("[zen: routed to opencode because default"),
        "{message}"
    );
    assert!(message.contains("req "), "{message}");
    assert_eq!(parsed["error"]["type"], "authentication_error");

    // Ring buffer recorded the exchange with redacted upstream body + hints.
    let last = state.diag.last(1, true);
    assert_eq!(last.len(), 1);
    let entry = &last[0];
    assert_eq!(entry.upstream_status, Some(401));
    assert_eq!(entry.slot.as_deref(), Some("opencode"));
    assert!(entry
        .upstream_body
        .as_deref()
        .unwrap()
        .contains("Invalid credential"));
    assert!(!entry.hints.is_empty());
    assert_eq!(state.diag.last401().len(), 1);

    // Owner-only /debug/last returns it; no key material in the JSON.
    let (dbg_status, _, dbg_body) = call(
        router,
        Method::GET,
        "/debug/last?n=5&errors=1",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(dbg_status, StatusCode::OK);
    let dbg_text = body_text(&dbg_body);
    assert!(dbg_text.contains("Invalid credential"));
    assert!(!dbg_text.contains("sk-opencode-key"));
}

#[tokio::test]
async fn proxy_html_error_is_not_relabelled_invalid_api_path() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured,
        StatusCode::UNAUTHORIZED,
        "text/html",
        "<!DOCTYPE html><html><body>Cloudflare WAF</body></html>",
    ))
    .await;
    let (cfg, _dir) = test_config(&[("UPSTREAM_URL", &format!("http://{}/v1", addr))]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, headers, body) = call(
        router,
        Method::POST,
        "/v1/chat/completions",
        &[("authorization", "Bearer k")],
        r#"{"model":"m","messages":[]}"#,
    )
    .await;
    // Status is preserved; the body is an honest JSON proxy_error.
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("application/json"));
    let parsed = json_body(&body);
    let message = parsed["error"]["message"].as_str().unwrap();
    assert!(message.contains("HTML page"), "{message}");
    assert!(message.contains("WAF/portal"), "{message}");
    assert_eq!(parsed["error"]["type"], "proxy_error");
    assert_eq!(parsed["error"]["code"], 401);
}

#[tokio::test]
async fn proxy_refuses_bad_forward_origin_without_contacting_upstream() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured.clone(),
        StatusCode::OK,
        "application/json",
        "{}",
    ))
    .await;
    let (cfg, _dir) = test_config(&[("UPSTREAM_URL", &format!("http://{}/v1", addr))]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, headers, body) = call(
        router,
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("x-zen-forward-origin", "http://127.0.0.1:9"),
        ],
        r#"{"model":"m","messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    let parsed = json_body(&body);
    assert!(parsed["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Forward refused"));
    assert_eq!(
        captured.count(),
        0,
        "refused forward must not contact anything"
    );
}

#[tokio::test]
async fn unroutable_route_is_404_and_never_fetches_media() {
    let fetcher = Arc::new(MockFetcher::always_ok());
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, fetcher.clone()));
    let payload = serde_json::json!({
        "model": "m",
        "messages": [{"role":"user","content":"![x](https://example.com/a.png)"}]
    });
    let (status, headers, body) = call(
        router,
        Method::POST,
        "/not-an-api/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("content-type", "application/json"),
        ],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    let parsed = json_body(&body);
    assert_eq!(parsed["error"]["type"], "invalid_request_error");
    let message = parsed["error"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("Not found: /not-an-api/chat/completions."),
        "{message}"
    );
    assert_eq!(fetcher.call_count(), 0, "intake must run after routing");
}

#[tokio::test]
async fn cors_preflight_grants_api_but_not_images() {
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));

    let (status, headers, _) = call(
        router.clone(),
        Method::OPTIONS,
        "/v1/chat/completions",
        &[
            ("origin", "https://janitorai.com"),
            ("access-control-request-method", "POST"),
            (
                "access-control-request-headers",
                "authorization,content-type",
            ),
        ],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    assert_eq!(
        headers.get("access-control-allow-headers").unwrap(),
        "authorization,content-type"
    );
    assert!(headers
        .get("access-control-expose-headers")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("X-Zen-Slot"));

    let (status, headers, _) = call(
        router,
        Method::OPTIONS,
        "/img/token",
        &[
            ("origin", "https://evil.tld"),
            ("access-control-request-method", "GET"),
        ],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        headers.get("access-control-allow-origin").is_none(),
        "image store must not be CORS-readable"
    );
}

#[tokio::test]
async fn opencode_session_header_is_injected_only_for_opencode_slot() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured.clone(),
        StatusCode::OK,
        "application/json",
        "{}",
    ))
    .await;
    let (mut cfg, _dir) = test_config(&[
        ("UPSTREAM_URL", &format!("http://{}/v1", addr)),
        ("XIAOMI_URL", &format!("http://{}/v1", addr)),
    ]);
    cfg.upstreams[0].session_header = true;
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));

    let (status, _, _) = call(
        router.clone(),
        Method::POST,
        "/v1/chat/completions",
        &[("authorization", "Bearer sk-opencode-key")],
        r#"{"model":"m","messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    {
        let requests = captured.requests.lock().unwrap();
        assert!(
            requests[0].0.get("x-opencode-session").is_some(),
            "opencode slot must receive a session header"
        );
    }

    // Xiaomi slot never gets the OpenCode session header.
    let (status, _, _) = call(
        router,
        Method::POST,
        "/xiaomi/v1/chat/completions",
        &[("authorization", "Bearer sk-xiaomi-key")],
        r#"{"model":"mimo","messages":[]}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let requests = captured.requests.lock().unwrap();
    if requests.len() > 1 {
        assert!(requests[1].0.get("x-opencode-session").is_none());
    }
}

// ---------------------------------------------------------------------------
// Image store: JSON + multipart upload and fetch round-trip
// ---------------------------------------------------------------------------

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

#[tokio::test]
async fn image_store_json_upload_round_trip() {
    use base64::Engine;
    let (cfg, _dir) = test_config(&[("IMAGE_PUBLIC_HOST", "https://test-ngrok.example.dev")]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let b64 = base64::engine::general_purpose::STANDARD.encode(TINY_PNG);
    let payload = serde_json::json!({"name": "cat.png", "data": b64});
    let (status, headers, body) = call(
        router.clone(),
        Method::POST,
        "/img/upload",
        &[("content-type", "application/json")],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers.get("access-control-allow-origin").is_none(),
        "/img/* must not be CORS-open"
    );
    let uploaded = json_body(&body);
    assert_eq!(uploaded["ok"], true);
    let name = uploaded["id"].as_str().unwrap().to_string();
    assert!(zen_core::store::safe_image_name(&name), "{name}");
    assert_eq!(uploaded["path"].as_str().unwrap(), format!("/img/{}", name));
    assert_eq!(
        uploaded["url"].as_str().unwrap(),
        format!("https://test-ngrok.example.dev/img/{}", name)
    );
    assert_eq!(uploaded["size"], TINY_PNG.len());

    let (status, headers, body) = call(
        router.clone(),
        Method::GET,
        &format!("/img/{}", name),
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_ref(), TINY_PNG);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/png");
    assert_eq!(
        headers.get(header::CACHE_CONTROL).unwrap(),
        "public, max-age=31536000, immutable"
    );
    assert!(headers.get("access-control-allow-origin").is_none());

    // Traversal / arbitrary names are rejected with a JSON 404.
    for bad in [
        "/img/.upload-token",
        "/img/notes.txt",
        "/img/..%2f..%2fetc%2fpasswd",
        "/img/1234-abcdef0123.png",
    ] {
        let (status, _, _) = call(router.clone(), Method::GET, bad, &[], Body::empty()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{bad}");
    }
}

#[tokio::test]
async fn image_store_multipart_upload_round_trip() {
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let boundary = "----zenboundary";
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dog.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(TINY_PNG);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let (status, _, response) = call(
        router.clone(),
        Method::POST,
        "/img/upload",
        &[(
            "content-type",
            &format!("multipart/form-data; boundary={boundary}"),
        )],
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let uploaded = json_body(&response);
    let name = uploaded["id"].as_str().unwrap().to_string();
    assert!(
        name.ends_with(".jpg"),
        "extension comes from the filename: {name}"
    );
    let (status, _, fetched) = call(
        router,
        Method::GET,
        &format!("/img/{}", name),
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fetched.as_ref(), TINY_PNG);
}

#[tokio::test]
async fn upload_token_mode_and_img_token() {
    let (cfg, _dir) = test_config(&[("IMAGE_UPLOAD_TOKEN", "sec-token-123")]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let payload = serde_json::json!({"name":"x.png","data":"aGk="});
    let (status, _, _) = call(
        router.clone(),
        Method::POST,
        "/img/upload",
        &[("content-type", "application/json")],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = call(
        router.clone(),
        Method::POST,
        "/img/upload",
        &[
            ("content-type", "application/json"),
            ("x-upload-token", "sec-token-123"),
        ],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Token mode: /img/token is not CORS-open and requires an owner path.
    let (status, headers, _) = call(router, Method::GET, "/img/token", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK, "oneshot peer is loopback => bound");
    assert!(headers.get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn img_token_open_store_shape() {
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, headers, body) = call(router, Method::GET, "/img/token", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_body(&body),
        serde_json::json!({"ok": true, "token": "", "auth": "disabled"})
    );
    assert!(headers.get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn oversize_upload_reports_json_413() {
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, _, body) = call(
        router,
        Method::POST,
        "/img/upload",
        &[
            ("content-type", "application/json"),
            ("content-length", "999999999"),
        ],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(json_body(&body)["error"]["message"].is_string());
}

// ---------------------------------------------------------------------------
// Diagnostics owner gate + userscript
// ---------------------------------------------------------------------------

#[tokio::test]
async fn debug_routes_are_owner_only_and_404_for_tunnelled_callers() {
    let (cfg, _dir) = test_config(&[]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));

    // Tunneled (X-Forwarded-For) callers get a 404, not a 403.
    for path in [
        "/debug/last",
        "/debug/config",
        "/debug/last401",
        "/debug/ping",
    ] {
        let (status, _, _) = call(
            router.clone(),
            Method::GET,
            path,
            &[("x-forwarded-for", "8.8.8.8")],
            Body::empty(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }

    // Direct loopback owner path works.
    let (status, _, body) = call(
        router.clone(),
        Method::GET,
        "/debug/config",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cfg_json = json_body(&body);
    assert_eq!(cfg_json["flags"]["MODEL_ROUTING"], false);
    assert!(cfg_json["upstreams"]["opencode"]["base"].is_string());
    assert!(cfg_json["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("ZEN_DEBUG_TOKEN")));

    // With a configured debug token, a remote caller can authenticate.
    let (cfg, _dir) = test_config(&[("ZEN_DEBUG_TOKEN", "dbg-token")]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, _, _) = call(
        router.clone(),
        Method::GET,
        "/debug/config",
        &[
            ("x-forwarded-for", "8.8.8.8"),
            ("x-zen-debug-token", "dbg-token"),
        ],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(
        router,
        Method::GET,
        "/debug/config",
        &[
            ("x-forwarded-for", "8.8.8.8"),
            ("x-zen-debug-token", "wrong"),
        ],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn userscript_is_served_from_env_file() {
    let dir = tempfile::tempdir().unwrap();
    let userscript = dir.path().join("script.user.js");
    std::fs::write(&userscript, "// ==UserScript==\n// zen\n").unwrap();
    let (cfg, _dir) = test_config(&[("USERSCRIPT_FILE", userscript.to_str().unwrap())]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, headers, body) =
        call(router, Method::GET, "/intake.user.js", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("javascript"));
    assert_eq!(body.as_ref(), b"// ==UserScript==\n// zen\n");
}

// ---------------------------------------------------------------------------
// Intake runs after routing, with an injectable fetcher
// ---------------------------------------------------------------------------

#[tokio::test]
async fn intake_attaches_images_only_after_successful_routing() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured.clone(),
        StatusCode::OK,
        "application/json",
        "{}",
    ))
    .await;
    let fetcher = Arc::new(MockFetcher::always_ok());
    let (cfg, _dir) = test_config(&[
        ("UPSTREAM_URL", &format!("http://{}/v1", addr)),
        ("IMAGE_INTAKE_MAX_IMAGES", "4"),
    ]);
    let router = public_router(state_with(cfg, fetcher.clone()));
    let payload = serde_json::json!({
        "model": "m",
        "messages": [
            {"role":"system","content":"card ![c](https://example.com/card.png)"},
            {"role":"user","content":"look ![cat](https://example.com/cat.png)"}
        ]
    });
    let (status, _, _) = call(
        router,
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("content-type", "application/json"),
        ],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fetcher.call_count(), 1, "only the user message is fetched");
    let requests = captured.requests.lock().unwrap();
    let seen: serde_json::Value = serde_json::from_slice(&requests[0].1).unwrap();
    // system message untouched, user message rewritten with an image part.
    assert!(seen["messages"][0]["content"].is_string());
    let parts = seen["messages"][1]["content"].as_array().unwrap();
    assert!(parts.iter().any(|p| p["type"] == "image_url"));
    assert!(parts.iter().any(|p| p["type"] == "text"));
}

// ---------------------------------------------------------------------------
// Admin plane
// ---------------------------------------------------------------------------

#[tokio::test]
async fn admin_panel_and_api_are_loopback_read_only() {
    let (cfg, _dir) = test_config(&[]);
    let state = state_with(cfg, Arc::new(MockFetcher::failing()));
    let router = admin_router(state);

    let (status, headers, body) =
        call(router.clone(), Method::GET, "/control", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
    assert!(body_text(&body).contains("JanitorAI"));
    assert!(headers.get("access-control-allow-origin").is_none());

    let (status, _, body) = call(
        router.clone(),
        Method::GET,
        "/api/state",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let state_json = json_body(&body);
    assert_eq!(state_json["ok"], true);
    assert_eq!(state_json["v"], zen_core::VERSION);
    assert!(state_json["slots"].as_array().unwrap().len() >= 4);

    let (status, _, body) = call(
        router.clone(),
        Method::GET,
        "/api/config",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_body(&body)["flags"]["MODEL_ROUTING"], false);

    let (status, _, body) = call(
        router.clone(),
        Method::GET,
        "/api/store",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(json_body(&body)["quota_bytes"].as_u64().unwrap() > 0);

    // CSRF guard on the only mutation endpoint.
    let (status, _, _) = call(
        router.clone(),
        Method::POST,
        "/api/doctor",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, body) = call(
        router,
        Method::POST,
        "/api/doctor",
        &[("x-zen-admin", "1")],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let report = json_body(&body);
    assert!(report["summary"]["total"].as_u64().unwrap() >= 5);
    assert_eq!(report["summary"]["failed"], 0);
}

#[tokio::test]
async fn admin_token_is_enforced_when_configured() {
    let (cfg, _dir) = test_config(&[("ZEN_ADMIN_TOKEN", "adm-token")]);
    let state = state_with(cfg, Arc::new(MockFetcher::failing()));
    let router = admin_router(state);
    let (status, _, _) = call(
        router.clone(),
        Method::GET,
        "/api/state",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        router.clone(),
        Method::GET,
        "/api/state",
        &[("x-zen-admin-token", "adm-token")],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn healthz_not_blocked_by_mock_upstream_counters() {
    // Guard against accidental network calls: a failing fetcher and no mock
    // upstream must still serve every metadata route.
    let (cfg, _dir) = test_config(&[]);
    let fetcher = Arc::new(MockFetcher::failing());
    let router = public_router(state_with(cfg, fetcher.clone()));
    for path in ["/healthz", "/capabilities", "/route/preview", "/"] {
        let (status, _, _) = call(router.clone(), Method::GET, path, &[], Body::empty()).await;
        assert!(status.is_success(), "{path}: {status}");
    }
    assert_eq!(fetcher.call_count(), 0);
}

#[tokio::test]
async fn upload_token_env_is_not_leaked_in_debug_config() {
    let (cfg, _dir) = test_config(&[("IMAGE_UPLOAD_TOKEN", "super-secret-token")]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, _, body) = call(router, Method::GET, "/debug/config", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    let text = body_text(&body);
    assert!(!text.contains("super-secret-token"), "{text}");
    assert_eq!(json_body(&body)["auth"]["token_configured"], true);
}

#[allow(dead_code)]
fn counter() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}

// ---------------------------------------------------------------------------
// Multimedia intake v1 (audio/files behind capability flags)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn capabilities_advertise_media_flags() {
    let (cfg, _dir) = test_config(&[("ZEN_MEDIA_AUDIO", "1"), ("ZEN_MEDIA_FILES", "1")]);
    let router = public_router(state_with(cfg, Arc::new(MockFetcher::failing())));
    let (status, _, body) = call(router, Method::GET, "/capabilities", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    let caps = json_body(&body);
    assert_eq!(caps["features"]["audio"], true);
    assert_eq!(caps["features"]["files"], true);
    assert_eq!(caps["limits"]["max_audio"], 1);
    assert_eq!(caps["limits"]["max_files"], 2);
}

#[tokio::test]
async fn media_intake_emits_parts_and_reports_skips() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured.clone(),
        StatusCode::OK,
        "application/json",
        "{}",
    ))
    .await;
    let fetcher = Arc::new(MockFetcher::always_ok());
    let (cfg, _dir) = test_config(&[
        ("UPSTREAM_URL", &format!("http://{}/v1", addr)),
        ("ZEN_MEDIA_AUDIO", "1"),
    ]);
    let router = public_router(state_with(cfg, fetcher.clone()));
    let payload = serde_json::json!({
        "model": "m",
        "messages": [
            {"role":"system","content":"[audio](https://example.com/system.wav) stays text"},
            {"role":"user","content":
                "listen [audio](https://example.com/voice.wav) and read [file:report.pdf](https://example.com/report.pdf)"}
        ]
    });
    let (status, headers, _) = call(
        router.clone(),
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("content-type", "application/json"),
        ],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Files are disabled by default: their skip reason must be reported.
    let skipped_header = headers
        .get("x-zen-intake-skipped")
        .expect("skip header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        skipped_header.contains("file=1(disabled)"),
        "{skipped_header}"
    );
    // Audio was converted; the file link stays visible.
    let seen: serde_json::Value = {
        let requests = captured.requests.lock().unwrap();
        serde_json::from_slice(&requests[0].1).unwrap()
    };
    let parts = seen["messages"][1]["content"].as_array().unwrap();
    assert!(parts.iter().any(|p| p["type"] == "input_audio"));
    assert!(
        seen["messages"][0]["content"].is_string(),
        "system untouched"
    );
    let text = parts
        .iter()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        text.contains("report.pdf"),
        "unsupported file link stays visible: {text}"
    );

    // The ring records the skip reasons and attached count.
    let last = state_entries(&router).await;
    assert_eq!(last.len(), 1);
    assert_eq!(last[0]["intake_images"], 1);
    assert!(last[0]["intake_skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s.as_str().unwrap().contains("file=1(disabled)")));
}

async fn state_entries(router: &Router) -> Vec<serde_json::Value> {
    let (status, _, body) = call(
        router.clone(),
        Method::GET,
        "/debug/last?n=5",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    json_body(&body)["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn media_disabled_never_fetches_and_keeps_text() {
    let captured = Captured::new();
    let addr = spawn_upstream(upstream_body_router(
        captured.clone(),
        StatusCode::OK,
        "application/json",
        "{}",
    ))
    .await;
    let fetcher = Arc::new(MockFetcher::always_ok());
    let (cfg, _dir) = test_config(&[("UPSTREAM_URL", &format!("http://{}/v1", addr))]);
    let router = public_router(state_with(cfg, fetcher.clone()));
    let payload = serde_json::json!({
        "model": "m",
        "messages": [{"role":"user","content":
            "[audio](https://example.com/voice.wav) [file](https://example.com/a.pdf)"}]
    });
    let (status, headers, _) = call(
        router,
        Method::POST,
        "/v1/chat/completions",
        &[
            ("authorization", "Bearer k"),
            ("content-type", "application/json"),
        ],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fetcher.call_count(), 0, "disabled capabilities never fetch");
    let skipped_header = headers
        .get("x-zen-intake-skipped")
        .expect("skip header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        skipped_header.contains("audio=1(disabled)"),
        "{skipped_header}"
    );
    assert!(
        skipped_header.contains("file=1(disabled)"),
        "{skipped_header}"
    );
    let requests = captured.requests.lock().unwrap();
    let seen: serde_json::Value = serde_json::from_slice(&requests[0].1).unwrap();
    assert!(seen["messages"][0]["content"].is_string());
}

// ---------------------------------------------------------------------------
// Store dedupe integration
// ---------------------------------------------------------------------------

#[tokio::test]
async fn store_deduplicates_identical_uploads() {
    use base64::Engine;
    let (cfg, _dir) = test_config(&[]);
    let state = state_with(cfg, Arc::new(MockFetcher::failing()));
    let router = public_router(state.clone());
    let b64 = base64::engine::general_purpose::STANDARD.encode(TINY_PNG);
    let payload = serde_json::json!({"name": "one.png", "data": b64});
    let (status, _, body) = call(
        router.clone(),
        Method::POST,
        "/img/upload",
        &[("content-type", "application/json")],
        serde_json::to_vec(&payload).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let first = json_body(&body);
    assert_eq!(first["deduped"], false);
    let (status, _, body) = call(
        router.clone(),
        Method::POST,
        "/img/upload",
        &[("content-type", "application/json")],
        serde_json::to_vec(&serde_json::json!({"name": "copy.png", "data": b64})).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let second = json_body(&body);
    assert_eq!(second["deduped"], true);
    assert_eq!(
        second["id"], first["id"],
        "same alias/URL for identical bytes"
    );
    let store = state.store.dedupe_stats();
    assert_eq!(store.hits, 1);
    assert!(store.saved_bytes > 0);
}

#[tokio::test]
async fn admin_store_and_captures_endpoints_exist() {
    let (cfg, _dir) = test_config(&[]);
    let state = state_with(cfg, Arc::new(MockFetcher::failing()));
    let router = admin_router(state);
    let (status, _, body) = call(
        router.clone(),
        Method::GET,
        "/api/store",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let store = json_body(&body);
    assert!(store["dedupe"].is_object());
    let (status, _, body) = call(router, Method::GET, "/api/captures", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(json_body(&body)["captures"].is_array());
}
