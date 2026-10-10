//! Viewer log feed. The browser viewer POSTs its console logs to
//! scene-api (`POST /api/log`); this module polls them (1s, std-only
//! HTTP like `push.rs`) into a bounded buffer so the `get_viewer_logs`
//! tool can hand them to the agent — i.e. the agent can "see" the
//! viewer through the MCP server. Enabled whenever the API base URL is
//! known (from `SCENE_API_BASE`, or derived from `SCENE_API_URL` by
//! stripping its `/api/scene` suffix); otherwise the poller stays idle.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;

use crate::http::{api_base, http_get_text};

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
    /// The server's next id. If it is not ahead of our cursor, the server
    /// restarted (or the buffer was recreated): reset our cursor to 0 and
    /// re-sync from the start.
    next_id: u64,
}

fn buffer() -> &'static Mutex<Vec<Entry>> {
    static BUFFER: OnceLock<Mutex<Vec<Entry>>> = OnceLock::new();
    BUFFER.get_or_init(|| Mutex::new(Vec::new()))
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
        match fetch_after(&base, &mut last_id) {
            Ok(entries) => {
                if !connected {
                    tracing::debug!("viewer log feed connected");
                    connected = true;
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

fn fetch_after(base: &str, last_id: &mut u64) -> Result<Vec<Entry>, String> {
    let body = http_get_text(&format!("{base}/api/log?after={last_id}"))?;
    let resp: LogsResponse =
        serde_json::from_str(&body).map_err(|e| format!("parse: {e}"))?;
    if resp.next_id <= *last_id && *last_id != 0 {
        // Server restart: its id sequence restarted below our cursor, so
        // nothing new would ever match. Re-sync from zero.
        tracing::debug!(
            stale_cursor = *last_id,
            server_next_id = resp.next_id,
            "log feed cursor ahead of server — re-syncing from 0"
        );
        *last_id = 0;
        return fetch_after(base, last_id);
    }
    if let Some(e) = resp.entries.last() {
        *last_id = e.id;
    }
    Ok(resp.entries)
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
