//! Viewer pick feed. The browser viewer POSTs user picks (Shift+click:
//! world-space point + face normal on the model) to scene-api
//! (`POST /api/picks`); this module polls them (1s, std-only HTTP like
//! `logs.rs`) into a bounded buffer so the `get_picks` tool can hand
//! them to the agent — i.e. the user can mark walls/roof planes/external
//! objects on screen and the agent reads the marks. Enabled whenever the
//! API base URL is known (from `SCENE_API_BASE`, or derived from
//! `SCENE_API_URL` by stripping its `/api/scene` suffix); otherwise the
//! poller stays idle.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;

use crate::http::{api_base, http_get_text};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const BUFFER_CAP: usize = 200;

#[derive(Debug, Clone, Deserialize)]
pub struct Pick {
    pub id: u64,
    pub ts_ms: u64,
    pub url: String,
    pub point: [f64; 3],
    pub normal: [f64; 3],
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub origin: Option<String>,
}

#[derive(Deserialize)]
struct PicksResponse {
    picks: Vec<Pick>,
    /// The server's next id. If it is not ahead of our cursor, the server
    /// restarted: reset our cursor to 0 and re-sync from the start.
    next_id: u64,
}

fn buffer() -> &'static Mutex<Vec<Pick>> {
    static BUFFER: OnceLock<Mutex<Vec<Pick>>> = OnceLock::new();
    BUFFER.get_or_init(|| Mutex::new(Vec::new()))
}

/// Start the background poller once. Idempotent.
pub fn start_poller() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        if api_base().is_none() {
            return;
        }
        std::thread::Builder::new()
            .name("viewer-pick-poll".into())
            .spawn(poll_loop)
            .expect("spawn pick poller");
        tracing::debug!("viewer pick poller started");
    });
}

fn poll_loop() {
    let mut last_id: u64 = 0;
    let mut connected = false;
    loop {
        std::thread::sleep(POLL_INTERVAL);
        let Some(base) = api_base() else { return };
        match fetch_after(&base, &mut last_id) {
            Ok(picks) => {
                if !connected {
                    tracing::debug!("viewer pick feed connected");
                    connected = true;
                }
                let mut buf = buffer().lock().expect("pick buffer");
                buf.extend(picks);
                if buf.len() > BUFFER_CAP {
                    let drop = buf.len() - BUFFER_CAP;
                    buf.drain(..drop);
                }
            }
            Err(e) => {
                if connected {
                    tracing::warn!(error = %e, "viewer pick feed lost");
                    connected = false;
                }
            }
        }
    }
}

fn fetch_after(base: &str, last_id: &mut u64) -> Result<Vec<Pick>, String> {
    let body = http_get_text(&format!("{base}/api/picks?after={last_id}"))?;
    let resp: PicksResponse =
        serde_json::from_str(&body).map_err(|e| format!("parse: {e}"))?;
    if resp.next_id <= *last_id && *last_id != 0 {
        tracing::debug!(
            stale_cursor = *last_id,
            server_next_id = resp.next_id,
            "pick feed cursor ahead of server — re-syncing from 0"
        );
        *last_id = 0;
        return fetch_after(base, last_id);
    }
    if let Some(p) = resp.picks.last() {
        *last_id = p.id;
    }
    Ok(resp.picks)
}

/// Clear the server-side pick list (e.g. before starting a fresh guided
/// session). The local buffer keeps history; the agent judges staleness
/// by the rendered timestamps.
pub fn clear_remote() -> Result<(), String> {
    let Some(base) = api_base() else { return Ok(()) };
    http::clear(&base)
}

mod http {
    /// DELETE /api/picks via the tiny std HTTP client.
    pub fn clear(base: &str) -> Result<(), String> {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        // base looks like http://127.0.0.1:8818
        let rest = base
            .strip_prefix("http://")
            .ok_or_else(|| format!("unsupported base {base}"))?;
        let stream = TcpStream::connect(rest).map_err(|e| e.to_string())?;
        let mut stream = stream;
        let req = format!("DELETE /api/picks HTTP/1.1\r\nHost: {rest}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut resp = String::new();
        stream.read_to_string(&mut resp).map_err(|e| e.to_string())?;
        if resp.starts_with("HTTP/1.1 200") || resp.starts_with("HTTP/1.0 200") {
            Ok(())
        } else {
            Err(format!("clear picks: {}", resp.lines().next().unwrap_or("")))
        }
    }
}

/// Find a pick: the one with the given id, or the most recent when
/// `id` is None. `None` result = no picks yet (or unknown id).
pub fn find(id: Option<u64>) -> Option<Pick> {
    let buf = buffer().lock().ok()?;
    match id {
        Some(id) => buf.iter().rev().find(|p| p.id == id).cloned(),
        None => buf.last().cloned(),
    }
}

/// Render buffered picks for the `get_picks` tool: one block per pick.
pub fn render(limit: Option<usize>) -> String {
    let buf = buffer().lock().expect("pick buffer");
    if buf.is_empty() {
        return "(no picks yet — the user has not Shift+clicked the model in the viewer)".to_string();
    }
    let start = buf.len().saturating_sub(limit.unwrap_or(buf.len()));
    let mut out = String::new();
    for p in &buf[start..] {
        let secs = p.ts_ms / 1000;
        let ms = p.ts_ms % 1000;
        // UTC hh:mm:ss.mmm from the unix timestamp.
        let time = format!(
            "{:02}:{:02}:{:02}.{:03}",
            (secs / 3600) % 24,
            (secs / 60) % 60,
            secs % 60,
            ms
        );
        out.push_str(&format!(
            "[{} #{}] point=({:.3}, {:.3}, {:.3}) normal=({:.3}, {:.3}, {:.3}) node={} url={}\n",
            time,
            p.id,
            p.point[0],
            p.point[1],
            p.point[2],
            p.normal[0],
            p.normal[1],
            p.normal[2],
            p.node.as_deref().unwrap_or("-"),
            p.url,
        ));
    }
    out.push_str("(picks: user Shift+clicked these spots in the viewer)");
    out
}
