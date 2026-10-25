//! Guided wall inference: the user picks a spot on a wall (Shift+click in
//! the viewer), and this module infers the wall from the local geometry —
//! plane orientation from nearby triangle normals, thickness from inward
//! rays over an in-plane patch, extent from where the thickness holds.
//!
//! This replaces the auto pipeline's dominant-plane guess as the anchor
//! for the wall grid: on generative meshes the dominant plane is often
//! hallucinated junk (fence, clutter), while the user's pick is reliable.
//! Works in raw model coordinates (whatever space the triangles are in —
//! typically world metres after import). Planes are free-orientation:
//! no axis-aligned assumption, so rotated houses work.

/// One inferred wall: plane (normal + offset through `point`), thickness
/// statistics, and the in-plane extent around the pick where the
/// thickness evidence held.
#[derive(Debug, Clone)]
pub struct WallInference {
    /// Unit plane normal, pointing outward (same side as the pick).
    pub normal: [f64; 3],
    /// The pick point; the plane passes through it (`normal·p = offset`).
    pub point: [f64; 3],
    /// Plane offset: `normal·x = offset`.
    pub offset: f64,
    /// Median wall thickness from the accepted samples (same units as the
    /// triangles — world metres after import). 0.0 when the wall is a
    /// single surface with no measurable thickness (`has_thickness` false).
    pub t: f64,
    /// False when the wall is single-surfaced (typical of generative
    /// Meshy meshes): no second surface within ray range, so thickness is
    /// unknown and must come from the user (construction type).
    pub has_thickness: bool,
    /// Wall voxels at the target step: `round(t / target_step)` clamped 2..6.
    /// 1 when thickness is unknown.
    pub k: u32,
    /// Voxel edge: `t / k`, or `target_step` when thickness is unknown.
    pub step: f64,
    /// Accepted thickness samples.
    pub samples: usize,
    /// Accepted / attempted sample ratio (1.0 = solid wall across the patch).
    pub quality: f64,
    /// In-plane extent relative to `point`: `[u0, u1, v0, v1]` along the
    /// patch frame (metres).
    pub extent: [f64; 4],
    /// Outer-surface points of the accepted samples (for visualization).
    pub sample_points: Vec<[f64; 3]>,
}

#[derive(Debug, Clone)]
pub struct InferParams {
    /// Radius around the pick for the normal consensus (metres).
    pub radius: f64,
    /// Half-size of the thickness-sampling patch (metres).
    pub patch: f64,
    /// Spacing of the sampling grid (metres).
    pub spacing: f64,
    /// Desired voxel edge; `k = round(t / target_step)` clamped 2..6.
    pub target_step: f64,
    /// Thickness acceptance range (metres).
    pub thickness_range: (f64, f64),
    /// Ray hits closer than this are one surface (z-fighting) (metres).
    pub min_gap: f64,
    /// Maximum ray travel (metres).
    pub max_ray: f64,
    /// Thickness values within this of each other form one cluster; the
    /// dominant cluster defines the wall (metres).
    pub cluster_tol: f64,
}

impl Default for InferParams {
    fn default() -> Self {
        Self {
            radius: 1.0,
            patch: 0.75,
            spacing: 0.15,
            target_step: 0.09,
            thickness_range: (0.05, 1.0),
            min_gap: 0.02,
            max_ray: 2.0,
            cluster_tol: 0.05,
        }
    }
}

/// Axis-aligned exclusion box: `[min, max]`. The user marks junk (fence,
/// bikes, aircon) with two clicks; triangles inside are ignored by every
/// guided inference and sampling pass.
pub type ExBox = [[f64; 3]; 2];

fn centroid3(tri: &[[f32; 3]; 3]) -> [f64; 3] {
    [
        (tri[0][0] + tri[1][0] + tri[2][0]) as f64 / 3.0,
        (tri[0][1] + tri[1][1] + tri[2][1]) as f64 / 3.0,
        (tri[0][2] + tri[1][2] + tri[2][2]) as f64 / 3.0,
    ]
}

/// Drop triangles whose centroid lies inside any exclusion box.
pub fn filter_excluded(tris: &[[[f32; 3]; 3]], excludes: &[ExBox]) -> Vec<[[f32; 3]; 3]> {
    if excludes.is_empty() {
        return tris.to_vec();
    }
    tris.iter()
        .filter(|tri| {
            let c = centroid3(tri);
            !excludes.iter().any(|[mn, mx]| {
                c[0] >= mn[0]
                    && c[0] <= mx[0]
                    && c[1] >= mn[1]
                    && c[1] <= mx[1]
                    && c[2] >= mn[2]
                    && c[2] <= mx[2]
            })
        })
        .copied()
        .collect()
}

