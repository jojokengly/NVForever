//! Walls only the player is stopped by (Code Mods 0.3.1 `player-barrier`, #8670).
//!
//! A mod's wall is an upright segment from `a` to `b` (x, y) between two heights. It
//! joins the actors' blocks the player's movement is clipped by
//! ([`nvf_play::blocking::ActorBlocks::player_walls`], `nvf_play::player`), after the walking
//! actors have been clipped, so it stops the player and nobody else: no collider is made,
//! and actors, projectiles and rays pass [design: actors share the player's character
//! controller, so a collider would stop them too]. Each mod names its walls by its own
//! keys; at most [`MAX_PLAYER_WALLS_PER_MOD`] each; they go when the mod ends.
//!
//! A wall belongs to the interior cell or the worldspace the player is in when it is set,
//! and stops the player only there [design]: the same coordinates mean another spot in
//! every other place.

use nvf_play::blocking::{ActorBlocks, Block};
use crate::codemod_p2a::fnv_codemod;
use crate::codemod_p2b1::Phase2b1Bridge;
use nvf_play::phys::{cells::Space, PhysState};
use bevy::prelude::*;
use fnv_codemod::modifiers::OwnerScope;
use fnv_codemod::phase2b1::{Phase2b1Action, Phase2b1Command, PlayerWallSpec, MAX_PLAYER_WALLS_PER_MOD};
use fnv_codemod::ScopeEvent;
use std::collections::BTreeMap;

/// The half-thickness of a wall, game units: the player's capsule keeps this far out
/// beyond its own radius [design: thin, but never slipped through in one step].
pub const WALL_RADIUS: f32 = 2.0;

/// The block id the walls are listed under ([`Block::actor`]): no actor has it.
pub const WALL_BLOCK: u32 = 0xFFFF_FFF0;

/// Where a wall stands: the interior cell, or the worldspace by its FormID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Interior(u32),
    Worldspace(u32),
}

impl Place {
    fn of(phys: &PhysState) -> Place {
        match phys.space {
            Space::Interior(cell) => Place::Interior(cell),
            Space::Exterior => Place::Worldspace(phys.worldspace),
        }
    }
}

/// The mods' walls, by owner and key, each with the place it stands in.
#[derive(Resource, Default, Debug)]
pub struct CodemodPlayerWalls {
    walls: BTreeMap<(String, String), (Option<Place>, PlayerWallSpec)>,
    /// The place the player is in ([`Self::enter`]).
    here: Option<Place>,
    changed: bool,
}

fn owner_key(owner: &OwnerScope) -> String {
    crate::codemod_p2b::owner_scope_key(owner)
}

impl CodemodPlayerWalls {
    /// The player is in `place` now: only the walls set there stop them.
    pub fn enter(&mut self, place: Option<Place>) {
        if self.here != place {
            self.here = place;
            self.changed |= !self.walls.is_empty();
        }
    }

    /// Apply a mod's command or the end of its scope; returns a line for the log.
    pub fn apply(&mut self, action: Phase2b1Action) -> Option<String> {
        match action {
            Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner, key, wall }) => {
                let ok = owner_key(&owner);
                let id = (ok.clone(), key.clone());
                let has = self.walls.keys().filter(|(o, _)| *o == ok).count();
                if !self.walls.contains_key(&id) && has >= MAX_PLAYER_WALLS_PER_MOD {
                    return Some(format!("codemod[{}]: player wall {key:?} refused: {MAX_PLAYER_WALLS_PER_MOD} walls already", owner.mod_id));
                }
                self.walls.insert(id, (self.here, wall));
                self.changed = true;
                Some(format!("codemod[{}]: player wall {key:?} set", owner.mod_id))
            }
            Phase2b1Action::Command(Phase2b1Command::RemovePlayerWall { owner, key }) => {
                self.changed |= self.walls.remove(&(owner_key(&owner), key)).is_some();
                None
            }
            Phase2b1Action::Scope(ScopeEvent::OwnerRetired { owner, .. }) => {
                let ok = owner_key(&owner);
                let before = self.walls.len();
                self.walls.retain(|(o, _), _| *o != ok);
                self.changed |= self.walls.len() != before;
                None
            }
            _ => None,
        }
    }

    /// The walls of the place the player is in, as blocks for the player's clip.
    pub fn blocks(&self) -> Vec<Block> {
        self.walls
            .values()
            .filter(|(place, _)| *place == self.here)
            .map(|(_, w)| Block { actor: WALL_BLOCK, a: w.a, b: w.b, radius: WALL_RADIUS, bottom: w.bottom, top: w.top, pushable: false })
            .collect()
    }

    pub fn len(&self) -> usize {
        self.walls.len()
    }

    pub fn is_empty(&self) -> bool {
        self.walls.is_empty()
    }
}

