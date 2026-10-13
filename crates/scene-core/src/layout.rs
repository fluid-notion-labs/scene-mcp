//! Axis-aligned wall layout extraction from a voxel occupancy grid.
//!
//! Plan-slice run-length algorithm: slice the grid over a height band
//! (ground to roof height), build a binary XZ occupancy map, find long
//! thin runs along each axis, group adjacent rows into wall segments,
//! then read each segment's vertical extent and detect openings (doors,
//! windows) as height gaps in its columns. Works only because buildings
//! here are axis-aligned; generic orientations would need RANSAC.

/// A voxel occupancy grid in the scaled (metre) frame.
#[derive(Clone, Debug)]
pub struct Grid {
    /// Grid min corner in metres.
    pub origin: [f64; 3],
    /// Cell counts (x, y, z).
    pub dims: [usize; 3],
    /// Spacing between cell centres (metres).
    pub step: f64,
    /// Occupancy, index = (x * dims[1] + y) * dims[2] + z.
    pub solid: Vec<bool>,
}

impl Grid {
    pub fn get(&self, x: usize, y: usize, z: usize) -> bool {
        self.solid[(x * self.dims[1] + y) * self.dims[2] + z]
    }

    /// Cell centre in metres.
    #[allow(dead_code)]
    pub fn center(&self, x: usize, y: usize, z: usize) -> [f64; 3] {
        [
            self.origin[0] + (x as f64 + 0.5) * self.step,
            self.origin[1] + (y as f64 + 0.5) * self.step,
            self.origin[2] + (z as f64 + 0.5) * self.step,
        ]
    }

    /// Low edge of cell `i` along `axis`.
    fn edge_lo(&self, axis: usize, i: usize) -> f64 {
        self.origin[axis] + i as f64 * self.step
    }

    /// High edge of cell `i` along `axis`.
    fn edge_hi(&self, axis: usize, i: usize) -> f64 {
        self.origin[axis] + (i as f64 + 1.0) * self.step
    }
}

#[derive(Clone, Debug)]
pub struct LayoutParams {
    /// Band bottom in metres above the grid origin (skips ground clutter).
    pub band_min: f64,
    /// Band top in metres above the grid origin — the roof height.
    pub band_max: f64,
    /// Minimum wall segment length in metres.
    pub min_len: f64,
    /// Minimum opening (door/window gap) height in metres.
    pub opening_min: f64,
    /// Segments whose top stays below this are dropped (fences, low
    /// clutter), in metres above the grid origin.
    pub min_top: f64,
    /// Largest along-run gap merged as a door opening (metres).
    pub door_max: f64,
}

impl Default for LayoutParams {
    fn default() -> Self {
        LayoutParams {
            band_min: 0.3,
            band_max: 3.0,
            min_len: 1.0,
            opening_min: 0.6,
            min_top: 2.0,
            door_max: 2.0,
        }
    }
}

/// An opening (door/window) in a wall segment. Extents in metres.
#[derive(Clone, Debug)]
pub struct Opening {
    /// Start along the wall's run axis.
    pub start: f64,
    /// End along the wall's run axis.
    pub end: f64,
    /// Gap bottom.
    pub sill: f64,
    /// Gap top.
    pub top: f64,
}

/// A detected wall segment. `axis` 0 = runs along X, 2 = runs along Z.
#[derive(Clone, Debug)]
pub struct WallSegment {
    pub axis: usize,
    /// Extent along the run axis (metres).
    pub lo: f64,
    pub hi: f64,
    /// Extent across the wall (thickness), along the other horizontal axis.
    pub offset_lo: f64,
    pub offset_hi: f64,
    /// Vertical extent (metres above grid origin).
    pub base: f64,
    pub top: f64,
    pub openings: Vec<Opening>,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub segments: Vec<WallSegment>,
}

/// A long run on one cross-axis row (cell indices along the run axis).
#[derive(Clone, Copy)]
struct Candidate {
    b: usize,
    lo: usize,
    hi: usize,
}

