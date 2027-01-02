//! Code Mods 0.3.1 `viewmodel` (#8654): keyframed motions a mod plays on the first-person
//! weapon and arms, such as a rifle bash, a pistol whip or an inspect.
//!
//! A motion starts at rest, eases (smoothstep) from key to key and is back at rest
//! `settle` seconds after its last key (`fnv_codemod::phase2b1::ViewMotionSpec::pose_at`).
//! Each frame the motions playing add up into one [`SwayPose`]: a turn about the eye and a
//! move in the view's frame (x right, y ahead, z up). `player_body::drive_body` puts it
//! after the arms' own sway, lowering and sprint poses (`weapon_lower::then`), so the arms
//! and the weapon in them move together [design]. A mod has at most
//! [`MAX_VIEW_MOTIONS_PER_MOD`] playing (the oldest makes way); its motions end when it
//! stops them (`stop-motions`) or stops itself.

use bevy::prelude::*;
use nvf_codemods::codemod_p2a::fnv_codemod;
use fnv_codemod::modifiers::OwnerScope;
use fnv_codemod::phase2b1::{Phase2b1Action, Phase2b1Command, ViewMotionSpec, MAX_VIEW_MOTIONS_PER_MOD};
use fnv_codemod::ScopeEvent;

use crate::view_sway::SwayPose;

/// How long `stop-motions` takes to bring the arms back to rest, seconds [design].
const STOP_SECONDS: f32 = 0.12;

struct Playing {
    owner: OwnerScope,
    spec: ViewMotionSpec,
    t: f32,
    /// Stopped: eases from `from` to rest over `STOP_SECONDS`, `t` counting that.
    from: Option<SwayPose>,
}

/// The mods' motions playing, and this frame's pose of them all.
#[derive(Resource)]
pub struct CodemodViewMotions {
    playing: Vec<Playing>,
    /// This frame's pose, for `drive_body`.
    pub pose: SwayPose,
}

impl Default for CodemodViewMotions {
    fn default() -> Self {
        Self { playing: Vec::new(), pose: SwayPose::NONE }
    }
}

/// A motion's pose at `t` seconds in, as a turn about the eye and a move.
pub fn sway_of(spec: &ViewMotionSpec, t: f32) -> SwayPose {
    let (o, turn) = spec.pose_at(t);
    if o == [0.0; 3] && turn == [0.0; 3] {
        return SwayPose::NONE;
    }
    let r = |d: f32| d.to_radians();
    SwayPose {
        rotation: Quat::from_rotation_z(r(turn[2])) * Quat::from_rotation_x(r(turn[0])) * Quat::from_rotation_y(r(turn[1])),
        offset: Vec3::from_array(o),
    }
}

impl CodemodViewMotions {
    /// Apply a mod's command or the end of its scope.
    pub fn apply(&mut self, action: Phase2b1Action) {
        match action {
            Phase2b1Action::Command(Phase2b1Command::PlayViewMotion { owner, spec }) => {
                let live = self.playing.iter().filter(|p| p.owner == owner).count();
                if live >= MAX_VIEW_MOTIONS_PER_MOD {
                    if let Some(i) = self.playing.iter().position(|p| p.owner == owner) {
                        self.playing.remove(i);
                    }
                }
                info!("codemod[{}]: viewmodel motion: {} keys, {:.2} s", owner.mod_id, spec.keys.len(), spec.length());
                self.playing.push(Playing { owner, spec, t: 0.0, from: None });
            }
            Phase2b1Action::Command(Phase2b1Command::StopViewMotions { owner }) => {
                for p in self.playing.iter_mut().filter(|p| p.owner == owner && p.from.is_none()) {
                    p.from = Some(sway_of(&p.spec, p.t));
                    p.t = 0.0;
                }
            }
            Phase2b1Action::Scope(ScopeEvent::OwnerRetired { owner, .. }) => {
                self.playing.retain(|p| p.owner != owner);
            }
            _ => {}
        }
    }

