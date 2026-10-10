//! scene-frames CLI — inspect a video, rank frames by sharpness, and
//! export the selected set as JPGs for SfM.
//!
//! Usage:
//!   scene-frames info <video>
//!   scene-frames blur <video> [--stride N] [--top M]
//!   scene-frames export <video> [--out DIR] [--stride N] [--indices i,j-k,...]
//!                       [--keep N] [--quality Q]
//!
//! `export --stride N` grabs every Nth frame; `--keep N` filters the
//! export to the N sharpest frames by blur score (SfM wants sharp,
//! well-distributed frames, not every frame).

use std::path::PathBuf;
use std::process::exit;

use scene_frames::{FrameSelection, VideoFrames};

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().ok_or_else(|| {
        eprintln!("{}", usage());
        "no command"
    })?;
    let video_path = args.get(1).ok_or_else(|| {
        eprintln!("{}", usage());
        "missing <video>"
    })?;

    let mut video = VideoFrames::open(video_path)?;
    match cmd.as_str() {
        "info" => {
            let info = video.info();
            println!("file: {}", video.path().display());
            println!("size: {}x{} @ {:.3} fps", info.width, info.height, info.fps);
            println!("duration: {:.2} s", info.duration_s);
            println!("bytes: {}", info.bytes);
            match video.frame_count() {
                Some(n) => println!("frames: {n} (container)"),
                None => println!("frames: unknown (container doesn't report)"),
            }
            println!("keyframes: {}", video.keyframe_count());
        }
        "blur" => {
            let stride = flag(&args, "--stride").and_then(|v| v.parse().ok()).unwrap_or(1);
            let top = flag(&args, "--top").and_then(|v| v.parse().ok()).unwrap_or(20);
            let ranking = video.blur_ranking(stride, None)?;
            println!(
                "{} ranked frames (sharpest first, stride {stride}):",
                ranking.len()
            );
            for &(i, score) in ranking.iter().take(top) {
                println!("frame {i:>7}  blur {score:>10.1}");
            }
        }
        "export" => {
            let out = PathBuf::from(flag(&args, "--out").unwrap_or_else(|| "frames".into()));
            let quality = flag(&args, "--quality").and_then(|v| v.parse().ok()).unwrap_or(90u8);
            let stride = flag(&args, "--stride").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
            let keep = flag(&args, "--keep").and_then(|v| v.parse::<usize>().ok());
            let indices = flag(&args, "--indices").map(parse_indices).transpose()?;
            let sel = if let Some(list) = indices {
                let mut sel = FrameSelection::new();
                for i in list {
                    sel.keep(i);
                }
                sel
            } else {
                // Candidate set: every stride-th frame; if the container
                // doesn't report a count, the blur scan discovers the
                // end (and all scanned frames become candidates).
                let count = video.frame_count();
                if count.is_none() {
                    eprintln!("warning: frame count unknown; export walks until EOF");
                }
                let ranking = video.blur_ranking(stride, count)?;
                let mut sel = match count {
                    Some(n) => FrameSelection::every(stride, n),
                    None => FrameSelection::from_ranking(&ranking, usize::MAX),
                };
                // --keep N: restrict to the N sharpest frames of the scan.
                if let Some(keep) = keep {
                    let best = FrameSelection::from_ranking(&ranking, keep);
                    sel.restrict_to(&best);
                }
                sel
            };
            let files = scene_frames::export_jpg(&mut video, &sel, &out, quality)?;
            println!("exported {} frames to {}", files.len(), out.display());
        }
        other => {
            eprintln!("{}", usage());
            return Err(format!("unknown command: {other}").into());
        }
    }
    Ok(())
}

/// Value following a flag, if present.
fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|p| args.get(p + 1))
        .cloned()
}

/// Parse "1,5,9-12" into a list of indices.
fn parse_indices(s: String) -> Result<Vec<usize>, String> {
    let mut out = Vec::new();
    for part in s.split(',') {
        if let Some((a, b)) = part.split_once('-') {
            let a: usize = a.parse().map_err(|_| format!("bad range: {part}"))?;
            let b: usize = b.parse().map_err(|_| format!("bad range: {part}"))?;
            out.extend(a..=b);
        } else {
            out.push(part.parse().map_err(|_| format!("bad index: {part}"))?);
        }
    }
    Ok(out)
}

fn usage() -> String {
    "usage: scene-frames info|blur|export <video> [flags]".into()
}
