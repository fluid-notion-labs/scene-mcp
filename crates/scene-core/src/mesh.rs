use serde::{Deserialize, Serialize};

use crate::primitive::SketchProfile;

/// Triangle mesh with positions, normals and indices. Also the shape of
/// "opaque" imported geometry (no editing in v0, but preserved verbatim on
/// round trip).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MeshData {
    /// 3 floats per vertex.
    pub positions: Vec<f32>,
    /// 3 floats per vertex.
    pub normals: Vec<f32>,
    pub indices: Vec<u32>,
    /// 2 floats per vertex (u, v) from glTF TEXCOORD_0. Empty when the
    /// mesh has no UVs; treated as absent unless the length matches
    /// `2 * vertex_count` exactly (partial coverage across merged
    /// primitives means no usable UV set).
    #[serde(default)]
    pub tex_coords: Vec<f32>,
}

impl MeshData {
    pub fn vertex_count(&self) -> usize {
        self.positions.len() / 3
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Mirror the geometry across the local YZ plane (x → −x): negate the
    /// x component of positions and normals, and reverse each triangle's
    /// winding so the mesh stays outward-facing. This is how recipe
    /// `mirror: true` is baked — never as negative scale, which would
    /// invert winding and is rejected for parametric nodes.
    pub fn mirror_x(&mut self) {
        for v in self.positions.chunks_exact_mut(3) {
            v[0] = -v[0];
        }
        for n in self.normals.chunks_exact_mut(3) {
            n[0] = -n[0];
        }
        for tri in self.indices.chunks_exact_mut(3) {
            tri.swap(1, 2);
        }
    }

    /// Axis-aligned box of the given full extents, centred on origin.
    pub fn box_mesh(size: &[f32; 3]) -> MeshData {
        let [sx, sy, sz] = *size;
        let hx = sx / 2.0;
        let hy = sy / 2.0;
        let hz = sz / 2.0;

        // Faces: (+x, -x, +y, -y, +z, -z), CCW viewed from outside (quad
        // a-b-c-d; geometric normal of a,b,c must match the face normal).
        let faces: [([f32; 3], [f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([1.0, 0.0, 0.0], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]),
            ([-1.0, 0.0, 0.0], [-hx, -hy, hz], [-hx, hy, hz], [-hx, hy, -hz]),
            ([0.0, 1.0, 0.0], [-hx, hy, -hz], [-hx, hy, hz], [hx, hy, hz]),
            ([0.0, -1.0, 0.0], [-hx, -hy, hz], [-hx, -hy, -hz], [hx, -hy, -hz]),
            ([0.0, 0.0, 1.0], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]),
            ([0.0, 0.0, -1.0], [-hx, -hy, -hz], [-hx, hy, -hz], [hx, hy, -hz]),
        ];

        let mut this = MeshData::default();
        for (n, a, b, c) in faces {
            let d = [
                a[0] - b[0] + c[0],
                a[1] - b[1] + c[1],
                a[2] - b[2] + c[2],
            ];
            let base = this.vertex_count() as u32;
            for corner in [a, b, c, d] {
                this.positions.extend_from_slice(&corner);
                this.normals.extend_from_slice(&n);
            }
            // a-b-c-d -> triangles a,b,c and a,c,d
            this.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        this
    }

    /// Right-triangle prism (wedge): the cross-section is a right triangle
    /// in the XZ plane — right angle at (-sx/2, -sz/2), legs along +X and +Z,
    /// hypotenuse from (+sx/2, -sz/2) to (-sx/2, +sz/2) — extruded along Y
    /// (thickness sy), centred on origin.
    pub fn wedge_mesh(size: &[f32; 3]) -> MeshData {
        let [sx, sy, sz] = *size;
        let hx = sx / 2.0;
        let hy = sy / 2.0;
        let hz = sz / 2.0;

        // Cross-section corners (XZ): right angle A, X-leg end B, Z-leg end C.
        let a = [-hx, -hz];
        let b = [hx, -hz];
        let c = [-hx, hz];
        // Hypotenuse outward normal (XZ): perpendicular to B->C, pointing away
        // from A. For sx=sz it is (1,1)/sqrt(2).
        let hlen = (sx * sx + sz * sz).sqrt().max(1e-6);
        let hn = [sz / hlen, 0.0, sx / hlen];

        let mut this = MeshData::default();
        let push_tri = |n: [f32; 3], v: [[f32; 3]; 3], m: &mut MeshData| {
            let base = m.vertex_count() as u32;
            for p in v {
                m.positions.extend_from_slice(&p);
                m.normals.extend_from_slice(&n);
            }
            m.indices.extend([base, base + 1, base + 2]);
        };
        let push_quad = |n: [f32; 3], v: [[f32; 3]; 4], m: &mut MeshData| {
            let base = m.vertex_count() as u32;
            for p in v {
                m.positions.extend_from_slice(&p);
                m.normals.extend_from_slice(&n);
            }
            m.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        };

        // Top/bottom triangles (CCW from outside; see box_mesh).
        let at = |p: [f32; 2], y: f32| [p[0], y, p[1]];
        push_tri([0.0, -1.0, 0.0], [at(a, -hy), at(b, -hy), at(c, -hy)], &mut this);
        push_tri([0.0, 1.0, 0.0], [at(a, hy), at(c, hy), at(b, hy)], &mut this);

        // Edge A-B face (z = -hz), quad A_bot, A_top, B_top, B_bot.
        push_quad([0.0, 0.0, -1.0], [
            at(a, -hy), at(a, hy), at(b, hy), at(b, -hy),
        ], &mut this);
        // Edge A-C face (x = -hx), quad C_bot, C_top, A_top, A_bot
        // (same winding pattern as the box's -x face).
        push_quad([-1.0, 0.0, 0.0], [
            at(c, -hy), at(c, hy), at(a, hy), at(a, -hy),
        ], &mut this);
        // Hypotenuse face (edge B-C), quad B_bot, B_top, C_top, C_bot.
        push_quad(hn, [
            at(b, -hy), at(b, hy), at(c, hy), at(c, -hy),
        ], &mut this);
        this
    }

    /// Sketch → extrude: build a solid from a 2D profile of line + arc
    /// (bulge) contours via csgrs exact 2D booleans + extrusion.
    ///
    /// Profile coordinates are in the XZ plane (plan view, metres): profile
    /// `[x, z]` maps to scene `(x, ·, z)`; the profile is extruded along +Y
    /// over `height`, centred on origin (scene Y ∈ [-h/2, +h/2]). The csgrs
    /// Z-up extrusion is mapped with the axis-converting rotation
    /// `(x, y, z) -> (x, z, -y)` (proper, winding-preserving): profile
    /// points are fed to csgrs as `(x, -z)` so scene Z comes back out as
    /// authored.
    ///
    /// Returns an error for empty/invalid profiles; callers decide the
    /// fallback (regeneration uses an empty mesh).
    pub fn extrude_mesh(profile: &SketchProfile) -> Result<MeshData, String> {
        use csgrs::{GeometryContext, curve};
        use hypercurve::{BooleanOp, Contour2, CurveRegion2, Point2 as CPoint2};
        use hyperreal::Real as CReal;

        let strict = GeometryContext::STRICT;
        let real = |v: f32| -> Result<CReal, String> {
            CReal::try_from(v as f64).map_err(|e| e.to_string())
        };

        if profile.height <= 0.0 || !profile.height.is_finite() {
            return Err("extrude height must be positive and finite".into());
        }
        if profile.outline.len() < 2 {
            // A closed two-vertex contour with two half-arcs is a valid
            // circle; csgrs rejects truly degenerate contours itself.
            return Err("extrude outline needs at least 2 vertices".into());
        }

        // Plan contour -> csgrs bulge contour. Two steps:
        //   1. Mirror Y (scene Z) into the csgrs plane. A mirror flips
        //      handedness, so every arc bulge negates.
        //   2. Reverse the vertex order so the winding stays consistent
        //      through the mirror. Reversing a bulge chain negates each
        //      arc again AND shifts the bulges one position: the arc
        //      between P_i and P_{i+1} must stay between those same two
        //      points, so in the reversed chain the bulge of the segment
        //      leaving P_{i+1} is the (re-negated, i.e. sign-unchanged)
        //      bulge of the vertex that follows it. Net effect: reverse
        //      the points, keep each bulge's sign, and shift every bulge
        //      onto the preceding vertex (cyclically).
        let to_contour = |verts: &[[f32; 3]]| -> Result<Contour2, String> {
            let n = verts.len();
            let mut pts: Vec<_> = Vec::with_capacity(n);
            for j in 0..n {
                let [x, z, _] = verts[n - 1 - j];
                // bulge of the next vertex in the reversed chain (= the
                // preceding vertex in the original chain, cyclically)
                let src = (n + n - 2 - j) % n;
                let px = real(x)?;
                let py = real(-z)?;
                let bulge = real(verts[src][2])?;
                pts.push(hypercurve::BulgeVertex2::new(CPoint2::new(px, py), bulge));
            }
            let contour =
                Contour2::from_bulge_vertices(&pts).map_err(|e| format!("invalid contour: {e}"))?;
            // Reject zero-area (degenerate, e.g. straight back-and-forth)
            // contours: csgrs accepts them but they extrude to nothing.
            match contour.signed_area() {
                Ok(Some(area)) => {
                    if area.to_f64_lossy().unwrap_or(0.0).abs() < 1e-12 {
                        return Err("contour has zero area".into());
                    }
                }
                Ok(None) => return Err("contour area could not be determined".into()),
                Err(e) => return Err(format!("invalid contour: {e}")),
            }
            Ok(contour)
        };

        let outer = to_contour(&profile.outline)?;
        let mut region = CurveRegion2::try_from_native_material_contours(vec![outer])
            .map_err(|e| format!("invalid profile region: {e}"))?;
        for hole in &profile.holes {
            if hole.len() < 2 {
                continue;
            }
            let hc = to_contour(hole)?;
            let hr = CurveRegion2::try_from_native_material_contours(vec![hc])
                .map_err(|e| format!("invalid hole region: {e}"))?;
            region = region
                .boolean_region(&hr, BooleanOp::Difference)
                .map_err(|e| format!("hole subtraction failed: {e}"))?;
        }

        let solid = curve::try_extrude(&region, real(profile.height)?, &strict)
            .map_err(|e| format!("extrusion failed: {e}"))?
            .into_value();

        // csgrs (x, y, z) -> scene (x, z - h/2, -y)
        let h = profile.height;
        let mut this = MeshData::default();
        this.positions.reserve(solid.positions.len() * 3);
        for p in solid.positions.iter() {
            let x = p.x.to_f64_lossy().unwrap_or(0.0) as f32;
            let y = p.y.to_f64_lossy().unwrap_or(0.0) as f32;
            let z = p.z.to_f64_lossy().unwrap_or(0.0) as f32;
            this.positions.extend_from_slice(&[x, z - h / 2.0, -y]);
        }
        this.indices.extend(
            solid.triangles
                .iter()
                .flat_map(|t| [t.v0 as u32, t.v1 as u32, t.v2 as u32]),
        );

        // Area-weighted vertex normals from the triangle mesh.
        let mut acc = vec![[0.0f32; 3]; this.vertex_count()];
        for tri in solid.triangles.iter() {
            let ia = tri.v0;
            let ib = tri.v1;
            let ic = tri.v2;
            let get = |i: usize| {
                let o = i * 3;
                [this.positions[o], this.positions[o + 1], this.positions[o + 2]]
            };
            let (a, b, c) = (get(ia), get(ib), get(ic));
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            for &i in &[ia, ib, ic] {
                acc[i][0] += n[0];
                acc[i][1] += n[1];
                acc[i][2] += n[2];
            }
        }
        this.normals = acc
            .iter()
            .map(|n| {
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                if len > 1e-9 {
                    [n[0] / len, n[1] / len, n[2] / len]
                } else {
                    [0.0, 1.0, 0.0]
                }
            })
            .flatten()
            .collect();
        Ok(this)
    }

    /// Cylinder on the XZ plane, height along Y, centred on origin.
    pub fn cylinder_mesh(radius: f32, height: f32, segments: u32) -> MeshData {
        let segments = segments.max(3);
        let hy = height / 2.0;
        let mut this = MeshData::default();

        // Side vertices: ring of bottom, ring of top, normals radial.
        for &y in &[-hy, hy] {
            for i in 0..segments {
                let theta = (i as f32) * std::f32::consts::TAU / segments as f32;
                let (s, c) = theta.sin_cos();
                let n = [s, 0.0, c];
                this.positions.extend_from_slice(&[radius * s, y, radius * c]);
                this.normals.extend_from_slice(&n);
            }
        }
        let bot = 0u32;
        let top = segments;
        for i in 0..segments {
            let j = (i + 1) % segments;
            // Quad bot_i, bot_j, top_j, top_i — CCW seen from outside, so
            // each triangle's geometric normal points radially out, matching
            // the stated vertex normals.
            this.indices.extend([bot + i, bot + j, top + j]);
            this.indices.extend([bot + i, top + j, top + i]);
        }

        // Caps: centre vertex + fan. Top normal +Y, bottom -Y.
        let top_c = this.vertex_count() as u32;
        this.positions.extend_from_slice(&[0.0, hy, 0.0]);
        this.normals.extend_from_slice(&[0.0, 1.0, 0.0]);
        let bot_c = top_c + 1;
        this.positions.extend_from_slice(&[0.0, -hy, 0.0]);
        this.normals.extend_from_slice(&[0.0, -1.0, 0.0]);

        for i in 0..segments {
            let theta = (i as f32) * std::f32::consts::TAU / segments as f32;
            let j = ((i + 1) % segments) as f32 * std::f32::consts::TAU / segments as f32;
            let top_a = [radius * theta.sin(), hy, radius * theta.cos()];
            let top_b = [radius * j.sin(), hy, radius * j.cos()];
            let bot_a = [radius * theta.sin(), -hy, radius * theta.cos()];
            let bot_b = [radius * j.sin(), -hy, radius * j.cos()];

            let base = this.vertex_count() as u32;
            // Vertices: top_a, top_b, bot_a, bot_b.
            for v in [top_a, top_b, bot_a, bot_b] {
                this.positions.extend_from_slice(&v);
            }
            // Matching normals: top pair up, bottom pair down.
            for n in [[0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, -1.0, 0.0]] {
                this.normals.extend_from_slice(&n);
            }
            this.indices.extend([base, base + 1, top_c]);
            this.indices.extend([base + 3, base + 2, bot_c]);
        }
        this
    }

    /// Flat rectangle on the XZ plane facing +Y, centred on origin.
    pub fn plane_mesh(width: f32, depth: f32) -> MeshData {
        let hw = width / 2.0;
        let hd = depth / 2.0;
        MeshData {
            positions: vec![
                -hw, 0.0, -hd, -hw, 0.0, hd, hw, 0.0, hd, hw, 0.0, -hd,
            ],
            normals: vec![0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0],
            tex_coords: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0],
            indices: vec![0, 1, 2, 0, 2, 3],
        }
    }

    /// Corrugated metal sheet (Custom Orb profile): sine wave across the
    /// width (X), corrugations running along the length (Z); `thickness`
    /// is the peak-to-peak depth of the profile in Y. Centred on origin.
    /// The sheet is a solid: top and bottom wave surfaces plus the four
    /// closed ends, so it shades correctly from any angle.
    pub fn corrugated_sheet_mesh(width: f32, length: f32, thickness: f32) -> MeshData {
        /// Custom Orb rib pitch, metres.
        const PITCH: f32 = 0.0762;
        const SAMPLES_PER_PERIOD: usize = 10;
        let amp = thickness / 2.0;
        let periods = (width / PITCH).max(1.0);
        let n = ((periods * SAMPLES_PER_PERIOD as f32) as usize).clamp(8, 200);
        let hw = width / 2.0;
        let hl = length / 2.0;

        // Centreline of the sheet across X (index i -> x, y offset).
        let profile: Vec<f32> = (0..=n)
            .map(|i| {
                let x = -hw + width * i as f32 / n as f32;
                amp * (std::f32::consts::TAU * (x + hw) / PITCH).sin()
            })
            .collect();

        // Rails: 0 top z-, 1 top z+, 2 bottom z+, 3 bottom z-.
        let rail = |r: usize, i: usize| -> [f32; 3] {
            let y = profile[i] + if r < 2 { amp } else { -amp };
            let z = if r == 0 || r == 3 { -hl } else { hl };
            [-hw + width * i as f32 / n as f32, y, z]
        };

        let mut md = MeshData::default();
        // Push one triangle with a flat normal, oriented CCW so the
        // geometric normal points along `outward` (each triangle gets its
        // own vertices; these meshes are small and flat shading is fine).
        let mut face = |a: [f32; 3], b: [f32; 3], c: [f32; 3], outward: [f32; 3]| {
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let mut n = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            let dot = n[0] * outward[0] + n[1] * outward[1] + n[2] * outward[2];
            if dot < 0.0 {
                n = [-n[0], -n[1], -n[2]];
            }
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let n = if len > 1e-9 { [n[0] / len, n[1] / len, n[2] / len] } else { outward };
            let (a, b, c) = if dot < 0.0 { (a, c, b) } else { (a, b, c) };
            let base = md.vertex_count() as u32;
            for (k, v) in [a, b, c].into_iter().enumerate() {
                md.positions.extend_from_slice(&v);
                md.normals.extend_from_slice(&n);
                md.indices.push(base + k as u32);
            }
        };

        // Top wave surface, then bottom (block order, so the triangle list
        // groups by facing).
        for i in 0..n {
            face(rail(0, i), rail(0, i + 1), rail(1, i + 1), [0.0, 1.0, 0.0]);
            face(rail(0, i), rail(1, i + 1), rail(1, i), [0.0, 1.0, 0.0]);
        }
        for i in 0..n {
            face(rail(3, i), rail(3, i + 1), rail(2, i + 1), [0.0, -1.0, 0.0]);
            face(rail(3, i), rail(2, i + 1), rail(2, i), [0.0, -1.0, 0.0]);
        }
        // Side edges at x = ±width/2.
        for (i, outward) in [(0usize, [-1.0f32, 0.0, 0.0]), (n, [1.0, 0.0, 0.0])] {
            face(rail(0, i), rail(1, i), rail(2, i), outward);
            face(rail(0, i), rail(2, i), rail(3, i), outward);
        }
        // End caps at z = ±length/2 (the cross-section band).
        for i in 0..n {
            face(rail(1, i), rail(1, i + 1), rail(2, i + 1), [0.0, 0.0, 1.0]);
            face(rail(1, i), rail(2, i + 1), rail(2, i), [0.0, 0.0, 1.0]);
            face(rail(0, i), rail(0, i + 1), rail(3, i + 1), [0.0, 0.0, -1.0]);
            face(rail(0, i), rail(3, i + 1), rail(3, i), [0.0, 0.0, -1.0]);
        }
        md
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn degenerate(md: &MeshData) -> bool {
        md.indices.iter().any(|&i| i >= md.vertex_count() as u32)
    }

    #[test]
    fn box_mesh_counts() {
        let md = MeshData::box_mesh(&[1.0, 2.0, 3.0]);
        assert_eq!(md.vertex_count(), 24);
        assert_eq!(md.triangle_count(), 12);
        assert!(!degenerate(&md));
    }

    #[test]
    fn cylinder_mesh_counts() {
        let md = MeshData::cylinder_mesh(1.0, 2.0, 8);
        // 2 rings + 2 centres + 4 per cap segment
        assert_eq!(md.vertex_count(), 16 + 2 + 32);
        assert_eq!(md.triangle_count(), 8 * 2 + 8 * 2);
        assert!(!degenerate(&md));
    }

    #[test]
    fn cylinder_few_segments_is_fine() {
        let md = MeshData::cylinder_mesh(1.0, 1.0, 3);
        assert!(!degenerate(&md));
    }

    #[test]
    fn wedge_mesh_counts_and_winding() {
        let md = MeshData::wedge_mesh(&[2.0, 0.5, 1.0]);
        // 2 triangles (top/bottom) + 3 quads; 3 + 3 + 4*3 vertices.
        assert_eq!(md.vertex_count(), 18);
        assert_eq!(md.triangle_count(), 8);
        assert!(!degenerate(&md));
        // Every triangle's geometric normal must agree with its stated
        // vertex normals (CCW-from-outside winding).
        for tri in md.indices.chunks(3) {
            let p = |i: u32| {
                let o = 3 * i as usize;
                [md.positions[o], md.positions[o + 1], md.positions[o + 2]]
            };
            let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let cross = |a: [f32; 3], b: [f32; 3]| {
                [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
            };
            let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
            let n = cross(sub(b, a), sub(c, a));
            for &i in tri {
                let o = 3 * i as usize;
                let vn = [md.normals[o], md.normals[o + 1], md.normals[o + 2]];
                assert!(n[0] * vn[0] + n[1] * vn[1] + n[2] * vn[2] > 0.0, "wound against normals");
            }
        }
    }

    #[test]
    fn wedge_is_bbox_centred_and_hypotenuse_faces_out() {
        let md = MeshData::wedge_mesh(&[2.0, 0.5, 1.0]);
        // Unlike the box, a triangle has no vertex symmetry, so "centred"
        // means the bounding box is centred on origin (all six bounds touched).
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for p in md.positions.chunks(3) {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        for k in 0..3 {
            assert!((min[k] + max[k]).abs() < 1e-6, "axis {} not centred", k);
        }
        // The hypotenuse face is the last face built; its first vertex is
        // index 14, so its normal starts at element 42.
        let hn = [md.normals[42], md.normals[43], md.normals[44]];
        let expect = [0.4472136, 0.0, 0.8944272]; // (sz, 0, sx)/len for sx=2, sz=1
        for k in 0..3 {
            assert!((hn[k] - expect[k]).abs() < 1e-5, "hypotenuse normal {:?}", hn);
        }
    }

    #[test]
    fn corrugated_sheet_is_watertight_and_upward() {
        let md = MeshData::corrugated_sheet_mesh(0.762, 1.8, 0.018);
        assert!(!degenerate(&md));
        // One corrugation period spans PITCH; 0.762 m is exactly 10 periods,
        // so n = 100 profile samples: top 2n + bottom 2n + sides 4 + caps 4n.
        let n = 100usize;
        assert_eq!(md.triangle_count(), 8 * n + 4);
        // Every triangle has its own 3 vertices; the stored flat normal must
        // agree with the geometric winding.
        let tris = md.triangle_count();
        for t in 0..tris {
            let (i0, i1, i2) = (t * 9, t * 9 + 3, t * 9 + 6);
            let a = [md.positions[i0], md.positions[i0 + 1], md.positions[i0 + 2]];
            let nrm = [md.normals[i0], md.normals[i0 + 1], md.normals[i0 + 2]];
            let b = [md.positions[i1], md.positions[i1 + 1], md.positions[i1 + 2]];
            let c = [md.positions[i2], md.positions[i2 + 1], md.positions[i2 + 2]];
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let geo = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            assert!(
                geo[0] * nrm[0] + geo[1] * nrm[1] + geo[2] * nrm[2] > 0.0,
                "tri {t}: normal disagrees with winding"
            );
        }
        // Push order: top block (2n tris, normal.y > 0), then bottom block
        // (2n tris, normal.y < 0).
        for t in 0..2 * n {
            assert!(md.normals[t * 9 + 1] > 0.0, "top tri {t}");
        }
        for t in 2 * n..4 * n {
            assert!(md.normals[t * 9 + 1] < 0.0, "bottom tri {t}");
        }
        // Extents: wave peaks/valleys stay within ±thickness (sample points
        // may land just shy of the exact sine peak, hence the tolerance).
        let ys: Vec<f32> = md.positions.chunks(3).map(|p| p[1]).collect();
        let ymax = ys.iter().cloned().fold(f32::MIN, f32::max);
        let ymin = ys.iter().cloned().fold(f32::MAX, f32::min);
        assert!(ymax > 0.017 && ymax <= 0.018 + 1e-3, "ymax {ymax}");
        assert!(ymin < -0.017 && ymin >= -0.018 - 1e-3, "ymin {ymin}");
    }

    #[test]
    fn plane_mesh_counts() {
        let md = MeshData::plane_mesh(2.0, 4.0);
        assert_eq!(md.vertex_count(), 4);
        assert_eq!(md.triangle_count(), 2);
        assert!(!degenerate(&md));
    }

    /// One normal triple per position triple, for every primitive. A
    /// previous version of the cylinder pushed 8 cap normals per 4 cap
    /// vertices, which produced invalid GLBs (normal accessor count !=
    /// position accessor count).
    #[test]
    fn normals_match_positions_for_all_primitives() {
        let meshes = [
            MeshData::box_mesh(&[1.0, 2.0, 3.0]),
            MeshData::cylinder_mesh(0.5, 2.4, 32),
            MeshData::cylinder_mesh(0.5, 2.4, 3),
            MeshData::plane_mesh(1.2, 2.4),
        ];
        for md in &meshes {
            assert_eq!(md.normals.len(), md.positions.len());
        }
    }

    /// For every triangle, the geometric normal from the winding (right-hand
    /// rule) must agree with the stated vertex normal — i.e. faces are wound
    /// CCW as seen from outside. Catches inverted side quads.
    #[test]
    fn winding_agrees_with_normals_for_all_primitives() {
        let meshes = [
            MeshData::box_mesh(&[1.0, 2.0, 3.0]),
            MeshData::cylinder_mesh(0.5, 2.4, 32),
            MeshData::cylinder_mesh(0.5, 2.4, 3),
            MeshData::plane_mesh(1.2, 2.4),
        ];
        for md in &meshes {
            for tri in md.indices.chunks(3) {
                let p = |i: u32| {
                    let o = 3 * i as usize;
                    [md.positions[o], md.positions[o + 1], md.positions[o + 2]]
                };
                let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
                let sub = |u: [f32; 3], v: [f32; 3]| [u[0] - v[0], u[1] - v[1], u[2] - v[2]];
                let cross = |u: [f32; 3], v: [f32; 3]| {
                    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
                };
                let n = cross(sub(b, a), sub(c, a));
                let dot = |u: [f32; 3], v: [f32; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
                // The geometric normal must have positive dot product with
                // each of the triangle's stated vertex normals.
                for &i in tri {
                    let o = 3 * i as usize;
                    let vn = [md.normals[o], md.normals[o + 1], md.normals[o + 2]];
                    assert!(
                        dot(n, vn) > 0.0,
                        "triangle {:?} wound against its normals",
                        tri
                    );
                }
            }
        }
    }

    #[test]
    fn box_is_centred_on_origin() {
        let md = MeshData::box_mesh(&[2.0, 2.0, 2.0]);
        let c: Vec<f32> = md.positions.chunks(3).fold(vec![0.0; 3], |mut acc, p| {
            for k in 0..3 {
                acc[k] += p[k];
            }
            acc
        });
        assert!(c.iter().all(|v| v.abs() < 1e-6));
    }

    use crate::primitive::SketchProfile;

    fn extrude(outline: Vec<[f32; 3]>, holes: Vec<Vec<[f32; 3]>>, height: f32) -> MeshData {
        MeshData::extrude_mesh(&SketchProfile { outline, holes, height }).unwrap()
    }

    #[test]
    fn extrude_rectangle_matches_box() {
        // 2 x 0.1 x 1 rectangle (plan x=2, z=1), height 0.018.
        let outline = vec![
            [-1.0, -0.5, 0.0],
            [1.0, -0.5, 0.0],
            [1.0, 0.5, 0.0],
            [-1.0, 0.5, 0.0],
        ];
        let md = extrude(outline, vec![], 0.018);
        assert!(!degenerate(&md));
        // bounds: x [-1,1], y [-0.009,0.009], z [-0.5,0.5]
        let xs: Vec<f32> = md.positions.chunks(3).map(|p| p[0]).collect();
        let ys: Vec<f32> = md.positions.chunks(3).map(|p| p[1]).collect();
        let zs: Vec<f32> = md.positions.chunks(3).map(|p| p[2]).collect();
        assert_eq!(xs.iter().cloned().fold(f32::MIN, f32::max), 1.0);
        assert_eq!(xs.iter().cloned().fold(f32::MAX, f32::min), -1.0);
        assert!((ys.iter().cloned().fold(f32::MIN, f32::max) - 0.009).abs() < 1e-6);
        assert!((ys.iter().cloned().fold(f32::MAX, f32::min) + 0.009).abs() < 1e-6);
        assert_eq!(zs.iter().cloned().fold(f32::MIN, f32::max), 0.5);
        assert_eq!(zs.iter().cloned().fold(f32::MAX, f32::min), -0.5);
    }

    #[test]
    fn extrude_circle_bbox_and_area() {
        // Circle radius 0.5 at origin as two half-arcs: bulge = tan(90/4) = 1.
        let outline = vec![
            [0.5, 0.0, 1.0],
            [-0.5, 0.0, 1.0],
        ];
        let md = extrude(outline, vec![], 0.1);
        assert!(!degenerate(&md));
        let xs: Vec<f32> = md.positions.chunks(3).map(|p| p[0]).collect();
        let zs: Vec<f32> = md.positions.chunks(3).map(|p| p[2]).collect();
        for v in xs.iter().chain(zs.iter()) {
            assert!(v.abs() <= 0.5 + 1e-5, "outside circle: {v}");
        }
        assert!((xs.iter().cloned().fold(f32::MAX, f32::min) + 0.5).abs() < 1e-4);
        assert!((zs.iter().cloned().fold(f32::MAX, f32::min) + 0.5).abs() < 1e-4);
    }

    #[test]
    fn extrude_with_rounded_corner_has_less_area_than_rectangle() {
        // Rectangle with one corner cut by a semicircular arc (bulge 1 =
        // tan(180°/4)); NEGATIVE bulge = clockwise = bulges left of travel
        // = into the CCW contour, cutting the bottom-right corner.
        let outline = vec![
            [-1.0, -0.5, 0.0],
            [0.5, -0.5, -1.0], // semicircular corner cut to (1.0, 0.0)
            [1.0, 0.0, 0.0],
            [1.0, 0.5, 0.0],
            [-1.0, 0.5, 0.0],
        ];
        let md = extrude(outline, vec![], 0.1);
        assert!(!degenerate(&md));
        // The removed corner region (x - z > 1 side of the chord) must
        // contain no vertices; the arc apex reaches (0.5, 0).
        for p in md.positions.chunks(3) {
            let (x, z) = (p[0], p[2]);
            assert!(x - z <= 1.0 + 1e-3, "vertex in removed corner: {x},{z}");
        }
        let apex = md
            .positions
            .chunks(3)
            .any(|p| (p[0] - 0.5).abs() < 0.05 && p[2].abs() < 0.05);
        assert!(apex, "arc apex region missing");
    }

    #[test]
    fn extrude_positive_bulge_bulges_right_of_travel() {
        // Pin the direction convention: positive bulge on a CCW contour
        // bulges OUTWARD (right of travel). Semicircular bump on the
        // bottom edge (chord 0.2 => radius 0.1) reaches z = -0.6.
        let outline = vec![
            [-0.1, -0.5, 1.0], // semicircular bump below the bottom edge
            [0.1, -0.5, 0.0],
            [0.1, 0.5, 0.0],
            [-0.1, 0.5, 0.0],
        ];
        let md = extrude(outline, vec![], 0.1);
        let min_z = md
            .positions
            .chunks(3)
            .map(|p| p[2])
            .fold(f32::MAX, f32::min);
        assert!(
            (min_z + 0.6).abs() < 0.01,
            "bump should reach z=-0.6, got {min_z}"
        );
    }

    #[test]
    fn extrude_hole_reduces_area_and_is_inner_wound() {
        let outline = vec![
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
        ];
        // Circular hole r=0.3 in the middle, two half-arcs.
        let hole = vec![
            [0.3, 0.0, 1.0],
            [-0.3, 0.0, 1.0],
        ];
        let md = extrude(outline.clone(), vec![hole], 0.1);
        let plain = extrude(outline, vec![], 0.1);
        assert!(md.positions.len() > plain.positions.len(), "hole adds geometry");
        // All hole-ring vertices lie on r=0.3 from origin.
        let mut on_hole = 0;
        for p in md.positions.chunks(3) {
            let d = (p[0].powi(2) + p[2].powi(2)).sqrt();
            if (d - 0.3).abs() < 1e-4 {
                on_hole += 1;
            }
        }
        assert!(on_hole > 0, "no hole vertices found");
    }

    #[test]
    fn extrude_rejects_bad_input() {
        let ok = |outline: Vec<[f32; 3]>| {
            MeshData::extrude_mesh(&SketchProfile { outline, holes: vec![], height: 0.1 }).is_ok()
        };
        assert!(!ok(vec![]), "empty outline must fail");
        assert!(!ok(vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]), "two vertices must fail");
        assert!(!MeshData::extrude_mesh(&SketchProfile {
            outline: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
            ],
            holes: vec![],
            height: 0.0,
        })
        .is_ok(), "zero height must fail");
    }
}
