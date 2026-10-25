//! Semantic structure expansion: wall, post, roof, roof-beam, roof-arch,
//! colorbond → concrete recipe nodes (groups/primitives) with default
//! parts and features per `docs/materials.md`.
//!
//! Expansion is deterministic — same recipe in, same tree out — so recipe
//! diffs and GLB output stay stable. Generated child ids are
//! `{id}.{child}` (and `{id}.stud@{i}` for repeating members) so joins can
//! address them. Authored `part` fields override generated defaults;
//! authored `features` are added on top (same-id features replace the
//! generated one); authored `children` are appended under the generated
//! container.

use crate::model::{Node, NodeType, Params, PartSpec, FeatureSpec, MaterialSpec};

/// Expand every semantic structure in the tree, recursively (top-down:
/// children are expanded first, then the node itself).
pub fn expand_structures(nodes: &[Node]) -> Result<Vec<Node>, String> {
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        let mut node = node.clone();
        node.children = expand_structures(&node.children)?;
        let mut expanded = if node.node_type.is_structure() {
            expand_one(node)?
        } else {
            node
        };
        // Expansions may append semantic children of their own (wall
        // cladding, roof sheeting) — expand those too, until none left.
        while expanded.children.iter().any(|c| c.node_type.is_structure()) {
            expanded.children = expand_structures(&expanded.children)?;
        }
        out.push(expanded);
    }
    Ok(out)
}

/// Quaternion for a rotation of `angle` radians about `axis`.
fn quat_axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let (ax, ay, az) = (axis[0] / len, axis[1] / len, axis[2] / len);
    let half = angle / 2.0;
    let s = half.sin();
    [ax * s, ay * s, az * s, half.cos()]
}

/// Rotation of 90° about Y — maps a member's local +X onto world −Z, so a
/// stud authored with its 90 mm face normal to local Z stands across a
/// wall's thickness (thickness along world Z).
const ROT_Y_90: [f32; 4] = [0.0, std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2];

/// Rotation of +90° about X — stands a sheet up: the corrugated length
/// axis (local Z) becomes vertical (±Y) and the thickness axis (local Y)
/// becomes the wall-normal (±Z), so a cladding run covers a wall's
/// height with corrugations running up the sheet.
const ROT_X_90: [f32; 4] = [std::f32::consts::FRAC_1_SQRT_2, 0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2];

/// Rotation of −90° about X — maps profile-space +Z (arch rise) onto +Y
/// and the extrusion axis +Y onto −Z, standing the arch up.
const ROT_X_MINUS_90: [f32; 4] = [-std::f32::consts::FRAC_1_SQRT_2, 0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2];

fn transform(t: Option<[f32; 3]>, r: Option<[f32; 4]>) -> Option<crate::model::TransformSpec> {
    Some(crate::model::TransformSpec { t, r, s: None })
}

#[allow(clippy::too_many_arguments)]
fn feature(
    id: &str,
    role: &str,
    origin: [f32; 3],
    normal: [f32; 3],
    u: [f32; 3],
    size: [f32; 2],
    note: Option<&str>,
    spacing_mm: Option<f64>,
) -> FeatureSpec {
    FeatureSpec {
        id: id.into(),
        role: role.into(),
        origin,
        normal,
        u,
        size,
        note: note.map(|s| s.into()),
        spacing_mm,
    }
}

/// Merge authored part fields over generated defaults (Some wins).
fn merge_part(default: PartSpec, authored: Option<PartSpec>) -> PartSpec {
    match authored {
        None => default,
        Some(a) => PartSpec {
            part_id: a.part_id,
            category: a.category.or(default.category),
            sku: a.sku.or(default.sku),
            supplier: a.supplier.or(default.supplier),
            nominal: a.nominal.or(default.nominal),
            unit: a.unit.or(default.unit),
            quantity: a.quantity.or(default.quantity),
            material: a.material.or(default.material),
            label: a.label.or(default.label),
            notes: a.notes.or(default.notes),
        },
    }
}

