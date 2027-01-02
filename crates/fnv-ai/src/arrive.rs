//! Actors already at their package's place when the player arrives (issue #1208).
//!
//! After a fast travel or a load door the original shows the destination's actors where
//! their current package has them: Boone at his post by the dinosaur when the player
//! fast travels to Novac at 5am, Cass already drinking at the Mojave Outpost's bar on
//! entering, the Goodsprings settler already seated in the Prospector Saloon [observed,
//! owner, issue #1208]. Ours walked there in front of the player: an actor of a cell
//! that was not loaded joined the AI at its editor place (or where the low process had
//! left it) and only then set off.
//!
//! So here the engine, while the loading screen of the player's own trip (a load door,
//! a fast travel; not a script's MoveTo) is up, hands the AI each actor near the
//! destination that was not in the loaded area shortly before the trip
//! ([`Ai::arrive`]); the AI takes up the actor's current package and, instead of
//! walking, puts it where the walk ends: at the package's place, on the furniture the
//! package or its sandbox gives it, at the patrol point it sets off for (one that goes
//! round: the nearest, as when its package begins) or at a patrol's last point (one that
//! goes once, its waits on the way over) [hypothesis: the original's actors were seen at
//! the place, not part-way; whether it puts them exactly at the end or somewhere within
//! the package's radius is for the observer, docs/handoff/observer-checks.md].
//!
//! Only a walk that starts near the player is skipped: in the loaded area, the cell
//! buffer or an interior behind a door of the loaded cells (the engine says which, the
//! `near` of [`Ai::arrive`]): Boone, in his room behind the motel's door, to the
//! dinosaur in the street. An actor farther away comes as the low process brings it,
//! stopping at the loaded area's edge ([`crate::process`]: Malcolm Holmes). Actors the
//! player could see shortly before the trip are never moved: the engine leaves them out
//! (a short fast travel inside the loaded area, or out of a house and straight back,
//! moves nobody [design, issue #1208]).
//!
//! The far side of a seamless door is loaded ahead out of the player's sight (#5771): the
//! engine hands its actors over when it is loaded, the player still on this side
//! ([`Ai::arrive_unseen`]). Only walks that also end out of sight are skipped there, so
//! nobody is put where the player can see them appear; one whose walk ends in sight walks
//! it [design, #5771].
//!
//! Two walks are not skipped on arrival (#9505, player reports R-4VJ3KLF2, R-ME75EUE2 and
//! R-GV8EPM2N):
//! - A sandbox's or a wander's walk to a spot of its own area ([`crate::sandbox::Doing::Wandering`]):
//!   the actor is in its area already, and where in it is a random choice of ours, not a
//!   place the original was seen to have it [design]. TTW's Colonel Autumn, enabled by MQ05
//!   just before the player came in and on his fallback wander until his script ran, was put
//!   at a wander spot 214 units from where the data places him and then held the
//!   interrogation of Dad across the room. A walk into the area, to furniture or to an idle
//!   marker is still skipped (Cass at the bar).
//! - On a loading screen's arrival ([`Ai::arrive_after`]), a walk longer than the actor could
//!   have walked in play since its package began: the game hours since then
//!   (`Game::package_age_hours`) less the trip's own, as seconds of play at the TimeScale, at
//!   its walking speed [design: the original walks an actor out of sight at about a walk's
//!   pace, Malcolm Holmes in [`crate::process`]]. It walks from where it is instead. A trip's
//!   hours carry no actor along its path [observed: TTW, docs/spec-notes/fast-travel.md §4,
//!   captures p193c, p193b, p194a, p195a, p185d, p185e: MS01's three super mutants, 6,900 to
//!   8,900 units from the arrival on their travel package, stood within 261 units of their
//!   old places after the loading screen and only then walked]. They had skipped 6,000 to
//!   8,200 units here and stood in Big Town. The short shift the original showed (82 to 261
//!   units) is not explained and not built. When the package began is known for a change of
//!   package and for an actor enabled in play. The limit holds only for a package already
//!   running before the trip, which is what was measured. One that changes in the arrival
//!   itself (the hour moved on in the trip) is put at its place as before: Boone at his post
//!   on a fast travel to Novac in the evening [observed: the owner, #1208; smoke
//!   `arrive-fast-travel-boone`], as the original puts far actors at a new package's place at
//!   once after a jump of the clock (p71a, docs/spec-notes/packages.md §9). For an actor there
//!   all along on its first package it is not known when it began, and it is put at the place
//!   as before (Cass at the bar on entering).
//!
//! Not put anywhere: an actor that is dead, unconscious, restrained, rooted, with its
//! AI off, not in the world, in a combat state (Alert, Combat, Lost) or just put
//! somewhere by a script (MoveTo, [`SCRIPT_MOVE_HOLD`]); one whose
//! package's place is the player or another actor (a hunter sent after the player would
//! land beside them); one following, escorting, searching, fleeing or in a
//! conversation (those walks depend on someone else, and go on as they do now). An actor
//! its own OnLoad block made unconscious beside the bed its Sleep package gives it does not
//! walk, but it is on that bed, here as in any update ([`Ai::lay_unconscious`], #9541).

