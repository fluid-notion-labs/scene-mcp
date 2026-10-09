# scene-mcp

Lightweight, Blender-like 3D scene server exposed over MCP: an AI authoring
models and structure via typed tools. Models are glTF/GLB trees with group
nodes, parametric primitives, and per-node part metadata.

Belongs to the research doc at `research/scene-mcp/README.md` (symlinked there
as `research/scene-mcp/scene-mcp`).

## Layout

- `crates/scene-core/` — arena scene tree, transforms, parametric primitives, part info. No I/O, no MCP types (wasm-friendly for the later Cloudflare path).
- `crates/scene-gltf/` — GLB import/export, `extras` mapping. (stub, M2)
- `crates/scene-mcp/` — `rmcp` stdio MCP server with the authoring tool surface.
- `workflows/` — workflow packs (M3.5).
- `fixtures/` — sample GLBs.

## Status

M0 (rmcp stdio ping) and M1 (core arena tree, transforms, reparent cycle
check, BOM, wasm build check) done. M2 (GLB round trip) next.

## Dev

```
cargo test -p scene-core
cargo run -p scene-mcp   # stdio MCP server
```
