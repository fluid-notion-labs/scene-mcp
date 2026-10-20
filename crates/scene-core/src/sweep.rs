//! Bounding-box sweep analysis over a scene's mesh triangles.
//!
//! The idea: slice the mesh into thin slabs along an axis (usually Y, from
//! the bbox bottom upward); each slab's triangles give the extent on the
//! other two axes at that height. Steps in that profile mark feature
//! boundaries — where the roof starts, eave overhangs, the bottom of
//! wall-mounted units. Lateral sweeps (slicing along x or z) catch wall
//! protrusions.
//!
//! Shared by the `scene-gen sweep` CLI and the `sweep_bbox` MCP tool.

use crate::{Primitive, Scene, TreeNode};

/// World-space triangle as 3 vertices.
type Tri = [[f32; 3]; 3];

/// World-space triangles of one node's subtree, with the same transform
/// logic as [`triangles`]. Used to raycast against a single mesh (e.g. the
/// terrain) without hitting other parts.
pub fn triangles_subtree(scene: &Scene, root: u32) -> anyhow::Result<Vec<Tri>> {
    let tree = scene.get_tree(None, None)?;
    let node = find_node(&tree, root).ok_or_else(|| anyhow::anyhow!("node {root} not in tree"))?;
    let mut out = Vec::new();
    collect(&node, glam::Mat4::IDENTITY, scene, &mut out);
    Ok(out)
}

fn find_node(node: &TreeNode, id: u32) -> Option<TreeNode> {
    if node.id == id {
        return Some(node.clone());
    }
    node.children.iter().find_map(|c| find_node(c, id))
}

/// Ground height at (x, z): the highest world-space triangle intersection
/// of the vertical line through the point. Horizontal (degenerate) tris
/// in xz are skipped. `None` when nothing covers the point.
pub fn ground_y_at(tris: &[Tri], x: f32, z: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for t in tris {
        let [a, b, c] = t;
        // 2D barycentric test in the xz plane.
        let (ax, az) = (a[0], a[2]);
        let (bx, bz) = (b[0], b[2]);
        let (cx, cz) = (c[0], c[2]);
        let det = (bz - cz) * (ax - cx) + (cx - bx) * (az - cz);
        if det.abs() < 1e-9 {
            continue; // vertical/degenerate in xz
        }
        let l1 = ((bz - cz) * (x - cx) + (cx - bx) * (z - cz)) / det;
        let l2 = ((cz - az) * (x - cx) + (ax - cx) * (z - cz)) / det;
        let l3 = 1.0 - l1 - l2;
        if l1 < -1e-6 || l2 < -1e-6 || l3 < -1e-6 {
            continue;
        }
        let y = l1 * a[1] + l2 * b[1] + l3 * c[1];
        if best.map_or(true, |b| y > b) {
            best = Some(y);
        }
    }
    best
}

/// Collect all triangles of all imported meshes, transformed by each node's
/// world transform (walked down the tree).
pub fn triangles(scene: &Scene) -> anyhow::Result<Vec<Tri>> {
    let tree = scene.get_tree(None, None)?;
    let mut out = Vec::new();
    collect(&tree, glam::Mat4::IDENTITY, scene, &mut out);
    Ok(out)
}

fn collect(node: &TreeNode, parent: glam::Mat4, scene: &Scene, out: &mut Vec<Tri>) {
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
        if let Some(Primitive::Imported { mesh, .. }) = &n.mesh {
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

/// One slab's bounding box. `center` is the slab centre along the sweep
/// axis; `min`/`max` are the extents of the slab's triangles on x/y/z.
#[derive(Clone, Copy)]
pub struct Slab {
    pub center: f32,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub tris: usize,
}

impl Slab {
    pub fn extent(&self, axis: usize) -> f32 {
        self.max[axis] - self.min[axis]
    }
}

/// Axis index for a sweep axis character ('x' = 0, 'y' = 1, 'z' = 2).
pub fn axis_index(axis: char) -> usize {
    match axis {
        'x' => 0,
        'z' => 2,
        _ => 1,
    }
}

/// The two axes measured per slab, in report order (width, depth).
/// y sweep -> (x, z); x sweep -> (z, y); z sweep -> (x, y).
pub fn cross_axes(axis: char) -> (usize, usize) {
    match axis {
        'x' => (2, 1),
        'z' => (0, 1),
        _ => (0, 2),
    }
}

/// Sweep along an axis: slice the bbox into `slabs` intervals, and for each
/// interval compute the bounding box of the triangles whose vertices fall
/// inside it.
pub fn sweep(tris: &[Tri], axis: char, slabs: usize) -> (f32, f32, Vec<Slab>) {
    let ai = axis_index(axis);
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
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
            center: (a0 + a1) / 2.0,
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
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
                for a in 0..3 {
                    slab.min[a] = slab.min[a].min(v[a]);
                    slab.max[a] = slab.max[a].max(v[a]);
                }
            }
        }
        if slab.tris > 0 {
            out.push(slab);
        }
    }
    (lo, hi, out)
}

