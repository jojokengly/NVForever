//! Perk entry points: a perk the player has changes a number the game is about to use
//! (docs/spec-notes/perk-entry-points.md; aid items' in docs/spec-notes/aid-items.md §10,
//! experience's in docs/spec-notes/experience.md §2, combat's through
//! `fnv_combat::damage::PerkHooks`).
//!
//! An entry point effect of a PERK names the entry point, a function (Set, Add,
//! Multiply …) and its parameters; the function is applied to the value the game has
//! calculated [documented: GECK wiki Entry Point, "the Add Value function … modify the
//! current value"]. Which code is which entry point [documented: GECK wiki
//! GetNthPerkEntryFunction, "Entry Function Codes" 0–73; observed: the one perk of the
//! masters with code 23 is Chem Resistant, "50% less likely to develop an addiction",
//! Multiply 0.5; code 25 is Chemist, "chems … last twice as long", Multiply 2; code 44
//! is Lead Belly, "50% less radiation when consuming", Multiply 0.5].
//!
//! Each entry point has up to two argument tabs besides the perk owner's: the weapon and
//! the target for weapon damage, the attacker and its weapon for the defender's DT and so
//! on [documented: GECK wiki GetPerkModifier, each entry function's additional arguments;
//! observed: Cowboy's weapon damage entry tests IsInList on tab 1 and Animal Control's
//! GetIsCreatureType on tab 2; Hit the Deck's DT entry tests IsWeaponSkillType Explosives
//! on tab 2]. The conditions of each tab run on that tab's form with the owner as their
//! target, the owner's on the owner with the other actor as their target
//! ([`Game::entry_ops`]) [hypothesis: the targets].
//!
//! Rules that are ours [hypothesis]: of a perk with several ranks only the entries of the
//! highest rank owned apply (the masters' ranked entries each hold the whole bonus,
//! Demolition Expert 1.2, 1.4, 1.6); entries apply in ascending priority, then perk
//! FormID; an entry with conditions on a tab the caller has no form for is not applied;
//! every tab's conditions must pass.

use crate::data::{GameData, PerkEffect, PerkEntry};
use crate::game::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// The guest and weapon whose entry conditions are running, never saved.
#[derive(Clone, Copy)]
pub(crate) struct GuestPerkHit {
    pub actor: FormId,
    pub weapon: FormId,
}

/// "Adjust Limb Damage" [documented: GECK wiki Entry Point, the name; observed: the
/// two perks of FalloutNV.esm with code 6 are the trait Small Frame, "your limbs are
/// more easily crippled", Multiply 1.25, and the challenge perk Tough Guy, "breaking
/// bones has led them to become stronger", Multiply 0.8; hypothesis: it runs for the
/// actor whose limb is hit] (`Game::damage_limb`, docs/spec-notes/crippled-limbs.md).
pub const ADJUST_LIMB_DAMAGE: u8 = 6;
/// "Adjust Experience Points" [documented: GECK wiki Entry Point, "Run when the player
/// gains any experience", the example Swift Learner; observed: Swift Learner's and
/// Skilled's entries have code 9] (`crate::experience::award`).
pub const ADJUST_EXPERIENCE_POINTS: u8 = 9;
/// "Adjust Gained Skill Points" [documented: GECK wiki Entry Point, "Run when the player
/// gains a level; Modifies the skill rate of the player", the example Educated; observed:
/// the two entries of the masters with code 10 are Educated's Add 2, "two more skill
/// points every time you advance in level", and Logan's Loophole's Set 0 under GetLevel >
/// 30, "after 30 you can kiss … skill points goodbye"] (`crate::levelup::points_for`).
pub const ADJUST_GAINED_SKILL_POINTS: u8 = 10;
/// "Adjust Book Skill Points" [documented: GECK wiki Entry Point, "Run when the actor
/// reads a book; Modifies the skill points gained", the example Comprehension; observed:
/// Comprehension's one entry has code 11, Add 1]. Read when a skill book is
/// (`crate::books`, docs/spec-notes/skill-books.md §3).
pub const ADJUST_BOOK_SKILL_POINTS: u8 = 11;
/// "Modify Addiction Chance" [observed: Chem Resistant; documented: GECK wiki Entry
/// Point, "Run when the actor takes a drug"].
pub const MODIFY_ADDICTION_CHANCE: u8 = 23;
/// "Modify Positive Chem Duration" (Vegas) [observed: Chemist; documented: GECK wiki
/// Entry Point, "Modifies the duration of the ingestible"].
pub const MODIFY_POSITIVE_CHEM_DURATION: u8 = 25;
/// "Modify Radiation Consumed" [observed: Lead Belly; documented: GECK wiki Entry
/// Point, "Modifies the radiation from ingestibles"].
pub const MODIFY_RADIATION_CONSUMED: u8 = 44;
/// Multiplies the health an ingestible restores (Better Healing × 1.2, Cardiac Arrest
/// × 1.25) [observed: the original game, captures `pk_better_healing*` 2026-10-25: a
/// Stimpak's and a Brahmin Wellington's healing × 1.2 at every Medicine and Survival
/// tried; the GECK wiki's "natural healing rate" has nothing to act on, the player does
/// not heal by itself] (perk-entry-points.md §14).
pub const MODIFY_RECOVERED_HEALTH: u8 = 12;
/// "Add Leveled List On Death": "Adds a leveled list to the target's inventory when the
/// player kills someone" [documented: GECK wiki Perk, the list of entry points; code 21,
/// GetNthPerkEntryFunction; tab 1 Target, GetPerkModifier] (`crate::death_items`).
pub const ADD_LEVELED_LIST_ON_DEATH: u8 = 21;

/// Entry point functions [observed: see `EntryPointDef::function`; hypothesis for the
/// names]. The masters use only 1–3 on numbers, 8 (EPFT 3, a leveled list) and 9 (EPFT
/// 4, a script: the activate choices) [observed: every PERK of FalloutNV.esm and the
/// five add-ons].
pub const SET_VALUE: u8 = 1;
pub const ADD_VALUE: u8 = 2;
pub const MULTIPLY_VALUE: u8 = 3;
/// The other number functions the GECK offers, numbered by its Function list's order
/// [hypothesis: that order gives 8 Add Leveled List and 9 Add Activate Choice, as the
/// masters' entries show; no entry of the masters or the add-ons uses 4–7 or 12–14, so
/// their codes and parameter layouts are not checked against data].
pub const ADD_RANGE_TO_VALUE: u8 = 4;
pub const ADD_ACTOR_VALUE_MULT: u8 = 5;
pub const ABSOLUTE_VALUE: u8 = 6;
pub const NEGATIVE_ABSOLUTE_VALUE: u8 = 7;
pub const SET_TO_ACTOR_VALUE_MULT: u8 = 12;
pub const MULTIPLY_ACTOR_VALUE_MULT: u8 = 13;
pub const MULTIPLY_1_PLUS_ACTOR_VALUE_MULT: u8 = 14;

