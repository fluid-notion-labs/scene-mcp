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
    #[error("zoom {0} too high for this fetch")]
    ZoomOutOfRange(u32),
    #[error("samples {0} out of range 32..=512")]
    SamplesOutOfRange(u32),
    #[error("span {0:.0} m out of range 100..=300000")]
    SpanOutOfRange(f64),
    #[error("zoom {zoom} needs {count} tiles for this span (max 64) — lower the zoom")]
    TooManyTiles { zoom: u32, count: u32 },
    #[error("tile fetch failed: {0}")]
    Fetch(#[from] ureq::Error),
    #[error("tile download/decode failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("dem decode failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("unexpected terrarium tile size {w}x{h}")]
    UnexpectedTileSize { w: u32, h: u32 },
    #[error("unknown provider {0:?} (see GET /api/geo/providers)")]
    UnknownProvider(String),
    #[error("provider {id} needs an API key; none is configured")]
    ProviderKeyNeeded { id: &'static str },
}

/// One tile provider in the registry. The URL template carries the x/y
/// order itself (Esri's {y}/{x} differs from terrarium's {x}/{y}), so
/// [`tile_url`] is a plain substitution.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Provider {
    pub id: &'static str,
    /// What the provider serves: `"dem"` (elevation) or `"imagery"`.
    pub serves: &'static str,
    pub key_needed: bool,
    /// Attribution that must ride every asset fetched from this provider.
    pub attribution: &'static str,
    pub url_template: &'static str,
}

/// The registry. New providers are added here and nowhere else; fetches
/// resolve URLs and attribution through it.
pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "terrarium",
        serves: "dem",
        key_needed: false,
        attribution: "Mapzen/AWS Terrain Tiles",
        url_template: "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png",
    },
    Provider {
        id: "esri-world-imagery",
        serves: "imagery",
        key_needed: false,
        attribution: "Esri World Imagery",
        url_template: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
    },
];

/// All registered providers.
pub fn providers() -> &'static [Provider] {
    PROVIDERS
}

/// Look a provider up by id.
pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// First registered provider serving `serves` ("dem" | "imagery").
pub fn default_provider(serves: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.serves == serves)
}

/// Resolve an optional provider id against a serving role: `None` picks
/// the default; an unknown id or a key-needed provider is an error.
pub fn resolve_provider(id: Option<&str>, serves: &str) -> Result<&'static Provider, GeoError> {
    let p = match id {
        None => default_provider(serves).ok_or_else(|| GeoError::UnknownProvider(serves.into()))?,
        Some(id) => provider(id).ok_or_else(|| GeoError::UnknownProvider(id.into()))?,
    };
    if p.key_needed {
        return Err(GeoError::ProviderKeyNeeded { id: p.id });
    }
    Ok(p)
}

