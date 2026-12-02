//! URL extraction and text stripping for media intake.
//!
//! Link-in-text is the wire contract (JanitorAI is text-only):
//! - images (existing, unchanged): `![alt](https://…png)` and bare image URLs;
//! - media v1 (new, behind capability flags): `[audio](url)`, `[video](url)`,
//!   `[file:name.pdf](url)` and `[file](url)`.
//!
//! Ordinary `[label](url)` links are never hijacked; `[video]` is link-only in
//! v1. The Rust port fixes the double-escaped lookaround bug in Python
//! `_strip_urls_from_text`.

use std::sync::OnceLock;

fn markdown_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"!\[([^\]]*)\]\(\s*(https?://[^\s)\]"'>,;]+)"#).expect("markdown re")
    })
}

fn bare_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?i)https?://[^\s)\]"'<>]+\.(?:png|jpe?g|webp|gif)(?:\?[^\s)\]"'<>]*)?"#,
        )
        .expect("bare re")
    })
}

fn audio_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"\[audio\]\(\s*(https?://[^\s)\]"'>,;]+)"#).expect("audio re")
    })
}

fn video_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"\[video\]\(\s*(https?://[^\s)\]"'>,;]+)"#).expect("video re")
    })
}

fn file_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"\[file(?::([^\]]+))?\]\(\s*(https?://[^\s)\]"'>,;]+)"#)
            .expect("file re")
    })
}

/// Media kind carried by a link inside message text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    File,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Audio => "audio",
            MediaKind::Video => "video",
            MediaKind::File => "file",
        }
    }
}

/// One extracted media reference (kind + URL + optional filename + position).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaRef {
    pub kind: MediaKind,
    pub url: String,
    pub name: Option<String>,
    /// Byte offset in the source text (reading order).
    pub pos: usize,
}

/// True if the text contains any image-ish reference (cheap pre-check).
pub fn contains_image_ref(text: &str) -> bool {
    text.contains("![") || bare_re().is_match(text)
}

/// True if the text contains any media reference at all (cheap pre-check).
pub fn contains_media_ref(text: &str) -> bool {
    contains_image_ref(text)
        || text.contains("[audio](")
        || text.contains("[video](")
        || text.contains("[file")
}

fn bare_image_refs(text: &str, markdown_spans: &[(usize, usize)]) -> Vec<MediaRef> {
    let mut out = Vec::new();
    for m in bare_re().find_iter(text) {
        let start = m.start();
        // Skip bare URLs already inside a markdown image `![…](…)` match.
        if markdown_spans
            .iter()
            .any(|(s, e)| start >= *s && start < *e)
        {
            continue;
        }
        // The Python regex has a `(?<![()\[\]])` lookbehind; Rust's regex crate
        // has no lookbehind, so apply the same rule manually.
        if let Some(prev) = text[..start].chars().next_back() {
            if matches!(prev, '(' | ')' | '[' | ']') {
                continue;
            }
        }
        out.push(MediaRef {
            kind: MediaKind::Image,
            url: m.as_str().to_string(),
            name: None,
            pos: start,
        });
    }
    out
}

