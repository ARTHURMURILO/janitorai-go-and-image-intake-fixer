//! Media pipeline: image downscale/encode, magic-byte sniffing for non-image
//! media, and SSRF-gated fetching with an LRU data-URL cache.
//!
//! Ported from Python `_encode_image` / `fetch_image_data_url`, with audio and
//! file support added behind conservative capability flags.

pub mod fetch;
pub mod image;
pub mod sniff;

pub use fetch::{Downloaded, FetchError, HttpMediaFetcher, MediaFetcher, MockFetcher};
pub use image::encode_data_url;