/// Add authored features over generated ones (same id replaces).
fn merge_features(mut generated: Vec<FeatureSpec>, authored: Vec<FeatureSpec>) -> Vec<FeatureSpec> {
    for a in authored {
        if let Some(existing) = generated.iter_mut().find(|g| g.id == a.id) {
            *existing = a;
        } else {
            generated.push(a);
        }
    }
    generated
}

fn part(
    part_id: String,
    material: MaterialSpec,
    nominal: Option<[f32; 3]>,
    unit: &str,
    quantity: f64,
    category: &str,
) -> PartSpec {
    PartSpec {
        part_id,
        category: Some(category.into()),
        sku: None,
        supplier: None,
        nominal,
        unit: Some(unit.into()),
        quantity: Some(quantity),
        material: Some(material),
        label: None,
        notes: None,
    }
}

fn timber(spec: &str) -> MaterialSpec {
    MaterialSpec { kind: "timber".into(), spec: spec.into(), treatment: None }
}

fn metal_sheet(spec: &str) -> MaterialSpec {
    MaterialSpec { kind: "metal-sheet".into(), spec: spec.into(), treatment: None }
}

/// Expand one semantic structure node into its concrete form.
fn expand_one(node: Node) -> Result<Node, String> {
    let id = node.id.clone().ok_or_else(|| {
        format!("structure node (type {:?}) needs an id — generated children are named from it", node.node_type)
    })?;
    match node.node_type {
        NodeType::Wall => expand_wall(node, &id),
        NodeType::Post => expand_post(node, &id),
        NodeType::Roof => expand_roof(node, &id),
        NodeType::RoofBeam => expand_roof_beam(node, &id),
        NodeType::RoofArch => expand_roof_arch(node, &id),
        NodeType::Colorbond => expand_colorbond(node, &id),
        _ => Ok(node),
    }
}

// --- wall ---------------------------------------------------------------

/// Plate thickness: 90×45 stock laid flat under the studs.
const PLATE_T: f32 = 0.045;
/// Stud cross-section along the wall run: the 45 mm edge.
const STUD_RUN: f32 = 0.045;

