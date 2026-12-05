//! Phase 2B engine subsystems in `nvf-play` (Code Mods 0.2):
//!
//! - **Dynamic namespaced input registry** ([`DynamicInputRegistry`]) sitting beside
//!   vanilla [`crate::bindings::Control`] — never steals vanilla binds, preserves user
//!   overrides across reload, snapshots once per frame in [`PlaySet::Input`], and emits
//!   clean release edges on pause/menu/focus loss or owner retirement.
//! - **Scoped layered camera modifiers** ([`CameraLayerState`]): orbit distance/pitch
//!   clamps & collision-aware local/world offsets folded in [`crate::control::place_camera`],
//!   plus a final cosmetic publication seam (roll/tilt, trauma shake, FOV offset/multiplier)
//!   running in [`PlaySet::Sync`] after `aim_zoom` and `dialogue_zoom` with an empty-layer
//!   fast path and pre-frame base restoration so vanilla camera/aim/FOV never drift.
//! - **Expanded gameplay hook capture queue** ([`Phase2bEventQueue`]) gated by a zero-overhead
//!   subscription bitmask across all 11 audited commit boundaries.
//! - **Deterministic spatial batch queries** ([`actors_in_radius`], [`refs_in_radius`],
//!   [`sample_terrain_height`], [`get_biome`]).

use crate::bindings::{Bindings, Control, ControlInput, InputDevice};
use crate::pad::{ActionPads, PadInput};
use crate::phys::PhysState;
use crate::player::{MoveIntent, Player};
use crate::sim::SimState;
use crate::{PlaySet, PlayState, PlayerCamera};
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowFocused};
use fnv_phys::{BlendOp, ModLayer, ModLayerKey, ScalarLayers};
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

// ---------------------------------------------------------------------------
// 1. Dynamic Namespaced Input Registry (`input-camera`)
// ---------------------------------------------------------------------------

/// Longest allowed action name in bytes.
pub const MAX_ACTION_NAME_BYTES: usize = 64;

/// Maximum queued input events retained per frame before dropping oldest.
pub const MAX_INPUT_EVENTS: usize = 256;

/// Continuous input axes exposed via `axis(...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputAxis {
    MoveX,
    MoveY,
    LookX,
    LookY,
}

/// Edge transition kinds emitted into the `on_input` event queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputEdge {
    Pressed,
    Released,
}

/// Default or user-overridden physical binding for a dynamic mod action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DynamicBind {
    pub key: Option<KeyCode>,
    pub mouse: Option<MouseButton>,
    pub pad: Option<PadInput>,
}

impl DynamicBind {
    pub const fn key(key: KeyCode) -> Self {
        Self { key: Some(key), mouse: None, pad: None }
    }

    pub const fn mouse(mouse: MouseButton) -> Self {
        Self { key: None, mouse: Some(mouse), pad: None }
    }

    pub const fn pad(pad: PadInput) -> Self {
        Self { key: None, mouse: None, pad: Some(pad) }
    }

    pub const fn is_empty(&self) -> bool {
        self.key.is_none() && self.mouse.is_none() && self.pad.is_none()
    }
}

/// Why registering a dynamic action failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionRegError {
    EmptyOwner,
    InvalidName,
    EmptyBind,
}

/// Result metadata returned when registering a dynamic action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRegistration {
    pub namespaced_id: String,
    pub active_bind: DynamicBind,
    pub used_user_override: bool,
    /// Vanilla control that currently shares the active bind (reported, NEVER stolen).
    pub conflicts_with_vanilla: Option<Control>,
}

/// One queued dynamic action edge event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicInputEvent {
    pub owner: String,
    pub name: String,
    pub namespaced_id: String,
    pub edge: InputEdge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RegisteredAction {
    owner: String,
    name: String,
    default_bind: DynamicBind,
    active_bind: DynamicBind,
    conflicts_with_vanilla: Option<Control>,
    pressed: bool,
    just_pressed: bool,
    just_released: bool,
}

/// Per-frame snapshot of movement & look axes (normalized/filtered once in `PlaySet::Input`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AxisSnapshot {
    pub move_x: f32,
    pub move_y: f32,
    pub look_x: f32,
    pub look_y: f32,
}

impl AxisSnapshot {
    pub fn get(&self, axis: InputAxis) -> f32 {
        match axis {
            InputAxis::MoveX => self.move_x,
            InputAxis::MoveY => self.move_y,
            InputAxis::LookX => self.look_x,
            InputAxis::LookY => self.look_y,
        }
    }
}

/// Owner-scoped dynamic action registry sitting beside vanilla [`crate::bindings::Bindings`].
#[derive(Resource, Debug, Default)]
pub struct DynamicInputRegistry {
    /// Active registrations keyed by `"{owner}:{name}"`.
    actions: BTreeMap<String, RegisteredAction>,
    /// Persisted user rebind overrides keyed by `"{owner}:{name}"` (survive mod reload).
    user_overrides: BTreeMap<String, DynamicBind>,
    /// Last per-frame axis snapshot.
    axes: AxisSnapshot,
    /// Edge transitions recorded on the latest frame snapshot.
    events: Vec<DynamicInputEvent>,
    /// Whether the primary window is currently focused (defaults to true for headless tests).
    window_focused: bool,
    /// Track whether focus was ever explicitly initialized.
    focus_initialized: bool,
}

