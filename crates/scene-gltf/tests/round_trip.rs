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

// ---------------------------------------------------------- UVs + texture

/// Valid 1x1 PNG (70 bytes) used as a stand-in texture payload.
const PNG_1X1: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
    0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc,
    0xcf, 0xc0, 0x50, 0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00,
    0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// A textured imported node: 4-vertex quad with UVs and a texture attached.
fn textured_scene() -> Scene {
    let mut scene = Scene::new();
    let mesh = scene_core::MeshData {
        positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0],
        normals: vec![0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0],
        tex_coords: vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        indices: vec![0, 1, 2, 0, 2, 3],
    };
    scene
        .add_primitive(
            "Textured patch",
            Primitive::Imported {
                mesh,
                texture: Some(scene_core::TextureData {
                    mime: "image/png".into(),
                    bytes: PNG_1X1.to_vec(),
                }),
            },
            None,
            None,
        )
        .unwrap();
    scene
}

#[test]
fn glb_round_trip_preserves_uvs_and_texture() {
    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("textured.glb");
    export_glb(&textured_scene(), &path).unwrap();

    let imported = scene_gltf::import_glb(&path).unwrap();
    let node = imported
        .arena
        .subtree_ids(scene_core::ROOT)
        .into_iter()
        .find_map(|id| (id != scene_core::ROOT).then(|| imported.arena.get(id).cloned()).flatten())
        .unwrap();
    let Primitive::Imported { mesh, texture } = node.mesh.unwrap() else {
        panic!("expected imported primitive");
    };
    assert_eq!(mesh.tex_coords, vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0], "UVs must survive");
    let tex = texture.as_ref().expect("texture must survive");
    assert_eq!(tex.mime, "image/png");
    assert_eq!(tex.bytes, PNG_1X1.to_vec(), "texture bytes must survive verbatim");

    // The exported GLB references the texture from a material, so external
    // viewers render it too.
    let (document, buffers, _images) = gltf::import(&path).unwrap();
    let material = document.materials().next().expect("material present");
    assert!(
        material.pbr_metallic_roughness().base_color_texture().is_some(),
        "exported material must bind the base-color texture"
    );
    let doc_mesh = document.meshes().next().unwrap();
    let prim = doc_mesh.primitives().next().unwrap();
    let reader = prim.reader(|buffer| Some(&buffers[buffer.index()]));
    assert!(reader.read_tex_coords(0).is_some(), "TEXCOORD_0 must be in the GLB");

    // Second pass: stable, no drift.
    let path2 = dir.join("textured2.glb");
    export_glb(&imported, &path2).unwrap();
    let again = scene_gltf::import_glb(&path2).unwrap();
    let node2 = again
        .arena
        .subtree_ids(scene_core::ROOT)
        .into_iter()
        .find_map(|id| (id != scene_core::ROOT).then(|| again.arena.get(id).cloned()).flatten())
        .unwrap();
    let Primitive::Imported { mesh: mesh2, texture: texture2 } = node2.mesh.unwrap() else {
        panic!("expected imported primitive on second pass");
    };
    assert_eq!(mesh2.tex_coords, mesh.tex_coords);
    assert_eq!(texture2.map(|t| t.bytes), texture.as_ref().map(|t| t.bytes.clone()));
}

#[test]
fn untextured_primitives_have_no_uvs_after_round_trip() {
    let mut scene = Scene::new();
    scene
        .add_primitive("Box", Primitive::Box { size: [1.0; 3] }, None, None)
        .unwrap();
    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plain_box.glb");
    export_glb(&scene, &path).unwrap();
    let imported = scene_gltf::import_glb(&path).unwrap();
    let node = imported
        .arena
        .subtree_ids(scene_core::ROOT)
        .into_iter()
        .find_map(|id| (id != scene_core::ROOT).then(|| imported.arena.get(id).cloned()).flatten())
        .unwrap();
    assert!(matches!(node.mesh, Some(Primitive::Box { .. })));
    let mesh = node.mesh.unwrap().mesh();
    assert!(mesh.tex_coords.is_empty(), "parametric box must stay UV-less");
}

