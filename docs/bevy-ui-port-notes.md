# bevy-viewer UI port — work-in-progress notes

Status as of 2026-10-13, mid-session. Written as a handoff: pick up from
here on the new projects drive. Spec of record:
`../scene-mcp/docs/viewer-ui-spec.md` (web viewer `viewer/main.js`
v0.12-features is the behavioural source of truth).

Relevant pi sessions (find under `~/.pi/agent/sessions/<dir>/`):

- `01a128e2-72f7-7194-a090-7984177773a5` (cwd `nursery/scene-mcp`,
  started 2026-10-11 02:54) — authored `viewer-ui-spec.md` and the web
  viewer v0.12 features it describes.
- `01a12f0c-007d-7620-a3db-4201a276ec2b` (cwd `scene-mcp-materials`,
  started 2026-10-12 07:37) — bevy-on-r600 exploration: fork patches,
  first GLB render, why this app exists.

## Where things stand

Branch `feat/bevy-app` (everything bevy-app related goes here; commits
staggered, one stage each). Commits so far:

| commit   | stage                                                                 |
| -------- | --------------------------------------------------------------------- |
| `c03bbad`| egui plugin + fork patches so bevy_egui unifies with the bevy fork    |
| `d2f9b22`| scene-api client: worker thread + SSE listener (api.rs)               |
| `ecdec25`| server model loading, App state, persisted settings (state.rs, scene.rs) |

Verified working: egui renders on r600/HD 5770 (GL 4.6), SSE events flow,
server GLBs download → cache → spawn → camera auto-frames, outliner builds,
screenshots fire. No UI panels yet (only a placeholder "UI port starting…"
window).

## Next steps (planned stages)

4. **bevy-inspector-egui** (user decision): embed it for early development
   — world/entity inspector covers the "Scene" outliner accordion
   temporarily and makes GLB-node debugging much easier. Version notes:
   `bevy-inspector-egui 0.37` targets bevy 0.19 and depends on
   `bevy_egui 0.40`; we use `bevy_egui 0.42`, so either downgrade
   bevy_egui to 0.40 or check whether the inspector's bevy_egui req is
   `0.40-0.42` before assuming. It depends on individual bevy_* crates —
   expect to extend the `[patch.crates-io]` fork list on the
   machine-local branch `macpro-5-1/r600` the same way as for
   bevy_egui (see commit c03bbad).
5. Hand-written egui panels: top bar, Overview accordion (Projects,
   Settings), status line, toasts, info card.
6. Camera controls to spec: LMB orbit, RMB pan, wheel zoom, damping;
   click-select (ray vs mesh AABBs) with gizmo highlight.
7. Scan accordion (form → POST /api/scan, 1s status polling, stop, clear).
8. Photos/Videos/Debug accordions + uploads (sfm button, drag & drop) +
   photo thumbnails as egui textures.
9. 3D overlays: annotations (gizmo boxes by color + labels), photo-cam
   frustums + image planes, roof plane.
10. Docs update (docs/bevy-viewer.md, architecture.md, features.md),
    `cargo test --workspace`, final screenshot verification.

## Key design decisions (already in code)

- **api.rs** — one worker thread (std mpsc request queue) + one SSE
  thread with 2s reconnect; events land in `ApiEvents` (VecDeque
  resource) drained by `poll_api` each Update; `state::process_api_events`
  is the single consumer that updates state and issues follow-up
  requests. `Sse(Changed)` reloads the current model; photos/videos/
  annotations events refetch the corresponding lists.
- **Model loading** — GLB bytes are cached to `work/cache/model-NNN.glb`
  (counter forces a fresh asset) and spawned as `WorldAssetRoot`; the
  outliner is built when children materialise (`await_scene`), reading
  `Name` + `GltfExtras` (extras JSON: scene_id, part, label, notes,
  features). Camera framing from world AABB over all mesh entities.
- **Persistence** — `work/bevy-viewer.json`, mirrors the web viewer's
  `viewer_*` localStorage keys (`Persisted` struct, atomic dirty flag,
  debounced 1s writes).
- **Custom messages** need `.add_message::<T>()` (bevy 0.19 message
  API: `Message`, `MessageReader/Writer`).
- **despawn() is recursive** in bevy 0.19; scene swap = despawn old root,
  spawn new `WorldAssetRoot`.
- Base URL: `--api` flag → `SCENE_API_URL` → `http://127.0.0.1:8788`.

## Environment gotchas (this machine)

- r600 (HD 5770) has no Vulkan: the app defaults to `WGPU_BACKEND=gl`
  when `SCENE_VIEWER_R600=1` is set (machine-local via untracked
  `.cargo/config.toml`); `LIBGL_ALWAYS_SOFTWARE` must be unset (scoped
  to the zed alias in ~/.bashrc). SSAO/OIT/GPU-preprocessing warnings
  are expected.
- Fork patches live at `fluid-notion-labs/bevy-r600` (branch
  `r600-0.19.1`) and `fluid-notion-labs/wgpu-r600` (branch
  `r600-29.0.4`), wired via `[patch.crates-io]` on the machine-local
  branch `macpro-5-1/r600` (main stays on crates.io bevy); local
  checkouts in `vendor/` (untracked). There is also a branch
  `macpro-5-1/graphics-card-wonkiness` on both forks for machine-specific
  work.
- Disk pressure: `target/` grows to 37 GB and a full disk caused a
  linker bus error once — `rm -rf target/debug/incremental` and build
  with `CARGO_INCREMENTAL=0`. New drive: same advice.
- scene-api on 8788 is this checkout (sibling repo owns 8787). The spec's
  scan/tombstone/annotations endpoints exist in the sibling checkout's
  newer scene-api, NOT in this one — the bevy client degrades to a toast
  on 404. Either run the sibling's scene-api against 8788-style data or
  port the endpoints when those features matter.

## After the move

New projects drive → paths change; nothing in the repo hardcodes the old
path except these notes. First commands after clone:

```
git checkout feat/bevy-app
cargo build -p bevy-viewer      # CARGO_INCREMENTAL=0
SCENE_API_ADDR=127.0.0.1:8788 cargo run -p scene-api   # in another shell
cargo run -p bevy-viewer        # loads /api/scene.glb or last model
```
