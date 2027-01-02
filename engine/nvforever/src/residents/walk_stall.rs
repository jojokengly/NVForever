//! Actors that are on their way and go nowhere, for the log (#9214, #10285): one that stood
//! within [`STALL_REACH`] of a spot for [`STALL_AFTER`] seconds of a walk is told once, with
//! what keeps it there, how those seconds went and, when it walks into something, into what;
//! and again when it gets on, with how long it stood. It says why, and changes nothing.
//!
//! The stuck rule's detours ([`fnv_nav::follow::Unstuck`]) are not logged when they are made:
//! an actor that one of them frees had stood there for seconds with no line saying what it
//! met (#10285). They are counted here.

use fnv_game::game::Game;
use fnv_nav::{Follower, Walker};
use fnv_phys::Owner;
use fnv_sim::FormId;
use nvf_play::phys::PhysState;
use std::collections::{HashMap, HashSet};

/// Seconds without progress before it is told [design: longer than a door or a turn takes].
const STALL_AFTER: f32 = 5.0;
/// Less than this moved (units) is no progress [design: about a body's width].
const STALL_REACH: f32 = 32.0;
/// How far on along its path is looked for what blocks it, game units [design: within one
/// step of [`fnv_phys::PhysWorld::character_way`], half the body's radius, so that the actors
/// standing there count too].
const LOOK_AHEAD: f32 = 10.0;

/// What a walker did in one update.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Doing {
    /// Something holds it ([`holds`]).
    Held,
    /// Waits for this door to open.
    Door(u32),
    /// Turns on the spot.
    Turns,
    /// Its character is asked to walk at this speed.
    Walks(f32),
    /// Its character is asked for no movement.
    Stands,
    /// It has no character: the navmesh walker moves it.
    NoCharacter,
}

impl Doing {
    /// What `walker` (actor `id`) did in the update just made; `held`: it was kept from
    /// walking.
    pub fn of(id: u32, walker: &Walker, waiting_at: Option<u32>, held: bool, phys: Option<&PhysState>) -> Doing {
        if held {
            return Doing::Held;
        }
        if let Some(door) = waiting_at {
            return Doing::Door(door);
        }
        if walker.turning {
            return Doing::Turns;
        }
        match phys.and_then(|p| p.npcs.get(&id)).map(|b| b.velocity[0].hypot(b.velocity[1])) {
            None => Doing::NoCharacter,
            Some(v) if v > 0.0 => Doing::Walks(v),
            Some(_) => Doing::Stands,
        }
    }
}

/// How the seconds of a stand went.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct Stood {
    pub seconds: f32,
    held: f32,
    door: f32,
    turns: f32,
    walks: f32,
    stands: f32,
    no_character: f32,
    /// The last door waited for, and the fastest it was asked to walk.
    at_door: Option<u32>,
    asked: f32,
    /// Detours the stuck rule made meanwhile.
    pub detours: usize,
}

impl Stood {
    fn add(&mut self, doing: Doing, dt: f32) {
        self.seconds += dt;
        match doing {
            Doing::Held => self.held += dt,
            Doing::Door(d) => {
                self.door += dt;
                self.at_door = Some(d);
            }
            Doing::Turns => self.turns += dt,
            Doing::Walks(v) => {
                self.walks += dt;
                self.asked = self.asked.max(v);
            }
            Doing::Stands => self.stands += dt,
            Doing::NoCharacter => self.no_character += dt,
        }
    }

    /// What it did for most of the time, nothing holding it now; `ahead`: what is in its way
    /// ([`ahead`]), when it was looked for.
    pub fn cause(&self, ahead: Option<&str>) -> String {
        let most = [self.held, self.door, self.turns, self.walks, self.stands, self.no_character].into_iter().fold(0.0, f32::max);
        if most == self.walks {
            format!("nothing holds it: asked to walk at {:.0} units/s and does not get on, {}", self.asked, ahead.unwrap_or("what is ahead is not known"))
        } else if most == self.door {
            format!("nothing holds it: waits for door {:08X} to open", self.at_door.unwrap_or(0))
        } else if most == self.turns {
            "nothing holds it: turns on the spot".into()
        } else if most == self.held {
            "it was held until just now".into()
        } else if most == self.stands {
            "nothing holds it: its character is not asked to move".into()
        } else {
            "nothing holds it: it has no character here and the navmesh walker does not move it".into()
        }
    }

