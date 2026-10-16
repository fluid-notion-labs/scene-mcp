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
pub mod headless;
pub mod scene;
pub mod state;
pub mod ui;

use api::ApiEvents;
use bevy::camera::primitives::Aabb;
use bevy::render::error_handler::{RenderErrorHandler, RenderErrorPolicy};
use bevy::render::settings::{RenderCreation, WgpuSettings, WgpuFeatures, WgpuLimits};
use bevy::render::RenderPlugin;
use bevy::{
    asset::AssetPlugin,
    core_pipeline::tonemapping::Tonemapping,
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
    render::renderer::RenderDevice,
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

/// Whether the bevy-inspector-egui World Inspector window is open
/// (F9 toggles; closed by default so it doesn't cover the UI).
#[derive(Resource)]
struct InspectorOpen(bool);

/// F9 press flips the World Inspector.
fn toggle_inspector(mut open: ResMut<InspectorOpen>, keys: Res<ButtonInput<KeyCode>>) {
    if keys.just_pressed(KeyCode::F9) {
        open.0 = !open.0;
    }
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
    // Flags: --headless (no window, offscreen render target), --api <url.
    // Everything else that isn't a flag is the scene path (a GLB file or
    // an http(s) URL served by scene-api).
    let args: Vec<String> = std::env::args().skip(1).collect();
    let headless = args.iter().any(|a| a == "--headless");
    let api_base = args
        .iter()
        .position(|a| a == "--api")
        .and_then(|i| args.get(i + 1))
        .map(String::clone)
        .or_else(|| std::env::var("SCENE_API_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:8788".to_string());
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| "fixtures/sample.glb".to_string());
    // Screenshot destination; work/ is gitignored scratch.
    std::fs::create_dir_all("work/screenshots").expect("create work/screenshots");

    let default_plugins = DefaultPlugins
        .set(WindowPlugin {
                    primary_window: if headless {
                        None
                    } else {
                        Some(Window {
                        title: "bevy-viewer".to_string(),
                        // GL backend reports an empty present-mode list; Fifo
                        // is the one mode GL always supports, so set it
                        // explicitly instead of AutoVsync's fallback dance.
                        present_mode: bevy::window::PresentMode::Fifo,
                        ..default()
                    })
                    },
                    // Don't exit for having no windows in headless mode.
                    exit_condition: if headless {
                        bevy::window::ExitCondition::DontExit
                    } else {
                        bevy::window::ExitCondition::OnAllClosed
                    },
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
    });
    // WinitPlugin is replaced by the ScheduleRunnerPlugin in headless
    // mode (it drives the loop through window events).
    let default_plugins = if headless {
        default_plugins.disable::<bevy::winit::WinitPlugin>()
    } else {
        default_plugins
    };

    let mut app = App::new();
    app.add_plugins(default_plugins)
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
        .insert_resource(headless::Headless(headless))
        .insert_resource(ScenePath(path))
        .insert_resource(api::spawn(&api_base))
        .insert_resource(ApiEvents::default())
        .insert_resource(state::App::default())
        .insert_resource(state::PendingUploads::default())
        .add_message::<scene::LoadModel>()
        .add_plugins(EguiPlugin::default())
        // Dev aid: World Inspector, closed by default — F9 toggles it
        // (it used to open on startup and cover the overview panel).
        .insert_resource(InspectorOpen(false))
        .add_plugins(
            bevy_inspector_egui::quick::WorldInspectorPlugin::new()
                .run_if(|open: Res<InspectorOpen>| open.0),
        )
        .add_systems(Update, toggle_inspector)
        .add_systems(
            Startup,
            (state::load_persist, scene::setup_scene, setup, state::initial_fetch).chain(),
        )
        .add_systems(
            Update,
            (
                orbit_camera,
                screenshot_on_f12,
                auto_screenshot,
                pick_entity,
                api::poll_api,
                state::process_api_events,
                state::save_persist,
                state::tick_toasts,
                state::poll_uploads,
                scene::handle_load_model,
                scene::await_scene,
            ),
        )
        .add_systems(
            bevy_egui::EguiPrimaryContextPass,
            (
                ui::top_bar,
                ui::overview_panel,
                ui::status_line,
                ui::toasts_ui,
                ui::info_card,
                ui::handle_dropped_files,
            )
                .chain(),
        )
        .add_systems(Update, ui::apply_light_settings);

    if headless {
        // No winit: ScheduleRunnerPlugin provides the app runner.
        app.add_plugins((
            headless::HeadlessPlugin,
            headless::runner_plugin(),
        ));
    }
    app.run();
}

/// Which GLB to load, from the CLI argument.
#[derive(Resource)]
struct ScenePath(String);

/// Marker for the orbit-controlled camera.
#[derive(Component)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
}

