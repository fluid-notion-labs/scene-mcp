//! Structural validation for recipes — the `--check` core. Semantic checks
//! that need the rendered scene (join geometry, set-operations) live in
//! validate_scene (#7); this module checks the recipe data itself.

use scene_core::feature::FeatureRole;

use crate::model::{Node, NodeType, Params, Recipe, Surface, TransformSpec};

/// Validate a recipe, returning all problems (empty = valid).
pub fn validate(recipe: &Recipe) -> Vec<String> {
    let mut errors = Vec::new();
    if recipe.version != crate::model::RECIPE_VERSION {
        errors.push(format!(
            "unsupported version {} (expected {})",
            recipe.version,
            crate::model::RECIPE_VERSION
        ));
    }

    if let Some(envelope) = &recipe.envelope {
        if !(envelope.voxel > 0.0 && envelope.voxel.is_finite()) {
            errors.push(format!(
                "envelope: voxel size must be positive (got {})",
                envelope.voxel
            ));
        }
        for (i, axis) in ["x", "y", "z"].iter().enumerate() {
            if envelope.min[i] >= envelope.max[i] {
                errors.push(format!(
                    "envelope: min.{axis} ({}) must be below max.{axis} ({})",
                    envelope.min[i], envelope.max[i]
                ));
            }
        }
    }

    let mut surface_ids = std::collections::HashSet::new();
    for surface in &recipe.surfaces {
        if surface.id.trim().is_empty() {
            errors.push("surface with empty id".to_string());
        } else if !surface_ids.insert(surface.id.clone()) {
            errors.push(format!("duplicate surface id {:?}", surface.id));
        }
        validate_surface(surface, &mut errors);
    }
    errors
}

fn validate_surface(surface: &Surface, errors: &mut Vec<String>) {
    let mut node_ids = std::collections::HashSet::new();
    for node in &surface.structures {
        validate_node(node, &surface.id, &mut node_ids, errors);
    }
}

/// Path of a node in the tree, for error messages, e.g. `shed/wall-north`.
fn node_path(path: &str, node: &Node) -> String {
    match &node.id {
        Some(id) => format!("{path}/{id}"),
        None => format!("{path}/<{}>", type_name(node.node_type)),
    }
}

fn type_name(t: NodeType) -> &'static str {
    match t {
        NodeType::Group => "group",
        NodeType::Box => "box",
        NodeType::Cylinder => "cylinder",
        NodeType::Plane => "plane",
        NodeType::Corrugated => "corrugated",
        NodeType::Wedge => "wedge",
        NodeType::Extrude => "extrude",
        NodeType::Imported => "imported",
        NodeType::Wall => "wall",
        NodeType::Post => "post",
        NodeType::Roof => "roof",
        NodeType::RoofBeam => "roof-beam",
        NodeType::RoofArch => "roof-arch",
        NodeType::Colorbond => "colorbond",
    }
}

fn validate_node(
    node: &Node,
    surface_id: &str,
    ids: &mut std::collections::HashSet<String>,
    errors: &mut Vec<String>,
) {
    let path = node_path(surface_id, node);
    if let Some(id) = &node.id {
        if id.trim().is_empty() {
            errors.push(format!("{path}: empty id"));
        } else if id.contains('@') {
            errors.push(format!("{path}: id contains '@' (reserved for instances)"));
        } else if !ids.insert(id.clone()) {
            errors.push(format!("{path}: duplicate node id {id:?} in surface"));
        }
    }

    validate_params(node, &path, errors);
    validate_transform(node, &path, errors);

    for feature in &node.features {
        validate_feature(feature, &path, errors);
    }
    for join in &node.joins {
        if join.mine.trim().is_empty() {
            errors.push(format!("{path}: join with empty 'mine'"));
        }
        if join.to.is_empty() {
            errors.push(format!("{path}: join for {:?} has empty 'to'", join.mine));
        }
    }
    if let Some(inst) = &node.inst {
        validate_inst(inst, &path, errors);
    }

    for child in &node.children {
        validate_node(child, surface_id, ids, errors);
    }
}