/// A group of adjacent candidates forming one segment (cell indices).
struct RawSegment {
    a_lo: usize,
    a_hi: usize,
    b_lo: usize,
    b_hi: usize,
}

/// Flood-fill air from the grid boundary; air cells that are never
/// reached are enclosed interior air. A leaky shell (open door in the
/// mesh) drains the interior, so callers should fall back when the
/// result is implausibly small.
fn interior_air(grid: &Grid) -> Vec<bool> {
    let [nx, ny, nz] = grid.dims;
    let n = nx * ny * nz;
    let mut interior = vec![true; n]; // true = candidate interior air
    let mut stack: Vec<usize> = Vec::new();
    let idx = |x: usize, y: usize, z: usize| (x * ny + y) * nz + z;
    // Seed: boundary air cells.
    for x in 0..nx {
        for y in 0..ny {
            for z in 0..nz {
                let boundary = x == 0 || y == 0 || z == 0 || x == nx - 1 || y == ny - 1 || z == nz - 1;
                if boundary && !grid.get(x, y, z) {
                    let i = idx(x, y, z);
                    interior[i] = false;
                    stack.push(i);
                }
            }
        }
    }
    while let Some(i) = stack.pop() {
        let x = i / (ny * nz);
        let rem = i % (ny * nz);
        let y = rem / nz;
        let z = rem % nz;
        for (dx, dy, dz) in [
            (1usize, 0usize, 0usize),
            (usize::MAX, 0, 0),
            (0, 1, 0),
            (0, usize::MAX, 0),
            (0, 0, 1),
            (0, 0, usize::MAX),
        ] {
            let (nx2, ny2, nz2) = (
                x.wrapping_add(dx),
                y.wrapping_add(dy),
                z.wrapping_add(dz),
            );
            if nx2 >= nx || ny2 >= ny || nz2 >= nz {
                continue;
            }
            let j = idx(nx2, ny2, nz2);
            if interior[j] && !grid.get(nx2, ny2, nz2) {
                interior[j] = false;
                stack.push(j);
            }
        }
    }
    // Solid cells are never visited by the flood; they must not count as
    // interior air.
    for (i, s) in grid.solid.iter().enumerate() {
        if *s {
            interior[i] = false;
        }
    }
    interior
}

/// Restrict the grid to the building envelope: solid cells adjacent to
/// enclosed interior air. Falls back to the input grid when the shell is
/// leaky (interior drained) so outdoor clutter then simply remains.
/// Connected components of a bool mask (6-neighbourhood); returns the
/// mask reduced to its largest component.
fn largest_component(mask: &[bool], grid: &Grid) -> Vec<bool> {
    let [nx, ny, nz] = grid.dims;
    let n = mask.len();
    let mut comp = vec![usize::MAX; n];
    let mut best_id = usize::MAX;
    let mut best_size = 0usize;
    let mut id = 0usize;
    for start in 0..n {
        if !mask[start] || comp[start] != usize::MAX {
            continue;
        }
        let mut size = 0usize;
        let mut stack = vec![start];
        comp[start] = id;
        while let Some(i) = stack.pop() {
            size += 1;
            let x = i / (ny * nz);
            let rem = i % (ny * nz);
            let y = rem / nz;
            let z = rem % nz;
            for (dx, dy, dz) in [
                (1usize, 0usize, 0usize),
                (usize::MAX, 0, 0),
                (0, 1, 0),
                (0, usize::MAX, 0),
                (0, 0, 1),
                (0, 0, usize::MAX),
            ] {
                let (x2, y2, z2) = (
                    x.wrapping_add(dx),
                    y.wrapping_add(dy),
                    z.wrapping_add(dz),
                );
                if x2 >= nx || y2 >= ny || z2 >= nz {
                    continue;
                }
                let j = (x2 * ny + y2) * nz + z2;
                if mask[j] && comp[j] == usize::MAX {
                    comp[j] = id;
                    stack.push(j);
                }
            }
        }
        if size > best_size {
            best_size = size;
            best_id = id;
        }
        id += 1;
    }
    mask.iter()
        .enumerate()
        .map(|(i, &m)| m && comp[i] == best_id)
        .collect()
}