fn valid_action_segment(s: &str) -> bool {
    (1..=MAX_ACTION_NAME_BYTES).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

fn namespaced_action_key(owner: &str, name: &str) -> String {
    format!("{owner}:{name}")
}

/// Detect whether `bind` overlaps any existing vanilla [`Control`] binding without mutating `Bindings`.
pub fn vanilla_conflict(bindings: &Bindings, bind: DynamicBind) -> Option<Control> {
    for (c, _, _) in crate::bindings::GAME_CONTROLS {
        let vb = bindings.get(c);
        if bind.key.is_some() && vb.key == bind.key {
            return Some(c);
        }
        if bind.mouse.is_some() && vb.mouse == bind.mouse {
            return Some(c);
        }
        if bind.pad.is_some() && bindings.pad(c) == bind.pad {
            return Some(c);
        }
    }
    None
}

impl DynamicInputRegistry {
    pub fn new() -> Self {
        Self {
            window_focused: true,
            focus_initialized: true,
            ..Default::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    pub fn len(&self) -> usize {
        self.actions.len()
    }

    /// Register (or refresh) a namespaced mod action without mutating vanilla [`Bindings`].
    /// Preserves any stored user override for `"{owner}:{name}"` across reloads.
    pub fn register_action(
        &mut self,
        owner: &str,
        name: &str,
        default_bind: DynamicBind,
        vanilla_bindings: &Bindings,
    ) -> Result<ActionRegistration, ActionRegError> {
        if owner.is_empty() {
            return Err(ActionRegError::EmptyOwner);
        }
        if !valid_action_segment(name) {
            return Err(ActionRegError::InvalidName);
        }
        if default_bind.is_empty() {
            return Err(ActionRegError::EmptyBind);
        }
        let key = namespaced_action_key(owner, name);
        let (active_bind, used_user_override) = match self.user_overrides.get(&key).copied() {
            Some(ov) if !ov.is_empty() => (ov, true),
            _ => (default_bind, false),
        };
        let conflict = vanilla_conflict(vanilla_bindings, active_bind);
        let entry = self.actions.entry(key.clone()).or_insert_with(|| RegisteredAction {
            owner: owner.to_string(),
            name: name.to_string(),
            default_bind,
            active_bind,
            conflicts_with_vanilla: conflict,
            pressed: false,
            just_pressed: false,
            just_released: false,
        });
        entry.default_bind = default_bind;
        entry.active_bind = active_bind;
        entry.conflicts_with_vanilla = conflict;
        Ok(ActionRegistration {
            namespaced_id: key,
            active_bind,
            used_user_override,
            conflicts_with_vanilla: conflict,
        })
    }

    /// Persist a user override for a namespaced action (e.g. from Settings UI).
    pub fn set_user_override(
        &mut self,
        owner: &str,
        name: &str,
        bind: DynamicBind,
        vanilla_bindings: &Bindings,
    ) -> bool {
        if owner.is_empty() || !valid_action_segment(name) || bind.is_empty() {
            return false;
        }
        let key = namespaced_action_key(owner, name);
        self.user_overrides.insert(key.clone(), bind);
        if let Some(action) = self.actions.get_mut(&key) {
            action.active_bind = bind;
            action.conflicts_with_vanilla = vanilla_conflict(vanilla_bindings, bind);
        }
        true
    }

    /// Remove a user override and revert the live action to its registered default bind.
    pub fn clear_user_override(&mut self, owner: &str, name: &str, vanilla_bindings: &Bindings) -> bool {
        let key = namespaced_action_key(owner, name);
        let removed = self.user_overrides.remove(&key).is_some();
        if let Some(action) = self.actions.get_mut(&key) {
            action.active_bind = action.default_bind;
            action.conflicts_with_vanilla = vanilla_conflict(vanilla_bindings, action.active_bind);
        }
        removed
    }

    /// Retire all active actions owned by `owner` (emitting synthetic `Released` events for
    /// any actions currently pressed, while keeping persisted `user_overrides` for reload).
    pub fn retire_owner(&mut self, owner: &str) -> usize {
        let mut removed = 0;
        let to_remove: Vec<String> = self
            .actions
            .iter()
            .filter(|(_, a)| a.owner == owner)
            .map(|(k, _)| k.clone())
            .collect();
        for key in to_remove {
            if let Some(action) = self.actions.remove(&key) {
                if action.pressed {
                    self.push_event(DynamicInputEvent {
                        owner: action.owner,
                        name: action.name,
                        namespaced_id: key,
                        edge: InputEdge::Released,
                    });
                }
                removed += 1;
            }
        }
        removed
    }

    pub fn is_pressed(&self, owner: &str, name: &str) -> bool {
        self.actions
            .get(&namespaced_action_key(owner, name))
            .is_some_and(|a| a.pressed)
    }

    pub fn just_pressed(&self, owner: &str, name: &str) -> bool {
        self.actions
            .get(&namespaced_action_key(owner, name))
            .is_some_and(|a| a.just_pressed)
    }

    pub fn just_released(&self, owner: &str, name: &str) -> bool {
        self.actions
            .get(&namespaced_action_key(owner, name))
            .is_some_and(|a| a.just_released)
    }

    pub fn axis(&self, axis: InputAxis) -> f32 {
        self.axes.get(axis)
    }

    pub fn axes(&self) -> AxisSnapshot {
        self.axes
    }

    pub fn drain_events(&mut self) -> Vec<DynamicInputEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn peek_events(&self) -> &[DynamicInputEvent] {
        &self.events
    }

    pub fn set_window_focused(&mut self, focused: bool) {
        self.window_focused = focused;
        self.focus_initialized = true;
    }

    pub fn window_focused(&self) -> bool {
        if self.focus_initialized {
            self.window_focused
        } else {
            true
        }
    }

    fn push_event(&mut self, ev: DynamicInputEvent) {
        if self.events.len() >= MAX_INPUT_EVENTS {
            self.events.remove(0);
        }
        self.events.push(ev);
    }

    /// Pure deterministic per-frame snapshot helper (used by the Bevy system and unit tests).
    pub fn snapshot_with(
        &mut self,
        allowed: bool,
        axes: AxisSnapshot,
        mut sample_bind: impl FnMut(DynamicBind) -> bool,
    ) {
        self.events.clear();
        let focused = self.window_focused();
        let active = allowed && focused;
        self.axes = if active { axes } else { AxisSnapshot::default() };

        let mut pending_events = Vec::new();
        for (key, action) in &mut self.actions {
            let now_pressed = active && sample_bind(action.active_bind);
            action.just_pressed = now_pressed && !action.pressed;
            action.just_released = !now_pressed && action.pressed;
            action.pressed = now_pressed;
            if action.just_pressed {
                pending_events.push(DynamicInputEvent {
                    owner: action.owner.clone(),
                    name: action.name.clone(),
                    namespaced_id: key.clone(),
                    edge: InputEdge::Pressed,
                });
            } else if action.just_released {
                pending_events.push(DynamicInputEvent {
                    owner: action.owner.clone(),
                    name: action.name.clone(),
                    namespaced_id: key.clone(),
                    edge: InputEdge::Released,
                });
            }
        }
        for ev in pending_events {
            self.push_event(ev);
        }
    }
}

/// System running in `PlaySet::Input` after `mouse_look`: snapshots dynamic mod actions and axes once per frame.
#[allow(clippy::too_many_arguments)]
fn snapshot_dynamic_input(
    mut registry: ResMut<DynamicInputRegistry>,
    state: Res<State<PlayState>>,
    control_input: ControlInput,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    pads: ActionPads,
    motion: Res<AccumulatedMouseMotion>,
    intent: Res<MoveIntent>,
    bindings: Res<Bindings>,
    mut focus_events: MessageReader<WindowFocused>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    if !registry.focus_initialized {
        let focused = windows.single().map_or(true, |w| w.focused);
        registry.set_window_focused(focused);
    }
    for ev in focus_events.read() {
        registry.set_window_focused(ev.focused);
    }
    let allowed = *state.get() == PlayState::Playing && !control_input.suppressed();
    let (look_x, look_y) = if bindings.device == InputDevice::Controller {
        let right = crate::pad::stick(&pads, false);
        (right.x, if bindings.invert_y { -right.y } else { right.y })
    } else {
        let sens = bindings.sensitivity().max(0.0);
        (
            motion.delta.x * sens,
            if bindings.invert_y { -motion.delta.y } else { motion.delta.y } * sens,
        )
    };
    let axes = AxisSnapshot {
        move_x: intent.right.clamp(-1.0, 1.0),
        move_y: intent.forward.clamp(-1.0, 1.0),
        look_x,
        look_y,
    };
    let is_pad = bindings.device == InputDevice::Controller;
    let allow_keys = !is_pad || crate::bindings::keys_with_pad();
    registry.snapshot_with(allowed, axes, |bind| {
        let km = allow_keys
            && (bind.key.is_some_and(|k| keys.pressed(k))
                || bind.mouse.is_some_and(|m| mouse.pressed(m)));
        let pad_hit = is_pad
            && bind.pad.is_some_and(|p| match p {
                PadInput::Button(b) => pads.iter().any(|g| g.pressed(b)),
                PadInput::Stick(d) => pads
                    .iter()
                    .any(|g| d.amount(g.left_stick()) >= crate::pad::STICK_PRESS),
            });
        km || pad_hit
    });
}

// ---------------------------------------------------------------------------
// 2. Scoped Layered Camera Modifiers (`input-camera`)
// ---------------------------------------------------------------------------

/// Maximum cosmetic camera roll angle (radians; 45 degrees) [design].
pub const MAX_CAMERA_ROLL_RAD: f32 = std::f32::consts::FRAC_PI_4;
/// Maximum cosmetic FOV offset (degrees) [design].
pub const MAX_FOV_OFFSET_DEG: f32 = 45.0;
/// Min/max vertical FOV clamp after cosmetic folding (degrees) [design].
pub const MIN_EFFECTIVE_VFOV_DEG: f32 = 15.0;
pub const MAX_EFFECTIVE_VFOV_DEG: f32 = 135.0;
/// Maximum angular trauma shake amplitude (radians; ~2.5 degrees) [design].
pub const MAX_TRAUMA_TURN_RAD: f32 = 0.044;

/// Pose-solver camera override entry (folded inside `control::place_camera`).
#[derive(Debug, Clone, PartialEq)]
pub struct CameraPoseLayer {
    pub priority: i32,
    pub load_ordinal: u32,
    pub weight: f32,
    pub mode: BlendOp,
    pub orbit_distance: Option<f32>,
    pub orbit_distance_min: Option<f32>,
    pub orbit_distance_max: Option<f32>,
    pub pitch_min_rad: Option<f32>,
    pub pitch_max_rad: Option<f32>,
    /// Local offset `[right, forward, up]` in game units (collision-swept in `place_camera`).
    pub local_offset: Option<[f32; 3]>,
    /// Optional world-space target override (game space, collision-swept).
    pub world_target: Option<[f32; 3]>,
    /// Optional full camera position takeover (game space) — photo mode, bullet-cam, CCTV.
    pub override_pos: Option<[f32; 3]>,
    /// Optional full camera look-at target (game space).
    pub look_at: Option<[f32; 3]>,
    /// Lock player locomotion input while this camera layer is active (weight > 0).
    pub lock_player_movement: bool,
}

impl Default for CameraPoseLayer {
    fn default() -> Self {
        Self {
            priority: 0,
            load_ordinal: 0,
            weight: 1.0,
            mode: BlendOp::Override,
            orbit_distance: None,
            orbit_distance_min: None,
            orbit_distance_max: None,
            pitch_min_rad: None,
            pitch_max_rad: None,
            local_offset: None,
            world_target: None,
            override_pos: None,
            look_at: None,
            lock_player_movement: false,
        }
    }
}

/// Resolved pose-solver camera overrides for one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ResolvedCameraPose {
    pub orbit_distance: Option<f32>,
    pub orbit_distance_min: Option<f32>,
    pub orbit_distance_max: Option<f32>,
    pub pitch_min_rad: Option<f32>,
    pub pitch_max_rad: Option<f32>,
    pub local_offset: [f32; 3],
    pub world_target: Option<[f32; 3]>,
    pub override_pos: Option<[f32; 3]>,
    pub look_at: Option<[f32; 3]>,
    pub lock_player_movement: bool,
}

/// Owner-keyed trauma camera shake entry (`trauma` decays linearly by `decay_rate * dt`).
#[derive(Debug, Clone, PartialEq)]
pub struct TraumaShake {
    pub owner: String,
    pub trauma: f32,
    pub decay_rate: f32,
    pub max_roll_rad: f32,
}

/// Full specification for setting or updating one named camera modifier layer.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraLayerSpec {
    pub priority: i32,
    pub load_ordinal: u32,
    pub weight: f32,
    pub mode: BlendOp,
    pub orbit_distance: Option<f32>,
    pub orbit_distance_min: Option<f32>,
    pub orbit_distance_max: Option<f32>,
    pub pitch_min_rad: Option<f32>,
    pub pitch_max_rad: Option<f32>,
    pub local_offset: Option<[f32; 3]>,
    pub world_target: Option<[f32; 3]>,
    /// Full world-space camera position takeover (game units).
    pub override_pos: Option<[f32; 3]>,
    /// Full world-space camera look-at point (game units).
    pub look_at: Option<[f32; 3]>,
    /// Lock player movement input while this layer is active.
    pub lock_player_movement: bool,
    /// Cosmetic camera roll/bank angle in radians.
    pub roll_rad: Option<f32>,
    /// Cosmetic vertical FOV additive offset in degrees.
    pub fov_offset_deg: Option<f32>,
    /// Cosmetic vertical FOV multiplier (`1.0` = neutral).
    pub fov_multiplier: Option<f32>,
}

impl Default for CameraLayerSpec {
    fn default() -> Self {
        Self {
            priority: 0,
            load_ordinal: 0,
            weight: 1.0,
            mode: BlendOp::Override,
            orbit_distance: None,
            orbit_distance_min: None,
            orbit_distance_max: None,
            pitch_min_rad: None,
            pitch_max_rad: None,
            local_offset: None,
            world_target: None,
            override_pos: None,
            look_at: None,
            lock_player_movement: false,
            roll_rad: None,
            fov_offset_deg: None,
            fov_multiplier: None,
        }
    }
}

/// Scoped layered camera modifiers (`place_camera` pose overrides + cosmetic roll/FOV/trauma).
#[derive(Resource, Debug, Default)]
pub struct CameraLayerState {
    pose_layers: BTreeMap<ModLayerKey, CameraPoseLayer>,
    roll_rad: ScalarLayers,
    fov_offset_deg: ScalarLayers,
    fov_multiplier: ScalarLayers,
    trauma: Vec<TraumaShake>,
    /// Previously written cosmetic FOV and the base FOV underneath it so `AimZoom` &
    /// `DialogueZoom` never mistake cosmetic mod FOV for a permanent user FOV change.
    applied_fov: Option<f32>,
    underlying_fov: Option<f32>,
    /// Previously applied cosmetic rotation delta so non-placed frames never accumulate roll.
    applied_rot_delta: Option<Quat>,
}

impl CameraLayerState {
    pub fn is_empty(&self) -> bool {
        self.pose_layers.is_empty()
            && self.roll_rad.is_empty()
            && self.fov_offset_deg.is_empty()
            && self.fov_multiplier.is_empty()
            && self.trauma.is_empty()
    }

    pub fn has_pose_overrides(&self) -> bool {
        !self.pose_layers.is_empty()
    }

    /// True when any active camera layer (weight > 0) locks player locomotion input.
    pub fn locks_player_movement(&self) -> bool {
        self.pose_layers
            .values()
            .any(|l| l.lock_player_movement && l.weight > 0.0)
    }

    pub fn has_cosmetic_overrides(&self) -> bool {
        !self.roll_rad.is_empty()
            || !self.fov_offset_deg.is_empty()
            || !self.fov_multiplier.is_empty()
            || !self.trauma.is_empty()
    }

    /// Insert or replace a named camera layer owned by `owner`. Rejects non-finite values.
    pub fn set_layer(&mut self, owner: &str, name: &str, spec: CameraLayerSpec) -> bool {
        if owner.is_empty()
            || name.is_empty()
            || !spec.weight.is_finite()
            || !(0.0..=1.0).contains(&spec.weight)
        {
            return false;
        }
        let finite_opt = |o: Option<f32>| o.is_none_or(f32::is_finite);
        let finite_v3 = |o: Option<[f32; 3]>| o.is_none_or(|v| v.iter().all(|x| x.is_finite()));
        if !finite_opt(spec.orbit_distance)
            || !finite_opt(spec.orbit_distance_min)
            || !finite_opt(spec.orbit_distance_max)
            || !finite_opt(spec.pitch_min_rad)
            || !finite_opt(spec.pitch_max_rad)
            || !finite_v3(spec.local_offset)
            || !finite_v3(spec.world_target)
            || !finite_v3(spec.override_pos)
            || !finite_v3(spec.look_at)
            || !finite_opt(spec.roll_rad)
            || !finite_opt(spec.fov_offset_deg)
            || !finite_opt(spec.fov_multiplier)
        {
            return false;
        }
        let key = ModLayerKey::new(owner, name);
        let has_pose = spec.orbit_distance.is_some()
            || spec.orbit_distance_min.is_some()
            || spec.orbit_distance_max.is_some()
            || spec.pitch_min_rad.is_some()
            || spec.pitch_max_rad.is_some()
            || spec.local_offset.is_some()
            || spec.world_target.is_some()
            || spec.override_pos.is_some()
            || spec.look_at.is_some()
            || spec.lock_player_movement;
        if has_pose {
            self.pose_layers.insert(
                key.clone(),
                CameraPoseLayer {
                    priority: spec.priority,
                    load_ordinal: spec.load_ordinal,
                    weight: spec.weight,
                    mode: spec.mode,
                    orbit_distance: spec.orbit_distance,
                    orbit_distance_min: spec.orbit_distance_min,
                    orbit_distance_max: spec.orbit_distance_max,
                    pitch_min_rad: spec.pitch_min_rad,
                    pitch_max_rad: spec.pitch_max_rad,
                    local_offset: spec.local_offset,
                    world_target: spec.world_target,
                    override_pos: spec.override_pos,
                    look_at: spec.look_at,
                    lock_player_movement: spec.lock_player_movement,
                },
            );
        } else {
            self.pose_layers.remove(&key);
        }

        if let Some(roll) = spec.roll_rad {
            self.roll_rad.set(
                key.clone(),
                ModLayer {
                    priority: spec.priority,
                    load_ordinal: spec.load_ordinal,
                    weight: spec.weight,
                    mode: spec.mode,
                    value: roll,
                },
            );
        } else {
            self.roll_rad.clear_layer(owner, name);
        }

        if let Some(fov_off) = spec.fov_offset_deg {
            self.fov_offset_deg.set(
                key.clone(),
                ModLayer {
                    priority: spec.priority,
                    load_ordinal: spec.load_ordinal,
                    weight: spec.weight,
                    mode: spec.mode,
                    value: fov_off,
                },
            );
        } else {
            self.fov_offset_deg.clear_layer(owner, name);
        }

        if let Some(fov_mul) = spec.fov_multiplier {
            self.fov_multiplier.set(
                key,
                ModLayer {
                    priority: spec.priority,
                    load_ordinal: spec.load_ordinal,
                    weight: spec.weight,
                    mode: spec.mode,
                    value: fov_mul,
                },
            );
        } else {
            self.fov_multiplier.clear_layer(owner, name);
        }
        true
    }

    /// Add a decaying trauma camera shake impulse owned by `owner`.
    pub fn add_trauma(&mut self, owner: &str, trauma: f32, decay_rate: f32, max_roll_rad: f32) -> bool {
        if owner.is_empty()
            || !trauma.is_finite()
            || !decay_rate.is_finite()
            || !max_roll_rad.is_finite()
            || trauma <= 0.0
            || decay_rate <= 0.0
            || max_roll_rad < 0.0
        {
            return false;
        }
        self.trauma.push(TraumaShake {
            owner: owner.to_string(),
            trauma: trauma.clamp(0.0, 1.0),
            decay_rate,
            max_roll_rad: max_roll_rad.min(MAX_CAMERA_ROLL_RAD),
        });
        true
    }

    pub fn clear_layer(&mut self, owner: &str, name: &str) -> bool {
        let mut removed = false;
        removed |= self.pose_layers.remove(&ModLayerKey::new(owner, name)).is_some();
        removed |= self.roll_rad.clear_layer(owner, name);
        removed |= self.fov_offset_deg.clear_layer(owner, name);
        removed |= self.fov_multiplier.clear_layer(owner, name);
        removed
    }

    pub fn retire_owner(&mut self, owner: &str) -> usize {
        let before_pose = self.pose_layers.len();
        self.pose_layers.retain(|k, _| k.owner != owner);
        let mut removed = before_pose - self.pose_layers.len();
        removed += self.roll_rad.retire_owner(owner);
        removed += self.fov_offset_deg.retire_owner(owner);
        removed += self.fov_multiplier.retire_owner(owner);
        let before_trauma = self.trauma.len();
        self.trauma.retain(|t| t.owner != owner);
        removed += before_trauma - self.trauma.len();
        removed
    }

    /// Resolve pose-solver overrides deterministically in ascending `(priority, load_ordinal, owner, name)`.
    pub fn resolve_pose(&self, base_distance: f32) -> ResolvedCameraPose {
        if self.pose_layers.is_empty() {
            return ResolvedCameraPose::default();
        }
        let mut ordered: Vec<(&ModLayerKey, &CameraPoseLayer)> = self.pose_layers.iter().collect();
        ordered.sort_by(|(ka, la), (kb, lb)| {
            la.priority
                .cmp(&lb.priority)
                .then(la.load_ordinal.cmp(&lb.load_ordinal))
                .then_with(|| ka.owner.cmp(&kb.owner))
                .then_with(|| ka.name.cmp(&kb.name))
        });

        let mut out = ResolvedCameraPose::default();
        let mut dist_acc = f64::from(base_distance);
        let mut dist_touched = false;
        let mut offset = [0.0f64; 3];
        for (_, l) in ordered {
            let w = f64::from(l.weight);
            if let Some(d) = l.orbit_distance {
                let next = l.mode.apply(dist_acc, w, f64::from(d));
                if next.is_finite() {
                    dist_acc = next;
                    dist_touched = true;
                }
            }
            if let Some(dmin) = l.orbit_distance_min {
                out.orbit_distance_min = Some(out.orbit_distance_min.map_or(dmin, |prev| prev.max(dmin)));
            }
            if let Some(dmax) = l.orbit_distance_max {
                out.orbit_distance_max = Some(out.orbit_distance_max.map_or(dmax, |prev| prev.min(dmax)));
            }
            if let Some(pmin) = l.pitch_min_rad {
                out.pitch_min_rad = Some(out.pitch_min_rad.map_or(pmin, |prev| prev.max(pmin)));
            }
            if let Some(pmax) = l.pitch_max_rad {
                out.pitch_max_rad = Some(out.pitch_max_rad.map_or(pmax, |prev| prev.min(pmax)));
            }
            if let Some(off) = l.local_offset {
                for i in 0..3 {
                    let next = l.mode.apply(offset[i], w, f64::from(off[i]));
                    if next.is_finite() {
                        offset[i] = next;
                    }
                }
            }
            if let Some(wt) = l.world_target {
                if l.weight > 0.0 {
                    out.world_target = Some(match out.world_target {
                        Some(prev) => [
                            prev[0] + (wt[0] - prev[0]) * l.weight,
                            prev[1] + (wt[1] - prev[1]) * l.weight,
                            prev[2] + (wt[2] - prev[2]) * l.weight,
                        ],
                        None => wt,
                    });
                }
            }
            if let Some(op) = l.override_pos {
                if l.weight > 0.0 {
                    out.override_pos = Some(match out.override_pos {
                        Some(prev) => [
                            prev[0] + (op[0] - prev[0]) * l.weight,
                            prev[1] + (op[1] - prev[1]) * l.weight,
                            prev[2] + (op[2] - prev[2]) * l.weight,
                        ],
                        None => op,
                    });
                }
            }
            if let Some(la) = l.look_at {
                if l.weight > 0.0 {
                    out.look_at = Some(match out.look_at {
                        Some(prev) => [
                            prev[0] + (la[0] - prev[0]) * l.weight,
                            prev[1] + (la[1] - prev[1]) * l.weight,
                            prev[2] + (la[2] - prev[2]) * l.weight,
                        ],
                        None => la,
                    });
                }
            }
            if l.lock_player_movement && l.weight > 0.0 {
                out.lock_player_movement = true;
            }
        }
        if dist_touched {
            out.orbit_distance = Some(dist_acc as f32);
        }
        out.local_offset = [offset[0] as f32, offset[1] as f32, offset[2] as f32];
        out
    }

    /// Fold cosmetic camera roll (radians).
    pub fn effective_roll_rad(&self) -> f32 {
        self.roll_rad.fold(0.0, -MAX_CAMERA_ROLL_RAD, MAX_CAMERA_ROLL_RAD)
    }

    /// Fold cosmetic FOV offset (degrees) and multiplier onto a base vertical FOV (radians).
    pub fn effective_fov_rad(&self, base_fov_rad: f32) -> f32 {
        if self.fov_offset_deg.is_empty() && self.fov_multiplier.is_empty() {
            return base_fov_rad;
        }
        let offset_deg = self
            .fov_offset_deg
            .fold(0.0, -MAX_FOV_OFFSET_DEG, MAX_FOV_OFFSET_DEG);
        let mult = self.fov_multiplier.fold(1.0, 0.25, 2.5);
        let base_deg = base_fov_rad.to_degrees();
        let final_deg = (base_deg * mult + offset_deg).clamp(MIN_EFFECTIVE_VFOV_DEG, MAX_EFFECTIVE_VFOV_DEG);
        final_deg.to_radians()
    }

    /// Advance trauma decay by `dt` seconds and compute deterministic `(yaw, pitch, roll)` shake radians.
    pub fn step_trauma(&mut self, dt: f32, elapsed_secs: f32) -> (f32, f32, f32) {
        if self.trauma.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let dt = dt.max(0.0);
        let mut total_sq = 0.0f32;
        let mut max_roll = 0.0f32;
        for t in &mut self.trauma {
            let sq = t.trauma * t.trauma;
            total_sq += sq;
            max_roll = max_roll.max(t.max_roll_rad * sq);
            t.trauma = (t.trauma - t.decay_rate * dt).max(0.0);
        }
        self.trauma.retain(|t| t.trauma > 1e-4);
        let amp = total_sq.clamp(0.0, 1.5);
        if amp <= 1e-5 {
            return (0.0, 0.0, 0.0);
        }
        let yaw = amp * MAX_TRAUMA_TURN_RAD * (std::f32::consts::TAU * 19.0 * elapsed_secs).sin();
        let pitch = amp * MAX_TRAUMA_TURN_RAD * (std::f32::consts::TAU * 23.0 * elapsed_secs + 1.1).sin();
        let roll = max_roll.min(MAX_CAMERA_ROLL_RAD) * (std::f32::consts::TAU * 13.0 * elapsed_secs + 2.3).sin();
        (yaw, pitch, roll)
    }

    /// Restore pre-cosmetic FOV and rotation in `PreUpdate` so vanilla systems (`aim_zoom`,
    /// `dialogue_zoom`, `place_camera`) always see the true unmodded camera baseline.
    pub fn restore_pre_cosmetic(&mut self, transform: &mut Transform, projection: &mut Projection) {
        if let Some(delta) = self.applied_rot_delta.take() {
            transform.rotation = (transform.rotation * delta.inverse()).normalize();
        }
        if let (Some(applied), Some(base)) = (self.applied_fov.take(), self.underlying_fov.take()) {
            if let Projection::Perspective(p) = projection {
                if (p.fov - applied).abs() < 1e-6 {
                    p.fov = base;
                }
            }
        }
    }

    /// Apply final cosmetic roll, trauma shake, and FOV at the end of `PlaySet::Sync`.
    pub fn apply_cosmetics(
        &mut self,
        dt: f32,
        elapsed_secs: f32,
        playing: bool,
        transform: &mut Transform,
        projection: &mut Projection,
    ) {
        if !playing || !self.has_cosmetic_overrides() {
            return;
        }
        let base_roll = self.effective_roll_rad();
        let (syaw, spitch, sroll) = self.step_trauma(dt, elapsed_secs);
        let total_roll = (base_roll + sroll).clamp(-MAX_CAMERA_ROLL_RAD, MAX_CAMERA_ROLL_RAD);
        if syaw.abs() > 1e-6 || spitch.abs() > 1e-6 || total_roll.abs() > 1e-6 {
            let delta = Quat::from_euler(EulerRot::YXZ, syaw, spitch, total_roll);
            transform.rotation = (transform.rotation * delta).normalize();
            self.applied_rot_delta = Some(delta);
        }
        if !self.fov_offset_deg.is_empty() || !self.fov_multiplier.is_empty() {
            if let Projection::Perspective(p) = projection {
                let base = p.fov;
                let target = self.effective_fov_rad(base);
                if (target - base).abs() > 1e-6 {
                    self.underlying_fov = Some(base);
                    self.applied_fov = Some(target);
                    p.fov = target;
                }
            }
        }
    }
}

fn restore_camera_cosmetics(
    mut state: ResMut<CameraLayerState>,
    mut cams: Query<(&mut Transform, &mut Projection), With<PlayerCamera>>,
) {
    if state.applied_fov.is_none() && state.applied_rot_delta.is_none() {
        return;
    }
    if let Ok((mut t, mut p)) = cams.single_mut() {
        state.restore_pre_cosmetic(&mut t, &mut p);
    }
}

fn apply_camera_cosmetics(
    time: Res<Time>,
    play_state: Res<State<PlayState>>,
    mut cam_layers: ResMut<CameraLayerState>,
    mut cams: Query<(&mut Transform, &mut Projection), With<PlayerCamera>>,
) {
    if !cam_layers.has_cosmetic_overrides() {
        return;
    }
    let playing = *play_state.get() == PlayState::Playing;
    if let Ok((mut t, mut p)) = cams.single_mut() {
        cam_layers.apply_cosmetics(time.delta_secs(), time.elapsed_secs(), playing, &mut t, &mut p);
    }
}

// ---------------------------------------------------------------------------
// 3. Expanded Gameplay Hook Capture Queue (`hooks` — 11 commit boundaries)
// ---------------------------------------------------------------------------

/// Maximum buffered Phase 2B hook events before dropping oldest.
pub const MAX_HOOK_EVENTS: usize = 4096;

/// One of the 11 Phase 2B gameplay hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Phase2bHook {
    WeaponFire = 1 << 0,
    ProjectileHit = 1 << 1,
    Jump = 1 << 2,
    Reload = 1 << 3,
    Footstep = 1 << 4,
    Craft = 1 << 5,
    Lockpick = 1 << 6,
    Hack = 1 << 7,
    CrosshairTarget = 1 << 8,
    WeatherTick = 1 << 9,
    MovementTick = 1 << 10,
}

