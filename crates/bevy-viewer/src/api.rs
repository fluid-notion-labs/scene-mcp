//! scene-api client: a worker thread for requests plus an SSE listener
//! thread, bridged into the app with two std channels. Plain HTTP to
//! localhost; graceful about endpoints this server build does not have
//! (the spec targets the newer scene-api: /api/scan, tombstones,
//! annotations — missing ones degrade to a toast).
//!
//! Split for the wasm port (docs/architecture-bevy-renderer): the wire
//! types, events and channel plumbing are shared; the transport lives in
//! `api_native.rs` (ureq + threads) and `api_web.rs` (browser fetch +
//! EventSource). Both provide `spawn(base_url) -> Api` with the same
//! contract.

use bevy::prelude::*;
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Mutex;

#[cfg(not(target_arch = "wasm32"))]
pub use crate::api_native::spawn;
#[cfg(target_arch = "wasm32")]
pub use crate::api_web::{dispatch_requests, spawn};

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
    pub(crate) rx: Mutex<Receiver<ApiEvent>>,
    /// Base URL all requests go through (normalized, no trailing slash).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub base: String,
    /// wasm only: the request inbox (drained by `dispatch_requests`,
    /// there is no background thread to own it) and a clone of the
    /// event channel the async fetch tasks send into.
    #[cfg(target_arch = "wasm32")]
    pub rx_req: Mutex<Receiver<ApiRequest>>,
    #[cfg(target_arch = "wasm32")]
    pub tx_ev: Sender<ApiEvent>,
}

impl Api {
    pub fn try_recv(&self) -> Option<ApiEvent> {
        self.rx.lock().expect("api rx lock").try_recv().ok()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn try_recv_request(&self) -> Option<ApiRequest> {
        self.rx_req.lock().expect("api rx_req lock").try_recv().ok()
    }
}

// --- shared helpers -------------------------------------------------------

pub(crate) fn sse_kind(name: &str) -> Option<SseKind> {
    match name {
        "changed" => Some(SseKind::Changed),
        "photos" => Some(SseKind::Photos),
        "videos" => Some(SseKind::Videos),
        "annotations" => Some(SseKind::Annotations),
        _ => None,
    }
}

pub(crate) fn err(message: String) -> Vec<ApiEvent> {
    vec![ApiEvent::Error(message)]
}

pub(crate) fn parse_list<T: for<'de> Deserialize<'de>>(v: Vec<serde_json::Value>) -> Vec<T> {
    v.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect()
}

/// `/work/x.glb` stays; bare `work/x.glb` gets a leading slash.
pub(crate) fn normalize(url: String) -> String {
    if url.starts_with('/') { url } else { format!("/{url}") }
}

pub(crate) fn urlencode(s: &str) -> String {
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

pub(crate) fn guess_mime(name: &str) -> String {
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
