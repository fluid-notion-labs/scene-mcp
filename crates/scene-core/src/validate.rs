//! Scene-level validation of join pairings (gen v1 task 5.2).
//!
//! A join claims a pairing between two oriented plane regions
//! (SpatialFeatures). Because features are normal+u rectangles, the
//! claim is checkable geometrically: the two planes must be parallel
//! (either facing — a bearing face meets the face it bears on
//! antiparallel), coplanar within tolerance, and their rectangles must
//! overlap. The set-operation framing — "every support edge is claimed
//! by some attach face" — is the joins data itself; this checks each
//! claimed pair's geometry. Joins that address a bare node (no feature)
//! are grouping claims with no plane to check, and pass.

use glam::Vec3;

use crate::{Join, Scene, Transform};

/// Two planes are considered parallel at or above this |dot| (~2.6°).
pub const PARALLEL_MIN_DOT: f32 = 0.999;
/// Coplanarity and overlap slack, metres.
pub const TOLERANCE_M: f32 = 0.002;

/// One failed (or unverifiable) join pairing.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct JoinIssue {
    /// Arena id of the node owning the join.
    pub node: u32,
    /// Name of the node owning the join.
    pub node_name: String,
    /// The claimed source feature id.
    pub mine: String,
    /// The target address that failed.
    pub to: String,
    /// "normal not parallel" | "not coplanar (offset …)" | "no overlap"
    /// | "source feature missing" | "target node missing" | …
    pub problem: String,
}

/// A world-space oriented rectangle: centre, unit axes, half-extents.
struct PlaneRect {
    center: Vec3,
    normal: Vec3,
    u: Vec3,
    v: Vec3,
    half_u: f32,
    half_v: f32,
}

/// Validate every join on the scene geometrically. One issue per failing
/// pairing; empty means all joins check out.
pub fn validate_joins(scene: &Scene) -> Vec<JoinIssue> {
    let mut issues = Vec::new();
    let mut joins: Vec<(u32, Join)> = Vec::new();
    collect_joins(scene, crate::ROOT, &mut joins);

    for (node_id, join) in joins {
        let Ok(node) = scene.get_node(node_id) else { continue };
        let Some(part) = &node.part else {
            issues.push(JoinIssue {
                node: node_id,
                node_name: node.name.clone(),
                mine: join.mine.clone(),
                to: join.to.join(", "),
                problem: "node has no part, so no features".into(),
            });
            continue;
        };
        let Some(mine) = part.features.iter().find(|f| f.id == join.mine) else {
            issues.push(JoinIssue {
                node: node_id,
                node_name: node.name.clone(),
                mine: join.mine.clone(),
                to: join.to.join(", "),
                problem: "source feature missing".into(),
            });
            continue;
        };
        let mine_rect = world_rect(mine, &node.transform);

        for target in &join.to {
            match resolve_target(scene, target) {
                Target::Missing => issues.push(JoinIssue {
                    node: node_id,
                    node_name: node.name.clone(),
                    mine: join.mine.clone(),
                    to: target.clone(),
                    problem: "target node/feature missing".into(),
                }),
                Target::NodeOnly => {} // grouping claim, nothing geometric
                Target::Feature(target_id, feature_id) => {
                    let Ok(tnode) = scene.get_node(target_id) else { continue };
                    let tpart = tnode.part.as_ref();
                    let theirs = tpart
                        .and_then(|p| p.features.iter().find(|f| f.id == feature_id));
                    let Some(theirs) = theirs else {
                        issues.push(JoinIssue {
                            node: node_id,
                            node_name: node.name.clone(),
                            mine: join.mine.clone(),
                            to: target.clone(),
                            problem: "target feature missing".into(),
                        });
                        continue;
                    };
                    let theirs_rect = world_rect(theirs, &tnode.transform);
                    if let Err(problem) = check_pairing(&mine_rect, &theirs_rect) {
                        issues.push(JoinIssue {
                            node: node_id,
                            node_name: node.name.clone(),
                            mine: join.mine.clone(),
                            to: target.clone(),
                            problem,
                        });
                    }
                }
            }
        }
    }
    issues
}

