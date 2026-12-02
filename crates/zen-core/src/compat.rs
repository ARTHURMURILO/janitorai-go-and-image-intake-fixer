//! Per-provider chat-body compatibility shims.
//!
//! JanitorAI sends a fairly generic OpenAI Chat Completions body. Some
//! providers in the route table are stricter than OpenAI; without a shim the
//! bridge would forward their `400 unsupported_*` straight into the chat.
//!
//! Profiles are opt-in per slot (`SlotConfig.compat`):
//!
//! * `subq` — SubQ Savant (docs.subq.ai): temperature fixed at `1`; rejects
//!   `logprobs`/`top_logprobs`/`logit_bias`/`audio`/`modalities`/
//!   `web_search_options`/legacy `functions`; `reasoning_effort: "none"` is
//!   rejected; chat image parts must be inline `data:` URLs; audio and
//!   non-PDF file parts are rejected.
//! * `inferx` — InferX's OpenAI-compatible, vLLM-backed endpoints: vLLM chat
//!   templates do not know the `developer` role, use `max_tokens` (not
//!   `max_completion_tokens`), and DeepSeek/GLM thinking is toggled through
//!   `chat_template_kwargs.thinking.enabled` rather than `reasoning_effort`
//!   (streams reasoning as `delta.reasoning`).
//!
//! Every rewrite is recorded as a note so `/debug/*` and `X-Zen-Compat` can
//! explain exactly what the bridge changed.

use serde_json::{json, Map, Value};

use crate::config::SlotConfig;

