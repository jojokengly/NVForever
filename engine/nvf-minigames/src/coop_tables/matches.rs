//! The wire and the view layer of the co-op matches (darts, pool, Five Finger Fillet)
//! [design]. Every game here is NVForever's own addition, so its tables, prompts and
//! messages exist only while the host's "Extra Co-op Games" row is on
//! (`nvf_play::extra_games`), and a host refuses a guest's message for them otherwise
//! (nvforever `coop/matches.rs`).
//!
//! A player's table shows a *view* (its game's state, [`Tables::out`]) that goes to the
//! others as an action of [`game::VIEW`] (table the board, table or knife, blob the game's
//! byte then the view). The others keep it ([`Tables::seen`]) while it is fresh, and play
//! a match from it: the board's owner holds the match, a joined player sends its throws
//! or shots to it as the game's own action; the owner's rules decide.
//!
//! **A staked match's end** (#5457) [design]: the owner decides it once and its view says it
//! ([`StakeView::end`]); every seat pays itself by that ([`End::pays`]). When the owner itself
//! is gone, its seats all go by what the host passed on: the owner said it left (it loses its
//! stake), its game started again ([`Tables::new_run`]) or it is out of the session (each
//! takes its own stake back). When the session ends, every game takes its own stake back.

use super::{game, is_beat_game, read_view, OpenTable, Tables, R, W, VIEW_STALE};
#[cfg(test)]
use super::{view_blob, VIEW_GAP};
use crate::stake::End;
use bevy::prelude::*;

/// How the staked match in a view of game `g` ended, if it did.
fn view_end(g: u8, blob: &[u8]) -> Option<End> {
    match g {
        game::DARTS => DartsView::decode(blob)?.bets,
        game::POOL => crate::pool::PoolView::decode(blob)?.bets,
        _ => None,
    }?
    .end
}
/// The most caps a view may name (a stake, an offer, what a seat carries) [design].
pub const VIEW_CAPS_MAX: u32 = 10_000_000;

fn stake_in_bounds(s: &StakeView) -> bool {
    s.agreed.is_none_or(|a| a <= VIEW_CAPS_MAX) && s.seats.iter().all(|(_, funds, offer)| *funds <= VIEW_CAPS_MAX && offer.is_none_or(|o| o <= VIEW_CAPS_MAX))
}

/// Whether `blob` reads as a view of game `g` (the host's check of a guest's view, and
/// [`take_views`]'s) and keeps to the bounds the game's own screens keep: whose turn it is
/// names a side there is, and the caps are of a size a player can carry.
pub fn view_reads(g: u8, blob: &[u8]) -> bool {
    match g {
        game::DARTS => DartsView::decode(blob).is_some_and(|v| {
            !v.sides.is_empty() && usize::from(v.up) < v.sides.len() && v.winner.is_none_or(|w| usize::from(w) < v.sides.len()) && v.stake <= VIEW_CAPS_MAX && v.bets.as_ref().is_none_or(stake_in_bounds)
        }),
        game::FILLET => FilletView::decode(blob).is_some(),
        game::POOL => crate::pool::PoolView::decode(blob).is_some_and(|v| v.multi.is_some() || v.turn <= 1 && v.winner.is_none_or(|w| w <= 1)),
        _ => false,
    }
}

pub const DARTS_AI: u8 = 255;

/// A darts board: the sides (who, score, this turn's darts as hit codes), whose turn.
#[derive(Debug, Clone, PartialEq)]
pub struct DartsView {
    pub owner: u8,
    pub stake: u32,
    pub sides: Vec<(u8, u32, Vec<fnv_game::darts::Hit>)>,
    pub up: u8,
    pub turn_over: bool,
    pub winner: Option<u8>,
    /// The thrower's aim now (board units), for the watchers' crosshair.
    pub aim: (f32, f32),
    /// The darts on the board this turn (board units).
    pub stuck: Vec<(f32, f32)>,
    /// A player asked to throw against the owner (a match not started).
    pub open_seat: bool,
    /// The thrower at the line: how far its dart is drawn back (0..255), and how many
    /// darts it has let go this turn (watchers pose its arm, `darts_arm.rs`).
    pub draw: u8,
    pub released: u8,
    /// The darts in the air: how long each has flown (hundredths of a second) and where it
    /// lands (board units), so watchers draw it flying from the hand as the thrower sees it.
    pub flights: Vec<(u8, f32, f32)>,
    /// The game's opponent at the board (its reference; 0 for none), so watchers put its
    /// weapon away as the thrower's game does.
    pub foe: u32,
    /// A players' match: the players by seat (the owner first), whether
    /// they play as two teams (seats 0 and 2 against 1 and 3), and who throws now (255:
    /// nobody). Empty for a match against the game's opponent or practice.
    pub players: Vec<u8>,
    pub teams: bool,
    pub thrower: u8,
    /// A match being gathered at the board ([`crate::match_lobby`]).
    pub lobby: Option<crate::match_lobby::LobbyView>,
    /// A players' match's stake ([`StakeView`]): from the gathering's end until the match
    /// is over.
    pub bets: Option<StakeView>,
}

fn hit_code(w: &mut W, h: fnv_game::darts::Hit) {
    w.u8(h.number).u8(h.multiplier | u8::from(h.off_board) << 4);
}

fn read_hit(r: &mut R) -> Option<fnv_game::darts::Hit> {
    let number = r.u8()?;
    let m = r.u8()?;
    Some(fnv_game::darts::Hit { number, multiplier: m & 0x0F, off_board: m & 0x10 != 0 })
}

/// A players' match's stake at a table, as its owner's view carries it to the others
/// (`crate::stake`; the owner leads and decides it): every seat's caps and last offer, the
/// owner's own among them, the stake once agreed, and how the match ended once it did (the
/// one word every seat settles by).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StakeView {
    pub seats: Vec<(u8, u32, Option<u32>)>,
    pub agreed: Option<u32>,
    pub end: Option<End>,
}

/// No offer yet, on the wire.
const NO_OFFER: u32 = u32::MAX;

impl StakeView {
    /// Only the original seats may make offers. A later view cannot add a
    /// player to the pot by naming it in the list of offers.
    pub(crate) fn update_offers(&self, stake: &mut crate::stake::Stake) {
        for &(id, funds, offer) in &self.seats {
            if stake.others.contains_key(&id) {
                stake.heard(id, funds, offer, false);
            }
        }
    }

