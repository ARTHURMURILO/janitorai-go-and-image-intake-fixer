//! OpenCode session derivation and selection.
//!
//! Ported from Python `derive_session_from_auth` / `pick_session_id` /
//! `get_default_session`, including UUIDv5 + SHA-256 parity so an existing
//! `SESSION_FILE` and provider-side cache keys keep working across the rewrite.

use std::path::Path;

use http::HeaderMap;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Read the persistent default session id, creating `SESSION_FILE` if absent.
pub fn get_default_session(session_file: &Path) -> String {
    if let Ok(existing) = std::fs::read_to_string(session_file) {
        let sid = existing.trim();
        if !sid.is_empty() {
            return sid.to_string();
        }
    }
    let sid = format!("zen-bridge-{}", Uuid::new_v4());
    if let Some(parent) = session_file.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    if let Err(e) = std::fs::write(session_file, format!("{}\n", sid)) {
        tracing::warn!("Could not persist session file: {}", e);
    } else {
        tracing::info!("Generated new default session ID: {}", sid);
    }
    sid
}

/// Deterministic stable session per API key (raw Authorization value hashed).
/// Python: `sha256(auth_value.strip())[:16]` then UUID5(NAMESPACE_URL,
/// "zen-bridge:<digest>").
pub fn derive_session_from_auth(auth_value: &str) -> Option<String> {
    if auth_value.trim().is_empty() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(auth_value.trim().as_bytes());
    let digest = hex_lower(&hasher.finalize());
    let digest = &digest[..16];
    Some(
        Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("zen-bridge:{}", digest).as_bytes(),
        )
        .to_string(),
    )
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

/// Strip a `Bearer ` prefix (case-insensitive) leaving the raw token.
pub fn bearer_token(auth_value: &str) -> String {
    let v = auth_value.trim();
    if v.len() >= 7 && v[..7].eq_ignore_ascii_case("bearer ") {
        v[7..].trim().to_string()
    } else {
        v.to_string()
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

const NATIVE_SESSION_HEADERS: &[&str] = &[
    "x-session-id",
    "x-codex-session",
    "x-claude-code-session",
    "anthropic-session-id",
    "x-anthropic-session",
    "x-stainless-session-id",
    "x-request-id",
];

/// Resolution order: client `x-opencode-session` > native session headers >
/// body conversation ids > per-key derived > persisted default.
pub fn pick_session_id(
    headers: &HeaderMap,
    body: &[u8],
    auth_value: &str,
    default_session: &str,
) -> (String, String) {
    // 1. Direct client header.
    if let Some(v) = header_str(headers, "x-opencode-session") {
        let v = v.trim();
        if !v.is_empty() {
            return (v.to_string(), "client".to_string());
        }
    }

    // 2. Native session headers from validated clients.
    let mut candidates: Vec<(String, String)> = Vec::new();
    for (name, value) in headers.iter() {
        if let Ok(v) = value.to_str() {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            let lk = name.as_str().to_ascii_lowercase();
            let is_native = NATIVE_SESSION_HEADERS.contains(&lk.as_str())
                || (lk.starts_with("x-") && lk.contains("session"));
            if is_native {
                candidates.push((lk, v.to_string()));
            }
        }
    }
    if !candidates.is_empty() {
        if let Some((k, v)) = candidates.iter().find(|(k, _)| k.contains("opencode")) {
            return (v.clone(), format!("native:{}", k));
        }
        let (k, v) = &candidates[0];
        return (v.clone(), format!("native:{}", k));
    }

    // 3. Body-embedded conversation identifiers.
    if !body.is_empty() {
        if let Ok(serde_json::Value::Object(obj)) =
            serde_json::from_slice::<serde_json::Value>(body)
        {
            for field in [
                "session_id",
                "sessionId",
                "conversation_id",
                "conversationId",
                "chat_id",
                "chatId",
            ] {
                if let Some(v) = obj.get(field).and_then(|v| v.as_str()) {
                    if !v.trim().is_empty() {
                        return (v.trim().to_string(), format!("body:{}", field));
                    }
                }
            }
            if let Some(user) = obj.get("user").and_then(|u| u.as_str()) {
                if !user.trim().is_empty() {
                    let stable = Uuid::new_v5(
                        &Uuid::NAMESPACE_URL,
                        format!("zen-bridge-user:{}", user.trim()).as_bytes(),
                    )
                    .to_string();
                    return (stable, "body:user-derived".to_string());
                }
            }
        }
    }

    // 4. Per-key deterministic session.
    if let Some(derived) = derive_session_from_auth(auth_value) {
        return (derived, "derived:api-key".to_string());
    }

    // 5. Global fallback.
    (default_session.to_string(), "default".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_token_parsing() {
        assert_eq!(bearer_token("Bearer abc"), "abc");
        assert_eq!(bearer_token("bearer   abc "), "abc");
        assert_eq!(bearer_token("raw-key"), "raw-key");
        assert_eq!(bearer_token(""), "");
    }

    #[test]
    fn session_derivation_is_stable_and_not_the_key() {
        let a = derive_session_from_auth("Bearer sk-test-123").unwrap();
        let b = derive_session_from_auth("Bearer sk-test-123").unwrap();
        let c = derive_session_from_auth("Bearer sk-test-999").unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        // UUID syntax + deterministic UUID5 (version nibble 5)
        assert_eq!(&a[14..15], "5");
        // exact parity with Python is pinned by the known vector below
        assert_eq!(
            derive_session_from_auth("Bearer sk-testkey-123456").unwrap(),
            python_vector()
        );
    }

    /// Computed with Python:
    /// `uuid.uuid5(uuid.NAMESPACE_URL, "zen-bridge:" + sha256("Bearer sk-testkey-123456").hexdigest()[:16])`
    fn python_vector() -> String {
        "e50493a2-39d7-536a-8e27-975b24aa8c50".to_string()
    }

    #[test]
    fn session_precedence() {
        let mut headers = HeaderMap::new();
        headers.insert("x-opencode-session", "client-session".parse().unwrap());
        let (sid, src) = pick_session_id(&headers, b"", "Bearer k", "default");
        assert_eq!((sid.as_str(), src.as_str()), ("client-session", "client"));

        let mut headers = HeaderMap::new();
        headers.insert("x-session-id", "native-1".parse().unwrap());
        let (sid, src) = pick_session_id(&headers, b"", "Bearer k", "default");
        assert_eq!(
            (sid.as_str(), src.as_str()),
            ("native-1", "native:x-session-id")
        );

        let body = br#"{"session_id":"body-sess","messages":[]}"#;
        let (sid, src) = pick_session_id(&HeaderMap::new(), body, "Bearer k", "default");
        assert_eq!(
            (sid.as_str(), src.as_str()),
            ("body-sess", "body:session_id")
        );

        let body = br#"{"user":"jane","messages":[]}"#;
        let (_, src) = pick_session_id(&HeaderMap::new(), body, "Bearer k", "default");
        assert_eq!(src, "body:user-derived");

        let (sid, src) = pick_session_id(&HeaderMap::new(), b"", "Bearer k", "default");
        assert_eq!(src, "derived:api-key");
        assert_eq!(sid, derive_session_from_auth("Bearer k").unwrap());

        let (sid, src) = pick_session_id(&HeaderMap::new(), b"", "", "default");
        assert_eq!((sid.as_str(), src.as_str()), ("default", "default"));
    }

    #[test]
    fn default_session_file_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session");
        let a = get_default_session(&file);
        let b = get_default_session(&file);
        assert_eq!(a, b);
        assert!(a.starts_with("zen-bridge-"));
    }
}