fn expand_wall(mut node: Node, id: &str) -> Result<Node, String> {
    let length = node.params.length.ok_or("wall requires 'length'")?;
    let height = node.params.height.ok_or("wall requires 'height'")?;
    let thickness = node.params.thickness.unwrap_or(0.09);
    let spacing = node.params.stud_spacing.unwrap_or(0.45);
    if length <= 0.0 || height <= 0.0 || thickness <= 0.0 || spacing <= 0.0 {
        return Err(format!("wall {id}: length/height/thickness/stud_spacing must be positive"));
    }
    if height <= 2.0 * PLATE_T {
        return Err(format!("wall {id}: height must exceed two plate thicknesses ({:.3})", 2.0 * PLATE_T));
    }
    let stud_h = height - 2.0 * PLATE_T;

    let plate_part = part(
        format!("plate-{}x45", (thickness * 1000.0).round() as u32),
        timber(&format!("MGP10 {}x45", (thickness * 1000.0).round() as u32)),
        Some([length, PLATE_T, thickness]),
        "each",
        1.0,
        "framing",
    );
    let plate_features = |top: bool| -> Vec<FeatureSpec> {
        // Bottom plate: studs seat on the top face; top plate: on the bottom.
        let (normal, origin_y) = if top { ([0.0, -1.0, 0.0], -PLATE_T / 2.0) } else { ([0.0, 1.0, 0.0], PLATE_T / 2.0) };
        vec![
            feature("fix", "fix", [0.0, origin_y, 0.0], normal, [1.0, 0.0, 0.0],
                [length, thickness], Some("nail rows; ≤300 centres, ≤450 at joints"), Some(300.0)),
            feature("attach", "attach", [0.0, origin_y, 0.0], normal, [1.0, 0.0, 0.0],
                [length, thickness], Some("studs nail to this face"), None),
        ]
    };

    let plate = |pid: &str, top: bool, y: f32| -> Node {
        let mut n = base_node(NodeType::Box, format!("{id}.{pid}"), Params {
            size: Some([length, PLATE_T, thickness]),
            ..Default::default()
        });
        n.transform = transform(Some([0.0, y, 0.0]), None);
        n.part = Some(plate_part.clone());
        n.features = plate_features(top);
        n
    };

    // Stud centres along the wall run: end studs flush at the wall ends,
    // intermediate at `spacing` centres from the first. The wall group is
    // centred on its own origin (plates span ±length/2), so the run is
    // shifted by half the length to line up.
    let mut xs: Vec<f32> = Vec::new();
    let mut x = STUD_RUN / 2.0;
    while x <= length - STUD_RUN / 2.0 + 1e-4 {
        xs.push(x);
        x += spacing;
    }
    let last = length - STUD_RUN / 2.0;
    if xs.last().map(|&x| (last - x) > 1e-4).unwrap_or(true) {
        xs.push(last);
    }

    let stud_part = part(
        format!("stud-{}x45", (thickness * 1000.0).round() as u32),
        timber(&format!("MGP10 {}x45", (thickness * 1000.0).round() as u32)),
        Some([thickness, stud_h, STUD_RUN]),
        "each",
        1.0,
        "framing",
    );
    // Stud local convention (docs/materials.md §2): length along Y, the
    // 90 mm face normal to local Z, the 45 mm edge normal to local X — so
    // the box is [thickness, stud_h, 0.045] and the stud stands across the
    // wall's thickness via ROT_Y_90.
    let stud_features = |i: usize| -> Vec<FeatureSpec> {
        let hz = STUD_RUN / 2.0;
        vec![
            feature("fix.head", "fix", [0.0, stud_h / 2.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0],
                [thickness, STUD_RUN], Some("2 skew nails"), None),
            feature("fix.foot", "fix", [0.0, -stud_h / 2.0, 0.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0],
                [thickness, STUD_RUN], Some("2 skew nails"), None),
            feature("attach.lining", "attach", [0.0, 0.0, hz], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0],
                [thickness, stud_h], Some("lining/cladding fix spacing"), Some(300.0)),
            feature("attach.ext", "attach", [0.0, 0.0, -hz], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0],
                [thickness, stud_h], Some("wrap + cladding"), Some(300.0)),
            feature("bear.head", "bear", [0.0, stud_h / 2.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0],
                [thickness, STUD_RUN], Some("full bearing on plate"), None),
            feature("bear.foot", "bear", [0.0, -stud_h / 2.0, 0.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0],
                [thickness, STUD_RUN], None, None),
            feature("align.gauge", "align", [0.0, 0.0, hz], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0],
                [0.012, stud_h], Some(&format!("stud {i}: {} centres", (spacing * 1000.0).round() as u32)), None),
        ]
    };

    let mut studs: Vec<Node> = xs.iter().enumerate().map(|(i, &x)| {
        let mut n = base_node(NodeType::Box, format!("{id}.stud@{i}"), Params {
            size: Some([thickness, stud_h, STUD_RUN]),
            ..Default::default()
        });
        n.transform = transform(Some([x - length / 2.0, PLATE_T + stud_h / 2.0, 0.0]), Some(ROT_Y_90));
        n.part = Some(stud_part.clone());
        n.features = stud_features(i);
        n
    }).collect();

    let mut children = vec![
        plate("bottom-plate", false, PLATE_T / 2.0),
        plate("top-plate", true, height - PLATE_T / 2.0),
    ];
    children.append(&mut studs);

    // Exterior cladding: one vertical-sheet colorbond run against the
    // outer face (local −Z). Sheets stand via ROT_X_90 (corrugations up
    // the wall); the run is expanded as a normal colorbond node by the
    // post-expansion pass in `expand_structures`.
    if let Some(profile) = node.params.cladding.take() {
        let depth = profile_depth(&profile)
            .ok_or_else(|| format!("wall {id}: unknown cladding profile {profile:?} (custom-orb | trimdek | klip-lok)"))?;
        let mut clad = base_node(NodeType::Colorbond, format!("{id}.cladding"), Params {
            // Sheet length runs vertical (wall height); width is the
            // covered run, split into `cover`-wide sheets by colorbond.
            length: Some(height),
            width: Some(length),
            sheet: Some(profile),
            ..Default::default()
        });
        clad.transform = transform(
            Some([0.0, height / 2.0, -(thickness + depth) / 2.0]),
            Some(ROT_X_90),
        );
        children.push(clad);
    }

    // Container keeps the authored id; authored part/features ride the
    // container (e.g. a whole-wall system part), children append.
    node.node_type = NodeType::Group;
    node.params = Params::default();
    node.children.extend(children);
    Ok(node)
}

