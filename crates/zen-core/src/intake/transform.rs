//! Chat payload rewriting: dedupe newest-first, spend image/media budgets,
//! fetch only after routing, and strip only links that actually converted.
//!
//! Images are always supported (existing contract). Audio and files are
//! conservative v3 opt-ins (`ZEN_MEDIA_AUDIO=1`, `ZEN_MEDIA_FILES=1`): when
//! disabled, their links stay text and a skip reason is reported. Video stays
//! link-only in v1.

use std::collections::{BTreeMap, HashMap, HashSet};

use base64::Engine;
use bytes::Bytes;
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::Config;
use crate::intake::extract::{
    contains_media_ref, extract_media_refs, strip_urls_from_text, MediaKind, MediaRef,
};
use crate::media::sniff;
use crate::media::MediaFetcher;

/// Aggregate of skipped media references, surfaced in `/debug/*` and the
/// `X-Zen-Intake-Skipped` response header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IntakeSkip {
    pub kind: String,
    pub reason: String,
    pub count: usize,
}

/// Outcome of the intake transform for one request.
#[derive(Debug, Clone)]
pub struct IntakeResult {
    pub body: Bytes,
    pub attached: usize,
    pub skipped: Vec<IntakeSkip>,
}

impl IntakeResult {
    pub fn unchanged(body: &[u8]) -> Self {
        Self {
            body: Bytes::copy_from_slice(body),
            attached: 0,
            skipped: Vec::new(),
        }
    }
}

impl IntakeResult {
    /// `kind=count(reason)` list, e.g. `["file=1(disabled)", "audio=2(fetch-failed)"]`.
    pub fn skipped_strings(&self) -> Vec<String> {
        self.skipped
            .iter()
            .map(|s| format!("{}={}({})", s.kind, s.count, s.reason))
            .collect()
    }
}

#[derive(Debug, Default)]
pub struct IntakeStats {
    pub attached: usize,
    skipped: BTreeMap<(String, String), usize>,
}

impl IntakeStats {
    fn skip(&mut self, kind: &str, reason: &str) {
        *self
            .skipped
            .entry((kind.to_string(), reason.to_string()))
            .or_insert(0) += 1;
    }

    /// Public view of the aggregated skip reasons (tests/admin).
    pub fn skips(&self) -> Vec<IntakeSkip> {
        self.skipped
            .iter()
            .map(|((kind, reason), count)| IntakeSkip {
                kind: kind.clone(),
                reason: reason.clone(),
                count: *count,
            })
            .collect()
    }

    fn into_skips(self) -> Vec<IntakeSkip> {
        self.skipped
            .into_iter()
            .map(|((kind, reason), count)| IntakeSkip {
                kind,
                reason,
                count,
            })
            .collect()
    }
}

/// `(content, combined_text, already_multimodal)` for a message, mirroring
/// Python `_message_text`.
fn message_text(msg: &Value) -> (Option<&Value>, Option<String>, bool) {
    let content = msg.get("content");
    match content {
        Some(Value::String(s)) => (Some(content.unwrap()), Some(s.clone()), false),
        Some(Value::Array(parts)) => {
            let mut texts: Vec<&str> = Vec::new();
            for part in parts {
                if part.get("type").and_then(|t| t.as_str()) == Some("text") {
                    if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                        texts.push(text);
                    }
                }
            }
            (Some(content.unwrap()), Some(texts.join("\n")), true)
        }
        _ => (None, None, false),
    }
}

fn basename_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or("").trim();
    let name = sanitize_filename(name);
    if name.is_empty() {
        "attachment.bin".to_string()
    } else {
        name
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(200)
        .collect();
    cleaned.trim().to_string()
}

