//! Wall-grid fitting: anchor a voxel grid to the building's walls so the
//! wall construction tiles exactly.
//!
//! The fitted grid serves fine building scans: the voxel edge is
//! `t / k` (wall thickness divided into an integer count), and the grid
//! origin is shifted so the dominant outer wall planes land on voxel
//! boundary planes (best-effort per axis when opposite walls are not a
//! whole number of voxels apart — the residual is reported per side).
//!
//! Wall thickness is measured by casting axis-aligned rays inward from
//! each side's dominant wall plane and taking the gap between the first
//! two mesh crossings (outer surface → inner surface of the same wall).
//! The pooled samples' median is `t`; per-side medians are reported so
//! mixed wall constructions are visible.
//!
//! v1 assumes bbox-aligned facades (generative massing models are);
//! a `yaw` field will be added with a rotated grid if ever needed.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::scan::{extract_planes, scan, Plane, ScanParams, SideScan};
use crate::voxels::TOUCH_EPS;
use crate::sweep::triangles;
use crate::Scene;

/// One side's fitted outer wall plane.
#[derive(Clone, Debug)]
pub struct SideFit {
    /// e.g. "x-", "z+".
    pub side: String,
    /// World coordinate of the outer wall plane along the side's axis.
    pub plane: f64,
    /// Dominant plane coverage as a fraction of the side's face cells.
    pub coverage: f64,
    /// Median wall thickness measured on this side (metres).
    pub thickness: f64,
    /// Number of valid thickness samples on this side.
    pub samples: usize,
    /// Wall area extents on this side (world metres): height band and
    /// span along the side, from the dominant plane's cells.
    pub y0: f64,
    pub y1: f64,
    pub s0: f64,
    pub s1: f64,
    /// Distance from the plane to the nearest voxel boundary plane after
    /// anchoring (metres).
    pub residual: f64,
    /// True when no trustworthy dominant plane existed near the body
    /// face and the side was anchored to the face itself (ragged
    /// generative walls). Such sides are excluded from the pooled
    /// thickness median when cleaner sides exist.
    pub fallback: bool,
}

/// The fitted grid.
#[derive(Clone, Debug)]
pub struct GridFit {
    /// World coordinates of a voxel boundary corner (the grid's origin).
    /// v1: yaw is 0 (bbox-aligned facades).
    pub origin: [f64; 3],
    /// Voxel edge length (metres), `t / k`.
    pub step: f64,
    /// Pooled median wall thickness (metres).
    pub t: f64,
    /// Wall thickness in voxels: `t / step`.
    pub k: u32,
    /// Per-side fits, one entry per side that had a dominant plane.
    pub sides: Vec<SideFit>,
}

/// Tunables for [`fit`].
#[derive(Clone, Copy)]
pub struct FitParams {
    /// Desired voxel edge (metres); `k` is chosen so `t / k` lands close.
    pub target_step: f64,
    /// Allowed wall-voxel counts (inclusive).
    pub k_min: u32,
    pub k_max: u32,
    /// Crossings closer than this are z-fighting on one surface and are
    /// merged before measuring a gap (metres).
    pub min_gap: f64,
    /// Spacing between thickness ray samples (metres).
    pub spacing: f64,
    /// Thickness samples outside this range are rejected (metres).
    pub thickness_range: (f64, f64),
}

impl Default for FitParams {
    fn default() -> Self {
        FitParams {
            target_step: 0.09,
            k_min: 2,
            k_max: 6,
            min_gap: 0.02,
            spacing: 0.25,
            thickness_range: (0.05, 0.6),
        }
    }
}