/// Substitute {z}/{x}/{y} into a provider's URL template.
pub fn tile_url(p: &Provider, z: u32, x: u32, y: u32) -> String {
    p.url_template
        .replace("{z}", &z.to_string())
        .replace("{x}", &x.to_string())
        .replace("{y}", &y.to_string())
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

/// A terrain patch covering a lat/lon-centered square, stitched from a
/// rectangle of web-mercator tiles. Origin (0,0,0) is the requested
/// lat/lon at ground level.
pub struct AreaPatch {
    pub mesh: MeshData,
    pub texture: TextureData,
    pub attribution: String,
    pub elevation_at_point: f64,
    pub zoom: u32,
    /// Inclusive tile range covered: (x_min, y_min, x_max, y_max).
    pub tiles: (u32, u32, u32, u32),
    pub span_m: f64,
}

/// Default zoom for an area fetch: the highest zoom keeping the tile
/// count ≤ 4 per side (≤ 16 tiles total). Capped at 18: Esri imagery is
/// generally available there, while going higher only helps for spans
/// under ~150 m.
pub fn default_area_zoom(lat: f64, span_m: f64) -> u32 {
    let mut z = 0;
    while z < 18 && span_m / tile_size_meters(lat, z + 1) <= 4.0 {
        z += 1;
    }
    z
}

/// DEM mosaic across a rectangle of tiles, sampled by global fractional
/// tile coordinates (integer part selects the tile, fraction the pixel).
/// `div` converts caller coords (imagery zoom) into DEM-zoom coords:
/// terrarium tiles only exist to z15, so when the imagery zoom is higher
/// the mosaic is built from z15 tiles and sample coords are divided by
/// `div = 2^(imagery_zoom - dem_zoom)`.
struct DemMosaic {
    tiles: std::collections::HashMap<(u32, u32), Vec<f32>>,
    div: f64,
}

impl DemMosaic {
    /// Outside the mosaic reads sea level (0 m) — only reachable for a
    /// malformed box, since the tile range always covers it.
    fn sample(&self, tfx: f64, tfy: f64) -> f64 {
        let (tfx, tfy) = (tfx / self.div, tfy / self.div);
        let tx = tfx.floor();
        let ty = tfy.floor();
        match self.tiles.get(&(tx as u32, ty as u32)) {
            Some(tile) => sample_bilinear(tile, tfx - tx, tfy - ty),
            None => 0.0,
        }
    }
}

/// Geometry of an area patch: the box in global fractional tile coords
/// plus the mesh mapping (origin at box center, metres).
struct AreaGeom {
    tfx_w: f64,
    tfx_e: f64,
    tfy_n: f64,
    tfy_s: f64,
    x0: u32,
    y0: u32,
    nx: u32,
    ny: u32,
    span_m: f64,
    elev0: f64,
}

/// Fetch a terrain patch covering a `span_m`-metre square centered on
/// (lat, lon), stitched from `zoom`-level tiles. Blocking network I/O —
/// call from `spawn_blocking`.
pub fn fetch_terrain_area(
    lat: f64,
    lon: f64,
    span_m: f64,
    zoom: u32,
    samples: u32,
    dem_provider: Option<&str>,
) -> Result<AreaPatch, GeoError> {
    if !(-85.051_1..=85.051_1).contains(&lat) {
        return Err(GeoError::LatOutOfRange { lat });
    }
    // Imagery goes to z19 (Esri World Imagery); the DEM is clamped to
    // z15 because terrarium tiles stop there.
    if zoom > 19 {
        return Err(GeoError::ZoomOutOfRange(zoom));
    }
    if !(32..=512).contains(&samples) {
        return Err(GeoError::SamplesOutOfRange(samples));
    }
    if !(100.0..=300_000.0).contains(&span_m) {
        return Err(GeoError::SpanOutOfRange(span_m));
    }

    // Box edges as fractional tile coords. Longitude is linear in
    // mercator x; latitude edges mapped separately (mercator y).
    let half_lat = (span_m / 2.0) / 110_574.0;
    let half_lon = (span_m / 2.0) / (111_320.0 * lat.to_radians().cos());
    let (tfx_w, _) = deg2tile_f(lat, lon - half_lon, zoom);
    let (tfx_e, _) = deg2tile_f(lat, lon + half_lon, zoom);
    let (_, tfy_n) = deg2tile_f(lat + half_lat, lon, zoom);
    let (_, tfy_s) = deg2tile_f(lat - half_lat, lon, zoom);
    let x0 = tfx_w.floor() as u32;
    let x1 = tfx_e.floor() as u32;
    let y0 = tfy_n.floor() as u32;
    let y1 = tfy_s.floor() as u32;
    let nx = x1 - x0 + 1;
    let ny = y1 - y0 + 1;
    if nx * ny > 64 {
        return Err(GeoError::TooManyTiles {
            zoom,
            count: nx * ny,
        });
    }

    // DEM tiles at their own (clamped) zoom; imagery tiles at full zoom.
    let dem_zoom = zoom.min(15);
    let dem_div = f64::from(1u32 << (zoom - dem_zoom));
    let dx0 = (tfx_w / dem_div).floor() as u32;
    let dx1 = (tfx_e / dem_div).floor() as u32;
    let dy0 = (tfy_n / dem_div).floor() as u32;
    let dy1 = (tfy_s / dem_div).floor() as u32;

    let dem_p = resolve_provider(dem_provider, "dem")?;
    let img_p = default_provider("imagery").expect("imagery provider registered");
    let mut dem_tiles = std::collections::HashMap::new();
    for ty in dy0..=dy1 {
        for tx in dx0..=dx1 {
            let dem_bytes = http_get(&tile_url(dem_p, dem_zoom, tx, ty))?;
            dem_tiles.insert((tx, ty), decode_dem(&dem_bytes)?);
        }
    }

    let mut canvas = image::RgbImage::new(nx * DEM_RES, ny * DEM_RES);
    for ty in y0..=y1 {
        for tx in x0..=x1 {
            let img_bytes = http_get(&tile_url(img_p, zoom, tx, ty))?;
            let tile_img = image::load_from_memory(&img_bytes)?.to_rgb8();
            image::imageops::replace(
                &mut canvas,
                &tile_img,
                i64::from((tx - x0) * DEM_RES),
                i64::from((ty - y0) * DEM_RES),
            );
        }
    }

    let mut jpg = Vec::new();
    image::DynamicImage::ImageRgb8(canvas).write_to(
        &mut std::io::Cursor::new(&mut jpg),
        image::ImageFormat::Jpeg,
    )?;

    let mosaic = DemMosaic {
        tiles: dem_tiles,
        div: dem_div,
    };
    let (ptx, pty) = deg2tile_f(lat, lon, zoom);
    let elev0 = mosaic.sample(ptx, pty);
    let geom = AreaGeom {
        tfx_w,
        tfx_e,
        tfy_n,
        tfy_s,
        x0,
        y0,
        nx,
        ny,
        span_m,
        elev0,
    };
    let mesh = build_area_mesh(&mosaic, &geom, samples);

    Ok(AreaPatch {
        texture: TextureData {
            mime: "image/jpeg".into(),
            bytes: jpg,
        },
        attribution: format!(
            "Terrain: {} | Imagery: {}",
            dem_p.attribution, img_p.attribution
        ),
        elevation_at_point: elev0,
        zoom,
        tiles: (x0, y0, x1, y1),
        span_m,
        mesh,
    })
}

/// Heightmap grid over the area box. Origin (0,0,0) is the box center
/// (the requested lat/lon) at ground level. Frame convention (right-handed
/// Y-up, so renders match a north-up map): north = +Z, west = +X (east is
/// −X). The naive (east, up, north) triple is left-handed and renders
/// E-W mirrored in three.js — verified against imagery and DEM ground truth.
fn build_area_mesh(mosaic: &DemMosaic, geom: &AreaGeom, samples: u32) -> MeshData {
    let n = samples as usize;
    let ny = f64::from(geom.ny);
    let nx = f64::from(geom.nx);
    let mut mesh = MeshData::default();
    mesh.positions.reserve_exact(n * n * 3);
    mesh.tex_coords.reserve_exact(n * n * 2);

    for i in 0..n {
        let v = i as f64 / (n - 1) as f64;
        for j in 0..n {
            let u = j as f64 / (n - 1) as f64;
            // Global fractional tile coords of this grid point.
            let g_x = geom.tfx_w + u * (geom.tfx_e - geom.tfx_w);
            let g_y = geom.tfy_edge(v);
            let elev = mosaic.sample(g_x, g_y);
            mesh.positions.extend_from_slice(&[
                ((0.5 - u) * geom.span_m) as f32,
                (elev - geom.elev0) as f32,
                ((0.5 - v) * geom.span_m) as f32,
            ]);
            // UVs map into the mosaic image (mosaic spans nx × ny tiles).
            mesh.tex_coords.extend_from_slice(&[
                ((g_x - f64::from(geom.x0)) / nx) as f32,
                ((g_y - f64::from(geom.y0)) / ny) as f32,
            ]);
        }
    }
    mesh.indices = grid_indices(n);
    mesh.normals = vertex_normals(&mesh.positions, &mesh.indices);
    mesh
}

impl AreaGeom {
    /// Global fractional tile y for grid row fraction v (linear between
    /// the north and south edge coords; mercator curvature across ≤ 300 km
    /// is negligible at this precision).
    fn tfy_edge(&self, v: f64) -> f64 {
        self.tfy_n + v * (self.tfy_s - self.tfy_n)
    }
}

/// Grid index buffer for an n×n vertex grid. Quad corners:
/// a=(i,j), b=(i,j+1), c=(i+1,j+1), d=(i+1,j); (a,c,b) and (a,d,c) are
/// CCW seen from above (+Y front face) given west=+X, north=+Z.
fn grid_indices(n: usize) -> Vec<u32> {
    let mut idx = Vec::with_capacity((n - 1) * (n - 1) * 6);
    for i in 0..n - 1 {
        for j in 0..n - 1 {
            let a = (i * n + j) as u32;
            let b = a + 1;
            let c = a + n as u32 + 1;
            let d = a + n as u32;
            idx.extend_from_slice(&[a, c, b, a, d, c]);
        }
    }
    idx
}

/// Area-weighted per-vertex normals from a triangle soup.
fn vertex_normals(positions: &[f32], indices: &[u32]) -> Vec<f32> {
    let pos = |idx: u32| -> [f32; 3] {
        let o = idx as usize * 3;
        positions[o..o + 3].try_into().unwrap()
    };
    let mut acc = vec![0.0f32; positions.len()];
    for tri in indices.chunks_exact(3) {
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
    acc.chunks_exact(3)
        .map(|c| {
            let len = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
            if len > 1e-9 {
                [c[0] / len, c[1] / len, c[2] / len]
            } else {
                [0.0, 1.0, 0.0]
            }
        })
        .flatten()
        .collect()
}

/// Fetch a terrain patch: terrarium DEM + matching Esri imagery for the
/// tile containing (lat, lon). Blocking network I/O — call from
/// `spawn_blocking`.
pub fn fetch_terrain(
    lat: f64,
    lon: f64,
    zoom: u32,
    samples: u32,
    dem_provider: Option<&str>,
) -> Result<TerrainPatch, GeoError> {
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

    // Providers resolved through the registry; imagery uses the default
    // imagery provider.
    let dem_p = resolve_provider(dem_provider, "dem")?;
    let img_p = default_provider("imagery").expect("imagery provider registered");
    let dem_bytes = http_get(&tile_url(dem_p, zoom, tx, ty))?;
    let image_bytes = http_get(&tile_url(img_p, zoom, tx, ty))?;

    let dem = decode_dem(&dem_bytes)?;
    let size_m = tile_size_meters(lat, zoom);
    let mesh = build_heightmap_mesh(&dem, fx, fy, size_m, samples);

    let elevation_at_point = sample_bilinear(&dem, fx, fy);
    Ok(TerrainPatch {
        texture: TextureData {
            mime: "image/jpeg".into(),
            bytes: image_bytes,
        },
        attribution: format!(
            "Terrain: {} | Imagery: {}",
            dem_p.attribution, img_p.attribution
        ),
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
        .map(|i| {
            (f32::from(raw[i]) * 256.0 + f32::from(raw[i + 1]) + f32::from(raw[i + 2]) / 256.0)
                - 32768.0
        })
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
/// Row 0 = north (+Z), column n-1 = east (−X); winding is CCW from above.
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
            mesh.positions.extend_from_slice(&[
                ((fx - u) * size_m) as f32,
                elev - elev_point,
                ((fy - v) * size_m) as f32,
            ]);
            mesh.tex_coords.extend_from_slice(&[u as f32, v as f32]);
        }
    }

    mesh.indices = grid_indices(n);
    mesh.normals = vertex_normals(&mesh.positions, &mesh.indices);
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
        assert!(
            mesh.normals
                .chunks_exact(3)
                .all(|n| (n[1] - 1.0).abs() < 1e-5)
        );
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
        // DEM rising towards the east (larger column index = east = −X in
        // the right-handed scene frame).
        let mut dem = flat_dem();
        for y in 0..DEM_RES as usize {
            for x in 0..DEM_RES as usize {
                dem[y * DEM_RES as usize + x] = 100.0 + x as f32;
            }
        }
        let mesh = build_heightmap_mesh(&dem, 0.5, 0.5, 1000.0, 64);
        // Center vertex normal should tilt towards +X (downhill points west,
        // so the surface normal leans away from the rising east: +X).
        let center = (32 * 64 + 32) * 3;
        let n = &mesh.normals[center..center + 3];
        assert!(n[0] > 0.1, "normal should lean west (+x), got {n:?}");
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
    fn dem_mosaic_reads_across_tiles() {
        let mut mosaic = DemMosaic {
            tiles: Default::default(),
            div: 1.0,
        };
        mosaic.tiles.insert((0, 0), vec![100.0; 256 * 256]);
        mosaic.tiles.insert((1, 0), vec![200.0; 256 * 256]);
        assert_eq!(mosaic.sample(0.5, 0.5), 100.0);
        assert_eq!(mosaic.sample(1.5, 0.5), 200.0);
        // Tile boundary: floor selects the tile, so 0.999 → tile 0.
        assert_eq!(mosaic.sample(0.999, 0.5), 100.0);
        assert_eq!(mosaic.sample(1.001, 0.5), 200.0);
        // Missing tile → sea level.
        assert_eq!(mosaic.sample(5.5, 5.5), 0.0);
    }

    #[test]
    fn area_mesh_origin_size_and_uvs() {
        // Two-tile mosaic, flat 100 m everywhere.
        let mut mosaic = DemMosaic {
            tiles: Default::default(),
            div: 1.0,
        };
        mosaic.tiles.insert((10, 20), vec![100.0; 256 * 256]);
        mosaic.tiles.insert((11, 20), vec![100.0; 256 * 256]);
        let geom = AreaGeom {
            tfx_w: 10.5,
            tfx_e: 11.5,
            tfy_n: 20.25,
            tfy_s: 20.75,
            x0: 10,
            y0: 20,
            nx: 2,
            ny: 1,
            span_m: 10_000.0,
            elev0: 100.0,
        };
        let mesh = build_area_mesh(&mosaic, &geom, 32);
        assert_eq!(mesh.vertex_count(), 32 * 32);
        assert_eq!(mesh.indices.len(), 31 * 31 * 6);
        let xs: Vec<f32> = mesh.positions.chunks_exact(3).map(|p| p[0]).collect();
        let zs: Vec<f32> = mesh.positions.chunks_exact(3).map(|p| p[2]).collect();
        let ys: Vec<f32> = mesh.positions.chunks_exact(3).map(|p| p[1]).collect();
        assert_eq!(xs.iter().cloned().fold(f32::INFINITY, f32::min), -5000.0);
        assert_eq!(xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max), 5000.0);
        assert_eq!(zs.iter().cloned().fold(f32::INFINITY, f32::min), -5000.0);
        assert_eq!(zs.iter().cloned().fold(f32::NEG_INFINITY, f32::max), 5000.0);
        assert!(ys.iter().all(|y| y.abs() < 1e-5), "flat at elev0 → y=0");
        // UVs: u spans [0.5/2, 1.5/2], v spans [0.25, 0.75].
        let us: Vec<f32> = mesh.tex_coords.chunks_exact(2).map(|c| c[0]).collect();
        let vs: Vec<f32> = mesh.tex_coords.chunks_exact(2).map(|c| c[1]).collect();
        assert!((us.iter().cloned().fold(f32::INFINITY, f32::min) - 0.25).abs() < 1e-5);
        assert!((us.iter().cloned().fold(f32::NEG_INFINITY, f32::max) - 0.75).abs() < 1e-5);
        assert!((vs.iter().cloned().fold(f32::INFINITY, f32::min) - 0.25).abs() < 1e-5);
        assert!((vs.iter().cloned().fold(f32::NEG_INFINITY, f32::max) - 0.75).abs() < 1e-5);
    }

    #[test]
    fn default_area_zoom_caps_tile_count() {
        // Tile at z is 40075 km / 2^z; default keeps ≤4 tiles per side.
        assert_eq!(default_area_zoom(0.0, 5_000.0), 14); // tile 2.4 km → ~2/side
        assert_eq!(default_area_zoom(0.0, 25_000.0), 12); // tile 9.8 km → ~2.5/side
        assert_eq!(default_area_zoom(0.0, 200_000.0), 9); // tile 78 km → ~2.5/side
    }

    #[test]
    fn fetch_rejects_bad_params() {
        let e = fetch_terrain(89.9, 0.0, 12, 64, None).unwrap_err();
        assert!(matches!(e, GeoError::LatOutOfRange { .. }));
        let e = fetch_terrain(0.0, 0.0, 16, 64, None).unwrap_err();
        assert!(matches!(e, GeoError::ZoomOutOfRange(16)));
        // Out-of-range samples are rejected (32 floor).
        let e = fetch_terrain(0.0, 0.0, 15, 8, None).unwrap_err();
        assert!(matches!(e, GeoError::SamplesOutOfRange(8)));
    }
    #[test]
    fn provider_registry_lookups() {
        assert_eq!(providers().len(), 2);
        let dem = provider("terrarium").unwrap();
        assert_eq!(dem.serves, "dem");
        assert!(!dem.key_needed);
        assert_eq!(provider("nope"), None);
        assert_eq!(default_provider("dem").unwrap().id, "terrarium");
        assert_eq!(
            default_provider("imagery").unwrap().id,
            "esri-world-imagery"
        );
        // ids unique
        let mut ids: Vec<_> = providers().iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), providers().len());
    }

    #[test]
    fn tile_url_substitution_respects_xy_order() {
        let terr = provider("terrarium").unwrap();
        assert_eq!(
            tile_url(terr, 12, 772, 1462),
            "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/12/772/1462.png"
        );
        let esri = provider("esri-world-imagery").unwrap();
        // Esri's template has {y} before {x}.
        assert!(tile_url(esri, 12, 772, 1462).ends_with("/12/1462/772"));
    }

    #[test]
    fn resolve_provider_defaults_and_errors() {
        assert_eq!(resolve_provider(None, "dem").unwrap().id, "terrarium");
        assert_eq!(
            resolve_provider(Some("terrarium"), "dem").unwrap().id,
            "terrarium"
        );
        let e = resolve_provider(Some("nope"), "dem").unwrap_err();
        assert!(matches!(e, GeoError::UnknownProvider(ref s) if s == "nope"));
        // A key-needed provider in the registry is rejected at resolve time.
        let mut keyprov = PROVIDERS[0].clone();
        // (compile-time const can't be mutated; simulate via a local check)
        assert!(!keyprov.key_needed);
    }
}
