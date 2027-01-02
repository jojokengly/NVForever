//! Tall steps met at a slant or with a wall beside them (issue #9495, physics.md §6.9.8), at
//! step rates from 30 to 240, on hand-built collision (no game data).

use fnv_collide::{CollisionObject, Iso, Motion, Shape};
use fnv_phys::*;

const ID: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
const RATES: [f32; 6] = [30.0, 60.0, 75.0, 100.0, 144.0, 240.0];
const SPEEDS: [f32; 4] = [75.0, 310.0, 430.0, 520.0];
/// The longest a walk may go without headway, seconds.
const NO_HOLD: f32 = 0.25;
/// The same for a walk that slides along a plate's edge almost square to its heading: it
/// gains only about 1 a second of headway there.
const SLOW_SLIDE: f32 = 0.45;

/// A static mesh of quads.
fn quads(w: &mut PhysWorld, form_id: u32, quads: &[[[f32; 3]; 4]]) {
    let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
    for q in quads {
        let i = vertices.len() as u32;
        vertices.extend(q);
        triangles.extend([[i, i + 1, i + 2], [i, i + 2, i + 3]]);
    }
    let materials = vec![0; triangles.len()];
    let o = CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: 1,
        mass: 10.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Shape::TriMesh { vertices, triangles, materials }.into(),
        shell: 0.0,
        material: None,
        wind: false,
    };
    w.add_ref(&RefPose { form_id, position: [0.0; 3], rotation: ID, scale: 1.0 }, &[o]);
}

fn floor(hz: f32) -> PhysWorld {
    let mut w = PhysWorld::new(PhysParams { dt: 1.0 / hz, ..Default::default() });
    assert!(w.add_static_box(1, [0.0, 0.0, -10.0], [2000.0, 2000.0, 10.0]));
    w
}

