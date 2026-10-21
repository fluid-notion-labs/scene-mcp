# scene-mcp — architecture

Design plan and rationale live in the research doc at
`research/scene-mcp/README.md` (repo-external: `research/scene-mcp/README.md`
in the parent explorations repo, which symlinks this nursery directory).
This document describes what is actually built. A design review with known
issues is at `research/2026-10-09-review.md`.

## Overview

An MCP server that lets an AI client author a 3D scene through typed tools —
no arbitrary code execution. The scene is stored as a single-file GLB; glTF
is the single source of truth, so there is no separate scene format to keep
in sync. Units are metres, Y-up (glTF convention).

```
┌────────────┐  stdio (rmcp)   ┌──────────────┐  ops on   ┌─────────────┐
│ MCP client │ ◄──────────────►│  scene-mcp   │──────────►│ scene-core  │
│ (Claude,…) │                 │  server.rs   │  &Scene   │ arena tree  │
└────────────┘                 └──────┬───────┘           └─────────────┘
                                      │ export/import           ▲
                                      ▼                         │ (Scene, MeshData)
                               ┌──────────────┐                 │
                               │  scene-gltf  │─────────────────┘
                               │ GLB in/out   │
                               └──────────────┘
                                      ▲ import/export (bytes)
┌──────────┐  HTTP (JSON/GLB)  ┌──────┴───────┐
│  viewer  │ ◄────────────────►│  scene-api   │  same ops on &Scene
│ (three.js│  + later Bevy     │  (axum)      │
│  browser)│      client       └──────────────┘
└──────────┘
```

Layering rule: `scene-core` has no I/O and no MCP types; it compiles for
`wasm32-unknown-unknown` so a later Cloudflare Workers deployment can reuse
the model crate (`rmcp` itself is not expected to run in Workers — the
Worker would own transport). `scene-gltf` owns all glTF knowledge;
`scene-mcp` owns the MCP transport and tool surface; `scene-api` owns the
HTTP transport for GUI clients. Both transport layers are thin façades over
the same core operations.

## Data model (`scene-core`)

- **`NodeArena`** — slot-based arena of `Node`s; slot 0 is the implicit
  scene root ("Scene"). Removal frees the slot for reuse; ids are unique
  for the lifetime of the arena. `Scene` is just an arena, fully
  `serde`-serialisable.
- **`Node`** — `name`, `parent`/`children`, `Transform` (TRS),
  `mesh: Option<Primitive>` (None for group nodes), `part: Option<PartInfo>`,
  and `scene_id: Option<NodeId>` (stable id restored from a previous
  export; None for brand-new nodes).
- **`Primitive`** — `Box { size }`, `Cylinder { radius, height, segments }`
  (default 32), `Plane { width, depth }`,
  `CorrugatedSheet { width, length, thickness }` (Custom Orb profile: sine
  wave across the width, ribs along the length, thickness = peak-to-peak
  profile depth, 76.2 mm pitch), `Wedge { size }` (right-triangle prism:
  cross-section in XZ — right angle at (-sx/2, -sz/2), legs +X/+Z,
  hypotenuse to (-sx/2, +sz/2) — extruded along Y; bounding-box centred),
  or `Imported { mesh }` for
  foreign geometry, which is preserved verbatim but not editable in v0.
  Dimensions are baked into vertices by `Primitive::mesh()`; `set_transform`
  and `add_primitive` **reject** non-identity scale on parametric nodes
  (`SceneError::ScaleOnParametric`) — resize via the primitive's dimensions
  instead. Scale is allowed on group and imported nodes.
- **`PartInfo`** — `part_id` (stable identity), optional `category`, `sku`,
  `supplier`, `nominal_dimensions` (l/w/h in metres, as-sold size), `unit`
  ("each", "lm", "m2", "sheet"), `quantity` (per-node count for the BOM),
  optional `material` (`Material`: family enum `kind` — timber, steel,
  metal-sheet, fibre-cement, plasterboard, wood-panel, insulation,
  membrane, concrete, masonry, aac, plastic, glass, other — plus as-sold
  `spec` string and optional `treatment`; see `docs/materials.md`),
  optional `label` (short display text the viewer renders on the part
  itself — diagram node labels, signage; distinct from the tree `name`
  and hover-only `notes`), `notes`, `features` (semantic plane regions,
  below).
- **Transforms** — `glam`-backed TRS: translation `[x,y,z]`, rotation
  quaternion `[x,y,z,w]`, scale.
