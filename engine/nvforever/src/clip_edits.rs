//! What scripts change about the clips the engine plays by itself: a gun's reload, a blow,
//! a walk. SetAnimSequenceFrequency (JIP LN), and kNVSE's SetAnimCurrentTime, SetAnimWeight,
//! AddAnimTextKey and SetAnimTextKeys used to reach only the sequences a script had started
//! and drawn objects' [observed in NVForever, 2026-12-26: a reload at frequency 0.5 took its
//! usual 1.28 s, and no added key ran].
//!
//! The game keeps what was asked (`fnv_extender::nvse_jip14`, `nvse_knvse`). Here it is put
//! on the actors' clips each frame ([`actors`]; the player's in `player_body.rs`), and the
//! weapon's cycle, which counts a clip's length by itself, is told how far its clip went
//! apart from the time that passed (`fnv_combat::attack::Cycle::move_clip`).
//!
//! A frequency stands in place of the file's own; the engine's rate for the clip (Agility on
//! a reload, a weapon's speed) still multiplies it [design]. A weight or a time is for the
//! clip as it plays now: the next time it starts it is whole again [design].
//!
//! Not reached yet: special idles, furniture clips and the jump clips.

use crate::anim_state::strip_meshes;
use crate::attack_anims::{AttackTimes, CombatPose, Move};
use crate::limbs::ActorRig;
use crate::locomotion::Locomotion;
use crate::weapons::WeaponHold;
use bevy::prelude::*;
use fnv_actor::weapon::Stage;
use fnv_combat::attack::ClipPart;
use fnv_extender::nvse_jip14::clip_frequency;
use fnv_extender::nvse_knvse::{with_added, ClipChange, KeyEdit};
use fnv_extender::traits::*;
use fnv_sim::FormId;
use nvf_assets::actor::{ActorCtx, ActorParts};
use nvf_assets::anim_play::Clip;
use nvf_assets::model::ModelCtx;
use nvf_play::script::ScriptState;
use std::collections::HashMap;
use std::sync::Arc;

/// The fastest a script's frequency plays a clip [design: as `object_anims`].
const FREQUENCY_MAX: f32 = 1e3;

pub struct ClipEditsPlugin;

impl Plugin for ClipEditsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<KeyEdits>().add_systems(
            Update,
            (
                read_keys.before(crate::attack_anims::start).before(nvf_play::player::BodySet),
                actors.after(crate::attack_anims::start).before(crate::locomotion::drive),
            ),
        );
    }
}

/// How many times a clip's own speed the frequency a script `set` gives it is; `None`
/// without one. `path` may start with `meshes\`.
pub fn script_rate(set: &[(String, f32)], clip: &Clip, path: &str) -> Option<f32> {
    if set.is_empty() {
        return None;
    }
    let f = clip_frequency(set, &clip.name, &strip_meshes(path))?.clamp(0.0, FREQUENCY_MAX);
    Some(if clip.frequency > 0.0 { f / clip.frequency } else { f })
}

type Keys = Vec<(f32, String)>;

/// One clip whose text keys scripts changed.
struct Edited {
    /// Kept, so that no other clip takes its address.
    clip: Arc<Clip>,
    all: Option<Keys>,
    own: HashMap<u32, Keys>,
}

/// The text keys scripts gave clips, by the clip's address: everything that acts on a
/// clip's keys (sounds, `ScriptLine:`, a blow's `Hit`) asks here. The clips stay the shared
/// ones, so nothing that plays starts again.
#[derive(Resource, Default, Clone)]
pub struct KeyEdits(Arc<HashMap<usize, Edited>>);

impl KeyEdits {
    /// The text keys `clip` has for `actor` now.
    pub fn keys<'a>(&'a self, actor: u32, clip: &'a Arc<Clip>) -> &'a [(f32, String)] {
        let edited = if self.0.is_empty() { None } else { self.0.get(&(Arc::as_ptr(clip) as usize)) };
        edited.and_then(|e| e.own.get(&actor).or(e.all.as_ref())).unwrap_or(&clip.text_keys)
    }

    /// Whether `clip` has text keys from scripts.
    pub fn has(&self, clip: &Arc<Clip>) -> bool {
        self.0.contains_key(&(Arc::as_ptr(clip) as usize))
    }

