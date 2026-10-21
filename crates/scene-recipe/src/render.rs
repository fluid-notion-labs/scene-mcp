//! The renderer: `render(recipe) → scene`. A pure function from the recipe
//! onto scene-core's checked operations — the reconciler host in React
//! terms. Deterministic by construction: document-order traversal of the
//! expanded tree, fixed inst expansion, stable ids.
//!
//! Two phases:
//! 1. expand — semantic structures become concrete trees; inst nodes
//!    become id@i copies (`crate::structures::expand_structures`, `expand::expand_inst`)
//! 2. build — walk the expanded tree, calling core ops; mirror is baked
//!    along the way (transforms conjugated, geometry mirrored — never
//!    negative scale).

use std::collections::HashMap;

use glam::Vec3;
use scene_core::{Primitive, Scene, SpatialFeature, Transform};

use crate::model::{Node, NodeType, Recipe, Surface, SurfaceKind, TransformSpec};

/// Registries built during the walk, used to resolve joins afterwards.
#[derive(Default)]
struct Registry {
    /// Expanded node id → scene id ("wall@0", "wall-north.stud@3").
    id_nodes: HashMap<String, u32>,
    /// Expanded node id → its feature ids.
    id_features: HashMap<String, Vec<String>>,
    /// Nodes with joins: (node id, scene id, joins).
    pending_joins: Vec<(String, u32, Vec<crate::model::JoinSpec>)>,
}

/// Summary of a render run.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RenderReport {
    /// Surfaces processed (all).
    pub surfaces: usize,
    /// Scene nodes created under surfaces (excluding the root).
    pub nodes: usize,
    /// Boundaries written to the scene (from boundary surfaces).
    pub boundaries: usize,
    /// Join pairings written.
    pub joins: usize,
    /// Non-fatal notes (e.g. skipped kinds, attribution mismatches).
    pub warnings: Vec<String>,
}

/// Render a recipe into a scene (expected to be empty — the runfile path
/// builds a fresh scene; clear-and-regenerate reconciliation comes with
/// task 4.2).
pub fn render(recipe: &Recipe, scene: &mut Scene) -> Result<RenderReport, RenderError> {
    let mut report = RenderReport { surfaces: recipe.surfaces.len(), ..Default::default() };
    let mut registry = Registry::default();

    for surface in &recipe.surfaces {
        render_surface(surface, scene, &mut report, &mut registry)?;
    }

    // Resolve joins now that every node and feature is registered.
    let mut join_errors = Vec::new();
    for (source_id, scene_id, joins) in &registry.pending_joins {
        let mut resolved = Vec::new();
        for join in joins {
            if !registry
                .id_features
                .get(source_id)
                .is_some_and(|fs| fs.iter().any(|f| f == &join.mine))
            {
                join_errors.push(format!(
                    "join: node {source_id:?} has no feature {:?} (mine)",
                    join.mine
                ));
            }
            for target in &join.to {
                if let Some(err) = check_target(target, &registry.id_nodes, &registry.id_features) {
                    join_errors.push(format!("join from {source_id:?}: {err}"));
                }
            }
            resolved.push(scene_core::Join { mine: join.mine.clone(), to: join.to.clone() });
        }
        if resolved.is_empty() {
            continue;
        }
        scene
            .set_joins(*scene_id, resolved)
            .map_err(|e| RenderError::Core(e.to_string()))?;
        report.joins += joins.len();
    }
    if !join_errors.is_empty() {
        return Err(RenderError::Validation(join_errors));
    }

    Ok(report)
}

/// Render one surface: its surface-level contribution (boundaries, terrain
/// fetch) plus the structural tree.
fn render_surface(
    surface: &Surface,
    scene: &mut Scene,
    report: &mut RenderReport,
    registry: &mut Registry,
) -> Result<(), RenderError> {
    match surface.kind {
        SurfaceKind::Boundary => render_boundary(surface, scene, report)?,
        SurfaceKind::Terrain => render_terrain(surface, scene, report)?,
        SurfaceKind::Water | SurfaceKind::Road => {
            report
                .warnings
                .push(format!("surface {:?}: kind {:?} not yet built (skipped)", surface.id, surface.kind));
        }
    }

    // Expand, then build.
    let concrete = crate::structures::expand_structures(&surface.structures)
        .map_err(|e| RenderError::Validation(vec![e]))?;
    let expanded = crate::expand::expand_inst(&concrete).map_err(|e| RenderError::Validation(vec![e]))?;

    for node in &expanded {
        build_node(node, None, scene, false, report, registry)?;
    }
    Ok(())
}

