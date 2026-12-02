//! Diagnostics: request ids, key fingerprints, redaction, the bounded ring
//! buffer of upstream exchanges, `last401`, key affinity, hints and the
//! in-chat error enrichment text.
//!
//! This is the part the Python 2.9 bridge was missing when the owner hit
//! "401 Invalid API Key" with a valid key: it records the slot, the reason,
//! the model, the key fingerprint and the *raw redacted upstream body* for
//! every failed exchange.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::session::bearer_token;

/// One recorded exchange. Field names mirror the Python 2.10 diagnostic
/// object so existing tooling/docs keep working.
#[derive(Clone, Debug, Serialize)]
pub struct DiagEntry {
    pub req_id: String,
    pub ts: String,
    pub method: String,
    pub path: String,
    pub slot: Option<String>,
    pub route_reason: Option<String>,
    pub model: String,
    pub stream: bool,
    pub messages: usize,
    pub key_fp: String,
    pub forward: bool,
    pub forward_origin: Option<String>,
    pub upstream_url: Option<String>,
    pub upstream_suffix: Option<String>,
    pub upstream_status: Option<i64>,
    pub upstream_content_type: Option<String>,
    pub upstream_body: Option<String>,
    pub upstream_headers: HashMap<String, String>,
    pub duration_ms: Option<i64>,
    pub hints: Vec<String>,
    pub request_bytes: usize,
    pub intake_images: usize,
    /// Aggregated intake skip reasons, e.g. `["audio=1(disabled)"]`.
    pub intake_skipped: Vec<String>,
    /// Provider-quirk rewrites applied to the upstream body (`compat.rs`).
    pub compat_notes: Vec<String>,
    pub retried: bool,
}

