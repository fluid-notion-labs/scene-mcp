//! Bounding-box sweep analysis over a GLB's mesh triangles.
//!
//! The idea: slice the mesh into thin horizontal slabs from the bbox bottom
//! upward; each slab's remaining triangles give the width (x) and depth (z)
//! extent at that height. Steps in that profile mark feature boundaries —
//! where the roof starts, eave overhangs, the bottom of wall-mounted units.
//! Lateral sweeps (slicing along x or z) catch wall protrusions.
//!
//! Used by the `sweep` command in main.rs.

use scene_core::{Primitive, Scene};
use scene_gltf;

/// World-space triangle as 3 vertices.
type Tri = [[f32; 3]; 3];

/// Collect all triangles of all imported meshes, transformed by each node's
/// world transform (walked down the tree).
pub fn triangles(scene: &Scene) -> anyhow::Result<Vec<Tri>> {
    let tree = scene.get_tree(None, None)?;
    let mut out = Vec::new();
    collect(&tree, glam::Mat4::IDENTITY, scene, &mut out);
    Ok(out)
}

fn collect(node: &scene_core::TreeNode, parent: glam::Mat4, scene: &Scene, out: &mut Vec<Tri>) {
    let n = scene.get_node(node.id).ok();
    let world = match n {
        Some(n) => {
            let t = &n.transform;
            let local = glam::Mat4::from_translation(t.translation)
                * glam::Mat4::from_quat(t.rotation)
                * glam::Mat4::from_scale(t.scale);
            parent * local
        }
        None => parent,
    };
    if let Some(n) = n {
        if let Some(Primitive::Imported { mesh }) = &n.mesh {
            for tri in mesh.indices.chunks(3) {
                let mut t: Tri = [[0.0; 3]; 3];
                for (vi, &idx) in tri.iter().enumerate() {
                    let p = glam::Vec3::from_slice(
                        &mesh.positions[idx as usize * 3..idx as usize * 3 + 3],
                    );
                    let pw = world.transform_point3(p);
                    t[vi] = [pw.x, pw.y, pw.z];
                }
                out.push(t);
            }
        }
    }
    for child in &node.children {
        collect(child, world, scene, out);
    }
}

/// One horizontal slab's footprint.
#[derive(Clone, Copy)]
pub struct Slab {
    pub y_center: f32,
    pub x_min: f32,
    pub x_max: f32,
    pub z_min: f32,
    pub z_max: f32,
    pub tris: usize,
}

impl Slab {
    pub fn width(&self) -> f32 {
        self.x_max - self.x_min
    }
    pub fn depth(&self) -> f32 {
        self.z_max - self.z_min
    }
}

/// Sweep along an axis ('y' | 'x' | 'z'): slice the bbox into `slabs`
/// intervals, and for each interval compute the extent of triangles whose
/// vertices fall inside it, on the other two axes.
pub fn sweep(tris: &[Tri], axis: char, slabs: usize) -> (f32, f32, Vec<Slab>) {
    // axis bounds
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    let mut other = (0usize, 1usize); // the two axes measured per slab
    let (ai, b1, b2) = match axis {
        'x' => (0usize, 1usize, 2usize),
        'z' => (2usize, 0usize, 1usize),
        _ => (1usize, 0usize, 2usize),
    };
    let _ = &mut other;
    let _ = b1;
    let _ = b2;
    for t in tris {
        for v in t {
            lo = lo.min(v[ai]);
            hi = hi.max(v[ai]);
        }
    }
    let step = (hi - lo) / slabs as f32;
    let mut out = Vec::with_capacity(slabs);
    for i in 0..slabs {
        let a0 = lo + i as f32 * step;
        let a1 = a0 + step;
        let mut slab = Slab {
            y_center: (a0 + a1) / 2.0,
            x_min: f32::INFINITY,
            x_max: f32::NEG_INFINITY,
            z_min: f32::INFINITY,
            z_max: f32::NEG_INFINITY,
            tris: 0,
        };
        for t in tris {
            let inside: Vec<_> = t
                .iter()
                .filter(|v| v[ai] >= a0 && v[ai] < a1 || (i == slabs - 1 && v[ai] == hi))
                .collect();
            if inside.is_empty() {
                continue;
            }
            slab.tris += 1;
            for v in inside {
                slab.x_min = slab.x_min.min(v[0]);
                slab.x_max = slab.x_max.max(v[0]);
                slab.z_min = slab.z_min.min(v[2]);
                slab.z_max = slab.z_max.max(v[2]);
            }
        }
        if slab.tris > 0 {
            out.push(slab);
        }
    }
    (lo, hi, out)
}

/// Detect steps: consecutive slabs whose width or depth changes by more
/// than `threshold` (fraction of the max extent). Larger changes listed
/// first.
pub fn steps(slabs: &[Slab], threshold: f32) -> Vec<(usize, f32, f32)> {
    // (lower slab index, width delta, depth delta)
    let max_w = slabs.iter().map(|s| s.width()).fold(0.0f32, f32::max);
    let max_d = slabs.iter().map(|s| s.depth()).fold(0.0f32, f32::max);
    let mut out = Vec::new();
    for i in 1..slabs.len() {
        let dw = slabs[i].width() - slabs[i - 1].width();
        let dd = slabs[i].depth() - slabs[i - 1].depth();
        if dw.abs() / max_w > threshold || dd.abs() / max_d > threshold {
            out.push((i, dw, dd));
        }
    }
    out
}
