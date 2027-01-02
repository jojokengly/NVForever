//! What a fighter knows of a foe it no longer detects, told as it changes
//! ([`crate::awareness::TARGET_HOLD`], #9215; docs/design/alert.md): for the engine's log
//! and the smoke tests. Nothing in the game goes by it.

use crate::awareness::State;
use crate::detection::Band;
use crate::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// Who knows of whom without detecting them, and since when they last detected them, as of
/// the last look ([`Game::holding_changes`]).
pub type Holding = BTreeMap<FormId, (FormId, f64)>;

/// What became of a fighter's knowledge of its foe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// It does not detect its foe now and knows of it: it did a moment ago, or a comrade
    /// called it to the fight.
    Keeps,
    /// It detects it again.
    Regains,
    /// It fights on and knows of it no longer.
    Forgets,
}

/// One change of [`Holding`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoldChange {
    pub actor: FormId,
    pub target: FormId,
    pub hold: Hold,
    /// Seconds from the last detection before the hold until now.
    pub after: f64,
}

impl Game<'_> {
    /// The changes since `last`, which becomes what holds now. One whose fight is over, or
    /// that turned to another foe, tells nothing of the old one.
    pub fn holding_changes(&self, last: &mut Holding) -> Vec<HoldChange> {
        let fighters = || self.awareness.actors.iter().filter(|(_, a)| a.state == State::Combat);
        let now: Holding = fighters()
            .filter_map(|(id, a)| {
                let (target, t) = a.combat_target().filter(|(_, t)| t.band != Band::Detected)?;
                Some((*id, (target, t.detected?)))
            })
            .collect();
        let mut out = Vec::new();
        for (&actor, &(target, since)) in last.iter() {
            let Some(a) = self.awareness.get(actor).filter(|a| a.state == State::Combat) else { continue };
            let hold = match a.combat_target() {
                Some((t, x)) if t == target && x.band == Band::Detected => Hold::Regains,
                None => Hold::Forgets,
                Some(_) => continue,
            };
            out.push(HoldChange { actor, target, hold, after: self.time - since });
        }
        for (&actor, &(target, since)) in &now {
            if last.get(&actor).is_none_or(|(t, _)| *t != target) {
                out.push(HoldChange { actor, target, hold: Hold::Keeps, after: self.time - since });
            }
        }
        *last = now;
        out
    }
}
