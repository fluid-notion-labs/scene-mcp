# scene-mcp

Lightweight, Blender-like 3D scene server exposed over MCP: an AI authoring
models and structure via typed tools. Models are glTF/GLB trees with group
nodes, parametric primitives, and per-node part metadata.

Belongs to the research doc at `research/scene-mcp/README.md` in the parent
explorations repo (which symlinks this directory as `research/scene-mcp/scene-mcp`).

## Docs

- `features.md` — feature queue; the cursor marks current position.
- `docs/architecture.md` — what is actually built: data model, id/extras
  scheme, GLB serialization flow, tool surface.
- `research/2026-10-09-review.md` — design review with known issues.

## Layout

- `crates/scene-core/` — arena scene tree, transforms, parametric primitives, part info. No I/O, no MCP types (wasm-friendly for the later Cloudflare path).
- `crates/scene-gltf/` — GLB import/export, `extras` mapping. (stub, M2)
- `crates/scene-mcp/` — `rmcp` stdio MCP server with the authoring tool surface.
- `workflows/` — workflow packs (M3.5).
- `fixtures/`, `tests/` — sample GLBs and integration tests.
- `docs/` — architecture documentation.

## Status

M0–M2 done:
- 16 MCP tools live over stdio (rmcp 3.5), scene tree as a resource (`scene://tree`).
- `scene-core`: arena tree, TRS transforms, box/cylinder/plane meshes, reparent cycle check, BOM aggregation, serde round trips. Builds for `wasm32-unknown-unknown`.
- `scene-gltf`: GLB export (gltf-json + binary buffer) and import. Own exports round trip with names, hierarchy, part metadata, stable ids (`extras.scene_id`) and parametric dimensions; foreign GLBs import as opaque meshes.

Verified end to end over a scripted MCP session: scene_new → create_group → add_primitive → set_part_info → bill_of_materials → export_glb → scene_open.

Next: M3 (workflow-grade authoring — first workflow pack), M3.5 (validate_scene), M4 (parts catalogue).

## Dev

```
cargo test -p scene-core
cargo run -p scene-mcp   # stdio MCP server
```