    /// A terminal view can already have cleared the board's players. The
    /// agreed stake still names the seats, even after a roster update.
    pub(crate) fn keep_seats(&self, stake: &mut crate::stake::Stake) {
        stake.keep(|id| self.seats.iter().any(|s| s.0 == id));
    }

    pub fn write(&self, w: &mut W) {
        w.u8(self.seats.len().min(4) as u8);
        for (p, funds, offer) in self.seats.iter().take(4) {
            w.u8(*p).u32(*funds).u32(offer.unwrap_or(NO_OFFER));
        }
        w.u32(self.agreed.unwrap_or(NO_OFFER));
        let (how, who): (u8, &[u8]) = match &self.end {
            None => (0, &[]),
            Some(End::Won(who)) => (1, who.as_slice()),
            Some(End::Left(who)) => (2, who.as_slice()),
            Some(End::Back) => (3, &[]),
        };
        w.u8(how).u8(who.len().min(4) as u8);
        for p in who.iter().take(4) {
            w.u8(*p);
        }
    }

    pub fn read(r: &mut R) -> Option<StakeView> {
        let n = r.u8()? as usize;
        if n > 4 {
            return None;
        }
        let mut seats = Vec::new();
        for _ in 0..n {
            seats.push((r.u8()?, r.u32()?, Some(r.u32()?).filter(|o| *o != NO_OFFER)));
        }
        let agreed = Some(r.u32()?).filter(|o| *o != NO_OFFER);
        let how = r.u8()?;
        let nw = r.u8()? as usize;
        if nw > 4 {
            return None;
        }
        let mut who = Vec::new();
        for _ in 0..nw {
            who.push(r.u8()?);
        }
        let end = match (how, who.is_empty()) {
            (0, true) => None,
            (1, false) => Some(End::Won(who)),
            (2, false) => Some(End::Left(who)),
            (3, true) => Some(End::Back),
            _ => return None,
        };
        Some(StakeView { seats, agreed, end })
    }
}

impl DartsView {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u8(self.owner).u32(self.stake).u8(self.up).u8(u8::from(self.turn_over) | u8::from(self.open_seat) << 1).u8(self.winner.unwrap_or(255));
        w.f32(self.aim.0).f32(self.aim.1);
        w.u8(self.sides.len() as u8);
        for (who, score, darts) in &self.sides {
            w.u8(*who).u32(*score).u8(darts.len() as u8);
            for h in darts {
                hit_code(&mut w, *h);
            }
        }
        w.u8(self.stuck.len().min(3) as u8);
        for (x, z) in self.stuck.iter().take(3) {
            w.f32(*x).f32(*z);
        }
        w.u8(self.draw).u8(self.released);
        w.u8(self.flights.len().min(6) as u8);
        for (age, x, z) in self.flights.iter().take(6) {
            w.u8(*age).f32(*x).f32(*z);
        }
        w.u32(self.foe);
        // The players' match and the lobby: a trailing part, left out when neither is on.
        if !self.players.is_empty() || self.lobby.is_some() || self.bets.is_some() {
            w.u8(self.players.len().min(4) as u8);
            for p in self.players.iter().take(4) {
                w.u8(*p);
            }
            w.u8(u8::from(self.teams)).u8(self.thrower);
            match &self.lobby {
                Some(l) => {
                    w.u8(1);
                    l.write(&mut w);
                }
                None => {
                    w.u8(0);
                }
            }
            // The stake: a trailing part of its own, left out when there is none.
            if let Some(b) = &self.bets {
                b.write(&mut w);
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<DartsView> {
        let mut r = R(b);
        let owner = r.u8()?;
        let stake = r.u32()?;
        let up = r.u8()?;
        let flags = r.u8()?;
        let winner = Some(r.u8()?).filter(|w| *w != 255);
        let aim = (r.f32()?, r.f32()?);
        let n = r.u8()? as usize;
        if n > 4 {
            return None;
        }
        let mut sides = Vec::new();
        for _ in 0..n {
            let who = r.u8()?;
            let score = r.u32()?;
            let nd = r.u8()? as usize;
            let mut darts = Vec::new();
            for _ in 0..nd.min(3) {
                darts.push(read_hit(&mut r)?);
            }
            sides.push((who, score, darts));
        }
        let ns = r.u8()? as usize;
        let mut stuck = Vec::new();
        for _ in 0..ns.min(3) {
            stuck.push((r.f32()?, r.f32()?));
        }
        let (draw, released) = (r.u8()?, r.u8()?);
        let nf = r.u8()? as usize;
        let mut flights = Vec::new();
        for _ in 0..nf.min(6) {
            flights.push((r.u8()?, r.f32()?, r.f32()?));
        }
        let foe = r.u32()?;
        let (mut players, mut teams, mut thrower, mut lobby) = (Vec::new(), false, 255, None);
        if !r.done() {
            let np = r.u8()? as usize;
            for _ in 0..np.min(4) {
                players.push(r.u8()?);
            }
            teams = r.u8()? != 0;
            thrower = r.u8()?;
            if r.u8()? != 0 {
                lobby = Some(crate::match_lobby::LobbyView::read(&mut r)?);
            }
        }
        let bets = if r.done() { None } else { Some(StakeView::read(&mut r)?) };
        r.done().then_some(DartsView { owner, stake, sides, up, turn_over: flags & 1 != 0, winner, aim, stuck, open_seat: flags & 2 != 0, draw, released, flights, foe, players, teams, thrower, lobby, bets })
    }
}

/// A player's move at another's darts board.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DartsAction {
    /// Take the board's second side (instead of the opponent).
    Join,
    Leave,
    /// A dart thrown, landing at (x, z) on the board.
    Throw(f32, f32),
    /// The turn handed over.
    Next,
    /// The answer to the board's invitation to a players' match (`match_lobby`).
    Answer(bool),
    /// A players' match's stake: this player's caps and its offer, when it made one
    /// (`crate::stake`; the owner's view answers with every seat's and the agreement).
    Bet { funds: u32, offer: Option<u32> },
}

impl DartsAction {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match *self {
            DartsAction::Join => w.u8(0),
            DartsAction::Leave => w.u8(1),
            DartsAction::Throw(x, z) => w.u8(2).f32(x).f32(z),
            DartsAction::Next => w.u8(3),
            DartsAction::Answer(yes) => w.u8(4).u8(u8::from(yes)),
            DartsAction::Bet { funds, offer } => w.u8(5).u32(funds).u32(offer.unwrap_or(NO_OFFER)),
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<DartsAction> {
        let mut r = R(b);
        let a = match r.u8()? {
            0 => DartsAction::Join,
            1 => DartsAction::Leave,
            2 => DartsAction::Throw(r.f32()?, r.f32()?),
            3 => DartsAction::Next,
            4 => DartsAction::Answer(r.u8()? != 0),
            5 => DartsAction::Bet { funds: r.u32()?, offer: Some(r.u32()?).filter(|o| *o != NO_OFFER) },
            _ => return None,
        };
        r.done().then_some(a)
    }
}

/// No player (a fillet challenge nobody has matched yet).
const NOBODY: u8 = 255;

/// A five finger fillet table as its player plays it.
#[derive(Debug, Clone, PartialEq)]
pub struct FilletView {
    pub stake: u32,
    pub round: u8,
    pub hits: u32,
    pub required: u32,
    pub mistakes: u8,
    pub gap: u8,
    pub key: u8,
    pub clock: Option<f32>,
    /// `fnv_game::fillet::State` as 0 ready, 1 prompt, 2 between, 3 won, 4 lost.
    pub state: u8,
    /// A race (`fnv_game::fillet::race`): open to a match, or under way against `foe`.
    pub duel: Option<DuelView>,
}

/// A fillet race as one racer's table shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DuelView {
    pub bet: u32,
    /// The prompts' seed, the same for both racers.
    pub seed: u64,
    /// The other racer; `None` while the challenge is open.
    pub foe: Option<u8>,
    /// Seconds raced (in the rounds).
    pub seconds: f32,
    /// A race of up to four: the racers it is for, this one counted, and all
    /// the other racers once it runs ([`NOBODY`] for an empty place).
    pub want: u8,
    pub rivals: [u8; 3],
}

impl DuelView {
    /// The other racers of a race under way.
    pub fn rivals(&self) -> impl Iterator<Item = u8> + '_ {
        self.rivals.iter().copied().filter(|r| *r != NOBODY)
    }

