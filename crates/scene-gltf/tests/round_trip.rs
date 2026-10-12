//! M2 acceptance: hierarchy, names, part metadata and stable ids survive
//! an export/import round trip; parametric meshes survive as geometry.

use scene_core::{Material, MaterialKind, PartInfo, Primitive, Scene, Transform, TreeNode};
// (FeatureRole/SpatialFeature are imported in the test that needs them.)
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
                material: Some(Material::new(MaterialKind::Timber, "MGP10").treated("H2F")),
                label: Some("Stud 1".into()),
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
    let imported_bom = imported.bill_of_materials(None).unwrap();
    assert_eq!(before_bom, imported_bom, "parts must survive");
    // Label rides extras.part like the rest of the metadata.
    let stud_part = imported.arena.subtree_ids(scene_core::ROOT).iter()
        .find_map(|&id| imported.arena.get(id).unwrap().part.as_ref().filter(|p| p.part_id == "stud-90x45-mgp10"))
        .expect("stud part info after import");
    assert_eq!(stud_part.label.as_deref(), Some("Stud 1"), "label must survive the GLB round trip");
    assert_eq!(
        imported_bom[0].material.as_deref(),
        Some("timber MGP10 (H2F)"),
        "material must survive the GLB round trip"
    );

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

#[test]
fn spatial_features_survive_round_trip() {
    // Feature #21 acceptance: features ride extras.part and come back.
    use scene_core::{FeatureRole, SpatialFeature};
    let mut scene = Scene::new();
    let stud = scene
        .add_primitive("Stud", Primitive::Box { size: [0.045, 0.09, 2.4] }, None, None)
        .unwrap();
    let features = vec![
        SpatialFeature::new(
            "fix.head",
            FeatureRole::Fix,
            [0.0, 1.2, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.09, 0.045],
            Some("2 skew nails".into()),
            Some(300.0),
        )
        .unwrap(),
        SpatialFeature::new(
            "attach.lining",
            FeatureRole::Attach,
            [0.0, 1.2, 0.045],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            [0.09, 2.4],
            None,
            None,
        )
        .unwrap(),
    ];
    scene.set_part_features(stud, features.clone()).unwrap();

    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("features_round_trip.glb");
    export_glb(&scene, &path).unwrap();
    let imported = scene_gltf::import_glb(&path).unwrap();

    let got = imported
        .arena
        .subtree_ids(scene_core::ROOT)
        .iter()
        .find_map(|&id| imported.arena.get(id).unwrap().part.as_ref())
        .expect("part info after import")
        .features
        .clone();
    assert_eq!(got, features, "features must survive the GLB round trip");
}

#[test]
fn cylinder_glb_has_matching_position_and_normal_counts() {
    // Regression test: the cap-normal bug (8 normals per 4 cap vertices)
    // produced GLBs whose NORMAL accessor count didn't match POSITION.
    // Those files are invalid glTF and load wrong or not at all.
    let mut scene = Scene::new();
    scene
        .add_primitive(
            "Post",
            Primitive::Cylinder { radius: 0.05, height: 2.4, segments: 32 },
            None,
            None,
        )
        .unwrap();

    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cylinder.glb");
    export_glb(&scene, &path).unwrap();

    let (document, buffers, _images) = gltf::import(&path).unwrap();
    for mesh in document.meshes() {
        for primitive in mesh.primitives() {
            let reader = primitive.reader(|buffer| Some(&buffers[buffer.index()]));
            let positions = reader.read_positions().unwrap().count();
            let normals = reader.read_normals().unwrap().count();
            assert_eq!(
                positions, normals,
                "NORMAL count must match POSITION count"
            );
        }
    }
}

#[test]
fn corrugated_sheet_round_trips_parametric() {
    // The corrugated-sheet primitive must survive export/import as a
    // parametric node (extras.primitive), and its GLB geometry must be
    // valid (NORMAL count matches POSITION count).
    let mut scene = Scene::new();
    let sheet = scene
        .add_primitive(
            "Roof sheet",
            Primitive::CorrugatedSheet { width: 0.762, length: 1.8, thickness: 0.018 },
            None,
            Some(Transform::at(glam::vec3(0.0, 2.5, 0.0))),
        )
        .unwrap();
    scene
        .set_part_info(
            sheet,
            Some(PartInfo {
                part_id: "colorbond-sheet-0762".into(),
                material: Some(Material::new(MaterialKind::MetalSheet, "0.42 BMT Colorbond")),
                ..Default::default()
            }),
        )
        .unwrap();

    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("corrugated.glb");
    export_glb(&scene, &path).unwrap();

    let scene_in = scene_gltf::import_glb(&path).unwrap();
    assert_eq!(scene_in.arena.len(), 2); // root + sheet
    let mesh = scene_in
        .arena
        .subtree_ids(scene_core::ROOT)
        .into_iter()
        .filter_map(|id| scene_in.arena.get(id).map(|nd| nd.mesh.clone()))
        .find(|m| m.is_some())
        .unwrap();
    assert_eq!(
        mesh,
        Some(Primitive::CorrugatedSheet { width: 0.762, length: 1.8, thickness: 0.018 })
    );

    let (document, buffers, _images) = gltf::import(&path).unwrap();
    for mesh in document.meshes() {
        for primitive in mesh.primitives() {
            let reader = primitive.reader(|buffer| Some(&buffers[buffer.index()]));
            let positions = reader.read_positions().unwrap().count();
            let normals = reader.read_normals().unwrap().count();
            assert_eq!(positions, normals, "NORMAL count must match POSITION count");
        }
    }
}
