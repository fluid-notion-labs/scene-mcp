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
            .add_systems(Startup, spawn_action_entity)
            .add_systems(Update, switch_mode);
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