    /// Whether both are the same reading of the scripts' keys.
    pub fn same(&self, other: &KeyEdits) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn of(list: impl IntoIterator<Item = (Arc<Clip>, KeyEdit)>) -> KeyEdits {
        let seconds = |k: &[(f64, String)]| -> Keys { k.iter().map(|(t, s)| (*t as f32, s.clone())).collect() };
        let map = list.into_iter().map(|(clip, e)| {
            let all = (e.set.is_some() || !e.added.is_empty()).then(|| {
                let base = e.set.unwrap_or_else(|| clip.text_keys.iter().map(|(t, s)| (f64::from(*t), s.clone())).collect());
                seconds(&with_added(base, &e.added))
            });
            let own = e.own.iter().map(|(a, k)| (a.0, seconds(k))).collect();
            (Arc::as_ptr(&clip) as usize, Edited { clip, all, own })
        });
        KeyEdits(Arc::new(map.collect()))
    }
}

/// Read the scripts' text keys again when a script changed them, once their files are in
/// (read off the main thread).
fn read_keys(script: Option<Res<ScriptState>>, parts: Option<ResMut<ActorParts>>, mut models: ModelCtx, mut edits: ResMut<KeyEdits>, mut read: Local<u64>) {
    let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) else { return };
    let changes = rt.game.knvse.text_key_changes;
    if changes == *read {
        return;
    }
    let Some(mut parts) = parts else { return };
    let mut ctx = ActorCtx { cache: &mut parts, models: &mut models };
    let list: Vec<(String, KeyEdit)> = rt.game.knvse.key_edits().into_iter().map(|e| (fnv_actor::idle::meshes_path(&e.path), e)).collect();
    if list.iter().filter(|(p, _)| !ctx.clip_ready(p)).count() > 0 {
        return;
    }
    *read = changes;
    *edits = KeyEdits::of(list.into_iter().filter_map(|(p, e)| Some((ctx.clip(&p)?, e))));
    info!("clip edits: scripts gave {} clip(s) text keys", edits.0.len());
    for e in edits.0.values() {
        debug!("clip edits: {}: {:?}, for one actor {:?}", e.clip.name, e.all, e.own);
    }
}

/// What a script did to the weapon clip an actor plays this frame: the clip, how many times
/// its own speed it plays, and the seconds of its cycle a set time skipped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScriptPace {
    pub part: ClipPart,
    pub rate: f32,
    pub skip: f32,
}

impl ScriptPace {
    /// How far the clip went in `dt` seconds beyond them.
    pub fn beyond(&self, dt: f32) -> f32 {
        dt * (self.rate - 1.0) + self.skip
    }
}