    /// How the seconds went, and the detours.
    pub fn spent(&self) -> String {
        let parts = [("held", self.held), ("waiting for a door", self.door), ("turning", self.turns), ("walking", self.walks), ("asked for no movement", self.stands), ("with no character", self.no_character)];
        let parts: Vec<String> = parts.into_iter().filter(|p| p.1 >= 0.05).map(|(what, s)| format!("{s:.1} s {what}")).collect();
        format!("{}; {} detours", parts.join(", "), self.detours)
    }
}

#[derive(Debug)]
struct Stall {
    from: [f32; 3],
    stood: Stood,
    /// The stuck rule's count of detours at the last update.
    detours: usize,
    told: bool,
}

impl Stall {
    fn at(from: [f32; 3], detours: usize) -> Stall {
        Stall { from, stood: Stood::default(), detours, told: false }
    }
}

/// What [`Stalls::step`] has to tell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Tell {
    /// It has made no progress for [`STALL_AFTER`].
    Stands(Stood),
    /// One told of gets on; this is where it came to a stop.
    GoesOn([f32; 3], Stood),
}

/// The walks under way, by actor.
#[derive(Debug, Default)]
pub(super) struct Stalls(HashMap<u32, Stall>);

impl Stalls {
    /// `id`, on its way, is at `feet` after an update of `dt` seconds in which it did
    /// `doing`; `detours`: how many its stuck rule has made so far (from 0 again with a new
    /// rule).
    pub fn step(&mut self, id: u32, feet: [f32; 3], doing: Doing, detours: usize, dt: f32) -> Option<Tell> {
        let s = self.0.entry(id).or_insert_with(|| Stall::at(feet, detours));
        s.stood.add(doing, dt);
        s.stood.detours += detours.saturating_sub(s.detours);
        s.detours = detours;
        if (feet[0] - s.from[0]).hypot(feet[1] - s.from[1]) >= STALL_REACH {
            let was = std::mem::replace(s, Stall::at(feet, detours));
            return was.told.then_some(Tell::GoesOn(was.from, was.stood));
        }
        if s.told || s.stood.seconds < STALL_AFTER {
            return None;
        }
        s.told = true;
        Some(Tell::Stands(s.stood))
    }

    /// Who is not on its way any more starts anew.
    pub fn keep(&mut self, on_way: &HashSet<u32>) {
        self.0.retain(|id, _| on_way.contains(id));
    }
}

/// What may hold a walker that makes no progress.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Facts {
    pub line: bool,
    pub talk: bool,
    pub furniture: bool,
    pub staggers: bool,
    pub draws: bool,
    pub idle: bool,
    pub held: bool,
    pub speed: f32,
    /// The collision world is loaded where it stands.
    pub physics: bool,
}

/// What holds it now: the first that applies; `None` when nothing does.
pub(super) fn holds(f: &Facts) -> Option<&'static str> {
    Some(if f.line {
        "held by a line between it and another actor"
    } else if f.talk {
        "held by a conversation or a greeting"
    } else if f.furniture {
        "on furniture or getting up"
    } else if f.staggers {
        "staggering"
    } else if f.draws {
        "drawing its stance"
    } else if f.idle {
        "held by an idle"
    } else if f.held {
        "held by a script or in panic"
    } else if f.speed <= 0.0 {
        "its speed is 0"
    } else if !f.physics {
        "nothing holds it, no collision loaded there: the plain walker does not move it"
    } else {
        return None;
    })
}

/// What stands in the way of actor `id`, right ahead along its path `f`, in words.
pub(super) fn ahead(phys: &mut PhysState, id: u32, f: &Follower, name: impl Fn(FormId) -> String) -> Option<String> {
    let b = phys.npcs.get(&id)?;
    let (feet, grounded) = (b.ch.feet, b.ch.grounded);
    let to = *f.path.legs.get(f.leg)?.points.get(f.next)?;
    let d = [to[0] - feet[0], to[1] - feet[1]];
    let len = d[0].hypot(d[1]);
    if len < 1e-3 {
        return None;
    }
    let step = LOOK_AHEAD.min(len) / len;
    let mut said = match phys.npc_way(id, feet, [feet[0] + d[0] * step, feet[1] + d[1] * step, feet[2]]) {
        Ok(_) => "nothing solid ahead of it".to_string(),
        Err(by) if by.is_empty() => "no floor ahead of it, or a step too high for it".into(),
        Err(mut by) => {
            // The ground it stands on overlaps too where it rises: told only when alone.
            if by.iter().any(|o| !matches!(o, Owner::Terrain { .. })) {
                by.retain(|o| !matches!(o, Owner::Terrain { .. }));
            }
            let mut names: Vec<String> = by.into_iter().map(|o| owner_text(o, &name)).collect();
            names.dedup();
            format!("blocked by {}", names.join(" and "))
        }
    };
    if !grounded {
        said += ", in the air";
    }
    Some(said)
}

