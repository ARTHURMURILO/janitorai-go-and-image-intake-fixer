//! Server assembly: bind the public API listener and the loopback admin
//! listener, then serve both until shutdown.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use tokio::net::TcpListener;
use zen_core::config::Config;
use zen_core::media::MediaFetcher;
use zen_core::net::HostResolver;

use crate::admin::admin_router;
use crate::handlers::public_router;
use crate::state::AppState;

/// Serve using the real HTTP media fetcher and system resolver.
pub async fn serve(cfg: Config) -> anyhow::Result<()> {
    serve_with(cfg, None, None).await
}

/// Test/injection-friendly serve entrypoint.
pub async fn serve_with(
    cfg: Config,
    fetcher: Option<Arc<dyn MediaFetcher>>,
    resolver: Option<Arc<dyn HostResolver>>,
) -> anyhow::Result<()> {
    let public_bind = format!("{}:{}", cfg.bind, cfg.port);
    let public_listener = TcpListener::bind(&public_bind)
        .await
        .with_context(|| format!("cannot bind public listener on {}", public_bind))?;
    let public_addr = public_listener
        .local_addr()
        .context("public listener local_addr")?;
    let state = AppState::build(cfg, public_addr.port(), fetcher, resolver)?;
    let admin_bind = format!("{}:{}", state.cfg.admin_bind, state.cfg.admin_port);
    let admin_listener = TcpListener::bind(&admin_bind)
        .await
        .with_context(|| format!("cannot bind admin listener on {}", admin_bind))?;
    let admin_addr = admin_listener
        .local_addr()
        .context("admin listener local_addr")?;

    tracing::info!(
        "JanitorAI Zen v{} listening on http://{} (admin: http://{}/control)",
        zen_core::VERSION,
        public_addr,
        admin_addr
    );
    for slot in &state.cfg.upstreams {
        tracing::info!("  {}: {}", slot.name, slot.base);
    }
    tracing::info!(
        "  image store: {} (public host: {})",
        state.cfg.image_dir.display(),
        if state.cfg.image_public_host.is_empty() {
            "unset — uploads return relative paths"
        } else {
            &state.cfg.image_public_host
        }
    );

    let public_app = public_router(state.clone());
    let admin_app = admin_router(state.clone());

    let public_server = axum::serve(
        public_listener,
        public_app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal());
    let admin_server = axum::serve(
        admin_listener,
        admin_app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal());

    tokio::select! {
        result = public_server => {
            result.context("public server failed")?;
        }
        result = admin_server => {
            result.context("admin server failed")?;
        }
    }
    tracing::info!("zen server stopped");
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