// --- post ---------------------------------------------------------------

fn expand_post(mut node: Node, id: &str) -> Result<Node, String> {
    let height = node.params.height.ok_or("post requires 'height'")?;
    let [w, d] = node.params.section.unwrap_or([0.09, 0.09]);
    if height <= 0.0 || w <= 0.0 || d <= 0.0 {
        return Err(format!("post {id}: height/section must be positive"));
    }
    let hx = w / 2.0;
    let hz = d / 2.0;
    node.part = Some(merge_part(
        part(
            format!("post-{}x{}", (w * 1000.0).round() as u32, (d * 1000.0).round() as u32),
            timber("MGP10"),
            Some([w, height, d]),
            "each",
            1.0,
            "framing",
        ),
        node.part.take(),
    ));
    node.features = merge_features(vec![
        feature("bear.head", "bear", [0.0, height / 2.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0],
            [w, d], Some("full bearing"), None),
        feature("fix.foot", "fix", [0.0, -height / 2.0, 0.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0],
            [w, d], Some("post bracket / embedded"), None),
        feature("attach.x+", "attach", [hx, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0],
            [d, height], None, Some(300.0)),
        feature("attach.x-", "attach", [-hx, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0],
            [d, height], None, Some(300.0)),
        feature("attach.z+", "attach", [0.0, 0.0, hz], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0],
            [w, height], None, Some(300.0)),
        feature("attach.z-", "attach", [0.0, 0.0, -hz], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0],
            [w, height], None, Some(300.0)),
    ], std::mem::take(&mut node.features));
    node.node_type = NodeType::Box;
    node.params.size = Some([w, height, d]);
    // Clear structure-only params so nothing downstream misreads them.
    node.params.height = None;
    node.params.section = None;
    Ok(node)
}

// --- roof ---------------------------------------------------------------

fn expand_roof(mut node: Node, id: &str) -> Result<Node, String> {
    let span = node.params.span.ok_or("roof requires 'span'")?;
    let length = node.params.length.ok_or("roof requires 'length'")?;
    let pitch = node.params.pitch.unwrap_or(22.5_f32).to_radians();
    let thickness = node.params.thickness.unwrap_or(0.02);
    if span <= 0.0 || length <= 0.0 || thickness <= 0.0 {
        return Err(format!("roof {id}: span/length/thickness must be positive"));
    }
    // Single-slope plane: run along X, the slope rises toward +Z.
    let slope = span / pitch.cos();
    // Sheeted roof: the deck is a colorbond run (sheets lap across the
    // run, corrugations down the slope) tilted with the pitch — it
    // replaces the plain slab as the visible surface.
    if let Some(profile) = node.params.sheet.clone() {
        if profile_depth(&profile).is_none() {
            return Err(format!("roof {id}: unknown sheet profile {profile:?} (custom-orb | trimdek | klip-lok)"));
        }
        let mut deck = base_node(NodeType::Colorbond, format!("{id}.deck"), Params {
            // Sheet length runs down the slope; width covers the run.
            length: Some(slope),
            width: Some(length),
            sheet: Some(profile),
            ..Default::default()
        });
        deck.transform = transform(
            Some([0.0, slope * pitch.sin() / 2.0, slope * pitch.cos() / 2.0]),
            Some(quat_axis_angle([1.0, 0.0, 0.0], -pitch)),
        );
        node.node_type = NodeType::Group;
        node.params = Params::default();
        node.children.push(deck);
        return Ok(node);
    }
    let mut slab = base_node(NodeType::Box, format!("{id}.slab"), Params {
        size: Some([length, thickness, slope]),
        ..Default::default()
    });
    slab.transform = transform(
        Some([0.0, slope * pitch.sin() / 2.0, slope * pitch.cos() / 2.0]),
        Some(quat_axis_angle([1.0, 0.0, 0.0], -pitch)),
    );
    slab.part = Some(merge_part(
        part(
            "roof-plane".into(),
            metal_sheet("0.42 BMT Colorbond"),
            Some([length, thickness, slope]),
            "m2",
            (length * slope) as f64,
            "roofing",
        ),
        node.part.take(),
    ));
    slab.features = merge_features(vec![
        feature("fix", "fix", [0.0, thickness / 2.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0],
            [length, slope], Some("screws every 2nd crest to battens"), Some(300.0)),
    ], std::mem::take(&mut node.features));

    node.node_type = NodeType::Group;
    node.params = Params::default();
    node.children.push(slab);
    Ok(node)
}