    /// Whether it races `p`.
    pub fn races(&self, p: u8) -> bool {
        self.foe == Some(p) || self.rivals().any(|r| r == p)
    }
}

/// The places of [`DuelView::rivals`], from a list.
pub fn rival_places(list: &[u8]) -> [u8; 3] {
    let mut out = [NOBODY; 3];
    for (o, r) in out.iter_mut().zip(list) {
        *o = *r;
    }
    out
}

/// A player's move at another's fillet table: match its open challenge (the bet and the
/// seed it shows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilletAction {
    Match { bet: u32, seed: u64 },
}

impl FilletAction {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match *self {
            FilletAction::Match { bet, seed } => w.u8(0).u32(bet).u32(seed as u32).u32((seed >> 32) as u32),
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<FilletAction> {
        let mut r = R(b);
        let a = match r.u8()? {
            0 => FilletAction::Match { bet: r.u32()?, seed: r.u32()? as u64 | (r.u32()? as u64) << 32 },
            _ => return None,
        };
        r.done().then_some(a)
    }
}

impl FilletView {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u32(self.stake).u8(self.round).u32(self.hits).u32(self.required).u8(self.mistakes).u8(self.gap).u8(self.key).f32(self.clock.unwrap_or(-1.0)).u8(self.state);
        match self.duel {
            None => w.u8(0),
            Some(d) => {
                w.u8(1).u32(d.bet).u32(d.seed as u32).u32((d.seed >> 32) as u32).u8(d.foe.unwrap_or(NOBODY)).f32(d.seconds);
                // A race of more than two: a trailing part.
                if d.want > 2 || d.rivals().count() > 1 {
                    w.u8(d.want).u8(d.rivals[0]).u8(d.rivals[1]).u8(d.rivals[2]);
                }
                &mut w
            }
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<FilletView> {
        let mut r = R(b);
        let v = FilletView {
            stake: r.u32()?,
            round: r.u8()?,
            hits: r.u32()?,
            required: r.u32()?,
            mistakes: r.u8()?,
            gap: r.u8()?,
            key: r.u8()?,
            clock: Some(r.f32()?).filter(|c| *c >= 0.0),
            state: r.u8()?,
            duel: match r.u8()? {
                0 => None,
                _ => Some(DuelView { bet: r.u32()?, seed: r.u32()? as u64 | (r.u32()? as u64) << 32, foe: Some(r.u8()?).filter(|f| *f != NOBODY), seconds: r.f32()?, want: 2, rivals: [NOBODY; 3] }),
            },
        };
        let mut v = v;
        if let (Some(d), false) = (v.duel.as_mut(), r.done()) {
            d.want = r.u8()?;
            d.rivals = [r.u8()?, r.u8()?, r.u8()?];
            if let (NOBODY, Some(f)) = (d.rivals[0], d.foe) {
                d.rivals[0] = f;
            }
        }
        r.done().then_some(v)
    }
}


// ---- the plugin: views in, views out, the watchers' panel ----------------------------

/// The lines a watcher sees of `name`'s table [design: the words are NVForever's].
pub fn summary(tables: &Tables, name: &str, game: u8, blob: &[u8]) -> Vec<String> {
    use fnv_util::words::{tr, trf};
    let mut out = Vec::new();
    match game {
        game::DARTS => {
            let Some(v) = DartsView::decode(blob) else { return out };
            let stake = if v.stake > 0 { trf(" for {n} caps", &[("n", &v.stake)]) } else { String::new() };
            let mut line = trf("{name}'s darts{stake}:", &[("name", &name), ("stake", &stake)]);
            for (i, (who, score, darts)) in v.sides.iter().enumerate() {
                let who = if *who == DARTS_AI { tr("Opponent").to_string() } else { tables.name(*who) };
                let up = if i as u8 == v.up && v.winner.is_none() { "*" } else { "" };
                let thrown: Vec<String> = darts.iter().map(|h| h.label()).collect();
                line.push_str(&format!(" {up}{who} {score}{}", if thrown.is_empty() { String::new() } else { format!(" [{}]", thrown.join(" ")) }));
            }
            out.push(line);
            if let Some(w) = v.winner {
                let who = v.sides.get(w as usize).map(|s| if s.0 == DARTS_AI { tr("The opponent").to_string() } else { tables.name(s.0) }).unwrap_or_default();
                out.push(trf("  {who} checked out", &[("who", &who)]));
            } else if v.open_seat {
                out.push(tr("  Open darts at the same board to throw against them").to_string());
            }
        }
        game::FILLET => {
            let Some(v) = FilletView::decode(blob) else { return out };
            if let Some(d) = v.duel.filter(|d| d.foe.is_none()) {
                out.push(trf("{name} challenges anyone to five finger fillet for {n} caps", &[("name", &name), ("n", &d.bet)]));
                out.push(tr("  Open the same knife to match the bet").to_string());
                return out;
            }
            let state = match v.state {
                0 => tr("about to start").to_string(),
                2 => trf("round {n} done", &[("n", &v.round)]),
                3 => tr("won").to_string(),
                4 => tr("lost").to_string(),
                _ => trf("round {r}/3, {h}/{q} stabs, {m} mistakes", &[("r", &v.round), ("h", &v.hits), ("q", &v.required), ("m", &v.mistakes)]),
            };
            if let Some((d, foe)) = v.duel.and_then(|d| d.foe.map(|f| (d, f))) {
                let foe = if tables.me == Some(foe) { tr("you").to_string() } else { tables.name(foe) };
                out.push(trf("{name} races {foe} at five finger fillet for {n} caps: {state}, {s} s", &[("name", &name), ("foe", &foe), ("n", &d.bet), ("state", &state), ("s", &format!("{:.1}", d.seconds))]));
                return out;
            }
            out.push(trf("{name} at five finger fillet: {state}", &[("name", &name), ("state", &state)]));
        }
        game::POOL => return crate::pool::summary(tables, name, blob),
        _ => {}
    }
    out
}

#[derive(Component)]
struct WatchPanel;

pub struct MatchViewsPlugin;

impl Plugin for MatchViewsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tables>().init_resource::<OpenTable>().add_systems(Update, (take_views, presence, publish, watch_panel).chain().in_set(nvf_play::PlaySet::Ui));
    }
}

