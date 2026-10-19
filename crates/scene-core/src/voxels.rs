//! Exhaustive voxel occupancy scan: sweep a grid of axis-aligned boxes
//! ("voxels") through the whole bounding box of a mesh and classify each
//! as solid (intersects the mesh) or open.
//!
//! Intersection is exact — the triangle is clipped against the voxel box
//! (Sutherland–Hodgman over its six half-spaces), so large flat wall
//! quads correctly mark every voxel they pass through, not just the ones
//! near vertices. A coarse grid index keeps per-voxel candidate lists
//! small: each triangle is bucketed into the voxel positions its own
//! AABB overlaps.
//!
//! Progress is reported through `VoxelEvent`s (one per tested voxel) so
//! callers can visualize the sweep. Layers build bottom-up, and the
//! x-columns within a layer run in parallel (rayon); a finished layer's
//! events are replayed sequentially, so the visualization still reads
//! like a printer.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::scan::clip_half;

/// Tolerance for voxel box clip bounds (metres): lets faces exactly on a
/// voxel plane register as zero-thickness touches instead of randomly
/// vanishing to f32 rounding.
pub(crate) const TOUCH_EPS: f32 = 1e-4;
use crate::sweep::triangles;
use crate::Scene;

#[derive(Clone, Copy)]
pub struct VoxelParams {
    /// Voxel edge length (metres).
    pub voxel: f64,
    /// Spacing between voxel centers (metres, <= voxel means overlap).
    pub step: f64,
    /// Optional grid corner in the scaled frame (metres). When set, voxel
    /// centers land at `origin + (i + 0.5) * step` regardless of the mesh
    /// bbox — this is how a `wallgrid::GridFit` anchors the grid to the
    /// walls. Default: mesh bbox corner.
    pub origin: Option<[f64; 3]>,
}

impl Default for VoxelParams {
    fn default() -> Self {
        VoxelParams { voxel: 0.5, step: 0.5, origin: None }
    }
}

/// Per-voxel progress event. Coordinates are in the scaled (world) frame.
#[derive(Clone, Debug)]
pub enum VoxelEvent {
    Voxel { index: [usize; 3], center: [f32; 3], size: [f32; 3], solid: bool },
}

#[derive(Clone)]
pub struct VoxelResult {
    /// Grid dimensions (x, y, z) in voxel steps.
    pub dims: [usize; 3],
    pub solid: usize,
    pub tested: usize,
    /// Mesh bbox in the scaled frame (min, max).
    pub bbox: ([f64; 3], [f64; 3]),
    /// Occupancy mask, index = (x * dims[1] + y) * dims[2] + z.
    pub mask: Vec<bool>,
    /// Open voxels NOT connected to the outside (enclosed air: rooms,
    /// roof void). Index like `mask`. Empty unless interior fill ran.
    pub interior: Vec<bool>,
    /// Grid corner in the scaled frame (bbox min, or the anchor origin).
    pub origin: [f64; 3],
    /// Spacing between voxel centres in the scaled frame.
    pub step: f64,
}

impl VoxelResult {
    /// Convert to the occupancy grid the layout extractor consumes.
    pub fn to_grid(&self) -> crate::layout::Grid {
        crate::layout::Grid {
            origin: self.bbox.0,
            dims: self.dims,
            step: self.step,
            solid: self.mask.clone(),
        }
    }
}