/// Typed payload captured at each of the 11 audited commit boundaries.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase2bEvent {
    WeaponFire {
        shooter: FormId,
        weapon: FormId,
        projectile: FormId,
        mods: u32,
        origin: Option<[f32; 3]>,
        dir: Option<[f32; 3]>,
    },
    ProjectileHit {
        shooter: FormId,
        weapon: FormId,
        projectile: Option<FormId>,
        hit_actor: Option<FormId>,
        hit_object: Option<FormId>,
        point: [f32; 3],
        normal: [f32; 3],
        material: Option<u32>,
        melee_ray: bool,
    },
    Jump {
        actor: FormId,
        feet: [f32; 3],
    },
    Reload {
        actor: FormId,
        weapon: FormId,
        is_jam: bool,
    },
    Footstep {
        actor: FormId,
        feet: [f32; 3],
        left: bool,
        surface_material: Option<u32>,
        running: bool,
    },
    Craft {
        recipe: FormId,
        outputs: Vec<(FormId, u32)>,
        times: u32,
    },
    Lockpick {
        reference: FormId,
        owner: Option<FormId>,
        forced: bool,
        success: bool,
        pin_broke: bool,
    },
    Hack {
        reference: FormId,
        granted: bool,
        locked_out: bool,
        guesses: u32,
    },
    CrosshairTarget {
        previous: Option<FormId>,
        current: Option<FormId>,
    },
    WeatherTick {
        worldspace: u32,
        weather: u32,
        outgoing_weather: Option<u32>,
        fade: f32,
        game_hour: f32,
        quantized_step: u64,
    },
    MovementTick {
        actor: FormId,
        dt: f32,
        feet: [f32; 3],
        velocity: [f32; 3],
        grounded: bool,
        swimming: bool,
        sliding: bool,
        wall_normal: Option<[f32; 3]>,
    },
}

