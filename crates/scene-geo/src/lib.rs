//! scene-geo — satellite/aerial data import for scene-mcp.
//!
//! Two no-key sources, validated in `tmp/geo-probe/` (see feature #47 in
//! the queue):
//!
//! - **Elevation**: AWS Terrain Tiles ("terrarium" encoding, Mapzen
//!   project) — PNG per web-mercator tile, elevation in metres decoded as
//!   `R*256 + G + B/256 - 32768`.
//! - **Imagery**: Esri World Imagery — JPEG per web-mercator tile (note
//!   the `{z}/{y}/{x}` URL order, opposite of terrarium's `{z}/{x}/{y}`).
//!
//! `fetch_terrain` combines both into a heightmap-grid `MeshData` with
//! UVs matching the imagery tile, plus the encoded imagery as a
//! `TextureData` so the mesh renders textured through the normal
//! scene-gltf round trip. The requested lat/lon becomes the mesh origin
//! and is set to y=0 (real elevation is reported, terrain hangs below).

use scene_core::{MeshData, TextureData};

/// Web-mercator sphere circumference (WGS84 equator), metres.
const EARTH_CIRCUMFERENCE_M: f64 = 40_075_016.686;
/// Terrarium DEM native resolution (256x256 pixels per tile).
const DEM_RES: u32 = 256;

#[derive(Debug, thiserror::Error)]
pub enum GeoError {
    #[error("lat {lat} out of web-mercator range (±85.05°)")]
    LatOutOfRange { lat: f64 },
    #[error("zoom {0} out of range 0..=15")]
    ZoomOutOfRange(u32),
    #[error("samples {0} out of range 32..=256 (DEM native resolution)")]
    SamplesOutOfRange(u32),
    #[error("tile fetch failed: {0}")]
    Fetch(#[from] ureq::Error),
    #[error("tile download/decode failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("dem decode failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("unexpected terrarium tile size {w}x{h}")]
    UnexpectedTileSize { w: u32, h: u32 },
}

/// A terrain patch ready to attach to a scene node.
#[derive(Debug)]
pub struct TerrainPatch {
    /// Heightmap grid mesh, metres, Y-up. Origin (0,0,0) is the requested
    /// lat/lon at ground level (y=0 there; terrain hangs below it).
    pub mesh: MeshData,
    /// Encoded Esri World Imagery JPEG covering exactly the same tile.
    pub texture: TextureData,
    /// Attribution to keep with the node (also stored in part notes).
    pub attribution: String,
    /// Real elevation at the requested lat/lon, metres above sea level.
    pub elevation_at_point: f64,
    /// Web-mercator tile the patch was built from.
    pub zoom: u32,
    pub tile_x: u32,
    pub tile_y: u32,
}

/// Fractional web-mercator tile coordinates for a location.
/// Integer parts = tile indices; fractional parts = position within tile
/// (0..1, x: west→east, y: north→south).
pub fn deg2tile_f(lat: f64, lon: f64, zoom: u32) -> (f64, f64) {
    let n = f64::from(1u32 << zoom);
    let x = (lon + 180.0) / 360.0 * n;
    let lat_rad = lat.to_radians();
    let y = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (x, y)
}

/// Width/height of one web-mercator tile at the given latitude, metres.
pub fn tile_size_meters(lat: f64, zoom: u32) -> f64 {
    EARTH_CIRCUMFERENCE_M * lat.to_radians().cos() / f64::from(1u32 << zoom)
}

/// Fetch a terrain patch: terrarium DEM + matching Esri imagery for the
/// tile containing (lat, lon). Blocking network I/O — call from
/// `spawn_blocking`.
pub fn fetch_terrain(lat: f64, lon: f64, zoom: u32, samples: u32) -> Result<TerrainPatch, GeoError> {
    if !(-85.051_1..=85.051_1).contains(&lat) {
        return Err(GeoError::LatOutOfRange { lat });
    }
    if zoom > 15 {
        return Err(GeoError::ZoomOutOfRange(zoom));
    }
    if !(32..=DEM_RES).contains(&samples) {
        return Err(GeoError::SamplesOutOfRange(samples));
    }

    let (tfx, tfy) = deg2tile_f(lat, lon, zoom);
    let tx = tfx.floor() as u32;
    let ty = tfy.floor() as u32;
    let fx = tfx - tx as f64;
    let fy = tfy - ty as f64;

    // Terrarium: {z}/{x}/{y}.png; Esri: {z}/{y}/{x} (order swapped).
    let dem_bytes = http_get(&format!(
        "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{zoom}/{tx}/{ty}.png"
    ))?;
    let image_bytes = http_get(&format!(
        "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{zoom}/{ty}/{tx}"
    ))?;

    let dem = decode_dem(&dem_bytes)?;
    let size_m = tile_size_meters(lat, zoom);
    let mesh = build_heightmap_mesh(&dem, fx, fy, size_m, samples);

    let elevation_at_point = sample_bilinear(&dem, fx, fy);
    Ok(TerrainPatch {
        texture: TextureData { mime: "image/jpeg".into(), bytes: image_bytes },
        attribution: "Terrain: Mapzen/AWS Terrain Tiles | Imagery: Esri World Imagery".into(),
        elevation_at_point,
        zoom,
        tile_x: tx,
        tile_y: ty,
        mesh,
    })
}

fn http_get(url: &str) -> Result<Vec<u8>, GeoError> {
    let agent: ureq::Agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(30))
        .build();
    let response = agent.get(url).call()?;
    let mut buf = Vec::new();
    response.into_reader().read_to_end(&mut buf)?;
    Ok(buf)
}

