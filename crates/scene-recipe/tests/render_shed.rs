//! Integration test: the shed fixture renders end-to-end and is
//! deterministic. The fixture is the visual-verification model (viewed
//! in the browser viewer); these assertions pin its topology so structure-expansion
//! changes are caught.

use scene_recipe::{check, parse, render};

const SHED: &str = include_str!("shed.recipe.scene");

#[test]
fn shed_renders_with_expected_topology() {
    let recipe = parse::parse_str(SHED).expect("parse");
    let errors = check::validate(&recipe);
    assert!(errors.is_empty(), "check errors: {errors:?}");

    let mut scene = scene_core::Scene::new();
    let report = render::render(&recipe, &mut scene).expect("render");
    // 4 walls (container + 2 plates + studs), roof group + slab,
    // beam, fence group + 6 sheets, lot boundary surface node.
    assert_eq!(report.nodes, 69, "node count");
    assert_eq!(report.boundaries, 1);
    assert_eq!(report.joins, 0);
}

#[test]
fn shed_render_is_deterministic() {
    let recipe = parse::parse_str(SHED).unwrap();
    let render_bytes = || {
        let mut scene = scene_core::Scene::new();
        render::render(&recipe, &mut scene).unwrap();
        scene_gltf::export_glb_bytes(&scene).unwrap()
    };
    let a = render_bytes();
    let b = render_bytes();
    assert_eq!(a, b, "two renders of the same recipe must be byte-identical");
}
