# SfM experiments — 2026-10-10

Status log for getting the 8 house photos through a real reconstruction.
Follow-up to `docs/sfm-providers.md` (provider survey) and the synthetic
`tmp/sfm_spike` (COLMAP-format outputs from generated scenes). All scratch
data lives in `tmp/` (gitignored).

## Photos

8 reference photos of the house, uploaded via the viewer into scene-api's
in-memory store (`GET /api/photos`). Originals are ~4–6.5 MB JPEG,
4624×3468, Samsung SM-A528B (Galaxy A52, main camera ≈26 mm equiv).
EXIF carries **no focal-length tags**, so intrinsics must be guessed or
refined.

- `tmp/photos-resized/` — 1024×768 copies (65–140 KB) via ffmpeg. These
  read fine in-session; the original size was likely why photo reads were
  heavy. `orig-9` is a 1×1 test PNG, ignore.
- `tmp/photos-2048/` — 2048×1536 copies for SfM runs.
- Content: img1/img2 backyard side, img3/img6 carport interior (opposite
  ends), img4/img5 street corner + solar side, img7/img8 side wall with
  the Navara. img2 has a finger over part of the lens.

## Cloudflare Workers-AI: ruled out

Checked both catalogs (Aug 2026 snapshots):

- **Workers AI hosted** (70 models): LLMs, vision-language models,
  image gen, TTS, embeddings, resnet-50. Zero depth estimation, zero
  multi-view/reconstruction models (no VGGT/DUSt3R/MASt3R, no
  depth-anything, no NeRF/GS).
- **Unified catalog** (242 models incl. third-party via AI Gateway):
  grep for depth/3d/nerf/splat/reconstruction → zero hits.
- Workers AI does not accept custom weights, so BYO is not an option.

Best it offers is a vision LLM describing the scene in prose — no metric
geometry. Conclusion: any reconstruction backend must run elsewhere
(visloc-rs locally / on a GPU box, or a hosted API over plain HTTP).

## visloc-rs runs (vendor/visloc-rs)

Primary tool: the `unordered_sfm_demo` example (SIFT → matching →
COLMAP-style verification → incremental mapper → COLMAP text model).
Already built at `vendor/visloc-rs/target/release/examples/`.

**All runs here are CPU-only.** The `gpu` feature was not in the build
(`--gpu-match` errors: "needs a build with --features gpu"), and this
machine has no usable GPU anyway: the only card is a Radeon HD 5770 on
the legacy `radeon` driver, which RADV rejects, so wgpu would see only
lavapipe (a CPU Vulkan implementation). The wgpu paths (`--gpu-match`,
`--gpu-sift`, `--gpu-ba`) are a separate experiment for a real GPU box.

### Progression

| Attempt | Setup | Result |
| --- | --- | --- |
| 1 | 1024px, guessed fx=1150, default matching (ratio 0.8 + cross-check), retrieval pairs | 1/28 pairs verified → `NoSeedPair` |
| 2 | exhaustive, ratio 0.9 | 2/28 verified, 13/15 pairs "degenerate" → `NoSeedPair` |
| 3 | + `--refine-intrinsics` | same; BA refines fx 740→628 from only 2 images (unstable) |
| 4 | `--diagnose-pairs-csv` | **key diagnostic** (below) |
| 5 | `--rescue-bridging --rescue-match-ratio 0.95` | all 25 bridges admitted, view graph fully connected — but mapper still sees only the 2 verified pairs; 0 tracks |
| 7 | `--rematch-stems … --rematch-no-cross-check` | rematch improves img4-img7 E 128→295, but primary matches unchanged |
| 8–9 | patched primary pass to disable cross-check (`VISLOC_MATCH_NO_CROSS_CHECK`, see below) | 28/28 verified, 3775 inliers — but **every seed pair fails to triangulate** |
| focal sweep (1024px, cc=off) | fx 500–1600 | well-triangulated counts 0–17 of ~485; nothing passes the seed gate (needs ≥15) |
| 2048px, 8192 kps | ratio 0.9, cross-check on | 28/28 verified, 2686 inliers — seeds still fail |
| focal sweep (2048px) | fx 1100–2100 | **fx 1100/1700/1900: pair (3,6) triangulates 105–165 points, seeds 2/8 with 77–123 tracks** |
| + `--colmap-style --structureless-registration` | fx 1700 | seed 2/8 (123 tracks); structureless pass needs ≥3 registered neighbours, only 2 exist → growth deadlocks |

Current best: a valid 2-image reconstruction of the img4–img7 pair
(street corner + side wall) with 123 triangulated points. The other 6
photos never register.

