//! Web (wasm32) transport: browser `fetch` for requests, `EventSource`
//! for SSE. There are no background threads on wasm — requests are
//! drained from the channel by `dispatch_requests` each frame and
//! executed as `spawn_local` async tasks, which push results back into
//! the same mpsc channel the native worker thread uses. Wire formats
//! are identical to api_native.rs (photos even use the same data_url
//! JSON body, so /api/photos needs no web-specific endpoint).

use crate::api::{
    err, guess_mime, normalize, parse_list, sse_kind, urlencode, Api, ApiEvent, ApiRequest,
    ScanStatus,
};
use base64::Engine;
use bevy::prelude::*;
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{window, EventSource, Request, RequestInit, RequestMode, Response};

/// Same contract as api_native::spawn: one Api handle, no blocking calls
/// after return.
pub fn spawn(base_url: &str) -> Api {
    let (tx_req, rx_req) = mpsc::channel::<ApiRequest>();
    let (tx_ev, rx_ev) = mpsc::channel::<ApiEvent>();
    let base = base_url.trim_end_matches('/').to_string();

    if let Err(e) = start_sse(&base, tx_ev.clone()) {
        let _ = tx_ev.send(ApiEvent::Error(format!("SSE unavailable: {e:?}")));
    }

    Api {
        tx: tx_req,
        rx: Mutex::new(rx_ev),
        base: base.clone(),
        rx_req: Mutex::new(rx_req),
        tx_ev,
    }
}

/// Per-frame system (Update): drain pending requests and run each as an
/// async fetch task. Called from main.rs on wasm builds.
pub fn dispatch_requests(api: Res<Api>) {
    while let Some(req) = api.try_recv_request() {
        let tx = api.tx_ev.clone();
        let base = api.base.clone();
        spawn_local(async move {
            for ev in handle(&base, req).await {
                let _ = tx.send(ev);
            }
        });
    }
}

// --- SSE ------------------------------------------------------------------

/// The browser's EventSource reconnects automatically, which replaces
/// the native 2-second retry loop. Named events map to SseKind like the
/// native parser does.
fn start_sse(base: &str, tx: Sender<ApiEvent>) -> Result<(), JsValue> {
    let es = EventSource::new(&format!("{base}/api/events"))?;

    let tx_open = tx.clone();
    let onopen = Closure::wrap(Box::new(move || {
        let _ = tx_open.send(ApiEvent::ServerUp(true));
    }) as Box<dyn FnMut()>);
    es.set_onopen(Some(onopen.as_ref().unchecked_ref()));
    onopen.forget();

    let tx_err = tx.clone();
    let onerror = Closure::wrap(Box::new(move || {
        // Fires on every failed reconnect attempt; state.rs treats this
        // as a boolean so repeats are harmless.
        let _ = tx_err.send(ApiEvent::ServerUp(false));
    }) as Box<dyn FnMut()>);
    es.set_onerror(Some(onerror.as_ref().unchecked_ref()));
    onerror.forget();

    for name in ["changed", "photos", "videos", "annotations"] {
        let kind_tx = tx.clone();
        let kind = sse_kind(name);
        let cb = Closure::wrap(Box::new(move |_event: web_sys::Event| {
            if let Some(kind) = kind {
                let _ = kind_tx.send(ApiEvent::Sse(kind));
            }
        }) as Box<dyn FnMut(web_sys::Event)>);
        es.add_event_listener_with_callback(name, cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    Ok(())
}

// --- request handling -----------------------------------------------------

enum Body {
    Json(serde_json::Value),
    Bytes(Vec<u8>),
}

async fn request(base: &str, method: &str, path: &str, body: Option<Body>) -> Result<Vec<u8>, String> {
    let opts = RequestInit::new();
    opts.set_method(method);
    opts.set_mode(RequestMode::SameOrigin);
    let content_type = match &body {
        Some(Body::Json(v)) => {
            opts.set_body(&JsValue::from_str(&v.to_string()));
            Some("application/json")
        }
        Some(Body::Bytes(b)) => {
            opts.set_body(&js_sys::Uint8Array::from(b.as_slice()).into());
            Some("application/octet-stream")
        }
        None => None,
    };
    let window = window().ok_or("no window")?;
    let req = Request::new_with_str_and_init(&format!("{base}{path}"), &opts)
        .map_err(|e| format!("{path}: request init failed: {e:?}"))?;
    if let Some(ct) = content_type {
        req.headers()
            .set("Content-Type", ct)
            .map_err(|e| format!("{path}: header failed: {e:?}"))?;
    }
    let resp_value = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(|e| format!("{path}: fetch failed: {e:?}"))?;
    let resp: Response = resp_value
        .dyn_into()
        .map_err(|_| format!("{path}: not a Response"))?;
    let status = resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("{path}: HTTP {status}"));
    }
    let buf = JsFuture::from(
        resp.array_buffer()
            .map_err(|e| format!("{path}: body unavailable: {e:?}"))?,
    )
    .await
    .map_err(|e| format!("{path}: body read failed: {e:?}"))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}

async fn fetch_json(base: &str, path: &str) -> Result<serde_json::Value, String> {
    let bytes = request(base, "GET", path, None).await?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{path}: bad JSON: {e}"))
}

