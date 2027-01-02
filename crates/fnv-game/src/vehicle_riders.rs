//! NPCs in the seats of the code mods' vehicles (#11266) [design: the original has no
//! vehicles to sit in].
//!
//! The code mods' side says every frame who sits where ([`Game::seat_riders`]); the game
//! has each of them there, cell and heading included, and the AI (`fnv_ai::rider`) and the
//! drawing go by [`Game::vehicle_rider`]. Nothing here is saved: a loaded game's riders are
//! named again once the vehicles are back.
//!
//! - Getting in and getting out count as being put somewhere (`Game::note_relocated`):
//!   the furniture, the walk and the package's progress before are given up, and the
//!   package goes on from the new place afterwards.
//! - A rider is in the vehicle's place (interior or worldspace, [`SeatPose::place`]),
//!   wherever the player is; with no place named, in the one the player was in when it got
//!   in.
//! - One dead, knocked out, disabled or deleted is not held: its body is the ragdoll's. It
//!   is held again once it is up, while its seat is still its own.

use crate::game::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// The place a vehicle is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatPlace {
    Interior(FormId),
    World(FormId),
}

/// A seat's pose, or the spot and heading an NPC gets out at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeatPose {
    pub pos: [f32; 3],
    /// Compass heading, radians.
    pub heading: f32,
    pub place: Option<SeatPlace>,
}

/// An NPC held in a vehicle's seat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rider {
    pub pose: SeatPose,
    /// Its cell now.
    pub cell: Option<FormId>,
}

impl Game<'_> {
    /// Where `actor` is held in a vehicle's seat, if it is in one.
    pub fn vehicle_rider(&self, actor: FormId) -> Option<&Rider> {
        self.vehicle_riders.get(&actor)
    }

    /// The NPCs in vehicle seats.
    pub fn vehicle_riders(&self) -> &BTreeMap<FormId, Rider> {
        &self.vehicle_riders
    }

    /// Who sits in a vehicle now, and where: all of them, every frame; whoever is not named
    /// any more is let go. `exits`: where those getting out are put.
    pub fn seat_riders(&mut self, seats: &BTreeMap<FormId, SeatPose>, exits: &[(FormId, SeatPose)]) {
        let old = std::mem::take(&mut self.vehicle_riders);
        for &(actor, at) in exits.iter().filter(|(a, _)| !seats.contains_key(a)) {
            if !self.can_ride(actor) {
                continue;
            }
            let cell = self.rider_cell(actor, old.get(&actor), at);
            self.put_rider(actor, cell, at, true);
        }
        for (&actor, &pose) in seats {
            if !self.can_ride(actor) {
                continue;
            }
            let before = old.get(&actor);
            let cell = self.rider_cell(actor, before, pose);
            self.put_rider(actor, cell, pose, before.is_none());
            self.vehicle_riders.insert(actor, Rider { pose, cell });
        }
        // Let go with no spot named: it goes on from where the seat had it.
        for &actor in old.keys().filter(|a| !seats.contains_key(a) && !exits.iter().any(|(e, _)| e == *a)) {
            if self.can_ride(actor) {
                self.teleported.insert(actor);
            }
        }
    }

    /// An NPC or creature that is there and up.
    fn can_ride(&self, actor: FormId) -> bool {
        let base = match self.world.peek(actor) {
            Some(s) => Some(s.base),
            None => self.world.placed.get(actor).map(|p| p.base),
        };
        actor != FormId::PLAYER_REF
            && base.is_some_and(|b| crate::ai::is_actor_base(self.world.forms, b))
            && !self.lets_go_of_furniture(actor)
    }

    /// The cell under `pos` in the vehicle's place.
    fn rider_cell(&self, actor: FormId, before: Option<&Rider>, at: SeatPose) -> Option<FormId> {
        let placed = &self.world.placed;
        let named = match at.place {
            Some(SeatPlace::Interior(cell)) => Some(cell),
            Some(SeatPlace::World(world)) => placed.world_cell_at(world, at.pos),
            None => None,
        };
        if named.is_some() {
            return named;
        }
        let from = before.and_then(|r| r.cell).or_else(|| self.cell_of(FormId::PLAYER_REF)).or_else(|| self.cell_of(actor))?;
        Some(placed.exterior_cell_at(from, at.pos).unwrap_or(from))
    }

    fn put_rider(&mut self, actor: FormId, cell: Option<FormId>, at: SeatPose, afresh: bool) {
        if self.set_actor_place(actor, cell, at.pos, at.heading).is_ok() && afresh {
            self.note_relocated(actor, cell, at.pos);
        }
    }
}