/// Sweep the whole mesh bbox with voxels and classify each one.
///
/// `events`, if given, receives a `VoxelEvent::Voxel` per tested voxel,
/// layer by layer from the bottom up.
pub fn voxel_scan(
    scene: &Scene,
    scale: [f64; 3],
    p: &VoxelParams,
    mut events: Option<&mut dyn FnMut(&VoxelEvent)>,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<VoxelResult> {
    let tris = triangles(scene)?;
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
        anyhow::bail!("scan cancelled");
    }
    if tris.is_empty() {
        anyhow::bail!("no mesh triangles");
    }
    let voxel = p.voxel.max(1e-3) as f32;
    let step = p.step.max(1e-3) as f32;

    // Pre-scale every triangle once; per-voxel tests reuse these.
    let scaled: Vec<[[f32; 3]; 3]> = tris
        .iter()
        .map(|t| {
            [
                [t[0][0] * scale[0] as f32, t[0][1] * scale[1] as f32, t[0][2] * scale[2] as f32],
                [t[1][0] * scale[0] as f32, t[1][1] * scale[1] as f32, t[1][2] * scale[2] as f32],
                [t[2][0] * scale[0] as f32, t[2][1] * scale[1] as f32, t[2][2] * scale[2] as f32],
            ]
        })
        .collect();
    let mut mins = [f32::INFINITY; 3];
    let mut maxs = [f32::NEG_INFINITY; 3];
    let mut boxes = Vec::with_capacity(scaled.len());
    for t in &scaled {
        let mut bmin = [f32::INFINITY; 3];
        let mut bmax = [f32::NEG_INFINITY; 3];
        for v in t {
            for a in 0..3 {
                bmin[a] = bmin[a].min(v[a]);
                bmax[a] = bmax[a].max(v[a]);
                mins[a] = mins[a].min(v[a]);
                maxs[a] = maxs[a].max(v[a]);
            }
        }
        boxes.push((bmin, bmax));
    }

    // Voxel centers: first center half a voxel in from the grid corner
    // (bbox min, or the caller's anchor origin), then every `step`. The
    // grid extends far enough to cover the mesh bbox.
    if let Some(o) = p.origin {
        for a in 0..3 {
            mins[a] = o[a] as f32;
        }
    }
    let mut dims = [0usize; 3];
    for a in 0..3 {
        dims[a] = (((maxs[a] - mins[a]) / step).ceil() as usize).max(1);
    }

    // Bucket triangles by voxel index range covered by their AABB
    // (expanded by half a voxel for boundary cases). Stored as CSR
    // (counts, offsets, flat list) — one allocation per triangle list
    // bucket would blow up memory at fine voxel sizes.
    let nbuckets = dims[0] * dims[1] * dims[2];
    let cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    let mut count = vec![0u32; nbuckets];
    let mut ranges: Vec<[[u32; 2]; 3]> = Vec::with_capacity(boxes.len());
    for (ti, (bmin, bmax)) in boxes.iter().enumerate() {
        if ti % 4096 == 0 && cancelled() {
            anyhow::bail!("scan cancelled");
        }
        let mut range = [[0u32; 2]; 3];
        for a in 0..3 {
            let lo = ((bmin[a] - voxel / 2.0 - mins[a]) / step).floor();
            let hi = ((bmax[a] + voxel / 2.0 - mins[a]) / step).floor();
            range[a][0] = lo.max(0.0) as u32;
            range[a][1] = (hi as usize).min(dims[a] - 1) as u32;
        }
        for x in range[0][0]..=range[0][1] {
            for y in range[1][0]..=range[1][1] {
                for z in range[2][0]..=range[2][1] {
                    count[(x as usize * dims[1] + y as usize) * dims[2] + z as usize] += 1;
                }
            }
        }
        ranges.push(range);
    }
    let mut offset = Vec::with_capacity(nbuckets + 1);
    let mut total = 0u32;
    for c in &count {
        offset.push(total);
        total += *c;
    }
    offset.push(total);
    let mut fill = offset.clone();
    let mut bucket_items = vec![0u32; total as usize];
    for (ti, range) in ranges.iter().enumerate() {
        let [xr, yr, zr] = *range;
        for x in xr[0]..=xr[1] {
            for y in yr[0]..=yr[1] {
                for z in zr[0]..=zr[1] {
                    let b = (x as usize * dims[1] + y as usize) * dims[2] + z as usize;
                    bucket_items[fill[b] as usize] = ti as u32;
                    fill[b] += 1;
                }
            }
        }
    }
    drop(fill);
    drop(count);

    // Layers build bottom-up; within a layer the x-columns run in
    // parallel (rayon). A finished layer's events are replayed on the
    // calling thread, so visualization order stays layer-by-layer like
    // a printer even though column order inside a layer is arbitrary.
    let mut tested = 0usize;
    let mut solid = 0usize;
    let mut mask = vec![false; dims[0] * dims[1] * dims[2]];
    for y in 0..dims[1] {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("scan cancelled");
        }
        let cy = mins[1] + (y as f32 + 0.5) * step;
        let cols: Vec<Vec<bool>> = (0..dims[0])
            .into_par_iter()
            .map(|x| {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return Vec::new();
                }
                let cx = mins[0] + (x as f32 + 0.5) * step;
                let mut col = vec![false; dims[2]];
                let mut scratch: Vec<[f32; 3]> = Vec::with_capacity(16);
                for z in 0..dims[2] {
                    let cz = mins[2] + (z as f32 + 0.5) * step;
                    let center = [cx, cy, cz];
                    let b = (x * dims[1] + y) * dims[2] + z;
                    let mut hit = false;
                    let bucket = &bucket_items[offset[b] as usize..offset[b + 1] as usize];
                    for &ti in bucket {
                        scratch.clear();
                        scratch.extend_from_slice(&scaled[ti as usize]);
                        for a in 0..3 {
                            // Bounds widened by TOUCH_EPS so faces lying
                            // exactly on a voxel plane survive as
                            // degenerate polygons and the orientation rule
                            // below decides them; without the widening,
                            // f32 rounding at grid planes makes the
                            // inclusive comparison fail randomly per side.
                            clip_half(&mut scratch, a, false, center[a] - voxel / 2.0 - TOUCH_EPS);
                            clip_half(&mut scratch, a, true, center[a] + voxel / 2.0 + TOUCH_EPS);
                            if scratch.is_empty() {
                                break;
                            }
                        }
                        // A voxel merely TOUCHED by a coplanar face has a
                        // zero-thickness overlap — no material inside the
                        // voxel, so it stays open. Required for anchored
                        // grids: wall faces sit exactly on voxel planes.
                        if !scratch.is_empty() {
                            // Zero-thickness overlaps (a face exactly on a
                            // voxel boundary plane) need orientation: the
                            // voxel holds material iff the face's outward
                            // normal points AWAY from the voxel center.
                            // This is what makes anchored grids read walls
                            // as exactly k voxels regardless of float
                            // rounding at the grid planes.
                            let (mut los, mut his) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                            for p in &scratch {
                                for a in 0..3 {
                                    los[a] = los[a].min(p[a]);
                                    his[a] = his[a].max(p[a]);
                                }
                            }
                            let degenerate: Vec<usize> =
                                (0..3).filter(|&a| his[a] - los[a] <= 1e-5).collect();
                            let solid = match degenerate.len() {
                                0 => true,
                                1 => {
                                    let a = degenerate[0];
                                    let c = los[a];
                                    // Newell normal of the clipped polygon
                                    // (clipping preserves the plane).
                                    let mut n = [0.0f64; 3];
                                    let m = scratch.len();
                                    for i in 0..m {
                                        let p = scratch[i];
                                        let q = scratch[(i + 1) % m];
                                        n[0] += (p[1] - q[1]) as f64 * (p[2] + q[2]) as f64;
                                        n[1] += (p[2] - q[2]) as f64 * (p[0] + q[0]) as f64;
                                        n[2] += (p[0] - q[0]) as f64 * (p[1] + q[1]) as f64;
                                    }
                                    n[a] * ((center[a] - c) as f64) < 0.0
                                }
                                _ => false,
                            };
                            if solid {
                                hit = true;
                                break;
                            }
                        }
                    }
                    col[z] = hit;
                }
                col
            })
            .collect();
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("scan cancelled");
        }
        for (x, col) in cols.into_iter().enumerate() {
            let cx = mins[0] + (x as f32 + 0.5) * step;
            for (z, hit) in col.into_iter().enumerate() {
                let center = [cx, cy, mins[2] + (z as f32 + 0.5) * step];
                tested += 1;
                if hit {
                    solid += 1;
                    mask[(x * dims[1] + y) * dims[2] + z] = true;
                }
                if let Some(cb) = events.as_deref_mut() {
                    cb(&VoxelEvent::Voxel {
                        index: [x, y, z],
                        center,
                        size: [voxel; 3],
                        solid: hit,
                    });
                }
            }
        }
    }

    let mins_f = [mins[0] as f64, mins[1] as f64, mins[2] as f64];
    let maxs_f = [maxs[0] as f64, maxs[1] as f64, maxs[2] as f64];
    Ok(VoxelResult {
        dims,
        solid,
        tested,
        bbox: (mins_f, maxs_f),
        mask,
        interior: Vec::new(),
        origin: mins_f,
        step: step as f64,
    })
}

