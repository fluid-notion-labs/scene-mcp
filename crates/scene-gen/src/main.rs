//! scene-gen CLI — generate a textured massing GLB from a few photos of a
//! real object/building, via hosted generative APIs.
//!
//! Usage:
//!   scene-gen probe [--backend tripo|meshy]
//!   scene-gen inspect <file.glb> [--footprint WxD]
//!   scene-gen massing <front> [<view2>...] [--backend B] [--out FILE]
//!                     [--model-version V] [--no-texture]
//!                     [--texture-quality standard|detailed|extreme]
//!                     [--footprint WxD] [--api-key KEY]
//!   scene-gen status [TASK_ID]   task journal + live backend status
//!   scene-gen single <image> [same options as massing]
//!
//! `massing` uses 2-4 views (semantic order [front, left, back, right];
//! extra views beyond 4 are rejected). `single` is the 1-image path.
//! `--footprint 10x12` reports the scale factors to apply after import so
//! the model matches the real-world measurement.
//!
//! API keys are read from --api-key, the environment (TRIPO_API_KEY /
//! MESHY_API_KEY), or `env/.env` (nearest ancestor directory).

use std::path::{Path, PathBuf};
use std::process::exit;

use serde_json::Value;

use scene_gen::{Availability, GenOptions, GenProvider, GenInput};
use scene_core::sweep;

use scene_gen::meshy::MeshyProvider;
use scene_gen::tripo::TripoProvider;

enum Backend {
    Tripo(TripoProvider),
    Meshy(MeshyProvider),
}

impl Backend {
    fn provider(&self) -> &dyn GenProvider {
        match self {
            Backend::Tripo(p) => p,
            Backend::Meshy(p) => p,
        }
    }
}

fn main() {
    load_dotenv();
    if let Err(e) = run() {
        eprintln!("error: {e}");
        exit(1);
    }
}

