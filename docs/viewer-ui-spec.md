# Viewer UI spec — scene-mcp

Source of truth: `viewer/index.html` + `viewer/main.js` (v0.12-features).
**Retired 2026-10-18:** the old no-build `viewer/` is deleted; the Svelte
SPA (`viewer2/`, renamed to `viewer/` 2026-10-25) is
the UI of record. This spec remains as the functional description the Bevy
port targets — the behaviors described here (photos, scan, annotations,
photo-cam frusta) are the ones the viewer still needs to grow.
Purpose: functional spec for porting the UI to Bevy. Hierarchy is indented;
each node carries `key: value` attributes. Metres, Y-up throughout.

```
App
  theme: dark; bg #1a1d21, panels rgba(20,23,26,.95), border #333,
    text #ccc/#888, accent #ffd94f (amber), ok green #46d17a,
    cyan #35d6e0, danger #ff5252/#ff6b6b
  layout: fullscreen 3D viewport; fixed top bar; floating panel;
    overlay cards; no routing, single page
  state: localStorage, keys prefixed viewer_ (all state survives reload)
  backend: scene-api HTTP + SSE on same origin

TopBar                                     (fixed, top-left, horizontal)
  hamburger  button "☰"        → toggle Overview panel
  open-model file picker .glb  → load model into viewport
  sfm          multi file picker image/video → upload as reference media
  hint         static text "drag & drop a .glb anywhere"

Overview                                   (floating panel, 280px, under hamburger; open by default)
  Projects                    (accordion, open by default, header ✎ edit button)
    tree: GET /api/projects → nested dirs; leaves are .glb scenes
    scene-row    click → load that GLB; hover highlight
    dir-row      static; collapse not implemented
    edit-mode    toggle (persisted): shows ✕ on each scene row;
                 click ✕ → POST /api/projects/tombstone {url, disabled:true};
                 tombstoned rows struck-through "†", not clickable, hidden
                 when edit mode off; restore only via agent API
  Settings                    (accordion, closed by default)
    ambient    slider 0..3 step .05        → three ambient light intensity
    directional checkbox                   → toggle directional light
  Scan                        (accordion, closed by default)
    mode       select voxels | walls | layout
    model      text input, path on server (prefilled from last loaded model)
    footprint  text "WxD" metres (e.g. 10x12); blank = raw scale
    voxels params: voxel size m (step defaults to voxel size server-side),
                 animate checkbox (default off; on = boxes reveal over ~3s
                 from a queue drained at a fixed rate, off = appear at once)
    walls params: pause ms
    layout params: algorithm (planslice), roof height m, min wall length m,
                 cache note ("no cached voxels yet — Run scans them first")
    actions    ▶ Run | ■ Stop | Clear boxes; status line (idle/progress/
                 revealing N/M/done)
    behaviour  POST /api/scan (409 if busy); poll GET /api/scan 1s;
                 DELETE /api/scan = cancel (also stops the reveal);
                 results arrive as annotations
  Scene                       (accordion, open by default)
    outliner   tree of loaded GLB nodes; click row → select + highlight box
  Photos                      (accordion, open by default, count badge)
    grid of uploaded reference photos; delete per photo;
    camera pose shown as frustum + image plane in 3D when set
  Videos                      (accordion, closed, count badge)
  Debug                       (accordion, closed, count badge)
    photos named debug-* (detection overlays); same viewer as Photos

Viewport                                   (fullscreen canvas)
  camera      perspective; orbit controls: LMB orbit, RMB pan, wheel zoom,
              damping on; frame model on load (fit bbox, target = center)
  click       raycast → nearest node; select + info card; empty click deselects
  drag-drop   .glb → load model; images/videos → upload as reference media
  overlays
    annotations  translucent wireframe boxes by color, labels; server-driven
                 (batched: one draw call per color); refresh throttled ~3/s
    selection    amber box helper on selected node
    photo cams   frustum + textured quad per posed photo (toggle stored)
    roof plane   translucent orange horizontal plane at roof height
                 (layout mode preview), footprint-sized over model bbox

Overlay cards
  status    top-center text line (viewer version, hints, errors)
  info      follows selection: node name, scene_id, part_id, label,
            notes, feature list; hidden on deselect
  toast     bottom-center transient messages (~2.6s), for upload results

Data flow
  live      SSE /api/events: "changed" → refetch scene GLB;
            "photos"/"videos" rev → refresh listings; "annotations" rev →
            refresh annotation boxes; auto-reconnect on drop
  load      GET model URL → GLTF parse → normalize to metres (scale hint
            from server) → frame camera → restore roof plane → cache path
  restore   on startup: last viewed model URL (localStorage) reloaded,
            falling back to live scene
```

## localStorage keys

| key | value |
|---|---|
| viewer_overview_open | "1"/"0", default open |
| viewer_projects_open / viewer_settings_open / viewer_scan_open / viewer_tree_open / viewer_photos_open / viewer_videos_open / viewer_debug_open | "1"/"0" per accordion |
| viewer_edit_mode | "1"/"0" |
| viewer_ambient, viewer_directional | settings |
| viewer_photo_cams | "1"/"0" |
| viewer_last_model | {url, label} |
| log level | "debug"/"info" |

## Bevy port notes

- Panel + accordion structure maps to egui windows/collapsing headers;
  the 280px floating panel is one egui side panel.
- Orbit controls: `bevy_pancam` or custom orbit; keep damping feel.
- Annotations: one mesh per color group (same batching rule), drawn as
  line-list over the model; boxes live in a `Res<Vec<Annotation>>`
  resource updated from the API client.
- SSE/HTTP: use `bevy_http_client` or reqwest in a background task with
  channels into Bevy systems; SSE via eventsource crate.
- GLB loading is native (`bevy_scene`/`bevy_gltf`); node extras (scene_id,
  part) come through as components to replicate the info card.
- Raycast picking: `bevy_picking` or manual ray-vs-mesh for select + info.
