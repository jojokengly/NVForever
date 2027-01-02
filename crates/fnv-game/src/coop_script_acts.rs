//! What a co-op guest's mods do to the shared world for their player: a lock opened, a
//! container or a body emptied, a door used. The menus tell the host of the player's own
//! unlocks and takes, and a door used by hand is told as it moves; a script that did the same
//! told nobody [observed: two games of one co-op session]:
//! - the lock stayed shut for everyone else (a guest's `Unlock` on a safe left the host's
//!   `GetLocked` at 1);
//! - with shared loot on, both players got the items (`RemoveItemTarget`);
//! - a door a mod activates itself, after it stopped the player's use to play an animation,
//!   stayed shut for everyone else, and the host's list shut it again in the guest's own game.
//!
//! The engine takes the list each frame ([`Game::take_coop_script_acts`]), and the takes from
//! [`ScriptStock`], and says them to the host with the messages the menus use, which the host
//! checks as it checks theirs.
//!
//! Only what a mod does on its own and near the player is told [design]:
//! - an unlock or a use by a function script, an event handler or the console. An object's,
//!   quest's or effect's own script runs on the host too, and the host's story decides there;
//! - a take by any script (the extender's function does not say whose script calls it): the
//!   host gives it only while its own container still holds the items;
//! - within [`REACH`] of the player, so that the containers mods keep things in, far away, stay
//!   the guest's own (the host would refuse them, and the items would be given back). One
//!   moved to the player is the guest's own too: the host's may still be where it was.
//!
//! **What the scripts put into a container is the guest's own** [design]. The host is not told
//! of it, so asking the host for it would lose it. [`ScriptStock`] counts it, by container and
//! item, and only what a script takes beyond it is asked for. Where the count is in doubt the
//! guest keeps the item, and the host's copy may stay as well. It counts:
//! - `RemoveItemTarget`, and the inventory references' `RemoveMeIR` and `RemoveMeIRAlt`;
//! - every removal of an item and gift of the same item in one frame: `RemoveAllItems` and its
//!   kin with a target, and `RemoveItem` with `AddItem`.
//!
//! An item a script only makes in a container is not the guest's own: the host's game may have
//! run the same script, and the item would be there twice.
//!
//! The count is not saved, as what a guest's visit changes in containers is not: its save has
//! them as its own game had them (docs/design/coop-save.md §5).

use crate::functions::Ctx;
use crate::game::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// How near a thing is for the player to have done it (units) [design: within the host's own
/// reach checks, `nvforever::coop::checks` ACTIVATE_REACH, 300].
pub const REACH: f64 = 300.0;

/// What a guest's script did that the host is to hear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptAct {
    /// `reference`, a door or container (or a terminal), was locked and is not any more.
    Unlocked { reference: FormId, terminal: bool },
    /// The player's `Activate` of `reference`, a door or container, with the key that opened its
    /// lock, if it was locked.
    Used { reference: FormId, key: Option<FormId> },
}

/// What a guest's scripts moved into and out of each container or body, by item (module
/// notes): above 0, that many in it are the guest's own, which the host was never told of;
/// below 0, that many were taken beyond those and the host is still to be asked for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptStock(BTreeMap<FormId, BTreeMap<FormId, i32>>);

impl ScriptStock {
    fn count(&self, of: FormId, item: FormId) -> i32 {
        self.0.get(&of).and_then(|c| c.get(&item)).copied().unwrap_or(0)
    }

    fn set(&mut self, of: FormId, item: FormId, n: i32) {
        let c = self.0.entry(of).or_default();
        if n == 0 {
            c.remove(&item);
        } else {
            c.insert(item, n);
        }
        if c.is_empty() {
            self.0.remove(&of);
        }
    }

    /// `n` (above 0) of the guest's own `item` went into `into`.
    pub fn put(&mut self, into: FormId, item: FormId, n: i32) {
        self.set(into, item, self.count(into, item).saturating_add(n));
    }

