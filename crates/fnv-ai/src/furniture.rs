//! Which furniture an actor may be given, decided before a choice or a reservation
//! (docs/spec-notes/furniture.md §9) [design]:
//!
//! - **Compatibility**, for casual and for assigned furniture: a creature the assets give
//!   no clip for a piece (`Fit::Unsupported`) does not get it. `Fit::Unknown` stays
//!   permissive, and a person is never `Unsupported`.
//! - **The crucifix is not casual furniture**: a piece with an enabled marker of ID 10 is
//!   left out of sandbox choices and of a Sleep or Eat package's search. It stays open to
//!   what a package names or links to, so the crucified stay on their crosses, and to a
//!   patrol point, a Find and a Use Item At, whose searches are for what their package
//!   asks. An enabled marker 10 anywhere on a model counts; the one model with it has one
//!   marker (furniture.md §2).
//! - **A bed chosen is one the actor may sleep in** ([`may_sleep_in`], #5582): unowned, or
//!   owned by the actor (its base or the reference itself) or by a faction it is in at the
//!   rank the reference asks for; a reference with no owner of its own takes its cell's.
//!   Only for beds a sandbox or a Sleep package's search chooses; what a package names or
//!   links to is used whoever owns it, and seats and idle markers are not held to their
//!   owner (docs/spec-notes/furniture.md §10).
//!
//! - **Not what its script keeps the actor off** (#8294): a piece whose own script has
//!   an OnActivate block that never calls `Activate` for this actor
//!   (`Game::furniture_script_refuses`, read without running it) is left out of sandbox
//!   choices and of a Sleep or Eat package's search, with or without the facts below.
//!   What a package names or links to is as before (docs/spec-notes/furniture.md §11).
//!
//! - **A work spot is used only with a clip** (#7147): furniture whose enabled markers are
//!   all standing work spots (ID 22, `FurnitureFacts::work_spot`) is not for an actor the
//!   idles have no clip for there. With none for anyone that is known beforehand, casual or
//!   assigned; with one that asks something of the actor, it is asked of the piece its
//!   package names, when it is there ([`Eligibility::weigh_spot`]).
//! - **Who stands at a work spot stays standing** (#7147): a Travel package begun by an
//!   actor that already stands at the spot it names, where its package before kept it
//!   standing, does not put it on ([`Eligibility::package_changes`]) [hypothesis].
//!   Who is kept off a spot by either rule stands at it, turned the way it faces
//!   ([`Eligibility::spot_heading`]; docs/spec-notes/furniture.md §7, Work spots).
//!
//! The facts come from the caller ([`Ai::set_furniture_facts`](crate::Ai::set_furniture_facts));
//! without them the rules that need them (all but the bed's and the script's) exclude
//! nothing. The filter draws no random numbers: it only shortens the lists a choice is made from.

use fnv_game::game::Game;
use fnv_sim::furniture_facts::{ActorKind, Fit, FurnitureFacts, WorkSpot};
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The condition functions about being on the furniture, or changing from moment to moment
/// (`fnv_actor::furniture::func`): GetSitting, GetSleeping, GetFurnitureMarkerID,
/// IsCurrentFurnitureRef, IsCurrentFurnitureObj, GetCurrentAIProcedure, GetRandomPercent.
/// [`Eligibility::weigh_spot`] takes them to hold: the facts have asked the piece's, and
/// the others are not what keeps an actor off for good [design].
const ON_THE_SPOT: [u16; 7] = [0x9F, 0x31, 0xA0, 0xA2, 0xA3, 0x8F, 0x4D];

/// What others hold, for a choice of furniture or an idle marker (#5544): each object
/// with the actors other than the one choosing that have it kept for them by the AI or
/// that the game has on it, the player too ([`crate::Ai::held`]). One more actor may
/// have an object while fewer than [`Eligibility::users_at_once`] hold it: one for an
/// idle marker, a chair or a bed, a seat each on a bench [design: furniture.md §5,
/// question 3; the engine seats by the same rule].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Held(BTreeMap<FormId, BTreeSet<FormId>>);

impl Held {
    /// `user` holds `object`.
    pub fn add(&mut self, object: FormId, user: FormId) {
        self.0.entry(object).or_default().insert(user);
    }

