//! Upstream header rules: whitelist, hop-by-hop strip, privacy strip,
//! User-Agent override/tagging and the OpenCode-only session injection.

use http::header::{HeaderName, HeaderValue};
use http::HeaderMap;

use crate::config::SlotConfig;
use crate::session::pick_session_id;

/// Hop-by-hop headers that must never be forwarded.
pub const HOP_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "upgrade",
];

/// Generic SDK/abuser UAs that are always replaced.
pub const GENERIC_UA_SUBSTRINGS: &[&str] = &[
    "python-requests",
    "python-urllib",
    "urllib3",
    "curl/",
    "wget/",
    "go-http-client",
    "axios",
    "node-fetch",
    "undici",
    "java/",
    "okhttp",
    "apache-httpclient",
];

/// Headers the bridge itself uses for routing; they must not travel.
const INTERNAL_HEADERS: &[&str] = &[
    "x-zen-forward-origin",
    "x-upstream",
    "x-zen-upstream",
    "x-zen-debug-token",
    "x-upload-token",
    "x-zen-admin-token",
];

/// Client network details that must never leak to the provider.
const PRIVACY_HEADERS: &[&str] = &[
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
    "forwarded",
];

/// Result of building the upstream header set.
#[derive(Debug, Clone)]
pub struct UpstreamHeaders {
    pub headers: HeaderMap,
    pub session_id: String,
    pub session_source: String,
    /// True when an `x-opencode-session` header was injected by the bridge.
    pub session_header_sent: bool,
}

fn is_forwarded_header(lk: &str) -> bool {
    lk == "authorization"
        || lk == "content-type"
        || lk == "accept"
        || lk == "accept-language"
        || lk == "accept-encoding"
        || lk.starts_with("x-")
        || lk.starts_with("anthropic-")
        || lk.starts_with("openai-")
        || lk.starts_with("stainless-")
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Build the whitespace/UA-tagging part; mirrors Python `build_upstream_headers`.
///
/// `neutral` means "relay to someone else's API" (forward mode): no session
/// header injection, generic proxy UA tag.
pub fn build_upstream_headers(
    slot: &SlotConfig,
    proxy_user_agent: &str,
    neutral: bool,
    incoming: &HeaderMap,
    body: &[u8],
    auth_value: &str,
    default_session: &str,
) -> UpstreamHeaders {
    let (session_id, session_source) = pick_session_id(incoming, body, auth_value, default_session);

    let mut out = HeaderMap::new();
    for (name, value) in incoming.iter() {
        let lk = name.as_str().to_ascii_lowercase();
        if HOP_HEADERS.contains(&lk.as_str())
            || PRIVACY_HEADERS.contains(&lk.as_str())
            || INTERNAL_HEADERS.contains(&lk.as_str())
        {
            continue;
        }
        if is_forwarded_header(&lk) {
            out.append(name.clone(), value.clone());
        }
    }

    // OpenCode-specific session header: only for the opencode slot, never for
    // a neutral relay (that is someone else's API).
    let session_header_sent = !neutral && slot.session_header;
    if session_header_sent {
        if let Ok(v) = HeaderValue::from_str(&session_id) {
            out.insert(HeaderName::from_static("x-opencode-session"), v);
        }
    }

    // User-Agent: override generic SDK names, keep real custom ones but tag.
    let incoming_ua = incoming
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let tag = if neutral {
        proxy_user_agent
    } else {
        &slot.ua_tag
    };
    let ua = if incoming_ua.is_empty()
        || GENERIC_UA_SUBSTRINGS
            .iter()
            .any(|g| incoming_ua.to_ascii_lowercase().contains(g))
    {
        tag.to_string()
    } else {
        format!("{} (via {})", tag, truncate_chars(incoming_ua, 120))
    };
    if let Ok(v) = HeaderValue::from_str(&ua) {
        out.insert(http::header::USER_AGENT, v);
    }

    UpstreamHeaders {
        headers: out,
        session_id,
        session_source,
        session_header_sent,
    }
}

/// CORS headers for the public API surface (`/v1/*` and the JSON metadata
/// routes). Deliberately **not** applied to `/img/*` or `/debug/*`.
pub fn cors_headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        http::header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, DELETE, PATCH, OPTIONS"),
    );
    h.insert(
        http::header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("*"),
    );
    h.insert(
        HeaderName::from_static("access-control-expose-headers"),
        HeaderValue::from_static(
            "X-Zen-Request-Id, X-Zen-Slot, X-Zen-Route-Reason, X-Zen-Key-Fp, X-Zen-Upstream-Status, X-Zen-Intake, X-Zen-Intake-Skipped, X-Zen-Compat",
        ),
    );
    h.insert(
        http::header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("86400"),
    );
    h
}

/// CORS headers minus `Access-Control-Max-Age` (JSON responses).
pub fn cors_headers_no_max_age() -> HeaderMap {
    let mut h = cors_headers();
    h.remove(http::header::ACCESS_CONTROL_MAX_AGE);
    h
}