/// Boundary surface: `params.segments` (what /api/boundaries edits) →
/// `Scene.boundaries`. Segments append to any existing boundaries.
fn render_boundary(
    surface: &Surface,
    scene: &mut Scene,
    report: &mut RenderReport,
) -> Result<(), RenderError> {
    let Some(segments) = surface.params.get("segments") else {
        return Ok(()); // a boundary surface with no segments yet is fine
    };
    let segs = segments.as_array().ok_or_else(|| RenderError::Validation(vec![format!(
        "surface {:?}: params.segments must be an array", surface.id
    )]))?;
    let mut boundaries: Vec<scene_core::Boundary> = Vec::new();
    for (i, seg) in segs.iter().enumerate() {
        let id = seg
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}-seg{i}", surface.id));
        let label = seg.get("label").and_then(|v| v.as_str()).map(str::to_string);
        let points = seg
            .get("points")
            .and_then(|v| v.as_array())
            .ok_or_else(|| RenderError::Validation(vec![format!(
                "surface {:?}: segment {id:?} needs a points array", surface.id
            )]))?
            .iter()
            .map(|p| -> Result<[f64; 2], RenderError> {
                let arr = p.as_array().ok_or_else(|| RenderError::Validation(vec![format!(
                    "surface {:?}: segment {id:?} point must be [x, z]", surface.id
                )]))?;
                Ok([
                    arr.first().and_then(|v| v.as_f64()).unwrap_or(0.0),
                    arr.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0),
                ])
            })
            .collect::<Result<Vec<_>, _>>()?;
        boundaries.push(scene_core::Boundary { id, label, points });
    }
    report.boundaries += boundaries.len();
    scene.boundaries.extend(boundaries);
    Ok(())
}

/// Terrain surface: fetch via scene-geo (the same entry point the MCP
/// tools use) and attach as an imported, textured node with the
/// attribution riding part.notes.
fn render_terrain(
    surface: &Surface,
    scene: &mut Scene,
    report: &mut RenderReport,
) -> Result<(), RenderError> {
    let p = &surface.params;
    let lat = num(p, "lat")?;
    let lon = num(p, "lon")?;
    let mode = p.get("mode").and_then(|v| v.as_str()).unwrap_or("area");
    let name = p
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("terrain-{}", surface.id));

    let provider = p.get("provider").and_then(|v| v.as_str());
    let (mesh, texture, attribution, part_id) = match mode {
        "tile" => {
            let zoom = p.get("zoom").and_then(|v| v.as_u64()).unwrap_or(13) as u32;
            let samples = p.get("samples").and_then(|v| v.as_u64()).unwrap_or(128) as u32;
            let patch = scene_geo::fetch_terrain(lat, lon, zoom, samples, provider)
                .map_err(|e| RenderError::Geo(e.to_string()))?;
            let part_id = format!("terrain-z{}-x{}-y{}", patch.zoom, patch.tile_x, patch.tile_y);
            (patch.mesh, patch.texture, patch.attribution, part_id)
        }
        "area" => {
            let span = p.get("span_m").and_then(|v| v.as_f64()).unwrap_or(200.0);
            let zoom = p.get("zoom").and_then(|v| v.as_u64()).unwrap_or_else(|| scene_geo::default_area_zoom(lat, span) as u64) as u32;
            let samples = p.get("samples").and_then(|v| v.as_u64()).unwrap_or(256) as u32;
            let patch = scene_geo::fetch_terrain_area(lat, lon, span, zoom, samples, provider)
                .map_err(|e| RenderError::Geo(e.to_string()))?;
            let part_id = format!("terrain-area-z{}", patch.zoom);
            (patch.mesh, patch.texture, patch.attribution, part_id)
        }
        other => {
            return Err(RenderError::Validation(vec![format!(
                "surface {:?}: unknown terrain mode {other:?} (tile | area)", surface.id
            )]));
        }
    };

    let id = scene
        .add_primitive(
            &name,
            Primitive::Imported { mesh, texture: Some(texture) },
            None,
            Some(Transform::at(Vec3::ZERO)),
        )
        .map_err(core_err)?;
    scene
        .set_part_info(
            id,
            Some(scene_core::PartInfo {
                part_id,
                notes: Some(attribution.clone()),
                ..Default::default()
            }),
        )
        .map_err(core_err)?;
    if let Some(attr) = &surface.attribution
        && attr != &attribution
    {
        report.warnings.push(format!(
            "surface {:?}: attribution in recipe ({attr:?}) differs from provider ({attribution:?})",
            surface.id
        ));
    }
    report.nodes += 1;
    Ok(())
}