use crate::carry::{Activity, Ai, AiEvent, Passed, StepMode, Talking};
use crate::goal::{self, Goal};
use fnv_game::game::Game;
use fnv_game::package::{LocationKind, PackageDef, PackageType};
use fnv_nav::follow::heading_of;
use fnv_nav::{NavGraph, Place};
use fnv_sim::FormId;
use serde::Serialize;

/// At most this many walks are skipped for one actor on arrival: to its package's place,
/// then a sandbox's own walk from there to the furniture or marker it chose [our choice;
/// a bound so that a package that keeps sending its actor on cannot hold the loading].
pub const ARRIVE_WALKS: usize = 3;

/// An actor a script put somewhere (MoveTo, [`Ai::relocate`]) less than this long before
/// (`Game::time`, seconds, which stands still under a loading screen) stays where it was
/// put [design: a scene's MoveTo just before the player comes in is the script's word].
pub const SCRIPT_MOVE_HOLD: f64 = 10.0;

/// How far from a walk's end the navmesh is looked for to stand the actor on, game units
/// [our choice: the path's end is on the navmesh already, this only finds its triangle].
const ARRIVE_NAV_REACH: f32 = 64.0;

/// A bird placed within this height of the navmesh under or over it stays where it was placed
/// ([`bird_place`]), game units [hypothesis: one on the navmesh stayed, one 212 units above it
/// did not (#11290). Of the 43 ravens FalloutNV.esm places, 33 have navmesh under or over them,
/// one of these 36 units off, three from 212 on: any limit in between treats them alike].
const BIRD_ON_NAVMESH: f32 = 64.0;
/// How far round a bird's place the triangles are looked at [design: the farthest centre any of
/// those ravens gets is under 450 units off, sideways].
const BIRD_SEARCH: f32 = 1024.0;

/// Where a bird that cannot walk (a raven) stands when it is placed at `at`, off the navmesh:
/// the centre of the navmesh triangle whose centre is nearest [observed: four ravens of
/// FalloutNV.esm, 0x00161759, 0x0016177B, 0x0017B3FD, 0x00172B64, to within a unit from the first
/// reading after their cells loaded, #11290]. `None`: on the navmesh it stays [observed:
/// 0x00161776], and with no navmesh about.
pub fn bird_place(nav: &NavGraph, at: Place) -> Option<[f32; 3]> {
    if nav.locate(at.space, at.pos, BIRD_ON_NAVMESH).is_some() {
        return None;
    }
    nav.nearest_centre(at.space, at.pos, BIRD_SEARCH)
}

