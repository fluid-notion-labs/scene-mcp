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

use bevy::app::AppExit;
use bevy_egui::EguiPlugin;

pub mod api;

use api::ApiEvents;
use bevy::render::error_handler::{RenderErrorHandler, RenderErrorPolicy};
use bevy::render::settings::{RenderCreation, WgpuSettings, WgpuFeatures, WgpuLimits};
use bevy::render::RenderPlugin;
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
    // No Vulkan here: the r600 (HD 5770) card has no Vulkan driver, and
    // llvmpipe's Vulkan dies at device creation (cooperativeMatrix). GL 4.6
    // via EGL works, so default to the GL backend. Note: LIBGL_ALWAYS_SOFTWARE
    // in ~/.bashrc forces llvmpipe and must be unset (see zed wrapper there).
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // Safe: main start, no other threads exist yet.
        unsafe { std::env::set_var("WGPU_BACKEND", "gl") };
    }
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "fixtures/sample.glb".to_string());
    // scene-api base: --api flag wins, then SCENE_API_URL, then this
    // checkout's port (8788; the sibling checkout owns 8787).
    let api_base = std::env::args()
        .position(|a| a == "--api")
        .and_then(|i| std::env::args().nth(i + 1))
        .or_else(|| std::env::var("SCENE_API_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:8788".to_string());
    // Screenshot destination; work/ is gitignored scratch.
    std::fs::create_dir_all("work/screenshots").expect("create work/screenshots");

    App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "bevy-viewer".to_string(),
                        // GL backend reports an empty present-mode list; Fifo
                        // is the one mode GL always supports, so set it
                        // explicitly instead of AutoVsync's fallback dance.
                        present_mode: bevy::window::PresentMode::Fifo,
                        ..default()
                    }),
                    ..default()
                })
                // Asset paths (scene files in work/, fixtures) resolve relative
                // to the workspace root, not the exe dir.
                .set(AssetPlugin {
                    file_path: workspace_root().to_string_lossy().into_owned(),
                    ..default()
                })
                .set(RenderPlugin {
                    render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                        // r600 (HD 5770) allows 0 storage buffers in the
                        // VERTEX shader stage, but wgpu reports the stage-
                        // independent GL_MAX_SHADER_STORAGE_BLOCKS (compute),
                        // so bevy picks storage bindings and GL rejects the
                        // pipeline ("Too many vertex shader storage blocks").
                        // Force 0 so bevy uses uniform-buffer bindings instead.
                        // (constrained_limits, not limits: with the default
                        // Functionality priority bevy overwrites limits with
                        // the adapter's.)
                        constrained_limits: Some(WgpuLimits {
                            max_storage_buffers_per_shader_stage: 0,
                            ..Default::default()
                        }),
                        // lavapipe lacks TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
                        // bevy merges options.features into the adapter's set with
                        // |=, so disabled_features would be re-added. Requesting an
                        // empty feature set keeps just the adapter's own features.
                        features: WgpuFeatures::empty(),
                        ..default()
                    })),
                    ..default()
                }),
        )
        .insert_resource(RenderErrorHandler(
            // r600 (HD 5770) GLSL rejects textureGatherOffset on shadow
            // samplers, so SSAO's compute pipelines fail to compile on this
            // GPU. SSAO is cosmetic; ignore its pipeline errors and keep
            // rendering. Quit on any other render error as bevy does by
            // default.
            |error, main_world, _| {
                if error.description.contains("ssao_") {
                    RenderErrorPolicy::Ignore
                } else {
                    main_world.write_message(AppExit::error());
                    RenderErrorPolicy::StopRendering
                }
            },
        ))
        .insert_resource(ScenePath(path))
        .insert_resource(api::spawn(&api_base))
        .insert_resource(ApiEvents::default())
        .add_plugins(EguiPlugin::default())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                orbit_camera,
                screenshot_on_f12,
                auto_screenshot,
                api::poll_api,
                log_api_events,
            ),
        )
        .add_systems(bevy_egui::EguiPrimaryContextPass, hello_egui)
        .run();
}

/// Temporary consumer of API events (replaced by the state module next);
/// keeps the console visible while wiring the client.
fn log_api_events(mut events: ResMut<ApiEvents>) {
    while let Some(ev) = events.0.pop_front() {
        match ev {
            api::ApiEvent::Error(m) => eprintln!("[api] error: {m}"),
            api::ApiEvent::Toast(m) => eprintln!("[api] toast: {m}"),
            api::ApiEvent::ServerUp(up) => {
                eprintln!("[api] server {}", if up { "reachable" } else { "unreachable" })
            }
            api::ApiEvent::Sse(kind) => eprintln!("[api] sse {kind:?}"),
            _ => {}
        }
    }
}

/// Minimal smoke test for the egui/GL stack; replaced by the real UI in
/// the next steps (port of docs from ../scene-mcp/docs/viewer-ui-spec.md).
fn hello_egui(mut contexts: bevy_egui::EguiContexts) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    bevy_egui::egui::Window::new("bevy-viewer")
        .anchor(bevy_egui::egui::Align2::CENTER_TOP, [0.0, 8.0])
        .title_bar(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.colored_label(bevy_egui::egui::Color32::from_rgb(204, 204, 204), "UI port starting…");
        });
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
    mut count: Local<u32>,
) {
    // GLB loading and first-frame shader compilation take a few seconds on
    // this machine, so keep shooting every few seconds instead of once.
    *elapsed += time.delta_secs();
    if *elapsed > 3.0 && *count < 4 {
        *elapsed = 0.0;
        let path = format!("work/screenshots/shot-{:03}.png", *count);
        *count += 1;
        eprintln!("[viewer] auto_screenshot -> {path}");
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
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
