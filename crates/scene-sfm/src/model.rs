//! COLMAP binary model parser (`cameras.bin` / `images.bin` /
//! `points3D.bin`) — the interchange format for all SfM backends.
//!
//! The format has drifted across COLMAP versions: headers for
//! `cameras.bin`/`images.bin` were `uint32` before the rigs/frames
//! refactor and are `uint64` after; the same applies to the point track
//! length in `points3D.bin`. Rather than version-sniffing, each file is
//! parsed under all width combinations and the interpretation that
//! consumes the file exactly is accepted.

use std::collections::HashMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::{Camera, CameraModel, Intrinsic, ModelScaleInfo, Point3dRgb, Pose, SfmResult};

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.data.len() {
            return Err(Error::ModelParse(format!(
                "unexpected end of file at byte {} (need {} more)",
                self.pos, n
            )));
        }
        let out = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn null_string(&mut self) -> Result<String> {
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos] != 0 {
            self.pos += 1;
        }
        if self.pos >= self.data.len() {
            return Err(Error::ModelParse("unterminated string".to_string()));
        }
        let s = String::from_utf8_lossy(&self.data[start..self.pos]).into_owned();
        self.pos += 1; // skip the NUL
        Ok(s)
    }
}

struct ParsedCamera {
    camera_id: u32,
    model: CameraModel,
    width: u32,
    height: u32,
    params: Vec<f64>,
}

struct ParsedImage {
    image_id: u32,
    /// Quaternion (w, x, y, z) and translation of the world-to-camera pose.
    qw: f64,
    qx: f64,
    qy: f64,
    qz: f64,
    tx: f64,
    ty: f64,
    tz: f64,
    camera_id: u32,
    name: String,
}

struct ParsedPoint {
    xyz: [f64; 3],
    rgb: [u8; 3],
    error: f64,
}

