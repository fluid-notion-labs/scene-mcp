//! Wall-plane scanning: probe a building mesh from the outside to find
//! where its walls are.
//!
//! Each of the four vertical sides (x-, x+, z-, z+) is scanned as a grid
//! of probe columns (height slices x strips along the side). Each column
//! starts just inside the bounding-box face and reaches inward; the first
//! mesh contact is computed exactly (triangle clipped against the column
//! with Sutherland-Hodgman — robust for large flat wall quads that vertex
//! sampling would miss). The result per side is a depth map of the face;
//! iterative extraction pulls out the dominant planes (wall, fence,
//! carport, veranda lines), each with its coverage and height extent.
//!
//! Progress is reported through `ScanEvent`s (one per probe column) so
//! callers can visualise the scan as it runs.

use std::sync::atomic::AtomicBool;

use crate::{Scene, sweep::triangles};

#[derive(Clone, Copy)]
struct TriBox {
    min: [f32; 3],
    max: [f32; 3],
}

/// Parameters for a scan.
#[derive(Clone, Copy)]
pub struct ScanParams {
    /// Strip width along the side and probe cell size (metres).
    pub step: f64,
    /// Height slice thickness (metres).
    pub hstep: f64,
    /// Bottom of the scanned band, above the bbox bottom (metres).
    pub hlo: f64,
    /// Top of the scanned band, above the bbox bottom (metres).
    pub hhi: f64,
    /// How deep (metres) to probe inward from the bbox face.
    pub margin: f64,
}

impl Default for ScanParams {
    fn default() -> Self {
        ScanParams { step: 0.25, hstep: 0.25, hlo: 0.3, hhi: 3.0, margin: 4.0 }
    }
}

/// Progress events emitted during a scan (world/metre coordinates).
#[derive(Clone, Debug)]
pub enum ScanEvent {
    /// The scanner is currently probing this column.
    Probe { side: String, center: [f32; 3], size: [f32; 3] },
    /// A dominant plane was extracted on this side.
    Plane { side: String, distance: f64, center: [f32; 3], size: [f32; 3], cells: usize },
}

/// One side's face depth map: for each (height slice, strip) column the
/// distance (metres) from the bbox face to the first mesh contact.
pub struct SideScan {
    pub side: String,
    pub n_h: usize,
    pub n_strips: usize,
    /// Index = height_slice * n_strips + strip.
    pub hits: Vec<Option<f64>>,
}

impl SideScan {
    /// Histogram of first-hit distances over all hit cells, binned at
    /// `bin` metres: (bin start, count), sorted by distance.
    pub fn histogram(&self, bin: f64) -> Vec<(f64, usize)> {
        let mut out: Vec<(f64, usize)> = Vec::new();
        for d in self.hits.iter().flatten() {
            let b = (d / bin).floor() * bin;
            match out.iter_mut().find(|(bb, _)| *bb == b) {
                Some(e) => e.1 += 1,
                None => out.push((b, 1)),
            }
        }
        out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        out
    }

    /// Cells whose first hit is within [d, d + tol).
    pub fn cells_at(&self, d: f64, tol: f64) -> Vec<(usize, usize)> {
        self.hits
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let off = h.as_ref()? - d;
                if (0.0..tol).contains(&off) {
                    Some((i / self.n_strips, i % self.n_strips))
                } else {
                    None
                }
            })
            .collect()
    }
}

/// A plane extracted from a side's depth map.
#[derive(Clone, Debug)]
pub struct Plane {
    /// Distance inward from the bbox face (metres).
    pub distance: f64,
    /// (height slice, strip) cells belonging to the plane.
    pub cells: Vec<(usize, usize)>,
}

impl Plane {
    /// Fraction of the side's face cells covered by this plane.
    pub fn coverage(&self, total_cells: usize) -> f64 {
        self.cells.len() as f64 / total_cells.max(1) as f64
    }

    /// Height extent above the bbox bottom (metres).
    pub fn height_extent(&self, p: &ScanParams) -> (f64, f64) {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for &(h, _) in &self.cells {
            lo = lo.min(p.hlo + h as f64 * p.hstep);
            hi = hi.max(p.hlo + (h + 1) as f64 * p.hstep);
        }
        if lo > hi {
            (0.0, 0.0)
        } else {
            (lo, hi)
        }
    }

