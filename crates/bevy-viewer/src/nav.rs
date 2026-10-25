//! Navigation actions, modes, and input bindings (N2).
//!
//! - [`NavAction`]: leafwing action enum — all bindings in one place
//!   ([`input_map`]).
//! - [`NavMode`]: which rig behaviour is active. OrbitGlobal is the
//!   default; selection-driven orbit focus (`orbit_focus`) gives the
//!   "orbit around object" behaviour of the old OrbitObject plan: click
//!   to select, the pivot glides to the object, F frames it.
//! - Mode switching: keys 1/2/3. The camera rig itself is N3
//!   (smooth-bevy-cameras LookTransform + Smoother).
//!
//! Gating: when egui wants keyboard input (text field focused), nav keys
//! are ignored so typing in the UI doesn't switch modes.

use bevy::prelude::*;
use bevy_egui::EguiContexts;
use leafwing_input_manager::prelude::*;
use smooth_bevy_cameras::{LookTransform, LookTransformPlugin};
use bevy::camera::primitives::Aabb;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};

/// Marker for the navigation-rig camera (replaces the old OrbitCamera
/// yaw/pitch component, whose spherical math degenerates near the poles).
/// The camera carries `LookTransform` (eye/target look-at — no gimbal
/// lock with a clamped pitch) plus `Smoother` for exponential damping.
#[derive(Component)]
pub struct NavCamera;

/// Initial camera pose shared by spawn sites.
pub fn initial_look_transform() -> (LookTransform, Transform) {
    let (yaw, pitch, distance): (f32, f32, f32) = (0.8, 0.5, 4.0);
    let offset = Vec3::new(pitch.cos() * yaw.sin(), pitch.sin(), pitch.cos() * yaw.cos()) * distance;
    (
        LookTransform::new(Vec3::ZERO + offset, Vec3::ZERO, Vec3::Y),
        Transform::from_translation(offset).looking_at(Vec3::ZERO, Vec3::Y),
    )
}

/// One-time fixes when the mode changes: normalise the look-ahead distance
/// (orbit leaves an arbitrary eye↔target distance) and snap the walk eye
/// to standing height.
fn mode_enter(
    mode: Res<NavMode>,
    ground: Res<GroundY>,
    mut cameras: Query<&mut LookTransform, With<NavCamera>>,
    mut prev: Local<Option<NavMode>>,
) {
    if *prev == Some(*mode) {
        return;
    }
    *prev = Some(*mode);
    let Ok(mut look) = cameras.single_mut() else { return };
    let dir = (look.target - look.eye).normalize_or(Vec3::NEG_Z);
    if *mode == NavMode::Walk {
        look.eye.y = ground.0 + WALK_EYE_HEIGHT;
    }
    look.target = look.eye + dir * LOOK_AHEAD;
}