/// The combat entry points (`fnv_combat::damage::PerkHooks` and the engine's weapon
/// figures) [documented: GECK wiki GetNthPerkEntryFunction, the codes; Entry Point, what
/// each modifies]. Which the engine asks for, with which tabs:
/// docs/spec-notes/perk-entry-points.md §2.
pub const CALCULATE_WEAPON_DAMAGE: u8 = 0;
pub const CALCULATE_MY_CRITICAL_HIT_CHANCE: u8 = 1;
pub const CALCULATE_MY_CRITICAL_HIT_DAMAGE: u8 = 2;
pub const CALCULATE_TO_HIT_CHANCE: u8 = 8;
pub const CALCULATE_GUN_SPREAD: u8 = 34;
pub const MODIFY_ENEMY_CRITICAL_HIT_CHANCE: u8 = 36;
pub const RELOAD_SPEED: u8 = 37;
pub const EQUIP_SPEED: u8 = 38;
pub const ACTION_POINT_COST: u8 = 40;
pub const MODIFY_ATTACK_SPEED: u8 = 43;
pub const KNOCKDOWN_CHANCE: u8 = 52;
pub const MODIFY_WEAPON_STRENGTH_REQ: u8 = 53;
pub const MODIFY_AIMING_MOVE_SPEED: u8 = 54;
pub const MODIFY_DAMAGE_THRESHOLD_DEFENDER: u8 = 56;
pub const MODIFY_CHANCE_FOR_AMMO_ITEM: u8 = 57;
pub const MODIFY_DAMAGE_THRESHOLD_ATTACKER: u8 = 58;
pub const MODIFY_THROWING_VELOCITY: u8 = 59;
pub const MODIFY_ITEM_DAMAGE: u8 = 68;

/// The entry points of locks, terminals, sneaking, weight and travel
/// (docs/spec-notes/perk-entry-points.md §7) [documented: GECK wiki
/// GetNthPerkEntryFunction, the codes; Entry Point, what each does; observed: the perks'
/// entries]: Ignore Locked Terminal (Computer Whiz, Set 1), Ignore Running During
/// Detection (Silent Running, Set 1), Ignore Broken Lock (Infiltrator, Set 1), Get Max
/// Carry Weight (Hoarder, Add 25), Has Fast Travel Always (Long Haul, Set 1), Modify Light
/// Items (Pack Rat, Set 1), Adjust Heavy Weapon Weight (Heavyweight, Multiply 0.5).
pub const IGNORE_LOCKED_TERMINAL: u8 = 20;
pub const GET_MAX_CARRY_WEIGHT: u8 = 22;
pub const IGNORE_RUNNING_DURING_DETECTION: u8 = 31;
pub const IGNORE_BROKEN_LOCK: u8 = 32;
pub const HAS_FAST_TRAVEL_ALWAYS: u8 = 51;
pub const MODIFY_LIGHT_ITEMS: u8 = 55;
pub const ADJUST_HEAVY_WEAPON_WEIGHT: u8 = 73;

/// The entry points of mines, explosions, throws and movement (docs/spec-notes/
/// perk-entry-points.md §8) [documented: GECK wiki GetNthPerkEntryFunction, the codes;
/// Entry Point, what each does; observed: the perks' entries]: Calculate Mine Explode
/// Chance (Light Step Set 0; In My Footsteps Set 0; ED-E's Light Step Set 0 under GetIsID
/// conditions), Modify Run Speed (Travel Light × 1.1, Tunnel Runner × 1.25, Implant M-5 ×
/// 1.2, Atomic! × 1.25, Stealth Suit Mk II × 1.2, each with its own conditions), Adjust
/// Explosion Radius (Splash Damage × 1.25).
pub const CALCULATE_MINE_EXPLODE_CHANCE: u8 = 4;
pub const MODIFY_RUN_SPEED: u8 = 42;
pub const ADJUST_EXPLOSION_RADIUS: u8 = 72;

/// The entry points of kills, the HUD, repair and drinking (docs/spec-notes/
/// perk-entry-points.md §9) [documented: GECK wiki GetNthPerkEntryFunction, the codes;
/// Entry Point, what each does; observed: the perks' one entry each, no conditions]:
/// Adjust Drinking Radiation (Implant Y-3 × 0.01), Has Meltdown (Meltdown Set 1), See Enemy
/// Health (Living Anatomy Set 1), Has Jury Rigging (Jury Rigging Set 1).
pub const ADJUST_DRINKING_RADIATION: u8 = 26;
pub const HAS_MELTDOWN: u8 = 46;
pub const SEE_ENEMY_HEALTH: u8 = 47;
pub const HAS_JURY_RIGGING: u8 = 48;

/// The unarmed special moves (docs/spec-notes/perk-entry-points.md §11) [documented: GECK
/// wiki GetNthPerkEntryFunction, codes 61–66; observed: Legion Assault 61, Ranger Takedown
/// 62, Scribe Counter 64, Khan Trick 65 and 66, each Set 1 with no conditions].
pub const HAS_UNARMED_FORWARD_POWER_ATTACK: u8 = 61;
/// The companion perks' entry points (Enhanced Sensors, Spotter, Search and Mark)
/// [documented: GECK wiki Perk entry points] (perk-entry-points.md §13).
pub const HAS_IMPROVED_DETECTION: u8 = 69;
pub const HAS_IMPROVED_SPOTTING: u8 = 70;
pub const HAS_IMPROVED_ITEM_DETECTION: u8 = 71;
pub const HAS_UNARMED_BACK_POWER_ATTACK: u8 = 62;
pub const HAS_UNARMED_CROUCHED_POWER_ATTACK: u8 = 63;
pub const HAS_UNARMED_COUNTER_ATTACK: u8 = 64;
pub const HAS_UNARMED_LEFT_POWER_ATTACK: u8 = 65;
pub const HAS_UNARMED_RIGHT_POWER_ATTACK: u8 = 66;

/// The weight Adjust Heavy Weapon Weight starts at: "a Weapon which weighs 10.0 lbs or more
/// (after the DecreaseWeight Weapon Mod effect)" [documented: GECK wiki Entry Point].
pub const HEAVY_WEAPON_WEIGHT: f32 = 10.0;

/// What one entry does to the value, its parameters resolved for this use (an actor
/// value read, a range rolled).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Set(f64),
    Add(f64),
    Mul(f64),
    Abs,
    NegAbs,
}

