//! Deterministic pattern expansion: `inst` nodes become copies with ids
//! `id@0`…`id@n` in index order, so joins address individual instances.
//! Expansion happens after structure expansion, before the build walk.

use crate::model::{InstSpec, Node};

/// Expand every `inst` node in the tree. The original node becomes copy 0
/// (id `id@0`); copies get adjusted transforms. Nested `inst` inside an
/// expanded copy expands too, but nested ids are not namespaced — joins
/// into them are ambiguous unless ids are unique per level.
pub fn expand_inst(nodes: &[Node]) -> Result<Vec<Node>, String> {
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        let node = node.clone();
        match &node.inst {
            None => {
                let mut node = node;
                node.children = expand_inst(&node.children)?;
                out.push(node);
            }
            Some(spec) => {
                let count = spec.count.max(1);
                for i in 0..count {
                    let mut copy = node.clone();
                    let base_id = copy.id.clone().ok_or_else(|| {
                        "inst node needs an id (copies are addressed as id@i)".to_string()
                    })?;
                    if base_id.contains('@') {
                        return Err(format!("inst id '{base_id}' must not contain '@'"));
                    }
                    copy.id = Some(format!("{base_id}@{i}"));
                    apply_step(&mut copy, spec, i);
                    copy.inst = None;
                    copy.children = expand_inst(&copy.children)?;
                    out.push(copy);
                }
            }
        }
    }
    Ok(out)
}

/// Transform adjustment for copy i: linear translation along `along`, or
/// rotation about `axis` through `around` (local space).
fn apply_step(copy: &mut Node, spec: &InstSpec, i: u32) {
    if i == 0 {
        return;
    }
    let mut t = copy.transform.and_then(|t| t.t).unwrap_or([0.0; 3]);
    let mut r = copy.transform.and_then(|t| t.r).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    if let (Some(along), Some(step)) = (spec.along, spec.step) {
        let len = (along[0] * along[0] + along[1] * along[1] + along[2] * along[2]).sqrt();
        let f = step * i as f32 / len;
        t = [t[0] + along[0] * f, t[1] + along[1] * f, t[2] + along[2] * f];
    } else if let Some(axis) = spec.axis.or(spec.along) {
        let angle = (spec.angle.unwrap_or(0.0) * i as f32).to_radians();
        let q = quat_axis_angle(axis, angle);
        // Rotate position about `around` (default: the local origin):
        // t' = around + q*(t-around).
        let around = spec.around.unwrap_or([0.0; 3]);
        let rel = [t[0] - around[0], t[1] - around[1], t[2] - around[2]];
        let rot = rotate(&rel, q);
        t = [around[0] + rot[0], around[1] + rot[1], around[2] + rot[2]];
        r = quat_mul(q, r);
    }
    copy.transform = Some(crate::model::TransformSpec {
        t: Some(t),
        r: Some(r),
        s: copy.transform.and_then(|t| t.s),
    });
}

/// Quaternion for a rotation of `angle` radians about `axis`.
fn quat_axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let (ax, ay, az) = (axis[0] / len, axis[1] / len, axis[2] / len);
    let half = angle / 2.0;
    let s = half.sin();
    [ax * s, ay * s, az * s, half.cos()]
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

/// Rotate vector `v` by unit quaternion `q` ([x, y, z, w]) via
/// v' = v + 2w(qv×v) + 2 qv×(qv×v).
fn rotate(v: &[f32; 3], q: [f32; 4]) -> [f32; 3] {
    let [qx, qy, qz, qw] = q;
    let cross = |a: [f32; 3], b: [f32; 3]| [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let qv = [qx, qy, qz];
    let t = cross(qv, *v);
    let t = [2.0 * t[0], 2.0 * t[1], 2.0 * t[2]];
    let c = cross(qv, t);
    [
        v[0] + qw * t[0] + c[0],
        v[1] + qw * t[1] + c[1],
        v[2] + qw * t[2] + c[2],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NodeType, Params, TransformSpec};

    fn node_with_inst(id: &str, inst: InstSpec) -> Node {
        Node {
            node_type: NodeType::Box,
            id: Some(id.into()),
            name: None,
            transform: Some(TransformSpec { t: Some([1.0, 0.0, 0.0]), r: None, s: None }),
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: Some(inst),
            mirror: None,
            params: Params { size: Some([0.1, 2.0, 0.1]), ..Default::default() },
        }
    }

    #[test]
    fn linear_expansion_ids_and_positions() {
        let nodes = [node_with_inst(
            "stud",
            InstSpec {
                of: None,
                count: 3,
                along: Some([0.0, 0.0, 1.0]),
                step: Some(0.5),
                axis: None,
                angle: None,
                around: None,
            },
        )];
        let out = expand_inst(&nodes).unwrap();
        assert_eq!(out.len(), 3);
        let ids: Vec<&str> = out.iter().filter_map(|n| n.id.as_deref()).collect();
        assert_eq!(ids, ["stud@0", "stud@1", "stud@2"]);
        // Copy 0 unchanged; copy 2 offset 1.0 along +z.
        assert_eq!(out[0].transform.unwrap().t, Some([1.0, 0.0, 0.0]));
        assert_eq!(out[2].transform.unwrap().t, Some([1.0, 0.0, 1.0]));
    }

    #[test]
    fn polar_expansion_rotates() {
        let nodes = [node_with_inst(
            "bay",
            InstSpec {
                of: None,
                count: 4,
                along: None,
                step: None,
                axis: Some([0.0, 1.0, 0.0]),
                angle: Some(90.0),
                around: None,
            },
        )];
        let out = expand_inst(&nodes).unwrap();
        // Copy 2 is rotated 180°: position at (1,0,0) goes to (-1,0,0).
        let t = out[2].transform.unwrap();
        let [x, _, z] = t.t.unwrap();
        assert!((x + 1.0).abs() < 1e-5, "x = {x}");
        assert!(z.abs() < 1e-5, "z = {z}");
    }

    #[test]
    fn nested_inst_expands() {
        let mut parent = node_with_inst(
            "bay",
            InstSpec {
                of: None,
                count: 2,
                along: Some([1.0, 0.0, 0.0]),
                step: Some(3.0),
                axis: None,
                angle: None,
                around: None,
            },
        );
        parent.children = vec![node_with_inst(
            "stud",
            InstSpec {
                of: None,
                count: 2,
                along: Some([0.0, 0.0, 1.0]),
                step: Some(0.5),
                axis: None,
                angle: None,
                around: None,
            },
        )];
        let out = expand_inst(&[parent]).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].children.len(), 2);
        assert_eq!(out[0].children[0].id.as_deref(), Some("stud@0"));
    }

    #[test]
    fn inst_requires_id() {
        let mut n = node_with_inst(
            "x",
            InstSpec { of: None, count: 2, along: Some([1.0, 0.0, 0.0]), step: Some(1.0), axis: None, angle: None, around: None },
        );
        n.id = None;
        assert!(expand_inst(&[n]).is_err());
    }
}
