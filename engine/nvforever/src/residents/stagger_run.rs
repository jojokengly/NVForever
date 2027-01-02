//! A hit reaction's sideways movement, given to its actor's character (#10463;
//! docs/spec-notes/actors.md §8.13). The clips move the body by up to about 60 units while
//! the actor's collision stood still, so an enemy staggering with its back to a wall went
//! through it. The pose now keeps the body over the actor (`BoundClip::drifting`) and the
//! character makes the movement, as it makes an attack clip's: walls, the player and other
//! actors stop it.

use crate::locomotion::Flinch;
use bevy::prelude::*;

/// How much faster than the clip a stagger may move its actor to be where the clip has it
/// [design].
const CATCH_UP: f32 = 2.0;

/// One frame of a hit reaction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Step {
    /// When the reaction started: another start is another reaction.
    pub at: f32,
    /// How far the clip has the body from where it began, by the way the actor faces now,
    /// game x, y: the body swings round with an actor that turns, and is back at its start
    /// when the clip is.
    pub off: [f32; 2],
}

impl Step {
    /// The frame at `now`, of an actor drawn at `gt`.
    pub fn of(f: &Flinch, now: f32, gt: &GlobalTransform) -> Step {
        let d = f.clip.drift(now - f.at);
        let (scale, rotation, _) = gt.to_scale_rotation_translation();
        let (s, c) = crate::locomotion::heading_of_rotation(rotation).sin_cos();
        // Forward is (sin, cos) of the heading, right is (cos, -sin).
        Step { at: f.at, off: [(d.x * c + d.y * s) * scale.x, (-d.x * s + d.y * c) * scale.x] }
    }
}

/// Where one hit reaction has its actor.
#[derive(Debug, Clone, Copy)]
pub(super) struct StaggerRun {
    at: f32,
    /// Where the feet were as it began, game x, y.
    from: [f32; 2],
    /// The clip's offset of the frame before.
    off: [f32; 2],
    /// Where the feet would be if nothing were in the way, game x, y.
    want: [f32; 2],
    /// The farthest the feet were short of that, game units: what a wall kept back.
    pub short: f32,
    /// The farthest the feet got from where they were, game units.
    pub far: f32,
    /// Where they were then, game x, y.
    pub far_at: [f32; 2],
}

impl StaggerRun {
    pub fn new(step: &Step, feet: [f32; 3]) -> StaggerRun {
        StaggerRun { at: step.at, from: [feet[0], feet[1]], off: [0.0; 2], want: [feet[0], feet[1]], short: 0.0, far: 0.0, far_at: [feet[0], feet[1]] }
    }

