//! A resident in a vehicle's seat (#11266): what the residents do with its body.
use super::*;
use crate::outfits::tests::{actor_forms, empty_world_data, game, placed_ref, OTHER};
use fnv_game::vehicle_riders::SeatPose;

const CELL: FormId = FormId(0x200);
const ACTOR: FormId = FormId(0x401);
const STOOD: [f32; 3] = [1000.0, 20000.0, 50.0];
const SEAT: SeatPose = SeatPose { pos: [1300.0, 20100.0, 90.0], heading: 0.75, place: None };

/// Taken from furniture, moved to the seat as one put there (no step of its own), and not
/// pushed about in it; let go, it is an ordinary resident again.
#[test]
fn a_resident_called_into_a_vehicle_leaves_its_furniture_and_keeps_its_seat() {
    let forms = Box::leak(Box::new(actor_forms(vec![])));
    let mut refs = fnv_sim::RefTable::default();
    refs.refs.insert(ACTOR, fnv_sim::refs::PlacedRef { cell: Some(CELL), pos: STOOD, ..placed_ref(ACTOR.0, *b"ACHR") });
    let mut game = game(fnv_sim::World::new(forms, Box::leak(Box::new(refs)), Default::default()));
    let mut residents = Residents::build(&empty_world_data(), &[], Clock { hour: Some(20.0), days_passed: Some(1.0), rate: 0.0 }, 100.0, true).unwrap();
    let core = &mut residents.core;
    core.add_resident(ACTOR, OTHER.0, false, 1.0, STOOD, "sitter".into(), false);
    core.ai.add(&game, ACTOR).unwrap();
    (core.list[0].joined, core.list[0].spawned, core.list[0].seat) = (true, true, Seat::Ordered(0x405, true));

    game.seat_riders(&[(ACTOR, SEAT)].into(), &[]);
    core.take_moved(&mut game, false, &NavGraph::default(), None);
    core.ai.carry_riders(&mut game);
    let w = &core.ai.agents[&ACTOR].walker;
    assert_eq!((w.feet, w.heading), (SEAT.pos, SEAT.heading));
    assert!(core.list[0].moved && core.list[0].wants.is_none());
    assert!(core.keeps_seat(ACTOR.0));
    // No aim turns its drawn body either.
    let turn = BodyTurn { aim_at: Some(STOOD), ..Default::default() };
    let drawn = core.list[0].drawn_heading(&core.ai.agents[&ACTOR], SEAT.pos, turn, 0.1);
    assert_eq!(drawn, SEAT.heading);

    game.seat_riders(&Default::default(), &[(ACTOR, SeatPose { pos: STOOD, heading: 0.0, place: None })]);
    core.take_moved(&mut game, false, &NavGraph::default(), None);
    core.ai.carry_riders(&mut game);
    assert_eq!(core.ai.agents[&ACTOR].walker.feet, STOOD);
    assert!(!core.keeps_seat(ACTOR.0));
}