/// Required params per type. Structure types get defaults at expansion
/// (documented in model.rs), so only the truly required ones are checked.
fn validate_params(node: &Node, path: &str, errors: &mut Vec<String>) {
    let p: &Params = &node.params;
    let need = |field: &str, errors: &mut Vec<String>| {
        errors.push(format!("{path}: {} requires '{field}'", type_name(node.node_type)));
    };
    match node.node_type {
        NodeType::Group | NodeType::Imported => {}
        NodeType::Box | NodeType::Wedge => {
            if p.size.is_none() {
                need("size", errors);
            }
        }
        NodeType::Cylinder => {
            if p.radius.is_none() {
                need("radius", errors);
            }
            if p.height.is_none() {
                need("height", errors);
            }
        }
        NodeType::Plane => {
            if p.width.is_none() {
                need("width", errors);
            }
            if p.depth.is_none() {
                need("depth", errors);
            }
        }
        NodeType::Corrugated => {
            if p.width.is_none() {
                need("width", errors);
            }
            if p.length.is_none() {
                need("length", errors);
            }
        }
        NodeType::Extrude => {
            if p.profile.is_none() {
                need("profile", errors);
            }
        }
        NodeType::Wall => {
            if p.length.is_none() {
                need("length", errors);
            }
            if p.height.is_none() {
                need("height", errors);
            }
        }
        NodeType::Post => {
            if p.height.is_none() {
                need("height", errors);
            }
        }
        NodeType::Roof => {
            if p.span.is_none() {
                need("span", errors);
            }
            if p.length.is_none() {
                need("length", errors);
            }
        }
        NodeType::RoofBeam => {
            if p.span.is_none() {
                need("span", errors);
            }
        }
        NodeType::RoofArch => {
            if p.span.is_none() {
                need("span", errors);
            }
            if p.rise.is_none() {
                need("rise", errors);
            }
        }
        NodeType::Colorbond => {
            if p.length.is_none() {
                need("length", errors);
            }
        }
    }

    if let Some(profile) = &p.profile {
        if profile.outline.len() < 3 {
            errors.push(format!("{path}: profile outline needs ≥ 3 points"));
        }
        if profile.height <= 0.0 {
            errors.push(format!("{path}: profile height must be > 0"));
        }
    }
}

/// Scale guard: `s` only meaningful on group/imported nodes; parametric
/// variation is parameter change, never scale.
fn validate_transform(node: &Node, path: &str, errors: &mut Vec<String>) {
    if let Some(t) = &node.transform {
        let TransformSpec { t: tr, r: rot, s: sc } = t;
        if let Some(v) = tr
            && v.iter().any(|x| !x.is_finite())
        {
            errors.push(format!("{path}: transform t has non-finite values"));
        }
        if let Some(v) = rot
            && v.iter().any(|x| !x.is_finite())
        {
            errors.push(format!("{path}: transform r has non-finite values"));
        }
        if let Some(s) = sc {
            if s.iter().any(|x| !x.is_finite()) {
                errors.push(format!("{path}: transform s has non-finite values"));
            }
            let unit = s.iter().all(|&x| (x - 1.0).abs() < 1e-6);
            if !unit && node.node_type.is_parametric() {
                errors.push(format!(
                    "{path}: scale on parametric node ({}); resize via parameters instead",
                    type_name(node.node_type)
                ));
            }
            if s.iter().any(|&x| x <= 0.0) {
                errors.push(format!("{path}: scale components must be > 0 (mirror is a flag, not negative scale)"));
            }
        }
    }
}

fn validate_feature(
    feature: &crate::model::FeatureSpec,
    path: &str,
    errors: &mut Vec<String>,
) {
    if feature.id.trim().is_empty() {
        errors.push(format!("{path}: feature with empty id"));
    }
    if FeatureRole::parse(&feature.role).is_none() {
        errors.push(format!(
            "{path}: feature {:?} has unknown role {:?}",
            feature.id, feature.role
        ));
    }
    for (name, vec) in [
        ("origin", feature.origin),
        ("normal", feature.normal),
        ("u", feature.u),
    ] {
        if vec.iter().any(|x| !x.is_finite()) {
            errors.push(format!("{path}: feature {:?} {name} has non-finite values", feature.id));
        }
    }
    if feature.size.iter().any(|&x| !(x.is_finite() && x >= 0.0)) {
        errors.push(format!("{path}: feature {:?} size must be finite and ≥ 0", feature.id));
    }
    if let Some(sp) = feature.spacing_mm
        && !(sp.is_finite() && sp > 0.0)
    {
        errors.push(format!("{path}: feature {:?} spacing_mm must be positive and finite", feature.id));
    }
}

