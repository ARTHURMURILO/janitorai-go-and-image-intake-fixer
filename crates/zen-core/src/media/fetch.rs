//! SSRF-gated media fetching with the LRU data-URL cache and negative cache.
//!
//! Ported from Python `fetch_image_data_url`; image bytes go through the
//! downscale/encode path, while audio/file bytes are returned raw for the
//! intake layer to sniff and shape into OpenAI parts.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures::future::BoxFuture;
use parking_lot::Mutex;

use crate::config::Config;
use crate::media::image::{encode_data_url, sniff_mime};
use crate::net::{host_allowed, is_fetchable_public_url, HostResolver, SystemResolver};

const NEGATIVE_TTL_SECS: f64 = 60.0;
const MAX_NEGATIVE_ENTRIES: usize = 1024;
const MAX_REDIRECTS: usize = 3;
const FETCH_CONNECT_TIMEOUT_SECS: u64 = 8;
const FETCH_READ_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Clone, thiserror::Error)]
pub enum FetchError {
    #[error("host not allowlisted")]
    HostNotAllowed,
    #[error("blocked non-public fetch target")]
    Blocked,
    #[error("redirect to non-public target blocked")]
    RedirectBlocked,
    #[error("HTTP {0}")]
    Http(u16),
    #[error("image exceeds {0} byte cap")]
    TooLarge(usize),
    #[error("not an image (content-type {0})")]
    NotImage(String),
    #[error("fetch failed: {0}")]
    Request(String),
}

/// Raw downloaded media: declared MIME (may be empty) + bytes.
#[derive(Debug, Clone)]
pub struct Downloaded {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// The seam image intake uses to fetch media. Async so a future parallel
/// fetcher can be dropped in without touching the transform.
pub trait MediaFetcher: Send + Sync {
    fn fetch_data_url<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<String, FetchError>>;

    /// Raw bytes for audio/file intake (v3 multimodal v1).
    fn fetch_bytes<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Downloaded, FetchError>> {
        let _ = url;
        Box::pin(async move {
            Err(FetchError::Request(
                "this fetcher does not support raw bytes".to_string(),
            ))
        })
    }
}

struct CacheInner {
    order: VecDeque<String>,
    entries: HashMap<String, String>,
    fail_times: HashMap<String, f64>,
    fail_order: VecDeque<String>,
}

struct Cache {
    inner: Mutex<CacheInner>,
    capacity: usize,
}

enum CacheLookup {
    Hit(String),
    Negative,
    Miss,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

impl Cache {
    fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(CacheInner {
                order: VecDeque::new(),
                entries: HashMap::new(),
                fail_times: HashMap::new(),
                fail_order: VecDeque::new(),
            }),
            capacity: capacity.max(1),
        }
    }

    fn get(&self, url: &str) -> CacheLookup {
        let mut inner = self.inner.lock();
        if let Some(value) = inner.entries.get(url).cloned() {
            inner.order.retain(|u| u != url);
            inner.order.push_back(url.to_string());
            return CacheLookup::Hit(value);
        }
        if let Some(ts) = inner.fail_times.get(url) {
            if now_secs() - *ts < NEGATIVE_TTL_SECS {
                return CacheLookup::Negative;
            }
        }
        CacheLookup::Miss
    }

    fn is_negative(&self, url: &str) -> bool {
        let inner = self.inner.lock();
        inner
            .fail_times
            .get(url)
            .map(|ts| now_secs() - *ts < NEGATIVE_TTL_SECS)
            .unwrap_or(false)
    }

    fn put(&self, url: &str, data_url: String) {
        let mut inner = self.inner.lock();
        inner.entries.insert(url.to_string(), data_url);
        inner.order.retain(|u| u != url);
        inner.order.push_back(url.to_string());
        while inner.order.len() > self.capacity {
            if let Some(oldest) = inner.order.pop_front() {
                inner.entries.remove(&oldest);
            }
        }
        inner.fail_times.remove(url);
        inner.fail_order.retain(|u| u != url);
    }