/// GET a JSON endpoint and pull an array out of a wrapper field.
async fn fetch_json_field(
    base: &str,
    path: &str,
    field: &str,
) -> Result<Vec<serde_json::Value>, String> {
    let v = fetch_json(base, path).await?;
    match v.get(field).and_then(|f| f.as_array()) {
        Some(arr) => Ok(arr.clone()),
        None => Err(format!("{path}: missing '{field}' array")),
    }
}

async fn handle(base: &str, req: ApiRequest) -> Vec<ApiEvent> {
    match req {
        ApiRequest::FetchProjects => {
            match fetch_json(base, "/api/projects").await {
                Ok(v) => vec![ApiEvent::Projects(serde_json::from_value(v).unwrap_or_default())],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchPhotos => {
            match fetch_json_field(base, "/api/photos", "photos").await {
                Ok(v) => vec![ApiEvent::Photos(parse_list(v))],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchVideos => {
            match fetch_json_field(base, "/api/videos", "videos").await {
                Ok(v) => vec![ApiEvent::Videos(parse_list(v))],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchAnnotations => {
            // The endpoint returns a bare array; accept the wrapped form
            // too in case the server grows one.
            let result = fetch_json(base, "/api/annotations").await.and_then(|v| match v {
                serde_json::Value::Array(arr) => Ok(arr),
                ref other => other
                    .get("annotations")
                    .and_then(|f| f.as_array().cloned())
                    .ok_or_else(|| "missing 'annotations' array".to_string()),
            });
            match result {
                Ok(v) => vec![ApiEvent::Annotations(parse_list(v))],
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchScanStatus => {
            match fetch_json(base, "/api/scan").await {
                Ok(v) => {
                    let st: ScanStatus = serde_json::from_value(v).unwrap_or_default();
                    vec![ApiEvent::ScanStatus(st)]
                }
                Err(e) => err(e),
            }
        }
        ApiRequest::FetchModel { url } => {
            let full = format!("{}{}", normalize(url.clone()), "");
            match request(base, "GET", &full, None).await {
                Ok(bytes) => vec![ApiEvent::Model { url, bytes }],
                Err(e) => err(format!("model download failed: {e}")),
            }
        }
        ApiRequest::UploadPhotos { files } => {
            let mut events = Vec::new();
            let mut ok = 0usize;
            for (name, bytes) in files {
                let mime = guess_mime(&name);
                let data_url = format!(
                    "data:{mime};base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&bytes)
                );
                let body = serde_json::json!({ "name": name, "data_url": data_url });
                match request(base, "POST", "/api/photos", Some(Body::Json(body))).await {
                    Ok(_) => ok += 1,
                    Err(e) => events.push(ApiEvent::Error(format!(
                        "photo upload failed ({name}): {e}"
                    ))),
                }
            }
            events.push(ApiEvent::Toast(format!("{ok} photos uploaded")));
            events
        }
        ApiRequest::UploadVideos { files } => {
            let mut events = Vec::new();
            let mut ok = 0usize;
            for (name, bytes) in files {
                let url = format!("/api/videos?name={}", urlencode(&name));
                match request(base, "POST", &url, Some(Body::Bytes(bytes))).await {
                    Ok(_) => ok += 1,
                    Err(e) => events.push(ApiEvent::Error(format!(
                        "video upload failed ({name}): {e}"
                    ))),
                }
            }
            events.push(ApiEvent::Toast(format!("{ok} videos uploaded")));
            events
        }
        ApiRequest::DeletePhoto(id) => {
            match request(base, "DELETE", &format!("/api/photos/{id}"), None).await {
                Ok(_) => vec![ApiEvent::Toast(format!("photo #{id} deleted"))],
                Err(e) => err(format!("photo delete failed: {e}")),
            }
        }
        ApiRequest::DeleteVideo(id) => {
            match request(base, "DELETE", &format!("/api/videos/{id}"), None).await {
                Ok(_) => vec![ApiEvent::Toast(format!("video #{id} deleted"))],
                Err(e) => err(format!("video delete failed: {e}")),
            }
        }
        ApiRequest::Tombstone { url } => {
            let body = serde_json::json!({ "url": url, "disabled": true });
            match request(base, "POST", "/api/projects/tombstone", Some(Body::Json(body))).await {
                Ok(_) => vec![ApiEvent::Toast("tombstoned".into())],
                Err(e) => err(format!("tombstone failed: {e}")),
            }
        }
        ApiRequest::SetTransform { body } => {
            match request(base, "POST", "/api/transform", Some(Body::Json(body))).await {
                Ok(_) => vec![], // SSE `changed` will reload the model
                Err(e) => err(format!("transform save failed: {e}")),
            }
        }
        ApiRequest::ScanRun(body) => {
            match request(base, "POST", "/api/scan", Some(Body::Json(body))).await {
                Ok(_) => vec![
                    ApiEvent::Toast("scan starting".into()),
                    ApiEvent::ScanStatus(ScanStatus {
                        running: true,
                        mode: String::new(),
                        progress: "starting".into(),
                    }),
                ],
                Err(e) => err(format!("scan failed: {e}")),
            }
        }
        ApiRequest::ScanStop => {
            if let Err(e) = request(base, "DELETE", "/api/scan", None).await {
                return err(format!("scan stop failed: {e}"));
            }
            vec![ApiEvent::Toast("stop requested".into())]
        }
        ApiRequest::ClearAnnotations => {
            if let Err(e) = request(base, "DELETE", "/api/annotations", None).await {
                return err(format!("clear annotations failed: {e}"));
            }
            vec![]
        }
    }
}
