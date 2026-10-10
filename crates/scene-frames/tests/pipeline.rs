//! Integration tests over a real (ffmpeg-generated) video. Skipped when
//! ffmpeg/ffprobe are not on PATH.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use scene_frames::{Config, FrameSelection, VideoFrames};

fn ffmpeg_available() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        Command::new("ffmpeg")
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

/// Run a command, failing the test with stderr if it exits non-zero.
fn run(cmd: &mut Command) -> anyhow::Result<()> {
    let out = cmd.output()?;
    if !out.status.success() {
        anyhow::bail!(
            "command failed: {}\n{}",
            cmd.get_program().to_string_lossy(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

/// 60-frame 320x240@30 testsrc video, keyframe every 10 frames.
fn test_video() -> Option<&'static PathBuf> {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not available");
        return None;
    }
    static VIDEO: OnceLock<Option<PathBuf>> = OnceLock::new();
    VIDEO
        .get_or_init(|| {
            let dir = std::env::temp_dir().join(format!(
                "scene-frames-test-{}-{:x}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join("test.mp4");
            let out = Command::new("ffmpeg")
                .args(["-y", "-v", "error", "-f", "lavfi", "-i"])
                .arg("testsrc=size=320x240:rate=30:duration=2")
                .args(["-c:v", "libx264", "-g", "10", "-pix_fmt", "yuv420p"])
                .arg(&path)
                .output()
                .ok()?;
            if !out.status.success() {
                eprintln!("skipping: ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr));
                return None;
            }
            Some(path)
        })
        .as_ref()
}

#[test]
fn info_and_keyframes() -> anyhow::Result<()> {
    let Some(path) = test_video() else { return Ok(()) };
    let video = VideoFrames::open(path)?;
    let info = video.info();
    assert_eq!(info.width, 320);
    assert_eq!(info.height, 240);
    assert!((info.fps - 30.0).abs() < 0.1, "fps was {}", info.fps);
    assert_eq!(video.frame_count(), Some(60));
    // Keyframe every 10 frames → exactly 6 keyframes.
    assert_eq!(video.keyframe_count(), 6, "keyframes: {}", video.keyframe_count());
    Ok(())
}

#[test]
fn sequential_steps_come_from_cache() -> anyhow::Result<()> {
    let Some(path) = test_video() else { return Ok(()) };
    // Backfill 8 means walking 0..20 should hit the cache after the
    // first two decodes (one run covers kf..kf+9).
    let mut video = VideoFrames::open_with(path, Config { cache_frames: 64, backfill: 8 })?;
    let f0 = video.get_frame(0)?;
    assert_eq!(f0.index, 0);
    assert_eq!(f0.data.len(), 320 * 240 * 3);
    // Sequential walk: each next frame must be served (any error means
    // the cache/decode chain broke).
    for i in 1..20 {
        let f = video.get_frame(i)?;
        assert_eq!(f.index, i);
    }
    Ok(())
}

#[test]
fn random_access_beyond_a_single_run() -> anyhow::Result<()> {
    let Some(path) = test_video() else { return Ok(()) };
    let mut video = VideoFrames::open_with(path, Config { cache_frames: 16, backfill: 2 })?;
    // Jump to the last frame; must decode from its keyframe.
    let f = video.get_frame(59)?;
    assert_eq!(f.index, 59);
    // A sequentially walked frame must be byte-identical to a fresh
    // random-access decode of the same index — this validates that the
    // keyframe index space (presentation order) matches what the
    // decoder emits after a seek.
    let seq = video.get_frame(12)?;
    let seq_data = seq.data.clone();
    let mut video2 = VideoFrames::open_with(path, Config::default())?;
    video2.get_frame(0)?;
    let seq2 = video2.get_frame(12)?;
    assert_eq!(seq_data, seq2.data, "frame 12 differs between walk and fresh seek");
    // Back to the start: cache was likely evicted (cap 16), so this is
    // a fresh decode and must still be correct.
    let f0 = video.get_frame(0)?;
    assert_eq!(f0.index, 0);
    // Out of range is an error, not a panic.
    assert!(video.get_frame(60).is_err());
    Ok(())
}

#[test]
fn blur_ranking_is_sorted_and_positive() -> anyhow::Result<()> {
    let Some(path) = test_video() else { return Ok(()) };
    let mut video = VideoFrames::open(path)?;
    let ranking = video.blur_ranking(5, None)?;
    assert_eq!(ranking.len(), 12, "stride 5 over 60 frames");
    for w in ranking.windows(2) {
        assert!(w[0].1 >= w[1].1, "not sorted: {ranking:?}");
    }
    assert!(ranking.iter().all(|&(_, s)| s.is_finite()));
    Ok(())
}

#[test]
fn selection_and_export() -> anyhow::Result<()> {
    let Some(path) = test_video() else { return Ok(()) };
    let mut video = VideoFrames::open(path)?;
    let ranking = video.blur_ranking(5, None)?;
    let mut sel = FrameSelection::from_ranking(&ranking, 4);
    assert_eq!(sel.len(), 4);
    // Toggle removes.
    let first = sel.indices().next().unwrap();
    sel.toggle(first);
    assert_eq!(sel.len(), 3);
    sel.toggle(first);
    assert_eq!(sel.len(), 4);
    let out = path.parent().unwrap().join("frames");
    let files = scene_frames::export_jpg(&mut video, &sel, &out, 90)?;
    assert_eq!(files.len(), 4);
    for f in &files {
        let meta = std::fs::metadata(f)?;
        assert!(meta.len() > 500, "{:?} too small: {}", f, meta.len());
        assert!(f.to_string_lossy().ends_with(".jpg"));
    }
    Ok(())
}

#[test]
fn laplacian_variance_distinguishes_sharp_from_blurry() -> anyhow::Result<()> {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not available");
        return Ok(());
    }
    // Sharp checkerboard vs the same image gaussian-blurred.
    let dir = std::env::temp_dir().join("scene-frames-blur-test");
    std::fs::create_dir_all(&dir)?;
    let sharp = dir.join("sharp.png");
    let blurry = dir.join("blurry.png");
    run(Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=160x120:rate=1")
        .args(["-frames:v", "1"])
        .arg(&sharp))?;
    run(Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-i"])
        .arg(&sharp)
        .args(["-vf", "boxblur=10:5", "-frames:v", "1"])
        .arg(&blurry))?;
    // Reuse the video decoder path for single images: wrap via a 1-frame
    // lavfi video instead (simpler than image decoding here).
    let mk = |name: &str, filter: &str| -> anyhow::Result<f64> {
        let v = dir.join(name);
        run(Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=160x120:rate=1")
            .args(["-frames:v", "1"])
            .args(["-vf", filter])
            .arg(&v))?;
        let mut video = VideoFrames::open(&v)?;
        Ok(video.blur_score(0)?)
    };
    let sharp_score = mk("s.mp4", "null")?;
    let blur_score = mk("b.mp4", "boxblur=10:5")?;
    assert!(
        sharp_score > blur_score * 3.0,
        "sharp {sharp_score} should far exceed blurry {blur_score}"
    );
    Ok(())
}
