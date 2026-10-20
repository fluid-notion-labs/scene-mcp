//! scene-api client: a worker thread for requests plus an SSE listener
//! thread, bridged into the app with two std channels. Plain HTTP to
//! localhost; graceful about endpoints this server build does not have
//! (the spec targets the newer scene-api: /api/scan, tombstones,
//! annotations — missing ones degrade to a toast).

use base64::Engine;
use bevy::prelude::*;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::Duration;

/// Per-frame inbox: the bridge system drains the channel here, consumers
/// (state, ui, scene, overlays) take from the front each Update.
#[derive(Resource, Default)]
pub struct ApiEvents(pub VecDeque<ApiEvent>);

/// Drain the background channels into `ApiEvents`.
pub fn poll_api(api: Res<Api>, mut events: ResMut<ApiEvents>) {
    while let Some(ev) = api.try_recv() {
        events.0.push_back(ev);
    }
}

// --- wire types -----------------------------------------------------------

/// Node of the GET /api/projects tree. Leaves (url set) are scenes;
/// intermediate nodes are directories. `disabled` marks tombstoned
/// scenes (restorable only via the agent API).
#[derive(Clone, Default, Deserialize)]
pub struct ProjectNode {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub children: Vec<ProjectNode>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub disabled: Option<bool>,
}

/// Camera pose attached to a photo (PUT /api/photos/{id}/camera).
#[derive(Clone, Deserialize)]
pub struct PhotoCamera {
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub target: [f32; 3],
    /// Vertical field of view in degrees (server default 50).
    #[serde(default = "default_fov")]
    pub fov: f32,
}

fn default_fov() -> f32 {
    50.0
}

#[derive(Clone, Deserialize)]
pub struct PhotoMeta {
    pub id: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub ts_ms: u64,
    #[serde(default)]
    pub camera: Option<PhotoCamera>,
}

#[derive(Clone, Deserialize)]
pub struct VideoMeta {
    pub id: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub ts_ms: u64,
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// Overlay box from GET /api/annotations (scene coordinates, metres).
#[derive(Clone, Deserialize)]
pub struct Annotation {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default)]
    pub size: [f32; 3],
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

/// GET /api/scan status payload.
#[derive(Clone, Default, Deserialize)]
pub struct ScanStatus {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub progress: String,
}

// --- messages -------------------------------------------------------------

