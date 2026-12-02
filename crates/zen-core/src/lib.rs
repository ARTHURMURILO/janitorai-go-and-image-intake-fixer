//! Zen companion — core library.
//!
//! This crate holds the transport-agnostic heart of the Rust rewrite of
//! `zen-cors-proxy.py` (bridge v2.10): typed configuration, the provider
//! registry + routing decisions with reasons, upstream header/session rules,
//! diagnostics (request ids, ring buffer, redaction, hints, error enrichment),
//! image intake (markdown/bare URL extraction, SSRF-gated fetch, downscale +
//! data-URL encoding), the flat image store, the owner/debug gates and the
//! proxy engine used by the axum server.

pub mod auth;
pub mod compat;
pub mod config;
pub mod diagnostics;
pub mod doctor;
pub mod headers;
pub mod intake;
pub mod media;
pub mod net;
pub mod preview;
pub mod proxy;
pub mod routing;
pub mod session;
pub mod store;

pub use config::{Config, SlotConfig, VERSION};

/// Bridge protocol version reported by `/healthz` and `/capabilities`.
pub const PROTOCOL: &str = "bridge-v3";