impl DiagEntry {
    pub fn new(req_id: String, method: String, path: String) -> Self {
        Self {
            req_id,
            ts: iso8601(SystemTime::now()),
            method,
            path,
            slot: None,
            route_reason: None,
            model: String::new(),
            stream: false,
            messages: 0,
            key_fp: "none".to_string(),
            forward: false,
            forward_origin: None,
            upstream_url: None,
            upstream_suffix: None,
            upstream_status: None,
            upstream_content_type: None,
            upstream_body: None,
            upstream_headers: HashMap::new(),
            duration_ms: None,
            hints: Vec::new(),
            request_bytes: 0,
            intake_images: 0,
            intake_skipped: Vec::new(),
            compat_notes: Vec::new(),
            retried: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SuccessRec {
    pub slot: String,
    pub ts: f64,
    pub model: String,
}

struct Inner {
    ring: VecDeque<DiagEntry>,
    last401: VecDeque<Value>,
    last_success: HashMap<String, SuccessRec>,
    counter: u64,
    total_requests: u64,
    total_errors: u64,
}

/// Bounded, process-local diagnostic state shared by the proxy, store and
/// admin plane.
pub struct Diagnostics {
    ring_size: usize,
    started_at: SystemTime,
    inner: Mutex<Inner>,
}

impl Diagnostics {
    pub fn new(ring_size: usize) -> Self {
        let ring_size = ring_size.max(10);
        Self {
            ring_size,
            started_at: SystemTime::now(),
            inner: Mutex::new(Inner {
                ring: VecDeque::with_capacity(ring_size),
                last401: VecDeque::with_capacity(5),
                last_success: HashMap::new(),
                counter: 0,
                total_requests: 0,
                total_errors: 0,
            }),
        }
    }

    pub fn ring_size(&self) -> usize {
        self.ring_size
    }

    /// Short, log-friendly correlation id (monotonic prefix + random suffix).
    pub fn new_request_id(&self) -> String {
        let seq = {
            let mut inner = self.inner.lock();
            inner.counter = inner.counter.wrapping_add(1);
            inner.counter
        };
        let random = uuid::Uuid::new_v4().as_u128() as u32;
        format!("{:04x}{:08x}", seq & 0xffff, random)
    }

    /// Fallback id for code paths without shared state (e.g. unit tests).
    pub fn next_id_static() -> String {
        let seq = STATIC_COUNTER.fetch_add(1, Ordering::Relaxed);
        let random = uuid::Uuid::new_v4().as_u128() as u32;
        format!("{:04x}{:08x}", seq & 0xffff, random)
    }

    pub fn record(&self, entry: DiagEntry) {
        let mut inner = self.inner.lock();
        inner.total_requests = inner.total_requests.saturating_add(1);
        let status = entry.upstream_status.unwrap_or(0);
        if !(0..400).contains(&status) || entry.route_reason.as_deref() == Some("no-route") {
            inner.total_errors = inner.total_errors.saturating_add(1);
        }
        if status == 401 {
            let summary = serde_json::json!({
                "req_id": entry.req_id,
                "ts": entry.ts,
                "slot": entry.slot,
                "route_reason": entry.route_reason,
                "model": entry.model,
                "key_fp": entry.key_fp,
                "upstream_url": entry.upstream_url,
                "upstream_body": entry.upstream_body,
                "hints": entry.hints,
            });
            let duplicate = inner.last401.iter().any(|existing| {
                existing.get("key_fp") == summary.get("key_fp")
                    && existing.get("slot") == summary.get("slot")
                    && existing.get("upstream_body") == summary.get("upstream_body")
            });
            if !duplicate {
                inner.last401.push_front(summary);
                while inner.last401.len() > 5 {
                    inner.last401.pop_back();
                }
            }
        }
        inner.ring.push_back(entry);
        while inner.ring.len() > self.ring_size {
            inner.ring.pop_front();
        }
    }

    /// Newest `n` entries, newest last (Python returns `entries[-n:]`).
    pub fn last(&self, n: usize, errors_only: bool) -> Vec<DiagEntry> {
        let inner = self.inner.lock();
        let mut entries: Vec<DiagEntry> = inner
            .ring
            .iter()
            .filter(|e| {
                !errors_only
                    || e.upstream_status
                        .map(|s| !(0..400).contains(&s))
                        .unwrap_or(false)
                    || e.route_reason.as_deref() == Some("no-route")
                    || e.upstream_status.is_none() && e.route_reason.is_none()
            })
            .cloned()
            .collect();
        if entries.len() > n {
            entries = entries.split_off(entries.len() - n);
        }
        entries
    }

    pub fn get(&self, req_id: &str) -> Option<DiagEntry> {
        let inner = self.inner.lock();
        inner.ring.iter().find(|e| e.req_id == req_id).cloned()
    }

    pub fn last401(&self) -> Vec<Value> {
        self.inner.lock().last401.iter().cloned().collect()
    }

    pub fn note_success(&self, slot: &str, key_fp: &str, model: &str) {
        if key_fp.is_empty() || key_fp == "none" {
            return;
        }
        let mut inner = self.inner.lock();
        inner.last_success.insert(
            key_fp.to_string(),
            SuccessRec {
                slot: slot.to_string(),
                ts: now_f64(),
                model: model.to_string(),
            },
        );
    }

    pub fn last_success_slot(&self, key_fp: &str) -> Option<String> {
        self.inner
            .lock()
            .last_success
            .get(key_fp)
            .map(|r| r.slot.clone())
    }

    pub fn last_success(&self, key_fp: &str) -> Option<SuccessRec> {
        self.inner.lock().last_success.get(key_fp).cloned()
    }

    pub fn started_at(&self) -> SystemTime {
        self.started_at
    }

    pub fn uptime_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(self.started_at)
            .unwrap_or_default()
            .as_secs()
    }

    pub fn counts(&self) -> (u64, u64) {
        let inner = self.inner.lock();
        (inner.total_requests, inner.total_errors)
    }

    /// Human explanations for a failed upstream exchange.
    pub fn error_hints(
        &self,
        slot: &str,
        reason: &str,
        model: &str,
        key_fp: &str,
        status: i64,
        upstream_suffix: &str,
    ) -> Vec<String> {
        let mut hints = Vec::new();
        let previous = self.last_success_slot(key_fp);
        if matches!(status, 401 | 403) {
            if let Some(previous) = previous {
                if previous != slot {
                    hints.push(format!(
                        "this key last succeeded on '{}' but the request was routed to '{}' ({}) — the key probably belongs to a different provider",
                        previous, slot, reason
                    ));
                }
            }
        }
        if reason.starts_with("model-prefix") {
            hints.push(format!(
                "the slot was chosen by model-name self-routing ('{}') — pin the provider with an explicit path such as /deepseek/v1 or /xiaomi/v1, or leave ZEN_MODEL_ROUTING=0",
                model
            ));
        }
        match status {
            401 => hints.push(
                "upstream rejected the API key (invalid/expired key, wrong provider for this key, or a key type the plan does not cover)"
                    .to_string(),
            ),
            403 => hints.push(
                "upstream accepted transport but refused this key/plan (e.g. OpenCode 'EntitlementError' means the key has no active Go plan)"
                    .to_string(),
            ),
            404 => hints.push(
                "upstream path or model not found — check the model name and the path prefix in JanitorAI's proxy URL"
                    .to_string(),
            ),
            _ => {}
        }
        if !upstream_suffix.is_empty() && upstream_suffix != "/chat/completions" {
            hints.push(format!("upstream suffix was '{}'", upstream_suffix));
        }
        hints
    }
}

static STATIC_COUNTER: AtomicU64 = AtomicU64::new(1);

fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// RFC 3339 UTC timestamp with milliseconds, e.g. `2026-12-02T19:31:02.412Z`.
pub fn iso8601(ts: SystemTime) -> String {
    let dur = ts.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs() as i64;
    let millis = dur.subsec_millis();
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year,
        month,
        day,
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60,
        millis
    )
}

/// Howard Hinnant's `civil_from_days`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

/// Non-secret identity of the caller's key: first 8 hex of sha256(token).
pub fn key_fingerprint(auth_value: &str) -> String {
    let token = bearer_token(auth_value);
    if token.is_empty() {
        return "none".to_string();
    }
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    format!("{:x}", hasher.finalize())[..8].to_string()
}

/// `(model, wants_stream, message_count)` from a request body.
pub fn body_facts(body: &[u8]) -> (String, bool, usize) {
    if body.is_empty() {
        return (String::new(), false, 0);
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(obj)) => {
            let model = obj
                .get("model")
                .and_then(|m| m.as_str())
                .unwrap_or_default()
                .to_string();
            let stream = obj.get("stream").and_then(|s| s.as_bool()).unwrap_or(false);
            let messages = obj
                .get("messages")
                .and_then(|m| m.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            (model, stream, messages)
        }
        _ => (String::new(), false, 0),
    }
}

fn redact_patterns() -> &'static [regex::Regex] {
    static PATTERNS: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            regex::Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._\-]{6,}").unwrap(),
            regex::Regex::new(r"\b(sk|oc_sk|hemmingway_live|ry)[-_][A-Za-z0-9._\-]{4,}").unwrap(),
        ]
    })
}