/// Detect steps: consecutive slabs whose extents on the two cross axes
/// change by more than `threshold` (fraction of the max extent). Returns
/// (lower slab index, extent delta on cross axis 0, delta on cross axis 1).
pub fn steps(slabs: &[Slab], axis: char, threshold: f32) -> Vec<(usize, f32, f32)> {
    let (a, b) = cross_axes(axis);
    let max_a = slabs.iter().map(|s| s.extent(a)).fold(0.0f32, f32::max);
    let max_b = slabs.iter().map(|s| s.extent(b)).fold(0.0f32, f32::max);
    let mut out = Vec::new();
    for i in 1..slabs.len() {
        let da = slabs[i].extent(a) - slabs[i - 1].extent(a);
        let db = slabs[i].extent(b) - slabs[i - 1].extent(b);
        if da.abs() / max_a > threshold || db.abs() / max_b > threshold {
            out.push((i, da, db));
        }
    }
    out
}

/// Body bounding box robust to sparse fringe geometry: generative
/// meshes (Meshy & friends) often carry a sloped base skirt that
/// extends the raw AABB well past the model, which then skews every
/// face-anchored computation. Percentile-trims `trim_pct` percent of
/// vertices off each end per axis (e.g. 0.5); pass 0 for the exact
/// bbox.
pub fn body_bbox(tris: &[Tri], trim_pct: f64) -> ([f64; 3], [f64; 3]) {
    if trim_pct <= 0.0 {
        return bbox(tris);
    }
    let mut vals: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for t in tris {
        for v in t {
            for a in 0..3 {
                vals[a].push(v[a]);
            }
        }
    }
    let mut mins = [0.0f64; 3];
    let mut maxs = [0.0f64; 3];
    for a in 0..3 {
        vals[a].sort_by(|x, y| x.partial_cmp(y).unwrap());
        let n = vals[a].len();
        let lo = (((n as f64 - 1.0) * trim_pct / 100.0).floor() as usize).min(n - 1);
        let hi = (((n as f64 - 1.0) * (100.0 - trim_pct) / 100.0).ceil() as usize).min(n - 1);
        mins[a] = vals[a][lo] as f64;
        maxs[a] = vals[a][hi] as f64;
    }
    (mins, maxs)
}

/// Body dimensions (see [`body_bbox`]): robust per-axis extents.
pub fn body_dims(tris: &[Tri], trim_pct: f64) -> [f64; 3] {
    let (mins, maxs) = body_bbox(tris, trim_pct);
    [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]]
}

/// Per-axis scale to apply to a mesh so its footprint matches real-world
/// dimensions: x/z from the footprint, y as the geometric mean of x/z.
pub fn suggested_scale(dims: [f64; 3], footprint: [f64; 2]) -> [f64; 3] {
    let sx = if dims[0] > 1e-6 { footprint[0] / dims[0] } else { 1.0 };
    let sz = if dims[2] > 1e-6 { footprint[1] / dims[2] } else { 1.0 };
    let sy = (sx * sz).sqrt();
    [sx, sy, sz]
}

/// Global bounding box of the triangles: (mins, maxs).
pub fn bbox(tris: &[Tri]) -> ([f64; 3], [f64; 3]) {
    let mut mins = [f64::INFINITY; 3];
    let mut maxs = [f64::NEG_INFINITY; 3];
    for t in tris {
        for v in t {
            for a in 0..3 {
                mins[a] = mins[a].min(v[a] as f64);
                maxs[a] = maxs[a].max(v[a] as f64);
            }
        }
    }
    (mins, maxs)
}

/// Human-readable sweep report: header, per-slab table, detected steps.
/// `scale` is applied to all reported numbers; `scaled` controls whether
/// the header mentions it.
pub fn report(tris: &[Tri], axis: char, slabs: usize, threshold: f32, scale: [f64; 3], scaled: bool) -> String {
    let sc = |v: f32, a: usize| v as f64 * scale[a];
    let (lo, hi, profile) = sweep(tris, axis, slabs);
    let (wa, da) = cross_axes(axis);
    let wlabel = ["width(x)", "height(y)", "depth(z)"][wa];
    let dlabel = ["width(x)", "height(y)", "depth(z)"][da];
    let mut out = String::new();
    out.push_str(&format!(
        "axis {axis}: {lo:.3} .. {hi:.3} (mesh units), {} slabs, {} triangles\n",
        profile.len(),
        tris.len()
    ));
    if scaled {
        out.push_str(&format!(
            "scale for reporting: [{:.4}, {:.4}, {:.4}]\n",
            scale[0], scale[1], scale[2]
        ));
    }
    out.push_str(&format!(
        "{:>4} {:>10} {:>10} {:>10} {:>8}\n",
        "#", "center", wlabel, dlabel, "tris"
    ));
    for (n, s) in profile.iter().enumerate() {
        out.push_str(&format!(
            "{:>4} {:>10.3} {:>10.3} {:>10.3} {:>8}\n",
            n,
            sc(s.center, axis_index(axis)),
            sc(s.extent(wa), wa),
            sc(s.extent(da), da),
            s.tris
        ));
    }
    let steps = steps(&profile, axis, threshold);
    if steps.is_empty() {
        out.push_str(&format!("\nno steps above {:.0}%", threshold * 100.0));
    } else {
        out.push_str(&format!(
            "\nsteps (extent change > {:.0}%):\n",
            threshold * 100.0
        ));
        for (idx, dw, dd) in steps {
            let s = &profile[idx];
            let lower = &profile[idx - 1];
            let c = sc((s.center + lower.center) / 2.0, axis_index(axis));
            out.push_str(&format!(
                "  between slabs {}-{} at {:.3}: {wlabel} {:+.3}, {dlabel} {:+.3}\n",
                idx - 1,
                idx,
                c,
                sc(dw, wa),
                sc(dd, da)
            ));
        }
    }
    out
}
