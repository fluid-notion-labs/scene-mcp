//! Experimental: find wall planes by probing inward from each side of a
//! building mesh's bounding box.
//!
//! For each of the four vertical sides (x-, x+, z-, z+), split the side
//! into strips `step` wide along its length and restrict to a horizontal
//! y band (the wall zone, excluding roof and foundation) — together these
//! form probe columns marching inward from the bbox face. For each column
//! we compute which inward cells (of `step` width) the mesh actually
//! occupies: each triangle is clipped exactly against the column (strip ×
//! band × inward half-space) and, being convex, covers a contiguous run of
//! cells. Aggregating over strips gives a coverage profile per side: the
//! fraction of strips occupied at each distance. The wall plane is the
//! dominant high-coverage distance; sparse hits near the face are fences,
//! overhangs and clutter.
//!
//! Intended to become a proper tool once the algorithm settles.

use scene_core::{Scene, sweep::triangles};

#[derive(Clone, Copy)]
struct TriBox {
    min: [f32; 3],
    max: [f32; 3],
}

pub struct SideScan {
    /// Side name, e.g. "x-" (face at bbox min x, probing inward +x).
    pub side: String,
    /// Grid: (height slice index, strip index) -> first-hit distance in
    /// metres inward from the bbox face; None = no mesh.
    pub hits: Vec<Option<f64>>,
    pub n_h: usize,
    pub n_strips: usize,
}

impl SideScan {
    /// Histogram of first-hit distances over all face cells, binned at
    /// `bin` metres. Returns (bin_start, count) sorted by distance.
    pub fn histogram(&self, bin: f64) -> Vec<(f64, usize)> {
        let mut out: Vec<(f64, usize)> = self
            .hits
            .iter()
            .flatten()
            .map(|d| ((d / bin).floor() * bin, 1usize))
            .fold(Vec::new(), |mut acc, (b, _)| {
                match acc.iter_mut().find(|(bb, _)| *bb == b) {
                    Some(e) => e.1 += 1,
                    None => acc.push((b, 1)),
                }
                acc
            });
        out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        out
    }

    /// Cells (height slice, strip) whose first hit is within [d, d + tol).
    pub fn cells_at(&self, d: f64, tol: f64) -> Vec<(usize, usize)> {
        self.hits
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let d0 = h.as_ref()? - d;
                if (0.0..tol).contains(&d0) {
                    Some((i / self.n_strips, i % self.n_strips))
                } else {
                    None
                }
            })
            .collect()
    }
}

