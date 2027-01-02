//! Co-op: shared loot on the game's inventories (`nvf_coop::loot` holds the messages and the
//! host's arbitration; the host's lobby row `shared-loot`, `nvf_play::lobby_settings`, decides
//! whether it runs: the host's own row, and a guest's copy of what the host sent).
//!
//! **The host** keeps no copy of its own: its containers and bodies are the one copy. A guest's
//! open of a container or a dead body, and each request on it, is checked against the host's
//! world first (`checks::loot`: loaded, a container not locked or an actor that is dead, in the
//! guest's space within reach), then decided by `nvf_coop::loot::Shared` against what the
//! container holds right now ([`Inventories`]). What the host's own player (or a script) takes
//! goes to the guests looking at it by a sweep each frame. Switched off, opens are ignored and outstanding
//! requests are refused so the guest can settle its inventory.
//!
//! **A guest** opens its container menu on its own copy at once, and `nvf_coop::loot::Guest`
//! keeps what the host confirmed, what it asked for since and what its copy shows. Each frame
//! the copy of every open container is read, and what changed since the last read is the
//! player's take or put: it goes to the host as a request. The host's words (the contents on
//! open, the answer to a request, what the others did) become fixes of the guest's copies, and
//! the open menu is listed again. A take the host refuses is taken out of the guest's pockets
//! again, as a pickup of a dropped item is (`Loose::Refused`).
//!
//! **A body's worn items.** The host's look of an actor dresses a guest's copy of it
//! (`World::wear_as`, which adds a worn item the copy lacks): that is not a put. A guest's
//! apply of a look to a container it has open first reads what the player did, then dresses,
//! then takes the copy as it is ([`flush`], [`resync`]).
//!
//! **What a guest's scripts move.** What they put into a container is the guest's own and the
//! host is not told ([`ScriptStock`], `fnv_game::coop_script_acts`). The copy is therefore read
//! without it ([`shown_items`]): putting it in, leaving it there and taking it back is no move
//! of the player's. Only once the container's menu is open and the host's contents come does
//! the guest's own go to the host, as a put: from then on the host's copy has it. An open the
//! host refuses leaves it where it is. What scripts took beyond it is asked for
//! ([`script_takes`]), no faster than the host listens ([`LOOT_SEND`]).
//!
//! Not a game's own business: nothing here runs without a lobby, and a game with the switch
//! off (the host's word for a guest) only settles earlier requests. What the original's scripts see of a
//! guest's take (an OnRemove, a theft's crime) is the guest's own game's as before; the host's
//! world applies the move as a plain add and remove (no scripts), so a host with a script on
//! the container is not told of a guest's take.

use nvf_play::sim::RefNames as _;
use super::*;
use fnv_game::coop_script_acts::ScriptStock;
use fnv_game::ext_state::nvse_data::is_clone_alias;
use nvf_coop::guard::Rate;
use nvf_coop::loot::{self as wire, Fix, Holder, Loot, Out};
use nvf_play::menu::model::Mode;
use nvf_play::menu::ActiveMenu;
use nvf_play::lobby_settings::LobbySettings;

/// What this game keeps of shared loot (`replication::Repl::loot`).
#[derive(Default)]
pub(super) struct State {
    /// The host's: which guests look at what, and what they were told.
    pub shared: wire::Shared,
    /// A guest's: what the host confirmed and what it asked for.
    pub guest: wire::Guest,
    /// Takes and puts applied by the host, and refused (both whole: a move applied in part
    /// counts in the first).
    applied: u64,
    refused: u64,
    /// A guest's: what [`flush`] asked to take from, until [`tick`] notes it (kept by a
    /// reset: the requests went out).
    flushed: BTreeSet<u32>,
    /// A guest's: the shared-loot messages it sent lately.
    pace: Pace,
}

/// How fast a guest sends what its scripts took [design: the host's guard takes 20 messages at
/// once and 10 a second (`nvf_coop::guard::default_rate`) and drops the rest without an answer.
/// This leaves room for the player's own menus and for messages that arrive bunched].
pub(super) const LOOT_SEND: Rate = Rate { burst: 12.0, per_sec: 7.5 };
/// The same for what its scripts unlock [design: the guard takes 4 at once and 2 a second].
pub(super) const UNLOCK_SEND: Rate = Rate { burst: 2.0, per_sec: 1.5 };

/// The messages of one kind a guest sent lately.
#[derive(Default)]
pub(super) struct Pace {
    spent: f32,
    at: f32,
}

impl Pace {
    /// How many more may go `now` (seconds) within `rate`.
    pub fn room(&mut self, rate: Rate, now: f32) -> f32 {
        self.spent = (self.spent - (now - self.at).max(0.0) * rate.per_sec).max(0.0);
        self.at = now;
        rate.burst - self.spent
    }

    /// `n` were sent.
    pub fn spend(&mut self, n: usize) {
        self.spent += n as f32;
    }
}

impl State {
    /// Forget the guests' views when the stream ends or starts again.
    pub fn reset(&mut self) {
        self.shared = wire::Shared::default();
        self.guest.clear();
    }

    /// A guest's stream to the host starts again (`guest` left or came back): the host forgets
    /// what it looks at (the guest opens again, and is told what the host holds then).
    pub fn stream_restarted(&mut self, guest: u8) {
        self.shared.forget(guest);
    }

    /// A guest's: the host's stream starts again: what was open is asked for anew when the
    /// menu is next up.
    pub fn host_restarted(&mut self) {
        self.guest.clear();
    }

    /// Whether this guest has `reference` open.
    pub fn watching(&self, reference: u32) -> bool {
        self.guest.open_ones().any(|r| r == reference)
    }
}

/// The host's inventories as the arbiter's [`Holder`].
struct Inventories<'a>(&'a mut fnv_sim::World<'static>);

impl Holder for Inventories<'_> {
    fn items(&mut self, reference: u32) -> Option<BTreeMap<u32, i32>> {
        let rf = FormId(reference);
        // A reference nobody has touched has no state yet: made as the plugins place it.
        if self.0.peek(rf).is_none() && self.0.get(rf).is_err() {
            return None;
        }
        let s = self.0.peek(rf).filter(|s| !s.deleted())?;
        s.inventory.as_ref().map(|inv| inv.free_iter().filter(|&(b, n)| n > 0 && !is_clone_alias(b)).map(|(b, n)| (b.0, n)).collect())
    }

    fn take(&mut self, reference: u32, base: u32, n: i32) -> i32 {
        self.0.remove_item(FormId(reference), FormId(base), n).unwrap_or(0)
    }

    fn put(&mut self, reference: u32, base: u32, n: i32) -> i32 {
        self.0.add_item(FormId(reference), FormId(base), n).map_or(0, |added| added.iter().map(|&(_, c)| c).sum())
    }
}

/// What this game's copy of `reference` holds, by item.
fn local_items(world: &mut fnv_sim::World<'static>, reference: u32) -> BTreeMap<u32, i32> {
    Inventories(world).items(reference).unwrap_or_default()
}

/// What a guest's copy of `reference` holds but for what its scripts put there, which the host
/// does not know of (module notes).
fn shown_items(world: &mut fnv_sim::World<'static>, stock: &ScriptStock, reference: u32) -> BTreeMap<u32, i32> {
    let mut items = local_items(world, reference);
    items.retain(|&item, n| {
        *n -= stock.own(FormId(reference), FormId(item));
        *n > 0
    });
    items
}

/// Whether the shared-loot row is on for this game: the host's own row, and for a guest what
/// the host sent (its defaults before the host's first word: off).
pub(super) fn is_on(lobby: Option<&LobbySettings>) -> bool {
    lobby.is_some_and(|l| l.on(KEY))
}

/// The lobby row (`nvf_play::lobby_settings`).
pub(super) const KEY: &str = "shared-loot";