/// Parity fill along one axis: for each column perpendicular to `axis`,
/// collect runs of surface-solid voxels, pair them consecutively, and
/// mark the interval between each pair as solid material. Surface
/// voxelization only marks voxels touched by triangles, so a wall's
/// interior reads open; pairing the two surface sheets recovers the
/// material body. Unpaired runs (openings, noise) are left alone.
/// Returns the extra-solid mask (to be OR-ed with `mask`).
pub fn parity_fill(r: &VoxelResult, axis: usize) -> Vec<bool> {
    let dims = r.dims;
    let [dx, dy, dz] = [dims[0], dims[1], dims[2]];
    let n = dx * dy * dz;
    let mut out = vec![false; n];
    let idx = |x: usize, y: usize, z: usize| (x * dy + y) * dz + z;
    let (b, c) = match axis {
        0 => (1usize, 2usize),
        2 => (0usize, 1usize),
        _ => panic!("parity fill runs along x or z"),
    };
    let db = dims[b];
    let dc = dims[c];
    let mut p = [0usize; 3];
    for bi in 0..db {
        p[b] = bi;
        for ci in 0..dc {
            p[c] = ci;
            // Collect runs along the axis.
            let mut runs: Vec<(usize, usize)> = Vec::new();
            let mut cur: Option<usize> = None;
            for i in 0..dims[axis] {
                p[axis] = i;
                if r.mask[idx(p[0], p[1], p[2])] {
                    if cur.is_none() {
                        cur = Some(i);
                    }
                } else if let Some(st) = cur.take() {
                    runs.push((st, i - 1));
                }
            }
            if let Some(st) = cur.take() {
                runs.push((st, dims[axis] - 1));
            }
            // Pair consecutively and fill.
            for w in runs.chunks(2) {
                if w.len() == 2 {
                    for i in w[0].0..=w[1].1 {
                        p[axis] = i;
                        out[idx(p[0], p[1], p[2])] = true;
                    }
                }
            }
        }
    }
    out
}

