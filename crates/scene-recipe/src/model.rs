//! Recipe model — schema v1.
//!
//! Top-level organising principle: **surfaces contain structures**. A site
//! is organized around surfaces (terrain, boundary, water, road); everything
//! built is contained in / attached to one, with grouping inside.
//!
//! Structure nodes are **semantic**: types like `wall`, `post`, `roof`,
//! `roof-beam`, `roof-arch`, `colorbond` expand deterministically at
//! generation into primitives + parts, with default features (fix/attach/
//! bear planes per `docs/materials.md` §1–2) that explicit `features` in
//! the recipe extend or override. Raw primitive types (`box`, `cylinder`,
//! `plane`, `corrugated`, `wedge`, `extrude`, `imported`) remain available
//! for anything the semantic vocabulary doesn't cover.
//!
//! The recipe serializes the single-parent arena tree (recursion = the
//! scene tree, nothing more). `SpatialFeature` stays reserved for the
//! per-part plane regions — surfaces here are named `surfaces`, never
//! `surface_features`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Map;

/// Schema version of the recipe file format.
pub const RECIPE_VERSION: u32 = 1;

/// A recipe: the serialised source of truth for one project's generated
/// scene. Rendered by `render()` into a scene-core `Scene`, then exported
/// as the GLB artifact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Recipe {
    /// Schema version. This build reads and writes v1.
    #[serde(default = "default_version")]
    pub version: u32,
    /// Named parameters as authored: literals (numbers, strings, booleans)
    /// or `="…"` expressions with arithmetic over other parameters. Values
    /// here are the source of truth — node fields reference them by name
    /// (`"height": "=wall_height"`) and the parser substitutes resolved
    /// values before typed deserialization, so this table round-trips
    /// verbatim while nodes carry concrete numbers. See `params.rs`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, serde_json::Value>,
    /// The site's surfaces, in authored order (render order is stable).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<Surface>,
    /// The build envelope: a voxel-grid-aligned region of the site,
    /// selected in the voxels view. Exposes the first built-in parameters
    /// (`envelope_width`, `envelope_height`, …) to the params table and
    /// node fields. Optional; see `params.rs` for the built-in names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub envelope: Option<Envelope>,
}

fn default_version() -> u32 {
    RECIPE_VERSION
}

/// A voxel-aligned build envelope: the region of the site recipes build
/// in. Corners are world metres (the terrain frame); `voxel` is the grid
/// edge the selection was made at (100/150 mm are the intended sizes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Envelope {
    /// Voxel edge length in metres (e.g. 0.1, 0.15).
    pub voxel: f32,
    /// Region minimum corner [x, y, z], world metres.
    pub min: [f32; 3],
    /// Region maximum corner [x, y, z], world metres (exclusive edge).
    pub max: [f32; 3],
}

impl Recipe {
    /// Convenience constructor for tests and tools.
    pub fn new(surfaces: Vec<Surface>) -> Self {
        Recipe { version: RECIPE_VERSION, params: Map::new(), envelope: None, surfaces }
    }
}

/// One surface of the site: a geo/terrain-ish container that structures
/// attach to. `id` is stable and becomes the join key across renders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Surface {
    /// Stable identity, e.g. "terrain-site". Unique across the recipe.
    pub id: String,
    /// What kind of surface this is.
    pub kind: SurfaceKind,
    /// Kind-specific parameters (provider/lat/lon/span for terrain;
    /// segments for boundary, ...). Kept open: validated by the surface
    /// builder, not the schema.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, serde_json::Value>,
    /// Surface-scoped derived parameters. Expressions may reference the
    /// top-level params and envelope built-ins; resolved values are in
    /// scope for the surface's whole subtree (structures included). The
    /// table round-trips verbatim, like the top-level `params`. See
    /// `params.rs`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub derive: Map<String, serde_json::Value>,
    /// Attribution string for geo-derived data; travels with the layer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    /// Structures built on this surface, in authored order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structures: Vec<Node>,
    /// Other surfaces this surface's structures span (containment is
    /// primary-parent + refs, never exclusive).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surface_refs: Vec<String>,
}

/// Kind of a surface. Kept closed: new kinds are deliberate additions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SurfaceKind {
    /// Terrain (DEM-derived mesh; geo params: provider, lat/lon or area).
    Terrain,
    /// Property/lot lines (`segments` — what /api/boundaries edits).
    Boundary,
    /// Water body (dam, river; fetch/mesh params TBD).
    Water,
    /// Road / driveway surface (params TBD).
    Road,
}