fn usage() -> String {
    "usage:
  scene-gen probe [--backend tripo|meshy]
  scene-gen inspect <file.glb> [--footprint WxD]
  scene-gen sweep <file.glb> [--slabs N] [--footprint WxD] [--axis y|x|z]
                  [--threshold f]
  scene-gen walls <file.glb> [--footprint WxD] [--step 0.2]
                  [--band 0.5,2.5] [--margin 2.0]
  scene-gen massing <front> [<view2>...] [--backend tripo|meshy] [--out FILE]
                    [--model-version V] [--no-texture]
                    [--texture-quality standard|detailed|extreme]
                    [--footprint WxD] [--api-key KEY]
  scene-gen single <image> [...]"
        .to_string()
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args
        .first()
        .ok_or_else(|| -> Box<dyn std::error::Error> { usage().into() })?;

    match cmd.as_str() {
        "status" => {
            let wanted = args.get(1).cloned();
            let provider = MeshyProvider::default();
            let entries: Vec<_> = scene_gen::journal::load()?;
            if entries.is_empty() {
                println!("no recorded tasks in {}", scene_gen::journal::path().display());
                return Ok(());
            }
            for e in entries.iter().rev() {
                if let Some(w) = &wanted {
                    if e.task_id != *w {
                        continue;
                    }
                }
                if e.backend != "meshy" {
                    println!("{} {}: backend {} not queryable here", e.backend, e.task_id, e.backend);
                    continue;
                }
                let endpoint = if e.kind == "image" {
                    "/openapi/v1/image-to-3d"
                } else {
                    "/openapi/v1/multi-image-to-3d"
                };
                match provider.query_task(endpoint, &e.task_id) {
                    Ok(v) => {
                        let status = v.get("status").and_then(Value::as_str).unwrap_or("?");
                        let progress = v
                            .get("progress")
                            .and_then(Value::as_u64)
                            .map(|p| format!(" {p}%"))
                            .unwrap_or_default();
                        let error = v
                            .get("task_error")
                            .map(|e| e.to_string())
                            .unwrap_or_default();
                        let glb = v
                            .pointer("/model_urls/glb")
                            .and_then(Value::as_str)
                            .unwrap_or("-");
                        println!(
                            "{} {} {}{}{}\n  images: {}  submitted: {}s ago\n  glb: {}",
                            e.backend,
                            e.task_id,
                            status,
                            progress,
                            if error == "null" || error.is_empty() {
                                String::new()
                            } else {
                                format!(" ({error})")
                            },
                            e.images.len(),
                            (std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0)
                                .saturating_sub(e.created_ms))
                                / 1000,
                            glb,
                        );
                    }
                    Err(err) => println!("{} {}: query failed: {err}", e.backend, e.task_id),
                }
            }
            Ok(())
        }
        "probe" => {
            let backend = pick_backend(&args[1..])?;
            match backend.provider().probe() {
                Availability::Available => println!("backend: available"),
                Availability::Missing(reason) => println!("backend: missing ({reason})"),
            }
            Ok(())
        }
        "sweep" => {
            let file = args
                .get(1)
                .ok_or_else(|| -> Box<dyn std::error::Error> { usage().into() })?;
            let mut slabs = 40usize;
            let mut footprint: Option<[f64; 2]> = None;
            let mut axis = 'y';
            let mut threshold = 0.05f32;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--slabs" => { slabs = args.get(i + 1).cloned().ok_or("--slabs needs N")?.parse()?; i += 2; }
                    "--footprint" => {
                        let v = args.get(i + 1).cloned().ok_or("--footprint needs WxD")?;
                        let (w, d) = v.split_once(['x', 'X']).ok_or(format!("--footprint expects WxD, got {v}"))?;
                        footprint = Some([w.parse()?, d.parse()?]);
                        i += 2;
                    }
                    "--axis" => {
                        let v = args.get(i + 1).cloned().ok_or("--axis needs y|x|z")?;
                        axis = v.chars().next().ok_or("empty axis")?;
                        i += 2;
                    }
                    "--threshold" => { threshold = args.get(i + 1).cloned().ok_or("--threshold needs f")?.parse()?; i += 2; }
                    other => return Err(format!("unknown flag {other}").into()),
                }
            }
            let scene = scene_gltf::import_glb(std::path::Path::new(file))?;
            let tris = sweep::triangles(&scene)?;
            if tris.is_empty() {
                return Err("no imported mesh triangles found".into());
            }
            let (scale, scaled) = match footprint {
                Some(fp) => {
                    let (mins, maxs) = sweep::bbox(&tris);
                    let dims = [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]];
                    (sweep::suggested_scale(dims, fp), true)
                }
                None => ([1.0; 3], false),
            };
            print!("{}", sweep::report(&tris, axis, slabs, threshold, scale, scaled));
            Ok(())
        }
        "walls" => {
            let file = args
                .get(1)
                .ok_or_else(|| -> Box<dyn std::error::Error> { usage().into() })?;
            let mut footprint: Option<[f64; 2]> = None;
            let mut step = 0.25f64;
            let mut hstep = 0.25f64;
            let mut hlo = 0.3f64;
            let mut hhi = 3.0f64;
            let mut margin = 4.0f64;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--footprint" => {
                        let v = args.get(i + 1).cloned().ok_or("--footprint needs WxD")?;
                        let (w, d) = v.split_once(['x', 'X']).ok_or(format!("--footprint expects WxD, got {v}"))?;
                        footprint = Some([w.parse()?, d.parse()?]);
                        i += 2;
                    }
                    "--step" => { step = args.get(i + 1).cloned().ok_or("--step needs f")?.parse()?; i += 2; }
                    "--hstep" => { hstep = args.get(i + 1).cloned().ok_or("--hstep needs f")?.parse()?; i += 2; }
                    "--hlo" => { hlo = args.get(i + 1).cloned().ok_or("--hlo needs f")?.parse()?; i += 2; }
                    "--hhi" => { hhi = args.get(i + 1).cloned().ok_or("--hhi needs f")?.parse()?; i += 2; }
                    "--margin" => { margin = args.get(i + 1).cloned().ok_or("--margin needs f")?.parse()?; i += 2; }
                    other => return Err(format!("unknown flag {other}").into()),
                }
            }
            let scene = scene_gltf::import_glb(std::path::Path::new(file))?;
            let tris = sweep::triangles(&scene)?;
            if tris.is_empty() {
                return Err("no mesh triangles".into());
            }
            let scale = match footprint {
                Some(fp) => {
                    let (mins, maxs) = sweep::bbox(&tris);
                    let dims = [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]];
                    sweep::suggested_scale(dims, fp)
                }
                None => [1.0; 3],
            };
            let params = scene_core::scan::ScanParams { step, hstep, hlo, hhi, margin };
            let scans = scene_core::scan::scan(&scene, scale, &params, None, None)?;
            print!("{}", scene_core::scan::report(&scans, &params, 0.25));
            Ok(())
        }
        "inspect" => {
            let path = args
                .get(1)
                .ok_or_else(|| -> Box<dyn std::error::Error> { usage().into() })?;
            let mut footprint = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--footprint" {
                    let v = args.get(i + 1).cloned().ok_or("--footprint needs WxD")?;
                    let (w, d) = v
                        .split_once(['x', 'X'])
                        .ok_or(format!("--footprint expects WxD, got {v}"))?;
                    footprint = Some([w.parse()?, d.parse()?]);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            let dims = scene_gen::glb_info::glb_dims(path)?;
            println!("dims: {:.3} x {:.3} x {:.3} (x,y,z)", dims[0], dims[1], dims[2]);
            if let Some(fp) = footprint {
                let s = scene_gen::glb_info::suggested_scale(dims, fp);
                println!(
                    "scale for {}x{}: [{:.4}, {:.4}, {:.4}]",
                    fp[0], fp[1], s[0], s[1], s[2]
                );
            }
            Ok(())
        }
        "massing" | "single" => {
            let mut images: Vec<PathBuf> = Vec::new();
            let mut backend_arg: Option<String> = None;
            let mut api_key: Option<String> = None;
            let mut opts = GenOptions::default();
            opts.texture = true;
            let mut out: Option<PathBuf> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--backend" => {
                        backend_arg = Some(args.get(i + 1).cloned().ok_or("--backend needs a value")?);
                        i += 2;
                    }
                    "--api-key" => {
                        api_key = Some(args.get(i + 1).cloned().ok_or("--api-key needs a value")?);
                        i += 2;
                    }
                    "--out" => {
                        out = Some(PathBuf::from(
                            args.get(i + 1).cloned().ok_or("--out needs a value")?,
                        ));
                        i += 2;
                    }
                    "--model-version" => {
                        opts.model_version =
                            Some(args.get(i + 1).cloned().ok_or("--model-version needs a value")?);
                        i += 2;
                    }
                    "--texture-quality" => {
                        opts.texture_quality =
                            Some(args.get(i + 1).cloned().ok_or("--texture-quality needs a value")?);
                        i += 2;
                    }
                    "--no-texture" => {
                        opts.texture = false;
                        i += 1;
                    }
                    "--footprint" => {
                        let v = args.get(i + 1).cloned().ok_or("--footprint needs WxD")?;
                        let (w, d) = v
                            .split_once(['x', 'X'])
                            .ok_or(format!("--footprint expects WxD, got {v}"))?;
                        opts.footprint = Some([w.parse()?, d.parse()?]);
                        i += 2;
                    }
                    flag if flag.starts_with("--") => return Err(format!("unknown flag {flag}").into()),
                    path => {
                        images.push(PathBuf::from(path));
                        i += 1;
                    }
                }
            }

            if cmd == "massing" && images.len() < 2 {
                return Err("massing needs at least 2 views; use `single` for one image".into());
            }
            let input = GenInput::from_paths(images)?;

            let backend = pick_backend_explicit(backend_arg.as_deref(), api_key.as_deref())?;
            if let Availability::Missing(reason) = backend.provider().probe() {
                return Err(format!("backend unavailable: {reason}").into());
            }

            println!("submitting {} image(s)...", input.images.len());
            let result = backend.provider().massing(&input, &opts)?;

            if let Some(out) = out {
                std::fs::copy(&result.glb_path, &out)?;
                println!("saved: {}", out.display());
            }
            println!("task:      {}", result.task_id);
            if let Some(c) = result.credits_consumed {
                println!("credits:   {c}");
            }
            if let Some(d) = result.dims {
                println!("dims:      {:.3} x {:.3} x {:.3} (x,y,z)", d[0], d[1], d[2]);
                if let Some(s) = result.suggested_scale {
                    println!("scale:     apply [{:.4}, {:.4}, {:.4}] to match footprint", s[0], s[1], s[2]);
                }
            }
            println!("glb:       {}", result.glb_path.display());
            println!("next:      import in the scene with mcp import_glb, then set_transform scale");
            Ok(())
        }
        other => Err(format!("unknown command {other}\n{}", usage()).into()),
    }
}

