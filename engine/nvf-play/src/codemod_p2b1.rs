//! Live engine bridge for Code Mods 0.2 Phase 2B.1 (`hud-overlay` & `combat-pipeline`).
//!
//! Connects `fnv_codemod::Host` to `engine/nvforever` (`codemod_hud`,
//! `codemod_projectiles`) and `engine/nvf-play` (`combat` `on-pre-damage` &
//! custom projectile impact damage).

use bevy::prelude::*;
use fnv_codemod::modifiers::OwnerScope;
use fnv_codemod::owned_handles::HandleToken;
use fnv_codemod::phase2b1::{
    Phase2b1Action, Phase2b1Command, Phase2b1Host, ScreenPoint,
};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// Read-only main gameplay camera projection snapshot updated each frame by
/// `engine/nvforever/src/codemod_hud.rs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CameraProjectionSnapshot {
    /// Combined `clip_from_view * view_from_world` matrix in Bevy Y-up space.
    pub view_proj: Mat4,
    /// Camera world position in Bevy Y-up space.
    pub cam_pos: Vec3,
    /// Camera forward unit vector in Bevy Y-up space (`-Z` in camera local).
    pub cam_forward: Vec3,
    /// `true` once a live gameplay camera has published a valid matrix.
    pub valid: bool,
}

impl CameraProjectionSnapshot {
    /// Project a Fallout Z-up world position `[x, y, z]` into normalized
    /// `0.0..=1.0` screen space (top-left origin `(0, 0)` -> bottom-right `(1, 1)`).
    pub fn project_game_pos(&self, game_pos: [f32; 3]) -> Option<ScreenPoint> {
        if !self.valid || !game_pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let bevy_pos = crate::space::to_bevy(game_pos);
        let depth = (bevy_pos - self.cam_pos).dot(self.cam_forward);
        if !depth.is_finite() {
            return None;
        }
        let clip = self.view_proj * bevy_pos.extend(1.0);
        if !clip.w.is_finite() || clip.w.abs() < 1e-6 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        if !ndc.x.is_finite() || !ndc.y.is_finite() {
            return None;
        }
        // NDC: x in [-1, 1] left->right, y in [-1, 1] bottom->top.
        // Screen space: x in [0, 1] left->right, y in [0, 1] top->bottom.
        let x = (ndc.x + 1.0) * 0.5;
        let y = (1.0 - ndc.y) * 0.5;
        let on_screen = depth > 0.0 && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
        Some(ScreenPoint {
            x,
            y,
            depth,
            on_screen,
        })
    }
}

/// Authoritative impact request emitted by `engine/nvforever/src/codemod_projectiles.rs`
/// and applied in `engine/nvf-play/src/combat.rs`.
#[derive(Clone, Debug)]
pub struct CodemodProjectileImpact {
    pub shooter: Option<u32>,
    pub direct_target: Option<u32>,
    pub game_pos: [f32; 3],
    pub damage: f32,
    pub impact_radius: f32,
}

#[derive(Default)]
struct BridgeQueues {
    hud_actions: Vec<Phase2b1Action>,
    projectile_actions: Vec<Phase2b1Action>,
    finished_handles: Vec<(OwnerScope, HandleToken)>,
    radial_events: Vec<(String, u64, String)>,
    projectile_impacts: Vec<CodemodProjectileImpact>,
    melee_strikes: Vec<(OwnerScope, fnv_codemod::phase2b1::MeleeStrikeSpec)>,
    view_motion_actions: Vec<Phase2b1Action>,
    /// `ai-pursuit.set-approach` (#8668): actor as the mod names it, ring.
    ai_approaches: Vec<(u32, f32)>,
    /// `game-controls.set-blocked` (#8669) and scope ends.
    control_block_actions: Vec<Phase2b1Action>,
    /// `player-barrier` (#8670) and scope ends.
    player_wall_actions: Vec<Phase2b1Action>,
    /// `player-weapons.swap-to` (#8671): the items, in order.
    weapon_swaps: Vec<(OwnerScope, u32)>,
}

/// Shared bridge connecting `fnv_codemod::Host` to `codemod_hud`,
/// `codemod_projectiles`, and `combat`.
#[derive(Resource, Clone, Default)]
pub struct Phase2b1Bridge {
    queues: Arc<Mutex<BridgeQueues>>,
    camera: Arc<RwLock<CameraProjectionSnapshot>>,
}

impl Phase2b1Bridge {
    /// Publish the latest main gameplay camera projection snapshot.
    pub fn publish_camera(&self, snapshot: CameraProjectionSnapshot) {
        *self
            .camera
            .write()
            .unwrap_or_else(PoisonError::into_inner) = snapshot;
    }