    /// Extent along the side, as fraction of the side length (0..1).
    pub fn strip_extent(&self, n_strips: usize) -> (f64, f64) {
        let mut lo = usize::MAX;
        let mut hi = 0usize;
        for &(_, s) in &self.cells {
            lo = lo.min(s);
            hi = hi.max(s);
        }
        if lo == usize::MAX {
            (0.0, 0.0)
        } else {
            (lo as f64 / n_strips as f64, (hi + 1) as f64 / n_strips as f64)
        }
    }
}

/// Extract up to `max_planes` dominant planes from a depth map: repeatedly
/// take the densest distance cluster (bin `tol`), record it as a plane,
/// and mask its cells so the next plane emerges.
pub fn extract_planes(scan: &SideScan, p: &ScanParams, max_planes: usize, min_cells: usize) -> Vec<Plane> {
    let mut remaining: Vec<Option<f64>> = scan.hits.clone();
    let mut out = Vec::new();
    for _ in 0..max_planes {
        // Densest bin among remaining hits.
        let mut bins: Vec<(usize, usize)> = Vec::new(); // (bin index, count)
        for d in remaining.iter().flatten() {
            let b = (d / p.step).floor() as usize;
            match bins.iter_mut().find(|(bb, _)| *bb == b) {
                Some(e) => e.1 += 1,
                None => bins.push((b, 1)),
            }
        }
        let Some(&(best_bin, best_count)) = bins.iter().max_by_key(|(_, c)| *c) else {
            break;
        };
        if best_count < min_cells {
            break;
        }
        let cells: Vec<(usize, usize)> = remaining
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let d = h.as_ref()?;
                if (d / p.step).floor() as usize == best_bin {
                    Some((i / scan.n_strips, i % scan.n_strips))
                } else {
                    None
                }
            })
            .collect();
        let distance = cells
            .iter()
            .map(|&(h, s)| remaining[h * scan.n_strips + s].unwrap())
            .sum::<f64>()
            / cells.len() as f64;
        for &(h, s) in &cells {
            remaining[h * scan.n_strips + s] = None;
        }
        out.push(Plane { distance, cells });
    }
    out
}