/// Fit a wall-anchored voxel grid to the scene's meshes (scaled by
/// `scale` into metres).
pub fn fit(
    scene: &Scene,
    scale: [f64; 3],
    fp: &FitParams,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<GridFit> {
    let scaled = scaled_triangles(scene, scale)?;
    // Body bbox, not the raw AABB: generative meshes carry a base
    // skirt that extends the AABB past the house, which would anchor
    // faces/planes on thin air.
    let (mins, maxs) = scaled_body_bbox(&scaled);

    // Dominant wall plane per side, from the existing wall-plane scan.
    let sp = ScanParams::default();
    let scans = scan(scene, scale, &sp, None, cancel)?;

    let mut sides: Vec<SideFit> = Vec::new();
    for sc in &scans {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("scan cancelled");
        }
        let Some(plane) = dominant_plane(sc, 0.1) else {
            continue;
        };
        let (a, b, side_char) = side_geometry(&sc.side);
        let face = if side_char == '-' { mins[a] } else { maxs[a] };
        let mut plane_pos = if side_char == '-' {
            face + plane.distance
        } else {
            face - plane.distance
        };
        // A dominant plane far inside the body is not the outer wall —
        // on ragged generative meshes it's often an interior feature
        // (roof slope, floor line) that merely covers more face cells.
        // The outer wall of a solid body is flush with its bounding
        // face, so fall back to that instead of anchoring mid-house.
        const MAX_PLANE_INSET: f64 = 0.5; // scaled metres
        let mut fell_back = false;
        if (plane_pos - face).abs() > MAX_PLANE_INSET {
            plane_pos = face;
            fell_back = true;
        }
        // Sample points across the plane's extent; rays march inward.
        let (y0, y1) = plane.height_extent(&sp);
        let y0 = mins[1] + y0;
        let y1 = mins[1] + y1;
        let (sf0, sf1) = plane.strip_extent(sc.n_strips);
        let s0 = mins[b] + sf0 * (maxs[b] - mins[b]);
        let s1 = mins[b] + sf1 * (maxs[b] - mins[b]);
        // Ray: starts 5 cm outside the plane, marches inward up to 1.5 m.
        let start = if side_char == '-' {
            plane_pos - 0.05
        } else {
            plane_pos + 0.05
        };
        let end = if side_char == '-' {
            plane_pos + 1.5
        } else {
            plane_pos - 1.5
        };
        let (lo, hi) = (start.min(end), start.max(end));
        // Ray-parameter space: distance from the ray start, increasing
        // inward. Crossings sorted by it put the wall's outer surface
        // first, regardless of side direction.
        let ray_dist = |x: f32| {
            if side_char == '-' {
                x - start as f32
            } else {
                start as f32 - x
            }
        };
        let mut samples: Vec<f64> = Vec::new();
        let ny = (((y1 - y0) / fp.spacing).ceil() as usize).clamp(2, 14);
        let ns = (((s1 - s0) / fp.spacing).ceil() as usize).clamp(2, 14);
        let mut hits: Vec<f32> = Vec::new();
        for iy in 0..ny {
            let y = y0 + (iy as f64 + 0.5) * (y1 - y0) / ny as f64;
            for is in 0..ns {
                let s = s0 + (is as f64 + 0.5) * (s1 - s0) / ns as f64;
                let q = match a {
                    0 => [y as f32, s as f32],   // fixed (y, z)
                    _ => [s as f32, y as f32],   // fixed (x, y)
                };
                axis_ray_hits(&scaled, a, lo as f32, hi as f32, q, &mut hits);
                let mut ds: Vec<f32> = hits.iter().map(|&x| ray_dist(x)).collect();
                ds.sort_by(|x, y| x.partial_cmp(y).unwrap());
                if let Some(t) = first_gap(&ds, fp.min_gap as f32) {
                    if (fp.thickness_range.0..=fp.thickness_range.1).contains(&t) {
                        samples.push(t);
                    }
                }
            }
        }
        // Face-anchored (fallback) sides measure a ragged outer wall
        // with no clean plane, so accept thinner evidence there — what
        // they contribute is mostly the anchor position.
        let min_samples = if fell_back { 2 } else { 10 };
        if samples.len() < min_samples {
            continue; // not enough evidence on this side
        }
        samples.sort_by(|x, y| x.partial_cmp(y).unwrap());
        sides.push(SideFit {
            side: sc.side.clone(),
            plane: plane_pos,
            coverage: plane.coverage(sc.n_h * sc.n_strips),
            thickness: samples[samples.len() / 2],
            samples: samples.len(),
            residual: 0.0,
            y0,
            y1,
            s0,
            s1,
            fallback: fell_back,
        });
    }
    if sides.len() < 2 {
        anyhow::bail!(
            "could not find dominant wall planes on at least 2 sides (found {})",
            sides.len()
        );
    }

    // Pooled median thickness, preferring sides with a real dominant
    // plane: ragged fallback sides measure noisy geometry and would
    // drag the median down.
    let mut pool: Vec<&SideFit> = sides.iter().filter(|s| !s.fallback).collect();
    if pool.is_empty() {
        pool = sides.iter().collect();
    }
    let mut pooled: Vec<f64> = pool.iter().map(|s| s.thickness).collect();
    pooled.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let t = pooled[pooled.len() / 2];

    // Voxel edge: thickness split into k voxels closest to target.
    let k = (t / fp.target_step).round().clamp(fp.k_min as f64, fp.k_max as f64) as u32;
    let step = t / k as f64;

    // Anchor: per horizontal axis, place the grid so both opposite outer
    // planes sit as close to voxel boundaries as possible. If
    // span mod step is small, anchor exactly; otherwise split the
    // mismatch symmetrically (max residual step/4-ish, never step/2).
    let mut origin = [0.0f64; 3];
    origin[1] = mins[1]; // ground on a boundary plane
    for a in [0usize, 2usize] {
        let lo = sides.iter().find(|s| s.side == format!("{}-", ['x', 'y', 'z'][a]));
        let hi = sides.iter().find(|s| s.side == format!("{}+", ['x', 'y', 'z'][a]));
        match (lo, hi) {
            (Some(lo), Some(hi)) => {
                let span = hi.plane - lo.plane;
                let s_mod = span.rem_euclid(step);
                let split = (step - s_mod) / 2.0;
                let r = if s_mod <= split { 0.0 } else { split };
                origin[a] = lo.plane - r;
            }
            (Some(s), None) | (None, Some(s)) => origin[a] = s.plane,
            (None, None) => origin[a] = mins[a],
        }
    }

    // Residuals: distance from each plane to the nearest voxel boundary.
    for s in &mut sides {
        let a = side_geometry(&s.side).0;
        let m = (s.plane - origin[a]).rem_euclid(step);
        s.residual = m.min(step - m);
    }

    Ok(GridFit { origin, step, t, k, sides })
}

