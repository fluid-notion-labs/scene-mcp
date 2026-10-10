//! Writes the sample workbench as `fixtures/sample.glb` so the viewer can
//! load it statically. Run from the repo root:
//! `cargo run -p scene-api --example write_fixture`

use std::path::Path;

fn main() -> anyhow::Result<()> {
    let scene = scene_api::sample::workbench();
    let path = Path::new("fixtures/sample.glb");
    let bytes = scene_gltf::export_glb(&scene, path)?;
    println!("wrote {} ({} bytes)", path.display(), bytes.len());
    Ok(())
}
