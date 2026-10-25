# bevy-viewer — run guide

Native desktop viewer for scenes (`crates/bevy-viewer` — see
`crates/bevy-viewer` in the workspace; design notes in
`docs/architecture.md`, feature #36 in `features.md`).

Status: **M-B0–B3 shipped** — windowed + headless entry points, orbit
camera, lights, ground plane, GLB load from file or URL, F12/auto
screenshots to `work/screenshots/` **and relay to `/api/photos`**,
`bevy-inspector-egui` world inspector, scene-api SSE listener,
persisted settings, **left-click raycast pick**, and **M-B1 scene mirror**
(extras → ECS components so the outliner shows the scene-core tree).

## Run

```sh
cargo run -p bevy-viewer -- work/boneyard.glb
```

- The path argument is a GLB, relative to the workspace root (the
  directory `cargo run` runs from). Default: `fixtures/sample.glb`.
- **Main runs on upstream crates.io bevy** — fine on ordinary GPUs. On
  the Mac Pro (r600) the viewer needs the r600 profile: run it from the
  machine-local branch `macpro-5-1/r600` (carries the fork patches),
  which sets `SCENE_VIEWER_R600=1` via untracked
  `.cargo/config.toml` (see "Environment" below). Since the `.bashrc` change (2026-10-13) the
  variable is no longer exported globally — it is scoped to the `zed`
  alias — so a plain `cargo run -p bevy-viewer` now works in new
  terminals.
- First build takes a while; use `CARGO_INCREMENTAL=0` if disk is
  tight (the target dir grows past 12 GB otherwise).

## Controls

| Input          | Action                                        |
| -------------- | --------------------------------------------- |
| left-drag      | orbit around the pivot                        |
| right-drag     | pan (target + eye move together)              |
| mouse wheel    | zoom (~3%/notch, 0.3–5000 m)                  |
| left-click     | pick mesh → selects the owning node **and**    |
|                | glides the orbit pivot to its centre           |
| F              | frame the selection: eye moves to 2.5× its     |
|                | radius along the current view direction        |
| 1 / 2 / 3      | orbit / fly / walk mode                        |
| F12            | screenshot to `work/screenshots/shot-NNN.png` +
|                | upload to `/api/photos` for the agent         |

Orbit pivots on the last selected object (click-to-select); with no
selection yet it pivots on the initial scene target. Pitch is clamped
to ±85° so the Y-up look-at never degenerates near vertical.

Screenshots are numbered sequentially per run (F12 counter starts at
001; `shot-000` is reserved for auto shots). Every screenshot is also
queued for upload to the scene-api photo store so `get_viewer_photo`
can return it.

## Auto screenshots

The app takes a screenshot every ~3 seconds (up to 4 per run,
`shot-000`…`shot-003`), writes them to `work/screenshots/`, and uploads
them to `/api/photos`. This exists so the coding agent can see what it
built without anyone pressing keys: the first auto shot lands after the
scene has loaded and rendered.

## Headless mode

```sh
cargo run -p bevy-viewer -- --headless work/boneyard.glb
```

Runs without a window, renders to an offscreen 1280×720 target, and
auto-exits after 4 shots. Useful for agent verification without a
display server.

## Environment (this machine)

The target machine is a Mac Pro 5,1 with an AMD Radeon HD 5770
(`r600`/Juniper, pre-GCN). It has **no Vulkan** (no r600 Vulkan driver;
llvmpipe's Vulkan dies at `vkCreateDevice`), so the viewer on this
machine needs the **r600 profile**, enabled by `SCENE_VIEWER_R600=1`:

- defaults to `WGPU_BACKEND=gl` (GL 4.6 core via Mesa/EGL — works),
- forces zero per-shader-stage storage buffers (the card reports
  stage-independent limits; bevy then picks uniform-buffer bindings),
- needs `LIBGL_ALWAYS_SOFTWARE` **unset** — that variable forces
  llvmpipe software GL, and the adapter then reports a CPU device.

The profile is machine-local, not code-default: untracked
`.cargo/config.toml` (gitignored) sets the env so `cargo run` picks it
up:

```toml
[env]
SCENE_VIEWER_R600 = "1"
```

`~/.bashrc` no longer exports `LIBGL_ALWAYS_SOFTWARE` globally; it is
set only inside the `zed` alias (Zed's GPU renderer conflicts with old
Mesa on this card). If a terminal still has the variable set from an
old session, `env -u LIBGL_ALWAYS_SOFTWARE ...` as shown above.

## If it breaks

The failure chain is documented in detail in `docs/architecture.md`
("Patch forks"). Quick symptom → cause map:

| Symptom                                                        | Cause                                                              |
| -------------------------------------------------------------- | ------------------------------------------------------------------ |
| Adapter says device_type CPU / everything slow                 | `LIBGL_ALWAYS_SOFTWARE` set                                        |
| Panic: "Fallback system failed to choose present mode"         | winit display handle not reaching wgpu (bevy_render patch missing) |
| `GL_EXT_texture_shadow_lod` shader compile error               | naga patch missing                                                 |
| `textureLod(samplerCubeArrayShadow, …)` compile error          | bevy_pbr patch missing                                             |
| "Too many vertex shader storage blocks"                        | `constrained_limits` workaround in `main.rs` missing               |
| App quits shortly after start, "Internal RenderError"          | an SSAO error escaped the error handler (check `ssao_` filter)     |
| Screenshot is the clear color only                             | shot fired before the GLB finished loading; wait for shot-001+     |

The patched sources live in our GitHub forks —
[fluid-notion-labs/bevy-r600](https://github.com/fluid-notion-labs/bevy-r600)
(branch `r600-0.19.1`) and
[fluid-notion-labs/wgpu-r600](https://github.com/fluid-notion-labs/wgpu-r600)
(branch `r600-29.0.4`, for the naga patch). They are wired via
`[patch.crates-io]` **on the machine-local branch `macpro-5-1/r600`
only** (not pushed; main stays on crates.io bevy 0.19), revisions
pinned in `Cargo.lock`. Local checkouts for iterating on the patches
live under `vendor/` (untracked), alongside an upstream bevy reference
clone. Keep the branch in sync with main with `git merge main`. Two
notes: the branch has its own commits, so merges never fast-forward
(and silently drop the patch block — that happened once); and
`Cargo.lock` conflicts every time (main's lock = registry bevy, the
branch's = fork bevy) — resolve with `git checkout --ours Cargo.lock`,
then `cargo update -p <crate>` for anything main newly bumped.

## Style

The egui theme mirrors the web viewer's CSS (`viewer/src/App.svelte`)
so both clients read as one product: panel `#181b20`, header/cards
`#1f2328` with 1px `#333` strokes, blue-gray buttons `#2a3a4a`/border
`#4a6a8a`/text `#e0f0ff` with 4px corners, inputs `#111316`, body text
`#eee`, muted `#888`/`#aaa`, amber `#ffd94f` accents/selection. Defined
in `ui.rs` (`apply_style` + constants); the section summaries use the
web viewer's 12px-uppercase style.

## Roadmap

- **M-B1** — scene mirror: entity hierarchy from the GLB, extras →
  components.
- **M-B2** — interaction: raycast pick, live sync via SSE against
  scene-api.
- **M-B3** — screenshots POSTed to `/api/photos` so the agent can read
  them via `get_viewer_photo`.