    fn note_failure(&self, url: &str) {
        let mut inner = self.inner.lock();
        inner.fail_times.insert(url.to_string(), now_secs());
        inner.fail_order.retain(|u| u != url);
        inner.fail_order.push_back(url.to_string());
        while inner.fail_order.len() > MAX_NEGATIVE_ENTRIES {
            if let Some(oldest) = inner.fail_order.pop_front() {
                inner.fail_times.remove(&oldest);
            }
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.inner.lock().entries.len()
    }
}

/// Real HTTP fetcher: SSRF gates per hop, byte cap, redirects, LRU data URLs.
pub struct HttpMediaFetcher {
    client: reqwest::Client,
    cache: Cache,
    resolver: Arc<dyn HostResolver>,
    hosts_allowlist: Vec<String>,
    max_bytes: usize,
    max_dim: u32,
    max_pixels: u64,
    public_host: String,
    local_port: u16,
}

impl HttpMediaFetcher {
    pub fn new(cfg: &Config, local_port: u16) -> Self {
        Self::with_resolver(cfg, local_port, Arc::new(SystemResolver))
    }

    pub fn with_resolver(cfg: &Config, local_port: u16, resolver: Arc<dyn HostResolver>) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(FETCH_CONNECT_TIMEOUT_SECS))
            .timeout(std::time::Duration::from_secs(FETCH_READ_TIMEOUT_SECS))
            .build()
            .expect("media fetch client");
        Self {
            client,
            cache: Cache::new(cfg.image_intake_cache),
            resolver,
            hosts_allowlist: cfg.image_intake_hosts.clone(),
            max_bytes: cfg.image_intake_max_bytes,
            max_dim: cfg.image_intake_max_dim,
            max_pixels: cfg.image_intake_max_pixels,
            public_host: cfg.image_public_host.trim_end_matches('/').to_string(),
            local_port,
        }
    }

    /// Own-hosted media is fetched via loopback, not the public tunnel.
    pub fn localize_url(&self, url: &str) -> String {
        let prefix = format!("{}/img/", self.public_host);
        if !self.public_host.is_empty() && url.starts_with(&prefix) {
            return format!(
                "http://127.0.0.1:{}{}",
                self.local_port,
                &url[self.public_host.len()..]
            );
        }
        url.to_string()
    }

    /// Download raw bytes with the full SSRF/redirect/byte-cap guard chain.
    async fn download(&self, url: &str) -> Result<Downloaded, FetchError> {
        if !host_allowed(&self.hosts_allowlist, url) {
            tracing::warn!("[imgintake] host not allowlisted, skipped: {}", short(url));
            return Err(FetchError::HostNotAllowed);
        }
        let fetch_original = self.localize_url(url);
        let own_host = fetch_original != url;
        if !own_host && !is_fetchable_public_url(self.resolver.as_ref(), &fetch_original) {
            tracing::warn!(
                "[imgintake] blocked non-public fetch target: {}",
                short(url)
            );
            return Err(FetchError::Blocked);
        }

        let mut target = fetch_original;
        let mut hops = 0usize;
        loop {
            let response = self
                .client
                .get(&target)
                .header(
                    "User-Agent",
                    "Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0",
                )
                .header(
                    "Accept",
                    "image/avif,image/webp,image/png,image/*;q=0.8,*/*;q=0.5",
                )
                .send()
                .await
                .map_err(|e| FetchError::Request(e.to_string()))?;

            let status = response.status();
            if status.is_redirection() {
                if hops >= MAX_REDIRECTS {
                    return Err(FetchError::Http(status.as_u16()));
                }
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| FetchError::Request("redirect without Location".to_string()))?;
                let base =
                    url::Url::parse(&target).map_err(|e| FetchError::Request(e.to_string()))?;
                let next = base
                    .join(location)
                    .map_err(|e| FetchError::Request(e.to_string()))?
                    .to_string();
                if !own_host && !is_fetchable_public_url(self.resolver.as_ref(), &next) {
                    return Err(FetchError::RedirectBlocked);
                }
                target = next;
                hops += 1;
                continue;
            }
            if status.as_u16() != 200 {
                return Err(FetchError::Http(status.as_u16()));
            }

            let declared_mime = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.split(';').next().unwrap_or("").trim().to_string())
                .unwrap_or_default();
            let mut raw: Vec<u8> = Vec::new();
            let mut stream = response.bytes_stream();
            use futures::StreamExt;
            while let Some(chunk) = stream.next().await {
                let chunk: Bytes = chunk.map_err(|e| FetchError::Request(e.to_string()))?;
                if raw.len() + chunk.len() > self.max_bytes {
                    return Err(FetchError::TooLarge(self.max_bytes));
                }
                raw.extend_from_slice(&chunk);
            }
            return Ok(Downloaded {
                mime: declared_mime,
                bytes: raw,
            });
        }
    }

    async fn fetch_uncached_image(&self, url: &str) -> Result<String, FetchError> {
        let downloaded = self.download(url).await?;
        // Magic bytes win over headers/extension (v3 fix: a non-image 200 must
        // not be embedded as an image part).
        let Some(sniffed) = sniff_mime(&downloaded.bytes) else {
            return Err(FetchError::NotImage(if downloaded.mime.is_empty() {
                "unknown".to_string()
            } else {
                downloaded.mime
            }));
        };
        let mime = if downloaded.mime.starts_with("image/") {
            downloaded.mime
        } else {
            sniffed.to_string()
        };
        let data_url = encode_data_url(&mime, &downloaded.bytes, self.max_dim, self.max_pixels);
        self.cache.put(url, data_url.clone());
        Ok(data_url)
    }
}