#[cfg(test)]
fn data_url_bytes(result: String) -> Option<Vec<u8>> {
    let (_, data) = result.split_once(',')?;
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

/// Convert one planned ref into an OpenAI content part. Returns the part plus
/// the URL that may be stripped from the text on success.
async fn convert_ref(
    cfg: &Config,
    fetcher: &dyn MediaFetcher,
    r: &MediaRef,
) -> Result<Value, String> {
    match r.kind {
        MediaKind::Image => match fetcher.fetch_data_url(&r.url).await {
            Ok(data_url) => Ok(json!({"type": "image_url", "image_url": {"url": data_url}})),
            Err(_) => Err("fetch-failed".to_string()),
        },
        MediaKind::Audio => {
            let downloaded = fetcher
                .fetch_bytes(&r.url)
                .await
                .map_err(|_| "fetch-failed".to_string())?;
            let Some(format) = sniff::sniff_audio(&downloaded.bytes) else {
                return Err("unsupported-type".to_string());
            };
            if downloaded.bytes.len() > cfg.image_intake_max_bytes {
                return Err("too-big".to_string());
            }
            let encoded = base64::engine::general_purpose::STANDARD.encode(&downloaded.bytes);
            Ok(json!({
                "type": "input_audio",
                "input_audio": {"data": encoded, "format": format},
            }))
        }
        MediaKind::File => {
            let downloaded = fetcher
                .fetch_bytes(&r.url)
                .await
                .map_err(|_| "fetch-failed".to_string())?;
            if downloaded.bytes.len() > cfg.image_intake_max_bytes {
                return Err("too-big".to_string());
            }
            let filename = r.name.clone().unwrap_or_else(|| basename_from_url(&r.url));
            let filename = sanitize_filename(&filename);
            let filename = if filename.is_empty() {
                "attachment.bin".to_string()
            } else {
                filename
            };
            if sniff::sniff_attachment(&downloaded.bytes).is_none() {
                return Err("unsupported-type".to_string());
            }
            let encoded = base64::engine::general_purpose::STANDARD.encode(&downloaded.bytes);
            Ok(json!({
                "type": "file",
                "file": {"filename": filename, "file_data": encoded},
            }))
        }
        MediaKind::Video => Err("link-only".to_string()),
    }
}

/// Attach planned refs to one message. Mutates `content`. Adds to `stats`.
async fn apply_attachments(
    cfg: &Config,
    fetcher: &dyn MediaFetcher,
    msg: &mut Value,
    refs: &[MediaRef],
    role: &str,
    idx: usize,
    stats: &mut IntakeStats,
) {
    if refs.is_empty() {
        return;
    }
    let Some(content) = msg.get("content").cloned() else {
        return;
    };

    // Fetch/convert once per ref; keep reading order.
    let mut converted: Vec<(String, Value)> = Vec::new();
    for r in refs {
        match convert_ref(cfg, fetcher, r).await {
            Ok(part) => {
                tracing::info!(
                    "[imgintake] msg#{} ({}): attached {} {}",
                    idx,
                    role,
                    r.kind.as_str(),
                    r.url.rsplit('/').next().unwrap_or(&r.url)
                );
                converted.push((r.url.clone(), part));
            }
            Err(reason) => {
                stats.skip(r.kind.as_str(), &reason);
                tracing::info!(
                    "[imgintake] msg#{} ({}): skipped {} ({}): {}",
                    idx,
                    role,
                    r.kind.as_str(),
                    reason,
                    r.url.rsplit('/').next().unwrap_or(&r.url)
                );
            }
        }
    }
    if converted.is_empty() {
        return;
    }
    let converted_urls: Vec<String> = converted.iter().map(|(url, _)| url.clone()).collect();
    stats.attached += converted.len();

    match content {
        Value::String(text) => {
            let new_text = strip_urls_from_text(&text, &converted_urls);
            let mut parts: Vec<Value> = Vec::new();
            if !new_text.trim().is_empty() {
                parts.push(json!({"type": "text", "text": new_text.trim()}));
            }
            parts.extend(converted.into_iter().map(|(_, part)| part));
            msg["content"] = Value::Array(parts);
        }
        Value::Array(parts) => {
            let mut new_parts: Vec<Value> = Vec::new();
            for part in parts {
                let is_text = part.get("type").and_then(|t| t.as_str()) == Some("text");
                if is_text {
                    if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                        if contains_media_ref(text) {
                            let txt = if converted_urls.is_empty() {
                                text.to_string()
                            } else {
                                strip_urls_from_text(text, &converted_urls)
                            };
                            if !txt.trim().is_empty() {
                                new_parts.push(json!({"type": "text", "text": txt.trim()}));
                            }
                            continue;
                        }
                    }
                }
                new_parts.push(part);
            }
            new_parts.extend(converted.into_iter().map(|(_, part)| part));
            msg["content"] = Value::Array(new_parts);
        }
        _ => {}
    }
}

