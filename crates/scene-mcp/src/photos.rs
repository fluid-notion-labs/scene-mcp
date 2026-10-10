//! Reference photos uploaded from the viewer. Photos live in scene-api
//! (`POST /api/photos`); these helpers list them and fetch the bytes, so
//! the `get_viewer_photos` / `get_viewer_photo` tools hand the agent the
//! same reference images the user has placed in the viewer.

use base64::Engine as _;
use serde::Deserialize;

use crate::http::{api_base, http_delete, http_get_bytes, http_get_text, http_put_json};
use serde::Serialize;

#[derive(Deserialize)]
struct PhotoMeta {
    id: u32,
    name: String,
    mime: String,
    bytes: usize,
    camera: Option<CameraPose>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CameraPose {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub fov: f32,
}

#[derive(Deserialize)]
struct PhotosResponse {
    photos: Vec<PhotoMeta>,
}

fn require_base() -> Result<String, String> {
    api_base().ok_or_else(|| {
        "no scene-api URL configured (set SCENE_API_BASE or SCENE_API_URL)".to_string()
    })
}

/// Render the photo list for the `get_viewer_photos` tool.
pub fn list() -> String {
    let base = match require_base() {
        Ok(base) => base,
        Err(e) => return e,
    };
    let body = match http_get_text(&format!("{base}/api/photos")) {
        Ok(body) => body,
        Err(e) => return format!("fetching photo list failed: {e}"),
    };
    let resp: PhotosResponse = match serde_json::from_str(&body) {
        Ok(resp) => resp,
        Err(e) => return format!("parsing photo list failed: {e}"),
    };
    if resp.photos.is_empty() {
        return "No photos uploaded yet. The user can add reference pictures \
                with the \u{1f4f7} Picture button in the viewer."
            .into();
    }
    let mut out = format!("{} photo(s):\n", resp.photos.len());
    for p in &resp.photos {
        let cam = match &p.camera {
            Some(c) => format!(" camera set (pos {:?} → target {:?}, fov {:.0})", c.position, c.target, c.fov),
            None => String::new(),
        };
        out.push_str(&format!(
            "  #{} {} ({} , {} KB){}\n",
            p.id,
            p.name,
            p.mime,
            p.bytes / 1024,
            cam,
        ));
    }
    out.push_str(&format!(
        "\nSet a guessed camera pose with set_photo_camera {{id, position, target, fov?}}: \n\
         position = where the camera was in scene metres, target = what it \n\
         was looking at, fov = vertical degrees (default 50). The viewer \n\
         shows each posed photo as a camera frustum with the image attached."
    ));
    out
}

/// Fetch one photo as (base64 data, mime type) for an image content block.
pub fn fetch(id: u32) -> Result<(String, String), String> {
    let base = require_base()?;
    let bytes = http_get_bytes(&format!("{base}/api/photos/{id}"))?;
    if bytes.len() > 20 * 1024 * 1024 {
        return Err(format!("photo #{id} too large to return: {} bytes", bytes.len()));
    }
    // The body is raw image bytes; recover the mime from the metadata list.
    let mime = match http_get_text(&format!("{base}/api/photos")) {
        Ok(body) => serde_json::from_str::<PhotosResponse>(&body)
            .ok()
            .and_then(|r| r.photos.into_iter().find(|p| p.id == id))
            .map(|p| p.mime)
            .unwrap_or_else(|| "image/png".into()),
        Err(_) => "image/png".into(),
    };
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok((data, mime))
}

/// Store an estimated camera pose for one photo (agent's guess from
/// viewing the image). The viewer renders it as a frustum + image plane.
pub fn set_camera(id: u32, position: [f32; 3], target: [f32; 3], fov: Option<f32>) -> Result<(), String> {
    let base = require_base()?;
    let body = serde_json::to_vec(&serde_json::json!({
        "position": position,
        "target": target,
        "fov": fov,
    }))
    .map_err(|e| e.to_string())?;
    http_put_json(&format!("{base}/api/photos/{id}/camera"), &body)
        .map(|_| ())
        .map_err(|e| format!("setting camera pose failed: {e}"))
}

/// Remove a photo's camera pose.
pub fn clear_camera(id: u32) -> Result<(), String> {
    let base = require_base()?;
    http_delete(&format!("{base}/api/photos/{id}/camera"))
        .map(|_| ())
        .map_err(|e| format!("clearing camera pose failed: {e}"))
}
