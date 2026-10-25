//! scene-api — local HTTP API over a scene. The browser viewer (and the
//! planned Bevy client) talks to this instead of stdio. Deliberately
//! thin: handlers only translate between HTTP and core operations so the
//! surface can move to a Cloudflare Worker later (scene-core is
//! wasm-friendly; the Worker would own transport, same split as rmcp).

pub mod sample;

use std::sync::RwLock;

use base64::Engine as _;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, options, post, put};
use axum::Router;
use scene_core::Scene;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use tokio_stream::StreamExt;
use tower_http::services::ServeDir;

/// Shared scene state (clonable handle; handlers share one scene).
/// `photo_rev` increments on every photo-list or photo-camera change, so
/// SSE clients can refresh their photo overlays (e.g. camera gizmos).

/// `version` increments on every scene replacement; SSE clients watch it
/// to know when to re-fetch.
#[derive(Clone)]
pub struct AppState {
    scene: Arc<RwLock<Scene>>,
    version: Arc<tokio::sync::watch::Sender<u64>>,
    /// Bumped when photos or photo cameras change.
    photo_rev: Arc<tokio::sync::watch::Sender<u64>>,
    /// Bumped when videos are uploaded or removed.
    video_rev: Arc<tokio::sync::watch::Sender<u64>>,
    logs: Arc<Mutex<LogBuffer>>,
    picks: Arc<Mutex<PickBuffer>>,
    /// Guided segmentation session: walls inferred from user picks.
    guided: Arc<Mutex<GuidedSession>>,
    photos: Arc<Mutex<PhotoStore>>,
    videos: Arc<Mutex<VideoStore>>,
    /// Transient overlay boxes (e.g. wall-scan probe/plane visualization).
    annotations: Arc<Mutex<Vec<Annotation>>>,
    /// Bumped when annotations change; SSE clients re-fetch the list.
    annotation_rev: Arc<tokio::sync::watch::Sender<u64>>,
    /// User-initiated scan runner state (viewer Scan panel).
    scan: Arc<ScanState>,
    /// Completed scan results (viewer Scans list): last report plus the
    /// final annotation set, so past scans can be re-shown.
    scans: Arc<Mutex<Vec<ScanRecord>>>,
    /// User-placed wall seeds (click a wall in the viewer → known-good
    /// plane point for the wall scan).
    seeds: Arc<Mutex<Vec<Seed>>>,
}

/// Voxel grid from the most recent voxels-mode run, so layout mode can
/// reuse it instead of rescanning.
struct CachedVoxels {
    result: scene_core::voxels::VoxelResult,
    footprint: Option<String>,
    voxel: f64,
    step: f64,
}

/// State of the at-most-one background scan started via POST /api/scan.
pub struct ScanState {
    pub running: std::sync::atomic::AtomicBool,
    pub cancel: std::sync::atomic::AtomicBool,
    /// Stop signal for external scanners (MCP-driven visualizations): they
    /// poll GET /api/scan/stop, which returns and clears this flag.
    pub stop: std::sync::atomic::AtomicBool,
    pub mode: Mutex<String>,
    pub progress: Mutex<String>,
    /// Voxel grid cache for layout mode.
    last_voxels: Mutex<Option<CachedVoxels>>,
    /// Stored wall-grid fit ("fit" mode); "sheets" scans with it.
    fit: Mutex<Option<scene_core::wallgrid::GridFit>>,
}

impl Default for ScanState {
    fn default() -> Self {
        ScanState {
            running: std::sync::atomic::AtomicBool::new(false),
            cancel: std::sync::atomic::AtomicBool::new(false),
            stop: std::sync::atomic::AtomicBool::new(false),
            mode: Mutex::new(String::new()),
            progress: Mutex::new(String::new()),
            last_voxels: Mutex::new(None),
            fit: Mutex::new(None),
        }
    }
}

/// A completed scan: report text plus the final annotation set, kept so
/// the viewer can list past scans and re-show any of them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanRecord {
    pub id: u64,
    pub ts_ms: u64,
    pub mode: String,
    pub path: String,
    pub footprint: Option<String>,
    pub report: String,
    pub annotations: Vec<Annotation>,
}

/// Short form for the list endpoint (no annotations).
#[derive(Clone, Debug, Serialize)]
pub struct ScanMeta {
    pub id: u64,
    pub ts_ms: u64,
    pub mode: String,
    pub path: String,
    pub footprint: Option<String>,
    pub report: String,
}

/// A user-placed wall seed: a clicked point on a wall that the next
/// wall scan should treat as a known-good plane point. Point is in raw
/// GLB coordinates (as loaded by the viewer).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Seed {
    pub id: u64,
    pub point: [f64; 3],
    /// Face normal at the click point (raw GLB axes), best effort.
    #[serde(default)]
    pub normal: [f64; 3],
}

/// Request body for POST /api/seeds.
#[derive(Deserialize)]
struct SeedInput {
    point: [f64; 3],
    #[serde(default)]
    normal: [f64; 3],
}

/// A translucent overlay box in scene coordinates, drawn by the viewer.
/// Short-lived by design: tools overwrite the whole list each update.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Annotation {
    pub id: String,
    pub center: [f32; 3],
    pub size: [f32; 3],
    /// CSS color for the wireframe, default yellow.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

/// Ring buffer of browser-viewer log entries. The viewer POSTs its
/// console logs here; scene-mcp polls them (GET /api/log?after=N) so
/// agents can debug the viewer through the MCP server. Monotonic `id`
/// per entry is the poll cursor. Ids start at 1: the initial poll
/// cursor is 0 and the filter is `id > cursor`.
struct LogBuffer {
    entries: Vec<Entry>,
    next_id: u64,
}

impl Default for LogBuffer {
    fn default() -> Self {
        LogBuffer { entries: Vec::new(), next_id: 1 }
    }
}

const LOG_BUFFER_CAP: usize = 1000;

/// Reference photos uploaded from the viewer ("Add Picture" button).
/// In-memory, capped; the agent reads them through scene-mcp's
/// get_viewer_photos / get_viewer_photo tools.
#[derive(Default)]
struct PhotoStore {
    photos: Vec<Photo>,
    next_id: u32,
}

const PHOTO_CAP: usize = 12;

/// Estimated camera pose for a reference photo, set by the agent
/// (`set_photo_camera`). Position and look-at target in scene metres,
/// fov in degrees (vertical). Rendered by the viewer as a camera
/// frustum + image plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoCamera {
    pub position: [f32; 3],
    pub target: [f32; 3],
    /// Vertical field of view, degrees. Defaults to 50.
    pub fov: f32,
}

#[derive(Clone)]
struct Photo {
    id: u32,
    name: String,
    mime: String,
    ts_ms: u64,
    data: Vec<u8>,
    camera: Option<PhotoCamera>,
}

#[derive(Deserialize)]
struct PhotoPost {
    name: String,
    /// A data URL: `data:image/png;base64,...`
    data_url: String,
}

impl PhotoStore {
    fn add(&mut self, post: PhotoPost) -> Result<u32, String> {
        let (mime, data) = parse_data_url(&post.data_url)?;
        if data.len() > 8 * 1024 * 1024 {
            return Err(format!("photo too large: {} bytes (max 8 MiB)", data.len()));
        }
        if self.photos.len() >= PHOTO_CAP {
            self.photos.remove(0); // drop the oldest
        }
        self.next_id += 1; // ids start at 1 (poll cursor convention)
        let id = self.next_id;
        self.photos.push(Photo {
            id,
            name: post.name,
            mime,
            ts_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            data,
            camera: None,
        });
        Ok(id)
    }

    fn set_camera(&mut self, id: u32, camera: PhotoCamera) -> bool {
        self.photos
            .iter_mut()
            .find(|p| p.id == id)
            .map(|p| {
                p.camera = Some(camera);
            })
            .is_some()
    }

    fn clear_camera(&mut self, id: u32) -> bool {
        self.photos
            .iter_mut()
            .find(|p| p.id == id)
            .map(|p| p.camera = None)
            .is_some()
    }

    fn get(&self, id: u32) -> Option<&Photo> {
        self.photos.iter().find(|p| p.id == id)
    }

    fn delete(&mut self, id: u32) -> bool {
        let before = self.photos.len();
        self.photos.retain(|p| p.id != id);
        self.photos.len() != before
    }

    fn clear(&mut self) -> usize {
        let n = self.photos.len();
        self.photos.clear();
        n
    }
}

// --- videos -----------------------------------------------------------------

// ---------------------------------------------------------------------------
// Entity tree + visibility.
//
// The Projects view shows entities: projects -> models -> scans (later:
// photos, videos, terrain). Scans were previously in-memory only; they
// now persist to work/.scans.json. Visibility is a three-state inherit
// cascade (like nested keymaps/CSS): each entity may hold an explicit
// "on"/"off" override in work/.visibility.json; unset nodes inherit
// their parent's effective value, and the root defaults to "on".

fn scans_path() -> std::path::PathBuf {
    static_path("work").join(".scans.json")
}

