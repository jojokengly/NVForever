//! Low shapes with sloped sides (issue #9495, physics.md §6.9.7) on hand-built collision
//! (no game data): a raised tile's rim, a rubble heap, a stair's leaning riser. Their faces
//! are steeper than the slope limit (47° for the player) and flatter than the cone bottom's
//! own face (57.7°).

use fnv_collide::{CollisionObject, Iso, Motion, Shape};
use fnv_phys::*;

const ID: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

fn object(shape: Shape) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: 1,
        mass: 10.0,
        friction: 0.5,
        restitution: 0.0,
        shape: shape.into(),
        shell: 0.0,
        material: None,
        wind: false,
    }
}

fn at(form_id: u32, position: [f32; 3]) -> RefPose {
    RefPose { form_id, position, rotation: ID, scale: 1.0 }
}

/// A level static floor with its top at z = 0, physics at `hz`.
fn floor(hz: f32) -> PhysWorld {
    let mut w = PhysWorld::new(PhysParams { dt: 1.0 / hz, ..Default::default() });
    w.add_ref(&at(1, [0.0, 0.0, -10.0]), &[object(Shape::Box { half_extents: [2000.0, 2000.0, 10.0] })]);
    w
}

/// One triangle mesh: the profile (x, z) drawn out along y, `half` each way.
fn extrude(w: &mut PhysWorld, id: u32, profile: &[[f32; 2]], half: f32) {
    let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
    for s in profile.windows(2) {
        let i = vertices.len() as u32;
        vertices.extend([[s[0][0], half, s[0][1]], [s[0][0], -half, s[0][1]], [s[1][0], -half, s[1][1]], [s[1][0], half, s[1][1]]]);
        triangles.extend([[i, i + 1, i + 2], [i, i + 2, i + 3]]);
    }
    let n = triangles.len();
    w.add_ref(&at(id, [0.0; 3]), &[object(Shape::TriMesh { vertices, triangles, materials: vec![0; n] })]);
}

/// A bump from x = 100: up at `deg` to `height`, `top` wide, down at the same angle.
/// Returns where it ends.
fn bump(w: &mut PhysWorld, height: f32, deg: f32, top: f32) -> f32 {
    let side = height / deg.to_radians().tan();
    let end = 100.0 + 2.0 * side + top;
    extrude(w, 10, &[[100.0, 0.0], [100.0 + side, height], [100.0 + side + top, height], [end, 0.0]], 1500.0);
    end
}

/// Walks a new character from `start` at `velocity` for `secs`.
fn walk(w: &mut PhysWorld, p: CharacterParams, start: [f32; 2], velocity: [f32; 2], secs: f32, hz: f32) -> Character {
    let mut c = w.add_character(1, p, [start[0], start[1], 1.0]);
    for step in 0..30 + (secs * hz) as usize {
        let velocity = if step < 30 { [0.0, 0.0] } else { velocity };
        w.move_character(&mut c, CharacterInput { velocity, ..Default::default() });
        w.step();
    }
    c
}

fn heading(speed: f32, deg: f32) -> [f32; 2] {
    let (s, c) = deg.to_radians().sin_cos();
    [speed * c, speed * s]
}

/// Speeds and physics rates: a walk at 144 steps a second, then a slow pace, a walk, a run
/// and a sprint at 60.
const GAITS: [(f32, f32); 5] = [(86.8, 144.0), (60.0, 60.0), (86.8, 60.0), (344.0, 60.0), (520.0, 60.0)];

#[test]
fn a_low_bump_with_steep_sides_is_walked_over() {
    let player = CharacterParams::default();
    let actor = CharacterParams { max_slope_deg: fnv_phys::character::ACTOR_MAX_SLOPE_DEG, ..player };
    for (who, p) in [("player", player), ("actor", actor)] {
        bumps_are_walked_over(who, p);
    }
}

fn bumps_are_walked_over(who: &str, p: CharacterParams) {
    for height in [4.0f32, 8.0, 12.0, 16.0, 20.0, 23.0] {
        for deg in [48.0f32, 50.0, 52.0, 55.0, 60.0, 75.0] {
            for top in [0.1f32, 3.0, 10.0, 30.0] {
                for (speed, hz) in GAITS {
                    for turn in [0.0f32, 30.0] {
                        let mut w = floor(hz);
                        let end = bump(&mut w, height, deg, top);
                        let v = heading(speed, turn);
                        let c = walk(&mut w, p, [0.0, 0.0], v, (end + 80.0) / v[0] + 0.5, hz);
                        assert!(c.feet[0] > end + 22.0, "{who}: height {height}, {deg}° sides, top {top}, speed {speed} at {hz} Hz, heading {turn}: stopped at {:?}, the bump ends at {end}", c.feet);
                    }
                }
            }
        }
    }
}

