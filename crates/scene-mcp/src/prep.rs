//! Image prep tools for generative massing — detection, removal, cropping
//! (docs/image-prep.md, Tier 0).
//!
//! Detection: Cloudflare Workers AI `@cf/moondream/moondream3.1-9B-A2B`,
//! `detect` task. Note: the request MUST set `stream: false` explicitly —
//! omitting it makes the endpoint return an empty result.
//! Cropping / masking: ImageMagick (`convert`, `identify` on PATH).
//! Removal: IOPaint/LaMa via the `scene-iopaint` Docker image (CPU).
//!
//! Keys come from CLOUDFLARE_ACCOUNT_ID / CLOUDFLARE_API_TOKEN, filled
//! from `env/.env` (nearest ancestor directory) if not already set.

use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const MODEL: &str = "@cf/moondream/moondream3.1-9B-A2B";
/// Downscale before sending for detection; boxes are normalized so they
/// map back to the original resolution.
pub const DETECT_MAX: u32 = 1280;
pub const IOPAINT_IMAGE: &str = "scene-iopaint";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Bbox {
    #[serde(rename = "x_min")]
    pub x_min: f64,
    #[serde(rename = "y_min")]
    pub y_min: f64,
    #[serde(rename = "x_max")]
    pub x_max: f64,
    #[serde(rename = "y_max")]
    pub y_max: f64,
}

impl Bbox {
    pub fn area(&self) -> f64 {
        (self.x_max - self.x_min) * (self.y_max - self.y_min)
    }
    /// Grow by `f` of width/height, clamped to [0,1].
    pub fn grown(&self, f: f64) -> Bbox {
        let gx = (self.x_max - self.x_min) * f;
        let gy = (self.y_max - self.y_min) * f;
        Bbox {
            x_min: (self.x_min - gx).max(0.0),
            y_min: (self.y_min - gy).max(0.0),
            x_max: (self.x_max + gx).min(1.0),
            y_max: (self.y_max + gy).min(1.0),
        }
    }
    /// Pixel rect (x, y, w, h) for a given image size.
    pub fn pixels(&self, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let x = (self.x_min * w as f64).round() as u32;
        let y = (self.y_min * h as f64).round() as u32;
        let pw = ((self.x_max - self.x_min) * w as f64).round() as u32;
        let ph = ((self.y_max - self.y_min) * h as f64).round() as u32;
        (x.min(w), y.min(h), pw.min(w - x), ph.min(h - y))
    }
}

/// Minimal .env loader (same as scene-gen): finds `env/.env` in cwd or an
/// ancestor, fills in variables not already set.
pub fn load_dotenv() {
    let mut dir: Option<PathBuf> = std::env::current_dir().ok();
    while let Some(d) = dir {
        let candidate = d.join("env").join(".env");
        if candidate.is_file() {
            if let Ok(content) = std::fs::read_to_string(&candidate) {
                for line in content.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    if let Some((k, v)) = line.split_once('=') {
                        let (k, v) = (k.trim(), v.trim().trim_matches('"').trim_matches('\''));
                        if std::env::var_os(k).is_none() && !k.is_empty() {
                            unsafe { std::env::set_var(k, v) };
                        }
                    }
                }
            }
            return;
        }
        dir = d.parent().map(Path::to_path_buf);
    }
}

pub fn image_size(path: &Path) -> anyhow::Result<(u32, u32)> {
    let out = Command::new("identify")
        .arg("-format")
        .arg("%w %h")
        .arg(path)
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let nums: Vec<&str> = text.split_whitespace().collect();
    if nums.len() < 2 {
        anyhow::bail!("identify failed on {}", path.display());
    }
    Ok((nums[0].parse()?, nums[1].parse()?))
}