/// One node in a structure tree. Containers are `type: "group"`; part
/// information, features, joins and instancing ride on any node but only
/// make sense on part-carrying ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Node {
    /// Node type: a primitive, a semantic structure, or `group`.
    #[serde(rename = "type")]
    pub node_type: NodeType,
    /// Stable id within the surface, e.g. "wall-north". Instance copies
    /// address as "id@0".."id@n".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Display name; defaults to the id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Parent-local TRS. Transforms compose down the tree; world is the
    /// product. Features are local-space planes, so assemblies stay valid
    /// when moved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform: Option<TransformSpec>,
    /// Nested children (groups and part-carrying nodes alike).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    /// Part metadata (identity, BOM, material). Structure types supply a
    /// default; explicit values override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<PartSpec>,
    /// Explicit features on this node's part; extends the type's defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<FeatureSpec>,
    /// Join pairings: `mine` is a feature id on this node, `to` entries
    /// address other nodes ("lining-wall-north"), instances
    /// ("stud-bay@3") or their features ("stud-bay@3.fix.head").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<JoinSpec>,
    /// Deterministic pattern expansion: replicate this node `count` times
    /// (linear or polar), ids "id@0".."id@n" in index order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inst: Option<InstSpec>,
    /// Mirror the subtree at generation: flip geometry handedness and each
    /// feature's normal/u. Never implemented as negative scale (the core
    /// guard rejects that and it would invert winding).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mirror: Option<bool>,
    /// Type-specific parameters (flattened: size, radius, height, ...).
    #[serde(flatten)]
    pub params: Params,
}

/// Node types: raw primitives plus the semantic structure vocabulary.
/// Structure types expand at generation (task 2); primitives map 1:1 onto
/// scene-core primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum NodeType {
    /// Pure container; children compose down its transform. The only node
    /// type (with `imported`) allowed non-unit scale.
    Group,
    // --- raw primitives (map 1:1 onto scene-core primitives) ---
    /// Axis-aligned box, full extents metres (`size`).
    Box,
    /// Cylinder standing on XZ, height along Y (`radius`, `height`,
    /// `segments` default 32).
    Cylinder,
    /// Flat rectangle on XZ, normal +Y (`width`, `depth`).
    Plane,
    /// Corrugated metal sheet — Custom Orb profile (`width`, `length`,
    /// `thickness` peak-to-peak).
    Corrugated,
    /// Right-triangle prism (`size`; cross-section in XZ, extruded along Y).
    Wedge,
    /// Sketch → extrude: 2D profile in XZ (DXF-style bulge vertices),
    /// extruded along Y via csgrs (`profile`).
    Extrude,
    /// Opaque imported geometry; preserved verbatim, not parametric.
    Imported,
    // --- semantic structures (expand at generation; defaults from
    //     docs/materials.md) ---
    /// Timber/steel stud wall: bottom+top plates, studs at `stud_spacing`
    /// (default 0.45), `thickness` (default 0.09). Features: `bear` on
    /// plate tops, `fix` faces per stud, `attach.lining` inner face.
    Wall,
    /// Vertical post (`section` w×d, default 0.09×0.09; `height`).
    /// Features: `attach` faces on the sides, `bear` on top.
    Post,
    /// Roof plane assembly (`span` along slope, `length` ridge run,
    /// `pitch` degrees). Features: `attach.sheeting` top face, `bear`
    /// batten lines. Origin convention: the group origin sits at the
    /// LOW eave (wall-plate height), the slope rises toward +Z over
    /// `span`; place with the transform at the low wall's top.
    Roof,
    /// Straight roof beam: `span`, `section` (w×d, default 0.24×0.045
    /// LVL). Features: `bear` where roof members seat, `fix` at ends.
    RoofBeam,
    /// Arched roof beam: `span` (chord), `rise`, `length`, `section`.
    /// Same feature conventions as roof-beam, curved via csgrs.
    RoofArch,
    /// Colorbond sheeting run (`sheet` profile id, `cover` metres,
    /// `length`, `bmt`). Material MetalSheet "… BMT Colorbond"; features:
    /// `fix` at corrugation crests, `attach` to battens/purlins.
    Colorbond,
}

impl NodeType {
    /// True for node types that carry parametric geometry (scale is
    /// rejected on them by the core guard; resize via parameters).
    pub fn is_parametric(self) -> bool {
        !matches!(self, NodeType::Group | NodeType::Imported)
    }

    /// True for semantic structure types that expand into children at
    /// generation.
    pub fn is_structure(self) -> bool {
        matches!(
            self,
            NodeType::Wall
                | NodeType::Post
                | NodeType::Roof
                | NodeType::RoofBeam
                | NodeType::RoofArch
                | NodeType::Colorbond
        )
    }
}

/// Parent-local TRS in recipe shorthand: `t` translation metres,
/// `r` rotation quaternion `[x, y, z, w]`, `s` scale (only meaningful on
/// group/imported nodes — the core guard rejects parametric scale).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub struct TransformSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s: Option<[f32; 3]>,
}