/// Every frame, after replication: the host decides what the guests asked, a guest follows
/// the host and asks for what its player did (module notes). `picked` is what this game's
/// player picked up this frame ([`nvf_play::RefChanged`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn tick(
    mut coop: ResMut<Coop>,
    sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut active: Option<ResMut<ActiveMenu>>,
    lobby: Option<Res<LobbySettings>>,
    mut picked: MessageReader<nvf_play::RefChanged>,
    mut taken: MessageReader<nvf_play::crime::ItemsTaken>,
    mut history: Option<ResMut<nvf_play::save::GuestLoot>>,
    time: Res<Time>,
) {
    let coop = &mut *coop;
    // Replication may already have heard "off". Do not submit this frame's
    // moves against the previous row. The opposite switch still finishes the
    // private receipts below before lobby sync.
    let heard = coop.host_lobby.as_ref().and_then(|rows| rows.iter().rev().find(|(k, _)| k == KEY)).map(|(_, v)| v.as_str());
    let on = is_on(lobby.as_deref()) && !(coop.is_guest() && heard == Some("0"));
    // The replication reads this for the world's items (`Repl::shared_items`).
    coop.repl.shared_items = on && coop.link.is_some();
    let picks: Vec<u32> = picked.read().filter(|c| c.taker == Some(FormId::PLAYER_REF.0) && !c.restored && !c.bought).map(|c| c.form_id).collect();
    // Save only receipts already visible to this reader when the host turns
    // sharing on. Keep this boundary by reference, as for submitted pickups.
    if !on && (!picks.is_empty() || !taken.is_empty()) && heard == Some("1") {
        if let Some(loot) = history.as_deref_mut() {
            loot.closing_pickups(picks.iter().copied().chain(taken.read().map(|t| t.container.0)));
        }
    }
    taken.clear();
    for reference in std::mem::take(&mut coop.repl.loot.flushed) {
        if let Some(loot) = history.as_deref_mut() {
            loot.submitted_pickup(reference);
        }
    }
    // Not shared: each player has what its scripts took, and it is not asked for later.
    if !(on && coop.link.is_some()) {
        let asking = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| rt.game.coop_script_stock.asking()).unwrap_or_default();
        for from in asking {
            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                rt.game.coop_script_stock.asked(from);
            }
        }
    }
    let Some(link) = coop.link.as_ref() else {
        if !coop.repl.loot_in.is_empty() {
            coop.repl.loot_in.clear();
        }
        coop.repl.loot.reset();
        return;
    };
    let Some(mut sim) = sim else { return };
    let inbox = std::mem::take(&mut coop.repl.loot_in);
    if link.is_host() {
        let guests: Vec<(u8, Place, [f32; 3])> = coop.peers.iter().filter(|(_, p)| !p.lost).filter_map(|(&id, p)| p.samples.back().map(|(_, s)| (id, s.place, s.feet))).collect();
        let dead = |x: FormId| script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_dead(x) || rt.game.starts_dead(x));
        host_tick(link, &mut coop.repl.loot, &mut coop.checks, &guests, &mut sim, active.as_deref_mut(), &dead, on, inbox, time.elapsed_secs());
    } else {
        // Private history must never claim a take we submitted to the host, whichever read
        // of the container reported it.
        let mut said = 0;
        let mut tell_host = |l: Loot| {
            said += 1;
            if let (Some(reference), Some(loot)) = (taken_from(&l), history.as_deref_mut()) {
                loot.submitted_pickup(reference);
            }
            send(link, None, &l);
        };
        let mut none = ScriptStock::default();
        let (stock, locked) = match script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            Some(rt) => {
                let locked = rt.game.coop_script_unlocks();
                (&mut rt.game.coop_script_stock, locked)
            }
            None => (&mut none, Vec::new()),
        };
        if on {
            for l in script_takes(&mut coop.repl.loot, &mut sim, stock, &locked, time.elapsed_secs()) {
                tell_host(l);
            }
        }
        guest_tick(tell_host, &mut coop.repl.loot, &mut sim, stock, active.as_deref_mut(), on, inbox);
        coop.repl.loot.pace.spend(said);
        if on {
            ask_for_pickups(link, &mut coop.repl, &mut sim, &picks, time.elapsed_secs(), history);
        }
    }
}

fn send(link: &Link, to: Option<u8>, l: &Loot) {
    // A full stream refuses it; the stream starts again and the guest opens again.
    let _ = link.send_reliable(to, wire::pack_loot(l));
}

/// The container a guest's request takes something out of.
fn taken_from(l: &Loot) -> Option<u32> {
    match l {
        Loot::Request { reference, moves } if moves.iter().any(|&(_, n)| n < 0) => Some(*reference),
        _ => None,
    }
}

/// A guest, shared loot on: each item of the world its own player picked up this frame is
/// held out of its inventory until the host answers and sent as a request
/// ([`nvf_coop::repl::Loose::Took`]); the host grants it (`Loose::Granted`) and deletes
/// it for everyone, or refuses (`Loose::Refused`) and the held units are dropped. A
/// player's dropped item has its own path (`replication::guest_drops`), and a pickup the
/// host's word caused is not asked twice.
fn take_world_picks(r: &mut replication::Repl, sim: &mut nvf_play::sim::SimState, picks: &[u32], now: f32) -> Vec<u32> {
    let mut ask = Vec::new();
    for &k in picks {
        let rf = FormId(k);
        let Some((base, extra, count, player_drop)) = sim.world.peek(rf).map(|s| (s.base, s.extra, s.count, s.player_drop)) else { continue };
        if player_drop || is_clone_alias(base) || sim.forms.item(base).is_none() || r.shared.contains_key(&k) || r.held.contains_key(&k) {
            continue;
        }
        r.loose += 1;
        if let Some(held) = replication::hold_pickup(sim, base, &extra, count, now) {
            r.held.insert(k, held);
        }
        info!("replication: this player took {} {k:#010X} from the world: asked of the host (shared loot)", sim.ref_name(None, k).as_deref().unwrap_or("?"));
        ask.push(k);
    }
    ask
}

fn ask_for_pickups(link: &Link, r: &mut replication::Repl, sim: &mut nvf_play::sim::SimState, picks: &[u32], now: f32, mut history: Option<ResMut<nvf_play::save::GuestLoot>>) {
    for k in take_world_picks(r, sim, picks, now) {
        if let Some(loot) = history.as_deref_mut() {
            loot.submitted_pickup(k);
        }
        // A full stream refuses it; the stream starts again and resends the whole state.
        let _ = link.send_reliable(None, nvf_coop::repl::pack_loose(&nvf_coop::repl::Loose::Took { reference: k }));
    }
}

/// The host: what the guests asked, and what its own play changed.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn host_tick(link: &Link, st: &mut State, checks: &mut checks::HostChecks, guests: &[(u8, Place, [f32; 3])], sim: &mut nvf_play::sim::SimState, active: Option<&mut ActiveMenu>, dead: &dyn Fn(FormId) -> bool, on: bool, inbox: Vec<(u8, Loot)>, now: f32) {
    for (to, l) in host_decide(st, checks, guests, sim, active, dead, on, inbox, now) {
        send(link, Some(to), &l);
    }
}

/// What the host answers and tells the guests, decided against its world (no sending).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn host_decide(st: &mut State, checks: &mut checks::HostChecks, guests: &[(u8, Place, [f32; 3])], sim: &mut nvf_play::sim::SimState, mut active: Option<&mut ActiveMenu>, dead: &dyn Fn(FormId) -> bool, on: bool, inbox: Vec<(u8, Loot)>, now: f32) -> Vec<Out> {
    if !on {
        // A request sent before the guest heard "off" still needs an answer.
        // Refuse it without reading or changing the host's inventory.
        if st.shared.watched().next().is_some() {
            st.shared = wire::Shared::default();
        }
        let mut out = Vec::new();
        for (id, l) in inbox {
            if let Loot::Request { reference, moves } = l {
                out.extend(st.shared.refuse(id, reference, &moves));
            }
        }
        return out;
    }
    let forms = sim.forms;
    let is_item = |b: u32| !is_clone_alias(FormId(b)) && forms.item(FormId(b)).is_some();
    let mut out: Vec<Out> = Vec::new();
    // The containers a guest's request changed: the host's own open menu lists them again.
    let mut changed: Vec<u32> = Vec::new();
    for (id, l) in inbox {
        let guest = guests.iter().find(|g| g.0 == id).map(|&(_, place, feet)| checks::Guest { space: super::space_of(place), feet });
        match l {
            Loot::Open { reference } => {
                let verdict = match &guest {
                    Some(g) => checks::loot(&checks::SimWorld { sim, combat: None, phys: None }, g, reference, dead(FormId(reference))),
                    None => Err(checks::why::LOOT_TARGET),
                };
                match verdict {
                    Ok(()) => {
                        out.extend(st.shared.open(&mut Inventories(&mut sim.world), id, reference));
                        info!("replication: player {} looks into {} {reference:#010X}: it sees the host's contents", id + 1, sim.ref_name(None, reference).as_deref().unwrap_or("?"));
                    }
                    Err(why) => {
                        super::refused_by(checks, id, why, now);
                        out.extend(st.shared.refuse_open(id, reference));
                    }
                }
            }
            Loot::Close { reference } => st.shared.close(id, reference),
            Loot::Request { reference, moves } => {
                let verdict = match &guest {
                    Some(g) => checks::loot(&checks::SimWorld { sim, combat: None, phys: None }, g, reference, dead(FormId(reference))),
                    None => Err(checks::why::LOOT_TARGET),
                };
                let answer = match verdict {
                    Ok(()) => st.shared.request(&mut Inventories(&mut sim.world), id, reference, &moves, is_item),
                    Err(why) => {
                        super::refused_by(checks, id, why, now);
                        st.shared.refuse(id, reference, &moves)
                    }
                };
                note_moves(st, sim, id, reference, &answer);
                if answer.iter().any(|(_, l)| matches!(l, Loot::Result { moves, .. } if moves.iter().any(|m| m.2 != 0))) && !changed.contains(&reference) {
                    changed.push(reference);
                }
                out.extend(answer);
            }
            // The host's own messages: a guest's are dropped before they get here.
            Loot::Stock { .. } | Loot::Result { .. } | Loot::Delta { .. } | Loot::Refused { .. } => {}
        }
    }
    for reference in changed {
        if let Some(m) = active.as_deref_mut().and_then(|a| a.0.as_mut()).filter(|m| m.mode == Mode::Container(FormId(reference))) {
            if let Err(e) = m.refresh(&mut sim.world) {
                warn!("replication: the open container {reference:#010X} cannot be listed again: {e}");
            }
        }
    }
    // What the host's own play (or a script) took or put since the guests were last told.
    out.extend(st.shared.sweep(&mut Inventories(&mut sim.world)));
    out
}