- **`SpatialFeature`** (`crates/scene-core/src/feature.rs`) — a rectangle
  in the part's local space (metres, Y-up) with a semantic role:
  `fix` (fasteners go here), `attach` (another part fastens/bonds here),
  `bear` (load-transfer surface), `support` (edge/void needs backing),
  `seal` (junction to seal/tape), `align` (setting-out reference),
  `service` (keep-clear zone). Fields: `id` (stable within the part,
  e.g. "fix.head"), `role`, `origin` (plane centre), `normal` (unit facing),
  `u` (unit width axis — orthogonalised against normal on construction),
  `size` [width, height] along u/v, optional `note` and `spacing_mm`.
  The height axis is always derived (`v = normal × u`), so a stored triple
  can never skew. Features are metadata only — never solid geometry; the
  viewer renders them as translucent role-coloured plane overlays
  (📋 Features toggle) and later `validate_scene` (#7) will check them.
  Rides `extras.part` like all part metadata; vocabulary and the framing
  working set live in `docs/materials.md` §1–2.

### Id scheme

Arena ids are handles into the current scene. On export each node gets a
**stable id** written to glTF `extras.scene_id`: the node's restored
`scene_id` if it has one, else the current arena id. On import that value
populates `Node.scene_id`, so identity survives export→import round trips
even though glTF node indices are not stable.

Caveats (deliberate trade-offs, see the review):

- `remove_subtree` recycles arena slots, so a stale id held by a client can
  silently name a different node after a delete+insert. Safe today only
  because ids are consumed immediately; revisit before clients cache ids
  across turns.
- Nothing looks nodes up *by* `scene_id` yet, and merging an imported GLB
  into an existing scene can produce `scene_id` collisions — latent, not
  active.

### Operations

`Scene` exposes checked operations: `add_group`, `add_primitive` (also
rejects scale on parametric primitives, rolling the node back), `rename`,
`set_transform` (rejects scale on parametric nodes), `set_part_info`,
`reparent` (cycle-checked — the target may
not be inside the moved subtree, covering self-reparent), `remove_subtree`,
`get_tree` (recursive `TreeNode` summaries; each carries a `transform`
(TRS, metres, Y-up) when non-identity — omitted otherwise so default
trees stay compact), and `bill_of_materials`
(aggregates `PartInfo` over a subtree by `part_id`, summing quantities,
deterministic sort; `BomEntry.material` surfaces the rendered material
(e.g. "timber MGP10 (H2F)") when the nodes carrying that part_id that have
a material agree on it). Parent validation, cycle checks, and BOM
aggregation all live in core; the MCP layer is a thin façade.

## GLB serialization (`scene-gltf`)

**Export** (`export_glb`): builds a `gltf-json::Root` plus one binary
buffer. Each node becomes a glTF node with TRS; meshed nodes reference
accessors into the binary chunk (POSITION/NORMAL/INDEX/TEXCOORD_0,
4-byte-aligned buffer views, min/max computed for POSITION). Then
hand-rolled GLB chunk writing: `glTF` magic, JSON chunk (`0x4E4F534A`),
BIN chunk (`0x004E4942`).

UVs (`MeshData.tex_coords`, 2 floats per vertex) are written as a
TEXCOORD_0 accessor only when the full vertex set has them. Imported
nodes with an attached texture (`TextureData` — encoded image bytes +
mime, kept on `Primitive::Imported`) get their image embedded as a
buffer-view image with a shared repeat/linear sampler and a white
base-color material bound to it; identical texture payloads are
deduplicated into one image. Nodes without a texture fall back to the
part-material base color below.

Node `extras` carry:

| key         | content                                                    |
|-------------|------------------------------------------------------------|
| `scene_id`  | stable node id (restored id, else current arena id)        |
| `part`      | full `PartInfo` (serde JSON)                               |
| `primitive` | parametric dimensions, e.g. `{kind:"box",size:[...]}` or `{kind:"extrude",profile:{outline,holes,height}}` |

Primitive kinds: `box`, `cylinder`, `plane`, `corrugated-sheet`, `wedge`,
and `extrude` — a sketch of line + arc segments (DXF-style bulge vertices
`[x, z, bulge]`, bulge = tan(θ/4), stored at the vertex the arc leaves, 0 =
straight) in the XZ plan view, extruded along Y and centred, with optional
hole contours subtracted. DXF bulge direction: positive = counter-clockwise
arc = bulges RIGHT of travel (outward on a CCW contour). Meshed via csgrs:
contours are converted (Y mirrored — which negates each bulge — then the
path reversed, which negates again but SHIFTS every bulge onto the
preceding vertex so each arc stays between its own endpoints), built as 2D
regions, holes subtracted with a 2D boolean, then a single
`curve::try_extrude` (the fast path validated in the CSG spike). The
profile round-trips through extras and stays editable. Used for the pool
table bed: corner-pocket mouths and the centre panel ends dip in R100
arcs (130 mm chord, ~24 mm deep) (replacing the 45° chamfer wedges).

Every primitive also gets an explicit PBR material (`metallicFactor 0.0`,
`roughnessFactor 0.9`): base color from the part's material family
(`MaterialKind::base_color`, neutral gray without one). This is not
optional — the glTF default for a material-less primitive is
`metallicFactor 1.0`, which renders black under ambient-only light.

**Import** (`import_glb`): parses with the read-oriented `gltf` crate
(GLB with embedded blob only — external-buffer `.gltf` is rejected in v0).
Own exports round trip fully: names, hierarchy, part metadata, `scene_id`,
parametric dimensions, UVs and attached textures are all restored.
Foreign GLBs (e.g. Blender exports) import as `Primitive::Imported`
opaque meshes hanging off the new scene root — visible and BOM-inert,
but not editable. TEXCOORD_0 survives only when every primitive of a
mesh has it (merged partial UV sets would map arbitrary vertices to
garbage coordinates); the texture comes from the first primitive's
base-color image, embedded buffer-view images only (external URI images
are skipped, same policy as external buffers).

## MCP surface (`scene-mcp`)

`rmcp` 3.5 stdio server. One tool per core operation (schemas generated
from serde+`schemars` param types), plus the tree as a resource:

- **Scene lifecycle** — `scene_new(path)`, `scene_save()`, `scene_open(path)`
- **Inspection** — `list_objects(filter?)`, `get_tree()`, `get_node(id)`,
  `sweep_bbox(path, slabs?, footprint?, axis?, threshold?)` (slab-wise
  bbox profile of a GLB mesh with step detection; `scene-core::sweep`,
  shared with the `scene-gen sweep` CLI),
  `scan_walls(path, footprint?, step?, hstep?, hlo?, hhi?, margin?)`
  (bbox-interior wall-plane search: probe cells inward from each side
  face, first-hit per cell, dominant distance clusters = wall planes;
  `scene-core::scan`, shared with the `scene-gen walls` CLI),
  `fit_wall_grid(path, footprint?, target_step?, visualize?)`
  (wall-anchored grid: dominant plane per side, per-side wall thickness
  via inward axis-ray crossings, voxel edge = thickness/k, origin
  shifted so outer planes sit on voxel boundaries; `scene-core::wallgrid`;
  anchoring uses the body bbox (0.5%-trimmed vertices, `sweep::body_bbox`)
  rather than the raw AABB — generative meshes carry a base skirt that
  would skew faces — and a dominant plane farther than 0.5 m from the
  body face is rejected in favour of the face itself (marked `fallback`,
  excluded from the thickness median when clean sides exist);
  the fit is stored in session state for `voxel_scan align`),
  `voxel_scan(path, footprint?, voxel?, step?, animate?, align?, debug?)`
  (exhaustive occupancy sweep, exact triangle-voxel clipping, rayon
  parallel columns, CSR bucket index; `align: true` uses the stored fit
  as grid anchor and adds an interior-air flood fill; a voxel counts as
  solid only for overlaps with thickness on all three axes — a face
  exactly on a voxel plane is solid only when its outward normal points
  away from the voxel center, which keeps anchored wall reads at exactly
  k voxels; `scene-core::voxels`, with `parity_fill` (pair surface runs
  per column and fill the material body between them) and
  `interior_fill` (exterior flood fill marks enclosed air)),
  `label_walls(path, footprint?, visualize?)` (classifies wall voxels as
  outer sheet / core / inner sheet per facade on the anchored grid:
  endpoints from geometry — outer plane and plane ± per-side measured
  thickness, phase-resolved against grid boundaries — checked against
  parity-filled solid; missing endpoints = mismatches (openings, slab
  overlaps); green/amber/blue/grey visualization;
  `scene-core::wallgrid::label_walls`)
  and the `scene://tree` resource
- **Authoring** — `create_group(name, parent?)`,
  `add_primitive(kind, dimensions?, name, parent?, position?, profile?)` (extrude takes `profile: {outline, holes, height}`),
  `set_transform(id, translation?/rotation?/scale?)`, `rename(id, name)`,
  `reparent(id, parent?)` (refuses cycles), `delete(id)`
- **Parts** — `set_part_info(id, fields, material {kind, spec, treatment?}?)`
  (preserves existing features), `bill_of_materials(root?)` (includes
  material per entry), `set_part_features(id, features)` (full replace,
  validated), `get_part_features(id)` (text table + JSON)
- **Serialization** — `export_glb(path?)`, `import_glb(path, parent?)`
- **Geo** — `get_terrain(lat, lon, zoom?, samples?, parent?)` and
  `get_terrain_area(lat, lon, span_m, zoom?, samples?, parent?)`
  (multi-tile square, stitched mosaic; see `scene-geo` below)

`scene_new`/`scene_open` accept arbitrary filesystem paths — fine for local
stdio use, flagged for the M5 Cloudflare/auth milestone.

**Live push.** When `SCENE_API_URL` is set (e.g.
`http://127.0.0.1:8787/api/scene`), every mutating tool handler calls
`push::scene()` after its core operation succeeds: the whole serialised
`Scene` is PUT to the API server as JSON, so GUI clients track MCP-driven
changes. Implemented std-only (hand-rolled HTTP/1.1 PUT, no client crate);
fire-and-forget — push failures are logged to stderr and never fail the
tool call. Read-only tools and the resource do not push.

**Viewer log relay.** The reverse direction: a background thread
(`logs.rs`, started once in `SceneServer::new`) polls `GET /api/log` on
scene-api every second (std-only HTTP GET) into a 500-entry ring buffer,
and the `get_viewer_logs` tool renders it. The base URL comes from
`SCENE_API_BASE`, or is derived from `SCENE_API_URL` by stripping the
`/api/scene` suffix. Without either variable the poller never starts.

**Server log relay.** scene-api's own tracing events are mirrored into
the same log buffer by the `ApiLogLayer` (a tracing Layer installed in
`main.rs`'s registry): entries are prefixed `[api]` and show up in
`get_viewer_logs` next to the viewer entries — photo uploads, scene
replacements, SSE connects. Only events the RUST_LOG filter admits reach
the layer. `GET /api/log` also returns `next_id`; the poller re-syncs
from zero when the server's id sequence is behind its cursor (a
scene-api restart resets ids to 1).

**Reference photos.** Same relay, on demand rather than polled: the
viewer uploads photos (`POST /api/photos`), and the `get_viewer_photos`
(list) and `get_viewer_photo {id}` (raw bytes → base64 image content)
tools fetch from `GET /api/photos` / `GET /api/photos/{id}` at call time,
so the agent sees the user's reference images directly (MCP image
content). The agent can also set an estimated camera pose per photo
(`set_photo_camera` / `clear_photo_camera` → `PUT`/`DELETE
/api/photos/{id}/camera`); the viewer renders posed photos as camera
frusta with the photo as a textured plane at the frame, toggleable via
the 📐 Cameras button. Shared std-only HTTP helpers live in `http.rs`
(`api_base`, GET/PUT/POST/DELETE bytes); `push.rs` (PUT), `logs.rs`
(poll) and `photos.rs` (on demand) all sit on top. On the viewer side
the API base resolves as:
API-base field if non-empty, else the origin the page was served from —
so any device on the LAN just opens `http://<host>:8787/viewer/` and
everything works unconfigured. All responses carry `Cache-Control:
no-cache` so stale viewer JS doesn't haunt anyone.

