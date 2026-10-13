//! scene-gen — backend-neutral generative-massing provider API.
//!
//! The counterpart to [`scene_sfm`](https://docs.rs/scene-sfm): instead of
//! reconstructing measured geometry from frames on a GPU, send a few frames
//! to a hosted generative API (Tripo, later Meshy or self-hosted models on
//! RunPod) and get back a *textured massing model* — a GLB with plausible
//! shape and baked decoration, no metric scale.
//!
//! Scale is recovered from the real world, not the generator: give the
//! provider a known measurement (e.g. the building footprint is 10×12 m)
//! and the CLI reports the scale factors to apply after import
//! (see `glb_info`).
//!
//! Backends shipped: [`tripo::TripoProvider`] (Tripo V3 REST),
//! [`meshy::MeshyProvider`] (Meshy REST, inline base64 images).
//! Planned: self-hosted (Hunyuan3D / TRELLIS on RunPod).

pub mod error;
pub mod glb_info;
pub mod journal;
pub mod meshy;
pub mod tripo;

use std::path::PathBuf;

pub use error::{Error, Result};

/// Images to generate from, in viewing order. For multiview backends the
/// semantic slots are `[front, left, back, right]`; missing slots are
/// omitted (at least 2 views required by the API, front cannot be omitted).
#[derive(Clone, Debug)]
pub struct GenInput {
    pub images: Vec<PathBuf>,
}

impl GenInput {
    pub fn from_paths(paths: Vec<PathBuf>) -> Result<Self> {
        if paths.is_empty() {
            return Err(Error::NoImages);
        }
        Ok(GenInput { images: paths })
    }
}

/// Options for a massing request. Backends map these onto their own
/// parameters; unknown fields are ignored.
#[derive(Clone, Debug, Default)]
pub struct GenOptions {
    /// Backend model version (e.g. Tripo `v3.1-20260211`).
    pub model_version: Option<String>,
    /// Generate textures (default true; costs extra credits).
    pub texture: bool,
    /// `standard` | `detailed` | `extreme` (backend-dependent surcharge).
    pub texture_quality: Option<String>,
    /// Known real-world footprint `[width, depth]` in metres, for scale
    /// reporting. Does not change the generation.
    pub footprint: Option<[f64; 2]>,
}

/// Result of a massing request: a local GLB plus what the service reported.
#[derive(Clone, Debug)]
pub struct GenOutput {
    /// Downloaded GLB path.
    pub glb_path: PathBuf,
    /// Backend task id, for reference / re-polling.
    pub task_id: String,
    /// Credits the task consumed (backend units).
    pub credits_consumed: Option<f64>,
    /// Raw model dimensions in metres as reported/parsed, `[x, y, z]`.
    pub dims: Option<[f64; 3]>,
    /// If [`GenOptions::footprint`] was given: suggested non-uniform scale
    /// `[x, y, z]` to apply after import so the footprint matches.
    pub suggested_scale: Option<[f64; 3]>,
}

/// Availability of a backend (mirrors `scene_sfm::Availability`).
pub enum Availability {
    Available,
    Missing(String),
}

/// One backend of generative massing.
pub trait GenProvider {
    /// Cheap check that the backend is usable (key present, reachable).
    fn probe(&self) -> Availability;

    /// Generate a massing model from the given images.
    fn massing(&self, input: &GenInput, opts: &GenOptions) -> Result<GenOutput>;
}