    /// Move the motions on by `dt` and sum this frame's pose; finished ones are dropped.
    pub fn step(&mut self, dt: f32) {
        let mut pose = SwayPose::NONE;
        self.playing.retain_mut(|p| {
            p.t += dt.max(0.0);
            let (this, done) = match p.from {
                Some(from) => {
                    let u = (p.t / STOP_SECONDS).clamp(0.0, 1.0);
                    let e = 1.0 - u * u * (3.0 - 2.0 * u);
                    (SwayPose { rotation: Quat::IDENTITY.slerp(from.rotation, e), offset: from.offset * e }, u >= 1.0)
                }
                None => (sway_of(&p.spec, p.t), p.t >= p.spec.length()),
            };
            pose = crate::weapon_lower::then(pose, this);
            !done
        });
        self.pose = pose;
    }
}

/// Take the mods' viewmodel commands and move the motions on (before the body is posed).
pub fn drive_codemod_view_motions(
    time: Res<Time>,
    bridge: Option<Res<nvf_codemods::codemod_p2b1::Phase2b1Bridge>>,
    mut motions: ResMut<CodemodViewMotions>,
) {
    if let Some(bridge) = bridge {
        for action in bridge.drain_view_motion_actions() {
            motions.apply(action);
        }
    }
    motions.step(time.delta_secs());
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
    use fnv_codemod::phase2b1::ViewMotionKey;

    fn owner(id: &str) -> OwnerScope {
        OwnerScope::new(SessionEpoch(1), id.to_string(), InstanceGeneration(1), TierKind::Gameplay)
    }

    fn jab() -> ViewMotionSpec {
        ViewMotionSpec { keys: vec![ViewMotionKey { time: 0.1, offset: [0.0, 12.0, 0.0], turn: [10.0, 0.0, 0.0] }], settle: 0.1 }
    }

    /// A motion reaches its key's pose, pitches the muzzle up for a positive x turn, comes
    /// back to rest and is dropped; two mods' motions add up; a mod's end drops its own.
    #[test]
    fn motions_reach_their_keys_add_up_and_end() {
        let mut m = CodemodViewMotions::default();
        m.apply(Phase2b1Action::Command(Phase2b1Command::PlayViewMotion { owner: owner("a"), spec: jab() }));
        m.step(0.1);
        assert!((m.pose.offset - Vec3::new(0.0, 12.0, 0.0)).length() < 1e-4, "{:?}", m.pose);
        let ahead = m.pose.rotation * Vec3::Y;
        assert!(ahead.z > 0.15, "a positive pitch raises the muzzle: {ahead:?}");
        m.apply(Phase2b1Action::Command(Phase2b1Command::PlayViewMotion { owner: owner("b"), spec: jab() }));
        m.step(0.0);
        assert!((m.pose.offset.y - 12.0).abs() < 1e-3, "b starts at rest");
        m.step(0.1);
        assert_eq!(m.playing.len(), 1, "a is over, b at its peak");
        assert!((m.pose.offset.y - 12.0).abs() < 1e-3);
        m.apply(Phase2b1Action::Scope(ScopeEvent::OwnerRetired { owner: owner("b"), reason: fnv_codemod::RetireReason::Unload, targets: vec![], released: vec![] }));
        m.step(0.0);
        assert!(m.playing.is_empty());
        assert_eq!(m.pose, SwayPose::NONE);
    }

    /// Stopping eases from where the motion was back to rest; a mod's fifth motion makes
    /// the oldest one way.
    #[test]
    fn stopping_eases_back_and_each_mod_has_four() {
        let mut m = CodemodViewMotions::default();
        m.apply(Phase2b1Action::Command(Phase2b1Command::PlayViewMotion { owner: owner("a"), spec: jab() }));
        m.step(0.1);
        m.apply(Phase2b1Action::Command(Phase2b1Command::StopViewMotions { owner: owner("a") }));
        m.step(STOP_SECONDS / 2.0);
        assert!((m.pose.offset.y - 6.0).abs() < 1e-3, "{:?}", m.pose);
        m.step(STOP_SECONDS);
        assert!(m.playing.is_empty());
        for _ in 0..MAX_VIEW_MOTIONS_PER_MOD + 1 {
            m.apply(Phase2b1Action::Command(Phase2b1Command::PlayViewMotion { owner: owner("a"), spec: jab() }));
        }
        assert_eq!(m.playing.len(), MAX_VIEW_MOTIONS_PER_MOD);
    }
}
