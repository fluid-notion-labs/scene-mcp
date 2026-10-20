//! Terrain-following sweeps: build a mesh by extruding a closed 2D
//! polygon cross-section along a 3D path (used for fences generated from
//! boundary segments; feature #61).

use crate::mesh::MeshData;

/// Sweep a closed polygon profile along a path of world-space points.
///
/// `profile` lives in the cross-section plane: `u` is horizontal,
/// perpendicular to the path direction (right of travel), `v` is up. The
/// path direction at each sample uses central differences (endpoints use
/// their one neighbour), horizontal only — vertical variation along the
/// path comes from the sample points themselves (terrain-following).
///
/// Geometry: rings of profile points at each path sample, quads between
/// consecutive rings, fan end caps. Flat face normals. The profile is
/// assumed convex (fan-triangulated caps); skirt quads handle mildly
/// non-convex profiles fine.
///
/// UVs: u along the path length in metres, v around the profile perimeter
/// in metres, so textures tile naturally.
pub fn sweep_mesh(path: &[[f32; 3]], profile: &[[f32; 2]]) -> Result<MeshData, String> {
    if path.len() < 2 {
        return Err("sweep path needs at least 2 points".into());
    }
    if profile.len() < 3 {
        return Err("sweep profile needs at least 3 points".into());
    }
    let up = glam::Vec3::Y;
    let k = profile.len();

    // Perimeter distances around the profile for the v coordinate.
    let mut perim = vec![0.0f32; k + 1];
    for j in 0..k {
        let a = profile[j];
        let b = profile[(j + 1) % k];
        perim[j + 1] = perim[j] + (b[0] - a[0]).hypot(b[1] - a[1]);
    }

    // Path directions (horizontal) and right vectors per sample.
    let mut rights = Vec::with_capacity(path.len());
    for i in 0..path.len() {
        let prev = path[i.saturating_sub(1)];
        let next = path[(i + 1).min(path.len() - 1)];
        let fwd = glam::Vec3::new(next[0] - prev[0], 0.0, next[2] - prev[2]);
        if fwd.length() < 1e-6 {
            return Err(format!("sweep path has a zero-length segment at index {i}"));
        }
        let fwd = fwd.normalize();
        // Right of travel: forward × up.
        rights.push(fwd.cross(up).normalize());
    }

    // Cumulative path distance for the u coordinate.
    let mut dist = Vec::with_capacity(path.len());
    dist.push(0.0f32);
    for i in 1..path.len() {
        let d = (glam::Vec3::from_slice(&path[i]) - glam::Vec3::from_slice(&path[i - 1])).length();
        dist.push(dist[i - 1] + d);
    }

    // World-space ring vertices: rings[i][j] = sample i, profile point j.
    let mut rings: Vec<Vec<[f32; 3]>> = Vec::with_capacity(path.len());
    for (i, sample) in path.iter().enumerate() {
        let origin = glam::Vec3::from_slice(sample);
        let right = rights[i];
        let ring = profile
            .iter()
            .map(|[pu, pv]| {
                let w = origin + right * *pu + up * *pv;
                [w.x, w.y, w.z]
            })
            .collect();
        rings.push(ring);
    }

    // Flatten into buffers with an index map; flat face normals get filled
    // in per triangle below.
    let mut positions: Vec<f32> = Vec::with_capacity(path.len() * k * 3);
    let mut uvs: Vec<f32> = Vec::with_capacity(path.len() * k * 2);
    let mut flat_index = vec![vec![0u32; k]; path.len()];
    for (i, ring) in rings.iter().enumerate() {
        for (j, v) in ring.iter().enumerate() {
            flat_index[i][j] = (positions.len() / 3) as u32;
            positions.extend_from_slice(v);
            uvs.push(dist[i]);
            uvs.push(perim[j]);
        }
    }

    let mut indices: Vec<u32> = Vec::with_capacity((path.len() - 1) * k * 6);
    let mut normals: Vec<f32> = vec![0.0; positions.len()];

    // Flat-shaded: write the face normal into each corner, push indices.
    fn add_tri(a: u32, b: u32, c: u32, n: [f32; 3], normals: &mut Vec<f32>, indices: &mut Vec<u32>) {
        for vi in [a, b, c] {
            let o = vi as usize * 3;
            normals[o] = n[0];
            normals[o + 1] = n[1];
            normals[o + 2] = n[2];
        }
        indices.extend_from_slice(&[a, b, c]);
    }

    // Side quads between consecutive rings, one quad per profile edge.
    for i in 0..path.len() - 1 {
        for j in 0..k {
            let jn = (j + 1) % k;
            let a = flat_index[i][j];
            let b = flat_index[i][jn];
            let c = flat_index[i + 1][jn];
            let d = flat_index[i + 1][j];
            let pa = glam::Vec3::from_slice(&positions[a as usize * 3..a as usize * 3 + 3]);
            let pb = glam::Vec3::from_slice(&positions[b as usize * 3..b as usize * 3 + 3]);
            let pc = glam::Vec3::from_slice(&positions[c as usize * 3..c as usize * 3 + 3]);
            let n = (pb - pa).cross(pc - pa);
            if n.length() < 1e-9 {
                continue; // degenerate quad (e.g. zero-length profile edge)
            }
            let n = n.normalize();
            // Outward heuristic: face normal should point away from the
            // ring centroid.
            let mut centroid = glam::Vec3::ZERO;
            for idx in &flat_index[i] {
                centroid += glam::Vec3::from_slice(&positions[*idx as usize * 3..*idx as usize * 3 + 3]);
            }
            centroid /= k as f32;
            let outward = pa - centroid;
            if n.dot(outward) >= 0.0 {
                add_tri(a, b, c, n.to_array(), &mut normals, &mut indices);
                add_tri(a, c, d, n.to_array(), &mut normals, &mut indices);
            } else {
                let flip = (-n).to_array();
                add_tri(a, c, b, flip, &mut normals, &mut indices);
                add_tri(a, d, c, flip, &mut normals, &mut indices);
            }
        }
    }

    // Fan end caps: start cap faces backwards, end cap forwards.
    for (end, sign) in [(0usize, -1.0f32), (path.len() - 1, 1.0f32)] {
        // forward = up × right (inverse of right = forward × up)
        let fwd = up.cross(rights[end]).normalize();
        let cap_n: [f32; 3] = (fwd * sign).to_array();
        let ring = &flat_index[end];
        for j in 1..k - 1 {
            let (a, b, c) = (ring[0], ring[j], ring[j + 1]);
            if sign < 0.0 {
                add_tri(a, c, b, cap_n, &mut normals, &mut indices);
            } else {
                add_tri(a, b, c, cap_n, &mut normals, &mut indices);
            }
        }
    }

    Ok(MeshData {
        positions,
        normals,
        indices,
        tex_coords: uvs,
    })
}