/// Flood-fill interior air: every open voxel reachable from the grid's
/// outer shell is exterior; open voxels never reached are enclosed air
/// (rooms, roof void). Returns the interior mask (empty if the grid has
/// no open voxels).
pub fn interior_fill(r: &VoxelResult) -> Vec<bool> {
    let [dx, dy, dz] = [r.dims[0], r.dims[1], r.dims[2]];
    let n = dx * dy * dz;
    let mut exterior = vec![false; n];
    let idx = |x: usize, y: usize, z: usize| (x * dy + y) * dz + z;
    let mut queue: Vec<usize> = Vec::new();
    // Seed: open voxels on the six boundary faces.
    for x in 0..dx {
        for y in 0..dy {
            for z in 0..dz {
                let on_shell = x == 0 || x == dx - 1 || y == 0 || y == dy - 1 || z == 0 || z == dz - 1;
                if on_shell && !r.mask[idx(x, y, z)] {
                    let i = idx(x, y, z);
                    exterior[i] = true;
                    queue.push(i);
                }
            }
        }
    }
    let mut head = 0usize;
    while head < queue.len() {
        let i = queue[head];
        head += 1;
        let z = i % dz;
        let y = (i / dz) % dy;
        let x = i / (dz * dy);
        let mut push = |nx: usize, ny: usize, nz: usize| {
            let j = idx(nx, ny, nz);
            if !exterior[j] && !r.mask[j] {
                exterior[j] = true;
                queue.push(j);
            }
        };
        if x > 0 { push(x - 1, y, z); }
        if x + 1 < dx { push(x + 1, y, z); }
        if y > 0 { push(x, y - 1, z); }
        if y + 1 < dy { push(x, y + 1, z); }
        if z > 0 { push(x, y, z - 1); }
        if z + 1 < dz { push(x, y, z + 1); }
    }
    (0..n).map(|i| !r.mask[i] && !exterior[i]).collect()
}

