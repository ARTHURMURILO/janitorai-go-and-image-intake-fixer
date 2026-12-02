//! Image intake: markdown/bare URL extraction, dedupe/budget planning and the
//! content rewrite that turns image links into real multimodal parts.
//!
//! Wire format stays markdown (`![alt](url)` / bare image URL); only
//! `user` and `assistant` message content strings are touched. System cards
//! and lorebooks are never rewritten.

pub mod extract;
pub mod transform;

pub use extract::{extract_urls, strip_urls_from_text};
pub use transform::{maybe_transform_body, transform_chat_payload, IntakeResult};
