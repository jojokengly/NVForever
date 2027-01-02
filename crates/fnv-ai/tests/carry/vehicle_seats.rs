//! An NPC in a vehicle's seat (`fnv_game::vehicle_riders`, `fnv_ai::rider`, #11266): made-up
//! seats in the fixture's rooms.
use super::*;
use fnv_game::vehicle_riders::SeatPose;

const ACTOR: FormId = FormId(R_TRAVEL);

impl Sim<'_> {
    /// A frame as the engine has it: the vehicles' seats, the moves taken, the AI.
    fn ride(&mut self, seat: Option<SeatPose>, exit: Option<SeatPose>) {
        let seats = seat.map(|at| (ACTOR, at)).into_iter().collect();
        let exits: Vec<_> = exit.map(|at| (ACTOR, at)).into_iter().collect();
        self.game.seat_riders(&seats, &exits);
        self.ai.moved_by_scripts(&mut self.game);
        self.run(0.5);
    }

    fn is_at(&self, cell: u32, at: SeatPose) {
        let w = &self.ai.agents[&ACTOR].walker;
        assert_eq!((w.space, w.feet, w.heading), (Space::Interior(cell), at.pos, at.heading), "its walker");
        let r = self.game.world.peek(ACTOR).unwrap();
        assert_eq!((r.cell, r.pos, r.rot[2]), (Some(FormId(cell)), at.pos, at.heading), "the reference");
    }
}

fn player_in(s: &mut Sim, cell: u32) {
    s.game.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), [60.0, 60.0, 0.0], 0.0).unwrap();
}

/// Called in from its walk it is at the seat, moves and turns with the vehicle whatever
/// its package says, and walks on from where it gets out.
#[test]
fn a_rider_goes_with_the_seat_and_walks_on_from_the_exit() {
    let f = fixture();
    let mut s = sim(&f, &[R_TRAVEL]);
    player_in(&mut s, CELL_A);
    s.run(1.0);
    assert_eq!(s.ai.agents[&ACTOR].activity, Activity::Travelling, "on its way before");
    for i in 0..20 {
        let at = SeatPose { pos: [100.0 + 7.0 * i as f32, 120.0, 40.0], heading: 0.1 * i as f32, place: None };
        s.ride(Some(at), None);
        s.is_at(CELL_A, at);
        let a = &s.ai.agents[&ACTOR];
        assert!(a.rides() && a.activity != Activity::Travelling && !s.ai.stands(&s.game, ACTOR));
    }
    let out = SeatPose { pos: START, heading: 0.5, place: None };
    s.game.seat_riders(&Default::default(), &[(ACTOR, out)]);
    s.ai.moved_by_scripts(&mut s.game);
    s.is_at(CELL_A, out);
    s.run(2.0);
    let a = &s.ai.agents[&ACTOR];
    assert!(!a.rides() && !a.rooted && !a.fixed);
    assert_eq!(a.activity, Activity::Travelling, "its package goes on");
    assert_ne!(a.walker.feet, START);
}

/// A fight does not turn a rider, nor does a script's MoveTo take it out of its seat.
#[test]
fn nothing_else_turns_or_moves_a_rider() {
    let f = fixture();
    let mut s = sim(&f, &[R_TRAVEL, R_TO_CHAIR]);
    player_in(&mut s, CELL_A);
    let at = SeatPose { pos: [100.0, 120.0, 40.0], heading: 2.5, place: None };
    s.ride(Some(at), None);
    s.game.start_combat(ACTOR, FormId(R_TO_CHAIR));
    for _ in 0..6 {
        s.ride(Some(at), None);
    }
    s.is_at(CELL_A, at);
    s.game.run_source("ScriptDoor.Activate TravellerRef", Default::default()).unwrap();
    assert_eq!(s.game.cell_of(ACTOR), Some(FormId(CELL_B)));
    s.ride(Some(at), None);
    s.is_at(CELL_A, at);
}

/// It gets in where the player is, from any other room, and stays with the vehicle when
/// the player goes through a door.
#[test]
fn a_rider_is_in_the_vehicles_room() {
    let f = fixture();
    let mut s = sim(&f, &[R_TRAVEL]);
    player_in(&mut s, CELL_B);
    let at = SeatPose { pos: SCRIPT_DEST, heading: 1.5, place: None };
    s.ride(Some(at), None);
    s.is_at(CELL_B, at);
    player_in(&mut s, CELL_A);
    s.ride(Some(at), None);
    s.is_at(CELL_B, at);
}

/// Dead it is no rider: its body is left alone, and it is not put at the exit. Nor is the
/// player, whose seat is the engine's.
#[test]
fn the_dead_and_the_player_are_not_held() {
    let f = fixture();
    let mut s = sim(&f, &[R_TRAVEL]);
    player_in(&mut s, CELL_A);
    let at = SeatPose { pos: [100.0, 120.0, 40.0], heading: 2.5, place: None };
    s.ride(Some(at), None);
    s.game.kill(ACTOR, None);
    let on = SeatPose { pos: [300.0, 120.0, 40.0], heading: 0.0, place: None };
    s.ride(Some(on), None);
    assert!(s.game.vehicle_rider(ACTOR).is_none());
    s.ride(None, Some(on));
    assert_eq!(s.game.world.peek(ACTOR).unwrap().pos, at.pos);
    s.game.seat_riders(&[(FormId::PLAYER_REF, on)].into(), &[]);
    assert!(s.game.vehicle_riders().is_empty());
    assert_eq!(s.game.world.peek(FormId::PLAYER_REF).unwrap().pos, [60.0, 60.0, 0.0]);
}