impl Phase2bEvent {
    pub fn hook(&self) -> Phase2bHook {
        match self {
            Self::WeaponFire { .. } => Phase2bHook::WeaponFire,
            Self::ProjectileHit { .. } => Phase2bHook::ProjectileHit,
            Self::Jump { .. } => Phase2bHook::Jump,
            Self::Reload { .. } => Phase2bHook::Reload,
            Self::Footstep { .. } => Phase2bHook::Footstep,
            Self::Craft { .. } => Phase2bHook::Craft,
            Self::Lockpick { .. } => Phase2bHook::Lockpick,
            Self::Hack { .. } => Phase2bHook::Hack,
            Self::CrosshairTarget { .. } => Phase2bHook::CrosshairTarget,
            Self::WeatherTick { .. } => Phase2bHook::WeatherTick,
            Self::MovementTick { .. } => Phase2bHook::MovementTick,
        }
    }
}

/// Deterministic bounded hook event queue with zero overhead when no mod subscribes.
#[derive(Resource, Debug, Default)]
pub struct Phase2bEventQueue {
    /// Owner -> subscribed hook bitmask.
    subscribers: BTreeMap<String, u16>,
    /// Union of all subscriber masks for O(1) gate checks at commit points.
    active_mask: u16,
    /// Queued events in deterministic capture order.
    events: VecDeque<Phase2bEvent>,
    /// Last quantized weather tick step emitted (prevents duplicate emission within one quantum).
    last_weather_quantum: Option<u64>,
    /// Last crosshair ref emitted (prevents per-frame duplicate emissions).
    last_crosshair: Option<FormId>,
    /// Count of dropped events if queue hit `MAX_HOOK_EVENTS`.
    pub dropped: u64,
}

impl Phase2bEventQueue {
    /// Subscribe `owner` to one hook.
    pub fn subscribe(&mut self, owner: &str, hook: Phase2bHook) {
        if owner.is_empty() {
            return;
        }
        let mask = self.subscribers.entry(owner.to_string()).or_insert(0);
        *mask |= hook as u16;
        self.recompute_mask();
    }

    /// Unsubscribe `owner` from one hook.
    pub fn unsubscribe(&mut self, owner: &str, hook: Phase2bHook) {
        if let Some(mask) = self.subscribers.get_mut(owner) {
            *mask &= !(hook as u16);
            if *mask == 0 {
                self.subscribers.remove(owner);
            }
            self.recompute_mask();
        }
    }

    /// Retire all hook subscriptions belonging to `owner`.
    pub fn retire_owner(&mut self, owner: &str) -> bool {
        let removed = self.subscribers.remove(owner).is_some();
        if removed {
            self.recompute_mask();
        }
        removed
    }

    fn recompute_mask(&mut self) {
        self.active_mask = self.subscribers.values().copied().fold(0u16, |acc, m| acc | m);
    }

    /// O(1) fast-path check: true only when at least one mod subscribes to `hook`.
    #[inline]
    pub fn wants(&self, hook: Phase2bHook) -> bool {
        (self.active_mask & (hook as u16)) != 0
    }

    /// Owners subscribed to `hook` in deterministic sorted order.
    pub fn owners_for(&self, hook: Phase2bHook) -> Vec<&str> {
        let bit = hook as u16;
        self.subscribers
            .iter()
            .filter(|(_, m)| (**m & bit) != 0)
            .map(|(k, _)| k.as_str())
            .collect()
    }

    /// Push a captured event if any mod subscribes to its hook.
    pub fn push(&mut self, event: Phase2bEvent) {
        if !self.wants(event.hook()) {
            return;
        }
        if self.events.len() >= MAX_HOOK_EVENTS {
            self.events.pop_front();
            self.dropped += 1;
        }
        self.events.push_back(event);
    }

    /// Record a crosshair target change only when `current != last_crosshair`.
    pub fn record_crosshair_change(&mut self, current: Option<FormId>) {
        if current == self.last_crosshair {
            return;
        }
        let previous = self.last_crosshair;
        self.last_crosshair = current;
        self.push(Phase2bEvent::CrosshairTarget { previous, current });
    }

    /// Record a weather tick only when the quantized game-clock step advances.
    pub fn record_weather_quantum(
        &mut self,
        worldspace: u32,
        weather: u32,
        outgoing_weather: Option<u32>,
        fade: f32,
        game_hour: f32,
        quantized_step: u64,
    ) {
        if !self.wants(Phase2bHook::WeatherTick) {
            return;
        }
        if self.last_weather_quantum == Some(quantized_step) {
            return;
        }
        self.last_weather_quantum = Some(quantized_step);
        self.push(Phase2bEvent::WeatherTick {
            worldspace,
            weather,
            outgoing_weather,
            fade,
            game_hour,
            quantized_step,
        });
    }

    pub fn drain(&mut self) -> Vec<Phase2bEvent> {
        self.events.drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// Drain `ShotFired` messages (player `combat.rs:4390` + NPC `combat.rs:6076`) into [`Phase2bEventQueue`].
fn observe_weapon_fire(
    mut fired: MessageReader<crate::combat::ShotFired>,
    mut queue: ResMut<Phase2bEventQueue>,
) {
    if !queue.wants(Phase2bHook::WeaponFire) {
        fired.clear();
        return;
    }
    for s in fired.read() {
        queue.push(Phase2bEvent::WeaponFire {
            shooter: s.shooter,
            weapon: s.weapon,
            projectile: s.projectile,
            mods: u32::from(s.mods),
            origin: s.at,
            dir: s.dir,
        });
    }
}

/// Drain reload events recorded in `fnv_game::Game::set_anim_state` into [`Phase2bEventQueue`].
fn drain_reload_hooks(
    mut script: Option<ResMut<crate::script::ScriptState>>,
    mut queue: ResMut<Phase2bEventQueue>,
) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };
    let events = rt.game.take_codemod_reload_events();
    if !queue.wants(Phase2bHook::Reload) {
        return;
    }
    for (actor, weapon, is_jam) in events {
        queue.push(Phase2bEvent::Reload { actor, weapon, is_jam });
    }
}

