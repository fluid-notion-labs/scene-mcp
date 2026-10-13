# bevy-viewer — run guide

Native desktop viewer for scenes (`crates/bevy-viewer` — see
`crates/bevy-viewer` in the workspace; design notes in
`docs/architecture.md`, feature #36 in `features.md`).

Status: **M-B0** — window, orbit camera, lights, ground plane, GLB
load, screenshots. The GLB file is the only input; there is no server
communication yet (M-B1+ adds scene sync).

## Run

```sh
env -u LIBGL_ALWAYS_SOFTWARE cargo run -p bevy-viewer -- work/boneyard.glb
```

- The path argument is a GLB, relative to the workspace root (the
  directory `cargo run` runs from). Default: `fixtures/sample.glb`.
- `env -u LIBGL_ALWAYS_SOFTWARE` is required on this machine (see
  "Environment" below). Since the `.bashrc` change (2026-10-13) the
  variable is no longer exported globally — it is scoped to the `zed`
  alias — so a plain `cargo run -p bevy-viewer` now works in new
  terminals.
- First build takes a while; use `CARGO_INCREMENTAL=0` if disk is
  tight (the target dir grows past 12 GB otherwise).

## Controls

| Input          | Action                                        |
| -------------- | --------------------------------------------- |
| right-drag     | orbit around the origin                       |
| mouse wheel    | zoom (0.3–100 m)                              |
| F12            | screenshot to `work/screenshots/shot-NNN.png` |

Screenshots are numbered sequentially per run (F12 counter starts at
001; `shot-000` is reserved for auto shots).

## Auto screenshots

The app takes a screenshot every ~3 seconds (up to 4 per run,
`shot-000`…`shot-003`) and writes them to `work/screenshots/`. This
exists so the coding agent can see what it built without anyone
pressing keys: the first auto shot lands after the scene has loaded
and rendered.

## Environment (this machine)

The target machine is a Mac Pro 5,1 with an AMD Radeon HD 5770
(`r600`/Juniper, pre-GCN). It has **no Vulkan** (no r600 Vulkan driver;
llvmpipe's Vulkan dies at `vkCreateDevice`), so the viewer:

- defaults to `WGPU_BACKEND=gl` (GL 4.6 core via Mesa/EGL — works),
- needs `LIBGL_ALWAYS_SOFTWARE` **unset** — that variable forces
  llvmpipe software GL, and the adapter then reports a CPU device.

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
(branch `r600-29.0.4`, for the naga patch) — wired via
`[patch.crates-io]` in the workspace `Cargo.toml`, revisions pinned in
`Cargo.lock`. Local checkouts for iterating on the patches live under
`vendor/` (untracked), alongside an upstream bevy reference clone.

## Roadmap

- **M-B1** — scene mirror: entity hierarchy from the GLB, extras →
  components.
- **M-B2** — interaction: raycast pick, live sync via SSE against
  scene-api.
- **M-B3** — screenshots POSTed to `/api/photos` so the agent can read
  them via `get_viewer_photo`.