    /// How many hold `object`.
    pub fn users(&self, object: FormId) -> usize {
        self.0.get(&object).map_or(0, BTreeSet::len)
    }

    /// Who holds `object`.
    pub(crate) fn of(&self, object: FormId) -> impl Iterator<Item = FormId> + '_ {
        self.0.get(&object).into_iter().flatten().copied()
    }

    /// Whether one more actor may have `object`.
    pub fn open(&self, game: &Game, eligibility: &Eligibility, object: FormId) -> bool {
        self.users(object) < eligibility.users_at_once(game, object)
    }
}

/// The marker ID of the crucifix (furniture.md §2).
pub const CRUCIFIX_MARKER: u8 = 10;

/// Whether `actor` may choose the bed `bed` for itself: nobody owns it (neither the
/// reference nor its cell), or the actor counts as its owner (`Game::counts_as_owner`:
/// the owner is the actor's base or the actor, or a faction it is in at the required
/// rank) [observed: the AI observer's owned_bed_sandbox / owned_bed_control pair of
/// 2026-12-03, #5582; documented: GECK wiki, Reference ownership]. Reads the live owner,
/// so SetOwnership and SetCellOwnership count. Draws no random numbers.
pub(crate) fn may_sleep_in(game: &Game, actor: FormId, bed: FormId) -> bool {
    game.ownership(bed).is_none_or(|o| game.counts_as_owner(actor, &o))
}

/// What the furniture is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// Chosen by the actor: a sandbox's seat or bed, a Sleep or Eat package's search.
    Casual,
    /// Named by a package, a link or a patrol point; looked for by a Find or a Use Item At.
    Assigned,
}

/// The answer for one actor and one piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    /// Allowed because nothing is known either way.
    Unknown,
    Excluded(&'static str),
}

/// The reasons a line of the log gives.
pub const REASON_CASUAL_MARKER: &str = "casual-marker-10";
pub const REASON_NO_CLIPS: &str = "no-clips-for-skeleton";
pub const REASON_SPOT_NO_CLIPS: &str = "work-spot-without-clip";
/// It stood at the work spot when its Travel package to it began (#7147).
pub const REASON_STANDS_AT_SPOT: &str = "stands-at-work-spot";
pub const REASON_NO_EVIDENCE: &str = "no-evidence";
pub const REASON_SCRIPT: &str = "script-does-not-activate";
/// The reference is flagged Ignored By Sandbox (XIBS): a sandbox never sees it (#7351),
/// so no other rule is asked of it (#8893).
pub const REASON_IGNORED_BY_SANDBOX: &str = "ignored-by-sandbox";

/// The rule itself: its parts, in the order the log's reason gives them.
pub fn decide(facts: &dyn FurnitureFacts, kind: ActorKind, skeleton: &str, base: FormId, context: Context) -> Decision {
    if context == Context::Casual && facts.marker_ids(base).is_some_and(|m| m.contains(&CRUCIFIX_MARKER)) {
        return Decision::Excluded(REASON_CASUAL_MARKER);
    }
    // The tree has no clip there for anyone. [hypothesis; furniture.md §7, Work spots]
    if facts.work_spot(base).is_some_and(|w| w.ways.is_empty()) {
        return Decision::Excluded(REASON_SPOT_NO_CLIPS);
    }
    match facts.fit(kind, skeleton, base) {
        Fit::Supported => Decision::Allowed,
        Fit::Unknown => Decision::Unknown,
        Fit::Unsupported => Decision::Excluded(REASON_NO_CLIPS),
    }
}

/// A decision to report: once per actor, piece and reason when something was excluded, once per
/// actor when nothing is known ([`crate::AiEvent::FurnitureEligibility`]).
pub(crate) struct Note {
    pub(crate) actor: FormId,
    pub(crate) furniture: FormId,
    pub(crate) decision: &'static str,
    pub(crate) reason: &'static str,
}

