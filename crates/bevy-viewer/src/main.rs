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
//! Controls (nav module; matches the web viewer's three.js feel):
//!   orbit mode (1): left-drag orbit, right-drag pan, wheel zoom
//!   fly (2) / walk (3): click grabs cursor (pointer lock), mouse looks,
//!     WASD + QE move (Shift/Ctrl = 10x boost, Ctrl+scroll = set speed),
//!     Esc releases the cursor
//!   F: focus selection (planned), F12: screenshot to `work/screenshots/`

use bevy::app::AppExit;
use bevy_egui::EguiPlugin;
use smooth_bevy_cameras::Smoother;

pub mod api;
#[cfg(not(target_arch = "wasm32"))]
pub mod api_native;
#[cfg(target_arch = "wasm32")]
pub mod api_web;
#[cfg(not(target_arch = "wasm32"))]
pub mod headless;
#[cfg(target_arch = "wasm32")]
pub mod headless {
    // Web stub: no headless/offscreen mode in the browser, but setup and
    // pick_entity read `Headless` — keep their code identical across targets.
    use bevy::prelude::*;
    #[derive(Resource)]
    pub struct Headless(pub bool);
}
pub mod nav;
pub mod scene;
pub mod state;
pub mod ui;

use api::ApiEvents;
use bevy::camera::primitives::Aabb;
use bevy::render::error_handler::{RenderErrorHandler, RenderErrorPolicy};
use bevy::render::settings::{RenderCreation, WgpuSettings, WgpuFeatures, WgpuLimits};
use bevy::render::RenderPlugin;
#[cfg(not(target_arch = "wasm32"))]
use bevy::core_pipeline::tonemapping::Tonemapping;
#[cfg(not(target_arch = "wasm32"))]
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use bevy::{
    asset::AssetPlugin,
    prelude::*,
    render::renderer::RenderDevice,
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
    // r600 profile (HD 5770: no Vulkan driver, llvmpipe's Vulkan dies at
    // device creation; GL 4.6 via EGL works) is OPT-IN so main stays
    // portable: set SCENE_VIEWER_R600=1 machine-locally, e.g. via
    // [env] in an untracked .cargo/config.toml. See docs/bevy-viewer.md.
    let r600 = std::env::var_os("SCENE_VIEWER_R600").is_some();
    if r600 && std::env::var_os("WGPU_BACKEND").is_none() {
        // Default to the GL backend. LIBGL_ALWAYS_SOFTWARE in ~/.bashrc
        // forces llvmpipe and must be unset on this machine (see zed
        // wrapper there). Safe: main start, no other threads exist yet.
        unsafe { std::env::set_var("WGPU_BACKEND", "gl") };
    }
    // Flags: --headless (no window, offscreen render target), --api <url.
    // Everything else that isn't a flag is the scene path (a GLB file or
    // an http(s) URL served by scene-api).
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(not(target_arch = "wasm32"))]
    let headless = args.iter().any(|a| a == "--headless");
    #[cfg(target_arch = "wasm32")]
    let headless = false;
    let api_base = args
        .iter()
        .position(|a| a == "--api")
        .and_then(|i| args.get(i + 1))
        .map(String::clone)
        .or_else(|| std::env::var("SCENE_API_URL").ok());
    // Web: same-origin by default — the viewer is served by scene-api
    // itself, so /api/... needs no host override. (A ?api= query param
    // could override later.)
    // Native: discover the port scene-api in this checkout actually
    // bound (.scene-api-port, written by the scene-ports crate), so the
    // viewer follows the derived port without a --api flag.
    #[cfg(not(target_arch = "wasm32"))]
    let api_base = api_base.unwrap_or_else(|| {
        scene_ports::read_saved_port()
            .map(|port| format!("http://127.0.0.1:{port}"))
            .unwrap_or_else(|| "http://127.0.0.1:8790".to_string())
    });
    #[cfg(target_arch = "wasm32")]
    let api_base = api_base.unwrap_or_else(|| {
        web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .unwrap_or_else(|| "http://127.0.0.1:8790".to_string())
    });
    // Web has no CLI args: ScenePath stays empty and setup() skips the
    // initial fixture load — the model comes from initial_fetch's
    // FetchModel("/api/scene.glb") into the memory asset source instead.
    #[cfg(target_arch = "wasm32")]
    let path = String::new();
    #[cfg(not(target_arch = "wasm32"))]
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| "fixtures/sample.glb".to_string());
    // Screenshot destination; work/ is gitignored scratch. Web: no local
    // filesystem — screenshots are disabled (no disk to save to).
    #[cfg(not(target_arch = "wasm32"))]
    std::fs::create_dir_all("work/screenshots").expect("create work/screenshots");
    #[cfg(target_arch = "wasm32")]
    console_error_panic_hook::set_once();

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
                        // Web: winit stamps inline px styles on the canvas
                        // (default resolution), which beats the stylesheet's
                        // 100vw/100vh. fit_canvas_to_parent re-stamps inline
                        // 100%/100% afterwards, so the canvas fills the page.
                        fit_canvas_to_parent: true,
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
                        // r600 profile only: the HD 5770 allows 0 storage
                        // buffers in the VERTEX shader stage, but wgpu reports
                        // the stage-independent GL_MAX_SHADER_STORAGE_BLOCKS
                        // (compute), so bevy picks storage bindings and GL
                        // rejects the pipeline ("Too many vertex shader storage
                        // blocks"). Force 0 so bevy uses uniform-buffer
                        // bindings instead. (constrained_limits, not limits:
                        // with the default Functionality priority bevy
                        // overwrites limits with the adapter's.)
                        constrained_limits: r600.then(|| WgpuLimits {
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
    // Web: register the in-memory asset source BEFORE the AssetPlugin —
    // downloaded GLBs are inserted here instead of the work/ cache.
    // (register_asset_source is a no-op after AssetPlugin has built its
    // sources.) See docs/architecture-bevy-renderer.
    #[cfg(target_arch = "wasm32")]
    {
        use bevy::asset::io::memory::MemoryAssetReader;
        use bevy::asset::io::AssetSourceBuilder;
        let root = scene::memory_dir();
        app.register_asset_source(
            "memory",
            AssetSourceBuilder::new(move || {
                Box::new(MemoryAssetReader { root: root.clone() })
            }),
        );
    }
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
        // Navigation: NavAction bindings + NavMode switching (N2). The rig
        // (LookTransform/Smoother) replaces orbit_camera in N3.
        .add_plugins(nav::NavPlugin)
        // Dev aid for the UI port: shared bevy_egui 0.40 (pinned in Cargo.toml).
        .init_resource::<InspectorOpen>()
        .add_plugins(
            bevy_inspector_egui::quick::WorldInspectorPlugin::new()
                .run_if(inspector_visible),
        )
        .add_systems(
            Startup,
            (state::load_persist, scene::setup_scene, setup, state::initial_fetch).chain(),
        )
        .add_systems(
            Update,
            (
                // orbit_camera replaced by the nav rig (nav::orbit_global).
                #[cfg(not(target_arch = "wasm32"))]
                screenshot_on_f12,
                #[cfg(not(target_arch = "wasm32"))]
                auto_screenshot,
                #[cfg(target_arch = "wasm32")]
                api::dispatch_requests,
                pick_entity,
                api::poll_api,
                state::process_api_events,
                state::transform_debounce,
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
        .add_systems(Update, (ui::apply_style, toggle_inspector))
        .add_systems(Update, ui::apply_light_settings);

    #[cfg(not(target_arch = "wasm32"))]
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

/// World inspector visibility (bevy-inspector-egui). Hidden by default;
/// toggled with `I` — it covers the whole screen when open.
#[derive(Resource, Default)]
struct InspectorOpen(bool);

fn inspector_visible(open: Res<InspectorOpen>) -> bool {
    open.0
}

fn toggle_inspector(
    keys: Res<ButtonInput<KeyCode>>,
    mut open: ResMut<InspectorOpen>,
    mut app: ResMut<state::App>,
) {
    if keys.just_pressed(KeyCode::KeyI) {
        open.0 = !open.0;
        app.toasts
            .push((if open.0 { "world inspector on (I)" } else { "world inspector off" }.to_string(), 2.0));
    }
}

// (The old OrbitCamera yaw/pitch component was replaced by the
// navigation rig in N3: nav::NavCamera marker + LookTransform + Smoother.
// Spherical orbit math degenerating at the poles is gone with it.)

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
    // Web: headless rendering is compiled out; keep the native signature
    // without unused warnings.
    #[cfg(target_arch = "wasm32")]
    let _ = (&mut images, &render_device);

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

    // Navigation-rig camera orbiting the origin (LookTransform + Smoother;
    // controls in nav::orbit_global).
    let (look, tfm) = nav::initial_look_transform();
    if headless.0 {
        // Render into the offscreen target instead of a window.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (target, copier) = headless::make_render_target(&mut images, &render_device);
            commands.spawn((
                Camera3d::default(),
                nav::NavCamera,
                look,
                tfm,
                Smoother::new(0.85),
                target,
                Tonemapping::None, // bypass (this fork has no Linear variant)
            ));
            commands.spawn(copier);
        }
    } else {
        commands.spawn((
            Camera3d::default(),
            nav::NavCamera,
            look,
            tfm,
            Smoother::new(0.85),
        ));
    }

    // GLB scene: `#Scene0` selects the first scene in the file. Spawned
    // immediately; bevy materialises it once the asset loads. Empty on
    // web (no CLI): the model arrives via initial_fetch → memory source.
    if !scene_path.0.is_empty() {
        let asset = format!("{}#Scene0", scene_path.0);
        commands.spawn(WorldAssetRoot(asset_server.load(asset)));
    }
}

// (orbit_camera removed — nav::orbit_global drives the rig.)

/// Take one screenshot ~1s after startup, once the scene has loaded.
/// Verification for the screenshot pipeline (later: relay to the agent).
/// Web: disabled — no local disk to save to; a fetch-based upload path is
/// future work (docs/architecture-bevy-renderer).
#[cfg(not(target_arch = "wasm32"))]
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

/// Web: disabled — no local disk; see auto_screenshot note.
#[cfg(not(target_arch = "wasm32"))]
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
    camera_q: Query<(&Camera, &GlobalTransform), With<nav::NavCamera>>,
    targets: Query<(Entity, &Aabb, &GlobalTransform)>,
    nodes: Query<(Entity, &scene::SceneNodeId)>,
    parents: Query<&ChildOf>,
    headless: Res<headless::Headless>,
    mut egui: bevy_egui::EguiContexts,
    mut app: ResMut<state::App>,
    // Click-vs-drag disambiguation: left-drag orbits (like the web viewer), so
    // only a press+release that barely moved selects. Also don't pick when
    // the press started over egui UI.
    mut press: Local<Option<(Vec2, bool)>>,
) {
    if headless.0 {
        return;
    }
    let Ok(window) = q_window.single() else { return };
    if mouse.just_pressed(MouseButton::Left) {
        let over_ui = egui
            .ctx_mut()
            .map(|ctx| ctx.egui_wants_pointer_input())
            .unwrap_or(false);
        *press = window.cursor_position().map(|p| (p, over_ui));
        return;
    }
    if !mouse.just_released(MouseButton::Left) {
        return;
    }
    let Some((start, over_ui)) = *press else { return };
    *press = None;
    if over_ui {
        return;
    }
    let Some(cursor) = window.cursor_position() else { return };
    if (cursor - start).length() > 6.0 {
        return; // it was a drag (orbit), not a click
    }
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
        // Select the owning scene node (picked mesh children are just
        // primitives under it); fall back to the hit entity itself.
        let owner = state::resolve_node_target(entity, &nodes, &parents).unwrap_or(entity);
        app.selected = Some(owner);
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