Tool handlers hold the `Scene` behind a `Mutex`; tools return both compact
text (name#id, indented tree — greppable and cheap in LLM context) and JSON.

## HTTP API (`scene-api`)

Local axum server (default `127.0.0.1:8787`, `SCENE_API_ADDR` overrides) for
gui clients — the three.js viewer now, a Bevy desktop client later. The
scene lives in `Arc<RwLock<Scene>>`, seeded with the sample workbench
(`sample::workbench()`) unless `SCENE_API_EMPTY=1`. Handlers are one-liners
over core operations so the surface can move to a Cloudflare Worker
unchanged.

- `GET /health` — liveness.
- `POST /api/save-glb?name=X&tris=N` — persist a GLB body to
  `work/decimated/X.glb` (name sanitized, `.glb` appended, 256 MB cap).
  Backs the viewer's downrez save button: decimation runs client-side
  (meshopt WASM in the browser), the API only stores the result and
  echoes the triangle count.
- `GET /api/tree` — `get_tree(None, None)` as JSON.
- `GET /api/bom` — `bill_of_materials(None)` as JSON.
- `GET /api/scene.glb` — current scene exported in memory
  (`export_glb_bytes`), `model/gltf-binary`.
- `PUT|POST /api/scene` — replace the scene. Body sniffed, not trusted:
  `{` ⇒ serialised `Scene` JSON, anything else ⇒ GLB via
  `import_glb_bytes`. Returns 204; bumps a version counter.
- `POST /api/transform` — apply a transform edit to a **project file**
  on disk (`{url, scene_id, transform}`; `url` limited to `/work/` and
  `/fixtures/`). Loads the GLB, `set_transform`s the node whose extras
  `scene_id` matches (404 if absent, 400 on parse/scale-guard errors),
  re-exports atomically (tmp + rename), bumps the version counter so
  SSE `changed` fans out. Serialized by the global `PROJECT_WRITE`
  mutex. Used by the bevy-viewer transform panel and viewer2's modal
  P/R/S editing.
- `GET|PUT /api/boundaries?url=…` — block/property boundaries stored
  in the **project file's glTF scene-level extras** (`scenes[0].extras
  .boundaries = [{id, label, points: [[x,z], …]}]`; points are ground-
  plane coordinates — the y is terrain-dependent and resolved at render
  time). `Scene` carries a typed `boundaries: Vec<Boundary>`;
  `scene-gltf` writes it on export (absent when empty) and reads it on
  import, so boundaries survive file copies and round trips. GET
  returns the list; PUT replaces it through the same serialized path
  as transform edits (`PROJECT_WRITE` mutex, tmp + rename, SSE version
  bump). viewer2 draws/edit them: ✏️ draw mode drops corners via
  terrain raycast (Enter/click-first-point closes, Esc cancels),
  corners are draggable in place, lines re-project onto the surface
  after every load; per-file list surfaced in the Boundaries panel
  with rename/delete.
- `POST /api/fence` — extrude selected boundary segments into fence
  geometry (`{url, boundary_id, segments, profile, step?, material?,
  spec?}`; `profile` is a closed 2D polygon, u = right of travel, v =
  up). For each segment the path is sampled (default 0.5 m) with each
  sample's height from a vertical raycast against the **terrain mesh
  only** (terrain node found by `part_id` starting "terrain", else
  largest imported mesh), so the fence follows the landscape;
  `scene_core::fence::sweep_mesh` sweeps the polygon along the path
  (rings, side quads, fan caps, flat normals, metre UVs). Creates a
  group per extrude with one imported-mesh node per segment (origin at
  the segment midpoint), part `fence-section` (category fencing, unit
  lm, quantity = segment length, `MaterialKind` drives render color
  and BOM). Standard project write path + SSE bump. viewer2: click a
  segment to select (yellow; unselected grey), ✏️ panel offers H/T
  inputs and extrudes every boundary's selection.
- `GET /api/events` — server-sent events; one `changed` message per scene
  replacement (`data: <version>`, initial value on connect). Clients
  re-fetch `/api/scene.glb` on each event.
- `POST /api/log` — accept viewer log entries (`{entries: [{ts_ms, level,
  message}]}`); server assigns monotonic ids into a 1000-entry ring
  buffer.
- `GET /api/log?after=N` — buffered entries with id > N (viewer entries
  plus scene-api's own `[api]` events), and `next_id` for restart
  detection; the poll cursor scene-mcp uses.
- `POST /api/photos` — upload a reference photo (`{name, data_url}`);
  in-memory store, capped 12 photos / 8 MiB each, ids from 1, oldest
  dropped first.
- `GET /api/photos` — photo metadata (id, name, mime, bytes, ts, camera).
- `GET /api/photos/{id}` — raw image bytes with stored mime; the viewer's
  popup thumbnails and `get_viewer_photo` both use it.
- `DELETE /api/photos/{id}` — remove one photo.
- `PUT /api/photos/{id}/camera` — set the agent's estimated camera pose
  for a photo (`{position, target, fov?}`; metres, look-at target, vertical
  fov degrees defaulting to 50). `DELETE` on the same path clears it.
  Photo uploads/deletes/camera changes bump a `photo_rev` watch, which the
  events stream relays as a `photos` SSE event.
- `POST /api/scan` — start a background scan over a GLB (`{path,
  footprint?, voxel?, mode, debug?}`); modes `voxels`, `walls`, `layout`,
  `fit`, `sheets` (fit/sheets = wall-grid fitting and sheet labeling over
  `scene-core::wallgrid`). One scan at a time (409 otherwise). Progress is
  published as annotations live; `GET /api/scan` reports `{mode, progress,
  running, voxels}` — on completion `progress` is rewritten to
  `"done: <report>"`. `DELETE /api/scan` cancels.
- `GET|PUT|DELETE /api/annotations` — the transient overlay channel:
  scan progress and seed markers are wireframe boxes here (not in the
  scene), replaced by each new scan; changes bump an `annotation_rev`
  watch relayed as an `annotations` SSE event.
- `GET /api/scans` — scan history: the last 200 completed scans with
  id/timestamp/mode/report, `GET /api/scans/{id}` full record including
  the annotations snapshot, `POST /api/scans/{id}/show` re-activates a
  past scan's annotations as the live overlay, `DELETE /api/scans/{id}`
  and `DELETE /api/scans` remove records. Records persist in
  `work/.scans.json` across restarts.
- `GET /api/entities` — the entity tree: `project → model → scan` nodes
  (dirs/models walked from `fixtures/` and `work/`, scans nested under
  the model their `path` names). Each node carries two three-state
  visibility channels (`self` / `sub`), described under /api/visibility
  below, with server-computed effective values.
- `POST /api/visibility` — set one visibility override:
  `{key, channel, vis}` where key is `"/work/..."` for files/dirs or
  `"scan:<id>"` for scans, channel is `self` (the entity's own
  rendering, non-cascading) or `sub` (cascading to descendants), and
  `vis` is `on`/`off` (explicit override) or anything else (reset to
  inherit). Stored sparsely in `work/.visibility.json` as
  `"<channel>:<key>"`; absent = inherit = follow the parent's subtree
  channel (root defaults on; a node's own visibility falls back to its
  own subtree setting, so a cascade-off hides the node too). This is
  the nested-keymap/CSS-cascade merge model: explicit leaf values win,
  everything else inherits.
- `GET|POST|DELETE /api/seeds` (+ `DELETE /api/seeds/{id}`) — wall seeds:
  `{point, normal}` in raw GLB coordinates, collected by clicking in the
  viewer; the walls mode uses them to pick/snap the plane per side
  instead of trusting the densest cluster. Seeds render as cyan markers
  through the annotations channel and survive scan replacements.
- Static: `/viewer2/` serves the Svelte 5 SPA (`viewer2/dist`, built with
  `npm run build` in `viewer2/`); `/` redirects there. The browser viewer
  (desktop + phone): live scene, entity tree, SSE sync, 📷 capture (file
  input `capture=environment` — no secure context needed) → `/api/photos`,
  photo strip with delete, console/error relay to `/api/log`
  (`get_viewer_logs` sees viewer2), and a PWA manifest + icons for
  Add-to-Home-Screen over plain http LAN. The old no-build `viewer/` was
  retired 2026-10-18 — recoverable in git history if a behavioral
  reference is needed.
  Modal transform editing (feature #56, `lib/transformModal.js`):
  with a part selected, `G` (Blender's grab; `P` as an alias) /`R`/`S`
  start a Blender-style modal
  transform, `X`/`Y`/`Z` constrain to a world axis, the mouse drives a
  live preview on the node (HUD line shows mode/axis/delta),
  left-click/Enter confirms (→ `POST /api/transform`), Esc/right-click
  cancels. All math in world space converted to the node's parent
  frame; orbit is suspended during the modal. SSE `changed` reloads
  project-file models too (not just `/api/scene.glb`), and selection
  is re-resolved by `scene_id` after the reload. The ground grid is
  toggled from the Settings panel (persisted like the other
  checkboxes). The camera pose persists in localStorage
  (`viewer2.camera`, saved on orbit end + settled-pose polling +
  `beforeunload`): startup restores it and skips auto-framing until
  the user interacts; same-URL SSE reloads keep the camera, only a
  model *change* re-frames.
- Static: `/fixtures/` served from the repo directory (relative paths with
  a source-tree fallback, so `cargo run` works from anywhere); scene-api
  normally serves the viewer itself (same origin, no CORS needed), and any
  other static server over the repo root also works.

CORS headers (`*`) on all responses so a viewer served from a different
origin/port still works. No auth — same caveat as the MCP filesystem
tools, resolved at M5.

## Viewer (`viewer/`)

Static three.js 0.170 page, ES module importmap from CDN, no build step or
bundler, normally served by scene-api at `/viewer/`. Loads a GLB three
ways: file picker/drag-drop, the sample fixture (`fixtures/sample.glb`,
regenerated with `cargo run -p scene-api --example write_fixture`), or
live from scene-api: "Live" fetches `/api/scene.glb` and subscribes to
`/api/events` (SSE), refetching the GLB on every scene change — so
MCP-driven authoring appears in the browser as it happens.
OrbitControls, hemisphere+directional light, grid, auto-framing camera on
load. A ☰ settings panel (top-left) controls ambient-light intensity and
the directional-light toggle, persisted in localStorage. Part labels
(`extras.part.label`) render as canvas-texture decals on the part's
largest face, with camera-facing sprites for thin parts. Clicking a mesh
walks up the node chain and shows the first
`userData` carrying glTF extras — node name, `scene_id`, `part` (part_id +
notes). Console logging follows a level ladder (`?log=` / `localStorage`,
default `info`); every entry that passes the filter is also batched-POSTed
to `/api/log` every 500ms so agents can read the browser console through
scene-mcp's `get_viewer_logs`. The 📷 Picture button uploads a reference
photo to `/api/photos` (as a data URL); the Pictures button toggles a
popup listing uploaded photos (thumbnails from `/api/photos/{id}`, click
opens full size) — these are the images the agent reads via
`get_viewer_photo`. It is read-only and deliberately dumb: no
scene-core logic in the browser; GLB is the only contract. A Bevy client
is expected to replace it for serious interaction, hitting the same
scene-api endpoints.

The agent can also set an estimated camera pose per photo
(`set_photo_camera` / `clear_photo_camera` MCP tools → `PUT`/`DELETE
/api/photos/{id}/camera`); the viewer renders posed photos as camera
frusta (fov + image aspect from the real image) with the photo as a
textured plane at the frame, toggled by the 📐 Cameras button (state in
`localStorage`). The frustum geometry lives in `viewer/main.js`
(`buildPhotoCam`, `addFrustumGeometry`); the pose is stored in
scene-api's photo store.

The 🎬 Video button uploads a timelapse/walk-around video — raw bytes in
the body, filename in the `?name=` query — to the video store below.
A separate 📷 camera-capture button opens the device camera (mobile) and
uploads the shot through the same photo store.

The Scan panel runs scans against the loaded model and shows progress;
the 🧱 Wallgrid button chains fit → sheets (polling `GET /api/scan` until
`progress` starts with `done:`) in one click. A 🗂 Scans accordion lists
the scan history (Show re-activates a record's annotations, Delete
removes it); clicking the model collects a wall seed (point + face
normal via the normal matrix) shown in the info panel with a 🧩 Wall seed
submit button; seeds and scan state persist in `localStorage`.

Spatial features (`extras.part.features`) render as translucent
role-coloured plane overlays with edge outlines, built in the node's local
space from origin/normal/u/size (v derived), toggled by the 📋 Features
button (state in `localStorage`); role colors: fix red, attach blue,
bear purple, support green, seal cyan, align yellow, service gray. The
click info panel lists a part's features as `id (role)`.

### Video store

Timelapse videos uploaded from the viewer, the input for the
scene-frames → SfM pipeline. In-memory, capped at 3 videos / 512 MiB
each, oldest dropped first.

- `POST /api/videos?name=foo.mp4` — raw body upload; ffprobe (subprocess)
  validates the file and captures metadata (duration, width×height, fps,
  frame count when reported). Rejected with 400 if ffprobe can't read it.
- `GET /api/videos` — metadata list (id, name, mime, bytes, ts, meta).
- `GET /api/videos/{id}` — raw video bytes with stored mime.
- `DELETE /api/videos/{id}`, `DELETE /api/videos` — remove one / all.
Uploads and removals bump a `video_rev` watch, relayed as a `videos` SSE
event.

## Frame grabber (`scene-frames`)

Standalone CLI + library over a video file (ffmpeg/ffprobe binaries are
shelled out to, nothing is linked). Purpose: turn one video into a
selected set of sharp, overlapping frames for SfM.

- `VideoFrames::open` probes the container (size, fps, duration, frame
  count, byte size) and keyframes. Keyframes are indexed in
  *presentation-frame space* — `round(pts × fps)` — because ffprobe
  reports packets in decode order, which differs from presentation order
  under B-frames. Assumes CFR (true for phone videos and timelapses).
- `get_frame(i)` serves from an LRU cache (default 64 frames, RGB24).
  On a miss it seeks ffmpeg to the nearest preceding keyframe
  (`-ss` input seek), decodes forward to `i`, and backfills the next
  8 frames — sequential stepping is nearly free, random access pays one
  keyframe-seek.
- Curation: `blur_ranking` (Laplacian variance of the luma plane,
  higher = sharper; motion-blurred frames rank low), `FrameSelection`
  (keep/drop/toggle, seed from a ranking, restrict).
- `export_jpg` writes the selected set as `frame_%06d.jpg` for SfM.
- CLI: `scene-frames info|blur|export <video>` (`--stride`, `--keep`,
  `--indices`, `--quality`, `--out`).
- Tests (`tests/pipeline.rs`) run against a real ffmpeg-generated video
  and are skipped when ffmpeg is not on PATH.

## Bevy desktop viewer (`crates/bevy-viewer`)

Native desktop client for feature #36 (M-B0–B3): window, orbit camera,
lights, ground plane, GLB load via `WorldAssetRoot`, headless offscreen
rendering, and async scene-api client (SSE + HTTP). CLI arg points to a
GLB (default `fixtures/sample.glb`); `--headless` skips the window and
auto-exits after 4 shots.

Controls: right-drag orbit, wheel zoom, **left-click pick** (raycast to
AABB intersection sets `app.selected`), F12 screenshot; auto screenshots
every ~3s land in `work/screenshots/` **and are POSTed to `/api/photos`**
so the agent reads them via `get_viewer_photo`.

**M-B1 scene mirror:** after the GLB loads, the `await_scene` system
recursively walks the spawned entity hierarchy and parses `GltfExtras`
JSON into typed ECS components (`SceneNodeId`, `NodePart`) so the
outliner inspects the scene-core tree.

**M-B2 interaction / live sync:** raycast pick (slab-method AABB test;
the pick selects the **owning scene node** by walking `ChildOf` up to
the entity carrying `SceneNodeId`); SSE listener in `api.rs` already
refreshes the scene on `Changed` events. On SSE reload the selected
`scene_id` is saved and re-applied, so selection survives round-trips.

**Transform editor (feature #55):** the info card shows P/R/S rows for
the selected node — translation XYZ (m), rotation as Euler XYZ degrees
(`to_euler(EulerRot::XYZ)`, Blender-style display in the glTF/local
frame), scale XYZ — via egui DragValues. Edits apply instantly and
queue a debounced write (0.35 s) through `POST /api/transform`; only
models loaded from `/work/` or `/fixtures/` URLs are writable (a local
file path gives a read-only panel). A write error surfaces as a toast.

Viewer-hardening bugs fixed along the way (all pre-existing):
`attach_extras_components` now parses numeric `scene_id` (GLB exports
it as a JSON number); the ureq fetch agent raises the 10 MB default
body limit to 256 MB (models >10 MB silently failed to load);
`/api/annotations` is a bare array (was expected wrapped); the SSE
connection uses a dedicated agent without ureq's 30 s global timeout
(idle streams died and every reconnect replayed the initial `changed`,
causing an endless reload loop); `bevy_image` gets the `jpeg` feature
(GLB textures are usually JPEG — without it the whole asset load
failed and the viewport stayed grey).

**M-B3 screenshot → agent:** `pending.0.push(path)` in the screenshot
systems + `state::poll_uploads` (reads the file once it appears on disk
and re-queues if not ready yet) → `ApiRequest::UploadPhotos`.

The GLB is the only contract: it loads the same files scene-api serves.

### Patch forks (target host: AMD HD 5770 / r600, GL only)

The viewer must run on the user's Mac Pro 5,1: pre-GCN AMD (r600
kernel driver), no Vulkan possible (no r600 Vulkan driver; llvmpipe's
Vulkan dies at `vkCreateDevice`), GL 4.6 core via Mesa/EGL works.
The patched sources live in our GitHub forks, one patch branch per
upstream release. As of 2026-10-14 the fork wiring is **machine-local**:
branch `macpro-5-1/r600` carries the `[patch.crates-io]` block (not
pushed); **main stays on crates.io bevy 0.19** and the r600 runtime
workarounds in the viewer code are opt-in via `SCENE_VIEWER_R600=1`
(set machine-locally through an untracked `.cargo/config.toml`).
Cargo.lock pins the fork revisions on the r600 branch:

- **fluid-notion-labs/bevy-r600** — fork of bevyengine/bevy, branch
  `r600-0.19.1` off the `v0.19.1` tag. The umbrella `bevy` crate (repo
  root) plus `bevy_render` are patched; the umbrella patch pulls the
  whole bevy workspace from the fork. Local checkout for iterating:
  `vendor/bevy-r600` (untracked).
- **fluid-notion-labs/wgpu-r600** — fork of gfx-rs/wgpu, branch
  `r600-29.0.4` off the `v29.0.4` tag. Patches the `naga/` subtree
  (the naga crate is developed inside the wgpu monorepo; the
  gfx-rs/naga repo stopped at v0.14). Local checkout:
  `vendor/wgpu-r600` (untracked).

Gotcha that shaped this layout: patching individual bevy crates from
the fork while siblings come from crates.io does not work — the
fork's internal `path` dependencies create duplicate copies of the
same versions that cargo does not unify, and types don't match.
Patching the umbrella pulls everything from one consistent tree.
Upgrading: rebase the fork branch on the new release tag, apply the
patches (they're one commit each), push, update the branch in
`Cargo.toml`.

The patches themselves:

- **bevy_window + bevy_winit + bevy_render** — `initialize_renderer`
  hardcodes wgpu `InstanceDescriptor { display: None }`; wgpu's GL
  backend needs the display handle at instance creation to pick the
  platform EGL display (Wayland/X11), else it falls back to surfaceless
  EGL where windows can't present (bevy panics: "Fallback system failed
  to choose present mode"). Patch: `bevy_winit` records the event
  loop's display handle in a new `bevy_window::InstanceDisplayHandle`
  resource (typed there so bevy_winit → bevy_window → bevy_render needs
  no new edges); `bevy_render` passes it to `initialize_renderer`.
- **naga (in wgpu-r600)** — r600 supports no `GL_EXT_texture_shadow_lod`
  in shaders, but naga requests it for shadow sampling patterns (e.g.
  `textureLod(samplerCubeArrayShadow, …)`), killing every PBR pipeline.
  Patch: never request the feature in the GLSL backend — desktop GL
  4.3+ covers the constructs naga emits, and naga's `textureGrad`
  workaround covers the rest.
- **bevy_pbr** — one-word WGSL change: point-shadow sampling uses
  `textureSampleCompare` (implicit level, core `texture()` overload)
  instead of `textureSampleCompareLevel`, which naga lowers to the
  extension-only `textureLod(samplerCubeArrayShadow, …)`.

Plus app-level workarounds in `main.rs` (no patches needed):

- r600 allows 0 storage buffers in the VERTEX stage, but wgpu reports
  the stage-independent `GL_MAX_SHADER_STORAGE_BLOCKS`, so bevy binds
  SSBOs in the vertex shader and GL rejects the pipeline. Fix:
  `constrained_limits` with `max_storage_buffers_per_shader_stage: 0`
  (`limits` is ignored under the default `Functionality` priority —
  bevy overwrites it with adapter limits).
- SSAO compute pipelines don't compile on r600
  (`textureGatherOffset` on shadow samplers); a custom
  `RenderErrorHandler` ignores errors from `ssao_*` pipelines instead
  of quitting the app.
- `WGPU_BACKEND=gl` default; `PresentMode::Fifo` (the one mode GL
  always supports). Requires `LIBGL_ALWAYS_SOFTWARE` unset — it's
  exported globally in `~/.bashrc` for Zed and must not be removed.
- Asset paths resolve from the workspace root (computed via
  `CARGO_MANIFEST_DIR`), not the exe dir.

## SfM providers (`scene-sfm`)

Backend-neutral trait over SfM backends (feature #23; survey and
provider roles in `docs/sfm-providers.md`). One backend shipped so far:

- `SfmProvider` trait: `name`, `probe` (runtime availability),
  `reconstruct(&FrameSet, &SfmOptions) -> SfmResult`, `localize`
  (not yet implemented by any backend — COLMAP plans vocab-tree +
  `image_registrator`, hloc is the planned localization backend).
- Types: `FrameSet` (JPG directory scan, from `scene-frames export`),
  `Camera { image, intrinsic, pose }` with camera-to-world `Pose`
  (COLMAP's world-to-camera quaternions are converted on parse),
  `Intrinsic` (raw COLMAP params, 19 camera models), `Point3dRgb`,
  `SfmResult` with `ModelScaleInfo` (arbitrary units; scale anchoring
  is downstream).
- COLMAP model parser (`model::parse_model_dir`): reads
  `cameras.bin`/`images.bin`/`points3D.bin`, auto-detecting pre/post
  rigs-refactor header widths (uint32 vs uint64) by accepting the
  interpretation that consumes the file exactly.
- `colmap::ColmapProvider`: drives the `colmap` CLI (`feature_extractor`
  → `exhaustive_matcher`/`sequential_matcher` → `mapper`) in a temp
  dir, picks the sub-model with the most registered images from
  `sparse/<N>`, parses it. Binary from PATH (`--colmap` to override);
  vendored source is reference only.
- CLI: `scene-sfm probe|reconstruct <frames-dir>|show <model-dir>`
  (`--matcher`, `--max-features`, `--gpu`, `--out` JSON, `--colmap`).
- visloc (primary, in-process), glomap and hloc backends are planned;
  they slot into `default_providers()`'s escalation order
  (visloc → glomap → colmap → hloc).

## Generative massing (`scene-gen`)

Turns a few photos of a real building into a textured massing GLB
(feature #29). Hosted generators only; scale comes from a known
footprint, never from the generator.

- Providers: `GenProvider` trait (`probe`, `massing`);
  `MeshyProvider` (Meshy REST: inline base64 data URIs,
  `/openapi/v1/multi-image-to-3d` for 2–4 images,
  `/openapi/v1/image-to-3d` for one; polls to `SUCCEEDED`, downloads
  `model_urls.glb`) and `TripoProvider` (V3 REST, upload → poll).
  Keys from `--api-key`, env, or `env/.env`.
- CLI: `scene-gen probe|inspect|sweep|walls|massing|single`.
  `massing <front..4 views>` writes the GLB (`--out`), prints raw dims
  and the scale factors that match `--footprint WxD`.
- **Task journal + status** (2026-10-13): every submitted task is
  recorded to `tmp/gen-tasks.json` before polling (backend, id, kind,
  images, timestamp), so a killed CLI never loses a billed task id;
  the poll loop prints status + progress + elapsed on every change.
  `scene-gen status [TASK_ID]` lists the journal (newest first) and
  queries the backend for live status/progress/result URL.
- **Manual stages around it** (not wired in code yet — scratch scripts
  under `tmp/`, gitignored; queued as #45):
  1. *Photo prep*: resize to ~1600 px (`magick`), crop to the subject
     bbox from a moondream detection pass (Workers AI
     `moondream3.1-9B-A2B`; scripts in `tmp/v3/`), GrabCut background
     removal (`tmp/segment_house.py` from the manifold checkout, run
     inside the `scene-iopaint` container; composites on neutral gray).
     Foreground clutter (bikes, cars) is deliberately *not* removed —
     the voxel scan discards it downstream.
  2. *Mesh post*: weld + decimate with the vendored manifold pipeline
     (`vendor/manifold`, prebuilt `sv_stage_weld_vertices
     --tolerance 0.0002` then `sv_stage_decimate --target-faces
     100000`); ~6.4M tris → ~100k, matching building-v2's working
     size. Decimation drops UVs.
  3. *Material*: the decimated GLB has no material, and glTF's default
     (metallic 1.0) renders black under ambient-only light — re-export
     through `scene-gltf` (import into scene-mcp, `export_glb`), which
     writes an explicit PBR default (neutral gray [0.72,0.72,0.72],
     metallic 0) per d640257. This is the `-mat` suffix convention.
  Working files: `work/building-v3.glb` (raw Meshy, 194 MB),
  `work/building-v3-welded.glb`, `work/decimated/building-v3-dec.glb`,
  `work/decimated/building-v3-dec-mat.glb` (the model loaded in the
  viewer and used by scans).

## Recipe pipeline (`scene-recipe`, gen v1)

`work/<project>/recipe.scene` is the state; the GLB is a build artifact;
`render(recipe) → scene` is a pure function over scene-core's checked ops.
Design rationale in the cx doc `docs.architecture-gen-v1`; feature queue
entries #62–#63.

- **Runfile format**: shebang line (`#!/usr/bin/env -S cargo run -q -p
  scene-recipe --`) makes the recipe its own build command; `//` comments
  are stripped string-aware, then the JSON body parses through serde
  (`model.rs`, schema v1: `Recipe{version, params, surfaces}` →
  `Surface{id, kind, params, derive, attribution, structures}` → `Node{type, id,
  name, transform, children, part, features, joins, inst, mirror,
  params}`). The one parser in `parse.rs` is shared by the bin, scene-api
  project rendering and any future loader.
- **Parameters** (`params.rs`): a top-level `params` table holds named
  values — literals (numbers, strings, booleans) or `="…"` expressions
  with arithmetic (`+ - * /`, parentheses, unary minus) over other
  parameters (derived chains, e.g. `cladding_height = wall_height +
  overhang`). Any string value starting with `=` elsewhere in the recipe
  (node params, transforms, surface params, arrays) is a reference; the
  parser evaluates the table (lazy dependency resolution, cycle and
  unknown-name errors) and substitutes resolved values before typed
  deserialization, so every consumer sees plain numbers. Canonical
  output preserves the references — `parse_doc` keeps the pre-substitution
  body alongside the typed model, and `canonical_doc` writes it back with
  only the params tables normalized, so the tables are the single place
  values live: editing a parameter re-resolves the tree on the next load
  (the earlier design of substituting node refs into the canonical form
  froze parametric edits on first write-back — fixed). Entries may also
  be self-describing metadata objects `{value, min, max, step, options,
  label, unit}`; `describe` exposes resolved values + metadata for UIs,
  and the scene-api `GET/POST /api/projects/params` endpoints read and
  update single values server-side (derived entries read-only, range and
  options enforced; write-backs go through `write_recipe_doc` so node
  references survive). Identifiers
  are snake_case (`[A-Za-z_][A-Za-z0-9_]*`; kebab would collide with
  minus), and bare-identifier references pass non-numeric values through
  (e.g. `"sheet": "=profile"`). Each surface may also carry a `derive`
  table of **surface-scoped derived parameters** — evaluated against the
  top-level scope (params + envelope built-ins), in effect for the
  surface's whole subtree, extending it (shadowing is an error,
  `derive` elsewhere in the tree is rejected at parse time) and
  round-tripping verbatim like the top-level table (all preserved in the
  reference-keeping canonical form).
