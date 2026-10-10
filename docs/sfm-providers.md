# SfM / pose estimation / point cloud — provider assay

Survey of the available options for the timelapse → 3D recon pipeline
(feature queue #23), and the plan for one backend provider per option
behind a single API in `crates/scene-sfm`.

All providers exchange data in COLMAP model format
(`cameras.bin`/`images.bin`/`points3D.bin` + database), so any backend
can feed #24 (pose import) unchanged.

## What we need

1. **SfM**: many frames (video-derived), walk-around capture of a
   structure → camera poses + intrinsics + sparse point cloud.
2. **Pose estimation for new photos**: localize a held-out photo against
   the reconstruction (ties into #17/#19: real poses instead of guesses).
3. **Point clouds**: sparse (SfM byproduct) and, later, dense
   (MVS) — optional, per-scene.

## The options

### 1. visloc-rs — primary
- **What**: pure-Rust SfM (photo + video), VI-SLAM, 3DGS + meshing,
  map-based localization; GPU via wgpu (no CUDA toolchain). Vendored:
  `vendor/visloc-rs`.
- **Benchmarks** (their own, reproduced in repo): unordered-photo SfM
  3.46× faster than COLMAP CPU with 25% lower camera-centre error
  (ETH3D electro); video SfM faster than COLMAP CUDA on 8/8 EuRoC;
  localization 98.96% of held-out frames at 2.9 mm median.
- **Strengths**: same language/ecosystem as this repo — can be a
  **library dependency (in-process API)**, not a subprocess. Any GPU
  (wgpu), including Lambda's A10 or Colab. No Python.
- **Weaknesses**: young project; hard scenes (texture-poor, reflective)
  may still need the big guns.
- **Provider plan**: `VislocProvider` — in-process crate dependency where
  possible (pure Rust), falling back to its example CLIs
  (`gsplat_photos`, `unordered_sfm_demo`) for the GPU paths.

### 2. COLMAP — reference standard
- **What**: the industry-standard incremental + global SfM; CUDA
  accelerated feature extraction/matching; MVS patch-match for dense
  clouds. Vendored source: `vendor/colmap`.
- **Strengths**: most battle-tested, best registration on hard scenes,
  the interchange format everyone reads, built-in dense MVS.
- **Weaknesses**: heavy C++/CUDA build (use distro/conda binaries, don't
  build vendored source); slowest of the set on large inputs; GL GUI
  irrelevant to us (CLI only).
- **Provider plan**: `ColmapProvider` — external-process: drive the `colmap`
  CLI (`feature_extractor` → `matcher` → `mapper`, or
  `point_triangulator` for re-registration), parse COLMAP model output.
  Binary resolved from PATH; probe at runtime.

### 3. GLOMAP — fast global SfM
- **What**: global SfM from the COLMAP authors; ~10× faster than
  incremental COLMAP at comparable accuracy; reads a COLMAP database
  (front-end reuse), writes COLMAP models. Vendored: `vendor/glomap`.
- **Strengths**: big speed win on thousands of frames — exactly the
  timelapse case. Same authors/format as COLMAP.
- **Weaknesses**: needs a front-end (COLMAP feature extraction +
  matching) first; less robust than incremental on very weak geometry.
- **Provider plan**: `GlomapProvider` — external-process pair: `colmap`
  for front-end (database) then `glomap mapper`. Model output identical to
  COLMAP's, so parsing is shared.

### 4. hloc — robust learned features
- **What**: SuperPoint/ALIKED/DISK features + SuperGlue/LightGlue matching
  + NetVLAD retrieval, SfM and hierarchical localization; outputs
  COLMAP models. Python. Vendored: `vendor/Hierarchical-Localization`.
- **Strengths**: best robustness where classical features fail
  (low texture, repeated structure, lighting change across timelapse);
  SOTA visual localization (Aachen benchmarks).
- **Weaknesses**: Python + PyTorch; GPU strongly preferred (fine on
  Lambda); slower than the above per image.
- **Provider plan**: `HlocProvider` — external-process: a pinned Python
  venv running hloc's SfM pipeline script; shared COLMAP-format parser.
  Also the localization backend for "pose of a new photo".

### 5. Meshroom / AliceVision — full photogrammetry (optional, dense)
- **What**: end-to-end photogrammetry incl. depth maps and dense mesh
  texturing. Node-graph engine, scriptable via `meshroom_batch`.
- **Strengths**: dense mesh + texture out of the box; mature.
- **Weaknesses**: CUDA effectively required; heavy install; the
  timetable/dense extras are beyond current scope.
- **Provider plan**: `MeshroomProvider` — external-process, deferred
  (load when #24 is done and dense output is wanted).

### 6. ODM (OpenDroneMap) — containerized photogrammetry (optional)
- **What**: self-contained Docker photogrammetry (SfM + MVS + orthophoto),
  CPU by default.
- **Strengths**: zero local toolchain (one docker run), good for
  orbit-style captures of structures; no CUDA.
- **Weaknesses**: coarsest control; heavy; slow on CPU.
- **Provider plan**: `OdmProvider` — external-process (docker), deferred
  alongside Meshroom.

### Point cloud extras (all backends emit sparse; dense is opt-in)
- Sparse: every provider above, via COLMAP format `points3D.bin`.
- Dense/MVS: COLMAP patch-match (via `ColmapProvider`), or AliceVision/ODM
  providers when they land.
- Gaussian splats: visloc-rs `gsplat_photos` (poses + splat + mesh in one
  run) — exposed as a `VislocProvider` option flag, not a separate
  provider.

## The API

`crates/scene-sfm` defines the backend-neutral surface; providers
implement it. No backend knowledge escapes the crate boundary.

```rust
struct FrameSet { dir: PathBuf, image_names: Vec<String> }   // from #22
struct Camera { image: String, intrinsic: Intrinsic, extrinsic: Iso3 }
struct SfmResult {
    cameras: Vec<Camera>,           // registered frames only
    points:  Vec<Point3dRgb>,       // sparse cloud
    reference: ModelScaleInfo,       // arbitrary units — scale handling is ours
}

trait SfmProvider {
    fn name(&self) -> &'static str;
    fn probe(&self) -> Availability;              // binary/docker/lib present?
    fn reconstruct(&self, frames: &FrameSet, opts: &SfmOptions) -> Result<SfmResult>;
    // pose estimation for held-out photos (localization):
    fn localize(&self, map: &SfmResult, images: &[ImagePath]) -> Result<Vec<Option<Camera>>>;
}
```

- Options: feature/matching knobs per backend (`serde`), `max_features`,
  matching type, GPU on/off.
- All external providers (colmap/glomap/hloc) converge on one
  `parse_colmap_model()` — COLMAP format is the interchange.
- `visloc` is in-process where the pure-Rust path suffices.
- Discovery: `list_sfm_providers` → name + availability; caller picks
  (default order: visloc → glomap → colmap → hloc; hard scenes escalate).
- Later exposed as MCP tools (`run_sfm`, `list_sfm_providers`,
  `localize_photo`) once #22 ships frames.

## Capability matrix — who provides what

| Option | SfM (poses+intrinsics) | Photo localization (pose of held-out shot) | Sparse cloud | Dense cloud / mesh | Splats |
| --- | --- | --- | --- | --- | --- |
| **visloc-rs** | ✅ photo + video SfM | ✅ map-matching localization (98.96% @ 2.9 mm) | ✅ | ✅ mesh via gsplat pipeline | ✅ 3DGS |
| **COLMAP** | ✅ incremental + global | ✅ (vocab-tree localization) | ✅ | ✅ patch-match MVS | ❌ (feed into others) |
| **GLOMAP** | ✅ global SfM only | ❌ (uses COLMAP's) | ✅ | ❌ | ❌ |
| **hloc** | ✅ (SfM pipeline script) | ✅✅ its specialty (hierarchical loc, Aachen SOTA) | ✅ (via COLMAP-format out) | ❌ | ❌ |
| **Meshroom/AliceVision** | ✅ | ❌ | ✅ | ✅✅ (dense mesh + texture) | ❌ |
| **ODM** | ✅ | ❌ | ✅ | ✅ (MVS + orthophoto) | ❌ |

Upstreams: visloc-rs — rsasaki0109 (pure Rust); COLMAP — colmap/colmap
(ETH Zürich, reference standard); GLOMAP — colmap/glomap (same ETH group,
COLMAP-compatible global SfM); hloc — cvg/Hierarchical-Localization
(ETH CVG, SuperPoint/SuperGlue/NetVLAD); Meshroom — alicevision/Meshroom;
ODM — OpenDroneMap.

Consequences:

- Full coverage alone: visloc-rs and COLMAP each cover the whole column set
  (minus splats for COLMAP).
- Best localization: hloc. Best dense: Meshroom/COLMAP.
- Default (visloc) + escalation ladder (GLOMAP → COLMAP → hloc) covers every
  capability with ≥2 backends; Meshroom/ODM only add dense extras — deferred.

## Decision summary

| Provider | Role | Process | GPU |
| --- | --- | --- | --- |
| visloc-rs | primary default | in-process / own CLI | wgpu (any) |
| GLOMAP | large-set speed | colmap front-end + glomap | optional CUDA |
| COLMAP | hard-scene fallback + dense MVS | CLI subprocess | CUDA |
| hloc | robust fallback + photo localization | Python venv subprocess | PyTorch |
| Meshroom | dense mesh (deferred) | CLI subprocess | CUDA |
| ODM | turnkey container (deferred) | docker | none needed |