/// Human-readable fit report.
pub fn report(f: &GridFit) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "wall grid fit: t = {:.0} mm, k = {}, step = {:.1} mm\n",
        f.t * 1000.0,
        f.k,
        f.step * 1000.0
    ));
    out.push_str("  per side (plane, thickness, samples, residual):\n");
    for s in &f.sides {
        out.push_str(&format!(
            "    {}: plane {:.3} m, t = {:.0} mm, n = {}, residual = {:.0} mm\n",
            s.side,
            s.plane,
            s.thickness * 1000.0,
            s.samples,
            s.residual * 1000.0
        ));
    }
    out.push_str(&format!(
        "  origin = [{:.3}, {:.3}, {:.3}], step = {:.4} m\n",
        f.origin[0], f.origin[1], f.origin[2], f.step
    ));
    out
}

/// The densest plane on a side, if it covers at least `min_cov` of the
/// face cells.
fn dominant_plane(sc: &SideScan, min_cov: f64) -> Option<Plane> {
    let sp = ScanParams::default();
    let planes = extract_planes(sc, &sp, 4, 4);
    let cells = sc.n_h * sc.n_strips;
    planes.into_iter().find(|p| p.coverage(cells) >= min_cov)
}

/// (axis a, cross axis b, side char) for a side name like "x-" or "z+".
fn side_geometry(side: &str) -> (usize, usize, char) {
    let axis = match side.as_bytes()[0] {
        b'x' => 0usize,
        b'z' => 2usize,
        _ => panic!("bad side {side}"),
    };
    (axis, if axis == 0 { 2 } else { 0 }, side.as_bytes()[1] as char)
}

/// Scaled triangles (world metres) — `scan` scales internally, so the
/// ray tracer needs its own copy.
fn scaled_triangles(scene: &Scene, scale: [f64; 3]) -> anyhow::Result<Vec<[[f32; 3]; 3]>> {
    let tris = triangles(scene)?;
    Ok(tris
        .into_iter()
        .map(|t| {
            [
                [t[0][0] * scale[0] as f32, t[0][1] * scale[1] as f32, t[0][2] * scale[2] as f32],
                [t[1][0] * scale[0] as f32, t[1][1] * scale[1] as f32, t[1][2] * scale[2] as f32],
                [t[2][0] * scale[0] as f32, t[2][1] * scale[1] as f32, t[2][2] * scale[2] as f32],
            ]
        })
        .collect())
}