/// The others' views, from their [`game::VIEW`] actions: a view that does not read as its
/// game's is ignored, an empty one drops the player's.
pub(crate) fn take_views(time: Res<Time<Real>>, mut tables: ResMut<Tables>, open: Res<OpenTable>, mut heard: Local<Vec<(u8, u8)>>) {
    let now = time.elapsed_secs();
    // The matches' own actions are read only by an open table; with none open they are not
    // kept (the backlog would grow all session, and an old Join would replay at a later table).
    let mine = open.0.map(|o| o.0);
    if tables.actions_in.iter().any(|a| matches!(a.2, game::DARTS | game::POOL | game::FILLET) && Some(a.2) != mine) {
        tables.actions_in.retain(|a| !matches!(a.2, game::DARTS | game::POOL | game::FILLET) || Some(a.2) == mine);
    }
    // Who left which table matters only for the table open here.
    let at = open.0.map(|o| o.1);
    tables.left.retain(|l| Some(l.1) == at);
    tables.ended.retain(|_, e| Some(e.0) == at);
    if at.is_none() {
        tables.new_run.clear();
        tables.host_again = false;
    }
    for (from, table, blob) in tables.take_actions(game::VIEW) {
        // For everyone, not for a table: that player's game started again, its run's number.
        if table == game::EVERYONE {
            if let [run] = blob[..] {
                tables.started_again(from, run, at.is_some());
            }
            continue;
        }
        match read_view(&blob) {
            Some(None) => {
                // A new run closing the table is not its old run leaving the match.
                if !tables.left.contains(&(from, table)) && !tables.new_run.contains(&from) {
                    tables.left.push((from, table));
                }
                tables.here.remove(&from);
                tables.seen.remove(&from);
            }
            Some(Some((g, v))) if v.is_empty() && is_beat_game(g) => {
                tables.seen.remove(&from);
                tables.here.insert(from, (table, g, now));
            }
            Some(Some((g, v))) if view_reads(g, v) => {
                if !heard.contains(&(from, g)) {
                    heard.push((from, g));
                    info!("co-op matches: {} is at {} ({table:#010X})", tables.name(from), game::word(g));
                }
                if let Some(end) = view_end(g, v).filter(|_| Some(table) == at) {
                    tables.ended.insert(from, (table, end));
                }
                tables.seen.insert(from, (table, g, v.to_vec(), now));
            }
            _ => {}
        }
    }
    heard.retain(|(p, g)| tables.at_table(*p) == Some(*g));
}

/// Whether the owner of the match at `table` is gone for good: it said it left that table
/// ([`owner_left`]), its game started again ([`Tables::new_run`]: the new run knows no
/// match), or it is no longer around (it left the session or the place). An owner still
/// around that said nothing has only stalled, a lost link included: its match is still its
/// own to settle.
pub fn owner_gone(t: &Tables, owner: u8, table: u32) -> bool {
    owner_left(t, owner, table) || t.new_run.contains(&owner) || !t.around.contains(&owner)
}

/// How a staked match at `owner`'s `table` ends for a player who joined it, `None` while it
/// goes on: by the owner's word if it gave one; else, the owner gone, by how it went, which
/// every seat heard alike from the host. `quiet`: the owner's view has been away a while.
pub fn joined_end(t: &Tables, owner: u8, table: u32, quiet: bool) -> Option<End> {
    if let Some(end) = t.end_heard(owner, table) {
        Some(end)
    } else if owner_left(t, owner, table) {
        Some(End::Left(vec![owner]))
    } else if t.over || t.host_again {
        Some(End::Back)
    } else {
        (t.new_run.contains(&owner) || quiet && owner_gone(t, owner, table)).then_some(End::Back)
    }
}

/// How a staked match ends for its owner when seat `from` is gone: `dropped`, without a word
/// ([`Tables::take_dropped`]), or having said it leaves.
pub fn seat_end(from: u8, dropped: bool) -> End {
    if dropped {
        End::Back
    } else {
        End::Left(vec![from])
    }
}

/// Whether `owner` said it left `table` while this player had it open. It stays true if
/// the owner opens a table again, this one included: the match it left is over.
pub fn owner_left(t: &Tables, owner: u8, table: u32) -> bool {
    t.left.contains(&(owner, table))
}

/// Whether a seat unheard for [`SEAT_ABSENT`] is counted as left: a player whose link is
/// only lost for now is waited for (and its time starts again when it is back); any other
/// silent seat has left.
pub fn seat_left(t: &Tables, p: u8) -> bool {
    !t.lost.contains(&p)
}

