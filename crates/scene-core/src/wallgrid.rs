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
    /// Distance from the plane to the nearest voxel boundary plane after
    /// anchoring (metres).
    pub residual: f64,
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
    let (mins, maxs) = scaled_bbox(&scaled);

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
        let plane_pos = if side_char == '-' {
            face + plane.distance
        } else {
            face - plane.distance
        };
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
        if samples.len() < 10 {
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
        });
    }
    if sides.len() < 2 {
        anyhow::bail!(
            "could not find dominant wall planes on at least 2 sides (found {})",
            sides.len()
        );
    }

    // Pooled median thickness across sides.
    let mut pooled: Vec<f64> = sides.iter().map(|s| s.thickness).collect();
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

fn scaled_bbox(scaled: &[[[f32; 3]; 3]]) -> ([f64; 3], [f64; 3]) {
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
                    Primitive::Imported { mesh },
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