fn parse_cameras(data: &[u8]) -> Result<Vec<ParsedCamera>> {
    // Header was uint32 in pre-rigs COLMAP, uint64 after. If no
    // interpretation consumes the file exactly, surface the first
    // error — it usually names the real problem.
    let mut first_err = None;
    for header64 in [true, false] {
        match try_parse_cameras(data, header64) {
            Ok(cameras) => return Ok(cameras),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(Error::ModelParse(format!(
        "cameras.bin: {}",
        first_err.unwrap_or_else(|| Error::ModelParse("no consistent interpretation".to_string()))
    )))
}

fn try_parse_cameras(data: &[u8], header64: bool) -> Result<Vec<ParsedCamera>> {
    let mut r = Reader::new(data);
    let count = if header64 { r.u64()? as usize } else { r.u32()? as usize };
    let mut cameras = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let camera_id = r.u32()?;
        let model = CameraModel::from_id(r.i32()?)
            .ok_or_else(|| Error::ModelParse(format!("camera {camera_id}: unknown model id")))?;
        let width = r.u64()? as u32;
        let height = r.u64()? as u32;
        let n = model.num_params();
        let mut params = Vec::with_capacity(n);
        for _ in 0..n {
            params.push(r.f64()?);
        }
        cameras.push(ParsedCamera { camera_id, model, width, height, params });
    }
    if r.pos != data.len() {
        return Err(Error::ModelParse("cameras.bin: trailing bytes".to_string()));
    }
    Ok(cameras)
}

fn parse_images(data: &[u8]) -> Result<Vec<ParsedImage>> {
    let mut first_err = None;
    for header64 in [true, false] {
        match try_parse_images(data, header64) {
            Ok(images) => return Ok(images),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(Error::ModelParse(format!(
        "images.bin: {}",
        first_err.unwrap_or_else(|| Error::ModelParse("no consistent interpretation".to_string()))
    )))
}

fn try_parse_images(data: &[u8], header64: bool) -> Result<Vec<ParsedImage>> {
    let mut r = Reader::new(data);
    let count = if header64 { r.u64()? as usize } else { r.u32()? as usize };
    let mut images = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let image_id = r.u32()?;
        let qw = r.f64()?;
        let qx = r.f64()?;
        let qy = r.f64()?;
        let qz = r.f64()?;
        let tx = r.f64()?;
        let ty = r.f64()?;
        let tz = r.f64()?;
        let camera_id = r.u32()?;
        let name = r.null_string()?;
        let num_points2d = r.u64()?;
        // x, y, point3D_id per observation: 8 + 8 + 8 bytes, skip.
        let bytes2d = num_points2d
            .checked_mul(24)
            .ok_or_else(|| Error::ModelParse("points2D count overflow".to_string()))?;
        r.take(bytes2d as usize)?;
        images.push(ParsedImage { image_id, qw, qx, qy, qz, tx, ty, tz, camera_id, name });
    }
    if r.pos != data.len() {
        return Err(Error::ModelParse("images.bin: trailing bytes".to_string()));
    }
    Ok(images)
}

fn parse_points(data: &[u8]) -> Result<Vec<ParsedPoint>> {
    // points3D.bin header was always uint64; the per-point track length
    // switched from uint32 to uint64 in the rigs/frames refactor.
    let mut first_err = None;
    for track64 in [true, false] {
        match try_parse_points(data, track64) {
            Ok(points) => return Ok(points),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(Error::ModelParse(format!(
        "points3D.bin: {}",
        first_err.unwrap_or_else(|| Error::ModelParse("no consistent interpretation".to_string()))
    )))
}

fn try_parse_points(data: &[u8], track64: bool) -> Result<Vec<ParsedPoint>> {
    let mut r = Reader::new(data);
    let count = r.u64()? as usize;
    let mut points = Vec::with_capacity(count.min(1 << 20));
    for _ in 0..count {
        let _point3d_id = r.u64()?;
        let x = r.f64()?;
        let y = r.f64()?;
        let z = r.f64()?;
        let rgb = [r.u8()?, r.u8()?, r.u8()?];
        let error = r.f64()?;
        let track_len = if track64 { r.u64()? } else { r.u32()? as u64 };
        let track_bytes = track_len
            .checked_mul(8)
            .ok_or_else(|| Error::ModelParse("track length overflow".to_string()))?;
        r.take(track_bytes as usize)?; // (image_id u32, point2D_idx u32) per element
        points.push(ParsedPoint { xyz: [x, y, z], rgb, error });
    }
    if r.pos != data.len() {
        return Err(Error::ModelParse("points3D.bin: trailing bytes".to_string()));
    }
    Ok(points)
}

/// Read one of the model files, returning `Ok(None)` if absent.
fn read_file(dir: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    match std::fs::read(dir.join(name)) {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Parse a COLMAP model directory (the `sparse/0` output of the mapper,
/// or any directory containing the three `.bin` files) into an
/// [`SfmResult`]. Cameras are returned sorted by image id. Requires
/// `cameras.bin` and `images.bin`; `points3D.bin` is optional.
pub fn parse_model_dir(dir: &Path) -> Result<SfmResult> {
    let cameras_raw = read_file(dir, "cameras.bin")?
        .ok_or_else(|| Error::ModelParse(format!("missing cameras.bin in {}", dir.display())))?;
    let images_raw = read_file(dir, "images.bin")?
        .ok_or_else(|| Error::ModelParse(format!("missing images.bin in {}", dir.display())))?;
    let points_raw = read_file(dir, "points3D.bin")?;

    let cameras = parse_cameras(&cameras_raw)?;
    let images = parse_images(&images_raw)?;
    let points = match &points_raw {
        Some(data) => parse_points(data)?,
        None => Vec::new(),
    };
    if images.is_empty() {
        return Err(Error::NoCameras);
    }

    let intrinsics: HashMap<u32, Intrinsic> = cameras
        .into_iter()
        .map(|c| {
            (
                c.camera_id,
                Intrinsic { width: c.width, height: c.height, model: c.model, params: c.params },
            )
        })
        .collect();

    let mut out_images = images;
    out_images.sort_by_key(|i| i.image_id);

    let mut result_cameras = Vec::with_capacity(out_images.len());
    for img in out_images {
        let intrinsic = intrinsics.get(&img.camera_id).ok_or_else(|| {
            Error::ModelParse(format!("image {} references unknown camera {}", img.image_id, img.camera_id))
        })?;
        let q = glam::DQuat::from_xyzw(img.qx, img.qy, img.qz, img.qw);
        let t = glam::DVec3::new(img.tx, img.ty, img.tz);
        result_cameras.push(Camera {
            image: img.name,
            intrinsic: intrinsic.clone(),
            pose: Pose::from_world_to_camera(q, t),
        });
    }

    let result_points = points
        .into_iter()
        .map(|p| Point3dRgb { xyz: p.xyz, rgb: p.rgb, error: p.error })
        .collect();

    Ok(SfmResult { cameras: result_cameras, points: result_points, reference: ModelScaleInfo::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CameraModel, FrameSet};

    /// Serialize a synthetic model in modern (uint64 headers) format.
    #[allow(clippy::type_complexity)]
    fn build_modern_model() -> Vec<Vec<u8>> {
        let mut cameras = Vec::new();
        cameras.extend(1u64.to_le_bytes());
        cameras.extend(7u32.to_le_bytes()); // camera_id
        cameras.extend(2i32.to_le_bytes()); // SIMPLE_RADIAL
        cameras.extend(640u64.to_le_bytes());
        cameras.extend(480u64.to_le_bytes());
        for v in [1234.5f64, 320.0, 240.0, 0.01] {
            cameras.extend(v.to_le_bytes());
        }

        let mut images = Vec::new();
        images.extend(2u64.to_le_bytes());
        for (image_id, (qw, qx, qy, qz, tx, ty, tz)) in [
            (1u32, (1.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, -5.0)),
            (2u32, (0.9659258262890683f64, 0.0, 0.25881904510252074, 0.0, 1.0, 0.0, -5.0)),
        ] {
            images.extend(image_id.to_le_bytes());
            for v in [qw, qx, qy, qz, tx, ty, tz] {
                images.extend(v.to_le_bytes());
            }
            images.extend(7u32.to_le_bytes()); // camera_id
            let name = format!("frame_{image_id:06}.jpg");
            images.extend_from_slice(name.as_bytes());
            images.push(0);
            images.extend(2u64.to_le_bytes()); // two points2D
            for p3d in [1i64, -1i64] {
                images.extend(10.0f64.to_le_bytes());
                images.extend(20.0f64.to_le_bytes());
                images.extend(p3d.to_le_bytes());
            }
        }

        let mut points = Vec::new();
        points.extend(1u64.to_le_bytes());
        points.extend(42u64.to_le_bytes()); // point id
        for v in [1.0f64, 2.0, 3.0] {
            points.extend(v.to_le_bytes());
        }
        points.extend([255u8, 128, 0]);
        points.extend(0.75f64.to_le_bytes());
        points.extend(2u64.to_le_bytes()); // track length
        for image_id in [1u32, 2u32] {
            points.extend(image_id.to_le_bytes());
            points.extend(0u32.to_le_bytes()); // point2D idx
        }

        vec![cameras, images, points]
    }

    /// Same model, legacy (uint32 image/camera headers, uint32 tracks).
    #[allow(clippy::type_complexity)]
    fn build_legacy_model() -> Vec<Vec<u8>> {
        let mut cameras = Vec::new();
        cameras.extend(1u32.to_le_bytes());
        cameras.extend(7u32.to_le_bytes());
        cameras.extend(2i32.to_le_bytes());
        cameras.extend(640u64.to_le_bytes());
        cameras.extend(480u64.to_le_bytes());
        for v in [1234.5f64, 320.0, 240.0, 0.01] {
            cameras.extend(v.to_le_bytes());
        }

        let mut images = Vec::new();
        images.extend(2u32.to_le_bytes());
        for (image_id, (qw, qx, qy, qz, tx, ty, tz)) in [
            (1u32, (1.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, -5.0)),
            (2u32, (0.9659258262890683f64, 0.0, 0.25881904510252074, 0.0, 1.0, 0.0, -5.0)),
        ] {
            images.extend(image_id.to_le_bytes());
            for v in [qw, qx, qy, qz, tx, ty, tz] {
                images.extend(v.to_le_bytes());
            }
            images.extend(7u32.to_le_bytes());
            let name = format!("frame_{image_id:06}.jpg");
            images.extend_from_slice(name.as_bytes());
            images.push(0);
            images.extend(2u64.to_le_bytes());
            for p3d in [1i64, -1i64] {
                images.extend(10.0f64.to_le_bytes());
                images.extend(20.0f64.to_le_bytes());
                images.extend(p3d.to_le_bytes());
            }
        }

        let mut points = Vec::new();
        points.extend(1u64.to_le_bytes());
        points.extend(42u64.to_le_bytes());
        for v in [1.0f64, 2.0, 3.0] {
            points.extend(v.to_le_bytes());
        }
        points.extend([255u8, 128, 0]);
        points.extend(0.75f64.to_le_bytes());
        points.extend(2u32.to_le_bytes()); // legacy uint32 track length
        for image_id in [1u32, 2u32] {
            points.extend(image_id.to_le_bytes());
            points.extend(0u32.to_le_bytes());
        }

        vec![cameras, images, points]
    }

    fn write_model(model: &[Vec<u8>]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, data) in [("cameras.bin", &model[0]), ("images.bin", &model[1]), ("points3D.bin", &model[2])] {
            std::fs::write(dir.path().join(name), data).unwrap();
        }
        dir
    }

    #[test]
    fn parses_modern_model() {
        let dir = write_model(&build_modern_model());
        let result = parse_model_dir(dir.path()).unwrap();
        assert_eq!(result.cameras.len(), 2);
        assert_eq!(result.cameras[0].image, "frame_000001.jpg");
        assert_eq!(result.cameras[1].image, "frame_000002.jpg");
        let intr = &result.cameras[0].intrinsic;
        assert_eq!(intr.model, CameraModel::SimpleRadial);
        assert_eq!(intr.width, 640);
        assert_eq!(intr.height, 480);
        assert_eq!(intr.params, vec![1234.5, 320.0, 240.0, 0.01]);
        assert_eq!(intr.focal_x(), Some(1234.5));
        assert_eq!(intr.focal_y(), Some(1234.5)); // shared focal
        assert_eq!(intr.cx(), Some(320.0));
        assert_eq!(intr.cy(), Some(240.0));
        // World-to-camera translation (0,0,-5) → camera sits at z=+5.
        let pose = &result.cameras[0].pose;
        assert!((pose.translation.z - 5.0).abs() < 1e-12);
        assert!((pose.rotation.w - 1.0).abs() < 1e-12);
        // Second camera rotated 30° about Y: camera-to-world rotation is the conjugate.
        let pose2 = &result.cameras[1].pose;
        assert!((pose2.rotation.y - (-0.25881904510252074)).abs() < 1e-12);
        assert_eq!(result.points.len(), 1);
        assert_eq!(result.points[0].xyz, [1.0, 2.0, 3.0]);
        assert_eq!(result.points[0].rgb, [255, 128, 0]);
        assert_eq!(result.points[0].error, 0.75);
        assert_eq!(result.mean_track_error(), Some(0.75));
    }

    #[test]
    fn parses_legacy_model() {
        let dir = write_model(&build_legacy_model());
        let result = parse_model_dir(dir.path()).unwrap();
        assert_eq!(result.cameras.len(), 2);
        assert_eq!(result.points.len(), 1);
    }

    #[test]
    fn rejects_truncated_files() {
        let model = build_modern_model();
        let dir = tempfile::tempdir().unwrap();
        // Truncate images.bin mid-record.
        std::fs::write(dir.path().join("cameras.bin"), &model[0]).unwrap();
        std::fs::write(dir.path().join("images.bin"), &model[1][..model[1].len() - 10]).unwrap();
        std::fs::write(dir.path().join("points3D.bin"), &model[2]).unwrap();
        match parse_model_dir(dir.path()) {
            Err(Error::ModelParse(msg)) => assert!(msg.contains("images.bin"), "{msg}"),
            other => panic!("expected ModelParse, got {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_model_id() {
        let mut cameras = Vec::new();
        cameras.extend(1u64.to_le_bytes());
        cameras.extend(7u32.to_le_bytes());
        cameras.extend(99i32.to_le_bytes());
        cameras.extend(640u64.to_le_bytes());
        cameras.extend(480u64.to_le_bytes());
        for _ in 0..4 {
            cameras.extend(0.0f64.to_le_bytes());
        }
        let mut images = Vec::new();
        images.extend(0u64.to_le_bytes());

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("cameras.bin"), &cameras).unwrap();
        std::fs::write(dir.path().join("images.bin"), &images).unwrap();
        match parse_model_dir(dir.path()) {
            Err(Error::ModelParse(msg)) => assert!(msg.contains("unknown model id"), "{msg}"),
            other => panic!("expected ModelParse, got {other:?}"),
        }
    }

    #[test]
    fn missing_files_reported() {
        let dir = tempfile::tempdir().unwrap();
        match parse_model_dir(dir.path()) {
            Err(Error::ModelParse(msg)) => assert!(msg.contains("cameras.bin"), "{msg}"),
            other => panic!("expected ModelParse, got {other:?}"),
        }
    }

    #[test]
    fn frameset_scans_and_sorts() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b.jpg", "a.JPG", "c.png", "d.jpeg", "e.txt"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let fs = FrameSet::from_dir(dir.path()).unwrap();
        assert_eq!(fs.image_names, vec!["a.JPG", "b.jpg", "d.jpeg"]);
    }

    #[test]
    fn frameset_empty_dir_is_error() {
        let dir = tempfile::tempdir().unwrap();
        match FrameSet::from_dir(dir.path()) {
            Err(Error::NoFrames(_)) => {}
            other => panic!("expected NoFrames, got {other:?}"),
        }
    }

    #[test]
    fn pose_roundtrip_through_colmap_convention() {
        // camera-to-world pose → world-to-camera → back must be identity.
        let original = Pose {
            rotation: glam::DQuat::from_rotation_y(0.4) * glam::DQuat::from_rotation_x(-0.2),
            translation: glam::DVec3::new(1.0, 2.0, 3.0),
        };
        // Derive world-to-camera from original.
        let w2c_rot = original.rotation.conjugate();
        let w2c_t = -(w2c_rot * original.translation);
        let back = Pose::from_world_to_camera(w2c_rot, w2c_t);
        assert!((back.rotation.w - original.rotation.w).abs() < 1e-12);
        assert!((back.rotation.x - original.rotation.x).abs() < 1e-12);
        assert!((back.rotation.y - original.rotation.y).abs() < 1e-12);
        assert!((back.rotation.z - original.rotation.z).abs() < 1e-12);
        assert!((back.translation - original.translation).length() < 1e-12);
    }

    #[test]
    fn pose_json_roundtrip() {
        let pose = Pose {
            rotation: glam::DQuat::from_rotation_y(1.0),
            translation: glam::DVec3::new(1.0, -2.0, 3.5),
        };
        let json = serde_json::to_string(&pose).unwrap();
        let back: Pose = serde_json::from_str(&json).unwrap();
        assert!((back.rotation.dot(pose.rotation)).abs() > 1.0 - 1e-12);
        assert!((back.translation - pose.translation).length() < 1e-12);
    }
}
