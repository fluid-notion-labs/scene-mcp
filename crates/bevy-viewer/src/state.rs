//! App state: the persisted settings (mirrors the web viewer's
//! `viewer_*` localStorage keys) plus runtime state, and the central
//! consumer of API events. Persistence is `work/bevy-viewer.json`.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::api::{self, Api, ApiEvents, ApiRequest, PhotoMeta, ProjectNode, ScanStatus, SseKind, VideoMeta, Annotation};
use crate::scene;

/// Where the settings file lives: `work/bevy-viewer.json` relative to
/// the workspace root (work/ is gitignored scratch, same as the server's
/// own .tombstones.json).
pub fn persist_path() -> PathBuf {
    PathBuf::from("work/bevy-viewer.json")
}

#[derive(Serialize, Deserialize, Clone)]
pub struct LastModel {
    pub url: String,
    pub label: String,
}

/// Mirror of the web viewer's localStorage keys.
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Persisted {
    pub overview_open: bool,
    pub projects_open: bool,
    pub settings_open: bool,
    pub scan_open: bool,
    pub tree_open: bool,
    pub photos_open: bool,
    pub videos_open: bool,
    pub debug_open: bool,
    pub edit_mode: bool,
    pub ambient: f32,
    pub directional: bool,
    pub photo_cams: bool,
    pub last_model: Option<LastModel>,
    /// Baseline movement speeds, m/s (Ctrl+scroll adjusts, per mode).
    pub fly_speed: f32,
    pub walk_speed: f32,
}

impl Default for Persisted {
    fn default() -> Self {
        Self {
            overview_open: true,
            projects_open: true,
            settings_open: false,
            scan_open: false,
            tree_open: true,
            photos_open: true,
            videos_open: false,
            debug_open: false,
            edit_mode: false,
            ambient: 0.6,
            directional: true,
            photo_cams: true,
            last_model: None,
            fly_speed: 6.0,
            walk_speed: 2.5,
        }
    }
}

/// Persisted settings resource; writes itself out when dirty. The flag
/// is atomic so readers (ui systems with `Ref` access) can set it.
#[derive(Resource)]
pub struct Persist {
    pub data: Persisted,
    dirty: AtomicBool,
    pub path: PathBuf,
}

impl Persist {
    pub fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Relaxed);
    }

    fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::Relaxed)
    }
}

/// Load the persisted settings (Startup).
pub fn load_persist(mut commands: Commands) {
    let path = persist_path();
    let data = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    commands.insert_resource(Persist {
        data,
        dirty: AtomicBool::new(false),
        path,
    });
}

/// Paths of screenshots waiting to be uploaded to `/api/photos`.
#[derive(Resource, Default)]
pub struct PendingUploads(pub Vec<String>);

/// Drain pending screenshot paths: when the file exists on disk, read it
/// and queue an `UploadPhotos` request. Files that aren't ready yet are
/// re-enqueued for the next frame (windowed screenshots may take a few
/// frames to land from the GPU readback).
pub fn poll_uploads(
    mut pending: ResMut<PendingUploads>,
    api: Res<Api>,
) {
    if pending.0.is_empty() {
        return;
    }
    let mut remaining = Vec::new();
    for path in pending.0.drain(..) {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let name = std::path::Path::new(&path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "screenshot.png".into());
                let _ = api
                    .tx
                    .send(ApiRequest::UploadPhotos { files: vec![(name, bytes)] });
            }
            Err(_) => remaining.push(path),
        }
    }
    pending.0 = remaining;
}

/// Write the settings out at most once per second when dirty.
pub fn save_persist(
    persist: Res<Persist>,
    time: Res<Time>,
    mut next_save: Local<f64>,
) {
    if !persist.take_dirty() {
        return;
    }
    // Debounce: more edits may land this frame; a second write comes
    // within 1s of the next mark_dirty, so delay the actual write.
    let now = time.elapsed_secs_f64();
    if now < *next_save {
        return;
    }
    *next_save = now + 1.0;
    if let Some(dir) = persist.path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(&persist.data) {
        let _ = std::fs::write(&persist.path, json);
    }
}

// --- runtime state --------------------------------------------------------

/// The Scan accordion's form fields (not persisted; the web viewer only
/// prefills the model path from the currently loaded model).
#[derive(Clone)]
pub struct ScanForm {
    pub mode: String,      // voxels | walls | layout
    pub model: String,     // path on the server
    pub footprint: String, // "WxD" metres, blank = raw scale
    pub voxel: f32,
    pub animate: bool,
    pub pause_ms: i64,
    pub algo: String,
    pub roof_h: f32,
    pub min_len: f32,
}