impl MediaFetcher for HttpMediaFetcher {
    fn fetch_data_url<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<String, FetchError>> {
        Box::pin(async move {
            match self.cache.get(url) {
                CacheLookup::Hit(value) => return Ok(value),
                CacheLookup::Negative => {
                    return Err(FetchError::Request(
                        "recent fetch failure (negative cache)".into(),
                    ))
                }
                CacheLookup::Miss => {}
            }
            let result = self.fetch_uncached_image(url).await;
            if let Err(e) = &result {
                tracing::warn!("[imgintake] fetch failed for {}: {}", short(url), e);
                self.cache.note_failure(url);
            }
            result
        })
    }

    fn fetch_bytes<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Downloaded, FetchError>> {
        Box::pin(async move {
            if self.cache.is_negative(url) {
                return Err(FetchError::Request(
                    "recent fetch failure (negative cache)".into(),
                ));
            }
            let result = self.download(url).await;
            if let Err(e) = &result {
                tracing::warn!("[imgintake] fetch failed for {}: {}", short(url), e);
                self.cache.note_failure(url);
            }
            result
        })
    }
}

fn short(s: &str) -> String {
    s.chars().take(120).collect()
}

/// Deterministic fetcher for tests: records calls and returns canned data
/// URLs/bytes (or errors), never touching the network.
#[derive(Default)]
pub struct MockFetcher {
    pub calls: Mutex<Vec<String>>,
    pub canned: Mutex<HashMap<String, Result<String, FetchError>>>,
    pub canned_bytes: Mutex<HashMap<String, (String, Vec<u8>)>>,
    pub default_ok: bool,
}

pub fn wav_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&[0x24, 0, 0, 0]);
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&[0u8; 32]);
    bytes
}

pub fn mp3_bytes() -> Vec<u8> {
    let mut bytes = b"ID3".to_vec();
    bytes.extend_from_slice(&[0u8; 32]);
    bytes
}

pub fn pdf_bytes() -> Vec<u8> {
    b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n%%EOF\n".to_vec()
}

pub fn text_bytes() -> Vec<u8> {
    b"hello from a text attachment\nsecond line\n".to_vec()
}

impl MockFetcher {
    pub fn always_ok() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            canned: Mutex::new(HashMap::new()),
            canned_bytes: Mutex::new(HashMap::new()),
            default_ok: true,
        }
    }

    pub fn failing() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().clone()
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().len()
    }

    pub fn with_bytes(self, url: &str, mime: &str, bytes: Vec<u8>) -> Self {
        self.canned_bytes
            .lock()
            .insert(url.to_string(), (mime.to_string(), bytes));
        self
    }

    pub fn with_data_url(self, url: &str, data_url: &str) -> Self {
        self.canned
            .lock()
            .insert(url.to_string(), Ok(data_url.to_string()));
        self
    }

    fn mock_bytes_for(url: &str) -> Option<(String, Vec<u8>)> {
        let path = url
            .split(['?', '#'])
            .next()
            .unwrap_or(url)
            .to_ascii_lowercase();
        if path.ends_with(".wav") {
            return Some(("audio/wav".to_string(), wav_bytes()));
        }
        if path.ends_with(".mp3") {
            return Some(("audio/mpeg".to_string(), mp3_bytes()));
        }
        if path.ends_with(".pdf") {
            return Some(("application/pdf".to_string(), pdf_bytes()));
        }
        if path.ends_with(".txt")
            || path.ends_with(".md")
            || path.ends_with(".csv")
            || path.ends_with(".json")
        {
            return Some(("text/plain".to_string(), text_bytes()));
        }
        None
    }
}