pub enum ApiRequest {
    FetchProjects,
    FetchPhotos,
    FetchVideos,
    FetchAnnotations,
    FetchScanStatus,
    /// Download a model file served by scene-api (e.g. `/work/x.glb`).
    FetchModel { url: String },
    UploadPhotos { files: Vec<(String, Vec<u8>)> },
    UploadVideos { files: Vec<(String, Vec<u8>)> },
    DeletePhoto(u32),
    DeleteVideo(u32),
    Tombstone { url: String },
    /// POST /api/scan with the raw JSON body the caller assembled.
    ScanRun(serde_json::Value),
    /// POST /api/transform: persist one transform edit to the project
    /// GLB (body already carries url, scene_id and the TRS).
    SetTransform { body: serde_json::Value },
    ScanStop,
    /// DELETE /api/annotations (clear boxes).
    ClearAnnotations,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SseKind {
    Changed,
    Photos,
    Videos,
    Annotations,
}

pub enum ApiEvent {
    Projects(ProjectNode),
    Photos(Vec<PhotoMeta>),
    Videos(Vec<VideoMeta>),
    Annotations(Vec<Annotation>),
    ScanStatus(ScanStatus),
    Model { url: String, bytes: Vec<u8> },
    Sse(SseKind),
    ServerUp(bool),
    Toast(String),
    Error(String),
}

/// Handle to the background client; both halves live in Resources.
/// The receiver is behind a Mutex because std mpsc's Receiver is not Sync.
#[derive(Resource)]
pub struct Api {
    pub tx: Sender<ApiRequest>,
    rx: Mutex<Receiver<ApiEvent>>,
}

impl Api {
    pub fn try_recv(&self) -> Option<ApiEvent> {
        self.rx.lock().expect("api rx lock").try_recv().ok()
    }
}

/// Spawn the worker and SSE threads. `base_url` like `http://127.0.0.1:8788`.
pub fn spawn(base_url: &str) -> Api {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent();
    let (tx_req, rx_req) = mpsc::channel::<ApiRequest>();
    let (tx_ev, rx_ev) = mpsc::channel::<ApiEvent>();
    let base = base_url.trim_end_matches('/').to_string();

    // Separate agent for SSE: no global timeout. The 30s global timeout
    // would kill idle streams, and every reconnect replays the initial
    // `changed` event — an endless reload loop.
    let sse_agent = ureq::Agent::config_builder().build().new_agent();
    let sse_tx = tx_ev.clone();
    let sse_base = base.clone();
    std::thread::Builder::new()
        .name("sse".into())
        .spawn(move || sse_loop(sse_agent, sse_base, sse_tx))
        .expect("spawn sse thread");

    let worker_tx = tx_ev;
    std::thread::Builder::new()
        .name("api".into())
        .spawn(move || worker_loop(agent, base, rx_req, worker_tx))
        .expect("spawn api thread");

    Api { tx: tx_req, rx: Mutex::new(rx_ev) }
}

// --- SSE listener ---------------------------------------------------------

fn sse_loop(agent: ureq::Agent, base: String, tx: Sender<ApiEvent>) {
    loop {
        match agent.get(format!("{base}/api/events")).call() {
            Ok(res) => {
                let _ = tx.send(ApiEvent::ServerUp(true));
                let reader = res.into_body().into_reader();
                let mut buf = std::io::BufReader::new(reader);
                let mut event = String::new();
                loop {
                    let mut line = String::new();
                    match std::io::BufRead::read_line(&mut buf, &mut line) {
                        Ok(0) | Err(_) => break, // disconnected or closed
                        Ok(_) => {}
                    }
                    let line = line.trim_end_matches(['\n', '\r']);
                    if line.starts_with(':') {
                        continue; // keepalive comment
                    }
                    if let Some(name) = line.strip_prefix("event:") {
                        event = name.trim().to_string();
                        continue;
                    }
                    if line.is_empty() {
                        // dispatch at the blank line, then reset
                        if let Some(kind) = sse_kind(&event) {
                            let _ = tx.send(ApiEvent::Sse(kind));
                        }
                        event.clear();
                    }
                }
                let _ = tx.send(ApiEvent::ServerUp(false));
            }
            Err(_) => {
                let _ = tx.send(ApiEvent::ServerUp(false));
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn sse_kind(name: &str) -> Option<SseKind> {
    match name {
        "changed" => Some(SseKind::Changed),
        "photos" => Some(SseKind::Photos),
        "videos" => Some(SseKind::Videos),
        "annotations" => Some(SseKind::Annotations),
        _ => None,
    }
}

// --- worker ---------------------------------------------------------------

fn worker_loop(
    agent: ureq::Agent,
    base: String,
    rx: Receiver<ApiRequest>,
    tx: Sender<ApiEvent>,
) {
    while let Ok(req) = rx.recv() {
        let events = handle(&agent, &base, req);
        for ev in events {
            let _ = tx.send(ev);
        }
    }
}

fn handle(agent: &ureq::Agent, base: &str, req: ApiRequest) -> Vec<ApiEvent> {
    match req {
        ApiRequest::FetchProjects => {
            match get_json(agent, base, "/api/projects") {
                Ok(v) => vec![ApiEvent::Projects(serde_json::from_value(v).unwrap_or_default())],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchPhotos => {
            match get_json_field(agent, base, "/api/photos", "photos") {
                Ok(v) => vec![ApiEvent::Photos(parse_list(v))],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchVideos => {
            match get_json_field(agent, base, "/api/videos", "videos") {
                Ok(v) => vec![ApiEvent::Videos(parse_list(v))],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchAnnotations => {
            // The endpoint returns a bare array; accept the wrapped form
            // too in case the server grows one.
            let result = get_json(agent, base, "/api/annotations").and_then(|v| {
                match v {
                    serde_json::Value::Array(arr) => Ok(arr),
                    ref other => other
                        .get("annotations")
                        .and_then(|f| f.as_array().cloned())
                        .ok_or_else(|| "missing 'annotations' array".to_string()),
                }
            });
            match result {
                Ok(v) => vec![ApiEvent::Annotations(parse_list(v))],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchScanStatus => {
            match get_json(agent, base, "/api/scan") {
                Ok(v) => {
                    let st: ScanStatus = serde_json::from_value(v).unwrap_or_default();
                    vec![ApiEvent::ScanStatus(st)]
                }
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchModel { url } => {
            let full = format!("{base}{}", normalize(url.clone()));
            match agent.get(&full).call() {
                Ok(mut res) => match res.body_mut().with_config().limit(256 * 1024 * 1024).read_to_vec() {
                    // Project GLBs easily exceed ureq's default 10 MB
                    // body limit, so raise it explicitly here.
                    Ok(bytes) => vec![ApiEvent::Model { url, bytes }],
                    Err(e) => err(format!("model download failed: {e}")),
                },
                Err(e) => err(format!("model download failed: {e}")),
            }
        }
        ApiRequest::UploadPhotos { files } => {
            let mut events = Vec::new();
            let mut ok = 0usize;
            for (name, bytes) in files {
                let mime = guess_mime(&name);
                let data_url = format!("data:{mime};base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&bytes));
                let body = serde_json::json!({ "name": name, "data_url": data_url });
                match agent.post(format!("{base}/api/photos")).send_json(&body) {
                    Ok(_) => ok += 1,
                    Err(e) => events.push(ApiEvent::Error(format!(
                        "photo upload failed ({name}): {e}"))),
                }
            }
            events.push(ApiEvent::Toast(format!("{ok} photos uploaded")));
            events
        }
        ApiRequest::UploadVideos { files } => {
            let mut events = Vec::new();
            let mut ok = 0usize;
            for (name, bytes) in files {
                let url = format!("{base}/api/videos?name={}", urlencode(&name));
                match agent.post(&url).content_type("application/octet-stream").send(&bytes[..]) {
                    Ok(_) => ok += 1,
                    Err(e) => events.push(ApiEvent::Error(format!(
                        "video upload failed ({name}): {e}"))),
                }
            }
            events.push(ApiEvent::Toast(format!("{ok} videos uploaded")));
            events
        }
        ApiRequest::DeletePhoto(id) => {
            match agent.delete(format!("{base}/api/photos/{id}")).call() {
                Ok(_) => vec![ApiEvent::Toast(format!("photo #{id} deleted"))],
                Err(e) => err(format!("photo delete failed: {e}")),
            }
        }
        ApiRequest::DeleteVideo(id) => {
            match agent.delete(format!("{base}/api/videos/{id}")).call() {
                Ok(_) => vec![ApiEvent::Toast(format!("video #{id} deleted"))],
                Err(e) => err(format!("video delete failed: {e}")),
            }
        }
        ApiRequest::Tombstone { url } => {
            let body = serde_json::json!({ "url": url, "disabled": true });
            match agent.post(format!("{base}/api/projects/tombstone")).send_json(&body) {
                Ok(_) => vec![ApiEvent::Toast("tombstoned".into())],
                Err(e) => err(format!("tombstone failed: {e}")),
            }
        }
        ApiRequest::SetTransform { body } => {
            match agent.post(format!("{base}/api/transform")).send_json(&body) {
                Ok(_) => vec![], // SSE `changed` will reload the model
                Err(e) => err(format!("transform save failed: {e}")),
            }
        }
        ApiRequest::ScanRun(body) => {
            match agent.post(format!("{base}/api/scan")).send_json(&body) {
                Ok(_) => vec![
                    ApiEvent::Toast("scan starting".into()),
                    ApiEvent::ScanStatus(ScanStatus { running: true, mode: String::new(), progress: "starting".into() }),
                ],
                Err(e) => err(scan_error(e)),
            }
        }
        ApiRequest::ScanStop => {
            if let Err(e) = agent.delete(format!("{base}/api/scan")).call() {
                return err(format!("scan stop failed: {e}"));
            }
            vec![ApiEvent::Toast("stop requested".into())]
        }
        ApiRequest::ClearAnnotations => {
            if let Err(e) = agent.delete(format!("{base}/api/annotations")).call() {
                return err(format!("clear annotations failed: {e}"));
            }
            vec![]
        }
    }
}

fn scan_error(e: ureq::Error) -> String {
    // 409 = a scan is already running; 404 = this server build has no scan API.
    format!("scan failed: {e}")
}

fn err(message: String) -> Vec<ApiEvent> {
    vec![ApiEvent::Error(message)]
}

fn get_json(agent: &ureq::Agent, base: &str, path: &str) -> Result<serde_json::Value, String> {
    let mut res = agent.get(format!("{base}{path}")).call().map_err(|e| e.to_string())?;
    let bytes = res.body_mut().read_to_vec().map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{path}: bad JSON: {e}"))
}

/// GET a JSON endpoint and pull an array out of a wrapper field.
fn get_json_field(
    agent: &ureq::Agent,
    base: &str,
    path: &str,
    field: &str,
) -> Result<Vec<serde_json::Value>, String> {
    let v = get_json(agent, base, path)?;
    match v.get(field).and_then(|f| f.as_array()) {
        Some(arr) => Ok(arr.clone()),
        None => Err(format!("{path}: missing '{field}' array")),
    }
}

fn parse_list<T: for<'de> Deserialize<'de>>(v: Vec<serde_json::Value>) -> Vec<T> {
    v.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect()
}

/// `/work/x.glb` stays; bare `work/x.glb` gets a leading slash.
fn normalize(url: String) -> String {
    if url.starts_with('/') { url } else { format!("/{url}") }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn guess_mime(name: &str) -> String {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
    .to_string()
}