    /// `n` (above 0) of `item` came out of `from`, which holds `left` of it now: how many were
    /// the guest's own. The host is to be asked for the rest if `ask`.
    pub fn take(&mut self, from: FormId, item: FormId, n: i32, left: i32, ask: bool) -> i32 {
        let was = self.count(from, item);
        let rest = was.saturating_sub(n);
        let now = if rest >= 0 {
            rest.min(left.max(0))
        } else if ask {
            rest
        } else {
            was.min(0)
        };
        self.set(from, item, now);
        was.clamp(0, n)
    }

    /// How many of `item` in `of` are the guest's own.
    pub fn own(&self, of: FormId, item: FormId) -> i32 {
        self.count(of, item).max(0)
    }

    /// The containers the host is to be asked for something from.
    pub fn asking(&self) -> Vec<FormId> {
        self.0.iter().filter(|(_, c)| c.values().any(|n| *n < 0)).map(|(r, _)| *r).collect()
    }

    /// What the host is to be asked for from `of` (item, count above 0).
    pub fn asks(&self, of: FormId) -> Vec<(FormId, i32)> {
        self.0.get(&of).into_iter().flatten().filter(|(_, n)| **n < 0).map(|(i, n)| (*i, n.saturating_neg())).collect()
    }

    /// The host has been asked for what was taken from `of`.
    pub fn asked(&mut self, of: FormId) {
        if let Some(c) = self.0.get_mut(&of) {
            c.retain(|_, n| *n > 0);
            if c.is_empty() {
                self.0.remove(&of);
            }
        }
    }

    /// The host has been told of everything in `of`, the guest's own included: it is the
    /// host's to give now.
    pub fn told(&mut self, of: FormId) {
        self.0.remove(&of);
    }
}