fn load_scans() -> Vec<ScanRecord> {
    let text = std::fs::read_to_string(scans_path()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_scans(scans: &[ScanRecord]) {
    let _ = std::fs::create_dir_all(static_path("work"));
    if let Ok(json) = serde_json::to_string_pretty(scans) {
        let _ = std::fs::write(scans_path(), json);
    }
}

/// Sparse map of visibility overrides: entity key -> "on" | "off".
/// Absent = inherit. Keys: model/dir urls ("/work/..."), scans
/// ("scan:<id>") — same key scheme as tombstones for file entities.
fn visibility_path() -> std::path::PathBuf {
    static_path("work").join(".visibility.json")
}

fn load_visibility() -> std::collections::BTreeMap<String, String> {
    let text = std::fs::read_to_string(visibility_path()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_visibility(map: &std::collections::BTreeMap<String, String>) {
    let _ = std::fs::create_dir_all(static_path("work"));
    if let Ok(json) = serde_json::to_string_pretty(map) {
        let _ = std::fs::write(visibility_path(), json);
    }
}

/// A node of the entity tree: projects contain models, models contain
/// their scans. Two visibility channels per node (both three-state
/// "inherit"|"on"|"off"):
/// - `vis`/`eff`: the node's OWN rendering (non-cascading eye).
/// - `sub_vis`/`sub_eff`: the visibility passed down to descendants
///   (cascading eye). Own visibility falls back to the subtree
///   setting, so a cascade-off hides the node too.
#[derive(Clone, Debug, serde::Serialize)]
struct EntityNode {
    name: String,
    /// "dir" | "model" | "scan".
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ts_ms: Option<u64>,
    vis: String,
    eff: String,
    sub_vis: String,
    sub_eff: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<EntityNode>,
}

impl EntityNode {
    fn dir(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: "dir".into(),
            url: None,
            disabled: None,
            scan_id: None,
            mode: None,
            report: None,
            ts_ms: None,
            vis: "inherit".into(),
            eff: "on".into(),
            sub_vis: "inherit".into(),
            sub_eff: "on".into(),
            children: Vec::new(),
        }
    }
}

/// Build the entity tree: file system models + persisted scans nested
/// under the model they were run against (scan.path == url w/o slash).
/// Visibility overrides are looked up per node; `eff` cascades.
fn build_entity_tree(
    scans: &[ScanRecord],
    overrides: &std::collections::BTreeMap<String, String>,
) -> EntityNode {
    let tombstones = load_tombstones();
    let mut root = EntityNode::dir("entities");
    root.eff = "on".into();
    // fixtures/ is dev-only content (sample scenes); it stays on disk and
    // remains loadable by URL, but is not part of the project browser.
    for root_name in ["work"] {
        let mut node = EntityNode::dir(root_name);
        let mut models: Vec<(String, String)> = Vec::new();
        let mut stack = vec![(static_path(root_name), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    let rel_child =
                        if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
                    stack.push((path, rel_child));
                } else if name.to_ascii_lowercase().ends_with(".glb") {
                    models.push((rel.clone(), name));
                }
            }
        }
        models.sort();
        for (dir, name) in models {
            let url = if dir.is_empty() {
                format!("/{root_name}/{name}")
            } else {
                format!("/{root_name}/{dir}/{name}")
            };
            let disabled = tombstones.contains(&url);
            let mut cur = &mut node;
            if !dir.is_empty() {
                for part in dir.split('/') {
                    let idx = cur.children.iter().position(|c| c.name == part);
                    let idx = match idx {
                        Some(i) => i,
                        None => {
                            cur.children.push(EntityNode::dir(part));
                            cur.children.len() - 1
                        }
                    };
                    cur = &mut cur.children[idx];
                }
            }
            let mut model = EntityNode::dir(name.clone());
            model.kind = "model".into();
            model.url = Some(url.clone());
            model.disabled = if disabled { Some(true) } else { None };
            let path_no_slash = url.trim_start_matches('/').to_string();
            let mut scans_here: Vec<&ScanRecord> = scans
                .iter()
                .filter(|s| s.path == path_no_slash)
                .collect();
            scans_here.sort_by_key(|s| s.ts_ms);
            for s in scans_here {
                let name = match &s.footprint {
                    Some(fp) => format!("{} #{} ({fp})", s.mode, s.id),
                    None => format!("{} #{}", s.mode, s.id),
                };
                model.children.push(EntityNode {
                    name,
                    kind: "scan".into(),
                    url: None,
                    disabled: None,
                    scan_id: Some(s.id),
                    mode: Some(s.mode.clone()),
                    report: Some(s.report.clone()),
                    ts_ms: Some(s.ts_ms),
                    vis: "inherit".into(),
                    eff: "on".into(),
                    sub_vis: "inherit".into(),
                    sub_eff: "on".into(),
                    children: Vec::new(),
                });
            }
            cur.children.push(model);
        }
        root.children.push(node);
    }
    // Apply the visibility override map top-down: every node's key is
    // its url (files/dirs) or "scan:<id>"; explicit values win, absent
    // values inherit the parent's effective visibility.
    apply_vis(&mut root, "", "on", overrides);
    root
}

fn apply_vis(
    node: &mut EntityNode,
    key: &str,
    parent_sub_eff: &str,
    overrides: &std::collections::BTreeMap<String, String>,
) {
    // Subtree (cascade) channel: explicit value or inherit from parent.
    let sub_vis = overrides
        .get(&format!("sub:{key}"))
        .cloned()
        .unwrap_or_else(|| "inherit".into());
    node.sub_vis = sub_vis.clone();
    node.sub_eff = if sub_vis == "inherit" {
        parent_sub_eff.to_string()
    } else {
        sub_vis
    };
    // Own (non-cascading) channel: explicit value, else the subtree
    // setting (a cascade-off hides the node itself as well).
    let vis = overrides
        .get(&format!("self:{key}"))
        .cloned()
        .unwrap_or_else(|| "inherit".into());
    node.vis = vis.clone();
    node.eff = if vis == "inherit" {
        node.sub_eff.clone()
    } else {
        vis
    };
    for child in &mut node.children {
        let child_key = if child.kind == "scan" {
            format!("scan:{}", child.scan_id.unwrap_or(0))
        } else {
            match &child.url {
                Some(u) => u.clone(),
                // Intermediate directory: key is the path so far.
                None => format!("{}/{}", key.trim_end_matches('/'), child.name),
            }
        };
        apply_vis(child, &child_key, &node.sub_eff, overrides);
    }
}

/// GET /api/entities — the unified entity tree with visibility state.
async fn entity_tree(State(state): State<AppState>) -> Response {
    let overrides = load_visibility();
    let scans = state.scans.lock().expect("scan list lock").clone();
    cors_json(build_entity_tree(&scans, &overrides))
}

#[derive(Deserialize)]
struct VisibilityReq {
    /// Entity key: "/work/..." for files/dirs, "scan:<id>" for scans.
    key: String,
    /// "self" (non-cascading) or "sub" (cascading); default "self".
    #[serde(default)]
    channel: String,
    /// "on" | "off" set an explicit override; anything else clears it
    /// (back to inherit).
    vis: String,
}

/// POST /api/visibility — set or clear one entity's visibility override
/// on one channel. Stored sparsely as "<channel>:<key>"; absent =
/// inherit.
async fn set_visibility(
    State(_state): State<AppState>,
    axum::Json(req): axum::Json<VisibilityReq>,
) -> Response {
    let channel = match req.channel.as_str() {
        "sub" => "sub",
        _ => "self",
    };
    let map_key = format!("{channel}:{}", req.key);
    let mut map = load_visibility();
    match req.vis.as_str() {
        "on" | "off" => {
            map.insert(map_key, req.vis.clone());
        }
        _ => {
            map.remove(&map_key);
        }
    }
    save_visibility(&map);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

/// Timelapse / walk-around videos uploaded from the viewer ("🎬 Video"
/// button) — the input for the frame-grabber → SfM pipeline (#22–#24).
/// In-memory, capped; the oldest is dropped when full.
#[derive(Default)]
struct VideoStore {
    videos: Vec<Video>,
    next_id: u32,
}

const VIDEO_CAP: usize = 3;
const VIDEO_MAX_BYTES: usize = 512 * 1024 * 1024;

/// ffprobe metadata captured at upload time, so the agent can reason
/// about the video without re-running ffprobe.
#[derive(Clone, Debug, Serialize)]
struct VideoMeta {
    duration_s: f64,
    width: u32,
    height: u32,
    fps: f64,
    /// Frame count, when the container reports one.
    nb_frames: Option<u64>,
}

#[derive(Clone)]
struct Video {
    id: u32,
    name: String,
    mime: String,
    ts_ms: u64,
    data: Vec<u8>,
    meta: Option<VideoMeta>,
}

impl VideoStore {
    fn add(
        &mut self,
        name: String,
        mime: String,
        data: Vec<u8>,
        meta: Option<VideoMeta>,
    ) -> u32 {
        if self.videos.len() >= VIDEO_CAP {
            self.videos.remove(0); // drop the oldest
        }
        self.next_id += 1; // ids start at 1 (poll cursor convention)
        let id = self.next_id;
        self.videos.push(Video {
            id,
            name,
            mime,
            ts_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            data,
            meta,
        });
        id
    }

    fn get(&self, id: u32) -> Option<&Video> {
        self.videos.iter().find(|v| v.id == id)
    }

    fn delete(&mut self, id: u32) -> bool {
        let before = self.videos.len();
        self.videos.retain(|v| v.id != id);
        self.videos.len() != before
    }

    fn clear(&mut self) -> usize {
        let n = self.videos.len();
        self.videos.clear();
        n
    }
}

/// Container-extension → MIME. Browsers send generic octet-stream for
/// many containers, so uploads are identified by filename.
fn video_mime(name: &str) -> &'static str {
    match name.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("avi") => "video/x-msvideo",
        _ => "application/octet-stream",
    }
}

/// Write the bytes to a temp file and run ffprobe over it (ffmpeg
/// cannot parse non-seekable input for most containers). Returns None
/// if ffprobe is missing, fails, or the file is not a video.
async fn probe_video(data: &[u8]) -> Option<VideoMeta> {
    let data = data.to_vec();
    tokio::task::spawn_blocking(move || {
        let path = std::env::temp_dir().join(format!(
            "scene-api-probe-{}-{:x}.mp4",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let meta = (|| {
            std::fs::write(&path, &data).ok()?;
            let out = std::process::Command::new("ffprobe")
                .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
                .arg(&path)
                .output()
                .ok()?;
            let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
            let stream = json["streams"]
                .as_array()?
                .iter()
                .find(|s| s["codec_type"] == "video")?;
            let duration_s: f64 = json["format"]["duration"].as_str()?.parse().ok()?;
            let rate = stream["avg_frame_rate"]
                .as_str()
                .filter(|r| *r != "0/0")
                .or_else(|| stream["r_frame_rate"].as_str())?;
            let (num, den) = rate.split_once('/')?;
            let (num, den): (f64, f64) = (num.parse().ok()?, den.parse().ok()?);
            Some(VideoMeta {
                duration_s,
                width: u32::try_from(stream["width"].as_i64()?).ok()?,
                height: u32::try_from(stream["height"].as_i64()?).ok()?,
                fps: if den != 0.0 { num / den } else { 0.0 },
                nb_frames: stream["nb_frames"].as_str().and_then(|s| s.parse().ok()),
            })
        })();
        let _ = std::fs::remove_file(&path);
        meta
    })
    .await
    .ok()
    .flatten()
}

/// `data:image/png;base64,AAAA` → ("image/png", decoded bytes).
fn parse_data_url(url: &str) -> Result<(String, Vec<u8>), String> {
    let rest = url
        .strip_prefix("data:")
        .ok_or_else(|| "not a data URL".to_string())?;
    let (meta, encoded) = rest
        .split_once(";base64,")
        .ok_or_else(|| "data URL missing ;base64, marker".to_string())?;
    let mime = meta.split(';').next().unwrap_or("application/octet-stream").to_string();
    let data = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|e| format!("bad base64: {e}"))?;
    Ok((mime, data))
}

#[derive(Serialize, Clone)]
struct Entry {
    id: u64,
    ts_ms: u64,
    level: String,
    message: String,
}

#[derive(Deserialize)]
struct LogPost {
    entries: Vec<LogIn>,
}

#[derive(Deserialize)]
struct LogIn {
    ts_ms: u64,
    level: String,
    message: String,
}

/// A user pick recorded by a viewer (Shift+click on the model): the
/// world-space hit point and face normal. The guided segmentation flow
/// consumes picks via scene-mcp's get_picks tool (same relay pattern as
/// the viewer logs).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pick {
    pub id: u64,
    pub ts_ms: u64,
    /// Model URL the pick was made on.
    pub url: String,
    /// World-space hit point.
    pub point: [f64; 3],
    /// World-space face normal (unit).
    pub normal: [f64; 3],
    /// Name of the hit node, when known.
    #[serde(default)]
    pub node: Option<String>,
    /// Which viewer recorded it.
    #[serde(default)]
    pub origin: Option<String>,
}

/// Bounded buffer of picks with a monotonic id cursor, like LogBuffer.
#[derive(Default)]
struct PickBuffer {
    picks: Vec<Pick>,
    next_id: u64,
}

impl PickBuffer {
    const CAP: usize = 200;

    fn push(&mut self, mut pick: Pick) {
        pick.id = self.next_id + 1; // ids start at 1: poll cursor 0, filter id > cursor
        self.next_id += 1;
        self.next_id += 1;
        self.picks.push(pick);
        if self.picks.len() > Self::CAP {
            let drop = self.picks.len() - Self::CAP;
            self.picks.drain(..drop);
        }
    }

    fn after(&self, cursor: u64) -> Vec<Pick> {
        self.picks.iter().filter(|p| p.id > cursor).cloned().collect()
    }

    fn clear(&mut self) {
        self.picks.clear();
    }
}

/// Guided segmentation session: walls the user has picked and that were
/// inferred from their picks, plus exclusion regions (junk the user
/// marked) and roof planes. Accumulates across clicks. Exclusion boxes
/// are applied automatically to every subsequent wall/roof inference.
#[derive(Default)]
struct GuidedSession {
    /// Model the session applies to (url as the viewer sent it).
    url: Option<String>,
    walls: Vec<GuidedWall>,
    excludes: Vec<GuidedExclude>,
    roofs: Vec<GuidedRoof>,
}

impl GuidedSession {
    /// Exclusion boxes in scene-core's ExBox form.
    fn ex_boxes(&self) -> Vec<scene_core::wallinfer::ExBox> {
        self.excludes
            .iter()
            .map(|e| [e.min, e.max])
            .collect()
    }
}

#[derive(Clone, Debug, Serialize)]
struct GuidedExclude {
    min: [f64; 3],
    max: [f64; 3],
}

#[derive(Clone, Debug, Serialize)]
struct GuidedRoof {
    normal: [f64; 3],
    axis_u: [f64; 3],
    p1: [f64; 3],
    p2: [f64; 3],
    offset: f64,
    t: f64,
    has_thickness: bool,
    k: u32,
    step: f64,
    agreement: f64,
    samples: usize,
    quality: f64,
    extent_u: [f64; 2],
    extent_v: [f64; 2],
}

#[derive(Clone, Debug, Serialize)]
struct GuidedWall {
    normal: [f64; 3],
    point: [f64; 3],
    offset: f64,
    t: f64,
    k: u32,
    step: f64,
    samples: usize,
    quality: f64,
    extent: [f64; 4],
}

impl LogBuffer {
    fn push(&mut self, post: LogPost) -> usize {
        for e in post.entries {
            let entry = Entry {
                id: self.next_id,
                ts_ms: e.ts_ms,
                level: e.level,
                message: e.message,
            };
            self.next_id += 1;
            self.entries.push(entry);
        }
        if self.entries.len() > LOG_BUFFER_CAP {
            let drop = self.entries.len() - LOG_BUFFER_CAP;
            self.entries.drain(..drop);
        }
        self.entries.len()
    }

    fn after(&self, cursor: u64) -> Vec<Entry> {
        self.entries.iter().filter(|e| e.id > cursor).cloned().collect()
    }
}

impl Default for AppState {
    fn default() -> Self {
        let (version, _) = tokio::sync::watch::channel(0);
        let logs: Arc<Mutex<LogBuffer>> = Default::default();
        let picks: Arc<Mutex<PickBuffer>> = Default::default();
        let _ = SHARED_LOGS.set(logs.clone()); // first AppState wins
        let (photo_rev, _) = tokio::sync::watch::channel(0);
        let guided: Arc<Mutex<GuidedSession>> = Default::default();
        let (video_rev, _) = tokio::sync::watch::channel(0);
        let (annotation_rev, _) = tokio::sync::watch::channel(0);
        AppState {
            scene: Default::default(),
            version: Arc::new(version),
            photo_rev: Arc::new(photo_rev),
            video_rev: Arc::new(video_rev),
            annotation_rev: Arc::new(annotation_rev),
            logs,
            picks,
            guided,
            photos: Default::default(),
            videos: Default::default(),
            annotations: Default::default(),
            scan: Default::default(),
            scans: std::sync::Arc::new(std::sync::Mutex::new(load_scans())),
            seeds: Default::default(),
        }
    }
}

impl AppState {
    pub fn new(scene: Scene) -> Self {
        let logs: Arc<Mutex<LogBuffer>> = Default::default();
        let picks: Arc<Mutex<PickBuffer>> = Default::default();
        let _ = SHARED_LOGS.set(logs.clone()); // first AppState wins
        let guided: Arc<Mutex<GuidedSession>> = Default::default();
        let (version_tx, _) = tokio::sync::watch::channel(0);
        let (photo_tx, _) = tokio::sync::watch::channel(0);
        let (video_tx, _) = tokio::sync::watch::channel(0);
        let (annotation_tx, _) = tokio::sync::watch::channel(0);
        AppState {
            scene: Arc::new(RwLock::new(scene)),
            version: Arc::new(version_tx),
            photo_rev: Arc::new(photo_tx),
            video_rev: Arc::new(video_tx),
            annotation_rev: Arc::new(annotation_tx),
            logs,
            picks,
            guided,
            photos: Default::default(),
            videos: Default::default(),
            annotations: Default::default(),
            scan: Default::default(),
            scans: std::sync::Arc::new(std::sync::Mutex::new(load_scans())),
            seeds: Default::default(),
        }
    }
}

/// Static dirs (viewer/, fixtures/). Relative paths assume the process
/// runs from the repo root; fall back to the workspace source tree so
/// `cargo run` works from anywhere.
fn static_dir(name: &str) -> ServeDir {
    ServeDir::new(static_path(name))
}

fn static_path(name: &str) -> std::path::PathBuf {
    let rel = std::path::Path::new(name);
    if rel.is_dir() {
        rel.to_path_buf()
    } else {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../")
            .join(name)
    }
}

/// Project browser: saved scenes (GLBs) under fixtures/ and work/ (the
/// gitignored working dir for large experiment artifacts), as a
/// hierarchical tree of directories with scene leaves. Drives the viewer's
/// Projects menu.
#[derive(serde::Serialize)]
struct ProjectNode {
    name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<ProjectNode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disabled: Option<bool>,
    /// Present when a `recipe.scene` sits in this project's directory:
    /// models here are recipe-owned, rebuildable via POST
    /// /api/projects/render.
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<bool>,
}

/// Tombstoned projects (hidden from the picker, restorable via
/// /api/projects/tombstone). Stored in work/.tombstones.json so it
/// travels with the gitignored workspace.
fn tombstones_path() -> std::path::PathBuf {
    static_path("work").join(".tombstones.json")
}

fn load_tombstones() -> std::collections::HashSet<String> {
    std::fs::read_to_string(tombstones_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

fn save_tombstones(set: &std::collections::HashSet<String>) {
    let path = tombstones_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut list: Vec<String> = set.iter().cloned().collect();
    list.sort();
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = std::fs::write(&path, json);
    }
}

/// `POST /api/geo/terrain` — fetch real-world terrain (DEM + imagery) and
/// attach it as a textured imported node on the live scene. The network
/// fetch happens BEFORE the scene lock so concurrent API calls don't
/// serialize behind slow tile downloads.
#[derive(Deserialize)]
struct GeoTerrainReq {
    /// Center latitude/longitude (WGS84).
    lat: f64,
    lon: f64,
    /// Single-tile mode when omitted; area mode otherwise (100..300000 m).
    span_m: Option<f64>,
    /// Source zoom (single: 0..15 default 13; area: 0..19 default
    /// highest keeping ≤4 tiles/side, capped 18).
    zoom: Option<u32>,
    /// Grid resolution (single default 128, area default 256).
    samples: Option<u32>,
    /// Node name (area mode; default "Terrain <lat>,<lon> <span>").
    name: Option<String>,
    /// Parent node id on the live scene; omit for root.
    parent: Option<u32>,
    /// DEM provider id from the registry (default "terrarium").
    provider: Option<String>,
}

async fn post_geo_terrain(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<GeoTerrainReq>,
) -> Response {
    let provider = req.provider.clone();
    let zoom = req.zoom.unwrap_or(13);
    let samples = req.samples.unwrap_or(if req.span_m.is_some() { 256 } else { 128 });
    // Fetch outside the lock: tile downloads take seconds.
    let fetched = tokio::task::spawn_blocking(move || match req.span_m {
        Some(span) => scene_geo::fetch_terrain_area(
            req.lat,
            req.lon,
            span,
            req.zoom.unwrap_or_else(|| scene_geo::default_area_zoom(req.lat, span)),
            samples,
            provider.as_deref(),
        )
        .map(|p| (p.mesh, p.texture, p.attribution, p.elevation_at_point, p.zoom, Some(p.span_m), p.tiles)),
        None => scene_geo::fetch_terrain(req.lat, req.lon, zoom, samples, provider.as_deref())
            .map(|p| {
                (
                    p.mesh,
                    p.texture,
                    p.attribution,
                    p.elevation_at_point,
                    p.zoom,
                    None,
                    (p.tile_x, p.tile_y, p.tile_x, p.tile_y),
                )
            }),
    })
    .await;
    let (mesh, texture, attribution, elevation, zoom, span, tiles) = match fetched {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return bad_request(e),
        Err(e) => return bad_request(format!("terrain fetch panicked: {e}")),
    };

    let name = req.name.unwrap_or_else(|| match span {
        Some(s) if s >= 1000.0 => {
            format!("Terrain {:.4},{:.4} {:.0}km", req.lat, req.lon, s / 1000.0)
        }
        Some(s) => format!("Terrain {:.4},{:.4} {:.0}m", req.lat, req.lon, s),
        None => format!("Terrain {:.4},{:.4} z{}", req.lat, req.lon, zoom),
    });
    let size_m = span.unwrap_or_else(|| scene_geo::tile_size_meters(req.lat, zoom));
    let (verts, tris) = (mesh.vertex_count(), mesh.triangle_count());
    let (x0, y0, x1, y1) = tiles;

    let result = {
        let mut scene = state.scene.write().expect("scene lock");
        let id = scene.add_primitive(
            &name,
            scene_core::Primitive::Imported { mesh, texture: Some(texture) },
            req.parent,
            Some(scene_core::Transform::at(glam::Vec3::ZERO)),
        );
        let part_id = if req.span_m.is_some() {
            let range = if (x0, y0) == (x1, y1) {
                format!("x{x0} y{y0}")
            } else {
                format!("x{x0}-{x1} y{y0}-{y1}")
            };
            format!("terrain-area-z{}-{}", zoom, range.replace(' ', ""))
        } else {
            format!("terrain-z{}-x{}-y{}", zoom, x0, y0)
        };
        let id = id.and_then(|id| {
            scene
                .set_part_info(
                    id,
                    Some(scene_core::PartInfo {
                        part_id,
                        notes: Some(attribution.clone()),
                        ..Default::default()
                    }),
                )
                .map(|_| id)
        });
        id
    };
    match result {
        Ok(id) => {
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            axum::Json(serde_json::json!({
                "ok": true,
                "node_id": id,
                "name": name,
                "size_m": (size_m * 10.0).round() / 10.0,
                "zoom": zoom,
                "dem_zoom": zoom.min(15),
                "samples": samples,
                "elevation_at_point": elevation,
                "attribution": attribution,
                "provider": req.provider.as_deref().unwrap_or("terrarium"),
                "verts": verts,
                "tris": tris,
                "version": *state.version.borrow(),
            }))
            .into_response()
        }
        Err(e) => bad_request(e),
    }
}

/// `POST /api/projects/geo/terrain` — import a demo AOI into a
/// recipe-backed project (acceptance 7.1). The AOI is fetched first
/// (validating params and yielding the real attribution), then written
/// into the project's `recipe.scene` as a terrain surface — the recipe
/// is the state, so importing an AOI edits the recipe — and the sibling
/// `.glb` is re-rendered through the same library. Running the recipe
/// standalone afterwards reproduces the identical artifact.
#[derive(Deserialize)]
struct ProjectGeoTerrainReq {
    /// Recipe url path, e.g. "/work/shed/recipe.scene".
    url: String,
    lat: f64,
    lon: f64,
    /// "tile" (single) or "area" (square span; default).
    mode: Option<String>,
    span_m: Option<f64>,
    zoom: Option<u32>,
    samples: Option<u32>,
    provider: Option<String>,
    /// Surface id in the recipe (default "terrain"); an existing surface
    /// with this id is replaced.
    surface_id: Option<String>,
}

async fn post_project_geo_terrain(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<ProjectGeoTerrainReq>,
) -> Response {
    if !req.url.starts_with("/work/") || !req.url.ends_with(".scene") {
        return bad_request(format!("not a project recipe path: {}", req.url));
    }
    let mode = req.mode.clone().unwrap_or_else(|| "area".into());
    if mode != "tile" && mode != "area" {
        return bad_request(format!("unknown mode {mode:?} (tile | area)"));
    }
    let provider = req.provider.clone();
    // Fetch BEFORE any lock: validates the AOI and yields the real
    // attribution string to bake into the recipe.
    let fetched = {
        let provider = provider.clone();
        let mode = mode.clone();
        tokio::task::spawn_blocking(move || {
            let zoom = req.zoom;
            let samples = req.samples;
            match mode.as_str() {
                "tile" => {
                    let zoom = zoom.unwrap_or(13);
                    let samples = samples.unwrap_or(128);
                    scene_geo::fetch_terrain(req.lat, req.lon, zoom, samples, provider.as_deref())
                        .map(|p| (p.attribution, p.zoom))
                }
                _ => {
                    let span = req.span_m.unwrap_or(200.0);
                    let zoom = zoom
                        .unwrap_or_else(|| scene_geo::default_area_zoom(req.lat, span));
                    let samples = samples.unwrap_or(256);
                    scene_geo::fetch_terrain_area(
                        req.lat,
                        req.lon,
                        span,
                        zoom,
                        samples,
                        provider.as_deref(),
                    )
                    .map(|p| (p.attribution, p.zoom))
                }
            }
        })
        .await
    };
    let (attribution, fetched_zoom) = match fetched {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return bad_request(e),
        Err(e) => return bad_request(format!("terrain fetch panicked: {e}")),
    };

    let path = static_path(req.url.trim_start_matches('/'));
    let result = {
        let _guard = PROJECT_WRITE.lock().expect("project write lock");
        tokio::task::block_in_place(|| {
            import_aoi_into_recipe(
                &path,
                &req,
                &mode,
                &attribution,
                fetched_zoom,
            )
        })
    };
    match result {
        Ok(report) => {
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            axum::Json(serde_json::json!({
                "ok": true,
                "surface_id": report.surface_id,
                "attribution": attribution,
                "out": report.out.display().to_string(),
                "nodes": report.nodes,
                "bytes": report.bytes,
                "warnings": report.warnings,
                "version": version,
            }))
            .into_response()
        }
        Err(e) => bad_request(e),
    }
}

struct AoiOutcome {
    surface_id: String,
    out: std::path::PathBuf,
    nodes: usize,
    bytes: usize,
    warnings: Vec<String>,
}

fn import_aoi_into_recipe(
    recipe_path: &std::path::Path,
    req: &ProjectGeoTerrainReq,
    mode: &str,
    attribution: &str,
    _fetched_zoom: u32,
) -> anyhow::Result<AoiOutcome> {
    // Parse the existing recipe (or start from a v1 skeleton), keeping
    // the raw body so authored `="…"` references survive the write-back.
    let src = std::fs::read_to_string(recipe_path).unwrap_or_default();
    let mut doc = if src.trim().is_empty() {
        scene_recipe::parse::RecipeDoc {
            recipe: scene_recipe::model::Recipe::new(vec![]),
            raw: serde_json::json!({ "version": 1, "surfaces": [] }),
        }
    } else {
        scene_recipe::parse::parse_doc(&src)?
    };

    let surface_id = req.surface_id.clone().unwrap_or_else(|| "terrain".into());
    let mut params = serde_json::Map::new();
    params.insert("mode".into(), serde_json::json!(mode));
    params.insert("lat".into(), serde_json::json!(req.lat));
    params.insert("lon".into(), serde_json::json!(req.lon));
    if let Some(span) = req.span_m {
        params.insert("span_m".into(), serde_json::json!(span));
    }
    if let Some(zoom) = req.zoom {
        params.insert("zoom".into(), serde_json::json!(zoom));
    }
    if let Some(samples) = req.samples {
        params.insert("samples".into(), serde_json::json!(samples));
    }
    if let Some(provider) = &req.provider {
        params.insert("provider".into(), serde_json::json!(provider));
    }
    let surface = scene_recipe::model::Surface {
        id: surface_id.clone(),
        kind: scene_recipe::model::SurfaceKind::Terrain,
        params,
        derive: Default::default(),
        attribution: Some(attribution.into()),
        structures: vec![],
        surface_refs: vec![],
    };
    // Replace an existing surface with the same id, else append — in the
    // typed model (for validation/render) and in the raw body (for the
    // canonical write-back, keeping other surfaces' `="…"` refs).
    let raw_surface = serde_json::to_value(&surface)?;
    match doc.recipe.surfaces.iter_mut().find(|s| s.id == surface_id) {
        Some(existing) => {
            *existing = surface;
            if let Some(arr) = doc.raw.get_mut("surfaces").and_then(|v| v.as_array_mut()) {
                if let Some(slot) = arr.iter_mut().find(|s| s.get("id").and_then(|v| v.as_str()) == Some(surface_id.as_str())) {
                    *slot = raw_surface;
                }
            }
        }
        None => {
            doc.recipe.surfaces.push(surface);
            if let Some(arr) = doc.raw.get_mut("surfaces").and_then(|v| v.as_array_mut()) {
                arr.push(raw_surface);
            }
        }
    }

    // Validate, then write the recipe back canonically under the shebang
    // (comments don't survive — the canonical form is the diff-friendly
    // form; node references do).
    let errors = scene_recipe::check::validate(&doc.recipe);
    if !errors.is_empty() {
        return Err(anyhow::anyhow!(
            "recipe validation failed:\n{}",
            errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n")
        ));
    }
    write_recipe_doc(recipe_path, &doc)?;

    // Re-render through the same library and rewrite the sibling glb.
    let mut scene = scene_core::Scene::new();
    let report = scene_recipe::render::render(&doc.recipe, &mut scene)?;
    let bytes = scene_gltf::export_glb_bytes(&scene)?;
    let out = recipe_path.with_extension("glb");
    let tmp = out.with_extension("glb.tmp");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &out)?;
    Ok(AoiOutcome {
        surface_id,
        out,
        nodes: report.nodes,
        bytes: bytes.len(),
        warnings: report.warnings,
    })
}

/// `POST /api/projects/envelope` — set (or clear) a recipe-backed
/// project's build envelope from a voxels-view selection. The selection
/// is snapped to the voxel grid server-side (min floors, max ceils), so
/// the built-in `envelope_*` parameters are grid-aligned no matter which
/// client sent it. The recipe is edited in place and the sibling `.glb`
/// re-rendered through the same library — the recipe is the state.
#[derive(Deserialize)]
struct ProjectEnvelopeReq {
    /// Recipe url path, e.g. "/work/shed/recipe.scene".
    url: String,
    /// The envelope to set; null clears it.
    envelope: Option<EnvelopeReq>,
}

#[derive(Deserialize)]
struct EnvelopeReq {
    /// Voxel edge length in metres (100/150 mm are the intended sizes).
    voxel: f64,
    /// Selection minimum corner, world metres.
    min: [f64; 3],
    /// Selection maximum corner, world metres.
    max: [f64; 3],
}

/// `GET /api/projects/envelope?url=…` — the recipe's current envelope
/// (null when unset), for the viewer to draw the ghost box.
async fn get_project_envelope(
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(url) = q.get("url") else {
        return bad_request("missing url");
    };
    if !url.starts_with("/work/") || !url.ends_with(".scene") {
        return bad_request(format!("not a project recipe path: {url}"));
    }
    let path = static_path(url.trim_start_matches('/'));
    match std::fs::read_to_string(&path) {
        Ok(src) => match scene_recipe::parse::parse_str(&src) {
            Ok(recipe) => cors_json(serde_json::json!({ "envelope": recipe.envelope })),
            Err(e) => bad_request(e),
        },
        Err(_) => cors_json(serde_json::json!({ "envelope": None::<serde_json::Value> })),
    }
}

async fn post_project_envelope(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<ProjectEnvelopeReq>,
) -> Response {
    if !req.url.starts_with("/work/") || !req.url.ends_with(".scene") {
        return bad_request(format!("not a project recipe path: {}", req.url));
    }
    let path = static_path(req.url.trim_start_matches('/'));
    let result = {
        let _guard = PROJECT_WRITE.lock().expect("project write lock");
        tokio::task::block_in_place(|| set_recipe_envelope(&path, req.envelope.as_ref()))
    };
    match result {
        Ok(outcome) => {
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            axum::Json(serde_json::json!({
                "ok": true,
                "envelope": outcome.envelope,
                "out": outcome.out.display().to_string(),
                "nodes": outcome.nodes,
                "bytes": outcome.bytes,
                "warnings": outcome.warnings,
                "version": version,
            }))
            .into_response()
        }
        Err(e) => bad_request(e),
    }
}

#[derive(Debug)]
struct EnvelopeOutcome {
    envelope: Option<scene_recipe::model::Envelope>,
    out: std::path::PathBuf,
    nodes: usize,
    bytes: usize,
    warnings: Vec<String>,
}

/// Apply an envelope change to the recipe on disk, then re-render the
/// sibling glb (single code path with the plain project render).
fn set_recipe_envelope(
    recipe_path: &std::path::Path,
    envelope: Option<&EnvelopeReq>,
) -> anyhow::Result<EnvelopeOutcome> {
    let src = std::fs::read_to_string(recipe_path).unwrap_or_default();
    let mut doc = if src.trim().is_empty() {
        scene_recipe::parse::RecipeDoc {
            recipe: scene_recipe::model::Recipe::new(vec![]),
            raw: serde_json::json!({ "version": 1, "surfaces": [] }),
        }
    } else {
        scene_recipe::parse::parse_doc(&src)?
    };
    let snapped = envelope.map(|e| {
        let v = e.voxel.max(1e-3);
        let snap_min = |x: f64| (x / v).floor() * v;
        let snap_max = |x: f64| (x / v).ceil() * v;
        scene_recipe::model::Envelope {
            voxel: v as f32,
            min: [
                snap_min(e.min[0]) as f32,
                snap_min(e.min[1]) as f32,
                snap_min(e.min[2]) as f32,
            ],
            max: [
                snap_max(e.max[0]) as f32,
                snap_max(e.max[1]) as f32,
                snap_max(e.max[2]) as f32,
            ],
        }
    });
    doc.recipe.envelope = snapped.clone();
    // Keep the raw body in sync so the canonical write-back (which
    // normalizes the params table from the typed model but otherwise
    // preserves authored references) carries the new envelope.
    if let Some(map) = doc.raw.as_object_mut() {
        match &snapped {
            Some(env) => {
                map.insert("envelope".to_string(), serde_json::to_value(env)?);
            }
            None => {
                map.remove("envelope");
            }
        }
    }

    let errors = scene_recipe::check::validate(&doc.recipe);
    if !errors.is_empty() {
        return Err(anyhow::anyhow!(
            "recipe validation failed:\n{}",
            errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n")
        ));
    }
    write_recipe_doc(recipe_path, &doc)?;

    // Re-render through the same library and rewrite the sibling glb.
    let report = render_recipe_to_file(recipe_path)?;
    Ok(EnvelopeOutcome {
        envelope: snapped,
        out: report.out,
        nodes: report.nodes,
        bytes: report.bytes,
        warnings: report.warnings,
    })
}

/// `GET /api/projects/params?url=…` — a project recipe's parameters as a
/// UI would consume them: resolved values plus the authored metadata
/// (slider bounds, chooser options) and derived expressions.
async fn get_project_params(
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(url) = q.get("url") else {
        return bad_request("missing url");
    };
    if !url.starts_with("/work/") || !url.ends_with(".scene") {
        return bad_request(format!("not a project recipe path: {url}"));
    }
    let path = static_path(url.trim_start_matches('/'));
    match std::fs::read_to_string(&path) {
        Ok(src) => match scene_recipe::parse::parse_str(&src) {
            Ok(recipe) => match scene_recipe::describe(&recipe.params) {
                Ok(infos) => cors_json(serde_json::json!({ "params": infos })),
                Err(e) => bad_request(e),
            },
            Err(e) => bad_request(e),
        },
        Err(e) => bad_request(format!("cannot read recipe: {e}")),
    }
}

/// `POST /api/projects/params` — set one parameter's value. The recipe is
/// the source of truth: the entry is updated in place (metadata like
/// bounds and options is preserved), the recipe rewritten canonically,
/// and the sibling glb re-rendered. Derived entries (`="…"`) are
/// read-only; values are checked against the entry's own constraints.
#[derive(Deserialize)]
struct ProjectParamReq {
    /// Recipe url path, e.g. "/work/shed/recipe.scene".
    url: String,
    /// Parameter name (top-level params table).
    name: String,
    /// New value: number, string, or boolean.
    value: serde_json::Value,
}

async fn post_project_params(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<ProjectParamReq>,
) -> Response {
    if !req.url.starts_with("/work/") || !req.url.ends_with(".scene") {
        return bad_request(format!("not a project recipe path: {}", req.url));
    }
    let path = static_path(req.url.trim_start_matches('/'));
    let result = {
        let _guard = PROJECT_WRITE.lock().expect("project write lock");
        tokio::task::block_in_place(|| set_recipe_param(&path, &req.name, &req.value))
    };
    match result {
        Ok(outcome) => {
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            axum::Json(serde_json::json!({
                "ok": true,
                "name": outcome.name,
                "value": outcome.value,
                "out": outcome.out.display().to_string(),
                "nodes": outcome.nodes,
                "bytes": outcome.bytes,
                "warnings": outcome.warnings,
                "version": version,
            }))
            .into_response()
        }
        Err(e) => bad_request(e),
    }
}

#[derive(Debug)]
struct ParamOutcome {
    name: String,
    value: serde_json::Value,
    out: std::path::PathBuf,
    nodes: usize,
    bytes: usize,
    warnings: Vec<String>,
}

/// Apply one parameter change to the recipe on disk, then re-render the
/// sibling glb. Mirrors `set_recipe_envelope`.
fn set_recipe_param(
    recipe_path: &std::path::Path,
    name: &str,
    value: &serde_json::Value,
) -> anyhow::Result<ParamOutcome> {
    let src = std::fs::read_to_string(recipe_path).unwrap_or_default();
    let mut doc = if src.trim().is_empty() {
        scene_recipe::parse::RecipeDoc {
            recipe: scene_recipe::model::Recipe::new(vec![]),
            raw: serde_json::json!({ "version": 1, "surfaces": [] }),
        }
    } else {
        scene_recipe::parse::parse_doc(&src)?
    };
    let Some(entry) = doc.recipe.params.get_mut(name) else {
        return Err(anyhow::anyhow!("no parameter named '{name}'"));
    };
    // Extract constraints from the entry (metadata object or bare value).
    let (current, meta) = match &*entry {
        serde_json::Value::Object(m) => (m.get("value").cloned().unwrap_or_default(), Some(m.clone())),
        other => (other.clone(), None),
    };
    // Derived entries are read-only: the expression is the truth.
    if let serde_json::Value::String(s) = &current {
        if s.starts_with('=') && s.len() > 1 {
            return Err(anyhow::anyhow!(
                "'{name}' is derived ({}); edit its expression in the recipe, not the value",
                s
            ));
        }
    }
    if !value.is_number() && !value.is_string() && !value.is_boolean() {
        return Err(anyhow::anyhow!("parameter values must be scalars"));
    }
    // Keep the value's type stable: a number parameter doesn't become a
    // string by accident.
    let same_type = (current.is_number() && value.is_number())
        || (current.is_string() && value.is_string())
        || (current.is_boolean() && value.is_boolean());
    if !same_type {
        return Err(anyhow::anyhow!(
            "'{name}' is a {} parameter; got {}",
            type_name_of(&current),
            type_name_of(value)
        ));
    }
    if let Some(nv) = value.as_f64() {
        if let (Some(min), Some(max)) = (
            meta.as_ref().and_then(|m| m.get("min")).and_then(|v| v.as_f64()),
            meta.as_ref().and_then(|m| m.get("max")).and_then(|v| v.as_f64()),
        ) {
            if nv < min || nv > max {
                return Err(anyhow::anyhow!(
                    "'{name}' must be between {min} and {max}; got {nv}"
                ));
            }
        }
    }
    if let Some(opts) = meta.as_ref().and_then(|m| m.get("options")).and_then(|v| v.as_array()) {
        let member = opts
            .iter()
            .any(|o| scalar_eq(o, value));
        if !member {
            return Err(anyhow::anyhow!(
                "'{name}' must be one of {}; got {}",
                serde_json::to_string(opts)?,
                value
            ));
        }
    }
    // Write the new value: into the metadata object if present, else
    // replace the bare entry.
    match entry {
        serde_json::Value::Object(m) => {
            m.insert("value".to_string(), value.clone());
        }
        slot => {
            *slot = value.clone();
        }
    }
    let new_value = value.clone();

    let errors = scene_recipe::check::validate(&doc.recipe);
    if !errors.is_empty() {
        return Err(anyhow::anyhow!(
            "recipe validation failed:\n{}",
            errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n")
        ));
    }
    write_recipe_doc(recipe_path, &doc)?;

    // Re-render through the same library and rewrite the sibling glb.
    let report = render_recipe_to_file(recipe_path)?;
    Ok(ParamOutcome {
        name: name.to_string(),
        value: new_value,
        out: report.out,
        nodes: report.nodes,
        bytes: report.bytes,
        warnings: report.warnings,
    })
}

/// Write a recipe document back canonically under the shebang (atomic
/// rename). The canonical form preserves authored `="…"` references;
/// only the params table is normalized from the typed model.
fn write_recipe_doc(
    recipe_path: &std::path::Path,
    doc: &scene_recipe::parse::RecipeDoc,
) -> anyhow::Result<()> {
    let text = scene_recipe::parse::canonical_doc(doc)?;
    let tmp_recipe = recipe_path.with_extension("scene.tmp");
    std::fs::write(&tmp_recipe, &text)?;
    std::fs::rename(&tmp_recipe, recipe_path)?;
    Ok(())
}

fn type_name_of(v: &serde_json::Value) -> &'static str {
    if v.is_number() {
        "number"
    } else if v.is_string() {
        "string"
    } else if v.is_boolean() {
        "boolean"
    } else {
        "other"
    }
}

