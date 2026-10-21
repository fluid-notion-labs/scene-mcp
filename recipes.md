# Recipes

A `recipe.scene` file is the source of truth for a project; the GLB is a
build artifact. See `docs/architecture.md` → "Recipe pipeline" for the
mechanics. This document catalogs the parts a recipe can be built from —
**simple parts** (single structures and primitives the renderer expands)
and **composite parts** (multi-part assemblies, planned).

A recipe runs itself:

```
#!/usr/bin/env -S cargo run -q -p scene-recipe --
./recipe.scene          # builds ./recipe.glb (atomic rename)
./recipe.scene --check  # validate + drift + join report, no writes
./recipe.scene --print  # canonical normalized recipe
```

Common rules:

- Every node may carry `transform` (`t` translation meters, `r`
  quaternion `[x,y,z,w]`, `s` scale — scale only on groups/imported).
- `part` overrides merge over generated defaults; `features` add
  (same id replaces); `joins` pair features across parts and are
  validated geometrically (`--check`).
- `mirror: true` mirrors content (never negative scale); `inst`
  duplicates with ids `id@0…id@n` (linear `along`/`step`, polar
  `axis`/`angle`/`around`).

---

# Parameters

A top-level `params` table defines named values; any field in the recipe
that takes a number, string, or boolean can reference one by name instead
of hard-coding it. Names are `snake_case` (kebab-case would collide with
the minus operator).

```json
"params": {
  "wall_height": 2.4,
  "overhang": 0.2,
  "cladding_height": "=wall_height + overhang",
  "sheet": "custom-orb"
},
"structures": [
  { "type": "wall", "id": "wall-north",
    "length": 6.0, "height": "=wall_height" },
  { "type": "colorbond", "id": "sheeting",
    "length": 6.0, "sheet": "=sheet" }
]
```

Rules:

- A **literal** value (number, string, boolean) is used as-is.
- An **expression** value starts with `=`: arithmetic `+ - * /` with
  parentheses and unary minus over other parameters, e.g.
  `"=wall_height + overhang"`, `"=(span / 2) * pitch_factor"`.
  Arithmetic requires numeric parameters; unknown names and dependency
  cycles are parse errors.
- A **reference** anywhere in the recipe (node params, `transform.t`,
  surface params, inside arrays) is a string starting with `=`:
  - bare name (`"=wall_height"`) → the parameter's value, any type;
  - expression (`"=wall_height / 2"`) → computed number.
- Derived parameters may reference other derived parameters; resolution
  is lazy and cycles are reported with the chain (`a → b → a`).
- The `params` tables are the source of truth: canonical output (`--print`)
  keeps **all** `="…"` references — node fields included — and normalizes
  only the params tables. Editing a parameter value (in the file or via
  the API) re-resolves the whole tree on the next load.
- Parameter values may be **self-describing** for editors: a metadata
  object `{value, min, max, step, options, label, unit}` — numeric
  `min/max/step` give sliders, `options` gives a chooser (the value must
  be one of them). Plain scalars and `="…"` expressions work as before;
  metadata entries evaluate their inner `value`.
- The API exposes editable parameters at `GET /api/projects/params`
  (resolved values + metadata, derived entries flagged) and updates one
  value at `POST /api/projects/params` (derived entries are read-only;
  range and options are enforced server-side).

Use parameters for anything you would tune interactively (heights,
spacings, profile choice); the viewer's param editing and the voxel
envelope section build on this table.

## Derived child parameters

A surface may carry its own `derive` table: parameters **scoped to that
surface**, defined against the outer scope (top-level `params` plus the
envelope built-ins). This is where per-surface derivation lives — e.g. a
stud wall's height implying the cladding height it carries:

```json
{
  "params": { "wall_height": 2.5, "overhang": 0.3 },
  "surfaces": [{
    "id": "lot",
    "kind": "boundary",
    "derive": {
      "cladding_height": "=wall_height + overhang",
      "stud_pitch": "=cladding_height / 2"
    },
    "structures": [
      { "type": "post", "id": "p1", "height": "=cladding_height" }
    ]
  }]
}
```

- The same expression rules apply; derived entries may reference each
  other and chain within the surface.
- Surface scope **extends** the outer scope: shadowing a top-level
  parameter or an `envelope_*` built-in is an error.
- `derive` is only allowed directly on a surface — on anything else it
  would be dropped by the typed model, so it is rejected at parse time.
- Like the top-level table, each `derive` table round-trips verbatim in
  `--print` output; the surface's node fields print resolved.

---

# Envelope

The optional top-level `envelope` records the build envelope: a
voxel-aligned region of the site selected in the viewer's voxels view
(select a voxel region at 100/150 mm). It is the source of the recipe's
**built-in parameters** — the first params, available to the table and
node fields without being written down:

| built-in | meaning |
|---|---|
| `envelope_voxel` | voxel edge the selection was made at (m) |
| `envelope_x0/y0/z0` | region minimum corner (m, world frame) |
| `envelope_x1/y1/z1` | region maximum corner (m) |
| `envelope_width` | x extent (m) |
| `envelope_depth` | z extent (m) |
| `envelope_height` | y extent (m) |

```json
"envelope": { "voxel": 0.1, "min": [2.0, 0.0, 3.0], "max": [8.0, 3.0, 9.0] },
"params": { "wall_len": "=envelope_width", "post_h": "=envelope_height + 0.25" }
```

Rules:

- Corners are world metres, same frame the terrain sits in; the region
  is axis-aligned (it comes from a voxel grid selection).
- `envelope_*` names are reserved: the authored `params` table may not
  shadow them.
- `--print` keeps the envelope verbatim; built-ins are recomputed on
  every load, so canonical form stays a fixed point (node references
  preserved — see Parameters).
