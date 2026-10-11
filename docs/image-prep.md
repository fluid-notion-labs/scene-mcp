# Image prep for generative massing — detection, removal, cropping

Plan (2026-10-11). Feeds #29 (generative massing). Goal: give the hosted
generators (Meshy/Tripo) clean "whole subject" images, instead of raw
walkaround frames full of foreground clutter.

The first real run showed the problem: four timelapse frames sent to Meshy
multi-image-to-3d reconstructed the bikes, ladder, and fence along with the
house. The generators reconstruct whatever dominates the images; the fix is
upstream of the API call, in image preparation.

## Pipeline

```
photo ─→ detect      "the building" bbox, "the bikes" bbox   (semantic)
      ─→ remove      erase clutter, fill with wall/grass      (inpainting)
      ─→ crop        to subject bbox + margin
      ─→ (gate)      saturation/contrast/edge/sharpness stats, reject bad
      ─→ Meshy/Tripo multi-image-to-3d
```

The detection step needs a model; the rest is deterministic image
processing. "Corners" in the earlier discussion = the bbox corners of the
detected subject — semantic detection, not Harris corners.

## Prior art (surveyed 2026-10-11)

- **Grounded-SAM** (IDEA-Research; GroundingDINO + SAM, ★17.8k) —
  text-prompted segmentation ("the building", "the bikes") → masks. The
  gold standard; needs a GPU to be practical.
- **SAM / SAM 2** (Meta, ★55k/★20k) — segmentation, but no text prompts;
  needs points/boxes from somewhere.
- **rembg** (danielgatis, ★25k, U²-Net/IS-Net backends) — salient-object
  background removal. CPU-friendly. Risk: saliency may pick the bikes in
  the foreground, not the building.
- **IOPaint** (formerly `lama-cleaner`) — object removal UI + API with
  **LaMa** inside; state-of-the-art inpainting for removal, runs on CPU.
  The local quick path.
- **OpenCV `inpaint`** (Telea/NS) — classic pixel fill; only good for
  small holes. A bike-shaped hole in a wall is too large.
- **Cloudflare Workers AI** catalog: `moondream3.1-9B-A2B` (VLM; object
  detection with text prompts → structured bbox JSON) and
  `stable-diffusion-v1.5-inpainting` (mask inpainting). No dedicated
  detector/segmenter models in the current catalog.

## Tier 0 — quick path, mostly local (start here)

1. **Detection**: Workers AI `moondream3.1-9B-A2B` — one HTTP call per
   image, prompt for the subject bbox (and separately for clutter:
   "bikes", "ladder", "fence"). Needs a Cloudflare API token + account ID
   in `env/.env`.
2. **Removal**: IOPaint/LaMa locally (CPU). Mask = clutter bbox; output =
   clean image.
3. **Crop**: ImageMagick (`convert -crop`) to the building bbox + margin.
4. **Gate**: imageproc (Canny/Harris/sharpness — see `scene-frames` blur
   scoring for prior art in-repo) to reject soft or low-contrast images
   before spending generator credits.

No GPU, no containers, works today. Limitation: one image at a time, and
moondream bbox quality is the weak link (verify by eye — we have the
viewer photo loop for that).

## Tier 1 — Cloudflare Containers (CPU, always-on)

If Tier 0 proves out and this becomes habitual rather than a one-off, move
it into a container so the pipeline is a single API call from anywhere
(scene-gen, the viewer's SFM button, a Worker cron over a whole photo
drop):

- **What runs in the container**: IOPaint with LaMa, plus local detection
  fallbacks for CPU — rembg for saliency, optionally ONNX-quantized
  GroundingDINO/SAM if CPU speed allows. Detection via moondream can stay
  on Workers AI (it's a cheap call; the container does removal + crop).
- **Why containers fit**: LaMa is pure CPU work; no GPU needed. Cloudflare
  Containers (GA 2025) run Docker images controlled by a Worker/Durable
  Object — scale to zero when idle, wake on request, deploy with
  `wrangler deploy` from a Dockerfile. That replaces "run iopaint on the
  dev box" with an always-available endpoint, and it sits next to the
  existing r2gate worker (see `docs/gpu-runner.md`) which can serve the
  image payloads.
- **Shape**: one endpoint, `POST /prep` with image(s) + prompts →
  `{cleaned_image, bbox, mask}`. Or pull input from R2 and write results
  back, same data plane as the GPU runner.
- **Facts to verify at implementation time** (docs are JS-rendered;
  captured 2026-10-11 from summaries, not primary source): instance types
  and vCPU/memory ceilings, image size limit (a PyTorch + LaMa image is
  ~2–4 GB; may need a slim build), sleep/scale-to-zero defaults, billing
  per instance-second. If the image size limit forces a slim build,
  onnxruntime + LaMa ONNX is the fallback.

## Tier 2 — RunPod GPU (Grounded-SAM) — a bit down the road

Grounded-SAM gives the best masks (text-prompted instance segmentation).
It is the *easiest* GPU job we could run — much simpler than the SfM
attempt (see `docs/gpu-runner.md`, `docs/sfm-experiments-2026-10-10.md`):

- **No build from source on the box**: standard PyTorch models, prebuilt
  Docker images exist (`IDEA-Research` publishes Grounded-SAM images;
  HuggingFace for weights). The SfM job needed a Rust toolchain build on
  the pod; this doesn't.
- **No pose solving, no fragile optimization**: detection is idempotent
  per image and its output is *advisory* (a crop/mask, verified by eye
  before credits are spent). A bad result wastes seconds, not a run.
- **Reuses the gpu-runner machinery as-is**: R2 data plane (frames in,
  cleaned images + masks out), `scripts/remote-sfm/run-remote.sh` logging
  discipline, guaranteed stop on completion + deadline watchdog.
- **Job shape**: one pod, N images + prompt list → per-image bboxes JSON,
  masks PNG, cleaned images, crops. Minutes per image on a 4090-class
  card; a whole walkaround is a single-digit-dollar job.
- **When to bother**: if moondream bboxes routinely miss (Tier 0 gate
  keeps rejecting images), or when batch prep of many photos makes the
  per-image HTTP calls tedious. Not before Tier 0 has produced a
  yes/no verdict.

## Integration point

`scene-gen prep <images> --prompt "the building" [--remove "bikes,ladder"]
--out dir` — Tier 0 first (Workers AI detection + local IOPaint), with a
`--backend runpod|container` flag later mapping onto the tiers. The
generative backends in `scene-gen` stay unchanged; prep is a filter in
front of `GenInput::from_paths`.