/// Scalar equality that ignores number representation (2 vs 2.0).
fn scalar_eq(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
        return x == y;
    }
    a == b
}

/// `GET /api/geo/providers` — the tile provider registry.
async fn get_geo_providers() -> Response {
    cors_json(serde_json::json!({ "providers": scene_geo::providers() }))
}

/// `GET /api/geo/attribution` — attribution strings that must ride any
/// geo asset, per provider and combined for the defaults a fetch uses.
async fn get_geo_attribution() -> Response {
    let mut per = serde_json::Map::new();
    for p in scene_geo::providers() {
        per.insert(p.id.into(), serde_json::json!(p.attribution));
    }
    let dem = scene_geo::default_provider("dem").map(|p| p.attribution).unwrap_or("?");
    let img = scene_geo::default_provider("imagery").map(|p| p.attribution).unwrap_or("?");
    cors_json(serde_json::json!({
        "providers": per,
        "combined": format!("Terrain: {dem} | Imagery: {img}"),
    }))
}

/// Rebuild a recipe-backed project: parse → validate → render the
/// `work/<project>/recipe.scene` on disk and atomically rewrite its
/// sibling `.glb`. Same scene-recipe library the runfile bin uses — one
/// parser, one renderer, no subprocess.
#[derive(Deserialize)]
struct RenderReq {
    /// Recipe url path, e.g. "/work/shed/recipe.scene".
    url: String,
}

async fn render_project(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<RenderReq>,
) -> Response {
    if !req.url.starts_with("/work/") {
        return bad_request(format!("not a project recipe path: {}", req.url));
    }
    if !req.url.ends_with(".scene") {
        return bad_request(format!("expected a .scene recipe file: {}", req.url));
    }
    let path = static_path(req.url.trim_start_matches('/'));
    let result = {
        let _guard = PROJECT_WRITE.lock().expect("project write lock");
        tokio::task::block_in_place(|| render_recipe_to_file(&path))
    };
    match result {
        Ok(report) => {
            // Version bump: the artifact changed, SSE reloads clients.
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            axum::Json(serde_json::json!({
                "ok": true,
                "out": report.out.display().to_string(),
                "surfaces": report.surfaces,
                "nodes": report.nodes,
                "boundaries": report.boundaries,
                "joins": report.joins,
                "bytes": report.bytes,
                "warnings": report.warnings,
                "version": version,
            }))
            .into_response()
        }
        Err(e) => bad_request(e),
    }
}

/// What render_recipe_to_file reports back.
struct RenderOutcome {
    out: std::path::PathBuf,
    surfaces: usize,
    nodes: usize,
    boundaries: usize,
    joins: usize,
    bytes: usize,
    warnings: Vec<String>,
}

