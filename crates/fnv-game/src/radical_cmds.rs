//! radical!'s own commands, 0x7F00-0x7F0F (origin Radical, #5922), which its DLL
//! registers and NVForever answers itself (the DLL is never read: extender-compat.md).
//!
//! What each does is known only from two places [observed: the original's DumpDocs
//! listing with radical! 2.2 installed, 2026-12-05, observer check
//! 5922-radical-opcodes-and-start; and how `Radical.esp`'s 82 scripts call them]: the
//! listing's one-line descriptions (the table in the observer check) and the scripts'
//! use of each argument and return value. Everything below past that is [design].
//!
//! All are player-only and need the player as the calling reference; on anyone else
//! they do nothing and give 0. They fall in three groups:
//!
//! - **With an effect now.** SkateTestSetFootIKDisabled / SkateTestGetFootIK switch the
//!   player's foot IK (the engine's `foot_ik` skips the player while it is
//!   suppressed); SkateTestSetTravelHeading sets the yaw the player's movement input is
//!   turned by (the engine's `player::step`), without turning the body or the camera;
//!   SkateTestContactPoint answers from the scene mirror's nodes (`crate::nif_blocks`).
//! - **Queries of input the scripts also read from keys.** SkateTestCameraSteering's
//!   gamepad modes (21: an action held, 22: an axis) give 0: no gamepad action is bound
//!   to the board yet, and the scripts OR them with their keys.
//! - **Presentation of the drawn board, rider and camera.** The listing says these
//!   change no actor or physics state. They keep their last arguments
//!   ([`RadicalCmds::last`]) and report ready (1), so the scripts' state machine goes
//!   on; drawing what they ask is still to come (the board then sits where the clips
//!   and the scripts' own SetNifBlock* calls put it).

use crate::game::Game;
use fnv_script::vm::XVal;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// What ContactPoint gives for a point that cannot be found: the scripts treat any
/// coordinate of 10,000,000 or more as no point [observed: RadicalContact's check].
pub const NO_POINT: f64 = 1.0e9;

/// The board's nodes as AttachModel names them under the player (`*_SKT` suffix
/// [observed: the scripts' AttachModel and SetNifBlock* calls; the node names of
/// `Radical\placeholder_board.nif`]).
const DECK_FRONT: &str = "SkateTestDeckFront_SKT";
/// ContactPoint's wheels 2-5 [design: the order is not observed; the scripts take the
/// lowest of them, or each in turn].
const WHEELS: [&str; 4] = ["SkateTestWheelLFrontSpin_SKT", "SkateTestWheelRFrontSpin_SKT", "SkateTestWheelLRearSpin_SKT", "SkateTestWheelRRearSpin_SKT"];
/// The rider's feet; ContactPoint's reference 0 is the one nearer the deck's front.
const FEET: [&str; 2] = ["Bip01 L Foot", "Bip01 R Foot"];

/// SkateTestCameraSteering's state (mode 0 off, 1 forward, 2 backward, with a look
/// limit, a soft start and a keyboard follow, degrees) and the pad context mode 20 tells.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Steering {
    pub mode: i64,
    pub look_limit: f64,
    pub soft_start: f64,
    pub follow: f64,
    pub pad_context: i64,
    /// Mode 23: the scripts' menu pause (1) and resume (0).
    pub paused: bool,
}

/// radical!'s command state (`Game::radical_cmds`). Not saved: radical! sets all of it
/// again from its own auxiliary variables after a load.
#[derive(Debug, Clone, Default)]
pub struct RadicalCmds {
    /// SkateTestSetFootIKDisabled 1 until 0.
    pub foot_ik_suppressed: bool,
    /// SkateTestSetTravelHeading 1: the yaw (degrees, as GetAngle Z) the player's
    /// movement input is turned by; `None` after 0.
    pub travel_heading: Option<f64>,
    pub steering: Steering,
    /// SkateTestCameraOrbit's argument (the scripts give whether skating is on).
    pub orbit: bool,
    /// The presentation commands' last arguments, by command (lower case).
    pub last: BTreeMap<&'static str, Vec<f64>>,
}

fn nums(args: &[XVal]) -> Vec<f64> {
    args.iter().map(|a| if let XVal::Num(x) = a { *x } else { 0.0 }).collect()
}

fn arg(args: &[XVal], k: usize) -> f64 {
    match args.get(k) {
        Some(XVal::Num(x)) => *x,
        _ => 0.0,
    }
}