#[test]
fn foreign_glb_with_texture_imports_as_textured() {
    // Simulate a foreign file (Blender-style): take our own textured export
    // and strip every "extras" object from the JSON chunk, so nothing marks
    // the mesh as ours. The import must still produce an Imported node with
    // UVs and the texture attached.
    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("textured_foreign.glb");
    export_glb(&textured_scene(), &path).unwrap();

    let mut bytes = std::fs::read(&path).unwrap();
    let (jlen, _) = {
        let mut hdr = [0u8; 8];
        hdr.copy_from_slice(&bytes[12..20]);
        (u32::from_le_bytes(hdr[0..4].try_into().unwrap()), u32::from_le_bytes(hdr[4..8].try_into().unwrap()))
    };
    let json: serde_json::Value = serde_json::from_slice(&bytes[20..20 + jlen as usize]).unwrap();
    let mut stripped = strip_extras(json);
    // Also drop our "generator" so the file is not recognizably ours.
    if let Some(asset) = stripped.get_mut("asset") {
        asset.as_object_mut().unwrap().remove("generator");
    }
    let json_bytes = serde_json::to_vec(&stripped).unwrap();

    // Rebuild the GLB with the new JSON chunk (BIN chunk untouched,
    // header + data as one unit). JSON chunks are space-padded to 4.
    let bin_start = 20 + jlen as usize; // BIN chunk header + data, as-is
    let json_pad = (4 - json_bytes.len() % 4) % 4;
    let json_padded_len = json_bytes.len() + json_pad;
    let total = 12 + 8 + json_padded_len + (bytes.len() - bin_start);
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&bytes[0..8]); // magic + version
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_padded_len as u32).to_le_bytes());
    out.extend_from_slice(&0x4e4f534au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend(std::iter::repeat(b' ').take(json_pad));
    out.extend_from_slice(&bytes[bin_start..]);
    let foreign = dir.join("foreign.glb");
    std::fs::write(&foreign, &out).unwrap();

    let imported = scene_gltf::import_glb(&foreign).unwrap();
    let node = imported
        .arena
        .subtree_ids(scene_core::ROOT)
        .into_iter()
        .find_map(|id| (id != scene_core::ROOT).then(|| imported.arena.get(id).cloned()).flatten())
        .unwrap();
    assert!(node.scene_id.is_none(), "no scene_id for foreign files");
    let Primitive::Imported { mesh, texture } = node.mesh.unwrap() else {
        panic!("foreign mesh must import as opaque");
    };
    assert_eq!(mesh.tex_coords.len(), 8, "UVs must survive from foreign files");
    assert_eq!(texture.expect("texture from foreign file").bytes, PNG_1X1.to_vec());
}

fn strip_extras(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if k == "extras" {
                    continue;
                }
                out.insert(k, strip_extras(v));
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(strip_extras).collect())
        }
        other => other,
    }
}

#[test]
fn boundaries_round_trip_through_scene_extras() {
    let mut scene = stud_wall();
    scene.set_boundaries(vec![
        scene_core::Boundary {
            id: "lot-1".into(),
            label: Some("Front lot".into()),
            points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]],
        },
        scene_core::Boundary {
            id: "lot-2".into(),
            label: None,
            points: vec![[-5.0, -5.0], [5.0, -5.0]],
        },
    ]);
    let dir = std::env::temp_dir().join("scene-gltf-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("boundaries_round_trip.glb");
    scene_gltf::export_glb(&scene, &path).unwrap();

    let imported = scene_gltf::import_glb(&path).unwrap();
    assert_eq!(imported.boundaries.len(), 2, "both boundaries survive");
    assert_eq!(imported.boundaries[0].id, "lot-1");
    assert_eq!(imported.boundaries[0].label.as_deref(), Some("Front lot"));
    assert_eq!(imported.boundaries[0].points.len(), 4);
    assert_eq!(imported.boundaries[0].points[2], [10.0, 8.0]);
    assert_eq!(imported.boundaries[1].label, None);

    // Second round trip stays stable, and clearing empties the extras.
    let path2 = dir.join("boundaries_round_trip2.glb");
    scene_gltf::export_glb(&imported, &path2).unwrap();
    let again = scene_gltf::import_glb(&path2).unwrap();
    assert_eq!(again.boundaries, imported.boundaries);

    let mut cleared = again;
    cleared.set_boundaries(Vec::new());
    let path3 = dir.join("boundaries_cleared.glb");
    scene_gltf::export_glb(&cleared, &path3).unwrap();
    let bare = scene_gltf::import_glb(&path3).unwrap();
    assert!(bare.boundaries.is_empty(), "cleared boundaries stay cleared");
}