impl Game<'_> {
    fn coop_acts_on(&self, r: FormId) -> bool {
        // References made at run time have another number in each game.
        self.coop_guest && r != FormId::PLAYER_REF && r.0 >> 24 != 0xFF && crate::live_reads::distance_between(self, FormId::PLAYER_REF, r).is_some_and(|d| d <= REACH)
    }

    /// `ctx`'s script unlocked `reference`, which was locked (module notes).
    pub(crate) fn note_script_unlock(&mut self, ctx: &Ctx, reference: FormId, terminal: bool) {
        if ctx.inst.is_none() && ctx.quest.is_none() && self.coop_acts_on(reference) {
            let act = ScriptAct::Unlocked { reference, terminal };
            // Once, however often a script does it before its turn to be told comes.
            if !self.coop_script_acts.contains(&act) {
                self.coop_script_acts.push(act);
            }
        }
    }

    /// `ctx`'s script activated `reference` for `actor`; `before` is its lock as it was then
    /// (module notes).
    pub(crate) fn note_script_use(&mut self, ctx: &Ctx, actor: FormId, reference: FormId, before: Option<fnv_sim::world::LockState>) {
        if actor != FormId::PLAYER_REF || ctx.inst.is_some() || ctx.quest.is_some() || !self.coop_acts_on(reference) {
            return;
        }
        let kind = crate::functions::base_of(self, reference).and_then(|b| self.data.sig(b));
        if !matches!(kind.as_ref(), Some(b"DOOR" | b"CONT")) || self.world.lock_of(reference).is_some_and(|l| l.locked) {
            return;
        }
        let carried = |k: &FormId| self.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|inv| inv.count(*k) > 0);
        let key = before.filter(|l| l.locked).and_then(|l| l.key).filter(carried);
        self.coop_script_acts.push(ScriptAct::Used { reference, key });
    }

    /// A script moved `count` of `item` from `from` to `to`; the host is asked for what it took
    /// for the player that was not the guest's own (module notes).
    pub fn note_script_take(&mut self, from: FormId, to: FormId, item: FormId, count: i32) {
        self.note_script_moved(from, to, item, count, true);
    }

    /// As [`Game::note_script_take`], for a move the host is never asked about: only what is
    /// the guest's own is counted.
    pub fn note_script_move(&mut self, from: FormId, to: FormId, item: FormId, count: i32) {
        self.note_script_moved(from, to, item, count, false);
    }

    fn note_script_moved(&mut self, from: FormId, to: FormId, item: FormId, count: i32, ask: bool) {
        if !self.coop_guest || count <= 0 || from == to || crate::ext_state::nvse_data::is_clone_alias(item) {
            return;
        }
        let own = if from == FormId::PLAYER_REF {
            count
        } else {
            let ask = ask && to == FormId::PLAYER_REF && self.coop_takes_from(from);
            let left = self.world.peek(from).and_then(|s| s.inventory.as_ref()).map_or(0, |inv| inv.count(item));
            self.coop_script_stock.take(from, item, count, left, ask)
        };
        if to != FormId::PLAYER_REF && own > 0 {
            self.coop_script_stock.put(to, item, own);
        }
    }

    /// Whether the host is asked for what a script takes from `from`: a body, or a container
    /// that stands where its plugin places it.
    fn coop_takes_from(&self, from: FormId) -> bool {
        if !self.coop_acts_on(from) {
            return false;
        }
        let container = crate::functions::base_of(self, from).is_some_and(|b| self.data.sig(b) == Some(*b"CONT"));
        (container && !self.coop_moved_away(from)) || self.is_dead(from) || self.starts_dead(from)
    }

    /// Whether `r` is out of [`REACH`] of its place in the plugins.
    fn coop_moved_away(&self, r: FormId) -> bool {
        let (Some(now), Some(placed)) = (self.world.peek(r), self.world.placed.get(r)) else { return false };
        let space = |c: Option<FormId>| c.map(|c| self.world.placed.world_of(c).unwrap_or(c));
        let far = (0..3).map(|i| (f64::from(now.pos[i]) - f64::from(placed.pos[i])).powi(2)).sum::<f64>().sqrt() > REACH;
        far || space(now.cell) != space(placed.cell)
    }

    /// A guest's: `count` of `item` was given to `holder`, or taken from it (below 0), by an
    /// event of its own ([`Game::emit`]). With its other half in the same frame it is a move
    /// (module notes).
    pub(crate) fn note_script_half(&mut self, holder: FormId, item: FormId, count: i32) {
        let mut left = count;
        let mut moves = Vec::new();
        for (other, i, n) in &mut self.coop_script_halves {
            if left == 0 {
                break;
            }
            if *i != item || *other == holder || n.signum() != -left.signum() {
                continue;
            }
            let both = left.saturating_abs().min(n.saturating_abs());
            *n -= both * n.signum();
            left -= both * left.signum();
            moves.push(if count < 0 { (holder, *other, both) } else { (*other, holder, both) });
        }
        self.coop_script_halves.retain(|h| h.2 != 0);
        if left != 0 {
            self.coop_script_halves.push((holder, item, left));
        }
        for (from, to, n) in moves {
            self.note_script_move(from, to, item, n);
        }
    }

    /// What the scripts unlocked and used since the last call. The engine calls it once a frame.
    pub fn take_coop_script_acts(&mut self) -> Vec<ScriptAct> {
        self.coop_script_halves.clear();
        std::mem::take(&mut self.coop_script_acts)
    }

    /// `acts` could not be told yet: they come first in the next [`Game::take_coop_script_acts`].
    pub fn keep_coop_script_acts(&mut self, mut acts: Vec<ScriptAct>) {
        acts.append(&mut self.coop_script_acts);
        self.coop_script_acts = acts;
    }

    /// What the scripts unlocked that the host has not been told of yet: it would refuse a take
    /// from there.
    pub fn coop_script_unlocks(&self) -> Vec<FormId> {
        let unlocked = |a: &ScriptAct| match *a {
            ScriptAct::Unlocked { reference, .. } | ScriptAct::Used { reference, key: Some(_) } => Some(reference),
            ScriptAct::Used { .. } => None,
        };
        self.coop_script_acts.iter().filter_map(unlocked).collect()
    }
}