fn envelope_grid(grid: &Grid) -> Grid {
    // Only the largest enclosed air pocket counts as the house interior;
    // smaller pockets (e.g. a fenced-in yard) would drag in their
    // surroundings.
    let interior = largest_component(&interior_air(grid), grid);
    let n_interior = interior.iter().filter(|&&b| b).count();
    let n_air = grid
        .solid
        .iter()
        .filter(|&&s| !s)
        .count();
    if (n_interior as f64) < 0.05 * n_air as f64 {
        return grid.clone();
    }
    let [nx, ny, nz] = grid.dims;
    let mut solid = vec![false; grid.solid.len()];
    let idx = |x: usize, y: usize, z: usize| (x * ny + y) * nz + z;
    for x in 0..nx {
        for y in 0..ny {
            for z in 0..nz {
                if !grid.get(x, y, z) {
                    continue;
                }
                let adjacent_interior = [
                    (1usize, 0usize, 0usize),
                    (usize::MAX, 0, 0),
                    (0, 1, 0),
                    (0, usize::MAX, 0),
                    (0, 0, 1),
                    (0, 0, usize::MAX),
                ]
                .iter()
                .any(|&(dx, dy, dz)| {
                    let (nx2, ny2, nz2) = (
                        x.wrapping_add(dx),
                        y.wrapping_add(dy),
                        z.wrapping_add(dz),
                    );
                    nx2 < nx && ny2 < ny && nz2 < nz && interior[idx(nx2, ny2, nz2)]
                });
                if adjacent_interior {
                    solid[idx(x, y, z)] = true;
                }
            }
        }
    }
    Grid {
        origin: grid.origin,
        dims: grid.dims,
        step: grid.step,
        solid,
    }
}

/// Extract wall segments from a voxel grid.
///
/// Pipeline: restrict to the building envelope (interior flood-fill —
/// kills trees, fences and other outdoor clutter), plan maps on both
/// axes, run detection, collinear grouping, collinear merge (recovers
/// floor-to-ceiling gaps as door openings), then removal of end-on
/// duplicates (a wall seen from its end also shows up as a short run on
/// the other axis).
pub fn extract(grid: &Grid, p: &LayoutParams) -> Layout {
    if grid.dims.iter().any(|&d| d == 0) {
        return Layout::default();
    }
    let grid = &envelope_grid(grid);

    let mut segments = Vec::new();
    for axis in [0usize, 2] {
        let occ = plan_map(grid, p, axis);
        let candidates = find_runs(grid, &occ, axis, p);
        for seg in group_runs(&candidates) {
            if let Some(s) = finish_segment(grid, seg, axis, p) {
                segments.push(s);
            }
        }
    }

    let mut merged: Vec<WallSegment> = Vec::new();
    for axis in [0usize, 2] {
        let axis_segs: Vec<WallSegment> = segments
            .iter()
            .filter(|s| s.axis == axis)
            .cloned()
            .collect();
        merged.extend(merge_collinear(axis_segs, grid.step, p));
    }
    let segments = dedupe_end_on(merged, grid.step);
    Layout { segments }
}

