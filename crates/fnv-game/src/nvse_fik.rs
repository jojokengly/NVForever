//! xNVSE's actor foot IK switch: GetActorFIKstatus (GetFIK, 0x1605) and
//! SetActorFIKstatus (SetFIK, 0x1606) [observed: the original's DumpDocs listing,
//! 2026-12-05, observer check 5922-radical-opcodes-and-start: "Get an actor Foot IK
//! status", "Set an actor Foot IK status", one int, both on a calling reference].
//!
//! NVForever places every standing actor's feet on the ground (the engine's `foot_ik`,
//! docs/spec-notes/actors.md §13). A script switches that off per actor here; the
//! engine skips the actors [`Game::foot_ik_allowed`] refuses [design: what the switch
//! does in the original's own foot IK is not observed; radical! (#5922) turns it off
//! while the feet stand on its board, and turns it back on afterwards].

use crate::game::Game;
use fnv_script::vm::XVal;
use fnv_sim::FormId;
use std::collections::HashSet;

/// The actors a script switched foot IK off for. Not saved: the scripts that switch
/// it set it again after a load [design].
#[derive(Debug, Clone, Default)]
pub struct FootIkSwitch {
    pub off: HashSet<FormId>,
}

impl Game<'_> {
    /// Whether the engine may place this actor's feet: no script switched it off, and
    /// for the player radical!'s suppression is not on (`crate::radical_cmds`).
    pub fn foot_ik_allowed(&self, r: FormId) -> bool {
        !self.foot_ik.off.contains(&r) && !(r == FormId::PLAYER_REF && self.radical_cmds.foot_ik_suppressed)
    }
}

pub(crate) fn call(g: &mut Game, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    let v = match name {
        // 1 while the actor's feet may be placed, else 0 [design: 1 by default, as
        // NVForever places every actor's feet].
        "getactorfikstatus" | "getfik" => {
            let Some(r) = subject else { return Some(Ok(XVal::Num(0.0))) };
            f64::from(u8::from(!g.foot_ik.off.contains(&r)))
        }
        // 0 switches it off, anything else on; returns 1 [design].
        "setactorfikstatus" | "setfik" => {
            let Some(r) = subject else { return Some(Ok(XVal::Num(0.0))) };
            let on = !matches!(args.first(), Some(XVal::Num(x)) if *x == 0.0);
            if on {
                g.foot_ik.off.remove(&r);
            } else {
                g.foot_ik.off.insert(r);
            }
            1.0
        }
        _ => return None,
    };
    Some(Ok(XVal::Num(v)))
}