#[test]
fn stairs_with_leaning_risers_are_walked_up() {
    let p = CharacterParams::default();
    for rise in [8.0f32, 12.0, 16.0, 20.0, 24.0] {
        for deg in [48.0f32, 52.0, 56.0] {
            for tread in [10.0f32, 14.0, 20.0, 26.0] {
                for speed in [86.8f32, 344.0, 520.0] {
                    let (mut x, mut z) = (100.0, 0.0);
                    let mut profile = vec![[x, z]];
                    for i in 0..6 {
                        x += rise / deg.to_radians().tan();
                        z += rise;
                        profile.push([x, z]);
                        x += if i == 5 { 800.0 } else { tread };
                        profile.push([x, z]);
                    }
                    let landing = x - 800.0;
                    let mut w = floor(60.0);
                    extrude(&mut w, 10, &profile, 1500.0);
                    let c = walk(&mut w, p, [0.0, 0.0], [speed, 0.0], (landing + z + 120.0) / speed + 0.5, 60.0);
                    assert!(c.feet[0] > landing && c.feet[2] > z - 1.0, "rise {rise}, {deg}°, tread {tread}, speed {speed}: {:?}, the landing is {z} high from x {landing}", c.feet);
                }
            }
        }
    }
}

#[test]
fn a_low_bump_against_a_wall_is_walked_over_along_the_wall() {
    // The foot of a pillar: the bump runs into a wall along the way.
    let p = CharacterParams::default();
    for deg in [48.0f32, 52.0, 55.0] {
        for top in [3.0f32, 10.0, 40.0] {
            for turn in [0.0f32, 15.0, 30.0] {
                for speed in [86.8f32, 344.0] {
                    let mut w = floor(60.0);
                    let end = bump(&mut w, 10.0, deg, top);
                    w.add_ref(&at(11, [0.0, 60.0, 100.0]), &[object(Shape::Box { half_extents: [1500.0, 10.0, 100.0] })]);
                    let v = heading(speed, turn);
                    let c = walk(&mut w, p, [0.0, 20.0], v, 2.0 * (end + 80.0) / v[0] + 0.5, 60.0);
                    assert!(c.feet[0] > end + 22.0, "{deg}° sides, top {top}, heading {turn}, speed {speed}: stopped at {:?}, the bump ends at {end}", c.feet);
                }
            }
        }
    }
}

#[test]
fn an_inner_edge_of_a_level_floor_beside_a_wall_holds_nobody() {
    // Two level floors of one mesh, each quad two triangles, along a wall; the character
    // presses into the wall as it walks. Real corners still hold it
    // (`character_wedged_in_a_corner_stays_put`).
    let p = CharacterParams::default();
    for quad in [37.0f32, 64.0] {
        // Not the sprint: at 520 a step can still sink the feet into a floor without
        // thickness, another fault (physics.md §6.9.7, open).
        for (speed, hz) in GAITS.into_iter().filter(|g| g.0 < 500.0) {
            for turn in [15.0f32, 30.0, 45.0] {
                for start in [0.0f32, 3.0, 7.0] {
                    let mut w = floor(hz);
                    let profile: Vec<[f32; 2]> = (0..30).map(|i| [-60.0 + i as f32 * quad, 6.0]).collect();
                    extrude(&mut w, 10, &profile, 300.0);
                    w.add_ref(&at(11, [0.0, 60.0, 100.0]), &[object(Shape::Box { half_extents: [1500.0, 10.0, 100.0] })]);
                    let v = heading(speed, turn);
                    let mut c = w.add_character(1, p, [start, 20.0, 7.0]);
                    let secs = 300.0 / v[0];
                    for _ in 0..(secs * hz) as usize {
                        w.move_character(&mut c, CharacterInput { velocity: v, ..Default::default() });
                        w.step();
                    }
                    assert!(c.feet[0] > start + 270.0, "quads {quad}, speed {speed} at {hz} Hz, heading {turn}, from {start}: held at {:?}", c.feet);
                }
            }
        }
    }
}