// --- roof-beam ----------------------------------------------------------

fn expand_roof_beam(mut node: Node, id: &str) -> Result<Node, String> {
    let span = node.params.span.ok_or("roof-beam requires 'span'")?;
    let [w, d] = node.params.section.unwrap_or([0.045, 0.24]);
    if span <= 0.0 || w <= 0.0 || d <= 0.0 {
        return Err(format!("roof-beam {id}: span/section must be positive"));
    }
    let name = format!("{}x{}", (d * 1000.0).round() as u32, (w * 1000.0).round() as u32);
    node.part = Some(merge_part(
        part(
            format!("roof-beam-lvl-{name}"),
            timber(&format!("LVL hySPAN {name}")),
            Some([span, d, w]),
            "each",
            1.0,
            "framing",
        ),
        node.part.take(),
    ));
    node.features = merge_features(vec![
        feature("attach.top", "attach", [0.0, d / 2.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0],
            [span, w], Some("rafters/battens seat"), None),
        feature("bear.head", "bear", [span / 2.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0],
            [w, d], Some("end bearing ≥ 100 mm"), None),
        feature("bear.foot", "bear", [-span / 2.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0],
            [w, d], Some("end bearing ≥ 100 mm"), None),
        feature("fix.head", "fix", [span / 2.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0],
            [w, d], Some("bolt/screw to support"), None),
        feature("fix.foot", "fix", [-span / 2.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0],
            [w, d], Some("bolt/screw to support"), None),
    ], std::mem::take(&mut node.features));
    node.node_type = NodeType::Box;
    node.params.size = Some([span, d, w]);
    node.params.span = None;
    node.params.section = None;
    Ok(node)
}

// --- roof-arch ----------------------------------------------------------

