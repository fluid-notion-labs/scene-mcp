//! Shared std-only HTTP helpers for talking to scene-api from
//! background threads and tools (no HTTP client dependency, mirroring
//! the approach of push.rs).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(4);

/// Base URL of scene-api, e.g. `http://127.0.0.1:8790`. `None` = relay
/// disabled (no env vars set). `SCENE_API_BASE` wins; then `SCENE_API_URL`
/// (stripping its `/api/scene` suffix); then discovery: the port that a
/// scene-api in this checkout actually bound, recorded in
/// `.scene-api-port` by the `scene-ports` crate.
pub fn api_base() -> Option<String> {
    if let Ok(base) = std::env::var("SCENE_API_BASE") {
        let base = base.trim().trim_end_matches('/').to_string();
        if !base.is_empty() {
            return Some(base);
        }
    }
    if let Ok(url) = std::env::var("SCENE_API_URL") {
        if let Some(base) = url.trim().strip_suffix("/api/scene") {
            return Some(base.trim_end_matches('/').to_string());
        }
    }
    scene_ports::read_saved_port()
        .map(|port| format!("http://127.0.0.1:{port}"))
}

/// GET, body as lossy UTF-8 text (JSON endpoints).
pub fn http_get_text(url: &str) -> Result<String, String> {
    http_get_bytes(url).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// GET, raw bytes (image endpoints).
pub fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    request_bytes("GET", url, None)
}

/// PUT with a JSON body.
pub fn http_put_json(url: &str, body: &[u8]) -> Result<Vec<u8>, String> {
    request_bytes("PUT", url, Some(("application/json", body)))
}

/// POST with a JSON body.
pub fn http_post_json(url: &str, body: &[u8]) -> Result<Vec<u8>, String> {
    request_bytes("POST", url, Some(("application/json", body)))
}

/// DELETE with no body.
pub fn http_delete(url: &str) -> Result<Vec<u8>, String> {
    request_bytes("DELETE", url, None)
}

fn request_bytes(method: &str, url: &str, body: Option<(&str, &[u8])>) -> Result<Vec<u8>, String> {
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
    stream.set_read_timeout(Some(TIMEOUT)).ok();
    stream.set_write_timeout(Some(TIMEOUT)).ok();
    let (content_type, payload) = body
        .map(|(ct, b)| (format!("Content-Type: {ct}\r\n"), b))
        .unwrap_or((String::new(), &[][..]));
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {hostport}\r\nAccept: */*\r\n\
         {content_type}Content-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(payload).map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).map_err(|e| e.to_string())?;
    parse_response(&resp)
}

fn parse_response(resp: &[u8]) -> Result<Vec<u8>, String> {
    let header_end = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response".to_string())?;
    let header_text = String::from_utf8_lossy(&resp[..header_end]);
    let status = header_text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("0")
        .to_string();
    if !status.starts_with('2') {
        return Err(format!("HTTP {status}: {}", header_text.lines().next().unwrap_or("")));
    }
    Ok(resp[header_end + 4..].to_vec())
}
