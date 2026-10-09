# scene-mcp — agent working notes

Lightweight Blender-like 3D scene server over MCP: AI authors models via
typed tools; models stored as glTF/GLB. Milestone plan and rationale in the
research doc `research/scene-mcp/README.md` (parent explorations repo).
What is actually built: `docs/architecture.md`. Known issues:
`research/2026-10-09-review.md`.

Dev:

```
cargo test --workspace
cargo run -p scene-mcp        # stdio MCP server
```

## Doc workflow

Two living documents with distinct jobs — keep them in sync with code:

- **`features.md`** is the feature queue. It is *append-only, check-off,
  move the cursor*:
  1. New ideas get appended to the bottom of the Queue, one entry per
     feature: checkbox, sequence number, one-line description, acceptance
     criteria, milestone tag if it belongs to one.
  2. Slots are ordered by implementation order — slot an entry into place
     only *before* work starts. Once the cursor passes an item, don't
     reorder above it.
  3. Work strictly top-down from the cursor (`◀ HERE`).
  4. On completion: check the box, move the cursor down, keep the entry
     (it becomes the record that the feature shipped).
- **`docs/architecture.md`** is the living description of what is built.
  Update it *when implementing a feature that changes* the data model,
  id scheme, extras mapping, tool surface, or crate layering — not after
  the fact. It reflects reality, never the plan.
- **README.md** Status/Milestone lines track the coarse milestone position
  only (M0–M5); detail lives in the two docs above.
- **Research doc** (`research/scene-mcp/README.md`, parent repo): update
  only for decisions, not implementation progress.
