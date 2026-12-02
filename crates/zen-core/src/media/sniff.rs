//! Magic-byte sniffing for non-image media (audio/files). Declared
//! content-types and extensions are advisory only: the bytes decide whether a
//! ref is supported, and unsupported refs stay as visible text links.
//!
//! v1 deliberately does **not** parse PDFs: they are attached as opaque file
//! bytes for provider file APIs (`{"type":"file", ...}`), never extracted
//! in-process.

/// Recognised audio format for OpenAI's `input_audio` part: `wav` or `mp3`.
pub fn sniff_audio(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some("wav");
    }
    if bytes.len() >= 3 && &bytes[0..3] == b"ID3" {
        return Some("mp3");
    }
    // MPEG audio frame sync (0xFFE…): good enough for mp3 containers.
    if bytes.len() >= 2
        && bytes[0] == 0xFF
        && (bytes[1] & 0xE0) == 0xE0
        && (bytes[1] & 0x18) != 0x08
    // reject MPEG 2.5/4 reserved combos
    {
        return Some("mp3");
    }
    None
}

fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => return false,
    };
    if text.chars().any(|c| c == '\u{0}') {
        return false;
    }
    let printable = text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .count();
    // Allow a few odd bytes (BOM/encoding leftovers) but require mostly text.
    printable * 10 >= text.chars().count() * 9
}

/// Recognised attachment MIME for v1: PDF or UTF-8 text. `None` means
/// unsupported -> the link stays visible in the chat text.
pub fn sniff_attachment(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 5 && &bytes[0..5] == b"%PDF-" {
        return Some("application/pdf");
    }
    if looks_like_text(bytes) {
        return Some("text/plain");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&[0x24, 0, 0, 0]);
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&[0u8; 16]);
        bytes
    }

    #[test]
    fn audio_sniffing() {
        assert_eq!(sniff_audio(&wav()), Some("wav"));
        let mut mp3 = b"ID3".to_vec();
        mp3.extend_from_slice(&[0u8; 16]);
        assert_eq!(sniff_audio(&mp3), Some("mp3"));
        let frame_sync = [0xFFu8, 0xFB, 0x90, 0x64];
        assert_eq!(sniff_audio(&frame_sync), Some("mp3"));
        assert_eq!(sniff_audio(b"not audio"), None);
        assert_eq!(sniff_audio(b""), None);
    }

    #[test]
    fn attachment_sniffing() {
        assert_eq!(
            sniff_attachment(b"%PDF-1.7\n1 0 obj"),
            Some("application/pdf")
        );
        assert_eq!(
            sniff_attachment(b"hello world\nsecond line"),
            Some("text/plain")
        );
        assert_eq!(sniff_attachment(b"{\"ok\":true}"), Some("text/plain"));
        assert_eq!(sniff_attachment(&[0u8, 1, 2, 3, 255]), None);
        assert_eq!(sniff_attachment(b""), None);
    }
}
