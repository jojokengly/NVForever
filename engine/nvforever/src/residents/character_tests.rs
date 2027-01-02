//! Whose walking character goes on (#10587): none for an actor nobody walks here any more,
//! which would push the player unseen. A synthetic room, the player at the origin.

use super::brought_tests::{phys, scene, Scene, GROUND};
use fnv_ai::{Activity, ProcessLevel};
use fnv_sim::FormId;
use nvf_play::phys::PhysState;

/// An actor on its way at the player, its character running at 230 units/s.
fn running() -> (Scene, PhysState, FormId) {
    let mut s = scene([-300.0, 0.0, 0.0]);
    let mut p = phys(&[GROUND]);
    let id = s.follower;
    s.game.teleported.clear();
    s.game.brought_along.clear();
    s.core.ai.agents.get_mut(&id).unwrap().activity = Activity::Travelling;
    assert!(p.add_npc(id.0, [-300.0, 0.0, 0.0]));
    p.npcs.get_mut(&id.0).unwrap().velocity = [230.0, 0.0];
    (s, p, id)
}

#[test]
fn a_walking_actor_keeps_its_character() {
    let (mut s, mut p, id) = running();
    s.core.drop_characters(&s.game, &mut p);
    assert_eq!(p.npcs[&id.0].velocity, [230.0, 0.0]);
    // Until it is there.
    s.core.ai.agents.get_mut(&id).unwrap().activity = Activity::There;
    s.core.drop_characters(&s.game, &mut p);
    assert!(p.npcs.is_empty());
}

#[test]
fn a_disabled_or_deleted_actor_loses_its_character() {
    let (mut s, mut p, id) = running();
    s.game.world.set_enabled(id, false).unwrap();
    s.core.drop_characters(&s.game, &mut p);
    assert!(p.npcs.is_empty(), "disabled on its run");
    // Also one an attack clip carries.
    let (mut s, mut p, id) = running();
    s.core.carried.insert(id.0, ([0.0; 3], 0.0));
    s.game.world.set_deleted(id, true).unwrap();
    s.core.drop_characters(&s.game, &mut p);
    assert!(p.npcs.is_empty(), "deleted on its run");
}

#[test]
fn an_actor_out_of_the_loaded_area_loses_its_character() {
    let (mut s, mut p, id) = running();
    s.core.ai.set_level(&s.game, id, ProcessLevel::MidHigh);
    assert_eq!(s.core.ai.agents[&id].activity, Activity::Travelling, "it goes on its way there");
    s.core.drop_characters(&s.game, &mut p);
    assert!(p.npcs.is_empty());
}

#[test]
fn an_actor_a_script_moves_loses_its_character() {
    let (mut s, mut p, id) = running();
    s.game.teleported.insert(id);
    s.core.take_moved(&mut s.game, true, &fnv_nav::NavGraph::default(), Some(&mut p));
    assert!(p.npcs.is_empty());
}

/// A falling actor keeps its character until it lands, but not once it is disabled.
#[test]
fn a_falling_actor_disabled_in_the_air_loses_its_character() {
    let (mut s, mut p, id) = running();
    s.core.ai.agents.get_mut(&id).unwrap().activity = Activity::There;
    p.npcs.get_mut(&id.0).unwrap().ch.grounded = false;
    s.core.falling.insert(id.0, ([0.0; 3], 0.0));
    let nav = fnv_nav::NavGraph::default();
    s.core.fall(&mut s.game, &nav, &mut p, 0.1);
    s.core.drop_characters(&s.game, &mut p);
    assert!(p.npcs.contains_key(&id.0), "still falling");
    s.game.world.set_enabled(id, false).unwrap();
    s.core.fall(&mut s.game, &nav, &mut p, 0.2);
    s.core.drop_characters(&s.game, &mut p);
    assert!(p.npcs.is_empty() && s.core.falling.is_empty());
}

/// A co-op guest walks nobody: also an actor its AI no longer has loses its character.
#[test]
fn a_guest_keeps_no_characters() {
    let (mut s, mut p, id) = running();
    assert!(p.add_npc(0x999, [200.0, 0.0, 0.0]));
    s.core.follow(&mut s.game, None, Some(&mut p), None, 0.0);
    assert!(p.npcs.is_empty());
    assert_eq!(s.core.ai.agents[&id].activity, if s.core.list.is_empty() { Activity::Travelling } else { Activity::There });
}