/// What [`Ai::arrive`] did with an actor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Arrival {
    /// Its package, where it was and where it is now.
    pub package: FormId,
    pub from: Place,
    pub to: Place,
    /// The walks skipped, and how long they were together (straight lines between the
    /// ends of those within one space), game units.
    pub walks: usize,
    pub skipped: f32,
    /// The furniture it now uses (the engine seats it at once), if any.
    pub furniture: Option<FormId>,
}

impl Ai {
    /// `actor` is near the player as the player arrives somewhere (module notes): it
    /// takes up its current package, chosen again for the hour it is now, and is put
    /// where that package's walk would take it, on the furniture it would use there.
    /// `near` says whether a place is near the player (the loaded area, the cell buffer,
    /// an interior behind a door of the loaded cells): only a walk starting there is
    /// skipped. Returns what was done, or `None` when it was not put anywhere (already
    /// there, nowhere to go, or one of those left alone).
    pub fn arrive(&mut self, game: &mut Game, nav: &NavGraph, actor: FormId, near: &dyn Fn(Place) -> bool) -> Option<Arrival> {
        self.arrive_where(game, nav, actor, near, &|_| true, None)
    }

    /// As [`Ai::arrive`] for the player's own trip behind a loading screen, `away` game hours
    /// long (0 through a load door): a walk is skipped only as far as the actor could have
    /// walked it in play since its package began, the trip's hours left out (module notes,
    /// #9505).
    pub fn arrive_after(&mut self, game: &mut Game, nav: &NavGraph, actor: FormId, near: &dyn Fn(Place) -> bool, away: f64) -> Option<Arrival> {
        self.arrive_where(game, nav, actor, near, &|_| true, Some(away.max(0.0)))
    }

    /// As [`Ai::arrive`] for a place loaded ahead out of the player's sight (module notes,
    /// #5771): a walk is skipped only when it starts where `near` holds and ends where
    /// `unseen` does.
    pub fn arrive_unseen(&mut self, game: &mut Game, nav: &NavGraph, actor: FormId, near: &dyn Fn(Place) -> bool, unseen: &dyn Fn(Place) -> bool) -> Option<Arrival> {
        self.arrive_where(game, nav, actor, near, unseen, None)
    }