/// Scan one side's face as a grid of probe columns (height slices x
/// strips). Each column starts just inside the bbox face and extends
/// inward to `margin`; the recorded distance is the first mesh contact,
/// computed exactly (triangle clipped against the column).
#[allow(clippy::too_many_arguments)]
fn scan_side(
    boxes: &[TriBox],
    tris: &[[[f32; 3]; 3]],
    cands: &[u32],
    scale: [f64; 3],
    a: usize,
    b: usize,
    side_char: char,
    face: f64,
    mins: [f64; 3],
    maxs: [f64; 3],
    step: f64,
    hlo: f64,
    hhi: f64,
    hstep: f64,
    margin: f64,
) -> SideScan {
    let n_h = (((hhi - hlo) / hstep).ceil() as usize).max(1);
    let n_strips = (((maxs[b] - mins[b]) / step).ceil() as usize).max(1);
    let inward = if side_char == '-' { 1.0f64 } else { -1.0f64 };
    let face32 = face as f32;

    let mut order: Vec<u32> = cands.to_vec();
    let near = |t: &TriBox| {
        let v = if side_char == '-' { t.min[a] } else { t.max[a] };
        (v as f64 - face) * inward
    };
    order.sort_by(|&x, &y| {
        near(&boxes[x as usize])
            .partial_cmp(&near(&boxes[y as usize]))
            .unwrap()
    });

    let mut hits = vec![None; n_h * n_strips];
    let mut scratch: Vec<[f32; 3]> = Vec::with_capacity(16);
    for &ci in &order {
        let t = &boxes[ci as usize];
        let d_near = near(t);
        if d_near >= margin {
            // Sorted by d_near: everything after is too deep to matter.
            break;
        }
        let slo_i = (((t.min[b] - mins[b] as f32) / step as f32).floor() as i64)
            .clamp(0, n_strips as i64 - 1) as usize;
        let shi_i = (((t.max[b] - mins[b] as f32) / step as f32).floor() as i64)
            .clamp(0, n_strips as i64 - 1) as usize;
        let ylo_i = (((t.min[1] as f64 - (mins[1] + hlo)) / hstep).floor() as i64)
            .clamp(0, n_h as i64 - 1) as usize;
        let yhi_i = (((t.max[1] as f64 - (mins[1] + hlo)) / hstep).floor() as i64)
            .clamp(0, n_h as i64 - 1) as usize;
        for hi in ylo_i..=yhi_i {
            let cylo = (mins[1] + hlo + hi as f64 * hstep) as f32;
            let cyhi = (mins[1] + hlo + (hi + 1) as f64 * hstep) as f32;
            // Cheap reject on this slice.
            if t.min[1] > cyhi || t.max[1] < cylo {
                continue;
            }
            for s in slo_i..=shi_i {
                let idx = hi * n_strips + s;
                if let Some(d) = hits[idx] {
                    if d <= d_near {
                        continue; // cannot beat the current best
                    }
                }
                let slo = mins[b] + s as f64 * step;
                let shi = slo + step;
                scratch.clear();
                for v in &tris[ci as usize] {
                    scratch.push([
                        v[0] * scale[0] as f32,
                        v[1] * scale[1] as f32,
                        v[2] * scale[2] as f32,
                    ]);
                }
                clip_half(&mut scratch, a, side_char == '+', face32);
                clip_half(&mut scratch, b, false, slo as f32);
                clip_half(&mut scratch, b, true, shi as f32);
                clip_half(&mut scratch, 1, false, cylo);
                clip_half(&mut scratch, 1, true, cyhi);
                if scratch.is_empty() {
                    continue;
                }
                let d = if side_char == '-' {
                    scratch.iter().map(|p| p[a]).fold(f32::INFINITY, f32::min) as f64 - face
                } else {
                    face - scratch.iter().map(|p| p[a]).fold(f32::NEG_INFINITY, f32::max) as f64
                };
                let d = d.max(0.0);
                if d < hits[idx].unwrap_or(f64::INFINITY) {
                    hits[idx] = Some(d);
                }
            }
        }
    }
    SideScan { side: format!("{}{}", ['x', 'y', 'z'][a], side_char), hits, n_h, n_strips }
}

/// Scan all four vertical sides and analyse: the dominant first-hit
/// distance per side is the wall plane.
pub fn scan(
    scene: &Scene,
    scale: [f64; 3],
    step: f64,
    hstep: f64,
    hlo: f64,
    hhi: f64,
    margin: f64,
) -> anyhow::Result<Vec<SideScan>> {
    let tris = triangles(scene)?;
    if tris.is_empty() {
        anyhow::bail!("no mesh triangles");
    }
    let mut mins = [f64::INFINITY; 3];
    let mut maxs = [f64::NEG_INFINITY; 3];
    let mut boxes = Vec::with_capacity(tris.len());
    for t in &tris {
        let mut bmin = [f32::INFINITY; 3];
        let mut bmax = [f32::NEG_INFINITY; 3];
        for v in t {
            for a in 0..3 {
                let s = v[a] * scale[a] as f32;
                bmin[a] = bmin[a].min(s);
                bmax[a] = bmax[a].max(s);
                mins[a] = mins[a].min(s as f64);
                maxs[a] = maxs[a].max(s as f64);
            }
        }
        boxes.push(TriBox { min: bmin, max: bmax });
    }
    // Candidates with any overlap in the height range.
    let ylo = (mins[1] + hlo) as f32;
    let yhi = (mins[1] + hhi) as f32;
    let cands: Vec<u32> = boxes
        .iter()
        .enumerate()
        .filter(|(_, t)| t.min[1] <= yhi && t.max[1] >= ylo)
        .map(|(i, _)| i as u32)
        .collect();

    let mut out = Vec::new();
    for &a in &[0usize, 2usize] {
        let b = if a == 0 { 2 } else { 0 };
        out.push(scan_side(
            &boxes, &tris, &cands, scale, a, b, '-', mins[a], mins, maxs, step, hlo, hhi, hstep, margin,
        ));
        out.push(scan_side(
            &boxes, &tris, &cands, scale, a, b, '+', maxs[a], mins, maxs, step, hlo, hhi, hstep, margin,
        ));
    }
    Ok(out)
}

