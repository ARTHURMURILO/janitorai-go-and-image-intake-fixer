//! `zen doctor` / `/api/doctor`: config validation, store round-trip, local
//! self-tests and per-slot `/models` probes with classification.
//!
//! Slot probing is behind the [`SlotProber`] trait so tests inject a mock and
//! never reach a real provider.

use futures::future::BoxFuture;
use serde::Serialize;
use serde_json::Value;

use crate::config::Config;
use crate::intake::extract::extract_urls;
use crate::media::image::encode_data_url;
use crate::net::{is_fetchable_public_url, is_private_ip_str, SystemResolver};
use crate::preview::{preview_input_from_payload, preview_route};
use crate::routing::resolve_route;

/// Classification of a slot probe result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProbeKind {
    Ok,
    Auth401,
    Entitlement403,
    NotFound404,
    WafHtml,
    HttpOther,
    Dns,
    Tls,
    Timeout,
    Connection,
}

impl ProbeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProbeKind::Ok => "ok",
            ProbeKind::Auth401 => "auth-401",
            ProbeKind::Entitlement403 => "entitlement-403",
            ProbeKind::NotFound404 => "not-found-404",
            ProbeKind::WafHtml => "waf-html",
            ProbeKind::HttpOther => "http-other",
            ProbeKind::Dns => "dns",
            ProbeKind::Tls => "tls",
            ProbeKind::Timeout => "timeout",
            ProbeKind::Connection => "connection",
        }
    }

    pub fn is_transport_failure(self) -> bool {
        matches!(
            self,
            ProbeKind::Dns | ProbeKind::Tls | ProbeKind::Timeout | ProbeKind::Connection
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProbeResult {
    pub kind: Option<ProbeKind>,
    pub status: Option<u16>,
    pub content_type: Option<String>,
    pub body_snippet: String,
}

impl ProbeResult {
    pub fn transport(kind: ProbeKind) -> Self {
        Self {
            kind: Some(kind),
            ..Default::default()
        }
    }
}

/// Probe one slot base (`GET {base}/models`) with an optional key.
pub trait SlotProber: Send + Sync {
    fn probe<'a>(&'a self, url: &'a str, key: Option<&'a str>) -> BoxFuture<'a, ProbeResult>;
}

/// Classify a probe response from its status/content-type/body.
pub fn classify_response(status: u16, content_type: &str, body: &str) -> ProbeKind {
    let ct = content_type.to_ascii_lowercase();
    let looks_html = ct.contains("text/html")
        || body.trim_start().starts_with("<!doctype")
        || body.trim_start().starts_with("<html");
    match status {
        200..=299 => {
            if looks_html {
                ProbeKind::WafHtml
            } else {
                ProbeKind::Ok
            }
        }
        401 => ProbeKind::Auth401,
        403 => ProbeKind::Entitlement403,
        404 => ProbeKind::NotFound404,
        _ if looks_html => ProbeKind::WafHtml,
        _ => ProbeKind::HttpOther,
    }
}

fn classify_transport_error(err: &reqwest::Error) -> ProbeKind {
    if err.is_timeout() {
        return ProbeKind::Timeout;
    }
    let text = format!("{err:?}").to_ascii_lowercase();
    if text.contains("dns") || text.contains("name or service not known") {
        return ProbeKind::Dns;
    }
    if text.contains("certificate")
        || text.contains("tls")
        || text.contains("handshake")
        || text.contains("ssl")
    {
        return ProbeKind::Tls;
    }
    ProbeKind::Connection
}

/// Real HTTP prober used by the `zen doctor` CLI.
pub struct HttpProber {
    client: reqwest::Client,
}

impl HttpProber {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .expect("doctor client"),
        }
    }
}

impl Default for HttpProber {
    fn default() -> Self {
        Self::new()
    }
}

