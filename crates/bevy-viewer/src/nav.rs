//! Navigation actions, modes, and input bindings (N2).
//!
//! - [`NavAction`]: leafwing action enum — all bindings in one place
//!   ([`input_map`]).
//! - [`NavMode`]: which rig behaviour is active. OrbitGlobal is the
//!   default; OrbitObject arrives with N5 (focus/selection).
//! - Mode switching: keys 1/2/3. The camera rig itself is N3
//!   (smooth-bevy-cameras LookTransform + Smoother).
//!
//! Gating: when egui wants keyboard input (text field focused), nav keys
//! are ignored so typing in the UI doesn't switch modes.

use bevy::prelude::*;
use bevy_egui::EguiContexts;
use leafwing_input_manager::prelude::*;
use smooth_bevy_cameras::{LookTransform, LookTransformPlugin};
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

/// Orbit-global control: right-drag orbits around the LookTransform target
/// (pitch clamped to ±89° — the gimbal-lock fix), middle-drag pans both eye
/// and target in the camera plane, wheel zooms along the view axis.
/// The Smoother component turns each jump into an exponential glide.
pub fn orbit_global(
    actions: Query<&ActionState<NavAction>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut cameras: Query<&mut LookTransform, With<NavCamera>>,
    mut egui: EguiContexts,
) {
    let egui_wants_pointer = egui
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_pointer_input() || ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    if egui_wants_pointer {
        return;
    }
    let Ok(actions) = actions.single() else { return };
    let orbiting = actions.pressed(&NavAction::Orbit);
    let panning = actions.pressed(&NavAction::Pan);
    if !orbiting && !panning && scroll.delta.y == 0.0 {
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
            let yaw = dir.z.atan2(dir.x) - motion.delta.x * 0.005;
            let pitch = (dir
                .y
                .asin() + motion.delta.y * 0.005)
                .clamp(-1.5533, 1.5533); // ±89°
            look.eye = look.target
                + Vec3::new(
                    pitch.cos() * yaw.cos(),
                    pitch.sin(),
                    pitch.cos() * yaw.sin(),
                ) * dist;
        }
        if scroll.delta.y != 0.0 {
            let offset = look.eye - look.target;
            let dist = (offset.length() * (1.0 - 0.1 * scroll.delta.y)).clamp(0.3, 200.0);
            look.eye = look.target + offset.normalize_or(Vec3::Z) * dist;
        }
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
    // Mouse: orbit = right-drag (matches today's orbit_camera), pan =
    // middle-drag. Scroll zoom is handled by the rig via MouseWheel.
    map.insert(NavAction::Orbit, MouseButton::Right);
    map.insert(NavAction::Pan, MouseButton::Middle);
    map
}

/// The active navigation mode.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub enum NavMode {
    /// Orbit around the scene focus point (default).
    #[default]
    OrbitGlobal,
    /// Free 6-DoF flight (WASD + QE + mouse look).
    Fly,
    /// Ground-constrained walking (N4).
    Walk,
}

pub struct NavPlugin;

impl Plugin for NavPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NavMode>()
            .add_plugins(InputManagerPlugin::<NavAction>::default())
            // LookTransform → Transform sync + Smoother damping.
            .add_plugins(LookTransformPlugin)
            .add_systems(Startup, spawn_action_entity)
            .add_systems(Update, (switch_mode, orbit_global));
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
