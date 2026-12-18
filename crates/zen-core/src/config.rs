//! Typed configuration for the Zen companion.
//!
//! Every knob matches the Python bridge v2.10 env contract (see
//! `docs/protocol/bridge-v3.md`), plus the new v3 switches
//! `ZEN_MODEL_ROUTING`, `ZEN_ERROR_ENRICH`, `ZEN_DEBUG_TOKEN`,
//! `ZEN_DEBUG_RING` and `ADMIN_PORT`/`ZEN_ADMIN_TOKEN`.
//!
//! Configuration is a pure function of the environment so it can be built from
//! a map in tests (no process-global env mutation).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const VERSION: &str = "3.0.3";

pub const DEFAULT_OPENCODE_URL: &str = "https://opencode.ai/zen/go/v1";
pub const DEFAULT_HEMMINGWAY_URL: &str = "https://hemmingway.io/v1";
pub const DEFAULT_DEEPSEEK_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_XIAOMI_URL: &str = "https://api.xiaomimimo.com/v1";
pub const DEFAULT_SUBQ_URL: &str = "https://api.subq.ai/v1";
/// InferX serves tenant-scoped URLs (copy from the Console); the public
/// shared-endpoint form documented by their SDK examples is the default.
pub const DEFAULT_INFERX_URL: &str = "https://model.inferx.net/endpoints/v1";

/// A route slot: one provider configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotConfig {
    pub name: String,
    pub base: String,
    pub label: String,
    pub ua_tag: String,
    /// API key prefix that auto-selects this slot (only hemmingway uses one).
    pub key_prefix: Option<String>,
    /// Explicit path prefixes that force this slot.
    pub paths: Vec<String>,
    /// Model-name prefixes for the opt-in model routing step.
    pub model_prefixes: Vec<String>,
    /// Whether to inject OpenCode's `x-opencode-session` header.
    pub session_header: bool,
    /// Optional provider quirk profile applied to chat request bodies before
    /// forwarding: `subq` or `inferx` (see `compat.rs`).
    pub compat: Option<String>,
}

/// How `POST /img/upload` authentication behaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadTokenMode {
    /// No token required (default).
    Open,
    /// `IMAGE_UPLOAD_TOKEN=on|auto|1|yes`: generated and persisted once.
    Managed,
    /// `IMAGE_UPLOAD_TOKEN=<value>`: that literal value is enforced.
    Fixed(String),
}

/// Effective configuration snapshot.
#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub bind: String,
    pub log_level: String,
    pub proxy_user_agent: String,
    pub session_file: PathBuf,
    pub upstreams: Vec<SlotConfig>,
    pub default_provider: String,

    pub model_routing: bool,
    pub error_enrich: bool,
    pub debug_token: String,
    pub debug_ring: usize,
    /// Upstream idle budget (seconds) for streamed responses; legacy bridge
    /// parity is 300. Not a cap on total generation time.
    pub stream_idle_timeout: u64,

    pub image_intake: bool,
    pub image_intake_max_images: usize,
    pub image_intake_last_n: usize,
    pub image_intake_max_dim: u32,
    pub image_intake_max_bytes: usize,
    pub image_intake_max_pixels: u64,
    pub image_intake_hosts: Vec<String>,
    pub image_intake_cache: usize,

    /// v3 multimodal v1 capabilities (conservative opt-ins).
    pub media_audio: bool,
    pub media_files: bool,
    pub media_max_audio: usize,
    pub media_max_files: usize,

    pub image_dir: PathBuf,
    pub image_public_host: String,
    pub image_dir_max_bytes: u64,
    pub image_upload_token_raw: String,
    pub zen_config_dir: PathBuf,
    pub userscript_file: Option<PathBuf>,

    pub owner_key_sha256: Vec<String>,

    pub admin_port: u16,
    pub admin_bind: String,
    pub admin_token: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("invalid value for {key}: {value:?}")]
    InvalidValue { key: &'static str, value: String },
}

