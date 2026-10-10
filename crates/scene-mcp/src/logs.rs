//! Viewer log feed. The browser viewer POSTs its console logs to
//! scene-api (`POST /api/log`); this module polls them (1s, std-only
//! HTTP like `push.rs`) into a bounded buffer so the `get_viewer_logs`
//! tool can hand them to the agent — i.e. the agent can "see" the
//! viewer through the MCP server. Enabled whenever the API base URL is
//! known (from `SCENE_API_BASE`, or derived from `SCENE_API_URL` by
//! stripping its `/api/scene` suffix); otherwise the poller stays idle.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const BUFFER_CAP: usize = 500;

#[derive(Debug, Deserialize)]
struct Entry {
    id: u64,
    ts_ms: u64,
    level: String,
    message: String,
}

#[derive(Deserialize)]
struct LogsResponse {
    entries: Vec<Entry>,
}

fn buffer() -> &'static Mutex<Vec<Entry>> {
    static BUFFER: OnceLock<Mutex<Vec<Entry>>> = OnceLock::new();
    BUFFER.get_or_init(|| Mutex::new(Vec::new()))
}

/// Base URL of scene-api, e.g. `http://127.0.0.1:8787`. `None` = polling
/// disabled (no env vars set).
fn api_base() -> Option<String> {
    if let Ok(base) = std::env::var("SCENE_API_BASE") {
        let base = base.trim().trim_end_matches('/').to_string();
        if !base.is_empty() {
            return Some(base);
        }
    }
    // Derive from SCENE_API_URL (…/api/scene → its prefix).
    std::env::var("SCENE_API_URL").ok().and_then(|url| {
        let url = url.trim().to_string();
        url.strip_suffix("/api/scene").map(|s| s.trim_end_matches('/').to_string())
    })
}

/// Start the background poller once. Idempotent; the thread lives for
/// the process lifetime and exits if the URL disappears (it doesn't).
pub fn start_poller() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        if api_base().is_none() {
            return;
        }
        std::thread::Builder::new()
            .name("viewer-log-poll".into())
            .spawn(poll_loop)
            .expect("spawn log poller");
        tracing::debug!("viewer log poller started");
    });
}

fn poll_loop() {
    let mut last_id: u64 = 0;
    let mut connected = false;
    loop {
        std::thread::sleep(POLL_INTERVAL);
        let Some(base) = api_base() else { return };
        match fetch_after(&base, last_id) {
            Ok(entries) => {
                if !connected {
                    tracing::debug!("viewer log feed connected");
                    connected = true;
                }
                if let Some(e) = entries.last() {
                    last_id = e.id;
                }
                let mut buf = buffer().lock().expect("log buffer");
                buf.extend(entries);
                if buf.len() > BUFFER_CAP {
                    let drop = buf.len() - BUFFER_CAP;
                    buf.drain(..drop);
                }
            }
            Err(e) => {
                if connected {
                    tracing::warn!(error = %e, "viewer log feed lost");
                    connected = false;
                }
            }
        }
    }
}

fn fetch_after(base: &str, after: u64) -> Result<Vec<Entry>, String> {
    let body = http_get(&format!("{base}/api/log?after={after}"))?;
    let resp: LogsResponse =
        serde_json::from_str(&body).map_err(|e| format!("parse: {e}"))?;
    Ok(resp.entries)
}

/// Minimal std-only HTTP/1.1 GET (same approach as push.rs's PUT — no
/// HTTP client dependency).
fn http_get(url: &str) -> Result<String, String> {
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
        "GET {path} HTTP/1.1\r\nHost: {hostport}\r\nAccept: application/json\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&resp);
    let status = text
        .split_whitespace()
        .nth(1)
        .unwrap_or("0")
        .to_string();
    if !status.starts_with('2') {
        return Err(format!("bad response: HTTP {status}"));
    }
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    Ok(body)
}

/// Render buffered entries for the `get_viewer_logs` tool: one line per
/// entry, `[id hh:mm:ss.mmm level] message`.
pub fn render(limit: Option<usize>) -> String {
    let buf = buffer().lock().expect("log buffer");
    let take = limit.unwrap_or(buf.len()).min(buf.len());
    if take == 0 {
        return "No viewer log entries buffered yet. Is the viewer open? \
                (Logs flow: viewer → POST /api/log → this poller.)"
            .into();
    }
    let mut out = String::new();
    for e in &buf[buf.len() - take..] {
        let secs = e.ts_ms / 1000;
        let ms = e.ts_ms % 1000;
        let time = format!(
            "{:02}:{:02}:{:02}.{:03}",
            (secs / 3600) % 24,
            (secs / 60) % 60,
            secs % 60,
            ms
        );
        out.push_str(&format!("[{} {} {}] {}\n", e.id, time, e.level, e.message));
    }
    out
}