fn num(p: &serde_json::Map<String, serde_json::Value>, key: &str) -> Result<f64, RenderError> {
    p.get(key)
        .and_then(|v| v.as_f64())
        .ok_or_else(|| RenderError::Validation(vec![format!("terrain params need a numeric '{key}'")]))
}

/// Build one expanded node into the scene, registering ids and collecting
/// joins. `mirror_pending` reflects ancestor mirror state.
fn build_node(
    node: &Node,
    parent: Option<u32>,
    scene: &mut Scene,
    mirror_pending: bool,
    report: &mut RenderReport,
    registry: &mut Registry,
) -> Result<u32, RenderError> {
    let name = node
        .name
        .clone()
        .or_else(|| node.id.clone())
        .unwrap_or_else(|| format!("{:?}", node.node_type));
    // Mirror semantics: an ancestor's mirror applies to this node's own
    // placement (its transform lives in the mirrored parent frame); the
    // node's own `mirror` flag applies only to its content (own geometry
    // and the whole subtree below). XOR composes nested mirrors.
    let content_mirror = mirror_pending != node.mirror.unwrap_or(false);

    let mut transform = transform_of(&node.transform);
    if mirror_pending {
        bake_transform_mirror(&mut transform);
    }

    let scene_id = match &node.node_type {
        NodeType::Group => {
            let id = scene.add_group(&name, parent).map_err(core_err)?;
            // add_group has no transform parameter; set it explicitly so
            // group placement/scale (allowed on groups) is preserved.
            if transform != Transform::IDENTITY {
                scene.set_transform(id, transform).map_err(core_err)?;
            }
            id
        }
        NodeType::Box => add_prim(scene, &name, parent, prim_for(node)?, transform)?,
        NodeType::Cylinder => add_prim(scene, &name, parent, prim_for(node)?, transform)?,
        NodeType::Plane => add_prim(scene, &name, parent, prim_for(node)?, transform)?,
        NodeType::Corrugated => add_prim(scene, &name, parent, prim_for(node)?, transform)?,
        NodeType::Wedge | NodeType::Extrude => {
            let prim = prim_for(node)?;
            if content_mirror {
                // Asymmetric geometry: bake the mirror into the mesh and
                // attach it as an imported mesh (never negative scale).
                let mut mesh = prim.mesh();
                mesh.mirror_x();
                scene
                    .add_primitive(&name, Primitive::Imported { mesh, texture: None }, parent, Some(transform))
                    .map_err(core_err)?
            } else {
                add_prim(scene, &name, parent, prim, transform)?
            }
        }
        NodeType::Imported => {
            return Err(RenderError::Validation(vec![
                "recipe 'imported' nodes cannot be generated — imported geometry enters a scene via GLB import or terrain fetch, not the recipe".into(),
            ]));
        }
        // Semantic structures are expanded away before building.
        t => {
            return Err(RenderError::Validation(vec![format!(
                "internal: structure type {t:?} reached build unexpanded"
            )]));
        }
    };
    report.nodes += 1;

    // Part info.
    if let Some(part) = &node.part {
        let material = part
            .material
            .as_ref()
            .map(|m| {
                scene_core::MaterialKind::parse(&m.kind)
                    .ok_or_else(|| {
                        RenderError::Validation(vec![format!(
                            "node {name:?}: unknown material kind {:?} (see docs/materials.md)",
                            m.kind
                        )])
                    })
                    .map(|kind| scene_core::Material {
                        kind,
                        spec: m.spec.clone(),
                        treatment: m.treatment.clone(),
                    })
            })
            .transpose()?;
        scene
            .set_part_info(
                scene_id,
                Some(scene_core::PartInfo {
                    part_id: part.part_id.clone(),
                    category: part.category.clone(),
                    sku: part.sku.clone(),
                    supplier: part.supplier.clone(),
                    nominal_dimensions: part
                        .nominal
                        .map(|[l, w, h]| scene_core::part::NominalDimensions { l, w, h }),
                    unit: part.unit.clone(),
                    quantity: part.quantity.unwrap_or(1.0),
                    material,
                    label: part.label.clone(),
                    notes: part.notes.clone(),
                    features: Vec::new(),
                }),
            )
            .map_err(core_err)?;
    }

    // Features.
    if !node.features.is_empty() {
        let mut features = Vec::with_capacity(node.features.len());
        for f in &node.features {
            features.push(feature_of(f, &name)?);
        }
        if content_mirror {
            for f in &mut features {
                bake_feature_mirror(f);
            }
        }
        scene.set_part_features(scene_id, features).map_err(core_err)?;
    }

    // Children.
    for child in &node.children {
        build_node(child, Some(scene_id), scene, content_mirror, report, registry)?;
    }

    // Register id → scene id and feature ids; collect joins.
    if let Some(id) = &node.id {
        registry.id_nodes.insert(id.clone(), scene_id);
        registry
            .id_features
            .insert(id.clone(), node.features.iter().map(|f| f.id.clone()).collect());
        if !node.joins.is_empty() {
            registry.pending_joins.push((id.clone(), scene_id, node.joins.clone()));
        }
    }
    Ok(scene_id)
}