enum Target {
    Missing,
    /// A bare node name: no feature named, nothing geometric to check.
    NodeOnly,
    Feature(u32, String),
}

/// Resolve a join target address: a node name, or `name.feature` where
/// the node name may itself contain dots — try every split from the
/// right (feature ids contain dots too, e.g. "attach.x+").
fn resolve_target(scene: &Scene, target: &str) -> Target {
    if find_by_name(scene, target).is_some() {
        return Target::NodeOnly;
    }
    for (pos, _) in target.rmatch_indices('.') {
        let (name_part, feature) = (&target[..pos], &target[pos + 1..]);
        if let Some(id) = find_by_name(scene, name_part) {
            let Ok(n) = scene.get_node(id) else { return Target::Missing };
            if n.part
                .as_ref()
                .is_some_and(|p| p.features.iter().any(|f| f.id == feature))
            {
                return Target::Feature(id, feature.to_string());
            }
            // Name matched but that feature doesn't exist — keep trying
            // splits further left; the feature id may have more dots.
        }
    }
    Target::Missing
}

fn find_by_name(scene: &Scene, name: &str) -> Option<u32> {
    scene
        .arena
        .subtree_ids(crate::ROOT)
        .into_iter()
        .find(|&id| scene.get_node(id).is_ok_and(|n| n.name == name))
}

fn collect_joins(scene: &Scene, id: u32, out: &mut Vec<(u32, Join)>) {
    let Ok(node) = scene.get_node(id) else { return };
    for j in &node.joins {
        out.push((id, j.clone()));
    }
    for &c in &node.children {
        collect_joins(scene, c, out);
    }
}

/// Transform a local feature plane into world space.
fn world_rect(f: &crate::feature::SpatialFeature, t: &Transform) -> PlaneRect {
    let rot = t.rotation;
    let center = t.translation + rot * Vec3::from_array(f.origin);
    let n = (rot * Vec3::from_array(f.normal)).normalize_or_zero();
    let u = (rot * Vec3::from_array(f.u)).normalize_or_zero();
    PlaneRect {
        center,
        normal: n,
        u,
        v: n.cross(u),
        half_u: f.size[0] / 2.0,
        half_v: f.size[1] / 2.0,
    }
}