/// Mask credential-looking strings and truncate. Never returns a key.
pub fn redact_text(text: &str, limit: usize) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = text.to_string();
    for (idx, pattern) in redact_patterns().iter().enumerate() {
        out = if idx == 0 {
            pattern.replace_all(&out, "$1[redacted]").into_owned()
        } else {
            pattern.replace_all(&out, "[redacted]").into_owned()
        };
    }
    if out.chars().count() > limit {
        out = out.chars().take(limit).collect::<String>() + "…(truncated)";
    }
    out
}

/// Append a compact `[zen: …]` explanation to a JSON error message.
///
/// Keeps the upstream status and original message; only says where the request
/// went and why. Returns true when the object was enriched.
#[allow(clippy::too_many_arguments)]
pub fn enrich_error_object(
    parsed: &mut Value,
    slot: &str,
    reason: &str,
    model: &str,
    status: i64,
    req_id: &str,
    upstream_url: &str,
    upstream_suffix: &str,
    hints: &[String],
) -> bool {
    let Value::Object(root) = parsed else {
        return false;
    };
    // Find the message container: error.message, message, or detail.
    let mut message: Option<String> = None;
    if let Some(Value::Object(err)) = root.get("error") {
        if let Some(Value::String(msg)) = err.get("message") {
            message = Some(msg.clone());
        }
    }
    if message.is_none() {
        if let Some(Value::String(msg)) = root.get("message") {
            message = Some(msg.clone());
        }
    }
    if message.is_none() {
        if let Some(Value::String(msg)) = root.get("detail") {
            message = Some(msg.clone());
        }
    }
    let Some(message) = message else {
        return false;
    };

    let mut bits: Vec<String> = vec![format!("routed to {} because {}", slot, reason)];
    if !model.is_empty() {
        bits.push(format!("model {}", model));
    }
    if !upstream_url.is_empty() {
        let mut display = upstream_url
            .split_once("//")
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_else(|| upstream_url.to_string());
        if !upstream_suffix.is_empty() && display.ends_with(upstream_suffix) {
            display.truncate(display.len() - upstream_suffix.len());
        }
        bits.push(format!(
            "upstream {}{} answered {}",
            display, upstream_suffix, status
        ));
    }
    if let Some(hint) = hints.first() {
        bits.push(hint.clone());
    }
    let note = format!("[zen: {} | req {}]", bits.join("; "), req_id);
    let enriched = format!("{}  {}", message.trim_end(), note);
    if let Some(Value::Object(err)) = root.get_mut("error") {
        if let Some(Value::String(msg)) = err.get_mut("message") {
            *msg = enriched;
            return true;
        }
    }
    for key in ["message", "detail"] {
        if let Some(Value::String(msg)) = root.get_mut(key) {
            *msg = enriched;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_ids_are_short_and_unique() {
        let diag = Diagnostics::new(10);
        let a = diag.new_request_id();
        let b = diag.new_request_id();
        assert_eq!(a.len(), 12);
        assert_eq!(b.len(), 12);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn key_fingerprint_matches_python() {
        // sha256("sk-testkey-123456")[:8]
        assert_eq!(key_fingerprint("Bearer sk-testkey-123456"), "7d9fe7e6");
        assert_eq!(key_fingerprint(""), "none");
        // Python strips first, so a bare "Bearer" hashes the literal word.
        assert_ne!(key_fingerprint("Bearer "), "none");
    }

    #[test]
    fn redaction_masks_tokens() {
        let text =
            r#"{"error":"Invalid API Key for Bearer sk-abcdef123456 and hemmingway_live_zzzz"}"#;
        let out = redact_text(text, 4096);
        assert!(out.contains("[redacted]"));
        assert!(!out.contains("sk-abcdef123456"));
        assert!(!out.contains("hemmingway_live_zzzz"));
    }

    #[test]
    fn redaction_truncates() {
        let out = redact_text(&"x".repeat(10_000), 100);
        assert!(out.ends_with("…(truncated)"));
        assert!(out.chars().count() <= 100 + "…(truncated)".chars().count());
    }

    #[test]
    fn error_enrichment_format() {
        let mut body =
            json!({"error":{"message":"Invalid credential","type":"authentication_error"}});
        let hints = vec!["upstream rejected the API key".to_string()];
        let changed = enrich_error_object(
            &mut body,
            "opencode",
            "default",
            "MiMo-V2.6-Flash",
            401,
            "abc12345",
            "https://opencode.ai/zen/go/v1/chat/completions",
            "/chat/completions",
            &hints,
        );
        assert!(changed);
        let msg = body["error"]["message"].as_str().unwrap();
        assert!(msg.starts_with("Invalid credential  [zen: routed to opencode because default; model MiMo-V2.6-Flash; upstream opencode.ai/zen/go/v1/chat/completions answered 401; upstream rejected the API key | req abc12345]"), "{msg}");
        // status/type preserved
        assert_eq!(body["error"]["type"], "authentication_error");
    }

    #[test]
    fn enrichment_no_message_is_untouched() {
        let mut body = json!({"choices":[]});
        let changed =
            enrich_error_object(&mut body, "opencode", "default", "", 500, "id", "", "", &[]);
        assert!(!changed);
        assert_eq!(body, json!({"choices":[]}));
    }

    #[test]
    fn ring_buffer_bounds_and_filters() {
        let diag = Diagnostics::new(10);
        for i in 0..20 {
            let mut e = DiagEntry::new(format!("r{:02}", i), "POST".into(), "/v1/x".into());
            e.upstream_status = Some(if i == 19 { 401 } else { 200 });
            diag.record(e);
        }
        assert_eq!(diag.last(100, false).len(), 10);
        let errors = diag.last(100, true);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].upstream_status, Some(401));
        assert_eq!(diag.last(3, false).len(), 3);
        assert_eq!(diag.last401().len(), 1);
    }

    #[test]
    fn last401_dedupes_identical() {
        let diag = Diagnostics::new(10);
        for _ in 0..4 {
            let mut e = DiagEntry::new("same".into(), "POST".into(), "/v1".into());
            e.upstream_status = Some(401);
            e.slot = Some("xiaomi".into());
            e.key_fp = "deadbeef".into();
            e.upstream_body = Some("{\"error\":\"invalid\"}".into());
            diag.record(e);
        }
        assert_eq!(diag.last401().len(), 1);
    }

    #[test]
    fn hints_explain_wrong_slot_401() {
        let diag = Diagnostics::new(10);
        diag.note_success("opencode", "deadbeef", "gpt-4o");
        let hints = diag.error_hints(
            "xiaomi",
            "model-prefix:mimo",
            "mimo-x",
            "deadbeef",
            401,
            "/chat/completions",
        );
        assert!(hints[0].contains("last succeeded on 'opencode'"));
        assert!(hints[0].contains("different provider"));
        assert!(hints.iter().any(|h| h.contains("model-name self-routing")));
        assert!(hints.iter().any(|h| h.contains("rejected the API key")));
    }

    #[test]
    fn hints_distinguish_403_entitlement() {
        let diag = Diagnostics::new(10);
        let hints = diag.error_hints("opencode", "default", "m", "none", 403, "/chat/completions");
        assert!(hints.iter().any(|h| h.contains("EntitlementError")));
    }

    #[test]
    fn body_facts_extracts_model_stream_messages() {
        let body = br#"{"model":"MiMo-V2.6-Flash","stream":true,"messages":[{"role":"user","content":"x"},{"role":"assistant","content":"y"}]}"#;
        let (model, stream, messages) = body_facts(body);
        assert_eq!(model, "MiMo-V2.6-Flash");
        assert!(stream);
        assert_eq!(messages, 2);
        assert_eq!(body_facts(b"not json"), (String::new(), false, 0));
    }

    #[test]
    fn iso8601_known_timestamp() {
        assert_eq!(iso8601(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let ts = UNIX_EPOCH + std::time::Duration::from_millis(1_765_000_000_000);
        assert_eq!(iso8601(ts), "2025-12-06T05:46:40.000Z");
        assert_eq!(
            iso8601(UNIX_EPOCH + std::time::Duration::from_millis(1_765_000_000_412)),
            "2025-12-06T05:46:40.412Z"
        );
    }
}
