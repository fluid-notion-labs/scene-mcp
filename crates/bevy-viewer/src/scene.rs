//! Scene loading from server-provided GLB bytes: cache to a file, spawn
//! via the asset server, build the outliner tree (with node extras), and
//! frame the camera on the new model.

use bevy::camera::primitives::Aabb;
use bevy::gltf::GltfExtras;
use bevy::prelude::*;
use bevy::world_serialization::WorldAssetRoot;
use scene_core::PartInfo;

use crate::state::{find_outliner_by_scene_id, App, OutlinerNode};

/// Stable `scene_id` from the GLB node `extras` (typed component).
#[derive(Component, Clone, Debug)]
pub struct SceneNodeId(pub String);

/// Parsed `part` metadata from the GLB node `extras` (typed component).
#[derive(Component, Clone, Debug)]
pub struct NodePart(pub PartInfo);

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
        // Native: cache to work/ (gitignored) and load from the file
        // asset source. Web: insert into the in-memory asset source
        // (registered in main.rs as "memory") — a GLB is self-contained,
        // so no sidecar files are needed. Both produce an asset path
        // the server can load with `#Scene0`.
        #[cfg(not(target_arch = "wasm32"))]
        let asset_path: String = {
            let path = format!("work/cache/model-{:03}.glb", root.counter);
            if let Err(e) = std::fs::write(&path, &bytes) {
                app.toasts.push((format!("model cache failed: {e}"), 4.0));
                continue;
            }
            path
        };
        #[cfg(target_arch = "wasm32")]
        let asset_path: String = {
            let rel = format!("cache/model-{:03}.glb", root.counter);
            memory_dir().insert_asset(std::path::Path::new(&rel), bytes);
            format!("memory://{rel}")
        };
        // Drop the previous scene (despawn is recursive).
        if let Some(old) = root.entity {
            commands.entity(old).despawn();
        }
        let entity = commands
            .spawn((
                WorldAssetRoot(server.load(format!("{asset_path}#Scene0"))),
                Name::new("scene".to_string()),
            ))
            .id();
        root.entity = Some(entity);
        root.pending = Some(entity);
        app.outliner.clear();
        app.selected = None;
    }
}

/// The shared in-memory "filesystem" backing the `memory` asset source
/// on web builds. Registered in main.rs before the AssetPlugin.
#[cfg(target_arch = "wasm32")]
pub fn memory_dir() -> bevy::asset::io::memory::Dir {
    use bevy::asset::io::memory::Dir;
    use std::sync::OnceLock;
    static DIR: OnceLock<Dir> = OnceLock::new();
    DIR.get_or_init(Dir::default).clone()
}

/// Once the freshly spawned root gains children, build the outliner and
/// frame the camera on the model.
pub fn await_scene(
    mut root: ResMut<SceneRoot>,
    mut app: ResMut<App>,
    mut commands: Commands,
    children: Query<&Children>,
    names: Query<&Name>,
    extras: Query<&GltfExtras>,
    transforms: Query<&GlobalTransform>,
    aabbs: Query<&Aabb>,
    mut camera: Query<&mut smooth_bevy_cameras::LookTransform, With<crate::nav::NavCamera>>,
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

    // Re-select what was selected before a server-triggered reload.
    if app.selected.is_none() {
        if let Some(rid) = app.restore_scene_id.take() {
            if let Some(entity) = find_outliner_by_scene_id(&app.outliner, &rid) {
                app.selected = Some(entity);
            }
        }
    }

    // M-B1: parse extras into typed ECS components.
    for child in kids.iter() {
        attach_extras_components(child, &children, &extras, &mut commands);
    }

    // Frame the camera on the model bounds: keep the current view
    // direction, move the look target to the bounds center and set the
    // eye distance from the bounding-sphere diagonal.
    if let Some((min, max)) = scene_bounds(pending, &children, &transforms, &aabbs) {
        let center = (min + max) * 0.5;
        let dist = ((max - min).length() * 1.6).clamp(1.0, 200.0);
        if let Ok(mut look) = camera.single_mut() {
            let dir = (look.eye - look.target).normalize_or(Vec3::NEG_Z);
            look.target = center;
            look.eye = center + dir * dist;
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

/// Recursively walk the loaded scene and attach typed components for
/// `scene_id` and `part` metadata so downstream systems can query them.
fn attach_extras_components(
    entity: Entity,
    children: &Query<&Children>,
    extras: &Query<&GltfExtras>,
    commands: &mut Commands,
) {
    if let Ok(e) = extras.get(entity) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&e.value) {
            if let Some(obj) = val.as_object() {
                // scene_id exports as a number; accept strings too.
                let sid = obj.get("scene_id").and_then(|v| match v {
                    serde_json::Value::String(s) => Some(s.clone()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    _ => None,
                });
                if let Some(sid) = sid {
                    commands.entity(entity).insert(SceneNodeId(sid));
                }
                if let Some(part_val) = obj.get("part") {
                    if let Ok(part) = serde_json::from_value::<PartInfo>(part_val.clone()) {
                        commands.entity(entity).insert(NodePart(part));
                    }
                }
            }
        }
    }
    if let Ok(kids) = children.get(entity) {
        for kid in kids.iter() {
            attach_extras_components(kid, children, extras, commands);
        }
    }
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
