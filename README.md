# scene-mcp

Lightweight, Blender-like 3D scene server exposed over MCP: an AI authoring
models and structure via typed tools. Models are glTF/GLB trees with group
nodes, parametric primitives, and per-node part metadata.

Belongs to the research doc at `research/scene-mcp/README.md` in the parent
explorations repo (which symlinks this directory as `research/scene-mcp/scene-mcp`).

## Docs

- `features.md` — feature queue; the cursor marks current position.
- Skill for AI agents: [fluid-notion-labs/scene-mcp-skill](https://github.com/fluid-notion-labs/scene-mcp-skill) (SKILL.md + references, follows the claude-skills convention).
- `docs/architecture.md` — what is actually built: data model, id/extras
  scheme, GLB serialization flow, tool surface.
- `docs/materials.md` — part materials model (kind + spec + treatment).
- `docs/bevy-viewer.md` — run guide for the native Bevy desktop viewer.
- `docs/sfm-providers.md` — SfM provider survey and backend roles.
- `docs/gpu-runner.md` — RunPod + R2 GPU runner design.
- `docs/sfm-experiments-2026-10-10.md` — first live SfM run findings.
- `research/2026-10-09-review.md` — design review with known issues.

## Layout

- `crates/scene-core/` — arena scene tree, transforms, parametric primitives, part info. No I/O, no MCP types (wasm-friendly for the later Cloudflare path).
- `crates/scene-gltf/` — GLB import/export, `extras` mapping. (stub, M2)
- `crates/scene-mcp/` — `rmcp` stdio MCP server with the authoring tool surface. With `SCENE_API_URL` set, every mutating tool call also pushes the scene to the HTTP API, so GUI clients live-update as the AI authoring session works.
- `crates/scene-api/` — local HTTP API over a scene (axum): tree, BOM, GLB download/upload. This is what the viewer (and later the Bevy client) talks to.
- `viewer/` — Svelte 5 + three.js browser viewer (SPA, `npm run build` → served by scene-api at `/viewer/`). Live scene + entity tree, 📷 capture → reference photos, log relay, PWA-installable. Renamed from `viewer2/` 2026-10-25; the older no-build `viewer/` was retired 2026-10-18 (recoverable in git history).
- `crates/scene-frames/` — frame grabber for timelapse / walk-around videos: ffmpeg decode with LRU + keyframe seek, blur ranking, JPG export of the selected set. CLI `info|blur|export`.
- `crates/scene-sfm/` — backend-neutral `SfmProvider` trait + types (`FrameSet`, `Camera`, `Intrinsic`, `Point3dRgb`, `SfmResult`), COLMAP model parser, `ColmapProvider` (CLI subprocess). CLI `probe|reconstruct|show`.
- `scripts/remote-sfm/` — GPU runner script (RunPod instance + R2 data plane; design in `docs/gpu-runner.md`).
- `vendor/` — third-party sources kept as research references (colmap, glomap, Hierarchical-Localization, visloc-rs, cloudrust-mcp, dev-relay, loadfu, manifold, meshopt*, vtkio, csgrs-src symlink → scene-mcp-materials, blender — shallow clone for keymap/transform research).
- `workflows/` — workflow packs (M3.5).
- `fixtures/`, `tests/` — sample GLBs and integration tests.
- `docs/` — architecture documentation.

## Status

M0–M2 done, plus viewer/scene-api stack and native desktop viewer:
- 23 MCP tools live over stdio (rmcp 3.5), scene tree as a resource (`scene://tree`).
- `scene-core`: arena tree, TRS transforms, box/cylinder/plane meshes, reparent cycle check, BOM aggregation, part materials (kind + spec + treatment, `docs/materials.md`), spatial features, serde round trips. Builds for `wasm32-unknown-unknown`.
- `scene-gltf`: GLB export (gltf-json + binary buffer) and import. Own exports round trip with names, hierarchy, part metadata, stable ids (`extras.scene_id`) and parametric dimensions; foreign GLBs import as opaque meshes.
- `scene-api` + `viewer/`: local HTTP API (tree, BOM, GLB, SSE events, photo upload, viewer log relay) and the browser viewer with live MCP→viewer sync, reference photos and photo-camera frusta.
- `bevy-viewer` (#36, shipped): native Bevy desktop client (windowed + headless), orbit camera, GLB load, raycast picking, live SSE sync, and screenshot relay to `/api/photos` so the agent reads them via `get_viewer_photo`.

Feature queue continues through #63 in `features.md`. Current workstream is
**architecture-gen v1** (cx doc `docs.architecture-gen-v1`, tasks 1–4, 5.1–5.2,
7.2–7.3 shipped): `work/<project>/recipe.scene` as source of truth, the GLB
as build artifact — recipe parser/checker/renderer in `crates/scene-recipe`
(semantic structure vocabulary: wall/post/roof/roof-beam/roof-arch/colorbond,
inst expansion, mirror baking, joins as data with geometric validation and
drift reporting), runfile bin, project wiring via `POST /api/projects/render`,
and the geo provider registry + `POST /api/geo/terrain` HTTP endpoints.
Remaining: persistent geo tile cache (3.4, phase 2), acceptance demo
round-trip (7.1), docs/tooling polish (6.2).

## Dev

```
cargo test --workspace
cargo run -p scene-mcp   # stdio MCP server
cargo run -p scene-api   # HTTP API on 127.0.0.1:8787 (sample scene seeded)
cargo run -p scene-api --example write_fixture   # regenerate fixtures/sample.glb
cargo run -p scene-frames -- info|blur|export <video|frames-dir> …
cargo run -p scene-sfm -- probe|reconstruct|show …  # COLMAP backend
cargo run -p scene-mcp --example demo_birdhouse     # scripted end-to-end demo

# then open http://127.0.0.1:8787/viewer/
# (scene-api serves viewer/ and fixtures/ itself; alternatively any static
# server over viewer/dist plus the repo root works, e.g. serve-directory -l -p 8000 .)
```

The viewer's "Live" button connects to `scene-api`: it fetches `http://127.0.0.1:8787/api/scene.glb` and then subscribes to `GET /api/events` (SSE), refetching automatically on every scene change. So MCP-driven authoring shows up in the browser as it happens: run `scene-api` and the viewer, then run an MCP session with `SCENE_API_URL=http://127.0.0.1:8787/api/scene` (see `tests/demo_birdhouse.py` for a scripted example). `PUT /api/scene` replaces the server's scene with a GLB or serialised scene JSON; `scene-api` sends CORS headers so the cross-origin fetches work.

The viewer also **relays its console logs to `scene-api`** (`POST /api/log`, batched): `scene-mcp` polls them once per second and a `get_viewer_logs` MCP tool returns them, so the agent can debug the viewer through the MCP server without a browser. Call `get_viewer_logs` in an MCP session to read the viewer's console (SSE status, GLB loads, errors).

**Reference photos.** The viewer's 📷 Picture button uploads an image to `POST /api/photos`; the Pictures button shows a popup list of what's uploaded (thumbnails, click to open full size). The agent reads them via MCP: `get_viewer_photos` lists them, `get_viewer_photo {id}` returns the actual image as image content — so the agent can see what the user photographed and build the scene to match. Photos are in-memory, capped at 12 / 8 MiB each.

**Photo camera poses.** The agent can then *guess where each photo was taken from*: `set_photo_camera {id, position, target, fov?}` (MCP) stores the pose at `PUT /api/photos/{id}/camera`, and the viewer renders each posed photo as a camera frustum (blue wireframe, real fov and image aspect) with the photo itself attached at the frame — so you can see in the scene which patch of the world each picture covers. Toggle with the viewer's 📐 Cameras button (state persists in `localStorage`). `clear_photo_camera {id}` removes a pose. The viewer learns about pose changes via a `photos` SSE event from `GET /api/events`.

## Debugging the live sync

Server logs use standard `RUST_LOG` semantics (tracing `EnvFilter`): unset
means `info`; per-crate/module directives work, e.g.
`RUST_LOG=scene_mcp::push=debug,scene_api=debug`. Logs go to stderr.

```bash
RUST_LOG=debug cargo run -p scene-api   # PUTs, SSE connects, GLB fetches
RUST_LOG=debug cargo run -p scene-mcp   # push attempts, successes, failures
```

Viewer logs are in the browser console, mirrored on the same level ladder:
open the browser devtools console (the viewer relays everything it logs to
`/api/log`, see below; the old `viewer/?log=debug` URL parameter is gone
with the retired viewer).
Look for `SSE connect`, `SSE changed (version N) → refetching GLB`.

The same entries are relayed to scene-api and readable from the MCP
session via **`get_viewer_logs`** — so the agent debugging a live session
can see the browser side without your help. scene-api's own events (photo
uploads, scene replacements) appear in the same stream prefixed `[api]`.
The scene-mcp poller takes its base URL from `SCENE_API_BASE`, or derives
it from `SCENE_API_URL` by stripping the `/api/scene` suffix.

The chain to check, in order: MCP push attempt (scene-mcp log) →
`scene replaced` (scene-api log) → `SSE changed` (viewer console) →
`scene.glb served` (scene-api log) → parse (viewer console). Any link can
be observed from the agent's side via `get_viewer_logs` or RUST_LOG logs.

## MCP setup

### pi

```bash
pi mcp add scene-mcp \
  --cwd /path/to/scene-mcp \
  --env SCENE_API_URL=http://127.0.0.1:8787/api/scene \
  -- cargo run -q -p scene-mcp
pi mcp list   # should show: connected, 23 tools
```

This writes a user-level entry to `~/.pi/agent/mcp.json` (available in every
pi session; the absolute `--cwd` points at this repo). `SCENE_API_URL` turns
on the live push so MCP-driven changes show up in the viewer — it is
harmless when `scene-api` isn't running (a stderr note per push attempt).
Start a new pi session (or run `/reload`) after adding; tools are then
available as `mcp__scene-mcp__<tool>`.

Alternative: a project-level entry (`pi mcp add -l …`) lives in
`.pi/mcp.json` in this repo and is used only once the project is trusted in
pi.

### Other MCP clients

The entry is standard; for Claude Desktop, Claude Code, Cursor etc., add to
the client's `mcpServers` config:

```json
{
  "mcpServers": {
    "scene-mcp": {
      "command": "cargo",
      "args": ["run", "-q", "-p", "scene-mcp"],
      "cwd": "/path/to/scene-mcp",
      "env": {
        "SCENE_API_URL": "http://127.0.0.1:8787/api/scene"
      }
    }
  }
}
```