- **Envelope** (optional top-level section): a voxel-aligned build
  envelope `{voxel, min, max}` selected in the viewer's voxels view
  (100/150 mm voxels, world-metre corners). It injects the built-in
  "first params" — `envelope_voxel`, `envelope_x0…z1` corners,
  `envelope_width/depth/height` — into scope for table expressions and
  node references; `envelope_*` names are reserved and `--check`
  validates the box. The renderer does not clip to it yet; it's a
  parameter source and record of intent.
- **Structure vocabulary**: node types are semantic building structures —
  `wall` (bottom/top plates + studs at `stud_spacing`, default 450 mm,
  with the docs/materials.md §2 feature set), `post`, `roof` (mono-pitch
  slab; group origin at the low eave, rising toward +Z over `span`),
  `roof-beam`, `roof-arch` (parabola profile extrude), `colorbond`
  (corrugated sheet runs, profiles custom-orb/trimdek/klip-lok). Each
  expands deterministically into primitives + parts with default
  materials/features; authored part/features merge over the defaults.
  Raw primitives (`box`, `cylinder`, `plane`, `corrugated`, `wedge`,
  `extrude`) stay available underneath.
- **`inst` expansion**: linear (`along`/`step`) and polar (`axis`/`angle`/
  `around`) copies get ids `id@0…id@n`; nested insts expand recursively.