    /// The movement to ask of the character this frame, its feet at `feet`: towards where
    /// the clip has the body, no faster than [`CATCH_UP`] times the clip's own pace (the
    /// physics steps and the frames do not fall together, so it is a little behind or ahead
    /// all the time). Most clips step back and
    /// return part of the way; an actor a wall stopped waits there until the clip's return
    /// reaches it, and does not end up in front of where it began. `push`: a knockback's
    /// movement of the frame, which is asked apart from this.
    pub fn advance(&mut self, step: &Step, push: [f32; 2], feet: [f32; 3]) -> [f32; 2] {
        if self.at != step.at {
            *self = StaggerRun::new(step, feet);
        }
        self.short = self.short.max((self.want[0] - feet[0]).hypot(self.want[1] - feet[1]));
        let far = (feet[0] - self.from[0]).hypot(feet[1] - self.from[1]);
        if far > self.far {
            (self.far, self.far_at) = (far, [feet[0], feet[1]]);
        }
        let by = [step.off[0] - self.off[0], step.off[1] - self.off[1]];
        self.off = step.off;
        self.want = [self.want[0] + by[0], self.want[1] + by[1]];
        let (x, y) = (self.want[0] - feet[0], self.want[1] - feet[1]);
        self.want = [self.want[0] + push[0], self.want[1] + push[1]];
        let (left, most) = (x.hypot(y), CATCH_UP * by[0].hypot(by[1]));
        let k = if left > most { most / left } else { 1.0 };
        [x * k, y * k]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 units back in 40 frames, then 40 forward: a wall `room` behind the actor.
    fn there_and_back(room: f32) -> (f32, f32) {
        let step = |k: i32| Step { at: 1.0, off: [0.0, -(k.min(80 - k) as f32)] };
        let mut feet = [5.0, 100.0, 0.0];
        let mut run = StaggerRun::new(&step(0), feet);
        let mut lowest = 0.0_f32;
        for k in 1..=80 {
            let by = run.advance(&step(k), [0.0; 2], feet);
            feet = [feet[0] + by[0], (feet[1] + by[1]).max(100.0 - room), 0.0];
            lowest = lowest.min(feet[1] - 100.0);
        }
        assert_eq!(feet[0], 5.0);
        (lowest, feet[1] - 100.0)
    }

    #[test]
    fn a_wall_stops_a_stagger_and_its_return_starts_there() {
        assert_eq!(there_and_back(1000.0), (-40.0, 0.0), "in the open: the clip's own way");
        // Stopped after 10: it does not end 30 in front of where it stood.
        assert_eq!(there_and_back(10.0), (-10.0, 0.0));
        assert_eq!(there_and_back(0.0), (0.0, 0.0));
    }

    #[test]
    fn a_knockback_and_a_new_reaction_start_from_where_they_put_it() {
        let step = |k: f32| Step { at: 1.0, off: [0.0, -2.0 * k] };
        let mut run = StaggerRun::new(&step(0.0), [0.0; 3]);
        // The push is asked apart; the stagger neither repeats nor undoes it.
        assert_eq!(run.advance(&step(1.0), [10.0, 0.0], [0.0; 3]), [0.0, -2.0]);
        assert_eq!(run.advance(&step(2.0), [0.0; 2], [10.0, -2.0, 0.0]), [0.0, -2.0]);
        // Hit again before it ends: from where it is, with what the first one was owed gone.
        let again = Step { at: 2.0, off: [1.0, 0.0] };
        assert_eq!(run.advance(&again, [0.0; 2], [50.0, 7.0, 0.0]), [1.0, 0.0]);
    }

    /// An actor 100 units south of the player steps 50 back (south) and returns, in 100
    /// physics steps' time, among `boxes`, pushed east at `push` units/s for a second: the
    /// farthest back it got, and where it ended. The frames last as `frames` says, over and
    /// over; the physics takes its own steps, as in the game.
    fn staggered(boxes: &[super::super::brought_tests::Box3], frames: &[f32], push: f32) -> (f32, [f32; 3]) {
        let mut s = super::super::brought_tests::scene([0.0, -100.0, 0.0]);
        let mut phys = super::super::brought_tests::phys(boxes);
        let mut stepper = fnv_phys::Stepper::default();
        let id = s.follower.0;
        let (mut back, mut now, mut over) = (0.0_f32, 0.0_f32, 0);
        for dt in frames.iter().copied().cycle() {
            now += dt;
            let steps = now * 60.0;
            s.core.staggering.clear();
            if steps < 100.0 {
                s.core.staggering.insert(id);
                s.core.stagger_travel.insert(id, Step { at: 1.0, off: [0.0, -steps.min(100.0 - steps)] });
                if now < 1.0 && push > 0.0 {
                    s.core.knock_travel.insert(id, [push * dt, 0.0]);
                }
            } else {
                over += 1;
            }
            s.core.carry(&mut s.game, Some(&mut phys), dt);
            if over > 2 {
                break;
            }
            for _ in 0..stepper.advance(&phys.world.params, dt) {
                let Some(mut b) = phys.npcs.remove(&id) else { continue };
                phys.world.move_character(&mut b.ch, fnv_phys::CharacterInput { velocity: b.velocity, ..Default::default() });
                back = back.max(-100.0 - b.ch.feet[1]);
                phys.npcs.insert(id, b);
            }
        }
        assert!(s.core.stagger_runs.is_empty() && s.core.stagger_travel.is_empty());
        (back, s.core.ai.agents[&s.follower].walker.feet)
    }

    /// Frames of a game that keeps to 60, of a faster one, and of one that stutters.
    const FRAMES: [&[f32]; 3] = [&[1.0 / 60.0], &[1.0 / 144.0], &[0.008, 0.021, 0.013, 0.033, 0.006, 0.017]];

    #[test]
    fn a_knockback_still_pushes_a_staggering_actor() {
        use super::super::brought_tests::GROUND;
        for frames in FRAMES {
            let (back, end) = staggered(&[GROUND], frames, 34.0);
            assert!((back - 50.0).abs() < 3.0, "{frames:?}: {back}");
            assert!((end[0] - 34.0).abs() < 4.0 && (end[1] + 100.0).abs() < 4.0, "{frames:?}: {end:?}");
        }
    }

    #[test]
    fn an_actor_that_turns_while_it_staggers_ends_where_it_began() {
        let mut feet = [5.0, 100.0, 0.0];
        let mut run = StaggerRun::new(&Step { at: 1.0, off: [0.0; 2] }, feet);
        for k in 1..=80 {
            // 40 back and forward again, turning by a quarter on the way.
            let (back, (s, c)) = (k.min(80 - k) as f32, (k as f32 / 80.0 * std::f32::consts::FRAC_PI_2).sin_cos());
            let by = run.advance(&Step { at: 1.0, off: [-back * s, -back * c] }, [0.0; 2], feet);
            feet = [feet[0] + by[0], feet[1] + by[1], 0.0];
        }
        assert!((feet[0] - 5.0).hypot(feet[1] - 100.0) < 1e-2, "{feet:?}");
        assert!(run.far > 35.0);
    }

    #[test]
    fn walls_and_ledges_stop_a_staggering_actor() {
        use super::super::brought_tests::GROUND;
        for frames in FRAMES {
            let (back, end) = staggered(&[GROUND], frames, 0.0);
            assert!((back - 50.0).abs() < 3.0 && (end[1] + 100.0).abs() < 4.0, "in the open, {frames:?}: {back}, {end:?}");
        }
        // A wall whose face is 30 units behind it: stopped a body's width before it.
        let (back, end) = staggered(&[GROUND, ([0.0, -140.0, 100.0], [300.0, 10.0, 100.0])], FRAMES[0], 0.0);
        assert!(back < 30.0, "{back}");
        assert!((end[1] + 100.0).abs() < 1.5, "back where it stood, not in front of it: {end:?}");
        // The ground ends 20 units behind it, far above the next.
        let (back, end) = staggered(&[([0.0, 90.0, -10.0], [300.0, 210.0, 10.0]), ([0.0, 0.0, -510.0], [600.0, 600.0, 10.0])], FRAMES[0], 0.0);
        assert!((5.0..=20.0).contains(&back), "{back}");
        assert!(end[2] > -1.0, "still up there: {end:?}");
    }
}
