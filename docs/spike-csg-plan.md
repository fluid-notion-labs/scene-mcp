# csgrs spike — plan

Validate [csgrs](https://github.com/tamsys/csgrs) (Constructive Solid Geometry
in Rust, real `f64`, no wasm/Rapier deps needed for geometry) as the geometry
kernel for scene-mcp primitives, using two concrete pool-table use cases as
the test drive.

## Why

scene-mcp currently authors models by hand-rolled mesh math (triangles
pushed straight into glTF). CSG would let agents express "cut the rail end
at 45°, round the pocket" declaratively instead of computing vertex loops.
This spike answers: does csgrs build, what are the axis conventions, and can
it produce the two shapes we actually need, verified numerically?

## Setup

- Vendored source: `spike/csg/csgrs-src` (v0.23.0, sparse clone — `src` +
  the 7 `hyper*` workspace crates). `spike/` is gitignored: scratch only.
- Probe: `csgrs-src/src/main.rs` prints bounding boxes of a cuboid and a
  cylinder → pins down axis conventions (csgrs is Z-up; scene-mcp is Y-up —
  glTF export needs the conversion mapped).
- Build: `cargo build -j 2` (debug, laptop-safe memory).

## Use case 1 — rail angles (first real use case)

Pool-table rails need angled ends where they meet at pockets (the current
model approximates these with straight boxes). Demo in the spike binary:

1. Single rail end cut: cuboid rail minus a rotated cuboid (angled cut
   plane, 45° pocket jaw).
2. Mitered corner: two rails unioned at 90°, both ends mitered 45° so the
   joint closes cleanly.

Verification: parse the STL in Python, assert bounding box and that cut
vertices lie on the expected angled plane (within tolerance).

## Use case 2 — pocket curves

The bed currently approximates pocket cutouts with 45° chamfer wedges.
CSG demo:

1. Corner pocket: bed slab minus (cylinder ∪ throat box) — straight jaws
   flowing into a curved back, the classic corner-pocket opening.
2. Side pocket: slab edge minus a half-cylinder (semicircular cutout).

Verification: STL vertices on the pocket back lie on the arc radius from
the cup centre within tolerance; triangle counts sane.

## Deliverables

- `spike/csg/out/*.stl` for rail-angle + pocket demos
- Findings (build, API quirks, axis conventions, timings) appended to
  `spike/csg/NOTES.md`
- Decision recorded in `research/scene-mcp/README.md` (parent repo): adopt,
  adapt, or reject.

## Non-goals

- Viewer/MCP integration — kernel validation only this spike.
- Exact pool-table dimensions — proportions suffice.