/// Whether the owner's view answers a joined player's Leave: the stake counts it as gone
/// (it left a staked match), or its seat is no longer among the players (the match was
/// called off, or went on without it).
pub fn leave_told(players: &[u8], bets: Option<&StakeView>, me: u8) -> bool {
    bets.is_some_and(|b| matches!(&b.end, Some(End::Left(gone)) if gone.contains(&me))) || !players.contains(&me)
}

/// Seconds a seated player's table may stay unheard before its owner counts it as left
/// (its view comes every [`super::VIEW_EVERY`] and is dropped after [`VIEW_STALE`]) [design].
pub const SEAT_ABSENT: f32 = 8.0;

/// The seats of the match this player owns at its open table: the other players, if it is
/// the owner of a darts or pool match that has them.
fn seated_others(out: &(u32, u8, Vec<u8>), me: u8) -> Vec<u8> {
    let (owner, players) = match out.1 {
        game::DARTS => DartsView::decode(&out.2).map(|v| (v.owner, v.players)),
        game::POOL => crate::pool::PoolView::decode(&out.2).map(|v| (v.owner, v.players)),
        _ => None,
    }
    .unwrap_or((u8::MAX, Vec::new()));
    if owner != me {
        return Vec::new();
    }
    players.into_iter().filter(|p| *p != me && *p != DARTS_AI).collect()
}

/// A seated player whose game drops out (its table's view stops coming) leaves the match as
/// if it had said so: the owner's own Leave handling ends the match and tells the others. A
/// seat whose game started again is gone at once, and it did not leave ([`Tables::dropped`]):
/// the new run never paid the stake.
pub(crate) fn presence(mut tables: ResMut<Tables>, real: Res<Time<Real>>, mut missing: Local<std::collections::HashMap<u8, f32>>) {
    let now = real.elapsed_secs();
    let Some(out) = tables.out.clone().filter(|_| tables.on) else {
        missing.clear();
        return;
    };
    let others = seated_others(&out, tables.me.unwrap_or(0));
    missing.retain(|p, _| others.contains(p));
    let around = tables.around.clone();
    // The owner's Leave handling takes these ([`Tables::take_dropped`]).
    tables.dropped.retain(|p| others.contains(p));
    let new_run = tables.new_run.clone();
    if !out.2.is_empty() {
        // This player's own table: a run from before a match has no part in the next one.
        tables.new_run.clear();
    }
    for p in others {
        let beat = tables.here.get(&p).is_some_and(|(t, g, at)| *t == out.0 && *g == out.1 && now - at < VIEW_STALE);
        let here = beat || tables.view(p).is_some_and(|v| v.0 == out.0 && v.1 == out.1);
        let again = new_run.contains(&p);
        if here && !again {
            missing.remove(&p);
            continue;
        }
        // A lost link is waited for, and the seat's time starts again when it is back (its
        // heartbeat comes a moment after its link).
        if !again && !seat_left(&tables, p) {
            missing.insert(p, now);
            continue;
        }
        let since = *missing.entry(p).or_insert(now);
        if again || now - since >= SEAT_ABSENT {
            missing.remove(&p);
            // Gone without a word: nobody takes its stake.
            if (again || !around.contains(&p)) && !tables.dropped.contains(&p) {
                tables.dropped.push(p);
            }
            warn!("co-op matches: {} dropped out of the {} match: counted as left", tables.name(p), game::word(out.1));
            let blob = if out.1 == game::DARTS { DartsAction::Leave.encode() } else { crate::pool::PoolAction::Leave.encode() };
            tables.actions_in.push((p, out.0, out.1, blob));
        }
    }
}

/// An earlier offer can cross a later one. Once agreed, only the actual
/// debit matters, including a match agreed for nothing.
fn offered_caps(st: &crate::stake::Stake) -> bool {
    st.open() && st.offers.iter().any(|&v| v > 0)
}

/// What this player's table shows, for the others: whichever match table is open.
#[allow(clippy::type_complexity)]
pub(crate) fn publish(
    mut tables: ResMut<Tables>,
    mut open: ResMut<OpenTable>,
    time: nvf_play::pause::AidTime,
    real: Res<Time<Real>>,
    (darts, fillet, pool, foe): (Option<Res<crate::minigames::DartsScreen>>, Option<Res<crate::minigames::FilletScreen>>, Option<Res<crate::pool::PoolScreen>>, Option<Res<crate::darts_foes::DartsOpponent>>),
) {
    let now = time.elapsed_secs();
    let me = tables.me.unwrap_or(0);
    let mut out: Option<(u32, u8, Vec<u8>)> = None;
    let mut at: Option<(u8, u32)> = None;
    let mut offered = false;
    if let Some(d) = darts.as_deref().and_then(|d| d.0.as_ref()) {
        at = Some((game::DARTS, d.board));
        let foe = foe.as_deref().and_then(|o| o.0.as_ref()).filter(|o| o.board == d.board && !o.gone).map(|o| o.actor.0);
        out = crate::minigames::darts_view(d, me, now, foe).map(|v| (d.board, game::DARTS, v.encode()));
        if d.joined.is_some() {
            offered = d.bets.as_ref().is_some_and(offered_caps);
            out = Some((d.board, game::DARTS, Vec::new()));
        }
    }
    if let Some(f) = fillet.as_deref().and_then(|f| f.0.as_ref()) {
        at = Some((game::FILLET, f.knife));
        out = crate::minigames::fillet_view(f).map(|v| (f.knife, game::FILLET, v.encode()));
    }
    if let Some(p) = pool.as_deref().and_then(|p| p.0.as_ref()) {
        at = Some((game::POOL, p.table_ref));
        out = crate::pool::pool_view(p, me, now).map(|v| (p.table_ref, game::POOL, v.encode()));
        if p.joined.is_some() {
            offered = p.stakes.bets.as_ref().is_some_and(offered_caps);
            out = Some((p.table_ref, game::POOL, Vec::new()));
        }
    }
    open.set_if_neq(OpenTable(at));
    let held = darts.as_deref().and_then(|d| d.0.as_ref()).is_some_and(|d| d.staked()) || pool.as_deref().and_then(|p| p.0.as_ref()).is_some_and(|p| p.stakes.open());
    if tables.stake_held != held {
        tables.stake_held = held;
    }
    if tables.stake_offered != offered {
        tables.stake_offered = offered;
    }
    if tables.out != out {
        if out.is_none() {
            tables.close_view();
        }
        tables.out = out;
    }
    tables.send_view(real.elapsed_secs());
}

