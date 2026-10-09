//! M2 acceptance: hierarchy, names, part metadata and stable ids survive
//! an export/import round trip; parametric meshes survive as geometry.

use scene_core::{PartInfo, Primitive, Scene, Transform, TreeNode};
use scene_gltf::export_glb;

fn stud_wall() -> Scene {
    let mut scene = Scene::new();
    let wall = scene.add_group("Wall North", None).unwrap();
    let stud = scene
        .add_primitive(
            "Stud 1",
            Primitive::Box { size: [0.045, 0.09, 2.4] },
            Some(wall),
            Some(Transform::at(glam::vec3(0.0, 1.2, 0.0))),
        )
        .unwrap();
    scene
        .set_part_info(
            stud,
            Some(PartInfo {
                part_id: "stud-90x45-mgp10".into(),
                category: Some("stud walls".into()),
                quantity: 1.0,
                unit: Some("each".into()),
                ..Default::default()
            }),
        )
        .unwrap();
    let plate = scene
        .add_primitive("Bottom plate", Primitive::Box { size: [3.0, 0.045, 0.09] }, Some(wall), None)
        .unwrap();
    scene
        .set_part_info(
            plate,
            Some(PartInfo {
                part_id: "timber-plate-90x45".into(),
                quantity: 1.0,
                unit: Some("lm".into()),
                ..Default::default()
            }),
        )
        .unwrap();
    scene
}

fn flatten(tree: &TreeNode) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    fn walk(t: &TreeNode, out: &mut Vec<(String, String, Option<String>)>) {
        out.push((t.name.clone(), t.kind.clone(), t.part_id.clone()));
        t.children.iter().for_each(|c| walk(c, out));
    }
    walk(tree, &mut out);
    out
}

#[test]
fn glb_round_trip_preserves_structure_names_parts() {
    let scene = stud_wall();
    let before_tree = flatten(&scene.get_tree(None, None).unwrap());
    let before_bom = scene.bill_of_materials(None).unwrap();

    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("round_trip.glb");
    let bytes = export_glb(&scene, &path).unwrap();
    assert!(bytes.len() > 100, "GLB should contain JSON + BIN chunks");
    assert_eq!(&bytes[0..4], b"glTF", "GLB magic");

    let imported = scene_gltf::import_glb(&path).unwrap();
    let after_tree = flatten(&imported.get_tree(None, None).unwrap());
    assert_eq!(before_tree, after_tree, "tree structure and names must survive");
    assert_eq!(before_bom, imported.bill_of_materials(None).unwrap(), "parts must survive");

    // Mesh geometry survived (box: 24 verts, 12 tris each primitive node).
    for id in imported.arena.subtree_ids(scene_core::ROOT) {
        if let Some(mesh) = imported.node_mesh(id).unwrap() {
            assert_eq!(mesh.vertex_count(), 24);
            assert_eq!(mesh.triangle_count(), 12);
        }
    }
}

#[test]
fn second_round_trip_keeps_stable_ids() {
    // Identity via extras.scene_id: export -> import -> export -> import
    let scene = stud_wall();
    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let p1 = dir.join("rt1.glb");
    let p2 = dir.join("rt2.glb");
    export_glb(&scene, &p1).unwrap();
    let once = scene_gltf::import_glb(&p1).unwrap();
    export_glb(&once, &p2).unwrap();
    let twice = scene_gltf::import_glb(&p2).unwrap();

    // Same ids on both passes (import assigns fresh arena ids in the same
    // DFS order, so equality here means extras.scene_id round-tripped).
    let ids1: Vec<Option<u32>> = once
        .arena
        .subtree_ids(scene_core::ROOT)
        .iter()
        .map(|&id| once.arena.get(id).unwrap().scene_id)
        .collect();
    let ids2: Vec<Option<u32>> = twice
        .arena
        .subtree_ids(scene_core::ROOT)
        .iter()
        .map(|&id| twice.arena.get(id).unwrap().scene_id)
        .collect();
    assert_eq!(ids1, ids2, "stable ids must survive a second round trip");
}