#[test]
fn a_steep_face_higher_than_a_step_stays_too_steep() {
    let p = CharacterParams::default();
    for deg in [49.5f32, 52.0, 55.0] {
        for speed in [60.0f32, 86.8, 344.0] {
            for turn in [0.0f32, 30.0] {
                for (height, top) in [(26.0f32, 0.1f32), (26.0, 10.0), (30.0, 0.1), (30.0, 10.0), (40.0, 10.0), (200.0, 10.0)] {
                    // The step-ups of before #9495 already get onto a flat top of 26 or 30
                    // at a run or across the face; those are not this rule's.
                    if top > 1.0 && height <= 30.0 && (speed > 100.0 || turn > 0.0) {
                        continue;
                    }
                    let mut w = floor(60.0);
                    bump(&mut w, height, deg, top);
                    let v = heading(speed, turn);
                    let c = walk(&mut w, p, [0.0, 0.0], v, 500.0 / v[0], 60.0);
                    let crest = 100.0 + height / deg.to_radians().tan();
                    assert!(c.feet[0] < crest, "{deg}° face {height} high, top {top}, speed {speed}, heading {turn}: climbed, {:?}", c.feet);
                }
            }
        }
    }
}

/// One triangle mesh of quads.
fn quads(w: &mut PhysWorld, id: u32, quads: &[[[f32; 3]; 4]]) {
    let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
    for q in quads {
        let i = vertices.len() as u32;
        vertices.extend(q);
        triangles.extend([[i, i + 1, i + 2], [i, i + 2, i + 3]]);
    }
    let n = triangles.len();
    w.add_ref(&at(id, [0.0; 3]), &[object(Shape::TriMesh { vertices, triangles, materials: vec![0; n] })]);
}

/// Walks as [`walk`] and also returns the longest time in a row without headway, seconds.
fn walk_timed(w: &mut PhysWorld, p: CharacterParams, start: [f32; 2], velocity: [f32; 2], secs: f32, hz: f32) -> (Character, f32) {
    let mut c = w.add_character(1, p, [start[0], start[1], 1.0]);
    let speed = velocity[0].hypot(velocity[1]);
    let (mut best, mut since, mut longest) = (f32::MIN, 0.0f32, 0.0f32);
    for step in 0..30 + (secs * hz) as usize {
        w.move_character(&mut c, CharacterInput { velocity: if step < 30 { [0.0, 0.0] } else { velocity }, ..Default::default() });
        w.step();
        if step < 30 {
            continue;
        }
        let along = (c.feet[0] * velocity[0] + c.feet[1] * velocity[1]) / speed;
        if along > best + 0.3 {
            (best, since) = (along, 0.0);
        } else {
            since += 1.0 / hz;
            longest = longest.max(since);
        }
    }
    (c, longest)
}

