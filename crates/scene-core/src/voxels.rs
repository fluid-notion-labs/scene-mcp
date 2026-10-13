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
use crate::sweep::triangles;
use crate::Scene;

#[derive(Clone, Copy)]
pub struct VoxelParams {
    /// Voxel edge length (metres).
    pub voxel: f64,
    /// Spacing between voxel centers (metres, <= voxel means overlap).
    pub step: f64,
}

impl Default for VoxelParams {
    fn default() -> Self {
        VoxelParams { voxel: 0.5, step: 0.5 }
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

    // Voxel centers: first center half a voxel in from the bbox corner,
    // then every `step`. Last center may stick out slightly if step < voxel.
    let mut dims = [0usize; 3];
    for a in 0..3 {
        dims[a] = (((maxs[a] - mins[a]) / step).floor() as usize + 1).max(1);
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
                            clip_half(&mut scratch, a, false, center[a] - voxel / 2.0);
                            clip_half(&mut scratch, a, true, center[a] + voxel / 2.0);
                            if scratch.is_empty() {
                                break;
                            }
                        }
                        if !scratch.is_empty() {
                            hit = true;
                            break;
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
    Ok(VoxelResult { dims, solid, tested, bbox: (mins_f, maxs_f), mask, step: step as f64 })
}

/// Human-readable voxel scan report.
pub fn report(r: &VoxelResult) -> String {
    let total = r.dims[0] * r.dims[1] * r.dims[2];
    format!(
        "voxel scan: dims {} x {} x {} = {} voxels, {} solid ({:.1}%)\nbbox min {:?} max {:?}\n",
        r.dims[0],
        r.dims[1],
        r.dims[2],
        total,
        r.solid,
        100.0 * r.solid as f64 / total.max(1) as f64,
        r.bbox.0,
        r.bbox.1
    )
}