- `--check` validates the box (positive voxel, min below max per axis).
- The renderer does not clip structures to the envelope (yet) — it is
  a parameter source and record of intent; the viewer draws it as a
  ghost box.

---

# Simple parts

## wall

A timber stud wall frame: bottom and top plates plus studs.

| param | default | notes |
|---|---|---|
| `length` | required | meters, along local X (centered on origin) |
| `height` | required | meters, total including plates |
| `thickness` | `0.09` | frame depth along local Z |
| `stud_spacing` | `0.45` | stud centers, meters |
| `cladding` | — | colorbond profile (`"custom-orb"` etc.): adds a vertical-sheet run against the outer face (local −Z) |

Generates: bottom plate + top plate (90×45 flat), studs (90×45, rotated
so the 90 mm face takes lining) at `spacing` centers, end studs flush.

Features per stud: `fix.head`, `fix.foot`, `attach.lining` (inner face),
`attach.ext` (outer face), `bear.head`, `bear.foot`, `align.gauge`.
Plates: `fix`, `attach` on the stud-seating face.

## post

| param | default | notes |
|---|---|---|
| `height` | required | meters |
| `section` | `[0.09, 0.09]` | `[w, d]` meters |

Features: `bear.head` (top), `fix.foot` (bottom), `attach` on all four
sides.

## roof (skillion)

A single-slope roof plane — no ridge, so no ridge cap.

| param | default | notes |
|---|---|---|
| `span` | required | meters, horizontal run the slope rises over |
| `length` | required | meters, along local X (the ridge run) |
| `pitch` | `22.5` | degrees |
| `thickness` | `0.02` | sheeting plane thickness |
| `sheet` | — | colorbond profile: renders the roof as a corrugated deck (sheets lap across the run, corrugations down the slope) instead of a plain slab |

Placement: **the group origin sits at the low eave** (wall-plate height);
the slope rises toward +Z over `span`. Features: `attach.sheeting` (top
face, for fasteners), `bear` (bottom, where it lands on plates/beams).

## roof-beam

| param | default | notes |
|---|---|---|
| `span` | required | meters, beam length along local X |
| `section` | `[0.045, 0.24]` | `[w, d]` — LVL |

Features: `bear` both ends (≥100 mm bearing), `fix` ends, `attach.top`
(roof plane seats here).

## roof-arch

Curved roof member: parabola profile extruded to the section width,
stood upright (spans horizontal, rises to the peak).

| param | default | notes |
|---|---|---|
| `span` | required | meters, horizontal |
| `rise` | required | meters, peak height above springing |
| `section` | `[0.045, 0.24]` | `[w, d]` |

Features: `bear` at both springings.

## colorbond

Corrugated steel sheeting run (roof or fence cladding). Lays flat by
default: width along X (across the run), length along Z (down-slope /
up the fence), so **a fence needs a rotation to stand up** (rotate −90°
about X, lift by half the sheet length).

| param | default | notes |
|---|---|---|
| `length` | required | meters, along the sheet |
| `width` | — | total run width; if > `cover`, generates multiple sheets |
| `sheet` | `custom-orb` | profile: `custom-orb`, `trimdek`, `klip-lok` |
| `cover` | `0.762` | effective sheet cover, meters |
| `bmt` | `0.42` | base metal thickness (0.42 BMT) |

Features per sheet: `fix` (crest fasteners, 300 mm spacing to
battens/purlins). Part: `colorbond-<profile>-<bmt>`, unit m².

## Primitives

| type | required params | notes |
|---|---|---|
| `group` | — | container; scale allowed here |
| `box` | `size [l,w,h]` | axis-aligned, centered |
| `cylinder` | `radius`, `height` | Y axis |
| `plane` | `size [w,h]` | flat, XZ |
| `corrugated` | `width`, `length`, `thickness` | raw sheet (colorbond without defaults) |
| `wedge` | `size`, `depth` | asymmetric — bakes under mirror |
| `extrude` | `rise`, profile | 2D profile swept (roof-arch uses this) |
| `imported` | — | mesh data node (terrain, scans); no params |

---

# Composite parts (planned)

Multi-part assemblies the renderer will expand into simple parts with
generated joins between them. Status tracked in the task list
("Gen v1 follow-up: recipe corrections + test recipe suite").

## skillion shed

The baseline: 4 clad walls + skillion roof bearing on the walls +
colorbond fence + boundary. Exists today as the demo
(`crates/tests/shed.recipe.scene`); becomes a composite when the two
corrections land: walls carry the outer-wall (cladding) feature, roof
joins to each wall's top plate.

Variants: **capped shed** (gable roof: two planes + ridge capping —
drives `roof-gable`), **carport** (posts + roof, no walls),
**lean-to** (skillion against a taller host wall),
**farm shed** (large span, multi-bay posts + roof).

## patio

Attached skillion over posts: rafters/beams from a host wall out over
posts, roof sheeting, no cladding anywhere. Tests: roof leaning on an
existing wall (join to host wall), posts bearing the low edge, no
enclosure.

## pergola

Posts + beams + battens, no sheeting — tests the frame-only case
(roof-beam-like members without a roof plane above).

## fence run

Already working: a `colorbond` node with `width` > `cover` (multi-sheet)
rotated upright. Part of the suite as `fence-run`.

## shed with door

Drives **wall openings**: the wall expansion gains openings (door/window
gaps with lintels/jacks). Not started.

## boundary + terrain

No structures — exercises the surface layer alone: AOI terrain import
(`POST /api/projects/geo/terrain` writes the surface into the recipe)
plus boundary segments. Part of the suite as `boundary-terrain`.