    /// Report an expired or failed transient handle back to `OwnedHandleRegistry`.
    pub fn report_finished_handle(&self, owner: OwnerScope, token: HandleToken) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .finished_handles
            .push((owner, token));
    }

    /// Enqueue a radial menu selection for `on-event-v02` (`radial-select`) delivery.
    pub fn push_radial_select(&self, owner_mod_id: String, handle: u64, entry_id: String) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .radial_events
            .push((owner_mod_id, handle, entry_id));
    }

    /// Enqueue a custom projectile hit/detonation for authoritative combat damage.
    pub fn push_projectile_impact(&self, impact: CodemodProjectileImpact) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .projectile_impacts
            .push(impact);
    }

    pub fn drain_hud(&self) -> Vec<Phase2b1Action> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .hud_actions,
        )
    }

    pub fn drain_projectiles(&self) -> Vec<Phase2b1Action> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .projectile_actions,
        )
    }

    /// The `player-melee.strike` requests since the last combat step (#8651), at most
    /// [`fnv_codemod::phase2b1::MAX_MELEE_STRIKES_PER_STEP`] from each mod.
    pub fn drain_melee_strikes(&self) -> Vec<fnv_codemod::phase2b1::MeleeStrikeSpec> {
        let queued = std::mem::take(
            &mut self.queues.lock().unwrap_or_else(PoisonError::into_inner).melee_strikes,
        );
        let mut per_owner: Vec<(OwnerScope, usize)> = Vec::new();
        let mut out = Vec::new();
        for (owner, spec) in queued {
            let n = match per_owner.iter_mut().find(|(o, _)| *o == owner) {
                Some((_, n)) => n,
                None => {
                    per_owner.push((owner, 0));
                    &mut per_owner.last_mut().expect("just pushed").1
                }
            };
            if *n < fnv_codemod::phase2b1::MAX_MELEE_STRIKES_PER_STEP {
                *n += 1;
                out.push(spec);
            }
        }
        out
    }

    /// The `viewmodel` commands and scope ends since the last frame (#8654).
    pub fn drain_view_motion_actions(&self) -> Vec<Phase2b1Action> {
        std::mem::take(&mut self.queues.lock().unwrap_or_else(PoisonError::into_inner).view_motion_actions)
    }

    /// The `ai-pursuit` rings asked for since the last frame (#8668).
    pub fn drain_ai_approaches(&self) -> Vec<(u32, f32)> {
        std::mem::take(&mut self.queues.lock().unwrap_or_else(PoisonError::into_inner).ai_approaches)
    }

    /// The `game-controls.set-blocked` commands and scope ends since the last frame (#8669).
    pub fn drain_control_block_actions(&self) -> Vec<Phase2b1Action> {
        std::mem::take(&mut self.queues.lock().unwrap_or_else(PoisonError::into_inner).control_block_actions)
    }

    /// The `player-barrier` commands and scope ends since the last frame (#8670).
    pub fn drain_player_wall_actions(&self) -> Vec<Phase2b1Action> {
        std::mem::take(&mut self.queues.lock().unwrap_or_else(PoisonError::into_inner).player_wall_actions)
    }

    /// The `player-weapons.swap-to` items since the last frame (#8671).
    pub fn drain_weapon_swaps(&self) -> Vec<(OwnerScope, u32)> {
        std::mem::take(&mut self.queues.lock().unwrap_or_else(PoisonError::into_inner).weapon_swaps)
    }

    pub fn drain_projectile_impacts(&self) -> Vec<CodemodProjectileImpact> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .projectile_impacts,
        )
    }
}

impl Phase2b1Host for Phase2b1Bridge {
    fn world_to_screen(&self, pos: [f32; 3]) -> Option<ScreenPoint> {
        let snap = *self
            .camera
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        snap.project_game_pos(pos)
    }

