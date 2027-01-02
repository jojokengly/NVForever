//! An actor knocked down and thrown, which gets up elsewhere (#11282). The made-up world of
//! `carry.rs`.

use super::*;

/// Scripts get the place a restrained actor got up at, also after a save and load; it stays
/// there with the package it had, and goes on from there once it is released.
#[test]
fn a_restrained_actor_is_where_it_got_up() {
    let f = fixture();
    let mut s = sim(&f, &[R_TRAVEL]);
    let actor = FormId(R_TRAVEL);
    s.game.extra.entry(actor).or_default().restrained = true;
    s.run(1.0);
    let (was, begun) = (s.feet(R_TRAVEL), s.events(R_TRAVEL).len());
    let up = [was[0] + 60.0, was[1] + 40.0, was[2]];
    assert_eq!(s.ai.stand_at(&mut s.game, actor, up, 1.5), Ok(true));
    let stands = |s: &Sim| {
        let r = s.game.world.peek(actor).unwrap();
        (r.pos, r.rot[2], s.feet(R_TRAVEL))
    };
    let cell = s.game.cell_of(actor);
    assert!(cell.is_some());
    assert_eq!(stands(&s), (up, 1.5, up));
    s.run(30.0);
    assert_eq!(stands(&s), (up, 1.5, up), "it does not walk off");
    assert_eq!(s.events(R_TRAVEL).len(), begun, "nothing is started afresh");

    let text = serde_json::to_string(&s.game.snapshot()).unwrap();
    let back: fnv_game::game::GameSnapshot = serde_json::from_str(&text).unwrap();
    let world = World::restore(&f.forms, &f.refs, &back.sim).unwrap();
    let game = fnv_extender::restore(&f.data, world, s.game.cfg, &back).unwrap();
    let mut ai = Ai::new(AiConfig { walk_speed: 100.0, run_speed: 400.0, ..AiConfig::default() });
    ai.add(&game, actor).unwrap();
    let mut s = Sim { game, ai, nav: nav() };
    s.run(5.0);
    assert_eq!(stands(&s), (up, 1.5, up), "after the load");
    assert_eq!(s.game.cell_of(actor), cell);
    s.game.extra.get_mut(&actor).unwrap().restrained = false;
    s.run(40.0);
    assert!(dist(s.feet(R_TRAVEL), [5250.0, 5250.0, 50.0]) < 5.0, "{:?}", s.feet(R_TRAVEL));
}

#[test]
fn an_actor_the_ai_does_not_know_is_left_alone() {
    let f = fixture();
    let mut s = sim(&f, &[R_TRAVEL]);
    assert_eq!(s.ai.stand_at(&mut s.game, FormId(R_PATROL), [1.0; 3], 0.0), Ok(false));
}