impl SlotProber for HttpProber {
    fn probe<'a>(&'a self, url: &'a str, key: Option<&'a str>) -> BoxFuture<'a, ProbeResult> {
        Box::pin(async move {
            let mut request = self.client.get(url);
            if let Some(key) = key {
                request = request.header("Authorization", format!("Bearer {}", key));
            }
            match request.send().await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let content_type = response
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let bytes = response.bytes().await.unwrap_or_default();
                    let body =
                        crate::diagnostics::redact_text(&String::from_utf8_lossy(&bytes), 512);
                    ProbeResult {
                        kind: Some(classify_response(status, &content_type, &body)),
                        status: Some(status),
                        content_type: Some(content_type),
                        body_snippet: body,
                    }
                }
                Err(err) => ProbeResult::transport(classify_transport_error(&err)),
            }
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DoctorCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub version: String,
    pub checks: Vec<DoctorCheck>,
    pub warnings: Vec<String>,
    pub route_map: Vec<Value>,
}

impl DoctorReport {
    pub fn failed(&self) -> Vec<&DoctorCheck> {
        self.checks.iter().filter(|c| !c.ok).collect()
    }
}

/// Tiny valid 1x1 PNG used for the local encode self-test.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

fn route_map(cfg: &Config) -> Vec<Value> {
    cfg.upstreams
        .iter()
        .map(|slot| {
            serde_json::json!({
                "slot": slot.name,
                "base": slot.base,
                "label": slot.label,
                "paths": slot.paths,
                "key_prefix": slot.key_prefix,
                "model_prefixes": slot.model_prefixes,
                "session_header": slot.session_header,
            })
        })
        .collect()
}

/// Local (no network) configuration + store + transform checks.
pub fn local_checks(cfg: &Config) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();

    checks.push(DoctorCheck {
        name: "config".to_string(),
        ok: cfg.slot(&cfg.default_provider).is_some(),
        detail: format!(
            "{} slot(s) configured; default {}; model routing {}; error enrich {}",
            cfg.upstreams.len(),
            cfg.default_provider,
            if cfg.model_routing { "ON" } else { "off" },
            if cfg.error_enrich { "on" } else { "off" }
        ),
        probe: None,
        status: None,
    });

    // Store writability: write + read back + delete a temp file.
    let store_ok = (|| -> Result<String, String> {
        std::fs::create_dir_all(&cfg.image_dir)
            .map_err(|e| format!("cannot create {}: {}", cfg.image_dir.display(), e))?;
        let probe = cfg
            .image_dir
            .join(format!(".doctor-{}", uuid::Uuid::new_v4()));
        std::fs::write(&probe, b"zen-doctor").map_err(|e| format!("write failed: {}", e))?;
        let read = std::fs::read(&probe).map_err(|e| format!("read failed: {}", e))?;
        let _ = std::fs::remove_file(&probe);
        if read != b"zen-doctor" {
            return Err("read-back mismatch".to_string());
        }
        Ok(format!(
            "store dir {} writable; quota {} bytes",
            cfg.image_dir.display(),
            cfg.image_dir_max_bytes
        ))
    })();
    checks.push(DoctorCheck {
        name: "store_write".to_string(),
        ok: store_ok.is_ok(),
        detail: store_ok.unwrap_or_else(|e| e),
        probe: None,
        status: None,
    });

    // Session file policy is evaluated lazily; only test the parent dir.
    let session_parent_ok = cfg
        .session_file
        .parent()
        .map(|p| p.as_os_str().is_empty() || p.exists() || std::fs::create_dir_all(p).is_ok())
        .unwrap_or(true);
    checks.push(DoctorCheck {
        name: "session_file".to_string(),
        ok: session_parent_ok,
        detail: format!(
            "session file {} (parent writable)",
            cfg.session_file.display()
        ),
        probe: None,
        status: None,
    });

    // Route table: the canonical JanitorAI path must resolve to the default slot.
    let decision = resolve_route(
        cfg,
        "/v1/chat/completions",
        "POST",
        "Bearer doctor-key",
        &http::HeaderMap::new(),
        br#"{"model":"doctor","messages":[]}"#,
    );
    checks.push(DoctorCheck {
        name: "route_table".to_string(),
        ok: decision.is_some(),
        detail: match &decision {
            Some(d) => format!("POST /v1/chat/completions -> {} ({})", d.slot, d.reason),
            None => "POST /v1/chat/completions has no route".to_string(),
        },
        probe: None,
        status: None,
    });

    // Image intake transform self-test: extraction + data-URL encode.
    let urls = extract_urls("![a](https://example.com/a.png)");
    let data_url = encode_data_url("image/png", TINY_PNG, 1568, 50_000_000);
    checks.push(DoctorCheck {
        name: "image_intake".to_string(),
        ok: urls.len() == 1 && data_url.starts_with("data:image/png;base64,"),
        detail: format!(
            "extraction found {} URL(s); 1x1 PNG encodes to {} bytes",
            urls.len(),
            data_url.len()
        ),
        probe: None,
        status: None,
    });

    // SSRF gate sanity.
    checks.push(DoctorCheck {
        name: "ssrf_gate".to_string(),
        ok: is_private_ip_str("127.0.0.1")
            && is_private_ip_str("169.254.169.254")
            && is_private_ip_str("fd00::1")
            && !is_fetchable_public_url(&SystemResolver, "http://127.0.0.1:8081/x")
            && !is_fetchable_public_url(&SystemResolver, "file:///etc/passwd"),
        detail: "loopback/private targets are refused; public resolution required".to_string(),
        probe: None,
        status: None,
    });

    // Route preview self-test (public dry-run endpoint contract).
    let preview = preview_route(
        cfg,
        &preview_input_from_payload(&serde_json::json!({
            "path": "/v1/chat/completions",
            "model": "doctor",
            "authorization": "Bearer doctor-key",
        })),
    );
    checks.push(DoctorCheck {
        name: "route_preview".to_string(),
        ok: preview.get("ok").and_then(|v| v.as_bool()).unwrap_or(false),
        detail: format!(
            "preview slot {} reason {}",
            preview.get("slot").unwrap_or(&Value::Null),
            preview.get("reason").unwrap_or(&Value::Null)
        ),
        probe: None,
        status: None,
    });

    checks
}