fn scaled_body_bbox(scaled: &[[[f32; 3]; 3]]) -> ([f64; 3], [f64; 3]) {
    let mut mins = [f64::INFINITY; 3];
    let mut maxs = [f64::NEG_INFINITY; 3];
    // Percentile-trim 0.5% of vertices off each end per axis to
    // ignore sparse fringe (see sweep::body_bbox).
    let mut vals: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for t in scaled {
        for v in t {
            for a in 0..3 {
                vals[a].push(v[a]);
            }
        }
    }
    for a in 0..3 {
        vals[a].sort_by(|x, y| x.partial_cmp(y).unwrap());
        let n = vals[a].len();
        if n == 0 {
            continue; // empty scene: leave the infinities, fit will bail
        }
        let lo = (((n as f64 - 1.0) * 0.005).floor() as usize).min(n - 1);
        let hi = (((n as f64 - 1.0) * 0.995).ceil() as usize).min(n - 1);
        mins[a] = vals[a][lo] as f64;
        maxs[a] = vals[a][hi] as f64;
    }
    (mins, maxs)
}

#[allow(dead_code)]
fn scaled_bbox_exact(scaled: &[[[f32; 3]; 3]]) -> ([f64; 3], [f64; 3]) {
    let mut mins = [f64::INFINITY; 3];
    let mut maxs = [f64::NEG_INFINITY; 3];
    for t in scaled {
        for v in t {
            for a in 0..3 {
                mins[a] = mins[a].min(v[a] as f64);
                maxs[a] = maxs[a].max(v[a] as f64);
            }
        }
    }
    (mins, maxs)
}

/// All crossings of an axis-aligned ray with the mesh. The ray runs
/// along `a` from `start` to `end` at fixed coordinates `q` on the other
/// two axes (for a = 0: q = [y, z]; for a = 2: q = [x, y]). Sorted
/// ascending. Degenerate (ray-parallel) triangles are skipped.
pub(crate) fn axis_ray_hits(
    scaled: &[[[f32; 3]; 3]],
    a: usize,
    start: f32,
    end: f32,
    q: [f32; 2],
    out: &mut Vec<f32>,
) {
    // Projection axes for the fixed plane.
    let (b, c) = match a {
        0 => (1usize, 2usize),
        2 => (0usize, 1usize),
        _ => panic!("rays run along x or z only"),
    };
    out.clear();
    for tri in scaled {
        // Cheap prefilter: the triangle's projection must contain q and
        // its axis span must overlap the ray.
        let (mut bmin, mut bmax) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut cmin, mut cmax) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut amin, mut amax) = (f32::INFINITY, f32::NEG_INFINITY);
        for v in tri {
            bmin = bmin.min(v[b]);
            bmax = bmax.max(v[b]);
            cmin = cmin.min(v[c]);
            cmax = cmax.max(v[c]);
            amin = amin.min(v[a]);
            amax = amax.max(v[a]);
        }
        if q[0] < bmin - 1e-3 || q[0] > bmax + 1e-3 || q[1] < cmin - 1e-3 || q[1] > cmax + 1e-3 {
            continue;
        }
        if amax < start || amin > end {
            continue;
        }
        let p0 = [tri[0][b], tri[0][c]];
        let p1 = [tri[1][b], tri[1][c]];
        let p2 = [tri[2][b], tri[2][c]];
        let Some(w) = bary(q, p0, p1, p2) else { continue };
        let hit = w[0] * tri[0][a] + w[1] * tri[1][a] + w[2] * tri[2][a];
        if (start..=end).contains(&hit) {
            out.push(hit);
        }
    }
    out.sort_by(|x, y| x.partial_cmp(y).unwrap());
}