/// Merge collinear segments: same axis, offset ranges overlap, top and
/// base agree within a cell, and the along-run gap is at most `door_max`
/// metres. A real gap becomes a door opening (floor to the lesser top).
fn merge_collinear(mut segs: Vec<WallSegment>, step: f64, p: &LayoutParams) -> Vec<WallSegment> {
    segs.sort_by(|a, b| {
        a.offset_lo
            .total_cmp(&b.offset_lo)
            .then(a.lo.total_cmp(&b.lo))
    });
    let tol = step / 2.0;
    let mut out: Vec<WallSegment> = Vec::new();
    for s in segs {
        let mut absorbed = false;
        for o in out.iter_mut() {
            let off_overlap = o.offset_hi.min(s.offset_hi) - o.offset_lo.max(s.offset_lo);
            if off_overlap <= tol {
                continue;
            }
            if (o.top - s.top).abs() > step || (o.base - s.base).abs() > step {
                continue;
            }
            let gap = s.lo - o.hi;
            if gap > door_max(p) {
                continue;
            }
            if gap > tol {
                o.openings.push(Opening {
                    start: o.hi,
                    end: s.lo,
                    sill: o.base.max(s.base),
                    top: o.top.min(s.top),
                });
            }
            o.lo = o.lo.min(s.lo);
            o.hi = o.hi.max(s.hi);
            o.offset_lo = o.offset_lo.min(s.offset_lo);
            o.offset_hi = o.offset_hi.max(s.offset_hi);
            o.base = o.base.min(s.base);
            o.top = o.top.max(s.top);
            absorbed = true;
            break;
        }
        if !absorbed {
            out.push(s);
        }
    }
    out
}

fn door_max(p: &LayoutParams) -> f64 {
    p.door_max
}

/// Drop end-on duplicates: a segment whose footprint is contained in a
/// perpendicular segment's footprint and which is shorter along its run
/// is the same wall seen from its end.
fn dedupe_end_on(segs: Vec<WallSegment>, step: f64) -> Vec<WallSegment> {
    let tol = step;
    let contained = |a: &WallSegment, b: &WallSegment| {
        a.lo >= b.offset_lo - tol
            && a.hi <= b.offset_hi + tol
            && a.offset_lo >= b.lo - tol
            && a.offset_hi <= b.hi + tol
    };
    let mut drop = vec![false; segs.len()];
    for i in 0..segs.len() {
        for j in 0..segs.len() {
            if i == j || segs[i].axis == segs[j].axis {
                continue;
            }
            let (a, b) = (&segs[i], &segs[j]);
            let a_len = a.hi - a.lo;
            let b_len = b.hi - b.lo;
            if contained(a, b) && a_len + tol < b_len {
                drop[i] = true;
            }
        }
    }
    segs
        .into_iter()
        .enumerate()
        .filter_map(|(i, s)| if drop[i] { None } else { Some(s) })
        .collect()
}

/// Y cell indices whose centres fall inside the height band.
fn band_rows(grid: &Grid, p: &LayoutParams) -> Vec<usize> {
    let mut rows = Vec::new();
    for y in 0..grid.dims[1] {
        let yc = grid.origin[1] + (y as f64 + 0.5) * grid.step;
        if yc >= p.band_min && yc <= p.band_max {
            rows.push(y);
        }
    }
    rows
}

/// Is any cell of the segment's cross extent solid at (run cell `a`, height `y`)?
fn column_solid(grid: &Grid, seg: &RawSegment, run_axis: usize, a: usize, y: usize) -> bool {
    for b in seg.b_lo..=seg.b_hi {
        let (x, z) = if run_axis == 0 { (a, b) } else { (b, a) };
        if grid.get(x, y, z) {
            return true;
        }
    }
    false
}

/// Binary plan map over the band. For axis 0 (walls running along X) the
/// map is indexed [x * nz + z]; for axis 2, [z * nx + x]. The run axis is
/// always the first index.
fn plan_map(grid: &Grid, p: &LayoutParams, axis: usize) -> Vec<bool> {
    let nx = grid.dims[0];
    let nz = grid.dims[2];
    let (n_run, n_cross) = if axis == 0 { (nx, nz) } else { (nz, nx) };
    let band = band_rows(grid, p);
    let mut occ = vec![false; n_run * n_cross];
    if band.is_empty() {
        return occ;
    }
    for r in 0..n_run {
        for c in 0..n_cross {
            let (x, z) = if axis == 0 { (r, c) } else { (c, r) };
            for &y in &band {
                if grid.get(x, y, z) {
                    occ[r * n_cross + c] = true;
                    break;
                }
            }
        }
    }
    occ
}