/// Count and log what a request came to.
fn note_moves(st: &mut State, sim: &nvf_play::sim::SimState, id: u8, reference: u32, answer: &[Out]) {
    for (to, l) in answer {
        let Loot::Result { moves, .. } = l else { continue };
        if *to != id {
            continue;
        }
        for &(base, asked, applied) in moves {
            let what = sim.name(FormId(base));
            let what = what.as_deref().unwrap_or("?");
            let from = sim.ref_name(None, reference);
            let from = from.as_deref().unwrap_or("?");
            let verb = if asked < 0 { "took" } else { "put" };
            if applied == 0 {
                st.refused += 1;
                info!("replication: player {} {verb} {what} x{} {} {from} {reference:#010X}: refused ({})", id + 1, asked.abs(), if asked < 0 { "from" } else { "into" }, if asked < 0 { "gone, or not there" } else { "not accepted" });
            } else {
                st.applied += 1;
                info!("replication: player {} {verb} {what} x{} {} {from} {reference:#010X}{}", id + 1, applied.abs(), if asked < 0 { "from" } else { "into" }, if applied == asked { String::new() } else { format!(" (asked {})", asked.abs()) });
            }
        }
    }
}

/// Apply guest-side container/player fixes to `sim.world` and refresh an open container menu.
fn apply_fixes(st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &ScriptStock, mut active: Option<&mut ActiveMenu>, fixes: &[Fix]) {
    if fixes.is_empty() {
        return;
    }
    let mut touched: Vec<u32> = Vec::new();
    for f in fixes {
        match *f {
            Fix::Container { base, .. } | Fix::Player { base, .. } if is_clone_alias(FormId(base)) => continue,
            Fix::Container { reference, base, to } => {
                let (rf, b) = (FormId(reference), FormId(base));
                let have = sim.world.item_count(rf, b).unwrap_or(0);
                // `to` counts as [`shown_items`] does: the guest's own stays beside it.
                let to = to + stock.own(rf, b).min(have);
                if to > have {
                    let _ = sim.world.add_item(rf, b, to - have);
                } else if to < have {
                    let _ = sim.world.remove_item(rf, b, have - to);
                }
                if !touched.contains(&reference) {
                    touched.push(reference);
                }
            }
            Fix::Player { base, delta } => {
                let b = FormId(base);
                if delta > 0 {
                    let _ = sim.world.add_item(FormId::PLAYER_REF, b, delta);
                } else if delta < 0 {
                    let back = give_back(&mut sim.world, b, -delta);
                    info!("replication: the host refused a take of {} x{}: {back} given back", sim.name(b).as_deref().unwrap_or("?"), -delta);
                }
            }
        }
    }
    for reference in touched {
        let local = shown_items(&mut sim.world, stock, reference);
        st.guest.wrote(reference, &local);
        if let Some(m) = active.as_deref_mut().and_then(|a| a.0.as_mut()).filter(|m| m.mode == Mode::Container(FormId(reference))) {
            if let Err(e) = m.refresh(&mut sim.world) {
                warn!("replication: the open container {reference:#010X} cannot be listed again: {e}");
            }
        }
    }
}

/// Take `n` of `item` out of this player's pockets, which the host did not give it; how many
/// came out. Nothing marks the units that were taken, so the least go first [design]: unworn,
/// with the fewest mods, then in the worst condition. A better one the guest had before stays.
fn give_back(world: &mut fnv_sim::World<'static>, item: FormId, n: i32) -> i32 {
    let mut left = n;
    if let Ok(inv) = world.inventory_mut(FormId::PLAYER_REF) {
        let mut units: Vec<_> = inv.groups().filter(|(i, e, _)| *i == item && !e.equipped && !e.live).map(|(_, e, has)| (e, has)).collect();
        units.sort_by(|(a, _), (b, _)| a.mods.count_ones().cmp(&b.mods.count_ones()).then(a.condition_or_whole().total_cmp(&b.condition_or_whole())));
        for (e, has) in units {
            let out = has.min(left);
            if inv.take_exact(item, out, e) {
                left -= out;
            }
        }
    }
    // Worn ones, and the equip locks of what is gone.
    if left > 0 {
        left -= world.remove_item(FormId::PLAYER_REF, item, left).unwrap_or(0);
    }
    world.prune_equip_locks(FormId::PLAYER_REF);
    n - left
}

/// A guest: what its mods took for the player without the container menu (a loot menu of
/// their own, `RemoveItemTarget`; `fnv_game::coop_script_acts`), beyond what its scripts had put
/// there. Each container is opened as it was before the takes ([`open`]), so that
/// [`guest_reads`] sees them as the player's: asked of the host, and given back if it refuses.
/// One that is open already is read there as it is. A container waits while the host has not
/// answered the last ask on it, while its unlock (`locked`) is still to be told, and for its
/// turn ([`LOOT_SEND`]).
fn script_takes(st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &mut ScriptStock, locked: &[FormId], now: f32) -> Vec<Loot> {
    let mut room = st.pace.room(LOOT_SEND, now);
    let mut out = Vec::new();
    for from in stock.asking() {
        if st.guest.knows(from.0) || locked.contains(&from) {
            continue;
        }
        let asks = stock.asks(from);
        // The open, the close and the requests. One too big for any turn goes on a full one.
        let messages = (2 + asks.len().div_ceil(wire::MOVES_MAX)) as f32;
        if messages > room && room < LOOT_SEND.burst {
            break;
        }
        room -= messages;
        let reference = from.0;
        for (item, count) in asks {
            info!("replication: a script took {} x{count} from {} {reference:#010X} for this player: asked of the host (shared loot)", sim.name(item).as_deref().unwrap_or("?"), sim.ref_name(None, reference).as_deref().unwrap_or("?"));
        }
        out.push(open(st, sim, stock, reference));
    }
    out
}

/// A guest opens `reference`, its copy as it was before what its scripts took and the host was
/// not asked for: the next read asks for that.
fn open(st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &mut ScriptStock, reference: u32) -> Loot {
    let mut copy = shown_items(&mut sim.world, stock, reference);
    for (item, count) in stock.asks(FormId(reference)) {
        *copy.entry(item.0).or_insert(0) += count;
    }
    stock.asked(FormId(reference));
    st.guest.open(reference, copy)
}

/// A guest: the host's switch and words, what its player did at the containers it has open.
fn guest_tick(mut tell_host: impl FnMut(Loot), st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &mut ScriptStock, mut active: Option<&mut ActiveMenu>, on: bool, inbox: Vec<(u8, Loot)>) {
    if !on {
        // Close without reading private edits. Closed views keep pending asks
        // and accept only their player corrections, never new container stock.
        for reference in st.guest.open_ones().collect::<Vec<_>>() {
            let _ = st.guest.close(reference);
        }
    }
    // What scripts did to an open container this frame is read there with the player's moves.
    for reference in st.guest.open_ones().collect::<Vec<_>>() {
        if st.guest.follows(reference) {
            stock.told(FormId(reference));
        } else {
            stock.asked(FormId(reference));
        }
    }
    for (_, l) in inbox {
        // The copy is about to follow the host's: the guest's own in it goes to the host.
        if let Loot::Stock { reference, last: true, .. } = l {
            if st.watching(reference) && !st.guest.refused(reference) {
                stock.told(FormId(reference));
            }
        }
        // A fix can overwrite both the local stack and the count we compare it with.
        // Report the player's move first, even if the menu just closed.
        if let Loot::Stock { reference, last: true, .. } | Loot::Delta { reference, .. } | Loot::Result { reference, .. } = &l {
            for request in unreported_moves(st, sim, stock, *reference) {
                tell_host(request);
            }
        }
        let fixes = st.guest.hear(&l);
        apply_fixes(st, sim, stock, active.as_deref_mut(), &fixes);
    }
    if !on {
        return;
    }
    // Any refused open stays intact and read-only: revert local edits before reading/closing.
    for reference in st.guest.open_ones().collect::<Vec<_>>() {
        let local = shown_items(&mut sim.world, stock, reference);
        let revert = st.guest.revert_refused(reference, &local);
        apply_fixes(st, sim, stock, active.as_deref_mut(), &revert);
    }
    // Which container's menu is open.
    let current = active.as_deref().and_then(|a| a.0.as_ref()).and_then(|m| match m.mode {
        Mode::Container(rf) if m.steal.is_none() => Some(rf.0),
        _ => None,
    });
    for l in guest_reads(st, sim, stock, current) {
        tell_host(l);
    }
}

