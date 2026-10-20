//! Live check: fetch a real terrain patch and report stats.
//! Usage: cargo run -p scene-geo --example terrain_check -- <lat> <lon> [zoom] [samples] [span_m]
//! span_m > 0 switches to the multi-tile area fetch (e.g. 25000).

use scene_geo::fetch_terrain;

fn main() {
    let args: Vec<f64> = std::env::args()
        .skip(1)
        .map(|a| a.parse().unwrap())
        .collect();
    let lat = args[0];
    let lon = args[1];
    let zoom = args.get(2).map(|f| *f as u32).unwrap_or(12);
    let samples = args.get(3).map(|f| *f as u32).unwrap_or(128);
    let span = args.get(4).copied().unwrap_or(0.0);
    if span > 0.0 {
        let zoom = if args.len() > 2 && args[2] > 0.0 {
            zoom
        } else {
            scene_geo::default_area_zoom(lat, span)
        };
        let patch = scene_geo::fetch_terrain_area(lat, lon, span, zoom, samples, None).unwrap();
        println!(
            "area z{} tiles {:?}  span {} m  elev@point {:.1} m",
            patch.zoom, patch.tiles, patch.span_m, patch.elevation_at_point
        );
        println!(
            "mesh: {} verts {} tris, {} uv floats, texture {} bytes {}",
            patch.mesh.vertex_count(),
            patch.mesh.triangle_count(),
            patch.mesh.tex_coords.len(),
            patch.texture.bytes.len(),
            patch.texture.mime
        );
        return;
    }
    let patch = fetch_terrain(lat, lon, zoom, samples, None).unwrap();
    println!(
        "tile z{} x{} y{}  size {} m  elev@point {:.1} m",
        patch.zoom,
        patch.tile_x,
        patch.tile_y,
        (scene_geo::tile_size_meters(lat, zoom) * 10.0).round() / 10.0,
        patch.elevation_at_point
    );
    println!(
        "mesh: {} verts {} tris, {} uv floats, texture {} bytes {}",
        patch.mesh.vertex_count(),
        patch.mesh.triangle_count(),
        patch.mesh.tex_coords.len(),
        patch.texture.bytes.len(),
        patch.texture.mime
    );
    let heights: Vec<f32> = patch.mesh.positions.chunks_exact(3).map(|p| p[1]).collect();
    let min = heights.iter().cloned().fold(f32::INFINITY, f32::min);
    let max = heights.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    println!("relative heights: min {:.1} m, max {:.1} m", min, max);
}