- **Mirror** is a flag, never negative scale: an ancestor mirror negates a
  node's transform x and conjugates its rotation; a node's own `mirror`
  applies to its content only. Asymmetric geometry (wedge/extrude) bakes
  through `MeshData::mirror_x` into an imported mesh.
- **Joins** are data: `Join{mine, to[]}` on the node, resolved against the
  whole recipe (dot-aware `node.feature` addressing), persisted in GLB
  node extras with round-trip. `validate_joins` (scene-core `validate.rs`)
  checks each claimed pairing geometrically — parallel planes, coplanar
  within 2 mm, rectangle overlap — reported by `--check`.
- **Drift**: `drift.rs` diffs a fresh render against the on-disk artifact
  keyed by stable `scene_id`; `--check` reports added/removed/changed
  without writing.
- **Bin**: `scene-recipe <recipe.scene> [--out F] [--print] [--check]
  [--schema]`; default renders a fresh scene and writes
  `<recipe-dir>/<stem>.glb` via atomic rename. Repeat runs are
  byte-identical.
- **Project wiring**: `POST /api/projects/render {url}` rebuilds a
  `work/<project>/recipe.scene` through the same library and atomically
  rewrites the sibling `.glb`; `GET /api/projects` flags recipe-backed
  projects with `recipe: true`. `POST /api/projects/envelope
  {url, envelope | null}` sets or clears the recipe's build envelope
  from a voxels-view selection — snapped to the voxel grid server-side
  (min floors, max ceils), recipe rewritten canonically, sibling glb
  re-rendered, SSE version bump; `null` removes the section. `GET
  /api/projects/envelope?url=` returns the current envelope for the
  viewer's ghost box. In viewer2, the Envelope panel picks the voxel
  size (100/150 mm) and box height, then two clicks in the viewport
  define the region — a live voxel-grid preview mirrors the server snap
  rule, and the saved envelope renders as a ghost box with a top-face
  voxel grid.