/// Depth-bucket character for the ASCII face map.
fn map_char(d: Option<f64>) -> char {
    match d {
        None => '.',
        Some(d) if d < 0.5 => 'a',
        Some(d) if d < 1.0 => 'b',
        Some(d) if d < 1.5 => 'c',
        Some(d) if d < 2.0 => 'd',
        Some(d) if d < 3.0 => 'e',
        Some(d) if d < 5.0 => 'f',
        _ => 'g',
    }
}

/// ASCII depth map of a side's face: rows = height slices (top row =
/// highest slice), cols = strips. Legend: . none, a<0.5, b<1, c<1.5,
/// d<2, e<3, f<5, g>=5 (metres inward).
pub fn map(sc: &SideScan) -> String {
    let mut out = String::new();
    for h in (0..sc.n_h).rev() {
        let ylo = h as f64 * 0.25; // only for display order
        let _ = ylo;
        let row: String = (0..sc.n_strips)
            .map(|s| map_char(sc.hits[h * sc.n_strips + s]))
            .collect();
        out.push_str(&format!("  {}\n", row));
    }
    out
}

/// Human-readable report: per side, the face-cell histogram of first hits
/// and the dominant distance (= wall plane candidate).
pub fn report(scans: &[SideScan], step: f64, hstep: f64, bin: f64) -> String {
    let mut out = String::new();
    for sc in scans {
        let total: usize = sc.hits.iter().filter(|h| h.is_some()).count();
        let cells = sc.n_h * sc.n_strips;
        out.push_str(&format!(
            "side {}: {} height slices x {} strips = {} cells, {} hit\n",
            sc.side, sc.n_h, sc.n_strips, cells, total
        ));
        let hist = sc.histogram(bin);
        // top 3 bins
        let mut top: Vec<(f64, usize)> = hist.clone();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        for (start, count) in &hist {
            let bar = "#".repeat((*count * 60 / cells.max(1)).max(if *count > 0 { 1 } else { 0 }));
            out.push_str(&format!(
                "  d {:>5.2} m: {:>4} cells ({:>4.1}%) {}\n",
                start,
                count,
                100.0 * *count as f64 / cells.max(1) as f64,
                bar
            ));
        }
        if let Some((d, _)) = top.first() {
            let cells_at = sc.cells_at(*d, bin).len();
            out.push_str(&format!(
                "  dominant: d = {:.2} m ({} of {} cells)\n",
                d, cells_at, cells
            ));
        }
        out.push_str(&format!(
            "  face map ({} strips/row, top = highest slice; . none a<.5 b<1 c<1.5 d<2 e<3 f<5 g>=5):\n",
            sc.n_strips
        ));
        out.push_str(&map(sc));
        out.push('\n');
    }
    out
}

/// Clip a convex polygon (triangle) against a half-space: keep points with
/// coordinate <= bound if `keep_le`, else >= bound. Sutherland-Hodgman.
fn clip_half(poly: &mut Vec<[f32; 3]>, axis: usize, keep_le: bool, bound: f32) {
    if poly.is_empty() {
        return;
    }
    let src = std::mem::take(poly);
    let n = src.len();
    let val = |p: &[f32; 3]| p[axis];
    let inside = |p: &[f32; 3]| if keep_le { val(p) <= bound } else { val(p) >= bound };
    for i in 0..n {
        let cur = src[i];
        let nxt = src[(i + 1) % n];
        let (ic, inx) = (inside(&cur), inside(&nxt));
        if ic {
            poly.push(cur);
        }
        if ic != inx {
            let d = val(&nxt) - val(&cur);
            let t = if d.abs() > 1e-12 { (bound - val(&cur)) / d } else { 0.5 };
            let mut p = [0.0f32; 3];
            for k in 0..3 {
                p[k] = cur[k] + t * (nxt[k] - cur[k]);
            }
            poly.push(p);
        }
    }
}