/// Put `actor`'s frequencies and asks on the clips it plays.
fn put_on_actor(
    actor: u32,
    set: &[(String, f32)],
    asks: &[(&str, ClipChange)],
    times: &mut AttackTimes,
    pose: Option<Mut<CombatPose>>,
    lo: Option<Mut<Locomotion>>,
    hold: Option<Mut<WeaponHold>>,
) {
    let of = |path: &str| {
        let path = strip_meshes(path);
        asks.iter().filter(move |(p, _)| p.eq_ignore_ascii_case(&path)).map(|(_, c)| *c)
    };
    if let Some(mut pose) = pose {
        let rate = pose.attack.as_ref().and_then(|a| script_rate(set, &a.clip.clip, &a.path));
        if pose.script_rate != rate {
            pose.script_rate = rate;
        }
        let asked: Vec<ClipChange> = pose.attack.as_ref().map(|a| of(&a.path).collect()).unwrap_or_default();
        let mut skip = 0.0;
        for c in asked {
            let pose = &mut *pose;
            let Some(a) = pose.attack.as_mut() else { continue };
            match c {
                ClipChange::Weight(w) => pose.script_weight = Some(w),
                ClipChange::Time(t) => {
                    let to = (t - a.clip.clip.start).clamp(0.0, a.len);
                    skip += (to - a.t) / if a.rate > 0.0 { a.rate } else { 1.0 };
                    a.t = to;
                }
            }
        }
        if let Some(a) = pose.attack.as_ref().filter(|_| rate.is_some() || skip != 0.0) {
            let part = match a.kind {
                Move::Attack => Some(ClipPart::Attack),
                Move::Reload if a.opening => Some(ClipPart::ReloadOpen),
                Move::Reload | Move::ReloadRound => Some(ClipPart::Reload),
                Move::BlockHit | Move::Recoil => None,
            };
            if let Some(part) = part {
                times.script.insert(actor, ScriptPace { part, rate: rate.unwrap_or(1.0), skip });
            }
        }
    }
    if let Some(mut lo) = lo {
        let now = lo.set.clips.get(&lo.blend.cur.mv).map(|c| (c.bound.clip.clone(), c.path.clone()));
        let rate = now.as_ref().and_then(|(c, p)| script_rate(set, c, p)).unwrap_or(1.0);
        if lo.script_rate != rate {
            lo.script_rate = rate;
        }
        let asked = now.iter().filter(|_| !asks.is_empty()).flat_map(|(c, p)| of(p).map(|a| (c.start, c.length(), a)));
        for (start, len, change) in asked {
            if let (ClipChange::Time(t), true) = (change, len > 0.0) {
                lo.blend.cur.phase = fnv_actor::locomotion::wrap01((t - start) / len);
            }
        }
    }
    if let Some(mut hold) = hold {
        let stage = hold.anim.stage;
        let clip = matches!(stage, Stage::Equipping | Stage::Unequipping).then(|| stage.clip());
        let playing = clip.and_then(|c| Some((hold.stance.clips.get(&c)?.clip.clone(), hold.stance.path_for(c, hold.crouched))));
        let rate = playing.as_ref().and_then(|(c, p)| script_rate(set, c, p)).unwrap_or(1.0);
        if hold.script_rate != rate {
            hold.script_rate = rate;
        }
        for (c, p) in playing.iter().filter(|_| !asks.is_empty()) {
            for change in of(p) {
                if let ClipChange::Time(t) = change {
                    hold.anim.time = (t - c.start).clamp(0.0, c.length());
                }
            }
        }
    }
}

type Bodies<'w> = (&'w ActorRig, Option<&'w mut CombatPose>, Option<&'w mut Locomotion>, Option<&'w mut WeaponHold>);

/// Each frame, on every drawn actor but the player: what scripts set for the clips it plays.
fn actors(script: Option<ResMut<ScriptState>>, mut times: ResMut<AttackTimes>, mut bodies: Query<Bodies>, mut set_before: Local<bool>) {
    let Some(rt) = script.map(ResMut::into_inner).and_then(|s| s.rt.as_mut()) else { return };
    let asks = rt.game.take_clip_asks(false);
    let has = rt.game.has_anim_frequencies();
    if !times.script.is_empty() {
        times.script.clear();
    }
    // Once more after the last frequency went (another game loaded), to take them back.
    if !has && asks.is_empty() && !std::mem::take(&mut *set_before) {
        return;
    }
    *set_before = has;
    for (rig, pose, lo, hold) in &mut bodies {
        if rig.reference == FormId::PLAYER_REF.0 {
            continue;
        }
        let set = if has { rt.game.anim_frequencies(FormId(rig.reference)) } else { Vec::new() };
        let mine: Vec<(&str, ClipChange)> = asks.iter().filter(|a| a.actor.0 == rig.reference).map(|a| (a.path.as_str(), a.change)).collect();
        put_on_actor(rig.reference, &set, &mine, &mut times, pose, lo, hold);
    }
}

/// A bare two-second clip, for tests here and in `player_body.rs`.
#[cfg(test)]
pub(crate) fn test_clip(name: &str, frequency: f32) -> Arc<Clip> {
    Arc::new(Clip {
        name: name.into(),
        start: 0.0,
        stop: 2.0,
        frequency,
        cycle_type: 2,
        tracks: Vec::new(),
        priorities: Vec::new(),
        skipped: 0,
        accum_root: None,
        text_keys: vec![(0.0, "start".into()), (0.5, "Hit".into()), (2.0, "end".into())],
        visibility: Vec::new(),
        emitters: Vec::new(),
        materials: Vec::new(),
        free: Vec::new(),
        free_visibility: Vec::new(),
        lights: Vec::new(),
        head_track: None,
    })
}

