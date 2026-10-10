//! scene-sfm — backend-neutral SfM provider API (features #23, #24).
//!
//! One trait, multiple backends: [`SfmProvider::reconstruct`] turns a
//! [`FrameSet`] (a directory of JPG frames, as exported by scene-frames)
//! into camera poses + intrinsics + a sparse point cloud. Backends
//! exchange data in COLMAP model format, so any backend feeds pose
//! import (#24) unchanged. See `docs/sfm-providers.md` for the survey
//! and provider roles.
//!
//! Backends shipped so far: [`colmap::ColmapProvider`] (CLI subprocess).
//! visloc (primary), glomap and hloc are planned.

pub mod colmap;
pub mod error;
pub mod model;

pub use error::{Error, Result};

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A directory of image frames plus their file names — the input to
/// [`SfmProvider::reconstruct`]. Typically produced by
/// `scene-frames export`.
#[derive(Clone, Debug)]
pub struct FrameSet {
    pub dir: PathBuf,
    pub image_names: Vec<String>,
}

impl FrameSet {
    /// Scan a directory for JPG frames (sorted by name).
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref();
        let mut image_names = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let ext = entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if matches!(ext.as_deref(), Some("jpg") | Some("jpeg")) {
                image_names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        image_names.sort();
        if image_names.is_empty() {
            return Err(Error::NoFrames(dir.to_path_buf()));
        }
        Ok(FrameSet { dir: dir.to_path_buf(), image_names })
    }
}

/// A rigid transform: rotation + translation, camera-to-world unless a
/// constructor says otherwise.
#[derive(Clone, Debug, PartialEq)]
pub struct Pose {
    /// Unit quaternion (x, y, z, w) for the camera-to-world rotation.
    pub rotation: glam::DQuat,
    pub translation: glam::DVec3,
}

impl Pose {
    pub fn identity() -> Self {
        Pose { rotation: glam::DQuat::IDENTITY, translation: glam::DVec3::ZERO }
    }

    /// Build from a world-to-camera transform — the COLMAP convention
    /// (`x_cam = R * x_world + t`).
    pub fn from_world_to_camera(q: glam::DQuat, t: glam::DVec3) -> Self {
        let world_rot = q.conjugate();
        let world_trans = -(world_rot * t);
        Pose { rotation: world_rot, translation: world_trans }
    }
}

impl Serialize for Pose {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let q = self.rotation;
        let mut s = serializer.serialize_struct("Pose", 2)?;
        s.serialize_field("rotation", &[q.x, q.y, q.z, q.w])?;
        let t = self.translation;
        s.serialize_field("translation", &[t.x, t.y, t.z])?;
        s.end()
    }
}

impl<'de> Deserialize<'de> for Pose {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            rotation: [f64; 4],
            translation: [f64; 3],
        }
        let raw = Raw::deserialize(deserializer)?;
        let [x, y, z, w] = raw.rotation;
        let [tx, ty, tz] = raw.translation;
        Ok(Pose {
            rotation: glam::DQuat::from_xyzw(x, y, z, w),
            translation: glam::DVec3::new(tx, ty, tz),
        })
    }
}

/// COLMAP camera models (ids match the binary format, 0–18). Perspective
/// models 0–4 are the common ones; the rest are kept for lossless parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraModel {
    SimplePinhole,
    Pinhole,
    SimpleRadial,
    Radial,
    OpenCv,
    OpenCvFisheye,
    FullOpenCv,
    Fov,
    SimpleRadialFisheye,
    RadialFisheye,
    ThinPrismFisheye,
    RadTanThinPrismFisheye,
    SimpleDivision,
    Division,
    SimpleFisheye,
    Fisheye,
    Eucm,
    Equirectangular,
    SkewedPinhole,
}

impl CameraModel {
    /// COLMAP binary model id → variant. Unknown ids are rejected.
    pub fn from_id(id: i32) -> Option<Self> {
        Some(match id {
            0 => CameraModel::SimplePinhole,
            1 => CameraModel::Pinhole,
            2 => CameraModel::SimpleRadial,
            3 => CameraModel::Radial,
            4 => CameraModel::OpenCv,
            5 => CameraModel::OpenCvFisheye,
            6 => CameraModel::FullOpenCv,
            7 => CameraModel::Fov,
            8 => CameraModel::SimpleRadialFisheye,
            9 => CameraModel::RadialFisheye,
            10 => CameraModel::ThinPrismFisheye,
            11 => CameraModel::RadTanThinPrismFisheye,
            12 => CameraModel::SimpleDivision,
            13 => CameraModel::Division,
            14 => CameraModel::SimpleFisheye,
            15 => CameraModel::Fisheye,
            16 => CameraModel::Eucm,
            17 => CameraModel::Equirectangular,
            18 => CameraModel::SkewedPinhole,
            _ => return None,
        })
    }