// ---------------------------------------------------------------------------
// 4. Fast Deterministic Spatial Batch Queries (`world-query`)
// ---------------------------------------------------------------------------

/// One reference returned by [`actors_in_radius`] or [`refs_in_radius`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialRefHit {
    pub form_id: FormId,
    pub base_id: Option<FormId>,
    pub form_type: Option<[u8; 4]>,
    pub pos: [f32; 3],
    pub distance: f32,
    pub is_actor: bool,
}

/// Candidate input for the pure deterministic spatial sorter/filter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialCandidate {
    pub form_id: FormId,
    pub base_id: Option<FormId>,
    pub form_type: Option<[u8; 4]>,
    pub pos: [f32; 3],
    pub is_actor: bool,
    pub enabled: bool,
}

/// Pure deterministic spatial query over a candidate list: dedupes by `FormId`, filters
/// disabled / non-finite / radius / optional `form_types`, sorts deterministically by
/// `(distance, FormId)`, and truncates to `max_count`.
pub fn filter_and_sort_spatial(
    candidates: impl IntoIterator<Item = SpatialCandidate>,
    origin: [f32; 3],
    radius: f32,
    actors_only: bool,
    form_types: Option<&[[u8; 4]]>,
    max_count: usize,
) -> Vec<SpatialRefHit> {
    if !origin.iter().all(|v| v.is_finite()) || !radius.is_finite() || radius < 0.0 || max_count == 0 {
        return Vec::new();
    }
    let r2 = f64::from(radius) * f64::from(radius);
    let mut seen: BTreeSet<FormId> = BTreeSet::new();
    let mut hits: Vec<(f64, SpatialRefHit)> = Vec::new();

    for c in candidates {
        if !c.enabled || !c.pos.iter().all(|v| v.is_finite()) {
            continue;
        }
        if actors_only && !c.is_actor {
            continue;
        }
        if let Some(allowed) = form_types {
            if !c.form_type.is_some_and(|ft| allowed.contains(&ft)) {
                continue;
            }
        }
        if !seen.insert(c.form_id) {
            continue;
        }
        let dx = f64::from(c.pos[0]) - f64::from(origin[0]);
        let dy = f64::from(c.pos[1]) - f64::from(origin[1]);
        let dz = f64::from(c.pos[2]) - f64::from(origin[2]);
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 <= r2 {
            hits.push((
                d2,
                SpatialRefHit {
                    form_id: c.form_id,
                    base_id: c.base_id,
                    form_type: c.form_type,
                    pos: c.pos,
                    distance: d2.sqrt() as f32,
                    is_actor: c.is_actor,
                },
            ));
        }
    }

    hits.sort_by(|(da, ha), (db, hb)| da.total_cmp(db).then(ha.form_id.cmp(&hb.form_id)));
    hits.truncate(max_count);
    hits.into_iter().map(|(_, h)| h).collect()
}

fn ref_live_pos(sim: &SimState, phys: &PhysState, player: Option<&Player>, id: FormId) -> Option<[f32; 3]> {
    if id == FormId::PLAYER_REF {
        return phys
            .player
            .as_ref()
            .map(|c| c.feet)
            .or_else(|| player.map(|p| p.feet));
    }
    if let Some(npc) = phys.npcs.get(&id.0) {
        return Some(npc.ch.feet);
    }
    if let Some(st) = sim.world.peek(id) {
        return Some(st.pos);
    }
    sim.refs.get(id).map(|p| p.pos)
}

fn collect_loaded_candidates(
    sim: &SimState,
    phys: &PhysState,
    player: Option<&Player>,
) -> Vec<SpatialCandidate> {
    let mut ids: BTreeSet<u32> = BTreeSet::new();
    ids.insert(FormId::PLAYER_REF.0);
    ids.extend(phys.npcs.keys().copied());
    ids.extend(phys.created.keys().copied());
    ids.extend(phys.ref_cell.keys().copied());

    let mut out = Vec::with_capacity(ids.len());
    for raw in ids {
        let id = FormId(raw);
        let enabled = id == FormId::PLAYER_REF || sim.present(raw);
        if !enabled {
            continue;
        }
        let Some(pos) = ref_live_pos(sim, phys, player, id) else {
            continue;
        };
        let base_id = if id == FormId::PLAYER_REF {
            Some(FormId(0x0000_0007))
        } else {
            sim.base_of(raw)
        };
        let form_type = if id == FormId::PLAYER_REF {
            Some(*b"NPC_")
        } else {
            base_id.and_then(|b| sim.forms.sig(b))
        };
        let is_actor = id == FormId::PLAYER_REF || sim.is_actor(raw);
        out.push(SpatialCandidate {
            form_id: id,
            base_id,
            form_type,
            pos,
            is_actor,
            enabled,
        });
    }
    out
}

/// Fast deterministic spatial query returning loaded actors within `radius` sorted by `(distance, FormId)`.
pub fn actors_in_radius(
    sim: &SimState,
    phys: &PhysState,
    player: Option<&Player>,
    origin: [f32; 3],
    radius: f32,
    max_count: usize,
) -> Vec<SpatialRefHit> {
    let candidates = collect_loaded_candidates(sim, phys, player);
    filter_and_sort_spatial(candidates, origin, radius, true, None, max_count)
}

/// Fast deterministic spatial query returning loaded refs (placed, dynamic, moved, NPC, player)
/// within `radius` optionally filtered by 4-byte record signature, sorted by `(distance, FormId)`.
pub fn refs_in_radius(
    sim: &SimState,
    phys: &PhysState,
    player: Option<&Player>,
    origin: [f32; 3],
    radius: f32,
    form_types: Option<&[[u8; 4]]>,
    max_count: usize,
) -> Vec<SpatialRefHit> {
    let candidates = collect_loaded_candidates(sim, phys, player);
    filter_and_sort_spatial(candidates, origin, radius, false, form_types, max_count)
}

/// Sample the prepared LAND terrain triangle surface height at world `(x, y)` via
/// `fnv_world::land_surface::Surface::height_at`. Returns `None` indoors or on unloaded cells.
pub fn sample_terrain_height(phys: &PhysState, x: f32, y: f32) -> Option<f32> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    phys.terrain_z(x, y)
}

/// Authored region/biome metadata resolved at `(worldspace, x, y)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiomeInfo {
    pub region_id: FormId,
    pub edid: Option<String>,
    pub map_name: Option<String>,
    pub priority: u8,
    pub is_border: bool,
}

/// Resolve the winning region/biome metadata at `(worldspace, pos)` using `fnv_world::sky::region_at`
/// paired with `fnv_game::data::RegionDef`.
pub fn get_biome(
    worldspace: u32,
    pos: [f32; 3],
    weather_regions: &[fnv_world::sky::RegionWeather],
    region_defs: Option<&HashMap<FormId, fnv_game::data::RegionDef>>,
    edid_of: Option<&HashMap<FormId, String>>,
) -> Option<BiomeInfo> {
    if !pos.iter().all(|v| v.is_finite()) {
        return None;
    }
    if let Some(rw) = fnv_world::sky::region_at(weather_regions, worldspace, pos[0], pos[1]) {
        let fid = FormId(rw.form_id);
        let def = region_defs.and_then(|m| m.get(&fid));
        return Some(BiomeInfo {
            region_id: fid,
            edid: edid_of.and_then(|m| m.get(&fid).cloned()),
            map_name: def.and_then(|d| d.map.as_ref().map(|(n, _)| n.clone())),
            priority: rw.priority,
            is_border: def.is_some_and(|d| d.border),
        });
    }
    // Fallback to map-named RegionDefs when no weather-overriding region covers the point.
    let defs = region_defs?;
    let ws = FormId(worldspace);
    let mut best: Option<(u8, FormId, &fnv_game::data::RegionDef)> = None;
    for (&fid, def) in defs {
        if def.world != Some(ws) || !def.contains(pos[0], pos[1]) {
            continue;
        }
        let prio = def.map.as_ref().map_or(0, |(_, p)| *p);
        let better = match best {
            None => true,
            Some((bp, bf, _)) => prio > bp || (prio == bp && fid < bf),
        };
        if better {
            best = Some((prio, fid, def));
        }
    }
    best.map(|(priority, region_id, def)| BiomeInfo {
        region_id,
        edid: edid_of.and_then(|m| m.get(&region_id).cloned()),
        map_name: def.map.as_ref().map(|(n, _)| n.clone()),
        priority,
        is_border: def.border,
    })
}

// ---------------------------------------------------------------------------
// 5. Layered Time-Scale (`Sandevistan` / Bullet-Time / Superhot), Per-Frame
//    Vanilla Control Intercept (`consume_control`) & Safe Actor Ragdoll
// ---------------------------------------------------------------------------

/// Positive finite bounds for layered time-scale overrides [design].
pub const MIN_TIME_SCALE: f32 = 0.05;
pub const MAX_TIME_SCALE: f32 = 4.0;

/// Owner-keyed layered world & player time-scale modifiers (Code Mods 0.2 Phase 2B).
/// Empty-layer fast path preserves vanilla `sgtm` / Turbo / VATS untouched!
#[derive(Resource, Debug, Default, Clone)]
pub struct TimeScaleLayerState {
    pub world_scale: ScalarLayers,
    pub player_scale: ScalarLayers,
}

impl TimeScaleLayerState {
    pub fn is_empty(&self) -> bool {
        self.world_scale.is_empty() && self.player_scale.is_empty()
    }

    /// Set a layered world and/or player time-scale override (`0.05..=4.0`).
    /// Rejects non-finite values or values outside `(0.0, +inf)` (clamped to `[0.05, 4.0]` on fold).
    #[allow(clippy::too_many_arguments)]
    pub fn set_time_scale(
        &mut self,
        owner: &str,
        layer_name: &str,
        priority: i32,
        load_ordinal: u32,
        weight: f32,
        mode: BlendOp,
        world_scale: Option<f32>,
        player_scale: Option<f32>,
    ) -> bool {
        if owner.is_empty()
            || layer_name.is_empty()
            || !weight.is_finite()
            || !(0.0..=1.0).contains(&weight)
            || (world_scale.is_none() && player_scale.is_none())
        {
            return false;
        }
        let valid_scale = |o: Option<f32>| {
            o.is_none_or(|v| v.is_finite() && (mode == BlendOp::Add || v > 0.0))
        };
        if !valid_scale(world_scale) || !valid_scale(player_scale) {
            return false;
        }
        let key = ModLayerKey::new(owner, layer_name);
        if let Some(ws) = world_scale {
            self.world_scale.set(
                key.clone(),
                ModLayer { priority, load_ordinal, weight, mode, value: ws },
            );
        } else {
            self.world_scale.clear_layer(owner, layer_name);
        }
        if let Some(ps) = player_scale {
            self.player_scale.set(
                key,
                ModLayer { priority, load_ordinal, weight, mode, value: ps },
            );
        } else {
            self.player_scale.clear_layer(owner, layer_name);
        }
        true
    }

