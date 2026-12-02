//! Routing: provider registry aliases, API path stripping, and the
//! `RouteDecision { slot, upstream_suffix, reason }` that makes every routing
//! choice explainable.
//!
//! Precedence (ported from bridge 2.10, and the fix for the 2026-12-02 401):
//! explicit path prefix > `X-Upstream`/`X-Zen-Upstream` header > API key
//! prefix > model-name prefix (OPT-IN ONLY, default off) > default provider.

use http::HeaderMap;
use serde::Serialize;

use crate::config::Config;
use crate::session::bearer_token;

/// A first-class routing decision. `reason` is stable diagnostic text and is
/// reused verbatim in logs, `X-Zen-Route-Reason` and error hints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RouteDecision {
    pub slot: String,
    pub upstream_suffix: String,
    pub reason: String,
}

impl RouteDecision {
    pub fn new(
        slot: impl Into<String>,
        suffix: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            slot: slot.into(),
            upstream_suffix: suffix.into(),
            reason: reason.into(),
        }
    }
}

/// Normalise a public path to a leading-slash form. Python's Flask catch-all
/// hands `resolve_route` a path *without* the leading slash; v3 normalises and
/// documents it (the old convention was a foot-gun).
pub fn normalize_path(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{}", path)
    }
}

/// True if the body looks like a chat-completions payload (has a `messages`
/// list). Mirrors `looks_like_chat_request`.
pub fn looks_like_chat_request(body: &[u8]) -> bool {
    if body.is_empty() {
        return false;
    }
    match serde_json::from_slice::<serde_json::Value>(body) {
        Ok(serde_json::Value::Object(obj)) => {
            obj.get("messages").map(|m| m.is_array()).unwrap_or(false)
        }
        _ => false,
    }
}

fn is_post(method: &str) -> bool {
    method.eq_ignore_ascii_case("POST")
}

/// Map a public path onto an upstream suffix, ignoring which provider it is.
///
/// ```text
/// /v1/chat/completions -> /chat/completions
/// /zen/go/v1/models    -> /models
/// /models              -> /models   (bare, misconfiguration tolerance)
/// POST /v1 (chat body) -> /chat/completions
/// POST /                 -> /chat/completions   (bare root, chat body)
/// ```
pub fn strip_api_prefix(full: &str, method: &str, body: &[u8]) -> Option<String> {
    let full = normalize_path(full);
    if full == "/" {
        if is_post(method) && looks_like_chat_request(body) {
            return Some("/chat/completions".to_string());
        }
        return None;
    }
    for prefix in ["/zen/go/v1", "/zen/v1", "/v1"] {
        if full == prefix {
            if is_post(method) && looks_like_chat_request(body) {
                return Some("/chat/completions".to_string());
            }
            return Some("/".to_string());
        }
        if let Some(rest) = full.strip_prefix(prefix) {
            if let Some(rest) = rest.strip_prefix('/') {
                if !rest.is_empty() {
                    return Some(format!("/{}", rest));
                }
            }
        }
    }
    if full == "/models"
        || full == "/chat/completions"
        || full == "/responses"
        || full == "/messages"
    {
        return Some(full);
    }
    if full.starts_with("/models/")
        || full.starts_with("/chat/")
        || full.starts_with("/responses/")
        || full.starts_with("/messages/")
    {
        return Some(full);
    }
    None
}

/// (slot, prefix) whose configured model prefix matches this model name.
pub fn model_prefix_hit(cfg: &Config, model: &str) -> Option<(String, String)> {
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() {
        return None;
    }
    for slot in &cfg.upstreams {
        for prefix in &slot.model_prefixes {
            if m.starts_with(prefix) {
                return Some((slot.name.clone(), prefix.clone()));
            }
        }
    }
    None
}

