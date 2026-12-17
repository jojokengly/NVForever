//! [`PhysWorld::slide_character`]: a move made whole by another system (a code mod's
//! `mod-velocity`), with the world's collision and none of the controller's rules.

use super::*;
use crate::{PhysParams, RefPose};
use fnv_collide::{CollisionObject, Iso, Motion, Shape};

fn static_box(half_extents: [f32; 3]) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: 1,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Shape::Box { half_extents }.into(),
        shell: 0.0,
        material: None,
        wind: false,
    }
}

fn pose(id: u32, position: [f32; 3]) -> RefPose {
    RefPose { form_id: id, position, rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], scale: 1.0 }
}

/// A floor whose top is at z = 0.
fn floor_world() -> PhysWorld {
    let mut w = PhysWorld::new(PhysParams::default());
    w.add_ref(&pose(10, [0.0, 0.0, -50.0]), &[static_box([2000.0, 2000.0, 50.0])]);
    w
}

#[test]
fn a_slide_in_the_air_goes_where_asked_with_no_gravity() {
    let mut w = floor_world();
    let mut c = w.add_character(1, CharacterParams::default(), [0.0, 0.0, 200.0]);
    let dt = w.params.dt;
    for _ in 0..10 {
        w.slide_character(&mut c, [3.0, 0.0, 2.0], dt);
        w.step();
    }
    assert!((c.feet[0] - 30.0).abs() < 0.01, "x {}", c.feet[0]);
    assert!((c.feet[2] - 220.0).abs() < 0.01, "rises, no gravity: z {}", c.feet[2]);
    assert!(!c.grounded);
    assert!((c.vertical_speed - 2.0 / dt).abs() < 0.1, "keeps the move's speed: {}", c.vertical_speed);
    assert!((c.velocity[0] - 3.0 / dt).abs() < 0.1);
}

#[test]
fn a_slide_down_stops_on_the_floor_and_stands_on_it() {
    let mut w = floor_world();
    let mut c = w.add_character(1, CharacterParams::default(), [0.0, 0.0, 30.0]);
    let dt = w.params.dt;
    for _ in 0..10 {
        w.slide_character(&mut c, [0.0, 0.0, -10.0], dt);
        w.step();
    }
    assert!(c.feet[2] >= 0.0 && c.feet[2] < 3.0, "on the floor, not through it: z {}", c.feet[2]);
    assert!(c.grounded);
    assert_eq!(c.vertical_speed, 0.0, "a landing ends the fall");
    // Along the floor it stays grounded.
    let step = w.slide_character(&mut c, [5.0, 0.0, 0.0], dt);
    assert!(step.grounded && (c.feet[0] - 5.0).abs() < 0.01, "{step:?}");
}

#[test]
fn a_slide_into_a_wall_stops_at_it() {
    let mut w = floor_world();
    // A wall whose face is at x = 100.
    w.add_ref(&pose(11, [150.0, 0.0, 100.0]), &[static_box([50.0, 500.0, 100.0])]);
    let p = CharacterParams::default();
    let radius = p.radius;
    let mut c = w.add_character(1, p, [0.0, 0.0, 1.0]);
    let dt = w.params.dt;
    for _ in 0..20 {
        w.slide_character(&mut c, [20.0, 0.0, 0.0], dt);
        w.step();
    }
    assert!(c.feet[0] < 100.0 - radius + 0.5, "stopped by the wall: x {}", c.feet[0]);
    assert!(c.feet[0] > 100.0 - radius - 3.0, "up against it: x {}", c.feet[0]);
}

#[test]
fn a_slide_does_not_step_up_or_fall_by_itself() {
    let mut w = floor_world();
    // A ledge 40 high, over the capsule's radius, its face at x = 60: a slide stops at it.
    w.add_ref(&pose(12, [160.0, 0.0, 20.0]), &[static_box([100.0, 500.0, 20.0])]);
    let mut c = w.add_character(1, CharacterParams::default(), [0.0, 0.0, 1.0]);
    let dt = w.params.dt;
    for _ in 0..10 {
        w.slide_character(&mut c, [15.0, 0.0, 0.0], dt);
        w.step();
    }
    assert!(c.feet[0] < 60.0, "no step-up: x {}", c.feet[0]);
    assert!(c.feet[2] < 3.0, "z {}", c.feet[2]);
    // Off the floor's edge it does not fall: the slide has no gravity.
    let mut c = w.add_character(2, CharacterParams::default(), [1990.0, -1000.0, 1.0]);
    for _ in 0..10 {
        w.slide_character(&mut c, [10.0, 0.0, 0.0], dt);
        w.step();
    }
    assert!((c.feet[2] - 1.0).abs() < 0.01, "z {}", c.feet[2]);
    assert!(!c.grounded, "over nothing");
}

#[test]
fn a_slide_up_and_across_climbs_onto_a_ledge_it_rises_over() {
    let mut w = floor_world();
    // A ledge 30 high, its face at x = 40.
    w.add_ref(&pose(13, [140.0, 0.0, 15.0]), &[static_box([100.0, 500.0, 15.0])]);
    let mut c = w.add_character(1, CharacterParams::default(), [0.0, 0.0, 1.0]);
    let dt = w.params.dt;
    // One frame's step up and over, as a controller that climbed it asks for it.
    w.slide_character(&mut c, [50.0, 0.0, 30.0], dt);
    assert!((c.feet[0] - 50.0).abs() < 0.01, "across: x {}", c.feet[0]);
    assert!((c.feet[2] - 31.0).abs() < 0.01, "on the ledge: z {}", c.feet[2]);
    assert!(c.grounded);
    // And down off it: across, then the drop.
    w.slide_character(&mut c, [-60.0, 0.0, -30.0], dt);
    assert!((c.feet[0] + 10.0).abs() < 0.01, "back across: x {}", c.feet[0]);
    assert!(c.feet[2] < 3.0, "down on the floor: z {}", c.feet[2]);
}
