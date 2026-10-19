//! Meshy REST backend for generative massing.
//!
//! Unlike Tripo there is no upload step: images go inline as base64 data
//! URIs in the task body. Flow: `POST /openapi/v1/multi-image-to-3d`
//! (1–4 images; single image uses `/openapi/v1/image-to-3d`) → poll
//! `GET /openapi/v1/{...}/{task_id}` until `SUCCEEDED` → download
//! `model_urls.glb`.
//!
//! Docs: docs.meshy.ai (Image to 3D / Multi Image to 3D). Base URL
//! `https://api.meshy.ai`. Auth: `Authorization: Bearer <key>`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::glb_info;
use crate::{Availability, GenInput, GenOptions, GenOutput, GenProvider};

pub const DEFAULT_BASE_URL: &str = "https://api.meshy.ai";
pub const DEFAULT_MODEL_VERSION: &str = "latest";

pub struct MeshyProvider {
    pub api_key: Option<String>,
    pub base_url: String,
    pub poll_interval: Duration,
    pub timeout: Duration,
}

impl Default for MeshyProvider {
    fn default() -> Self {
        MeshyProvider {
            api_key: std::env::var("MESHY_API_KEY").ok(),
            base_url: DEFAULT_BASE_URL.to_string(),
            poll_interval: Duration::from_secs(5),
            timeout: Duration::from_secs(900),
        }
    }
}

impl MeshyProvider {
    fn key(&self) -> Result<&str> {
        self.api_key
            .as_deref()
            .ok_or(Error::NoApiKey("MESHY_API_KEY"))
    }

    fn post_json(&self, path: &str, body: Value) -> Result<Value> {
        let url = format!("{}{}", self.base_url, path);
        let resp = ureq::post(&url)
            .set("Authorization", &format!("Bearer {}", self.key()?))
            .send_json(body)
            .map_err(|e| Error::Http(format!("{path}: {e}")))?;
        resp.into_json()
            .map_err(|e| Error::Http(format!("{path}: {e}")))
    }

    fn get_json(&self, path: &str) -> Result<Value> {
        let url = format!("{}{}", self.base_url, path);
        let resp = ureq::get(&url)
            .set("Authorization", &format!("Bearer {}", self.key()?))
            .call()
            .map_err(|e| Error::Http(format!("{path}: {e}")))?;
        resp.into_json()
            .map_err(|e| Error::Http(format!("{path}: {e}")))
    }

    /// Image as a base64 data URI (Meshy accepts URL or data URI inline).
    fn data_uri(path: &std::path::Path) -> Result<String> {
        let bytes = std::fs::read(path)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_else(|| "jpg".into());
        let mime = match ext.as_str() {
            "png" => "image/png",
            "webp" => "image/webp",
            _ => "image/jpeg",
        };
        Ok(format!("data:{mime};base64,{}", b64(&bytes)))
    }

    /// One status query for an existing task (used by `scene-gen status`).
    pub fn query_task(&self, path: &str, task_id: &str) -> Result<Value> {
        self.get_json(&format!("{path}/{task_id}"))
    }

    fn poll_task(&self, path: &str, task_id: &str) -> Result<Value> {
        let started = Instant::now();
        let mut last_line = String::new();
        loop {
            let v = self.get_json(&format!("{path}/{task_id}"))?;
            let status = v.get("status").and_then(Value::as_str).unwrap_or("?");
            let progress = v.get("progress").and_then(Value::as_u64);
            let elapsed = started.elapsed().as_secs();
            let line = match progress {
                Some(p) => format!("task {task_id}: {status} {p}% ({elapsed}s)"),
                None => format!("task {task_id}: {status} ({elapsed}s)"),
            };
            if line != last_line && status != "SUCCEEDED" {
                println!("{line}");
                let _ = std::io::Write::flush(&mut std::io::stdout());
                last_line = line;
            }
            match status {
                "SUCCEEDED" => return Ok(v),
                "FAILED" | "EXPIRED" | "CANCELED" => {
                    let reason = v
                        .get("task_error")
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| status.to_string());
                    return Err(Error::TaskFailed(task_id.to_string(), reason));
                }
                _ => {}
            }
            if started.elapsed() > self.timeout {
                return Err(Error::Timeout(
                    task_id.to_string(),
                    self.timeout.as_secs(),
                    status.into(),
                ));
            }
            std::thread::sleep(self.poll_interval);
        }
    }
}