fn walkers() -> [(&'static str, CharacterParams); 2] {
    let player = CharacterParams::default();
    [("player", player), ("actor", CharacterParams { max_slope_deg: fnv_phys::character::ACTOR_MAX_SLOPE_DEG, ..player })]
}

/// The longest a walk may stand still at a low shape: above the pauses of a step up.
const NO_HOLD: f32 = 0.25;

/// A flight from x = 100: a low lip, then risers of `rise` (the first of `first`), treads
/// `depth` deep that climb `tilt` themselves. Returns where the landing starts and its height.
fn flight(w: &mut PhysWorld, first: f32, rise: f32, depth: f32, tilt: f32) -> (f32, f32) {
    let (mut x, mut z) = (107.0, 5.0);
    let mut profile = vec![[100.0, 0.0], [100.0, 4.0], [x, z]];
    for i in 0..7 {
        z += if i == 0 { first } else { rise };
        profile.push([x, z]);
        if i < 6 {
            x += depth;
            z += tilt;
            profile.push([x, z]);
        }
    }
    profile.push([x + 900.0, z]);
    extrude(w, 10, &profile, 200.0);
    (x, z)
}

#[test]
fn a_flight_of_tall_risers_and_tilted_treads_is_climbed_without_a_hold() {
    // Risers above `step_height` (24) all the way up, treads about the radius deep.
    for (who, p) in walkers() {
        for (first, rise, depth, tilt) in [(23.0f32, 28.0f32, 23.0f32, 3.0f32), (25.0, 29.0, 24.0, 3.2), (25.0, 30.0, 26.0, 2.0), (26.0, 27.0, 24.0, 0.0)] {
            for (speed, hz) in GAITS {
                for start in [0.0f32, 1.7, 3.1] {
                    let mut w = floor(hz);
                    let (landing, top) = flight(&mut w, first, rise, depth, tilt);
                    let (c, held) = walk_timed(&mut w, p, [start, 0.0], [speed, 0.0], (landing + 150.0) / speed + 1.0, hz);
                    let case = format!("{who}: risers {first} and {rise}, treads {depth} tilted {tilt}, speed {speed} at {hz} Hz from {start}");
                    assert!(c.feet[0] > landing + 22.0 && c.feet[2] > top - 1.0, "{case}: {:?}, the landing is {top} high from {landing}", c.feet);
                    assert!(held <= NO_HOLD, "{case}: held for {held} s");
                }
            }
        }
    }
}

#[test]
fn a_flight_of_risers_above_the_stair_limit_is_not_climbed() {
    let p = CharacterParams::default();
    for rise in [37.0f32, 44.0] {
        // At a run the cone's perch on an edge climbs higher, as it did before this rule
        // (physics.md §6.9.6).
        for (speed, hz) in GAITS.into_iter().filter(|g| g.0 < 100.0) {
            let mut w = floor(hz);
            let (landing, _) = flight(&mut w, 25.0, rise, 24.0, 3.0);
            let (c, _) = walk_timed(&mut w, p, [0.0, 0.0], [speed, 0.0], (landing + 150.0) / speed + 1.0, hz);
            assert!(c.feet[0] < 131.0, "risers {rise}, speed {speed} at {hz} Hz: {:?}", c.feet);
        }
    }
}

/// A pillar whose face turns the way north to the west, and west of it a ledge `height`
/// high that leaves `narrow` less than the character's room between them.
fn pillar_and_ledge(w: &mut PhysWorld, height: f32, narrow: f32) {
    let (t, u) = ([-0.35f32, 0.937], [-0.12f32, 0.993]);
    let pillar = |s: f32, z: f32| [16.0 + s * t[0], 20.0 + s * t[1], z];
    let (a, b) = (-90.0, 45.0);
    let end = pillar(b, 0.0);
    quads(
        w,
        10,
        &[
            [pillar(a, 0.0), pillar(b, 0.0), pillar(b, 220.0), pillar(a, 220.0)],
            [end, [end[0] + 200.0, end[1], 0.0], [end[0] + 200.0, end[1], 220.0], [end[0], end[1], 220.0]],
        ],
    );
    let ledge = |s: f32, back: f32, z: f32| [-20.0 + narrow + s * u[0] - back * u[1], -30.0 + s * u[1] + back * u[0], z];
    quads(
        w,
        11,
        &[
            [ledge(-70.0, 0.0, 0.0), ledge(320.0, 0.0, 0.0), ledge(320.0, 0.0, height), ledge(-70.0, 0.0, height)],
            [ledge(-70.0, 0.0, height), ledge(320.0, 0.0, height), ledge(320.0, 160.0, height), ledge(-70.0, 160.0, height)],
        ],
    );
}

#[test]
fn between_a_pillar_and_a_low_ledge_the_character_steps_up_onto_the_ledge() {
    for (who, p) in walkers() {
        for height in [7.0f32, 14.0, 20.0, 23.0] {
            for narrow in [0.0f32, 2.0, 4.0, 6.0] {
                for (speed, hz) in GAITS {
                    let mut w = floor(hz);
                    pillar_and_ledge(&mut w, height, narrow);
                    let (c, held) = walk_timed(&mut w, p, [0.0, -110.0], [0.0, speed], 260.0 / speed + 0.5, hz);
                    let case = format!("{who}: ledge {height}, narrower by {narrow}, speed {speed} at {hz} Hz");
                    assert!(c.feet[1] > 90.0, "{case}: stopped at {:?}", c.feet);
                    assert!(held <= NO_HOLD, "{case}: held for {held} s");
                }
            }
        }
    }
}

#[test]
fn between_a_pillar_and_a_ledge_higher_than_a_step_the_character_stays() {
    for (who, p) in walkers() {
        for height in [34.0f32, 60.0, 200.0] {
            for (speed, hz) in GAITS {
                let mut w = floor(hz);
                pillar_and_ledge(&mut w, height, 4.0);
                let (c, _) = walk_timed(&mut w, p, [0.0, -110.0], [0.0, speed], 260.0 / speed + 0.5, hz);
                assert!(c.feet[1] < 45.0 && c.feet[2] < 3.0, "{who}: ledge {height}, speed {speed} at {hz} Hz: {:?}", c.feet);
            }
        }
    }
}

/// A mound from x = 90: a slope of about 23°, then one of about 9° that also falls to one
/// side; over it hangs a point, `side` off the way, `room` above the mound below it, whose
/// four faces lean 41° from level.
fn mound_under_a_point(w: &mut PhysWorld, room: f32, side: f32) {
    let (n1, n2) = ([-0.38f32, 0.04, 0.924], [-0.08f32, -0.13, 0.988]);
    let at_crease = [126.0f32, 0.0, 12.5];
    let height = |n: [f32; 3], x: f32, y: f32| at_crease[2] - (n[0] * (x - at_crease[0]) + n[1] * (y - at_crease[1])) / n[2];
    let line = [n1[1] * n2[2] - n1[2] * n2[1], n1[2] * n2[0] - n1[0] * n2[2]];
    let long = line[0].hypot(line[1]);
    let v = |n: [f32; 3], s: f32, x: f32| {
        let p = [at_crease[0] + line[0] / long * s + x, line[1] / long * s];
        [p[0], p[1], height(n, p[0], p[1])]
    };
    quads(w, 10, &[[v(n1, -90.0, -40.0), v(n1, 90.0, -40.0), v(n1, 90.0, 0.0), v(n1, -90.0, 0.0)], [v(n2, -90.0, 0.0), v(n2, 90.0, 0.0), v(n2, 90.0, 120.0), v(n2, -90.0, 120.0)]]);
    let tip = [139.0, side, height(n2, 139.0, side) + room];
    let faces = [[-0.57f32, -0.33], [0.36, -0.55], [0.57, 0.33], [-0.36, 0.55]];
    let up = 60.0;
    let mut vertices = vec![tip];
    for i in 0..4 {
        // Where two faces meet, `up` above the point.
        let (a, b) = (faces[i], faces[(i + 1) % 4]);
        let (det, r) = (a[0] * b[1] - a[1] * b[0], 0.75 * up);
        vertices.push([tip[0] + r * (b[1] - a[1]) / det, tip[1] + r * (a[0] - b[0]) / det, tip[2] + up]);
    }
    w.add_ref(&at(11, [0.0; 3]), &[object(Shape::TriMesh { vertices, triangles: vec![[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 1]], materials: vec![0; 4] })]);
}

#[test]
fn a_point_hanging_at_head_height_over_a_mound_is_passed_beside_it() {
    // Less room below the point than the character is tall: it goes round it.
    for (who, p) in walkers() {
        for room in [120.0f32, 123.0, 126.0, 128.0, 129.5, 132.0] {
            for side in [-19.0f32, -12.0, -6.0, 6.0, 12.0, 19.0] {
                for (speed, hz) in GAITS {
                    let mut w = floor(hz);
                    mound_under_a_point(&mut w, room, side);
                    let (c, held) = walk_timed(&mut w, p, [30.0, 0.0], [speed, 0.0], 230.0 / speed + 0.5, hz);
                    let case = format!("{who}: room {room}, {side} beside, speed {speed} at {hz} Hz");
                    assert!(c.feet[0] > 200.0, "{case}: stopped at {:?}", c.feet);
                    assert!(held <= NO_HOLD, "{case}: held for {held} s");
                }
            }
        }
    }
}

#[test]
fn a_level_ceiling_too_low_over_a_mound_still_stops_the_character() {
    let p = CharacterParams::default();
    for room in [112.0f32, 119.0] {
        for (speed, hz) in GAITS {
            let mut w = floor(hz);
            extrude(&mut w, 10, &[[90.0, 0.0], [126.0, 13.0], [260.0, 15.0]], 300.0);
            w.add_ref(&at(11, [300.0, 0.0, 15.0 + room + 20.0]), &[object(Shape::Box { half_extents: [160.0, 300.0, 20.0] })]);
            let (c, _) = walk_timed(&mut w, p, [30.0, 0.0], [speed, 0.0], 230.0 / speed + 0.5, hz);
            assert!(c.feet[0] < 160.0, "room {room}, speed {speed} at {hz} Hz: {:?}", c.feet);
        }
    }
}
