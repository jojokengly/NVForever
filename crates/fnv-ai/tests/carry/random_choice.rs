//! How often an unseen actor's packages with a random condition are drawn (#10408).
//! Synthetic data: the actor's first package takes it out of its house (A) to the street (B)
//! on a low draw, the second keeps it at home.

use super::*;
use fnv_game::cond::{Cmp, Condition, Operand, RunOn};

const OUT: FormId = FormId(0xA30);
const HOME: FormId = FormId(0xA31);
const ACTOR: FormId = FormId(R_TRAVEL);
/// The draws: below 50 takes it out.
const LOW: Option<u32> = Some(0);
const HIGH: Option<u32> = Some(99);

fn out_on_a_low_draw() -> Fixture {
    let mut f = fixture();
    let mut out = f.data.package_defs[&FormId(P_TRAVEL_B)].clone();
    // It does not hold its actor: another may be chosen on the way.
    out.flags = 0;
    // GetRandomPercent (schemas/script/functions.json, condition 77).
    out.conditions = vec![Condition { function: 77, params: vec![], cmp: Cmp::Lt, rhs: Operand::Value(50.0), or: false, run_on: RunOn::Subject }];
    let home = f.data.package_defs[&FormId(P_DEFAULT)].clone();
    f.data.package_defs.insert(OUT, out);
    f.data.package_defs.insert(HOME, home);
    f.data.actors.get_mut(&FormId(N_TRAVEL)).unwrap().packages = vec![OUT, HOME];
    f
}

/// Just past its periodic choice, on its way out: its next one is most of 10 s off.
fn setting_off(f: &Fixture) -> Sim<'_> {
    let mut s = sim(f, &[R_TRAVEL]);
    s.game.fixed_random_percent = HIGH;
    s.run(1.0);
    assert_eq!(s.game.current_package(ACTOR), Some(HOME));
    s.game.fixed_random_percent = LOW;
    for _ in 0..30 {
        s.run(0.5);
        if s.game.current_package(ACTOR) == Some(OUT) {
            assert_eq!(s.ai.agents[&ACTOR].activity, Activity::Travelling);
            return s;
        }
    }
    panic!("the periodic choice draws again within its 10 s");
}

/// Its way leads into the loaded area, so it is updated every frame: that is no new choice.
/// Its periodic one is, as for an actor in sight.
#[test]
fn an_actor_on_its_way_into_the_loaded_area_draws_only_at_its_periodic_choice() {
    let f = out_on_a_low_draw();
    let mut s = setting_off(&f);
    s.game.fixed_random_percent = HIGH;
    assert!(s.ai.set_level(&s.game, ACTOR, fnv_ai::ProcessLevel::Coming));
    let updates = s.ai.process_stats.coming_updates;
    s.run(4.0);
    assert!(s.ai.process_stats.coming_updates >= updates + 8, "updated every frame");
    assert_eq!(s.game.current_package(ACTOR), Some(OUT), "{:?}", s.events(R_TRAVEL));
    assert_eq!(s.ai.agents[&ACTOR].activity, Activity::Travelling, "it goes on");
    s.run(8.0);
    assert_eq!(s.game.current_package(ACTOR), Some(HOME), "the periodic choice: {:?}", s.events(R_TRAVEL));
}

/// One updated now and then still chooses before it walks the whole interval (#3041).
#[test]
fn an_actor_updated_now_and_then_still_chooses_before_it_walks() {
    let f = out_on_a_low_draw();
    let mut s = setting_off(&f);
    s.game.fixed_random_percent = HIGH;
    assert!(s.ai.set_level(&s.game, ACTOR, fnv_ai::ProcessLevel::MidHigh));
    // The AI alone, without the game's periodic choice.
    let at = s.feet(R_TRAVEL);
    for _ in 0..40 {
        s.ai.update(&mut s.game, &s.nav, 0.5);
    }
    assert!(s.ai.process_stats.low_updates >= 1);
    assert_eq!(s.game.current_package(ACTOR), Some(HOME), "{:?}", s.events(R_TRAVEL));
    assert!(dist(s.feet(R_TRAVEL), at) < 60.0, "not walked out first");
}

/// Far from the player its own update makes the choice, every 120 s, and the game's periodic
/// one leaves it alone in between (#10481).
#[test]
fn a_far_actor_chooses_at_its_own_updates_only() {
    let f = out_on_a_low_draw();
    let mut s = sim(&f, &[R_TRAVEL]);
    s.game.fixed_random_percent = HIGH;
    // Some other cell is the loaded one.
    s.game.loaded_cells.insert(FormId(0xFFFFF));
    s.run(1.0);
    assert!(s.ai.set_level(&s.game, ACTOR, fnv_ai::ProcessLevel::Low));
    let updates = |s: &Sim| s.ai.process_stats.low_updates;
    // Two of its updates: the first may come early (`first_low`, its share of the interval).
    for _ in 0..2 {
        let n = updates(&s);
        while updates(&s) == n {
            s.run(0.5);
        }
    }
    assert_eq!(s.game.current_package(ACTOR), Some(HOME));
    s.game.fixed_random_percent = LOW;
    let n = updates(&s);
    s.run(110.0);
    assert_eq!(updates(&s), n, "its next update is 120 s on");
    assert_eq!(s.game.current_package(ACTOR), Some(HOME), "{:?}", s.events(R_TRAVEL));
    s.run(12.0);
    // The walk just begun is gone on with in an update of its own.
    assert!(updates(&s) > n);
    assert_eq!(s.game.current_package(ACTOR), Some(OUT), "{:?}", s.events(R_TRAVEL));
}