/// A guest's words to the host for this frame, in the order they go out: `current` is the
/// container whose menu is open (none: no container menu).
///
/// A container whose menu closed is read once more before its close is said: a Take All
/// takes the items and closes the menu in one frame, and a close said first would leave that
/// last take unread, the items in the guest's pockets and still in the host's container.
/// The host answers a request before it hears the close, and the answer is still heard
/// here after it (`nvf_coop::loot::Guest::close`).
fn guest_reads(st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &mut ScriptStock, current: Option<u32>) -> Vec<Loot> {
    let mut out = Vec::new();
    for reference in st.guest.open_ones().filter(|&r| Some(r) != current).collect::<Vec<_>>() {
        let local = shown_items(&mut sim.world, stock, reference);
        out.extend(st.guest.frame(reference, &local));
        out.extend(st.guest.close(reference));
    }
    if let Some(reference) = current.filter(|&r| !st.watching(r)) {
        let l = open(st, sim, stock, reference);
        info!("replication: this player looks into {} {reference:#010X}: the host's contents are asked for", sim.ref_name(None, reference).as_deref().unwrap_or("?"));
        out.push(l);
    }
    // What the player did since the last read.
    for reference in st.guest.open_ones().collect::<Vec<_>>() {
        let local = shown_items(&mut sim.world, stock, reference);
        out.extend(st.guest.frame(reference, &local));
    }
    out
}

/// A guest, about to dress `reference` as the host has it: what its player did at the
/// container (if it is open) goes to the host first.
pub(super) fn flush(link: &Link, st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &ScriptStock, reference: u32) {
    for l in unreported_moves(st, sim, stock, reference) {
        st.flushed.extend(taken_from(&l));
        st.pace.spend(1);
        send(link, None, &l);
    }
}

fn unreported_moves(st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &ScriptStock, reference: u32) -> Vec<Loot> {
    if !st.watching(reference) {
        return Vec::new();
    }
    let local = shown_items(&mut sim.world, stock, reference);
    st.guest.frame(reference, &local)
}

/// A guest, having dressed `reference`: the copy is taken as it is (a worn item added to it is
/// no put).
pub(super) fn resync(st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &ScriptStock, reference: u32) {
    if st.watching(reference) {
        let local = shown_items(&mut sim.world, stock, reference);
        st.guest.wrote(reference, &local);
    }
}

