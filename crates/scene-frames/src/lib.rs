//! scene-frames — frame grabber for timelapse / walk-around videos.
//!
//! The input to the SfM pipeline (features #22–#24): open a video once,
//! then `get_frame(i)` returns decoded RGB frames from an in-memory LRU
//! of the current index's neighborhood. On a cache miss the decoder
//! seeks to the nearest preceding keyframe and decodes forward to the
//! requested index, backfilling the next [`Config::backfill`] frames
//! around it, so sequential stepping stays fast while random access
//! pays only one keyframe-seek each.
//!
//! Also here: blur scoring (Laplacian variance — drop motion-blurred
//! frames before SfM), a keep/drop [`FrameSelection`], and bulk JPG
//! export of the selected set. Local, no GPU; ffmpeg/ffprobe binaries
//! are shelled out to, nothing is linked.
//!
//! Frames are indexed by decode order (frame 0 = first decoded frame).
//! CFR (constant frame rate) videos index cleanly; for VFR content the
//! index is decode order, not presentation order.

use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ffmpeg/ffprobe not found on PATH")]
    ToolMissing,
    #[error("probe failed: {0}")]
    Probe(String),
    #[error("decode failed: {0}")]
    Decode(String),
    #[error("frame index {0} is beyond the end of the video")]
    FrameOutOfRange(usize),
    #[error("not a video: {0}")]
    NotAVideo(String),
    #[error("no keyframe precedes frame {0}")]
    NoKeyframe(usize),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Tunables for a [`VideoFrames`] handle.
#[derive(Clone, Debug)]
pub struct Config {
    /// Max frames held in the LRU cache. Each RGB24 frame is
    /// width*height*3 bytes; at 1024×768 a frame is ~2.3 MB, so the
    /// default of 64 is ~150 MB.
    pub cache_frames: usize,
    /// On a miss, after reaching the requested index, keep decoding and
    /// cache this many following frames (they're free once the decoder
    /// is warmed up at the right keyframe).
    pub backfill: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config { cache_frames: 64, backfill: 8 }
    }
}

/// One decoded frame, RGB24.
#[derive(Clone)]
pub struct Frame {
    pub index: usize,
    pub width: u32,
    pub height: u32,
    /// `width * height * 3` bytes, row-major, RGB.
    pub data: Vec<u8>,
}

impl Frame {
    /// 8-bit grayscale copy (BT.601 luma), for analysis passes.
    pub fn gray(&self) -> Vec<u8> {
        let n = (self.width as usize) * (self.height as usize);
        let mut out = Vec::with_capacity(n);
        for px in self.data.chunks_exact(3) {
            out.push(((px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000) as u8);
        }
        out
    }
}

/// Container facts from ffprobe.
#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_s: f64,
    /// Frame count as reported by the container; `None` when the
    /// container doesn't record one (get_frame then discovers the end
    /// by hitting EOF).
    pub nb_frames: Option<u64>,
    /// Byte size of the file.
    pub bytes: u64,
}

/// A keyframe: decode-order index and presentation time (seconds).
#[derive(Clone, Copy, Debug)]
struct Keyframe {
    index: usize,
    time: f64,
}

/// A long-lived handle over one video: decode via ffmpeg subprocess,
/// cache via LRU, index by decode order.
pub struct VideoFrames {
    path: PathBuf,
    info: VideoInfo,
    keyframes: Vec<Keyframe>,
    cache: Lru,
    config: Config,
}