/// Type-specific parameters. All optional; required ones are checked per
/// node type (`check.rs`), and structure types apply defaults from
/// `docs/materials.md` conventions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub struct Params {
    // --- primitives ---
    /// Full extents [x, y, z] metres (box, wedge).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 3]>,
    /// Cylinder radius metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Height along Y metres (cylinder; wall/post reuse it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    /// Cylinder radial segments (default 32).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segments: Option<u32>,
    /// Width along X metres (plane, corrugated, roof, colorbond).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    /// Depth along Z metres (plane).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<f32>,
    /// Length metres (corrugated; roof ridge run; wall length).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<f32>,
    /// Thickness metres — shared: corrugated peak-to-peak profile depth;
    /// wall framing thickness (default 0.09).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thickness: Option<f32>,
    /// Extrude profile (outline/holes in XZ with bulge arcs, height).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileSpec>,
    // --- semantic structures ---
    /// Span metres (roof: slope width; roof-beam/roof-arch: chord).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<f32>,
    /// Roof pitch degrees (default 22.5 for Perth practice).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f32>,
    /// Arch rise metres above the chord (roof-arch).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rise: Option<f32>,
    /// Cross-section [width, depth] metres (post, roof-beam, roof-arch).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<[f32; 2]>,
    /// Stud spacing metres (wall, default 0.45).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stud_spacing: Option<f32>,
    /// Colorbond profile id: "custom-orb" | "trimdek" | "klip-lok".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// Wall exterior cladding: colorbond profile id. When set, the wall
    /// expansion adds a vertical-sheet colorbond run against the outer
    /// face (local −Z, the `attach.ext` side).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cladding: Option<String>,
    /// Colorbond cover width metres (default 0.762 custom-orb).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<f32>,
    /// Base metal thickness (default 0.42).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bmt: Option<f32>,
}

/// Extrude profile: contours in the XZ plane as DXF-style bulge vertices
/// `[x, z, bulge]` (bulge = tan(θ/4) for the arc leaving the vertex, 0 =
/// straight), extruded along Y (`height`), centred on origin. Mirrors
/// scene-core's `SketchProfile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProfileSpec {
    /// Outer contour, counter-clockwise in plan view.
    pub outline: Vec<[f32; 3]>,
    /// Hole contours (same format), subtracted from the outline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<[f32; 3]>>,
    /// Extrusion height along +Y metres.
    pub height: f32,
}

/// Part metadata; mirrors scene-core's `PartInfo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PartSpec {
    /// Stable identity, e.g. "stud-90x45-mgp10".
    pub part_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supplier: Option<String>,
    /// As-sold size [l, w, h] metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nominal: Option<[f32; 3]>,
    /// Unit of sale: "each" | "lm" | "m2" | "sheet".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Count for this node in a bill of materials (default 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialSpec>,
    /// Short display text rendered by the viewer on the part itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Material reference; mirrors scene-core's `Material`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MaterialSpec {
    /// Family, e.g. "timber", "metal-sheet", "fibre-cement" (see
    /// docs/materials.md; kebab-case or camelCase both accepted).
    pub kind: String,
    /// As-sold designation, e.g. "MGP10", "0.42 BMT Colorbond".
    pub spec: String,
    /// Treatment/finish, e.g. "H2F", "galvanised".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub treatment: Option<String>,
}

/// A semantic plane region on the part's local space; mirrors
/// scene-core's `SpatialFeature` (u stored, v = normal × u derived).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureSpec {
    /// Stable identity within the part, e.g. "fix.head".
    pub id: String,
    /// Semantic role: fix | attach | bear | support | seal | align | service.
    pub role: String,
    /// Centre of the plane, local metres.
    pub origin: [f32; 3],
    /// Unit normal (the plane's facing), local axes.
    pub normal: [f32; 3],
    /// Unit width axis, local axes.
    pub u: [f32; 3],
    /// [width, height] along u/v, metres.
    pub size: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Fastener/fix spacing in millimetres, for validation checks (#7).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spacing_mm: Option<f64>,
}

/// A join pairing: which feature of this part mates with which feature of
/// which other part. Pure data — checked geometrically by validate_scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JoinSpec {
    /// Feature id on this node's part, e.g. "attach.lining".
    pub mine: String,
    /// Targets: other node ids ("lining-wall-north"), instances
    /// ("stud-bay@3"), or node-qualified feature ids
    /// ("stud-bay@3.fix.head").
    pub to: Vec<String>,
}

/// Deterministic pattern expansion of one node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InstSpec {
    /// Definition id this node instances (deferred: cross-references; for
    /// now `inst` always expands the node it is attached to).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    /// Number of instances (≥ 1). Copies get ids "id@0".."id@n".
    pub count: u32,
    /// Linear mode: unit direction of the step (local space).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub along: Option<[f32; 3]>,
    /// Linear mode: step distance metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f32>,
    /// Polar mode: rotation axis (local space).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis: Option<[f32; 3]>,
    /// Polar mode: angle between instances, degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<f32>,
    /// Polar mode: centre point of rotation (local space).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub around: Option<[f32; 3]>,
}