/// Decode a terrarium PNG into a row-major 256x256 elevation grid (metres).
fn decode_dem(bytes: &[u8]) -> Result<Vec<f32>, GeoError> {
    let img = image::load_from_memory(bytes)?.to_rgb8();
    let (w, h) = (img.width(), img.height());
    if w != DEM_RES || h != DEM_RES {
        return Err(GeoError::UnexpectedTileSize { w, h });
    }
    let raw = img.into_raw();
    Ok((0..raw.len())
        .step_by(3)
        .map(|i| (f32::from(raw[i]) * 256.0 + f32::from(raw[i + 1]) + f32::from(raw[i + 2]) / 256.0) - 32768.0)
        .collect())
}

/// Bilinear sample of the DEM grid. Pixel centers are treated as uniformly
/// spaced across the tile with edge pixels clamped to the edges (avoids
/// half-pixel edge offset; interior is smooth).
fn sample_bilinear(dem: &[f32], fx: f64, fy: f64) -> f64 {
    let s = |t: f64| -> (usize, usize, f64) {
        let p = (t * f64::from(DEM_RES - 1)).clamp(0.0, f64::from(DEM_RES - 1));
        let x0 = p.floor() as usize;
        let x1 = (x0 + 1).min(DEM_RES as usize - 1);
        (x0, x1, p - x0 as f64)
    };
    let (x0, x1, wx) = s(fx);
    let (y0, y1, wy) = s(fy);
    let at = |x: usize, y: usize| f64::from(dem[y * DEM_RES as usize + x]);
    let top = at(x0, y0) * (1.0 - wx) + at(x1, y0) * wx;
    let bottom = at(x0, y1) * (1.0 - wx) + at(x1, y1) * wx;
    top * (1.0 - wy) + bottom * wy
}

