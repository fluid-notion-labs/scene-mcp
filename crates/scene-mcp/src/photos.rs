//! Reference photos uploaded from the viewer. Photos live in scene-api
//! (`POST /api/photos`); these helpers list them and fetch the bytes, so
//! the `get_viewer_photos` / `get_viewer_photo` tools hand the agent the
//! same reference images the user has placed in the viewer.

use base64::Engine as _;
use serde::Deserialize;

use crate::http::{api_base, http_get_bytes, http_get_text};

#[derive(Deserialize)]
struct PhotoMeta {
    id: u32,
    name: String,
    mime: String,
    bytes: usize,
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
        out.push_str(&format!(
            "  #{} {} ({} , {} KB)\n",
            p.id,
            p.name,
            p.mime,
            p.bytes / 1024
        ));
    }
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