- **Geo endpoints** (task 3): provider registry in `scene-geo`
  (`PROVIDERS`: id, serves, key_needed, attribution, url template)
  served at `GET /api/geo/providers` / `GET /api/geo/attribution`;
  `POST /api/geo/terrain` fetches tiles BEFORE taking the scene lock and
  attaches a textured imported node (single-tile and area modes,
  optional DEM provider id). The MCP `get_terrain`/`get_terrain_area`
  tools call the same scene-geo entry points and gained the optional
  `provider` argument; the old stdio bridge `tools/mcp-terrain.py` is
  replaced by `tools/geo/terrain.sh` (bare curl).

## Repository layout

```
crates/scene-core/    arena tree, transforms, primitives, part info (no I/O)
crates/scene-gltf/    GLB import/export, extras mapping
crates/scene-mcp/     rmcp stdio server, tool handlers
crates/scene-api/     local HTTP API (axum) for GUI clients; sample scene;
                      serves /viewer/ + /fixtures/, accepts viewer logs
                      and photo/video uploads
crates/scene-frames/  video → frames: LRU frame grabber, blur ranking,
                      JPG export (ffmpeg subprocess, CLI-first)
crates/scene-sfm/     SfM provider trait + COLMAP backend, binary model
                      parser (CLI-first)
crates/scene-gen/     generative massing providers (Meshy/Tripo), GLB
                      inspection/sweep/walls CLI, task journal
crates/scene-geo/     satellite/aerial data: web-mercator tiles, terrarium
                      DEM decode + Esri World Imagery → heightmap mesh with
                      draped texture. Single-tile (`get_terrain`) and
                      multi-tile square (`get_terrain_area`, DEM/imagery
                      mosaics re-encoded to one JPEG); no-key sources,
                      blocking fetch — call under spawn_blocking. Terrain
                      frame (right-handed so renders match a map):
                      north = +Z, west = +X, east = −X; y = 0 at the
                      request point
crates/bevy-viewer/   Bevy desktop viewer (GLB-only client, M-B0–B3)
crates/scene-recipe/  gen v1: recipe.scene source of truth — parser,
                      checker, renderer (structure vocabulary), drift,
                      runfile bin (see "Recipe pipeline" above)
vendor/               local checkouts of patch forks (untracked):
                      bevy-r600, wgpu-r600, upstream bevy reference
viewer/               minimal three.js browser viewer (no build step)
workflows/            workflow packs (M3.5)
fixtures/             sample GLBs incl. Blender-authored (M2 acceptance)
tests/                integration tests
research/             design review
```

## Milestone status

M0–M2 done (stdio server, core arena tree, GLB round trip incl. opaque
Blender imports). Local HTTP API + browser viewer + live MCP→viewer sync
also done (out of order, see `features.md` #12–#14). Next: M3
(authoring-grade tooling, first workflow pack), M3.5 (`validate_scene`),
M4 (parts catalogue), M5 (Cloudflare).

The mesh generators (`MeshData`) guarantee one normal triple per position
triple and CCW-from-outside winding on every triangle; both properties are
asserted by tests in `scene-core/src/mesh.rs` and at the GLB level in
`round_trip.rs`. Historical note: the first version violated both (cap
normals, inverted winding on cylinder sides and four box faces) — fixed and
regression-tested.

Remaining known issues and trade-offs are tracked in
`research/2026-10-09-review.md`.
