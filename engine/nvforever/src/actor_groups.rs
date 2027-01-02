//! Animation groups scripts play on actors: `PlayGroup` on an NPC or a creature (fnv-game
//! `anims`; docs/spec-notes/activators.md §7, idles.md §7).
//!
//! - **Which clip.** The group names a clip of the actor's own animation set, found
//!   [observed: activators.md §7.2, the sequence names of the base archives' `.kf`
//!   files by skeleton folder] as, in this order: the clip of that name of the weapon
//!   stance the actor holds (`<prefix>aim.kf`, `<prefix>equip.kf`, …); the movement clip of
//!   that name of its locomotion set (Forward, FastLeft, TurnLeft, …); else a file of the
//!   skeleton's folder: `h2h<group>.kf` (the unarmed stance: 27 of the 35 folders with
//!   an Aim clip), `specialanims\h2h<group>.kf`, `<group>.kf`,
//!   `mt<group>.kf`, `locomotion\mt<group>.kf`. A file counts only if its sequence has
//!   the group's name. SpecialIdle names no one clip (its clips are the IDLE records'
//!   `SpecialIdle_*`, picked by the idle manager), so it plays nothing here [design].
//! - **Idle** returns the actor to normal [documented: GECK wiki PlayGroup]: the group
//!   (or idle) it plays fades out and its own animation shows again.
//! - **Playing.** The clip plays in the actor's idle slot (`idles::ActorIdle`, the top
//!   blend layers) as an idle does, fading in and out by its text keys
//!   (`fnv_actor::idle_play`): a clamped clip once, a looping one until another group or
//!   idle replaces it, `PlayGroup Idle`, or the actor walks [design: the actor's own
//!   animation takes over when it moves]. Flag 0 waits for what plays in the slot (a
//!   loop leaves its loop at the end of its pass); flags 1 and 2 start at once
//!   [design]. LoopGroup supplies a finite pass count and flag 2 skips the intro
//!   when the clip has loop keys. PlayGroup still takes flag 2 as 1.
//! - **What the rules see**: a group counts as playing from the call on
//!   (`ObjectAnims::driven`) until its clip ends or is replaced, or it cannot be played
//!   (no clip, the actor not drawn); `IsAnimPlaying` answers from that. An actor's idles
//!   do not count as groups, and a group is not an idle for `IsIdlePlaying`.
//!
//! Log: `actor group: <actor> plays <group> from the <where>, once|loop, <s> s, flag <n>`,
//! and at exit `actor group summary: …`.

use crate::idles::{ActorIdle, IdleSlot};
use crate::limbs::ActorRig;
use crate::locomotion::Locomotion;
use crate::weapons::WeaponHold;
use bevy::prelude::*;
use fnv_actor::idle_play::{IdleKeys, IdlePlay};
use fnv_actor::locomotion::Move;
use fnv_game::anims::{AnimRequest, Start};
use fnv_sim::FormId;
use nvf_assets::actor::{bind_clip, ActorCtx, ActorParts};
use nvf_assets::anim_play::BoundClip;
use nvf_assets::model::ModelCtx;
use nvf_play::script::ScriptState;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// NIF cycle type "clamp": played once [documented: nif.xml CycleType].
const CLAMP: i64 = 2;

/// The stance prefix of an actor without a weapon [observed: the unarmed `h2h` clips,
/// animation.md §3.2].
const UNARMED: &str = "h2h";

/// The files of a skeleton folder that may hold `group`'s clip, in the order tried
/// (module docs).
pub fn file_candidates(folder: &str, group: &str) -> Vec<String> {
    let g = group.to_ascii_lowercase();
    vec![
        format!("{folder}\\{UNARMED}{g}.kf"),
        format!("{folder}\\specialanims\\{UNARMED}{g}.kf"),
        format!("{folder}\\{g}.kf"),
        format!("{folder}\\mt{g}.kf"),
        format!("{folder}\\locomotion\\mt{g}.kf"),
    ]
}