    pub fn id(self) -> i32 {
        match self {
            CameraModel::SimplePinhole => 0,
            CameraModel::Pinhole => 1,
            CameraModel::SimpleRadial => 2,
            CameraModel::Radial => 3,
            CameraModel::OpenCv => 4,
            CameraModel::OpenCvFisheye => 5,
            CameraModel::FullOpenCv => 6,
            CameraModel::Fov => 7,
            CameraModel::SimpleRadialFisheye => 8,
            CameraModel::RadialFisheye => 9,
            CameraModel::ThinPrismFisheye => 10,
            CameraModel::RadTanThinPrismFisheye => 11,
            CameraModel::SimpleDivision => 12,
            CameraModel::Division => 13,
            CameraModel::SimpleFisheye => 14,
            CameraModel::Fisheye => 15,
            CameraModel::Eucm => 16,
            CameraModel::Equirectangular => 17,
            CameraModel::SkewedPinhole => 18,
        }
    }

    /// Number of parameters the model carries (COLMAP `CameraModelNumParams`).
    pub fn num_params(self) -> usize {
        match self {
            CameraModel::SimplePinhole | CameraModel::SimpleFisheye => 3,
            CameraModel::Pinhole
            | CameraModel::SimpleRadial
            | CameraModel::SimpleRadialFisheye
            | CameraModel::SimpleDivision
            | CameraModel::Fisheye => 4,
            CameraModel::Radial | CameraModel::RadialFisheye | CameraModel::Division | CameraModel::Fov => 5,
            CameraModel::OpenCv | CameraModel::OpenCvFisheye => 8,
            CameraModel::FullOpenCv | CameraModel::ThinPrismFisheye => 12,
            CameraModel::RadTanThinPrismFisheye => 16,
            CameraModel::Eucm => 6,
            CameraModel::Equirectangular => 2,
            CameraModel::SkewedPinhole => 5,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            CameraModel::SimplePinhole => "SIMPLE_PINHOLE",
            CameraModel::Pinhole => "PINHOLE",
            CameraModel::SimpleRadial => "SIMPLE_RADIAL",
            CameraModel::Radial => "RADIAL",
            CameraModel::OpenCv => "OPENCV",
            CameraModel::OpenCvFisheye => "OPENCV_FISHEYE",
            CameraModel::FullOpenCv => "FULL_OPENCV",
            CameraModel::Fov => "FOV",
            CameraModel::SimpleRadialFisheye => "SIMPLE_RADIAL_FISHEYE",
            CameraModel::RadialFisheye => "RADIAL_FISHEYE",
            CameraModel::ThinPrismFisheye => "THIN_PRISM_FISHEYE",
            CameraModel::RadTanThinPrismFisheye => "RAD_TAN_THIN_PRISM_FISHEYE",
            CameraModel::SimpleDivision => "SIMPLE_DIVISION",
            CameraModel::Division => "DIVISION",
            CameraModel::SimpleFisheye => "SIMPLE_FISHEYE",
            CameraModel::Fisheye => "FISHEYE",
            CameraModel::Eucm => "EUCM",
            CameraModel::Equirectangular => "EQUIRECTANGULAR",
            CameraModel::SkewedPinhole => "SKEWED_PINHOLE",
        }
    }
}

/// Per-camera intrinsics: image size plus the raw COLMAP parameter
/// vector for its model. For perspective models the convenience
/// accessors read the conventional slots (f, f, cx, cy for the "simple"
/// models, fx, fy, cx, cy otherwise).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Intrinsic {
    pub width: u32,
    pub height: u32,
    pub model: CameraModel,
    /// Full COLMAP parameter vector, model-specific ordering.
    pub params: Vec<f64>,
}

impl Intrinsic {
    pub fn focal_x(&self) -> Option<f64> {
        Some(match self.model {
            CameraModel::SimplePinhole
            | CameraModel::SimpleRadial
            | CameraModel::SimpleRadialFisheye
            | CameraModel::SimpleDivision
            | CameraModel::SimpleFisheye => self.params.first().copied()?,
            CameraModel::Pinhole
            | CameraModel::Radial
            | CameraModel::OpenCv
            | CameraModel::OpenCvFisheye
            | CameraModel::FullOpenCv
            | CameraModel::Fov
            | CameraModel::ThinPrismFisheye
            | CameraModel::RadTanThinPrismFisheye
            | CameraModel::Division
            | CameraModel::Fisheye
            | CameraModel::Eucm => self.params.first().copied()?,
            _ => return None,
        })
    }