/// Pointer lock (cursor grab) for the free modes: click the canvas to
/// grab, mouse movement then looks around (no button held), Esc releases
/// (native: we handle Esc; web: the browser exits lock itself and we
/// follow its reported state). Mode switch to orbit also releases.
pub fn free_move(
    mode: Res<NavMode>,
    ground: Res<GroundY>,
    time: Res<Time>,
    persist: Res<crate::state::Persist>,
    actions: Query<&ActionState<NavAction>>,
    motion: Res<AccumulatedMouseMotion>,
    mouse: Res<ButtonInput<MouseButton>>,
    // Esc-to-release is native-only (web: the browser handles Esc itself).
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
    keys: Res<ButtonInput<KeyCode>>,
    mut cursor: Query<&mut bevy::window::CursorOptions, With<bevy::window::PrimaryWindow>>,
    mut cameras: Query<&mut LookTransform, With<NavCamera>>,
    mut egui: EguiContexts,
    mut native_locked: Local<bool>,
) {
    if *mode == NavMode::OrbitGlobal {
        // Leaving free modes: always release the grab.
        if *native_locked {
            *native_locked = false;
            release_grab(&mut cursor);
        }
        return;
    }
    let locked = locked_now(&cursor, &mut native_locked);
    let egui_wants = egui
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_pointer_input() || ctx.egui_wants_keyboard_input())
        .unwrap_or(false);

    // Grab on click (not over UI); Esc releases on native.
    if !locked && mouse.just_pressed(MouseButton::Left) && !egui_wants {
        request_grab(&mut cursor);
        *native_locked = true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if keys.just_pressed(KeyCode::Escape) {
        *native_locked = false;
        release_grab(&mut cursor);
    }
    // Web: the browser can exit lock at any time (Esc); resync cursor
    // visibility from the reported state.
    #[cfg(target_arch = "wasm32")]
    if let Ok(mut c) = cursor.single_mut() {
        if c.visible == locked {
            c.visible = !locked;
        }
    }

    let Ok(actions) = actions.single() else { return };
    let Ok(mut look) = cameras.single_mut() else { return };
    let fly = *mode == NavMode::Fly;
    let boost = if actions.pressed(&NavAction::Boost) { 10.0 } else { 1.0 };

    // --- mouse look: only while the cursor is grabbed; movement rotates
    // the view (pitch clamped ±89° so look-at never degenerates).
    if locked && motion.delta != Vec2::ZERO {
        let mut dir = (look.target - look.eye).normalize_or(Vec3::NEG_Z);
        // With atan2(z,x) yaw, increasing yaw turns the view right and
        // increasing pitch looks up — so mouse right/down map to +yaw/-pitch.
        let yaw = dir.z.atan2(dir.x) + motion.delta.x * 0.005;
        let pitch = (dir.y.asin() - motion.delta.y * 0.005).clamp(-1.5533, 1.5533);
        dir = Vec3::new(
            pitch.cos() * yaw.cos(),
            pitch.sin(),
            pitch.cos() * yaw.sin(),
        );
        look.target = look.eye + dir * LOOK_AHEAD;
    }

    // --- translation
    let mut wish = Vec3::ZERO;
    if actions.pressed(&NavAction::Forward) {
        wish += Vec3::NEG_Z;
    }
    if actions.pressed(&NavAction::Backward) {
        wish += Vec3::Z;
    }
    if actions.pressed(&NavAction::Left) {
        wish += Vec3::NEG_X;
    }
    if actions.pressed(&NavAction::Right) {
        wish += Vec3::X;
    }
    if fly {
        if actions.pressed(&NavAction::Up) {
            wish += Vec3::Y;
        }
        if actions.pressed(&NavAction::Down) {
            wish += Vec3::NEG_Y;
        }
    }
    if wish == Vec3::ZERO {
        return;
    }
    let dir = (look.target - look.eye).normalize_or(Vec3::NEG_Z);
    // Fly: move along the full view direction; Walk: flatten to horizontal.
    let forward = if fly {
        dir
    } else {
        Vec3::new(dir.x, 0.0, dir.z).normalize_or(Vec3::NEG_Z)
    };
    let right = forward.cross(Vec3::Y).normalize_or(Vec3::X);
    let speed = (if fly { persist.data.fly_speed } else { persist.data.walk_speed }) * boost;
    let dt = speed * time.delta_secs();
    // wish.z: -1 forward, +1 back; wish.x: ±strafe; wish.y: ±vertical (fly).
    let mut step = forward * (-wish.z) + right * wish.x;
    if fly {
        step += Vec3::Y * wish.y;
    }
    let step = step * dt;
    look.eye += step;
    look.target += step;

    // --- walk constraints
    if !fly {
        look.eye.y = ground.0 + WALK_EYE_HEIGHT;
        // Keep the target at LOOK_AHEAD along the view direction after the
        // height clamp so the view direction doesn't distort over time.
        let dir = (look.target - look.eye).normalize_or(Vec3::NEG_Z);
        look.target = look.eye + dir * LOOK_AHEAD;
    }
}

/// Baseline speed adjustment: Ctrl+scroll (Boost pressed + wheel) scales
/// the current mode's speed multiplicatively; persisted with settings.
fn adjust_speeds(
    mode: Res<NavMode>,
    mut persist: ResMut<crate::state::Persist>,
    actions: Query<&ActionState<NavAction>>,
    scroll: Res<AccumulatedMouseScroll>,
) {
    if scroll.delta.y == 0.0 {
        return;
    }
    let Ok(actions) = actions.single() else { return };
    if !actions.pressed(&NavAction::Boost) {
        return;
    }
    let factor = 1.1f32.powf(scroll.delta.y);
    let is_walk = *mode == NavMode::Walk;
    let field = if is_walk {
        &mut persist.data.walk_speed
    } else {
        &mut persist.data.fly_speed
    };
    *field = (*field * factor).clamp(0.25, 100.0);
    let new_speed = *field;
    persist.mark_dirty();
    info!("[nav] {} speed -> {:.1} m/s", if is_walk { "walk" } else { "fly" }, new_speed);
}