    fn apply_action(&self, action: Phase2b1Action) {
        let mut q = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        match action {
            Phase2b1Action::Command(cmd) => match cmd {
                Phase2b1Command::SpawnProjectile { .. } => {
                    q.projectile_actions.push(Phase2b1Action::Command(cmd));
                }
                Phase2b1Command::MeleeStrike { owner, spec } => {
                    q.melee_strikes.push((owner, spec));
                }
                Phase2b1Command::PlayViewMotion { .. } | Phase2b1Command::StopViewMotions { .. } => {
                    q.view_motion_actions.push(Phase2b1Action::Command(cmd));
                }
                Phase2b1Command::SetAiApproach { actor, ring, .. } => {
                    q.ai_approaches.push((actor, ring));
                }
                Phase2b1Command::SetControlBlocked { .. } => {
                    q.control_block_actions.push(Phase2b1Action::Command(cmd));
                }
                Phase2b1Command::SetPlayerWall { .. } | Phase2b1Command::RemovePlayerWall { .. } => {
                    q.player_wall_actions.push(Phase2b1Action::Command(cmd));
                }
                Phase2b1Command::SwapWeapon { owner, item } => {
                    q.weapon_swaps.push((owner, item));
                }
                other => {
                    q.hud_actions.push(Phase2b1Action::Command(other));
                }
            },
            Phase2b1Action::Scope(event) => {
                q.hud_actions.push(Phase2b1Action::Scope(event.clone()));
                q.view_motion_actions.push(Phase2b1Action::Scope(event.clone()));
                q.control_block_actions.push(Phase2b1Action::Scope(event.clone()));
                q.player_wall_actions.push(Phase2b1Action::Scope(event.clone()));
                q.projectile_actions.push(Phase2b1Action::Scope(event));
            }
        }
    }

    fn drain_finished_handles(&self) -> Vec<(OwnerScope, HandleToken)> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .finished_handles,
        )
    }

    fn drain_radial_events(&self) -> Vec<(String, u64, String)> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .radial_events,
        )
    }
}

pub struct CodemodPhase2b1Plugin;

impl Plugin for CodemodPhase2b1Plugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Phase2b1Bridge>()
            .init_resource::<crate::codemod_barrier::CodemodPlayerWalls>()
            .add_systems(
                Update,
                crate::codemod_barrier::apply_codemod_player_walls
                    .after(crate::PlaySet::Input)
                    .before(crate::PlaySet::Physics),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::camera::CameraProjection;

    /// `player-melee.strike` (#8651) requests reach combat through the bridge, at most
    /// `MAX_MELEE_STRIKES_PER_STEP` from each mod per step.
    #[test]
    fn melee_strikes_are_queued_for_combat_and_capped_per_mod() {
        use fnv_codemod::phase2b1::{MeleeStrikeSpec, MAX_MELEE_STRIKES_PER_STEP};
        let bridge = Phase2b1Bridge::default();
        use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
        let owner = |id: &str| OwnerScope::new(SessionEpoch(1), id.to_string(), InstanceGeneration(1), TierKind::Gameplay);
        for i in 0..MAX_MELEE_STRIKES_PER_STEP + 2 {
            bridge.apply_action(Phase2b1Action::Command(Phase2b1Command::MeleeStrike {
                owner: owner("a"),
                spec: MeleeStrikeSpec { damage: i as f32, reach: None, delay: None },
            }));
        }
        bridge.apply_action(Phase2b1Action::Command(Phase2b1Command::MeleeStrike {
            owner: owner("b"),
            spec: MeleeStrikeSpec { damage: 99.0, reach: Some(150.0), delay: None },
        }));
        let strikes = bridge.drain_melee_strikes();
        assert_eq!(strikes.len(), MAX_MELEE_STRIKES_PER_STEP + 1);
        assert_eq!(strikes[0].damage, 0.0);
        assert_eq!(strikes.last(), Some(&MeleeStrikeSpec { damage: 99.0, reach: Some(150.0), delay: None }));
        assert!(bridge.drain_melee_strikes().is_empty(), "drained once");
    }

    #[test]
    fn camera_projection_maps_center_and_behind_camera() {
        // Camera at Bevy origin looking along -Z (which corresponds to Fallout +Y).
        let proj = PerspectiveProjection {
            fov: std::f32::consts::FRAC_PI_2,
            aspect_ratio: 16.0 / 9.0,
            near: 0.1,
            far: 1000.0,
            ..default()
        }
        .get_clip_from_view();
        let view = Transform::from_translation(Vec3::ZERO)
            .looking_to(Vec3::NEG_Z, Vec3::Y)
            .to_matrix()
            .inverse();
        let snap = CameraProjectionSnapshot {
            view_proj: proj * view,
            cam_pos: Vec3::ZERO,
            cam_forward: Vec3::NEG_Z,
            valid: true,
        };
        // Fallout (0, 100, 0) -> Bevy (0, 0, -100) is directly in front of camera.
        let front = snap.project_game_pos([0.0, 100.0, 0.0]).unwrap();
        assert!((front.x - 0.5).abs() < 1e-4);
        assert!((front.y - 0.5).abs() < 1e-4);
        assert!((front.depth - 100.0).abs() < 1e-3);
        assert!(front.on_screen);

        // Fallout (0, -100, 0) -> Bevy (0, 0, +100) is behind camera.
        let behind = snap.project_game_pos([0.0, -100.0, 0.0]).unwrap();
        assert!(behind.depth < 0.0);
        assert!(!behind.on_screen);
    }
}