/// Primitive construction from a node's params, with per-type required
/// field errors.
fn prim_for(node: &Node) -> Result<Primitive, RenderError> {
    let p = &node.params;
    Ok(match node.node_type {
        NodeType::Box => Primitive::Box { size: req_size(node)? },
        NodeType::Wedge => Primitive::Wedge { size: req_size(node)? },
        NodeType::Cylinder => Primitive::Cylinder {
            radius: p.radius.ok_or_else(|| err_param(node, "radius"))?,
            height: p.height.ok_or_else(|| err_param(node, "height"))?,
            segments: p.segments.unwrap_or(32),
        },
        NodeType::Plane => Primitive::Plane {
            width: p.width.ok_or_else(|| err_param(node, "width"))?,
            depth: p.depth.ok_or_else(|| err_param(node, "depth"))?,
        },
        NodeType::Corrugated => Primitive::CorrugatedSheet {
            width: p.width.ok_or_else(|| err_param(node, "width"))?,
            length: p.length.ok_or_else(|| err_param(node, "length"))?,
            thickness: p.thickness.ok_or_else(|| err_param(node, "thickness"))?,
        },
        NodeType::Extrude => {
            let profile = p.profile.as_ref().ok_or_else(|| err_param(node, "profile"))?;
            Primitive::Extrude {
                profile: scene_core::primitive::SketchProfile {
                    outline: profile.outline.clone(),
                    holes: profile.holes.clone(),
                    height: profile.height,
                },
            }
        }
        t => return Err(RenderError::Validation(vec![format!(
            "internal: {t:?} has no primitive construction"
        )])),
    })
}

fn add_prim(
    scene: &mut Scene,
    name: &str,
    parent: Option<u32>,
    prim: Primitive,
    transform: Transform,
) -> Result<u32, RenderError> {
    scene.add_primitive(name, prim, parent, Some(transform)).map_err(core_err)
}

fn core_err(e: scene_core::SceneError) -> RenderError {
    RenderError::Core(e.to_string())
}

fn err_param(node: &Node, param: &str) -> RenderError {
    RenderError::Validation(vec![format!(
        "node {:?} (type {:?}) requires '{param}'",
        node.name.as_deref().or(node.id.as_deref()).unwrap_or("<unnamed>"),
        node.node_type
    )])
}

fn req_size(node: &Node) -> Result<[f32; 3], RenderError> {
    node.params.size.ok_or_else(|| err_param(node, "size"))
}

/// Recipe transform spec → core Transform (defaults: zero rotation /
/// identity; quaternion normalized).
fn transform_of(spec: &Option<TransformSpec>) -> Transform {
    let Some(spec) = spec else { return Transform::IDENTITY };
    let translation = spec.t.map(Vec3::from_array).unwrap_or(Vec3::ZERO);
    let rotation = spec
        .r
        .map(|r| glam::Quat::from_slice(&r).normalize())
        .unwrap_or(glam::Quat::IDENTITY);
    let scale = spec.s.map(Vec3::from_array).unwrap_or(Vec3::ONE);
    Transform { translation, rotation, scale }
}

/// Bake a pending mirror into a transform: x of the translation negates,
/// the rotation conjugates by the mirror (quaternion (x,y,z,w) →
/// (x,−y,z,w)). Geometry mirror is handled at the node.
fn bake_transform_mirror(t: &mut Transform) {
    t.translation.x = -t.translation.x;
    let q = t.rotation;
    t.rotation = glam::Quat::from_xyzw(q.x, -q.y, q.z, q.w);
}