fn render_recipe_to_file(recipe_path: &std::path::Path) -> anyhow::Result<RenderOutcome> {
    let src = std::fs::read_to_string(recipe_path)?;
    let recipe = scene_recipe::parse::parse_str(&src)?;
    let errors = scene_recipe::check::validate(&recipe);
    if !errors.is_empty() {
        return Err(anyhow::anyhow!(
            "recipe validation failed:\n{}",
            errors
                .iter()
                .map(|e| format!("  - {e}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    // Reconciliation: when the sibling artifact exists, adopt it as the
    // base, clear the recipe-owned scope, and render into what remains —
    // hand-built content (imports, fences, anything not recipe-owned)
    // survives. A file without the ownership marker has no owned scope
    // yet: its whole content is preserved on the first render.
    let out = recipe_path.with_extension("glb");
    let mut scene = scene_core::Scene::new();
    if out.exists() {
        let bytes = std::fs::read(&out)
            .map_err(|e| anyhow::anyhow!("reading existing artifact {}: {e}", out.display()))?;
        let mut old = scene_gltf::import_glb_bytes(&bytes)
            .map_err(|e| anyhow::anyhow!("parsing existing artifact {}: {e}", out.display()))?;
        // The marker holds stable ids (`extras.scene_id`, which survive
        // export/import), not arena slots — arena ids shift with DFS
        // reindexing and free-list reuse.
        let owned: std::collections::HashSet<u32> = old.recipe_owned.iter().copied().collect();
        let doomed: Vec<u32> = old
            .arena
            .root()
            .children
            .iter()
            .copied()
            .filter(|id| {
                old.arena
                    .get(*id)
                    .and_then(|n| n.scene_id)
                    .is_some_and(|sid| owned.contains(&sid))
            })
            .collect();
        for id in doomed {
            let _ = old.delete(id); // gone by hand? fine, the slot frees
        }
        // A recipe declaring a boundary surface owns the boundary data:
        // start clean so re-renders don't accumulate duplicates.
        if recipe
            .surfaces
            .iter()
            .any(|s| s.kind == scene_recipe::model::SurfaceKind::Boundary)
        {
            old.boundaries.clear();
        }
        scene = old;
    }
    let prior_roots: std::collections::HashSet<u32> =
        scene.arena.root().children.iter().copied().collect();
    let report = scene_recipe::render::render(&recipe, &mut scene)?;
    scene.recipe_owned = scene
        .arena
        .root()
        .children
        .iter()
        .copied()
        .filter(|id| !prior_roots.contains(id))
        // Record the stable id exactly as it will be exported
        // (`extras.scene_id` = scene_id when set, else the arena slot).
        .map(|id| {
            scene
                .arena
                .get(id)
                .and_then(|n| n.scene_id)
                .unwrap_or(id)
        })
        .collect();
    let bytes = scene_gltf::export_glb_bytes(&scene)?;
    // Atomic rename so a crash never leaves a half-written artifact.
    let tmp = out.with_extension("glb.tmp");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &out)?;
    Ok(RenderOutcome {
        out,
        surfaces: report.surfaces,
        nodes: report.nodes,
        boundaries: report.boundaries,
        joins: report.joins,
        bytes: bytes.len(),
        warnings: report.warnings,
    })
}

async fn projects() -> impl axum::response::IntoResponse {
    use axum::Json;
    let tombstones = load_tombstones();
    let mut tree = ProjectNode { name: "projects".into(), children: Vec::new(), url: None, disabled: None, recipe: None };
    // fixtures/ intentionally excluded from the browser (dev-only samples).
    for root_name in ["work"] {
        let root = static_path(root_name);
        let mut node = ProjectNode { name: root_name.into(), children: Vec::new(), url: None, disabled: None, recipe: None };
        // Collect (relative dir, name) for every .glb, then build the tree.
        let mut scenes: Vec<(String, String)> = Vec::new();
        // Directories holding a recipe.scene (project dirs with the glb).
        let mut recipe_dirs: std::collections::HashSet<String> = Default::default();
        let mut stack = vec![(root, String::new())];
        while let Some((dir, rel)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    let rel_child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
                    stack.push((path, rel_child));
                } else if name.to_ascii_lowercase().ends_with(".glb") {
                    scenes.push((rel.clone(), name));
                } else if name.ends_with(".scene") {
                    // A recipe.scene marks the directory recipe-backed.
                    recipe_dirs.insert(rel.clone());
                }
                // other files (e.g. .tombstones.json) are ignored
            }
        }
        scenes.sort();
        for (dir, name) in scenes {
            let url = if dir.is_empty() {
                format!("/{root_name}/{name}")
            } else {
                format!("/{root_name}/{dir}/{name}")
            };
            let disabled = tombstones.contains(&url);
            let mut cur = &mut node;
            if !dir.is_empty() {
                for part in dir.split('/') {
                    let idx = cur.children.iter().position(|c| c.name == part);
                    let idx = match idx {
                        Some(i) => i,
                        None => {
                            cur.children.push(ProjectNode {
                                name: part.to_string(),
                                children: Vec::new(),
                                url: None,
                                disabled: None,
                                recipe: None,
                            });
                            cur.children.len() - 1
                        }
                    };
                    cur = &mut cur.children[idx];
                }
            }
            cur.children.push(ProjectNode {
                name: name.clone(),
                children: Vec::new(),
                url: Some(url),
                disabled: if disabled { Some(true) } else { None },
                recipe: recipe_dirs.contains(&dir).then_some(true),
            });
        }
        tree.children.push(node);
    }
    Json(tree)
}

#[derive(Deserialize)]
struct TombstoneReq {
    /// Project url path as listed by /api/projects (e.g. "/work/x.glb").
    url: String,
    disabled: bool,
}

/// Tombstone or restore a project. Used by the viewer's edit toggle and
/// by the agent to re-enable projects.
async fn set_tombstone(
    State(_state): State<AppState>,
    axum::Json(req): axum::Json<TombstoneReq>,
) -> Response {
    if !req.url.starts_with("/work/") && !req.url.starts_with("/fixtures/") {
        return bad_request(format!("not a project path: {}", req.url));
    }
    let mut set = load_tombstones();
    if req.disabled {
        set.insert(req.url.clone());
    } else {
        set.remove(&req.url);
    }
    save_tombstones(&set);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::temporary("/viewer2/") }))
        .route("/health", get(health))
        .route("/favicon.ico", get(favicon))
        .route("/api/tree", get(tree))
        .route("/api/projects", get(projects))
        .route("/api/projects/render", post(render_project))
        .route("/api/projects/tombstone", post(set_tombstone))
        .route("/api/save-glb", post(save_glb))
        .route("/api/bom", get(bom))
        .route("/api/scene.glb", get(scene_glb))
        .route("/api/scene", put(put_scene).post(put_scene))
        .route("/api/transform", post(post_transform))
        .route(
            "/api/boundaries",
            get(get_boundaries).put(put_boundaries),
        )
        .route("/api/fence", post(post_fence))
        .route(
            "/api/geo/terrain",
            post(post_geo_terrain),
        )
        .route(
            "/api/projects/geo/terrain",
            post(post_project_geo_terrain),
        )
        .route(
            "/api/projects/envelope",
            get(get_project_envelope).post(post_project_envelope),
        )
        .route(
            "/api/projects/params",
            get(get_project_params).post(post_project_params),
        )
        .route("/api/geo/providers", get(get_geo_providers))
        .route("/api/geo/attribution", get(get_geo_attribution))
        .route("/api/events", get(events))
        .route("/api/log", get(get_logs).post(post_logs))
        .route("/api/picks", get(get_picks).post(post_pick).delete(clear_picks))
        .route("/api/guided", get(get_guided).delete(clear_guided))
        .route("/api/guided/wall", post(guided_wall))
        .route("/api/guided/roof", post(guided_roof))
        .route("/api/guided/exclude", post(guided_exclude))
        .route(
            "/api/annotations",
            get(list_annotations).post(put_annotations).delete(clear_annotations),
        )
        .route(
            "/api/scan",
            get(scan_status).post(scan_start).delete(scan_stop),
        )
        .route(
            "/api/scan/stop",
            get(scan_stop_status),
        )
        .route(
            "/api/scans",
            get(list_scans).delete(clear_scans),
        )
        .route(
            "/api/scans/{id}",
            get(get_scan).delete(delete_scan),
        )
        .route(
            "/api/scans/{id}/show",
            post(show_scan),
        )
        .route("/api/entities", get(entity_tree))
        .route("/api/visibility", post(set_visibility))
        .route(
            "/api/seeds",
            get(list_seeds).post(post_seed).delete(clear_seeds),
        )
        .route(
            "/api/seeds/{id}",
            delete(delete_seed).options(cors_ok),
        )
        .route(
            "/api/photos",
            get(list_photos).post(post_photo).delete(clear_photos),
        )
        .route(
            "/api/photos/{id}",
            get(get_photo).delete(delete_photo).options(cors_ok),
        )
        .route(
            "/api/photos/{id}/camera",
            put(set_photo_camera).delete(clear_photo_camera).options(cors_ok),
        )
        .route(
            "/api/videos",
            get(list_videos).post(post_video).delete(clear_videos),
        )
        .route(
            "/api/videos/{id}",
            get(get_video).delete(delete_video).options(cors_ok),
        )
        .route("/api/log", options(cors_ok))
        .route("/api/photos", options(cors_ok))
        .route("/api/videos", options(cors_ok))
        .route("/api/scene", options(cors_ok))

        .nest_service("/tools", static_dir("tools"))
        .nest_service("/viewer2", static_dir("viewer2/dist"))
        // Bevy wasm viewer spike (task 0492): staged bundle, see
        // tools/build-bevy-viewer.sh. Gitignored (28 MB wasm).
        .nest_service("/bevy-viewer", static_dir("web/bevy-viewer"))
        .nest_service("/fixtures", static_dir("fixtures"))
        .nest_service("/work", static_dir("work"))
        .layer(middleware::from_fn(bevy_viewer_no_cache))
        .layer(middleware::from_fn(cors))
        .with_state(state)
}

// --- handlers ------------------------------------------------------------

async fn health() -> &'static str {
    "ok"
}

/// Site favicon (embedded at build time from assets/favicon.ico).
async fn favicon() -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/x-icon"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        include_bytes!("../../../assets/favicon.ico").as_slice(),
    )
        .into_response()
}

async fn tree(State(state): State<AppState>) -> Response {
    let scene = state.scene.read().expect("scene lock");
    match scene.get_tree(None, None) {
        Ok(tree) => axum::Json(tree).into_response(),
        Err(e) => internal(e),
    }
}

async fn bom(State(state): State<AppState>) -> Response {
    let scene = state.scene.read().expect("scene lock");
    match scene.bill_of_materials(None) {
        Ok(bom) => axum::Json(bom).into_response(),
        Err(e) => internal(e),
    }
}

async fn scene_glb(State(state): State<AppState>) -> Response {
    let bytes = {
        let scene = state.scene.read().expect("scene lock");
        match scene_gltf::export_glb_bytes(&scene) {
            Ok(bytes) => bytes,
            Err(e) => return internal(e),
        }
    };
    tracing::debug!(bytes = bytes.len(), "scene.glb served");
    (
        [
            (header::CONTENT_TYPE, "model/gltf-binary"),
            (header::CONTENT_DISPOSITION, "inline; filename=\"scene.glb\""),
        ],
        bytes,
    )
        .into_response()
}

/// Replace the scene. Body: `application/json` (a serialised `Scene`) or
/// `application/octet-stream` (GLB bytes).
async fn put_scene(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 256 * 1024 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let (scene, source) = if body_is_json(&body) {
        match serde_json::from_slice::<Scene>(&body) {
            Ok(scene) => (scene, "json"),
            Err(e) => return bad_request(e),
        }
    } else {
        match scene_gltf::import_glb_bytes(&body) {
            Ok(scene) => (scene, "glb"),
            Err(e) => return bad_request(e),
        }
    };
    *state.scene.write().expect("scene lock") = scene;
    let version = *state.version.borrow() + 1;
    let _ = state.version.send(version);
    tracing::debug!(version, bytes = body.len(), source, "scene replaced");
    StatusCode::NO_CONTENT.into_response()
}

/// Request body for `POST /api/transform`: a transform edit from a
/// viewer, addressed by the project file (url) and the target node's
/// stable `extras.scene_id`.
#[derive(Deserialize)]
struct TransformReq {
    /// Project url as listed by /api/projects (e.g. "/work/x.glb").
    url: String,
    /// Node identity from the GLB node `extras.scene_id`.
    scene_id: u32,
    /// New TRS for the node (metres, Y-up).
    transform: scene_core::Transform,
}

/// Error from `apply_transform_to_file`. `not_found: true` means the
/// scene_id doesn't exist in that file (HTTP 404); anything else is a
/// file, parse or scale-guard failure (HTTP 400).
#[derive(Debug)]
struct TransformError {
    not_found: bool,
    source: anyhow::Error,
}

impl std::fmt::Display for TransformError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.source)
    }
}

/// Serialize one project-file transform edit: load/import → apply →
/// export back to the same path. Sync and file-local so tests can call
/// it directly; the handler serializes accesses via `PROJECT_WRITE`
/// and bumps the version (SSE `changed`) on success.
fn apply_transform_to_file(
    path: &std::path::Path,
    scene_id: u32,
    transform: &scene_core::Transform,
) -> Result<String, TransformError> {
    let fail = |source: anyhow::Error| TransformError { not_found: false, source };
    let io = |e: std::io::Error| fail(e.into());
    let sc = |e: scene_core::SceneError| fail(e.into());
    let bytes = std::fs::read(path).map_err(io)?;
    let mut scene = scene_gltf::import_glb_bytes(&bytes).map_err(fail)?;
    let id = scene
        .find_by_scene_id(scene_id)
        .ok_or_else(|| TransformError {
            not_found: true,
            source: anyhow::anyhow!(
                "no node with scene_id {scene_id} in {}",
                path.display()
            ),
        })?;
    let name = scene
        .get_node(id)
        .map_err(sc)?
        .name
        .clone();
    scene
        .set_transform(id, transform.clone())
        .map_err(sc)?;
    let out = scene_gltf::export_glb_bytes(&scene).map_err(fail)?;
    // Write to a temp file next to the target, then rename, so a crash
    // mid-write can never leave a truncated GLB behind.
    let tmp = path.with_extension("glb.tmp");
    std::fs::write(&tmp, &out).map_err(io)?;
    std::fs::rename(&tmp, path).map_err(io)?;
    Ok(name)
}

/// Serialize all project-file writes (currently transform edits) so two
/// rapid requests can't read-modify-write over each other.
static PROJECT_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `POST /api/transform {url, scene_id, transform}` — apply a viewer
/// edit to the on-disk project GLB, then bump the version so SSE
/// `changed` makes every client (re)load the file.
async fn post_transform(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<TransformReq>,
) -> Response {
    if !req.url.starts_with("/work/") && !req.url.starts_with("/fixtures/") {
        return bad_request(format!("not a project path: {}", req.url));
    }
    let path = static_path(req.url.trim_start_matches('/'));
    let result = {
        let _guard = PROJECT_WRITE.lock().expect("project write lock");
        tokio::task::block_in_place(|| {
            apply_transform_to_file(&path, req.scene_id, &req.transform)
        })
    };
    match result {
        Ok(name) => {
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            tracing::debug!(version, scene_id = req.scene_id, url = %req.url, "transform applied");
            axum::Json(serde_json::json!({"ok": true, "node": name, "version": version})).into_response()
        }
        Err(e) if e.not_found => not_found(e),
        Err(e) => bad_request(e),
    }
}

/// Boundaries for a project file: read the on-disk GLB's scene-level
/// `extras.boundaries` (GET) or replace the whole list (PUT), written
/// back through the same serialized path as transform edits.
#[derive(Deserialize)]
struct BoundariesQuery {
    url: String,
}

#[derive(Deserialize)]
struct BoundariesBody {
    boundaries: Vec<scene_core::Boundary>,
}

fn load_boundaries_from_file(path: &std::path::Path) -> anyhow::Result<Vec<scene_core::Boundary>> {
    let bytes = std::fs::read(path)?;
    let scene = scene_gltf::import_glb_bytes(&bytes)?;
    Ok(scene.boundaries)
}

/// Replace the boundaries list in a project file. Same guarantees as
/// `apply_transform_to_file`: load → modify → export → atomic rename.
fn apply_boundaries_to_file(
    path: &std::path::Path,
    boundaries: Vec<scene_core::Boundary>,
) -> anyhow::Result<()> {
    let bytes = std::fs::read(path)?;
    let mut scene = scene_gltf::import_glb_bytes(&bytes)?;
    scene.set_boundaries(boundaries);
    let out = scene_gltf::export_glb_bytes(&scene)?;
    let tmp = path.with_extension("glb.tmp");
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

async fn get_boundaries(
    State(_state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<BoundariesQuery>,
) -> Response {
    if !q.url.starts_with("/work/") && !q.url.starts_with("/fixtures/") {
        return bad_request(format!("not a project path: {}", q.url));
    }
    let path = static_path(q.url.trim_start_matches('/'));
    let result = tokio::task::block_in_place(|| load_boundaries_from_file(&path));
    match result {
        Ok(boundaries) => axum::Json(serde_json::json!({ "boundaries": boundaries })).into_response(),
        Err(e) => bad_request(e),
    }
}

async fn put_boundaries(
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<BoundariesQuery>,
    axum::Json(body): axum::Json<BoundariesBody>,
) -> Response {
    if !q.url.starts_with("/work/") && !q.url.starts_with("/fixtures/") {
        return bad_request(format!("not a project path: {}", q.url));
    }
    let path = static_path(q.url.trim_start_matches('/'));
    let result = {
        let _guard = PROJECT_WRITE.lock().expect("project write lock");
        tokio::task::block_in_place(|| apply_boundaries_to_file(&path, body.boundaries))
    };
    match result {
        Ok(()) => {
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            tracing::debug!(version, url = %q.url, "boundaries updated");
            axum::Json(serde_json::json!({ "ok": true, "version": version })).into_response()
        }
        Err(e) => bad_request(e),
    }
}

/// `POST /api/fence {url, boundary_id, segments, profile, ...}` — extrude
/// selected boundary segments into fence geometry. For each segment the
/// path is sampled along its length, with each sample's height taken from
/// the terrain mesh (vertical raycast), so the fence follows the
/// landscape. The polygon profile is swept along the path; one mesh node
/// per segment under a group per extrude, each carrying fence part info
/// (unit lm, quantity = segment length, material kind drives color + BOM).
#[derive(Deserialize)]
struct FenceRequest {
    url: String,
    boundary_id: String,
    /// Segment indices into the boundary (closed polygon: n segments for
    /// n points; open polyline: n-1).
    segments: Vec<usize>,
    /// Closed 2D polygon cross-section: [u, v]; u is horizontal, right of
    /// travel (metres), v is up from the ground (metres).
    profile: Vec<[f64; 2]>,
    /// Sampling step along each segment (default 0.5 m).
    step: Option<f64>,
    /// Material kind name, e.g. "timber", "steel" (default timber).
    material: Option<String>,
    /// As-sold designation (default "treated pine").
    spec: Option<String>,
}

/// Find the terrain node: `part_id` starting with "terrain", else the
/// node with the most imported triangles.
fn find_terrain_node(scene: &scene_core::Scene) -> Option<u32> {
    let mut best_largest: Option<(u32, usize)> = None;
    for id in scene.arena.subtree_ids(scene_core::ROOT) {
        let Ok(n) = scene.get_node(id) else { continue };
        if let Some(part) = &n.part {
            if part.part_id.starts_with("terrain") {
                return Some(id);
            }
        }
        if let Some(scene_core::Primitive::Imported { mesh, .. }) = &n.mesh {
            let tris = mesh.triangle_count();
            if best_largest.map_or(true, |(_, t)| tris > t) {
                best_largest = Some((id, tris));
            }
        }
    }
    best_largest.map(|(id, _)| id)
}

async fn post_fence(State(state): State<AppState>, axum::Json(req): axum::Json<FenceRequest>) -> Response {
    if !req.url.starts_with("/work/") && !req.url.starts_with("/fixtures/") {
        return bad_request(format!("not a project path: {}", req.url));
    }
    if req.profile.len() < 3 {
        return bad_request("profile needs at least 3 points");
    }
    if req.segments.is_empty() {
        return bad_request("no segments selected");
    }
    let path = static_path(req.url.trim_start_matches('/'));
    let result = {
        let _guard = PROJECT_WRITE.lock().expect("project write lock");
        tokio::task::block_in_place(|| build_fences(&path, &req))
    };
    match result {
        Ok((group, count)) => {
            let version = *state.version.borrow() + 1;
            let _ = state.version.send(version);
            tracing::debug!(version, url = %req.url, group = %group, sections = count, "fence extruded");
            axum::Json(
                serde_json::json!({ "ok": true, "group": group, "sections": count, "version": version }),
            )
            .into_response()
        }
        Err(e) => bad_request(e),
    }
}

fn build_fences(
    path: &std::path::Path,
    req: &FenceRequest,
) -> anyhow::Result<(String, usize)> {
    let bytes = std::fs::read(path)?;
    let mut scene = scene_gltf::import_glb_bytes(&bytes)?;
    let boundary = scene
        .boundaries
        .iter()
        .find(|b| b.id == req.boundary_id)
        .ok_or_else(|| anyhow::anyhow!("no boundary {}", req.boundary_id))?
        .clone();
    let closed = boundary.points.len() >= 3;
    let seg_count = if closed { boundary.points.len() } else { boundary.points.len() - 1 };
    for &s in &req.segments {
        if s >= seg_count {
            return Err(anyhow::anyhow!(
                "segment {s} out of range (boundary has {seg_count} segments)"
            ));
        }
    }
    let terrain_id = find_terrain_node(&scene)
        .ok_or_else(|| anyhow::anyhow!("no terrain mesh in scene"))?;
    let tris = scene_core::sweep::triangles_subtree(&scene, terrain_id)?;
    if tris.is_empty() {
        return Err(anyhow::anyhow!("terrain mesh has no triangles"));
    }

    let step = req.step.unwrap_or(0.5).max(0.05) as f32;
    let profile: Vec<[f32; 2]> = req
        .profile
        .iter()
        .map(|[u, v]| [*u as f32, *v as f32])
        .collect();
    let kind = scene_core::MaterialKind::parse(
        req.material.as_deref().unwrap_or("timber"),
    )
    .unwrap_or(scene_core::MaterialKind::Timber);
    let material = scene_core::Material::new(kind, req.spec.as_deref().unwrap_or("treated pine"));

    // Segment i: points[i] -> points[(i+1) % n] when closed, else [i+1].
    let seg_endpoints = |i: usize| -> ([f32; 3], [f32; 3]) {
        let p = |pt: [f64; 2]| [pt[0] as f32, 0.0, pt[1] as f32];
        let a = p(boundary.points[i]);
        let b = p(if closed { boundary.points[(i + 1) % boundary.points.len()] } else { boundary.points[i + 1] });
        (a, b)
    };

    let group_name = format!(
        "fence {}",
        boundary.label.clone().unwrap_or_else(|| boundary.id.clone())
    );
    let group = scene.add_group(&group_name, None)?;

    let mut created = 0usize;
    for &seg in &req.segments {
        let (a, b) = seg_endpoints(seg);
        let len = (glam::Vec3::from_slice(&b) - glam::Vec3::from_slice(&a)).length();
        if len < 1e-4 {
            continue;
        }
        let steps = ((len / step).ceil() as usize).max(1);
        // Sample the path; each sample sits on the terrain (found by
        // vertical raycast) lifted slightly to avoid z-fighting.
        let mut path = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = a[0] + (b[0] - a[0]) * t;
            let z = a[2] + (b[2] - a[2]) * t;
            let y = scene_core::sweep::ground_y_at(&tris, x, z)
                .ok_or_else(|| anyhow::anyhow!("terrain does not cover ({x:.2}, {z:.2})"))?;
            path.push([x, y + 0.02, z]);
        }
        let mesh = scene_core::fence::sweep_mesh(&path, &profile)
            .map_err(anyhow::Error::msg)?;
        // Local origin at the segment midpoint; geometry relative to it.
        let mid = [
            (path[0][0] + path[path.len() - 1][0]) / 2.0,
            (path[0][1] + path[path.len() - 1][1]) / 2.0,
            (path[0][2] + path[path.len() - 1][2]) / 2.0,
        ];
        let mesh = shift_mesh(mesh, mid);
        let name = format!("section {seg}");
        let node = scene.add_primitive(
            &name,
            scene_core::Primitive::Imported { mesh, texture: None },
            Some(group),
            Some(scene_core::Transform {
                translation: mid.into(),
                ..Default::default()
            }),
        )?;
        scene.set_part_info(
            node,
            Some(scene_core::PartInfo {
                part_id: "fence-section".into(),
                category: Some("fencing".into()),
                unit: Some("lm".into()),
                quantity: len as f64,
                material: Some(material.clone()),
                notes: Some(format!(
                    "extruded from boundary {} segment {seg}",
                    boundary.id
                )),
                ..Default::default()
            }),
        )?;
        created += 1;
    }
    if created == 0 {
        return Err(anyhow::anyhow!("all selected segments were degenerate"));
    }

    let out = scene_gltf::export_glb_bytes(&scene)?;
    let tmp = path.with_extension("glb.tmp");
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, path)?;
    Ok((group_name, created))
}