/// The geometric pairing check. `Ok(())` pairs; `Err(problem)` doesn't.
fn check_pairing(a: &PlaneRect, b: &PlaneRect) -> Result<(), String> {
    // 1. Parallel planes (facing either way).
    let d = a.normal.dot(b.normal).abs();
    if d < PARALLEL_MIN_DOT {
        return Err("normal not parallel".into());
    }
    // 2. Coplanar: centres agree along the normal within tolerance.
    let along = (b.center - a.center).dot(a.normal);
    if along.abs() > TOLERANCE_M {
        return Err(format!("not coplanar (offset {:.1} mm)", along * 1000.0));
    }
    // 3. Overlap: separating-axis test on the two rectangles in the
    //    shared plane — axes a.u, a.v, b.u, b.v.
    let axes = [a.u, a.v, b.u, b.v];
    let offset = b.center - a.center;
    for axis in axes {
        let len = axis.length();
        if len < 0.5 {
            continue;
        }
        let axis = axis / len;
        let ra = a.half_u * a.u.dot(axis).abs() + a.half_v * a.v.dot(axis).abs();
        let rb = b.half_u * b.u.dot(axis).abs() + b.half_v * b.v.dot(axis).abs();
        if offset.dot(axis).abs() > ra + rb + TOLERANCE_M {
            return Err("no overlap".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::{FeatureRole, SpatialFeature};
    use crate::part::PartInfo;
    use crate::Primitive;

    fn face(id: &str, origin: [f32; 3], normal: [f32; 3]) -> SpatialFeature {
        // Pick a u axis in the plane: any axis not parallel to normal.
        let u: [f32; 3] = if normal[0].abs() > 0.5 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        SpatialFeature::new(
            id,
            FeatureRole::Attach,
            origin,
            normal,
            u,
            [0.4, 0.4],
            Some("test".into()),
            None,
        )
        .unwrap()
    }

    /// Two 0.4 m boxes: `a` centred at y=0.2 (top face y=0.4), `b`
    /// centred at y=0.6 (bottom face y=0.4) — faces coincide.
    fn pair_scene() -> Scene {
        let mut scene = Scene::new();
        let a = scene
            .add_primitive(
                "a",
                Primitive::Box { size: [0.4, 0.4, 0.4] },
                None,
                Some(Transform::at([0.0, 0.2, 0.0].into())),
            )
            .unwrap();
        scene
            .set_part_info(
                a,
                Some(PartInfo {
                    part_id: "box-a".into(),
                    features: vec![
                        face("top", [0.0, 0.2, 0.0], [0.0, 1.0, 0.0]),
                        face("side", [0.2, 0.0, 0.0], [1.0, 0.0, 0.0]),
                    ],
                    ..Default::default()
                }),
            )
            .unwrap();
        let b = scene
            .add_primitive(
                "b",
                Primitive::Box { size: [0.4, 0.4, 0.4] },
                None,
                Some(Transform::at([0.0, 0.6, 0.0].into())),
            )
            .unwrap();
        scene
            .set_part_info(
                b,
                Some(PartInfo {
                    part_id: "box-b".into(),
                    features: vec![face("bottom", [0.0, -0.2, 0.0], [0.0, -1.0, 0.0])],
                    ..Default::default()
                }),
            )
            .unwrap();
        scene
    }

    #[test]
    fn coinciding_faces_pair_clean() {
        let mut scene = pair_scene();
        let a = find_by_name(&scene, "a").unwrap();
        scene
            .set_joins(a, vec![Join { mine: "top".into(), to: vec!["b.bottom".into()] }])
            .unwrap();
        let issues = validate_joins(&scene);
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn non_coplanar_faces_fail() {
        let mut scene = pair_scene();
        // b lifted 5 cm: the claimed planes no longer touch.
        let b = find_by_name(&scene, "b").unwrap();
        scene
            .set_transform(b, Transform::at([0.0, 0.65, 0.0].into()))
            .unwrap();
        let a = find_by_name(&scene, "a").unwrap();
        scene
            .set_joins(a, vec![Join { mine: "top".into(), to: vec!["b.bottom".into()] }])
            .unwrap();
        let issues = validate_joins(&scene);
        assert_eq!(issues.len(), 1);
        assert!(issues[0].problem.starts_with("not coplanar"), "{issues:?}");
    }

    #[test]
    fn perpendicular_faces_fail() {
        let mut scene = pair_scene();
        let a = find_by_name(&scene, "a").unwrap();
        // a's SIDE face (x-normal) against b's bottom (y-normal).
        scene
            .set_joins(a, vec![Join { mine: "side".into(), to: vec!["b.bottom".into()] }])
            .unwrap();
        let issues = validate_joins(&scene);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].problem, "normal not parallel");
    }

    #[test]
    fn no_overlap_fails_and_bare_node_passes() {
        let mut scene = pair_scene();
        let a = find_by_name(&scene, "a").unwrap();
        // Overlapping planes, but the a.top rectangle is shifted out of
        // b.bottom's area in x (feature rect 0.4 wide, offset 0.5).
        scene
            .set_transform(a, Transform::at([0.5, 0.2, 0.0].into()))
            .unwrap();
        scene
            .set_joins(a, vec![Join { mine: "top".into(), to: vec!["b.bottom".into()] }])
            .unwrap();
        let issues = validate_joins(&scene);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].problem, "no overlap");

        // Bare-node target: no plane claim, always passes.
        let mut scene = pair_scene();
        let a = find_by_name(&scene, "a").unwrap();
        scene
            .set_joins(a, vec![Join { mine: "top".into(), to: vec!["b".into()] }])
            .unwrap();
        assert!(validate_joins(&scene).is_empty());
    }

    #[test]
    fn missing_targets_reported() {
        let mut scene = pair_scene();
        let a = find_by_name(&scene, "a").unwrap();
        scene
            .set_joins(a, vec![Join { mine: "top".into(), to: vec!["ghost.face".into()] }])
            .unwrap();
        let issues = validate_joins(&scene);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].problem, "target node/feature missing");
    }
}