/// Human-readable voxel scan report.
pub fn report(r: &VoxelResult) -> String {
    let total = r.dims[0] * r.dims[1] * r.dims[2];
    let mut s = format!(
        "voxel scan: dims {} x {} x {} = {} voxels, {} solid ({:.1}%)\nbbox min {:?} max {:?}\n",
        r.dims[0],
        r.dims[1],
        r.dims[2],
        total,
        r.solid,
        100.0 * r.solid as f64 / total.max(1) as f64,
        r.bbox.0,
        r.bbox.1
    );
    if !r.interior.is_empty() {
        let interior = r.interior.iter().filter(|&&b| b).count();
        s.push_str(&format!("interior air: {interior} voxels\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::MeshData;
    use crate::primitive::Primitive;
    use crate::scene::Scene;
    use crate::transform::Transform;

    /// Hollow 2 m cube: six 0.1 m slabs, sealed. Interior air is
    /// 1.8 m^3 of enclosed space.
    fn hollow_cube() -> Scene {
        let mut scene = Scene::new();
        let t = 0.1f32;
        let c = 1.0f32;
        let h = 1.0f32; // half of 2 m
        let slabs: [(&str, [f32; 3], [f32; 3]); 6] = [
            ("x-", [t, 2.0, 2.0], [t / 2.0, c, c]),
            ("x+", [t, 2.0, 2.0], [2.0 - t / 2.0, c, c]),
            ("y-", [2.0, t, 2.0], [c, t / 2.0, c]),
            ("y+", [2.0, t, 2.0], [c, 2.0 - t / 2.0, c]),
            ("z-", [2.0, 2.0, t], [c, c, t / 2.0]),
            ("z+", [2.0, 2.0, t], [c, c, 2.0 - t / 2.0]),
        ];
        for (name, size, at) in slabs {
            let mesh = MeshData::box_mesh(&size);
            scene
                .add_primitive(
                    name,
                    Primitive::Imported { mesh, texture: None },
                    None,
                    Some(Transform::at(glam::Vec3::from_slice(&at))),
                )
                .unwrap();
        }
        scene
    }

    #[test]
    fn anchored_scan_and_interior_fill() {
        let scene = hollow_cube();
        // Step 0.05: each 0.1 m wall is exactly 2 voxels thick, and the
        // bbox corner coincides with the shell outer planes.
        let params = VoxelParams { voxel: 0.05, step: 0.05, origin: Some([0.0; 3]) };
        let r = voxel_scan(&scene, [1.0; 3], &params, None, None).unwrap();
        assert_eq!(r.dims, [40, 40, 40]);
        // Grid origin anchored at 0, not the mesh corner.
        assert_eq!(r.origin, [0.0; 3]);
        // Interior: 36^3 open voxels enclosed by the shell.
        let interior = interior_fill(&r);
        let idx3 = |x: usize, y: usize, z: usize| (x * r.dims[1] + y) * r.dims[2] + z;
        let runrow: Vec<usize> = (0..40).map(|x| r.mask[idx3(x,20,20)] as usize).collect();
        eprintln!("DEBUG run={:?} solid={}", runrow, r.solid);
        let mut opencells = vec![];
        for x in 0..40 { for y in 0..40 { for z in 0..40 {
            let shell = x==0||x==39||y==0||y==39||z==0||z==39;
            if shell && !r.mask[idx3(x,y,z)] && opencells.len() < 10 { opencells.push((x,y,z)); }
        }}}
        eprintln!("DEBUG open shell cells (first 10): {:?}", opencells);
        let n: usize = interior.iter().filter(|&&b| b).count();
        assert_eq!(n, 36 * 36 * 36, "sealed cube: all enclosed air is interior");
        // Wall cross-section: a column through the x- wall has a solid
        // run of exactly 2 (k), open on both sides.
        let idx = |x: usize, y: usize, z: usize| (x * r.dims[1] + y) * r.dims[2] + z;
        let y = 20;
        let z = 20;
        let run: Vec<bool> = (0..40).map(|x| r.mask[idx(x, y, z)]).collect();
        assert!(run[0] && run[1] && !run[2], "x- wall = 2-voxel solid run");
        assert!(!run[37] && run[38] && run[39], "x+ wall = 2-voxel solid run");
    }
}