    /// [`Ai::arrive`]'s work: walks that start where `near` holds and end where `lands`
    /// does are skipped; with `away` (the player's trip, game hours), only as far as the time
    /// since the package began allows (module notes).
    fn arrive_where(&mut self, game: &mut Game, nav: &NavGraph, actor: FormId, near: &dyn Fn(Place) -> bool, lands: &dyn Fn(Place) -> bool, away: Option<f64>) -> Option<Arrival> {
        self.agents.get(&actor)?;
        // One its OnLoad made unconscious beside its bed is on it already (#9541).
        self.lay_unconscious(game, nav, actor);
        let a = &self.agents[&actor];
        let held = game.extra.get(&actor).is_some_and(|e| e.dead || e.out_cold() || e.restrained);
        let put = self.script_moved.get(&actor).is_some_and(|t| game.time - t < SCRIPT_MOVE_HOLD);
        if a.rooted || held || put || !game.present(actor) || game.ai_off(actor) || game.awareness.state(actor).in_combat() {
            return None;
        }
        let from = Place { space: a.walker.space, pos: a.walker.feet };
        if !near(from) {
            return None;
        }
        // The hour may have moved on in the trip (a fast travel's hours): the package of
        // now, not of the last periodic choice.
        let before = game.current_package(actor);
        let package = game.update_package(actor);
        game.package_chosen(actor);
        let package = package?;
        // How far it could have walked in play since its package began, when that is known:
        // the trip's hours walk nobody. One changed just now (the hour moved on in the trip)
        // is put at its place, unlimited (module notes).
        let changed = before.is_some_and(|b| b != package);
        let hours = away.filter(|_| !changed).and_then(|away| game.package_age_hours(actor).map(|h| (h - away).max(0.0)));
        let walk = self.calm_speeds(actor).walk;
        let mut allowed = hours.map(|h| (h * 3600.0 / game.time_scale()) as f32 * walk);
        if game.package_def(&package).is_none_or(|d| placed_on_an_actor(game, actor, d)) {
            return None;
        }
        let (mut walks, mut skipped) = (0, 0.0);
        let mut limit = ARRIVE_WALKS;
        while walks < limit {
            // Takes up the package (its goal and walk), as an update in a menu does.
            self.step_actor(game, nav, actor, 0.0, &mut Passed, StepMode::Quiet);
            let a = &self.agents[&actor];
            // At the place of a sandbox: what it does there, chosen now.
            if a.activity == Activity::There && a.sandbox.as_ref().is_some_and(|s| s.pending.is_none()) {
                self.sandbox_step(game, nav, actor);
            }
            let Some(to) = self.skippable(actor) else { break };
            // Only a walk that starts near the player (module notes), and, ahead of the
            // player behind a seamless door, ends out of sight.
            let at = Place { space: self.agents[&actor].walker.space, pos: self.agents[&actor].walker.feet };
            if !near(at) || !lands(to) {
                break;
            }
            if let Some(left) = allowed.as_mut() {
                let length = self.walk_length(actor);
                if length > *left {
                    let allowed = *left;
                    self.log(game, actor, AiEvent::ArrivalWalks { package, length, allowed });
                    break;
                }
                *left -= length;
            }
            let a = self.agents.get_mut(&actor).expect("listed");
            let w = &mut a.walker;
            // Facing the way the walk's last stretch went.
            let path = w.follower.as_ref().and_then(|f| f.path.legs.last()).map(|l| l.points.clone()).unwrap_or_default();
            let heading = match path.as_slice() {
                [.., p, q] if goal::dist(*p, *q) > 1.0 => heading_of([q[0] - p[0], q[1] - p[1]]),
                _ => w.heading,
            };
            if w.space == to.space {
                skipped += goal::dist(w.feet, to.pos);
            }
            w.space = to.space;
            w.feet = to.pos;
            w.heading = heading;
            w.tri = nav.nearest(to.space, to.pos, ARRIVE_NAV_REACH).map_or(fnv_nav::graph::NONE, |(t, _)| t);
            (w.turning, w.moving) = (false, false);
            let cell = goal::cell_of_place(game.world.placed, &to);
            let _ = game.set_actor_place(actor, cell, to.pos, heading);
            walks += 1;
            // At its first package's place: a walk there (a sandbox's) is an ordinary one.
            self.starting = None;
            let patrol = match &a.goal {
                Some(Goal::Route(r)) => Some((r.repeatable, r.points.len())),
                _ => None,
            };
            self.arrived(game, nav, actor);
            match patrol {
                // A patrol that goes round is at the point it set off for (the nearest,
                // as when its package begins) and walks on from there in sight.
                Some((true, _)) => break,
                // One that goes once has been walked to its end (Boone's night patrol to
                // the dinosaur's mouth, through his room's and the gift shop's doors):
                // the waits at the points on the way are over too.
                Some((false, n)) => {
                    limit = limit.max(n + 1);
                    if self.agents.get_mut(&actor).expect("listed").wait_until.take().is_some() {
                        self.patrol_on(game, nav, actor);
                    }
                }
                None => {}
            }
        }
        if walks == 0 {
            return None;
        }
        let a = &self.agents[&actor];
        let to = Place { space: a.walker.space, pos: a.walker.feet };
        Some(Arrival { package: a.package?, from, to, walks, skipped, furniture: a.using })
    }