/// Ordered media refs in text: images, audio, video and file links, sorted by
/// their position in the text (reading order).
pub fn extract_media_refs(text: &str) -> Vec<MediaRef> {
    let mut refs: Vec<MediaRef> = Vec::new();
    let mut image_spans: Vec<(usize, usize)> = Vec::new();
    for caps in markdown_re().captures_iter(text) {
        let (Some(whole), Some(url)) = (caps.get(0), caps.get(2)) else {
            continue;
        };
        image_spans.push((whole.start(), whole.end()));
        refs.push(MediaRef {
            kind: MediaKind::Image,
            url: url.as_str().to_string(),
            name: None,
            pos: whole.start(),
        });
    }
    for caps in audio_re().captures_iter(text) {
        if let Some(url) = caps.get(1) {
            refs.push(MediaRef {
                kind: MediaKind::Audio,
                url: url.as_str().to_string(),
                name: None,
                pos: caps.get(0).map(|m| m.start()).unwrap_or(0),
            });
        }
    }
    for caps in video_re().captures_iter(text) {
        if let Some(url) = caps.get(1) {
            refs.push(MediaRef {
                kind: MediaKind::Video,
                url: url.as_str().to_string(),
                name: None,
                pos: caps.get(0).map(|m| m.start()).unwrap_or(0),
            });
        }
    }
    for caps in file_re().captures_iter(text) {
        let (Some(url), Some(whole)) = (caps.get(2), caps.get(0)) else {
            continue;
        };
        let name = caps.get(1).map(|m| m.as_str().trim().to_string());
        refs.push(MediaRef {
            kind: MediaKind::File,
            url: url.as_str().to_string(),
            name: name.filter(|n| !n.is_empty()),
            pos: whole.start(),
        });
    }
    refs.extend(bare_image_refs(text, &image_spans));
    refs.sort_by_key(|r| r.pos);
    // Dedupe exact URLs, keeping the first (earliest) mention.
    let mut seen = std::collections::HashSet::new();
    refs.retain(|r| seen.insert(r.url.clone()));
    refs
}

/// Ordered unique image URLs in text (compat helper; image kinds only).
pub fn extract_urls(text: &str) -> Vec<String> {
    extract_media_refs(text)
        .into_iter()
        .filter(|r| r.kind == MediaKind::Image)
        .map(|r| r.url)
        .collect()
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '/' || c == '-'
}

fn is_strip_trailer(c: char) -> bool {
    matches!(c, ')' | ']' | '"' | '\'' | '>' | ',' | ';')
}

