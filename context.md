# Session context — 2026-10-11

Snapshot of where things stand. Scratch notes, not committed (add to .gitignore if it bothers you).

## Repo state

- Branch `main` at `124fb29`. Working tree clean except this file.
- `cargo test --workspace`: green (53 passed).
- scene-api running on 127.0.0.1:8787; viewer connected.

## Done this session (diagramming burst, ~10:58–11:40)

- **Replanned the queue** (`9eaa9b6`): deferred the SfM/runpod entries,
  queued diagramming as #25–27 ahead of the massing work.
- **Shipped #25 — text labels on parts** (`63b5e9a`): `label` on `PartInfo`
  (rides `extras.part`, GLB round trip tested), `set_part_info` label param;
  viewer renders canvas-texture decals on the part's largest face, with a
  camera-facing sprite fallback for thin bars.
- **Shipped #28 — viewer settings panel** (`1aa4e34`, checked off `c4c9be0`):
  ☰ hamburger top-left — ambient-light slider (0–3, default 0.6) +
  directional-light toggle, persisted in localStorage.
- **Fixed en route** (`d640257`): GLB export wrote glTF-default
  metallicFactor 1.0 → rendered black under ambient-only light. Export now
  writes explicit PBR materials (metallic 0) with per-family base colors.
- **Viewer label polish** (`4bb431d`, `f3e8618`): capped edge-label sprite
  size, SSE auto-reconnect after fatal close, world-aligned edge labels,
  per-entity contrast text color.
- **Fixtures**: labeled contextual architecture diagram (vertical, 9 nodes
  + 9 edges, `3271a60`), then `ai-harness-memory` map fixture — local +
  cloudflare architectures side by side (`124fb29`). Built by hand via MCP
  tools (planes/boxes + edge bars), no labels-to-layout tooling yet.

## Next up: cursor at #26

- **#26 Edges/arrows between parts**: parametric `edge` primitive (thin bar
  + arrowhead cone) from node A to node B — explicit endpoints or auto
  between node origins. Viewer renders line + arrowhead. Acceptance: edge
  between two labeled planes reads as an arrow; GLB round trip.
- **#27** follows: diagram doc format (JSON, Mermaid-flavored) + MCP tool
  `build_diagram`, accepting Mermaid flowchart text. First use: contextual
  architecture (`research/context/architecture.md`).
- The manual demos used plain edge bars — the arrowhead primitive is the
  unshipped part of #26.

## Known issues / housekeeping

- Untracked symlink `explorations -> ../../../explorations/` at repo root
  (created during this session, purpose unclear — self-referential back to
  the parent repo). Awaiting user decision: delete, ignore, or commit.
- Viewer parse error on first refetch after `scene_new` (empty scene) —
  seen in logs today as `RangeError: offset is outside the bounds of the
  DataView`; recovers next version. Cause: refetch racing the GLB rewrite.
- SSE drops every ~90 s (auto-reconnect covers it); stale MCP server
  processes accumulate across reloads.
- Phone videos/photos pull still pending user (adb ready, no device
  attached; files can go to `~/Pictures/phone-pulls/`).

## Parked (deferred by 9eaa9b6, not forgotten)

- **#29 generative massing**: user's building 10 × 12 m footprint;
  hyperlapse video `tmp/walkaround-20261010.mp4` (8 s, 241 frames, 1080×1920).
  `tmp/frames-walkaround/` is BAD (torn first/last frames) — re-extract with
  `scene-frames` and verify before use. Meshy ~30 credits/run, one shot.
  Tripo backend ready, no API key yet (~3× cheaper).
- SfM (visloc-rs) experiments: see `docs/sfm-experiments-2026-10-10.md`.