/// Build the heightmap grid mesh. `fx`/`fy` = requested point's fractional
/// position within the tile, so the mesh origin sits exactly on it; the
/// point's elevation is subtracted so ground level there is y=0.
/// Row 0 = north (+Z), column n-1 = east (+X); winding is CCW from above.
fn build_heightmap_mesh(dem: &[f32], fx: f64, fy: f64, size_m: f64, samples: u32) -> MeshData {
    let n = samples as usize;
    let elev_point = sample_bilinear(dem, fx, fy) as f32;

    let mut mesh = MeshData::default();
    mesh.positions.reserve_exact(n * n * 3);
    mesh.normals.reserve_exact(n * n * 3);
    mesh.tex_coords.reserve_exact(n * n * 2);
    mesh.indices.reserve_exact((n - 1) * (n - 1) * 6);

    for i in 0..n {
        let v = i as f64 / (n - 1) as f64;
        for j in 0..n {
            let u = j as f64 / (n - 1) as f64;
            let elev = sample_bilinear(dem, u, v) as f32;
            mesh.positions
                .extend_from_slice(&[((u - fx) * size_m) as f32, elev - elev_point, ((fy - v) * size_m) as f32]);
            mesh.tex_coords.extend_from_slice(&[u as f32, v as f32]);
        }
    }

    // Grid indices. Quad corners: a=(i,j), b=(i,j+1), c=(i+1,j+1), d=(i+1,j).
    // (a,b,c) and (a,c,d) are CCW seen from above (+Y front face) given
    // east=+X, north=+Z.
    for i in 0..n - 1 {
        for j in 0..n - 1 {
            let a = (i * n + j) as u32;
            let b = a + 1;
            let c = a + n as u32 + 1;
            let d = a + n as u32;
            mesh.indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }

    // Area-weighted face normals accumulated per vertex, then normalized.
    let pos = |idx: u32| -> [f32; 3] {
        let o = idx as usize * 3;
        mesh.positions[o..o + 3].try_into().unwrap()
    };
    let mut acc = vec![0.0f32; n * n * 3];
    for tri in mesh.indices.chunks_exact(3) {
        let (p0, p1, p2) = (pos(tri[0]), pos(tri[1]), pos(tri[2]));
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let cross = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        for &v in tri {
            let o = v as usize * 3;
            for k in 0..3 {
                acc[o + k] += cross[k];
            }
        }
    }
    mesh.normals = acc
        .chunks_exact(3)
        .map(|c| {
            let len = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
            if len > 1e-9 {
                [c[0] / len, c[1] / len, c[2] / len]
            } else {
                [0.0, 1.0, 0.0]
            }
        })
        .flatten()
        .collect();

    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flat DEM at 100 m, so geometry math is easy to check.
    fn flat_dem() -> Vec<f32> {
        vec![100.0; (DEM_RES * DEM_RES) as usize]
    }

    #[test]
    fn deg2tile_matches_probe() {
        // Values from the validated probe run (Grand Canyon, z12).
        let (x, y) = deg2tile_f(36.1069, -112.0939, 12);
        assert_eq!(x.floor() as u32, 772);
        assert_eq!(y.floor() as u32, 1606);
        let (x, y) = deg2tile_f(45.9763, 7.6586, 11); // Matterhorn
        assert_eq!(x.floor() as u32, 1067);
        assert_eq!(y.floor() as u32, 728);
    }

    #[test]
    fn tile_size_at_equator_z12() {
        let size = tile_size_meters(0.0, 12);
        assert!((size - 40_075_016.686 / 4096.0).abs() < 0.01);
    }

    #[test]
    fn flat_heightmap_is_upward_facing_and_zeroed_at_point() {
        let dem = flat_dem();
        let (fx, fy) = (0.5, 0.5);
        let mesh = build_heightmap_mesh(&dem, fx, fy, 1000.0, 64);

        assert_eq!(mesh.vertex_count(), 64 * 64);
        assert_eq!(mesh.tex_coords.len(), 64 * 64 * 2);
        assert_eq!(mesh.indices.len(), 63 * 63 * 6);
        // All heights at 100 - 100 = 0.
        assert!(mesh.positions.chunks_exact(3).all(|p| p[1] == 0.0));
        // All normals straight up.
        assert!(mesh.normals.chunks_exact(3).all(|n| (n[1] - 1.0).abs() < 1e-5));
        // UVs span 0..1 in both axes.
        let us: Vec<f32> = mesh.tex_coords.chunks_exact(2).map(|c| c[0]).collect();
        let vs: Vec<f32> = mesh.tex_coords.chunks_exact(2).map(|c| c[1]).collect();
        assert_eq!(us.first().copied(), Some(0.0));
        assert_eq!(us.last().copied(), Some(1.0));
        assert_eq!(vs.first().copied(), Some(0.0));
        assert_eq!(vs.last().copied(), Some(1.0));
    }

    #[test]
    fn slope_faces_east_for_west_high_terrain() {
        // DEM rising towards the east (larger column index = larger x = east).
        let mut dem = flat_dem();
        for y in 0..DEM_RES as usize {
            for x in 0..DEM_RES as usize {
                dem[y * DEM_RES as usize + x] = 100.0 + x as f32;
            }
        }
        let mesh = build_heightmap_mesh(&dem, 0.5, 0.5, 1000.0, 64);
        // Center vertex normal should tilt towards -X (downhill points west,
        // so the surface normal leans away from the rising east: -X).
        let center = (32 * 64 + 32) * 3;
        let n = &mesh.normals[center..center + 3];
        assert!(n[0] < -0.1, "normal should lean west (-x), got {n:?}");
        assert!(n[1] > 0.5, "normal should stay mostly up, got {n:?}");
    }

    #[test]
    fn sample_bilinear_edges_and_center() {
        let mut dem = flat_dem();
        dem[0] = 0.0; // northwest corner
        *dem.last_mut().unwrap() = 300.0; // southeast corner
        assert_eq!(sample_bilinear(&dem, 0.0, 0.0), 0.0);
        assert_eq!(sample_bilinear(&dem, 1.0, 1.0), 300.0);
        assert_eq!(sample_bilinear(&dem, 0.5, 0.5), 100.0); // flat elsewhere
    }

    #[test]
    fn fetch_rejects_bad_params() {
        let e = fetch_terrain(89.9, 0.0, 12, 64).unwrap_err();
        assert!(matches!(e, GeoError::LatOutOfRange { .. }));
        let e = fetch_terrain(0.0, 0.0, 16, 64).unwrap_err();
        assert!(matches!(e, GeoError::ZoomOutOfRange(16)));
        // Out-of-range samples are clamped, not rejected (32 floor).
        let e = fetch_terrain(0.0, 0.0, 15, 8).unwrap_err();
        assert!(matches!(e, GeoError::SamplesOutOfRange(8)));
    }
}