fn expand_roof_arch(mut node: Node, id: &str) -> Result<Node, String> {
    let span = node.params.span.ok_or("roof-arch requires 'span'")?;
    let rise = node.params.rise.ok_or("roof-arch requires 'rise'")?;
    let [w, d] = node.params.section.unwrap_or([0.045, 0.24]);
    if span <= 0.0 || rise <= 0.0 || w <= 0.0 || d <= 0.0 {
        return Err(format!("roof-arch {id}: span/rise/section must be positive"));
    }
    if rise <= d {
        return Err(format!("roof-arch {id}: rise must exceed the member depth {d}"));
    }
    // Circular-ish arch approximated by a parabola through the springs:
    // outer (top) surface z = rise·(1 − (2x/span)²), the member extends
    // `depth` below it, ends cut vertically at the springs. Emitted as an
    // extrude profile in XZ, extruded `width` along Y (building direction),
    // stood up by ROT_X_MINUS_90 (profile z → +Y, extrusion → ±Z).
    const N: usize = 32;
    let half = span / 2.0;
    let z_out = |x: f32| rise * (1.0 - (2.0 * x / span).powi(2));
    let mut outline: Vec<[f32; 3]> = Vec::with_capacity(2 * N + 3);
    for i in 0..=N {
        // inner (bottom) curve, left → right. Profile vertices are
        // [x, z, bulge] (plan-view XZ, bulge = tan(θ/4), 0 = straight).
        let x = -half + span * i as f32 / N as f32;
        outline.push([x, z_out(x) - d, 0.0]);
    }
    // Vertical end cuts are implied: the inner curve ends at [half, -d]
    // and the outer curve starts at [half, 0] — the segment between them
    // is the cut. (An explicit corner point would duplicate the outer
    // curve's first vertex at the springs, where z_out = 0, and csgrs
    // rejects zero-length segments.)
    for i in (0..=N).rev() {
        // outer (top) curve, right → left
        let x = -half + span * i as f32 / N as f32;
        outline.push([x, z_out(x), 0.0]);
    }
    let name = format!("{}x{}", (d * 1000.0).round() as u32, (w * 1000.0).round() as u32);
    node.part = Some(merge_part(
        part(
            format!("roof-arch-glulam-{name}"),
            timber(&format!("glulam {name}")),
            Some([span, d, w]),
            "each",
            1.0,
            "framing",
        ),
        node.part.take(),
    ));
    // End faces are the extrusion caps (curved cross-sections; the feature
    // rectangles are their bounding boxes).
    node.features = merge_features(vec![
        feature("bear.head", "bear", [0.0, w / 2.0, (rise - d) / 2.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0],
            [span, rise], Some("end bearing (bounding rect of the curved cut)"), None),
        feature("bear.foot", "bear", [0.0, -w / 2.0, (rise - d) / 2.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0],
            [span, rise], Some("end bearing (bounding rect of the curved cut)"), None),
    ], std::mem::take(&mut node.features));
    node.node_type = NodeType::Extrude;
    node.params.profile = Some(crate::model::ProfileSpec {
        outline,
        holes: vec![],
        height: w,
    });
    node.transform = match node.transform {
        Some(mut t) => {
            // Compose the authored rotation after the stand-up rotation.
            t.r = Some(match t.r {
                Some(r) => quat_mul(r, ROT_X_MINUS_90),
                None => ROT_X_MINUS_90,
            });
            Some(t)
        }
        None => transform(None, Some(ROT_X_MINUS_90)),
    };
    node.params.span = None;
    node.params.rise = None;
    node.params.section = None;
    Ok(node)
}

/// Hamilton product of two quaternions [x, y, z, w].
fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

// --- colorbond ----------------------------------------------------------

/// Approximate peak-to-peak profile depth per sheet profile (Custom Orb
/// is exact at 76.2 mm pitch; the others are visual approximations until
/// dedicated profiles exist).
fn profile_depth(profile: &str) -> Option<f32> {
    Some(match profile {
        "custom-orb" => 0.016,
        "trimdek" => 0.028,
        "klip-lok" => 0.050,
        _ => return None,
    })
}

fn expand_colorbond(mut node: Node, id: &str) -> Result<Node, String> {
    let length = node.params.length.ok_or("colorbond requires 'length'")?;
    let profile = node.params.sheet.clone().unwrap_or_else(|| "custom-orb".into());
    let cover = node.params.cover.unwrap_or(0.762);
    let bmt = node.params.bmt.unwrap_or(0.42);
    let thickness = node.params.thickness.unwrap_or_else(|| profile_depth(&profile).unwrap_or(0.016));
    if length <= 0.0 || cover <= 0.0 || bmt <= 0.0 || thickness <= 0.0 {
        return Err(format!("colorbond {id}: length/cover/bmt/thickness must be positive"));
    }
    if profile_depth(&profile).is_none() {
        return Err(format!("colorbond {id}: unknown sheet profile {profile:?} (custom-orb | trimdek | klip-lok)"));
    }
    let bmt_str = format!("{}", (bmt * 100.0).round() / 100.0);
    let sheet_part = part(
        format!("colorbond-{profile}-{bmt_str}"),
        metal_sheet(&format!("{bmt_str} BMT Colorbond")),
        Some([cover, thickness, length]),
        "m2",
        (cover * length) as f64,
        "sheeting",
    );
    let sheet_features = || vec![
        feature("fix", "fix", [0.0, thickness / 2.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0],
            [cover, length], Some("crest fasteners to battens/purlins"), Some(300.0)),
    ];

    let make_sheet = |x: f32, sid: String| {
        let mut n = base_node(NodeType::Corrugated, sid, Params {
            width: Some(cover),
            length: Some(length),
            thickness: Some(thickness),
            ..Default::default()
        });
        n.transform = transform(Some([x, 0.0, 0.0]), None);
        n.part = Some(sheet_part.clone());
        n.features = sheet_features();
        n
    };

    match node.params.width {
        Some(total_width) if total_width > cover => {
            let n = ((total_width / cover).ceil() as usize).max(1);
            let mut children = Vec::with_capacity(n);
            for i in 0..n {
                let x = (i as f32 - (n as f32 - 1.0) / 2.0) * cover;
                children.push(make_sheet(x, format!("{id}.sheet@{i}")));
            }
            node.node_type = NodeType::Group;
            node.params = Params::default();
            node.part = node.part.take(); // authored part rides the container
            node.children.extend(children);
        }
        _ => {
            node.node_type = NodeType::Corrugated;
            node.params.width = Some(cover);
            node.params.thickness = Some(thickness);
            node.part = Some(merge_part(sheet_part, node.part.take()));
            node.features = merge_features(sheet_features(), std::mem::take(&mut node.features));
        }
    }
    Ok(node)
}