/// Counts for the replication readout: moves the host applied and refused.
pub(super) fn counts(st: &State) -> (u64, u64) {
    (st.applied, st.refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_is_off_without_settings_and_by_default() {
        assert!(!is_on(None));
        assert!(!is_on(Some(&LobbySettings::default())), "off until chosen");
        let mut l = LobbySettings::default();
        assert!(l.set_own(KEY, "1"));
        assert!(is_on(Some(&l)), "a host or a game in no session: its own row");
        l.set_host(Some(vec![(KEY.into(), "0".into())]));
        assert!(!is_on(Some(&l)), "a guest follows the host, not its own row");
        l.set_host(Some(vec![(KEY.into(), "1".into())]));
        assert!(is_on(Some(&l)));
        l.set_host(Some(Vec::new()));
        assert!(!is_on(Some(&l)), "before the host's word: its defaults");
    }

    use fnv_sim::forms::{ActorBase, BaseData, BaseForm, Container, Item, ItemKind};

    const CELL: u32 = 0x0010_C000;
    const CAN: u32 = 0x0010_0001;
    const NPC_BODY: u32 = 0x0010_0002;
    const ANIMAL_BODY: u32 = 0x0010_0003;
    const CAPS: u32 = 0x0000_000F;
    const STIMPAK: u32 = 0x0001_5169;

    fn base(id: u32, sig: &[u8; 4], data: BaseData) -> BaseForm {
        BaseForm { id: FormId(id), sig: *sig, edid: None, name: None, script: None, prompt: None, voice_filter: false, data }
    }

    fn item() -> BaseData {
        BaseData::Item(Item { kind: ItemKind::Misc, value: Some(1), money: None, auto_worth: None, weight: Some(0.5), slots: None, projectile: None, health: None, non_playable: false, cant_drop: false, armor_class: Default::default(), power_armor: false, armor_dr: None, armor_dt: None, weapon_damage: None, weight_mods: [0.0; 3], drawable: false, not_for_npcs: false, thrown: false, quest_item: false, icon: None, placed_count: None, teaches: None, cant_be_taken: false, modulates_voice: false, weapon_traits: None })
    }

    fn placed(id: u32, sig: &[u8; 4], base: u32, pos: [f32; 3]) -> fnv_sim::refs::PlacedRef {
        fnv_sim::refs::PlacedRef {
            id: FormId(id), sig: *sig, edid: None, base: FormId(base), cell: Some(FormId(CELL)), stored_in: None, plugin: 0, flags: 0,
            in_persistent_group: false, pos, rot: [0.0; 3], scale: None, count: None, ammo: None,
            health: None, owner: None, lock: None, teleport: None, enable_parent: None, linked: None,
            patrol_idle: None, patrol_topic: None, merchant_container: None, marker_reputation: None,
            open_by_default: false, primitive: None, activate_parents: Vec::new(), parent_activate_only: false, ignored_by_sandbox: false,
            prompt: None, radiation: None, radius: None, encounter_zone: None, level_modifier: None, map_marker: None, radio: None,
        }
    }

    /// The host's world: a container, an NPC's body and an animal's body, each holding some
    /// caps and a stimpak.
    fn host_world() -> nvf_play::sim::SimState {
        let mut forms = fnv_sim::forms::FormStore::default();
        for (id, sig, data) in [
            (CAPS, b"MISC", item()),
            (STIMPAK, b"ALCH", item()),
            (0x0020_0001, b"CONT", BaseData::Container(Container { respawns: false, entries: Vec::new() })),
            (0x0020_0002, b"NPC_", BaseData::Actor(ActorBase { entries: Vec::new(), attributes: None })),
            (0x0020_0003, b"CREA", BaseData::Actor(ActorBase { entries: Vec::new(), attributes: None })),
        ] {
            forms.bases.insert(FormId(id), base(id, sig, data));
            forms.sigs.insert(FormId(id), *sig);
        }
        let mut refs = fnv_sim::RefTable::default();
        for p in [placed(CAN, b"REFR", 0x0020_0001, [100.0, 0.0, 0.0]), placed(NPC_BODY, b"ACHR", 0x0020_0002, [150.0, 0.0, 0.0]), placed(ANIMAL_BODY, b"ACRE", 0x0020_0003, [200.0, 0.0, 0.0])] {
            refs.refs.insert(p.id, p);
        }
        let (forms, refs) = (Box::leak(Box::new(forms)), Box::leak(Box::new(refs)));
        let mut sim = nvf_play::sim::SimState { forms, refs, world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()) };
        for r in [CAN, NPC_BODY, ANIMAL_BODY] {
            sim.world.add_item(FormId(r), FormId(CAPS), 100).unwrap();
            sim.world.add_item(FormId(r), FormId(STIMPAK), 2).unwrap();
        }
        sim
    }

    #[test]
    fn shared_loot_leaves_temporary_items_in_their_own_game() {
        let mut sim = host_world();
        let alias = 0x00FE_0018;
        sim.forms.upsert_runtime_base(base(FormId::PLAYER_BASE.0, b"NPC_", BaseData::Actor(ActorBase { entries: Vec::new(), attributes: None })));
        sim.forms.upsert_runtime_base(base(alias, b"MISC", item()));
        sim.world.add_item(FormId(CAN), FormId(alias), 1).unwrap();
        assert!(!local_items(&mut sim.world, CAN).contains_key(&alias));
        apply_fixes(&mut State::default(), &mut sim, &ScriptStock::default(), None, &[
            Fix::Container { reference: CAN, base: alias, to: 3 },
            Fix::Player { base: alias, delta: 2 },
        ]);
        assert_eq!(sim.world.item_count(FormId(CAN), FormId(alias)).unwrap(), 1);
        assert_eq!(sim.world.item_count(FormId::PLAYER_REF, FormId(alias)).unwrap(), 0);
    }

    fn held(sim: &mut nvf_play::sim::SimState, r: u32) -> BTreeMap<u32, i32> {
        local_items(&mut sim.world, r)
    }

    /// What the host does with `inbox` (guest id, message) with the guests standing at the origin.
    fn decide(st: &mut State, sim: &mut nvf_play::sim::SimState, on: bool, inbox: Vec<(u8, Loot)>) -> Vec<Out> {
        let place = Place::Interior(CELL);
        let guests = [(0u8, place, [0.0; 3]), (1, place, [0.0; 3])];
        let dead = |x: FormId| x.0 == NPC_BODY || x.0 == ANIMAL_BODY;
        host_decide(st, &mut checks::HostChecks::default(), &guests, sim, None, &dead, on, inbox, 0.0)
    }

    fn results_to(out: &[Out], guest: u8) -> Vec<(u32, i32, i32)> {
        out.iter().filter_map(|(g, l)| match l { Loot::Result { moves, .. } if *g == guest => Some(moves.clone()), _ => None }).flatten().collect()
    }

    fn deltas_to(out: &[Out], guest: u8) -> Vec<(u32, i32)> {
        out.iter().filter_map(|(g, l)| match l { Loot::Delta { moves, .. } if *g == guest => Some(moves.clone()), _ => None }).flatten().collect()
    }

    /// Shared loot on, each kind of holder (a container, an NPC's body, an animal's body): a
    /// guest opening it is told the host's contents, what one takes is gone for the other, what
    /// one puts in is there for the other.
    #[test]
    fn on_a_container_a_body_and_an_animal_are_one_copy_for_every_player() {
        for holder in [CAN, NPC_BODY, ANIMAL_BODY] {
            let mut sim = host_world();
            let mut st = State::default();
            let out = decide(&mut st, &mut sim, true, vec![(0, Loot::Open { reference: holder }), (1, Loot::Open { reference: holder })]);
            let stock = |g: u8| out.iter().rev().find_map(|(to, l)| match l { Loot::Stock { items, .. } if *to == g => Some(items.clone()), _ => None });
            assert_eq!(stock(0), Some(vec![(CAPS, 100), (STIMPAK, 2)]), "{holder:#x}: the host's contents");
            assert_eq!(stock(1), Some(vec![(CAPS, 100), (STIMPAK, 2)]));
            // Guest 0 takes 60 caps and a stimpak: the host's copy holds the rest, guest 1 is told.
            let out = decide(&mut st, &mut sim, true, vec![(0, Loot::Request { reference: holder, moves: vec![(CAPS, -60), (STIMPAK, -1)] })]);
            assert_eq!(results_to(&out, 0), vec![(CAPS, -60, -60), (STIMPAK, -1, -1)], "{holder:#x}");
            assert_eq!(held(&mut sim, holder), BTreeMap::from([(CAPS, 40), (STIMPAK, 1)]));
            assert_eq!(deltas_to(&out, 1), vec![(CAPS, -60), (STIMPAK, -1)], "the other player's open menu follows");
            // Guest 1 asks for 60 more caps: only 40 are left, it gets those, and the host's copy is empty of them.
            let out = decide(&mut st, &mut sim, true, vec![(1, Loot::Request { reference: holder, moves: vec![(CAPS, -60)] })]);
            assert_eq!(results_to(&out, 1), vec![(CAPS, -60, -40)], "applied for what was there");
            assert_eq!(held(&mut sim, holder).get(&CAPS), None);
            // Guest 1 puts a stimpak in: it is there for guest 0, and the host's copy has it.
            let out = decide(&mut st, &mut sim, true, vec![(1, Loot::Request { reference: holder, moves: vec![(STIMPAK, 1)] })]);
            assert_eq!(results_to(&out, 1), vec![(STIMPAK, 1, 1)]);
            assert!(deltas_to(&out, 0).contains(&(STIMPAK, 1)), "guest 0 sees the put");
            assert_eq!(held(&mut sim, holder).get(&STIMPAK), Some(&2));
        }
    }

    /// Two players taking the last item: the first request gets it, the second is applied for
    /// nothing (its own game gives the item back).
    #[test]
    fn two_players_taking_the_last_item_one_gets_it() {
        let mut sim = host_world();
        let mut st = State::default();
        decide(&mut st, &mut sim, true, vec![(0, Loot::Open { reference: CAN }), (1, Loot::Open { reference: CAN })]);
        let out = decide(&mut st, &mut sim, true, vec![(0, Loot::Request { reference: CAN, moves: vec![(CAPS, -100)] }), (1, Loot::Request { reference: CAN, moves: vec![(CAPS, -100)] })]);
        assert_eq!(results_to(&out, 0), vec![(CAPS, -100, -100)]);
        assert_eq!(results_to(&out, 1), vec![(CAPS, -100, 0)], "gone: refused for the second");
        assert_eq!(held(&mut sim, CAN).get(&CAPS), None, "nothing doubled, nothing lost");
    }

    /// Off: opens are ignored and in-flight moves refused without changing the host.
    #[test]
    fn off_nothing_is_shared_and_outstanding_requests_are_refused() {
        let mut sim = host_world();
        let mut st = State::default();
        let out = decide(&mut st, &mut sim, false, vec![(0, Loot::Open { reference: CAN }), (0, Loot::Request { reference: CAN, moves: vec![(CAPS, -100)] })]);
        assert_eq!(out, vec![(0, Loot::Result { reference: CAN, moves: vec![(CAPS, -100, 0)] })]);
        assert_eq!(held(&mut sim, CAN).get(&CAPS), Some(&100));
        assert!(st.shared.watched().next().is_none());
        // On, then off again: the views end.
        decide(&mut st, &mut sim, true, vec![(0, Loot::Open { reference: CAN })]);
        assert!(st.shared.watched().next().is_some());
        decide(&mut st, &mut sim, false, vec![]);
        assert!(st.shared.watched().next().is_none());
    }

    /// What the host's world allows: a locked container, a living NPC, a guest out of reach.
    #[test]
    fn the_host_refuses_what_is_not_lootable_or_not_in_reach() {
        let mut sim = host_world();
        sim.world.get(FormId(NPC_BODY)).unwrap();
        let mut st = State::default();
        // A living NPC: the host's world says it is not dead (the `dead` test aid names the two bodies).
        let place = Place::Interior(CELL);
        let mut checks = checks::HostChecks::default();
        let alive = |_: FormId| false;
        let out = host_decide(&mut st, &mut checks, &[(0, place, [0.0; 3])], &mut sim, None, &alive, true, vec![(0, Loot::Request { reference: NPC_BODY, moves: vec![(CAPS, -10)] })], 0.0);
        assert_eq!(results_to(&out, 0), vec![(CAPS, -10, 0)], "a living NPC is not looted");
        assert_eq!(held(&mut sim, NPC_BODY).get(&CAPS), Some(&100));
        // Out of reach.
        let far = [(0u8, place, [5000.0, 0.0, 0.0])];
        let dead = |_: FormId| true;
        let out = host_decide(&mut st, &mut checks, &far, &mut sim, None, &dead, true, vec![(0, Loot::Request { reference: CAN, moves: vec![(CAPS, -10)] })], 0.0);
        assert_eq!(results_to(&out, 0), vec![(CAPS, -10, 0)], "out of reach");
        assert_eq!(held(&mut sim, CAN).get(&CAPS), Some(&100));
        assert!(!checks.refused.is_empty(), "the refusals are counted");
    }

    /// The host's own player taking from a container reaches the guest looking at it.
    #[test]
    fn what_the_hosts_own_player_takes_reaches_the_guest_looking() {
        let mut sim = host_world();
        let mut st = State::default();
        decide(&mut st, &mut sim, true, vec![(0, Loot::Open { reference: CAN })]);
        sim.world.remove_item(FormId(CAN), FormId(CAPS), 30).unwrap();
        let out = decide(&mut st, &mut sim, true, vec![]);
        assert_eq!(deltas_to(&out, 0), vec![(CAPS, -30)]);
    }

    #[test]
    fn a_local_take_reaches_the_host_before_stock_or_a_large_delta_can_erase_it() {
        use nvf_play::menu::model::MenuModel;

        for before_stock in [false, true] {
            let (mut host, mut guest) = (host_world(), host_world());
            let (mut host_st, mut guest_st) = (State::default(), State::default());
            let (can, item, player) = (FormId(CAN), FormId(CAPS), FormId::PLAYER_REF);
            for sim in [&mut host, &mut guest] {
                sim.forms.upsert_runtime_base(base(FormId::PLAYER_BASE.0, b"NPC_", BaseData::Actor(ActorBase { entries: Vec::new(), attributes: None })));
                sim.world.add_item(can, item, 69_900).unwrap();
            }
            let mut menu = ActiveMenu(Some(MenuModel::open_container(&mut guest.world, can).unwrap()));
            let mut sent = Vec::new();
            guest_tick(|l| sent.push((0, l)), &mut guest_st, &mut guest, &mut ScriptStock::default(), Some(&mut menu), true, vec![]);
            assert_eq!(sent, vec![(0, Loot::Open { reference: CAN })]);
            if !before_stock {
                let stock = decide(&mut host_st, &mut host, true, std::mem::take(&mut sent));
                guest_tick(|_| panic!("the copies agree"), &mut guest_st, &mut guest, &mut ScriptStock::default(), Some(&mut menu), true, stock);
            }

            // The host wins the stack. The guest takes one before hearing about it,
            // either in the initial stock or in a two-row change to an open menu.
            assert_eq!(host.world.transfer(can, player, item, 70_000).unwrap(), 70_000);
            let update = decide(&mut host_st, &mut host, true, std::mem::take(&mut sent));
            assert_eq!(guest.world.transfer(can, player, item, 1).unwrap(), 1);
            if before_stock {
                menu.0 = None; // Also close in the frame of the take.
            } else {
                assert_eq!(deltas_to(&update, 0), vec![(CAPS, -65_535), (CAPS, -4_465)]);
            }
            guest_tick(|l| sent.push((0, l)), &mut guest_st, &mut guest, &mut ScriptStock::default(), Some(&mut menu), true, update);
            let mut expected = vec![(0, Loot::Request { reference: CAN, moves: vec![(CAPS, -1)] })];
            if before_stock {
                expected.push((0, Loot::Close { reference: CAN }));
            }
            assert_eq!(sent, expected);
            let answer = decide(&mut host_st, &mut host, true, sent);
            assert_eq!(results_to(&answer, 0), vec![(CAPS, -1, 0)]);
            guest_tick(|_| panic!("no second request"), &mut guest_st, &mut guest, &mut ScriptStock::default(), Some(&mut menu), true, answer);
            assert_eq!(host.world.item_count(player, item).unwrap(), 70_000);
            assert_eq!(guest.world.item_count(player, item).unwrap(), 0);
            assert_eq!(host.world.item_count(can, item).unwrap(), 0);
            assert_eq!(guest.world.item_count(can, item).unwrap(), 0);
        }
    }

    /// What a script added to a host's container whose base lacks the Respawns flag (#9609) is
    /// in a guest's view of it, also after the cell's reset.
    #[test]
    fn a_guest_sees_what_a_script_added_to_the_hosts_container_after_a_cell_reset() {
        let mut sim = host_world();
        sim.world.remove_item(FormId(CAN), FormId(STIMPAK), 2).unwrap();
        // As AddItemHealthPercent adds it (`fnv_game::functions`).
        sim.world.add_item_extra(FormId(CAN), FormId(STIMPAK), 1, fnv_sim::inventory::Extra { condition: Some(0.75), ..Default::default() }).unwrap();
        assert!(sim.world.reset_containers(FormId(CELL)).is_empty(), "no Respawns flag: spared");
        let mut st = State::default();
        let out = decide(&mut st, &mut sim, true, vec![(0, Loot::Open { reference: CAN })]);
        let stock = out.iter().find_map(|(to, l)| match l { Loot::Stock { items, .. } if *to == 0 => Some(items.clone()), _ => None });
        assert_eq!(stock, Some(vec![(CAPS, 100), (STIMPAK, 1)]));
    }

    /// The setting crosses the wire: the host's row goes out with its other lobby rows
    /// (`Effect::Lobby`, as `games::sync_lobby_settings` and the replication send it), and the
    /// guest that hears it follows it, not its own row.
    #[test]
    fn the_hosts_row_crosses_the_wire_and_a_guest_follows_it() {
        use nvf_coop::repl::{pack_effects, unpack_effects, Effect};
        let mut host = LobbySettings::default();
        assert!(host.host_rows().contains(&(KEY.to_string(), "0".to_string())), "sent as off by default");
        assert!(host.set_own(KEY, "1"));
        let rows = host.host_rows();
        assert!(rows.contains(&(KEY.to_string(), "1".to_string())));
        let items = pack_effects(&[Effect::Lobby { rows }], 1100);
        let Some(Effect::Lobby { rows: heard }) = unpack_effects(&items[0]).and_then(|e| e.into_iter().next()) else { panic!("not a lobby effect") };
        let mut guest = LobbySettings::default();
        assert!(!is_on(Some(&guest)));
        guest.set_host(Some(heard));
        assert!(is_on(Some(&guest)), "the guest follows the host's row");
        // The host turns it off again: the guest follows that too, whatever its own row says.
        assert!(guest.set_own(KEY, "1"));
        host.set_own(KEY, "0");
        guest.set_host(Some(host.host_rows()));
        assert!(!is_on(Some(&guest)));
        // The session ends: the guest's own row again.
        guest.set_host(None);
        assert!(is_on(Some(&guest)));
    }

    /// What a mod's own loot menu took for a guest is asked of the host in the same frame, as a
    /// take from the container menu is, and one the host cannot give goes back.
    #[test]
    fn a_scripts_take_is_asked_of_the_host_and_given_back_if_it_is_gone() {
        for (gone, back) in [(false, vec![]), (true, vec![Fix::Player { base: CAPS, delta: -100 }])] {
            let (mut host, mut guest) = (host_world(), host_world());
            let (mut host_st, mut guest_st) = (State::default(), State::default());
            if gone {
                host.world.remove_item(FormId(CAN), FormId(CAPS), 100).unwrap();
            }
            guest.world.remove_item(FormId(CAN), FormId(CAPS), 100).unwrap();
            let mut stock = ScriptStock::default();
            stock.take(FormId(CAN), FormId(CAPS), 60, 40, true);
            stock.take(FormId(CAN), FormId(CAPS), 40, 0, true);
            let mut said = script_takes(&mut guest_st, &mut guest, &mut stock, &[], 0.0);
            said.extend(guest_reads(&mut guest_st, &mut guest, &mut stock, None));
            assert!(stock.asking().is_empty(), "asked once");
            assert_eq!(said, vec![Loot::Open { reference: CAN }, Loot::Request { reference: CAN, moves: vec![(CAPS, -100)] }, Loot::Close { reference: CAN }]);
            let out = decide(&mut host_st, &mut host, true, said.into_iter().map(|l| (0, l)).collect());
            assert!(!held(&mut host, CAN).contains_key(&CAPS), "nothing left to take twice");
            let fixes: Vec<Fix> = out.iter().flat_map(|(_, l)| guest_st.guest.hear(l)).filter(|f| matches!(f, Fix::Player { .. })).collect();
            assert_eq!(fixes, back);
            assert!(!guest_st.guest.knows(CAN));
        }
    }

    /// A world whose player can carry things.
    fn world_with_player() -> nvf_play::sim::SimState {
        let sim = host_world();
        sim.forms.upsert_runtime_base(base(FormId::PLAYER_BASE.0, b"NPC_", BaseData::Actor(ActorBase { entries: Vec::new(), attributes: None })));
        sim
    }

    /// A script's move of `n` caps between a guest's player and the container: into it
    /// (above 0) or out of it, as `RemoveItemTarget` does and notes it.
    fn script_moves(sim: &mut nvf_play::sim::SimState, stock: &mut ScriptStock, n: i32) {
        let (can, caps, me) = (FormId(CAN), FormId(CAPS), FormId::PLAYER_REF);
        if n > 0 {
            assert_eq!(sim.world.transfer(me, can, caps, n).unwrap(), n);
            stock.put(can, caps, n);
        } else {
            assert_eq!(sim.world.transfer(can, me, caps, -n).unwrap(), -n);
            let left = sim.world.item_count(can, caps).unwrap();
            stock.take(can, caps, -n, left, true);
        }
    }

    /// One frame of a guest, whose container menu is `menu`: what it says to the host.
    fn guest_frame(st: &mut State, sim: &mut nvf_play::sim::SimState, stock: &mut ScriptStock, menu: Option<&mut ActiveMenu>, inbox: Vec<Out>) -> Vec<(u8, Loot)> {
        let mut said: Vec<(u8, Loot)> = script_takes(st, sim, stock, &[], 0.0).into_iter().map(|l| (0, l)).collect();
        guest_tick(|l| said.push((0, l)), st, sim, stock, menu, true, inbox);
        said
    }

    /// What a guest's scripts put into a container and take back is never asked of the host,
    /// which would not have it; what they take beyond it is, and only that can be refused.
    #[test]
    fn a_guest_keeps_what_its_scripts_only_moved_in_and_out() {
        let (mut host, mut guest) = (host_world(), world_with_player());
        let (mut host_st, mut st, mut stock) = (State::default(), State::default(), ScriptStock::default());
        let (can, caps, me) = (FormId(CAN), FormId(CAPS), FormId::PLAYER_REF);
        // The host's player emptied its container of caps; the guest's copy still shows 100.
        host.world.remove_item(can, caps, 100).unwrap();
        guest.world.add_item(me, caps, 30).unwrap();
        script_moves(&mut guest, &mut stock, 30);
        assert!(guest_frame(&mut st, &mut guest, &mut stock, None, vec![]).is_empty());
        script_moves(&mut guest, &mut stock, -10);
        assert!(guest_frame(&mut st, &mut guest, &mut stock, None, vec![]).is_empty(), "a part of it back");
        assert_eq!(guest.world.item_count(me, caps).unwrap(), 10);
        // The 20 left, and 25 more.
        script_moves(&mut guest, &mut stock, -45);
        let said = guest_frame(&mut st, &mut guest, &mut stock, None, vec![]);
        assert_eq!(said.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>(), vec![Loot::Open { reference: CAN }, Loot::Request { reference: CAN, moves: vec![(CAPS, -25)] }, Loot::Close { reference: CAN }]);
        let answer = decide(&mut host_st, &mut host, true, said);
        assert_eq!(results_to(&answer, 0), vec![(CAPS, -25, 0)]);
        assert!(guest_frame(&mut st, &mut guest, &mut stock, None, answer).is_empty());
        assert_eq!(guest.world.item_count(me, caps).unwrap(), 30, "the guest's own 30, and nothing of the host's");
    }

    /// A refused take of a battered item does not cost the guest the better one it carried.
    #[test]
    fn a_refused_take_leaves_the_guest_the_better_one_it_had() {
        use fnv_sim::inventory::Extra;
        let (mut host, mut guest) = (host_world(), world_with_player());
        let (mut host_st, mut st, mut stock) = (State::default(), State::default(), ScriptStock::default());
        let (can, item, me) = (FormId(CAN), FormId(CAPS), FormId::PLAYER_REF);
        let own = Extra { condition: Some(0.9), mods: 1, ..Extra::default() };
        for sim in [&mut host, &mut guest] {
            sim.world.remove_item(can, item, 100).unwrap();
        }
        guest.world.add_item_extra(me, item, 1, own).unwrap();
        guest.world.add_item_extra(can, item, 1, Extra { condition: Some(0.4), ..Extra::default() }).unwrap();
        script_moves(&mut guest, &mut stock, -1);
        let said = guest_frame(&mut st, &mut guest, &mut stock, None, vec![]);
        let answer = decide(&mut host_st, &mut host, true, said);
        assert_eq!(results_to(&answer, 0), vec![(CAPS, -1, 0)]);
        guest_frame(&mut st, &mut guest, &mut stock, None, answer);
        let left: Vec<_> = guest.world.peek(me).unwrap().inventory.as_ref().unwrap().groups().collect();
        assert_eq!(left, [(item, own, 1)]);
    }

    /// The player opens the menu of a container its scripts put something in. The host's
    /// contents come: the guest's own goes to the host as a put, once, and is the host's to give
    /// from then on. The host refuses the open: it stays where it is, and a script still takes
    /// it back unasked.
    #[test]
    fn a_menu_opened_on_what_scripts_put_there_loses_none_of_it() {
        use nvf_play::menu::model::MenuModel;
        for refused in [false, true] {
            let (mut host, mut guest) = (host_world(), world_with_player());
            let (mut host_st, mut st, mut stock) = (State::default(), State::default(), ScriptStock::default());
            let (can, caps, me) = (FormId(CAN), FormId(CAPS), FormId::PLAYER_REF);
            guest.world.add_item(me, caps, 30).unwrap();
            script_moves(&mut guest, &mut stock, 30);
            let mut menu = ActiveMenu(Some(MenuModel::open_container(&mut guest.world, can).unwrap()));
            let said = guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), vec![]);
            assert_eq!(said, vec![(0, Loot::Open { reference: CAN })]);
            if refused {
                let said = guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), vec![(0, Loot::Refused { reference: CAN })]);
                assert!(said.is_empty());
                assert_eq!(guest.world.item_count(can, caps).unwrap(), 130, "nothing moved");
                script_moves(&mut guest, &mut stock, -30);
                assert!(guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), vec![]).is_empty());
                assert_eq!((guest.world.item_count(me, caps).unwrap(), guest.world.item_count(can, caps).unwrap()), (30, 100));
                continue;
            }
            let answer = decide(&mut host_st, &mut host, true, said);
            let said = guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), answer);
            assert_eq!(said, vec![(0, Loot::Request { reference: CAN, moves: vec![(CAPS, 30)] })]);
            let answer = decide(&mut host_st, &mut host, true, said);
            assert!(guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), answer).is_empty());
            assert_eq!((held(&mut host, CAN)[&CAPS], held(&mut guest, CAN)[&CAPS]), (130, 130));
            // The menu closed, a script takes them: the host has them, so it is asked.
            menu.0 = None;
            let said = guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), vec![]);
            assert_eq!(said, vec![(0, Loot::Close { reference: CAN })]);
            decide(&mut host_st, &mut host, true, said);
            script_moves(&mut guest, &mut stock, -30);
            let said = guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), vec![]);
            let answer = decide(&mut host_st, &mut host, true, said);
            assert_eq!(results_to(&answer, 0), vec![(CAPS, -30, -30)]);
            guest_frame(&mut st, &mut guest, &mut stock, Some(&mut menu), answer);
            assert_eq!(guest.world.item_count(me, caps).unwrap(), 30);
        }
    }

    /// A script that empties many containers at once: each is asked of the host in its turn, and
    /// the host's guard lets every message through. One whose unlock is still to be told waits.
    #[test]
    fn many_containers_are_asked_for_at_the_hosts_pace() {
        use nvf_coop::guard::{Guard, Kind, Verdict};
        let mut sim = host_world();
        let (mut st, mut stock, mut guard) = (State::default(), ScriptStock::default(), Guard::default());
        for i in 0..30 {
            stock.take(FormId(0x0011_0000 + i), FormId(CAPS), 1, 0, true);
        }
        let locked = [FormId(0x0011_0000)];
        assert!(!script_takes(&mut st, &mut sim, &mut stock, &locked, 0.0).contains(&Loot::Open { reference: 0x0011_0000 }));
        let (mut st, start) = (State::default(), std::time::Instant::now());
        let mut asked = 30 - stock.asking().len();
        assert!((1..30).contains(&asked), "some at once");
        for frame in 0..1200 {
            let now = frame as f32 / 60.0;
            let mut said = script_takes(&mut st, &mut sim, &mut stock, &[], now);
            said.extend(guest_reads(&mut st, &mut sim, &mut stock, None));
            st.pace.spend(said.len());
            for l in &said {
                assert_eq!(guard.admit_item(1, &wire::pack_loot(l), start + std::time::Duration::from_secs_f32(now)), Verdict::Accept, "frame {frame}");
                if let Loot::Request { reference, moves } = l {
                    asked += 1;
                    st.guest.hear(&Loot::Result { reference: *reference, moves: moves.iter().map(|&(b, n)| (b, n, n)).collect() });
                }
            }
        }
        assert_eq!(asked, 30, "every one in the end");
        for (ours, kind) in [(LOOT_SEND, Kind::Item(nvf_coop::repl::kind::LOOT)), (UNLOCK_SEND, Kind::Unlock)] {
            let host = nvf_coop::guard::default_rate(kind).unwrap();
            // An unlock goes in copies, which the guard counts.
            let n = if kind == Kind::Unlock { nvf_coop::net::COPIES as f32 } else { 1.0 };
            assert!((ours.burst + ours.per_sec) * n <= host.burst && ours.per_sec * n < host.per_sec, "{kind:?}: a second's worth may come at once");
        }
    }

    /// A guest's Take All closes the menu in the frame it takes the items: the take is read
    /// and asked before the close is said, the host applies all of it, and nothing is left
    /// in the host's container to be taken a second time.
    #[test]
    fn a_take_all_that_closes_the_menu_in_the_same_frame_reaches_the_host() {
        for holder in [CAN, NPC_BODY, ANIMAL_BODY] {
            let (mut host, mut guest) = (host_world(), host_world());
            let (mut host_st, mut guest_st) = (State::default(), State::default());
            // The guest opens the menu and hears the host's contents.
            let opened = guest_reads(&mut guest_st, &mut guest, &mut ScriptStock::default(), Some(holder));
            assert_eq!(opened, vec![Loot::Open { reference: holder }]);
            let out = decide(&mut host_st, &mut host, true, opened.into_iter().map(|l| (0, l)).collect());
            for (_, l) in &out {
                assert!(guest_st.guest.hear(l).is_empty(), "the copies already agree");
            }
            // Take All: everything leaves the guest's copy and the menu is closed, in one frame.
            for (item, n) in held(&mut guest, holder) {
                guest.world.remove_item(FormId(holder), FormId(item), n).unwrap();
            }
            let said = guest_reads(&mut guest_st, &mut guest, &mut ScriptStock::default(), None);
            assert_eq!(said, vec![Loot::Request { reference: holder, moves: vec![(CAPS, -100), (STIMPAK, -2)] }, Loot::Close { reference: holder }], "{holder:#x}: the take, then the close");
            // The host applies all of it and holds nothing more.
            let out = decide(&mut host_st, &mut host, true, said.into_iter().map(|l| (0, l)).collect());
            assert_eq!(results_to(&out, 0), vec![(CAPS, -100, -100), (STIMPAK, -2, -2)], "{holder:#x}");
            assert!(held(&mut host, holder).is_empty(), "{holder:#x}: nothing left to take twice");
            // The answer comes after the close: nothing is given back, and the view is forgotten.
            for (_, l) in &out {
                assert!(guest_st.guest.hear(l).is_empty());
            }
            assert!(!guest_st.guest.knows(holder));
            // Opened again: the host says it is empty, and the guest's copy has nothing to take.
            let opened = guest_reads(&mut guest_st, &mut guest, &mut ScriptStock::default(), Some(holder));
            let out = decide(&mut host_st, &mut host, true, opened.into_iter().map(|l| (0, l)).collect());
            for (_, l) in &out {
                assert!(guest_st.guest.hear(l).is_empty());
            }
            assert!(held(&mut guest, holder).is_empty());
        }
    }

    #[test]
    fn a_guests_copy_follows_the_host_and_the_state_resets() {
        let mut st = State::default();
        st.guest.open(0x10, BTreeMap::new());
        assert!(st.watching(0x10) && !st.watching(0x11));
        st.reset();
        assert!(!st.watching(0x10), "a stream that starts again forgets the views");
        assert_eq!(counts(&st), (0, 0));
    }

    /// A refused open (out of reach or living NPC) sends `Loot::Refused`, leaving the guest's
    /// local container intact and read-only rather than wiping it.
    #[test]
    fn a_refused_open_keeps_the_guests_world_container_intact_and_read_only() {
        let (mut host, mut guest) = (host_world(), host_world());
        let (mut host_st, mut guest_st) = (State::default(), State::default());
        let opened = guest_reads(&mut guest_st, &mut guest, &mut ScriptStock::default(), Some(CAN));
        assert_eq!(opened, vec![Loot::Open { reference: CAN }]);
        let place = Place::Interior(CELL);
        let far = [(0u8, place, [5000.0, 0.0, 0.0])];
        let mut checks = checks::HostChecks::default();
        let dead = |_: FormId| true;
        let out = host_decide(&mut host_st, &mut checks, &far, &mut host, None, &dead, true, opened.into_iter().map(|l| (0, l)).collect(), 0.0);
        assert_eq!(out, vec![(0, Loot::Refused { reference: CAN })]);
        for (_, l) in &out {
            let fixes = guest_st.guest.hear(l);
            assert!(fixes.is_empty(), "refused open emits no wipe fixes");
            apply_fixes(&mut guest_st, &mut guest, &ScriptStock::default(), None, &fixes);
        }
        assert_eq!(held(&mut guest, CAN), BTreeMap::from([(CAPS, 100), (STIMPAK, 2)]), "local copy stays intact");
        // Attempting a local take while refused sends nothing and reverts cleanly.
        guest.world.remove_item(FormId(CAN), FormId(CAPS), 40).unwrap();
        let local = local_items(&mut guest.world, CAN);
        let revert = guest_st.guest.revert_refused(CAN, &local);
        assert_eq!(revert, vec![Fix::Player { base: CAPS, delta: -40 }, Fix::Container { reference: CAN, base: CAPS, to: 100 }]);
        apply_fixes(&mut guest_st, &mut guest, &ScriptStock::default(), None, &revert);
        assert_eq!(held(&mut guest, CAN), BTreeMap::from([(CAPS, 100), (STIMPAK, 2)]), "reverted to read-only local copy");
        assert!(guest_reads(&mut guest_st, &mut guest, &mut ScriptStock::default(), Some(CAN)).is_empty(), "no request sent while refused");
    }

    /// Host caps guest puts per request to `PUT_MAX` while accepting puts within bounds.
    #[test]
    fn the_host_caps_guest_puts_per_request_in_the_world() {
        let mut sim = host_world();
        let mut st = State::default();
        decide(&mut st, &mut sim, true, vec![(0, Loot::Open { reference: CAN })]);
        // Put within bound is accepted in full.
        let out = decide(&mut st, &mut sim, true, vec![(0, Loot::Request { reference: CAN, moves: vec![(CAPS, 250)] })]);
        assert_eq!(results_to(&out, 0), vec![(CAPS, 250, 250)]);
        assert_eq!(held(&mut sim, CAN).get(&CAPS), Some(&350));
        // Put above PUT_MAX is capped to PUT_MAX and reports exact asked/applied so the guest
        // returns the excess to its pockets.
        let ask = wire::PUT_MAX + 500;
        let out = decide(&mut st, &mut sim, true, vec![(0, Loot::Request { reference: CAN, moves: vec![(CAPS, ask)] })]);
        assert_eq!(results_to(&out, 0), vec![(CAPS, ask, wire::PUT_MAX)]);
        assert_eq!(held(&mut sim, CAN).get(&CAPS), Some(&(350 + wire::PUT_MAX)));
    }

    /// Shared loot on: a guest's pickup of a placed world item is held out of its inventory
    /// until the host answers, preserving its extra data and skipping player drops.
    #[test]
    fn world_item_pickups_are_held_until_the_host_answers() {
        const WORLD_CAPS: u32 = 0x0010_0050;
        const PLAYER_DROP: u32 = 0x0010_0051;
        const NPC_BASE: u32 = 0x7;
        let mut forms = fnv_sim::forms::FormStore::default();
        forms.bases.insert(FormId(CAPS), base(CAPS, b"MISC", item()));
        forms.sigs.insert(FormId(CAPS), *b"MISC");
        forms.bases.insert(FormId(NPC_BASE), base(NPC_BASE, b"NPC_", BaseData::Actor(ActorBase { entries: Vec::new(), attributes: None })));
        forms.sigs.insert(FormId(NPC_BASE), *b"NPC_");
        let mut refs = fnv_sim::RefTable::default();
        for id in [WORLD_CAPS, PLAYER_DROP] {
            let p = placed(id, b"REFR", CAPS, [50.0, 0.0, 0.0]);
            refs.refs.insert(p.id, p);
        }
        let (forms, refs) = (Box::leak(Box::new(forms)), Box::leak(Box::new(refs)));
        let mut sim = nvf_play::sim::SimState { forms, refs, world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()) };
        sim.world.get(FormId::PLAYER_REF).unwrap();
        sim.world.get(FormId(WORLD_CAPS)).unwrap().count = 3;
        sim.world.get(FormId(PLAYER_DROP)).unwrap().player_drop = true;
        sim.world.activate(FormId::PLAYER_REF, FormId(WORLD_CAPS)).unwrap();
        sim.world.activate(FormId::PLAYER_REF, FormId(PLAYER_DROP)).unwrap();
        assert_eq!(sim.world.item_count(FormId::PLAYER_REF, FormId(CAPS)).unwrap_or(0), 4);
        let mut r = replication::Repl::default();
        let asked = take_world_picks(&mut r, &mut sim, &[WORLD_CAPS, PLAYER_DROP], 2.0);
        assert_eq!(asked, vec![WORLD_CAPS], "only the placed world item, not the player drop");
        assert!(r.held.contains_key(&WORLD_CAPS));
        assert_eq!(sim.world.item_count(FormId::PLAYER_REF, FormId(CAPS)).unwrap_or(0), 1, "picked world units held out of pockets");
        // Re-running with the same reference already held is a no-op.
        assert!(take_world_picks(&mut r, &mut sim, &[WORLD_CAPS], 2.0).is_empty());
    }
}