impl VideoFrames {
    /// Open the video and probe it (ffprobe). The file is not decoded
    /// at open time.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(path, Config::default())
    }

    pub fn open_with(path: impl AsRef<Path>, config: Config) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let info = probe(&path)?;
        let keyframes = probe_keyframes(&path, info.fps)?;
        if keyframes.is_empty() {
            return Err(Error::NoKeyframe(0));
        }
        let mut cache = Lru::new(config.cache_frames.max(1));
        cache.set_dims(info.width, info.height);
        Ok(VideoFrames { path, info, keyframes, cache, config })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn info(&self) -> &VideoInfo {
        &self.info
    }

    pub fn keyframe_count(&self) -> usize {
        self.keyframes.len()
    }

    /// Frame count, when the container reports one.
    pub fn frame_count(&self) -> Option<usize> {
        self.info.nb_frames.map(|n| n as usize)
    }

    /// Position in the keyframe table of the keyframe that guards
    /// frame `i` (the last keyframe with index ≤ i).
    fn keyframe_pos(&self, i: usize) -> Result<usize> {
        match self.keyframes.binary_search_by(|kf| kf.index.cmp(&i)) {
            Ok(pos) => Ok(pos),
            Err(0) => Err(Error::NoKeyframe(i)),
            Err(pos) => Ok(pos - 1),
        }
    }

    /// Frames decoded per cache miss from keyframe position `k` to
    /// frame `i`, including backfill.
    fn run_length(&self, k: usize, i: usize) -> usize {
        i.saturating_sub(self.keyframes[k].index) + 1 + self.config.backfill
    }

    /// Get frame `i`. Cache hit is instant; a miss seeks to the nearest
    /// preceding keyframe and decodes forward, backfilling the next
    /// `Config::backfill` frames.
    pub fn get_frame(&mut self, i: usize) -> Result<Frame> {
        if let Some(n) = self.frame_count() {
            if i >= n {
                return Err(Error::FrameOutOfRange(i));
            }
        }
        if let Some(f) = self.cache.get(&i) {
            return Ok(f);
        }
        let kf_pos = self.keyframe_pos(i)?;
        let kf = self.keyframes[kf_pos];
        // Decode from the keyframe through i (plus backfill), caching
        // everything we pass.
        let mut dec = Decoder::start(
            &self.path,
            kf.time,
            self.run_length(kf_pos, i),
            self.info.width,
            self.info.height,
        )?;
        for idx in kf.index.. {
            match dec.next_frame()? {
                Some(data) => {
                    self.cache.insert(idx, data);
                    // Stop once we've covered i + backfill.
                    if idx >= i.saturating_add(self.config.backfill) {
                        break;
                    }
                }
                None => break, // EOF: video shorter than expected
            }
        }
        drop(dec);
        self.cache.get(&i).ok_or(Error::FrameOutOfRange(i))
    }

    /// Blur score for frame `i` (Laplacian variance of the luma plane;
    /// higher = sharper). Decodes through the normal cache path.
    pub fn blur_score(&mut self, i: usize) -> Result<f64> {
        Ok(laplacian_variance(&self.get_frame(i)?))
    }

    /// Blur scores for frames `0..end` stepping by `stride`, sorted
    /// sharpest first. `end = None` means the whole video (or until
    /// decoding hits EOF for videos without a frame count).
    pub fn blur_ranking(&mut self, stride: usize, end: Option<usize>) -> Result<Vec<(usize, f64)>> {
        let stride = stride.max(1);
        let end = end.or_else(|| self.frame_count()).unwrap_or(usize::MAX);
        let mut scores = Vec::new();
        let mut i = 0;
        while i < end {
            match self.get_frame(i) {
                Ok(f) => scores.push((i, laplacian_variance(&f))),
                Err(e) => match &e {
                    Error::FrameOutOfRange(_) => break,
                    Error::Decode(s) if s.contains("EOF") => break,
                    _ => return Err(e),
                },
            }
            i += stride;
        }
        scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        Ok(scores)
    }
}

// --- LRU ------------------------------------------------------------------

/// Frames keyed by index with least-recent-use eviction.
struct Lru {
    cap: usize,
    tick: u64,
    width: u32,
    height: u32,
    map: HashMap<usize, (Vec<u8>, u64)>,
}