/// Barycentric coordinates of `p` in the 2D triangle (t0, t1, t2), or
/// None if the triangle projects degenerate or p is outside it.
fn bary(p: [f32; 2], t0: [f32; 2], t1: [f32; 2], t2: [f32; 2]) -> Option<[f32; 3]> {
    let d = (t1[0] - t0[0]) * (t2[1] - t0[1]) - (t2[0] - t0[0]) * (t1[1] - t0[1]);
    if d.abs() < 1e-9 {
        return None;
    }
    let w1 = ((p[0] - t0[0]) * (t2[1] - t0[1]) - (t2[0] - t0[0]) * (p[1] - t0[1])) / d;
    let w2 = ((t1[0] - t0[0]) * (p[1] - t0[1]) - (p[0] - t0[0]) * (t1[1] - t0[1])) / d;
    let w0 = 1.0 - w1 - w2;
    const EPS: f32 = 1e-4;
    if w0 >= -EPS && w1 >= -EPS && w2 >= -EPS {
        Some([w0, w1, w2])
    } else {
        None
    }
}

/// Gap between the first crossing and the first later crossing that is
/// at least `min_gap` further (z-fighting duplicates of one surface are
/// merged). None if fewer than two distinct crossings.
fn first_gap(sorted: &[f32], min_gap: f32) -> Option<f64> {
    let first = *sorted.first()?;
    let second = sorted.iter().find(|&&c| c - first >= min_gap)?;
    Some((second - first) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitive::Primitive;
    use crate::scene::Scene;
    use crate::transform::Transform;

    /// Hollow "house": outer 2 m box with a solid 1.8 m box inside, so
    /// the shell between them is 0.1 m thick on every side. Imported
    /// meshes only — `sweep::triangles` ignores parametric primitives.
    fn shell_scene() -> Scene {
        let mut scene = Scene::new();
        for (name, size) in [("Shell", [2.0, 2.0, 2.0]), ("Core", [1.8, 1.8, 1.8])] {
            let mesh = crate::mesh::MeshData::box_mesh(&size);
            scene
                .add_primitive(
                    name,
                    Primitive::Imported { mesh, texture: None },
                    None,
                    Some(Transform::at(glam::Vec3::new(1.0, 1.0, 1.0))),
                )
                .unwrap();
        }
        scene
    }

    #[test]
    fn fits_thickness_and_anchors_planes() {
        let scene = shell_scene();
        let fit = fit(&scene, [1.0; 3], &FitParams::default(), None).unwrap();
        assert!((fit.t - 0.1).abs() < 0.01, "t = {}", fit.t);
        assert_eq!(fit.k, 2); // 0.1 / 0.09 rounds to 1, clamped to 2
        assert!((fit.step - fit.t / fit.k as f64).abs() < 1e-9);
        // Every side found the shell with good support.
        assert_eq!(fit.sides.len(), 4);
        for s in &fit.sides {
            assert!(s.coverage > 0.5, "{} coverage {}", s.side, s.coverage);
            assert!((s.thickness - 0.1).abs() < 0.01, "{} t {}", s.side, s.thickness);
        }
        // Span is a whole multiple of the step, so the anchoring keeps
        // both opposite planes exactly on boundaries.
        for s in &fit.sides {
            assert!(s.residual < 1e-6, "{} residual {}", s.side, s.residual);
        }
    }

    #[test]
    fn rejects_thin_world() {
        let mut scene = Scene::new();
        scene
            .add_primitive(
                "Plane",
                Primitive::Box { size: [0.02, 2.0, 2.0] },
                None,
                Some(Transform::at(glam::Vec3::new(1.0, 1.0, 1.0))),
            )
            .unwrap();
        let fit = fit(&scene, [1.0; 3], &FitParams::default(), None);
        assert!(fit.is_err(), "0.02 m walls are below the thickness range");
    }
}


/// Per-voxel sheet classification for an anchored grid.
#[derive(Clone, Debug)]
pub struct WallLabels {
    pub dims: [usize; 3],
    /// 0 = not solid / unexamined, 1 = outer sheet, 2 = core,
    /// 3 = inner sheet, 4 = other solid (roof, floors, interior walls).
    pub class: Vec<u8>,
    pub stats: LabelStats,
}

#[derive(Clone, Debug, Default)]
pub struct LabelStats {
    /// Per side (in `fit.sides` order): wall columns, mismatched columns
    /// (opening, slab overlap or no run at the expected start), and the
    /// mean run length of wall columns.
    pub columns: Vec<(usize, usize, f64)>,
    pub outer: usize,
    pub core: usize,
    pub inner: usize,
    pub other: usize,
}

/// Classify wall voxels on the fitted grid: for each side, columns
/// perpendicular to the facade are walked from the outer wall plane
/// inward. A solid run starting there with length k (±1) is a wall:
/// first voxel = outer sheet, last = inner sheet, rest = core. Runs of
/// any other length (or nothing) are mismatches — openings, slab
/// overlaps, details.
pub fn label_walls(fit: &GridFit, r: &crate::voxels::VoxelResult) -> WallLabels {
    let dims = r.dims;
    let n = dims[0] * dims[1] * dims[2];
    let mut class = vec![0u8; n];
    // Effective solid = surface voxels + parity-filled material bodies
    // along both facade axes, so wall endpoints are solid regardless of
    // the sub-voxel phase of their faces.
    let fill_x = crate::voxels::parity_fill(r, 0);
    let fill_z = crate::voxels::parity_fill(r, 2);
    let solid_at = |ix: usize| r.mask[ix] || fill_x[ix] || fill_z[ix];
    let step = fit.step;
    let origin = r.origin;
    let [_, dy, dz] = [dims[0], dims[1], dims[2]];
    let idx = |x: usize, y: usize, z: usize| (x * dy + y) * dz + z;
    let mut stats = LabelStats::default();

    for side in &fit.sides {
        let (a, b, _) = side_geometry(&side.side);

        // Column domain: y (height) and the span along side b, clamped.
        let y_lo = ((side.y0 - origin[1]) / step).max(0.0) as usize;
        let y_hi = (((side.y1 - origin[1]) / step) as usize).min(dy.saturating_sub(1));
        let s_lo = ((side.s0 - origin[b]) / step).max(0.0) as usize;
        let s_hi = (((side.s1 - origin[b]) / step) as usize).min(dims[b].saturating_sub(1));
        let mut walls = 0usize;
        let mut mismatches = 0usize;
        let mut run_sum = 0.0f64;
        for y in y_lo..=y_hi {
            for s in s_lo..=s_hi {
                let mut c = [0usize; 3];
                c[1] = y;
                c[b] = s;
                // Endpoints come from geometry, not fixed offsets: the
                // outer sheet voxel contains the outer wall plane, the
                // inner sheet voxel contains the inner surface at
                // plane +/- the side's own measured thickness. A face
                // lying (within epsilon) exactly on a grid boundary marks
                // the material-side neighbor as its sheet voxel — the
                // room-side voxel is open by the orientation rule, and
                // unrelated surfaces can make it solid, so phase is
                // resolved by geometry, not by fallbacks.
                let f_in = if side.side.ends_with('-') {
                    side.plane + side.thickness
                } else {
                    side.plane - side.thickness
                };
                let endpoint = |coord: f64, material_below: bool| -> i64 {
                    let rel = (coord - origin[a]) / step;
                    let n = rel.round();
                    if (rel - n).abs() * step <= 2.0 * TOUCH_EPS as f64 {
                        if material_below {
                            n as i64 - 1
                        } else {
                            n as i64
                        }
                    } else {
                        rel.floor() as i64
                    }
                };
                let i_out = endpoint(side.plane, side.side.ends_with('+'));
                let i_in = endpoint(f_in, side.side.ends_with('-'));
                let at = |i: i64| -> Option<usize> {
                    if i < 0 || i >= dims[a] as i64 {
                        None
                    } else {
                        let mut full = c;
                        full[a] = i as usize;
                        Some(idx(full[0], full[1], full[2]))
                    }
                };
                let (Some(outer_ix), Some(inner_ix)) = (at(i_out), at(i_in)) else {
                    mismatches += 1;
                    continue;
                };
                let wall = solid_at(outer_ix) && solid_at(inner_ix);
                if wall {
                    walls += 1;
                    run_sum += (i_in - i_out).abs() as f64 + 1.0;
                    class[outer_ix] = 1;
                    class[inner_ix] = 3;
                    let (lo, hi) = if i_out < i_in { (i_out, i_in) } else { (i_in, i_out) };
                    for j in lo + 1..hi {
                        if let Some(ix) = at(j) {
                            if class[ix] == 0 && (fill_x[ix] || fill_z[ix]) {
                                class[ix] = 2;
                            }
                        }
                    }
                } else {
                    mismatches += 1;
                    // Mark solid voxels found at the endpoints as other.
                    for i in [i_out, i_in] {
                        if let Some(ix) = at(i) {
                            if class[ix] == 0 && solid_at(ix) {
                                class[ix] = 4;
                            }
                        }
                    }
                }
            }
        }
        stats.columns.push((walls, mismatches, if walls > 0 { run_sum / walls as f64 } else { 0.0 }));
    }
    for &c in &class {
        match c {
            1 => stats.outer += 1,
            2 => stats.core += 1,
            3 => stats.inner += 1,
            4 => stats.other += 1,
            _ => {}
        }
    }
    // Solid voxels never claimed by a wall column count as other.
    stats.other += r.solid.saturating_sub(stats.outer + stats.core + stats.inner + stats.other);
    WallLabels { dims, class, stats }
}

/// Human-readable labeling report.
pub fn label_report(fit: &GridFit, l: &WallLabels) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "sheet labels (k = {}, step = {:.1} mm):\n",
        fit.k,
        fit.step * 1000.0
    ));
    for (i, s) in fit.sides.iter().enumerate() {
        let (walls, mism, avg) = l.stats.columns[i];
        out.push_str(&format!(
            "  {}: {} wall columns, {} mismatches, avg run {:.1}\n",
            s.side, walls, mism, avg
        ));
    }
    out.push_str(&format!(
        "voxels: outer {} core {} inner {} other-solid {}\n",
        l.stats.outer, l.stats.core, l.stats.inner, l.stats.other
    ));
    out
}