/// Translate mesh vertices so the node origin is at `origin`.
fn shift_mesh(mut mesh: scene_core::MeshData, origin: [f32; 3]) -> scene_core::MeshData {
    for v in mesh.positions.chunks_mut(3) {
        v[0] -= origin[0];
        v[1] -= origin[1];
        v[2] -= origin[2];
    }
    mesh
}

/// Save a GLB body into `work/decimated/`. Used by the viewer's
/// downrez save button: the decimation happens client-side (saves
/// server CPU), the API just persists the result. `tris` (query) is
/// recorded in the response for the client to display; the file name
/// normally already carries it.
#[derive(Deserialize)]
struct SaveGlbQuery {
    /// File name (sanitized); ".glb" is appended when missing.
    name: String,
    /// Triangle count reported by the client after client-side
    /// decimation, echoed in the response.
    tris: Option<usize>,
}

async fn save_glb(
    axum::extract::Query(q): axum::extract::Query<SaveGlbQuery>,
    req: Request,
) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 256 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => return bad_request(e),
    };
    let clean: String = q
        .name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .collect();
    if clean.is_empty() || clean.starts_with('.') || clean.contains("..") {
        return bad_request(format!("invalid name: {}", q.name));
    }
    let name = if clean.to_ascii_lowercase().ends_with(".glb") {
        clean
    } else {
        format!("{clean}.glb")
    };
    let dir = static_path("work").join("decimated");
    if std::fs::create_dir_all(&dir).is_err() {
        return bad_request("cannot create work/decimated");
    }
    let path = dir.join(&name);
    if std::fs::write(&path, &body).is_err() {
        return bad_request(format!("write failed: {name}"));
    }
    let url = format!("/work/decimated/{name}");
    tracing::info!(bytes = body.len(), tris = q.tris, "saved {url}");
    (
        [(header::CONTENT_TYPE, "application/json")],
        serde_json::json!({ "path": url, "tris": q.tris, "bytes": body.len() }).to_string(),
    )
        .into_response()
}

/// Accept viewer log entries (batched POSTs from the viewer's console
/// logger). Fire-and-forget from the client; entries get server-assigned
/// monotonic ids used as poll cursors.
async fn post_logs(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 1024 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let post: LogPost = match serde_json::from_slice(&body) {
        Ok(post) => post,
        Err(e) => return bad_request(e),
    };
    let n = post.entries.len();
    let total = state.logs.lock().expect("log lock").push(post);
    tracing::debug!(received = n, buffered = total, "viewer logs received");
    StatusCode::NO_CONTENT.into_response()
}

/// Entries with id > `after` (default: all buffered). scene-mcp polls
/// this once per second with its last seen id.
#[derive(Deserialize)]
struct LogsQuery {
    after: Option<u64>,
}

// --- picks (viewer → agent relay for the guided segmentation flow) -------
// Same pattern as the log feed: viewer POSTs, scene-mcp polls with a cursor.

#[derive(Deserialize)]
struct PickPost {
    url: String,
    point: [f64; 3],
    normal: [f64; 3],
    #[serde(default)]
    node: Option<String>,
    #[serde(default)]
    origin: Option<String>,
}

async fn post_pick(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let post: PickPost = match serde_json::from_slice(&body) {
        Ok(post) => post,
        Err(e) => return bad_request(e),
    };
    let pick = Pick {
        id: 0, // assigned by the buffer
        ts_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        url: post.url,
        point: post.point,
        normal: post.normal,
        node: post.node,
        origin: post.origin,
    };
    state.picks.lock().expect("pick lock").push(pick);
    ([(header::CONTENT_TYPE, "application/json")], "\"pick recorded\"".to_string()).into_response()
}

#[derive(Deserialize)]
struct PicksQuery {
    after: Option<u64>,
}

async fn get_picks(State(state): State<AppState>, axum::extract::Query(q): axum::extract::Query<PicksQuery>) -> Response {
    let (picks, next_id) = {
        let buf = state.picks.lock().expect("pick lock");
        (buf.after(q.after.unwrap_or(0)), buf.next_id)
    };
    axum::Json(serde_json::json!({ "picks": picks, "next_id": next_id })).into_response()
}

async fn clear_picks(State(state): State<AppState>) -> Response {
    state.picks.lock().expect("pick lock").clear();
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

// --- guided segmentation session ------------------------------------------

#[derive(Deserialize)]
struct GuidedWallRequest {
    url: String,
    point: [f64; 3],
    normal: [f64; 3],
}

/// Infer a wall from a picked point + face normal. Stores the result in
/// the guided session and publishes the accepted thickness samples as
/// annotations (prefix "gw-", orange) so the user sees what was inferred.
async fn guided_wall(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let req: GuidedWallRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return bad_request(e),
    };
    let path = req.url.trim_start_matches('/');
    let scene = match scene_gltf::import_glb(std::path::Path::new(path)) {
        Ok(s) => s,
        Err(e) => return not_found(&format!("loading {}: {e}", path))
    };
    let tris = match scene_core::sweep::triangles(&scene) {
        Ok(t) => t,
        Err(e) => return bad_request(&format!("triangles: {e}")),
    };
    let params = scene_core::wallinfer::InferParams::default();
    // Session exclusion boxes (junk the user marked) apply automatically.
    let excludes = state.guided.lock().expect("guided lock").ex_boxes();
    let inferred =
        match scene_core::wallinfer::infer_wall(&tris, req.point, req.normal, &params, &excludes)
        {
            Ok(w) => w,
            Err(e) => return bad_request(&e),
        };
    let report = serde_json::json!({
        "normal": inferred.normal,
        "point": inferred.point,
        "offset": inferred.offset,
        "t": inferred.t,
        "has_thickness": inferred.has_thickness,
        "k": inferred.k,
        "step": inferred.step,
        "samples": inferred.samples,
        "quality": inferred.quality,
        "extent": inferred.extent,
    });
    // Visualize: small cubes at each accepted sample point on the outer
    // surface. AABB cubes can't align to the plane, but a dense patch of
    // dots reads clearly as "this wall was found here".
    let mut anns: Vec<Annotation> = inferred
        .sample_points
        .iter()
        .enumerate()
        .map(|(i, p)| Annotation {
            id: format!("gw-{}-{}", state.guided.lock().expect("guided").walls.len(), i),
            center: [p[0] as f32, p[1] as f32, p[2] as f32],
            size: [0.06; 3],
            color: Some("#ff9f40".into()),
            label: None,
        })
        .collect();
    {
        let mut all = state.annotations.lock().expect("annotation lock");
        let seeds = seed_annotations(&state);
        // Replace previous gw- annotations with the new inference.
        all.retain(|a| !a.id.starts_with("gw-"));
        all.retain(|a| !a.id.starts_with("seed-"));
        anns.extend(seeds);
        all.extend(anns);
    }
    bump_annotation_rev(&state);
    {
        let mut session = state.guided.lock().expect("guided lock");
        session.url = Some(req.url.clone());
        session.walls.push(GuidedWall {
            normal: inferred.normal,
            point: inferred.point,
            offset: inferred.offset,
            t: inferred.t,
            k: inferred.k,
            step: inferred.step,
            samples: inferred.samples,
            quality: inferred.quality,
            extent: inferred.extent,
        });
        let count = session.walls.len();
    }
    ([(header::CONTENT_TYPE, "application/json")], report.to_string()).into_response()
}

async fn get_guided(State(state): State<AppState>) -> Response {
    let session = state.guided.lock().expect("guided lock");
    let body = serde_json::json!({
        "url": session.url,
        "walls": session.walls,
        "excludes": session.excludes,
        "roofs": session.roofs,
    });
    ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

#[derive(Deserialize)]
struct GuidedRoofRequest {
    url: String,
    /// Two picks on the same roof plane.
    p1: [f64; 3],
    n1: [f64; 3],
    p2: [f64; 3],
    n2: [f64; 3],
}

/// Infer a roof plane from two picks: points give the ridge/eave
/// direction, the two face normals average to the slab normal. Result
/// stored in the guided session, samples visualized as violet boxes
/// (prefix "gr-").
async fn guided_roof(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let req: GuidedRoofRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return bad_request(e),
    };
    let path = req.url.trim_start_matches('/');
    let scene = match scene_gltf::import_glb(std::path::Path::new(path)) {
        Ok(s) => s,
        Err(e) => return not_found(&format!("loading {}: {e}", path)),
    };
    let tris = match scene_core::sweep::triangles(&scene) {
        Ok(t) => t,
        Err(e) => return bad_request(&format!("triangles: {e}")),
    };
    let params = scene_core::wallinfer::InferParams::default();
    let excludes = state.guided.lock().expect("guided lock").ex_boxes();
    let inferred = match scene_core::wallinfer::infer_roof(
        &tris, req.p1, req.n1, req.p2, req.n2, &params, &excludes,
    ) {
        Ok(r) => r,
        Err(e) => return bad_request(&e),
    };
    let n_roofs = state.guided.lock().expect("guided lock").roofs.len();
    let anns: Vec<Annotation> = inferred
        .sample_points
        .iter()
        .enumerate()
        .map(|(i, p)| Annotation {
            id: format!("gr-{}-{}", n_roofs, i),
            center: [p[0] as f32, p[1] as f32, p[2] as f32],
            size: [0.08; 3],
            color: Some("#b57bee".into()),
            label: None,
        })
        .collect();
    {
        let mut all = state.annotations.lock().expect("annotation lock");
        let seeds = seed_annotations(&state);
        all.retain(|a| !a.id.starts_with("gr-"));
        all.retain(|a| !a.id.starts_with("seed-"));
        all.extend(anns);
        all.extend(seeds);
    }
    bump_annotation_rev(&state);
    {
        let mut session = state.guided.lock().expect("guided lock");
        session.url = Some(req.url.clone());
        session.roofs.push(GuidedRoof {
            normal: inferred.normal,
            axis_u: inferred.axis_u,
            p1: inferred.p1,
            p2: inferred.p2,
            offset: inferred.offset,
            t: inferred.t,
            has_thickness: inferred.has_thickness,
            k: inferred.k,
            step: inferred.step,
            agreement: inferred.agreement,
            samples: inferred.samples,
            quality: inferred.quality,
            extent_u: inferred.extent_u,
            extent_v: inferred.extent_v,
        });
    }
    let report = serde_json::json!({
        "normal": inferred.normal,
        "axis_u": inferred.axis_u,
        "offset": inferred.offset,
        "t": inferred.t,
        "has_thickness": inferred.has_thickness,
        "k": inferred.k,
        "step": inferred.step,
        "agreement": inferred.agreement,
        "samples": inferred.samples,
        "quality": inferred.quality,
        "extent_u": inferred.extent_u,
        "extent_v": inferred.extent_v,
    });
    ([(header::CONTENT_TYPE, "application/json")], report.to_string()).into_response()
}

#[derive(Deserialize)]
struct GuidedExcludeRequest {
    url: String,
    /// Two clicks: opposite corners of the junk region (e.g. fence ends).
    a: [f64; 3],
    b: [f64; 3],
}

/// Add an exclusion region: the axis-aligned box spanned by the two
/// clicked corners, padded to a 0.5 m minimum per axis. Junk inside is
/// ignored by all subsequent guided inferences and visualized as a red
/// translucent box (prefix "gx-").
async fn guided_exclude(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let req: GuidedExcludeRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return bad_request(e),
    };
    const MIN_SIZE: f64 = 0.5;
    let (mut mn, mut mx) = (req.a, req.b);
    for i in 0..3 {
        if mn[i] > mx[i] {
            std::mem::swap(&mut mn[i], &mut mx[i]);
        }
        // Pad thin spans to a minimum size, centered.
        let size = mx[i] - mn[i];
        if size < MIN_SIZE {
            let c = (mn[i] + mx[i]) / 2.0;
            mn[i] = c - MIN_SIZE / 2.0;
            mx[i] = c + MIN_SIZE / 2.0;
        }
    }
    let ex = GuidedExclude { min: mn, max: mx };
    let n = state.guided.lock().expect("guided lock").excludes.len();
    // Visualize: one translucent red box over the region (kept on top of
    // walls' gw- dots by being a separate group).
    let ann = Annotation {
        id: format!("gx-{}", n),
        center: [
            ((mn[0] + mx[0]) / 2.0) as f32,
            ((mn[1] + mx[1]) / 2.0) as f32,
            ((mn[2] + mx[2]) / 2.0) as f32,
        ],
        size: [
            (mx[0] - mn[0]) as f32,
            (mx[1] - mn[1]) as f32,
            (mx[2] - mn[2]) as f32,
        ],
        color: Some("#ff5555".into()),
        label: None,
    };
    {
        let mut all = state.annotations.lock().expect("annotation lock");
        let seeds = seed_annotations(&state);
        all.retain(|a| !a.id.starts_with("gx-"));
        all.retain(|a| !a.id.starts_with("seed-"));
        all.push(ann);
        all.extend(seeds);
    }
    bump_annotation_rev(&state);
    {
        let mut session = state.guided.lock().expect("guided lock");
        session.url = Some(req.url.clone());
        session.excludes.push(ex.clone());
    }
    ([(header::CONTENT_TYPE, "application/json")], serde_json::json!({ "min": mn, "max": mx }).to_string()).into_response()
}