#[cfg(test)]
mod tests {
    use super::test_clip as clip;
    use super::*;
    use crate::attack_anims::Attack;
    use nvf_assets::anim_play::BoundClip;

    /// A script's keys are the clip's for everyone, or one actor's alone; no other clip's.
    #[test]
    fn scripts_text_keys_are_read_in_place_of_the_files() {
        let (a, b) = (clip("A", 1.0), clip("B", 1.0));
        let key = |t: f64, k: &str| (t, k.to_string());
        let edits = KeyEdits::of([(a.clone(), KeyEdit { path: "a.kf".into(), set: None, added: vec![key(0.25, "Sound: X")], own: vec![(FormId(7), vec![key(1.0, "Hit")])] })]);
        assert_eq!(edits.keys(1, &a).iter().map(|k| k.1.as_str()).collect::<Vec<_>>(), ["start", "Sound: X", "Hit", "end"]);
        assert_eq!(edits.keys(7, &a), [(1.0, "Hit".to_string())]);
        assert_eq!(edits.keys(1, &b), &b.text_keys[..]);
        assert!(edits.has(&a) && !edits.has(&b) && KeyEdits::default().keys(1, &a) == &a.text_keys[..]);
    }

    /// A frequency stands in place of the clip's own, by file, name or "*", and is capped.
    #[test]
    fn a_frequency_is_a_share_of_the_clips_own() {
        let c = clip("ReloadA", 2.0);
        let rate = |k: &str, f: f32| script_rate(&[(k.to_string(), f)], &c, r"meshes\x\reload.kf");
        assert_eq!((rate("*", 1.0), rate(r"x\reload.kf", 0.0), rate("reloada", 4.0)), (Some(0.5), Some(0.0), Some(2.0)));
        assert_eq!((rate("other", 1.0), script_rate(&[], &c, ""), rate("*", 1e9)), (None, None, Some(FREQUENCY_MAX / 2.0)));
    }

    /// An actor's reload under way: a frequency and a set time reach the clip and the cycle.
    #[test]
    fn an_actors_reload_takes_what_scripts_set() {
        let c = clip("ReloadA", 1.0);
        let bound = Arc::new(BoundClip { clip: c, tracks: Vec::new(), root: None, root_track: None, carried: None, hold_xy: None, drifts: None, unbound: Arc::default() });
        let attack = Attack {
            clip: bound,
            up: None,
            down: None,
            t: 0.5,
            len: 2.0,
            rate: 0.8,
            repeat: None,
            since: 0.0,
            fade_in: true,
            reload: true,
            kind: Move::Reload,
            opening: false,
            melee: false,
            hit: 0.0,
            on_the_move: None,
            head_blow: None,
            play: None,
            path: Arc::from(r"x\reload.kf"),
        };
        let mut world = World::new();
        let e = world.spawn(CombatPose { attack: Some(attack), ..Default::default() }).id();
        let mut times = AttackTimes::default();
        let half = [("*".to_string(), 0.5)];
        let asks = [(r"X\Reload.kf", ClipChange::Time(1.3)), (r"x\reload.kf", ClipChange::Weight(0.4)), (r"x\other.kf", ClipChange::Time(0.0))];
        put_on_actor(9, &half, &asks, &mut times, world.get_mut::<CombatPose>(e), None, None);
        let pose = world.get::<CombatPose>(e).unwrap();
        assert_eq!((pose.script_rate, pose.script_weight, pose.attack.as_ref().unwrap().t), (Some(0.5), Some(0.4), 1.3));
        // 0.8 s of the clip at its rate of 0.8: a second of the cycle; and half of each step.
        assert!((times.beyond(9, Some(ClipPart::Reload), 0.1) - (1.0 - 0.05)).abs() < 1e-5);
        assert_eq!((times.beyond(9, Some(ClipPart::Attack), 0.1), times.beyond(9, None, 0.1), times.beyond(8, Some(ClipPart::Reload), 0.1)), (0.0, 0.0, 0.0));
        // The script took nothing back but the frequency goes with its game.
        put_on_actor(9, &[], &[], &mut times, world.get_mut::<CombatPose>(e), None, None);
        assert_eq!(world.get::<CombatPose>(e).unwrap().script_rate, None);
    }
}