impl MediaFetcher for MockFetcher {
    fn fetch_data_url<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<String, FetchError>> {
        self.calls.lock().push(url.to_string());
        let canned = self.canned.lock().get(url).cloned();
        if let Some(canned) = canned {
            return Box::pin(async move { canned });
        }
        let default_ok = self.default_ok;
        let suffix = url.rsplit('/').next().unwrap_or("image").to_string();
        Box::pin(async move {
            if default_ok {
                Ok(format!("data:image/png;base64,FAKE-{}", suffix))
            } else {
                Err(FetchError::Request("mock failure".to_string()))
            }
        })
    }

    fn fetch_bytes<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Downloaded, FetchError>> {
        self.calls.lock().push(url.to_string());
        let canned = self.canned_bytes.lock().get(url).cloned();
        let default_ok = self.default_ok;
        let url = url.to_string();
        Box::pin(async move {
            if let Some((mime, bytes)) = canned {
                return Ok(Downloaded { mime, bytes });
            }
            if !default_ok {
                return Err(FetchError::Request("mock failure".to_string()));
            }
            match Self::mock_bytes_for(&url) {
                Some((mime, bytes)) => Ok(Downloaded { mime, bytes }),
                None => Err(FetchError::Request(
                    "mock: unsupported media URL".to_string(),
                )),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::net::StaticResolver;
    use std::collections::HashMap as StdHashMap;
    use std::net::IpAddr;

    fn cfg(pairs: &[(&str, &str)]) -> Config {
        let mut map = StdHashMap::new();
        map.insert("HOME".to_string(), "/tmp/zen-home".to_string());
        for (k, v) in pairs {
            map.insert((*k).to_string(), (*v).to_string());
        }
        Config::from_map(&map).expect("config")
    }

    #[test]
    fn localize_url_only_for_own_public_host() {
        let c = cfg(&[("IMAGE_PUBLIC_HOST", "https://tunnel.example")]);
        let fetcher = HttpMediaFetcher::new(&c, 8081);
        assert_eq!(
            fetcher.localize_url("https://tunnel.example/img/a.png"),
            "http://127.0.0.1:8081/img/a.png"
        );
        assert_eq!(
            fetcher.localize_url("https://other.example/a.png"),
            "https://other.example/a.png"
        );
    }

    #[test]
    fn mock_fetcher_records_calls_and_serves_media() {
        let f = MockFetcher::always_ok();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt
            .block_on(f.fetch_data_url("https://example.com/a.png"))
            .unwrap();
        assert!(out.starts_with("data:image/png;base64,"));
        let bytes = rt
            .block_on(f.fetch_bytes("https://example.com/voice.wav"))
            .unwrap();
        assert_eq!(bytes.mime, "audio/wav");
        assert_eq!(sniff_audio(&bytes.bytes), Some("wav"));
        assert_eq!(f.call_count(), 2);
    }

    #[test]
    fn owner_store_url_skips_ssrf_gate_even_when_loopback() {
        // The own-host shortcut must not require DNS or a public IP.
        let c = cfg(&[("IMAGE_PUBLIC_HOST", "https://tunnel.example")]);
        let resolver = StaticResolver::default(); // resolves nothing
        let fetcher = HttpMediaFetcher::with_resolver(&c, 8081, Arc::new(resolver));
        assert!(fetcher
            .localize_url("https://tunnel.example/img/x.png")
            .starts_with("http://127.0.0.1:"));
    }

    #[test]
    fn ssrf_denies_public_host_resolving_private() {
        let mut hosts = StdHashMap::new();
        hosts.insert(
            "private.example".to_string(),
            vec!["10.0.0.5".parse::<IpAddr>().unwrap()],
        );
        let resolver = StaticResolver { hosts };
        assert!(!is_fetchable_public_url(
            &resolver,
            "https://private.example/a.png"
        ));
    }

    #[test]
    fn cache_lru_and_negative_bounds() {
        let cache = Cache::new(2);
        cache.put("a", "1".into());
        cache.put("b", "2".into());
        assert!(matches!(cache.get("a"), CacheLookup::Hit(_)));
        cache.put("c", "3".into()); // evicts b (a was refreshed)
        assert!(matches!(cache.get("b"), CacheLookup::Miss));
        assert_eq!(cache.len(), 2);
        cache.note_failure("bad");
        assert!(matches!(cache.get("bad"), CacheLookup::Negative));
        assert!(cache.is_negative("bad"));
    }

    use crate::media::sniff::sniff_audio;
}
