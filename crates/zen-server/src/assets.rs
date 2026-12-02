//! Embedded static assets for the control panel and the legacy userscript
//! fallback. Everything is compiled in (`include_str!`) so the binary stays
//! single-file; no Node build step is involved.

pub const CONTROL_HTML: &str = include_str!("../assets/control.html");
pub const CONTROL_CSS: &str = include_str!("../assets/control.css");
pub const CONTROL_JS: &str = include_str!("../assets/control.js");

/// The repo's legacy userscript, compiled in as a last-resort fallback when
/// `USERSCRIPT_FILE` and the usual relative paths are missing.
pub const USERSCRIPT: &str = include_str!("../../../janitorai-image-intake.user.js");
