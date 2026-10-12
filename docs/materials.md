# Materials & spatial features (design)

**Status: materials (#20) and spatial features (#21) shipped.** Sections 1–2
below are implemented in `crates/scene-core/src/material.rs` and
`feature.rs` (implementation notes in `docs/architecture.md`); §3 remains
the seed for the parts catalogue (#10, not built).

Two concepts, both extensions of the existing `PartInfo` data model:

- **Material** — what a part is made of: a `kind` (timber, steel,
  fibre-cement, …) plus a `spec` (grade, thickness/BMT, R-value, treatment).
  One material covers many part geometries: "MGP10 pine 90×45" is a material;
  the stud, plate and nogging cut from it are parts.
- **Spatial feature** — a small oriented **plane region** attached to a part
  that carries meaning a naked box doesn't: where to nail, what face gets
  lining, where a sheet edge must land, where to keep clear. A feature is a
  rectangle in the part's local space with a semantic role — never rendered
  as part of the solid geometry, only as viewer overlays / validation rules.

Scope note: everything below is documented; only rows marked **primitive ✅**
get built now (assemblable from the existing `Box` / `Plane` / `Cylinder`
primitives). Rows marked **deferred** need meshes, profiles, or per-unit
geometry — catalogue entries exist, geometry doesn't.

---

## 1. Data model

```rust
struct Material {
    kind: MaterialKind,     // Timber, Steel, FibreCement, Plasterboard,
                            // Insulation, Membrane, Concrete, Masonry,
                            // MetalSheet, AAC, WoodPanel, Plastic, Glass
    spec: String,           // "MGP10", "0.42 BMT Colorbond", "R2.5 glasswool"
    treatment: Option<String>, // "H2F", "galvanised", "fire-rated"
}

struct SpatialFeature {
    id: String,             // "fix.head", "attach.lining", "align.gauge"
    role: FeatureRole,      // see vocabulary below
    // Rectangle in the node's local space:
    origin: [f32; 3],       // centre of the plane, local metres
    normal: [f32; 3],       // unit normal (plane's facing)
    u: [f32; 3],            // local width axis (orthogonalised on input)
                            // v is derived as normal × u — never stored,
                            // so the basis can't skew
    size: [f32; 2],         // [width, height] along u/v
    note: Option<String>,   // "2 skew nails", setbacks, etc.
    spacing_mm: Option<f64>, // fastener spacing, for validate_scene (#7)
}
```

`FeatureRole` — deliberately small vocabulary; more roles can be added later
but each one earns its place by being checkable by `validate_scene` (#7):

| role       | meaning                                            | example check |
|------------|----------------------------------------------------|---------------|
| `fix`      | fasteners go here                                  | nail centres ≤ max spacing |
| `attach`   | another part fastens/bonds to this face            | lining face exists under every sheet edge |
| `bear`     | load-transfer / seating surface                    | stud end bears fully on plate; lintel end bearing ≥ 100 mm |
| `support`  | an edge/void here must be backed by another part   | sheet edge lands on a stud or nogging |
| `seal`     | junction to be sealed/gapped/taped                 | sheet joint taped; perimeter gap sealed |
| `align`    | setting-out reference                              | studs at 450 mm centres |
| `service`  | keep-clear / routing zone                          | no penetration in the middle third of a stud |

## 2. Framing spatial features (the important 5–6)

For timber/steel wall framing almost everything that matters reduces to a
handful of planes. Working set for a **stud** (90×45, local: length along Y,
90 mm face normal to Z, 45 mm edge normal to X):

| # | feature id      | role     | plane                                            | meta |
|---|-----------------|----------|--------------------------------------------------|------|
| 1 | `fix.head`      | `fix`    | top end face (90×45)                             | 2 skew nails |
| 2 | `fix.foot`      | `fix`    | bottom end face (90×45)                          | 2 skew nails |
| 3 | `attach.lining` | `attach` | one broad 90×L face (interior side)              | lining/cladding fix spacing |
| 4 | `attach.ext`    | `attach` | other broad 90×L face (exterior side)            | wrap + cladding |
| 5 | `bear`          | `bear`   | both end faces (same plane as fix, different meaning) | full bearing on plates |
| 6 | `align.gauge`   | `align`  | narrow vertical strip at the 90 mm face centreline | 450/600 centres |

Notes:

- `bear` and the two `fix` features share geometry with different roles —
  that's fine; roles are semantic, planes can overlap.
- The **plate** gets: `fix` (nail rows along its length, ≤ 300 mm centres /
  ≤ 450 at joints), `attach.top` (truss/joist seat), `align.gauge` (the stud
  centre line it sets out), `support` (under every stud).
- The **nogging/blocking** gets: `support` (sheet-edge backing between studs),
  `fix` (end nail zones into stud sides).
- The **lintel** gets: `bear` (end bearing ≥ 100 mm onto trimmer/jack studs),
  `fix` (fastening to jack studs), `attach` (bottom face takes lining /
  top face takes roof load path).
- **Sheets** (plasterboard, cladding panels): `fix` perimeter + field nail
  rows, `support` (long/short edges must land on framing), `seal` (joints).
- **Steel studs** reuse the same features — `fix` becomes screw/self-driller
  centres, `bear` stays nominal (steel frames behave the same geometrically).

## 3. Material list — Australia / WA residential

Environment context baked into the list: Perth is **NCC climate zone 5**
(mild, hot dry summers); **termite-prone region** → treated timber or
termite management required; **brick veneer and double brick dominate WA
walls**; Colorbond roofing dominates; slabs are concrete on ground. Framing
standard AS 1684 (timber), AS/NRZ 4600 (cold-formed steel); lining AS 2589.

### 3.1 Structural timber framing

| material                          | typical specs (AU)                                   | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Seasoned pine framing (MGP10/MGP12) | 90×45 studs, 90×35 plates/noggings, 70×35 battens, 140/190/240×45 beams | boxes | default WA framing (Wespine plantation pine); stress grades MGP10/12, F5/F7/F8 |
| ✅ Treated pine (H2 / H2F)         | same sizes, blue/green tint                          | boxes     | termite zones; H2F = frame+truss treatment |
| ✅ Hardwood framing (F7/F8/F14)    | 70×35, 90×45, larger                                 | boxes     | seasoned hardwood; WA heritage stock is jarrah/karri |
| ✅ LVL (hySPAN-type)               | 75–300 deep × 35/45/63 thick, long lengths           | boxes     | lintels, beams, Garage door headers |
| ✅ Glulam (GL8–GL18)               | 90–400 deep sections                                 | boxes     | exposed beams |
| ✅ I-joist (hyJOIST-type)          | flanges 45×63 LVL + OSB web, 200–400 deep            | composite boxes (flange+web) | floor/roof joists |
| ✅ Roof trusses (prefab)           | 90×35 / 70×35 chords + webs                          | composite boxes | chord+web recipe; gang-nail plates deferred (thin planes OK) |
| ✅ Gang-nail / nail plates        | 1.0 mm galv steel, toothed                           | thin planes | represent as plane on truss joint |
| ✅ Loop straps / hurricane ties   | 30×0.8 galv strip                                    | thin planes | stud→plate→truss tie-down |
| ⬜ M10/M12 bolts, structural screws | M10/M12, counts                                     | deferred  | fixings — BOM only, no geometry needed (or tiny cylinders if we ever bother) |
| ⬜ Joist hangers, framing anchors | various galv                                         | deferred  | |

### 3.2 Cold-formed steel framing

| material                          | typical specs                                        | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Steel wall studs (TRUECORE-type)| 92 mm (or 75) lipped C, 0.75/0.95/1.15/1.20 BMT      | boxes (simplified channel) | G550/G500 steel; render as box, channel profile deferred |
| ✅ Steel track (head/bottom)      | 92/94 mm U-track, same BMTs                          | boxes     | |
| ✅ Steel ceiling battens (top-hat/furring) | 28×64 top-hat, 0.75/1.15 BMT; 28 mm furring channel 0.5/0.75 BMT | boxes | |
| ✅ Steel roof battens             | 40×40 or top-hat, 0.8–1.2 BMT                        | boxes     | |
| ✅ Z/C purlins                    | 100–300 deep, 1.0–3.0 BMT                            | boxes (simplified) | sheds, larger roofs |
| ✅ Boxspan / steel floor joists   | rolled chord + web, 150–400 deep                     | composite boxes | |
| ✅ Structural steel (SHS/CHS, UB/UC, PFC) | 100×100 SHS, 150 UB, PFC channels            | boxes/cylinders (simplified) | render profile as bounding box; true profiles deferred |

### 3.3 External cladding

| material                          | typical specs                                        | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Fibre-cement weatherboards (Linea/HardiePlank-type) | 9 mm thick, cover 180/230/300; 3000 length | planes/boxes per board | scyon/hardie; nail or screw to studs |
| ✅ Fibre-cement sheets (HardieFlex-type) | 1190/1200 × 2400–3000, 4.5/6/7.5/9 mm         | planes    | sheet cladding; 9 mm = bracing-capable |
| ✅ Fibre-cement panel (EasyLap-type) | 1190 × 2400 × 9 mm                                 | planes    | |
| ✅ Profiled fibre-cement (Axon-type) | 1190 wide, 9 mm, 133/400 grooves                   | planes    | grooves deferred — flat panel with joint lines |
| ✅ Timber weatherboards (bevel-back) | 20 mm, 170–230 cover, WRC or finger-jointed pine   | planes/boxes | |
| ✅ Weathertex / reconstituted timber weatherboards | 9.5 mm, 204 cover                       | planes    | |
| ⬜ Brick veneer skin              | 230×110×76 bricks + 10 mm mortar joints              | deferred (single bricks) | WA dominant; approximate as a thin wall slab with brick material — per-brick geometry deferred |
| ⬜ Double brick / cavity brick    | same brick, two skins                                | deferred  | very Perth; slab approximations same as veneer |
| ✅ Render on masonry / bagged finish | 10–20 mm render coat                               | surface on a slab box | no geometry of its own — a finish property |
| ✅ AAC panels (Hebel-type)        | 75/100 mm × 600 × 2400 PowerPanel                    | boxes     | lightweight masonry substitute |
| ✅ Colorbond wall cladding (Custom Orb / Trimdek) | 0.42/0.47 BMT, 762/840 cover            | planes    | corrugation profile deferred — flat plane with material kind MetalSheet |
| ✅ External insulation/finish systems (EIFS) | foam board + render                        | boxes + surface | |
| ⬜ Metal facade / architectural panels | various                                          | deferred  | |

### 3.4 Roofing

| material                          | typical specs                                        | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Colorbond sheeting (Corrugated/Trimdek/Klip-Lok) | 0.42/0.47/0.55 BMT, cover 762/840/700 | planes   | profile deferred; WA default roofing |
| ✅ Sarking / roof blanket (Anticon-type) | foil-faced blanket, 60–100 mm                  | planes    | condensation + R-value |
| ⬜ Concrete roof tiles (Bristile-type) | ~240×415 tile, laid at 450 batten gauge          | deferred (per-tile) | represent roof as plane; battens are boxes |
| ⬜ Terracotta tiles                | similar                                              | deferred  | |
| ✅ Fascia (Colorbond cover or timber) | 230 mm capping fascia                             | planes/boxes | |
| ✅ Gutters (quad / half-round) + downpipes | 115×75 quad; 90 PVC downpipe                 | boxes / cylinders (simplified) | true gutter profile deferred |
| ✅ Ridge capping / flashings / barges | bent Colorbond, ~0.55 BMT                         | boxes (simplified) | |
| ✅ Valley gutters                  | ~0.55 BMT steel                                      | planes    | |

### 3.5 Insulation & membranes

| material                          | typical specs (zone 5 practice)                      | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Ceiling batts (glasswool / polyester / earthwool) | R4.0–R7.0 (R6.0 typical), thickness matches joist space | boxes filling the cavity | NCC 2022 CZ5 ceiling R5.1-class; verify current DTS values |
| ✅ External-wall batts            | R2.0–R2.5 in 90 mm cavity                            | boxes between studs | wall system R3.3-class with wrap + air gap |
| ✅ Reflective foil wall wrap / sarking | single/double-sided foil, flame-retardant grades | planes on the exterior stud face | also the `attach.ext` surface for cladding |
| ✅ Foam board (EPS / XPS / PIR)   | 25–100 mm sheets                                     | boxes     | continuous insulation, slab edge |
| ✅ Acoustic batts                 | R2.5–R4.0 denser product                             | boxes     | Soundcheck plasterboard's partner |
| ✅ Under-floor / slab-edge insulation | R1.5–R2.0                                        | boxes     | less common in Perth |
| ⬜ Liquid waterproofing membranes (wet areas) | brush/roller coats                       | surface-only | a `seal` feature region, not geometry |

### 3.6 Plasterboard & wall lining (internal)

| material                          | typical specs                                        | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Plasterboard 10 mm (ceiling)   | 1200/1350 × 2400–3000                                | planes/boxes | ceiling sheet |
| ✅ Plasterboard 13 mm (wall)      | same sheet sizes                                     | planes/boxes | wall sheet; AS 2589 |
| ✅ Wet-area plasterboard (WR)     | 13 mm, green/teal                                    | planes/boxes | bathrooms/laundries |
| ✅ Fire-rated plasterboard (FRL)  | 13/16/25 mm                                          | planes/boxes | Firecheck-type, party/garage walls |
| ✅ Acoustic plasterboard           | 13 mm densified (Soundcheck-type)                    | planes/boxes | |
| ✅ Plasterboard cornice (BC 55/90) | 55/75/90 mm face                                     | deferred (extrusion) — approximated as thin box strip | |
| ✅ Plaster (basecoat/topcoat) + paper tape | coats over joints                           | surface-only | `seal` feature regions |
| ✅ Stud adhesive / construction adhesive | beads                                          | surface-only | `fix` alternative to nails |
| ✅ T&G timber lining (VJ boards)  | 12×86 pine, 150/200 covers                           | composite boxes per board or single panel | feature walls, ceilings |
| ✅ Plywood lining / bracing ply   | 7/9.5/12 mm F8 structural ply, 2400×1200             | planes    | bracing element + lining |
| ✅ Skirtings / architraves        | 67–140 × 12 MDF/timber profiles                      | thin boxes (profile deferred) | |

### 3.7 Concrete & masonry

| material                          | typical specs                                        | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Slab on ground (waffle/raft)   | 100 mm slab + integral beams, N12 mesh, 40 MPa       | boxes (slab = box, beams = boxes) | WA default; AS 2870 |
| ✅ Strip / pad footings           | 300 wide × 300 deep strips; pads                     | boxes     | |
| ✅ Reinforcement mesh / bars (SL72-type) | SL72/82/92 sheets; N12 bars                   | planes / cylinders (simplified) | represented as a plane in the slab or cylinder bars |
| ✅ Concrete columns/pads           | various                                              | boxes/cylinders | |
| ⬜ Bricks (per unit)              | 230×110×76 + 10 mm joints                            | deferred  | veneer/double-brick skins approximated as slabs (see 3.3) |
| ⬜ Concrete blocks (per unit)     | 390×190×140/190                                      | deferred  | same approach — skin as slab |
| ✅ Lintels over openings (steel angle / block lintel) | 75×75 angle, block lintels       | boxes     | |

### 3.8 Floors, ceilings, misc

| material                          | typical specs                                        | geometry | notes |
|-----------------------------------|------------------------------------------------------|----------|-------|
| ✅ Particleboard flooring (yellow tongue) | 19/22 mm, 3600×1200/900 sheets               | planes    | tongued-and-grooved; joints deferred |
| ✅ Timber floorboards (jarrah/engineered) | 19×128 strip, or engineered overlays         | planes    | WA traditional finish |
| ✅ Fibre-cement / tile underlay   | 6–9 mm                                               | planes    | wet-area floors |
| ✅ Sub-floor piers/stumps          | brick piers or steel posts                           | boxes/cylinders | raised floors (older WA housing) |
| ⬜ Tiles (floor/wall, per unit)    | 300×300 etc.                                        | deferred  | floor as plane with tile material |
| ✅ Windows/doors (opening + frame) | rough opening boxes + frame boxes; glass = plane     | boxes + planes | real units imported as GLB later |
| ✅ Electrical/plumbing rough-in (documented only) | conduit cylinders, cable runs         | cylinders (easy) | low priority; mostly `service` keep-clear features on framing |

Legend: ✅ = buildable now from primitives; ⬜ = deferred (needs per-unit
geometry, profiles, or is surface-only).

## 4. How this maps onto the existing model

- `Material` becomes an optional field on `PartInfo` (next to `category`),
  serialised into the `part` extras blob on export — no new glTF surface.
- `SpatialFeature`s go in a `features: Vec<SpatialFeature>` on `PartInfo`,
  also inside the `part` extras blob. The viewer parses `extras.part` and
  renders features as translucent role-coloured plane overlays with edge
  outlines, toggled by the 📋 Features button.
- Tools: `set_part_features` (full replace, validated) and
  `get_part_features` (text table + JSON) shipped; `set_part_info`
  preserves existing features. `validate_scene` (#7) will read them:
  studs at 450 centres via `align.gauge`, sheet support via `support`,
  bearing via `bear`.
- The material list above (§3) is the seed for the parts catalogue (#10) —
  every ✅ row becomes catalogue entries with AU sizes as defaults
  (2400×1200 sheets, 90×45 MGP10 studs, R6.0 ceiling batts).
- Explicitly **not** part of this design: colours/pbr textures beyond a
  per-material tint, per-unit brick/tile meshes, profiled sheet geometry.
  Those revisit after M3.
