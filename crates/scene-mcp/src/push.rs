//! Fire-and-forget push of the current scene to the local HTTP API after
//! each mutating tool call, so GUI clients (the viewer, later the Bevy
//! client) see MCP-driven changes live. Enabled by setting `SCENE_API_URL`
//! (e.g. `http://127.0.0.1:8787/api/scene`); unset means no-op.
//!
//! std-only HTTP/1.1 PUT — no HTTP client dependency. Failures are
//! printed to stderr and never fail the tool call: pushing is a
//! side-effect, not part of the authoring transaction.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use scene_core::Scene;

pub fn scene(scene: &Scene) {
    let url = match std::env::var("SCENE_API_URL") {
        Ok(u) if !u.trim().is_empty() => u.trim().to_string(),
        _ => return,
    };
    let span = tracing::debug_span!("push", %url);
    let _enter = span.enter();
    let body = match serde_json::to_vec(scene) {
        Ok(body) => body,
        Err(e) => {
            tracing::warn!(error = %e, "serialising scene for push failed");
            return;
        }
    };
    match try_push(&body, &url) {
        Ok(()) => tracing::debug!(bytes = body.len(), "scene pushed"),
        Err(e) => tracing::warn!(bytes = body.len(), error = %e, "push failed"),
    }
}

fn try_push(body: &[u8], url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "only http:// urls supported".to_string())?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|e| e.to_string())?),
        None => (hostport, 80),
    };

    let mut stream =
        TcpStream::connect((host, port)).map_err(|e| format!("connect: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();

    let head = format!(
        "PUT {path} HTTP/1.1\r\nHost: {hostport}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(&body).map_err(|e| e.to_string())?;

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).map_err(|e| e.to_string())?;
    if !(resp.starts_with(b"HTTP/1.1 2") || resp.starts_with(b"HTTP/1.0 2")) {
        let first_line = resp
            .split(|&b| b == b'\r')
            .next()
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .unwrap_or_else(|| "empty".into());
        return Err(format!("bad response: {first_line}"));
    }
    Ok(())
}
