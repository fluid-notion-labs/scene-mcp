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

- [ ] 5. **Parametric scale guard** ◀ HERE — dimensions are baked into vertices, so
  node scale must stay identity for parametric nodes; `set_transform` happily
  accepts scale on a box node today. Reject (or document loudly) scale on
  parametric nodes. (review issue #4)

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

- [ ] 11. **M5 — Cloudflare.** TypeScript Worker exposing remote MCP
  (Agents SDK / streamable HTTP), GLBs in R2, catalogue/node index in D1,
  core logic as wasm or a TS port (decide then), auth before anything is
  public.