impl Op {
    pub fn apply(self, v: f64) -> f64 {
        match self {
            Op::Set(x) => x,
            Op::Add(x) => v + x,
            Op::Mul(x) => v * x,
            Op::Abs => v.abs(),
            Op::NegAbs => -v.abs(),
        }
    }
}

/// Whether an entry point function takes two numbers, read from the entry's EPFD bytes and
/// not from [`crate::data::EntryPointDef::value`] ([`resolve`]).
pub fn two_values(function: u8) -> bool {
    matches!(function, ADD_RANGE_TO_VALUE | ADD_ACTOR_VALUE_MULT | SET_TO_ACTOR_VALUE_MULT | MULTIPLY_ACTOR_VALUE_MULT | MULTIPLY_1_PLUS_ACTOR_VALUE_MULT)
}

/// An entry's first number, as [`resolve`] reads it: the low end of a range, the actor
/// value's code of an actor value function, else the entry's one value.
pub fn first_value(ep: &crate::data::EntryPointDef) -> Option<f32> {
    if !two_values(ep.function) {
        return ep.value;
    }
    let bytes = <[u8; 4]>::try_from(ep.raw.get(0..4)?).ok()?;
    match actor_value_code(bytes).filter(|_| ep.function != ADD_RANGE_TO_VALUE) {
        Some(code) => Some(f32::from(code)),
        None => Some(f32::from_le_bytes(bytes)),
    }
}

/// Change an entry's first number, as [`first_value`] reads it.
pub fn set_first_value(ep: &mut crate::data::EntryPointDef, v: f32) {
    if two_values(ep.function) {
        set_field(ep, 0, v);
    } else {
        ep.value = Some(v);
    }
}

/// An entry's second number, only of a two-value function: the high end of a range, the
/// factor of an actor value function.
pub fn second_value(ep: &crate::data::EntryPointDef) -> Option<f32> {
    let bytes = ep.raw.get(4..8).and_then(|b| <[u8; 4]>::try_from(b).ok()).unwrap_or_default();
    two_values(ep.function).then_some(f32::from_le_bytes(bytes))
}

/// Change a two-value entry's second number; nothing for any other function.
pub fn set_second_value(ep: &mut crate::data::EntryPointDef, v: f32) {
    if two_values(ep.function) {
        set_field(ep, 4, v);
    }
}

fn set_field(ep: &mut crate::data::EntryPointDef, at: usize, v: f32) {
    if ep.raw.len() < 8 {
        ep.raw.resize(8, 0);
    }
    ep.raw[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// The EPFD of Add Range To Value (low, high) and of the actor value functions (the
/// actor value's code as an integer or integral float, the factor) [hypothesis: two 4-byte fields].
fn two_fields(raw: &[u8]) -> Option<([u8; 4], [u8; 4])> {
    Some((<[u8; 4]>::try_from(raw.get(0..4)?).ok()?, <[u8; 4]>::try_from(raw.get(4..8)?).ok()?))
}

// Preserve integer selectors and accept integral floats from modded perks (#8899).
// Narrowing float bits directly to u16 can turn the selector into Aggression.
fn actor_value_code(bytes: [u8; 4]) -> Option<u16> {
    if let Ok(code) = u16::try_from(u32::from_le_bytes(bytes)) {
        return Some(code);
    }
    let code = f32::from_le_bytes(bytes);
    (code.fract() == 0.0 && (0.0..=f32::from(u16::MAX)).contains(&code)).then_some(code as u16)
}

/// One entry's function as an [`Op`]: `av` reads the owner's actor value, `roll` gives a
/// number uniform in [0, 1). `None`: not a number function, or its parameters are
/// missing. Add Range To Value adds a number rolled between its two; the actor value
/// functions take the actor value × the factor and add it, set the value to it,
/// multiply by it, or multiply by 1 + it [hypothesis: as their names say].
pub fn resolve(ep: &crate::data::EntryPointDef, av: &mut dyn FnMut(u16) -> f64, roll: &mut dyn FnMut() -> f64) -> Option<Op> {
    let value = ep.value.map(f64::from);
    Some(match ep.function {
        SET_VALUE => Op::Set(value?),
        ADD_VALUE => Op::Add(value?),
        MULTIPLY_VALUE => Op::Mul(value?),
        ADD_RANGE_TO_VALUE => {
            let (lo, hi) = two_fields(&ep.raw)?;
            let (lo, hi) = (f32::from_le_bytes(lo) as f64, f32::from_le_bytes(hi) as f64);
            Op::Add(lo + roll() * (hi - lo))
        }
        ABSOLUTE_VALUE => Op::Abs,
        NEGATIVE_ABSOLUTE_VALUE => Op::NegAbs,
        ADD_ACTOR_VALUE_MULT | SET_TO_ACTOR_VALUE_MULT | MULTIPLY_ACTOR_VALUE_MULT | MULTIPLY_1_PLUS_ACTOR_VALUE_MULT => {
            let (code, k) = two_fields(&ep.raw)?;
            let x = av(actor_value_code(code)?) * f32::from_le_bytes(k) as f64;
            match ep.function {
                ADD_ACTOR_VALUE_MULT => Op::Add(x),
                SET_TO_ACTOR_VALUE_MULT => Op::Set(x),
                MULTIPLY_ACTOR_VALUE_MULT => Op::Mul(x),
                _ => Op::Mul(1.0 + x),
            }
        }
        _ => return None,
    })
}

/// One entry that applied: the perk, and the value after it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Applied {
    pub perk: FormId,
    pub value: f64,
}

/// The function of one entry on a value.
pub fn apply_function(function: u8, number: f64, value: f64) -> Option<f64> {
    match function {
        SET_VALUE => Some(number),
        ADD_VALUE => Some(value + number),
        MULTIPLY_VALUE => Some(value * number),
        _ => None,
    }
}

/// The player gains one rank of `perk` (AddPerk, the level-up menu's Done): the rank is
/// counted, then each Quest + Stage effect of that rank sets its quest to its stage, which
/// runs the stage's result script [hypothesis: when the rank is gained; observed: the
/// stages' scripts say "triggered by Intense Training perk rank 1" for the effect of rank
/// 0, docs/spec-notes/levelup.md §8]. The rank the player has now.
pub fn gain_rank(g: &mut Game, perk: FormId) -> u8 {
    let max_ranks = g.perk_def(perk).map_or(1, |p| p.ranks.max(1));
    let held = g.player.perks.entry(perk).or_default();
    if *held >= max_ranks {
        return *held;
    }
    if *held == 0 {
        g.player.perk_order.retain(|&p| p != perk);
        g.player.perk_order.push(perk);
    }
    *held += 1;
    let rank = *held;
    let data = g.data;
    let stages: Vec<(FormId, u8)> = data
        .perks
        .get(&perk)
        .into_iter()
        .flat_map(|p| &p.entries)
        .filter(|e| u16::from(e.rank) + 1 == u16::from(rank))
        .filter_map(|e| match e.effect {
            PerkEffect::QuestStage { quest, stage } => Some((quest, stage)),
            _ => None,
        })
        .collect();
    for (quest, stage) in stages {
        g.set_stage(quest, i32::from(stage));
    }
    rank
}

/// The abilities a perk gives at `rank`: the Ability effects of the highest rank owned
/// that has any [documented: GECK wiki GetNthPerkEntryType, entry type "Ability";
/// observed: Action Boy's rank 1 names PerkActionBoy1, Action Points +15, and its rank 2
/// PerkActionBoy2, +30, the whole bonus, so the ranks do not add up; hypothesis: as the
/// entry points' ranks above].
pub fn rank_abilities(def: &crate::data::PerkDef, rank: u8) -> Vec<FormId> {
    let at = |e: &&PerkEntry| matches!(e.effect, PerkEffect::Ability(s) if s != FormId(0)) && e.rank < rank;
    let Some(top) = def.entries.iter().filter(at).map(|e| e.rank).max() else { return Vec::new() };
    def.entries
        .iter()
        .filter(at)
        .filter(|e| e.rank == top)
        .filter_map(|e| match e.effect {
            PerkEffect::Ability(s) => Some(s),
            _ => None,
        })
        .collect()
}

/// Whether `def` gives at least one Ability at `rank` matching `pred`, without
/// allocating a `Vec` (mirrors [`rank_abilities`]).
fn has_rank_ability(def: &crate::data::PerkDef, rank: u8, mut pred: impl FnMut(FormId) -> bool) -> bool {
    let at = |e: &&PerkEntry| matches!(e.effect, PerkEffect::Ability(s) if s != FormId(0)) && e.rank < rank;
    let Some(top) = def.entries.iter().filter(at).map(|e| e.rank).max() else { return false };
    def.entries
        .iter()
        .filter(at)
        .filter(|e| e.rank == top)
        .any(|e| matches!(e.effect, PerkEffect::Ability(s) if pred(s)))
}

/// The entry points [`Game::sync_perk_weights`] brings up to date.
const WEIGHT_POINTS: [u8; 3] = [MODIFY_LIGHT_ITEMS, ADJUST_HEAVY_WEAPON_WEIGHT, GET_MAX_CARRY_WEIGHT];

/// What the player's perks give whatever else happens in the game, kept with the perks and
/// the definitions it was worked out from ([`Game::perk_memo_holds`]): the abilities, and the
/// entries of [`WEIGHT_POINTS`]. Both are asked for before every read of the player's values.
#[derive(Default)]
pub(crate) struct PerkMemo<'a> {
    data: Option<&'a GameData>,
    /// [`GameData::perk_changes`].
    changes: u64,
    perks: Vec<(FormId, u8)>,
    order: Vec<FormId>,
    abilities: Vec<(FormId, FormId)>,
    /// For each of [`WEIGHT_POINTS`] what [`Game::fixed_ops`] says.
    points: [Option<Vec<Option<Op>>>; 3],
}

