# features.md — feature queue

A living queue of features in **implementation order**. The cursor (`◀ HERE`)
marks the next item to work on. Everything above the cursor is done; work
proceeds top-down below it.

Append-only, check-off, move the cursor (see AGENTS.md):
- New ideas are appended to the bottom; slotted into order only before work
  starts.
- Completed items stay in place, checked off — they're the record of what
  shipped. The cursor moves down past them.

`docs/architecture.md` is the living description of what is built and is
updated as features land; this file is not.

## Done

- [x] 1. **M0 — skeleton.** Workspace, `rmcp` stdio server, registered and
  callable from an MCP client. (commit 06b7100)
- [x] 2. **M1 — core model.** Arena tree, groups, TRS transforms, reparent
  with cycle check, serde round trips, tests, wasm32 build check. (commit 06b7100)
- [x] 3. **M2 — GLB round trip.** GLB export (gltf-json + binary buffer) and
  import; extras mapping (`scene_id`, `part`, `primitive`); round-trip tests
  in `crates/scene-gltf/tests/round_trip.rs`; foreign GLBs import as opaque
  meshes. Verified end to end over a scripted MCP session. (commit 06b7100)

## Queue

- [x] 4. **Fix cylinder cap normals & mesh winding.** `scene-core/src/mesh.rs`
  pushed 4 vertices but 8 normals per cap step (both +Y and −Y), so exported
  cylinder GLBs had NORMAL accessor count ≠ POSITION count → invalid glTF.
  Fixed cap normals; the new winding test also caught inverted side-quad
  winding on the cylinder AND on 4 of 6 box faces. Tests: normals/positions
  count parity and winding-vs-normal agreement for all primitives; GLB-level
  regression test in `round_trip.rs` (cylinder POSITION/NORMAL counts match
  via `gltf::import`).