/// Long runs along the run axis, one candidate per cross-axis row.
fn find_runs(grid: &Grid, occ: &[bool], axis: usize, p: &LayoutParams) -> Vec<Candidate> {
    let (n_run, n_cross) = if axis == 0 {
        (grid.dims[0], grid.dims[2])
    } else {
        (grid.dims[2], grid.dims[0])
    };
    let min_cells = ((p.min_len / grid.step).ceil() as usize).max(1);
    let mut out = Vec::new();
    for b in 0..n_cross {
        let mut lo: Option<usize> = None;
        for r in 0..=n_run {
            let on = r < n_run && occ[r * n_cross + b];
            if on && lo.is_none() {
                lo = Some(r);
            } else if !on {
                if let Some(l) = lo.take() {
                    if r - l >= min_cells {
                        out.push(Candidate { b, lo: l, hi: r - 1 });
                    }
                }
            }
        }
    }
    out
}

/// Merge candidates on adjacent cross rows into single segments. The
/// overlap must span most of BOTH extents, so collinear walls chain but
/// corner-adjacent perpendicular walls (tiny overlap with a long chain)
/// stay separate.
fn group_runs(cands: &[Candidate]) -> Vec<RawSegment> {
    let mut segs: Vec<RawSegment> = Vec::new();
    for c in cands {
        let mut absorbed = false;
        for s in segs.iter_mut() {
            let adjacent = c.b == s.b_hi + 1 || c.b + 1 == s.b_lo;
            if !adjacent {
                continue;
            }
            let overlap = s.a_hi.min(c.hi) as i64 - s.a_lo.max(c.lo) as i64 + 1;
            if overlap <= 0 {
                continue;
            }
            let c_len = (c.hi - c.lo + 1) as i64;
            let s_len = (s.a_hi - s.a_lo + 1) as i64;
            if (overlap as f64) < 0.8 * c_len as f64 || (overlap as f64) < 0.8 * s_len as f64 {
                continue;
            }
            s.a_lo = s.a_lo.min(c.lo);
            s.a_hi = s.a_hi.max(c.hi);
            s.b_lo = s.b_lo.min(c.b);
            s.b_hi = s.b_hi.max(c.b);
            absorbed = true;
            break;
        }
        if !absorbed {
            segs.push(RawSegment {
                a_lo: c.lo,
                a_hi: c.hi,
                b_lo: c.b,
                b_hi: c.b,
            });
        }
    }
    segs
}