impl Default for ScanForm {
    fn default() -> Self {
        Self {
            mode: "voxels".into(),
            model: String::new(),
            footprint: String::new(),
            voxel: 0.5,
            animate: false,
            pause_ms: 200,
            algo: "planslice".into(),
            roof_h: 3.0,
            min_len: 1.0,
        }
    }
}

/// Node of the outliner tree (built by scene.rs from the loaded GLB).
#[derive(Clone)]
pub struct OutlinerNode {
    pub entity: Entity,
    pub name: String,
    pub children: Vec<OutlinerNode>,
    /// Raw node extras JSON, if any (scene_id, part, label, notes, features).
    pub extras: Option<serde_json::Map<String, serde_json::Value>>,
}

impl OutlinerNode {
    /// Extra as a display string; numbers (e.g. the numeric `scene_id`
    /// our GLB exports carry) are stringified too.
    pub fn extra_str(&self, key: &str) -> Option<String> {
        let v = self.extras.as_ref()?.get(key)?;
        match v {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
}

/// Live edit buffer for the transform panel of the selected node.
/// Rebuilt from the entity whenever the selection changes so egui
/// draggers have a stable value to mutate between frames.
pub struct XfEdit {
    pub entity: Entity,
    /// Addressable node (nearest self-or-ancestor with a `SceneNodeId`).
    pub target: Entity,
    pub translation: [f32; 3],
    /// Euler XYZ in degrees (Blender-style rotation_mode display).
    pub euler_deg: [f32; 3],
    pub scale: [f32; 3],
    pub scene_id: Option<String>,
    /// True when the model came from a server url, so edits can be
    /// persisted through POST /api/transform.
    pub writable: bool,
}

/// A transform edit queued for write-back, sent once the user stops
/// editing (debounced — each POST rewrites the GLB and reloads clients).
pub struct PendingWrite {
    pub body: serde_json::Value,
    /// Due time in `Time::elapsed_secs`.
    pub due: f32,
}

/// Walk up from `entity` to the nearest self-or-ancestor with a
/// `SceneNodeId` (picked mesh children edit their owning node).
pub fn resolve_node_target(
    entity: Entity,
    nodes: &Query<(Entity, &scene::SceneNodeId)>,
    parents: &Query<&ChildOf>,
) -> Option<Entity> {
    let mut cur = entity;
    loop {
        if nodes.contains(cur) {
            return Some(cur);
        }
        cur = parents.get(cur).ok()?.parent();
    }
}

/// scene_id string of the currently selected outliner node.
pub fn selected_scene_id(app: &App) -> Option<String> {
    let sel = app.selected?;
    find_outliner(&app.outliner, sel).and_then(|n| n.extra_str("scene_id"))
}

/// Find an outliner node by stable scene_id (selection restore after a
/// server-triggered model reload).
pub fn find_outliner_by_scene_id(
    nodes: &[OutlinerNode],
    scene_id: &str,
) -> Option<Entity> {
    for n in nodes {
        if n.extra_str("scene_id").as_deref() == Some(scene_id) {
            return Some(n.entity);
        }
        if let Some(found) = find_outliner_by_scene_id(&n.children, scene_id) {
            return Some(found);
        }
    }
    None
}

/// Send a queued transform edit once the debounce window has elapsed.
pub fn transform_debounce(time: Res<Time>, mut app: ResMut<App>, api: Res<Api>) {
    let Some(pw) = &app.pending_write else { return };
    if time.elapsed_secs() < pw.due {
        return;
    }
    let body = pw.body.clone();
    app.pending_write = None;
    let _ = api.tx.send(ApiRequest::SetTransform { body });
    app.status = "saving transform…".into();
}

#[derive(Resource, Default)]
pub struct App {
    pub status: String,
    pub toasts: Vec<(String, f64)>, // (text, seconds remaining)
    pub server_up: Option<bool>,
    pub projects: Option<ProjectNode>,
    pub photos: Vec<PhotoMeta>,
    pub videos: Vec<VideoMeta>,
    pub annotations: Vec<Annotation>,
    pub scan: ScanStatus,
    pub scan_poll_due: f64, // next scheduled GET /api/scan (elapsed secs)
    pub outliner: Vec<OutlinerNode>,
    pub selected: Option<Entity>,
    pub scan_form: ScanForm,
    pub model_url: Option<String>,
    pub model_label: String,
    pub show_features: bool,
    /// Pending transform edit, sent via POST /api/transform after the
    /// debounce window (see `transform_debounce`).
    pub pending_write: Option<PendingWrite>,
    /// Editing buffer of the transform panel (rebuilt on selection change).
    pub xf_edit: Option<XfEdit>,
    /// scene_id to re-select after a server-triggered model reload.
    pub restore_scene_id: Option<String>,
}

/// Find a node by entity anywhere in the outliner tree.
pub fn find_outliner<'a>(nodes: &'a [OutlinerNode], sel: Entity) -> Option<&'a OutlinerNode> {
    for n in nodes {
        if n.entity == sel {
            return Some(n);
        }
        if let Some(found) = find_outliner(&n.children, sel) {
            return Some(found);
        }
    }
    None
}