impl Game<'_> {
    /// Brings [`PerkMemo`] up to date with the player's perks. False, and nothing in it may be
    /// used, while a script has changed a perk's entries or the conditions of a list: those
    /// edits are written in place, with nothing that tells of a change.
    fn perk_memo_holds(&mut self) -> bool {
        if !self.lu3.perk_edits.is_empty() || !self.one111.lists.is_empty() {
            return false;
        }
        let (data, changes) = (self.data, self.data.perk_changes());
        let (memo, perks) = (&self.perk_memo, &self.player.perks);
        if memo.data.is_some_and(|d| std::ptr::eq(d, data))
            && memo.changes == changes
            && memo.perks.len() == perks.len()
            && memo.perks.iter().zip(perks).all(|(a, b)| (&a.0, &a.1) == b)
            && memo.order == self.player.perk_order
        {
            return true;
        }
        self.perk_memo = PerkMemo {
            data: Some(data),
            changes,
            perks: self.held_perks(FormId::PLAYER_REF),
            order: self.player.perk_order.clone(),
            abilities: self.perk_abilities_of(FormId::PLAYER_REF),
            points: WEIGHT_POINTS.map(|p| self.fixed_ops(p)),
        };
        true
    }

    /// The player's entries of `point` as [`Self::entry_ops`] gives them, in the same order
    /// (`None`: an entry with no number, which changes nothing), when they depend on the perks
    /// alone; `None` when an entry has conditions, rolls or reads an actor value, so that it
    /// must be asked each time.
    fn fixed_ops(&self, point: u8) -> Option<Vec<Option<Op>>> {
        let mut found = Vec::new();
        for (&perk, &rank) in &self.player.perks {
            let Some(def) = self.data.perk(perk) else { continue };
            let max_r = rank.max(1);
            let at = |e: &&PerkEntry| matches!(&e.effect, PerkEffect::EntryPoint(ep) if ep.point == point) && e.rank < max_r;
            let Some(top) = def.entries.iter().filter(at).map(|e| e.rank).max() else { continue };
            for e in def.entries.iter().filter(|e| at(e) && e.rank == top) {
                let PerkEffect::EntryPoint(ep) = &e.effect else { continue };
                let Some(conditions) = ep.conditions.as_ref() else { continue };
                if !conditions.is_empty() || two_values(ep.function) {
                    return None;
                }
                let order = &self.player.perk_order;
                let pos = order.iter().rposition(|x| *x == perk).map_or(usize::MAX, |i| order.len() - 1 - i);
                found.push(((e.priority, pos, perk), resolve(ep, &mut |_| 0.0, &mut || 0.0)));
            }
        }
        found.sort_by_key(|(key, _)| *key);
        Some(found.into_iter().map(|(_, op)| op).collect())
    }

    /// `self.entry_point(FormId::PLAYER_REF, point, value).0` for one of [`WEIGHT_POINTS`],
    /// without going through the perks again while they are the same. An entry with
    /// conditions is asked as ever: they can read anything. So is every entry while a script
    /// listens for entry points, which hears each use.
    pub(crate) fn player_weight_entry(&mut self, point: u8, value: f64) -> f64 {
        if self.perk_memo_holds() {
            let at = WEIGHT_POINTS.iter().position(|p| *p == point);
            if let Some(ops) = at.and_then(|i| self.perk_memo.points[i].as_ref()) {
                if ops.is_empty() || !self.itr_entry_point_listening() {
                    return ops.iter().flatten().fold(value, |v, op| op.apply(v));
                }
            }
        }
        self.entry_point(FormId::PLAYER_REF, point, value).0
    }

    /// The perks `actor` holds, with their ranks: the player's own (traits included); a
    /// teammate of the player holds the teammate perks (`AddPerk perk 1` on the player),
    /// each at rank 1 [documented: GECK wiki AddPerk, forTeammates "adds the perk to the
    /// player's teammates"; hypothesis: one rank, and held only while a teammate — the
    /// masters' teammate perks (Companion Suite, the companions' quest rewards Old
    /// Vaquero, Hand of Vengeance, Calm Heart, Bonds of Steel, Causeless Rebel) have one
    /// rank, and their entry points test GetIsID of the companion they are for]. Another
    /// actor also holds the perks given to it itself (`<actor>.AddPerk perk`,
    /// `RefExtra::perks`), a perk it holds both ways counted once at the higher rank.
    pub fn held_perks(&self, actor: FormId) -> Vec<(FormId, u8)> {
        if actor == FormId::PLAYER_REF {
            return self.player.perks.iter().map(|(&p, &r)| (p, r)).collect();
        }
        let mut held: BTreeMap<FormId, u8> = self.extra.get(&actor).map(|x| x.perks.clone()).unwrap_or_default();
        if !self.player.teammate_perks.is_empty() && self.is_teammate(actor) {
            for &p in &self.player.teammate_perks {
                held.entry(p).or_insert(1);
            }
        }
        held.into_iter().collect()
    }

    /// The abilities the player's perks give now (traits included), with their perks.
    pub fn perk_abilities(&self) -> Vec<(FormId, FormId)> {
        self.perk_abilities_of(FormId::PLAYER_REF)
    }

    /// The abilities `actor`'s perks ([`Self::held_perks`]) give now, with their perks.
    pub fn perk_abilities_of(&self, actor: FormId) -> Vec<(FormId, FormId)> {
        let data = self.data;
        let mut out = Vec::new();
        for (perk, rank) in self.held_perks(actor) {
            let Some(def) = self.lu3.perk_edits.get(&perk).or_else(|| data.perk(perk)) else { continue };
            out.extend(rank_abilities(def, rank.max(1)).into_iter().map(|s| (perk, s)));
        }
        out
    }

    /// Whether a co-op guest's character stands for the player's now: Party mode's
    /// guest talk (`crate::coop_party`) or a companion leader's turn
    /// (`crate::coop_companions`). The player's perks are then the guest's, so nothing
    /// that follows them may change the host's player (#8166).
    pub fn guest_acting(&self) -> bool {
        self.party.acting.is_some() || self.coop_party.acting_stats().is_some()
    }

    /// Whether `actor`'s perk abilities need bringing up to date: the player always; an
    /// actor that is a teammate now, or that still has an ability of a teammate perk (a
    /// teammate that left the team). An ability of a teammate perk the player lost
    /// (`RemovePerk perk 1`) stays on the teammates [design: no shipped script takes one
    /// back from the player; the masters remove Companion Suite from each companion,
    /// which needs nothing here].
    pub(crate) fn wants_perk_sync(&self, actor: FormId) -> bool {
        if actor == FormId::PLAYER_REF || self.extra.get(&actor).is_some_and(|x| !x.perks.is_empty()) {
            return true;
        }
        if self.player.teammate_perks.is_empty() {
            return false;
        }
        if self.is_teammate(actor) {
            return true;
        }
        let Some(spells) = self.extra.get(&actor).map(|x| &x.spells).filter(|s| !s.is_empty()) else { return false };
        let data = self.data;
        self.player.teammate_perks.iter().filter_map(|p| data.perk(*p)).any(|d| has_rank_ability(d, 1, |a| spells.contains(&a)))
    }

    /// The player's perks' abilities follow the perks: an ability of a perk the player
    /// has joins the player's spell list (so `crate::abilities` keeps its effects on, as
    /// an authored ability's), and one of a perk the player no longer has, or a rank it
    /// has passed, leaves it and its effects end [documented: GECK wiki GetNthPerkEntryType
    /// "Ability"; observed: Good Natured's PerkGoodNatured, +5 to five non-combat skills
    /// and −5 to five combat ones, the trait's description; hypothesis: on while the perk
    /// is held, whichever way it was gained: AddPerk, the level-up menu, a trait].
    /// Logged `perks: <perk>'s ability <spell> on|off`.
    pub fn sync_perk_abilities(&mut self) {
        self.sync_perk_abilities_of(FormId::PLAYER_REF);
    }

    /// [`Self::sync_perk_abilities`] for any actor: a teammate's abilities follow the
    /// teammate perks ([`Self::held_perks`]) and end when it leaves the team.
    ///
    /// While a co-op guest acts for the player (Party mode's `PartyState::acting`, a
    /// companion leader's `coop_with_leader`) the player's perks are the guest's: the
    /// player's abilities stay as they are then, so a guest's trait is never cast on the
    /// host's player (#8166: Skilled's script adds +5 to every skill each time it starts).
    pub fn sync_perk_abilities_of(&mut self, actor: FormId) {
        if actor == FormId::PLAYER_REF && self.guest_acting() {
            return;
        }
        let kept = actor == FormId::PLAYER_REF && self.perk_memo_holds();
        let wanted = if kept { std::borrow::Cow::Borrowed(self.perk_memo.abilities.as_slice()) } else { std::borrow::Cow::Owned(self.perk_abilities_of(actor)) };
        let data = self.data;
        let have_slice = self.extra.get(&actor).map(|x| x.spells.as_slice()).unwrap_or(&[]);
        // Fast steady-state check: avoid cloning `x.spells` or allocating `stale`/`new`
        // when every wanted ability is already present and no held spell is a stale perk ability.
        let any_stale = have_slice
            .iter()
            .any(|s| data.perk_ability_spells.contains(s) && !wanted.iter().any(|w| w.1 == *s));
        let any_new = wanted.iter().any(|w| !have_slice.contains(&w.1));
        if !any_stale && !any_new {
            return;
        }
        let wanted = wanted.into_owned();
        let have: Vec<FormId> = have_slice.to_vec();
        let stale: Vec<FormId> = have
            .iter()
            .copied()
            .filter(|s| data.perk_ability_spells.contains(s) && !wanted.iter().any(|w| w.1 == *s))
            .collect();
        let new: Vec<(FormId, FormId)> = wanted.into_iter().filter(|w| !have.contains(&w.1)).collect();
        if stale.is_empty() && new.is_empty() {
            return;
        }
        let x = self.extra.entry(actor).or_default();
        x.spells.retain(|s| !stale.contains(s));
        x.dispelled.retain(|s| !stale.contains(s));
        for &(_, spell) in &new {
            if !x.spells.contains(&spell) {
                x.spells.push(spell);
            }
        }
        let who = data.name(actor);
        for spell in stale {
            tracing::info!("perks: {who}'s ability {} off", data.name(spell));
            self.dispel(actor, None, |e| e.source == spell && e.worn.is_none());
        }
        for (perk, spell) in new {
            tracing::info!("perks: {who}: {}'s ability {} on", data.name(perk), data.name(spell));
        }
    }

    /// Whether `actor` holds a perk with an entry of `point` at the rank it has, its
    /// conditions not asked: for flag entry points whose entries have none (Jury Rigging),
    /// where only a shared borrow of the game is at hand.
    pub fn holds_entry_point(&self, actor: FormId, point: u8) -> bool {
        self.holding_entry_point(actor, point).is_some()
    }

    pub(crate) fn holding_entry_point(&self, actor: FormId, point: u8) -> Option<FormId> {
        let matches = |perk, rank: u8| {
            self.perk_def(perk).is_some_and(|d| d.entries.iter().any(|e| matches!(&e.effect, PerkEffect::EntryPoint(ep) if ep.point == point) && e.rank < rank.max(1)))
        };
        if actor == FormId::PLAYER_REF {
            return self.player.perks.iter().find_map(|(&perk, &rank)| matches(perk, rank).then_some(perk));
        }
        self.held_perks(actor).into_iter().find_map(|(perk, rank)| matches(perk, rank).then_some(perk))
    }

    /// Whether the player's entries of a flag entry point (Set 1: Silent Running, Long
    /// Haul, Infiltrator, Computer Whiz) are on now.
    pub fn player_has_entry(&mut self, point: u8) -> bool {
        self.entry_point(FormId::PLAYER_REF, point, 0.0).0 != 0.0
    }

    /// The player's weight perks and carry capacity brought up to date (every frame, with
    /// the abilities): Pack Rat's Modify Light Items halves units of at most
    /// `fPackRatThreshold` (× `fPackRatModifier`) [documented: GECK wiki Entry Point, the
    /// settings' names; observed: FalloutNV.esm sets neither; the perk's text, "items with
    /// a weight of 2 or less weigh half as much", gives the defaults 2 and 0.5]; Adjust
    /// Heavy Weapon Weight multiplies weapons of [`HEAVY_WEAPON_WEIGHT`] or more
    /// (Heavyweight × 0.5); Get Max Carry Weight changes the capacity (Hoarder + 25,
    /// `crate::functions::actor::sync_carry`). Logged `perks: the player's item weights: …`
    /// when they change.
    pub fn sync_perk_weights(&mut self) {
        // A guest's perks stand for the player's: the host's weights stay (#8166).
        if self.guest_acting() {
            return;
        }
        use fnv_sim::inventory::WeightRules;
        let p = FormId::PLAYER_REF;
        let light = (self.player_weight_entry(MODIFY_LIGHT_ITEMS, 0.0) != 0.0).then(|| {
            (crate::combat::setting(self, "fPackRatThreshold", 2.0) as f32, crate::combat::setting(self, "fPackRatModifier", 0.5) as f32)
        });
        let heavy = self.player_weight_entry(ADJUST_HEAVY_WEAPON_WEIGHT, 1.0) as f32;
        // The player's weightless tweaks ride along [design: docs/design/tweaks.md].
        let t = &self.tweaks;
        let rules = WeightRules {
            light,
            heavy_weapons: ((heavy - 1.0).abs() > 1e-6).then_some((HEAVY_WEAPON_WEIGHT, heavy)),
            weightless: t.weightless_kinds,
            weightless_worn_armor: t.weightless_worn_armor,
            weightless_worn_power_armor: t.weightless_worn_power_armor,
            ammo_weight: t.hardcore_tweaks.then_some(t.hardcore_ammo_weight),
        };
        if self.world.weight_rules(p) != rules {
            let light = rules.light.map_or("light items as they are".to_string(), |(w, m)| format!("items of {w} or less x {m}"));
            let heavy = rules.heavy_weapons.map_or("heavy weapons as they are".to_string(), |(w, m)| format!("weapons of {w} or more x {m}"));
            tracing::info!("perks: the player's item weights: {light}, {heavy}");
            self.world.set_weight_rules(p, rules);
        }
        crate::functions::actor::sync_carry(self, p, crate::actor_values::CARRY_WEIGHT);
    }

    /// The entries of `point` that apply to `actor` now, in the order they apply. `tabs`:
    /// the forms of the entry point's argument tabs 1 and 2 (`None`: none known here);
    /// `other`: the actor the owner's conditions take as their target.
    pub(crate) fn entry_point_entries(&mut self, actor: FormId, point: u8, tabs: &[Option<FormId>], other: Option<FormId>) -> Vec<(FormId, PerkEntry)> {
        // Fast zero-allocation pre-scan over the actor's held perks: most entry-point
        // queries match zero perks, so avoid `held_perks` Vec/BTreeMap allocations and
        // `PerkDef` clones unless an owned perk actually carries an entry for `point` [design].
        let mut candidates: Vec<(FormId, u8)> = Vec::new();
        let guest_hit = point == KNOCKDOWN_CHANCE && self.is_coop_actor(actor);
        let data = self.data;
        let has_point = |perk: FormId, rank: u8| -> bool {
            let Some(def) = self.lu3.perk_edits.get(&perk).or_else(|| data.perk(perk)) else {
                return false;
            };
            let max_r = rank.max(1);
            def.entries
                .iter()
                .any(|e| matches!(&e.effect, PerkEffect::EntryPoint(ep) if ep.point == point) && e.rank < max_r)
        };
        if actor == FormId::PLAYER_REF {
            if self.player.perks.is_empty() {
                return Vec::new();
            }
            for (&perk, &rank) in &self.player.perks {
                if has_point(perk, rank) {
                    candidates.push((perk, rank));
                }
            }
        } else if guest_hit {
            // The list carries ids only. Never borrow teammate perks or assume a higher rank.
            for &perk in self.coop_player_perks.get(&actor).into_iter().flatten() {
                if has_point(perk, 1) {
                    candidates.push((perk, 1));
                }
            }
        } else {
            let own_empty = self.extra.get(&actor).is_none_or(|x| x.perks.is_empty());
            let teammate = !self.player.teammate_perks.is_empty() && self.is_teammate(actor);
            if own_empty && !teammate {
                return Vec::new();
            }
            if !teammate {
                if let Some(x) = self.extra.get(&actor) {
                    for (&perk, &rank) in &x.perks {
                        if has_point(perk, rank) {
                            candidates.push((perk, rank));
                        }
                    }
                }
            } else {
                for (perk, rank) in self.held_perks(actor) {
                    if has_point(perk, rank) {
                        candidates.push((perk, rank));
                    }
                }
            }
        }
        if candidates.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(FormId, PerkEntry)> = Vec::new();
        for (perk, rank) in candidates {
            // A perk whose entries a script changed reads its session copy
            // (`crate::nvse_lu3`).
            let edited = self.lu3.perk_edits.get(&perk).cloned();
            let Some(def) = edited.as_ref().or_else(|| data.perk(perk)) else { continue };
            let max_r = rank.max(1);
            let at = |e: &&PerkEntry| matches!(&e.effect, PerkEffect::EntryPoint(ep) if ep.point == point) && e.rank < max_r;
            let Some(top) = def.entries.iter().filter(at).map(|e| e.rank).max() else { continue };
            'entry: for (place, e) in def.entries.iter().enumerate().filter(|(_, e)| at(e) && e.rank == top) {
                let PerkEffect::EntryPoint(ep) = &e.effect else { continue };
                let Some(record) = ep.conditions.as_ref() else { continue };
                // Pages a script changed (One111's SetConditionFormThree…, `crate::nvse_one111`).
                let conds = self.perk_entry_conditions(perk, place, record);
                if !conds.is_empty() {
                    let label = format!("{} entry point {point}", data.name(perk));
                    let mut tab_buf = [0i8; 4];
                    let mut tab_len = 0usize;
                    let mut tab_overflow: Option<Vec<i8>> = None;
                    for (t, _) in conds.iter() {
                        if let Some(v) = tab_overflow.as_mut() {
                            if !v.contains(t) {
                                v.push(*t);
                            }
                        } else if !tab_buf[..tab_len].contains(t) {
                            if tab_len < tab_buf.len() {
                                tab_buf[tab_len] = *t;
                                tab_len += 1;
                            } else {
                                let mut v = tab_buf.to_vec();
                                v.push(*t);
                                tab_overflow = Some(v);
                            }
                        }
                    }
                    let tab_slice: &[i8] = tab_overflow.as_deref().unwrap_or(&tab_buf[..tab_len]);
                    for &tab in tab_slice {
                        let list: Vec<_> = conds.iter().filter(|(t, _)| *t == tab).map(|(_, c)| c.clone()).collect();
                        let (subject, target) = match tab {
                            0 => (Some(actor), other),
                            t if t > 0 => match tabs.get(t as usize - 1).copied().flatten() {
                                Some(f) => (Some(f), Some(actor)),
                                None => continue 'entry,
                            },
                            _ => continue 'entry,
                        };
                        // Owner conditions such as IsWeaponInList read equipment, but the
                        // stand-in has no inventory. The accepted weapon may have switched
                        // since this hit. Scope it to the condition, not event handlers.
                        let previous = self.coop_perk_hit;
                        if guest_hit {
                            self.coop_perk_hit = tabs.first().copied().flatten().map(|weapon| GuestPerkHit { actor, weapon });
                        }
                        let passed = self.conditions_pass(&list, subject, target, &label);
                        self.coop_perk_hit = previous;
                        if !passed {
                            continue 'entry;
                        }
                    }
                }
                found.push((perk, e.clone()));
            }
        }
        // Equal-priority entries execute in LIFO (reverse AddPerk) order
        // [observed: w6d6_13_perk_mod_ep34_set_add_mul_order].
        let order = &self.player.perk_order;
        found.sort_by_key(|(p, e)| {
            let pos = if actor == FormId::PLAYER_REF {
                order.iter().rposition(|x| x == p).map_or(usize::MAX, |i| order.len() - 1 - i)
            } else {
                usize::MAX
            };
            (e.priority, pos, *p)
        });
        if !found.is_empty() && self.itr_entry_point_listening() {
            let filter = tabs.iter().copied().flatten().find(|f| f.0 != 0);
            for &(perk, _) in &found {
                self.itr_entry_point(actor, point, perk, filter);
            }
        }
        found
    }

    /// Dispatch an entry already selected by the game (ext-itr.md §10).
    /// Callers check the listener before walking their results or building arguments.
    pub(crate) fn itr_entry_point(&mut self, actor: FormId, point: u8, perk: FormId, filter: Option<FormId>) {
        use fnv_script::vm::XVal;
        self.dispatch_event(
            "ITR:OnEntryPoint",
            vec![XVal::Ref(perk.0), XVal::Num(f64::from(point)), XVal::Ref(actor.0), XVal::Ref(filter.map_or(0, |f| f.0))],
            Some(actor),
        );
    }

    /// The number entries of `point` that apply to `actor` with the argument tabs `tabs`
    /// and the other actor `other` ([`Self::entry_point_entries`]), in the order they
    /// apply, with their perks.
    pub fn entry_ops(&mut self, actor: FormId, point: u8, tabs: &[Option<FormId>], other: Option<FormId>) -> Vec<(FormId, Op)> {
        let mut out = Vec::new();
        for (perk, e) in self.entry_point_entries(actor, point, tabs, other) {
            let PerkEffect::EntryPoint(ep) = &e.effect else { continue };
            // Only Add Range To Value rolls; only the actor value functions read a value.
            let op = if ep.function == ADD_RANGE_TO_VALUE {
                let rng = &mut self.rng;
                resolve(ep, &mut |_| 0.0, &mut || {
                    use rand_core::RngCore;
                    (rng.next_u32() >> 8) as f64 / (1u32 << 24) as f64
                })
            } else {
                resolve(ep, &mut |code| crate::functions::actor_value_capped(self, actor, code), &mut || 0.0)
            };
            if let Some(op) = op {
                out.push((perk, op));
            }
        }
        out
    }

    /// The value after the perk entries of `point` the actor has (no argument tabs); the
    /// perks that changed it, in order.
    pub fn entry_point(&mut self, actor: FormId, point: u8, value: f64) -> (f64, Vec<Applied>) {
        self.entry_point_with(actor, point, &[], value)
    }

    /// [`Self::entry_point`] with the argument tabs `tabs` (a weapon's entry points: the
    /// weapon at tab 1).
    pub fn entry_point_with(&mut self, actor: FormId, point: u8, tabs: &[Option<FormId>], value: f64) -> (f64, Vec<Applied>) {
        self.entry_point_with_other(actor, point, tabs, None, value)
    }

    /// [`Self::entry_point_with`] also supplying `other` as the target actor for tab-0
    /// owner conditions (e.g. `GetDetected` in `TheProfessional` / `Ninja`)
    /// [observed: w6d6p2_15_ep56_ep58_and_other_actor].
    pub fn entry_point_with_other(&mut self, actor: FormId, point: u8, tabs: &[Option<FormId>], other: Option<FormId>, value: f64) -> (f64, Vec<Applied>) {
        let mut v = value;
        let mut applied = Vec::new();
        for (perk, op) in self.entry_ops(actor, point, tabs, other) {
            v = op.apply(v);
            applied.push(Applied { perk, value: v });
        }
        (v, applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_set_add_and_multiply() {
        assert_eq!(apply_function(SET_VALUE, 0.0, 5.0), Some(0.0));
        assert_eq!(apply_function(ADD_VALUE, 2.0, 5.0), Some(7.0));
        assert_eq!(apply_function(MULTIPLY_VALUE, 0.5, 0.3), Some(0.15));
        assert_eq!(apply_function(9, 1.0, 5.0), None);
    }

    /// Made-up perks with entries of the weight points and one other: every number function,
    /// without conditions, with one that draws a number, and with one that could not be read.
    fn made_up_perk(draw: &mut impl FnMut(usize) -> usize) -> crate::data::PerkDef {
        use crate::cond::{Cmp, Condition, Operand, RunOn};
        const GET_RANDOM_PERCENT: u16 = 0x4D;
        let mut entries = Vec::new();
        for ordinal in 0..draw(4) {
            let function = [SET_VALUE, ADD_VALUE, MULTIPLY_VALUE, ABSOLUTE_VALUE, NEGATIVE_ABSOLUTE_VALUE, ADD_VALUE, ADD_RANGE_TO_VALUE, ADD_ACTOR_VALUE_MULT, 9][draw(9)];
            let lucky = Condition { cmp: Cmp::Lt, or: false, run_on: RunOn::Subject, function: GET_RANDOM_PERCENT, params: Vec::new(), rhs: Operand::Value(50.0) };
            let conditions = [Some(Vec::new()), Some(Vec::new()), Some(Vec::new()), Some(Vec::new()), Some(vec![(0, lucky)]), None][draw(6)].clone();
            let effect = if draw(4) == 0 {
                PerkEffect::Ability(FormId(0x7000 + draw(5) as u32))
            } else {
                PerkEffect::EntryPoint(crate::data::EntryPointDef {
                    point: [MODIFY_LIGHT_ITEMS, ADJUST_HEAVY_WEAPON_WEIGHT, GET_MAX_CARRY_WEIGHT, RELOAD_SPEED][draw(4)],
                    function,
                    value: (draw(8) != 0).then(|| draw(7) as f32 * 0.5 - 1.0),
                    raw: [u32::from(crate::actor_values::STRENGTH).to_le_bytes(), 3.5f32.to_le_bytes()].concat(),
                    conditions,
                    ..Default::default()
                })
            };
            entries.push(PerkEntry { rank: draw(3) as u8, priority: draw(3) as u8, effect, ordinal: ordinal as u32 });
        }
        crate::data::PerkDef { entries, ranks: 3, ..Default::default() }
    }

    /// What is kept of the player's perks answers as asking every perk does, with the same
    /// numbers drawn, while perks come, go, change rank, order and definition; and it is
    /// worked out again only when they do.
    #[test]
    fn kept_perks_answer_as_the_perks_themselves() {
        use crate::game::GameConfig;
        let plugins: &[fnv_esm::Plugin] = &[];
        let lo = fnv_esm::LoadOrder::new(plugins).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let schema = fnv_esm::Schema::load_dir(root.join("fnv")).unwrap();
        let path = root.join("script/functions.json");
        let catalog: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let mut data = GameData::build(&lo, &schema, fnv_script::FunctionTable::load(&path).unwrap(), &catalog, &refs);

        let mut state = 3u32;
        let mut draw = move |n: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as usize % n
        };
        let perks: Vec<FormId> = (0..14).map(|i| FormId(0x5000 + i)).collect();
        for &p in &perks[..10] {
            data.perks.insert(p, made_up_perk(&mut draw));
        }
        let mut g = Game::new(&data, fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()), GameConfig::default());
        let player = FormId::PLAYER_REF;
        let (mut kept, mut asked, mut changed) = (0, 0, 0);
        for step in 0..1500 {
            let p = perks[draw(perks.len())];
            match draw(16) {
                0 | 1 => {
                    g.player.perks.insert(p, draw(4) as u8);
                    g.player.perk_order.retain(|x| *x != p);
                    g.player.perk_order.push(p);
                }
                2 => {
                    g.player.perks.remove(&p);
                    g.player.perk_order.retain(|x| *x != p);
                }
                3 => g.player.perk_order.reverse(),
                // A code mod's perk, in place of a plugin's or a new one.
                4 => data.upsert_runtime_perk(p, made_up_perk(&mut draw)),
                5 => data.remove_runtime_form_meta(p),
                // A script's changes to a perk, written in place.
                6 if draw(3) == 0 => {
                    g.lu3.perk_edits.insert(p, made_up_perk(&mut draw));
                }
                7 | 8 => g.lu3.perk_edits.clear(),
                _ => {}
            }
            let holds = g.perk_memo_holds();
            assert_eq!(holds, g.lu3.perk_edits.is_empty(), "step {step}");
            for (i, point) in WEIGHT_POINTS.into_iter().enumerate() {
                let value = draw(9) as f64 * 0.75 - 2.0;
                let rng = g.rng.clone();
                let answer = g.player_weight_entry(point, value);
                let drawn = std::mem::replace(&mut g.rng, rng);
                let (want, applied) = g.entry_point(player, point, value);
                assert_eq!(answer.to_bits(), want.to_bits(), "step {step} point {point}");
                assert_eq!(g.rng, drawn, "step {step} point {point}");
                changed += usize::from(!applied.is_empty());
                if holds && g.perk_memo.points[i].is_some() {
                    kept += 1;
                } else {
                    asked += 1;
                }
            }
            if holds {
                assert_eq!(g.perk_memo.abilities, g.perk_abilities_of(player), "step {step}");
                let before = g.perk_memo.perks.as_ptr();
                assert!(g.perk_memo_holds());
                assert!(g.perk_memo.perks.is_empty() || before == g.perk_memo.perks.as_ptr(), "worked out again");
            }
            g.sync_perk_abilities();
            let have = &g.extra.get(&player).map(|x| x.spells.clone()).unwrap_or_default();
            assert!(g.perk_abilities_of(player).iter().all(|(_, s)| have.contains(s)), "step {step}");
        }
        assert!(kept > 300 && asked > 300 && changed > 300, "{kept} kept, {asked} asked, {changed} changed");
    }
}