/// Remove one bare URL occurrence plus up to two trailer characters, but only
/// when it is not glued to another word/path (the fixed lookaround).
fn strip_bare_occurrence(text: &str, url: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(found) = text[cursor..].find(url) {
        let start = cursor + found;
        let end = start + url.len();
        let prev_ok = text[..start]
            .chars()
            .next_back()
            .map(|c| !is_word_char(c))
            .unwrap_or(true);
        let mut trailer_end = end;
        let mut trailing = 0;
        for c in text[end..].chars() {
            if trailing < 2 && is_strip_trailer(c) {
                trailer_end += c.len_utf8();
                trailing += 1;
            } else {
                break;
            }
        }
        let next_ok = text[trailer_end..]
            .chars()
            .next()
            .map(|c| !is_word_char(c))
            .unwrap_or(true);
        if prev_ok && next_ok {
            out.push_str(&text[cursor..start]);
            cursor = trailer_end;
        } else {
            out.push_str(&text[cursor..end]);
            cursor = end;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

fn skip_whitespace(text: &str, mut index: usize) -> usize {
    while text[index..]
        .chars()
        .next()
        .map(|c| c == ' ' || c == '\t')
        .unwrap_or(false)
    {
        index += 1;
    }
    index
}

/// Remove one `![alt](url` markdown occurrence plus up to two trailer chars.
fn strip_markdown_occurrence(text: &str, url: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find("![") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("](") else {
            out.push_str(&rest[..open + 2]);
            rest = &rest[open + 2..];
            continue;
        };
        let url_start = skip_whitespace(rest, open + 2 + close + 2);
        if rest[url_start..].starts_with(url) {
            let mut end = url_start + url.len();
            let mut trailing = 0;
            while trailing < 2 {
                match rest[end..].chars().next() {
                    Some(c) if is_strip_trailer(c) => {
                        end += c.len_utf8();
                        trailing += 1;
                    }
                    _ => break,
                }
            }
            out.push_str(&rest[..open]);
            rest = &rest[end..];
        } else {
            out.push_str(&rest[..open + 2]);
            rest = &rest[open + 2..];
        }
    }
    out.push_str(rest);
    out
}

/// Remove one media link occurrence. `open_pattern` is e.g. `[audio](`
/// (for file links use `[file` and rely on the generic `name` selector).
fn strip_media_occurrence(text: &str, url: &str, open_pattern: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find(open_pattern) {
        let is_media_open = if open_pattern == "[file" {
            rest[open..].starts_with("[file](") || rest[open..].starts_with("[file:")
        } else {
            true
        };
        if !is_media_open {
            out.push_str(&rest[..open + open_pattern.len()]);
            rest = &rest[open + open_pattern.len()..];
            continue;
        }
        let Some(close) = rest[open..].find("](") else {
            out.push_str(&rest[..open + open_pattern.len()]);
            rest = &rest[open + open_pattern.len()..];
            continue;
        };
        let url_start = skip_whitespace(rest, open + close + 2);
        if rest[url_start..].starts_with(url) {
            let mut end = url_start + url.len();
            let mut trailing = 0;
            while trailing < 2 {
                match rest[end..].chars().next() {
                    Some(c) if is_strip_trailer(c) => {
                        end += c.len_utf8();
                        trailing += 1;
                    }
                    _ => break,
                }
            }
            out.push_str(&rest[..open]);
            rest = &rest[end..];
        } else {
            out.push_str(&rest[..open + open_pattern.len()]);
            rest = &rest[open + open_pattern.len()..];
        }
    }
    out.push_str(rest);
    out
}

/// Remove exactly the given URLs (image markdown, bare, or media link forms)
/// from text and collapse blank runs (newlines preserved).
pub fn strip_urls_from_text(text: &str, urls_to_strip: &[String]) -> String {
    let mut text = text.to_string();
    for url in urls_to_strip {
        text = strip_markdown_occurrence(&text, url);
        for keyword in ["[audio](", "[video](", "[file"] {
            text = strip_media_occurrence(&text, url, keyword);
        }
        text = strip_bare_occurrence(&text, url);
    }
    let collapse = regex::Regex::new(r"[ \t]{2,}").expect("collapse re");
    collapse.replace_all(&text, " ").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ELLA: &str = "https://ella.janitorai.com/media-approved/RK6nu6wEIoWiNcaKilNdk.webp";

    #[test]
    fn markdown_extraction() {
        assert_eq!(
            extract_urls(&format!("look ![cat]({}) !", ELLA)),
            vec![ELLA.to_string()]
        );
        assert_eq!(
            extract_urls("![A image](https://wallpapers.com/images/hd/cat.jpg)"),
            vec!["https://wallpapers.com/images/hd/cat.jpg".to_string()]
        );
    }

    #[test]
    fn bare_extraction_and_query_strings() {
        assert_eq!(
            extract_urls("see https://example.com/pic.png?sig=abc now"),
            vec!["https://example.com/pic.png?sig=abc".to_string()]
        );
        assert_eq!(
            extract_urls("https://example.com/pic.JPEG"),
            vec!["https://example.com/pic.JPEG".to_string()]
        );
        assert!(extract_urls("https://example.com/pic.txt").is_empty());
    }

    #[test]
    fn ordinary_markdown_links_are_not_hijacked() {
        let text = "[a normal link](https://example.com/file.png)";
        assert!(
            extract_media_refs(text).is_empty(),
            "markdown link must stay a link"
        );
        let text = "see (https://example.com/file.png) in parens";
        assert!(extract_media_refs(text).is_empty());
        assert!(extract_media_refs("[label](https://example.com/a.pdf)").is_empty());
    }

    #[test]
    fn dedupe_preserves_order_and_markdown_before_bare() {
        let text = format!(
            "![a]({ella}) then ![b](https://x.example/z.png) then {ella} again",
            ella = ELLA
        );
        let urls = extract_urls(&text);
        assert_eq!(
            urls,
            vec![ELLA.to_string(), "https://x.example/z.png".to_string()]
        );
    }

    #[test]
    fn media_refs_parse_audio_video_and_file_forms() {
        let text = "voice [audio](https://x.example/v.wav) clip [video](https://x.example/c.mp4) \
                    doc [file:report.pdf](https://x.example/r.pdf) other [file](https://x.example/plain.txt)";
        let refs = extract_media_refs(text);
        let kinds: Vec<MediaKind> = refs.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                MediaKind::Audio,
                MediaKind::Video,
                MediaKind::File,
                MediaKind::File
            ]
        );
        assert_eq!(refs[0].url, "https://x.example/v.wav");
        assert_eq!(refs[2].name.as_deref(), Some("report.pdf"));
        assert_eq!(refs[3].name, None);
    }

    #[test]
    fn media_refs_reading_order_across_kinds() {
        let text = "[file:a.pdf](https://x.example/a.pdf) then ![img](https://x.example/i.png) \
                    then [audio](https://x.example/b.wav)";
        let refs = extract_media_refs(text);
        assert_eq!(
            refs.iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![MediaKind::File, MediaKind::Image, MediaKind::Audio]
        );
    }

    #[test]
    fn contains_media_ref_fast_path() {
        assert!(contains_media_ref("x ![a](https://x/y.png)"));
        assert!(contains_media_ref("see https://x/y.png"));
        assert!(contains_media_ref("[audio](https://x/y.wav)"));
        assert!(contains_media_ref("[file:x.pdf](https://x/y.pdf)"));
        assert!(!contains_media_ref("plain text"));
        assert!(!contains_media_ref("https://x/y.txt"));
    }

    #[test]
    fn strip_markdown_and_bare_forms() {
        let text = format!("a ![cat]({}) b {} c", ELLA, ELLA);
        let stripped = strip_urls_from_text(&text, &[ELLA.to_string()]);
        assert!(!stripped.contains("ella.janitorai"), "{stripped}");
        assert!(!stripped.contains("!["), "{stripped}");
        assert!(stripped.contains("a b c"), "{stripped}");
    }

    #[test]
    fn strip_media_link_forms() {
        let audio = "https://x.example/voice.wav";
        let file = "https://x.example/report.pdf";
        let text = format!("hi [audio]({}) and [file:r.pdf]({}) bye", audio, file);
        let stripped = strip_urls_from_text(&text, &[audio.to_string(), file.to_string()]);
        assert!(!stripped.contains("voice.wav"), "{stripped}");
        assert!(!stripped.contains("report.pdf"), "{stripped}");
        assert!(
            stripped.contains("hi") && stripped.contains("bye"),
            "{stripped}"
        );
    }

    #[test]
    fn strip_malformed_markdown_with_trailing_quote() {
        let url = "https://wallpapers.com/images/hd/cat.jpg";
        let text = format!("a ![A image]({}\" b", url);
        let stripped = strip_urls_from_text(&text, &[url.to_string()]);
        assert!(!stripped.contains("cat.jpg"), "{stripped}");
        assert!(!stripped.contains("!["), "{stripped}");
        assert!(stripped.contains("a b"), "{stripped}");
    }

    #[test]
    fn strip_does_not_eat_glued_text() {
        // The Python double-escaped lookaround bug could strip a glued URL;
        // fixed behaviour must leave it alone.
        let url = "https://x.example/z.png";
        let text = format!("prefix{}suffix", url);
        let stripped = strip_urls_from_text(&text, &[url.to_string()]);
        assert_eq!(stripped, text);
    }

    #[test]
    fn contains_image_ref_fast_path() {
        assert!(contains_image_ref("x ![a](https://x/y.png)"));
        assert!(contains_image_ref("see https://x/y.png"));
        assert!(!contains_image_ref("plain text"));
        assert!(!contains_image_ref("https://x/y.txt"));
    }
}