/// Run moondream `detect` for one target phrase; returns normalized boxes.
pub fn detect(target: &str, image: &Path) -> anyhow::Result<Vec<Bbox>> {
    load_dotenv();
    let account = std::env::var("CLOUDFLARE_ACCOUNT_ID")
        .map_err(|_| anyhow::anyhow!("CLOUDFLARE_ACCOUNT_ID not set (env/.env)"))?;
    let token = std::env::var("CLOUDFLARE_API_TOKEN")
        .map_err(|_| anyhow::anyhow!("CLOUDFLARE_API_TOKEN not set (env/.env)"))?;

    // downscale for the API call
    let tmp = std::env::temp_dir().join(format!(
        "scene-detect-{}.jpg",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
    ));
    Command::new("convert")
        .args(&[
            image.as_os_str().to_os_string(),
            "-resize".into(),
            format!("{DETECT_MAX}x{DETECT_MAX}>").into(),
            tmp.as_os_str().to_os_string(),
        ])
        .output()?
        .status
        .success()
        .then_some(())
        .ok_or_else(|| anyhow::anyhow!("convert failed (resize for detection)"))?;

    let bytes = std::fs::read(&tmp)?;
    let _ = std::fs::remove_file(&tmp);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let body = json!({
        "task": "detect",
        "stream": false,
        "image": format!("data:image/jpeg;base64,{b64}"),
        "target": target,
    });

    let resp: serde_json::Value = ureq::post(&format!(
        "https://api.cloudflare.com/client/v4/accounts/{account}/ai/run/{MODEL}"
    ))
    .set("Authorization", &format!("Bearer {token}"))
    .send_json(body)?
    .into_json()?;

    if resp.get("errors").and_then(|e| e.as_array()).map(|a| !a.is_empty()) == Some(true) {
        anyhow::bail!("detection API error: {resp}");
    }
    let objects = resp
        .pointer("/result/result/objects")
        .and_then(|o| o.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(serde_json::from_value(serde_json::Value::Array(objects))?)
}

/// Largest-area box, for "the subject".
pub fn largest(boxes: &[Bbox]) -> Option<Bbox> {
    boxes.iter().copied().max_by(|a, b| a.area().total_cmp(&b.area()))
}

/// Crop to a pixel rect, writing `out`.
pub fn crop(image: &Path, rect: (u32, u32, u32, u32), out: &Path) -> anyhow::Result<()> {
    let (x, y, w, h) = rect;
    let ok = Command::new("convert")
        .args(&[
            image.as_os_str().to_os_string(),
            "-crop".into(),
            format!("{w}x{h}+{x}+{y}").into(),
            "+repage".into(),
            "-quality".into(),
            "92".into(),
            out.as_os_str().to_os_string(),
        ])
        .output()?
        .status
        .success();
    if ok {
        Ok(())
    } else {
        Err(anyhow::anyhow!("convert failed (crop)"))
    }
}

/// Build a removal mask (white boxes on black, image-sized).
pub fn make_mask(image: &Path, boxes: &[Bbox], out: &Path) -> anyhow::Result<()> {
    let (w, h) = image_size(image)?;
    let mut args: Vec<String> = vec![
        "-size".into(),
        format!("{w}x{h}"),
        "xc:black".into(),
    ];
    for b in boxes {
        let (x, y, bw, bh) = b.grown(0.15).pixels(w, h);
        let (x1, y1) = (x + bw, y + bh);
        args.extend([
            "-fill".to_string(),
            "white".to_string(),
            "-draw".to_string(),
            format!("rectangle {x},{y} {x1},{y1}"),
        ]);
    }
    let mut cmd = Command::new("convert");
    cmd.args(&args);
    cmd.arg(out);
    let ok = cmd.output()?.status.success();
    if ok {
        Ok(())
    } else {
        Err(anyhow::anyhow!("convert failed (mask)"))
    }
}

/// Remove masked regions with LaMa (IOPaint, Docker, CPU).
/// Returns the path of the cleaned image.
pub fn inpaint(image: &Path, mask: &Path, out_dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let out_abs = out_dir.canonicalize()?;
    let image = image.canonicalize()?;
    let mask = mask.canonicalize()?;

    let out = Command::new("docker")
        .args([
            "run",
            "--rm",
            "-v",
            &format!("{}:/data/image.jpg:ro", image.display()),
            "-v",
            &format!("{}:/data/mask.png:ro", mask.display()),
            "-v",
            &format!("{}:/data/out", out_abs.display()),
            "-v",
            "iopaint-models:/models",
            IOPAINT_IMAGE,
            "run",
            "--model",
            "lama",
            "--device",
            "cpu",
            "--image",
            "/data/image.jpg",
            "--mask",
            "/data/mask.png",
            "--output",
            "/data/out",
        ])
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("iopaint failed: {}", stderr.lines().last().unwrap_or(""));
    }
    // IOPaint writes into the output dir; take the newest file.
    let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&out_abs)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter_map(|p| {
            p.metadata()
                .and_then(|m| m.modified())
                .ok()
                .map(|m| (m, p))
        })
        .collect();
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    let produced = candidates
        .into_iter()
        .next()
        .map(|(_, p)| p)
        .ok_or_else(|| anyhow::anyhow!("iopaint produced no output in {}", out_abs.display()))?;
    // The container writes a fixed name (image.png); rename so consecutive
    // runs don't overwrite each other.
    let stem = image
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".into());
    let ext = produced
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "png".into());
    let named = out_abs.join(format!("{stem}-cleaned.{ext}"));
    if named.exists() {
        std::fs::remove_file(&named)?;
    }
    std::fs::rename(&produced, &named)?;
    Ok(named)
}