impl GenProvider for MeshyProvider {
    fn probe(&self) -> Availability {
        match self.key() {
            Ok(_) => Availability::Available,
            Err(Error::NoApiKey(name)) => Availability::Missing(format!("{name} not set")),
            Err(e) => Availability::Missing(e.to_string()),
        }
    }

    fn massing(&self, input: &GenInput, opts: &GenOptions) -> Result<GenOutput> {
        if input.images.is_empty() {
            return Err(Error::NoImages);
        }
        if input.images.len() > 4 {
            return Err(Error::TooManyForMultiview);
        }
        let model = opts
            .model_version
            .clone()
            .unwrap_or_else(|| DEFAULT_MODEL_VERSION.to_string());

        let uris: Vec<String> = input
            .images
            .iter()
            .map(|p| Self::data_uri(p))
            .collect::<Result<_>>()?;

        let (create_path, body) = if uris.len() == 1 {
            (
                "/openapi/v1/image-to-3d",
                json!({
                    "image_url": uris[0],
                    "ai_model": model,
                    "should_texture": opts.texture,
                    "texture_resolution": opts.texture_quality.clone().unwrap_or_else(|| "2k".into()),
                }),
            )
        } else {
            (
                "/openapi/v1/multi-image-to-3d",
                json!({
                    "image_urls": uris,
                    "ai_model": model,
                    "should_texture": opts.texture,
                    "texture_resolution": opts.texture_quality.clone().unwrap_or_else(|| "2k".into()),
                }),
            )
        };

        let created = self.post_json(create_path, body)?;
        let task_id = created
            .get("result")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Api(format!("{create_path}: no result id: {created}")))?
            .to_string();

        // Journal the task before polling: a killed CLI must not lose a
        // billed task id (`scene-gen status` picks it up from here).
        let image_paths: Vec<String> = input
            .images
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        let kind = if uris.len() == 1 { "image" } else { "multi-image" };
        if let Err(e) = crate::journal::record("meshy", &task_id, kind, &image_paths) {
            eprintln!("warning: could not record task journal: {e}");
        }
        println!("task:      {task_id}");
        let _ = std::io::Write::flush(&mut std::io::stdout());

        let done = self.poll_task(create_path, &task_id)?;
        let credits = done.get("credits_consumed").and_then(Value::as_f64);
        let out_url = done
            .pointer("/model_urls/glb")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Api(format!("task {task_id}: no glb in model_urls")))?;

        let out_path = PathBuf::from(format!("meshy-{}.glb", &task_id[..task_id.len().min(12)]));
        let resp = ureq::get(out_url)
            .call()
            .map_err(|e| Error::Http(format!("download: {e}")))?;
        let mut bytes = Vec::new();
        resp.into_reader().read_to_end(&mut bytes)?;
        std::fs::write(&out_path, &bytes)?;

        let dims = glb_info::glb_dims(&out_path).ok();
        let suggested_scale = match (opts.footprint, dims) {
            (Some(fp), Some(d)) => Some(glb_info::suggested_scale(d, fp)),
            _ => None,
        };

        Ok(GenOutput {
            glb_path: out_path,
            task_id,
            credits_consumed: credits,
            dims,
            suggested_scale,
        })
    }
}

/// Standard base64 without pulling a crate.
fn b64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_known_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foob"), "Zm9vYg==");
        assert_eq!(b64(b"fooba"), "Zm9vYmE=");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
    }
}
