//! The weapon type and hand grip scripts set (`SetWeaponType`, `SetWeaponHandGrip`), held
//! and animated (#2272; docs/spec-notes/weapon-stat-bridge.md §4). Combat's half of a
//! weapon follows the scripts in `nvf_play::combat::script_weapon_stats`; the stance, the
//! draw, aim, attack and reload clips and the grip come from the actor records' weapons
//! (`ActorWorld::actors`), and this brings those in step.
//!
//! A `TempCloneForm` copy has no record: it gets its original's, so it is held and drawn as
//! its original is, and then its own changes. A weapon in the hand is taken up again when
//! its type changes (the player's also when its grip does), through the queue
//! `ReloadEquippedModels` uses. Every sync starts from the records' values.

use crate::actors::ActorWorld;
use crate::limbs::ActorRig;
use bevy::prelude::*;
use fnv_actor::records::{hand_grip, ActorForms};
use fnv_extender::nvse_gaps::EQUIP_SLOT_WEAPON_BIT;
use fnv_extender::traits::*;
use fnv_game::Game;
use fnv_sim::FormId;
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A weapon's type and grip; `None`: the actor records do not have the weapon.
type Held = Option<(Option<String>, Option<u8>)>;

/// What the last sync did.
#[derive(Default)]
pub(crate) struct WeaponAnimSync {
    key: Option<(u64, u64)>,
    /// The records' type and grip of each weapon changed.
    authored: HashMap<FormId, (Option<String>, Option<u8>)>,
    /// The copies this gave their originals' record.
    copies: BTreeSet<FormId>,
}

fn held(actors: &ActorForms, id: FormId) -> Held {
    actors.weapons.get(&id).map(|w| (w.anim_type.clone(), w.grip))
}

impl WeaponAnimSync {
    /// Bring `actors` in step with `game`. Gives the weapons whose type or grip is another
    /// one than before, with whether the type is.
    fn accept(&mut self, game: &Game<'_>, actors: &mut ActorForms) -> BTreeMap<FormId, bool> {
        let copies: BTreeSet<FormId> = game.clones().keys().copied().filter(|&c| self.copies.contains(&c) || (!actors.weapons.contains_key(&c) && actors.weapons.contains_key(&game.unclone(c)))).collect();
        let changed = game.weapon_stat_changes();
        let touched: BTreeSet<FormId> = self.authored.keys().chain(&self.copies).chain(&copies).chain(&changed).copied().collect();
        let before: Vec<(FormId, Held)> = touched.iter().map(|&id| (id, held(actors, id))).collect();

        for (id, (kind, grip)) in std::mem::take(&mut self.authored) {
            if let Some(w) = actors.weapons.get_mut(&id) {
                (w.anim_type, w.grip) = (kind, grip);
            }
        }
        for gone in self.copies.difference(&copies) {
            actors.weapons.remove(gone);
        }
        for &copy in copies.difference(&self.copies) {
            if let Some(w) = actors.weapons.get(&game.unclone(copy)).cloned() {
                actors.weapons.insert(copy, w);
            }
        }
        self.copies = copies;

        for id in changed.iter().chain(&self.copies).copied().collect::<BTreeSet<_>>() {
            let kind = game.weapon_enum_override(id, "animation_type");
            let grip = game.weapon_enum_override(id, "grip_animation").map(hand_grip);
            if kind.is_none() && grip.is_none() {
                continue;
            }
            let Some(w) = actors.weapons.get_mut(&id) else { continue };
            self.authored.insert(id, (w.anim_type.clone(), w.grip));
            if let Some(kind) = kind {
                w.anim_type = Some(kind.to_string());
            }
            if let Some(grip) = grip {
                w.grip = grip;
            }
        }
        before
            .into_iter()
            .filter_map(|(id, was)| {
                let now = held(actors, id);
                (was != now).then(|| (id, was.map(|w| w.0) != now.map(|w| w.0)))
            })
            .collect()
    }
}

pub(crate) fn sync_weapon_anims(script: Option<ResMut<ScriptState>>, world: Option<ResMut<ActorWorld>>, sim: Option<Res<SimState>>, rigs: Query<&ActorRig>, mut last: Local<WeaponAnimSync>) {
    let (Some(mut script), Some(mut world)) = (script, world) else { return };
    let Some(game) = script.rt.as_ref().map(|rt| &rt.game) else { return };
    let key = (game.weapon_stat_revision(), game.clones_revision());
    if last.key == Some(key) {
        return;
    }
    last.key = Some(key);
    let changed = last.accept(game, &mut world.actors);
    if changed.is_empty() {
        return;
    }
    info!("weapon anims: scripts changed the type or grip of {} weapon(s)", changed.len());
    let Some(sim) = sim else { return };
    let mut again = BTreeSet::new();
    let in_hand = |actor: FormId| sim.world.peek(actor).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().iter().any(|w| changed.contains_key(w)));
    if in_hand(FormId::PLAYER_REF) {
        again.insert(FormId::PLAYER_REF);
    }
    for actor in rigs.iter().map(|r| FormId(r.reference)).filter(|&a| a != FormId::PLAYER_REF) {
        if sim.world.equipment(actor).is_some_and(|items| items.iter().any(|w| changed.get(w) == Some(&true))) {
            again.insert(actor);
        }
    }
    if let Some(rt) = script.rt.as_mut() {
        for actor in again {
            rt.game.gaps.queue_equipped_model_reload(actor, EQUIP_SLOT_WEAPON_BIT);
        }
    }
}

#[cfg(test)]
mod tests;
