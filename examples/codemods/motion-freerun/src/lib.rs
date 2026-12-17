// SPDX-License-Identifier: MIT OR Apache-2.0
//! Motion Freerun: an API 0.4 example (see README.md).

use std::sync::Mutex;

use nvforever_codemod::export_codemod_v04;
use nvforever_codemod::log::{self, Level};
use nvforever_codemod::types::Vec3;
use nvforever_codemod::v04::{
    box_queries, first_person, greybox, motion_types, movement_control, pose_control,
    ActorFrameIn, ActorPost, ClaimBones, ClaimSpec, CodeModV04, MotionOut, PoseOut,
};

/// The player's reference.
const PLAYER: u32 = 0x14;
/// The box the player moves as (half extents, game units): a little narrower than the
/// game's capsule, from the feet up.
const HALF: Vec3 = Vec3 { x: 15.0, y: 15.0, z: 55.0 };
/// The lift: how high, how fast up and down (units/s), how long the hold (s).
const LIFT: f32 = 100.0;
const RISE: f32 = 200.0;
const SINK: f32 = 120.0;
const HOLD: f32 = 1.0;
/// The eye in the body's space: at the head, a little ahead of the face.
const EYE: Vec3 = Vec3 { x: 0.0, y: 10.0, z: 112.0 };

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// Settling in after the claim (seconds so far).
    Wait(f32),
    /// Going up (units so far).
    Rise(f32),
    /// Held in the air (seconds so far).
    Hold(f32),
    Sink,
    Walk,
}

static PHASE: Mutex<Phase> = Mutex::new(Phase::Wait(0.0));

fn info(message: &str) {
    log::write(Level::Info, message);
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    Vec3 { x: a.x + b.x, y: a.y + b.y, z: a.z + b.z }
}

/// How far the player's box can move by `delta` from `feet` before it meets something.
fn free_move(feet: Vec3, delta: Vec3) -> Vec3 {
    let center = add(feet, Vec3 { x: 0.0, y: 0.0, z: HALF.z + 1.0 });
    let len = (delta.x * delta.x + delta.y * delta.y + delta.z * delta.z).sqrt();
    match box_queries::sweep_box(center, HALF, delta) {
        Ok(Some(hit)) if len > 0.0 => {
            let k = (hit.distance / len).clamp(0.0, 1.0);
            Vec3 { x: delta.x * k, y: delta.y * k, z: delta.z * k }
        }
        _ => delta,
    }
}

struct MotionFreerun;

impl CodeModV04 for MotionFreerun {
    fn init() -> Result<(), String> {
        if motion_types::in_motion_tier() {
            return Ok(());
        }
        let claim = pose_control::claim_pose(
            PLAYER,
            &ClaimSpec { bones: ClaimBones::All, extra: Vec::new(), priority: 50, vanilla_as_input: true },
        )
        .map_err(|e| e.message)?;
        movement_control::claim_full_movement(PLAYER).map_err(|e| e.message)?;
        first_person::set_first_person_body(claim, true).map_err(|e| e.message)?;
        // A pillar north of the smoke test's start (-68375, 4800, 8700).
        greybox::add_solid(
            Vec3 { x: -68450.0, y: 5000.0, z: 8000.0 },
            Vec3 { x: -68300.0, y: 5150.0, z: 9400.0 },
            Vec3 { x: 0.85, y: 0.2, z: 0.1 },
        )
        .map_err(|e| e.message)?;
        info("motion-freerun: claimed the player's pose and whole movement, first-person body on, 1 greybox solid");
        Ok(())
    }

    fn on_motion_prepare(dt: f32, frames: Vec<ActorFrameIn>) -> Vec<MotionOut> {
        let mut phase = PHASE.lock().unwrap();
        let mut out = Vec::with_capacity(frames.len());
        for frame in frames {
            let feet = frame.root.pos;
            let v = frame.intent.desired_velocity;
            let walk = Vec3 { x: v.x * dt, y: v.y * dt, z: 0.0 };
            let up = |dz: f32| Vec3 { x: 0.0, y: 0.0, z: dz };
            let delta = if frame.actor != PLAYER {
                walk
            } else {
                match *phase {
                    Phase::Wait(t) => {
                        *phase = if t + dt >= 1.0 { Phase::Rise(0.0) } else { Phase::Wait(t + dt) };
                        up(0.0)
                    }
                    Phase::Rise(h) => {
                        let dz = (RISE * dt).min(LIFT - h);
                        *phase = if h + dz >= LIFT { Phase::Hold(0.0) } else { Phase::Rise(h + dz) };
                        if h == 0.0 {
                            info("motion-freerun: lifting the player");
                        }
                        free_move(feet, up(dz))
                    }
                    Phase::Hold(t) => {
                        if t + dt >= HOLD {
                            info(&format!("motion-freerun: held in the air {HOLD:.1} s, {} units up", LIFT as i32));
                            *phase = Phase::Sink;
                        } else {
                            *phase = Phase::Hold(t + dt);
                        }
                        up(0.0)
                    }
                    Phase::Sink => {
                        let want = up(-SINK * dt);
                        let got = free_move(feet, want);
                        // Down on something: the sweep met it, or the frame's ground
                        // sample says so (a slope the box already touches).
                        if got.z > want.z + 0.01 || frame.ground.grounded {
                            info("motion-freerun: landed");
                            *phase = Phase::Walk;
                        }
                        got
                    }
                    // Walking: the keys across, and down onto what is below (a step's worth).
                    Phase::Walk => {
                        let across = free_move(feet, walk);
                        add(across, free_move(add(feet, across), up(-SINK * dt)))
                    }
                }
            };
            if frame.actor == PLAYER {
                // The camera at the head, for the first-person body.
                let _ = first_person::place_eye(
                    PLAYER,
                    first_person::Eye { pos: EYE, yaw: 0.0, pitch: 0.0, roll: 0.0 },
                );
            }
            out.push(MotionOut {
                actor: frame.actor,
                state: frame.state,
                displacement: delta,
                facing: None,
                pass_through: false,
                view: None,
            });
        }
        out
    }

    fn on_pose_finalize(_dt: f32, _posts: Vec<ActorPost>) -> Vec<PoseOut> {
        // The game's own pose stays (the claim takes it as input).
        Vec::new()
    }
}

export_codemod_v04!(MotionFreerun);
