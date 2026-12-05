//! Mines in co-op (`nvf_play::mines`, docs/spec-notes/traps.md): the host's world holds the
//! one set and runs it; a guest asks and is answered. Items of kind
//! [`nvf_coop::repl::kind::TRAP`] on the reliable stream:
//!
//! - **Guest to host.** `Skills` (the guest's Explosives, Perception, Luck and Light Step,
//!   which the host's stand-in for it has not: kept clamped, for the fuse a mine burns at,
//!   the roll of a disarm and whether the stand-in sets one off); `Lay` (a mine the guest
//!   threw, at rest: the host makes it, owned by the guest's stand-in, and it reaches every
//!   player as any made reference does); `Disarm` (the guest's hand on a mine).
//! - **Host to guest.** `Verdict` (what came of a `Disarm`: the mine's item is the guest's, or
//!   the try failed, or set it off, or there was nothing to disarm) and `Fuse` (a mine was set
//!   off: the guest's copy blinks and ticks while it burns).
//!
//! The host checks every ask against its world before acting (`super::checks::disarm`,
//! `super::checks::lay`): a mine loaded, armed and within reach of the guest, in its space,
//! thrown by a guest with an actor here, at most [`super::checks::MINES_KEPT`] lying. A
//! refusal is counted and logged as any other (`co-op check:`); a refused disarm is answered
//! so the guest is not left waiting. A mine's blast is shown to the guests as any shot's is
//! (`nvf_play::combat::blast_is_shared`), and its damage on a guest's stand-in goes to that
//! guest as a hit.
//!
//! Solo: nothing here runs without a link, and the mines' co-op flags stay off.

use super::*;
use nvf_coop::repl::{self, verdict, Trap};
use nvf_play::mines::{Answer, CoopSkills, DisarmAsk, MineLay, Mines};

/// How often a guest looks at its skills.
const SKILLS_EVERY: f32 = 1.0;
/// How often a guest tells the host its skills even when they have not changed (a host that
/// started again, or a guest that came back, has none).
const SKILLS_AGAIN: f32 = 10.0;
/// What a guest tells the host: Explosives, Perception, Luck, Light Step.
type Told = (u8, u8, u8, bool);

/// The answer's wire form.
fn result_of(a: Answer) -> (u8, u32) {
    match a {
        Answer::Disarmed { item } => (verdict::DISARMED, item.0),
        Answer::Failed => (verdict::FAILED, 0),
        Answer::SetOff => (verdict::SET_OFF, 0),
        Answer::Refused => (verdict::REFUSED, 0),
    }
}

/// The answer a wire `Verdict` is.
fn answer_of(result: u8, item: u32) -> Answer {
    match result {
        verdict::DISARMED => Answer::Disarmed { item: FormId(item) },
        verdict::FAILED => Answer::Failed,
        verdict::SET_OFF => Answer::SetOff,
        _ => Answer::Refused,
    }
}

/// A guest's own character as the host needs it for mines: Explosives, Perception, Luck, and
/// whether Light Step (or any perk that makes the chance of setting one off nothing) is on it.
fn own_skills(sim: &mut nvf_play::sim::SimState, script: &mut nvf_play::script::ScriptState) -> Option<Told> {
    use fnv_game::actor_values::{EXPLOSIVES, LUCK, PERCEPTION};
    let rt = script.rt.as_mut()?;
    Some(nvf_play::script::with_world(rt, sim, |rt| {
        let mut av = |code: u16| fnv_game::functions::actor_value_capped(&mut rt.game, FormId::PLAYER_REF, code).clamp(0.0, 255.0) as u8;
        let (explosives, perception, luck) = (av(EXPLOSIVES), av(PERCEPTION), av(LUCK));
        let chance = rt.game.entry_point(FormId::PLAYER_REF, fnv_game::perks::CALCULATE_MINE_EXPLODE_CHANCE, 1.0).0;
        (explosives, perception, luck, chance <= 0.0)
    }))
}

/// The host's per-peer skills, as told.
type Skilled = HashMap<u8, CoopSkills>;
/// What a guest last told the host, and when.
type ToldAt = Option<(Told, f32)>;