impl Lru {
    fn new(cap: usize) -> Self {
        Lru { cap, tick: 0, width: 0, height: 0, map: HashMap::new() }
    }

    fn set_dims(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
    }

    fn get(&mut self, i: &usize) -> Option<Frame> {
        let entry = self.map.get_mut(i)?;
        self.tick += 1;
        entry.1 = self.tick;
        Some(Frame {
            index: *i,
            width: self.width,
            height: self.height,
            data: entry.0.clone(),
        })
    }

    fn insert(&mut self, i: usize, data: Vec<u8>) {
        if self.map.len() >= self.cap && !self.map.contains_key(&i) {
            if let Some(victim) = self
                .map
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| *k)
            {
                self.map.remove(&victim);
            }
        }
        self.tick += 1;
        self.map.insert(i, (data, self.tick));
    }
}

// --- probing --------------------------------------------------------------

fn probe(path: &Path) -> Result<VideoInfo> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error::ToolMissing,
            _ => Error::Probe(e.to_string()),
        })?;
    if !out.status.success() {
        return Err(Error::Probe(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| Error::Probe(format!("ffprobe output unparsable: {e}")))?;
    let stream = json["streams"]
        .as_array()
        .and_then(|a| a.iter().find(|s| s["codec_type"] == "video"))
        .ok_or_else(|| Error::NotAVideo("no video stream".into()))?;
    let duration_s: f64 = json["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| stream["duration"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0.0);
    let rate = stream["avg_frame_rate"]
        .as_str()
        .filter(|r| !r.is_empty() && *r != "0/0")
        .or_else(|| stream["r_frame_rate"].as_str())
        .ok_or_else(|| Error::Probe("no frame rate".into()))?;
    let (num, den) = rate
        .split_once('/')
        .ok_or_else(|| Error::Probe(format!("bad frame rate {rate:?}")))?;
    let (num, den): (f64, f64) = (num.parse().unwrap_or(0.0), den.parse().unwrap_or(0.0));
    let nb_frames = stream["nb_frames"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| stream["nb_frames"].as_u64());
    // Coded dimensions are pre-rotation; the ffmpeg CLI auto-rotates
    // output frames using the display matrix, so a ±90° phone video
    // emits rawvideo frames with swapped dimensions. Use the *rotated*
    // size or every decoded buffer is misaligned (horizontal smear).
    let mut width = stream["width"].as_u64().ok_or_else(|| Error::Probe("no width".into()))? as u32;
    let mut height = stream["height"].as_u64().ok_or_else(|| Error::Probe("no height".into()))? as u32;
    let rotated = stream["side_data_list"]
        .as_array()
        .map(|list| {
            list.iter().any(|sd| {
                let r = sd["rotation"].as_f64().unwrap_or(0.0);
                ((r + 360.0) % 180.0 - 90.0).abs() < 1.0
            })
        })
        .unwrap_or(false);
    if rotated {
        std::mem::swap(&mut width, &mut height);
    }
    Ok(VideoInfo {
        width,
        height,
        fps: if den != 0.0 { num / den } else { 0.0 },
        duration_s,
        nb_frames,
        bytes: path.metadata().map(|m| m.len()).unwrap_or(0),
    })
}

/// Indices of all keyframes, in presentation-frame space. ffprobe
/// reports packets in *decode* order, which differs from presentation
/// order whenever B-frames are present, so the stored index is derived
/// from the keyframe's pts (`round(pts × fps)`) rather than the packet
/// counter. Correct for CFR video (phone videos and timelapses); the
/// decode loop counts output frames from the seek point, which matches
/// this index space.
fn probe_keyframes(path: &Path, fps: f64) -> Result<Vec<Keyframe>> {
    let out = Command::new("ffprobe")
        .args([
            "-v", "error",
            "-select_streams", "v:0",
            "-show_entries", "packet=pts_time,flags",
            "-of", "csv=p=0",
        ])
        .arg(path)
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error::ToolMissing,
            _ => Error::Probe(e.to_string()),
        })?;
    if !out.status.success() {
        return Err(Error::Probe(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut keyframes = Vec::new();
    let mut packet = 0usize;
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if line.contains('K') {
            let pts = line.split(',').next().and_then(|t| t.parse::<f64>().ok());
            let (time, index) = match pts {
                Some(t) if fps > 0.0 => (t, (t * fps).round() as usize),
                Some(t) => (t, packet),
                None => (packet as f64 / fps.max(1e-9), packet),
            };
            keyframes.push(Keyframe { index, time });
        }
        packet += 1;
    }
    Ok(keyframes)
}

// --- decoding -------------------------------------------------------------

/// An in-flight ffmpeg decode of `max_frames` frames starting at
/// `start_time` (a keyframe), RGB24 on stdout.
struct Decoder {
    child: Child,
    stdout: std::process::ChildStdout,
    frame_size: usize,
    stderr: Option<std::thread::JoinHandle<String>>,
}

impl Decoder {
    fn start(
        path: &Path,
        start_time: f64,
        max_frames: usize,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-ss", &format!("{start_time:.6}"), "-i"]);
        cmd.arg(path);
        cmd.args([
            "-f", "rawvideo",
            "-pix_fmt", "rgb24",
            "-frames:v", &max_frames.to_string(),
            "-",
        ]);
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Error::ToolMissing,
                _ => Error::Decode(e.to_string()),
            })?;
        let stdout = child.stdout.take().ok_or_else(|| Error::Decode("no stdout".into()))?;
        let stderr = child.stderr.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut buf = String::new();
                let _ = s.read_to_string(&mut buf);
                buf
            })
        });
        Ok(Decoder {
            child,
            stdout,
            frame_size: (width as usize) * (height as usize) * 3,
            stderr,
        })
    }

    /// Next frame's bytes, or `None` at end of stream.
    fn next_frame(&mut self) -> Result<Option<Vec<u8>>> {
        let mut buf = vec![0u8; self.frame_size];
        let mut got = 0usize;
        while got < buf.len() {
            match self.stdout.read(&mut buf[got..]) {
                Ok(0) => {
                    return if got == 0 {
                        Ok(None)
                    } else {
                        Err(Error::Decode("EOF mid-frame".into()))
                    };
                }
                Ok(n) => got += n,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(Some(buf))
    }

    fn finish(&mut self) {
        if let Some(h) = self.stderr.take() {
            let _ = h.join();
        }
        let _ = self.child.wait();
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        self.finish();
    }
}

// --- blur -----------------------------------------------------------------

/// Laplacian variance of the luma plane — the standard cheap focus /
/// motion-blur metric. Higher = sharper.
pub fn laplacian_variance(frame: &Frame) -> f64 {
    let w = frame.width as usize;
    let h = frame.height as usize;
    if w < 6 || h < 6 {
        return 0.0;
    }
    let gray = frame.gray();
    // Downsample by 2 in each axis for speed; plenty for ranking.
    let sw = w / 2;
    let sh = h / 2;
    let mut small = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        for x in 0..sw {
            small.push(gray[(2 * y) * w + 2 * x]);
        }
    }
    let mut sum = 0.0f64;
    let mut sum2 = 0.0f64;
    let mut n = 0u64;
    for y in 1..sh - 1 {
        for x in 1..sw - 1 {
            let c = small[y * sw + x] as f64;
            let lap = 4.0 * c
                - small[(y - 1) * sw + x] as f64
                - small[(y + 1) * sw + x] as f64
                - small[y * sw + x - 1] as f64
                - small[y * sw + x + 1] as f64;
            sum += lap;
            sum2 += lap * lap;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let mean = sum / f64::from(n as u32);
    sum2 / f64::from(n as u32) - mean * mean
}

// --- selection ------------------------------------------------------------

/// A keep/drop set of frame indices. Curation lives on top of this
/// (blur ranking → drop the worst, export what's kept).
#[derive(Clone, Debug, Default)]
pub struct FrameSelection {
    indices: BTreeSet<usize>,
}

impl FrameSelection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every `stride`-th frame of `0..count`.
    pub fn every(stride: usize, count: usize) -> Self {
        let stride = stride.max(1);
        let mut indices = BTreeSet::new();
        let mut i = 0;
        while i < count {
            indices.insert(i);
            i += stride;
        }
        FrameSelection { indices }
    }

    /// Seed from a blur ranking: keep the `keep` sharpest frames.
    pub fn from_ranking(ranking: &[(usize, f64)], keep: usize) -> Self {
        let mut sel = FrameSelection::new();
        for &(i, _) in ranking.iter().take(keep) {
            sel.keep(i);
        }
        sel
    }

    pub fn keep(&mut self, i: usize) {
        self.indices.insert(i);
    }

    pub fn drop(&mut self, i: usize) {
        self.indices.remove(&i);
    }

    pub fn toggle(&mut self, i: usize) {
        if !self.indices.remove(&i) {
            self.indices.insert(i);
        }
    }

    pub fn contains(&self, i: usize) -> bool {
        self.indices.contains(&i)
    }

    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.indices.iter().copied()
    }

    /// Drop selected frames whose blur score is below `threshold`.
    /// Returns how many were dropped.
    pub fn drop_blur_below(&mut self, scores: &[(usize, f64)], threshold: f64) -> usize {
        let drop: Vec<usize> = scores
            .iter()
            .filter(|&&(i, s)| s < threshold && self.indices.contains(&i))
            .map(|&(i, _)| i)
            .collect();
        let n = drop.len();
        for i in drop {
            self.indices.remove(&i);
        }
        n
    }

    /// Restrict this selection to frames also present in `other`.
    /// Returns how many were removed.
    pub fn restrict_to(&mut self, other: &FrameSelection) -> usize {
        let drop: Vec<usize> = self.indices.iter().copied().filter(|i| !other.contains(*i)).collect();
        let n = drop.len();
        for i in drop {
            self.indices.remove(&i);
        }
        n
    }
}