fn setup(
    mut commands: Commands,
    scene_path: Res<ScenePath>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    asset_server: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
    render_device: Res<RenderDevice>,
    headless: Res<headless::Headless>,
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
    if headless.0 {
        // Render into the offscreen target instead of a window.
        let (target, copier) = headless::make_render_target(&mut images, &render_device);
        commands.spawn((
            Camera3d::default(),
            OrbitCamera { target: Vec3::ZERO, distance: 4.0, yaw: 0.8, pitch: 0.5 },
            target,
            Tonemapping::None, // bypass (this fork has no Linear variant)
        ));
        commands.spawn(copier);
    } else {
        commands.spawn((
            Camera3d::default(),
            OrbitCamera { target: Vec3::ZERO, distance: 4.0, yaw: 0.8, pitch: 0.5 },
        ));
    }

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
    headless: Res<headless::Headless>,
    mut shot: Option<ResMut<headless::ShotRequest>>,
    mut pending: ResMut<state::PendingUploads>,
) {
    // GLB loading and first-frame shader compilation take a few seconds on
    // this machine, so keep shooting every few seconds instead of once.
    *elapsed += time.delta_secs();
    if *elapsed > 3.0 && *count < 4 {
        *elapsed = 0.0;
        let path = format!("work/screenshots/shot-{:03}.png", *count);
        *count += 1;
        pending.0.push(path.clone());
        if headless.0 {
            // Offscreen target: the readback plugin saves the next frame.
            eprintln!("[viewer] auto_screenshot -> {path}");
            if let Some(ref mut s) = shot {
                s.0 = Some(path);
            }
        } else {
            eprintln!("[viewer] auto_screenshot -> {path}");
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
        }
    }
    // Headless mode: once the last auto shot is queued and processed
    // (readback completed + uploaded), exit so the process doesn't spin
    // forever at 60 fps.
    if headless.0 && *count >= 4 {
        let shot_done = shot.as_ref().map_or(true, |s| s.0.is_none());
        if shot_done && pending.0.is_empty() {
            commands.write_message(AppExit::Success);
        }
    }
}

fn screenshot_on_f12(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mut counter: Local<u32>,
    headless: Res<headless::Headless>,
    mut pending: ResMut<state::PendingUploads>,
) {
    if !headless.0 && keys.just_pressed(KeyCode::F12) {
        *counter += 1;
        let path = format!("work/screenshots/shot-{:03}.png", *counter);
        pending.0.push(path.clone());
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
    }
}

// --- M-B2: raycast pick --------------------------------------------------

/// Left-click on a 3D mesh sets `app.selected` (mirrors outliner click).
fn pick_entity(
    mouse: Res<ButtonInput<MouseButton>>,
    q_window: Query<&Window>,
    camera_q: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    targets: Query<(Entity, &Aabb, &GlobalTransform)>,
    headless: Res<headless::Headless>,
    mut app: ResMut<state::App>,
) {
    if headless.0 || !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    let Ok(window) = q_window.single() else { return };
    let Some(cursor) = window.cursor_position() else { return };
    let Ok((camera, cam_transform)) = camera_q.single() else { return };
    let Ok(ray) = camera.viewport_to_world(cam_transform, cursor) else { return };
    let ray_origin = ray.origin;
    let ray_dir = Vec3::from(ray.direction);

    let mut best: Option<(Entity, f32)> = None;
    for (entity, aabb, gt) in &targets {
        let center: Vec3 = gt.transform_point(aabb.center.into());
        let he = Vec3::from(aabb.half_extents) * gt.scale();
        let min = center - he;
        let max = center + he;
        if let Some(t) = ray_aabb_intersection(ray_origin, ray_dir, min, max) {
            if best.map_or(true, |(_, bt)| t < bt) {
                best = Some((entity, t));
            }
        }
    }
    if let Some((entity, _)) = best {
        app.selected = Some(entity);
    }
}

/// Slab method for ray vs AABB.
fn ray_aabb_intersection(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<f32> {
    let mut tmin = 0.0f32;
    let mut tmax = f32::INFINITY;
    for i in 0..3 {
        let d = dir[i];
        if d.abs() < f32::EPSILON {
            if origin[i] < min[i] || origin[i] > max[i] {
                return None;
            }
            continue;
        }
        let inv_d = 1.0 / d;
        let mut t0 = (min[i] - origin[i]) * inv_d;
        let mut t1 = (max[i] - origin[i]) * inv_d;
        if inv_d < 0.0 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmin > tmax {
            return None;
        }
    }
    if tmin > 0.0 { Some(tmin) } else { None }
}
