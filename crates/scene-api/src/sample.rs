//! Sample scenes for demoing and fixtures. Presentation-layer content:
//! built only from core operations, so it exercises the same path the
//! MCP tools and the HTTP API take.

use glam::Vec3;
use scene_core::{Material, MaterialKind, PartInfo, Primitive, Scene, Transform};

/// A simple workbench: top, four legs (grouped, with part info), two
/// stretchers. Metres, Y-up.
pub fn workbench() -> Scene {
    let mut scene = Scene::new();

    let bench = scene.add_group("workbench", None).expect("add group");

    let _top = scene
        .add_primitive(
            "top",
            Primitive::Box {
                size: [1.8, 0.04, 0.9],
            },
            Some(bench),
            Some(Transform::at(Vec3::new(0.0, 0.74, 0.0))),
        )
        .expect("add top");
    scene
        .set_part_info(
            _top,
            Some(PartInfo {
                part_id: "workbench-top-ply-18".into(),
                category: Some("workbench".into()),
                unit: Some("sheet".into()),
                quantity: 1.0,
                material: Some(Material::new(MaterialKind::WoodPanel, "18 mm structural plywood")),
                notes: Some("18 mm plywood top, 1800 x 900".into()),
                ..Default::default()
            }),
        )
        .expect("part info top");

    let legs = scene.add_group("legs", Some(bench)).expect("add legs group");
    let leg_part = || PartInfo {
        part_id: "leg-pine-90x90".into(),
        category: Some("workbench".into()),
        unit: Some("each".into()),
        quantity: 1.0,
        material: Some(Material::new(MaterialKind::Timber, "pine 90 x 90")),
        notes: Some("90 x 90 mm pine, 720 mm cut length".into()),
        ..Default::default()
    };
    for (i, (x, z)) in [(-0.85, -0.4), (0.85, -0.4), (-0.85, 0.4), (0.85, 0.4)]
        .into_iter()
        .enumerate()
    {
        let leg = scene
            .add_primitive(
                &format!("leg-{i}"),
                Primitive::Cylinder {
                    radius: 0.045,
                    height: 0.72,
                    segments: 24,
                },
                Some(legs),
                Some(Transform::at(Vec3::new(x, 0.36, z))),
            )
            .expect("add leg");
        scene.set_part_info(leg, Some(leg_part())).expect("part info leg");
    }

    for (i, z) in [(-0.4f32), (0.4)].into_iter().enumerate() {
        scene
            .add_primitive(
                &format!("stretcher-{i}"),
                Primitive::Box {
                    size: [1.7, 0.08, 0.04],
                },
                Some(bench),
                Some(Transform::at(Vec3::new(0.0, 0.15, z))),
            )
            .expect("add stretcher");
    }

    scene
}