/// What happened to a request, for the summary.
#[derive(Default)]
struct Stats {
    asked: u32,
    started: u32,
    already: u32,
    queued: u32,
    to_normal: u32,
    ended: u32,
    not_drawn: u32,
    no_clip: u32,
    by_group: BTreeMap<String, u32>,
    by_source: BTreeMap<&'static str, u32>,
}

#[derive(Resource, Default)]
pub struct ActorGroups {
    /// Requests for actors, handed over by `object_anims::drive`.
    pub queue: Vec<AnimRequest>,
    /// Flag-0 requests waiting for what plays in the actor's slot.
    waiting: HashMap<u32, (AnimRequest, Arc<BoundClip>)>,
    /// The group each actor was last started on, by the serial of its slot entry.
    told: HashMap<u32, ActiveGroup>,
    /// Clips found, by skeleton, stance prefix and group (`None`: none found).
    found: HashMap<(String, String, u16), Option<Found>>,
    /// The last request logged per actor (a script repeating it is not logged again).
    logged: HashMap<u32, (u16, i32)>,
    stats: Stats,
}

/// A clip found for a group, with where it came from.
type Found = (Arc<BoundClip>, &'static str);

/// The clip of `group` for an actor (module docs), with where it came from.
fn find_clip(
    ctx: &mut ActorCtx,
    rig: &ActorRig,
    weapon: Option<&WeaponHold>,
    lo: Option<&Locomotion>,
    group: &str,
) -> Option<Found> {
    if let Some(c) = weapon.and_then(|w| w.stance.clips.values().find(|c| c.clip.name.eq_ignore_ascii_case(group))) {
        return Some((c.clone(), "weapon stance"));
    }
    if let Some(c) = Move::ALL.iter().find(|m| m.group().eq_ignore_ascii_case(group)).and_then(|m| lo?.set.clips.get(m)) {
        return Some((c.bound.clone(), "locomotion set"));
    }
    let s = fnv_vfs::normalize(&rig.skeleton);
    let folder = s.rfind('\\').map_or("", |i| &s[..i]).to_string();
    for path in file_candidates(&folder, group) {
        if !ctx.models.data.vfs.exists(&path) {
            continue;
        }
        let Some(clip) = ctx.clip(&path).filter(|c| c.name.eq_ignore_ascii_case(group)) else { continue };
        let bound = bind_clip(&rig.skel, clip);
        if !bound.tracks.is_empty() {
            return Some((Arc::new(bound), "skeleton folder"));
        }
    }
    None
}

fn play_of(keys: IdleKeys, clamped: bool, request: &AnimRequest) -> IdlePlay {
    match (request.passes, request.start) {
        (Some(passes), Start::ImmediateLoop) => IdlePlay::from_loop_start(keys, passes),
        _ => IdlePlay::new(keys, request.passes.or(clamped.then_some(1))),
    }
}

#[derive(Clone, Copy)]
struct ActiveGroup {
    group: u16,
    serial: u32,
    // The pass counter alone cannot distinguish a last pass from a clamped PlayGroup.
    finite_loop: bool,
}

impl ActiveGroup {
    fn start<C>(slot: &mut IdleSlot<C>, clip: C, keys: IdleKeys, clamped: bool, request: &AnimRequest) -> Self {
        let group = request.group;
        let serial = slot.start_group(group, clip, play_of(keys, clamped, request));
        Self { group, serial, finite_loop: request.passes.is_some() }
    }

    fn stop_if_walking<C>(self, slot: &mut IdleSlot<C>, walking: bool) {
        if let Some(c) = slot.cur.as_mut().filter(|c| walking && c.serial == self.serial && c.group == Some(self.group) && (self.finite_loop || c.play.endless())) {
            c.play.stop();
        }
    }
}

fn describe(clip: &BoundClip, from: &str) -> String {
    let c = &clip.clip;
    format!("{} from the {from}, {}, {:.2} s", c.name, if c.cycle_type == CLAMP { "once" } else { "loop" }, c.length())
}

/// What [`drive`] reads and writes of a drawn actor.
type Drawn = (
    Entity,
    &'static ActorRig,
    Option<&'static mut ActorIdle>,
    Option<&'static Locomotion>,
    Option<&'static WeaponHold>,
);

/// Take the actors' requests and play them; tell the rules when a group ends.
#[allow(clippy::too_many_arguments)]
pub fn drive(
    mut commands: Commands,
    mut st: ResMut<ActorGroups>,
    mut script: Option<ResMut<ScriptState>>,
    parts: Option<ResMut<ActorParts>>,
    mut models: ModelCtx,
    mut actors: Query<Drawn>,
) {
    let st = &mut *st;
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        st.queue.clear();
        return;
    };
    let game = &mut rt.game;
    let by_ref: HashMap<u32, Entity> = actors.iter().map(|(e, r, ..)| (r.reference, e)).collect();

    // Groups that ended, were replaced, or that the actor walked out of; flag-0 requests
    // whose turn came.
    let told: Vec<_> = st.told.iter().map(|(a, t)| (*a, *t)).collect();
    for (actor, active) in told {
        let ActiveGroup { group, serial, .. } = active;
        let slot = by_ref.get(&actor).and_then(|e| actors.get_mut(*e).ok());
        let Some((_, _, Some(mut idle), lo, _)) = slot else {
            st.told.remove(&actor);
            if game.anims.playing(FormId(actor)) == Some(group) {
                game.anims.set_playing(FormId(actor), None);
            }
            continue;
        };
        let walking = lo.is_some_and(|l| l.velocity != [0.0; 2]);
        active.stop_if_walking(&mut idle.0, walking);
        let ours = idle.0.playing().is_some_and(|c| c.serial == serial && c.group == Some(group));
        if !ours {
            st.told.remove(&actor);
            st.stats.ended += 1;
            if game.anims.playing(FormId(actor)) == Some(group) {
                game.anims.set_playing(FormId(actor), None);
            }
            debug!("actor group: {} ends {}", game.data.name(FormId(actor)), game.anim_group_name(group).unwrap_or_default());
        }
    }
    let waiting: Vec<u32> = st.waiting.keys().copied().collect();
    for actor in waiting {
        let Some(&e) = by_ref.get(&actor) else {
            if let Some((r, _)) = st.waiting.remove(&actor) {
                game.anims.set_playing(r.on, None);
            }
            continue;
        };
        let Ok((_, _, idle, ..)) = actors.get_mut(e) else { continue };
        if idle.as_ref().is_some_and(|i| i.0.playing().is_some()) {
            continue;
        }
        let Some((r, clip)) = st.waiting.remove(&actor) else { continue };
        let active = start(&mut commands, e, idle.map(|i| i.into_inner()), &r, clip.clone());
        st.told.insert(actor, active);
        game.anims.set_playing(r.on, Some(r.group));
        st.stats.started += 1;
        info!("actor group: {} plays {}, its turn come", game.data.name(r.on), describe(&clip, "queue"));
    }

    // New requests.
    let requests = std::mem::take(&mut st.queue);
    if requests.is_empty() {
        return;
    }
    let Some(mut parts) = parts else {
        for r in requests {
            game.anims.set_playing(r.on, None);
        }
        return;
    };
    let mut ctx = ActorCtx { cache: &mut parts, models: &mut models };
    for r in requests {
        let who = game.data.name(r.on);
        let group = r.name.clone().unwrap_or_else(|| format!("code {}", r.group));
        st.stats.asked += 1;
        *st.stats.by_group.entry(group.clone()).or_default() += 1;
        let fresh = st.logged.insert(r.on.0, (r.group, r.start.flag())) != Some((r.group, r.start.flag()));
        {
            use crate::anim_probe::{add, K};
            add(K::GroupAsked, 1);
            add(K::GroupNamed, r.name.is_some() as u64);
            add(K::GroupNameBytes, group.len() as u64);
            add(K::GroupRepeats, (!fresh) as u64);
        }
        let Some(&e) = by_ref.get(&r.on.0) else {
            st.stats.not_drawn += 1;
            if fresh {
                info!("actor group: {who} plays {group} (flag {}): the actor is not drawn", r.start.flag());
            }
            game.anims.set_playing(r.on, None);
            continue;
        };
        let Ok((_, rig, idle, lo, weapon)) = actors.get_mut(e) else { continue };
        if group.eq_ignore_ascii_case("Idle") {
            // Back to normal: what plays in the slot fades out.
            if let Some(mut i) = idle {
                if let Some(c) = i.0.cur.as_mut() {
                    c.play.stop();
                }
            }
            st.waiting.remove(&r.on.0);
            st.told.remove(&r.on.0);
            st.stats.to_normal += 1;
            game.anims.set_playing(r.on, None);
            if fresh {
                info!("actor group: {who} plays Idle (flag {}): back to its own animation", r.start.flag());
            }
            continue;
        }
        let prefix = weapon.map_or(UNARMED.to_string(), |w| w.stance.prefix.clone());
        let key = (rig.skeleton.clone(), prefix, r.group);
        {
            use crate::anim_probe::{add, K};
            add(K::GroupKeys, 1);
            add(K::GroupKeyBytes, (key.0.len() + key.1.len()) as u64);
            add(K::GroupHits, st.found.contains_key(&key) as u64);
        }
        let found = match st.found.get(&key) {
            Some(f) => f.clone(),
            None => {
                let f = find_clip(&mut ctx, rig, weapon, lo, &group);
                st.found.insert(key, f.clone());
                f
            }
        };
        let Some((clip, from)) = found else {
            st.stats.no_clip += 1;
            if fresh {
                info!("actor group: {who} plays {group}: no clip of that name for its skeleton {}", rig.skeleton);
            }
            game.anims.set_playing(r.on, None);
            continue;
        };
        *st.stats.by_source.entry(from).or_default() += 1;
        // The loop asked for already plays (a script asking every frame until it sees it
        // play): left as it is [design, as for objects].
        let playing_it = st.told.get(&r.on.0).is_some_and(|active| {
            active.group == r.group && idle.as_ref().is_some_and(|i| i.0.playing().is_some_and(|c| c.serial == active.serial && c.play.endless()))
        });
        if playing_it && r.passes.is_none() {
            crate::anim_probe::add(crate::anim_probe::K::GroupAlready, 1);
            st.stats.already += 1;
            continue;
        }
        let busy = idle.as_ref().is_some_and(|i| i.0.playing().is_some());
        if r.start == Start::Normal && busy {
            if let Some(mut i) = idle {
                if let Some(c) = i.0.cur.as_mut().filter(|c| c.play.endless() || (r.passes.is_some() && c.group.is_some())) {
                    c.play.leave_loop();
                }
            }
            if fresh {
                info!("actor group: {who} plays {}, flag 0: after what it plays ends", describe(&clip, from));
            }
            st.waiting.insert(r.on.0, (r, clip));
            st.stats.queued += 1;
            continue;
        }
        let active = start(&mut commands, e, idle.map(|i| i.into_inner()), &r, clip.clone());
        st.waiting.remove(&r.on.0);
        st.told.insert(r.on.0, active);
        game.anims.set_playing(r.on, Some(r.group));
        st.stats.started += 1;
        if fresh {
            info!("actor group: {who} plays {}, flag {}", describe(&clip, from), r.start.flag());
        }
    }
}

