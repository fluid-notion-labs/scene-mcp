# Compacted context — session "does cloudflare containers have access to gpu"

Source: `~/.pi/agent/sessions/--home-nick-projects-explorations-nursery-scene-mcp--/2026-10-10T04-48-15-882Z_01a12423-ea08-7175-b6b4-4113a08138f6.jsonl`
(2026-10-10 04:48–05:27 UTC. Compacted manually 2026-10-10.)

## What this session was

Two threads in one session: (1) a GPU/cloud-hosting question, (2) scoping the
timelapse → SfM → camera-poses pipeline for this repo. The second is the one
that matters going forward.

## Thread 1 — Cloudflare GPUs (answered, no follow-up needed)

- Cloudflare Containers has **no GPU access**. Cloudflare does not sell
  raw/virtual GPU instances at all.
- Cheapest/easiest GPU at Cloudflare = **Workers AI** (per-token managed
  inference, limited model catalog, free daily allocation) — only fits if a
  catalog model works.
- Raw GPU (own container/runtime): RunPod / Vast.ai (~$0.20–0.40/hr
  community 4090-class) cheapest for burst; Lambda Cloud ~$0.50–0.75/hr
  A10/4090; Hetzner dedicated cheapest for always-on (~€100–200/mo);
  AWS/GCP/Azure most expensive.
- For the SfM workload the session settled on **Lambda Cloud, 1× A10 24GB
  (~$0.60/hr)** — but note the visloc-rs decision below makes this
  optional, since wgpu runs on any GPU (even CPU/Colab).

## Thread 2 — Timelapse → SfM pipeline (the real work)

### Goal

User has a timelapse (video) of walking around a structure. End result:
**SfM reconstruction + camera poses for N frames**, imported into this repo
so the viewer shows the real walk-around path as camera frusta (upgrading
feature #19's guessed poses to real ones).

### Key decisions

1. **SfM = visloc-rs**, not COLMAP. `vendor/visloc-rs` (588 MB, shallow
   clone from an earlier session) is pure Rust, GPU via **wgpu** (no CUDA
   toolchain), benchmarked faster + more accurate than COLMAP on both
   photo SfM (ETH3D: 3.46× faster, 3.50 vs 4.68 cm) and video SfM (EuRoC:
   beats COLMAP CUDA on 8/8). Reads/writes COLMAP format, so nothing is
   locked in. Entry points: `gsplat_photos` (poses + splat/mesh),
   `unordered_sfm_demo` (poses + sparse cloud only).
   ```
   cargo run --release -p visloc-gsplat-train --features gpu,euroc \
     --example gsplat_photos -- --images ./frames --out runs/structure
   ```
2. **visloc-rs has no video input** (no mp4/ffmpeg anywhere in it) — so the
   frame-grabber step below is exactly the gap to fill, and it lives in
   this repo.
3. **Frame grabber (#22)**: new crate `crates/scene-frames`. Opens the video
   once, in-memory LRU of decoded frames around the current index;
   `get_frame(i)` — cache hit instant, miss seeks to nearest preceding
   keyframe and decodes forward, backfills ±N. Plus keep/drop selection,
   blur-score ranking (drop motion-blurred frames before SfM), bulk JPG
   export. CLI-first; MCP tools later if stepping-through happens from a
   session. Local, no GPU.
4. **Provider architecture (#23)**: COLMAP etc. planned as swappable
   backends behind a `SfmProvider` API in a `crates/scene-sfm`. Documented
   in `docs/sfm-providers.md` (capability matrix):
   - visloc-rs — covers everything (SfM, localization 98.96% @ 2.9 mm,
     sparse/dense, 3DGS) — **default**
   - COLMAP — full coverage incl. dense MVS, no splats
   - GLOMAP — global SfM speed only (COLMAP front-end)
   - hloc — best photo localization
   - Meshroom/AliceVision, ODM — best dense mesh/ortho
   Escalation ladder if visloc fails a scene: GLOMAP → COLMAP → hloc.

### Artifacts produced (committed)

- `features.md` — queued **#22** (scene-frames frame grabber), **#23**
  (SfM run over frame set via scene-sfm provider), **#24** (import
  recovered poses as photo cameras) — commit `68aa64b`.
- `docs/sfm-providers.md` — provider assay + matrix + API plan; #23
  rewritten around it — commit `206df13`.
- `vendor/` — shallow clones added (gitignored): `colmap`, `glomap`,
  `Hierarchical-Localization` (reference reading only, not dependencies;
  visloc-rs was already there).
- Existing scratch: `tmp/house_sfm*` (focal-scan runs), `tmp/sfm_spike/`
  (synthetic overlapping images + ground-truth poses,
  `tmp/sfm_spike/out/{cameras,images,points3D}.txt` in COLMAP text
  format), `tmp/photos-*` (real photo sets).

### Where it stopped

Session ended stalled: after "lets look at sfm+camera-pos now" (explored
tmp/ fixtures) the user asked about **reconstructing materials from the SfM
mesh bag, and whether SfM does features** — the model returned empty
responses and never answered. That question is **open**. (The "does SfM do
features" part: yes — feature detection/matching is the core of SfM; the
unanswered part is using mesh + imagery to recover per-part materials.)

## Next steps

1. Answer the materials-reconstruction question (open from the end of the
   session).
2. Scaffold `crates/scene-frames` (#22) — per queue, though cursor is at
   #21 (spatial features); user was deciding whether to jump ahead.
3. Build `crates/scene-sfm` provider API (#23) around visloc-rs default.
4. Pose import into the viewer (#24).