/// The frame's wall commands, then the walls into [`ActorBlocks::player_walls`].
pub fn apply_codemod_player_walls(
    bridge: Option<Res<Phase2b1Bridge>>,
    mut walls: ResMut<CodemodPlayerWalls>,
    phys: Option<Res<PhysState>>,
    blocks: Option<ResMut<ActorBlocks>>,
) {
    let place = phys.map(|p| Place::of(&p));
    if walls.here != place {
        walls.enter(place);
    }
    if let Some(bridge) = bridge {
        for action in bridge.drain_player_wall_actions() {
            if let Some(line) = walls.apply(action) {
                debug!("{line}");
            }
        }
    }
    if walls.changed {
        if let Some(mut b) = blocks {
            b.player_walls = walls.blocks();
            walls.changed = false;
            info!("codemod: {} player walls", b.player_walls.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::blocking::{clip, PLAYER};

    fn owner(id: &str) -> OwnerScope {
        use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
        OwnerScope::new(SessionEpoch(1), id.to_string(), InstanceGeneration(1), TierKind::Gameplay)
    }

    fn wall() -> PlayerWallSpec {
        // Across the x axis at x = 100, from y -100 to 100, 0 to 200 high.
        PlayerWallSpec { a: [100.0, -100.0], b: [100.0, 100.0], bottom: 0.0, top: 200.0 }
    }

    #[test]
    fn a_wall_stops_the_player_walking_into_it() {
        let mut w = CodemodPlayerWalls::default();
        w.apply(Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner: owner("m"), key: "w1".into(), wall: wall() }));
        let mut all = w.blocks();
        let mut pushes = Vec::new();
        // The player (radius 22) 30 units short of the wall, walking at it at 600 u/s for 0.1 s.
        let v = clip(PLAYER, [600.0, 0.0], [48.0, 0.0, 0.0], 22.0, 120.0, 0.1, &mut all, &mut pushes);
        assert!(48.0 + v[0] * 0.1 <= 100.0 - 22.0 + 0.5, "stopped at the wall, not through it: {v:?}");
        assert!(pushes.is_empty(), "a wall is pushed by nobody");
        // Walking along it is not stopped.
        let along = clip(PLAYER, [0.0, 300.0], [70.0, 0.0, 0.0], 22.0, 120.0, 0.1, &mut all, &mut pushes);
        assert!(along[1] > 250.0, "slides along: {along:?}");
    }

    #[test]
    fn a_wall_stands_only_where_it_was_set() {
        let mut w = CodemodPlayerWalls::default();
        w.enter(Some(Place::Interior(7)));
        w.apply(Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner: owner("m"), key: "w1".into(), wall: wall() }));
        assert_eq!(w.blocks().len(), 1);
        w.enter(Some(Place::Interior(8)));
        assert!(w.blocks().is_empty(), "the same coordinates of another cell are open");
        assert!(w.changed, "the player's blocks are made again");
        w.enter(Some(Place::Worldspace(7)));
        assert!(w.blocks().is_empty(), "a worldspace is no cell");
        // Set again there, the key's wall moves there.
        w.apply(Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner: owner("m"), key: "w1".into(), wall: wall() }));
        assert_eq!((w.len(), w.blocks().len()), (1, 1));
        w.enter(Some(Place::Interior(7)));
        assert!(w.blocks().is_empty());
    }

    #[test]
    fn walls_go_by_key_and_with_their_mod_and_are_capped() {
        let mut w = CodemodPlayerWalls::default();
        w.apply(Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner: owner("m"), key: "a".into(), wall: wall() }));
        w.apply(Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner: owner("m"), key: "a".into(), wall: wall() }));
        w.apply(Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner: owner("n"), key: "a".into(), wall: wall() }));
        assert_eq!(w.len(), 2, "a key set again is the same wall; another mod's key is its own");
        w.apply(Phase2b1Action::Command(Phase2b1Command::RemovePlayerWall { owner: owner("m"), key: "a".into() }));
        assert_eq!(w.len(), 1);
        w.apply(Phase2b1Action::Scope(ScopeEvent::OwnerRetired { owner: owner("n"), reason: fnv_codemod::RetireReason::Unload, targets: vec![], released: vec![] }));
        assert!(w.is_empty());
        for i in 0..MAX_PLAYER_WALLS_PER_MOD + 3 {
            w.apply(Phase2b1Action::Command(Phase2b1Command::SetPlayerWall { owner: owner("m"), key: format!("k{i}"), wall: wall() }));
        }
        assert_eq!(w.len(), MAX_PLAYER_WALLS_PER_MOD);
    }
}