fn owner_text(o: Owner, name: &impl Fn(FormId) -> String) -> String {
    match o {
        Owner::Terrain { .. } => "the ground".into(),
        Owner::Character { id: 0 } => "the player".into(),
        Owner::Character { id } | Owner::Actor { form_id: id, .. } => format!("actor {id:08X} ({})", name(FormId(id))),
        Owner::Ref { form_id, layer, .. } => format!("{form_id:08X} ({}, layer {layer})", name(FormId(form_id))),
    }
}

/// A reference's name for the log: its own, or its base's.
pub(super) fn ref_name(game: &Game, id: FormId) -> String {
    let base = game.world.placed.get(id).filter(|p| p.edid.is_none()).map(|p| p.base);
    game.data.name(base.unwrap_or(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 0.25;
    const WALKS: Doing = Doing::Walks(100.0);

    /// `n` updates of [`DT`] at `x`; what was told in them.
    fn at(s: &mut Stalls, x: f32, doing: Doing, detours: usize, n: usize) -> Vec<Tell> {
        (0..n).filter_map(|_| s.step(7, [x, 0.0, 0.0], doing, detours, DT)).collect()
    }

    #[test]
    fn a_walk_without_progress_is_told_once_and_again_when_it_gets_on() {
        let mut s = Stalls::default();
        assert!(at(&mut s, 0.0, WALKS, 0, 10).is_empty() && at(&mut s, 5.0, WALKS, 1, 9).is_empty());
        let told = at(&mut s, 5.0, WALKS, 2, 20);
        let [Tell::Stands(stood)] = told[..] else { panic!("once: {told:?}") };
        assert_eq!((stood.seconds, stood.detours), (5.0, 2));
        let on = at(&mut s, 100.0, WALKS, 3, 4);
        let [Tell::GoesOn([from, ..], stood)] = on[..] else { panic!("{on:?}") };
        assert_eq!((from, stood.seconds, stood.detours), (0.0, 10.0, 3));
        // Stuck again; a new stuck rule counts from 0.
        let again = at(&mut s, 101.0, WALKS, 1, 40);
        assert!(matches!(again[..], [Tell::Stands(Stood { detours: 0, .. })]), "{again:?}");
        // A walk that ended starts anew, and one never told of gets on in silence.
        s.keep(&HashSet::new());
        assert!(at(&mut s, 101.0, WALKS, 0, 19).is_empty() && at(&mut s, 200.0, WALKS, 0, 1).is_empty());
    }

    #[test]
    fn what_holds_it_is_told_apart() {
        let walks = Facts { speed: 100.0, physics: true, ..Facts::default() };
        let said = [holds(&Facts { line: true, held: true, ..walks }), holds(&Facts { held: true, ..walks }), holds(&walks), holds(&Facts { physics: false, ..walks }), holds(&Facts { speed: 0.0, ..walks })];
        assert_eq!(said.iter().collect::<HashSet<_>>().len(), said.len());
        assert!(said[0].unwrap().contains("line") && said[2].is_none());
    }

    #[test]
    fn with_nothing_holding_it_the_cause_is_what_it_did_most() {
        let causes: Vec<String> = [Doing::Held, Doing::Door(0xD00), Doing::Turns, WALKS, Doing::Stands, Doing::NoCharacter]
            .into_iter()
            .map(|most| {
                let mut s = Stood::default();
                s.add(WALKS, 1.0);
                s.add(most, 4.0);
                s.cause(Some("blocked by the player"))
            })
            .collect();
        assert_eq!(causes.iter().collect::<HashSet<_>>().len(), causes.len(), "{causes:?}");
        assert!(causes[1].contains("door 00000D00") && causes[3].contains("100 units/s") && causes[3].ends_with("blocked by the player"), "{causes:?}");
        let mut s = Stood { detours: 3, ..Default::default() };
        s.add(Doing::Turns, 0.5);
        s.add(WALKS, 4.5);
        assert_eq!(s.spent(), "0.5 s turning, 4.5 s walking; 3 detours");
    }
}