/// Bake a pending mirror into a feature: origin/normal/u negate x (the
/// derived v axis flips sign with handedness, which leaves the region
/// set unchanged).
fn bake_feature_mirror(f: &mut SpatialFeature) {
    f.origin[0] = -f.origin[0];
    f.normal[0] = -f.normal[0];
    f.u[0] = -f.u[0];
}

fn feature_of(f: &crate::model::FeatureSpec, node_name: &str) -> Result<SpatialFeature, RenderError> {
    let role = scene_core::FeatureRole::parse(&f.role).ok_or_else(|| RenderError::Validation(vec![format!(
        "node {node_name:?}: feature {:?} has unknown role {:?}", f.id, f.role
    )]))?;
    SpatialFeature::new(&f.id, role, f.origin, f.normal, f.u, f.size, f.note.clone(), f.spacing_mm)
        .map_err(|e| RenderError::Validation(vec![format!("node {node_name:?}: feature {:?}: {e}", f.id)]))
}

/// Validate a join target address against the registry. Feature ids can
/// contain dots ("attach.x+"), and so can node ids — so every dot split
/// from the right is a candidate (node, feature) pair; any match passes.
fn check_target(
    target: &str,
    id_nodes: &HashMap<String, u32>,
    id_features: &HashMap<String, Vec<String>>,
) -> Option<String> {
    let mut near_miss: Option<String> = None;
    for (pos, _) in target.rmatch_indices('.') {
        let (prefix, feature) = (&target[..pos], &target[pos + 1..]);
        if id_nodes.contains_key(prefix) {
            if id_features
                .get(prefix)
                .is_some_and(|fs| fs.iter().any(|f| f == feature))
            {
                return None;
            }
            // Keep the most specific near-miss for the error message.
            near_miss.get_or_insert_with(|| format!(
                "target {target:?}: node {prefix:?} has no feature {feature:?}"
            ));
        }
    }
    if id_nodes.contains_key(target) {
        return None;
    }
    Some(near_miss.unwrap_or_else(|| {
        format!("target {target:?}: no node with that id (or id.feature) exists")
    }))
}

/// Errors from rendering: validation problems carry a list of messages.
#[derive(Debug, Clone, PartialEq)]
pub enum RenderError {
    /// Structurally invalid recipe (message list).
    Validation(Vec<String>),
    /// A core operation rejected a mutation.
    Core(String),
    /// A geo fetch failed.
    Geo(String),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::Validation(errors) => write!(
                f,
                "render validation failed:\n{}",
                errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n")
            ),
            RenderError::Core(e) => write!(f, "core operation failed: {e}"),
            RenderError::Geo(e) => write!(f, "geo fetch failed: {e}"),
        }
    }
}