/// Transform chat payload in place. Budget is spent newest-first and each
/// distinct URL is converted at most once per request (at its newest mention).
pub async fn transform_chat_payload(
    cfg: &Config,
    fetcher: &dyn MediaFetcher,
    parsed: &mut Value,
) -> IntakeStats {
    let mut stats = IntakeStats::default();
    let Some(messages) = parsed.get("messages").and_then(|m| m.as_array()) else {
        return stats;
    };

    // Pass 1 — collect eligible (user/assistant) messages carrying media refs.
    let mut eligible: Vec<(usize, String)> = Vec::new();
    let mut texts: HashMap<usize, String> = HashMap::new();
    for (idx, msg) in messages.iter().enumerate() {
        let role = msg
            .get("role")
            .and_then(|r| r.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if role != "user" && role != "assistant" {
            continue;
        }
        let (_, text, _) = message_text(msg);
        let Some(text) = text else { continue };
        if text.is_empty() || !contains_media_ref(&text) {
            continue;
        }
        eligible.push((idx, role));
        texts.insert(idx, text);
    }
    if eligible.is_empty() {
        return stats;
    }
    if cfg.image_intake_last_n > 0 && eligible.len() > cfg.image_intake_last_n {
        eligible = eligible.split_off(eligible.len() - cfg.image_intake_last_n);
    }

    // Pass 2 — spend budgets newest-first; dedupe across the whole request.
    let mut budget_image = cfg.image_intake_max_images;
    let mut budget_audio = if cfg.media_audio {
        cfg.media_max_audio
    } else {
        0
    };
    let mut budget_files = if cfg.media_files {
        cfg.media_max_files
    } else {
        0
    };
    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut skip_seen: HashSet<(String, String, String)> = HashSet::new();
    let mut plan: HashMap<usize, Vec<MediaRef>> = HashMap::new();
    for (idx, _role) in eligible.iter().rev() {
        let Some(text) = texts.get(idx) else { continue };
        let mut planned_here: Vec<MediaRef> = Vec::new();
        for r in extract_media_refs(text) {
            let kind = r.kind.as_str();
            // Disabled capabilities: report once per (kind, reason, url), never
            // consume budget, leave the link in the text.
            if (r.kind == MediaKind::Audio && !cfg.media_audio)
                || (r.kind == MediaKind::File && !cfg.media_files)
                || (r.kind == MediaKind::Image && !cfg.image_intake)
                || r.kind == MediaKind::Video
            {
                let reason = match r.kind {
                    MediaKind::Video => "link-only",
                    _ => "disabled",
                };
                if skip_seen.insert((kind.to_string(), reason.to_string(), r.url.clone())) {
                    stats.skip(kind, reason);
                }
                continue;
            }
            if !seen_urls.insert(r.url.clone()) {
                continue; // attached at a newer mention / same URL earlier
            }
            let exhausted = match r.kind {
                MediaKind::Image => {
                    if budget_image == 0 {
                        true
                    } else {
                        budget_image -= 1;
                        false
                    }
                }
                MediaKind::Audio => {
                    if budget_audio == 0 {
                        true
                    } else {
                        budget_audio -= 1;
                        false
                    }
                }
                MediaKind::File => {
                    if budget_files == 0 {
                        true
                    } else {
                        budget_files -= 1;
                        false
                    }
                }
                MediaKind::Video => true,
            };
            if exhausted {
                if skip_seen.insert((kind.to_string(), "cap".to_string(), r.url.clone())) {
                    stats.skip(kind, "cap");
                }
                continue;
            }
            planned_here.push(r);
        }
        if !planned_here.is_empty() {
            plan.entry(*idx).or_default().extend(planned_here);
        }
    }
    if plan.is_empty() {
        return stats;
    }

    // Pass 3 — apply (fetch + rewrite content) in original message order.
    {
        let messages = parsed
            .get_mut("messages")
            .and_then(|m| m.as_array_mut())
            .expect("messages array checked above");
        for (idx, role) in &eligible {
            let Some(refs) = plan.get(idx) else { continue };
            if let Some(msg) = messages.get_mut(*idx) {
                apply_attachments(cfg, fetcher, msg, refs, role, *idx, &mut stats).await;
            }
        }
    }
    stats
}

/// Fast-path body transform for chat-completions payloads.
pub async fn maybe_transform_body(
    cfg: &Config,
    fetcher: &dyn MediaFetcher,
    body: &[u8],
    path: &str,
) -> IntakeResult {
    if body.is_empty() {
        return IntakeResult::unchanged(body);
    }
    let decoded = String::from_utf8_lossy(body);
    let lower = decoded.to_ascii_lowercase();
    let wants_images = cfg.image_intake && (decoded.contains("![") || contains_media_ref(&decoded));
    let wants_media = (cfg.media_audio && lower.contains("[audio"))
        || (cfg.media_files && lower.contains("[file"));
    // Image-only intake can be switched off while audio/file links stay enabled.
    if !wants_images && !wants_media {
        return IntakeResult::unchanged(body);
    }
    let Ok(mut parsed) = serde_json::from_slice::<Value>(body) else {
        return IntakeResult::unchanged(body);
    };
    if !parsed.is_object()
        || !parsed
            .get("messages")
            .map(|m| m.is_array())
            .unwrap_or(false)
    {
        return IntakeResult::unchanged(body);
    }
    let stats = transform_chat_payload(cfg, fetcher, &mut parsed).await;
    let attached = stats.attached;
    let skipped = stats.into_skips();
    if attached == 0 {
        // Nothing converted: keep the original bytes byte-identical but still
        // report why (e.g. media capabilities disabled).
        return IntakeResult {
            body: Bytes::copy_from_slice(body),
            attached: 0,
            skipped,
        };
    }
    tracing::info!(
        "[imgintake] {}: {} attachment(s) added this request",
        path,
        attached
    );
    match serde_json::to_vec(&parsed) {
        Ok(bytes) => IntakeResult {
            body: Bytes::from(bytes),
            attached,
            skipped,
        },
        Err(_) => IntakeResult {
            body: Bytes::copy_from_slice(body),
            attached: 0,
            skipped,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MockFetcher;
    use std::collections::HashMap as StdHashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Config {
        let mut map = StdHashMap::new();
        map.insert("HOME".to_string(), "/tmp/zen-home".to_string());
        for (k, v) in pairs {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Config::from_map(&map).expect("config")
    }

    const ELLA: &str = "https://ella.janitorai.com/media-approved/RK6nu6wEIoWiNcaKilNdk.webp";

    fn run(cfg: &Config, fetcher: &dyn MediaFetcher, messages: Value) -> (Value, IntakeStats) {
        let mut payload = json!({"model": "test", "stream": true, "messages": messages});
        let rt = tokio::runtime::Runtime::new().unwrap();
        let stats = rt.block_on(transform_chat_payload(cfg, fetcher, &mut payload));
        (payload, stats)
    }

    fn part_count(content: &Value, kind: &str) -> usize {
        content
            .as_array()
            .map(|parts| parts.iter().filter(|p| p["type"] == kind).count())
            .unwrap_or(0)
    }

    fn text_of(content: &Value) -> String {
        content
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter(|p| p["type"] == "text")
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    }

    #[test]
    fn dedupe_same_url_six_times_to_one() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let text = (0..6)
            .map(|_| format!("![A image]({})", ELLA))
            .collect::<Vec<_>>()
            .join(" ")
            + " what is in than image?";
        let (payload, stats) = run(&cfg, &fetcher, json!([{"role":"user","content":text}]));
        assert_eq!(stats.attached, 1);
        let content = &payload["messages"][0]["content"];
        assert_eq!(part_count(content, "image_url"), 1);
        let txt = text_of(content);
        assert!(!txt.contains("![A image]"));
        assert!(txt.contains("what is in than image?"));
        assert_eq!(fetcher.call_count(), 1);
    }

    #[test]
    fn system_messages_are_untouched() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([
                {"role":"system","content": format!("card ![c]({}) stays text", ELLA)},
                {"role":"user","content": format!("![a]({}) hi", ELLA)}
            ]),
        );
        assert_eq!(stats.attached, 1);
        assert!(payload["messages"][0]["content"].is_string());
        assert_eq!(fetcher.call_count(), 1);
    }

    #[test]
    fn newest_mention_wins_across_history() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([
                {"role":"user","content": format!("look ![x]({})", ELLA)},
                {"role":"assistant","content":"nice"},
                {"role":"user","content": format!("again ![x]({}) ok?", ELLA)}
            ]),
        );
        assert_eq!(stats.attached, 1);
        assert!(
            payload["messages"][0]["content"].is_string(),
            "older duplicate stays text"
        );
        assert_eq!(
            part_count(&payload["messages"][2]["content"], "image_url"),
            1
        );
    }

    #[test]
    fn cap_four_keeps_extras_as_text() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let urls: Vec<String> = (0..6)
            .map(|i| format!("https://ella.janitorai.com/media-approved/img{}.webp", i))
            .collect();
        let text = urls
            .iter()
            .map(|u| format!("![i]({})", u))
            .collect::<Vec<_>>()
            .join(" ");
        let (payload, stats) = run(&cfg, &fetcher, json!([{"role":"user","content": text}]));
        assert_eq!(stats.attached, 4);
        let content = &payload["messages"][0]["content"];
        assert_eq!(part_count(content, "image_url"), 4);
        let txt = text_of(content);
        assert!(!txt.contains("img0") && !txt.contains("img3"), "{txt}");
        assert!(txt.contains("img4") && txt.contains("img5"), "{txt}");
    }

    #[test]
    fn failed_fetch_keeps_link_visible() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::failing();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content": format!("look ![cat]({})", ELLA)}]),
        );
        assert_eq!(stats.attached, 0);
        assert_eq!(stats.skips()[0].reason, "fetch-failed");
        assert!(payload["messages"][0]["content"].is_string());
    }

    #[test]
    fn last_n_limits_eligible_messages_only() {
        let cfg = cfg(&[("IMAGE_INTAKE_LAST_N", "1")]);
        let fetcher = MockFetcher::always_ok();
        let old = "https://ella.janitorai.com/media-approved/old.webp";
        let new = "https://ella.janitorai.com/media-approved/new.webp";
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([
                {"role":"user","content": format!("![old]({})", old)},
                {"role":"assistant","content":"plain reply without links"},
                {"role":"user","content": format!("![new]({})", new)}
            ]),
        );
        assert_eq!(stats.attached, 1);
        assert!(payload["messages"][0]["content"].is_string());
        assert_eq!(
            part_count(&payload["messages"][2]["content"], "image_url"),
            1
        );
    }

    #[test]
    fn list_content_branch_rewrites_text_parts() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content":[
                {"type":"text","text": format!("look ![a]({})", ELLA)},
                {"type":"image_url","image_url":{"url":"data:image/png;base64,EXISTING"}}
            ]}]),
        );
        assert_eq!(stats.attached, 1);
        let content = payload["messages"][0]["content"].as_array().unwrap();
        assert_eq!(part_count(&Value::Array(content.clone()), "image_url"), 2);
        assert_eq!(content.last().unwrap()["type"], "image_url");
    }

    #[test]
    fn audio_disabled_keeps_link_and_reports_skip() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let url = "https://example.com/voice.wav";
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content": format!("listen [audio]({}) please", url)}]),
        );
        assert_eq!(stats.attached, 0);
        let skips = stats.skips();
        assert_eq!(skips.len(), 1);
        assert_eq!(skips[0].kind, "audio");
        assert_eq!(skips[0].reason, "disabled");
        assert!(payload["messages"][0]["content"].is_string());
        assert_eq!(
            fetcher.call_count(),
            0,
            "disabled media must not be fetched"
        );
    }

    #[test]
    fn audio_enabled_emits_input_audio_part_for_wav_and_mp3() {
        let cfg = cfg(&[("ZEN_MEDIA_AUDIO", "1")]);
        let fetcher = MockFetcher::always_ok();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content":
                "listen [audio](https://example.com/voice.wav) and [audio](https://example.com/song.mp3)"}]),
        );
        // Default cap is 1 audio part per request: the second stays text.
        assert_eq!(stats.attached, 1);
        let content = &payload["messages"][0]["content"];
        let parts = content.as_array().unwrap();
        let audio = parts
            .iter()
            .find(|p| p["type"] == "input_audio")
            .expect("input_audio part");
        assert_eq!(audio["input_audio"]["format"], "wav");
        assert!(!audio["input_audio"]["data"].as_str().unwrap().is_empty());
        let txt = text_of(content);
        assert!(
            txt.contains("song.mp3"),
            "over-cap audio link stays text: {txt}"
        );
        assert!(
            !txt.contains("voice.wav"),
            "converted audio link stripped: {txt}"
        );
    }

    #[test]
    fn file_disabled_keeps_link_and_reports_skip() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content":
                "[file:report.pdf](https://example.com/report.pdf)"}]),
        );
        assert_eq!(stats.attached, 0);
        let skips = stats.skips();
        assert_eq!(skips[0].kind, "file");
        assert_eq!(skips[0].reason, "disabled");
        assert!(payload["messages"][0]["content"].is_string());
        assert_eq!(fetcher.call_count(), 0);
    }

    #[test]
    fn file_enabled_emits_file_part_and_strips_link() {
        let cfg = cfg(&[("ZEN_MEDIA_FILES", "1")]);
        let fetcher = MockFetcher::always_ok();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content":
                "see [file:report.pdf](https://example.com/report.pdf) please"}]),
        );
        assert_eq!(stats.attached, 1);
        let content = &payload["messages"][0]["content"];
        let parts = content.as_array().unwrap();
        let file = parts.iter().find(|p| p["type"] == "file").unwrap();
        assert_eq!(file["file"]["filename"], "report.pdf");
        assert!(file["file"]["file_data"].as_str().unwrap().len() > 10);
        let txt = text_of(content);
        assert!(!txt.contains("report.pdf"), "{txt}");
        assert!(txt.contains("see") && txt.contains("please"), "{txt}");
    }

    #[test]
    fn file_without_name_derives_url_basename_and_unsupported_type_stays_text() {
        let cfg = cfg(&[("ZEN_MEDIA_FILES", "1")]);
        let fetcher = MockFetcher::always_ok().with_bytes(
            "https://example.com/blob.bin",
            "application/octet-stream",
            vec![0u8, 1, 2, 3, 255],
        );
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content":
                "[file](https://example.com/notes.txt) and [file:blob.bin](https://example.com/blob.bin)"}]),
        );
        // text/plain is supported; unknown binary type is not.
        assert_eq!(stats.attached, 1);
        let content = &payload["messages"][0]["content"];
        let file = content
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["type"] == "file")
            .unwrap();
        assert_eq!(file["file"]["filename"], "notes.txt");
        let txt = text_of(content);
        assert!(txt.contains("blob.bin"), "unsupported stays visible: {txt}");
        assert!(stats.skips().iter().any(|s| s.reason == "unsupported-type"));
    }

    #[test]
    fn media_fetch_failure_keeps_link() {
        let cfg = cfg(&[("ZEN_MEDIA_AUDIO", "1")]);
        let fetcher = MockFetcher::failing();
        let (payload, stats) = run(
            &cfg,
            &fetcher,
            json!([{"role":"user","content":"[audio](https://example.com/voice.wav)"}]),
        );
        assert_eq!(stats.attached, 0);
        assert!(stats.skips().iter().any(|s| s.reason == "fetch-failed"));
        assert!(payload["messages"][0]["content"].is_string());
    }

    #[test]
    fn maybe_transform_body_fast_paths() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let plain = br#"{"model":"m","messages":[{"role":"user","content":"hello"}]}"#;
        let out = rt.block_on(maybe_transform_body(
            &cfg,
            &fetcher,
            plain,
            "/v1/chat/completions",
        ));
        assert_eq!(&out.body[..], &plain[..]);
        assert_eq!(out.attached, 0);

        let invalid = b"not json with ![a](https://x/y.png)";
        let out = rt.block_on(maybe_transform_body(
            &cfg,
            &fetcher,
            invalid,
            "/v1/chat/completions",
        ));
        assert_eq!(&out.body[..], &invalid[..]);

        let no_messages = br#"{"input":"![a](https://x/y.png)"}"#;
        let out = rt.block_on(maybe_transform_body(
            &cfg,
            &fetcher,
            no_messages,
            "/v1/responses",
        ));
        assert_eq!(&out.body[..], &no_messages[..]);
    }

    #[test]
    fn intake_disabled_leaves_body_and_never_fetches() {
        let cfg = cfg(&[("IMAGE_INTAKE", "0")]);
        let fetcher = MockFetcher::always_ok();
        let body =
            json!({"messages":[{"role":"user","content":format!("![a]({})", ELLA)}]}).to_string();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(maybe_transform_body(
            &cfg,
            &fetcher,
            body.as_bytes(),
            "/v1/chat/completions",
        ));
        assert_eq!(out.attached, 0);
        assert_eq!(out.body.as_ref(), body.as_bytes());
        assert_eq!(fetcher.call_count(), 0);
    }

    #[test]
    fn media_skip_reasons_appear_even_when_nothing_attached() {
        let cfg = cfg(&[]);
        let fetcher = MockFetcher::always_ok();
        let body = json!({"messages":[{"role":"user","content":
            "[audio](https://example.com/v.wav) and [video](https://example.com/c.mp4)"}]})
        .to_string();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(maybe_transform_body(
            &cfg,
            &fetcher,
            body.as_bytes(),
            "/v1/chat/completions",
        ));
        assert_eq!(out.attached, 0);
        assert_eq!(
            out.body.as_ref(),
            body.as_bytes(),
            "body untouched when nothing converted"
        );
        assert_eq!(
            out.skipped_strings(),
            vec!["audio=1(disabled)", "video=1(link-only)"]
        );
    }

    #[test]
    fn data_url_helper_round_trip() {
        let raw = b"hello";
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        assert_eq!(
            data_url_bytes(format!("data:audio/wav;base64,{}", encoded)),
            Some(raw.to_vec())
        );
        assert_eq!(data_url_bytes("garbage".to_string()), None);
        let _ = basename_from_url("https://x.example/a%20b.pdf?x=1");
    }
}
