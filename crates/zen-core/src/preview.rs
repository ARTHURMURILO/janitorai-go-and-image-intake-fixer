//! Dry-run routing preview (`POST/GET /route/preview`).
//!
//! Never forwards and never echoes secrets: it returns the slot, the upstream
//! suffix, the reason, model facts, a key fingerprint and human warnings.

use http::HeaderMap;
use serde_json::{json, Value};

use crate::config::Config;
use crate::diagnostics::{body_facts, key_fingerprint};
use crate::routing::{model_prefix_hit, resolve_route};
use crate::session::bearer_token;

/// The parsed parts of a `/route/preview` request payload (public harness
/// shape, ported from Python `_preview_from_request`).
pub struct PreviewInput {
    pub path: String,
    pub method: String,
    pub body: Vec<u8>,
    pub auth: String,
    pub headers: HeaderMap,
}

/// Parse the preview payload. Accepts `{path, method, model, headers,
/// authorization, body, messages, stream}`.
pub fn preview_input_from_payload(payload: &Value) -> PreviewInput {
    let path = payload
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("/v1/chat/completions")
        .to_string();
    let method = payload
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("POST")
        .to_ascii_uppercase();
    let model = payload
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    let mut headers = HeaderMap::new();
    if let Some(Value::Object(hdrs)) = payload.get("headers") {
        for (name, value) in hdrs {
            if let (Ok(name), Some(value)) = (
                http::HeaderName::from_bytes(name.as_bytes()),
                value.as_str(),
            ) {
                if let Ok(value) = http::HeaderValue::from_str(value) {
                    headers.insert(name, value);
                }
            }
        }
    }
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string())
        .or_else(|| {
            payload
                .get("authorization")
                .and_then(|v| v.as_str())
                .map(|v| v.to_string())
        })
        .unwrap_or_default();

    let body = match payload.get("body") {
        Some(Value::Object(obj)) => serde_json::to_vec(obj).unwrap_or_default(),
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        _ => {
            let messages = payload
                .get("messages")
                .and_then(|m| m.as_array())
                .filter(|m| !m.is_empty())
                .cloned()
                .unwrap_or_else(|| vec![json!({"role": "user", "content": "ping"})]);
            serde_json::to_vec(&json!({
                "model": model,
                "messages": messages,
                "stream": payload.get("stream").and_then(|s| s.as_bool()).unwrap_or(false),
            }))
            .unwrap_or_default()
        }
    };

    PreviewInput {
        path,
        method,
        body,
        auth,
        headers,
    }
}