fn norm3(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-9 {
        [0.0, 0.0, 0.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn median(values: &mut Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|x, y| x.partial_cmp(y).unwrap());
    values[values.len() / 2]
}

/// All ray-triangle intersections (Möller–Trumbore), as signed distances
/// along `dir` from `origin` in `(-0.05, max_ray)`. Unsorted.
pub fn ray_hits(
    tris: &[[[f32; 3]; 3]],
    origin: [f64; 3],
    dir: [f64; 3],
    max_ray: f64,
) -> Vec<f64> {
    let mut out = Vec::new();
    for tri in tris {
        let a = [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64];
        let b = [tri[1][0] as f64, tri[1][1] as f64, tri[1][2] as f64];
        let c = [tri[2][0] as f64, tri[2][1] as f64, tri[2][2] as f64];
        let e1 = sub3(b, a);
        let e2 = sub3(c, a);
        let pv = cross3(dir, e2);
        let det = dot3(e1, pv);
        if det.abs() < 1e-10 {
            continue;
        }
        let inv = 1.0 / det;
        let s = sub3(origin, a);
        let u = dot3(s, pv) * inv;
        if !(-1e-4..=1.0001).contains(&u) {
            continue;
        }
        let qv = cross3(s, e1);
        let v = dot3(dir, qv) * inv;
        if !(-1e-4..=(1.0001 - u)).contains(&v) {
            continue;
        }
        let t = dot3(e2, qv) * inv;
        if t > -0.05 && t < max_ray {
            out.push(t);
        }
    }
    out
}

/// Infer a wall from a pick. `normal_hint` is the picked face's world
/// normal (orientation matters: outward). Returns an error when the
/// local geometry doesn't support a wall (too few triangles, or no
/// thickness evidence in the patch).
pub fn infer_wall(
    tris: &[[[f32; 3]; 3]],
    point: [f64; 3],
    normal_hint: [f64; 3],
    p: &InferParams,
    excludes: &[ExBox],
) -> Result<WallInference, String> {
    let tris = &filter_excluded(tris, excludes);
    let hint = norm3(normal_hint);
    if hint == [0.0; 3] {
        return Err("zero normal hint".to_string());
    }

    // --- 1. Local normal consensus around the pick ----------------------
    // Tight cone around the picked face normal: walls have corners,
    // window reveals and eaves nearby, and a loose average gets pulled
    // off-plane (which then wrecks every thickness ray). Agreement above
    // `min_agree` with weight ∝ agreement² keeps the plane on the face
    // the user actually clicked.
    let min_agree = 0.8f64;
    let mut consensus: Vec<([f64; 3], f64)> = Vec::new(); // (normal, weight)
    for tri in tris {
        let c = [
            (tri[0][0] + tri[1][0] + tri[2][0]) as f64 / 3.0,
            (tri[0][1] + tri[1][1] + tri[2][1]) as f64 / 3.0,
            (tri[0][2] + tri[1][2] + tri[2][2]) as f64 / 3.0,
        ];
        let d2 = (c[0] - point[0]).powi(2)
            + (c[1] - point[1]).powi(2)
            + (c[2] - point[2]).powi(2);
        if d2 > p.radius * p.radius {
            continue;
        }
        let e1 = sub3(
            [tri[1][0] as f64, tri[1][1] as f64, tri[1][2] as f64],
            [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64],
        );
        let e2 = sub3(
            [tri[2][0] as f64, tri[2][1] as f64, tri[2][2] as f64],
            [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64],
        );
        let n = norm3(cross3(e1, e2));
        if n == [0.0; 3] {
            continue;
        }
        let agree = dot3(n, hint);
        if agree < min_agree {
            continue;
        }
        consensus.push((n, agree * agree));
    }
    if consensus.len() < 3 {
        return Err(format!(
            "only {} triangle(s) near the pick face the same way — click on a wall face",
            consensus.len()
        ));
    }
    // Weighted average; the pick's own face normal anchors the direction.
    let mut n = norm3(consensus.iter().fold(hint, |acc, (x, w)| {
        [acc[0] + x[0] * w, acc[1] + x[1] * w, acc[2] + x[2] * w]
    }));

    // --- 2. Plane offset: through the pick point -------------------------
    // The pick came from an actual surface hit, so the plane passes
    // through it. A neighborhood median is wrong here: real walls vary in
    // depth (recessed windows, stepped sections), and within a 1 m radius
    // the deeper sections dominate the median, putting the plane inside
    // the wall where every sampling ray starts blind.
    let offset = dot3(point, n);
    // Consensus centroids, kept for the single-surface coverage test.
    let mut consensus_centroids: Vec<[f64; 3]> = Vec::new();
    for tri in tris {
        let c = [
            (tri[0][0] + tri[1][0] + tri[2][0]) as f64 / 3.0,
            (tri[0][1] + tri[1][1] + tri[2][1]) as f64 / 3.0,
            (tri[0][2] + tri[1][2] + tri[2][2]) as f64 / 3.0,
        ];
        let d2 = (c[0] - point[0]).powi(2)
            + (c[1] - point[1]).powi(2)
            + (c[2] - point[2]).powi(2);
        if d2 > p.radius * p.radius {
            continue;
        }
        let e1 = sub3(
            [tri[1][0] as f64, tri[1][1] as f64, tri[1][2] as f64],
            [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64],
        );
        let e2 = sub3(
            [tri[2][0] as f64, tri[2][1] as f64, tri[2][2] as f64],
            [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64],
        );
        let tn = norm3(cross3(e1, e2));
        if tn == [0.0; 3] || dot3(tn, hint) < min_agree {
            continue;
        }
        consensus_centroids.push(c);
    }

    // --- 3. In-plane frame ------------------------------------------------
    let up = [0.0, 1.0, 0.0];
    let u = if dot3(n, up).abs() > 0.9 {
        norm3(cross3(n, [1.0, 0.0, 0.0]))
    } else {
        norm3(cross3(n, up))
    };
    let v = cross3(n, u);

    // --- 4. Thickness sampling over the full patch, gap clustering -------
    // Grid of points on the plane around the pick; rays march inward
    // (-n); the first gap between crossings is the local thickness. Real
    // walls are cluttered near any point (window frames, trim, vents),
    // so raw gaps scatter — cluster them and let the DOMINANT cluster
    // (the actual wall construction) define t and the extent; trim and
    // frames become rejected outliers that shrink the extent.
    let half = p.patch;
    let nsteps = ((2.0 * half / p.spacing).round() as i64).clamp(2, 21);
    let mut attempted = 0usize;
    let mut raw: Vec<(f64, f64, [f64; 3], f64)> = Vec::new(); // (du, dv, q, gap)
    for iu in 0..=nsteps {
        for iv in 0..=nsteps {
            let du = -half + 2.0 * half * iu as f64 / nsteps as f64;
            let dv = -half + 2.0 * half * iv as f64 / nsteps as f64;
            let q = [
                point[0] + u[0] * du + v[0] * dv,
                point[1] + u[1] * du + v[1] * dv,
                point[2] + u[2] * du + v[2] * dv,
            ];
            attempted += 1;
            let dir = [-n[0], -n[1], -n[2]];
            let mut hits = ray_hits(tris, q, dir, p.max_ray);
            if hits.len() < 2 {
                continue;
            }
            hits.sort_by(|x, y| x.partial_cmp(y).unwrap());
            let Some(t) = first_gap(&hits, p.min_gap as f32) else {
                continue;
            };
            if !(p.thickness_range.0..=p.thickness_range.1).contains(&t) {
                continue;
            }
            raw.push((du, dv, q, t));
        }
    }
    let mut us: Vec<f64> = Vec::new();
    let mut vs: Vec<f64> = Vec::new();
    let mut sample_points: Vec<[f64; 3]> = Vec::new();
    let mut has_thickness = true;
    let (t, k, step);
    if !raw.is_empty() {
        // Cluster gaps: sorted scan, new cluster when the gap jumps more
        // than cluster_tol from the cluster's first member.
        let mut sorted = raw.clone();
        sorted.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap());
        let tol = p.cluster_tol;
        let mut clusters: Vec<Vec<usize>> = Vec::new();
        let mut current: Vec<usize> = vec![0];
        for i in 1..sorted.len() {
            if sorted[i].3 - sorted[current[0]].3 <= tol {
                current.push(i);
            } else {
                clusters.push(std::mem::take(&mut current));
                current = vec![i];
            }
        }
        clusters.push(current);
        let best = clusters
            .iter()
            .max_by_key(|c| c.len())
            .expect("non-empty");
        let mut gaps: Vec<f64> = best.iter().map(|&i| sorted[i].3).collect();
        let t_med = median(&mut gaps);
        let mut members: Vec<usize> = raw
            .iter()
            .enumerate()
            .filter(|(_, r)| (r.3 - t_med).abs() <= tol)
            .map(|(i, _)| i)
            .collect();
        for &i in &members {
            us.push(raw[i].0);
            vs.push(raw[i].1);
            sample_points.push(raw[i].2);
        }
        t = t_med;
        k = (t / p.target_step).round().clamp(2.0, 6.0) as u32;
        step = t / k as f64;
    } else {
        // --- 4b. Single-surface fallback (coverage sampling) -------------
        // Generative meshes often have zero-thickness walls: the ray
        // crosses the outer surface and then nothing until the far side
        // of the house — and a ray lying in the surface's own plane can
        // never hit it (coplanar). So thickness is unmeasurable; test
        // coverage by proximity to consensus triangle centroids instead.
        // Thickness is then supplied by the user.
        has_thickness = false;
        for iu in 0..=nsteps {
            for iv in 0..=nsteps {
                let du = -half + 2.0 * half * iu as f64 / nsteps as f64;
                let dv = -half + 2.0 * half * iv as f64 / nsteps as f64;
                let q = [
                    point[0] + u[0] * du + v[0] * dv,
                    point[1] + u[1] * du + v[1] * dv,
                    point[2] + u[2] * du + v[2] * dv,
                ];
                let near = consensus_centroids
                    .iter()
                    .any(|c| {
                        let d2 = (c[0] - q[0]).powi(2)
                            + (c[1] - q[1]).powi(2)
                            + (c[2] - q[2]).powi(2);
                        d2 < (1.5 * p.spacing) * (1.5 * p.spacing)
                    });
                if near {
                    us.push(du);
                    vs.push(dv);
                    sample_points.push(q);
                }
            }
        }
        if sample_points.is_empty() {
            return Err(
                "no wall surface found around the pick — click on a flat wall face"
                    .to_string(),
            );
        }
        t = 0.0;
        k = 1;
        step = p.target_step;
    }
    let quality = sample_points.len() as f64 / attempted.max(1) as f64;
    let extent = [
        us.iter().cloned().fold(f64::INFINITY, f64::min),
        us.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        vs.iter().cloned().fold(f64::INFINITY, f64::min),
        vs.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
    ];

    Ok(WallInference {
        normal: n,
        point,
        offset,
        t,
        has_thickness,
        k,
        step,
        samples: sample_points.len(),
        quality,
        extent,
        sample_points,
    })
}

/// First gap between sorted ray crossings, merging z-fighting hits.
fn first_gap(sorted: &[f64], min_gap: f32) -> Option<f64> {
    let first = *sorted.first()?;
    let second = sorted.iter().find(|&&c| c - first >= min_gap as f64)?;
    Some(second - first)
}

/// One inferred roof plane: the user clicks two spots on the same roof
/// surface — the two points give the ridge/eave direction `u`, and the
/// two face normals average to the slab normal `n`. Thickness comes from
/// rays along `-n` over a band around the click line, clustered like the
/// wall path; single-surface roofs fall back to coverage.
#[derive(Debug, Clone)]
pub struct RoofInference {
    /// Slab normal (averaged from both picks, pointing up-ish).
    pub normal: [f64; 3],
    /// Ridge/eave direction, p1 -> p2 (projected into the plane).
    pub axis_u: [f64; 3],
    /// In-plane axis perpendicular to u.
    pub axis_v: [f64; 3],
    pub p1: [f64; 3],
    pub p2: [f64; 3],
    /// Plane offset: `normal·x = offset`.
    pub offset: f64,
    /// Dominant slab thickness (0.0 when single-surfaced).
    pub t: f64,
    /// False when the roof is a single surface — thickness unknown.
    pub has_thickness: bool,
    pub k: u32,
    pub step: f64,
    /// Agreement of the two picked normals (1.0 = perfectly coplanar).
    pub agreement: f64,
    pub samples: usize,
    pub quality: f64,
    /// Accepted range along u relative to p1 (metres).
    pub extent_u: [f64; 2],
    /// Accepted range along v relative to the p1-p2 line (metres).
    pub extent_v: [f64; 2],
    pub sample_points: Vec<[f64; 3]>,
}

/// Infer a roof plane from two picks on the same roof surface.
pub fn infer_roof(
    tris: &[[[f32; 3]; 3]],
    p1: [f64; 3],
    n1_hint: [f64; 3],
    p2: [f64; 3],
    n2_hint: [f64; 3],
    params: &InferParams,
    excludes: &[ExBox],
) -> Result<RoofInference, String> {
    let tris = &filter_excluded(tris, excludes);
    let n1 = norm3(n1_hint);
    let n2 = norm3(n2_hint);
    let seg = sub3(p2, p1);
    let seg_len = (seg[0] * seg[0] + seg[1] * seg[1] + seg[2] * seg[2]).sqrt();
    if seg_len < 0.2 {
        return Err("picks too close together — click two spots well apart on the roof".to_string());
    }
    let agreement = dot3(n1, n2);
    if agreement < 0.7 {
        return Err(format!(
            "pick normals disagree (agreement {agreement:.2}) — click two spots on the SAME roof plane"
        ));
    }
    let n_avg = norm3([n1[0] + n2[0], n1[1] + n2[1], n1[2] + n2[2]]);
    // Roof normal points up-ish; flip if the surface faces down.
    let n = if n_avg[1] < 0.0 {
        [-n_avg[0], -n_avg[1], -n_avg[2]]
    } else {
        n_avg
    };
    // u: the click direction, projected into the plane.
    let u_raw = norm3(seg);
    let u = norm3([
        u_raw[0] - n[0] * dot3(u_raw, n),
        u_raw[1] - n[1] * dot3(u_raw, n),
        u_raw[2] - n[2] * dot3(u_raw, n),
    ]);
    let v = cross3(n, u);
    let mid = [
        (p1[0] + p2[0]) / 2.0,
        (p1[1] + p2[1]) / 2.0,
        (p1[2] + p2[2]) / 2.0,
    ];
    let offset = dot3(mid, n);

    // Consensus centroids near both picks (for coverage fallback).
    let mut consensus_centroids: Vec<[f64; 3]> = Vec::new();
    for tri in tris {
        let c = centroid3(tri);
        let near = (p1[0] - c[0]).powi(2)
            + (p1[1] - c[1]).powi(2)
            + (p1[2] - c[2]).powi(2)
            < params.radius * params.radius
            || (p2[0] - c[0]).powi(2)
                + (p2[1] - c[1]).powi(2)
                + (p2[2] - c[2]).powi(2)
                < params.radius * params.radius;
        if !near {
            continue;
        }
        let e1 = sub3(
            [tri[1][0] as f64, tri[1][1] as f64, tri[1][2] as f64],
            [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64],
        );
        let e2 = sub3(
            [tri[2][0] as f64, tri[2][1] as f64, tri[2][2] as f64],
            [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64],
        );
        let tn = norm3(cross3(e1, e2));
        if tn == [0.0; 3] || dot3(tn, n) < 0.8 {
            continue;
        }
        consensus_centroids.push(c);
    }

    // Sample band around the p1-p2 line: u extended 20% beyond the
    // clicks on both ends, v spanning ±patch. Coarser spacing than the
    // wall path — roof planes are large and 285k-triangle raycasts add up.
    let spacing = params.spacing.max(0.25);
    let half_v = params.patch;
    let u_lo = -0.2 * seg_len;
    let u_hi = 1.2 * seg_len;
    let nu = (((u_hi - u_lo) / spacing).round() as i64).clamp(2, 41);
    let nv = (((2.0 * half_v) / spacing).round() as i64).clamp(2, 15);
    let at = |du: f64, dv: f64| {
        [
            p1[0] + u[0] * du + v[0] * dv,
            p1[1] + u[1] * du + v[1] * dv,
            p1[2] + u[2] * du + v[2] * dv,
        ]
    };
    let mut attempted = 0usize;
    let mut raw: Vec<(f64, f64, [f64; 3], f64)> = Vec::new();
    let mut coverage: Vec<(f64, f64, [f64; 3])> = Vec::new();
    for iu in 0..=nu {
        for iv in 0..=nv {
            let du = u_lo + (u_hi - u_lo) * iu as f64 / nu as f64;
            let dv = -half_v + 2.0 * half_v * iv as f64 / nv as f64;
            let q = at(du, dv);
            attempted += 1;
            let dir = [-n[0], -n[1], -n[2]];
            let mut hits = ray_hits(tris, q, dir, params.max_ray);
            if hits.is_empty() {
                continue;
            }
            hits.sort_by(|a, b| a.partial_cmp(b).unwrap());
            if hits.len() >= 2 {
                if let Some(t) = first_gap(&hits, params.min_gap as f32) {
                    if (params.thickness_range.0..=params.thickness_range.1).contains(&t) {
                        raw.push((du, dv, q, t));
                        continue;
                    }
                }
            }
            // Coverage candidate: the surface itself sits at/near the plane.
            if hits[0] <= 0.25 {
                coverage.push((du, dv, q));
            }
        }
    }

    let mut extent_u = [f64::INFINITY, f64::NEG_INFINITY];
    let mut extent_v = [f64::INFINITY, f64::NEG_INFINITY];
    let mut sample_points: Vec<[f64; 3]> = Vec::new();
    let (t, k, step, has_thickness, samples) = if raw.len() >= 3 {
        // Dominant thickness cluster, as on the wall path.
        let mut sorted = raw.clone();
        sorted.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap());
        let mut clusters: Vec<Vec<usize>> = Vec::new();
        let mut current: Vec<usize> = vec![0];
        for i in 1..sorted.len() {
            if sorted[i].3 - sorted[current[0]].3 <= params.cluster_tol {
                current.push(i);
            } else {
                clusters.push(std::mem::take(&mut current));
                current = vec![i];
            }
        }
        clusters.push(current);
        let best = clusters.iter().max_by_key(|c| c.len()).unwrap();
        let mut gaps: Vec<f64> = best.iter().map(|&i| sorted[i].3).collect();
        let t_med = median(&mut gaps);
        for i in raw
            .iter()
            .enumerate()
            .filter(|(_, r)| (r.3 - t_med).abs() <= params.cluster_tol)
            .map(|(i, _)| i)
        {
            extent_u[0] = extent_u[0].min(raw[i].0);
            extent_u[1] = extent_u[1].max(raw[i].0);
            extent_v[0] = extent_v[0].min(raw[i].1);
            extent_v[1] = extent_v[1].max(raw[i].1);
            sample_points.push(raw[i].2);
        }
        let k = (t_med / params.target_step).round().clamp(2.0, 6.0) as u32;
        (t_med, k, t_med / k as f64, true, sample_points.len())
    } else {
        // Single-surface (or too little thickness evidence): coverage.
        for (du, dv, q) in &coverage {
            extent_u[0] = extent_u[0].min(*du);
            extent_u[1] = extent_u[1].max(*du);
            extent_v[0] = extent_v[0].min(*dv);
            extent_v[1] = extent_v[1].max(*dv);
            sample_points.push(*q);
        }
        if sample_points.is_empty() {
            return Err(
                "no roof surface found around the click line — click two spots on the roof surface"
                    .to_string(),
            );
        }
        (0.0, 1, params.target_step, false, sample_points.len())
    };
    let quality = sample_points.len() as f64 / attempted.max(1) as f64;

    Ok(RoofInference {
        normal: n,
        axis_u: u,
        axis_v: v,
        p1,
        p2,
        offset,
        t,
        has_thickness,
        k,
        step,
        agreement,
        samples,
        quality,
        extent_u,
        extent_v,
        sample_points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box's 6 faces as a grid of outward-facing triangles. A raw 12-tri
    /// box has only 2 triangles per face — too few for the consensus at a
    /// patch edge, so tests subdivide.
    fn grid_box_tris(center: [f32; 3], size: [f32; 3], steps: usize) -> Vec<[[f32; 3]; 3]> {
        let c: [f64; 3] = [center[0] as f64, center[1] as f64, center[2] as f64];
        let s: [f64; 3] = [size[0] as f64, size[1] as f64, size[2] as f64];
        // (normal, u-axis, v-axis) for each face; u/v span the face.
        let faces: [([f64; 3], [f64; 3], [f64; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ];
        let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
        for (n, ua, va) in faces {
            let half = [
                (n[0].abs() * s[0] + ua[0].abs() * s[0] + va[0].abs() * s[0]) * 0.5,
                (n[1].abs() * s[1] + ua[1].abs() * s[1] + va[1].abs() * s[1]) * 0.5,
                (n[2].abs() * s[2] + ua[2].abs() * s[2] + va[2].abs() * s[2]) * 0.5,
            ];
            // Face plane offset along n (positive distance from center);
            // u/v spans of the face.
            let hn = dot3(n, half).abs();
            let hu = dot3(ua, half).abs();
            let hv = dot3(va, half).abs();
            let pt = |du: f64, dv: f64| -> [f64; 3] {
                [
                    c[0] + n[0] * hn + ua[0] * du + va[0] * dv,
                    c[1] + n[1] * hn + ua[1] * du + va[1] * dv,
                    c[2] + n[2] * hn + ua[2] * du + va[2] * dv,
                ]
            };
            let to_f32 = |p: [f64; 3]| [p[0] as f32, p[1] as f32, p[2] as f32];
            for i in 0..steps {
                for j in 0..steps {
                    let du0 = -hu + 2.0 * hu * i as f64 / steps as f64;
                    let du1 = -hu + 2.0 * hu * (i + 1) as f64 / steps as f64;
                    let dv0 = -hv + 2.0 * hv * j as f64 / steps as f64;
                    let dv1 = -hv + 2.0 * hv * (j + 1) as f64 / steps as f64;
                    let a = pt(du0, dv0);
                    let b = pt(du1, dv0);
                    let c = pt(du1, dv1);
                    let d = pt(du0, dv1);
                    // Outward winding: cross(b-a, c-a) must point along n.
                    let face_n = norm3(cross3(sub3(b, a), sub3(c, a)));
                    let (a, b, c, d) = if dot3(face_n, n) > 0.0 {
                        (a, b, c, d)
                    } else {
                        (a, d, c, b)
                    };
                    tris.push([to_f32(a), to_f32(b), to_f32(c)]);
                    tris.push([to_f32(a), to_f32(c), to_f32(d)]);
                }
            }
        }
        tris
    }

    /// Hollow "house": outer 2 m box with a solid 1.8 m box inside →
    /// 0.1 m thick walls on every side.
    fn shell_tris() -> Vec<[[f32; 3]; 3]> {
        let mut out = grid_box_tris([1.0, 1.0, 1.0], [2.0, 2.0, 2.0], 4);
        out.extend(grid_box_tris([1.0, 1.0, 1.0], [1.8, 1.8, 1.8], 4));
        out
    }

    #[test]
    fn infers_xplus_wall_thickness_and_extent() {
        let tris = shell_tris();
        // Pick on the +x face (x = 2.0), outward normal +x.
        let point = [2.0, 1.0, 1.0];
        let hint = [1.0, 0.0, 0.0];
        let w = infer_wall(&tris, point, hint, &InferParams::default(), &[]).expect("infer");
        assert!((w.t - 0.1).abs() < 0.01, "t = {}", w.t);
        // round(0.1/0.09) = 1 → clamped to k_min = 2
        assert_eq!(w.k, 2);
        assert!((w.normal[0] - 1.0).abs() < 0.05, "normal {:?}", w.normal);
        assert!(w.samples > 20, "samples {}", w.samples);
        // Full patch is wall, so quality ~1 and extent spans the patch.
        assert!(w.quality > 0.9, "quality {}", w.quality);
        assert!((w.extent[1] - w.extent[0] - 2.0 * 0.75).abs() < 0.1);
    }

    #[test]
    fn extent_shrinks_past_wall_edge() {
        let tris = shell_tris();
        // Pick near the top edge of the +x face (y = 1.95): the patch
        // extends above the wall, so those samples reject and the
        // v-extent (which contains y) shrinks.
        let point = [2.0, 1.95, 1.0];
        let hint = [1.0, 0.0, 0.0];
        let w = infer_wall(&tris, point, hint, &InferParams::default(), &[]).expect("infer");
        assert!((w.t - 0.1).abs() < 0.01);
        // v is the frame axis carrying y here, inverted: y = pick_y - dv
        // (u = n × up = z-ish for a +x normal). Wall top y=2.0 → dv=-0.05;
        // samples above the top (dv < -0.05) must have been rejected, so
        // the v-extent's low edge stays near -0.05 instead of -0.75.
        assert!(
            w.extent[2] > -0.75 + 0.1,
            "v0 = {} should be well inside the patch edge",
            w.extent[2]
        );
        assert!(w.quality < 0.95, "quality {}", w.quality);
    }

    #[test]
    fn single_surface_wall_falls_back_to_coverage() {
        // One plane grid only — zero-thickness wall, typical of Meshy
        // meshes. No measurable thickness; plane + extent still inferred.
        let mut single: Vec<[[f32; 3]; 3]> = Vec::new();
        let steps = 12; // fine enough for the 0.225 m centroid-coverage radius
        let pt = |du: f64, dv: f64| {
            [
                (du * 2.0) as f32,
                (dv * 1.5) as f32,
                0.0f32,
            ]
        };
        for i in 0..steps {
            for j in 0..steps {
                let u0 = -1.0 + 2.0 * i as f64 / steps as f64;
                let u1 = -1.0 + 2.0 * (i + 1) as f64 / steps as f64;
                let v0 = -1.0 + 2.0 * j as f64 / steps as f64;
                let v1 = -1.0 + 2.0 * (j + 1) as f64 / steps as f64;
                single.push([pt(u0, v0), pt(u1, v0), pt(u1, v1)]);
                single.push([pt(u0, v0), pt(u1, v1), pt(u0, v1)]);
            }
        }
        let w = infer_wall(&single, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], &InferParams::default(), &[])
            .expect("infer");
        assert!(!w.has_thickness, "single surface must report no thickness");
        assert_eq!(w.t, 0.0);
        assert!(w.samples > 20, "samples {}", w.samples);
        assert!(w.quality > 0.9, "quality {}", w.quality);
    }

    #[test]
    fn rejects_pick_off_wall() {
        let tris = shell_tris();
        // Pick in open air next to the shell: no thickness evidence.
        let point = [3.0, 1.0, 1.0];
        let hint = [1.0, 0.0, 0.0];
        let w = infer_wall(&tris, point, hint, &InferParams::default(), &[]);
        assert!(w.is_err());
    }

    #[test]
    fn rotated_wall_gets_free_orientation() {
        // A thin rotated slab: 0.1 m thick, yaw 30°. The inferred normal
        // must follow the rotation, not snap to an axis. Triangulated
        // manually with a face grid (a 12-tri box has only 2 triangles
        // per face, below the consensus threshold).
        let yaw = 30.0f64.to_radians();
        let (c, s) = (yaw.cos() as f32, yaw.sin() as f32);
        let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
        // Slab: local x in [-1,1], y in [0,2], z in [-0.05,0.05], rotated
        // about y, centered at (1,1,1).
        let rot = |x: f32, y: f32, z: f32| {
            [1.0 + x * c + z * s, y, 1.0 - x * s + z * c]
        };
        let steps = 4;
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        for face in [0.05f32, -0.05] {
            for i in 0..steps {
                for j in 0..steps {
                    let x0 = lerp(-1.0, 1.0, i as f32 / steps as f32);
                    let x1 = lerp(-1.0, 1.0, (i + 1) as f32 / steps as f32);
                    let y0 = lerp(0.0, 2.0, j as f32 / steps as f32);
                    let y1 = lerp(0.0, 2.0, (j + 1) as f32 / steps as f32);
                    let a = rot(x0, y0, face);
                    let b = rot(x1, y0, face);
                    let cc = rot(x1, y1, face);
                    let d = rot(x0, y1, face);
                    // Winding so the +z face's normal points +z (outward).
                    if face > 0.0 {
                        tris.push([a, b, cc]);
                        tris.push([a, cc, d]);
                    } else {
                        tris.push([a, cc, b]);
                        tris.push([a, d, cc]);
                    }
                }
            }
        }
        // Pick on the slab's +x-ish face, hint = rotated normal.
        // The slab is thin along local z, so the face normal is local ẑ
        // rotated: (sin yaw, 0, cos yaw).
        let hint = norm3([yaw.sin(), 0.0, yaw.cos()]);
        let point = [
            1.0 + 0.05 * yaw.sin(),
            1.0,
            1.0 + 0.05 * yaw.cos(),
        ];
        let w = infer_wall(&tris, point, hint, &InferParams::default(), &[]).expect("infer");
        assert!((w.t - 0.1).abs() < 0.02, "t = {}", w.t);
        assert!(
            (dot3(w.normal, hint) - 1.0).abs() < 0.05,
            "normal {:?} vs hint {:?}",
            w.normal,
            hint
        );
    }

    #[test]
    fn debug_negx_normals() {
        let tris = shell_tris();
        let point = [0.0, 1.0, 1.0];
        let mut count = 0;
        for tri in &tris {
            let c = centroid3(tri);
            let d = ((c[0] - point[0]).powi(2) + (c[1] - point[1]).powi(2) + (c[2] - point[2]).powi(2)).sqrt();
            if d < 1.0 {
                let e1 = sub3([tri[1][0] as f64, tri[1][1] as f64, tri[1][2] as f64], [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64]);
                let e2 = sub3([tri[2][0] as f64, tri[2][1] as f64, tri[2][2] as f64], [tri[0][0] as f64, tri[0][1] as f64, tri[0][2] as f64]);
                let n = norm3(cross3(e1, e2));
                if count < 6 {
                    eprintln!("DBG near tri c={:?} n={:?}", c, n);
                }
                count += 1;
            }
        }
        eprintln!("DBG near count = {}", count);
    }

    #[test]
    fn exclusion_box_removes_triangles_from_inference() {
        let tris = shell_tris();
        // Exclude everything with x > 1.8: the +x wall is gone.
        let excludes = [[[1.8, -10.0, -10.0], [10.0, 10.0, 10.0]]];
        let point = [2.0, 1.0, 1.0];
        let hint = [1.0, 0.0, 0.0];
        let w = infer_wall(&tris, point, hint, &InferParams::default(), &excludes);
        assert!(w.is_err(), "excluded wall must not infer");
        // A wall outside the box still works.
        let point = [0.0, 1.0, 1.0]; // -x face
        let hint = [-1.0, 0.0, 0.0];
        eprintln!("DEBUG neg-x consensus check");
        let w = infer_wall(&tris, point, hint, &InferParams::default(), &excludes).expect("infer");
        assert!((w.t - 0.1).abs() < 0.01);
    }

    #[test]
    fn roof_two_clicks_infer_pitched_slab() {
        // A slab tilted 10° from horizontal, thickness 0.1, ridge along
        // x. Two picks on the top surface.
        let pitch = 10.0f64.to_radians();
        let n = norm3([0.0, pitch.cos(), pitch.sin()]);
        let u = [1.0, 0.0, 0.0];
        let v = cross3(n, u);
        let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
        let pt = |du: f64, dv: f64, along_n: f64| -> [f64; 3] {
            [
                u[0] * du + v[0] * dv + n[0] * along_n,
                u[1] * du + v[1] * dv + n[1] * along_n,
                u[2] * du + v[2] * dv + n[2] * along_n,
            ]
        };
        let to32 = |p: [f64; 3]| [p[0] as f32, p[1] as f32, p[2] as f32];
        for face in [0.0f64, -0.1] {
            let steps = 8;
            for i in 0..steps {
                for j in 0..steps {
                    let ua0 = -2.0 + 4.0 * i as f64 / steps as f64;
                    let ua1 = -2.0 + 4.0 * (i + 1) as f64 / steps as f64;
                    let vb0 = -1.5 + 3.0 * j as f64 / steps as f64;
                    let vb1 = -1.5 + 3.0 * (j + 1) as f64 / steps as f64;
                    let p00 = pt(ua0, vb0, face);
                    let p10 = pt(ua1, vb0, face);
                    let p11 = pt(ua1, vb1, face);
                    let p01 = pt(ua0, vb1, face);
                    if face == 0.0 {
                        tris.push([to32(p00), to32(p10), to32(p11)]);
                        tris.push([to32(p00), to32(p11), to32(p01)]);
                    } else {
                        tris.push([to32(p00), to32(p11), to32(p10)]);
                        tris.push([to32(p00), to32(p01), to32(p11)]);
                    }
                }
            }
        }
        // Two picks on the top surface, well apart along the ridge.
        let p1 = pt(-1.5, 0.0, 0.0);
        let p2 = pt(1.5, 0.0, 0.0);
        let r = infer_roof(&tris, p1, n, p2, n, &InferParams::default(), &[]).expect("infer roof");
        assert!((r.t - 0.1).abs() < 0.02, "t = {}", r.t);
        assert!(r.has_thickness);
        assert!(r.agreement > 0.99);
        assert!((dot3(r.normal, n) - 1.0).abs() < 0.05, "normal {:?}", r.normal);
        // Slab spans local u -2..2; p1 sits at -1.5, so accepted samples
        // must cover the full click span and run to the slab edges.
        assert!(r.extent_u[1] - r.extent_u[0] > 3.0, "u {:?}", r.extent_u);
        assert!(r.extent_u[1] >= 2.9 && r.extent_u[0] <= -0.3, "u {:?}", r.extent_u);
    }

    #[test]
    fn roof_rejects_mismatched_normals() {
        let tris = shell_tris();
        // One pick on a wall, one on the top: normals disagree.
        let p1 = [2.0, 1.0, 1.0];
        let n1 = [1.0, 0.0, 0.0];
        let p2 = [1.0, 2.0, 1.0];
        let n2 = [0.0, 1.0, 0.0];
        let r = infer_roof(&tris, p1, n1, p2, n2, &InferParams::default(), &[]);
        assert!(r.is_err(), "mismatched normals must be rejected");
    }
}
