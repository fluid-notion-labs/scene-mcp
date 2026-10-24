//! scene-mcp — stdio MCP server exposing the scene authoring tool surface.
//! Run via stdio: an MCP client spawns this binary.
//!
//! Logging follows standard RUST_LOG semantics (tracing-subscriber
//! EnvFilter), e.g. `RUST_LOG=info`, `RUST_LOG=scene_mcp::push=debug`.
//! Output goes to **stderr only**: stdout is the MCP protocol channel.
//! Unset RUST_LOG defaults to `info`.

mod http;
mod logs;
mod photos;
mod picks;
mod prep;
mod push;
mod server;
pub use server::SceneServer;

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .without_time()
        .init();
}

use anyhow::Result;
use rmcp::{ServiceExt, transport::stdio};

#[tokio::main]
async fn main() -> Result<()> {
    init_tracing();
    let service = SceneServer::new();
    let server = service.serve(stdio()).await?;
    server.waiting().await?;
    Ok(())
}
