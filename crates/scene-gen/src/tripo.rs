//! Tripo (Vulture) V3 REST backend for generative massing.
//!
//! Flow: upload images (`POST /v3/files`, multipart) → submit
//! `multiview-to-model` (4-slot `[front, left, back, right]`, ≥2 views)
//! or `image-to-model` for a single image → poll `GET /v3/tasks/{id}` →
//! download the output GLB (`pbr_model` preferred).
//!
//! Docs: developers.tripo3d.ai (V3; V2 retired Nov 1 2026). Base URL
//! `https://openapi.tripo3d.ai/v3`. Auth: `Authorization: Bearer <key>`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::glb_info;
use crate::{Availability, GenInput, GenOptions, GenOutput, GenProvider};

pub const DEFAULT_BASE_URL: &str = "https://openapi.tripo3d.ai/v3";
pub const DEFAULT_MODEL_VERSION: &str = "v3.1-20260211";

pub struct TripoProvider {
    pub api_key: Option<String>,
    pub base_url: String,
    /// Poll interval and overall deadline for task completion.
    pub poll_interval: Duration,
    pub timeout: Duration,
}

impl Default for TripoProvider {
    fn default() -> Self {
        TripoProvider {
            api_key: std::env::var("TRIPO_API_KEY").ok(),
            base_url: DEFAULT_BASE_URL.to_string(),
            poll_interval: Duration::from_secs(3),
            timeout: Duration::from_secs(600),
        }
    }
}

impl TripoProvider {
    fn key(&self) -> Result<&str> {
        self.api_key
            .as_deref()
            .ok_or(Error::NoApiKey("TRIPO_API_KEY"))
    }

    fn post_json(&self, path: &str, body: Value) -> Result<Value> {
        let url = format!("{}{}", self.base_url, path);
        let resp = ureq::post(&url)
            .set("Authorization", &format!("Bearer {}", self.key()?))
            .send_json(body)
            .map_err(|e| Error::Http(format!("{path}: {e}")))?;
        parse_envelope(resp.into_json().map_err(|e| Error::Http(format!("{path}: {e}")))?, path)
    }

    fn get_json(&self, path: &str) -> Result<Value> {
        let url = format!("{}{}", self.base_url, path);
        let resp = ureq::get(&url)
            .set("Authorization", &format!("Bearer {}", self.key()?))
            .call()
            .map_err(|e| Error::Http(format!("{path}: {e}")))?;
        parse_envelope(resp.into_json().map_err(|e| Error::Http(format!("{path}: {e}")))?, path)
    }

    fn upload(&self, path: &std::path::Path) -> Result<String> {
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
        let boundary = "scene-gen-boundary-7f3a9c";
        let mut body = Vec::with_capacity(bytes.len() + 256);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"input.{ext}\"\r\nContent-Type: {mime}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let url = format!("{}/files", self.base_url);
        let resp = ureq::post(&url)
            .set("Authorization", &format!("Bearer {}", self.key()?))
            .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..])
            .map_err(|e| Error::Http(format!("/files: {e}")))?;
        let v = parse_envelope(
            resp.into_json().map_err(|e| Error::Http(format!("/files: {e}")))?,
            "/files",
        )?;
        v.pointer("/file_token")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Api(format!("/files: no file_token in {}", v)))
    }

    fn poll_task(&self, task_id: &str) -> Result<Value> {
        let started = Instant::now();
        loop {
            let v = self.get_json(&format!("/tasks/{task_id}"))?;
            let status = v.get("status").and_then(Value::as_str).unwrap_or("?");
            match status {
                "success" => return Ok(v),
                "failed" | "cancelled" => {
                    return Err(Error::TaskFailed(task_id.to_string(), status.to_string()))
                }
                _ => {}
            }
            if started.elapsed() > self.timeout {
                return Err(Error::Timeout(task_id.to_string(), self.timeout.as_secs(), status.into()));
            }
            std::thread::sleep(self.poll_interval);
        }
    }
}

/// V3 responses wrap payloads directly (no `data` envelope): fields like
/// `task_id`, `status`, `output` are top-level. Tolerate a `data` envelope
/// too, in case of gateway variations.
fn parse_envelope(v: Value, path: &str) -> Result<Value> {
    if let Some(code) = v.get("code").and_then(Value::as_i64) {
        if code != 0 {
            return Err(Error::Api(format!("{path}: code {code}: {}", v)));
        }
    }
    Ok(v.get("data").cloned().unwrap_or(v))
}

impl GenProvider for TripoProvider {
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
        let model_version = opts
            .model_version
            .clone()
            .unwrap_or_else(|| DEFAULT_MODEL_VERSION.to_string());

        // Upload all images; remember tokens in submission order.
        let mut tokens = Vec::new();
        for (i, img) in input.images.iter().enumerate() {
            if i >= 4 {
                return Err(Error::TooManyForMultiview);
            }
            tokens.push(self.upload(img)?);
        }

        let task_id = if tokens.len() == 1 {
            // V3 file tokens already look like "file_<uuid>" — pass as-is.
            let body = json!({
                "input": tokens[0],
                "model_version": model_version,
                "texture": opts.texture,
                "texture_quality": opts.texture_quality.clone().unwrap_or_else(|| "standard".into()),
            });
            let v = self.post_json("/generation/image-to-model", body)?;
            task_id_of(&v)?
        } else {
            // 4-slot [front, left, back, right]; missing slots are empty
            // objects; front required; >=2 views enforced by us.
            if tokens.len() > 4 {
                return Err(Error::TooManyForMultiview);
            }
            let mut files: Vec<Value> = Vec::with_capacity(4);
            for t in &tokens {
                files.push(json!({ "type": "jpg", "file_token": t }));
            }
            for _ in tokens.len()..4 {
                files.push(json!({}));
            }
            let body = json!({
                "model_version": model_version,
                "files": files,
                "texture": opts.texture,
                "texture_quality": opts.texture_quality.clone().unwrap_or_else(|| "standard".into()),
            });
            let v = self.post_json("/generation/multiview-to-model", body)?;
            task_id_of(&v)?
        };

        let done = self.poll_task(&task_id)?;
        let credits = done.get("credits_consumed").and_then(Value::as_f64);
        let out_url = done
            .pointer("/output/pbr_model")
            .or_else(|| done.pointer("/output/model"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Api(format!("task {task_id}: no model url in output")))?;

        let out_path = PathBuf::from(format!("tripo-{task_id}.glb"));
        let resp = ureq::get(out_url).call().map_err(|e| Error::Http(format!("download: {e}")))?;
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

fn task_id_of(v: &Value) -> Result<String> {
    v.get("task_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Api(format!("no task_id in response: {v}")))
}