fn pick_backend(args: &[String]) -> Result<Backend, Box<dyn std::error::Error>> {
    let mut explicit = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--backend" {
            explicit = args.get(i + 1).cloned();
            i += 2;
        } else {
            i += 1;
        }
    }
    pick_backend_explicit(explicit.as_deref(), None)
}

fn pick_backend_explicit(
    explicit: Option<&str>,
    api_key: Option<&str>,
) -> Result<Backend, Box<dyn std::error::Error>> {
    let name = explicit.map(str::to_owned).unwrap_or_else(auto_backend);
    let mut tripo = TripoProvider::default();
    let mut meshy = MeshyProvider::default();
    if let Some(key) = api_key {
        match name.as_str() {
            "tripo" => tripo.api_key = Some(key.to_string()),
            "meshy" => meshy.api_key = Some(key.to_string()),
            other => return Err(format!("unknown backend {other} (tripo|meshy)").into()),
        }
    }
    match name.as_str() {
        "tripo" => Ok(Backend::Tripo(tripo)),
        "meshy" => Ok(Backend::Meshy(meshy)),
        other => Err(format!("unknown backend {other} (tripo|meshy)").into()),
    }
}

/// Auto-pick: first backend with a key present.
fn auto_backend() -> String {
    if std::env::var("TRIPO_API_KEY").is_ok() {
        "tripo".into()
    } else if std::env::var("MESHY_API_KEY").is_ok() {
        "meshy".into()
    } else {
        "tripo".into()
    }
}

/// Minimal .env loader: finds `env/.env` in cwd or an ancestor, and sets
/// any variables not already in the environment. No external crate.
fn load_dotenv() {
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
                        let k = k.trim();
                        let v = v.trim().trim_matches('"').trim_matches('\'');
                        if std::env::var_os(k).is_none() {
                            // SAFETY: single-threaded CLI startup, no other
                            // threads exist before main() runs the match.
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
