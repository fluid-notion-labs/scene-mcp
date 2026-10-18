# csgrs spike — findings

Result of the spike described in [spike-csg-plan.md](spike-csg-plan.md).
Code: `spike/csg/` (gitignored scratch — vendored source in `spike/csg/csgrs-src`,
demo in `src/main.rs`, checks in `verify.py`, outputs in `out/*.stl`).
All demos **passed 11/11 verification checks** (bbox, exact volume, arc-radius
sampling, watertightness at f32 bit precision).

## Verdict: adopt, with a usage discipline

csgrs (git main, 0.23.0) produces correct, watertight geometry for both use
cases. But the 3D boolean layer is fragile at *degenerate contacts* and slow in
debug builds. The winning workflow avoids most 3D booleans:

1. **Do 2D booleans at the curve level, then extrude once.**
   `CurveRegion2::boolean_region(&other, BooleanOp::*)` is public and exact.
   The full bed (4 curved corner pockets + 2 side pockets) took **4.3 s in a
   debug build** via 2D booleans + single extrusion; the same shape via 3D
   booleans took **238 s** and kept hitting predicate failures.
2. **Cutters must fully penetrate, never sit flush.** A cutter face coplanar
   with a target face yields open seams (closed=false) and, at the extreme,
   degenerate triangles the strict STL writer rejects.
3. **No tangencies.** Cutter surfaces tangent to target faces (cusp points)
   trigger `PredicateUndecided { "polygon support-plane parallelism" }`. Give
   arcs and boxes transversal crossings only.

## Axis conventions (probe output)

- `cuboid(w, l, h)`: min corner at origin, **Z-up** (w=X, l=Y, h=Z).
- `cylinder(r, h, segs)`: axis Z, base at z=0, centered in X/Y.
- scene-mcp is Y-up metres: glTF export maps csgrs `(x, y, z) → (x, z, -y)`.

## Results

| demo | tris | closed | time (debug) | time (release) |
|---|---|---|---|---|
| rail-single-miter (45° end cut, extruded-triangle wedge) | 24 | yes | 30 ms | **2.8 ms** |
| rail-pocket-jaw (45° entry ∪ cup cylinder → concave jaw) | 224 | yes | 59 s | **8.6 s** |
| bed-corner-pocket (2D: rect − arc cutter, extruded) | 76 | yes | 1.1 s | **122 ms** |
| bed-side-pocket (2D: rect − circle, extruded) | 72 | yes | 0.8 s | **107 ms** |
| bed-all-pockets (2D: 4 corners + 2 sides, one extrusion) | 316 | yes* | 4.3 s | **570 ms** |

\* `is_closed_manifold()` reported false on the 2D-extruded beds, but bit-exact
edge analysis of the exported STLs shows **zero** non-manifold edges (every
edge used exactly twice, opposite windings) — the Rust check is stricter/quirky
on 2D-boolean-sourced geometry; the geometry itself is watertight.

Volumes verified exactly: miter rail = `1.2·0.1·0.06 − 0.1²/2·0.06`.

## Pitfalls hit (in order)

1. **Repo size**: git clone is ~1–2 GB (nearly all `crates/comparisons`);
   sparse-checkout of `src` + the 19 referenced crates (`crates/*` workspace
   glob, hidden path deps `hypersdf→hypervoxel`, `examples/` referenced from
   Cargo.toml) is ~208 MB and builds standalone.
2. **Manifest demands**: root package needs `examples/` present or Cargo fails
   to parse; nested workspace `hypervoxel` must be excluded but its path deps
   materialised.
3. **STL writer is strict**: `to_stl_binary` rejects any triangle degenerate
   after f32 projection — thin slivers from near-tangent boolean contacts
   abort the export. Geometry fixes (oversized cutters) resolved it; no fudge
   factor available.
4. **Degenerate contacts in 3D booleans**: exact coplanar butt joint →
   `SurfaceArrangementFailed { "constraint cavity contains no crossed
   triangles" }`; near-parallel cylinder facets vs bed faces →
   `PredicateUndecided`. Both avoided by the 2D-first workflow.
5. **`is_closed_manifold()` false-negatives** on watertight output (above).
6. **`Real` is an exact rational engine** (hyperreal): `to_f64_lossy()` for
   display; Debug output is unusable noise. Builds are heavy: `-j 2` needed on
   15 GB machines (full debug build ~4 min at -j 2 once cached; the dependency
   build itself took ~3 h wall including registry fetch and OOM retries).

## Integration path for scene-mcp

- New primitive ops on the roadmap map cleanly:
  - *profile extrude* primitive = `curve::rectangle/circle/right_triangle` →
    2D booleans → `curve::try_extrude` (covers the bed, brackets, gussets).
  - *angle cuts / miters* = extruded wedge (`right_triangle`) difference.
  - *pocket jaws* = cylinder-union-wedge difference (3D) or 2D arc subtraction.
- The 2D-first workflow suggests a **"sketch → extrude" pipeline** for
  scene-mcp rather than exposing raw 3D booleans: agents author plan-view
  outlines with cutouts, then extrude. Matches how the pool table bed actually
  got built (chamfer wedges as 3D approximations).
- Keep `hypermesh`/`hyperlattice`/`hypercurve` as direct deps (path or git) —
  needed for `MeshContext`, `Real`, `BooleanOp`.

## Environment notes

- Rust 1.98.1 ≥ MSRV 1.95.0 ✓. Edition 2024 upstream; spike crate stays 2021.
- Machine: 15 GB RAM — build with `-j 2` (debug, cold) / `-j 4` (warm cache).
- Vendored at `spike/csg/csgrs-src` (gitignored): re-clone with
  `git clone --depth 1 --filter=blob:none --sparse` + sparse-checkout of
  `src examples` + `crates/{hypercurve,hyperlattice,hyperlimit,hypermesh,
  hyperphysics,hyperreal,hypertri,hypermesh,hyperbrep,hypercircuit,hyperdrc,
  hyperevolution,hypergraphics,hyperpack,hyperparts,hyperpath,hypersdf,
  hypersolve,hypervoxel}` (19 crates; NOT `comparisons`).