// --- pointer lock helpers -------------------------------------------------

/// Whether the cursor is currently grabbed. Web: the browser is the source
/// of truth (it exits lock on Esc). Native: we track it.
fn locked_now(
    _cursor: &Query<&mut bevy::window::CursorOptions, With<bevy::window::PrimaryWindow>>,
    native_locked: &mut Local<bool>,
) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let locked = web_sys::window()
            .and_then(|w| w.document())
            .map(|d| d.pointer_lock_element().is_some())
            .unwrap_or(false);
        **native_locked = locked;
        return locked;
    }
    #[cfg(not(target_arch = "wasm32"))]
    **native_locked
}

fn request_grab(cursor: &mut Query<&mut bevy::window::CursorOptions, With<bevy::window::PrimaryWindow>>) {
    if let Ok(mut c) = cursor.single_mut() {
        c.grab_mode = bevy::window::CursorGrabMode::Locked;
        c.visible = false;
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        if let Ok(Some(canvas)) = doc.query_selector("canvas") {
            let _ = canvas.request_pointer_lock();
        }
    }
}

fn release_grab(cursor: &mut Query<&mut bevy::window::CursorOptions, With<bevy::window::PrimaryWindow>>) {
    if let Ok(mut c) = cursor.single_mut() {
        c.grab_mode = bevy::window::CursorGrabMode::None;
        c.visible = true;
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
        doc.exit_pointer_lock();
    }
}

/// Orbit-global control: right-drag orbits around the LookTransform target
/// (pitch clamped to ±89° — the gimbal-lock fix), middle-drag pans both eye
/// and target in the camera plane, wheel zooms along the view axis.
/// The Smoother component turns each jump into an exponential glide.
pub fn orbit_global(
    mode: Res<NavMode>,
    actions: Query<&ActionState<NavAction>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut cameras: Query<&mut LookTransform, With<NavCamera>>,
    mut egui: EguiContexts,
    mut dragging: Local<bool>,
) {
    if *mode != NavMode::OrbitGlobal {
        return;
    }
    let egui_wants_pointer = egui
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_pointer_input() || ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    let Ok(actions) = actions.single() else { return };
    let orbiting = actions.pressed(&NavAction::Orbit);
    let panning = actions.pressed(&NavAction::Pan);
    let starting = actions.just_pressed(&NavAction::Orbit) || actions.just_pressed(&NavAction::Pan);
    let any_drag = orbiting || panning;

    // Drag latch: once a drag has started over the canvas, keep going even
    // if the pointer crosses an egui panel mid-drag (that was the
    // "orbit sometimes stops working" bug). A drag can only START when the
    // pointer is over the canvas.
    if starting {
        if egui_wants_pointer {
            return;
        }
        *dragging = true;
    }
    if !any_drag {
        *dragging = false;
    }
    if !*dragging && egui_wants_pointer {
        return;
    }
    if !any_drag && scroll.delta.y == 0.0 {
        return;
    }
    for mut look in &mut cameras {
        if panning {
            // Pan in the camera plane, scaled by distance so speed feels
            // constant across zoom levels.
            let offset = look.eye - look.target;
            let dist = offset.length().max(0.001);
            let fwd = -offset / dist;
            let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
            let up = right.cross(fwd);
            let speed = dist * 0.0015;
            let shift = -right * (motion.delta.x * speed) + up * (motion.delta.y * speed);
            look.target += shift;
            look.eye += shift;
        }
        if orbiting {
            let offset = look.eye - look.target;
            let dist = offset.length().max(0.001);
            let dir = offset / dist;
            // Spherical decompose → adjust → recompose. atan2 keeps yaw
            // unbounded; pitch clamps just short of ±90°, where look-at
            // with an up vector degenerates (the old camera's gimbal lock).
            // Orbit uses three.js' grab-the-scene metaphor: drag right and
            // the scene follows your hand (camera turns left). FPS modes use
            // the opposite (see free_move).
            let yaw = dir.z.atan2(dir.x) - motion.delta.x * 0.005;
            // ±85° (was ±89°): 89 already looked locked-up near vertical
            // because the Y-up look-at degenerates as the view steepens —
            // the "gimbal-lock type thing". 85° keeps a safe margin.
            let pitch = (dir
                .y
                .asin() + motion.delta.y * 0.005)
                .clamp(-1.4835, 1.4835); // ±85°
            look.eye = look.target
                + Vec3::new(
                    pitch.cos() * yaw.cos(),
                    pitch.sin(),
                    pitch.cos() * yaw.sin(),
                ) * dist;
        }
        if scroll.delta.y != 0.0 {
            let offset = look.eye - look.target;
            // Gentle zoom: ~3% per wheel notch (was 10% — too coarse; user
            // ask 2026-10-25 "about 1/3 of the zoom"). The Smoother turns
            // each step into an exponential glide, so small steps read as
            // eased. Wide scenes (farms, terrain) still reach the 5 km cap.
            let dist = (offset.length() * (1.0 - 0.033 * scroll.delta.y)).clamp(0.3, 5000.0);
            look.eye = look.target + offset.normalize_or(Vec3::Z) * dist;
        }
    }
}

