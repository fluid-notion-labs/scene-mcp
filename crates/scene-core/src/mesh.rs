use serde::{Deserialize, Serialize};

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
}

impl MeshData {
    pub fn vertex_count(&self) -> usize {
        self.positions.len() / 3
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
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
            indices: vec![0, 1, 2, 0, 2, 3],
        }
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
}
