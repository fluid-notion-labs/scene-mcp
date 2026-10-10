//! scene-api — local HTTP API over a scene. The browser viewer (and the
//! planned Bevy client) talks to this instead of stdio. Deliberately
//! thin: handlers only translate between HTTP and core operations so the
//! surface can move to a Cloudflare Worker later (scene-core is
//! wasm-friendly; the Worker would own transport, same split as rmcp).

pub mod sample;

use std::sync::RwLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, options, put};
use axum::Router;
use scene_core::Scene;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use tokio_stream::StreamExt;
use tower_http::services::ServeDir;

pub const DEFAULT_ADDR: &str = "127.0.0.1:8787";

/// Shared scene state (clonable handle; handlers share one scene).
/// `version` increments on every scene replacement; SSE clients watch it
/// to know when to re-fetch.
#[derive(Clone)]
pub struct AppState {
    scene: Arc<RwLock<Scene>>,
    version: Arc<tokio::sync::watch::Sender<u64>>,
    logs: Arc<Mutex<LogBuffer>>,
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
        AppState {
            scene: Default::default(),
            version: Arc::new(version),
            logs: Default::default(),
        }
    }
}

impl AppState {
    pub fn new(scene: Scene) -> Self {
        AppState {
            scene: Arc::new(RwLock::new(scene)),
            version: Arc::new({
                let (tx, _) = tokio::sync::watch::channel(0);
                tx
            }),
            logs: Default::default(),
        }
    }
}

/// Static dirs (viewer/, fixtures/). Relative paths assume the process
/// runs from the repo root; fall back to the workspace source tree so
/// `cargo run` works from anywhere.
fn static_dir(name: &str) -> ServeDir {
    let rel = std::path::Path::new(name);
    let path = if rel.is_dir() {
        rel.to_path_buf()
    } else {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../")
            .join(name)
    };
    ServeDir::new(path)
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::temporary("/viewer/") }))
        .route("/health", get(health))
        .route("/api/tree", get(tree))
        .route("/api/bom", get(bom))
        .route("/api/scene.glb", get(scene_glb))
        .route("/api/scene", put(put_scene).post(put_scene))
        .route("/api/events", get(events))
        .route("/api/log", get(get_logs).post(post_logs))
        .route("/api/scene", options(cors_ok))
        .nest_service("/viewer", static_dir("viewer"))
        .nest_service("/fixtures", static_dir("fixtures"))
        .layer(middleware::from_fn(cors))
        .with_state(state)
}

// --- handlers ------------------------------------------------------------

async fn health() -> &'static str {
    "ok"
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

async fn get_logs(State(state): State<AppState>, axum::extract::Query(q): axum::extract::Query<LogsQuery>) -> Response {
    let entries = state.logs.lock().expect("log lock").after(q.after.unwrap_or(0));
    tracing::trace!(count = entries.len(), "serving viewer logs");
    axum::Json(serde_json::json!({ "entries": entries })).into_response()
}

/// Server-sent events: one message per scene change (`data: <version>`).
/// The initial value is sent on subscribe, so a client that connects gets
/// one sync event immediately.
async fn events(State(state): State<AppState>) -> Response {
    let initial = *state.version.borrow();
    tracing::debug!(initial, "SSE subscriber connected");
    let stream = tokio_stream::wrappers::WatchStream::new(state.version.subscribe());
    let body = Body::from_stream(stream.map(|v| {
        Ok::<_, Infallible>(
            bytes::Bytes::from(format!("event: changed\ndata: {v}\n\n")),
        )
    }));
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

/// Content-type headers are unreliable across clients, so sniff: a
/// serialised `Scene` is JSON (starts with `{`); a GLB starts with the
/// binary "glTF" magic.
fn body_is_json(body: &[u8]) -> bool {
    body.first() == Some(&b'{')
}

fn bad_request(e: impl std::fmt::Display) -> Response {
    (StatusCode::BAD_REQUEST, format!("{e}")).into_response()
}

fn internal(e: impl std::fmt::Display) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response()
}

async fn cors(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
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