/// Selection-driven orbit focus (N5's "OrbitObject", as one system):
/// when the selection changes in orbit mode, the orbit pivot glides to
/// the selected object's centre (keep eye — you keep your viewpoint,
/// just start circling the thing you clicked). F (FocusSelected) also
/// frames the object: eye moves to 2.5× its radius along the current
/// view direction. Clicking empty space keeps the last pivot.
fn orbit_focus(
    mode: Res<NavMode>,
    actions: Query<&ActionState<NavAction>>,
    app: Res<crate::state::App>,
    mut cameras: Query<&mut LookTransform, With<NavCamera>>,
    children: Query<&Children>,
    transforms: Query<&GlobalTransform>,
    aabbs: Query<&Aabb>,
    mut egui: EguiContexts,
    mut prev: Local<Option<Entity>>,
) {
    let Ok(mut look) = cameras.single_mut() else { return };
    let changed = *prev != app.selected;
    *prev = app.selected;
    let Ok(actions) = actions.single() else { return };
    let egui_wants_keys = egui
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    let focus_pressed = !egui_wants_keys && actions.just_pressed(&NavAction::FocusSelected);
    if *mode != NavMode::OrbitGlobal || (!changed && !focus_pressed) {
        return;
    }
    let Some(sel) = app.selected else { return };
    let Some((min, max)) =
        crate::scene::scene_bounds(sel, &children, &transforms, &aabbs)
    else {
        return;
    };
    let center = (min + max) * 0.5;
    let radius = (max - min).length() * 0.5;
    if changed {
        look.target = center;
    }
    if focus_pressed {
        // Frame it: keep the view direction, distance sized to the object
        // (clamped to the zoom floor/ceiling so it never goes silly).
        let dir = (look.eye - look.target).normalize_or(Vec3::Z);
        let dist = (radius * 2.5).clamp(0.5, 5000.0);
        look.target = center;
        look.eye = center + dir * dist;
    }
}

/// All navigation actions. Bindings live in [`input_map`]; per-mode action
/// gating comes with the rig (N3+).
#[derive(Actionlike, PartialEq, Eq, Hash, Clone, Copy, Debug, Reflect)]
pub enum NavAction {
    // --- mode switching (always active) ---
    SelectOrbitMode,
    SelectFlyMode,
    SelectWalkMode,
    // --- orbit (OrbitGlobal / OrbitObject) ---
    Orbit,
    Pan,
    // --- fly / walk translation ---
    Forward,
    Backward,
    Left,
    Right,
    Up,
    Down,
    // --- misc ---
    /// Frame the current selection (N5).
    FocusSelected,
    /// Sprint modifier: Shift or Ctrl held → 10× movement speed. Ctrl is
    /// bound as asked, but browsers reserve Ctrl+W (close tab) — on web
    /// Shift is the safe habitual boost.
    Boost,
}