/// Read vertical extent and openings for a segment; drop it if too low.
fn finish_segment(
    grid: &Grid,
    seg: RawSegment,
    axis: usize,
    p: &LayoutParams,
) -> Option<WallSegment> {
    let run_axis = axis; // 0 or 2
    let cross_axis = if axis == 0 { 2 } else { 0 };
    let ny = grid.dims[1];
    let band = band_rows(grid, p);
    if band.is_empty() {
        return None;
    }

    // Vertical extent and per-run-cell solid rows across the full grid.
    let mut base_row: Option<usize> = None;
    let mut top_row: Option<usize> = None;
    let mut columns: Vec<(Option<usize>, Option<usize>)> = Vec::new();
    for a in seg.a_lo..=seg.a_hi {
        let mut c_low: Option<usize> = None;
        let mut c_high: Option<usize> = None;
        for b in seg.b_lo..=seg.b_hi {
            let (x, z) = if run_axis == 0 { (a, b) } else { (b, a) };
            for y in 0..ny {
                if grid.get(x, y, z) {
                    if c_low.is_none() {
                        c_low = Some(y);
                    }
                    c_high = Some(y);
                }
            }
        }
        columns.push((c_low, c_high));
        if let (Some(cl), Some(ch)) = (c_low, c_high) {
            base_row = Some(base_row.map_or(cl, |b: usize| b.min(cl)));
            top_row = Some(top_row.map_or(ch, |t: usize| t.max(ch)));
        }
    }
    let (base, top) = match (base_row, top_row) {
        (Some(b), Some(t)) => (grid.edge_lo(1, b), grid.edge_hi(1, t)),
        _ => return None,
    };
    if top < p.min_top {
        return None;
    }

    // Openings: per run cell, the largest contiguous empty run inside
    // the band. Validated against the full column: solid somewhere below
    // (a doorsill or the floor course counts) and solid above (a header).
    // Band-only checks would miss doors that start at the band floor.
    let mut openings: Vec<Opening> = Vec::new();
    for (i, (c_low, c_high)) in columns.iter().enumerate() {
        let a = seg.a_lo + i;
        // Solid pattern of this column within the band.
        let solid: Vec<bool> = band.iter().map(|&y| column_solid(grid, &seg, run_axis, a, y)).collect();
        // Largest run of consecutive empty cells.
        let mut best: Option<(usize, usize)> = None; // (start index into band, len)
        let mut cur: Option<usize> = None;
        for (k, &s) in solid.iter().enumerate() {
            if s {
                if let Some(g0) = cur.take() {
                    let len = k - g0;
                    if best.map_or(true, |(_, bl)| len > bl) {
                        best = Some((g0, len));
                    }
                }
            } else if cur.is_none() {
                cur = Some(k);
            }
        }
        if let Some(g0) = cur.take() {
            let len = solid.len() - g0;
            if best.map_or(true, |(_, bl)| len > bl) {
                best = Some((g0, len));
            }
        }
        let Some((g0, glen)) = best else { continue };
        if glen == 0 {
            continue;
        }
        let first_empty = band[g0];
        // A trailing gap (empty to the band top) has no header — skip it
        // before indexing past the band.
        if g0 + glen >= band.len() {
            continue;
        }
        let first_solid_after = band[g0 + glen];
        // Solid below and above the gap — otherwise it is not a door or
        // window but an edge or a top gap.
        let solid_below = c_low.map_or(false, |l| l < first_empty);
        let solid_above = c_high.map_or(false, |h| h >= first_solid_after);
        if !solid_below || !solid_above {
            continue;
        }
        let sill = grid.edge_hi(1, first_empty - 1);
        let gap_top = grid.edge_lo(1, first_solid_after);
        if gap_top - sill < p.opening_min {
            continue;
        }
        openings.push(Opening {
            start: grid.edge_lo(run_axis, a),
            end: grid.edge_hi(run_axis, a),
            sill,
            top: gap_top,
        });
    }

    let openings = merge_adjacent_openings(openings, grid.step / 2.0);
    Some(WallSegment {
        axis: run_axis,
        lo: grid.edge_lo(run_axis, seg.a_lo),
        hi: grid.edge_hi(run_axis, seg.a_hi),
        offset_lo: grid.edge_lo(cross_axis, seg.b_lo),
        offset_hi: grid.edge_hi(cross_axis, seg.b_hi),
        base,
        top,
        openings,
    })
}

