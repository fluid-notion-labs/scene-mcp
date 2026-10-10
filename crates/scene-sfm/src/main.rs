//! scene-sfm CLI — run a COLMAP reconstruction on a directory of JPG
//! frames, or inspect an existing COLMAP model.
//!
//! Usage:
//!   scene-sfm probe
//!   scene-sfm reconstruct <frames-dir> [--matcher exhaustive|sequential]
//!                        [--max-features N] [--gpu] [--out FILE.json]
//!                        [--colmap PATH]
//!   scene-sfm show <model-dir>
//!
//! `reconstruct` runs the full COLMAP pipeline on the frames and prints
//! a summary; `--out` additionally writes the parsed model as JSON.
//! `show` parses an existing model directory (cameras.bin/images.bin/
//! points3D.bin) without running COLMAP.

use std::path::PathBuf;
use std::process::exit;

use scene_sfm::colmap::ColmapProvider;
use scene_sfm::{model, SfmOptions, SfmProvider};

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        exit(1);
    }
}

fn usage() -> String {
    "usage:
  scene-sfm probe
  scene-sfm reconstruct <frames-dir> [--matcher exhaustive|sequential] [--max-features N]
                                      [--gpu] [--out FILE.json] [--colmap PATH]
  scene-sfm show <model-dir>"
        .to_string()
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().ok_or_else(|| {
        eprintln!("{}", usage());
        "no command"
    })?;

    match cmd.as_str() {
        "probe" => {
            let provider = provider_from_args(&args)?;
            match provider.probe() {
                scene_sfm::Availability::Available => println!("colmap: available"),
                scene_sfm::Availability::Missing(reason) => println!("colmap: missing ({reason})"),
            }
        }
        "reconstruct" => {
            let dir = args.get(1).ok_or_else(|| {
                eprintln!("{}", usage());
                "missing <frames-dir>"
            })?;
            let provider = provider_from_args(&args)?;
            let mut opts = SfmOptions::default();
            let mut out_path: Option<PathBuf> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--matcher" => {
                        i += 1;
                        opts.matcher = match args.get(i).map(String::as_str) {
                            Some("exhaustive") => scene_sfm::MatcherKind::Exhaustive,
                            Some("sequential") => scene_sfm::MatcherKind::Sequential,
                            _ => return Err("expected exhaustive|sequential after --matcher".into()),
                        };
                    }
                    "--max-features" => {
                        i += 1;
                        opts.max_features = Some(args.get(i).ok_or("missing value for --max-features")?.parse()?);
                    }
                    "--gpu" => opts.use_gpu = true,
                    "--out" => {
                        i += 1;
                        out_path = Some(PathBuf::from(args.get(i).ok_or("missing value for --out")?));
                    }
                    other => return Err(format!("unknown flag: {other}").into()),
                }
                i += 1;
            }
            let frames = scene_sfm::FrameSet::from_dir(dir)?;
            println!(
                "frames: {} in {}",
                frames.image_names.len(),
                frames.dir.display()
            );
            let result = provider.reconstruct(&frames, &opts)?;
            print_summary(&result);
            if let Some(path) = out_path {
                let json = serde_json::to_string_pretty(&result)?;
                std::fs::write(&path, json)?;
                println!("wrote: {}", path.display());
            }
        }
        "show" => {
            let dir = args.get(1).ok_or_else(|| {
                eprintln!("{}", usage());
                "missing <model-dir>"
            })?;
            let result = model::parse_model_dir(std::path::Path::new(dir))?;
            print_summary(&result);
            for cam in &result.cameras {
                let intr = &cam.intrinsic;
                println!(
                    "  {:<40} {} {}x{} fx={:.1}",
                    cam.image,
                    intr.model.name(),
                    intr.width,
                    intr.height,
                    intr.focal_x().unwrap_or(f64::NAN)
                );
            }
        }
        other => {
            eprintln!("{}", usage());
            return Err(format!("unknown command: {other}").into());
        }
    }
    Ok(())
}

fn provider_from_args(args: &[String]) -> Result<ColmapProvider, Box<dyn std::error::Error>> {
    if let Some(pos) = args.iter().position(|a| a == "--colmap") {
        let path = args.get(pos + 1).ok_or("missing value for --colmap")?;
        Ok(ColmapProvider::from_path(path))
    } else {
        Ok(ColmapProvider::new())
    }
}

fn print_summary(result: &scene_sfm::SfmResult) {
    println!("cameras registered: {}", result.cameras.len());
    println!("sparse points: {}", result.points.len());
    match result.mean_track_error() {
        Some(err) => println!("mean track error: {err:.2} px"),
        None => println!("mean track error: n/a (no points)"),
    }
}
