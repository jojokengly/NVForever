//! [`Queries::sweep_box`] and [`Queries::overlap_box`]: axis-aligned box queries with an
//! extent trace's rules (Code Mods 0.4 `box-queries`).

use crate::*;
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

/// A floor whose top is at z = 0, and a wall whose face is at x = 100.
fn world() -> PhysWorld {
    let mut w = PhysWorld::new(PhysParams::default());
    w.add_ref(&pose(10, [0.0, 0.0, -50.0]), &[static_box([2000.0, 2000.0, 50.0])]);
    w.add_ref(&pose(11, [150.0, 0.0, 100.0]), &[static_box([50.0, 500.0, 100.0])]);
    w.step();
    w
}

const HALF: [f32; 3] = [20.0, 20.0, 60.0];

#[test]
fn a_box_sweep_stops_at_the_wall_it_runs_into() {
    let mut w = world();
    let q = w.queries();
    let hit = q.sweep_box([0.0, 0.0, 61.0], HALF, [200.0, 0.0, 0.0], &Filter::default()).expect("the wall");
    assert!((hit.distance - 80.0).abs() < 0.1, "the box's face meets the wall's: {}", hit.distance);
    assert!(hit.normal[0] < -0.99, "facing back: {:?}", hit.normal);
    assert!(matches!(hit.owner, world::Owner::Ref { form_id: 11, .. }), "{:?}", hit.owner);
}

#[test]
fn a_box_resting_on_the_floor_moves_along_it_and_lands_on_it() {
    let mut w = world();
    let q = w.queries();
    // Standing on the floor (its bottom on z = 0): along it, nothing in the way short of the wall.
    let along = q.sweep_box([0.0, 0.0, 60.0], HALF, [-300.0, 0.0, 0.0], &Filter::default());
    assert!(along.is_none(), "touching the floor does not stop a move along it: {along:?}");
    // Up, away from it: nothing.
    assert!(q.sweep_box([0.0, 0.0, 60.0], HALF, [0.0, 0.0, 50.0], &Filter::default()).is_none());
    // Down from above: lands on it.
    let land = q.sweep_box([0.0, 0.0, 100.0], HALF, [0.0, 0.0, -100.0], &Filter::default()).expect("the floor");
    assert!((land.distance - 40.0).abs() < 0.1, "{}", land.distance);
    assert!(land.normal[2] > 0.99);
}

#[test]
fn a_box_overlaps_what_reaches_inside_it_not_what_only_touches_it() {
    let mut w = world();
    let q = w.queries();
    let f = Filter::default();
    assert!(!q.overlap_box([0.0, 0.0, 60.0], HALF, &f), "resting on the floor: touching only");
    assert!(q.overlap_box([0.0, 0.0, 55.0], HALF, &f), "5 into the floor");
    assert!(q.overlap_box([90.0, 0.0, 61.0], HALF, &f), "into the wall");
    assert!(!q.overlap_box([0.0, 0.0, 200.0], HALF, &f), "in the air");
    assert!(!q.overlap_box([0.0, 0.0, 55.0], [0.0, 20.0, 60.0], &f), "a flat box is refused");
    assert!(q.sweep_box([0.0, 0.0, 61.0], HALF, [f32::NAN, 0.0, 0.0], &f).is_none());
}
