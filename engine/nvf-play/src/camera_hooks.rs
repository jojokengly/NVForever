//! Shared state hooks between `nvf-play` and `nvf-play-photo`.
//!
//! `nvf-play-photo` sits above `nvf-play` so `nvf-play` has zero dependency on it.
//! Systems inside `nvf-play` read these lightweight snapshot/request resources, which
//! `nvf-play-photo` owns and synchronizes immediately on every transition.

use bevy::prelude::*;
use fnv_sim::FormId;

/// Asked to open photo mode on the next frame in the world (the pause menu's entry).
/// Initialized by `nvf-play-photo`'s `PhotoModePlugin` so the pause menu knows whether
/// photo mode is in the build.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhotoRequest(pub bool);

/// Snapshot of Photo Mode state read by `nvf-play` systems (`aim_zoom`, `bindings`,
/// `corner_messages`, `pause`, `player`). Synchronized by `nvf-play-photo::photo_mode`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhotoModeState {
    /// Photo mode is open.
    pub on: bool,
    /// Photo mode is open and taking the controls this frame (no console or picker over it).
    pub active: bool,
    /// Opened in co-op: the shared world goes on, only this player's view holds.
    pub coop: bool,
}

impl PhotoModeState {
    /// Alone, photo mode holds the world as a menu does.
    pub fn holds_world(&self) -> bool {
        self.on && !self.coop
    }
}

/// The player's tweak: walking and running stay the player's while the kill camera plays
/// [design: docs/design/tweaks.md].
static MOVE_DURING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set by the Tweaks tab (`crate::tweaks`).
pub fn set_move_during(on: bool) {
    MOVE_DURING.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Walking and running are left to the player while the kill camera plays (the tweak).
pub fn move_during() -> bool {
    MOVE_DURING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Snapshot of kill camera and classic VATS attack camera state read by `nvf-play` systems.
/// Synchronized by `nvf-play-photo::kill_cam`.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct KillCamState {
    pub active: bool,
    pub kill_playing: bool,
    pub attack_playing: bool,
    pub handled: u64,
    pub last_attack_path: Option<(u64, FormId)>,
    pub no_tracer: bool,
    pub time_scale: Option<f32>,
    pub player_scale: Option<f32>,
    pub applied_fov: Option<f32>,
    pub saved_fov: Option<f32>,
}

impl KillCamState {
    /// A kill or attack camera has the view.
    pub fn active(&self) -> bool {
        self.active
    }

    /// The newest attack-camera request seen: `vats_mode` waits until its own is.
    pub fn handled(&self) -> u64 {
        self.handled
    }

    /// A kill camera (not a classic VATS attack camera) is playing.
    pub fn kill_playing(&self) -> bool {
        self.kill_playing
    }

    /// An attack's camera is playing.
    pub fn attack_playing(&self) -> bool {
        self.attack_playing
    }

    /// The `(serial, path)` chosen for the most recent classic attack `Shoot` stage so
    /// `vats_mode::classic_cameras` can reuse the same `CPTH` path for `Fly` and `Hit`.
    pub fn last_attack_path(&self) -> Option<(u64, FormId)> {
        self.last_attack_path
    }

    /// The vertical field of view underneath `fov` (radians): `fov` itself unless
    /// `kill_cam` wrote a `CAMS` shot's `fov_x` over it.
    pub fn underlying(&self, fov: f32) -> f32 {
        match (self.applied_fov, self.saved_fov) {
            (Some(a), Some(b)) if a == fov => b,
            _ => fov,
        }
    }

    /// Whether the currently playing `CAMS` shot suppresses bullet tracers (`NO_TRACER`).
    pub fn no_tracer(&self) -> bool {
        self.no_tracer
    }

    /// The world clock's speed asked for by the playing shot (`script::time_multiplier`).
    pub fn time_scale(&self) -> Option<f32> {
        self.time_scale
    }

    /// How much faster than the world's clock the player goes while the playing shot plays.
    pub fn player_scale(&self) -> Option<f32> {
        self.player_scale
    }

    #[cfg(test)]
    pub(crate) fn set_test_attack_path(&mut self, serial: u64, path: FormId) {
        self.last_attack_path = Some((serial, path));
    }

    #[cfg(test)]
    pub(crate) fn set_test_handled(&mut self, serial: u64) {
        self.handled = serial;
    }

    #[cfg(test)]
    pub(crate) fn test_with_kill_show() -> Self {
        Self { active: true, kill_playing: true, ..Self::default() }
    }

    #[cfg(test)]
    pub(crate) fn clear_test_show(&mut self) {
        self.active = false;
        self.kill_playing = false;
        self.attack_playing = false;
        self.no_tracer = false;
        self.time_scale = None;
        self.player_scale = None;
    }

    #[cfg(test)]
    pub(crate) fn test_with_attack_show() -> Self {
        Self { active: true, attack_playing: true, ..Self::default() }
    }

    #[cfg(test)]
    pub(crate) fn set_test_attack(&mut self) {
        self.active = true;
        self.kill_playing = false;
        self.attack_playing = true;
    }

    #[cfg(test)]
    pub(crate) fn test_with_player_scale(kill: bool, time_global: f32, time_player: f32) -> Self {
        const SLOWEST: f32 = 0.02;
        const PLAYER_FASTEST: f32 = 1.1;
        let world = if time_global > 0.0 { time_global.clamp(SLOWEST, 1.0) } else { 1.0 };
        let asked = if time_player > 0.0 { time_player } else { 1.0 };
        let player_scale = asked.min(PLAYER_FASTEST / world.max(SLOWEST)).max(0.01);
        Self {
            active: true,
            kill_playing: kill,
            attack_playing: !kill,
            time_scale: Some(world),
            player_scale: Some(player_scale),
            ..Self::default()
        }
    }
}