#[cfg(test)]
mod label_tests {
    use super::*;
    use crate::mesh::MeshData;
    use crate::primitive::Primitive;
    use crate::scene::Scene;
    use crate::transform::Transform;
    use crate::voxels::{interior_fill, voxel_scan, VoxelParams};

    /// Hollow 2 m cube with 0.3 m walls (k = 3 at the fitted step).
    fn thick_cube() -> Scene {
        let mut scene = Scene::new();
        let t = 0.3f32;
        let c = 1.0f32;
        let h = 1.0f32;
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
    fn labels_sheets_and_core() {
        let scene = thick_cube();
        let fit = fit(&scene, [1.0; 3], &FitParams::default(), None).unwrap();
        assert_eq!(fit.k, 3, "0.3 m walls at 90 mm target -> k=3, step 0.1");
        let params = VoxelParams { voxel: fit.step, step: fit.step, origin: Some(fit.origin) };
        let r = voxel_scan(&scene, [1.0; 3], &params, None, None).unwrap();
        let interior = interior_fill(&r);
        // Sealed shell: every boundary cell is solid, so nothing leaks —
        // all open cells (void + enclosed core gaps between sheet
        // surfaces) are interior.
        let open_total = r.mask.iter().filter(|&&b| !b).count();
        let n_interior: usize = interior.iter().filter(|&&b| b).count();
        assert_eq!(n_interior, open_total, "no exterior leakage in sealed cube");
        let idx = |x: usize, y: usize, z: usize| (x * r.dims[1] + y) * r.dims[2] + z;
        assert!(interior[idx(10, 10, 10)], "void center is interior air");
        let labels = label_walls(&fit, &r);
        assert_eq!(labels.class[idx(10, 10, 10)], 0, "void center unlabeled");
        assert_eq!(labels.class[idx(1, 10, 10)], 2, "x- wall gap voxel is core");
        assert_eq!(labels.class[idx(0, 10, 10)], 1, "x- wall outer sheet");
        assert_eq!(labels.class[idx(2, 10, 10)], 3, "x- wall inner sheet");
        // Every side's columns should be clean walls or sealed boundary.
        for (i, s) in fit.sides.iter().enumerate() {
            let (walls, mism, avg) = labels.stats.columns[i];
            assert!(walls > 100, "{} wall columns {}", s.side, walls);
            assert_eq!(avg, 3.0, "{} avg run {}", s.side, avg);
            // Corner strips (walls overlapping in one column) legitimately
            // mismatch; on a cube that is a third of the columns, on real
            // facades a few percent. Wall columns must still dominate.
            assert!(mism < walls, "{} mismatches {} vs walls {}", s.side, mism, walls);
        }
        assert!(labels.stats.outer > 1000);
        assert!(labels.stats.core > 500, "core {}", labels.stats.core);
        assert!(labels.stats.inner > 1000);
    }
}