- [x] 5. **Parametric scale guard.** `set_transform` and `add_primitive`
  reject non-identity scale on parametric nodes
  (`SceneError::ScaleOnParametric`, review issue #4); groups/imported are
  unaffected.

- [x] 19. **Photo camera poses in the viewer.** Agent-guessed poses via
  `set_photo_camera`/`clear_photo_camera` → `PUT /api/photos/{id}/camera`;
  viewer renders frusta + image planes with a 📐 Cameras toggle; SSE
  `photos` event drives updates.

- [x] 20. **Materials on parts.** `Material` (kind + spec + treatment) as an
  optional `PartInfo` field, serialised inside the `part` extras blob; the
  kind enum seeds from `docs/materials.md` §3 (only ✅ primitive-buildable
  families). Acceptance: material survives GLB round trip; BOM groups by
  part_id as before and surfaces the material when consistent.

- [x] 21. **Spatial features (semantic planes on parts).**
  Shipped: `SpatialFeature { id, role, origin, normal, u, size, note,
  spacing_mm }` on `PartInfo.features` (same extras blob); the height axis
  v is derived (normal × u) so a stored triple can never skew, and the
  constructor normalises/orthogonalises inputs. Role vocabulary:
  fix/attach/bear/support/seal/align/service. Tools: `set_part_features`
  (full replace, validates via core) and `get_part_features`
  (text table + JSON introspection); `get_node` carries features through
  `part`; `set_part_info` preserves existing features. Viewer renders
  overlays as translucent role-coloured planes with edge outlines,
  📋 Features toggle, roles in the click info panel.
  Tests: scene-core unit tests, GLB round-trip test,
  `tests/demo_features.py` (full MCP round trip incl. rejections and
  set_part_info preservation).

- [x] 25. **Text labels on parts (diagram nodes).** Shipped: `label` on
  `PartInfo` (rides `extras.part`, GLB round trip tested), `set_part_info`
  label param; viewer renders labels as canvas-texture decals on the
  part's largest face, camera-facing sprite fallback for thin bars.
  Visible in the viewer on the contextual architecture demo.
- [x] 28. **Viewer settings panel + lighting controls.** Shipped: ☰
  hamburger top-left opens a settings panel — ambient-light slider
  (`AmbientLight`, 0–3, default 0.6) and directional-light toggle,
  persisted in localStorage. Also fixed en route: explicit PBR materials
  on GLB export (metallic 0 — glTF default rendered black under ambient
  light), `MaterialKind::base_color()` per-family tint, label decal
  rendering (world-aligned, per-entity contrast color).
- [ ] 26. **Edges / arrows between parts.** Connect diagram nodes:
  parametric `edge` primitive (thin bar + arrowhead cone) from node A
  to node B (explicit endpoints or auto between node origins),
  rendered as line + arrowhead in the viewer. Acceptance: an edge
  between two labeled planes reads as an arrow in the viewer; survives
  GLB round trip.
- [ ] 27. **Diagram document format + Mermaid ingest.** Define a diagram
  doc format (JSON: nodes, edges, groups, styles — Mermaid-flavored but
  standalone) and an MCP tool `build_diagram {doc}` that also accepts
  Mermaid flowchart text, laying out groups as planes, nodes as labeled
  rectangles, edges as arrows. First real use: the contextual
  architecture (services, binaries, formats — see
  `research/context/architecture.md`). Acceptance: a Mermaid flowchart
  or JSON doc produces a readable diagram scene end to end.
- [ ] 6. **M3 — authoring polish + first workflow pack.** Workflow pack format
  (markdown + parameters + example tool calls, SKILL.md-style), expose packs as
  MCP prompts plus `list_workflows`/`get_workflow`, first pack "frame a stud
  wall", and a Blender-authored fixture in `fixtures/` proving the M2 importer
  against real-world GLB.

- [ ] 7. **M3.5 — `validate_scene`.** Rule-based checks to keep AI output
  honest: studs at 450 mm centres, missing plates, sheet overhang. Packs can
  reference the tool.

- [ ] 8. **Review cleanups batch** — small hardening items from the review:
  validate primitive dimensions (reject zero/negative sizes, radius ≤ 0);
  stop `get_tree` swallowing errors via `filter_map(...ok())`; remove dead
  variants (`SceneError::NotPrimitive`, `UnknownField`) and the
  `#[allow(dead_code)] fn unused` in scene-gltf; delete the empty
  `[profile.dev]` stub from the workspace Cargo.toml.

- [ ] 9. **Stable-id lookup** — `get_node_by_scene_id` tool or equivalent, so
  the stable-id mechanism becomes consumable; resolve the latent scene_id
  collision on merge-into-existing-scene (review issues #3/#5).

- [ ] 10. **M4 — parts catalogue.** Catalogue format (JSON/SQLite), seed
  categories (concrete, timber, steel, stud walls, insulation, panels,
  cladding, plasterboard, roofing, electrical, aircon), `search_parts`,
  `add_part_from_catalogue`. Australian sizes as defaults (2400×1200 sheets,
  90×45 MGP10).

- [ ] 15. **`render_screenshot` — server-side render to PNG.** An MCP tool
  that rasterises the current scene from a specified camera (or an
  auto-framed default) and returns a PNG image, so agents can *see* what
  they built without a browser. Software rasteriser over `scene-core` meshes
  (wasm-compatible for the M5 Worker); no GPU/browser dependency.
  Acceptance: tool returns valid PNG bytes (or base64 image content);
  camera params (position/target/fov) or `auto_frame: true`; primitives and
  imported meshes render with per-face shading; deterministic output for a
  fixed scene + camera (golden test in `tests/`).

- [ ] 11. **M5 — Cloudflare.** TypeScript Worker exposing remote MCP
  (Agents SDK / streamable HTTP), GLBs in R2, catalogue/node index in D1,
  core logic as wasm or a TS port (decide then), auth before anything is
  public.

---

Done out of cursor order (user request — viewer/API before the scale
guard and M3; the cursor above still points at #5):

- [x] 12. **Local HTTP API — `crates/scene-api`.** axum server, in-memory
  scene, thin handlers over core ops (Cloudflare-portable split): `GET
  /health`, `GET /api/tree`, `GET /api/bom`, `GET /api/scene.glb`,
  `PUT|POST /api/scene` (GLB bytes or serialised Scene JSON, sniffed), CORS
  on everything. Seeds the sample workbench; `SCENE_API_EMPTY=1` starts
  empty, `SCENE_API_ADDR` overrides the bind address.
- [x] 13. **Browser viewer — `viewer/`.** Minimal three.js (0.170, importmap,
  no build step): GLB via file picker / drag-drop, sample fixture
  (`fixtures/sample.glb`, regenerated with `cargo run -p scene-api --example
  write_fixture`), or live from scene-api. Orbit + auto-frame; click shows
  node name, `extras.scene_id`, `extras.part`.
- [x] 14. **Live MCP→viewer sync.** With `SCENE_API_URL` set, every mutating
  MCP tool call fire-and-forget PUTs the whole scene JSON to scene-api
  (std-only HTTP, no client crate). scene-api bumps a version counter and
  notifies SSE subscribers on `GET /api/events`; the viewer's Live mode
  refetches the GLB per event. `tests/demo_birdhouse.py` scripts the full
  loop: MCP authoring appears in the browser as it happens.
- [x] 16. **Viewer log relay (`get_viewer_logs`).** The viewer batches its
  console log entries to scene-api `POST /api/log` (level-filtered, 500ms
  batches); scene-api stores them in a 1000-entry ring buffer with
  monotonic ids, `GET /api/log?after=N` is the poll endpoint; a
  background thread in scene-mcp polls once per second (`SCENE_API_BASE`
  or derived from `SCENE_API_URL`) into a 500-entry buffer, and the new
  `get_viewer_logs` MCP tool renders it — the agent can now see the
  browser's console via MCP for live-sync debugging. scene-api also
  serves `viewer/` and `fixtures/` itself (tower-http ServeDir, source-
  tree fallback), so the usual loop needs no separate static server
  (`serve-directory` becomes the fallback).
- [x] 17. **Reference photos (`get_viewer_photos` / `get_viewer_photo`).**
  The viewer's 📷 Picture button uploads an image to scene-api `POST
  /api/photos` (data URL, decoded server-side; in-memory, 12 photos / 8
  MiB each); Pictures button opens a popup list with thumbnails (click =
  full size). scene-mcp tools: `get_viewer_photos` lists metadata,
  `get_viewer_photo {id}` returns the image as MCP image content — the
  agent can see the user's reference photos for camera-angle guesstimation
  and scene matching. Shared std-only HTTP helpers moved to `http.rs`
  (api_base, GET text/bytes); `tests/demo_photos.py` verifies the chain.
- [x] 18. **Server log relay + network-ready viewer.** scene-api's tracing
  events are mirrored into the log buffer by an `ApiLogLayer` (prefixed
  `[api]`, visible in `get_viewer_logs` alongside viewer entries);
  `GET /api/log` reports `next_id` and the poller re-syncs from zero when
  a scene-api restart resets the id sequence (cursor-stranding bug).
  Viewer: API base defaults to the serving origin (blank field), so any
  LAN device — the user's Android — opens `http://<host>:8787/viewer/`
  and uploads/relays work with no configuration; all responses get
  `Cache-Control: no-cache` to kill stale-JS issues.

---

## Timelapse → SfM pipeline (photo-based 3D recon; appended 2026-10-10,
user-approved scope discussion)

- [x] 22. **Frame grabber crate (`crates/scene-frames`).** Open a video
  once; `get_frame(i)` returns the decoded frame from an in-memory LRU
  of the current index's neighborhood (on miss: seek to nearest
  preceding keyframe, decode forward to `i`, backfill ±N frames around
  it), so stepping through a timelapse stays instant around the cursor.
  Plus: frame selection (keep/drop), blur-score ranking for curation,
  and bulk export of the selected set as JPG frames for SfM. Local
  tool, no GPU. Acceptance: get_frame(i) serves sequential steps from
  cache and random-access steps correctly; the selected set exports.
  Shipped: ffmpeg/ffprobe subprocess (nothing linked), keyframes indexed
  in presentation-frame space (`round(pts × fps)`, B-frame safe),
  Laplacian-variance blur ranking, `FrameSelection`, JPG export, CLI
  (`info|blur|export`), 6 integration tests over a real generated video.
- [ ] 23. **SfM provider API (`crates/scene-sfm`) + backends.** A
  Shipped: `SfmProvider` trait + types (`FrameSet`, `Camera`,
  `Intrinsic`, `Point3dRgb`, `SfmResult`), COLMAP binary model parser
  (auto-detects pre/post rigs-refactor header widths),
  `ColmapProvider` (CLI subprocess: feature_extractor → matcher →
  mapper, picks the largest sub-model), CLI `scene-sfm
  probe|reconstruct|show`. Pending: visloc backend (acceptance target),
  glomap, hloc, `localize` on any backend.
  backend-neutral `SfmProvider` trait (`reconstruct`, `localize`,
  `probe`; see `docs/sfm-providers.md`) with one backend per option:
  `visloc` (primary, in-process/own CLI), `glomap` (speed, via a colmap
  front-end), `colmap` (hard-scene fallback + dense), `hloc` (robust
  fallback + photo localization); Meshroom/ODM deferred. COLMAP model
  format is the interchange; default order visloc → glomap → colmap →
  hloc. Acceptance: `reconstruct` on a frame set produces camera poses
  + sparse point cloud from at least the visloc backend.
- [x] 29. **Generative massing backends (`crates/scene-gen`).** *Pivot
  2026-10-11 — instead of RunPod GPU jobs, send selected frames to hosted
  generative APIs and get a textured massing GLB back; RunPod/self-hosted
  (Hunyuan/TRELLIS) becomes just another backend later.* Shipped:
  `GenProvider` trait + `TripoProvider`/`MeshyProvider` backends,
  `scene-gen probe|massing|single` CLI, scale from parsed GLB bounds.
  `GenProvider` trait (`probe`, `massing`), backends: `TripoProvider`
  (V3 REST: /v3/files upload → multiview-to-model 4-slot
  [front,left,back,right] or image-to-model → poll → download pbr GLB)
  and `MeshyProvider` (REST, inline base64 data-URIs, multi-image 1–4).
  Scale from a known measurement, not the generator: parse GLB POSITION
  accessor bounds, report dims + suggested non-uniform scale for a
  footprint (e.g. building 10×12). CLI `scene-gen probe|massing|single`,
  keys from env/.env (TRIPO_API_KEY, MESHY_API_KEY). Acceptance: a real
  2–4 photo run produces a GLB with reported scale; imported via
  `import_glb` + `set_transform` it shows in the viewer at the right
  size.
- [x] 31. **Image prep pipeline (detect → remove → crop).** Shipped:
  `detect_objects` (Workers AI moondream), `prep_image`, `inpaint_image`
  (LaMa via Docker) MCP tools. *Planned
  2026-10-11, a bit down the road — see `docs/image-prep.md` for the
  tiered plan (Tier 0: Workers AI moondream detection + local
  IOPaint/LaMa removal + ImageMagick crop; Tier 1: LaMa on Cloudflare
  Containers; Tier 2: Grounded-SAM on RunPod GPU).* Motivation: the
  first Meshy multi-image run reconstructed the foreground clutter
  (bikes, ladder, fence) along with the building; generators need clean
  whole-subject inputs. `scene-gen prep <images> --prompt ... --remove ...`
  as a filter in front of `GenInput`. Acceptance: clutter-free crops of
  the building produced automatically from the walkaround frames, and a
  Meshy run on them shows visibly less clutter.
- [x] 32. **Per-side single-image generation + merge.** *Idea 2026-10-12.
  Run the generator once per side (front/left/back/right, single-image
  mode) so each result is one clean face; merge in the scene afterwards
  — manually by the user, or the agent guides transform alignment
  (translate/rotate/scale) in the viewer. The side alignment gives
  approximate real dimensions.
  Acceptance: two sides generated and merged into one coherent massing
  with approximately correct dimensions.*
- [x] 33. **Roof dimensions from a maps lookup.** *Idea 2026-10-12. Look
  up the building on Google Maps (satellite view) and measure the roof
  footprint/ridge dimensions from it, as ground truth to check the
  generator's scale. Acceptance: reported roof dims for a real building
  match the tape-measure footprint.*
- [x] 30. **Viewer scene tree + settings accordion.** Shipped: hierarchical
  outliner panel (bottom-left, shown by default) built from the loaded
  GLB — expandable groups, part labels, click selects the node in 3D
  (box highlight + info panel); click in 3D selects in the tree.
  Settings panel is an accordion now: ☰ toggles it (collapsed by
  default), header toggles the body, both states persist in
  localStorage.
- [ ] 24. **Pose import into the scene.** *Deferred 2026-10-11 — SfM
  path paused; generative massing (#29) is the active path.* Parse the
  COLMAP-format SfM
  output (images.bin/cameras.bin/points3D.bin) and register each
  registered frame as a photo camera with its *real* recovered pose,
  reusing the #19 viewer frusta rendering; optionally import the
  sparse point cloud as a viewer overlay. Acceptance: a real-timelapse
  run shows the camera path as frusta in the viewer.
- [x] 35. **Boneyard — real-world geometry per material family.** Each
  of the 14 families gets a representative sample in its real-world
  form, built into `work/boneyard.glb`. Shapes only — realistic PBR is
  out of scope for now (glass transparency excepted, it is
  geometry-visible). Shipped: 35a stud box; 35b C-stud group (web +
  flanges); 35c `corrugated-sheet` primitive (Custom Orb profile,
  new); 35d 4-plank weatherboard overlap; 35e 2400×1200×13 sheet;
  35f ply sheet; 35g R6.0 batt; 35h foil roll (rotated cylinder) +
  unrolled run; 35i 100 mm slab; 35j 6-brick stretcher stack with
  joints; 35k Hebel panel; 35l 90 mm PVC downpipe (rotated cylinder);
  35m glass pane (alphaMode BLEND added to export; opaque until the
  running servers are rebuilt and the scene re-saved); 35n render
  block. BOM groups all 14 families.
  - [x] 35a. timber — 90×45 pine stud (pale pine box).
  - [x] 35b. steel — TRUECORE C-stud: web + flanges (thin boxes),
        galvanised.
  - [x] 35c. metal-sheet — corrugated Colorbond sheet (new
        `corrugated-sheet` primitive).
  - [x] 35d. fibre-cement — HardiePlank weatherboard stack / flat
        sheet.
  - [x] 35e. plasterboard — large thin white wall sheet.
  - [x] 35f. wood-panel — structural ply sheet.
  - [x] 35g. insulation — thick R6.0 glasswool batt.
  - [x] 35h. membrane — foil sarking roll/sheet.
  - [x] 35i. concrete — waffle slab + column?
  - [x] 35j. masonry — small brick stack with mortar joints.
  - [x] 35k. aac — Hebel PowerPanel block.
  - [x] 35l. plastic — PVC downpipe (cylinder) + elbow?
  - [x] 35m. glass — glazing pane, transparent (needs alphaMode BLEND
        in export).
  - [x] 35n. other — render-coated masonry block.
  Acceptance: each family recognisable as its real-world product in the
  viewer; new primitives unit-tested and GLB round-trip clean.
- [x] 36. **Bevy desktop viewer (`crates/bevy-viewer`).** *Requested
  2026-10-13 — the agent needs to see what it built (screenshots), and a
  native client beats the browser for serious interaction.* Bevy app
  consuming the same scene-api endpoints; GLB stays the only contract.
  **M-B0** (skeleton): window, orbit camera, lights, ground plane, GLB load
  from a file argument (default `fixtures/sample.glb`), F12 screenshot to
  `work/screenshots/`. **M-B1** (scene mirror): entity hierarchy from the
  GLB, extras (`scene_id`, `part`, `primitive`) → ECS components so the
  outliner inspects the scene-core tree. **M-B2** (interaction): raycast
  pick from camera-through-cursor to AABB intersection sets `app.selected`;
  live sync via SSE already wired. **M-B3** (screenshot → agent): F12 and
  auto-screenshots POST to `/api/photos` as base64 data URLs so
  `get_viewer_photo` returns native viewer frames.
  Acceptance: `cargo run -p bevy-viewer` renders the sample workbench;
  F12 writes a PNG; headless mode (`--headless`) writes PNGs without a
  window; `get_viewer_photos` sees them.
  M-B0 done 2026-10-13: renders boneyard GLB on r600/HD 5770 via GL 4.6
  (patch forks fluid-notion-labs/bevy-r600 + wgpu-r600: bevy display
  handle, naga shadow-lod, bevy_pbr point-shadow sampling; see
  docs/architecture.md). M-B1–M-B3 done 2026-10-13.
- [x] 34. **Bbox sweep mesh analysis.** *Requested 2026-10-12 (out of
  order, shipped on direct user request).* Slice a GLB's mesh into slabs
  along an axis and report width/depth extent per slab; steps in the
  profile reveal feature boundaries without ML — roof start, hip slope,
  chimney, wall protrusions. `scene-core::sweep` (shared by the
  `scene-gen sweep` CLI and the `sweep_bbox` MCP tool), footprint
  option scales the report to metres. Verified on the exp-02 Meshy
  model: walls to ~3.0 m, hip roof 3.0–4.1 m, chimney stub on top.
- [x] 35. **Viewer annotations channel.** *Shipped 2026-10-12.* Transient
  overlay boxes driven by tools: scene-api stores an annotation list
  (`GET/POST/DELETE /api/annotations`), bumps a rev broadcast as an SSE
  `annotations` event; the viewer refetches and redraws wireframe boxes
  (yellow default, per-item color). Lets any MCP tool visualize its
  intermediate state over the currently loaded model without pushing
  scenes. Photos: 5 re-uploaded after the restart that shipped this.
- [x] 36. **Wall-plane scan (`scan_walls`).** *Shipped 2026-10-12.* The
  bbox-interior search: probe cells (default 0.25 m) march inward from
  each side face; exact triangle-vs-cell clipping records first hit per
  cell; densest-distance clusters extracted as planes — dominant plane
  per side is where the wall mostly is. `scene-core::scan` (supersedes
  scene-gen probe.rs), `scene-gen walls` CLI + `scan_walls` MCP tool.
  `visualize` streams a full-height probe bar per side (color-coded
  plane slabs remain after the run). Verified on the decimated
  building-v2: x+ wall at bbox face (94%), x- dominant 0.90 m (47%),
  z- 1.05/0.86 m, z+ 1.84/0.20 m.
- [x] 37. **Exhaustive voxel occupancy scan (`voxel_scan`).** *Shipped
  2026-10-12.* Sweeps a grid of voxels through the whole mesh bbox
  (layers bottom-up), exact triangle-voxel clipping classifies each as
  solid/open. `scene-core::voxels`, MCP tool with `voxel`/`step`/
  `sleep_ms`/`debug`; solid voxels visualize live (house builds up like
  a printer). Verified on decimated building-v2 @ 0.5 m: 21×9×25 = 4725
  voxels, 1661 solid (35.2%); layer profile walls ~130, eave spread 480,
  chimney 6. Surface voxelization: interior voxels are open (flood-fill
  interior = future work).
- [x] 38. **Wall-grid fit (`fit_wall_grid`).** *Shipped 2026-10-13.* Note:
  measured t varies per side on the real model (181–326 mm — mixed wall
  construction / measurement noise through windows); the pooled median
  drives the step and per-side medians are surfaced in the report for
  later per-side refinement.
Anchor the voxel grid to the
  house, not the world, so wall construction tiles exactly: from
  `scan_walls`'s dominant planes take yaw (mean facade normal direction);
  fine inward rays per dominant plane (0.02 m probe steps, triangle
  clipping) measure the wall slab thickness per side; `t` = median over
  inlier clusters (openings/roof rejected); `k = round(t / 0.09 m)`
  clamped to 2..=6, `step = t / k`; shift the grid origin per axis so the
  dominant *outer* wall planes lie on voxel boundary planes. Output
  `GridFit { yaw, origin, step, t, k, planes }` in scan session state +
  report (t in mm, k, step, per-side residuals). Acceptance: on the
  decimated building-v2, the fit reports a consistent t across sides and
  a fine scan at the fitted step shows the wall cross-section as
  sheet/core/sheet with integer core thickness.
- [x] 39. **Anchored fine voxel scan + interior fill.** *Shipped
  2026-10-13.* Verified on building-v2: 90×42×107 at 102.4 mm, interior
  fill reports 444 voxels — the model's window/door openings leak, so
  interior air is undercounted on holey meshes (expected; use the
  signature/pairing path for labeling, not global interior connectivity).
`voxel_scan`
  accepts an optional `GridFit`: rotate triangles into the grid frame,
  scan at fit origin/step (defaults unchanged). Add the deferred #37
  flood-fill: flood exterior air from the bbox shell inward through open
  voxels; enclosed non-solid voxels classify as interior air. Result
  classes: solid / interior / exterior per voxel (stored alongside the
  boxes). Acceptance: @ fitted step the interior of the building-v2
  model classifies as interior (roof void and rooms), no leakage
  through the wall sheets.
- [x] 40. **Sheet labeling (`label_walls`).** *Shipped 2026-10-13.*
  Landed differently than planned: parity fill (pair surface runs per
  column, fill the material body) + geometry-resolved endpoints (outer
  plane, plane ± per-side thickness, phase-resolved) instead of air
  adjacency — surface voxelization leaves interior sheet voxels unmarked
  when phase puts a face mid-voxel. Verified on building-v2: x- 1890/0
  mismatches, x+ 2606/390, z- 1040/745, z+ 1393/392 (mismatches =
  openings/slab overlaps). Face-touch semantics: solid only for
  volumetric overlap; a face exactly on a voxel plane is solid when its
  outward normal points away from the voxel center.
Classify wall voxels by air
  adjacency: adjacent exterior air = outer sheet, adjacent interior air
  = inner sheet, else core. Column signature check along the wall
  normal: outer sheet + (k−2) core + inner sheet; mismatches are
  openings/details (reported per side). Visualization: three distinct
  colors via the annotations channel + counts in the report. Acceptance:
  on building-v2 the four facades show sheet/core/sheet columns and the
  window/door openings surface as signature mismatches.
- [ ] 41. **L3 brick relay (per wall patch).** Subdivide wall leaf voxels
  into running-bond brick cells (~230 × 76 mm face × leaf thickness,
  mortar folded into spacing) in patch-local space; leaf surfaces on
  voxel faces keep courses clean (partial bricks only at
  corners/openings, like real cuts). Per-brick color sampled from the
  mesh texture at the brick's face position. Acceptance: one facade of
  building-v2 relays to bricks with plausible coursing and texture-driven
  color variation; brick counts per facade in the report.
- [ ] 42. **Explode mode in the viewer.** Per-part explode offset vectors
  (wall bricks along wall normal, roof up, openings forward, floors
  vertical; staggered by course/layer) with a viewer slider to scrub the
  disassembly (park at 50% to inspect the sandwich). Instanced boxes;
  ~20–30k bricks must stay interactive. Acceptance: building-v2 relays
  to bricks and scrubs from assembled to fully exploded at interactive
  frame rate.
- [x] 43. **Scan history, wall seeds, walls-mode debugging.** *Shipped
  2026-10-13 (out of order, on direct user request after the Wallgrid
  runs showed opaque output).* "I want to see each voxel grid, then the
  result" — scan records (ring buffer of 20) with id/timestamp/mode/
  report + annotation snapshot; `GET /api/scans`, `GET /api/scans/{id}`,
  `POST /api/scans/{id}/show` re-activates a past overlay, DELETEs;
  viewer 🗂 Scans accordion with Show/Delete. Wall seeds: click the
  model to capture point + face normal, 🧩 Wall seed submits to
  `POST /api/seeds` (list/clear/delete); cyan markers survive scan
  replacements; walls mode snaps the per-side plane to the seed
  (nearest extracted plane within step, else synthesizes from cells) so
  the debug output shows why the densest cluster was the wrong plane.
  Walls mode with `debug: true` draws every first-hit cell in the side
  color; per-side report shows histogram bins, extracted planes with
  coverage, seed match notes. Commit `ed45f96`.
- [x] 44. **Generation task journal + `scene-gen status`.** *Shipped
  2026-10-13.* Generation tasks used to poll silently — a killed CLI
  lost the (billed) task id. `scene-gen` now journals every submitted
  task (`backend`, id, kind, images, timestamp) to `tmp/gen-tasks.json`
  immediately after the backend accepts it; the poll loop prints status
  + progress + elapsed on every change (flushed, so redirected logs are
  live). `scene-gen status [TASK_ID]` lists the journal (newest first)
  and queries Meshy for live status/progress/`model_urls.glb`; task
  journal is provider-agnostic (Tripo logs here too once it grows one).
- [ ] 45. **Wire the generation pipeline end-to-end in code.** *Queued
  2026-10-13. Today only the massing call is code (`scene-gen massing`,
  task journal + status); photo prep and mesh post are manual CLI
  calls over scratch scripts.* One `scene-gen pipeline <photos...>`
  (or per-stage commands) that chains: resize (~1600px) → moondream
  detect (subject bbox) → crop → GrabCut background removal
  (scene-iopaint container) → `massing` → manifold weld
  (--tolerance 0.0002) → decimate (--target-faces 100000) → mat
  re-export via scene-gltf. Intermediates land in `tmp/gen/<task>/`,
  the final `-mat` GLB in `work/`. Every stage idempotent and
  skippable (`--from <stage>`, `--until <stage>`) so a step can be
  redone without repeating the paid Meshy call. Acceptance: running
  the pipeline on the 5 new photos reproduces
  `work/decimated/building-v3-dec-mat.glb` from scratch with no
  manual steps; a rerun with `--from massing` reuses the existing
  intermediates.
- [x] 46. **Preserve UVs + material/texture through the scene-gltf round
  trip.** *Shipped 2026-10-13. `scene-core::MeshData` gained
  `tex_coords: Vec<f32>` (serde-default for old saves) and
  `Primitive::Imported` gained `texture: Option<TextureData>` (encoded
  image bytes + mime, verbatim). Export writes TEXCOORD_0 only when the
  full vertex set has UVs, embeds the image as a buffer-view image with
  a shared repeat/linear sampler and a white base-color material,
  deduplicating identical payloads. Import restores UVs only when every
  merged primitive has them, and takes the first primitive's
  base-color image (buffer-view images only). Round-trip tests: textured
  quad (byte-identical texture, stable across two passes), UV-less box
  regression, and a foreign GLB (extras stripped, generator removed)
  imports as textured opaque.*
- [x] 47. **Satellite terrain import (`get_terrain` tool).** *Shipped
  2026-10-13. New `crates/scene-geo`: web-mercator tile math, terrarium
  DEM decode (R*256+G+B/256-32768, bilinear with edge-clamped centers),
  Esri World Imagery fetch, heightmap mesh builder (Y-up metres, CCW
  from above, area-weighted normals, UVs matching the imagery tile,
  ground at the request point = y0). `get_terrain {lat, lon, zoom?,
  samples?, parent?}` tool: spawn_blocking fetch (ureq, not reqwest),
  provenance + attribution in part notes (survives the GLB round trip
  via extras.part). Verified end-to-end: Grand Canyon z12 (elevation
  777.8 m at point, probe agreed 776.8 m; rim-to-river relief correct),
  Matterhorn z11 (4284.9 m); textured GLB (image + texture +
  TEXCOORD_0) served by scene-api at /api/scene.glb. This checkout
  moved to port 8789 — the stale pre-#46 release scene-api still on
  8787 silently strips tex_coords/texture from pushed scenes.*

- [x] 48. **Google Photorealistic 3D Tiles import — punted 2026-10-13.**
  *Closed without starting: API key + Google display-ToS friction not
  worth it while the scene-geo path (terrain + imagery, no key) covers
  the geo need. Revisit if photoreal city meshes become necessary.*
  Approach for the record: Google Map Tiles API serves 3D Tiles whose
  leaf content is `.glb` — walk the tileset JSON (serde_json + reqwest),
  fetch leaf GLBs, import through the existing foreign-geometry path,
  tiles in `tmp/` only (no caching beyond session per ToS).
- [ ] 49. **Adopt loadfu as the GLB import path.** *Queued 2026-10-13
  after reviewing `vendor/loadfu` (multi-asset steps 1–4 done: AssetData
  with meshes/materials/textures/nodes, GLB UV+material+hierarchy
  parsing, meshopt-compressed GLB decode behind feature). Load-only —
  our scene-gltf writer stays (#46 already shipped the write side on
  feat/geo).* Plan: path-dep on vendor/loadfu, pinned; extend
  `scene-core::MeshData` with `vertex_colors`/`material_index`
  (loadfu-mirroring names; tex_coords already landed with #46) plus a
  Scene-level material/texture sidecar for verbatim round-trip;
  `import_glb_bytes` becomes loadfu::parse_asset → arena mapping
  (retire ~200 lines of hand parsing; put_scene/import_glb signatures
  unchanged). Acceptance: import
  `work/decimated/building-v3-manifold-uv-tex.glb` → export → identical
  UV/material/texture per gltf_info; loadfu fixtures round-trip.
  **Open decision:** extras/part-info capture — prefer extending loadfu
  upstream (one NodeData field) over a side-channel extras pass in
  scene-gltf.
- [x] 50. **viewer2 as the phone client — photos, log relay, PWA.** *Queued
  2026-10-17; shipped 2026-10-18.* viewer2 gains the mobile-client features the old web viewer
  has, so one Svelte app serves desktop and phone: 📷 capture button
  (file input `accept="image/*" capture="environment"` → POST /api/photos
  `{name, data_url}` — no HTTPS needed, unlike getUserMedia), Photos
  accordion (thumbnail grid from GET /api/photos + /api/photos/{id},
  delete, count, refresh on SSE `photos` events), log relay (console +
  window.onerror batched to POST /api/log `{entries}` every 500 ms so
  `get_viewer_logs` covers viewer2), and a PWA manifest + icons for
  Add-to-Home-Screen. Acceptance: over LAN on Android, capture uploads a
  photo the agent reads via `get_viewer_photos`; `get_viewer_logs` shows
  viewer2 console entries; the page installs with an icon.
- [x] 51. **Retire the old `viewer/`; viewer2 is the viewer.** *Shipped
  2026-10-18.* Deleted `viewer/` (recoverable in git history); scene-api
  `/` now redirects to `/viewer2/` and the `/viewer` static nest is gone.
  README/architecture/viewer-ui-spec updated — the spec stays as the
  functional reference for behaviors viewer2 has yet to grow (scan UI,
  annotations controls, photo-cam frusta, videos).
- [x] 52. **Transforms in `get_tree`/`list_objects` JSON.** *Shipped
  2026-10-18.* TreeNode and ObjectSummary now carry a `transform` (TRS,
  metres, Y-up) whenever a node's transform is non-identity — omitted
  otherwise so default trees stay compact. Makes placement visible from
  the tree without a `get_node` round-trip per node (motivated by moving
  the 395b house within its project file). Unit test
  `tree_transform_only_when_non_identity`.

- [x] 53. **Wedge (right-triangle prism) primitive in scene-mcp.** Add
  *(shipped on feat/cad as #43/#44 in this checkout; renumbered 53/54 here — the geo checkout independently used #43/#44 for scan history
  and the gen task journal while feat/cad was in flight)*
  `add_primitive` kind `wedge`: a right-triangle cross-section extruded
  along one axis — dims give the two legs and the extrusion length;
  hypotenuse runs from the top of one leg to the end of the other
  (document the exact vertex convention). Renders solid, participates in
  transforms/BOM/export like other primitives; viewer shader treats it
  like a box (per-face normals). Acceptance: a wedge added via MCP shows
  as a solid triangular prism in the viewer and exports correctly in the
  GLB; used to replace the stepped triangular leg plates on
  work/pool-table-7ft-v2.glb.
- [x] 54. **Sketch → extrude primitive (curved profiles).** Add
  `add_primitive` kind `extrude`: a 2D profile of line + arc segments
  (DXF-style bulge vertices: `[x, y, bulge]`, bulge = tan(θ/4), 0 =
  straight) in the XZ plane, extruded along Y, optional hole contours;
  meshed via the csgrs 2D boolean + extrude path validated in the CSG
  spike (docs/spike-csg-findings.md). Profile round-trips through glTF
  extras so it stays editable. Acceptance: bed pieces with curved
  pocket mouths and a side-pocket notch authored via MCP, solid in the
  viewer, exports to GLB and round-trips. Done: work/curves-test.glb
  (side-pocket notch + circular hole + arc corner mouth, reopen shows
  kind=extrude) AND the real pool table bed re-authored with curved
  pocket mouths: 4 corner pieces with R100 concave mouth arcs + centre
  panel with R100 dipped ends (130 mm chord, ~24 mm deep), felt mirrored, verified in the GLB.
  Bulge direction: DXF CCW = positive bulges right of travel; reversing
  a bulge chain shifts each bulge to the preceding vertex.
- [x] 55. **Transform editing in bevy-viewer — Euler XYZ editor + GLB
  persistence.** *Slotted 2026-10-19; shipped 2026-10-19. Resumes the paused G/R/S thread
  (house rotation was done via MCP; this makes the viewer an editing
  surface).* Transform panel for the selected outliner node: translation
  XYZ (metres), rotation Euler XYZ (degrees, XYZ order — Blender's
  rotation_mode display, project coords Y-up/north=+Z/west=+X), scale
  XYZ. Edits apply to the local entity instantly and write back through
  a new `POST /api/transform {url, scene_id, transform}` scene-api
  endpoint: load the GLB from disk, `set_transform` the node whose
  extras `scene_id` matches, re-export to the same file, bump the
  version counter so SSE `changed` fans out. Viewer debounces writes
  (~300 ms after the last edit) and restores the selection by scene_id
  across the resulting reload. Models opened as local files (no server
  url) get a read-only panel. Parametric-scale guard applies server-side
  (scale edits on parametric primitives are rejected). Acceptance:
  rotate/move a node of `work/395b-south-st.glb` in the panel → the
  .glb on disk is updated (verify via MCP `import_glb` + `get_tree`),
  the viewer reloads with the selection intact, and viewer2 reflects
  the change via SSE. *Done: endpoint live-verified with curl (12 MB
  house round-trips ~1.2 s, materials/textures preserved, SSE fires,
  404/400 paths checked) and via the viewer2 modal loop; the bevy
  panel was exercised in the running app, though headless X11
  click-automation could not drive the pick — interactive pick→edit
  remains to be felt by hand.*
- [x] 56. **Modal transform editing in viewer2 — P/R/S + XYZ constraint
  keys.** *Slotted 2026-10-19 (user request).* Blender-style modal
  editing on the 3D canvas: with a part selected, `P` (position), `R`
  (rotate), `S` (scale) start a modal transform; `X`/`Y`/`Z` constrain
  to a world axis (project coords Y-up, north=+Z); mouse movement
  drives the value with a live preview on the node; left-click or
  Enter confirms, Esc or right-click cancels; a HUD line shows
  mode/axis/live values. Confirm POSTs the node's full TRS to
  `POST /api/transform` (only for `/work/` + `/fixtures/` models —
  otherwise read-only). SSE `changed` must reload project-file models
  (not just `/api/scene.glb`), and selection is re-resolved by scene_id
  after the reload. Acceptance: in viewer2, select the house of
  `work/395b-south-st-meshy-deb.glb`, press R, Y, drag, click → the
  .glb on disk rotates (verify by importing the file via MCP), the
  canvas reloads with the house rotated and still selected. *Done and
  verified end-to-end by `viewer2/test-modal.mjs` (playwright):
  click-select, R → Y → drag (HUD shows Δ), confirm → POST rewrites
  the GLB (rotation parsed from the file), SSE reload re-selects by
  scene_id (selection box + info card intact). The test click hit the
  landscape rather than the house — same code path. Fix-up along the
  way: the constructor's `this.start` field shadowed the `start()`
  method (renamed to `origin`). Post-shipping tweaks from review: the
  move key is **G** (Blender's grab; P kept as an alias), the ground
  grid is now a checkbox in Settings (persisted), and the camera pose
  is saved (localStorage, on interaction end + settled-pose polling +
  beforeunload) and restored on startup/reload; SSE reloads of the
  same URL no longer re-frame the camera.*
  ◀ HERE
- [x] 62. **Gen v1, step 1 — recipe format: scene-recipe crate.**
  *Done 2026-10-22. Design: cx doc.architecture-gen-v1 (recipe as source
  of truth, GLB as artifact); task checklist cx
  doc.architecture-gen-v1.tasks. New crate `crates/scene-recipe`: model.rs
  (schema v1: surfaces → structures, semantic structure vocabulary —
  wall, post, roof, roof-beam, roof-arch, colorbond — plus raw
  primitives, TransformSpec t/r/s, PartSpec/MaterialSpec/FeatureSpec/
  JoinSpec/InstSpec, mirror flag, schemars-derived JSON Schema),
  parse.rs (shebang + `//` comments → serde_json, stdin mode, canonical
  fixed-point printing for clean diffs), check.rs (per-type required
  params, unique ids with `@` reserved for instances, scale guard on
  parametric nodes, feature role parsing, inst linear/polar mode
  checks), bin `scene-recipe` (`--print`, `--check`, `--schema`, path
  or stdin; render-to-GLB lands with tasks 2/4). Acceptance: parse →
  print → parse identical; 11 unit tests green; bad recipes list all
  problems with tree paths. Remaining gen-v1 increments tracked in the
  cx task checklist (renderer, geo endpoints, runfile bin, joins in
  GLB, tooling fallout, acceptance).*
- [x] 63. **Gen v1, step 2 — the renderer + structure expansions.**
  *Done 2026-10-22. `render.rs` (recipe → scene: surface dispatch —
  boundary segments, terrain via scene-geo tile/area fetch with
  attribution riding part.notes, water/road warned-skipped; build walk
  over core ops with group transforms set explicitly, part info +
  features + joins registry, join target resolution across the whole
  recipe with dot-aware `node.feature` addressing), `structures.rs`
  (semantic expansions: wall → plates + studs at 450 centres with the
  materials.md §2 feature set — fix.head/foot, attach.lining/ext,
  bear.head/foot, align.gauge — on 90°-rotated 90×45 studs; post → box
  with bear/fix/4×attach; roof → pitched slab; roof-beam → LVL box with
  bearing/fastening features; roof-arch → parabola-profile extrude
  stood up by a −90° X rotation; colorbond → CorrugatedSheet runs,
  multi-sheet tiling by width, profile depth approximations),
  `expand.rs` (inst: linear + polar, ids `id@0…n`, nested expansion).
  Mirror baking: ancestor mirror negates a node's transform x and
  conjugates its rotation (quat (x,−y,z,w)); a node's own mirror flag
  applies to its content only — asymmetric geometry (wedge/extrude)
  bakes via new `MeshData::mirror_x`, symmetric types stay parametric;
  feature origin/normal/u negate x. scene-core: `Join` + `Node.joins`
  + `Scene::set_joins`; scene-gltf: joins in node extras, round-trip.
  Bin default: parse → validate → render fresh scene → GLB atomic
  rename; `--out` override. Acceptance: joins-pairing GLB round-trip
  test (7.2), repeat runs byte-identical (7.3), `./recipe.scene`
  executes via shebang, 27 crate tests green, workspace green,
  clippy-clean.*
- [x] 61. **Extrude selected boundary segments into fences.**
  *Done 2026-10-20. `scene_core::fence::sweep_mesh` (rings, side
  quads, fan caps, flat normals, metre UVs for later texturing;
  unit-tested) + `sweep::triangles_subtree` / `ground_y_at` for
  terrain-only vertical raycast. `POST /api/fence` samples each
  selected segment (0.5 m default), follows terrain, creates a
  group + one imported-mesh node per section (origin at segment
  midpoint), part `fence-section` (fencing, lm, quantity = length,
  MaterialKind timber/treated-pine default → render color + BOM);
  project write path + SSE. viewer2: vertex-colored LineSegments per
  boundary (grey idle / yellow selected), click toggles selection,
  per-boundary select-all, H/T inputs, ⬆ extrude button posts every
  boundary's selection and clears it. Playwright-verified: colors
  toggle on click, UI extrude wrote a fence group with 2 sections
  that follow the terrain (y spans ~±0.8 m along a 16 m run),
  selection cleared after reload. Materials plan recorded in
  context: `doc.fence-materials`.*
- [ ] 57. **Grade terrain flat under a building's footprint.**
  *Planned 2026-10-19 (user request): the terrain pokes through the
  house — flatten a pad under it, grade out to natural relief.*
  Survey of `work/transform-test.glb`: terrain is a 256×256 grid over
  200×200 m (0.78 m cells, relief −7.65..+5.41 m); the house
  (scene_id 1) is 1.9×1.9 m in XZ with base at y=−0.20; terrain
  vertices inside the footprint sit at −0.08..+0.08, i.e. up to
  ~0.28 m of terrain pierces a house that is only 0.4 m tall.
  Key constraint: at 0.78 m spacing only ~2×2 grid verts fall inside
  the footprint, and triangles interpolate between verts — so the
  flat pad must extend ≥1 cell beyond the footprint or the surface
  under the house still slopes.
  Plan: scene-core op `grade_terrain_under(part, terrain, clearance,
  pad_expand, band)` — plateau rect = house world AABB (node
  transform applied) expanded by max(1 cell, 0.5 m); plateau height =
  house base − clearance (default 0.05 m); for each terrain vertex,
  rect-distance d outside the plateau, smoothstep blend
  y = lerp(plateau, y_orig, smoothstep(d/band)), band default 3 m;
  handles fill (terrain below pad) and cut (terrain above) symmetric;
  UVs untouched (imagery stretches slightly on the skirt — fine);
  write back through the standard /work/ GLB path (atomic + SSE),
  idempotent and re-runnable after terrain re-import. Expose as an
  MCP tool once proven. Acceptance: survey shows zero terrain verts
  above the house base inside the footprint; viewer shows flat pad +
  smooth graded skirt, no z-fighting with the house base; house mesh
  and imagery untouched.
  *Interim proven 2026-10-20 as `tools/scenetool.py` (numpy+Pillow,
  no trimesh) — `obb` (min-area OBB in XZ via hull + rotating
  calipers), `grade --footprint aabb|obb` (plateau at part bbox
  bottom minus clearance, smoothstep skirt over --band), `drape`
  (create/re-drape terrain-hugging image overlay with
  marker+m-per-px georeferencing), `remove` (subtree removal from
  the scene graph), `info`, `heights`; writes GLB atomically,
  `--api` PUTs for SSE reload. Applied to 395b-south-st: terrain
  restored from pre-rotate-backup between runs; AABB pad cut too
  much (tilted house + carport geometry inflated the bbox) — OBB
  footprint 16.68×12.24 m vs 19.5×19.2 AABB fixed it. Fences
  (4 groups) and shed removed from the scene. Remaining: port to a
  scene-core op + MCP tool per the plan above.
  *Scale corrected first (2026-10-19): the scan records
  (`.scans.json` mode "fit") give the real footprint 10×12 m;
  `suggested_scale` on body dims (skirt-trimmed 1.501×0.345×1.748)
  → house node scale [6.6628, 6.7628, 6.8642] via /api/transform
  (footprint now 10×12 m, height 2.33 m, base y ≈ −1.36 — placement
  and the graded pad come with the grading step).*
- [x] 58. **Block boundaries: settable property/lot lines.**
  *Done 2026-10-20. Data model: `boundaries: [{id, label, points:
  [[x,z], …]}]` in glTF scene-level extras; `Scene.boundaries`
  (typed, `pub use`d); scene-gltf reads/writes scenes[0].extras
  (absent when empty) with a round-trip test. `GET|PUT
  /api/boundaries?url=…` reuses the transform write path
  (PROJECT_WRITE, tmp+rename, SSE bump). viewer2: draw mode (click
  terrain raycast, Enter/click-first closes, Esc cancels), corners
  draggable in place (screen-space hit test, live line update, PUT
  on release), lines re-project onto the surface on every load,
  label sprite at the centroid, show/hide toggle, Boundaries panel
  with rename/delete. Verified end-to-end via playwright
  (`viewer2/test-boundaries.mjs`, committed): render + label, hide
  /show, 3-corner draw persisted to the file, corner drag moved
  [8,6]→[14,12] and re-saved.*
- [ ] 59. **Guides: building dimensions.**
  *Planned 2026-10-19 (user request; second half of the original
  guides entry).*
  viewer2 first: when a building is selected, show its real-world
  dimensions as labelled guides — 3D bounding box with W×D×H edge
  labels (from world AABB, live-updated on transform edits); plus a
  ground scale reference (metre scale bar or 2 m tick grid on the
  terrain) as a settings toggle. Bevy gets read-only dimension text
  later.
- [ ] 60. **Walk mode: WASD + optional gravity.**
  *Planned 2026-10-19 (user request, "if it's not too hard").*
  viewer2 settings toggle "Walk mode (WASD)": pointer-lock mouse
  look, WASD moves relative to view yaw, Shift sprints, Space/E up
  and Q/C down; separate "Gravity" toggle: when on, the eye stays
  ~1.6 m above the ground (raycast down against terrain + house
  meshes) so you can't fly through hills; when off, free fly. Orbit
  controls are suspended while walk mode is active. Toggle state
  persisted like other settings. Acceptance: toggle in Settings,
  smooth ground-following walk over the graded terrain pad, no
  clipping through the house, easy exit back to orbit (Esc).
- [ ] 61. **Geo provider tooling: /tools/geo/<provider> fetch scripts.**
  *Planned 2026-10-21 (analysis doc chain: cx doc.geodata.providers —
  quality / pricing / runbooks / tooling).*
  Uniform per-provider fetch tooling under `tools/geo/` (see
  `tools/geo/README.md` for the full plan + contract): shared `_lib/`
  (tile math, metadata writer, attribution constants, url cache), then
  phase 1 no-key providers `terrarium`, `esri-imagery`,
  `copernicus-dem`, `overpass`, `overture` — each `uv run fetch.py`
  writing outputs + complete `metadata.json` under gitignored
  `tmp/geo/`. Phase 2 keyed: `opentopography` (free key), `mapbox`.
  Acceptance: each phase-1 provider fetches a demo AOI end-to-end,
  metadata.json complete incl. attribution, nothing but scripts
  committed.
- [ ] 62. **Geo HTTP endpoints + recipe files (`surfaces → structures`).**
  *Planned 2026-10-22 (planning session with user; supersedes the
  Python-driver part of #61's tooling plan for terrain import; full
  design promoted to cx doc **docs.architecture-gen-v1**).*
  Two moves, decided together:
  (a) **`/api/geo/*` on scene-api**, following the `/api/fence` pattern
  (server owns the scene; no more Python→stdio→HTTP detour):
  `POST /api/geo/terrain` `{lat, lon, mode: tile|area, zoom?,
  samples?, span_m?, provider?, parent?, name?}` → fetch via
  scene-geo, build node in-place, return `{node_id, size_m, zoom,
  dem_zoom, samples, attribution, provider}`; `GET /api/geo/providers`
  (registry: id, serves, key needed, attribution);
  `GET /api/geo/attribution` (all geo data in the scene). Fetch + mesh
  build happen before the scene lock is taken; cache
  (`GET|DELETE /api/geo/cache`) deferred to phase 2. MCP
  `get_terrain`/`get_terrain_area` stay as thin wrappers over the same
  scene-geo call, gaining optional `provider`.
  (b) **Recipe files as source of truth on disk** (the "generate on the
  fly from structures on disc" decision, option B): per-project
  `work/<project>/recipe.scene` (runfile, below), schema
  `surfaces → structures` —
  surfaces (terrain, boundaries) each contain structures (fences,
  buildings), optionally grouped. Naming: containers are `surfaces`,
  NOT `surface_features` (collision with `SpatialFeature`, which stays
  reserved for the fix/attach/bear/… planes). Structure nodes carry
  part info verbatim: `material {kind, spec, treatment}` + `features`
  (same shape as SpatialFeature, round-trips via extras today) + a NEW
  `joins` array pairing planes across parts: `{mine: "attach.lining",
  to: ["lining-wall-north", "support.edge-3"]}` — joins as data, not
  proximity, giving validate_scene (#7) set-operation checks (every
  support edge claimed by some attach face). Surfaces may be
  cross-referenced by structures spanning them (`surface_refs`),
  containment is primary-parent + refs, never exclusive. Layered GLBs
  fall out (one per surface, edits rewrite only that layer — option A
  shape). Deterministic regeneration: sorted keys, stable ordering of
  ids and tile fetches so recipe diffs don't churn. Load path:
  recipe.json → scene-core arena → GLB export (artifact); edits
  mutate the scene then serialize back to recipe; `scene_id` stays the
  join key. `tools/mcp-terrain.py` shrinks to a curl of
  `/api/geo/terrain` (stdio bridge deleted); `tools/geo/<provider>/`
  scripts (#61) keep their narrow job: batch/offline fetches, keyed
  providers, vector GeoJSON — pushing results over HTTP, no stdio.
  Deferred explicitly: buffer-level GLB patching (option D), tile-
  pyramid streaming (option E, only if 25 km+ spans become routine).
  **Runfile (`recipe.scene`, not .json):** a tiny parser wraps JSON
  rather than abusing pure JSON — line 1 shebang
  `#!/usr/bin/env -S cargo run -q -p scene-recipe --` (recipe is its
  own build command; cargo finds the workspace from the recipe's dir;
  zero install; swap the line for a built binary path later if
  cold-start annoys), optional `//` comments, then the JSON body
  (`surfaces → structures`). The parser lives in the new tiny bin
  crate `scene-recipe` and is shared by all loaders (project load,
  /api/geo) — one implementation. **Generation semantics — clear and
  regenerate, React-style:** `render(recipe) → scene` is a pure
  function; a run clears all recipe-owned nodes and rebuilds in
  deterministic order — idempotent, identical GLB bytes on repeat
  runs. Hand-built content is either in the recipe or not recipe-owned
  (outside generation scope). Deferred, not now: reconciliation —
  `scene_id` as React's key, preserving node identity across re-renders
  so viewers keep selection/context. Thin over the same core ops as
  `/api/geo/terrain` (parse → fetch missing geo layers → arena → GLB
  export → atomic rename; no second implementation). Flags after `--`:
  default = clear + regenerate; `--check` validate + drift report, no
  writes; `--refresh` force geo refetch; `--print` canonical
  normalized recipe to stdout (defines the canonical form for clean
  git diffs).  **Recursion, transforms, CAD groupings:** recipe nodes
  are recursive exactly like the scene tree — `type` = group | box |
  cylinder | plane | corrugated | wedge | extrude | inst | imported,
  arbitrary `children` nesting, part/features/joins only on
  part-carrying nodes. Transforms are TRS in parent-local space,
  composed down the tree (world = product); features are local-space
  planes, so the materials.md local conventions (stud length along Y,
  90 mm face normal to Z, …) ride per part type and joins stay valid
  when an assembly moves. Constraints carry over: `scale` legal only
  on group/imported nodes — parametric variation is parameter change
  (CAD-family style), never scale; **mirror is not scale −1** — a
  `mirror: true` flag baked at generation (flip geometry/handedness +
  flip feature normal/u), since negative scale is rejected by the core
  guard and would invert winding. `inst` = deterministic CAD pattern
  expansion of one definition by stable id: linear (`along`/`step`) or
  polar (`axis`/`angle`/`around`), ids `id@0…id@n` in index order so
  joins can address individual instances (`"to": ["stud-bay@3",
  "fix.head"]`); glTF shared-geometry instancing deferred — expanded
  copies are fine at our sizes. Deliberately not taken from CAD:
  sketch-constraint solvers, parametric dependency graphs,
  history-based modeling — recipe stays declarative; `validate_scene`
  (#7) is the closest thing to a solver, and a real constraint engine
  would plug in above the recipe, not inside it.
  Acceptance: `/api/geo/terrain` imports a demo AOI into a project
  with recipe round-trip (recipe → GLB → recipe identical); a
  two-structure scene with a `joins` pairing exports to GLB and
  round-trips; executing `./recipe.scene` on a fresh checkout builds
  the project's GLB with no other tooling; running it twice produces
  byte-identical GLB; `--check` and `--print` work; mcp-terrain.py
  works as a bare curl; no stdio bridge code remains.
- [x] 63. **Viewer rename: viewer2 → viewer, viewer3 → bevy-viewer.**
  *Done 2026-10-25 (reconciliation of the installs checkout with origin;
  same change as be30e289 on the nursery checkout).* The Svelte SPA
  `viewer2/` becomes `viewer/` (the older no-build viewer was retired
  2026-10-18). All `/viewer2/` URL paths, localStorage keys
  (`viewer.settings`, `viewer.camera`), PWA manifest names, test
  harness URLs and doc references updated; `/` redirects to `/viewer/`.
  The bevy wasm bundle path `/viewer3/` becomes `/bevy-viewer/`
  (scene-api routes, tools/build-bevy-viewer.sh, staging dir).
  Preceded on this checkout by: theme matching the web viewer's CSS,
  and the merge bringing in the guided-segmentation/gen-v1 line.
- [ ] 64. **bevy-viewer reaches feature parity with the web viewer,
  then the web viewer is retired.** *Planned 2026-10-25 (decision:
  supersedes "viewer2 stays default").* The bevy viewer (native + wasm)
  gains the web viewer's behaviours — keyboard transform modal (G/R/S),
  annotations + photo-cam frusta, boundaries/fences + envelope,
  georef modal + terrain drape, dimension guides, visibility/solo,
  scan UI flow — and keeps the web-matched visual language (see
  docs/bevy-viewer.md Style). Acceptance: a user moving from the web
  viewer to bevy-viewer finds the same controls and the same look;
  cutover checklist (PWA, settings migration, redirects) executed;
  web viewer kept recoverable in git history.