/// Process queued API events; drive follow-up requests.
pub fn process_api_events(
    mut events: ResMut<ApiEvents>,
    mut app: ResMut<App>,
    mut persist: ResMut<Persist>,
    api: Res<Api>,
    mut load_writer: MessageWriter<crate::scene::LoadModel>,
    time: Res<Time>,
) {
    while let Some(ev) = events.0.pop_front() {
        match ev {
            api::ApiEvent::Projects(tree) => {
                app.projects = Some(tree);
            }
            api::ApiEvent::Photos(photos) => {
                app.photos = photos;
            }
            api::ApiEvent::Videos(videos) => {
                app.videos = videos;
            }
            api::ApiEvent::Annotations(list) => {
                app.annotations = list;
            }
            api::ApiEvent::ScanStatus(st) => {
                app.scan = st;
            }
            api::ApiEvent::Model { url, bytes } => {
                app.model_url = Some(url.clone());
                app.model_label = label_from_url(&url);
                load_writer.write(crate::scene::LoadModel { url, bytes });
                persist.data.last_model = Some(LastModel {
                    url: app.model_url.clone().unwrap_or_default(),
                    label: app.model_label.clone(),
                });
                persist.mark_dirty();
                app.status = format!("loaded {}", app.model_label);
            }
            api::ApiEvent::Sse(kind) => match kind {
                SseKind::Changed => {
                    // The live scene changed: reload whatever we have open.
                    if let Some(url) = app.model_url.clone() {
                        // Keep the selection across the reload.
                        app.restore_scene_id = selected_scene_id(&app);
                        let _ = api.tx.send(ApiRequest::FetchModel { url });
                        app.status = "server change — reloading".into();
                    }
                }
                SseKind::Photos => {
                    let _ = api.tx.send(ApiRequest::FetchPhotos);
                }
                SseKind::Videos => {
                    let _ = api.tx.send(ApiRequest::FetchVideos);
                }
                SseKind::Annotations => {
                    let _ = api.tx.send(ApiRequest::FetchAnnotations);
                }
            },
            api::ApiEvent::ServerUp(up) => {
                app.server_up = Some(up);
                if up {
                    app.status = "connected".into();
                } else {
                    app.status = "reconnecting…".into();
                }
            }
            api::ApiEvent::Toast(m) => {
                app.toasts.push((m, 2.6));
            }
            api::ApiEvent::Error(m) => {
                app.toasts.push((m, 4.0));
            }
        }
    }
    // scan status polling while a scan runs (1s cadence)
    if app.scan.running && time.elapsed_secs_f64() >= app.scan_poll_due {
        app.scan_poll_due = time.elapsed_secs_f64() + 1.0;
        let _ = api.tx.send(ApiRequest::FetchScanStatus);
    }
}

fn label_from_url(url: &str) -> String {
    url.rsplit('/').next().unwrap_or(url).trim_end_matches(".glb").to_string()
}

/// Expire toasts.
pub fn tick_toasts(mut app: ResMut<App>, time: Res<Time>) {
    let dt = time.delta_secs_f64();
    app.toasts.retain_mut(|(_, secs)| {
        *secs -= dt;
        *secs > 0.0
    });
}

/// Startup: initial fetches and restore-the-last-model (falling back to
/// the live scene, as the web viewer does).
pub fn initial_fetch(api: Res<Api>, persist: Res<Persist>, mut app: ResMut<App>) {
    app.status = "connecting…".into();
    let _ = api.tx.send(ApiRequest::FetchProjects);
    let _ = api.tx.send(ApiRequest::FetchPhotos);
    let _ = api.tx.send(ApiRequest::FetchVideos);
    let url = match &persist.data.last_model {
        Some(last) => last.url.clone(),
        None => "/api/scene.glb".to_string(), // live scene fallback
    };
    let _ = api.tx.send(ApiRequest::FetchModel { url });
}
