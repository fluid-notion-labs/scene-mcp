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

# Simple parts

## wall

A timber stud wall frame: bottom and top plates plus studs. **The frame
is its own thing — cladding is separate and lays on it** via the wall's
outer-wall feature (planned, see corrections).

| param | default | notes |
|---|---|---|
| `length` | required | meters, along local X (centered on origin) |
| `height` | required | meters, total including plates |
| `thickness` | `0.09` | frame depth along local Z |
| `stud_spacing` | `0.45` | stud centers, meters |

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