/// Dry-run a routing decision, returning the public preview JSON.
pub fn preview_route(cfg: &Config, input: &PreviewInput) -> Value {
    let slot = resolve_route(
        cfg,
        &input.path,
        &input.method,
        &input.auth,
        &input.headers,
        &input.body,
    );
    let (model, stream, nmsg) = body_facts(&input.body);
    let key_fp = key_fingerprint(&input.auth);
    let model_match = model_prefix_hit(cfg, &model);

    let mut warnings: Vec<String> = Vec::new();
    if let Some((mslot, mprefix)) = &model_match {
        let selected = slot.as_ref().map(|d| d.slot.as_str()).unwrap_or("");
        if !cfg.model_routing && selected != mslot {
            let paths = cfg
                .slot(mslot)
                .map(|s| s.paths.first().cloned().unwrap_or_default())
                .unwrap_or_default();
            warnings.push(format!(
                "model '{}' matches the '{}' slot's model prefix '{}', but model-name routing is disabled; this request goes to '{}'. Use an explicit path like {}/v1 if you meant '{}'.",
                model,
                mslot,
                mprefix,
                if selected.is_empty() {
                    cfg.default_provider.as_str()
                } else {
                    selected
                },
                paths,
                mslot
            ));
        }
        if cfg.model_routing && selected == mslot {
            warnings.push(format!(
                "model-name self-routing is ON and selected '{}' because the model starts with '{}'. A key for a different provider will 401 here.",
                mslot, mprefix
            ));
        }
    }
    if !input.auth.is_empty() && bearer_token(&input.auth).is_empty() {
        warnings.push("Authorization header is present but not a bearer token".to_string());
    }
    if slot.is_none() {
        warnings.push("no route matches this path/method".to_string());
    }

    json!({
        "ok": slot.is_some(),
        "path": input.path,
        "method": input.method,
        "slot": slot.as_ref().map(|d| d.slot.clone()),
        "upstream_suffix": slot.as_ref().map(|d| d.upstream_suffix.clone()),
        "reason": slot.as_ref().map(|d| d.reason.clone()),
        "model": model,
        "stream": stream,
        "messages": nmsg,
        "key_fp": key_fp,
        "model_routing": cfg.model_routing,
        "model_prefix_match": model_match.map(|(slot, prefix)| json!({"slot": slot, "prefix": prefix})),
        "warnings": warnings,
    })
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

    fn preview(payload: Value) -> Value {
        let c = cfg(&[]);
        let input = preview_input_from_payload(&payload);
        preview_route(&c, &input)
    }

    #[test]
    fn preview_default_v1_slot() {
        let out = preview(json!({"path": "/v1/chat/completions", "model": "gpt-x",
                                 "authorization": "Bearer sk-testkey-123456"}));
        assert_eq!(out["ok"], true);
        assert_eq!(out["slot"], "opencode");
        assert_eq!(out["reason"], "default");
        assert_eq!(out["upstream_suffix"], "/chat/completions");
        assert_eq!(out["model"], "gpt-x");
        assert_eq!(out["model_routing"], false);
        assert!(out["warnings"].as_array().unwrap().is_empty());
        assert_ne!(out["key_fp"], "none");
    }

    #[test]
    fn preview_warns_on_model_prefix_when_routing_disabled() {
        let out = preview(json!({"path": "/v1/chat/completions",
                                 "model": "MiMo-V2.6-Flash"}));
        assert_eq!(out["slot"], "opencode");
        let warnings = out["warnings"].as_array().unwrap();
        assert!(!warnings.is_empty());
        let joined = warnings
            .iter()
            .map(|w| w.as_str().unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(joined.contains("xiaomi"), "{joined}");
        assert!(
            joined.contains("model-name routing is disabled"),
            "{joined}"
        );
        assert_eq!(
            out["model_prefix_match"],
            json!({"slot": "xiaomi", "prefix": "mimo"})
        );
    }

    #[test]
    fn preview_opt_in_model_routing_warning() {
        let c = cfg(&[("ZEN_MODEL_ROUTING", "1")]);
        let input = preview_input_from_payload(&json!({"path": "/v1/chat/completions",
                                                       "model": "mimo-v2.6-flash"}));
        let out = preview_route(&c, &input);
        assert_eq!(out["slot"], "xiaomi");
        let joined = out["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w.as_str().unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(joined.contains("self-routing is ON"), "{joined}");
    }

    #[test]
    fn preview_unroutable_path() {
        let out = preview(json!({"path": "/not-an-api/chat/completions"}));
        assert_eq!(out["ok"], false);
        assert!(out["slot"].is_null());
        assert!(out["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or_default().contains("no route matches")));
    }

    #[test]
    fn preview_never_echoes_the_key() {
        let out = preview(json!({"path": "/v1/chat/completions",
                                 "authorization": "Bearer sk-secret-key-999"}));
        let text = serde_json::to_string(&out).unwrap();
        assert!(!text.contains("sk-secret-key-999"), "{text}");
        assert_eq!(out["key_fp"].as_str().unwrap().len(), 8);
    }

    #[test]
    fn preview_header_routing() {
        let out = preview(json!({
            "path": "/v1/chat/completions",
            "headers": {"X-Upstream": "deepseek"}
        }));
        assert_eq!(out["slot"], "deepseek");
        assert_eq!(out["reason"], "header:x-upstream");
    }

    #[test]
    fn preview_body_object_and_messages_forms() {
        let out = preview(json!({
            "path": "/v1/chat/completions",
            "body": {"model": "deepseek-chat", "messages": [{"role": "user", "content": "x"}]}
        }));
        assert_eq!(out["model"], "deepseek-chat");

        let out = preview(json!({
            "path": "/v1/chat/completions",
            "model": "m",
            "messages": [{"role": "user", "content": "x"}],
            "stream": true
        }));
        assert_eq!(out["messages"], 1);
        assert_eq!(out["stream"], true);
    }
}
