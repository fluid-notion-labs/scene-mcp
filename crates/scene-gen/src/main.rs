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

use scene_gen::{Availability, GenOptions, GenProvider, GenInput};
use scene_gen::sweep;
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
            // global bbox (in the swept axis and the two report axes)
            let scale: [f64; 3] = match footprint {
                Some(fp) => {
                    let mut mins = [f64::INFINITY; 3];
                    let mut maxs = [f64::NEG_INFINITY; 3];
                    for t in &tris { for v in t { for a in 0..3 {
                        mins[a] = mins[a].min(v[a] as f64); maxs[a] = maxs[a].max(v[a] as f64);
                    }}}
                    let dims = [maxs[0]-mins[0], maxs[1]-mins[1], maxs[2]-mins[2]];
                    scene_gen::glb_info::suggested_scale(dims, fp)
                }
                None => [1.0; 3],
            };
            let (lo, hi, profile) = sweep::sweep(&tris, axis, slabs);
            println!("axis {axis}: {lo:.3} .. {hi:.3} (mesh units), {} slabs, {} triangles", profile.len(), tris.len());
            if footprint.is_some() { println!("scale applied for reporting: [{:.4}, {:.4}, {:.4}]", scale[0], scale[1], scale[2]); }
            let sc = |v: f32, a: usize| (v as f64 * scale[a]);
            println!("{:>4} {:>10} {:>10} {:>10} {:>8}", "#", "center", "width(x)", "depth(z)", "tris");
            for (n, s) in profile.iter().enumerate() {
                let c = match axis { 'x' => sc(s.y_center, 0), 'z' => sc(s.y_center, 2), _ => sc(s.y_center, 1) };
                println!("{:>4} {:>10.3} {:>10.3} {:>10.3} {:>8}", n, c, sc(s.width(), 0), sc(s.depth(), 2), s.tris);
            }
            let steps = sweep::steps(&profile, threshold);
            if !steps.is_empty() {
                println!("\nsteps (width/depth change > {:.0}%):", threshold * 100.0);
                for (idx, dw, dd) in steps {
                    let s = &profile[idx];
                    let lower = &profile[idx - 1];
                    let c = match axis { 'x' => sc((s.y_center + lower.y_center) / 2.0, 0), 'z' => sc((s.y_center + lower.y_center) / 2.0, 2), _ => sc((s.y_center + lower.y_center) / 2.0, 1) };
                    println!("  between slabs {}-{} at {:.3}: width {:+.3}, depth {:+.3}", idx - 1, idx, c, sc(dw, 0), sc(dd, 2));
                }
            } else {
                println!("\nno steps above {:.0}%", threshold * 100.0);
            }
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
