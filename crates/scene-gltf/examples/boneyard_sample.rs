//! Write a one-node sample GLB for the boneyard scene (#35) — used in
//! sessions whose MCP server predates the new primitive kind: generate the
//! mesh with the new code, then `import_glb` it into the live scene.
//!
//! Usage: cargo run -p scene-gltf --example boneyard_sample -- OUT.glb [kind]
//! kind: "corrugated-sheet" (default) | "glass"

use scene_core::{Material, MaterialKind, PartInfo, Primitive, Scene, Transform};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: boneyard_sample OUT.glb [kind]");
    let kind = args.next().unwrap_or_else(|| "corrugated-sheet".into());

    let mut scene = Scene::new();
    let (name, primitive, part_id, material) = match kind.as_str() {
        "corrugated-sheet" => (
            "Colorbond sheet",
            Primitive::CorrugatedSheet { width: 0.762, length: 1.8, thickness: 0.018 },
            "colorbond-sheet-0762",
            Material::new(MaterialKind::MetalSheet, "0.42 BMT Colorbond"),
        ),
        "glass" => (
            "Glass pane",
            Primitive::Box { size: [0.4, 0.006, 0.4] },
            "glazing-4mm-igu",
            Material::new(MaterialKind::Glass, "4 mm float / IGU"),
        ),
        other => anyhow::bail!("unknown sample kind: {other}"),
    };
    let id = scene.add_primitive(name, primitive, None, Some(Transform::at(glam::vec3(0.0, 1.0, 0.0))))?;
    scene.set_part_info(
        id,
        Some(PartInfo {
            part_id: part_id.into(),
            category: Some("boneyard".into()),
            material: Some(material),
            unit: Some("each".into()),
            quantity: 1.0,
            ..Default::default()
        }),
    )?;

    scene_gltf::export_glb(&scene, std::path::Path::new(&path))?;
    println!("wrote {path}");
    Ok(())
}