/// Full doctor run: local checks + one `/models` probe per configured slot.
pub async fn run_doctor(
    cfg: &Config,
    key: Option<&str>,
    slot_filter: Option<&str>,
    prober: Option<&dyn SlotProber>,
) -> DoctorReport {
    let mut checks = local_checks(cfg);
    let mut warnings = cfg.warnings();

    if let Some(prober) = prober {
        for slot in cfg.upstreams.iter() {
            if let Some(filter) = slot_filter {
                if slot.name != filter {
                    continue;
                }
            }
            let url = format!("{}/models", slot.base.trim_end_matches('/'));
            let result = prober.probe(&url, key).await;
            let kind = result.kind.unwrap_or(ProbeKind::Connection);
            let ok = match kind {
                ProbeKind::Ok => true,
                // Without a key, auth/404 answers still prove DNS/TLS/HTTP work.
                ProbeKind::Auth401 | ProbeKind::Entitlement403 | ProbeKind::NotFound404 => {
                    key.is_none()
                }
                ProbeKind::WafHtml | ProbeKind::HttpOther => key.is_none(),
                _ => false,
            };
            if !ok {
                warnings.push(format!(
                    "slot {} probe classified {} — check base URL/key",
                    slot.name,
                    kind.as_str()
                ));
            }
            checks.push(DoctorCheck {
                name: format!("probe:{}", slot.name),
                ok,
                detail: format!(
                    "GET {}/models -> {}{}{}",
                    slot.base,
                    kind.as_str(),
                    result
                        .status
                        .map(|s| format!(" (HTTP {})", s))
                        .unwrap_or_default(),
                    if result.body_snippet.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " body={}",
                            result.body_snippet.chars().take(160).collect::<String>()
                        )
                    }
                ),
                probe: Some(kind.as_str().to_string()),
                status: result.status,
            });
        }
    }

    let ok = checks.iter().all(|c| c.ok);
    DoctorReport {
        ok,
        version: crate::VERSION.to_string(),
        checks,
        warnings,
        route_map: route_map(cfg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::HashMap as StdHashMap;

    fn cfg(dir: &std::path::Path, pairs: &[(&str, &str)]) -> Config {
        let mut map = StdHashMap::new();
        map.insert("HOME".to_string(), dir.display().to_string());
        map.insert(
            "IMAGE_DIR".to_string(),
            dir.join("images").display().to_string(),
        );
        for (k, v) in pairs {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Config::from_map(&map).expect("config")
    }

    struct MockProber {
        kind: ProbeKind,
        status: u16,
    }

    impl SlotProber for MockProber {
        fn probe<'a>(&'a self, _url: &'a str, _key: Option<&'a str>) -> BoxFuture<'a, ProbeResult> {
            let kind = self.kind;
            let status = self.status;
            Box::pin(async move {
                ProbeResult {
                    kind: Some(kind),
                    status: Some(status),
                    content_type: Some("application/json".to_string()),
                    body_snippet: String::new(),
                }
            })
        }
    }

    #[test]
    fn config_and_store_checks_pass() {
        let dir = tempfile::tempdir().unwrap();
        let c = cfg(dir.path(), &[]);
        let checks = local_checks(&c);
        for check in &checks {
            assert!(check.ok, "check {} failed: {}", check.name, check.detail);
        }
    }

    #[test]
    fn unwritable_store_fails_the_check() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the store directory should be makes create_dir_all fail.
        let store = dir.path().join("images");
        std::fs::write(&store, b"not a dir").unwrap();
        let c = cfg(dir.path(), &[]);
        let checks = local_checks(&c);
        let store_check = checks.iter().find(|c| c.name == "store_write").unwrap();
        assert!(!store_check.ok);
    }

    #[test]
    fn probe_classification() {
        assert_eq!(
            classify_response(200, "application/json", "{}"),
            ProbeKind::Ok
        );
        assert_eq!(
            classify_response(401, "application/json", "{}"),
            ProbeKind::Auth401
        );
        assert_eq!(
            classify_response(403, "application/json", "{}"),
            ProbeKind::Entitlement403
        );
        assert_eq!(
            classify_response(404, "text/plain", "nope"),
            ProbeKind::NotFound404
        );
        assert_eq!(
            classify_response(200, "text/html", "<!DOCTYPE html><html>"),
            ProbeKind::WafHtml
        );
        assert_eq!(
            classify_response(502, "text/html", "<html>bad gateway</html>"),
            ProbeKind::WafHtml
        );
        assert_eq!(
            classify_response(500, "application/json", "{}"),
            ProbeKind::HttpOther
        );
    }

    #[tokio::test]
    async fn doctor_with_ok_prober_passes() {
        let dir = tempfile::tempdir().unwrap();
        let c = cfg(dir.path(), &[]);
        let report = run_doctor(
            &c,
            None,
            None,
            Some(&MockProber {
                kind: ProbeKind::Ok,
                status: 200,
            }),
        )
        .await;
        assert!(report.ok, "{:?}", report.failed());
        assert_eq!(
            report
                .checks
                .iter()
                .filter(|c| c.name.starts_with("probe:"))
                .count(),
            c.upstreams.len()
        );
    }

    #[tokio::test]
    async fn transport_failure_fails_doctor() {
        let dir = tempfile::tempdir().unwrap();
        let c = cfg(dir.path(), &[]);
        let report = run_doctor(
            &c,
            Some("key"),
            Some("opencode"),
            Some(&MockProber {
                kind: ProbeKind::Dns,
                status: 0,
            }),
        )
        .await;
        assert!(!report.ok);
        assert_eq!(
            report
                .checks
                .iter()
                .filter(|c| c.name.starts_with("probe:"))
                .count(),
            1
        );
    }
}