fn validate_inst(
    inst: &crate::model::InstSpec,
    path: &str,
    errors: &mut Vec<String>,
) {
    if inst.count == 0 {
        errors.push(format!("{path}: inst count must be ≥ 1"));
    }
    let linear = inst.along.is_some() || inst.step.is_some();
    let polar = inst.axis.is_some() || inst.angle.is_some() || inst.around.is_some();
    if linear && polar {
        errors.push(format!("{path}: inst cannot mix linear (along/step) and polar (axis/angle/around)"));
    }
    if linear {
        if let Some(along) = inst.along {
            let len = (along[0] * along[0] + along[1] * along[1] + along[2] * along[2]).sqrt();
            if !(len.is_finite() && len > 0.0) {
                errors.push(format!("{path}: inst 'along' must be a non-zero direction"));
            }
        } else {
            errors.push(format!("{path}: linear inst requires 'along'"));
        }
        if inst.step.is_none() {
            errors.push(format!("{path}: linear inst requires 'step'"));
        }
    }
    if polar {
        if inst.angle.is_none() {
            errors.push(format!("{path}: polar inst requires 'angle'"));
        }
        if let Some(axis) = inst.axis {
            let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
            if !(len.is_finite() && len > 0.0) {
                errors.push(format!("{path}: inst 'axis' must be a non-zero direction"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    fn recipe_with(nodes: Vec<Node>) -> Recipe {
        Recipe::new(vec![Surface {
            id: "s".into(),
            kind: SurfaceKind::Boundary,
            params: Default::default(),
            derive: Default::default(),
            attribution: None,
            structures: nodes,
            surface_refs: vec![],
        }])
    }

    fn node(t: NodeType) -> Node {
        Node {
            node_type: t,
            id: Some("n".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: Params::default(),
        }
    }

    #[test]
    fn valid_minimal_recipe() {
        let mut post = node(NodeType::Post);
        post.params.height = Some(2.4);
        assert!(validate(&recipe_with(vec![post])).is_empty());
    }

    #[test]
    fn missing_required_params() {
        let errors = validate(&recipe_with(vec![node(NodeType::Post)]));
        assert_eq!(errors, vec!["s/n: post requires 'height'"]);
    }

    #[test]
    fn duplicate_and_reserved_ids() {
        let mut a = node(NodeType::Post);
        a.params.height = Some(1.0);
        let mut b = a.clone();
        b.id = Some("n".into());
        let mut c = node(NodeType::Post);
        c.id = Some("bad@1".into());
        c.params.height = Some(1.0);
        let errors = validate(&recipe_with(vec![a, b, c]));
        assert!(errors.iter().any(|e| e.contains("duplicate node id")));
        assert!(errors.iter().any(|e| e.contains("'@'")));
    }

    #[test]
    fn scale_guard() {
        let mut box_node = node(NodeType::Box);
        box_node.params.size = Some([1.0, 1.0, 1.0]);
        box_node.transform = Some(TransformSpec { s: Some([2.0, 2.0, 2.0]), ..Default::default() });
        let errors = validate(&recipe_with(vec![box_node]));
        assert!(errors.iter().any(|e| e.contains("scale on parametric")));

        // Groups may scale.
        let mut group = node(NodeType::Group);
        group.id = Some("g".into());
        group.transform = Some(TransformSpec { s: Some([2.0, 2.0, 2.0]), ..Default::default() });
        let mut ok = node(NodeType::Box);
        ok.params.size = Some([1.0, 1.0, 1.0]);
        group.children.push(ok);
        assert!(validate(&recipe_with(vec![group])).is_empty());
    }

    #[test]
    fn unknown_feature_role() {
        let mut post = node(NodeType::Post);
        post.params.height = Some(2.0);
        post.features.push(FeatureSpec {
            id: "attach.x".into(),
            role: "glue".into(),
            origin: [0.0; 3],
            normal: [0.0, 0.0, 1.0],
            u: [1.0, 0.0, 0.0],
            size: [0.5, 0.5],
            note: None,
            spacing_mm: None,
        });
        let errors = validate(&recipe_with(vec![post]));
        assert!(errors.iter().any(|e| e.contains("unknown role")));
    }

    #[test]
    fn inst_mode_conflicts() {
        let mut post = node(NodeType::Post);
        post.params.height = Some(2.0);
        post.inst = Some(InstSpec {
            of: None,
            count: 3,
            along: Some([0.0, 0.0, 1.0]),
            step: Some(0.5),
            axis: Some([0.0, 1.0, 0.0]),
            angle: Some(90.0),
            around: None,
        });
        let errors = validate(&recipe_with(vec![post]));
        assert!(errors.iter().any(|e| e.contains("cannot mix")));
    }
}