fn header_slot(headers: &HeaderMap) -> Option<String> {
    for name in ["x-upstream", "x-zen-upstream"] {
        if let Some(v) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let candidate = v.trim().to_ascii_lowercase();
            if !candidate.is_empty() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Resolve a request to a provider slot, preserving bridge-2.10 precedence.
pub fn resolve_route(
    cfg: &Config,
    path: &str,
    method: &str,
    auth: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Option<RouteDecision> {
    let full = normalize_path(path);

    // 1. Explicit provider path prefix: /hemmingway/v1/chat/completions.
    for slot in &cfg.upstreams {
        for p in &slot.paths {
            let matches = full == *p || full.starts_with(&format!("{}/", p));
            if !matches {
                continue;
            }
            let rest = &full[p.len()..];
            let rest = if rest.is_empty() { "/" } else { rest };
            if let Some(suffix) = strip_api_prefix(rest, method, body) {
                return Some(RouteDecision::new(
                    slot.name.clone(),
                    suffix,
                    format!("path:{}", p),
                ));
            }
        }
    }

    // 2. Explicit header, e.g. `X-Upstream: hemmingway`.
    if let Some(candidate) = header_slot(headers) {
        if cfg.slot(&candidate).is_some() {
            if let Some(suffix) = strip_api_prefix(&full, method, body) {
                return Some(RouteDecision::new(candidate, suffix, "header:x-upstream"));
            }
        }
    }

    // 3. API key prefix (only hemmingway ships one).
    let token = bearer_token(auth);
    for slot in &cfg.upstreams {
        if let Some(prefix) = &slot.key_prefix {
            if token.starts_with(prefix.as_str()) {
                if let Some(suffix) = strip_api_prefix(&full, method, body) {
                    return Some(RouteDecision::new(
                        slot.name.clone(),
                        suffix,
                        format!("key-prefix:{}", prefix),
                    ));
                }
            }
        }
    }

    // 4. Model name — OPT-IN ONLY. Gateways serve other vendors' model names,
    //    which is exactly what caused the 2026-12-02 wrong-slot 401.
    if cfg.model_routing && !body.is_empty() {
        if let Ok(serde_json::Value::Object(obj)) =
            serde_json::from_slice::<serde_json::Value>(body)
        {
            let model = obj
                .get("model")
                .and_then(|m| m.as_str())
                .unwrap_or_default()
                .to_string();
            if let Some((slot, prefix)) = model_prefix_hit(cfg, &model) {
                if let Some(suffix) = strip_api_prefix(&full, method, body) {
                    return Some(RouteDecision::new(
                        slot,
                        suffix,
                        format!("model-prefix:{}", prefix),
                    ));
                }
            }
        }
    }

    // 5. Default provider.
    strip_api_prefix(&full, method, body)
        .map(|suffix| RouteDecision::new(&cfg.default_provider, suffix, "default"))
}

/// Optional slot override by header name only (used by the doctor/UI).
pub fn slot_names(cfg: &Config) -> Vec<String> {
    cfg.upstreams.iter().map(|s| s.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Config {
        let mut map = HashMap::new();
        map.insert("HOME".to_string(), "/tmp/zen-home".to_string());
        for (k, v) in pairs {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Config::from_map(&map).expect("config")
    }

    fn empty_headers() -> HeaderMap {
        HeaderMap::new()
    }

    const CHAT: &[u8] = br#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#;

    #[test]
    fn strip_api_prefix_table() {
        let cases = [
            ("/v1/chat/completions", "POST", Some("/chat/completions")),
            (
                "/zen/v1/chat/completions",
                "POST",
                Some("/chat/completions"),
            ),
            ("/zen/go/v1/models", "GET", Some("/models")),
            ("/v1/models", "GET", Some("/models")),
            ("/models", "GET", Some("/models")),
            ("/models/x", "GET", Some("/models/x")),
            ("/chat/completions", "POST", Some("/chat/completions")),
            ("/responses", "POST", Some("/responses")),
            ("/messages", "POST", Some("/messages")),
            ("/v1", "GET", Some("/")),
            ("/v1", "POST", Some("/chat/completions")),
            ("/", "POST", Some("/chat/completions")),
            ("/not-an-api", "POST", None),
            ("/zen", "GET", None),
        ];
        for (path, method, want) in cases {
            assert_eq!(
                strip_api_prefix(path, method, CHAT),
                want.map(|s| s.to_string()),
                "path {path} method {method}"
            );
        }
    }

    #[test]
    fn route_precedence_path_header_key_model_default() {
        let c = cfg(&[]);
        let h = empty_headers();

        // path wins over everything below it
        let d = resolve_route(&c, "/xiaomi/v1/chat/completions", "POST", "", &h, CHAT).unwrap();
        assert_eq!(
            (d.slot.as_str(), d.reason.as_str()),
            ("xiaomi", "path:/xiaomi")
        );

        // header
        let mut h = HeaderMap::new();
        h.insert("x-upstream", "deepseek".parse().unwrap());
        let d = resolve_route(&c, "/v1/chat/completions", "POST", "", &h, CHAT).unwrap();
        assert_eq!(
            (d.slot.as_str(), d.reason.as_str()),
            ("deepseek", "header:x-upstream")
        );

        // header must be a known slot, else fall through to default
        let mut bad = HeaderMap::new();
        bad.insert("x-upstream", "openai".parse().unwrap());
        let d = resolve_route(&c, "/v1/chat/completions", "POST", "", &bad, CHAT).unwrap();
        assert_eq!(d.reason, "default");

        // key prefix
        let d = resolve_route(
            &c,
            "/v1/chat/completions",
            "POST",
            "Bearer hemmingway_live_abc",
            &empty_headers(),
            CHAT,
        )
        .unwrap();
        assert_eq!(d.slot, "hemmingway");
        assert_eq!(d.reason, "key-prefix:hemmingway_live_");

        // default
        let d = resolve_route(
            &c,
            "/v1/chat/completions",
            "POST",
            "Bearer sk-x",
            &empty_headers(),
            CHAT,
        )
        .unwrap();
        assert_eq!(
            (d.slot.as_str(), d.reason.as_str()),
            ("opencode", "default")
        );
        assert_eq!(d.upstream_suffix, "/chat/completions");
    }

    #[test]
    fn model_routing_off_regression_mimo_on_v1_stays_opencode() {
        let c = cfg(&[]);
        assert!(!c.model_routing);
        let body = br#"{"model":"MiMo-V2.6-Flash","messages":[]}"#;
        let d = resolve_route(
            &c,
            "/v1/chat/completions",
            "POST",
            "Bearer sk-opencode",
            &empty_headers(),
            body,
        )
        .unwrap();
        assert_eq!(d.slot, "opencode", "the 2026-12-02 401 regression");
        assert_eq!(d.reason, "default");

        // deepseek / hemmingway model names must not hijack either
        for model in ["deepseek-v4.1-flash", "hemmingway-1.5", "xiaomi-v2"] {
            let body = format!(r#"{{"model":"{}","messages":[]}}"#, model);
            let d = resolve_route(
                &c,
                "/v1/chat/completions",
                "POST",
                "Bearer sk-opencode",
                &empty_headers(),
                body.as_bytes(),
            )
            .unwrap();
            assert_eq!(d.slot, "opencode", "model {model}");
        }
    }

    #[test]
    fn model_routing_opt_in_still_works() {
        let c = cfg(&[("ZEN_MODEL_ROUTING", "1")]);
        let body = br#"{"model":"MiMo-V2.6-Flash","messages":[]}"#;
        let d = resolve_route(
            &c,
            "/v1/chat/completions",
            "POST",
            "",
            &empty_headers(),
            body,
        )
        .unwrap();
        assert_eq!(d.slot, "xiaomi");
        assert_eq!(d.reason, "model-prefix:mimo");
    }

    #[test]
    fn explicit_path_beats_model_routing_even_when_enabled() {
        let c = cfg(&[("ZEN_MODEL_ROUTING", "1")]);
        let body = br#"{"model":"MiMo-V2.6-Flash","messages":[]}"#;
        let d = resolve_route(
            &c,
            "/deepseek/v1/chat/completions",
            "POST",
            "",
            &empty_headers(),
            body,
        )
        .unwrap();
        assert_eq!(d.slot, "deepseek");
        assert_eq!(d.reason, "path:/deepseek");
    }

    #[test]
    fn custom_slot_paths_exist_only_when_configured() {
        let c = cfg(&[]);
        assert!(
            resolve_route(
                &c,
                "/custom1/v1/chat/completions",
                "POST",
                "",
                &empty_headers(),
                CHAT
            )
            .is_none(),
            "unset custom slot must 404"
        );
        let c = cfg(&[("CUSTOM1_URL", "https://c1.example/v1")]);
        let d = resolve_route(
            &c,
            "/c1/v1/chat/completions",
            "POST",
            "",
            &empty_headers(),
            CHAT,
        )
        .unwrap();
        assert_eq!(d.slot, "custom1");
        assert_eq!(d.reason, "path:/c1");
    }

    #[test]
    fn bare_slot_root_posts_chat_completions() {
        let c = cfg(&[]);
        let d = resolve_route(&c, "/xiaomi", "POST", "", &empty_headers(), CHAT).unwrap();
        assert_eq!(d.slot, "xiaomi");
        assert_eq!(d.upstream_suffix, "/chat/completions");
    }

    #[test]
    fn unroutable_paths_are_rejected() {
        let c = cfg(&[]);
        assert!(resolve_route(
            &c,
            "/not-an-api/chat/completions",
            "POST",
            "",
            &empty_headers(),
            CHAT
        )
        .is_none());
        // Any /v1/* path passes through (Python parity); only non-API roots 404.
        let d = resolve_route(&c, "/v1/files", "GET", "", &empty_headers(), CHAT).unwrap();
        assert_eq!(d.upstream_suffix, "/files");
    }

    #[test]
    fn normalize_path_convention() {
        assert_eq!(
            normalize_path("v1/chat/completions"),
            "/v1/chat/completions"
        );
        assert_eq!(
            normalize_path("/v1/chat/completions"),
            "/v1/chat/completions"
        );
        assert_eq!(normalize_path(""), "/");
    }
}