/// Default key/mouse bindings. One place to change them (later: leafwing's
/// runtime rebinding / a settings UI).
fn input_map() -> InputMap<NavAction> {
    let mut map = InputMap::new([
        (NavAction::SelectOrbitMode, KeyCode::Digit1),
        (NavAction::SelectFlyMode, KeyCode::Digit2),
        (NavAction::SelectWalkMode, KeyCode::Digit3),
        (NavAction::FocusSelected, KeyCode::KeyF),
        // Fly / walk translation.
        (NavAction::Forward, KeyCode::KeyW),
        (NavAction::Backward, KeyCode::KeyS),
        (NavAction::Left, KeyCode::KeyA),
        (NavAction::Right, KeyCode::KeyD),
        (NavAction::Up, KeyCode::KeyE),
        (NavAction::Down, KeyCode::KeyQ),
    ]);
    // Mouse: match the web viewer's three.js OrbitControls — left-drag orbit,
    // right-drag pan (the browser context menu is suppressed in
    // web/index.html). Wheel zoom is handled by the rig via MouseWheel.
    // Left-click (press+release without movement) still picks — see
    // pick_entity's movement threshold.
    map.insert(NavAction::Orbit, MouseButton::Left);
    map.insert(NavAction::Pan, MouseButton::Right);
    // Sprint modifier (both, so either works; see Boost doc).
    map.insert(NavAction::Boost, KeyCode::ShiftLeft);
    map.insert(NavAction::Boost, KeyCode::ControlLeft);
    map
}

/// The active navigation mode.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub enum NavMode {
    /// Orbit around the scene focus point (default).
    #[default]
    OrbitGlobal,
    /// Free 6-DoF flight (WASD moves along the view, QE vertical,
    /// right-drag mouse look).
    Fly,
    /// Ground-constrained walking: horizontal WASD, fixed eye height,
    /// right-drag mouse look with clamped pitch.
    Walk,
}

/// Distance from eye to the LookTransform target in free modes (fly/walk
/// use the target purely as a look-direction carrier).
const LOOK_AHEAD: f32 = 5.0;
/// Walk eye height above the ground plane, metres.
const WALK_EYE_HEIGHT: f32 = 1.7;

/// Highest solid surface under the scene (min y across all scene AABBs,
/// world space). Walk clamps the eye to this + WALK_EYE_HEIGHT.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct GroundY(pub f32);

/// Track the lowest world-space surface y across loaded scene AABBs.
/// (Aabb is local-space; lifted by the entity's GlobalTransform.)
pub fn update_ground(
    mut ground: ResMut<GroundY>,
    pieces: Query<(&Aabb, &GlobalTransform)>,
) {
    let mut best = f32::MAX;
    for (aabb, tf) in &pieces {
        let y = tf.translation().y + aabb.min().y * tf.scale().max_element().max(0.0);
        best = best.min(y);
    }
    if best.is_finite() {
        ground.0 = best;
    }
}

pub struct NavPlugin;

impl Plugin for NavPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NavMode>()
            .init_resource::<GroundY>()
            .add_plugins(InputManagerPlugin::<NavAction>::default())
            // LookTransform → Transform sync + Smoother damping.
            .add_plugins(LookTransformPlugin)
            .add_systems(Startup, spawn_action_entity)
            .add_systems(
                Update,
                (update_ground, switch_mode, mode_enter, adjust_speeds, free_move, orbit_global, orbit_focus)
                    .chain(),
            );
    }
}

/// One entity carries the action state + bindings for the whole app.
/// (0.21: the InputMap is the component; InputManagerPlugin auto-inserts
/// the ActionState on it. No bundle type anymore.)
fn spawn_action_entity(mut commands: Commands) {
    commands.spawn((Name::new("nav_actions"), input_map()));
}

/// Switch modes on 1/2/3. Ignored while egui wants the keyboard.
fn switch_mode(
    mut mode: ResMut<NavMode>,
    q_actions: Query<&ActionState<NavAction>>,
    mut egui: EguiContexts,
) {
    let Ok(actions) = q_actions.single() else { return };
    let egui_wants_keys = egui
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    if egui_wants_keys {
        return;
    }
    if actions.just_pressed(&NavAction::SelectOrbitMode) && *mode != NavMode::OrbitGlobal {
        *mode = NavMode::OrbitGlobal;
        info!("[nav] mode -> OrbitGlobal");
    }
    if actions.just_pressed(&NavAction::SelectFlyMode) && *mode != NavMode::Fly {
        *mode = NavMode::Fly;
        info!("[nav] mode -> Fly");
    }
    if actions.just_pressed(&NavAction::SelectWalkMode) && *mode != NavMode::Walk {
        *mode = NavMode::Walk;
        info!("[nav] mode -> Walk");
    }
}