/// Scan all four vertical sides of the scene's meshes.
///
/// `events`, if given, receives a `ScanEvent::Probe` per column (in scan
/// order) and `ScanEvent::Plane` as each side's planes are extracted.
pub fn scan(
    scene: &Scene,
    scale: [f64; 3],
    p: &ScanParams,
    mut events: Option<&mut dyn FnMut(&ScanEvent)>,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<Vec<SideScan>> {
    let tris = triangles(scene)?;
    if tris.is_empty() {
        anyhow::bail!("no mesh triangles");
    }
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
        anyhow::bail!("scan cancelled");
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
    let ylo = (mins[1] + p.hlo) as f32;
    let yhi = (mins[1] + p.hhi) as f32;
    let cands: Vec<u32> = boxes
        .iter()
        .enumerate()
        .filter(|(_, t)| t.min[1] <= yhi && t.max[1] >= ylo)
        .map(|(i, _)| i as u32)
        .collect();

    let mut out = Vec::new();
    for &a in &[0usize, 2usize] {
        let b = if a == 0 { 2 } else { 0 };
        for side_char in ['-', '+'] {
            let face = if side_char == '-' { mins[a] } else { maxs[a] };
            let sc = scan_side(
                &boxes, &tris, &cands, scale, a, b, side_char, face, mins, maxs, p,
                events.as_deref_mut(), cancel,
            )?;
            // Extract planes and report them (only meaningful ones).
            if let Some(cb) = events.as_deref_mut() {
                for plane in extract_planes(&sc, p, 4, 4) {
                    let cov = plane.coverage(sc.n_h * sc.n_strips);
                    if cov < 0.02 {
                        continue;
                    }
                    let Some(geom) = plane_box(&sc, &plane, face, side_char, a, b, mins, maxs, p)
                    else {
                        continue;
                    };
                    cb(&ScanEvent::Plane {
                        side: format!("{}{}", ['x', 'y', 'z'][a], side_char),
                        distance: plane.distance,
                        center: geom.0,
                        size: geom.1,
                        cells: plane.cells.len(),
                    });
                }
            }
            out.push(sc);
        }
    }
    Ok(out)
}

/// World-space box (center, size) for a plane marker on a side.
#[allow(clippy::too_many_arguments)]
fn plane_box(
    sc: &SideScan,
    plane: &Plane,
    face: f64,
    side_char: char,
    a: usize,
    b: usize,
    mins: [f64; 3],
    maxs: [f64; 3],
    p: &ScanParams,
) -> Option<([f32; 3], [f32; 3])> {
    let (hlo, hhi) = plane.height_extent(p);
    let (slo_frac, shi_frac) = plane.strip_extent(sc.n_strips);
    let slo = mins[b] + slo_frac * (maxs[b] - mins[b]);
    let shi = mins[b] + shi_frac * (maxs[b] - mins[b]);
    if shi - slo < 1e-3 || hhi - hlo < 1e-3 {
        return None;
    }
    let inward = if side_char == '-' { 1.0 } else { -1.0 };
    let pa = face + inward * (plane.distance + p.step / 2.0);
    let mut center = [0.0f32; 3];
    let mut size = [0.0f32; 3];
    center[a] = pa as f32;
    size[a] = 0.06;
    center[b] = ((slo + shi) / 2.0) as f32;
    size[b] = (shi - slo) as f32;
    center[1] = ((mins[1] + hlo) + (mins[1] + hhi)) as f32 / 2.0;
    size[1] = (hhi - hlo) as f32;
    Some((center, size))
}

/// Scan one side's face as a grid of probe columns.
#[allow(clippy::too_many_arguments)]
fn scan_side<F>(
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
    p: &ScanParams,
    mut events: Option<&mut F>,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<SideScan>
where
    F: FnMut(&ScanEvent) + ?Sized,
{
    let side = format!("{}{}", ['x', 'y', 'z'][a], side_char);
    let n_h = (((p.hhi - p.hlo) / p.hstep).ceil() as usize).max(1);
    let n_strips = (((maxs[b] - mins[b]) / p.step).ceil() as usize).max(1);
    let inward = if side_char == '-' { 1.0f64 } else { -1.0f64 };
    let near = |t: &TriBox| {
        let v = if side_char == '-' { t.min[a] } else { t.max[a] };
        (v as f64 - face) * inward
    };

    // Column buckets: candidate triangles per (height slice, strip).
    let mut columns: Vec<Vec<u32>> = vec![Vec::new(); n_h * n_strips];
    for &ci in cands {
        let t = &boxes[ci as usize];
        let s_lo = (((t.min[b] - mins[b] as f32) / p.step as f32).floor() as i64)
            .clamp(0, n_strips as i64 - 1) as usize;
        let s_hi = (((t.max[b] - mins[b] as f32) / p.step as f32).floor() as i64)
            .clamp(0, n_strips as i64 - 1) as usize;
        let h_lo = (((t.min[1] as f64 - (mins[1] + p.hlo)) / p.hstep).floor() as i64)
            .clamp(0, n_h as i64 - 1) as usize;
        let h_hi = (((t.max[1] as f64 - (mins[1] + p.hlo)) / p.hstep).floor() as i64)
            .clamp(0, n_h as i64 - 1) as usize;
        for h in h_lo..=h_hi {
            for s in s_lo..=s_hi {
                columns[h * n_strips + s].push(ci);
            }
        }
    }

    let mut hits = vec![None; n_h * n_strips];
    let mut scratch: Vec<[f32; 3]> = Vec::with_capacity(16);
    let face32 = face as f32;
    for h in 0..n_h {
        let cylo = (mins[1] + p.hlo + h as f64 * p.hstep) as f32;
        let cyhi = (mins[1] + p.hlo + (h + 1) as f64 * p.hstep) as f32;
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            anyhow::bail!("scan cancelled");
        }
        for s in 0..n_strips {
            // Progress event: current probe column position.
            if let Some(cb) = &mut events {
                let slo = mins[b] + s as f64 * p.step;
                let shi = slo + p.step;
                let mut center = [0.0f32; 3];
                let mut size = [0.0f32; 3];
                center[a] = face as f32;
                size[a] = 0.1;
                center[b] = ((slo + shi) / 2.0) as f32;
                size[b] = (shi - slo) as f32;
                center[1] = (cylo + cyhi) / 2.0;
                size[1] = cyhi - cylo;
                (**cb)(&ScanEvent::Probe {
                    side: side.clone(),
                    center,
                    size,
                });
            }
            let col = &mut columns[h * n_strips + s];
            if col.is_empty() {
                continue;
            }
            col.sort_by(|&x, &y| {
                near(&boxes[x as usize])
                    .partial_cmp(&near(&boxes[y as usize]))
                    .unwrap()
            });
            // First mesh contact in this column: scan nearest-first.
            let mut best = p.margin;
            let slo = mins[b] + s as f64 * p.step;
            let shi = slo + p.step;
            for &ci in col.iter() {
                let t = &boxes[ci as usize];
                let d_near = near(t);
                if d_near >= best {
                    break; // sorted: nothing further can be closer
                }
                // Exact intersection of the triangle with the column.
                scratch.clear();
                for v in &tris[ci as usize] {
                    scratch.push([
                        v[0] * scale[0] as f32,
                        v[1] * scale[1] as f32,
                        v[2] * scale[2] as f32,
                    ]);
                }
                clip_half(&mut scratch, a, side_char == '+', face32);
                clip_half(&mut scratch, b, false, slo as f32); // keep >= slo
                clip_half(&mut scratch, b, true, shi as f32); // keep <= shi
                clip_half(&mut scratch, 1, false, cylo); // keep >= cylo
                clip_half(&mut scratch, 1, true, cyhi); // keep <= cyhi
                if scratch.is_empty() {
                    continue;
                }
                let d = if side_char == '-' {
                    scratch.iter().map(|q| q[a]).fold(f32::INFINITY, f32::min) as f64 - face
                } else {
                    face - scratch.iter().map(|q| q[a]).fold(f32::NEG_INFINITY, f32::max) as f64
                };
                let d = d.max(0.0);
                if d < best {
                    best = d;
                    hits[h * n_strips + s] = Some(d);
                }
            }
        }
    }
    Ok(SideScan { side, n_h, n_strips, hits })
}

/// Clip a convex polygon (triangle) against a half-space: keep points with
/// coordinate <= bound if `keep_le`, else >= bound. Sutherland-Hodgman.
pub(crate) fn clip_half(poly: &mut Vec<[f32; 3]>, axis: usize, keep_le: bool, bound: f32) {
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

/// Human-readable scan report: per side, face-cell histogram, extracted
/// planes, and an ASCII depth map.
pub fn report(scans: &[SideScan], p: &ScanParams, bin: f64) -> String {
    let mut out = String::new();
    for sc in scans {
        let cells = sc.n_h * sc.n_strips;
        let total: usize = sc.hits.iter().filter(|h| h.is_some()).count();
        out.push_str(&format!(
            "side {}: {} height slices x {} strips = {} cells, {} hit\n",
            sc.side, sc.n_h, sc.n_strips, cells, total
        ));
        for (start, count) in sc.histogram(bin) {
            let bar = "#".repeat((count * 60 / cells.max(1)).max(if count > 0 { 1 } else { 0 }));
            out.push_str(&format!(
                "  d {:>5.2} m: {:>4} cells ({:>4.1}%) {}\n",
                start,
                count,
                100.0 * count as f64 / cells.max(1) as f64,
                bar
            ));
        }
        let planes = extract_planes(sc, p, 4, 4);
        if !planes.is_empty() {
            out.push_str("  planes:\n");
            for pl in &planes {
                let (h0, h1) = pl.height_extent(p);
                let (s0, s1) = pl.strip_extent(sc.n_strips);
                out.push_str(&format!(
                    "    d {:.2} m: {} cells ({:.0}%), height {:.2}–{:.2} m, along side {:.0}–{:.0}%\n",
                    pl.distance,
                    pl.cells.len(),
                    pl.coverage(cells) * 100.0,
                    h0,
                    h1,
                    s0 * 100.0,
                    s1 * 100.0
                ));
            }
        }
        out.push_str(&format!(
            "  face map ({} strips/row, top = highest slice; . none a<.5 b<1 c<1.5 d<2 e<3 f<5 g>=5 m):\n",
            sc.n_strips
        ));
        out.push_str(&map(sc));
        out.push('\n');
    }
    out
}

/// ASCII depth map of a side's face: rows = height slices (top row =
/// highest slice), cols = strips.
pub fn map(sc: &SideScan) -> String {
    let mut out = String::new();
    for h in (0..sc.n_h).rev() {
        let row: String = (0..sc.n_strips)
            .map(|s| map_char(sc.hits[h * sc.n_strips + s]))
            .collect();
        out.push_str(&format!("  {}\n", row));
    }
    out
}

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