async fn clear_guided(State(state): State<AppState>) -> Response {
    *state.guided.lock().expect("guided lock") = GuidedSession::default();
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

async fn get_logs(State(state): State<AppState>, axum::extract::Query(q): axum::extract::Query<LogsQuery>) -> Response {
    let (entries, next_id) = {
        let buf = state.logs.lock().expect("log lock");
        (buf.after(q.after.unwrap_or(0)), buf.next_id)
    };
    tracing::trace!(count = entries.len(), "serving viewer logs");
    // `next_id` lets pollers detect a server restart (ids reset to 1) and
    // re-sync from zero instead of waiting forever past their cursor.
    axum::Json(serde_json::json!({ "entries": entries, "next_id": next_id })).into_response()
}

/// Photos uploaded from the viewer.
async fn post_photo(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 16 * 1024 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let post: PhotoPost = match serde_json::from_slice(&body) {
        Ok(post) => post,
        Err(e) => return bad_request(e),
    };
    let name = post.name.clone();
    match state.photos.lock().expect("photo lock").add(post) {
        Ok(id) => {
            tracing::info!(photo_id = id, %name, "photo uploaded");
            bump_photo_rev(&state);
            StatusCode::CREATED.into_response()
        }
        Err(e) => bad_request(e),
    }
}

#[derive(Serialize)]
struct PhotoMeta {
    id: u32,
    name: String,
    mime: String,
    bytes: usize,
    ts_ms: u64,
    camera: Option<PhotoCamera>,
}

// --- annotations (transient overlay boxes) ---------------------------------

async fn list_annotations(State(state): State<AppState>) -> Response {
    let body = state.annotations.lock().expect("annotation lock").clone();
    ([(header::CONTENT_TYPE, "application/json")], serde_json::to_string(&body).unwrap_or_else(|_| "[]".into())).into_response()
}

/// POST replaces the whole annotation list (the tool owns the set).
async fn put_annotations(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 4 * 1024 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let list: Vec<Annotation> = match serde_json::from_slice(&body) {
        Ok(list) => list,
        Err(e) => return bad_request(e),
    };
    *state.annotations.lock().expect("annotation lock") = list;
    let rev = *state.annotation_rev.borrow() + 1;
    let _ = state.annotation_rev.send(rev);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

async fn clear_annotations(State(state): State<AppState>) -> Response {
    // Seeds stay visible across "clear boxes" — they're user-placed
    // references, not scan output.
    let seeds = seed_annotations(&state);
    *state.annotations.lock().expect("annotation lock") = seeds;
    let rev = *state.annotation_rev.borrow() + 1;
    let _ = state.annotation_rev.send(rev);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

// --- user-initiated scans (viewer Scan panel) -------------------------------

#[derive(Clone, Deserialize)]
struct ScanRequest {
    /// Model file to scan, relative to the server cwd (e.g.
    /// "work/decimated/building-v2-welded-mat.glb").
    path: String,
    /// "voxels" or "walls".
    mode: String,
    /// Scale to real dimensions, e.g. "10x12" (width x depth, metres).
    footprint: Option<String>,
    /// Voxel edge length in metres (voxels mode, default 0.5).
    voxel: Option<f64>,
    /// Spacing between voxel centers (voxels mode, default = voxel).
    step: Option<f64>,
    /// Pause in ms after each solid voxel while visualizing (default 25).
    /// Accepted for old-client compatibility; scans are parallel and the
    /// 15ms publish gate paces updates, so no artificial pacing is applied.
    #[allow(dead_code)]
    sleep_ms: Option<u64>,
    /// Stream partial results while the sweep runs (printer animation).
    /// Default off: publish once with the final set.
    animate: Option<bool>,
    /// Pause in ms per sweep step while visualizing (walls mode, default 200).
    pause_ms: Option<u64>,
    /// Layout algorithm (layout mode; currently only "planslice").
    algo: Option<String>,
    /// Roof height in metres above the floor (layout mode, default 3.0).
    roof_h: Option<f64>,
    /// Minimum wall segment length in metres (layout mode, default 1.0).
    min_len: Option<f64>,
    /// Desired wall-grid voxel edge in metres (fit/sheets mode, default
    /// 0.09; k adapts to the measured wall thickness).
    target_step: Option<f64>,
    /// Walls mode: visualize every probe first-hit as a cell box.
    debug: Option<bool>,
    /// Only scan nodes whose name matches one of these (case-insensitive
    /// substring); blank/absent scans the whole model. Whole subtrees
    /// containing no matching node are pruned.
    #[serde(default)]
    nodes: Option<Vec<String>>,
}

async fn scan_status(State(state): State<AppState>) -> Response {
    let cached = state.scan.last_voxels.lock().expect("scan voxels").as_ref().map(|v| {
        serde_json::json!({
            "voxel": v.voxel,
            "step": v.step,
            "footprint": v.footprint,
            "dims": v.result.dims,
            "solid": v.result.solid,
        })
    });
    let body = serde_json::json!({
        "running": state.scan.running.load(std::sync::atomic::Ordering::Relaxed),
        "mode": *state.scan.mode.lock().expect("scan mode"),
        "progress": *state.scan.progress.lock().expect("scan progress"),
        "voxels": cached,
        // sheets reuses the stored fit (auto-fits when absent); surfaced so
        // the viewer can show which prerequisite is already satisfied.
        "fit": state.scan.fit.lock().expect("scan fit").is_some(),
    });
    ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

async fn scan_stop(State(state): State<AppState>) -> Response {
    state
        .scan
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    state
        .scan
        .stop
        .store(true, std::sync::atomic::Ordering::Relaxed);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

/// Returns and clears the external stop flag, so the next scan starts clean.
async fn scan_stop_status(State(state): State<AppState>) -> Response {
    let stop = state
        .scan
        .stop
        .swap(false, std::sync::atomic::Ordering::Relaxed);
    ([(header::CONTENT_TYPE, "application/json")], format!("{{\"stop\":{stop}}}"))
        .into_response()
}

async fn scan_start(State(state): State<AppState>, req: Request) -> Response {
    if state.scan.running.load(std::sync::atomic::Ordering::Relaxed) {
        return (
            StatusCode::CONFLICT,
            "a scan is already running",
        )
            .into_response();
    }
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let req: ScanRequest = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(e) => return bad_request(e),
    };
    if req.mode != "voxels"
        && req.mode != "walls"
        && req.mode != "layout"
        && req.mode != "fit"
        && req.mode != "sheets"
    {
        return bad_request("mode must be \"voxels\", \"walls\", \"layout\", \"fit\" or \"sheets\"");
    }
    if req.mode == "layout" {
        let algo = req.algo.as_deref().unwrap_or("planslice");
        if algo != "planslice" {
            return bad_request(format!("unknown layout algorithm: {algo}"));
        }
    }
    if !std::path::Path::new(&req.path).is_file() {
        return bad_request(format!("not a file: {}", req.path));
    }
    state
        .scan
        .running
        .store(true, std::sync::atomic::Ordering::Relaxed);
    state
        .scan
        .cancel
        .store(false, std::sync::atomic::Ordering::Relaxed);
    state
        .scan
        .stop
        .store(false, std::sync::atomic::Ordering::Relaxed);
    *state.scan.mode.lock().expect("scan mode") = req.mode.clone();
    *state.scan.progress.lock().expect("scan progress") = "starting".into();
    let task_state = state.clone();
    let task_req = req.clone();
    tokio::task::spawn_blocking(move || {
        // A panic inside a scan must still clear the running flag.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_scan(&task_req, &task_state)
        }))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("scan panicked")));
        task_state
            .scan
            .running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let msg = match res {
            Ok(summary) => {
                // Keep the result: report + final annotation set, so the
                // viewer can list past scans and re-show any of them.
                let record = ScanRecord {
                    id: task_state
                        .scans
                        .lock()
                        .expect("scan list lock")
                        .last()
                        .map(|r| r.id + 1)
                        .unwrap_or(1),
                    ts_ms: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0),
                    mode: task_req.mode.clone(),
                    path: task_req.path.clone(),
                    footprint: task_req.footprint.clone(),
                    report: summary.clone(),
                    annotations: task_state
                        .annotations
                        .lock()
                        .expect("annotation lock")
                        .clone(),
                };
                let mut scans = task_state.scans.lock().expect("scan list lock");
                scans.push(record.clone());
                // Persisted (they are first-class entities now). Ring:
                // keep the most recent 200.
                if scans.len() > 200 {
                    let excess = scans.len() - 200;
                    scans.drain(0..excess);
                }
                drop(scans);
                save_scans(&task_state.scans.lock().expect("scan list lock"));
                format!("done: {summary}")
            }
            Err(e) => format!("failed: {e}"),
        };
        *task_state.scan.progress.lock().expect("scan progress") = msg;
    });
    ([(header::CONTENT_TYPE, "application/json")], "\"started\"".to_string()).into_response()
}

/// The background scan body: import the GLB, run the chosen algorithm
/// with visualization callbacks that publish into the annotation store.
// --- scan history (completed scan records) ---------------------------------

async fn list_scans(State(state): State<AppState>) -> Response {
    let metas: Vec<ScanMeta> = state
        .scans
        .lock()
        .expect("scan list lock")
        .iter()
        .map(|r| ScanMeta {
            id: r.id,
            ts_ms: r.ts_ms,
            mode: r.mode.clone(),
            path: r.path.clone(),
            footprint: r.footprint.clone(),
            report: r.report.clone(),
        })
        .collect();
    cors_json(metas)
}

async fn get_scan(State(state): State<AppState>, path: axum::extract::Path<u64>) -> Response {
    let id = *path;
    let rec = state
        .scans
        .lock()
        .expect("scan list lock")
        .iter()
        .find(|r| r.id == id)
        .cloned();
    match rec {
        Some(r) => cors_json(r),
        None => not_found("no such scan"),
    }
}

/// Re-show a past scan: its annotation list becomes the live overlay.
async fn show_scan(State(state): State<AppState>, path: axum::extract::Path<u64>) -> Response {
    let id = *path;
    let rec = state
        .scans
        .lock()
        .expect("scan list lock")
        .iter()
        .find(|r| r.id == id)
        .cloned();
    match rec {
        Some(r) => {
            let mut list = r.annotations;
            list.extend(seed_annotations(&state));
            *state.annotations.lock().expect("annotation lock") = list;
            bump_annotation_rev(&state);
            ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
        }
        None => not_found("no such scan"),
    }
}