    /// `actor`'s first update since it was handed over, out of the loaded area and standing
    /// where it was placed: it is put at its package's place instead of walking there, when
    /// neither end of the walk is in the loaded area. Walked, the way can lead through the
    /// loaded area, where it chooses again part-way and a package meant for later may pass:
    /// TTW's Shorty (0x06028029), on his way from his house to the police station, stepped
    /// out into Big Town within the distance his homecoming package 0x0602907E asks for, was
    /// home at once and so counted as rescued (#10008). [observed: an unloaded actor was at
    /// its new package's place in the sample the package began, ai-observer.md §7;
    /// hypothesis: that it is so for the first package too.] A locked door on the way that
    /// opens in place does not matter: Red (0x06025252) belongs behind one, as a captive. A
    /// locked load door keeps it out, unless it has the key or owns the door [observed: both,
    /// base game, packages.md §8.1]. Later packages are walked as before (Malcolm Holmes, [`crate::process`]).
    ///
    /// The surroundings of a co-op guest away from the host and the far side of a seamless
    /// door loaded ahead ([`Ai::set_also_loaded`]) count as the loaded area here, at both
    /// ends of the walk: nobody vanishes or appears beside a guest [design, #10218]. Behind
    /// the seamless door the engine's own arrival puts the actors at their places
    /// ([`Ai::arrive_unseen`]).
    ///
    /// The loaded area ([`Ai::set_loaded`]) decides, not the process level: the engine hands
    /// an actor over and updates it in one frame, and sorts it into its level in the next.
    /// Returns whether it was put there.
    pub(crate) fn start_at_place(&mut self, game: &mut Game, nav: &NavGraph, actor: FormId) -> bool {
        let Some(a) = self.agents.get_mut(&actor) else { return false };
        if !std::mem::take(&mut a.unstarted) {
            return false;
        }
        let at = Place { space: a.walker.space, pos: a.walker.feet };
        let Some(watched) = self.watched() else { return false };
        let unseen = |p: Place| !watched.iter().any(|l| l.holds(p.space, p.pos));
        // Put somewhere by a script, or on its way when a save was made: it goes on from
        // there.
        let placed = game.world.placed.get(actor).is_some_and(|p| {
            p.cell.is_some_and(|c| goal::space_of_cell(game.world.placed, c) == at.space) && goal::dist(p.pos, at.pos) <= self.cfg.arrive
        });
        // "No Low Level Processing": nothing out of the loaded area.
        if !unseen(at) || !placed || self.script_moved.contains_key(&actor) || game.no_low_level_processing(actor) {
            return false;
        }
        let logged = self.events.len();
        self.starting = Some(actor);
        let arrival = self.arrive_unseen(game, nav, actor, &unseen, &unseen);
        self.starting = None;
        let Some(arr) = arrival else {
            // It walks after all (its way ends in sight): planned again, locked doors
            // closed to it as ever, and the way just looked for is not told.
            let a = self.agents.get_mut(&actor).expect("listed");
            if a.activity == Activity::Travelling {
                a.walker.follower = None;
                a.activity = Activity::None;
                (a.package, a.goal, a.sandbox, a.talk) = (None, None, None, None);
                if let Some(i) = self.events[logged..].iter().rposition(|e| matches!(e.event, AiEvent::Package { .. })) {
                    self.events.truncate(logged + i);
                }
            }
            return false;
        };
        self.process_stats.started_there += 1;
        self.log(game, actor, AiEvent::StartedThere { package: arr.package, from: arr.from, to: arr.to });
        true
    }

    /// A script moved the clock by more than an hour (`fnv_game::game::Game::take_hour_jump`,
    /// issue #2353: VCG01's `set GameHour to 8` after the player had already left Doc
    /// Mitchell's house, Goodsprings placed for the chargen clock's early morning): handled
    /// like the end of a wait. Every actor the periodic choice covers chooses its package
    /// now (`Game::choose_packages_now`), and every actor here that the player cannot see
    /// is put where its new package's walk ends, as on arrival ([`Ai::arrive`] with
    /// `unseen` for its `near`: only a walk starting out of sight is skipped, so one that
    /// lands in view walks on from there in sight). Actors in view are not moved: they
    /// set off on their new packages in the next updates. [design, #2353; what the
    /// original does after a script's GameHour write is not described by any source read,
    /// docs/spec-notes/packages.md §9.] Returns those put somewhere, in FormID order.
    pub fn hour_jumped(&mut self, game: &mut Game, nav: &NavGraph, unseen: &dyn Fn(Place) -> bool) -> Vec<(FormId, Arrival)> {
        game.choose_packages_now();
        let actors: Vec<FormId> = self.agents.keys().copied().collect();
        // Not timed (module notes): the packages begin with the jump, and the original puts
        // the far ones at the new place at once [observed: job p71a, packages.md §9.1].
        actors.into_iter().filter_map(|actor| self.arrive_where(game, nav, actor, unseen, &|_| true, None).map(|a| (actor, a))).collect()
    }