/// Segment length in 3D.
pub fn segment_length(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    (glam::Vec3::from_slice(b) - glam::Vec3::from_slice(a)).length()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_verts(m: &MeshData) -> usize {
        m.positions.len() / 3
    }

    #[test]
    fn straight_sweep_produces_sane_geometry() {
        // 4-unit path, rectangular profile 0.1 x 1.0, endpoints only.
        let path = [[0.0, 0.0, 0.0], [0.0, 0.0, 4.0]];
        let profile = [[-0.05, 0.0], [0.05, 0.0], [0.05, 1.0], [-0.05, 1.0]];
        let m = sweep_mesh(&path, &profile).unwrap();
        assert_eq!(count_verts(&m), 8); // 2 rings x 4 profile points
        assert_eq!(m.indices.len() / 3, 2 * 4 + 2 * 2); // 8 side tris + 2x2 cap tris
        assert_eq!(m.tex_coords.len(), count_verts(&m) * 2);
        for chunk in m.positions.chunks(3) {
            assert!(chunk[0].abs() <= 0.06, "x within profile width");
            assert!((-0.01..=4.01).contains(&chunk[2]));
            assert!((-0.01..=1.01).contains(&chunk[1]));
        }
        // Normals are unit length everywhere they were written.
        for n in m.normals.chunks(3) {
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-3 || len == 0.0, "normal unit or unset");
        }
    }

    #[test]
    fn path_with_height_variation_stays_connected() {
        let path: Vec<[f32; 3]> = (0..5).map(|i| [i as f32 * 0.5, i as f32 * 0.1, 0.0]).collect();
        let profile = [[-0.05, 0.0], [0.05, 0.0], [0.05, 0.8], [-0.05, 0.8]];
        let m = sweep_mesh(&path, &profile).unwrap();
        assert_eq!(count_verts(&m), 5 * 4);
        for &idx in &m.indices {
            assert!((idx as usize) < count_verts(&m), "index in range");
        }
        assert_eq!(m.indices.len() / 3, 4 * 4 * 2 + 2 * 2);
    }

    #[test]
    fn rejects_degenerate_input() {
        assert!(sweep_mesh(&[[0.0, 0.0, 0.0]], &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]).is_err());
        assert!(sweep_mesh(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]], &[[0.0, 0.0], [1.0, 1.0]]).is_err());
        assert!(sweep_mesh(
            &[[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]
        )
        .is_err());
    }
}