### The diagnostic that mattered

`--diagnose-pairs-csv` runs 4 match profiles per pair (ratio
0.8/0.9/0.95 × cross-check on/off) and reports raw matches, RANSAC
inliers, and COLMAP verification class. Findings on this photo set:

- Cross-check ON: raw matches collapse to <80 per pair, most pairs then
  verify as "degenerate" (too few matches for a stable F/E estimate).
- Cross-check OFF: raw matches 250–1400 per pair, 30–50% RANSAC inliers,
  most pairs verify fine (e.g. img1–img2: 1372 raw → 485 inliers).
- But the cross-check-free inlier sets triangulate almost not at all
  (0–17 of several hundred), while the smaller cross-checked sets
  triangulate well. Interpretation: this scene is texture-repetitive
  (brick, grass, pavers); without mutual-nearest confirmation, many
  matches land on the wrong copy of a repeating pattern, and RANSAC
  locks onto a self-consistent but wrong epipolar model.

### Local patches to vendored visloc-rs

One line, in `vendor/visloc-rs` (uncommitted, revert with
`git checkout examples/unordered_sfm_demo/main.rs`):

- `examples/unordered_sfm_demo/main.rs`: the primary match pass passed a
  hard-coded `true` for cross-check into `verify_pairs`. Changed to
  `std::env::var_os("VISLOC_MATCH_NO_CROSS_CHECK").is_some()` so the
  no-cross-check profile is reachable without editing. Default behaviour
  unchanged.

Build note: the repo's `.cargo/config.toml` forces
`-C target-feature=+avx2,+fma`. The sandboxed dev CPU here reports **no
AVX2/FMA** (build scripts die with SIGILL). Build with:

```bash
RUSTFLAGS="-C target-feature=-avx2,-fma" cargo build --release \
  --example unordered_sfm_demo --features image-io
```

This changes floating-point codegen vs their pinned-toolchain binaries
(the repo pins 1.94.0 for determinism) — fine for experiments, don't
compare against their recorded baselines.

## The core difficulty

Incremental SfM is a chain reaction: the seed pair triangulates points;
every subsequent image must find ≥6 (default) correspondences to
**already-triangulated** points to register via PnP. A track gets a 3D
point only when ≥2 registered images observe it. With 8 photos:

1. The seed pair's tracks are length-2 and observe nothing else.
2. A third image joins only if union-find chaining connects its
   keypoints to the seed pair's keypoints through a *shared keypoint*
   in an intermediate image (same detected corner matched in three
   images). SIFT detections that match pair (A,B) usually don't
   re-match in pair (A,C) on repetitive texture, so chains are rare.
3. Result: growth deadlocks at 2/8 images regardless of seed, matching
   profile, or focal. The structureless fallback can't help either —
   it requires ≥3 registered neighbours and only 2 exist.

This is not a visloc-rs bug — it's the known weakness of incremental
SfM on small, weakly-connected photo sets. COLMAP would hit the same
wall (and its defaults would verify even fewer pairs here).

## What would actually fix it

- **More photos** (best): 20–60 overlapping shots walking around the
  house at similar height, ~60–70% overlap between neighbours. Chaining
  density grows with connectivity, not photo count.
- **Learned features** (SuperPoint/LightGlue, `--matcher lightglue`):
  matcher quality directly improves chain formation. Requires ONNX
  models downloaded separately (not bundled) and the `n-inference`/
  onnx feature; heavier build.
- **Pose priors**: `--initial-poses-file` / the hybrid-prior path can
  anchor images roughly where we know they were taken, breaking the
  chicken-and-egg. Manual estimates from viewing the photos are enough
  for a first try.
- **Video instead of stills**: the timelapse/frame-grab pipeline in
  feature queue #23 sidesteps all of this — adjacent frames chain
  densely. The queue already has the visloc-rs run + pose import items.

## Next step: video pipeline (supersedes the pose-prior run)

The stills work is done as a diagnostic; no pose-prior attempt is
planned. The fix is dense overlap, and it now exists:

- **Input**: a Samsung hyperlapse walk-around video, pulled via adb
  from the phone — `tmp/walkaround-20261010.mp4` (1920×1080@30, 8.03 s,
  241 frames). Hyperlapse means adjacent frames are far apart in real
  time, so sampling stays dense: stride 2.
- **Frames**: `tmp/frames-walkaround/` — 121 JPGs (quality 90), exported
  by `scene-frames export --stride 2` (feature #22, shipped on branch
  `feat/scene-frames`). Blur scores looked healthy (top ~65k Laplacian
  variance); no blur culling needed.
