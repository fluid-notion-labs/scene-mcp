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
```

Layering rule: `scene-core` has no I/O and no MCP types; it compiles for
`wasm32-unknown-unknown` so a later Cloudflare Workers deployment can reuse
the model crate (`rmcp` itself is not expected to run in Workers — the
Worker would own transport). `scene-gltf` owns all glTF knowledge;
`scene-mcp` owns transport and the tool surface.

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
  (default 32), `Plane { width, depth }`, or `Imported { mesh }` for
  foreign geometry, which is preserved verbatim but not editable in v0.
  Dimensions are baked into vertices by `Primitive::mesh()`; node scale is
  expected to stay identity for parametric nodes.
- **`PartInfo`** — `part_id` (stable identity), optional `category`, `sku`,
  `supplier`, `nominal_dimensions` (l/w/h in metres, as-sold size), `unit`
  ("each", "lm", "m2", "sheet"), `quantity` (per-node count for the BOM),
  `notes`.
- **Transforms** — `glam`-backed TRS: translation `[x,y,z]`, rotation
  quaternion `[x,y,z,w]`, scale.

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

`Scene` exposes checked operations: `add_group`, `add_primitive`, `rename`,
`set_transform`, `set_part_info`, `reparent` (cycle-checked — the target may
not be inside the moved subtree, covering self-reparent), `remove_subtree`,
`get_tree` (recursive `TreeNode` summaries), and `bill_of_materials`
(aggregates `PartInfo` over a subtree by `part_id`, summing quantities,
deterministic sort). Parent validation, cycle checks, and BOM aggregation
all live in core; the MCP layer is a thin façade.

## GLB serialization (`scene-gltf`)

**Export** (`export_glb`): builds a `gltf-json::Root` plus one binary
buffer. Each node becomes a glTF node with TRS; meshed nodes reference
accessors into the binary chunk (POSITION/NORMAL/INDEX, 4-byte-aligned
buffer views, min/max computed for POSITION). Then hand-rolled GLB chunk
writing: `glTF` magic, JSON chunk (`0x4E4F534A`), BIN chunk (`0x004E4942`).

Node `extras` carry:

| key         | content                                                    |
|-------------|------------------------------------------------------------|
| `scene_id`  | stable node id (restored id, else current arena id)        |
| `part`      | full `PartInfo` (serde JSON)                               |
| `primitive` | parametric dimensions, e.g. `{kind:"box",size:[...]}`       |

**Import** (`import_glb`): parses with the read-oriented `gltf` crate
(GLB with embedded blob only — external-buffer `.gltf` is rejected in v0).
Own exports round trip fully: names, hierarchy, part metadata, `scene_id`,
and parametric dimensions are all restored. Foreign GLBs (e.g. Blender
exports) import as `Primitive::Imported` opaque meshes hanging off the new
scene root — visible and BOM-inert, but not editable.

## MCP surface (`scene-mcp`)

`rmcp` 3.5 stdio server. One tool per core operation (schemas generated
from serde+`schemars` param types), plus the tree as a resource:

- **Scene lifecycle** — `scene_new(path)`, `scene_save()`, `scene_open(path)`
- **Inspection** — `list_objects(filter?)`, `get_tree()`, `get_node(id)`
  and the `scene://tree` resource
- **Authoring** — `create_group(name, parent?)`,
  `add_primitive(kind, dimensions, name, parent?, position?)`,
  `set_transform(id, translation?/rotation?/scale?)`, `rename(id, name)`,
  `reparent(id, parent?)` (refuses cycles), `delete(id)`
- **Parts** — `set_part_info(id, fields)`, `bill_of_materials(root?)`
- **Serialization** — `export_glb(path?)`, `import_glb(path, parent?)`

`scene_new`/`scene_open` accept arbitrary filesystem paths — fine for local
stdio use, flagged for the M5 Cloudflare/auth milestone.

Tool handlers hold the `Scene` behind a `Mutex`; tools return both compact
text (name#id, indented tree — greppable and cheap in LLM context) and JSON.

## Repository layout

```
crates/scene-core/   arena tree, transforms, primitives, part info (no I/O)
crates/scene-gltf/   GLB import/export, extras mapping
crates/scene-mcp/    rmcp stdio server, tool handlers
workflows/           workflow packs (M3.5)
fixtures/            sample GLBs incl. Blender-authored (M2 acceptance)
tests/               integration tests
research/            design review
```

## Milestone status

M0–M2 done (stdio server, core arena tree, GLB round trip incl. opaque
Blender imports). Next: M3 (authoring-grade tooling, first workflow pack),
M3.5 (`validate_scene`), M4 (parts catalogue), M5 (Cloudflare).

The mesh generators (`MeshData`) guarantee one normal triple per position
triple and CCW-from-outside winding on every triangle; both properties are
asserted by tests in `scene-core/src/mesh.rs` and at the GLB level in
`round_trip.rs`. Historical note: the first version violated both (cap
normals, inverted winding on cylinder sides and four box faces) — fixed and
regression-tested.

Remaining known issues and trade-offs are tracked in
`research/2026-10-09-review.md`.
