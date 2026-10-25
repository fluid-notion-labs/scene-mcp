//! scene-api binary — local HTTP server over the current scene.
//!
//! Seeds the scene with the sample workbench unless `SCENE_API_EMPTY=1`.
//! Address: `SCENE_API_ADDR` wins; otherwise the port is derived from
//! this checkout's path (see the `scene-ports` crate — two checkouts
//! get different ports automatically), with the effective port
//! recorded in `.scene-api-port` for other tools to discover.
//! Logging follows standard RUST_LOG semantics (tracing-subscriber
//! EnvFilter), e.g. `RUST_LOG=info`, `RUST_LOG=scene_api=debug`.
//! Unset RUST_LOG defaults to `info`.

use scene_api::{sample, AppState};
use scene_core::Scene;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .without_time(),
        )
        // Mirror server events into the log buffer the MCP tools read.
        .with(scene_api::ApiLogLayer)
        .init();

    let state = if std::env::var("SCENE_API_EMPTY").is_ok() {
        AppState::new(Scene::new())
    } else {
        AppState::new(sample::workbench())
    };

    let (listener, port, derived) = match std::env::var("SCENE_API_ADDR") {
        Ok(addr) => {
            let listener = tokio::net::TcpListener::bind(&addr).await?;
            let port = listener.local_addr()?.port();
            (listener, port, false)
        }
        Err(_) => {
            let (base, size) = scene_ports::repo_range();
            let start = scene_ports::derived_port();
            let (std_listener, port) =
                scene_ports::bind_with_fallback("0.0.0.0", base, size, start)?;
            std_listener.set_nonblocking(true)?;
            let listener = tokio::net::TcpListener::from_std(std_listener)?;
            (listener, port, true)
        }
    };
    scene_ports::save_port(port);
    if derived && port != scene_ports::derived_port() {
        tracing::warn!(
            wanted = scene_ports::derived_port(),
            actual = port,
            "derived port was taken; stepped up (stale server?)"
        );
    }
    tracing::info!(
        addr = %listener.local_addr()?,
        "scene-api listening{} — viewer at /viewer2/, /bevy-viewer/",
        if derived { " (port derived from checkout path)" } else { "" }
    );
    axum::serve(listener, scene_api::router(state)).await?;
    Ok(())
}
