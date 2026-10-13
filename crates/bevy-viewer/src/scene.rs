//! Scene loading from server-provided GLB bytes: cache to a file, spawn
//! via the asset server, build the outliner tree (with node extras), and
//! frame the camera on the new model.

use bevy::camera::primitives::Aabb;
use bevy::gltf::GltfExtras;
use bevy::prelude::*;
use bevy::world_serialization::WorldAssetRoot;

use crate::state::{App, OutlinerNode};

/// Internal: a downloaded model is ready to be instantiated.
#[derive(Message, Clone)]
pub struct LoadModel {
    pub url: String,
    pub bytes: Vec<u8>,
}

#[derive(Resource, Default)]
pub struct SceneRoot {
    entity: Option<Entity>,
    /// Root we spawned but that hasn't materialised children yet.
    pending: Option<Entity>,
    counter: u32,
}

pub fn setup_scene(mut commands: Commands) {
    let _ = std::fs::create_dir_all("work/cache");
    commands.insert_resource(SceneRoot::default());
}

/// Instantiate a downloaded model: cache to disk, despawn the previous
/// scene, spawn the new one. The outliner is built once children appear.
pub fn handle_load_model(
    mut commands: Commands,
    mut events: MessageReader<LoadModel>,
    mut root: ResMut<SceneRoot>,
    mut app: ResMut<App>,
    server: Res<AssetServer>,
) {
    for LoadModel { bytes, .. } in events.read().cloned() {
        root.counter += 1;
        let path = format!("work/cache/model-{:03}.glb", root.counter);
        if let Err(e) = std::fs::write(&path, &bytes) {
            app.toasts.push((format!("model cache failed: {e}"), 4.0));
            continue;
        }
        // Drop the previous scene (despawn is recursive).
        if let Some(old) = root.entity {
            commands.entity(old).despawn();
        }
        let entity = commands
            .spawn((
                WorldAssetRoot(server.load(format!("{path}#Scene0"))),
                Name::new("scene".to_string()),
            ))
            .id();
        root.entity = Some(entity);
        root.pending = Some(entity);
        app.outliner.clear();
        app.selected = None;
    }
}

/// Once the freshly spawned root gains children, build the outliner and
/// frame the camera on the model.
pub fn await_scene(
    mut root: ResMut<SceneRoot>,
    mut app: ResMut<App>,
    children: Query<&Children>,
    names: Query<&Name>,
    extras: Query<&GltfExtras>,
    transforms: Query<&GlobalTransform>,
    aabbs: Query<&Aabb>,
    mut camera: Query<(&mut crate::OrbitCamera, &GlobalTransform)>,
) {
    let Some(pending) = root.pending else { return };
    let Ok(kids) = children.get(pending) else { return };
    if kids.is_empty() {
        return; // still loading
    }
    root.pending = None;
    let mut nodes = Vec::new();
    for child in kids.iter() {
        if let Some(node) = collect_node(child, &children, &names, &extras) {
            nodes.push(node);
        }
    }
    app.outliner = nodes;

    // Frame the camera on the model bounds.
    if let Some((min, max)) = scene_bounds(pending, &children, &transforms, &aabbs) {
        let center = (min + max) * 0.5;
        let diag = (max - min).length();
        if let Ok((mut cam, _)) = camera.single_mut() {
            cam.target = center;
            cam.distance = (diag * 1.6).clamp(1.0, 200.0);
        }
    }
}

fn collect_node(
    entity: Entity,
    children: &Query<&Children>,
    names: &Query<&Name>,
    extras: &Query<&GltfExtras>,
) -> Option<OutlinerNode> {
    let name = names
        .get(entity)
        .map(|n| n.to_string())
        .unwrap_or_else(|_| format!("entity {entity:?}"));
    let extra_json = extras
        .get(entity)
        .ok()
        .and_then(|e| serde_json::from_str::<serde_json::Value>(&e.value).ok())
        .and_then(|v| v.as_object().cloned());
    let children_nodes = children
        .get(entity)
        .map(|kids| {
            kids.iter()
                .filter_map(|c| collect_node(c, children, names, extras))
                .collect()
        })
        .unwrap_or_default();
    Some(OutlinerNode {
        entity,
        name,
        children: children_nodes,
        extras: extra_json,
    })
}

/// Compute the world-space AABB (min, max) covering all meshes under
/// `root`. Aabb components are local-space; transform by GlobalTransform.
pub fn scene_bounds(
    root: Entity,
    children: &Query<&Children>,
    transforms: &Query<&GlobalTransform>,
    aabbs: &Query<&Aabb>,
) -> Option<(Vec3, Vec3)> {
    let mut result: Option<(Vec3, Vec3)> = None;
    visit(root, children, transforms, aabbs, &mut result);
    result
}

fn visit(
    entity: Entity,
    children: &Query<&Children>,
    transforms: &Query<&GlobalTransform>,
    aabbs: &Query<&Aabb>,
    result: &mut Option<(Vec3, Vec3)>,
) {
    if let (Ok(gt), Ok(aabb)) = (transforms.get(entity), aabbs.get(entity)) {
        let center = gt.transform_point(aabb.center.into());
        let he = Vec3::from(aabb.half_extents) * gt.scale();
        let (min, max) = (center - he, center + he);
        match result {
            None => *result = Some((min, max)),
            Some((rmin, rmax)) => {
                *rmin = rmin.min(min);
                *rmax = rmax.max(max);
            }
        }
    }
    if let Ok(kids) = children.get(entity) {
        for kid in kids.iter() {
            visit(kid, children, transforms, aabbs, result);
        }
    }
}
