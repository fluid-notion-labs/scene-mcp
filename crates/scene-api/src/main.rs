//! scene-api binary — local HTTP server over the current scene.
//!
//! Seeds the scene with the sample workbench unless `SCENE_API_EMPTY=1`.
//! Address from `SCENE_API_ADDR` (default 127.0.0.1:8787).

use scene_api::{sample, AppState};
use scene_core::Scene;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = std::env::var("SCENE_API_ADDR").unwrap_or_else(|_| scene_api::DEFAULT_ADDR.into());
    let state = if std::env::var("SCENE_API_EMPTY").is_ok() {
        AppState::new(Scene::new())
    } else {
        AppState::new(sample::workbench())
    };
    println!("scene-api listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, scene_api::router(state)).await?;
    Ok(())
}