/// Diagnostic response headers describing the routing decision.
pub fn zen_headers(
    req_id: &str,
    slot: &str,
    reason: &str,
    key_fp: &str,
    upstream_status: Option<i64>,
) -> HeaderMap {
    let mut h = HeaderMap::new();
    let mut put = |name: &'static str, value: &str| {
        if let Ok(v) = HeaderValue::from_str(value) {
            h.insert(HeaderName::from_static(name), v);
        }
    };
    put("x-zen-request-id", req_id);
    put("x-zen-slot", slot);
    put("x-zen-route-reason", reason);
    put(
        "x-zen-key-fp",
        if key_fp.is_empty() { "none" } else { key_fp },
    );
    if let Some(status) = upstream_status {
        put("x-zen-upstream-status", &status.to_string());
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::HashMap;

    fn slot() -> SlotConfig {
        let mut map = HashMap::new();
        map.insert("HOME".to_string(), "/tmp/zen-home".to_string());
        Config::from_map(&map)
            .unwrap()
            .slot("opencode")
            .unwrap()
            .clone()
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn whitelist_and_strips() {
        let h = headers(&[
            ("Authorization", "Bearer sk-x"),
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("Accept-Language", "en"),
            ("Accept-Encoding", "gzip"),
            ("X-Custom", "yes"),
            ("anthropic-version", "2023"),
            ("openai-beta", "x"),
            ("Cookie", "session=secret"),
            ("Origin", "https://janitorai.com"),
            ("Referer", "https://janitorai.com/"),
            ("X-Forwarded-For", "1.2.3.4"),
            ("X-Real-IP", "1.2.3.4"),
            ("Forwarded", "for=1.2.3.4"),
            ("X-Zen-Forward-Origin", "https://evil.example"),
            ("X-Upstream", "xiaomi"),
            ("X-Zen-Upstream", "deepseek"),
            ("Host", "bridge.local"),
            ("Content-Length", "42"),
            ("Transfer-Encoding", "chunked"),
            ("Connection", "keep-alive"),
            ("TE", "trailers"),
            ("Upgrade", "h2c"),
            ("Proxy-Authorization", "Basic x"),
        ]);
        let out = build_upstream_headers(
            &slot(),
            "janitorai-bridge/3.0.1",
            false,
            &h,
            b"",
            "Bearer sk-x",
            "default-session",
        );
        let names: Vec<String> = out
            .headers
            .keys()
            .map(|k| k.as_str().to_ascii_lowercase())
            .collect();
        for expected in [
            "authorization",
            "content-type",
            "accept",
            "accept-language",
            "accept-encoding",
            "x-custom",
            "anthropic-version",
            "openai-beta",
            "user-agent",
            "x-opencode-session",
        ] {
            assert!(
                names.contains(&expected.to_string()),
                "missing {expected}: {names:?}"
            );
        }
        for forbidden in [
            "cookie",
            "origin",
            "referer",
            "x-forwarded-for",
            "x-real-ip",
            "forwarded",
            "x-zen-forward-origin",
            "x-upstream",
            "x-zen-upstream",
            "x-zen-debug-token",
            "x-upload-token",
            "x-zen-admin-token",
            "host",
            "content-length",
            "transfer-encoding",
            "connection",
            "te",
            "upgrade",
            "proxy-authorization",
        ] {
            assert!(
                !names.contains(&forbidden.to_string()),
                "leaked {forbidden}: {names:?}"
            );
        }
    }

    #[test]
    fn ua_override_and_tagging() {
        let out = build_upstream_headers(
            &slot(),
            "janitorai-bridge/3.0.1",
            false,
            &headers(&[("User-Agent", "python-requests/2.31")]),
            b"",
            "Bearer sk-x",
            "d",
        );
        assert_eq!(
            out.headers.get("user-agent").unwrap().to_str().unwrap(),
            format!(
                "janitorai-bridge/{} (OpenCode-Go-Compatible)",
                crate::VERSION
            )
        );

        let real_ua = "Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/130.0";
        let out = build_upstream_headers(
            &slot(),
            "janitorai-bridge/3.0.1",
            false,
            &headers(&[("User-Agent", real_ua)]),
            b"",
            "Bearer sk-x",
            "d",
        );
        let ua = out.headers.get("user-agent").unwrap().to_str().unwrap();
        assert!(ua.contains("(via Mozilla/5.0"), "{ua}");
        assert!(ua.contains("OpenCode-Go-Compatible"), "{ua}");
    }

    #[test]
    fn opencode_session_only_for_opencode_and_not_neutral() {
        let out = build_upstream_headers(
            &slot(),
            "ua",
            false,
            &HeaderMap::new(),
            b"",
            "",
            "default-session",
        );
        assert!(out.session_header_sent);
        assert_eq!(
            out.headers.get("x-opencode-session").unwrap(),
            "default-session"
        );

        let out = build_upstream_headers(
            &slot(),
            "ua",
            true,
            &HeaderMap::new(),
            b"",
            "Bearer sk-x",
            "default-session",
        );
        assert!(!out.session_header_sent);
        assert!(out.headers.get("x-opencode-session").is_none());
    }

    #[test]
    fn cors_headers_match_python() {
        let h = cors_headers();
        assert_eq!(h.get("access-control-allow-origin").unwrap(), "*");
        assert_eq!(h.get("access-control-allow-headers").unwrap(), "*");
        assert!(h
            .get("access-control-expose-headers")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("X-Zen-Request-Id"));
        assert!(cors_headers_no_max_age()
            .get("access-control-max-age")
            .is_none());
    }

    #[test]
    fn zen_headers_are_non_secret_metadata() {
        let h = zen_headers("abcd1234", "xiaomi", "path:/xiaomi", "deadbeef", Some(401));
        assert_eq!(h.get("x-zen-request-id").unwrap(), "abcd1234");
        assert_eq!(h.get("x-zen-slot").unwrap(), "xiaomi");
        assert_eq!(h.get("x-zen-route-reason").unwrap(), "path:/xiaomi");
        assert_eq!(h.get("x-zen-key-fp").unwrap(), "deadbeef");
        assert_eq!(h.get("x-zen-upstream-status").unwrap(), "401");
    }
}