// --- export ---------------------------------------------------------------

/// Export the selected frames as JPEGs `frame_%06d.jpg` (numbered by
/// frame index) into `out_dir`. Frames are fetched through the normal
/// cache path, so a sorted selection walks the video mostly forward.
pub fn export_jpg(
    video: &mut VideoFrames,
    sel: &FrameSelection,
    out_dir: &Path,
    quality: u8,
) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(out_dir)?;
    let mut written = Vec::new();
    for i in sel.indices() {
        let frame = video.get_frame(i)?;
        let path = out_dir.join(format!("frame_{i:06}.jpg"));
        write_jpeg_file(&path, &frame, quality)?;
        written.push(path);
    }
    Ok(written)
}

/// Encode one frame to a JPEG byte buffer.
pub fn frame_to_jpeg(frame: &Frame, quality: u8) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut buf, quality.clamp(1, 100));
    let (w, h) = jpeg_dims(frame);
    enc.encode(&frame.data, w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
    Ok(buf)
}

/// JPEG dimensions are u16; reject frames beyond that.
fn jpeg_dims(frame: &Frame) -> (u16, u16) {
    match (u16::try_from(frame.width), u16::try_from(frame.height)) {
        (Ok(w), Ok(h)) => (w, h),
        _ => panic!(
            "frame dimensions {}x{} exceed JPEG's u16 limit",
            frame.width, frame.height
        ),
    }
}

fn write_jpeg_file(path: &Path, frame: &Frame, quality: u8) -> Result<()> {
    let file = std::fs::File::create(path)?;
    let enc = jpeg_encoder::Encoder::new(file, quality.clamp(1, 100));
    let (w, h) = jpeg_dims(frame);
    enc.encode(&frame.data, w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
    Ok(())
}
