//! scene-mcp — stdio MCP server exposing the scene authoring tool surface.
//! Run via stdio: an MCP client spawns this binary.

mod push;
mod server;
pub use server::SceneServer;

use anyhow::Result;
use rmcp::{ServiceExt, transport::stdio};

#[tokio::main]
async fn main() -> Result<()> {
    let service = SceneServer::new();
    let server = service.serve(stdio()).await?;
    server.waiting().await?;
    Ok(())
}