fn lookup_env(lookup: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    lookup(key)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_int<T: std::str::FromStr>(
    lookup: &impl Fn(&str) -> Option<String>,
    key: &'static str,
    default: T,
) -> Result<T, ConfigError> {
    match lookup_env(lookup, key) {
        Some(raw) => raw
            .parse::<T>()
            .map_err(|_| ConfigError::InvalidValue { key, value: raw }),
        None => Ok(default),
    }
}

fn parse_bool_on(lookup: &impl Fn(&str) -> Option<String>, key: &str, default: bool) -> bool {
    match lookup_env(lookup, key) {
        Some(raw) => matches!(
            raw.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        None => default,
    }
}

fn parse_bool_off(lookup: &impl Fn(&str) -> Option<String>, key: &str, default: bool) -> bool {
    match lookup_env(lookup, key) {
        Some(raw) => !matches!(
            raw.to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        None => default,
    }
}

fn home_dir(lookup: &impl Fn(&str) -> Option<String>) -> PathBuf {
    if let Some(h) = lookup_env(lookup, "HOME") {
        return PathBuf::from(h);
    }
    if let Some(h) = lookup_env(lookup, "USERPROFILE") {
        return PathBuf::from(h);
    }
    std::env::temp_dir()
}

/// Split an absolute URL into (scheme, netloc, path). Minimal on purpose: it
/// only feeds the "append /v1 to bare origins" rule.
fn split_url(v: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = v.split_once("://")?;
    if scheme.is_empty() || rest.is_empty() {
        return None;
    }
    let idx = rest.find('/').unwrap_or(rest.len());
    let netloc = &rest[..idx];
    if netloc.is_empty() {
        return None;
    }
    Some((
        scheme.to_string(),
        netloc.to_string(),
        rest[idx..].to_string(),
    ))
}

/// `_slot_base` parity: env wins; bare origins (no path, or just "/") get
/// `/v1` appended so any OpenAI-compatible host can be dropped in as-is. A
/// path-bearing override is used verbatim (doctor warns when it is not /v1).
pub fn slot_base(env_value: Option<&str>, default: &str) -> String {
    let raw = env_value
        .map(|v| v.trim().trim_end_matches('/'))
        .filter(|v| !v.is_empty())
        .or_else(|| {
            let d = default.trim().trim_end_matches('/');
            if d.is_empty() {
                None
            } else {
                Some(d)
            }
        });
    let Some(v) = raw else {
        return String::new();
    };
    let v = v.to_string();
    match split_url(&v) {
        Some((_, _, path)) if path.is_empty() || path == "/" => {
            format!("{}/v1", v.trim_end_matches('/'))
        }
        _ => v,
    }
}

impl Config {
    /// Read configuration from a pure key lookup (used by tests).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let proxy_user_agent = lookup_env(&lookup, "PROXY_USER_AGENT")
            .unwrap_or_else(|| format!("janitorai-bridge/{}", VERSION));
        let home = home_dir(&lookup);

        let port = parse_int(&lookup, "PORT", 8081u16)?;
        let bind = lookup_env(&lookup, "ZEN_BIND").unwrap_or_else(|| "0.0.0.0".to_string());
        let log_level = lookup_env(&lookup, "LOG_LEVEL").unwrap_or_else(|| "INFO".to_string());

        let session_file = lookup_env(&lookup, "SESSION_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".zen-proxy-default-session"));

        let opencode_base = slot_base(
            lookup_env(&lookup, "UPSTREAM_URL").as_deref(),
            DEFAULT_OPENCODE_URL,
        );
        let mut upstreams = vec![SlotConfig {
            name: "opencode".to_string(),
            base: opencode_base.clone(),
            label: "OpenCode Go".to_string(),
            ua_tag: format!("{} (OpenCode-Go-Compatible)", proxy_user_agent),
            key_prefix: None,
            paths: vec!["/zen/go".to_string(), "/zen".to_string()],
            model_prefixes: vec![],
            session_header: opencode_base.contains("opencode"),
            compat: None,
        }];
        let mut push_builtin = |name: &str,
                                env_name: &str,
                                default: &str,
                                label: &str,
                                key_prefix: Option<&str>,
                                paths: &[&str],
                                models: &[&str],
                                ua_suffix: Option<&str>,
                                compat: Option<&str>| {
            let base = slot_base(lookup_env(&lookup, env_name).as_deref(), default);
            if base.is_empty() {
                return;
            }
            upstreams.push(SlotConfig {
                name: name.to_string(),
                base,
                label: label.to_string(),
                ua_tag: match ua_suffix {
                    Some(s) => format!("{} ({})", proxy_user_agent, s),
                    None => proxy_user_agent.clone(),
                },
                key_prefix: key_prefix.map(|s| s.to_string()),
                paths: paths.iter().map(|p| p.to_string()).collect(),
                model_prefixes: models.iter().map(|p| p.to_string()).collect(),
                session_header: false,
                compat: compat.map(|s| s.to_string()),
            });
        };
        push_builtin(
            "hemmingway",
            "HEMMINGWAY_URL",
            DEFAULT_HEMMINGWAY_URL,
            "Hemmingway",
            Some("hemmingway_live_"),
            &["/hemmingway", "/hw"],
            &["hemmingway"],
            Some("Hemmingway-Compatible"),
            None,
        );
        push_builtin(
            "deepseek",
            "DEEPSEEK_URL",
            DEFAULT_DEEPSEEK_URL,
            "DeepSeek",
            None,
            &["/deepseek", "/ds"],
            &["deepseek"],
            Some("DeepSeek-Compatible"),
            None,
        );
        push_builtin(
            "xiaomi",
            "XIAOMI_URL",
            DEFAULT_XIAOMI_URL,
            "Xiaomi MiMo",
            None,
            &["/xiaomi", "/mimo"],
            &["mimo", "xiaomi"],
            Some("Xiaomi-MiMo-Compatible"),
            None,
        );
        push_builtin(
            "subq",
            "SUBQ_URL",
            DEFAULT_SUBQ_URL,
            "SubQ",
            None,
            &["/subq", "/sq"],
            &["subq"],
            None,
            Some("subq"),
        );
        push_builtin(
            "inferx",
            "INFERX_URL",
            DEFAULT_INFERX_URL,
            "InferX",
            None,
            &["/inferx", "/ix"],
            &[],
            None,
            Some("inferx"),
        );

        // Custom slots only exist when their URL is set: an unset slot is an
        // honest 404, never a silent default.
        for (name, env_name, label, path) in [
            ("custom1", "CUSTOM1_URL", "Custom 1", "/custom1"),
            ("custom2", "CUSTOM2_URL", "Custom 2", "/custom2"),
        ] {
            let base = slot_base(lookup_env(&lookup, env_name).as_deref(), "");
            if base.is_empty() {
                continue;
            }
            let short = match name {
                "custom1" => "/c1",
                _ => "/c2",
            };
            upstreams.push(SlotConfig {
                name: name.to_string(),
                base,
                label: label.to_string(),
                ua_tag: proxy_user_agent.clone(),
                key_prefix: None,
                paths: vec![path.to_string(), short.to_string()],
                model_prefixes: vec![],
                session_header: false,
                compat: None,
            });
        }

        let image_intake_hosts = lookup_env(&lookup, "IMAGE_INTAKE_HOSTS")
            .map(|raw| {
                raw.split(',')
                    .map(|h| h.trim().to_ascii_lowercase())
                    .filter(|h| !h.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let image_intake_max_bytes =
            parse_int(&lookup, "IMAGE_INTAKE_MAX_BYTES", 12 * 1024 * 1024usize)?;

        let owner_key_sha256 = lookup_env(&lookup, "OWNER_KEY_SHA256")
            .map(|raw| {
                raw.split(',')
                    .map(|p| p.trim().to_ascii_lowercase())
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        Ok(Config {
            port,
            bind,
            log_level,
            proxy_user_agent,
            session_file,
            upstreams,
            default_provider: "opencode".to_string(),

            model_routing: parse_bool_on(&lookup, "ZEN_MODEL_ROUTING", false),
            error_enrich: parse_bool_off(&lookup, "ZEN_ERROR_ENRICH", true),
            debug_token: lookup_env(&lookup, "ZEN_DEBUG_TOKEN").unwrap_or_default(),
            debug_ring: parse_int::<usize>(&lookup, "ZEN_DEBUG_RING", 200)?.max(10),
            stream_idle_timeout: parse_int::<u64>(&lookup, "ZEN_STREAM_IDLE_TIMEOUT", 300)?.max(1),

            image_intake: parse_bool_off(&lookup, "IMAGE_INTAKE", true),
            image_intake_max_images: parse_int(&lookup, "IMAGE_INTAKE_MAX_IMAGES", 4usize)?,
            image_intake_last_n: parse_int(&lookup, "IMAGE_INTAKE_LAST_N", 0usize)?,
            image_intake_max_dim: parse_int(&lookup, "IMAGE_INTAKE_MAX_DIM", 1568u32)?,
            image_intake_max_bytes,
            image_intake_max_pixels: parse_int(&lookup, "IMAGE_INTAKE_MAX_PIXELS", 50_000_000u64)?,
            image_intake_hosts,
            image_intake_cache: parse_int(&lookup, "IMAGE_INTAKE_CACHE", 128usize)?,

            media_audio: parse_bool_on(&lookup, "ZEN_MEDIA_AUDIO", false)
                || parse_bool_on(&lookup, "MEDIA_AUDIO", false),
            media_files: parse_bool_on(&lookup, "ZEN_MEDIA_FILES", false)
                || parse_bool_on(&lookup, "MEDIA_FILES", false),
            media_max_audio: parse_int(&lookup, "ZEN_MEDIA_MAX_AUDIO", 1usize)?,
            media_max_files: parse_int(&lookup, "ZEN_MEDIA_MAX_FILES", 2usize)?,

            image_dir: lookup_env(&lookup, "IMAGE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("Documents").join("zen-images")),
            image_public_host: lookup_env(&lookup, "IMAGE_PUBLIC_HOST")
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_string(),
            image_dir_max_bytes: parse_int(
                &lookup,
                "IMAGE_DIR_MAX_BYTES",
                2 * 1024 * 1024 * 1024u64,
            )?,
            image_upload_token_raw: lookup_env(&lookup, "IMAGE_UPLOAD_TOKEN").unwrap_or_default(),
            zen_config_dir: lookup_env(&lookup, "ZEN_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config").join("zen-proxy")),
            userscript_file: lookup_env(&lookup, "USERSCRIPT_FILE").map(PathBuf::from),

            owner_key_sha256,

            admin_port: parse_int(&lookup, "ADMIN_PORT", 8082u16)?,
            admin_bind: lookup_env(&lookup, "ADMIN_BIND")
                .unwrap_or_else(|| "127.0.0.1".to_string()),
            admin_token: lookup_env(&lookup, "ZEN_ADMIN_TOKEN").unwrap_or_default(),
        })
    }

    /// Read configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Config map helper for tests and `--check-config`.
    pub fn from_map(map: &HashMap<String, String>) -> Result<Self, ConfigError> {
        Self::from_lookup(|k| map.get(k).cloned())
    }

    pub fn slot(&self, name: &str) -> Option<&SlotConfig> {
        self.upstreams.iter().find(|s| s.name == name)
    }

    pub fn default_slot(&self) -> &SlotConfig {
        self.slot(&self.default_provider)
            .expect("default provider configured")
    }

    /// Pre-decode body ceiling: Flask's `MAX_CONTENT_LENGTH`
    /// (`max_bytes * 1.45 + 1 MiB`). Kept for parity, improved to a JSON 413.
    pub fn max_body_bytes(&self) -> usize {
        // integer math, mirrors int(IMAGE_INTAKE_MAX_BYTES * 1.45) + (1 << 20)
        self.image_intake_max_bytes * 145 / 100 + (1 << 20)
    }

    pub fn upload_token_mode(&self) -> UploadTokenMode {
        let raw = self.image_upload_token_raw.trim();
        if raw.is_empty() {
            return UploadTokenMode::Open;
        }
        match raw.to_ascii_lowercase().as_str() {
            "off" | "0" | "no" | "none" | "open" => UploadTokenMode::Open,
            "on" | "auto" | "1" | "yes" => UploadTokenMode::Managed,
            _ => UploadTokenMode::Fixed(raw.to_string()),
        }
    }

    pub fn store_is_open(&self) -> bool {
        self.upload_token_mode() == UploadTokenMode::Open
    }

    /// Resolve the enforced upload token; generates + persists one for
    /// `IMAGE_UPLOAD_TOKEN=on`. Open store returns the empty string.
    pub fn resolve_upload_token(&self) -> String {
        match self.upload_token_mode() {
            UploadTokenMode::Open => String::new(),
            UploadTokenMode::Fixed(v) => v,
            UploadTokenMode::Managed => {
                let tokfile = self.zen_config_dir.join("upload-token");
                if let Ok(existing) = std::fs::read_to_string(&tokfile) {
                    let t = existing.trim();
                    if !t.is_empty() {
                        return t.to_string();
                    }
                }
                let tok = uuid::Uuid::new_v4().simple().to_string();
                if std::fs::create_dir_all(&self.zen_config_dir).is_ok()
                    && write_private(&tokfile, format!("{}\n", tok)).is_ok()
                {
                    tracing::info!(
                        "[imghost] upload token enabled (generated) in {}",
                        tokfile.display()
                    );
                }
                tok
            }
        }
    }

    /// Validation warnings surfaced by `/debug/config`, the control panel and
    /// `zen doctor`.
    pub fn warnings(&self) -> Vec<String> {
        let mut w = Vec::new();
        if self.model_routing {
            w.push(
                "ZEN_MODEL_ROUTING is ON: model names can override the URL path and send a key to another provider"
                    .to_string(),
            );
        }
        if self.image_public_host.is_empty() {
            w.push("IMAGE_PUBLIC_HOST is unset: uploaded links are relative".to_string());
        }
        if self.debug_token.is_empty() {
            w.push("ZEN_DEBUG_TOKEN is unset: /debug is loopback-only".to_string());
        }
        if !self.store_is_open() {
            w.push("token mode is enabled for uploads".to_string());
        }
        for slot in &self.upstreams {
            if !slot.base.ends_with("/v1") {
                w.push(format!(
                    "upstream {} base does not end in /v1 (used verbatim): {}",
                    slot.name, slot.base
                ));
            }
        }
        w
    }
}

fn write_private(path: &Path, contents: String) -> std::io::Result<()> {
    std::fs::write(path, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(pairs: &[(&str, &str)]) -> Config {
        let mut map = HashMap::new();
        map.insert("HOME".to_string(), "/tmp/zen-home".to_string());
        for (k, v) in pairs {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Config::from_map(&map).expect("config")
    }

    #[test]
    fn defaults_match_python_bridge() {
        let c = cfg(&[]);
        assert_eq!(c.port, 8081);
        assert_eq!(c.default_provider, "opencode");
        let names: Vec<&str> = c.upstreams.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "opencode",
                "hemmingway",
                "deepseek",
                "xiaomi",
                "subq",
                "inferx"
            ]
        );
        assert_eq!(c.slot("subq").unwrap().compat.as_deref(), Some("subq"));
        assert_eq!(c.slot("inferx").unwrap().compat.as_deref(), Some("inferx"));
        assert_eq!(c.slot("subq").unwrap().base, DEFAULT_SUBQ_URL);
        assert_eq!(c.slot("inferx").unwrap().base, DEFAULT_INFERX_URL);
        assert_eq!(c.slot("opencode").unwrap().base, DEFAULT_OPENCODE_URL);
        assert!(c.slot("opencode").unwrap().session_header);
        assert_eq!(
            c.slot("hemmingway").unwrap().key_prefix.as_deref(),
            Some("hemmingway_live_")
        );
        assert_eq!(c.image_intake_max_images, 4);
        assert_eq!(c.image_intake_max_dim, 1568);
        assert_eq!(
            c.image_dir,
            PathBuf::from("/tmp/zen-home/Documents/zen-images")
        );
        assert!(c.store_is_open());
        assert!(!c.media_audio);
        assert!(!c.media_files);
        assert_eq!(c.media_max_audio, 1);
        assert_eq!(c.media_max_files, 2);
        assert!(!c.model_routing);
        assert!(c.error_enrich);
        assert_eq!(c.debug_ring, 200);
    }

    #[test]
    fn bare_origin_gets_v1_and_path_override_is_verbatim() {
        assert_eq!(
            slot_base(Some("https://example.com"), "x"),
            "https://example.com/v1"
        );
        assert_eq!(
            slot_base(Some("https://example.com/"), "x"),
            "https://example.com/v1"
        );
        assert_eq!(
            slot_base(Some("https://example.com/custom"), "x"),
            "https://example.com/custom"
        );
        assert_eq!(slot_base(None, DEFAULT_DEEPSEEK_URL), DEFAULT_DEEPSEEK_URL);
        assert_eq!(slot_base(None, ""), "");
    }

    #[test]
    fn custom_slots_require_url() {
        let c = cfg(&[("CUSTOM1_URL", "https://custom.example/v1")]);
        assert!(c.slot("custom1").is_some());
        assert!(c.slot("custom2").is_none());
        assert_eq!(
            c.slot("custom1").unwrap().paths,
            vec!["/custom1".to_string(), "/c1".to_string()]
        );
    }

    #[test]
    fn opencode_session_header_follows_base() {
        let c = cfg(&[("UPSTREAM_URL", "https://api.xiaomimimo.com/v1")]);
        assert!(!c.slot("opencode").unwrap().session_header);
        let c = cfg(&[("UPSTREAM_URL", "https://opencode.ai/zen/go/v1")]);
        assert!(c.slot("opencode").unwrap().session_header);
    }

    #[test]
    fn upload_token_modes() {
        assert!(cfg(&[]).store_is_open());
        assert!(cfg(&[("IMAGE_UPLOAD_TOKEN", "off")]).store_is_open());
        assert!(!cfg(&[("IMAGE_UPLOAD_TOKEN", "on")]).store_is_open());
        assert_eq!(
            cfg(&[("IMAGE_UPLOAD_TOKEN", "secret")]).upload_token_mode(),
            UploadTokenMode::Fixed("secret".to_string())
        );
    }

    #[test]
    fn model_routing_default_off() {
        assert!(!cfg(&[]).model_routing);
        assert!(cfg(&[("ZEN_MODEL_ROUTING", "1")]).model_routing);
        assert!(!cfg(&[("ZEN_MODEL_ROUTING", "0")]).model_routing);
    }

    #[test]
    fn warnings_cover_documented_gotchas() {
        let c = cfg(&[("ZEN_MODEL_ROUTING", "1")]);
        let w = c.warnings();
        assert!(w.iter().any(|x| x.contains("ZEN_MODEL_ROUTING")));
        assert!(w.iter().any(|x| x.contains("IMAGE_PUBLIC_HOST is unset")));
        assert!(w.iter().any(|x| x.contains("ZEN_DEBUG_TOKEN")));
    }
}