/// Start `clip` in the actor's idle slot (made if it has none); track that entry by serial.
fn start(commands: &mut Commands, e: Entity, idle: Option<&mut ActorIdle>, request: &AnimRequest, clip: Arc<BoundClip>) -> ActiveGroup {
    let c = &clip.clip;
    let keys = IdleKeys::read(c.start, c.stop, &c.text_keys);
    let clamped = c.cycle_type == CLAMP;
    match idle {
        Some(i) => ActiveGroup::start(&mut i.0, clip, keys, clamped, request),
        None => {
            let mut i = ActorIdle::default();
            let active = ActiveGroup::start(&mut i.0, clip, keys, clamped, request);
            commands.entity(e).insert(i);
            active
        }
    }
}

/// `actor group summary: …` at exit.
pub fn report(mut exit: MessageReader<AppExit>, st: Res<ActorGroups>) {
    if exit.read().last().is_none() {
        return;
    }
    let s = &st.stats;
    let list = |m: &BTreeMap<String, u32>| if m.is_empty() { "-".to_string() } else { m.iter().map(|(g, n)| format!("{g} {n}")).collect::<Vec<_>>().join(", ") };
    let from = if s.by_source.is_empty() { "-".to_string() } else { s.by_source.iter().map(|(g, n)| format!("{g} {n}")).collect::<Vec<_>>().join(", ") };
    info!(
        "actor group summary: {} asked ({}); {} started (clips from: {from}), {} loops already playing, {} waited for what played, {} back to normal by Idle, {} ended or replaced, {} for actors not drawn, {} without a clip",
        s.asked,
        list(&s.by_group),
        s.started,
        s.already,
        s.queued,
        s.to_normal,
        s.ended,
        s.not_drawn,
        s.no_clip
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_group_repeats_the_interval_then_releases_the_slot() {
        let keys = IdleKeys { length: 4.0, loop_range: Some((1.0, 3.0)), blend_in: 0.0, blend_out: 0.25 };
        for start in [Start::Normal, Start::Immediate, Start::ImmediateLoop] {
            let r = AnimRequest { on: FormId(1), group: 3, name: Some("Forward".into()), start, passes: Some(2) };
            let mut slot = crate::idles::IdleSlot::default();
            slot.start_group(r.group, (), play_of(keys, true, &r));
            let intro = if start == Start::ImmediateLoop { 0.0 } else { 1.0 };
            slot.advance(intro + 2.5);
            assert_eq!(slot.playing().unwrap().play.time(), 1.5);
            slot.advance(1.5);
            assert_eq!(slot.playing().unwrap().play.time(), 3.0);
            slot.advance(1.0);
            assert!(slot.playing().is_none());

            let mut whole = play_of(IdleKeys { loop_range: None, ..keys }, false, &r);
            assert!(!whole.advance(4.0));
            assert!(whole.advance(4.0));
        }
    }

    #[test]
    fn walking_interrupts_even_the_last_loop_group_pass() {
        let keys = IdleKeys { length: 2.0, loop_range: None, blend_in: 0.2, blend_out: 0.2 };
        let r = AnimRequest { on: FormId(1), group: 3, name: None, start: Start::Immediate, passes: Some(2) };
        let mut slot = crate::idles::IdleSlot::default();
        let active = ActiveGroup::start(&mut slot, (), keys, true, &r);
        slot.advance(2.5);
        active.stop_if_walking(&mut slot, false);
        assert_eq!(slot.playing().unwrap().play.time(), 0.5);
        active.stop_if_walking(&mut slot, true);
        assert!(slot.playing().is_none());

        let once = AnimRequest { passes: None, ..r };
        let replacement = ActiveGroup::start(&mut slot, (), keys, true, &once);
        active.stop_if_walking(&mut slot, true);
        replacement.stop_if_walking(&mut slot, true);
        assert!(slot.playing().is_some());
    }

    #[test]
    fn skipping_the_intro_keeps_the_full_fade_in() {
        let keys = IdleKeys { length: 4.0, loop_range: Some((1.0, 3.0)), blend_in: 0.2, blend_out: 0.2 };
        let r = AnimRequest { on: FormId(1), group: 3, name: None, start: Start::ImmediateLoop, passes: Some(2) };
        let mut play = play_of(keys, false, &r);
        assert_eq!(play.time(), 1.0);
        assert_eq!(play.weight(), 0.0);
        play.advance(0.1);
        assert_eq!(play.weight(), 0.5);
        play.advance(0.1);
        assert_eq!(play.weight(), 1.0);
        assert!((play.time() - 1.2).abs() < f32::EPSILON);
    }

    #[test]
    fn files_tried_for_a_group() {
        let c = file_candidates("meshes\\creatures\\dog", "Aim");
        assert_eq!(c[0], "meshes\\creatures\\dog\\h2haim.kf");
        assert_eq!(c[1], "meshes\\creatures\\dog\\specialanims\\h2haim.kf");
        assert_eq!(c[3], "meshes\\creatures\\dog\\mtaim.kf");
    }
}
