use scene_gltf::import_glb_bytes;
#[test]
fn parses_boundaries_only_artifact() {
    let mut scene = scene_core::Scene::new();
    scene.set_boundaries(vec![scene_core::Boundary {
        id: "lot".into(), label: Some("Lot".into()), points: vec![[0.0,0.0],[10.0,0.0],[10.0,8.0],[0.0,8.0]],
    }]);
    let bytes = scene_gltf::export_glb_bytes(&scene).unwrap();
    let back = import_glb_bytes(&bytes).unwrap_or_else(|e| panic!("import failed: {e:#}"));
    assert_eq!(back.boundaries.len(), 1);
}