/// Apply the slot's quirk profile to a chat-completions JSON body.
///
/// Returns the (possibly rewritten) body and human-readable notes. A body
/// that is not a JSON object, or a slot without a profile, is returned
/// untouched.
pub fn adapt_body(slot: &SlotConfig, body: &[u8]) -> (Vec<u8>, Vec<String>) {
    let Some(profile) = slot.compat.as_deref() else {
        return (body.to_vec(), Vec::new());
    };
    if body.is_empty() {
        return (body.to_vec(), Vec::new());
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(body) else {
        return (body.to_vec(), Vec::new());
    };
    let Some(obj) = value.as_object_mut() else {
        return (body.to_vec(), Vec::new());
    };
    let mut notes = Vec::new();
    match profile {
        "subq" => adapt_subq(obj, &mut notes),
        "inferx" => adapt_inferx(obj, &mut notes),
        _ => {}
    }
    if notes.is_empty() {
        return (body.to_vec(), notes);
    }
    match serde_json::to_vec(&value) {
        Ok(rewritten) => (rewritten, notes),
        Err(_) => (body.to_vec(), Vec::new()),
    }
}

fn text_part(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

// ---------------------------------------------------------------------------
// SubQ
// ---------------------------------------------------------------------------

fn adapt_subq(obj: &mut Map<String, Value>, notes: &mut Vec<String>) {
    // SubQ samples at temperature 1 only; omit it or send exactly 1.
    match obj.get("temperature") {
        None => {}
        Some(Value::Number(n)) if n.as_f64() == Some(1.0) => {}
        Some(_) => {
            obj.insert("temperature".to_string(), Value::from(1));
            notes.push("subq:temperature=1".to_string());
        }
    }

    // Parameters that exist in OpenAI-compatible bodies but are rejected by
    // SubQ's Chat Completions endpoint.
    for key in [
        "logprobs",
        "top_logprobs",
        "logit_bias",
        "web_search_options",
        "functions",
        "function_call",
        "audio",
        "modalities",
    ] {
        if obj.remove(key).is_some() {
            notes.push(format!("subq:dropped-{key}"));
        }
    }

    // SubQ documents `max_tokens` (max_completion_tokens is not accepted).
    if let Some(v) = obj.remove("max_completion_tokens") {
        if !obj.contains_key("max_tokens") {
            obj.insert("max_tokens".to_string(), v);
        }
        notes.push("subq:max_completion_tokens->max_tokens".to_string());
    }
    if let Some(Value::Number(n)) = obj.get("max_tokens") {
        if n.as_i64().map(|v| v < 1).unwrap_or(false) {
            obj.insert("max_tokens".to_string(), Value::from(1));
            notes.push("subq:max_tokens-min-1".to_string());
        }
    }

    // Reasoning cannot be turned off. `none` is rejected; map it to `low`.
    if let Some(Value::String(effort)) = obj.get("reasoning_effort") {
        if effort.eq_ignore_ascii_case("none")
            || effort.eq_ignore_ascii_case("off")
            || effort.eq_ignore_ascii_case("disabled")
        {
            obj.insert("reasoning_effort".to_string(), Value::from("low"));
            notes.push("subq:reasoning-none->low".to_string());
        }
    }
    if let Some(Value::Object(reasoning)) = obj.get("reasoning") {
        let disabled = reasoning.get("enabled").and_then(|v| v.as_bool()) == Some(false)
            || reasoning
                .get("effort")
                .and_then(|v| v.as_str())
                .map(|e| e.eq_ignore_ascii_case("none"))
                .unwrap_or(false);
        if disabled {
            obj.remove("reasoning");
            notes.push("subq:dropped-disabled-reasoning-object".to_string());
        }
    }

    sanitize_subq_messages(obj, notes);
}

fn sanitize_subq_messages(obj: &mut Map<String, Value>, notes: &mut Vec<String>) {
    let Some(Value::Array(messages)) = obj.get_mut("messages") else {
        return;
    };
    for message in messages.iter_mut() {
        let Some(content) = message.get_mut("content").and_then(|c| c.as_array_mut()) else {
            continue;
        };
        for part in content.iter_mut() {
            let replacement = {
                let Some(obj) = part.as_object() else {
                    continue;
                };
                match obj.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "image_url" => {
                        let url = obj
                            .get("image_url")
                            .and_then(|v| v.get("url"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if url.to_ascii_lowercase().starts_with("data:") {
                            None
                        } else {
                            Some((
                                "[image omitted: SubQ chat accepts inline image data only]",
                                "subq:dropped-remote-image",
                            ))
                        }
                    }
                    "input_audio" => Some((
                        "[audio omitted: SubQ chat does not accept audio input]",
                        "subq:dropped-audio",
                    )),
                    "file" => {
                        let file = obj.get("file").cloned().unwrap_or(Value::Null);
                        let has_file_id = file
                            .get("file_id")
                            .and_then(|v| v.as_str())
                            .map(|v| !v.is_empty())
                            .unwrap_or(false);
                        let data = file.get("file_data").and_then(|v| v.as_str()).unwrap_or("");
                        if has_file_id
                            || data
                                .to_ascii_lowercase()
                                .starts_with("data:application/pdf")
                        {
                            None
                        } else {
                            Some((
                                "[file omitted: SubQ chat accepts PDF file parts only]",
                                "subq:dropped-non-pdf-file",
                            ))
                        }
                    }
                    _ => None,
                }
            };
            if let Some((text, note)) = replacement {
                *part = text_part(text);
                notes.push(note.to_string());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// InferX (vLLM)
// ---------------------------------------------------------------------------

fn adapt_inferx(obj: &mut Map<String, Value>, notes: &mut Vec<String>) {
    // vLLM chat templates generally reject unknown roles.
    if let Some(Value::Array(messages)) = obj.get_mut("messages") {
        for message in messages.iter_mut() {
            let is_developer = message
                .get("role")
                .and_then(|v| v.as_str())
                .map(|r| r.eq_ignore_ascii_case("developer"))
                .unwrap_or(false);
            if is_developer {
                if let Some(map) = message.as_object_mut() {
                    map.insert("role".to_string(), Value::from("system"));
                    notes.push("inferx:developer->system".to_string());
                }
            }
        }
    }

    // vLLM reads `max_tokens`; `max_completion_tokens` is not part of its
    // request schema (the pi/OpenCode compatibility shim does the same).
    if let Some(v) = obj.remove("max_completion_tokens") {
        if !obj.contains_key("max_tokens") {
            obj.insert("max_tokens".to_string(), v);
        }
        notes.push("inferx:max_completion_tokens->max_tokens".to_string());
    }

    // Thinking control: InferX's DeepSeek/GLM serving uses
    // `chat_template_kwargs.thinking.enabled`. Take the first thinking signal
    // JanitorAI/OpenAI clients send, translate it, and drop the fields vLLM
    // would not understand.
    let model = obj
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut thinking: Option<bool> = None;
    if let Some(v) = obj.remove("thinking") {
        thinking = v
            .as_bool()
            .or_else(|| v.get("enabled").and_then(|e| e.as_bool()));
        notes.push("inferx:dropped-thinking-field".to_string());
    }
    if let Some(v) = obj.remove("reasoning_effort") {
        if thinking.is_none() {
            thinking = v.as_str().map(|e| {
                !matches!(
                    e.to_ascii_lowercase().as_str(),
                    "none" | "off" | "disabled" | "minimal"
                )
            });
        }
        notes.push("inferx:dropped-reasoning_effort".to_string());
    }
    if let Some(v) = obj.remove("reasoning") {
        if thinking.is_none() {
            thinking = v.get("enabled").and_then(|e| e.as_bool());
        }
        notes.push("inferx:dropped-reasoning-object".to_string());
    }
    if let Some(enabled) = thinking {
        let is_thinking_family = model.starts_with("deepseek") || model.starts_with("glm");
        if is_thinking_family {
            let kwargs = obj
                .entry("chat_template_kwargs".to_string())
                .or_insert_with(|| json!({}));
            if let Some(map) = kwargs.as_object_mut() {
                let thinking_obj = map
                    .entry("thinking".to_string())
                    .or_insert_with(|| json!({}));
                if let Some(t) = thinking_obj.as_object_mut() {
                    t.insert("enabled".to_string(), Value::Bool(enabled));
                    notes.push(format!("inferx:thinking.enabled={enabled}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, SlotConfig};
    use std::collections::HashMap;

    fn slot(name: &str) -> SlotConfig {
        let mut map = HashMap::new();
        map.insert("HOME".to_string(), "/tmp/zen-home".to_string());
        Config::from_map(&map)
            .expect("config")
            .slot(name)
            .expect("slot")
            .clone()
    }

    fn body(v: Value) -> Vec<u8> {
        serde_json::to_vec(&v).unwrap()
    }

    fn parse(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn slots_declare_their_compat_profile() {
        assert_eq!(slot("subq").compat.as_deref(), Some("subq"));
        assert_eq!(slot("inferx").compat.as_deref(), Some("inferx"));
        assert_eq!(slot("opencode").compat, None);
        assert_eq!(slot("deepseek").compat, None);
    }

    #[test]
    fn unrelated_slot_is_untouched() {
        let raw = body(json!({"model": "m", "messages": [], "temperature": 0.2}));
        let (out, notes) = adapt_body(&slot("opencode"), &raw);
        assert_eq!(out, raw);
        assert!(notes.is_empty());
    }

    #[test]
    fn subq_fixes_temperature_and_rejected_params() {
        let raw = body(json!({
            "model": "subq-savant-1.4",
            "temperature": 0.3,
            "top_p": 0.9,
            "logprobs": true,
            "top_logprobs": 4,
            "logit_bias": {"1": 1},
            "web_search_options": {},
            "functions": [],
            "function_call": "auto",
            "audio": {},
            "modalities": ["text", "audio"],
            "max_completion_tokens": 0,
            "reasoning_effort": "none",
            "messages": [{"role": "user", "content": "hi"}]
        }));
        let (out, notes) = adapt_body(&slot("subq"), &raw);
        let v = parse(&out);
        assert_eq!(v["temperature"], 1);
        assert_eq!(v["top_p"], 0.9, "allowed params survive");
        for k in [
            "logprobs",
            "top_logprobs",
            "logit_bias",
            "web_search_options",
            "functions",
            "function_call",
            "audio",
            "modalities",
            "max_completion_tokens",
        ] {
            assert!(v.get(k).is_none(), "{k} must be dropped");
        }
        assert_eq!(v["max_tokens"], 1, "moved + floor");
        assert_eq!(v["reasoning_effort"], "low");
        assert!(notes.iter().any(|n| n.contains("temperature")));
        assert!(notes.iter().any(|n| n.contains("max_completion_tokens")));
    }

    #[test]
    fn subq_omitted_temperature_is_left_alone() {
        let raw = body(json!({"model": "subq", "messages": [{"role": "user", "content": "hi"}]}));
        let (out, notes) = adapt_body(&slot("subq"), &raw);
        assert!(parse(&out).get("temperature").is_none());
        assert!(notes.is_empty());
    }

    #[test]
    fn subq_keeps_inline_images_and_replaces_remote_parts() {
        let raw = body(json!({
            "model": "subq-savant-1.4",
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
                {"type": "input_audio", "input_audio": {"data": "AA", "format": "wav"}},
                {"type": "file", "file": {"file_data": "data:application/pdf;base64,JVBER"}},
                {"type": "file", "file": {"file_data": "data:text/plain;base64,aGk="}}
            ]}]
        }));
        let (out, _) = adapt_body(&slot("subq"), &raw);
        let v = parse(&out);
        let parts = v["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts[1]["type"], "text");
        assert!(parts[1]["text"].as_str().unwrap().contains("omitted"));
        assert_eq!(parts[2]["type"], "image_url", "inline image survives");
        assert_eq!(parts[3]["type"], "text");
        assert_eq!(parts[4]["type"], "file", "pdf survives");
        assert_eq!(parts[5]["type"], "text", "non-pdf replaced");
    }

    #[test]
    fn inferx_downgrades_developer_and_maps_thinking() {
        let raw = body(json!({
            "model": "deepseek-v4-flash",
            "reasoning_effort": "high",
            "messages": [
                {"role": "developer", "content": "be nice"},
                {"role": "user", "content": "hi"}
            ],
            "max_completion_tokens": 256
        }));
        let (out, notes) = adapt_body(&slot("inferx"), &raw);
        let v = parse(&out);
        assert_eq!(v["messages"][0]["role"], "system");
        assert_eq!(v["max_tokens"], 256);
        assert!(v.get("max_completion_tokens").is_none());
        assert!(v.get("reasoning_effort").is_none());
        assert_eq!(v["chat_template_kwargs"]["thinking"]["enabled"], true);
        assert!(notes.iter().any(|n| n == "inferx:developer->system"));
        assert!(notes.iter().any(|n| n == "inferx:thinking.enabled=true"));
    }

    #[test]
    fn inferx_maps_disabled_thinking_and_glm() {
        let raw = body(json!({
            "model": "glm-52",
            "reasoning_effort": "none",
            "messages": [{"role": "user", "content": "hi"}]
        }));
        let (out, _) = adapt_body(&slot("inferx"), &raw);
        let v = parse(&out);
        assert_eq!(v["chat_template_kwargs"]["thinking"]["enabled"], false);
    }

    #[test]
    fn inferx_leaves_plain_body_alone() {
        let raw = body(json!({"model": "Qwen3-Coder-Next-FP8",
                              "messages": [{"role": "user", "content": "hi"}]}));
        let (out, notes) = adapt_body(&slot("inferx"), &raw);
        assert_eq!(parse(&out), parse(&raw));
        assert!(notes.is_empty());
    }
}
