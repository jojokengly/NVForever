//! An NPC in a vehicle's seat (`fnv_game::vehicle_riders`, #11266) [design].
//!
//! Its walker is where the seat is and faces the way the vehicle does, and nothing else
//! moves or turns it: it is rooted and its heading fixed ([`Ai::root`],
//! [`Ai::fix_heading`]) while it rides. Let go, it is as it was before, and its package
//! begins again where it got out ([`Ai::relocate`], `Game::teleported`).

use crate::carry::{Ai, Agent};
use crate::goal;
use fnv_game::Game;
use fnv_sim::FormId;

impl Agent {
    /// It sits in a vehicle's seat.
    pub fn rides(&self) -> bool {
        self.ride.is_some()
    }
}

impl Ai {
    /// Bring the riders' walkers to their seats, and let go of who got out. Called before
    /// each update; costs nothing with nobody in a vehicle.
    pub fn carry_riders(&mut self, game: &mut Game) {
        if game.vehicle_riders().is_empty() && self.riders.is_empty() {
            return;
        }
        let out: Vec<FormId> = self.riders.iter().copied().filter(|a| game.vehicle_rider(*a).is_none()).collect();
        for actor in out {
            self.riders.remove(&actor);
            if let Some(a) = self.agents.get_mut(&actor) {
                if let Some((rooted, fixed)) = a.ride.take() {
                    (a.rooted, a.fixed) = (rooted, fixed);
                }
            }
        }
        let riders: Vec<_> = game.vehicle_riders().iter().map(|(a, r)| (*a, *r)).collect();
        for (actor, rider) in riders {
            let Some(a) = self.agents.get(&actor) else { continue };
            if a.ride.is_none() {
                let was = (a.rooted, a.fixed);
                self.root(game, actor);
                self.agents.get_mut(&actor).expect("listed").ride = Some(was);
                self.riders.insert(actor);
            }
            let a = self.agents.get_mut(&actor).expect("listed");
            // Also when something unrooted it meanwhile.
            (a.rooted, a.fixed) = (true, true);
            a.face_to = None;
            let w = &mut a.walker;
            if let Some(cell) = rider.cell {
                w.space = goal::space_of_cell(game.world.placed, cell);
            }
            (w.feet, w.heading, w.tri) = (rider.pose.pos, rider.pose.heading, fnv_nav::graph::NONE);
            (w.turning, w.moving, w.air) = (false, false, None);
        }
    }
}