/// A fresh generated node with the standard field defaults.
fn base_node(node_type: NodeType, id: String, params: Params) -> Node {
    Node {
        node_type,
        id: Some(id),
        name: None,
        transform: None,
        children: Vec::new(),
        part: None,
        features: Vec::new(),
        joins: Vec::new(),
        inst: None,
        mirror: None,
        params,
    }
}

/// Test-only wall node constructor shared with render.rs tests.
#[cfg(test)]
pub(crate) fn wall_for_tests() -> crate::model::Node {
    crate::model::Node {
        node_type: NodeType::Wall,
        id: Some("w".into()),
        name: None,
        transform: None,
        children: vec![],
        part: None,
        features: vec![],
        joins: vec![],
        inst: None,
        mirror: None,
        params: Params { length: Some(6.0), height: Some(2.4), ..Default::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NodeType, Params};

    fn wall() -> Node {
        wall_for_tests()
    }

    #[test]
    fn wall_expands_to_plates_and_studs() {
        let out = expand_structures(&[wall()]).unwrap();
        let w = &out[0];
        assert_eq!(w.node_type, NodeType::Group);
        assert_eq!(w.id.as_deref(), Some("w"));
        // 6 m at 450 centres: end studs + 12 intermediate = 14? Check:
        // positions 0.0225 + k*0.45 while <= 5.9775 → k=0..13 (13*0.45=5.85 → 5.8725
        // <= 5.9775), k=14 → 6.3225 > 5.9775; last < end so end stud added → 15 studs.
        assert_eq!(w.children.len(), 2 + 15, "2 plates + 15 studs");
        let first = &w.children[0];
        assert_eq!(first.id.as_deref(), Some("w.bottom-plate"));
        assert_eq!(first.node_type, NodeType::Box);
        assert_eq!(first.params.size, Some([6.0, 0.045, 0.09]));
        let stud = &w.children[2];
        assert_eq!(stud.id.as_deref(), Some("w.stud@0"));
        let size = stud.params.size.unwrap();
        assert!((size[0] - 0.09).abs() < 1e-5 && (size[1] - 2.31).abs() < 1e-5 && (size[2] - 0.045).abs() < 1e-5);
        // Stud stands via 90° Y rotation; local convention: length on Y.
        let rot = stud.transform.as_ref().unwrap().r.unwrap();
        assert!((rot[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        // Feature set per materials.md §2.
        let ids: Vec<&str> = stud.features.iter().map(|f| f.id.as_str()).collect();
        assert!(ids.contains(&"fix.head") && ids.contains(&"attach.lining") && ids.contains(&"bear.foot"));
        let lining = stud.features.iter().find(|f| f.id == "attach.lining").unwrap();
        assert_eq!(lining.role, "attach");
        assert_eq!(lining.spacing_mm, Some(300.0));
    }

    #[test]
    fn wall_authored_part_and_features_merge() {
        let mut w = wall();
        w.part = Some(PartSpec {
            part_id: "custom-wall".into(),
            category: None,
            sku: None,
            supplier: None,
            nominal: None,
            unit: None,
            quantity: None,
            material: None,
            label: None,
            notes: None,
        });
        w.features.push(feature("extra", "service", [0.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0], None, None));
        let out = expand_structures(&[w]).unwrap();
        // Container keeps the authored part id; generated children unaffected.
        assert_eq!(out[0].part.as_ref().unwrap().part_id, "custom-wall");
        assert_eq!(out[0].features.len(), 1);
    }

    #[test]
    fn post_expands_to_box_with_features() {
        let post = Node {
            node_type: NodeType::Post,
            id: Some("p".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: Params { height: Some(2.4), ..Default::default() },
        };
        let out = expand_structures(&[post]).unwrap();
        let p = &out[0];
        assert_eq!(p.node_type, NodeType::Box);
        assert_eq!(p.params.size, Some([0.09, 2.4, 0.09]));
        assert_eq!(p.part.as_ref().unwrap().part_id, "post-90x90");
        assert_eq!(p.features.len(), 6); // bear.head, fix.foot, 4 sides
        // Structure params cleared so nothing downstream misreads them.
        assert_eq!(p.params.height, None);
    }

    #[test]
    fn colorbond_multi_sheet() {
        let sheet = Node {
            node_type: NodeType::Colorbond,
            id: Some("s".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: Params {
                length: Some(3.0),
                width: Some(2.0), // 2.0 / 0.762 → 3 sheets
                ..Default::default()
            },
        };
        let out = expand_structures(&[sheet]).unwrap();
        let s = &out[0];
        assert_eq!(s.node_type, NodeType::Group);
        assert_eq!(s.children.len(), 3);
        assert_eq!(s.children[0].id.as_deref(), Some("s.sheet@0"));
        assert_eq!(s.children[0].part.as_ref().unwrap().part_id, "colorbond-custom-orb-0.42");
        assert_eq!(s.children[0].node_type, NodeType::Corrugated);
    }

    #[test]
    fn colorbond_single_sheet_fills_render_params() {
        // The single-sheet case stays Corrugated and must carry width AND
        // thickness (the render path requires them); profile thickness is
        // defaulted when not authored.
        let sheet = Node {
            node_type: NodeType::Colorbond,
            id: Some("s".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: Params { length: Some(3.0), ..Default::default() },
        };
        let out = expand_structures(&[sheet]).unwrap();
        let s = &out[0];
        assert_eq!(s.node_type, NodeType::Corrugated);
        assert_eq!(s.params.width, Some(0.762));
        assert_eq!(s.params.thickness, Some(0.016));
        assert_eq!(s.params.length, Some(3.0));
    }

    #[test]
    fn colorbond_unknown_profile_rejected() {
        let sheet = Node {
            node_type: NodeType::Colorbond,
            id: Some("s".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: Params { length: Some(3.0), sheet: Some("kliplok".into()), ..Default::default() },
        };
        assert!(expand_structures(&[sheet]).is_err());
    }

    #[test]
    fn roof_arch_profile() {
        let arch = Node {
            node_type: NodeType::RoofArch,
            id: Some("a".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: Params { span: Some(6.0), rise: Some(1.5), ..Default::default() },
        };
        let out = expand_structures(&[arch]).unwrap();
        let a = &out[0];
        assert_eq!(a.node_type, NodeType::Extrude);
        let profile = a.params.profile.as_ref().unwrap();
        assert_eq!(profile.height, 0.045); // default section width
        // Profile stays in XZ with rise on z (vertices are [x, z, bulge]);
        // the node transform stands it up.
        let zs: Vec<f32> = profile.outline.iter().map(|p| p[1]).collect();
        let max_z = zs.iter().cloned().fold(f32::MIN, f32::max);
        assert!((max_z - 1.5).abs() < 1e-4, "peak at rise, got {max_z}");
        // Rotation is the -90° X stand-up.
        let rot = a.transform.as_ref().unwrap().r.unwrap();
        assert!((rot[0] + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    }
}