/// The mine messages, both ways, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(super) fn traps(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    mines: Option<ResMut<Mines>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    (combat, phys): (Option<Res<nvf_play::combat::Combat>>, Option<Res<nvf_play::phys::PhysState>>),
    mut stats: Option<ResMut<nvf_play::combat::CombatStats>>,
    (mut told, mut skills, mut looked): (Local<ToldAt>, Local<Skilled>, Local<f32>),
) {
    let Some(mut mines) = mines else { return };
    let now = time.elapsed_secs();
    let coop = &mut *coop;
    let Some(link) = coop.link.as_ref() else {
        if let Some(st) = stats.as_deref_mut().filter(|st| st.coop_friendly_fire_off) {
            st.coop_friendly_fire_off = false;
        }
        if mines.coop_host || !mines.coop_skills.is_empty() {
            mines.coop_host = false;
            mines.coop_skills.clear();
        }
        *told = None;
        skills.clear();
        coop.repl.traps_in.clear();
        return;
    };
    let host = link.is_host();
    let heard = std::mem::take(&mut coop.repl.traps_in);
    if host {
        let m = &mut *mines;
        m.coop_host = true;
        m.friendly_fire_off = !coop.friendly_fire;
        if let Some(st) = stats.as_deref_mut() {
            st.coop_friendly_fire_off = !coop.friendly_fire;
        }
        m.lay_out.clear();
        m.disarm_out.clear();
        m.fuse_in.clear();
        m.answers_in.clear();
        skills.retain(|id, _| coop.peers.contains_key(id));
        let Some(sim) = sim.as_deref() else { return };
        for (id, t, guest) in heard {
            let actor = coop.peers.get(&id).and_then(|p| p.actor);
            match t {
                Trap::Skills { explosives, perception, luck, light_step } => {
                    skills.insert(id, CoopSkills::clamped(explosives, perception, luck, light_step));
                }
                Trap::Lay { proj, cell, pos, heading } => {
                    let space = sim.world.placed.world_of(FormId(cell)).map_or(cell, |w| w.0);
                    let lying = actor.map_or(0, |a| m.owned_by(sim, a));
                    match checks::lay(guest.map(|g| g.space), space, m.is_mine_projectile(FormId(proj)), actor.is_some(), lying) {
                        Err(why) => refused_by(&mut coop.checks, id, why, now),
                        Ok(()) => {
                            if let Some(a) = actor {
                                m.lay_in.push((MineLay { proj: FormId(proj), cell: (cell != 0).then_some(FormId(cell)), pos, heading }, a));
                            }
                        }
                    }
                }
                Trap::Disarm { reference } => {
                    let verdict_of = match (guest, actor) {
                        (Some(g), Some(_)) => checks::disarm(&checks::SimWorld { sim, combat: combat.as_deref(), phys: phys.as_deref() }, &g, reference),
                        _ => Err(checks::why::DISARM_TARGET),
                    };
                    match (verdict_of, actor) {
                        (Ok(()), Some(by)) => m.disarm_in.push(DisarmAsk { peer: id, by, mine: FormId(reference) }),
                        (v, _) => {
                            // Answered, so the guest is not left waiting on it.
                            refused_by(&mut coop.checks, id, v.err().unwrap_or(checks::why::DISARM_TARGET), now);
                            let _ = link.send_reliable(Some(id), repl::pack_trap(&Trap::Verdict { reference, item: 0, result: verdict::REFUSED }));
                        }
                    }
                }
                // The host's own: refused on the way in.
                Trap::Verdict { .. } | Trap::Fuse { .. } => {}
            }
        }
        m.coop_skills = coop.peers.iter().filter_map(|(id, p)| Some((p.actor?, *skills.get(id)?))).collect();
        for (peer, mine, answer) in std::mem::take(&mut m.answers_out) {
            let (result, item) = result_of(answer);
            let _ = link.send_reliable(Some(peer), repl::pack_trap(&Trap::Verdict { reference: mine.0, item, result }));
        }
        for (mine, secs) in std::mem::take(&mut m.fuse_out) {
            let millis = (secs.max(0.0) * 1000.0).min(f32::from(u16::MAX)) as u16;
            let _ = link.send_reliable(None, repl::pack_trap(&Trap::Fuse { reference: mine.0, millis }));
        }
    } else {
        let m = &mut *mines;
        m.coop_host = false;
        m.lay_in.clear();
        m.disarm_in.clear();
        m.answers_out.clear();
        m.fuse_out.clear();
        m.coop_skills.clear();
        for (_, t, _) in heard {
            match t {
                Trap::Verdict { reference, item, result } => m.answers_in.push((FormId(reference), answer_of(result, item))),
                Trap::Fuse { reference, millis } => m.fuse_in.push((FormId(reference), f32::from(millis) / 1000.0)),
                _ => {}
            }
        }
        for lay in std::mem::take(&mut m.lay_out) {
            let _ = link.send_reliable(None, repl::pack_trap(&Trap::Lay { proj: lay.proj.0, cell: lay.cell.map_or(0, |c| c.0), pos: lay.pos, heading: lay.heading }));
        }
        for mine in std::mem::take(&mut m.disarm_out) {
            let _ = link.send_reliable(None, repl::pack_trap(&Trap::Disarm { reference: mine.0 }));
        }
        // Its own character, to the host: when it changes, and now and then.
        if now - *looked >= SKILLS_EVERY {
            *looked = now;
            if let (Some(sim), Some(script)) = (sim.as_deref_mut(), script.as_deref_mut()) {
                if let Some(own) = own_skills(sim, script) {
                    if told.is_none_or(|(was, at)| was != own || now - at >= SKILLS_AGAIN) {
                        let (explosives, perception, luck, light_step) = own;
                        let _ = link.send_reliable(None, repl::pack_trap(&Trap::Skills { explosives, perception, luck, light_step }));
                        *told = Some((own, now));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_goes_over_the_wire_and_back() {
        for a in [Answer::Disarmed { item: FormId(0x433C) }, Answer::Failed, Answer::SetOff, Answer::Refused] {
            let (result, item) = result_of(a);
            assert_eq!(answer_of(result, item), a);
        }
        // What the wire cannot carry is a refusal, never a disarm.
        assert_eq!(answer_of(200, 7), Answer::Refused);
    }
}