/// The facts, and what has been reported of them.
#[derive(Default)]
pub struct Eligibility {
    facts: Option<Arc<dyn FurnitureFacts>>,
    reported: BTreeSet<(FormId, FormId, &'static str)>,
    /// The work spot each actor was last kept standing at, and why.
    standing: BTreeMap<FormId, (FormId, &'static str)>,
    /// The work spot each actor stood at when its package began.
    stood: BTreeMap<FormId, FormId>,
    pub(crate) notes: Vec<Note>,
}

impl Eligibility {
    pub(crate) fn set_facts(&mut self, facts: Arc<dyn FurnitureFacts>) {
        self.facts = Some(facts);
    }

    fn note(&mut self, actor: FormId, furniture: FormId, decision: Decision) {
        let (key, decision, reason) = match decision {
            Decision::Allowed => return,
            Decision::Unknown => (FormId(0), "unknown", REASON_NO_EVIDENCE),
            Decision::Excluded(why) => (furniture, "excluded", why),
        };
        if self.reported.insert((actor, key, reason)) {
            self.notes.push(Note { actor, furniture, decision, reason });
        }
    }

    /// Tell, once per actor and piece, that a sandbox left these pieces of furniture out
    /// for their XIBS flag. Asked with or without the assets' facts.
    pub(crate) fn note_ignored_by_sandbox(&mut self, actor: FormId, references: impl IntoIterator<Item = FormId>) {
        for r in references {
            self.note(actor, r, Decision::Excluded(REASON_IGNORED_BY_SANDBOX));
        }
    }

    /// Of `references`, the furniture `actor` may not choose for itself. Empty without
    /// facts, and when every piece is allowed.
    pub(crate) fn excluded_casual(&mut self, game: &Game, actor: FormId, references: impl Iterator<Item = FormId>) -> BTreeSet<FormId> {
        let mut out = BTreeSet::new();
        let facts = self.facts.clone();
        // Read once a piece is around: an actor's record is decoded on first asking.
        let mut who = None;
        for r in references {
            let Some(base) = game.world.placed.get(r).map(|p| p.base).filter(|b| game.data.furniture.contains_key(b)) else { continue };
            // Its own script's OnActivate block never activates it for this actor
            // (furniture.md §11, #8294): asked with or without the assets' facts.
            if game.furniture_script_refuses(actor, r) {
                self.note(actor, r, Decision::Excluded(REASON_SCRIPT));
                out.insert(r);
                continue;
            }
            let Some(facts) = facts.as_ref() else { continue };
            let (kind, skeleton) = who.get_or_insert_with(|| Self::who(game, actor));
            let d = decide(&**facts, *kind, skeleton, base, Context::Casual);
            self.note(actor, r, d);
            if matches!(d, Decision::Excluded(_)) {
                out.insert(r);
            }
        }
        out
    }

    /// How many actors may use `reference` at once ([`FurnitureFacts::users_at_once`]):
    /// one for anything that is not furniture, and without facts.
    pub fn users_at_once(&self, game: &Game, reference: FormId) -> usize {
        let Some(facts) = self.facts.as_ref() else { return 1 };
        let Some(base) = game.world.placed.get(reference).map(|p| p.base).filter(|b| game.data.furniture.contains_key(b)) else { return 1 };
        facts.users_at_once(base).max(1)
    }

    /// What the facts say of the placed `reference` as a work spot.
    fn work_spot(&self, game: &Game, reference: FormId) -> Option<&WorkSpot> {
        self.facts.as_ref()?.work_spot(game.world.placed.get(reference)?.base)
    }

    /// `actor` is at `reference`, which its package names: whether it gets on it when it is
    /// a work spot, or is kept standing at it ([`Eligibility::fits_assigned`] answers so
    /// from now on). Asked here and not beforehand, as the idles' conditions can be about
    /// the actor and the moment.
    ///
    /// - No clip it may play there: it stands [observed: observer check
    ///   7147-wrangler-dealers-stand-at-marker, run o38: the Atomic Wrangler's roulette
    ///   dealer read GetSitting 0 for the whole game hour; his marker's one clip asks for a
    ///   value of his own that his script raises only with the second of its two Travel
    ///   packages. Hypothesis: that the missing clip is why he stood in the first one, and
    ///   so the rule for every spot].
    /// - It stood at it already when its package began ([`Eligibility::package_changes`]).
    pub(crate) fn weigh_spot(&mut self, game: &mut Game, actor: FormId, reference: FormId) {
        self.standing.remove(&actor);
        let Some(ways) = self.work_spot(game, reference).map(|w| w.ways.clone()) else { return };
        let has_clip = ways.iter().any(|way| way.iter().all(|idle| game.idle_allowed_but_for(actor, *idle, &ON_THE_SPOT)));
        if !has_clip {
            self.standing.insert(actor, (reference, REASON_SPOT_NO_CLIPS));
        } else if self.stood.get(&actor) == Some(&reference) {
            self.standing.insert(actor, (reference, REASON_STANDS_AT_SPOT));
        }
    }

    /// `actor` holds standing at `reference`, a point of its patrol that it does not get
    /// onto: remembered when that is a work spot.
    pub(crate) fn holds_at(&mut self, game: &Game, actor: FormId, reference: FormId) {
        if self.work_spot(game, reference).is_some() {
            self.standing.insert(actor, (reference, REASON_STANDS_AT_SPOT));
        }
    }

    /// The work spot `actor` was last kept standing at.
    pub(crate) fn standing_at(&self, actor: FormId) -> Option<FormId> {
        self.standing.get(&actor).map(|s| s.0)
    }

    /// `actor`'s package changes. `stood`: the work spot it stands at, kept off it by its
    /// old package, that the new one, a Travel, sends it to: it goes on standing there
    /// [observed: the roulette dealer's second Travel package, begun where he stood, with
    /// his clip's condition met, did not seat him either (run o38). Hypothesis: that a
    /// Travel which begins at its place is done without its furniture being taken; kept to
    /// work spots and to who was standing there under the package before, as an actor that
    /// is put beside its spot on load does get on it (the barkeepers, #7148)].
    pub(crate) fn package_changes(&mut self, actor: FormId, stood: Option<FormId>) {
        self.standing.remove(&actor);
        match stood {
            Some(spot) => self.stood.insert(actor, spot),
            None => self.stood.remove(&actor),
        };
    }

    /// The way `actor` faces at `reference` when it is a work spot it is kept standing at;
    /// `None` for anything else.
    pub(crate) fn spot_heading(&self, game: &Game, actor: FormId, reference: FormId) -> Option<f32> {
        if self.standing_at(actor) != Some(reference) {
            return None;
        }
        let turn = self.work_spot(game, reference)?.heading;
        let own = game.world.peek(reference).map_or_else(|| game.world.placed.get(reference).map_or(0.0, |p| p.rot[2]), |s| s.rot[2]);
        Some((own + turn).rem_euclid(std::f32::consts::TAU))
    }

    /// The entry points of the placed furniture `reference` that nobody has, `others`
    /// being where the others who use it are ([`FurnitureFacts::free_entries`]): none
    /// without facts.
    pub(crate) fn free_entries(&self, game: &Game, reference: FormId, others: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let (Some(facts), Some(p)) = (self.facts.as_ref(), game.world.placed.get(reference)) else { return Vec::new() };
        // Where it is now, as the walk to it goes ([`crate::goal::place_of_ref`]).
        let (pos, rot, scale) = game.world.peek(reference).map_or((p.pos, p.rot, p.scale), |s| (s.pos, s.rot, s.scale));
        facts.free_entries(p.base, pos, rot[2], scale.unwrap_or(1.0), others)
    }

    /// What the actor is and the skeleton it has.
    fn who(game: &Game, actor: FormId) -> (ActorKind, String) {
        let kind = match fnv_game::live_reads::is_creature(game, actor) {
            Some(true) => ActorKind::Creature,
            Some(false) => ActorKind::Person,
            None => ActorKind::Unresolved,
        };
        (kind, fnv_game::live_reads::skeleton_model(game, actor))
    }

    /// Whether `actor` may be given `reference`, which its package names or looks for:
    /// yes for anything that is not furniture.
    pub(crate) fn fits_assigned(&mut self, game: &Game, actor: FormId, reference: FormId) -> bool {
        let Some(facts) = self.facts.clone() else { return true };
        let Some(base) = fnv_game::functions::base_of(game, reference).filter(|b| game.data.furniture.contains_key(b)) else { return true };
        let (kind, skeleton) = Self::who(game, actor);
        let d = match self.standing.get(&actor) {
            Some((spot, why)) if *spot == reference => Decision::Excluded(why),
            _ => decide(&*facts, kind, &skeleton, base, Context::Assigned),
        };
        self.note(actor, reference, d);
        !matches!(d, Decision::Excluded(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Table(Fit, Option<Vec<u8>>);

    impl FurnitureFacts for Table {
        fn marker_ids(&self, _: FormId) -> Option<&[u8]> {
            self.1.as_deref()
        }
        fn fit(&self, _: ActorKind, _: &str, _: FormId) -> Fit {
            self.0
        }
    }

    const BASE: FormId = FormId(0x100);

    #[test]
    fn the_two_rules_answer_apart() {
        let seat = Table(Fit::Supported, Some(vec![11, 12]));
        assert_eq!(decide(&seat, ActorKind::Creature, "s", BASE, Context::Casual), Decision::Allowed);
        assert_eq!(decide(&seat, ActorKind::Creature, "s", BASE, Context::Assigned), Decision::Allowed);
        // The cross: not chosen, but kept when assigned.
        let cross = Table(Fit::Supported, Some(vec![CRUCIFIX_MARKER]));
        assert_eq!(decide(&cross, ActorKind::Creature, "s", BASE, Context::Casual), Decision::Excluded(REASON_CASUAL_MARKER));
        assert_eq!(decide(&cross, ActorKind::Creature, "s", BASE, Context::Assigned), Decision::Allowed);
        // No clips: out either way.
        let none = Table(Fit::Unsupported, Some(vec![11]));
        assert_eq!(decide(&none, ActorKind::Creature, "s", BASE, Context::Casual), Decision::Excluded(REASON_NO_CLIPS));
        assert_eq!(decide(&none, ActorKind::Creature, "s", BASE, Context::Assigned), Decision::Excluded(REASON_NO_CLIPS));
    }

    /// A work spot with no clip is nobody's, whatever fits; the skeleton is not asked (#7147).
    #[test]
    fn a_work_spot_without_a_clip_is_given_to_nobody() {
        struct Spot(WorkSpot);
        impl FurnitureFacts for Spot {
            fn marker_ids(&self, _: FormId) -> Option<&[u8]> {
                Some(&[22])
            }
            fn fit(&self, _: ActorKind, _: &str, _: FormId) -> Fit {
                Fit::Supported
            }
            fn work_spot(&self, _: FormId) -> Option<&WorkSpot> {
                Some(&self.0)
            }
        }
        for context in [Context::Casual, Context::Assigned] {
            assert_eq!(decide(&Spot(WorkSpot::default()), ActorKind::Person, "s", BASE, context), Decision::Excluded(REASON_SPOT_NO_CLIPS));
            // One with a clip is for whoever may play it (`Eligibility::weigh_spot`).
            assert_eq!(decide(&Spot(WorkSpot { heading: 0.0, ways: vec![vec![FormId(9)]] }), ActorKind::Person, "s", BASE, context), Decision::Allowed);
        }
    }

    #[test]
    fn what_is_not_known_stays_allowed() {
        let unread = Table(Fit::Unknown, None);
        assert_eq!(decide(&unread, ActorKind::Unresolved, "", BASE, Context::Casual), Decision::Unknown);
        assert_eq!(decide(&unread, ActorKind::Unresolved, "", BASE, Context::Assigned), Decision::Unknown);
    }

    #[test]
    fn each_piece_is_reported_once_and_unknown_once_per_actor() {
        let mut e = Eligibility::default();
        let (a, b, f, g) = (FormId(1), FormId(2), FormId(3), FormId(4));
        for _ in 0..3 {
            e.note(a, f, Decision::Excluded(REASON_NO_CLIPS));
            e.note(a, f, Decision::Allowed);
            e.note(a, g, Decision::Unknown);
            e.note(a, f, Decision::Unknown);
        }
        e.note(b, f, Decision::Excluded(REASON_NO_CLIPS));
        let lines: Vec<_> = e.notes.iter().map(|n| (n.actor, n.furniture, n.decision)).collect();
        assert_eq!(lines, [(a, f, "excluded"), (a, g, "unknown"), (b, f, "excluded")]);
    }
}
