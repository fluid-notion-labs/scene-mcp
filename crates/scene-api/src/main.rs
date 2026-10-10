//! scene-api binary — local HTTP server over the current scene.
//!
//! Seeds the scene with the sample workbench unless `SCENE_API_EMPTY=1`.
//! Address from `SCENE_API_ADDR` (default 127.0.0.1:8787).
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

    let addr = std::env::var("SCENE_API_ADDR").unwrap_or_else(|_| scene_api::DEFAULT_ADDR.into());
    let state = if std::env::var("SCENE_API_EMPTY").is_ok() {
        AppState::new(Scene::new())
    } else {
        AppState::new(sample::workbench())
    };
    tracing::info!(%addr, "scene-api listening");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, scene_api::router(state)).await?;
    Ok(())
}