impl std::error::Error for RenderError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{JoinSpec, MaterialSpec, NodeType, Params, PartSpec};

    fn post(id: &str, height: f32) -> Node {
        Node {
            node_type: NodeType::Post,
            id: Some(id.into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: Params { height: Some(height), ..Default::default() },
        }
    }

    fn recipe(nodes: Vec<Node>) -> Recipe {
        Recipe::new(vec![Surface {
            id: "site".into(),
            kind: SurfaceKind::Boundary,
            params: Default::default(),
            derive: Default::default(),
            attribution: None,
            structures: nodes,
            surface_refs: vec![],
        }])
    }

    /// Acceptance 7.2: two-structure scene with a joins pairing exports to
    /// GLB and round-trips.
    #[test]
    fn joins_pairing_round_trips_through_glb() {
        let mut post_a = post("post-a", 2.4);
        post_a.joins.push(JoinSpec {
            mine: "bear.head".into(),
            to: vec!["post-b.attach.x+".into(), "post-b".into()],
        });
        let nodes = vec![post_a, post("post-b", 2.4)];

        let mut scene = Scene::new();
        let report = render(&recipe(nodes), &mut scene).unwrap();
        assert_eq!(report.joins, 1);
        assert_eq!(report.nodes, 2);

        let bytes = scene_gltf::export_glb_bytes(&scene).unwrap();
        let back = scene_gltf::import_glb_bytes(&bytes).unwrap();
        let a = back.find_by_scene_id(1).unwrap();
        let node = back.get_node(a).unwrap();
        let joins = &node.joins;
        assert_eq!(joins.len(), 1);
        assert_eq!(joins[0].mine, "bear.head");
        assert_eq!(joins[0].to, vec!["post-b.attach.x+".to_string(), "post-b".to_string()]);
        // And the other node has none.
        assert!(back.get_node(back.find_by_scene_id(2).unwrap()).unwrap().joins.is_empty());
    }

    #[test]
    fn broken_join_targets_fail_with_messages() {
        let mut p = post("post-a", 2.4);
        p.joins.push(JoinSpec { mine: "bear.head".into(), to: vec!["no-such-node".into()] });
        let err = match render(&recipe(vec![p]), &mut Scene::new()) {
            Err(RenderError::Validation(msgs)) => msgs,
            other => panic!("expected validation error, got {other:?}"),
        };
        assert!(err.iter().any(|m| m.contains("no-such-node")), "{err:?}");
    }

    #[test]
    fn join_to_missing_feature_fails() {
        let mut p = post("post-a", 2.4);
        p.joins.push(JoinSpec { mine: "bear.head".into(), to: vec!["post-a.nothing".into()] });
        let err = match render(&recipe(vec![p]), &mut Scene::new()) {
            Err(RenderError::Validation(msgs)) => msgs,
            other => panic!("expected validation error, got {other:?}"),
        };
        assert!(err.iter().any(|m| m.contains("no feature")), "{err:?}");
    }

    #[test]
    fn mirror_bakes_negated_positions_and_feature_vectors() {
        let mut wall_node = crate::structures::wall_for_tests();
        wall_node.mirror = Some(true);
        wall_node.transform = Some(crate::model::TransformSpec {
            t: Some([10.0, 0.0, 0.0]),
            r: None,
            s: None,
        });
        let mut scene = Scene::new();
        let report = render(&recipe(vec![wall_node]), &mut scene).unwrap();
        // Container + 2 plates + 15 studs.
        assert_eq!(report.nodes, 18);

        // The mirrored wall's first stud sits at 10 - 0.0225 (x negated in
        // the wall's local frame, then translated by the parent's +10).
        // Arena ids: root=0, wall=1, plates 2-3, stud@0=4. Check LOCAL
        // transforms (world composition happens at matrix time): the wall's
        // own placement keeps its +10 (its own mirror flag doesn't move it);
        // the stud's local x is negated by the wall's mirror.
        let wall = scene.get_node(1u32).unwrap();
        assert!((wall.transform.translation.x - 10.0).abs() < 1e-5, "wall x = {}", wall.transform.translation.x);
        let stud0 = 4u32;
        let t = scene.get_node(stud0).unwrap().transform.translation;
        // Unmirrored the first stud sits at -length/2 + 0.0225 = -2.9775;
        // the mirror flips it to +2.9775.
        assert!((t.x - 2.9775).abs() < 1e-3, "stud local x = {}", t.x);

        // Feature vectors mirrored: attach.lining origin x flipped.
        let node = scene.get_node(stud0).unwrap();
        let lining = &node.part.as_ref().unwrap().features.iter().find(|f| f.id == "attach.lining").unwrap();
        assert!(lining.origin[0].abs() < 1e-6); // 0 stays 0
        // u was [1,0,0] → [-1,0,0]
        assert!((lining.u[0] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn boundary_segments_become_scene_boundaries() {
        let mut params = serde_json::Map::new();
        params.insert(
            "segments".into(),
            serde_json::json!([
                { "id": "lot", "label": "Lot", "points": [[0,0],[10,0],[10,8]] }
            ]),
        );
        let surface = Surface {
            id: "lot-lines".into(),
            kind: SurfaceKind::Boundary,
            params,
            derive: Default::default(),
            attribution: None,
            structures: vec![],
            surface_refs: vec![],
        };
        let mut scene = Scene::new();
        let report = render(&Recipe::new(vec![surface]), &mut scene).unwrap();
        assert_eq!(report.boundaries, 1);
        assert_eq!(scene.boundaries.len(), 1);
        assert_eq!(scene.boundaries[0].id, "lot");
        assert_eq!(scene.boundaries[0].points.len(), 3);
    }

    #[test]
    fn material_kind_must_be_known() {
        let mut p = post("p", 2.0);
        p.part = Some(PartSpec {
            part_id: "x".into(),
            category: None,
            sku: None,
            supplier: None,
            nominal: None,
            unit: None,
            quantity: None,
            material: Some(MaterialSpec {
                kind: "unobtainium".into(),
                spec: "???".into(),
                treatment: None,
            }),
            label: None,
            notes: None,
        });
        let err = match render(&recipe(vec![p]), &mut Scene::new()) {
            Err(RenderError::Validation(msgs)) => msgs,
            other => panic!("expected validation error, got {other:?}"),
        };
        assert!(err.iter().any(|m| m.contains("unknown material kind")), "{err:?}");
    }
}
