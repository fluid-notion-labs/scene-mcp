//! Per-checkout dev ports for the scene-mcp workspace.
//!
//! The scheme lives in the standalone `project-ports` project
//! (../../../../../nursery/project-ports): a repo gets a range of ports
//! (10 by default) from a per-machine registry, a checkout gets one
//! port of its repo's range via a hash of the checkout's path. This
//! crate is the workspace-facing wrapper: it adds the port marker file
//! (`.scene-api-port`, what scene-api actually bound after collision
//! stepping) and the bind-with-fallback helper. `SCENE_API_ADDR` /
//! `SCENE_API_URL` remain the explicit overrides. See
//! `docs/dev-setup.md`.

use std::net::TcpListener;
use std::path::PathBuf;

/// Marker file (in the checkout root) holding the port scene-api bound.
pub const PORT_FILE: &str = ".scene-api-port";

/// The checkout root (topmost ancestor containing a `Cargo.toml`).
pub fn checkout_root() -> PathBuf {
    let mut root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut best = root.clone();
    loop {
        if root.join("Cargo.toml").is_file() {
            best = root.clone();
        }
        match root.parent() {
            Some(parent) => root = parent.to_path_buf(),
            None => break,
        }
    }
    best
}

/// Path of the port marker file.
pub fn port_file() -> PathBuf {
    checkout_root().join(PORT_FILE)
}

/// The port scene-api last bound in this checkout, if recorded.
pub fn read_saved_port() -> Option<u16> {
    let text = std::fs::read_to_string(port_file()).ok()?;
    let port: u16 = text.trim().parse().ok()?;
    Some(port)
}

/// Record the bound port (listeners call this after a successful bind).
pub fn save_port(port: u16) {
    let _ = std::fs::write(port_file(), format!("{port}\n"));
}

/// This checkout's repo port range: `(base, size)`. Allocates a range
/// in the project-ports registry on first use.
pub fn repo_range() -> (u16, u16) {
    let (_, base, size, _) = project_ports::for_dir(
        &checkout_root(),
    );
    (base, size)
}

/// Deterministic port for this checkout within its repo's range.
pub fn derived_port() -> u16 {
    let (base, size) = repo_range();
    project_ports::checkout_port(&checkout_root(), base, size)
}

/// Bind `host:preferred`, stepping through the repo's range while the
/// port is taken. Returns the listener and the port actually bound.
pub fn bind_with_fallback(
    host: &str,
    base: u16,
    size: u16,
    preferred: u16,
) -> std::io::Result<(TcpListener, u16)> {
    let mut port = preferred;
    loop {
        match TcpListener::bind((host, port)) {
            Ok(listener) => return Ok((listener, port)),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                let end = base + size - 1;
                if port >= end {
                    return Err(e);
                }
                port += 1;
            }
            Err(e) => return Err(e),
        }
    }
}