/// A point of ContactPoint: 0 the front foot, 1 the deck's front, 2-5 the wheels.
fn contact_point(g: &mut Game, index: i64) -> Option<[f32; 3]> {
    let p = FormId::PLAYER_REF;
    match index {
        0 => {
            let deck = crate::nif_blocks::node_world(g, p, DECK_FRONT);
            let feet: Vec<[f32; 3]> = FEET.iter().filter_map(|f| crate::nif_blocks::node_world(g, p, f)).collect();
            let d2 = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>();
            match deck {
                Some(d) => feet.into_iter().min_by(|a, b| d2(a, &d).total_cmp(&d2(b, &d))),
                None => feet.into_iter().next(),
            }
        }
        1 => crate::nif_blocks::node_world(g, p, DECK_FRONT),
        2..=5 => crate::nif_blocks::node_world(g, p, WHEELS[(index - 2) as usize]),
        _ => None,
    }
}

pub(crate) fn call(g: &mut Game, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    if !name.starts_with("skatetest") {
        return None;
    }
    let player = subject == Some(FormId::PLAYER_REF);
    let v = match name {
        "skatetestsetfootikdisabled" => {
            if !player {
                0.0
            } else {
                g.radical_cmds.foot_ik_suppressed = arg(args, 0) != 0.0;
                1.0
            }
        }
        // 0 suppressed, 1 placed, -1 no controller [observed: the listing].
        "skatetestgetfootik" => {
            if !player {
                -1.0
            } else {
                f64::from(u8::from(g.foot_ik_allowed(FormId::PLAYER_REF)))
            }
        }
        "skatetestsettravelheading" => {
            if !player {
                0.0
            } else {
                g.radical_cmds.travel_heading = (arg(args, 0) != 0.0).then(|| arg(args, 1));
                1.0
            }
        }
        "skatetestcontactpoint" => {
            let axis = arg(args, 1) as usize;
            match (player, contact_point(g, arg(args, 0) as i64)) {
                (true, Some(p)) if axis < 3 => f64::from(p[axis]),
                _ => NO_POINT,
            }
        }
        "skatetestcamerasteering" if !player => 0.0,
        "skatetestcamerasteering" => {
            let mode = arg(args, 0) as i64;
            let s = &mut g.radical_cmds.steering;
            match mode {
                0..=2 => {
                    *s = Steering { mode, look_limit: arg(args, 1), soft_start: arg(args, 2), follow: arg(args, 3), ..s.clone() };
                    1.0
                }
                // 5: a speed the weapon-out stance asks for, used when above 1; 7: whether
                // the camera follows the board (the scripts then steer by the board's
                // heading); 21/22: a gamepad action held / a gamepad axis. All 0 [design].
                5 | 7 | 21 | 22 => 0.0,
                20 => {
                    s.pad_context = arg(args, 1) as i64;
                    1.0
                }
                23 => {
                    s.paused = arg(args, 1) != 0.0;
                    1.0
                }
                _ => {
                    g.radical_cmds.last.insert("skatetestcamerasteering", nums(args));
                    1.0
                }
            }
        }
        "skatetestcameraorbit" => {
            if player {
                g.radical_cmds.orbit = arg(args, 0) != 0.0;
            }
            f64::from(u8::from(player))
        }
        // Ready only while the board's front is on the player (attached): the scripts
        // stop when it is not.
        "skatetestresolveboardcontact" => {
            if !player || crate::nif_blocks::node_world(g, FormId::PLAYER_REF, DECK_FRONT).is_none() {
                0.0
            } else {
                g.radical_cmds.last.insert("skatetestresolveboardcontact", nums(args));
                1.0
            }
        }
        "skatetestentryboard" | "skatetestexitboard" | "skatetestairentryboard" | "skatetestgrindboard" | "skatetestboardtrick" | "skatetestollieboard" | "skatetestbalancerider" | "skatetestslopefootcontact" | "skatetestgrindprobe" => {
            if !player {
                0.0
            } else {
                let key: &'static str = match name {
                    "skatetestentryboard" => "skatetestentryboard",
                    "skatetestexitboard" => "skatetestexitboard",
                    "skatetestairentryboard" => "skatetestairentryboard",
                    "skatetestgrindboard" => "skatetestgrindboard",
                    "skatetestboardtrick" => "skatetestboardtrick",
                    "skatetestollieboard" => "skatetestollieboard",
                    "skatetestbalancerider" => "skatetestbalancerider",
                    "skatetestslopefootcontact" => "skatetestslopefootcontact",
                    _ => "skatetestgrindprobe",
                };
                g.radical_cmds.last.insert(key, nums(args));
                1.0
            }
        }
        _ => return None,
    };
    Some(Ok(XVal::Num(v)))
}