/// The watchers' panel: the near players' match tables.
fn watch_panel(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut tables: ResMut<Tables>,
    open: Res<OpenTable>,
    mut panel: Query<(&mut Text, &mut Visibility, &mut TextColor), With<WatchPanel>>,
) {
    let now = time.elapsed_secs();
    tables.seen.retain(|_, v| now - v.3 < VIEW_STALE);
    tables.here.retain(|_, v| now - v.2 < VIEW_STALE);
    let mut lines = Vec::new();
    if tables.on {
        for p in tables.near.clone() {
            if let Some((_, g, b)) = tables.view(p).filter(|(t, g, _)| open.0 != Some((*g, *t))) {
                lines.extend(summary(&tables, &tables.name(p), g, b));
            }
        }
    }
    let text = lines.join("\n");
    match panel.single_mut() {
        Ok((mut t, mut vis, mut colour)) => {
            colour.set_if_neq(TextColor(crate::match_lobby::hud_text_colour()));
            if t.0 != text {
                t.0 = text.clone();
            }
            vis.set_if_neq(if text.is_empty() { Visibility::Hidden } else { Visibility::Inherited });
        }
        Err(_) if !text.is_empty() => {
            commands.spawn((
                WatchPanel,
                Node { position_type: PositionType::Absolute, right: Val::Px(16.0), top: Val::Px(16.0), max_width: Val::Percent(45.0), padding: UiRect::axes(Val::Px(22.0), Val::Px(8.0)), border_radius: BorderRadius::all(Val::Px(14.0)), ..default() },
                crate::match_lobby::soft_backing(0.55),
                Text::new(text),
                TextFont { font_size: FontSize::Px(15.0), ..default() },
                TextColor(crate::match_lobby::hud_text_colour()),
                GlobalZIndex(30),
            ));
        }
        Err(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(owner: u8, players: Vec<u8>) -> DartsView {
        DartsView { owner, stake: 0, sides: vec![(owner, 301, Vec::new())], up: 0, turn_over: false, winner: None, aim: (0.0, 0.0), stuck: Vec::new(), open_seat: false, draw: 0, released: 0, flights: Vec::new(), foe: 0, players, teams: false, thrower: 0, lobby: None, bets: None }
    }

    fn step(t: &mut Tables, local: &mut std::collections::HashMap<u8, f32>, now: f32) {
        let out = t.out.clone().unwrap();
        let others = seated_others(&out, t.me.unwrap());
        local.retain(|p, _| others.contains(p));
        for p in others {
            if t.view(p).is_some_and(|v| v.0 == out.0 && v.1 == out.1) {
                local.remove(&p);
                continue;
            }
            let since = *local.entry(p).or_insert(now);
            if now - since >= SEAT_ABSENT {
                local.remove(&p);
                t.actions_in.push((p, out.0, out.1, DartsAction::Leave.encode()));
            }
        }
    }

    #[test]
    fn a_seated_player_whose_view_stops_is_counted_as_left_after_a_while() {
        let mut t = Tables { on: true, me: Some(0), ..Tables::default() };
        t.out = Some((7, game::DARTS, view(0, vec![0, 1]).encode()));
        let mut gone = std::collections::HashMap::new();
        t.seen.insert(1, (7, game::DARTS, Vec::new(), 0.0));
        step(&mut t, &mut gone, 1.0);
        assert!(t.actions_in.is_empty(), "heard: still there");
        t.seen.clear();
        step(&mut t, &mut gone, 2.0);
        step(&mut t, &mut gone, 2.0 + SEAT_ABSENT - 1.0);
        assert!(t.actions_in.is_empty(), "not yet");
        step(&mut t, &mut gone, 2.0 + SEAT_ABSENT);
        assert_eq!(t.actions_in, vec![(1, 7, game::DARTS, DartsAction::Leave.encode())]);
    }

    #[test]
    fn a_joined_player_says_it_is_there_with_the_game_byte_alone() {
        let blob = view_blob(game::DARTS, &[]);
        assert_eq!(read_view(&blob), Some(Some((game::DARTS, &[][..]))));
        assert!(is_beat_game(game::DARTS) && is_beat_game(game::POOL) && !is_beat_game(game::FILLET));
        assert!(!view_reads(game::DARTS, &[]), "it is no view of a board");
    }

    #[test]
    fn a_leaving_player_waits_for_the_owners_word() {
        let bets = |agreed, gone: Vec<u8>| StakeView { seats: Vec::new(), agreed, end: (!gone.is_empty()).then_some(End::Left(gone)) };
        assert!(!leave_told(&[0, 1], Some(&bets(None, Vec::new())), 1), "the owner has not heard the Leave yet");
        assert!(!leave_told(&[0, 1], Some(&bets(Some(50), Vec::new())), 1), "agreed meanwhile: the stake is taken first, then the answer");
        assert!(leave_told(&[0, 1], Some(&bets(Some(50), vec![1])), 1), "left a staked match: its stake is lost");
        assert!(leave_told(&[], None, 1), "called off before any stake");
        assert!(leave_told(&[0, 2], Some(&bets(None, Vec::new())), 1), "its seat is gone");
    }

    #[test]
    fn an_owner_that_only_stalled_is_not_gone() {
        let mut t = Tables { on: true, me: Some(1), near: vec![0], around: vec![0], ..Tables::default() };
        assert!(!owner_gone(&t, 0, 7), "near and silent: stalled");
        t.near.clear();
        assert!(!owner_gone(&t, 0, 7), "its link is lost for now: still around, still its match");
        t.left.push((0, 9));
        assert!(!owner_gone(&t, 0, 7), "it left another table");
        t.left.push((0, 7));
        assert!(owner_gone(&t, 0, 7) && owner_left(&t, 0, 7), "it said it left this table");
        t.left.clear();
        t.around.clear();
        assert!(owner_gone(&t, 0, 7), "gone from the session or the place");
    }

    /// An app with the matches' view systems, this player `me` with `out` open.
    fn app(me: u8, out: (u32, u8, Vec<u8>)) -> App {
        let mut app = App::new();
        app.init_resource::<Time<Real>>();
        app.insert_resource(OpenTable(Some((out.1, out.0))));
        app.insert_resource(Tables { on: true, me: Some(me), around: vec![0, 1, 2, 3], out: Some(out), ..Tables::default() });
        app.add_systems(Update, (take_views, presence).chain());
        app
    }

    fn hear(app: &mut App, from: u8, table: u32, blob: Vec<u8>) {
        app.world_mut().resource_mut::<Tables>().actions_in.push((from, table, game::VIEW, blob));
    }

    #[test]
    fn a_seat_whose_game_started_again_is_gone_without_a_word() {
        let mut app = app(0, (7, game::DARTS, view(0, vec![0, 1, 2]).encode()));
        hear(&mut app, 1, 7, view_blob(game::DARTS, &[]));
        hear(&mut app, 2, 7, view_blob(game::DARTS, &[]));
        app.update();
        assert!(app.world().resource::<Tables>().actions_in.is_empty(), "both are there");
        // Player 1's game crashed and is back in the session within the wait: around, its
        // link not lost, its last heartbeat still fresh.
        hear(&mut app, 1, game::EVERYONE, vec![1]);
        app.update();
        let mut t = app.world_mut().resource_mut::<Tables>();
        assert_eq!(t.actions_in, vec![(1, 7, game::DARTS, DartsAction::Leave.encode())]);
        let dropped = t.take_dropped(1);
        assert_eq!(seat_end(1, dropped), End::Back, "its new run never paid: nobody takes its stake");
        assert!(!t.take_dropped(1), "once");
        assert!(t.new_run.is_empty(), "the next match at this table is not its old run's");
        assert_eq!(seat_end(2, t.take_dropped(2)), End::Left(vec![2]), "a player that says it leaves loses its stake");
    }

    #[test]
    fn a_new_run_is_forgotten_while_no_table_is_open() {
        let mut app = app(0, (7, game::DARTS, view(0, vec![0]).encode()));
        app.insert_resource(OpenTable(None));
        hear(&mut app, 1, game::EVERYONE, vec![1]);
        app.update();
        assert!(app.world().resource::<Tables>().new_run.is_empty());
    }

    #[test]
    fn a_restart_said_twice_counts_once() {
        let mut app = app(2, (7, game::DARTS, Vec::new()));
        hear(&mut app, 1, game::EVERYONE, vec![1]);
        app.update();
        assert_eq!(joined_end(app.world().resource::<Tables>(), 1, 7, false), Some(End::Back));
        // The new run plays at its board, and this guest's stream starts again: the host says
        // the old restart once more.
        app.world_mut().resource_mut::<Tables>().joined_stake(1);
        assert_eq!(joined_end(app.world().resource::<Tables>(), 1, 7, false), None);
        hear(&mut app, 1, 7, staked(None));
        hear(&mut app, 1, game::EVERYONE, vec![1]);
        app.update();
        let t = app.world().resource::<Tables>();
        assert!(t.new_run.is_empty() && t.seen.contains_key(&1), "its match goes on");
        // Its next restart is another.
        hear(&mut app, 1, game::EVERYONE, vec![2]);
        app.update();
        assert_eq!(joined_end(app.world().resource::<Tables>(), 1, 7, false), Some(End::Back));
    }

    #[test]
    fn a_new_host_run_ends_a_guests_own_board_and_anothers() {
        // At this guest's own board: the host's seat left without a word, not by its choice.
        let mut own = app(1, (7, game::DARTS, view(1, vec![1, 0]).encode()));
        hear(&mut own, 0, 7, view_blob(game::DARTS, &[]));
        own.update();
        assert!(!own.world().resource::<Tables>().host_again);
        hear(&mut own, 0, game::EVERYONE, vec![1]);
        own.update();
        let mut t = own.world_mut().resource_mut::<Tables>();
        assert!(t.host_again, "the owner settles by this first");
        let dropped = t.take_dropped(0);
        assert_eq!(seat_end(0, dropped), End::Back, "nobody takes the host's stake");
        // At another guest's board, the host no part of the match.
        let mut other = app(2, (7, game::DARTS, Vec::new()));
        hear(&mut other, 0, game::EVERYONE, vec![1]);
        other.update();
        assert_eq!(joined_end(other.world().resource::<Tables>(), 1, 7, false), Some(End::Back));
    }

    fn staked(end: Option<End>) -> Vec<u8> {
        let mut v = view(0, vec![0, 1, 2, 3]);
        v.bets = Some(StakeView { seats: Vec::new(), agreed: Some(50), end });
        view_blob(game::DARTS, &v.encode())
    }

    #[test]
    fn closing_waits_for_a_joined_offer_until_the_stake_is_known() {
        let mut st = crate::stake::Stake::new(false, 600, [1]);
        st.heard(1, 600, Some(0), false);
        assert_eq!(st.accept(), Some(0));
        let mut t = Tables { on: true, host: true, me: Some(0), out: Some((7, game::POOL, Vec::new())), stake_offered: offered_caps(&st), ..default() };
        assert!(!t.waits_to_close());
        assert!(st.raise());
        assert_eq!(st.accept(), Some(60));
        t.stake_offered = offered_caps(&st);
        assert!(t.waits_to_close());
        st.heard(1, 600, Some(0), true);
        assert_eq!(st.agreed, Some(0));
        t.stake_offered = offered_caps(&st);
        assert!(!t.waits_to_close(), "the earlier zero offer won the race");
        t.stake_held = true;
        t.out = Some((7, game::DARTS, view(0, vec![0, 1]).encode()));
        assert!(!t.waits_to_close(), "the host owns this board");
    }

    #[test]
    fn the_agreed_seats_survive_a_roster_change_and_a_closed_board() {
        let b = StakeView {
            seats: vec![(0, 100, Some(30)), (1, 100, Some(30)), (2, 100, Some(30)), (4, 100, Some(30))],
            agreed: Some(30),
            end: Some(End::Left(vec![2])),
        };
        // Seat 3 left before agreement. Seat 4 was never at the board.
        for me in [0, 1] {
            let mut stake = crate::stake::Stake::new(false, 100, (0..4).filter(|p| *p != me));
            b.update_offers(&mut stake);
            b.keep_seats(&mut stake);
            let end = b.end.clone().unwrap().among(&stake.seats(me));
            assert_eq!(stake.players(), 3);
            assert_eq!(end.pays(me, 30, stake.players()), 45);
        }
    }

    #[test]
    fn first_agreement_in_the_final_view_costs_the_leaver_the_stake() {
        let mut guest = crate::stake::Stake::new(false, 600, [0]);
        guest.heard(0, 600, Some(60), false);
        guest.auto_match();
        assert_eq!(guest.accept(), Some(60));
        let mut v = view(0, Vec::new());
        v.bets = Some(StakeView {
            seats: vec![(0, 600, Some(60)), (1, 600, Some(60))],
            agreed: Some(60),
            end: Some(End::Left(vec![1])),
        });
        let last = DartsView::decode(&v.encode()).unwrap();
        assert!(last.players.is_empty());
        let b = last.bets.unwrap();
        b.update_offers(&mut guest);
        guest.heard(0, 600, b.agreed, true);
        assert_eq!(guest.agreed, Some(60));
        b.keep_seats(&mut guest);
        let end = b.end.unwrap().among(&guest.seats(1));
        assert_eq!(end.pays(1, 60, guest.players()), 0);
        assert_eq!(end.pays(0, 60, guest.players()), 120);
    }

    #[test]
    fn every_seat_settles_by_the_owners_word() {
        // Players 1 and 2 at player 0's board; player 3 dropped. Player 1's game still lists
        // it, player 2's does not any more: before, one took a share and the other did not.
        let ends: Vec<Option<End>> = [(1, vec![0, 2, 3]), (2, vec![0, 1])]
            .into_iter()
            .map(|(me, around)| {
                let mut app = app(me, (7, game::DARTS, Vec::new()));
                app.world_mut().resource_mut::<Tables>().around = around;
                hear(&mut app, 0, 7, staked(None));
                app.update();
                assert_eq!(joined_end(app.world().resource::<Tables>(), 0, 7, true), None, "it goes on");
                // The end and the owner's leaving after it, read in one frame.
                hear(&mut app, 0, 7, staked(Some(End::Back)));
                hear(&mut app, 0, 7, Vec::new());
                app.update();
                joined_end(app.world().resource::<Tables>(), 0, 7, false)
            })
            .collect();
        assert_eq!(ends, vec![Some(End::Back), Some(End::Back)]);
    }

    #[test]
    fn a_gone_owner_ends_the_match_by_how_it_went() {
        let t = || Tables { on: true, me: Some(1), around: vec![0, 2], ..Tables::default() };
        assert_eq!(joined_end(&t(), 0, 7, true), None, "only stalled");
        assert_eq!(joined_end(&Tables { left: vec![(0, 7)], ..t() }, 0, 7, false), Some(End::Left(vec![0])), "it said it left");
        assert_eq!(joined_end(&Tables { new_run: vec![0], ..t() }, 0, 7, false), Some(End::Back), "its game started again");
        assert_eq!(joined_end(&Tables { around: vec![2], ..t() }, 0, 7, true), Some(End::Back), "out of the session");
        assert_eq!(joined_end(&Tables { over: true, ..t() }, 0, 7, false), Some(End::Back), "the session ended: at once, before the autosave");
        let won = Tables { over: true, ended: [(0, (7, End::Won(vec![0])))].into(), ..t() };
        assert_eq!(joined_end(&won, 0, 7, false), Some(End::Won(vec![0])), "a match already won stays won");
    }

    #[test]
    fn a_table_closing_sends_its_last_view_first() {
        let mut t = Tables { on: true, me: Some(0), ..Tables::default() };
        t.out = Some((7, game::DARTS, vec![1]));
        t.send_view(1.0);
        // The match ended just after: its view is still held back when the table closes.
        t.out = Some((7, game::DARTS, vec![2]));
        t.send_view(1.0 + VIEW_GAP / 2.0);
        t.close_view();
        t.send_view(1.0 + VIEW_GAP / 2.0);
        let blobs: Vec<Vec<u8>> = t.actions_out.iter().map(|a| a.2.clone()).collect();
        assert_eq!(blobs, vec![vec![game::DARTS, 1], vec![game::DARTS, 2], Vec::new()]);
        assert_eq!(t.actions_out[2].0, 7, "the table it left");
    }

    #[test]
    fn a_staked_match_waits_for_a_lost_link() {
        let t = Tables { on: true, me: Some(0), around: vec![1, 2], lost: vec![2, 4], ..Tables::default() };
        assert_eq!(t.waits_for(&[0, 1, 2]), Some(2));
        assert_eq!(t.waits_for(&[0, 1]), None, "player 4 is not in this match");
    }

    #[test]
    fn a_stakes_end_reads_back() {
        for end in [None, Some(End::Won(vec![1, 3])), Some(End::Left(vec![2])), Some(End::Back)] {
            let v = StakeView { seats: vec![(0, 500, Some(50)), (1, 300, None)], agreed: Some(50), end };
            let mut w = W::default();
            v.write(&mut w);
            let mut r = R(&w.0);
            assert_eq!(StakeView::read(&mut r), Some(v));
            assert!(r.done());
        }
        // No seats, no stake; then won by nobody, left by nobody, and an end there is not.
        for end in [[1, 0], [2, 0], [9, 0]] {
            let mut w = W::default();
            w.u8(0).u32(NO_OFFER).u8(end[0]).u8(end[1]);
            assert_eq!(StakeView::read(&mut R(&w.0)), None, "{end:?}");
        }
    }

    #[test]
    fn a_seat_with_a_lost_link_is_waited_for() {
        let mut t = Tables { on: true, me: Some(0), near: vec![1], around: vec![1], ..Tables::default() };
        assert!(seat_left(&t, 1), "near and silent");
        t.near.clear();
        assert!(seat_left(&t, 1), "far and silent: it walked off");
        t.lost.push(1);
        assert!(!seat_left(&t, 1), "its link is lost for now");
        t.lost.clear();
        t.around.clear();
        assert!(seat_left(&t, 1), "gone from the session");
    }

    #[test]
    fn only_the_owner_watches_its_seats() {
        assert_eq!(seated_others(&(7, game::DARTS, view(0, vec![0, 1, 2]).encode()), 0), vec![1, 2]);
        assert!(seated_others(&(7, game::DARTS, view(0, vec![0, 1]).encode()), 1).is_empty(), "a joined player does not");
        assert!(seated_others(&(7, game::DARTS, view(0, vec![0, DARTS_AI]).encode()), 0).is_empty(), "the house's player is no seat");
    }
}