async fn delete_scan(State(state): State<AppState>, path: axum::extract::Path<u64>) -> Response {
    let id = *path;
    {
        let mut scans = state.scans.lock().expect("scan list lock");
        scans.retain(|r| r.id != id);
        save_scans(&scans);
    }
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

async fn clear_scans(State(state): State<AppState>) -> Response {
    state.scans.lock().expect("scan list lock").clear();
    save_scans(&[]);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

// --- wall seeds (click a wall in the viewer → known-good plane point) -------

async fn list_seeds(State(state): State<AppState>) -> Response {
    cors_json(state.seeds.lock().expect("seed lock").clone())
}

async fn post_seed(State(state): State<AppState>, req: Request) -> Response {
    let body = match axum::body::to_bytes(req.into_body(), 16 * 1024).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let input: SeedInput = match serde_json::from_slice(&body) {
        Ok(i) => i,
        Err(e) => return bad_request(e),
    };
    let mut seeds = state.seeds.lock().expect("seed lock");
    let id = seeds.last().map(|s| s.id + 1).unwrap_or(1);
    let seed = Seed { id, point: input.point, normal: input.normal };
    tracing::info!(seed = id, "wall seed placed at [{:.2}, {:.2}, {:.2}]", seed.point[0], seed.point[1], seed.point[2]);
    seeds.push(seed);
    drop(seeds);
    // Make the new seed visible right away.
    let mut list = state.annotations.lock().expect("annotation lock").clone();
    let s = seed_annotations(&state);
    list.retain(|a| !a.id.starts_with("seed-"));
    list.extend(s);
    *state.annotations.lock().expect("annotation lock") = list;
    bump_annotation_rev(&state);
    ([(header::CONTENT_TYPE, "application/json")], id.to_string()).into_response()
}

async fn delete_seed(State(state): State<AppState>, path: axum::extract::Path<u64>) -> Response {
    let id = *path;
    state.seeds.lock().expect("seed lock").retain(|s| s.id != id);
    let mut list = state.annotations.lock().expect("annotation lock").clone();
    list.retain(|a| a.id != format!("seed-{id}"));
    *state.annotations.lock().expect("annotation lock") = list;
    bump_annotation_rev(&state);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

async fn clear_seeds(State(state): State<AppState>) -> Response {
    state.seeds.lock().expect("seed lock").clear();
    let mut list = state.annotations.lock().expect("annotation lock").clone();
    list.retain(|a| !a.id.starts_with("seed-"));
    *state.annotations.lock().expect("annotation lock") = list;
    bump_annotation_rev(&state);
    ([(header::CONTENT_TYPE, "application/json")], "true".to_string()).into_response()
}

/// World-space box (center, size; divided by `scale` for the viewer)
/// for an extracted plane marker. Mirrors scene-core's private
/// `plane_box`, using the public Plane extent helpers.
#[allow(clippy::too_many_arguments)]
fn plane_box_local(
    sc: &scene_core::scan::SideScan,
    plane: &scene_core::scan::Plane,
    face: f64,
    sign: char,
    axis: usize,
    mins_s: [f64; 3],
    maxs_s: [f64; 3],
    p: &scene_core::scan::ScanParams,
    scale: [f64; 3],
) -> Option<([f32; 3], [f32; 3])> {
    let (hlo, hhi) = plane.height_extent(p);
    let (slo_frac, shi_frac) = plane.strip_extent(sc.n_strips);
    let b = if axis == 0 { 2usize } else { 0usize };
    let slo = mins_s[b] + slo_frac * (maxs_s[b] - mins_s[b]);
    let shi = mins_s[b] + shi_frac * (maxs_s[b] - mins_s[b]);
    if shi - slo < 1e-3 || hhi - hlo < 1e-3 {
        return None;
    }
    let inward = if sign == '-' { 1.0 } else { -1.0 };
    let pa = face + inward * (plane.distance + p.step / 2.0);
    let mut center = [0.0f32; 3];
    let mut size = [0.0f32; 3];
    center[axis] = (pa / scale[axis]) as f32;
    size[axis] = 0.06;
    center[b] = ((slo + shi) / 2.0 / scale[b]) as f32;
    size[b] = ((shi - slo) / scale[b]) as f32;
    center[1] = (((mins_s[1] + hlo) + (mins_s[1] + hhi)) / 2.0 / scale[1]) as f32;
    size[1] = ((hhi - hlo) / scale[1]) as f32;
    Some((center, size))
}

/// Markers for the user's wall seeds, appended to every annotation
/// publish so they stay visible while scans overwrite the overlay.
fn seed_annotations(state: &AppState) -> Vec<Annotation> {
    state
        .seeds
        .lock()
        .expect("seed lock")
        .iter()
        .map(|s| Annotation {
            id: format!("seed-{}", s.id),
            center: [
                s.point[0] as f32,
                s.point[1] as f32,
                s.point[2] as f32,
            ],
            size: [0.35, 0.35, 0.35],
            color: Some("#00e5ff".into()),
            label: None,
        })
        .collect()
}

fn bump_annotation_rev(state: &AppState) {
    let rev = *state.annotation_rev.borrow() + 1;
    let _ = state.annotation_rev.send(rev);
}

/// Prune subtrees containing no node whose name matches any filter
/// (case-insensitive substring). Applied to a clone so the source file
/// is untouched; the root is always kept.
fn filter_scene(scene: &mut scene_core::Scene, names: &[String]) {
    fn keep(node: &scene_core::TreeNode, scene: &mut scene_core::Scene, names: &[String]) -> bool {
        let lower = node.name.to_lowercase();
        if names.iter().any(|n| lower.contains(&n.to_lowercase())) {
            return true;
        }
        let children: Vec<_> = node.children.iter().cloned().collect();
        let any_child = children.iter().any(|c| keep(c, scene, names));
        if !any_child {
            let _ = scene.arena.remove_subtree(node.id);
        }
        any_child
    }
    let root = match scene.get_tree(None, None) {
        Ok(t) => t,
        Err(_) => return,
    };
    let children: Vec<_> = root.children.iter().cloned().collect();
    for child in children {
        keep(&child, scene, names);
    }
}

fn run_scan(req: &ScanRequest, state: &AppState) -> anyhow::Result<String> {
    use std::sync::atomic::Ordering;
    let publish = |list: &[Annotation]| {
        let mut all = list.to_vec();
        all.extend(seed_annotations(state));
        *state.annotations.lock().expect("annotation lock") = all;
        bump_annotation_rev(state);
    };
    let cancelled = || state.scan.cancel.load(Ordering::Relaxed);
    let set_progress = |s: &str| *state.scan.progress.lock().expect("scan progress") = s.to_string();

    let mut scene = scene_gltf::import_glb(std::path::Path::new(&req.path))?;
    if let Some(names) = &req.nodes {
        if !names.is_empty() {
            filter_scene(&mut scene, names);
        }
    }
    let tris = scene_core::sweep::triangles(&scene)?;
    if tris.is_empty() {
        anyhow::bail!("no mesh triangles{}", if req.nodes.is_some() { " after node filter" } else { "" });
    }
    let scale: [f64; 3] = match &req.footprint {
        Some(fp) => {
            let (w, d) = fp
                .split_once(['x', 'X'])
                .ok_or_else(|| anyhow::anyhow!("footprint expects WxD, got {fp}"))?;
            let w: f64 = w.trim().parse()?;
            let d: f64 = d.trim().parse()?;
            // Body dims, not the raw AABB: Meshy base skirts extend
            // the AABB and would stretch the footprint mapping.
            let dims = scene_core::sweep::body_dims(&tris, 0.5);
            scene_core::sweep::suggested_scale(dims, [w, d])
        }
        None => [1.0; 3],
    };
    let div = |v: &[f32; 3]| {
        [
            (v[0] as f64 / scale[0]) as f32,
            (v[1] as f64 / scale[1]) as f32,
            (v[2] as f64 / scale[2]) as f32,
        ]
    };
    match req.mode.as_str() {
        "voxels" => {
            let params = scene_core::voxels::VoxelParams {
                origin: None,
                voxel: req.voxel.unwrap_or(0.5),
                step: req.step.unwrap_or_else(|| req.voxel.unwrap_or(0.5)),
            };
            let animate = req.animate.unwrap_or(false);
            // The callback only fills the queue at scan speed (fast); the
            // animated reveal is a separate consumer below that drains it
            // at a fixed rate, so pacing never blocks the scan.
            let mut boxes: Vec<Annotation> = Vec::new();
            let mut n_solid = 0usize;
            let mut cb = |ev: &scene_core::voxels::VoxelEvent| {
                let scene_core::voxels::VoxelEvent::Voxel { index, center, size, solid } = ev;
                if cancelled() {
                    return; // the scan loop checks the flag per layer
                }
                if !*solid {
                    return;
                }
                n_solid += 1;
                boxes.push(Annotation {
                    id: format!("vox-{}-{}-{}", index[0], index[1], index[2]),
                    center: div(center),
                    size: div(size),
                    color: Some("#ffd94f".into()),
                    label: None,
                });
            };
            let result =
                scene_core::voxels::voxel_scan(&scene, scale, &params, Some(&mut cb), Some(&state.scan.cancel))?;
            if animate && !boxes.is_empty() {
                // Reveal in ~60 steps over ~3 seconds, cancellable.
                let chunk = (boxes.len() / 60).max(1);
                let mut end = 0usize;
                while end < boxes.len() {
                    if cancelled() {
                        break;
                    }
                    end = (end + chunk).min(boxes.len());
                    set_progress(&format!("revealing {}/{} boxes", end, boxes.len()));
                    publish(&boxes[..end]);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            if !cancelled() {
                publish(&boxes);
            }
            *state.scan.last_voxels.lock().expect("scan voxels") = Some(CachedVoxels {
                result: result.clone(),
                footprint: req.footprint.clone(),
                voxel: params.voxel,
                step: params.step,
            });
            Ok(format!(
                "{} voxels, {} solid",
                result.tested, result.solid
            ))
        }
        "fit" => {
            set_progress("fitting wall grid");
            let fp = scene_core::wallgrid::FitParams {
                target_step: req.target_step.unwrap_or(0.09),
                ..Default::default()
            };
            let fit = scene_core::wallgrid::fit(&scene, scale, &fp, Some(&state.scan.cancel))?;
            // Visualize: full-height thin slabs on the fitted outer wall
            // planes, one color per side, divided by scale like the MCP
            // tool does (the viewer shows the raw unscaled GLB).
            {
                let (mins, maxs) = scene_core::sweep::body_bbox(&tris, 0.5);
                let colors = ["#ff6b6b", "#4d8dff", "#46d17a", "#35d6e0"];
                let mut list: Vec<Annotation> = Vec::new();
                for (i, s) in fit.sides.iter().enumerate() {
                    let (a, b) = {
                        let axis = if s.side.starts_with('x') { 0usize } else { 2usize };
                        (axis, if axis == 0 { 2 } else { 0 })
                    };
                    let div = |v: f64, sc: f64| (v / sc) as f32;
                    let mut center = [0.0f32; 3];
                    let mut size = [0.0f32; 3];
                    center[a] = div(s.plane, scale[a]);
                    size[a] = 0.06;
                    center[b] = div((mins[b] + maxs[b]) / 2.0, scale[b]);
                    size[b] = div(maxs[b] - mins[b], scale[b]);
                    center[1] = div((mins[1] + maxs[1]) / 2.0, scale[1]);
                    size[1] = div(maxs[1] - mins[1], scale[1]);
                    list.push(Annotation {
                        id: format!("fit-{}", s.side),
                        center,
                        size,
                        color: Some(colors[i % 4].into()),
                        label: None,
                    });
                }
                publish(&list);
            }
            *state.scan.fit.lock().expect("scan fit") = Some(fit.clone());
            set_progress("fitted");
            Ok(scene_core::wallgrid::report(&fit))
        }
        "sheets" => {
            // Use the stored fit; run one automatically if missing.
            let fit = state.scan.fit.lock().expect("scan fit").clone();
            let fit = match fit {
                Some(f) => f,
                None => {
                    set_progress("fitting wall grid (none stored)");
                    let fp = scene_core::wallgrid::FitParams {
                        target_step: req.target_step.unwrap_or(0.09),
                        ..Default::default()
                    };
                    let f = scene_core::wallgrid::fit(&scene, scale, &fp, Some(&state.scan.cancel))?;
                    *state.scan.fit.lock().expect("scan fit") = Some(f.clone());
                    f
                }
            };
            set_progress("scanning at fitted step");
            let params = scene_core::voxels::VoxelParams {
                voxel: fit.step,
                step: fit.step,
                origin: Some(fit.origin),
            };
            let result = scene_core::voxels::voxel_scan(
                &scene,
                scale,
                &params,
                None,
                Some(&state.scan.cancel),
            )?;
            set_progress("labeling sheets");
            let labels = scene_core::wallgrid::label_walls(&fit, &result);
            // Publish every classified voxel as a colored box.
            let colors: [(u8, &str); 4] =
                [(1, "#46d17a"), (2, "#b5892f"), (3, "#4d8dff"), (4, "#888888")];
            let [dx, dy, dz] = labels.dims;
            let origin = result.origin;
            let step = result.step;
            let div = |v: f64, sc: f64| (v / sc) as f32;
            let mut all: Vec<Annotation> = Vec::new();
            for xi in 0..dx {
                for yi in 0..dy {
                    for zi in 0..dz {
                        let c = labels.class[(xi * dy + yi) * dz + zi];
                        if c == 0 {
                            continue;
                        }
                        let color = colors.iter().find(|(cc, _)| *cc == c).map(|(_, h)| *h).unwrap_or("#888888");
                        all.push(Annotation {
                            id: format!("sheet-{xi}-{yi}-{zi}"),
                            center: [
                                div(origin[0] + (xi as f64 + 0.5) * step, scale[0]),
                                div(origin[1] + (yi as f64 + 0.5) * step, scale[1]),
                                div(origin[2] + (zi as f64 + 0.5) * step, scale[2]),
                            ],
                            size: [div(step, scale[0]), div(step, scale[1]), div(step, scale[2])],
                            color: Some(color.into()),
                            label: None,
                        });
                    }
                }
            }
            // Publish once — publish() replaces the whole annotation list,
            // so chunked publishes would leave only the last chunk.
            set_progress(&format!("painting {} boxes", all.len()));
            if !cancelled() {
                publish(&all);
            }
            set_progress("labeled");
            Ok(scene_core::wallgrid::label_report(&fit, &labels))
        }
        "layout" => {
            let roof_h = req.roof_h.unwrap_or(3.0);
            let min_len = req.min_len.unwrap_or(1.0);
            let vox = req.voxel.unwrap_or(0.25);
            let step = req.step.unwrap_or(vox);

            // Reuse the cached voxel grid when footprint and resolution
            // match; otherwise scan quietly (no live visualization).
            let cached_ok = state
                .scan
                .last_voxels
                .lock()
                .expect("scan voxels")
                .as_ref()
                .map_or(false, |c| {
                    c.footprint == req.footprint
                        && (c.voxel - vox).abs() < 1e-9
                        && (c.step - step).abs() < 1e-9
                });
            let vresult = if cached_ok {
                state
                    .scan
                    .last_voxels
                    .lock()
                    .expect("scan voxels")
                    .as_ref()
                    .unwrap()
                    .result
                    .clone()
            } else {
                set_progress("scanning voxels");
                let params = scene_core::voxels::VoxelParams { voxel: vox, step, origin: None };
                let r = scene_core::voxels::voxel_scan(
                    &scene,
                    scale,
                    &params,
                    None,
                    Some(&state.scan.cancel),
                )?;
                *state.scan.last_voxels.lock().expect("scan voxels") = Some(CachedVoxels {
                    result: r.clone(),
                    footprint: req.footprint.clone(),
                    voxel: vox,
                    step,
                });
                r
            };

            set_progress("extracting walls");
            let grid = vresult.to_grid();
            let params = scene_core::layout::LayoutParams {
                band_min: 0.3,
                band_max: roof_h,
                min_len,
                opening_min: 0.6,
                min_top: (roof_h - 1.0).max(1.0),
                door_max: 2.0,
            };
            let layout = scene_core::layout::extract(&grid, &params);

            // Segment boxes in raw model coordinates (divide by scale).
            let seg_annotation = |s: &scene_core::layout::WallSegment| {
                let (run, cross) = if s.axis == 0 { (0usize, 2usize) } else { (2usize, 0usize) };
                let mut c = [0.0f32; 3];
                let mut sz = [0.0f32; 3];
                c[run] = ((s.lo + s.hi) / 2.0 / scale[run]) as f32;
                sz[run] = ((s.hi - s.lo) / scale[run]) as f32;
                c[cross] = ((s.offset_lo + s.offset_hi) / 2.0 / scale[cross]) as f32;
                sz[cross] = ((s.offset_hi - s.offset_lo) / scale[cross]) as f32;
                c[1] = ((s.base + s.top) / 2.0 / scale[1]) as f32;
                sz[1] = ((s.top - s.base) / scale[1]) as f32;
                Annotation {
                    id: format!("wall-{}-{:?}", s.axis, c),
                    center: c,
                    size: sz,
                    color: Some(if s.axis == 0 { "#46d17a".into() } else { "#35d6e0".into() }),
                    label: None,
                }
            };
            let mut boxes: Vec<Annotation> = Vec::new();
            for s in &layout.segments {
                boxes.push(seg_annotation(s));
                for (i, o) in s.openings.iter().enumerate() {
                    let (run, cross) = if s.axis == 0 { (0usize, 2usize) } else { (2usize, 0usize) };
                    let mut c = [0.0f32; 3];
                    let mut sz = [0.0f32; 3];
                    c[run] = ((o.start + o.end) / 2.0 / scale[run]) as f32;
                    sz[run] = ((o.end - o.start) / scale[run]) as f32;
                    c[cross] = ((s.offset_lo + s.offset_hi) / 2.0 / scale[cross]) as f32;
                    sz[cross] = ((s.offset_hi - s.offset_lo) / scale[cross] * 1.3) as f32;
                    c[1] = ((o.sill + o.top) / 2.0 / scale[1]) as f32;
                    sz[1] = ((o.top - o.sill) / scale[1]) as f32;
                    boxes.push(Annotation {
                        id: format!("open-{}-{i}-{:?}", s.axis, c),
                        center: c,
                        size: sz,
                        color: Some("#ff5252".into()),
                        label: None,
                    });
                }
            }
            publish(&boxes);
            let walls = layout.segments.len();
            let opens: usize = layout.segments.iter().map(|s| s.openings.len()).sum();
            let vdims = vresult.dims;
            Ok(format!(
                "{walls} walls, {opens} openings (voxels {vdims:?} @ {vox} m)"
            ))
        }
        "walls" => {
            let params = scene_core::scan::ScanParams {
                step: 0.25,
                hstep: 0.25,
                hlo: 0.3,
                hhi: 3.0,
                margin: 4.0,
            };
            let pause = std::time::Duration::from_millis(req.pause_ms.unwrap_or(200));
            let debug = req.debug.unwrap_or(false);
            let (bmin, bmax) = scene_core::sweep::bbox(&tris);
            let band_y0 = bmin[1] * scale[1] + params.hlo;
            let band_y1 = bmin[1] * scale[1] + params.hhi;
            // Bounding box in scan (scaled) coordinates; plane distances
            // are relative to these faces.
            let mins_s = [bmin[0] * scale[0], bmin[1] * scale[1], bmin[2] * scale[2]];
            let maxs_s = [bmax[0] * scale[0], bmax[1] * scale[1], bmax[2] * scale[2]];
            let mut last_side = String::new();
            let mut last_move = f64::NEG_INFINITY;
            // Probe animation only; planes are extracted afterwards so
            // user seeds can override the choice.
            let mut cb = |ev: &scene_core::scan::ScanEvent| {
                use scene_core::scan::ScanEvent;
                if cancelled() {
                    return; // the scan loop checks the flag per row
                }
                if let ScanEvent::Probe { side, center, size } = ev {
                    let axis = if side.starts_with('x') { 2 } else { 0 };
                    if *side != last_side {
                        last_side = side.clone();
                        last_move = f64::NEG_INFINITY;
                        set_progress(&format!("scanning side {side}"));
                    }
                    let cur = center[axis] as f64;
                    if cur <= last_move + 1e-6 {
                        return;
                    }
                    last_move = cur;
                    std::thread::sleep(pause);
                    let mut c = div(center);
                    let mut s = div(size);
                    c[1] = ((band_y0 + band_y1) / 2.0 / scale[1]) as f32;
                    s[1] = ((band_y1 - band_y0) / scale[1]) as f32;
                    let probe = [Annotation {
                        id: "probe".into(),
                        center: c,
                        size: s,
                        color: Some("#ffd94f".into()),
                        label: None,
                    }];
                    publish(&probe);
                }
            };
            let scans =
                scene_core::scan::scan(&scene, scale, &params, Some(&mut cb), Some(&state.scan.cancel))?;

            set_progress("extracting planes");
            let side_color = |side: &str| match side {
                "x-" => "#ff6b6b",
                "x+" => "#4d8dff",
                "z-" => "#46d17a",
                _ => "#35d6e0",
            };
            // Assign each user seed to a side (from the clicked face
            // normal; nearest bbox face when no normal) and compute its
            // plane distance in scan coordinates.
            let mut seed_d: std::collections::HashMap<String, (u64, f64)> =
                std::collections::HashMap::new();
            for s in state.seeds.lock().expect("seed lock").iter() {
                let sp = [s.point[0] * scale[0], s.point[1] * scale[1], s.point[2] * scale[2]];
                let (axis, sign) = if s.normal[0].abs() > s.normal[2].abs() {
                    (0usize, if s.normal[0] < 0.0 { '-' } else { '+' })
                } else if s.normal[2].abs() > 1e-6 {
                    (2usize, if s.normal[2] < 0.0 { '-' } else { '+' })
                } else {
                    let dxm = sp[0] - mins_s[0];
                    let dxp = maxs_s[0] - sp[0];
                    let dzm = sp[2] - mins_s[2];
                    let dzp = maxs_s[2] - sp[2];
                    let cands = [(0usize, '-', dxm), (0, '+', dxp), (2, '-', dzm), (2, '+', dzp)];
                    let best = cands
                        .iter()
                        .min_by(|a, b| a.2.partial_cmp(&b.2).unwrap())
                        .unwrap();
                    (best.0, best.1)
                };
                let side = format!("{}{}", ['x', 'y', 'z'][axis], sign);
                let face = if sign == '-' { mins_s[axis] } else { maxs_s[axis] };
                let inward = if sign == '-' { 1.0 } else { -1.0 };
                let d = (sp[axis] - face) * inward;
                seed_d.insert(side, (s.id, d));
            }

            let mut ann: Vec<Annotation> = Vec::new();
            let mut summary: Vec<String> = Vec::new();
            for sc in &scans {
                let side = sc.side.clone();
                let axis = if side.starts_with('x') { 0usize } else { 2usize };
                let sign = side.chars().last().unwrap_or('-');
                let face = if sign == '-' { mins_s[axis] } else { maxs_s[axis] };
                let inward = if sign == '-' { 1.0f64 } else { -1.0 };
                let color = side_color(&side);
                let total = sc.n_h * sc.n_strips;
                let mut planes = scene_core::scan::extract_planes(sc, &params, 6, 4);
                planes.retain(|p| p.coverage(total) >= 0.02);

                // Seed override: snap to the nearest extracted plane, or
                // build one from the cells at the seed distance.
                let mut chosen: Option<scene_core::scan::Plane> = None;
                let mut seed_note = String::new();
                if let Some((sid, d)) = seed_d.get(&side) {
                    let best = planes
                        .iter()
                        .enumerate()
                        .min_by(|a, b| {
                            (a.1.distance - d).abs().partial_cmp(&(b.1.distance - d).abs()).unwrap()
                        });
                    match best {
                        Some((_, p)) if (p.distance - d).abs() <= params.step => {
                            seed_note = format!(
                                "seed #{sid} d={d:.2} matched plane at {:.2}",
                                p.distance
                            );
                            chosen = Some(p.clone());
                        }
                        _ => {
                            let cells = sc.cells_at(*d, params.step);
                            if cells.len() >= 4 {
                                let dist = cells
                                    .iter()
                                    .map(|&(h, s)| sc.hits[h * sc.n_strips + s].unwrap())
                                    .sum::<f64>()
                                    / cells.len() as f64;
                                seed_note = format!(
                                    "seed #{sid} d={d:.2} built plane from {} cells at {dist:.2}",
                                    cells.len()
                                );
                                chosen = Some(scene_core::scan::Plane { distance: dist, cells });
                            } else {
                                seed_note = format!(
                                    "seed #{sid} d={d:.2} unmatched ({}/4+ cells)",
                                    cells.len()
                                );
                            }
                        }
                    }
                }

                // Dominant plane (seeded or densest) in the side color;
                // remaining planes faint gray for comparison.
                if let Some(pl) = &chosen {
                    if let Some((c, s)) = plane_box_local(sc, pl, face, sign, axis, mins_s, maxs_s, &params, scale) {
                        ann.push(Annotation {
                            id: format!("plane-{side}-dom"),
                            center: c,
                            size: s,
                            color: Some(color.into()),
                            label: None,
                        });
                    }
                }
                for (i, p) in planes.iter().enumerate() {
                    if chosen.as_ref().is_some_and(|c| (c.distance - p.distance).abs() < 1e-6) {
                        continue;
                    }
                    if let Some((c, s)) = plane_box_local(sc, p, face, sign, axis, mins_s, maxs_s, &params, scale) {
                        ann.push(Annotation {
                            id: format!("plane-{side}-{i}"),
                            center: c,
                            size: s,
                            color: Some("#777777".into()),
                            label: None,
                        });
                    }
                }
                // Debug: every probe first-hit as a thin cell box in the
                // side color — shows what the extractor actually saw.
                if debug {
                    let b = if axis == 0 { 2usize } else { 0usize };
                    for (i, h) in sc.hits.iter().enumerate() {
                        let Some(d) = h else { continue };
                        let h_i = i / sc.n_strips;
                        let s_i = i % sc.n_strips;
                        let lo_b = mins_s[b] + s_i as f64 * params.step;
                        let ylo = mins_s[1] + params.hlo + h_i as f64 * params.hstep;
                        let pa = face + inward * d;
                        ann.push(Annotation {
                            id: format!("hit-{side}-{i}"),
                            center: [
                                (pa / scale[axis]) as f32,
                                ((ylo + params.hstep / 2.0) / scale[1]) as f32,
                                ((lo_b + params.step / 2.0) / scale[b]) as f32,
                            ],
                            size: [
                                (0.04 / scale[axis]) as f32,
                                (params.hstep / scale[1]) as f32,
                                (params.step / scale[b]) as f32,
                            ],
                            color: Some(color.into()),
                            label: None,
                        });
                    }
                }
                let hist = sc
                    .histogram(params.step)
                    .iter()
                    .rev()
                    .take(4)
                    .map(|(d, n)| format!("{d:.2}:{n}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                let plane_list = planes
                    .iter()
                    .map(|p| format!("{:.2}({:.0}%)", p.distance, p.coverage(total) * 100.0))
                    .collect::<Vec<_>>()
                    .join(" ");
                let dom = chosen
                    .as_ref()
                    .map(|p| format!(" dominant {:.2}", p.distance))
                    .unwrap_or_default();
                summary.push(format!(
                    "{}: {} hits, bins [{hist}], planes {plane_list}{dom}{}",
                    side,
                    sc.hits.iter().flatten().count(),
                    if seed_note.is_empty() { String::new() } else { format!(", {seed_note}") }
                ));
            }
            publish(&ann);
            Ok(summary.join("\n  "))
        }
        _ => anyhow::bail!("unknown mode"),
    }
}

async fn list_photos(State(state): State<AppState>) -> Response {
    let metas: Vec<PhotoMeta> = state
        .photos
        .lock()
        .expect("photo lock")
        .photos
        .iter()
        .map(|p| PhotoMeta {
            id: p.id,
            name: p.name.clone(),
            mime: p.mime.clone(),
            bytes: p.data.len(),
            ts_ms: p.ts_ms,
            camera: p.camera.clone(),
        })
        .collect();
    axum::Json(serde_json::json!({ "photos": metas })).into_response()
}

async fn get_photo(State(state): State<AppState>, Path(id): Path<u32>) -> Response {
    let photo = state.photos.lock().expect("photo lock").get(id).cloned();
    match photo {
        Some(p) => (
            [
                (header::CONTENT_TYPE, p.mime),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            p.data,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, format!("no photo id={id}")).into_response(),
    }
}

async fn delete_photo(State(state): State<AppState>, Path(id): Path<u32>) -> Response {
    if state.photos.lock().expect("photo lock").delete(id) {
        tracing::info!(photo_id = id, "photo deleted");
        bump_photo_rev(&state);
        StatusCode::NO_CONTENT.into_response()
    } else {
        (StatusCode::NOT_FOUND, format!("no photo id={id}")).into_response()
    }
}

async fn clear_photos(State(state): State<AppState>) -> Response {
    let n = state.photos.lock().expect("photo lock").clear();
    tracing::info!(count = n, "photos cleared");
    bump_photo_rev(&state);
    StatusCode::NO_CONTENT.into_response()
}

// --- videos -----------------------------------------------------------------

/// Video upload from the viewer: raw bytes in the body, filename in the
/// `name` query parameter (large files don't fit the photos' JSON
/// data-URL shape). Rejected if ffprobe can't read it as a video.
#[derive(Deserialize)]
struct VideoNameQuery {
    name: Option<String>,
}

async fn post_video(
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<VideoNameQuery>,
    req: Request,
) -> Response {
    let name = q.name.unwrap_or_else(|| "video.mp4".to_string());
    let body = match axum::body::to_bytes(req.into_body(), VIDEO_MAX_BYTES).await {
        Ok(body) => body,
        Err(e) => return bad_request(e),
    };
    let meta = probe_video(&body).await;
    if meta.is_none() {
        return bad_request("not a recognizable video (ffprobe failed)");
    }
    let bytes = body.len();
    let id = state
        .videos
        .lock()
        .expect("video lock")
        .add(name.clone(), video_mime(&name).to_string(), body.to_vec(), meta);
    tracing::info!(video_id = id, %name, bytes, "video uploaded");
    bump_video_rev(&state);
    StatusCode::CREATED.into_response()
}

#[derive(Serialize)]
struct VideoMetaOut {
    id: u32,
    name: String,
    mime: String,
    bytes: usize,
    ts_ms: u64,
    meta: Option<VideoMeta>,
}

async fn list_videos(State(state): State<AppState>) -> Response {
    let metas: Vec<VideoMetaOut> = state
        .videos
        .lock()
        .expect("video lock")
        .videos
        .iter()
        .map(|v| VideoMetaOut {
            id: v.id,
            name: v.name.clone(),
            mime: v.mime.clone(),
            bytes: v.data.len(),
            ts_ms: v.ts_ms,
            meta: v.meta.clone(),
        })
        .collect();
    axum::Json(serde_json::json!({ "videos": metas })).into_response()
}

async fn get_video(State(state): State<AppState>, Path(id): Path<u32>) -> Response {
    let video = state.videos.lock().expect("video lock").get(id).cloned();
    match video {
        Some(v) => (
            [
                (header::CONTENT_TYPE, v.mime),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            v.data,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, format!("no video id={id}")).into_response(),
    }
}

async fn delete_video(State(state): State<AppState>, Path(id): Path<u32>) -> Response {
    if state.videos.lock().expect("video lock").delete(id) {
        tracing::info!(video_id = id, "video deleted");
        bump_video_rev(&state);
        StatusCode::NO_CONTENT.into_response()
    } else {
        (StatusCode::NOT_FOUND, format!("no video id={id}")).into_response()
    }
}

async fn clear_videos(State(state): State<AppState>) -> Response {
    let n = state.videos.lock().expect("video lock").clear();
    tracing::info!(count = n, "videos cleared");
    bump_video_rev(&state);
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
struct CameraPost {
    position: [f32; 3],
    target: [f32; 3],
    /// Vertical fov in degrees; omitted means 50.
    fov: Option<f32>,
}

async fn set_photo_camera(
    State(state): State<AppState>,
    Path(id): Path<u32>,
    axum::Json(body): axum::Json<CameraPost>,
) -> Response {
    if !body.position.iter().all(|v| v.is_finite()) || !body.target.iter().all(|v| v.is_finite()) {
        return (StatusCode::BAD_REQUEST, "position/target must be finite").into_response();
    }
    let fov = body.fov.unwrap_or(50.0);
    if !(1.0..=179.0).contains(&fov) {
        return (StatusCode::BAD_REQUEST, "fov out of range (1–179 deg)").into_response();
    }
    let camera = PhotoCamera {
        position: body.position,
        target: body.target,
        fov,
    };
    let ok = state.photos.lock().expect("photo lock").set_camera(id, camera);
    if !ok {
        return (StatusCode::NOT_FOUND, format!("no photo id={id}")).into_response();
    }
    tracing::info!(photo_id = id, "photo camera set");
    bump_photo_rev(&state);
    StatusCode::NO_CONTENT.into_response()
}

async fn clear_photo_camera(State(state): State<AppState>, Path(id): Path<u32>) -> Response {
    let ok = state.photos.lock().expect("photo lock").clear_camera(id);
    if !ok {
        return (StatusCode::NOT_FOUND, format!("no photo id={id}")).into_response();
    }
    tracing::info!(photo_id = id, "photo camera cleared");
    bump_photo_rev(&state);
    StatusCode::NO_CONTENT.into_response()
}

fn bump_photo_rev(state: &AppState) {
    let rev = *state.photo_rev.borrow() + 1;
    let _ = state.photo_rev.send(rev);
}

fn bump_video_rev(state: &AppState) {
    let rev = *state.video_rev.borrow() + 1;
    let _ = state.video_rev.send(rev);
}

/// Server-sent events. Two event types: `changed` (data: scene version,
/// one per scene replacement) and `photos` (data: photo revision, bumped
/// when photos or their camera poses change). Initial values are sent on
/// subscribe, so a connecting client gets one sync event immediately.
async fn events(State(state): State<AppState>) -> Response {
    let initial = *state.version.borrow();
    tracing::debug!(initial, "SSE subscriber connected");
    let changed = tokio_stream::wrappers::WatchStream::new(state.version.subscribe())
        .map(|v| format!("event: changed\ndata: {v}\n\n"));
    let photos = tokio_stream::wrappers::WatchStream::new(state.photo_rev.subscribe())
        .map(|p| format!("event: photos\ndata: {p}\n\n"));
    let videos = tokio_stream::wrappers::WatchStream::new(state.video_rev.subscribe())
        .map(|v| format!("event: videos\ndata: {v}\n\n"));
    let annotations = tokio_stream::wrappers::WatchStream::new(state.annotation_rev.subscribe())
        .map(|v| format!("event: annotations\ndata: {v}\n\n"));
    let stream = tokio_stream::StreamExt::merge(changed, photos).merge(videos).merge(annotations);
    let body = Body::from_stream(stream.map(|s| Ok::<_, Infallible>(bytes::Bytes::from(s))));
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

// --- helpers ---------------------------------------------------------------

// --- server log relay ------------------------------------------------------

/// The first AppState's log buffer, shared with the tracing layer so
/// server-side events (photo uploads, scene replacements, SSE connects)
/// are visible through scene-mcp's get_viewer_logs alongside viewer
/// entries. Lazily claimed by whichever AppState is created first.
static SHARED_LOGS: std::sync::OnceLock<Arc<Mutex<LogBuffer>>> = std::sync::OnceLock::new();

fn shared_logs() -> Option<&'static Arc<Mutex<LogBuffer>>> {
    SHARED_LOGS.get()
}

/// Tracing layer that appends formatted events to the shared log buffer,
/// tagged `[api]`, so the agent sees server activity over MCP.
pub struct ApiLogLayer;

struct EventFormatter(String);

impl tracing::field::Visit for EventFormatter {
    fn record_debug(
        &mut self,
        field: &tracing::field::Field,
        value: &dyn std::fmt::Debug,
    ) {
        if field.name() == "message" && self.0.is_empty() {
            std::fmt::write(&mut self.0, format_args!("{value:?}")).ok();
        } else if self.0.is_empty() {
            self.0 = format!("{}={value:?}", field.name());
        } else {
            self.0 += &format!(" {}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.record_debug(field, &value);
    }
}

impl<S> tracing_subscriber::Layer<S> for ApiLogLayer
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut formatter = EventFormatter(String::new());
        event.record(&mut formatter);
        if formatter.0.is_empty() {
            return;
        }
        if let Some(buffer) = shared_logs() {
            let mut buf = buffer.lock().expect("log lock");
            let entry = Entry {
                id: buf.next_id,
                ts_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
                level: event.metadata().level().to_string().to_lowercase(),
                message: format!("[api] {}", formatter.0),
            };
            buf.next_id += 1;
            buf.entries.push(entry);
            if buf.entries.len() > LOG_BUFFER_CAP {
                let drop = buf.entries.len() - LOG_BUFFER_CAP;
                buf.entries.drain(..drop);
            }
        }
    }
}

/// Content-type headers are unreliable across clients, so sniff: a
/// serialised `Scene` is JSON (starts with `{`); a GLB starts with the
/// binary "glTF" magic.
fn body_is_json(body: &[u8]) -> bool {
    body.first() == Some(&b'{')
}

fn bad_request(e: impl std::fmt::Display) -> Response {
    (StatusCode::BAD_REQUEST, format!("{e}")).into_response()
}

fn not_found(e: impl std::fmt::Display) -> Response {
    (StatusCode::NOT_FOUND, format!("{e}")).into_response()
}

fn cors_json<T: serde::Serialize>(value: T) -> Response {
    axum::Json(value).into_response()
}

fn internal(e: impl std::fmt::Display) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response()
}

/// Cache busting for /bevy-viewer (bevy wasm bundle): the staged files keep
/// fixed names (the wasm-bindgen glue hardcodes bevy-viewer_bg.wasm, so
/// renaming for cache-bust hashes would mean patching generated JS).
/// no-cache forces revalidation each load — ServeDir answers 304 via
/// Last-Modified when unchanged, and the browser re-downloads only when
/// a rebuild actually changed the file.
async fn bevy_viewer_no_cache(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let mut res = next.run(req).await;
    if path.starts_with("/bevy-viewer") {
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        );
    }
    res
}

async fn cors(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    // Dev server: never let browsers cache (stale viewer JS was a real
    // problem). Handlers that set their own cache header keep it.
    if !res.headers().contains_key(header::CACHE_CONTROL) {
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        );
    }
    res.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, PUT, POST, OPTIONS"),
    );
    res.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type"),
    );
    res
}

async fn cors_ok() -> StatusCode {
    StatusCode::OK
}


#[cfg(test)]
mod transform_tests {
    use super::*;
    use scene_core::Transform;

    fn temp_glb() -> (tempfile::NamedTempFile, scene_core::Scene, u32) {
        let mut scene = scene_core::Scene::new();
        let house = scene
            .add_group("house", None)
            .expect("add group");
        let out = scene_gltf::export_glb_bytes(&scene).expect("export");
        let file = tempfile::NamedTempFile::with_suffix(".glb").expect("temp file");
        std::fs::write(file.path(), &out).expect("write");
        (file, scene, house)
    }

    #[test]
    fn apply_transform_round_trips_through_file() {
        let (file, _scene, _house) = temp_glb();
        let t = Transform {
            translation: glam::Vec3::new(1.0, 2.0, 3.0),
            rotation: glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            scale: glam::Vec3::ONE,
        };
        // scene_id 1 is the first exported node (house).
        let name = apply_transform_to_file(file.path(), 1, &t).expect("apply");
        assert_eq!(name, "house");
        // Re-import and check the transform stuck (and extras survive).
        let bytes = std::fs::read(file.path()).expect("read back");
        let scene = scene_gltf::import_glb_bytes(&bytes).expect("re-import");
        let id = scene.find_by_scene_id(1).expect("node found");
        let node = scene.get_node(id).expect("get node");
        assert_eq!(node.name, "house");
        // Matrix decompose round trip loses a few ULPs; compare loosely.
        let a = node.transform.matrix();
        let b = t.matrix();
        for i in 0..16 {
            assert!((a.to_cols_array()[i] - b.to_cols_array()[i]).abs() < 1e-5);
        }
    }

    #[test]
    fn missing_scene_id_is_not_found() {
        let (file, _scene, _house) = temp_glb();
        let err = apply_transform_to_file(file.path(), 99, &Transform::IDENTITY)
            .expect_err("should fail");
        assert!(err.not_found, "expected not_found, got: {err}");
    }

    #[test]
    fn scale_guard_rejects_parametric_scale() {
        // A box is parametric: non-unit scale must be rejected (400-class).
        let mut scene = scene_core::Scene::new();
        scene
            .add_primitive(
                "box",
                scene_core::Primitive::Box { size: [1.0, 1.0, 1.0] },
                None,
                None,
            )
            .expect("add box");
        let out = scene_gltf::export_glb_bytes(&scene).expect("export");
        let file = tempfile::NamedTempFile::with_suffix(".glb").expect("temp file");
        std::fs::write(file.path(), &out).expect("write");
        let t = Transform {
            scale: glam::Vec3::new(2.0, 1.0, 1.0),
            ..Transform::IDENTITY
        };
        let err = apply_transform_to_file(file.path(), 1, &t).expect_err("should fail");
        assert!(!err.not_found, "guard failure is a bad request, not 404");
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::*;

    fn temp_recipe() -> tempfile::NamedTempFile {
        let src = r#"#!/usr/bin/env -S cargo run -q -p scene-recipe --
{
  "version": 1,
  "surfaces": [
    {
      "id": "lot-lines",
      "kind": "boundary",
      "params": { "segments": [ { "id": "lot", "points": [[0,0],[10,0],[10,8],[0,8]] } ] }
    }
  ]
}
"#;
        let file = tempfile::NamedTempFile::with_suffix(".scene").expect("temp file");
        std::fs::write(file.path(), src).expect("write");
        file
    }

    #[test]
    fn envelope_snaps_to_voxel_grid_and_writes() {
        let file = temp_recipe();
        let req = EnvelopeReq {
            voxel: 0.1,
            min: [2.03, 0.0, 3.07],
            max: [7.96, 2.5, 8.91],
        };
        let outcome = set_recipe_envelope(file.path(), Some(&req)).expect("set");
        let env = outcome.envelope.expect("envelope set");
        // Min floors, max ceils to the 0.1 grid.
        assert_eq!(env.min, [2.0, 0.0, 3.0]);
        assert_eq!(env.max, [8.0, 2.5, 9.0]);
        // Sibling glb re-rendered.
        assert!(file.path().with_extension("glb").exists());
        // On disk, the built-ins are derivable: recipe parses with envelope.
        let text = std::fs::read_to_string(file.path()).expect("read");
        let recipe = scene_recipe::parse::parse_str(&text).expect("reparse");
        assert_eq!(recipe.envelope.as_ref().unwrap().voxel, 0.1);
    }

    #[test]
    fn envelope_clear_removes_the_section() {
        let file = temp_recipe();
        let req = EnvelopeReq { voxel: 0.15, min: [0.0; 3], max: [1.5, 1.5, 1.5] };
        set_recipe_envelope(file.path(), Some(&req)).expect("set");
        let outcome = set_recipe_envelope(file.path(), None).expect("clear");
        assert!(outcome.envelope.is_none());
        let text = std::fs::read_to_string(file.path()).expect("read");
        let recipe = scene_recipe::parse::parse_str(&text).expect("reparse");
        assert!(recipe.envelope.is_none());
        assert!(!text.contains("\"envelope\""));
    }

    #[test]
    fn envelope_inverted_box_is_rejected_without_writes() {
        let file = temp_recipe();
        let before = std::fs::read_to_string(file.path()).unwrap();
        let req = EnvelopeReq { voxel: 0.1, min: [1.0, 0.0, 0.0], max: [0.0, 1.0, 1.0] };
        let err = set_recipe_envelope(file.path(), Some(&req)).expect_err("should fail");
        assert!(err.to_string().contains("min.x"), "err: {err}");
        // Recipe unchanged on disk.
        let after = std::fs::read_to_string(file.path()).unwrap();
        assert_eq!(before, after);
    }
}

#[cfg(test)]
mod params_tests {
    use super::*;

    fn temp_recipe() -> tempfile::NamedTempFile {
        let src = r#"#!/usr/bin/env -S cargo run -q -p scene-recipe --
{
  "version": 1,
  "params": {
    "wall_height": { "value": 2.5, "min": 1.5, "max": 4.0, "step": 0.1, "label": "Wall height" },
    "overhang": 0.3,
    "cladding_height": "=wall_height + overhang",
    "sheet": { "value": "custom-orb", "options": ["custom-orb", "trimdek"] }
  },
  "surfaces": [
    {
      "id": "lot-lines",
      "kind": "boundary",
      "params": { "segments": [ { "id": "lot", "points": [[0,0],[10,0],[10,8],[0,8]] } ] },
      "structures": [
        { "type": "post", "id": "p1", "height": "=cladding_height", "transform": { "t": [1, 0, 1] } }
      ]
    }
  ]
}
"#;
        let file = tempfile::NamedTempFile::with_suffix(".scene").expect("temp file");
        std::fs::write(file.path(), src).expect("write");
        file
    }

    #[test]
    fn param_set_updates_value_and_rerenders() {
        let file = temp_recipe();
        let outcome = set_recipe_param(file.path(), "wall_height", &serde_json::json!(3.0))
            .expect("set");
        assert_eq!(outcome.value, serde_json::json!(3.0));
        assert!(file.path().with_extension("glb").exists());
        // Metadata preserved, value replaced, node field re-resolved.
        let text = std::fs::read_to_string(file.path()).expect("read");
        let recipe = scene_recipe::parse::parse_str(&text).expect("reparse");
        let entry = recipe.params.get("wall_height").unwrap();
        assert_eq!(entry.get("min"), Some(&serde_json::json!(1.5)));
        assert_eq!(entry.get("value"), Some(&serde_json::json!(3.0)));
        let post = &recipe.surfaces[0].structures[0];
        assert_eq!(post.params.height, Some(3.3));
        // The node keeps its reference in the written file — a second
        // edit re-resolves (the params table is the only place values
        // live).
        assert!(text.contains("\"height\": \"=cladding_height\""));
        set_recipe_param(file.path(), "wall_height", &serde_json::json!(2.0))
            .expect("second set");
        let text2 = std::fs::read_to_string(file.path()).expect("read");
        let recipe2 = scene_recipe::parse::parse_str(&text2).expect("reparse");
        assert_eq!(
            recipe2.surfaces[0].structures[0].params.height,
            Some(2.3)
        );
    }

    #[test]
    fn derived_param_is_read_only() {
        let file = temp_recipe();
        let err = set_recipe_param(file.path(), "cladding_height", &serde_json::json!(9.0))
            .expect_err("derived must be read-only");
        assert!(err.to_string().contains("derived"), "err: {err}");
    }

    #[test]
    fn out_of_range_and_off_menu_values_rejected() {
        let file = temp_recipe();
        let err = set_recipe_param(file.path(), "wall_height", &serde_json::json!(9.0))
            .expect_err("out of range");
        assert!(err.to_string().contains("between"), "err: {err}");
        let err = set_recipe_param(file.path(), "sheet", &serde_json::json!("kliplok"))
            .expect_err("off menu");
        assert!(err.to_string().contains("must be one of"), "err: {err}");
    }

    #[test]
    fn type_changes_rejected_without_writes() {
        let file = temp_recipe();
        let before = std::fs::read_to_string(file.path()).unwrap();
        let err = set_recipe_param(file.path(), "overhang", &serde_json::json!("wide"))
            .expect_err("type change");
        assert!(err.to_string().contains("number parameter"), "err: {err}");
        let after = std::fs::read_to_string(file.path()).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn chooser_member_accepted_and_metadata_kept() {
        let file = temp_recipe();
        let outcome =
            set_recipe_param(file.path(), "sheet", &serde_json::json!("trimdek")).expect("set");
        assert_eq!(outcome.value, serde_json::json!("trimdek"));
        let text = std::fs::read_to_string(file.path()).expect("read");
        let recipe = scene_recipe::parse::parse_str(&text).expect("reparse");
        let entry = recipe.params.get("sheet").unwrap();
        assert_eq!(entry.get("value"), Some(&serde_json::json!("trimdek")));
        assert!(entry.get("options").is_some());
    }
}