- **Compute**: this dev box is CPU-only (see top of this document), so
  the SfM run goes to a rented GPU.

## Next step: RunPod GPU run

Decision: RunPod over Lambda for this job — per-second billing,
cheaper cards, true ephemerality (boot → run → terminate).

Scope of the run:

1. **Launch** a single-GPU pod, cheapest VRAM-sufficient card (a
   4090-class community instance is fine; wgpu needs only a few GB).
   SSH via RunPod's proxy; ephemeral key generated for the pod.
2. **Setup** on the pod: rustup + build deps, shallow clone
   `rsasaki0109/visloc-rs`, build the `unordered_sfm_demo` example with
   `--features gpu` (wgpu on the card; the repo's `.cargo/config.toml`
   AVX2 pin is fine on server CPUs). No ONNX/model downloads needed for
   the SIFT+GPU path.
3. **Upload** `tmp/frames-walkaround/` (~135 MB) via scp.
4. **Run** `unordered_sfm_demo` with GPU flags over the 121 frames;
   hyperlapse frame spacing is the open question — if stride 2
   under-samples the motion, re-export at stride 1 and retry.
5. **Download** the COLMAP-format output (cameras/images/points3D) and
   any sparse cloud; feed #24 (pose import → viewer frusta).
6. **Terminate** the pod. Expected cost: well under $1.

Success criteria: ≥ 100 of 121 frames registered with poses; COLMAP
output parses. Privacy note: house photos/video go to a RunPod
community-cloud container — acceptable for this experiment, worth
revisiting if this becomes a habit (a persistent dedicated box or
on-prem GPU would be the alternative).

If the GPU path fails to build or run, fall back to CPU on the pod
(server CPUs have AVX2 and many cores — still far faster than this
box).

Infrastructure design and lessons (R2 data plane, lifecycle guarantee,
Pulumi choice) live in `docs/gpu-runner.md`.

## Run log (RunPod A4000, 2026-10-10)

Actual run on pod `trvy9nabofzo90` (RTX A4000 16 GB, 112 vCPU,
community cloud, ~$0.17/hr):

- Video uploaded to R2, pulled by the pod via the r2gate worker at full
  speed (106 MB in seconds, checksums match). `scene-frames` was built
  as a static musl binary locally and run on the pod: 312 frames
  extracted there (stride 8, 1920×1080).
- visloc-rs cloned and built on the pod: **50 s** for the release build
  (112 cores). SIFT extraction of 312 frames: ~2.5 min, parallel.
- The RunPod console's stop/start **resets the container filesystem**
  (everything outside the restarted container is lost; the payload and
  tools were re-provisioned).
- Vulkan: the A4000 instance's NVIDIA ICD registers but returns NULL for
  all Vulkan entry points (CUDA works). GPU path unusable here; all runs
  are CPU.

Findings from the run sequence (all with the vendored
`unordered_sfm_demo`, frames at stride 8):

| Run | Config | Result |
| --- | --- | --- |
| 1–2 | defaults (legacy verification, cross-check on) | verified 2/3851 → `NoSeedPair` |
| 3 | + local stem window 32 | same (candidate source irrelevant) |
| 4 | + `VISLOC_MATCH_NO_CROSS_CHECK` | same — env var had no effect at default ratio 0.8 |
| 5 | + `--match-ratio 0.95` (cross-check off) | verified 45/3851, 1957 inliers → `NoSeedPair` |
| focal sweep | fx 1000–2600, legacy verification | identical — F-verification is focal-free |
| A | `--verification-mode full` | **3389 pairs classified: CALIBRATED=163, UNCALIBRATED=1919, DEGENERATE=1307** → still `NoSeedPair` |
| B | forced seed `--seed-pair 8,12` | still `NoSeedPair` — even a strong F-verified pair fails the seed gate |

Diagnose CSV over all candidate pairs (4 profiles each): adjacent-frame
pairs (step 1–4) DO verify with healthy inlier counts (e.g. step 4:
167 inliers, UNCALIBRATED); many longer-range pairs verify too. The
bottleneck is therefore not matching or candidate selection — it is the
seed gate, which re-computes two-view geometry with the **assumed
camera** and needs ≥15 well-triangulated tracks at ≥2° parallax. With
focal possibly wrong (EIS/hyperlapse crop is unknown), E-based
triangulation fails at every assumed focal tried so far.

Next experiments: focal sweep × `--verification-mode full` (running),
and if that fails, EXIF-free focal estimation from self-calibration or
`--refine-intrinsics` variants.