    pub fn effective_world_scale(&self) -> f32 {
        self.world_scale.fold(1.0, MIN_TIME_SCALE, MAX_TIME_SCALE)
    }

    pub fn effective_player_scale(&self) -> f32 {
        self.player_scale.fold(1.0, MIN_TIME_SCALE, MAX_TIME_SCALE)
    }

    /// Compensation multiplier applied to `PlayerTimeScale` so the player runs at
    /// `effective_player_scale` while the world virtual clock runs at `effective_world_scale`
    /// (e.g. Sandevistan: world 0.15, player 0.85 -> compensation = 5.667x).
    pub fn player_compensation(&self) -> f32 {
        if self.is_empty() {
            return 1.0;
        }
        let ws = self.effective_world_scale();
        let ps = if self.player_scale.is_empty() {
            ws
        } else {
            self.effective_player_scale()
        };
        (ps / ws).clamp(MIN_TIME_SCALE / MAX_TIME_SCALE, MAX_TIME_SCALE / MIN_TIME_SCALE)
    }

    pub fn clear_layer(&mut self, owner: &str, layer_name: &str) -> bool {
        let mut removed = false;
        removed |= self.world_scale.clear_layer(owner, layer_name);
        removed |= self.player_scale.clear_layer(owner, layer_name);
        removed
    }

    pub fn retire_owner(&mut self, owner: &str) -> usize {
        self.world_scale.retire_owner(owner) + self.player_scale.retire_owner(owner)
    }
}

/// Parse a user/mod-facing vanilla control name into [`Control`] for `consume_control`.
pub fn parse_control_name(name: &str) -> Option<Control> {
    let norm = name.trim().to_ascii_lowercase().replace(['-', '_', ' '], "");
    Some(match norm.as_str() {
        "forward" => Control::Forward,
        "back" | "backward" => Control::Back,
        "left" | "slideleft" | "strafeleft" => Control::SlideLeft,
        "right" | "slideright" | "straferight" => Control::SlideRight,
        "attack" | "use" | "fire" => Control::Use,
        "activate" | "interact" => Control::Activate,
        "block" | "aim" | "ironsights" => Control::Block,
        "readyitem" | "reload" | "ready" => Control::ReadyItem,
        "sneak" | "crouch" | "crouchsneak" => Control::CrouchSneak,
        "run" | "walk" => Control::Run,
        "alwaysrun" => Control::AlwaysRun,
        "automove" => Control::AutoMove,
        "jump" => Control::Jump,
        "togglepov" | "pov" | "camera" => Control::TogglePov,
        "menumode" | "pipboy" => Control::MenuMode,
        "rest" | "wait" => Control::Rest,
        "vats" => Control::Vats,
        "hotkey1" => Control::Hotkey1,
        "ammoswap" | "hotkey2" => Control::AmmoSwap,
        "hotkey3" => Control::Hotkey3,
        "hotkey4" => Control::Hotkey4,
        "hotkey5" => Control::Hotkey5,
        "hotkey6" => Control::Hotkey6,
        "hotkey7" => Control::Hotkey7,
        "hotkey8" => Control::Hotkey8,
        "quicksave" => Control::QuickSave,
        "quickload" => Control::QuickLoad,
        "grab" => Control::Grab,
        "sprint" => Control::Sprint,
        "lowerweapon" => Control::LowerWeapon,
        "pipboyglance" => Control::PipBoyGlance,
        "photomode" => Control::PhotoMode,
        _ => return None,
    })
}

/// Per-frame vanilla control intercept state (`consume_control(owner, control_name)`).
/// Cleared automatically every frame in `PreUpdate` AND on owner retirement so no vanilla
/// control can ever remain permanently suppressed!
#[derive(Resource, Debug, Default, Clone)]
pub struct ControlConsumeState {
    entries: Vec<(String, Control)>,
}

impl ControlConsumeState {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Suppress a named vanilla [`Control`] for the current frame only.
    pub fn consume_control(&mut self, owner: &str, control_name: &str) -> bool {
        let Some(control) = parse_control_name(control_name) else {
            return false;
        };
        self.consume(owner, control)
    }

    /// Suppress `control` for the current frame only.
    pub fn consume(&mut self, owner: &str, control: Control) -> bool {
        if owner.is_empty() {
            return false;
        }
        if !self.entries.iter().any(|(o, c)| o == owner && *c == control) {
            self.entries.push((owner.to_string(), control));
        }
        true
    }

    #[inline]
    pub fn is_consumed(&self, control: Control) -> bool {
        self.entries.iter().any(|(_, c)| *c == control)
    }

    /// Clear all per-frame suppressions (runs automatically every `PreUpdate`).
    pub fn clear_frame(&mut self) {
        self.entries.clear();
    }

    /// Retire all suppressions owned by `owner`.
    pub fn retire_owner(&mut self, owner: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|(o, _)| o != owner);
        before - self.entries.len()
    }
}

fn clear_consumed_controls(mut consumed: ResMut<ControlConsumeState>) {
    if !consumed.is_empty() {
        consumed.clear_frame();
    }
}

/// Why [`set_ragdoll`] refused a target reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RagdollError {
    InvalidOrUnloaded,
    NotAnActor,
    PlayerUnsupported,
    ActorDead,
    CannotKnockDown,
}

/// Safely toggle live actor ragdoll state via `fnv_game::unconscious` with strict guardrails
/// requiring a loaded live NPC body in [`PhysState::npcs`] and rejecting invalid, unloaded,
/// non-actor, player, or dead references.
pub fn set_ragdoll(
    sim: &SimState,
    phys: &PhysState,
    game: &mut fnv_game::Game<'_>,
    target_ref: FormId,
    enabled: bool,
) -> Result<bool, RagdollError> {
    if target_ref == FormId::PLAYER_REF {
        return Err(RagdollError::PlayerUnsupported);
    }
    if target_ref.0 == 0 || !sim.present(target_ref.0) || !phys.npcs.contains_key(&target_ref.0) {
        return Err(RagdollError::InvalidOrUnloaded);
    }
    if !sim.is_actor(target_ref.0) {
        return Err(RagdollError::NotAnActor);
    }
    if game.is_dead(target_ref) {
        return Err(RagdollError::ActorDead);
    }
    if enabled {
        if !game.can_knock_down(target_ref) {
            return Err(RagdollError::CannotKnockDown);
        }
        Ok(game.knock_down(target_ref, None, [0.0; 3]))
    } else if game.knockout(target_ref).is_some() {
        game.end_knockout(target_ref);
        Ok(true)
    } else {
        Ok(false)
    }
}

// ---------------------------------------------------------------------------
// 6. Plugin Registration & Unified Owner Retirement
// ---------------------------------------------------------------------------

/// Retire all Phase 2B state (dynamic input, control intercepts, camera layers/trauma,
/// time-scale layers, hook subscriptions, and physics modifiers/tethers/grabs) owned by `owner`.
#[allow(clippy::too_many_arguments)]
pub fn retire_owner_all(
    owner: &str,
    input: &mut DynamicInputRegistry,
    consumed: &mut ControlConsumeState,
    camera: &mut CameraLayerState,
    time_scale: &mut TimeScaleLayerState,
    hooks: &mut Phase2bEventQueue,
    phys: &mut PhysState,
) {
    input.retire_owner(owner);
    consumed.retire_owner(owner);
    camera.retire_owner(owner);
    time_scale.retire_owner(owner);
    hooks.retire_owner(owner);
    phys.codemod_retire_owner(owner);
}

pub struct CodemodPhase2bPlugin;