    pub fn focal_y(&self) -> Option<f64> {
        Some(match self.model {
            CameraModel::Pinhole
            | CameraModel::Radial
            | CameraModel::OpenCv
            | CameraModel::OpenCvFisheye
            | CameraModel::FullOpenCv
            | CameraModel::Fov
            | CameraModel::ThinPrismFisheye
            | CameraModel::RadTanThinPrismFisheye
            | CameraModel::Division
            | CameraModel::Fisheye
            | CameraModel::Eucm => self.params.get(1).copied()?,
            _ => self.params.first().copied()?, // shared focal length
        })
    }

    pub fn cx(&self) -> Option<f64> {
        Some(match self.model {
            CameraModel::SimplePinhole
            | CameraModel::SimpleRadial
            | CameraModel::SimpleRadialFisheye
            | CameraModel::SimpleDivision
            | CameraModel::SimpleFisheye => self.params.get(1).copied()?,
            _ => self.params.get(2).copied()?,
        })
    }

    pub fn cy(&self) -> Option<f64> {
        Some(match self.model {
            CameraModel::SimplePinhole
            | CameraModel::SimpleRadial
            | CameraModel::SimpleRadialFisheye
            | CameraModel::SimpleDivision
            | CameraModel::SimpleFisheye => self.params.get(2).copied()?,
            _ => self.params.get(3).copied()?,
        })
    }
}

/// One registered image: its file name, intrinsics and world pose.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Camera {
    pub image: String,
    pub intrinsic: Intrinsic,
    /// Camera-to-world transform (COLMAP stores world-to-camera).
    pub pose: Pose,
}

/// A sparse point with its average color and mean reprojection error
/// (pixels).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Point3dRgb {
    pub xyz: [f64; 3],
    pub rgb: [u8; 3],
    pub error: f64,
}

/// Scale of the model coordinates. SfM output is arbitrary units; only
/// a provider that can anchor the scale (e.g. known camera baseline)
/// fills in `meters_per_unit`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ModelScaleInfo {
    pub arbitrary: bool,
    pub meters_per_unit: Option<f64>,
}

impl Default for ModelScaleInfo {
    fn default() -> Self {
        ModelScaleInfo { arbitrary: true, meters_per_unit: None }
    }
}

/// Provider output: registered cameras + sparse cloud in COLMAP
/// convention (Y-down camera frame, arbitrary world scale).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SfmResult {
    pub cameras: Vec<Camera>,
    pub points: Vec<Point3dRgb>,
    pub reference: ModelScaleInfo,
}

impl SfmResult {
    /// Mean reprojection error over the sparse cloud, in pixels.
    pub fn mean_track_error(&self) -> Option<f64> {
        if self.points.is_empty() {
            return None;
        }
        Some(self.points.iter().map(|p| p.error).sum::<f64>() / self.points.len() as f64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatcherKind {
    /// Match all image pairs — best quality, O(n²); fine up to a few
    /// hundred frames.
    Exhaustive,
    /// Match consecutive frames with overlap — for timelapses/sequential
    /// walks; cheap but loops need care.
    Sequential,
}

/// Backend-neutral reconstruction options. Unknown-to-a-backend knobs
/// are simply ignored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SfmOptions {
    pub matcher: MatcherKind,
    /// Cap on features extracted per image (backend-dependent meaning).
    pub max_features: Option<u32>,
    /// Use GPU acceleration where the backend supports it.
    pub use_gpu: bool,
}

impl Default for SfmOptions {
    fn default() -> Self {
        SfmOptions { matcher: MatcherKind::Exhaustive, max_features: None, use_gpu: false }
    }
}

/// Whether a provider can run in this environment.
#[derive(Clone, Debug)]
pub enum Availability {
    Available,
    Missing(String),
}

/// One SfM backend. External-process providers shell out and parse
/// COLMAP model format; in-process providers link directly.
pub trait SfmProvider {
    fn name(&self) -> &'static str;

    /// Cheap check: is the backend usable in this environment?
    fn probe(&self) -> Availability;

    /// Reconstruct camera poses + sparse cloud from a frame set.
    fn reconstruct(&self, frames: &FrameSet, opts: &SfmOptions) -> Result<SfmResult>;

    /// Localize held-out photos against an existing reconstruction.
    /// Returns one entry per input: `None` if the image failed to
    /// register.
    fn localize(&self, map: &SfmResult, images: &[PathBuf]) -> Result<Vec<Option<Camera>>>;
}

/// Providers in the default escalation order. So far only COLMAP is
/// implemented; visloc, glomap and hloc slot in here when they land.
pub fn default_providers() -> Vec<Box<dyn SfmProvider>> {
    vec![Box::new(colmap::ColmapProvider::new())]
}