fn walkers() -> [(&'static str, CharacterParams); 2] {
    let player = CharacterParams::default();
    [("player", player), ("actor", CharacterParams { max_slope_deg: fnv_phys::character::ACTOR_MAX_SLOPE_DEG, ..player })]
}

/// Walks from `start` until `done` or for `secs`; the character, and the longest it went
/// without `headway` (of the feet) growing by 0.3.
#[allow(clippy::too_many_arguments)]
fn walk(w: &mut PhysWorld, p: CharacterParams, start: [f32; 3], velocity: [f32; 2], hz: f32, secs: f32, headway: impl Fn([f32; 3]) -> f32, done: f32) -> (Character, f32) {
    let mut c = w.add_character(1, p, start);
    let (mut best, mut since, mut longest) = (f32::MIN, 0.0f32, 0.0f32);
    for step in 0..30 + (secs * hz) as usize {
        w.move_character(&mut c, CharacterInput { velocity: if step < 30 { [0.0; 2] } else { velocity }, ..Default::default() });
        w.step();
        if step < 30 {
            continue;
        }
        let now = headway(c.feet);
        if now > done {
            break;
        }
        if now > best + 0.3 {
            (best, since) = (now, 0.0);
        } else {
            since += 1.0 / hz;
            longest = longest.max(since);
        }
    }
    (c, longest)
}

/// A flight along x from 100: a first riser of 25, then five of `rise` and one of `last`, treads
/// `depth` deep that climb `tilt` and whose risers lean by `lean`; a wall beside it at y = -65. Returns
/// where the landing starts.
fn flight_beside_a_wall(w: &mut PhysWorld, rise: f32, last: f32, depth: f32, tilt: f32, lean: f32) -> f32 {
    let (mut x, mut z) = (100.0, 0.0);
    let mut profile = vec![[x, z]];
    for i in 0..7 {
        z += match i {
            0 => 25.0,
            6 => last,
            _ => rise,
        };
        profile.push([x + lean, z]);
        if i < 6 {
            x += depth;
            z += tilt;
            profile.push([x, z]);
        }
    }
    profile.push([x + 900.0, z]);
    let steps: Vec<_> = profile.windows(2).map(|s| [[s[0][0], 700.0, s[0][1]], [s[0][0], -700.0, s[0][1]], [s[1][0], -700.0, s[1][1]], [s[1][0], 700.0, s[1][1]]]).collect();
    quads(w, 10, &steps);
    assert!(w.add_static_box(20, [300.0, -75.0, 200.0], [600.0, 10.0, 400.0]));
    x
}

#[test]
fn a_flight_is_climbed_at_a_slant_and_along_a_wall_at_every_rate() {
    for (who, p) in walkers() {
        for (rise, depth, tilt, lean) in [(29.5f32, 21.0f32, 2.6f32, 0.0f32), (30.0, 20.0, 2.4, 0.0), (27.0, 22.6, 3.1, 0.9)] {
            for turn in [0.0f32, 8.0, 15.0, 30.0] {
                for speed in SPEEDS {
                    for hz in RATES {
                        let mut w = floor(hz);
                        let landing = flight_beside_a_wall(&mut w, rise, rise, depth, tilt, lean);
                        let (s, c) = turn.to_radians().sin_cos();
                        let v = [speed * c, -speed * s];
                        let (c, held) = walk(&mut w, p, [0.0, 0.0, 1.0], v, hz, (landing + 60.0) / v[0] + 1.0, |f| f[0], landing + 30.0);
                        let case = format!("{who}: risers {rise}, treads {depth} tilted {tilt}, leaning {lean}, slant {turn}, speed {speed} at {hz} Hz");
                        assert!(c.feet[0] > landing + 20.0, "{case}: stopped at {:?}, the landing is at {landing}", c.feet);
                        assert!(held <= NO_HOLD, "{case}: held for {held} s");
                    }
                }
            }
        }
    }
}

#[test]
fn a_taller_last_riser_is_climbed_by_steps_of_every_length() {
    // Steps from 0.3 to 5 long. The treads climb themselves, so from their edge the last
    // riser is up to 3.4 higher than from the end next to it.
    let paces = [(30.0f32, 60.0f32), (40.0, 60.0), (48.0, 60.0), (60.0, 100.0), (77.0, 60.0), (77.0, 120.0), (77.0, 240.0), (154.0, 240.0), (308.0, 60.0)];
    for (who, p) in walkers() {
        for (depth, tilt) in [(21.0f32, 2.6f32), (21.0, 3.4), (22.5, 2.2)] {
            for last in [30.0f32, 32.0, 33.0, 34.0, 37.5] {
                for start in [0.0f32, 1.3] {
                    for (speed, hz) in paces {
                        let mut w = floor(hz);
                        let landing = flight_beside_a_wall(&mut w, 29.5, last, depth, tilt, 0.0);
                        let (c, held) = walk(&mut w, p, [start, 0.0, 1.0], [speed, 0.0], hz, (landing + 60.0) / speed + 1.0, |f| f[0], landing + 30.0);
                        let case = format!("{who}: last riser {last}, treads {depth} tilted {tilt}, from {start}, speed {speed} at {hz} Hz");
                        if last > 36.0 {
                            assert!(speed > 100.0 || c.feet[0] < landing, "{case}: climbed, {:?}", c.feet);
                            continue;
                        }
                        assert!(c.feet[0] > landing + 20.0, "{case}: stopped at {:?}, the landing is at {landing}", c.feet);
                        assert!(held <= NO_HOLD, "{case}: held for {held} s");
                    }
                }
            }
        }
    }
}

/// The Rivet City lab stairs as measured on pull request #10410, x from the foot: seven
/// treads that climb about 2.7 each behind risers of 24 to 29.4, the last one `last` deep.
/// Then a slot `slot` wide down to the floor, and a top `beyond` deep at the last tread's
/// level. Returns where that top starts.
fn lab_stairs(w: &mut PhysWorld, last: f32, slot: f32, beyond: f32) -> f32 {
    let end = 300.0 + last;
    let treads = [(171.1f32, 29.4f32, 32.0f32), (193.7, 61.3, 64.1), (214.2, 93.4, 96.0), (235.8, 125.3, 128.0), (256.9, 157.3, 160.0), (278.7, 189.3, 192.0), (300.0, 221.4, 224.1)];
    let mut profile = vec![[150.0, 0.0], [171.1, 5.0]];
    for (i, &(from, front, back)) in treads.iter().enumerate() {
        profile.push([from, front]);
        profile.push([treads.get(i + 1).map_or(end, |t| t.0), back]);
    }
    let over = end + slot;
    profile.extend([[end, 0.0], [over, 0.0], [over, 224.0], [over + beyond, 224.0], [over + beyond, 0.0]]);
    let steps: Vec<_> = profile.windows(2).map(|s| [[s[0][0], 300.0, s[0][1]], [s[0][0], -300.0, s[0][1]], [s[1][0], -300.0, s[1][1]], [s[1][0], 300.0, s[1][1]]]).collect();
    quads(w, 10, &steps);
    over
}

/// Paces of 0.3 to 5 units a step.
const PACES: [(f32, f32); 10] = [(30.0, 60.0), (60.0, 60.0), (60.0, 100.0), (60.0, 144.0), (77.0, 100.0), (77.0, 144.0), (77.0, 240.0), (100.0, 120.0), (154.0, 144.0), (308.0, 60.0)];

#[test]
fn a_last_tread_with_a_narrow_slot_behind_it_is_climbed_by_steps_of_every_length() {
    for (who, p) in walkers() {
        for (last, slot) in [(18.5f32, 7.0f32), (18.5, 4.0), (16.5, 9.0), (21.0, 7.0), (18.5, 0.0)] {
            for turn in [0.0f32, 4.0] {
                for start in [0.0f32, 1.3] {
                    for (speed, hz) in PACES {
                        let mut w = floor(hz);
                        let landing = lab_stairs(&mut w, last, slot, 600.0);
                        let (s, c) = turn.to_radians().sin_cos();
                        let (c, held) = walk(&mut w, p, [start, 0.0, 1.0], [speed * c, -speed * s], hz, (landing + 60.0) / speed * 1.2 + 1.0, |f| f[0], landing + 30.0);
                        let case = format!("{who}: last tread {last}, slot {slot}, slant {turn}, from {start}, speed {speed} at {hz} Hz");
                        assert!(c.feet[0] > landing + 20.0, "{case}: stopped at {:?}, the landing is at {landing}", c.feet);
                        assert!(held <= NO_HOLD, "{case}: held for {held} s");
                    }
                }
            }
        }
    }
}

#[test]
fn a_narrow_top_with_no_floor_beyond_its_slot_is_no_tread() {
    // Short steps, which no step rule but this one takes up a riser of 29 (above).
    for (who, p) in walkers() {
        // Nothing behind the last tread, a thin wall beyond the slot, a slot too wide.
        for (slot, beyond) in [(7.0f32, 0.0f32), (7.0, 8.0), (16.0, 600.0)] {
            for (speed, hz) in [(30.0f32, 60.0f32), (60.0, 144.0), (77.0, 240.0)] {
                let mut w = floor(hz);
                let top = lab_stairs(&mut w, 18.5, slot, beyond);
                let (c, _) = walk(&mut w, p, [0.0, 0.0, 1.0], [speed, 0.0], hz, (top + 60.0) / speed + 1.0, |f| f[0], top + 30.0);
                assert!(c.feet[0] < 300.0, "{who}: slot {slot}, top {beyond} beyond it, speed {speed} at {hz} Hz: climbed, {:?}", c.feet);
            }
        }
        // Two walls of 30 with the slot between them, from level ground, at a walk. (At a run
        // the cone's perch on the first edge takes it up, with or without this rule: §6.9.6.)
        for (speed, hz) in PACES.into_iter().filter(|p| p.0 <= 154.0) {
            let mut w = floor(hz);
            for x in [104.0f32, 119.0] {
                assert!(w.add_static_box(20 + x as u32, [x, 0.0, 15.0], [4.0, 300.0, 15.0]));
            }
            let (c, _) = walk(&mut w, p, [40.0, 0.0, 1.0], [speed, 0.0], hz, 160.0 / speed + 1.0, |f| f[0], 150.0);
            assert!(c.feet[0] < 100.0, "{who}: two walls, speed {speed} at {hz} Hz: climbed, {:?}", c.feet);
        }
    }
}

/// A wall to the east and north whose face comes nearest at (3, 48), and to the west a plate
/// `height` high, `deep` across, whose edge runs 7° off north: the floor between them closes
/// to about 25. `south`: mirrored.
fn wall_and_plate(w: &mut PhysWorld, height: f32, deep: f32, south: bool) {
    let p = |x: f32, y: f32, z: f32| [x, if south { -y } else { y }, z];
    let face = [[110.0f32, 12.0f32], [24.0, 8.0], [16.0, 16.0], [3.0, 48.0], [7.0, 64.0], [60.0, 90.0]];
    let walls: Vec<_> = face.windows(2).map(|f| [p(f[0][0], f[0][1], 0.0), p(f[1][0], f[1][1], 0.0), p(f[1][0], f[1][1], 220.0), p(f[0][0], f[0][1], 220.0)]).collect();
    quads(w, 10, &walls);
    let edge = |y: f32, back: f32, z: f32| p(-20.0 - y * 0.125 - back, y, z);
    quads(
        w,
        11,
        &[
            [edge(-250.0, 0.0, 0.0), edge(300.0, 0.0, 0.0), edge(300.0, 0.0, height), edge(-250.0, 0.0, height)],
            [edge(-250.0, 0.0, height), edge(300.0, 0.0, height), edge(300.0, deep, height), edge(-250.0, deep, height)],
            [edge(-250.0, deep, 0.0), edge(300.0, deep, 0.0), edge(300.0, deep, height), edge(-250.0, deep, height)],
        ],
    );
}

#[test]
fn where_the_floor_closes_between_a_wall_and_a_plate_the_character_goes_up_onto_the_plate() {
    for (who, p) in walkers() {
        for height in [21.0f32, 25.0, 27.0, 28.5] {
            for (start, deg) in [([6.0f32, -110.0f32], 0.0f32), ([6.0, -110.0], -6.0), ([2.0, -110.0], 3.0), ([100.0, -25.0], 270.0), ([100.0, -25.0], 278.0), ([-100.0, 2.0], 90.0)] {
                for south in [false, true] {
                    for speed in [75.0f32, 310.0, 520.0] {
                        for hz in RATES {
                            let mut w = floor(hz);
                            wall_and_plate(&mut w, height, 500.0, south);
                            let m = if south { -1.0 } else { 1.0 };
                            let (s, c) = f32::to_radians(deg).sin_cos();
                            let at = [start[0], m * start[1], if start[0] < 0.0 { height + 1.0 } else { 1.0 }];
                            let along = |f: [f32; 3]| (f[0] - at[0]) * s + (f[1] - at[1]) * m * c;
                            let (c, held) = walk(&mut w, p, at, [speed * s, speed * m * c], hz, 200.0 / speed + 4.0, along, 180.0);
                            let case = format!("{who}: plate {height}, from {start:?} heading {deg}, south {south}, speed {speed} at {hz} Hz");
                            assert!(along(c.feet) > 170.0, "{case}: stopped at {:?}", c.feet);
                            assert!(held <= SLOW_SLIDE, "{case}: held for {held} s");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_plate_too_high_or_too_narrow_beside_the_wall_is_not_climbed() {
    for (who, p) in walkers() {
        for (height, deep) in [(32.0f32, 500.0f32), (40.0, 500.0), (29.0, 8.0), (29.0, 14.0)] {
            for speed in [75.0f32, 310.0] {
                for hz in RATES {
                    let mut w = floor(hz);
                    wall_and_plate(&mut w, height, deep, false);
                    let (c, _) = walk(&mut w, p, [6.0, -110.0, 1.0], [0.0, speed], hz, 200.0 / speed + 1.0, |f| f[1], 100.0);
                    assert!(c.feet[1] < 45.0 && c.feet[2] < height - 10.0, "{who}: plate {height}, {deep} deep, speed {speed} at {hz} Hz: {:?}", c.feet);
                }
            }
        }
    }
}
