//! Zen companion server: axum public API router, loopback admin/control plane,
//! embedded assets and shared application state.

pub mod admin;
pub mod assets;
pub mod handlers;
pub mod serve;
pub mod state;

pub use serve::{serve, serve_with};
pub use state::AppState;