    /// How long the rest of `actor`'s walk is, game units: from its feet along the corners
    /// of its path (a leg in another space starts afresh at its first corner).
    fn walk_length(&self, actor: FormId) -> f32 {
        let a = &self.agents[&actor];
        let Some(f) = a.walker.follower.as_ref() else { return 0.0 };
        let mut at = (a.walker.space, a.walker.feet);
        let mut length = 0.0;
        for (i, leg) in f.path.legs.iter().enumerate().skip(f.leg) {
            let from = if i == f.leg { f.next } else { 0 };
            for p in leg.points.iter().skip(from) {
                if at.0 == leg.space {
                    length += goal::dist(at.1, *p);
                }
                at = (leg.space, *p);
            }
        }
        length
    }

    /// Where `actor`'s walk ends, when it is one [`Ai::arrive`] skips: a walk of its
    /// package to its place (or a patrol's point), or of its sandbox to what it chose; not
    /// a sandbox's walk to a spot of its own area (module notes, #9505).
    fn skippable(&self, actor: FormId) -> Option<Place> {
        let a = &self.agents[&actor];
        let own = a.package.is_some()
            && a.activity == Activity::Travelling
            && a.chat.is_none()
            && a.search.is_none()
            && a.errand.is_none()
            && a.weapon_order.is_none()
            && a.backing.is_none()
            && matches!(a.talk, None | Some(Talking::ToWait));
        let kind = matches!(a.goal, Some(Goal::Near { .. } | Goal::Inside { .. } | Goal::Route(_) | Goal::Talk(_))) || a.sandbox.as_ref().is_some_and(|s| s.pending.is_some());
        let wanders = a.sandbox.as_ref().and_then(|s| s.pending.as_ref()).is_some_and(|c| c.doing == crate::sandbox::Doing::Wandering);
        if !own || !kind || wanders {
            return None;
        }
        a.walker.follower.as_ref().and_then(|f| f.destination())
    }
}

/// Whether `r` is the player, a person or a creature.
pub(crate) fn is_actor(game: &Game, r: FormId) -> bool {
    r == FormId::PLAYER_REF
        || game.world.placed.get(r).is_some_and(|p| game.data.actors.contains_key(&p.base))
        || game.world.peek(r).is_some_and(|s| game.data.actors.contains_key(&s.base))
}

/// Whether `def` has its actor stay near the player or another actor (its location
/// names one, directly or as the actor's linked reference; a Guard package keeping near
/// what it guards): its place moves with that actor, so [`Ai::arrive`] does not put it
/// there (a hunter sent after the player would land beside them).
fn placed_on_an_actor(game: &Game, actor: FormId, def: &PackageDef) -> bool {
    let is_actor = |r: FormId| is_actor(game, r);
    if def.ty == PackageType::Guard && def.remain_near_reference() {
        return true;
    }
    if def.posted_at_linked_ref() {
        return game.linked_ref(actor).is_some_and(is_actor);
    }
    match def.location.map(|l| l.kind) {
        Some(LocationKind::NearReference(Some(r))) => is_actor(r),
        Some(LocationKind::NearLinked) => game.linked_ref(actor).is_some_and(is_actor),
        _ => false,
    }
}
