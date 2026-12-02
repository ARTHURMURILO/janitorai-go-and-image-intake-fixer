//! Shared application state for the public and admin listeners.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::SystemTime;

use parking_lot::Mutex;
use serde_json::Value;
use tracing::info;
use zen_core::auth::AuthState;
use zen_core::config::Config;
use zen_core::diagnostics::Diagnostics;
use zen_core::media::{HttpMediaFetcher, MediaFetcher};
use zen_core::net::{HostResolver, SystemResolver};
use zen_core::proxy::ProxyEngine;
use zen_core::store::ImageStore;

use crate::assets;

/// Client socket address extracted by the peer middleware. Tests using
/// `oneshot` get loopback by default (documented in the contract).
#[derive(Clone, Copy, Debug)]
pub struct PeerAddr(pub IpAddr);

impl Default for PeerAddr {
    fn default() -> Self {
        PeerAddr(IpAddr::V4(Ipv4Addr::LOCALHOST))
    }
}

pub struct AppState {
    pub cfg: Arc<Config>,
    pub diag: Arc<Diagnostics>,
    pub auth: Arc<AuthState>,
    pub store: Arc<ImageStore>,
    pub engine: Arc<ProxyEngine>,
    pub fetcher: Arc<dyn MediaFetcher>,
    pub started_at: SystemTime,
    pub warnings: Vec<String>,
    pub doctor_cache: Mutex<Option<Value>>,
}

impl AppState {
    /// Build the state with an explicit fetcher/resolver/local port. This is
    /// the seam the integration tests use (mock fetcher, ephemeral port).
    pub fn build(
        cfg: Config,
        local_port: u16,
        fetcher: Option<Arc<dyn MediaFetcher>>,
        resolver: Option<Arc<dyn HostResolver>>,
    ) -> anyhow::Result<Arc<Self>> {
        let cfg = Arc::new(cfg);
        let diag = Arc::new(Diagnostics::new(cfg.debug_ring));
        let upload_token = cfg.resolve_upload_token();
        let auth = Arc::new(AuthState::new(&cfg, upload_token));
        let store = Arc::new(ImageStore::new(
            cfg.image_dir.clone(),
            cfg.image_public_host.clone(),
            cfg.image_dir_max_bytes,
            cfg.image_intake_max_bytes,
        ));
        let resolver = resolver.unwrap_or_else(|| Arc::new(SystemResolver));
        let fetcher = fetcher.unwrap_or_else(|| {
            Arc::new(HttpMediaFetcher::with_resolver(
                &cfg,
                local_port,
                resolver.clone(),
            ))
        });
        let engine = Arc::new(ProxyEngine::new(
            cfg.clone(),
            diag.clone(),
            auth.clone(),
            fetcher.clone(),
            resolver,
        ));
        let warnings = cfg.warnings();
        for warning in &warnings {
            info!("warning: {}", warning);
        }
        Ok(Arc::new(Self {
            cfg,
            diag,
            auth,
            store,
            engine,
            fetcher,
            started_at: SystemTime::now(),
            warnings,
            doctor_cache: Mutex::new(None),
        }))
    }
}

/// Convenience for tests: peer address default.
pub fn socket_peer(addr: &SocketAddr) -> PeerAddr {
    PeerAddr(addr.ip())
}

/// Discover the userscript file: `USERSCRIPT_FILE` env, then the repo's
/// legacy userscript next to the workspace, then the embedded copy.
pub fn userscript_bytes(state: &AppState) -> Option<Vec<u8>> {
    if let Some(path) = &state.cfg.userscript_file {
        return std::fs::read(path).ok();
    }
    for candidate in [
        "janitorai-image-intake.user.js",
        "../janitorai-image-intake.user.js",
        "../../janitorai-image-intake.user.js",
        "../../../janitorai-image-intake.user.js",
    ] {
        if let Ok(bytes) = std::fs::read(candidate) {
            return Some(bytes);
        }
    }
    let embedded = assets::USERSCRIPT.as_bytes();
    if embedded.is_empty() {
        None
    } else {
        Some(embedded.to_vec())
    }
}