/// Columns of one opening abut each other; merge openings whose extents
/// touch and whose sill/top agree within half a cell.
fn merge_adjacent_openings(mut openings: Vec<Opening>, tol: f64) -> Vec<Opening> {
    openings.sort_by(|a, b| {
        a.start
            .total_cmp(&b.start)
            .then(a.sill.total_cmp(&b.sill))
            .then(a.top.total_cmp(&b.top))
    });
    let mut out: Vec<Opening> = Vec::new();
    for o in openings {
        if let Some(last) = out.last_mut() {
            if last.end >= o.start
                && (last.sill - o.sill).abs() <= tol
                && (last.top - o.top).abs() <= tol
            {
                last.end = last.end.max(o.end);
                continue;
            }
        }
        out.push(o);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 20 x 8 x 20 grid, step 0.5 m (10 m wide, 4 m tall, 10 m deep).
    /// Outer walls on all four sides, 2 cells (1 m) thick, with a door
    /// gap in the south wall (runs along X) at x cells 8..10, y cells 1..4.
    fn sample_grid() -> Grid {
        let nx = 20;
        let ny = 8;
        let nz = 20;
        let mut solid = vec![false; nx * ny * nz];
        let mut set = |x: usize, y: usize, z: usize| solid[(x * ny + y) * nz + z] = true;

        // North and south walls: z 0..2 and z 18..20, x 0..20, full height.
        for x in 0..nx {
            for z in [0, 1, 18, 19] {
                for y in 0..6 {
                    set(x, y, z);
                }
            }
        }
        // East and west walls: x 0..2 and x 18..20, z 2..18, full height.
        for z in 2..18 {
            for x in [0, 1, 18, 19] {
                for y in 0..6 {
                    set(x, y, z);
                }
            }
        }
        // Floor: y 0, the whole footprint, and ceiling: y 6..8 — the
        // box is closed so the room interior stays enclosed for the
        // flood fill.
        for x in 0..nx {
            for z in 0..nz {
                for y in std::iter::once(0usize).chain(6..8) {
                    set(x, y, z);
                }
            }
        }
        // Door gap in the south wall: carve x 8..10, y 1..4 (keep y 0).
        // (Not set above, so nothing to remove — build walls with the gap.)
        // Redo: clear the carved cells.
        let mut grid = Grid {
            origin: [0.0, 0.0, 0.0],
            dims: [nx, ny, nz],
            step: 0.5,
            solid,
        };
        for x in 8..10 {
            for y in 1..4 {
                for z in [0usize, 1] {
                    grid.solid[(x * ny + y) * nz + z] = false;
                }
            }
        }
        grid
    }

    #[test]
    fn finds_walls_and_door() {
        let grid = sample_grid();
        let p = LayoutParams {
            band_min: 0.3,
            band_max: 3.0,
            min_len: 1.0,
            opening_min: 0.6,
            min_top: 2.0,
            door_max: 2.0,
        };
        let layout = extract(&grid, &p);

        // Four walls expected (corners may split some, so >= 4).
        assert!(layout.segments.len() >= 4, "got {:?}", layout.segments);

        // The south wall runs along X at z 0..1 m with a door opening.
        let south = layout
            .segments
            .iter()
            .find(|s| s.axis == 0 && s.offset_hi <= 1.25)
            .expect("south wall not found");
        assert!((south.top - south.base) >= 2.5, "south {:?}", south);
        assert!(
            south.openings.iter().any(|o| o.start >= 3.5 && o.end <= 5.5 && o.top - o.sill >= 1.0),
            "door not found in {:?}",
            south.openings
        );

        // A wall running along Z exists (east or west).
        assert!(
            layout.segments.iter().any(|s| s.axis == 2),
            "no Z-running walls in {:?}",
            layout.segments
        );
    }

    #[test]
    fn dbg_interior() {
        let mut grid = sample_grid();
        let ny = grid.dims[1];
        let nz = grid.dims[2];
        for x in 8..10 {
            for y in 1..4 {
                for z in [0usize, 1] {
                    grid.solid[(x * ny + y) * nz + z] = true;
                }
            }
        }
        // sanity: the shell is closed?
        let solid_count: usize = grid.solid.iter().filter(|&&s| s).count();
        println!("solid total {solid_count}");
        // check the ceiling row
        for y in 0..grid.dims[1] {
            let n: usize = (0..grid.dims[0]).map(|x| (0..grid.dims[2]).filter(|&z| grid.solid[(x * ny + y) * grid.dims[2] + z]).count()).sum();
            println!("row y={y}: solid={n}");
        }
        let interior = interior_air(&grid);
        let n: usize = interior.iter().filter(|&&b| b).count();
        println!("interior air cells: {n}");
        for y in 0..grid.dims[1] {
            let n: usize = (0..grid.dims[0]).map(|x| (0..grid.dims[2]).filter(|&z| interior[(x * ny + y) * nz + z]).count()).sum();
            println!("interior row y={y}: {n}");
        }
    }

    #[test]
    fn dbg_env_dump() {
        let mut grid = sample_grid();
        let ny = grid.dims[1];
        let nz = grid.dims[2];
        // close the door like the failing test does
        for x in 8..10 {
            for y in 1..4 {
                for z in [0usize, 1] {
                    grid.solid[(x * ny + y) * nz + z] = true;
                }
            }
        }
        let interior = interior_air(&grid);
        let n_int: usize = interior.iter().filter(|&&b| b).count();
        println!("interior air: {n_int}");
        // which rows have interior air, and which solid cells are dropped
        for y in 0..grid.dims[1] {
            let mut air = 0usize;
            let mut dropped = 0usize;
            for x in 0..grid.dims[0] { for z in 0..nz {
                let i = (x * ny + y) * nz + z;
                if interior[i] { air += 1; }
                else if grid.solid[i] { dropped += 1; }
            }}
            println!("row y={y}: interior_air={air} solid_dropped={dropped}");
        }
    }

    #[test]
    fn interior_air_fills_closed_box() {
        let mut grid = sample_grid();
        // Close the door: the shell must be watertight for the flood to
        // keep the room interior enclosed.
        let ny = grid.dims[1];
        let nz = grid.dims[2];
        for x in 8..10 {
            for y in 1..4 {
                for z in [0usize, 1] {
                    grid.solid[(x * ny + y) * nz + z] = true;
                }
            }
        }
        let interior = interior_air(&grid);
        let n: usize = interior.iter().filter(|&&b| b).count();
        // Room interior ~ (20-4) x (20-4) x 6 rows = 1536 cells; be lenient.
        assert!(n > 500, "interior too small: {n}");
        // And the envelope keeps exactly the shell: no outdoor clutter exists
        // in the sample, so envelope == sample.
        let env = envelope_grid(&grid);
        let wall_cells: usize = env.solid.iter().filter(|&&s| s).count();
        let raw_cells: usize = grid.solid.iter().filter(|&&s| s).count();
        // The envelope keeps only cells touching the interior; the outer
        // face of walls (all-solid neighbourhood) legitimately drops. The
        // inner layer (x=1, next to the room) must survive.
        assert!(wall_cells <= raw_cells, "envelope not a subset");
        // Mid-room depth avoids corner cells, whose neighbourhood is all
        // solid and which legitimately drop.
        let inner_kept = (1..5).all(|y| (2..18).all(|z| env.get(1, y, z)));
        assert!(inner_kept, "envelope dropped the inner wall layer");
    }

    #[test]
    fn trailing_band_gap_does_not_panic() {
        // A wall whose columns stop below the band top: the largest gap
        // per column is trailing (no header). Must be skipped, not index
        // past the band.
        let mut grid = sample_grid();
        // Carve the top of the north wall at x cells 4..6 (y 4..5).
        for x in 4..6 {
            for y in 4..6 {
                for z in [18usize, 19] {
                    grid.solid[(x * grid.dims[1] + y) * grid.dims[2] + z] = false;
                }
            }
        }
        let p = LayoutParams::default();
        let layout = extract(&grid, &p); // must not panic
        // The carved section should not produce an opening there (no
        // header above the gap within the band).
        let north = layout
            .segments
            .iter()
            .find(|s| s.axis == 0 && s.offset_lo >= 9.0)
            .expect("north wall missing");
        assert!(
            !north.openings.iter().any(|o| o.start > 1.5 && o.end < 3.5),
            "bogus opening from trailing gap: {:?}",
            north.openings
        );
    }

    #[test]
    fn drops_low_segments() {
        let grid = sample_grid();
        let p = LayoutParams {
            min_top: 10.0, // nothing reaches 10 m
            ..LayoutParams::default()
        };
        let layout = extract(&grid, &p);
        assert!(layout.segments.is_empty());
    }
}