impl Plugin for CodemodPhase2bPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(DynamicInputRegistry::new())
            .init_resource::<ControlConsumeState>()
            .init_resource::<CameraLayerState>()
            .init_resource::<TimeScaleLayerState>()
            .init_resource::<Phase2bEventQueue>()
            .add_systems(PreUpdate, restore_camera_cosmetics)
            .add_systems(OnExit(PlayState::Playing), clear_consumed_controls)
            .add_systems(
                Update,
                snapshot_dynamic_input
                    .in_set(PlaySet::Input)
                    .after(crate::player::mouse_look),
            )
            .add_systems(
                Update,
                (observe_weapon_fire, clear_consumed_controls)
                    .after(PlaySet::Activation)
                    .before(PlaySet::Scripts),
            )
            .add_systems(
                Update,
                drain_reload_hooks
                    .in_set(PlaySet::Scripts),
            )
            .add_systems(
                Update,
                apply_camera_cosmetics
                    .in_set(PlaySet::Sync)
                    .after(crate::aim_zoom::zoom)
                    .after(crate::dialogue_zoom::apply),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_world::sky::RegionWeather;

    #[test]
    fn dynamic_input_registration_edges_focus_loss_and_owner_cleanup() {
        let vanilla = Bindings::game_defaults();
        let mut reg = DynamicInputRegistry::new();

        // Register a bind that overlaps vanilla Jump (Space) -> reported, vanilla untouched!
        let jump_key = vanilla.get(Control::Jump).key.expect("vanilla jump has key");
        let r = reg
            .register_action("web_mod", "shoot_web", DynamicBind::key(jump_key), &vanilla)
            .expect("register succeeds");
        assert_eq!(r.conflicts_with_vanilla, Some(Control::Jump));
        assert_eq!(vanilla.get(Control::Jump).key, Some(jump_key), "vanilla binding must never be stolen");

        // Press -> hold -> focus loss -> synthetic release!
        reg.snapshot_with(true, AxisSnapshot { move_x: 0.5, move_y: 1.0, look_x: 2.0, look_y: -1.0 }, |b| {
            b.key == Some(jump_key)
        });
        assert!(reg.is_pressed("web_mod", "shoot_web"));
        assert!(reg.just_pressed("web_mod", "shoot_web"));
        assert!(!reg.just_released("web_mod", "shoot_web"));
        assert_eq!(reg.axis(InputAxis::MoveY), 1.0);
        assert_eq!(reg.peek_events().len(), 1);
        assert_eq!(reg.peek_events()[0].edge, InputEdge::Pressed);

        // Next frame still held -> no duplicate just_pressed event.
        reg.snapshot_with(true, AxisSnapshot::default(), |b| b.key == Some(jump_key));
        assert!(reg.is_pressed("web_mod", "shoot_web"));
        assert!(!reg.just_pressed("web_mod", "shoot_web"));
        assert!(reg.peek_events().is_empty());

        // Focus loss releases held actions and zeros axes cleanly.
        reg.set_window_focused(false);
        reg.snapshot_with(true, AxisSnapshot { move_x: 1.0, move_y: 1.0, look_x: 3.0, look_y: 3.0 }, |b| {
            b.key == Some(jump_key)
        });
        assert!(!reg.is_pressed("web_mod", "shoot_web"));
        assert!(reg.just_released("web_mod", "shoot_web"));
        assert_eq!(reg.axis(InputAxis::MoveX), 0.0);
        assert_eq!(reg.peek_events().len(), 1);
        assert_eq!(reg.peek_events()[0].edge, InputEdge::Released);

        // User override survives mod retirement & reload!
        reg.set_window_focused(true);
        assert!(reg.set_user_override("web_mod", "shoot_web", DynamicBind::key(KeyCode::KeyG), &vanilla));
        assert_eq!(reg.retire_owner("web_mod"), 1);
        assert!(reg.is_empty());
        let reloaded = reg
            .register_action("web_mod", "shoot_web", DynamicBind::key(jump_key), &vanilla)
            .unwrap();
        assert!(reloaded.used_user_override);
        assert_eq!(reloaded.active_bind, DynamicBind::key(KeyCode::KeyG));
    }

    #[test]
    fn camera_layers_fold_deterministically_and_restore_base_fov() {
        let mut cam = CameraLayerState::default();
        assert!(cam.is_empty());

        let base_fov = 75.0f32.to_radians();
        let mut t = Transform::from_rotation(Quat::IDENTITY);
        let mut p = Projection::Perspective(PerspectiveProjection { fov: base_fov, ..default() });

        // Empty-layer fast path makes zero writes.
        cam.apply_cosmetics(1.0 / 60.0, 1.0, true, &mut t, &mut p);
        assert_eq!(t.rotation, Quat::IDENTITY);
        let Projection::Perspective(pp) = &p else { panic!() };
        assert_eq!(pp.fov, base_fov);

        // Add banking roll + FOV boost + orbit clamp + trauma shake.
        assert!(cam.set_layer(
            "web_mod",
            "swing_cam",
            CameraLayerSpec {
                priority: 10,
                weight: 1.0,
                mode: BlendOp::Add,
                orbit_distance: Some(40.0),
                orbit_distance_max: Some(260.0),
                local_offset: Some([12.0, 0.0, 8.0]),
                roll_rad: Some(0.15),
                fov_offset_deg: Some(15.0),
                ..Default::default()
            }
        ));
        assert!(cam.add_trauma("web_mod", 0.5, 2.0, 0.05));

        let pose = cam.resolve_pose(170.0);
        assert_eq!(pose.orbit_distance, Some(210.0));
        assert_eq!(pose.orbit_distance_max, Some(260.0));
        assert_eq!(pose.local_offset, [12.0, 0.0, 8.0]);

        cam.apply_cosmetics(1.0 / 60.0, 0.37, true, &mut t, &mut p);
        assert_ne!(t.rotation, Quat::IDENTITY);
        let Projection::Perspective(pp) = &p else { panic!() };
        assert!((pp.fov.to_degrees() - 90.0).abs() < 1e-3, "expected 75 + 15 = 90 deg, got {}", pp.fov.to_degrees());

        // Pre-update restore brings back exact vanilla FOV and rotation!
        cam.restore_pre_cosmetic(&mut t, &mut p);
        assert!((t.rotation.angle_between(Quat::IDENTITY)) < 1e-5);
        let Projection::Perspective(pp) = &p else { panic!() };
        assert!((pp.fov - base_fov).abs() < 1e-6);

        // Owner retirement clears everything cleanly.
        assert!(cam.retire_owner("web_mod") >= 2);
        assert!(cam.is_empty());
    }

    #[test]
    fn hook_event_queue_gates_zero_overhead_when_unsubscribed_and_dedupes_crosshair_weather() {
        let mut q = Phase2bEventQueue::default();
        assert!(!q.wants(Phase2bHook::Jump));
        q.push(Phase2bEvent::Jump { actor: FormId::PLAYER_REF, feet: [0.0; 3] });
        assert!(q.is_empty(), "unsubscribed hook must not queue events");

        q.subscribe("mod_a", Phase2bHook::Jump);
        q.subscribe("mod_a", Phase2bHook::CrosshairTarget);
        q.subscribe("mod_a", Phase2bHook::WeatherTick);
        assert!(q.wants(Phase2bHook::Jump));

        q.push(Phase2bEvent::Jump { actor: FormId::PLAYER_REF, feet: [1.0, 2.0, 3.0] });
        q.record_crosshair_change(Some(FormId(0x1234)));
        q.record_crosshair_change(Some(FormId(0x1234))); // duplicate suppressed
        q.record_crosshair_change(None);
        q.record_weather_quantum(0x3C, 0x100, None, 0.0, 12.0, 42);
        q.record_weather_quantum(0x3C, 0x100, None, 0.0, 12.0, 42); // duplicate quantum suppressed

        let drained = q.drain();
        assert_eq!(drained.len(), 4);
        assert!(matches!(drained[0], Phase2bEvent::Jump { .. }));
        assert!(matches!(drained[1], Phase2bEvent::CrosshairTarget { previous: None, current: Some(FormId(0x1234)) }));
        assert!(matches!(drained[2], Phase2bEvent::CrosshairTarget { previous: Some(FormId(0x1234)), current: None }));
        assert!(matches!(drained[3], Phase2bEvent::WeatherTick { quantized_step: 42, .. }));

        assert!(q.retire_owner("mod_a"));
        assert!(!q.wants(Phase2bHook::Jump));
    }

    #[test]
    fn spatial_batch_query_dedupes_filters_and_sorts_deterministically_by_distance_then_form_id() {
        let candidates = vec![
            SpatialCandidate { form_id: FormId(30), base_id: Some(FormId(1)), form_type: Some(*b"NPC_"), pos: [100.0, 0.0, 0.0], is_actor: true, enabled: true },
            SpatialCandidate { form_id: FormId(10), base_id: Some(FormId(1)), form_type: Some(*b"NPC_"), pos: [100.0, 0.0, 0.0], is_actor: true, enabled: true },
            SpatialCandidate { form_id: FormId(10), base_id: Some(FormId(1)), form_type: Some(*b"NPC_"), pos: [100.0, 0.0, 0.0], is_actor: true, enabled: true }, // dup
            SpatialCandidate { form_id: FormId(20), base_id: Some(FormId(2)), form_type: Some(*b"STAT"), pos: [50.0, 0.0, 0.0], is_actor: false, enabled: true },
            SpatialCandidate { form_id: FormId(40), base_id: Some(FormId(1)), form_type: Some(*b"NPC_"), pos: [10.0, 0.0, 0.0], is_actor: true, enabled: false }, // disabled
            SpatialCandidate { form_id: FormId(50), base_id: Some(FormId(1)), form_type: Some(*b"NPC_"), pos: [500.0, 0.0, 0.0], is_actor: true, enabled: true }, // out of radius
        ];

        // Actors only: FormId(10) before FormId(30) on tied distance 100.
        let actors = filter_and_sort_spatial(candidates.clone(), [0.0; 3], 200.0, true, None, 10);
        assert_eq!(actors.iter().map(|h| h.form_id).collect::<Vec<_>>(), vec![FormId(10), FormId(30)]);

        // All refs with max_count = 2: STAT(20) at d=50, then NPC(10) at d=100.
        let refs = filter_and_sort_spatial(candidates.clone(), [0.0; 3], 200.0, false, None, 2);
        assert_eq!(refs.iter().map(|h| h.form_id).collect::<Vec<_>>(), vec![FormId(20), FormId(10)]);

        // Filtered by form_type = STAT.
        let stats = filter_and_sort_spatial(candidates, [0.0; 3], 200.0, false, Some(&[*b"STAT"]), 10);
        assert_eq!(stats.iter().map(|h| h.form_id).collect::<Vec<_>>(), vec![FormId(20)]);
    }

    #[test]
    fn get_biome_resolves_region_at_with_region_def_metadata() {
        let rw = RegionWeather {
            form_id: 0x000A_0001,
            edid: Some("WeatherGoodsprings".to_string()),
            world: Some(0x3C),
            priority: 50,
            flags: fnv_world::sky::REGION_WEATHER_OVERRIDE,
            areas: vec![vec![[-100.0, -100.0], [100.0, -100.0], [100.0, 100.0], [-100.0, 100.0]]],
            weathers: vec![],
        };
        let mut defs = HashMap::new();
        defs.insert(
            FormId(0x000A_0001),
            fnv_game::data::RegionDef {
                world: Some(FormId(0x3C)),
                areas: vec![vec![[-100.0, -100.0], [100.0, -100.0], [100.0, 100.0], [-100.0, 100.0]]],
                weathers: None,
                map: Some(("Goodsprings Valley".to_string(), 50)),
                border: false,
            },
        );
        let mut edids = HashMap::new();
        edids.insert(FormId(0x000A_0001), "WeatherGoodsprings".to_string());

        let biome = get_biome(0x3C, [10.0, 20.0, 0.0], &[rw], Some(&defs), Some(&edids)).expect("inside region");
        assert_eq!(biome.region_id, FormId(0x000A_0001));
        assert_eq!(biome.edid.as_deref(), Some("WeatherGoodsprings"));
        assert_eq!(biome.map_name.as_deref(), Some("Goodsprings Valley"));
        assert_eq!(biome.priority, 50);
        assert!(!biome.is_border);
    }

    #[test]
    fn phys_state_codemod_bridge_and_retire_owner_all_clean_up_completely() {
        let mut phys = PhysState::default();
        let floor = fnv_collide::CollisionObject {
            node: None,
            node_block: 0,
            node_transform: fnv_collide::Iso::IDENTITY,
            body_transform: fnv_collide::Iso::IDENTITY,
            motion: fnv_collide::Motion::Static,
            layer: 1,
            mass: 0.0,
            friction: 0.5,
            restitution: 0.0,
            shape: fnv_collide::Shape::Box { half_extents: [500.0, 500.0, 50.0] }.into(),
            shell: 0.0,
            material: Some(12),
            wind: false,
        };
        phys.world.add_ref(
            &fnv_phys::RefPose {
                form_id: 500,
                position: [0.0, 0.0, -50.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[floor],
        );
        phys.player = Some(phys.world.add_character(0, fnv_phys::CharacterParams::default(), [0.0, 0.0, 2.0]));

        assert!(phys.codemod_set_velocity(FormId::PLAYER_REF.0, [100.0, 0.0, 200.0]));
        assert_eq!(phys.codemod_get_velocity(FormId::PLAYER_REF.0), Some([100.0, 0.0, 200.0]));
        assert!(phys.codemod_add_impulse(FormId::PLAYER_REF.0, [0.0, 50.0, 0.0]));
        assert_eq!(phys.codemod_get_velocity(FormId::PLAYER_REF.0), Some([100.0, 50.0, 200.0]));
        assert!(phys.codemod_set_gravity_scale("web_mod", "g", FormId::PLAYER_REF.0, 0, 0, 1.0, BlendOp::Override, 0.5));
        assert!(phys.codemod_set_air_control("web_mod", "air", FormId::PLAYER_REF.0, 0, 0, 1.0, BlendOp::Override, 2.0));
        assert!(phys.codemod_set_speed_multiplier("web_mod", "spd", FormId::PLAYER_REF.0, 0, 0, 1.0, BlendOp::Multiply, 1.5));
        assert!(phys
            .codemod_attach_tether("web_mod", FormId::PLAYER_REF.0, [0.0, 0.0, 500.0], 200.0, 10.0, 2.0, fnv_phys::TetherMode::Pendulum)
            .is_ok());
        assert!(phys.codemod_tether_state(FormId::PLAYER_REF.0).is_some());

        let mut input = DynamicInputRegistry::new();
        let vanilla = Bindings::game_defaults();
        input
            .register_action("web_mod", "swing", DynamicBind::key(KeyCode::KeyF), &vanilla)
            .unwrap();
        let mut cam = CameraLayerState::default();
        cam.set_layer("web_mod", "tilt", CameraLayerSpec { roll_rad: Some(0.1), ..Default::default() });
        let mut hooks = Phase2bEventQueue::default();
        hooks.subscribe("web_mod", Phase2bHook::MovementTick);
        let mut consumed = ControlConsumeState::default();
        consumed.consume_control("web_mod", "Jump");
        let mut ts = TimeScaleLayerState::default();
        ts.set_time_scale("web_mod", "sandy", 10, 0, 1.0, BlendOp::Override, Some(0.15), Some(0.85));

        retire_owner_all("web_mod", &mut input, &mut consumed, &mut cam, &mut ts, &mut hooks, &mut phys);

        assert!(input.is_empty());
        assert!(consumed.is_empty());
        assert!(cam.is_empty());
        assert!(ts.is_empty());
        assert!(!hooks.wants(Phase2bHook::MovementTick));
        assert!(phys.codemod_tether_state(FormId::PLAYER_REF.0).is_none());
        assert!(phys.player.as_ref().unwrap().modifiers.is_empty());
    }

    #[test]
    fn layered_time_scale_supports_sandevistan_bullet_time_clamping_and_auto_revert() {
        let mut ts = TimeScaleLayerState::default();
        assert!(ts.is_empty());
        assert_eq!(ts.effective_world_scale(), 1.0);
        assert_eq!(ts.effective_player_scale(), 1.0);
        assert_eq!(ts.player_compensation(), 1.0);

        // Reject invalid inputs.
        assert!(!ts.set_time_scale("", "a", 0, 0, 1.0, BlendOp::Override, Some(0.5), None));
        assert!(!ts.set_time_scale("m", "a", 0, 0, 1.0, BlendOp::Override, Some(f32::NAN), None));
        assert!(!ts.set_time_scale("m", "a", 0, 0, 1.0, BlendOp::Override, Some(0.0), None));

        // Sandevistan: world at 0.15, player at 0.85 -> compensation ~5.667x.
        assert!(ts.set_time_scale("sandy", "cyber", 10, 1, 1.0, BlendOp::Override, Some(0.15), Some(0.85)));
        assert!((ts.effective_world_scale() - 0.15).abs() < 1e-5);
        assert!((ts.effective_player_scale() - 0.85).abs() < 1e-5);
        assert!((ts.player_compensation() - (0.85 / 0.15)).abs() < 1e-3);

        // Extreme values clamp safely into [0.05, 4.0].
        assert!(ts.set_time_scale("superhot", "freeze", 20, 2, 1.0, BlendOp::Override, Some(0.001), Some(99.0)));
        assert_eq!(ts.effective_world_scale(), MIN_TIME_SCALE);
        assert_eq!(ts.effective_player_scale(), MAX_TIME_SCALE);

        // Retire superhot -> reverts cleanly to Sandevistan; retire sandy -> vanilla 1.0x!
        assert_eq!(ts.retire_owner("superhot"), 2);
        assert!((ts.effective_world_scale() - 0.15).abs() < 1e-5);
        assert_eq!(ts.retire_owner("sandy"), 2);
        assert!(ts.is_empty());
        assert_eq!(ts.effective_world_scale(), 1.0);
        assert_eq!(ts.player_compensation(), 1.0);
    }

    #[test]
    fn consume_control_intercepts_for_one_frame_and_clears_on_frame_or_retire() {
        let mut c = ControlConsumeState::default();
        assert_eq!(parse_control_name("Jump"), Some(Control::Jump));
        assert_eq!(parse_control_name("Sneak"), Some(Control::CrouchSneak));
        assert_eq!(parse_control_name("TogglePOV"), Some(Control::TogglePov));
        assert_eq!(parse_control_name("Attack"), Some(Control::Use));
        assert_eq!(parse_control_name("NonExistentBind"), None);

        assert!(c.consume_control("dodge_mod", "Jump"));
        assert!(c.consume_control("parry_mod", "Block"));
        assert!(c.is_consumed(Control::Jump));
        assert!(c.is_consumed(Control::Block));
        assert!(!c.is_consumed(Control::Activate));

        // Owner retirement clears only that owner's suppressions.
        assert_eq!(c.retire_owner("dodge_mod"), 1);
        assert!(!c.is_consumed(Control::Jump));
        assert!(c.is_consumed(Control::Block));

        // Automatic per-frame clear prevents any control from ever staying stuck.
        c.clear_frame();
        assert!(c.is_empty());
        assert!(!c.is_consumed(Control::Block));
    }

    #[test]
    fn camera_full_pose_takeover_and_movement_lock_revert_cleanly() {
        let mut cam = CameraLayerState::default();
        assert!(!cam.locks_player_movement());

        assert!(cam.set_layer(
            "bullet_cam",
            "shot_follow",
            CameraLayerSpec {
                priority: 50,
                weight: 1.0,
                mode: BlendOp::Override,
                override_pos: Some([100.0, 200.0, 300.0]),
                look_at: Some([400.0, 200.0, 280.0]),
                lock_player_movement: true,
                ..Default::default()
            }
        ));
        assert!(cam.locks_player_movement());
        let pose = cam.resolve_pose(170.0);
        assert_eq!(pose.override_pos, Some([100.0, 200.0, 300.0]));
        assert_eq!(pose.look_at, Some([400.0, 200.0, 280.0]));
        assert!(pose.lock_player_movement);

        assert!(cam.clear_layer("bullet_cam", "shot_follow"));
        assert!(!cam.locks_player_movement());
        assert!(cam.is_empty());
    }

    #[test]
    fn consume_control_schedule_survives_scripts_to_next_frame_input_and_clears_after() {
        #[derive(Resource, Default)]
        struct TestHarness {
            frame: u32,
            jump_seen_in_input: Vec<bool>,
        }

        fn mock_vanilla_input(
            input: ControlInput,
            mut intent: ResMut<MoveIntent>,
            mut harness: ResMut<TestHarness>,
        ) {
            intent.jump = input.pressed(Control::Jump);
            harness.jump_seen_in_input.push(intent.jump);
        }

        fn mock_codemod_scripts(
            mut consumed: ResMut<ControlConsumeState>,
            mut harness: ResMut<TestHarness>,
        ) {
            harness.frame += 1;
            // Frame 1: suppress Jump for Frame 2's Input; Frame 2: do NOT re-assert;
            // Frame 4: assert again before leaving PlayState::Playing.
            if harness.frame == 1 || harness.frame == 4 {
                assert!(consumed.consume_control("dodge_mod", "Jump"));
            }
        }

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .init_state::<PlayState>()
            .configure_sets(
                Update,
                (PlaySet::Input, PlaySet::Physics, PlaySet::Activation, PlaySet::Scripts, PlaySet::Ui, PlaySet::Sync).chain(),
            )
            .init_resource::<Bindings>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<MoveIntent>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<TestHarness>()
            .add_message::<WindowFocused>()
            .add_message::<crate::combat::ShotFired>()
            .add_plugins(CodemodPhase2bPlugin)
            .add_systems(Update, mock_vanilla_input.in_set(PlaySet::Input))
            .add_systems(Update, mock_codemod_scripts.in_set(PlaySet::Scripts));

        // Hold vanilla Space (Jump) throughout all frames.
        let jump_key = app.world().resource::<Bindings>().get(Control::Jump).key.expect("vanilla Jump key");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(jump_key);

        // Frame 1: Jump not yet consumed during Input -> true; Scripts consumes Jump for Frame 2.
        app.update();
        // Frame 2: Input sees Jump suppressed -> false; clear_consumed_controls clears before Scripts(2).
        app.update();
        // Frame 3: Input sees Jump restored -> true!
        app.update();
        assert_eq!(
            app.world().resource::<TestHarness>().jump_seen_in_input,
            vec![true, false, true],
            "consume_control in Scripts(N) must suppress Input(N+1) and clear cleanly for Input(N+2)"
        );

        // Frame 4: Scripts asserts consume_control, then transition out of Playing -> OnExit clears it
        // BEFORE Frame 5's Input runs (so Frame 5 sees Jump = true, proving OnExit fired!).
        app.update();
        assert!(app.world().resource::<ControlConsumeState>().is_consumed(Control::Jump));
        app.world_mut().resource_mut::<NextState<PlayState>>().set(PlayState::Menu);
        app.update();
        assert!(
            app.world().resource::<ControlConsumeState>().is_empty(),
            "leaving PlayState::Playing must clear any active control suppressions"
        );
        assert_eq!(
            app.world().resource::<TestHarness>().jump_seen_in_input,
            vec![true, false, true, true, true],
            "OnExit(PlayState::Playing) must clear suppressions before next Update"
        );
    }

    #[test]
    fn set_ragdoll_rejects_player_zero_and_unloaded_actor_refs() {
        let lo = fnv_esm::LoadOrder::new(&[]).unwrap();
        let sim = SimState::new_with_mod_roots(
            &lo,
            &fnv_esm::Schema::default(),
            &fnv_world::WorldIndex::default(),
            &[],
        );
        let phys = PhysState::default();
        let mut script = crate::script::ScriptState::over_plugins(&[]);
        let game = &mut script.rt.as_mut().unwrap().game;

        // Player ref and zero FormID are rejected immediately.
        assert_eq!(
            phys.codemod_set_ragdoll(&sim, game, FormId::PLAYER_REF, true),
            Err(RagdollError::PlayerUnsupported)
        );
        assert_eq!(
            phys.codemod_set_ragdoll(&sim, game, FormId(0), true),
            Err(RagdollError::InvalidOrUnloaded)
        );

        // Unknown / unloaded actor ref: `sim.present()` returns true by default, but `phys.npcs`
        // has no loaded actor body -> MUST return `InvalidOrUnloaded`!
        let unloaded = FormId(0x0001_2345);
        assert!(sim.present(unloaded.0));
        assert_eq!(
            phys.codemod_set_ragdoll(&sim, game, unloaded, true),
            Err(RagdollError::InvalidOrUnloaded)
        );
    }
}
