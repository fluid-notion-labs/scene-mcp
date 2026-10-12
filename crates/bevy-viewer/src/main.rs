//! bevy-viewer — native Bevy desktop client for scene-api (feature #36).
//!
//! M-B0: window, orbit camera, lights, ground plane, GLB load, screenshots.
//!
//! Usage: `cargo run -p bevy-viewer [-- path/to/scene.glb]`
//! (default `fixtures/sample.glb`). Asset paths resolve relative to the
//! directory `cargo run` executes from (the workspace root).
//!
//! The GLB is the only contract: this binary talks to no server yet; it
//! loads whatever GLB it is pointed at (the same files scene-api serves).
//!
//! Controls: right-drag orbit, mouse wheel zoom, F12 screenshot to
//! `work/screenshots/`.

use bevy::{
    asset::AssetPlugin,
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
    render::view::screenshot::{save_to_disk, Screenshot},
    window::WindowPlugin,
    world_serialization::WorldAssetRoot,
};

/// Absolute path to the workspace root, computed from this crate's source
/// location so the binary works from any cwd.
fn workspace_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("crate is two levels below the workspace root")
        .to_path_buf()
}

fn main() {
    // This workstation has no Vulkan driver; the GL backend (llvmpipe/Mesa)
    // works. Override with WGPU_BACKEND=vulkan if you have a GPU.
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // Safe: main start, no other threads exist yet.
        unsafe { std::env::set_var("WGPU_BACKEND", "gl") };
    }
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "fixtures/sample.glb".to_string());
    // Screenshot destination; work/ is gitignored scratch.
    std::fs::create_dir_all("work/screenshots").expect("create work/screenshots");

    App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "bevy-viewer".to_string(),
                        ..default()
                    }),
                    ..default()
                })
                // Asset paths (scene files in work/, fixtures) resolve relative
                // to the workspace root, not the exe dir.
                .set(AssetPlugin {
                    file_path: workspace_root().to_string_lossy().into_owned(),
                    ..default()
                }),
        )
        .insert_resource(ScenePath(path))
        .add_systems(Startup, setup)
        .add_systems(Update, (orbit_camera, screenshot_on_f12, auto_screenshot))
        .run();
}

/// Which GLB to load, from the CLI argument.
#[derive(Resource)]
struct ScenePath(String);

/// Marker for the orbit-controlled camera.
#[derive(Component)]
struct OrbitCamera {
    target: Vec3,
    distance: f32,
    yaw: f32,
    pitch: f32,
}

fn setup(
    mut commands: Commands,
    scene_path: Res<ScenePath>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    asset_server: Res<AssetServer>,
) {
    // Ground reference plane (unit plane, scaled out).
    commands.spawn((
        Mesh3d(meshes.add(Mesh::from(Plane3d::default()))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.25, 0.25, 0.28),
            ..default()
        })),
        Transform::from_xyz(0.0, -0.005, 0.0).with_scale(Vec3::new(40.0, 1.0, 40.0)),
    ));

    // Key light aimed at the origin.
    commands.spawn((
        DirectionalLight::default(),
        Transform::from_xyz(4.0, 8.0, 2.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // Camera orbiting the origin.
    commands.spawn((
        Camera3d::default(),
        OrbitCamera { target: Vec3::ZERO, distance: 4.0, yaw: 0.8, pitch: 0.5 },
    ));

    // GLB scene: `#Scene0` selects the first scene in the file. Spawned
    // immediately; bevy materialises it once the asset loads.
    let asset = format!("{}#Scene0", scene_path.0);
    commands.spawn(WorldAssetRoot(asset_server.load(asset)));
}

fn orbit_camera(
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut query: Query<(&mut Transform, &mut OrbitCamera)>,
) {
    for (mut transform, mut cam) in &mut query {
        // Right-drag orbits; wheel zooms.
        if mouse.pressed(MouseButton::Right) {
            cam.yaw -= motion.delta.x * 0.005;
            cam.pitch = (cam.pitch + motion.delta.y * 0.005).clamp(-1.4, 1.4);
        }
        if scroll.delta.y != 0.0 {
            cam.distance = (cam.distance * (1.0 - 0.1 * scroll.delta.y)).clamp(0.3, 100.0);
        }
        let (pitch_sin, pitch_cos) = cam.pitch.sin_cos();
        let (yaw_sin, yaw_cos) = cam.yaw.sin_cos();
        let offset = Vec3::new(
            pitch_cos * yaw_sin,
            pitch_sin,
            pitch_cos * yaw_cos,
        ) * cam.distance;
        transform.translation = cam.target + offset;
        transform.look_at(cam.target, Vec3::Y);
    }
}

/// Take one screenshot ~1s after startup, once the scene has loaded.
/// Verification for the screenshot pipeline (later: relay to the agent).
fn auto_screenshot(
    mut commands: Commands,
    time: Res<Time>,
    mut elapsed: Local<f32>,
    mut done: Local<bool>,
) {
    *elapsed += time.delta_secs();
    if !*done && *elapsed > 1.0 {
        *done = true;
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk("work/screenshots/shot-000.png"));
    }
}

fn screenshot_on_f12(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mut counter: Local<u32>,
) {
    if keys.just_pressed(KeyCode::F12) {
        *counter += 1;
        let path = format!("work/screenshots/shot-{:03}.png", *counter);
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
    }
}
