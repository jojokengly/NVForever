//! Opt-in classic-TTW balance tweaks for Native TTW dual-wasteland sessions [design].
//!
//! All tweaks in this module are strictly OFF by default in `DualRuleset::Native` and
//! single-game Fallout 3 / Fallout: New Vegas sessions:
//! 1. **Broken Steel bullet-sponge HP & Point Lookout unblockable `+35` damage fix**
//!    (`DualWastelandRules::broken_steel_balance`, active only when `data.is_fallout3()`).
//! 2. **2-game XP curve multiplier** (`DualWastelandRules::xp_scale`, clamped to
//!    `[0.25, 2.0]`, applied in `crate::experience::award` only in dual-wasteland mode).
//! 3. **Charisma Bobblehead companion recruitment Karma bypass** (gated on
//!    `crate::dual_bobbleheads::ignores_companion_karma`, strictly scoped to the 6
//!    Karma-gated Fallout 3 companion recruitment quests and `Followers` re-hire lines).

use crate::actor_values as av;
use crate::cond::Condition;
use crate::game::Game;
use fnv_script::vm::{ArgValue, Value};
use fnv_sim::FormId;

/// `GetActorValue`, `GetBaseActorValue`, `GetPermanentActorValue` condition indices.
const AV_CONDITION_FUNCTIONS: [u16; 3] = [0x000E, 0x0115, 0x01EF];

/// Point Lookout enchantment carrying the flat unblockable `+35` `DamageHealth` bonus on
/// Swampfolk/Tribal weapons (`PointLookout.esm`, `ENCH` `0x010125F3`, `EFID` `0x00033595`).
pub const POINT_LOOKOUT_DAMAGE_ENCH_EDID: &str = "DLC04NonPlayerDamageAdd";

/// Scaling multiplier applied to [`POINT_LOOKOUT_DAMAGE_ENCH_EDID`] (`35 -> 12.25`) when
/// `broken_steel_balance` is enabled in Fallout 3 [design].
pub const POINT_LOOKOUT_BONUS_DAMAGE_MULT: f64 = 0.35;

/// Good / Evil / Neutral Karma stand-ins for the 6 FO3 Karma-gated companions when the
/// Charisma Bobblehead perk is active (`KarmaGood = 250.0`, `KarmaEvil = -250.0`) [design].
const KARMA_GOOD_OVERRIDE: f64 = 500.0;
const KARMA_EVIL_OVERRIDE: f64 = -500.0;
const KARMA_NEUTRAL_OVERRIDE: f64 = 0.0;

/// Returns `true` when the opt-in Broken Steel / Point Lookout balance tweak is active
/// for the current Fallout 3 session [design].
pub fn broken_steel_balance_active(g: &Game) -> bool {
    g.data.is_fallout3() && g.dual_rules().is_some_and(|r| r.broken_steel_balance)
}

/// Health multiplier for notorious Broken Steel level-scaled bullet-sponge creatures
/// (`BrokenSteel.esm`) [design]:
/// - `DLC03CrRadscorpion3Albino` (`1500` -> `750` HP)
/// - `DLC03CrFeralGhoul4A` (`1100` -> `550` HP)
/// - `DLC03CrSuperMutant4*` (`1250` -> `750` HP)
///
/// Unique quest bosses, companions (`Fawkes`, `Dogmeat`), and `Liberty Prime` stay untouched.
pub fn broken_steel_health_mult(edid: &str) -> f64 {
    if edid.eq_ignore_ascii_case("DLC03CrRadscorpion3Albino")
        || edid.eq_ignore_ascii_case("DLC03CrFeralGhoul4A")
    {
        0.50
    } else if edid.len() >= 19
        && edid.get(..19).is_some_and(|p| p.eq_ignore_ascii_case("DLC03CrSuperMutant4"))
    {
        0.60
    } else {
        1.0
    }
}

/// Creature max-health multiplier for base record `base_id` in `g` [design].
pub fn broken_steel_creature_mult(g: &Game, base_id: FormId) -> f64 {
    if !broken_steel_balance_active(g) {
        return 1.0;
    }
    let Some(edid) = g.data.runtime_edid(base_id) else {
        return 1.0;
    };
    broken_steel_health_mult(&edid)
}

/// Hit-effect damage multiplier for Point Lookout's `DLC04NonPlayerDamageAdd` flat `+35`
/// unblockable bonus damage enchantment [design].
pub fn point_lookout_hit_damage_mult(g: &Game, source: FormId) -> f64 {
    if !broken_steel_balance_active(g) {
        return 1.0;
    }
    let is_pl_bonus = g
        .data
        .runtime_edid(source)
        .is_some_and(|e| e.eq_ignore_ascii_case(POINT_LOOKOUT_DAMAGE_ENCH_EDID));
    if is_pl_bonus {
        POINT_LOOKOUT_BONUS_DAMAGE_MULT
    } else {
        1.0
    }
}

/// Dual-wasteland XP curve multiplier clamped to `[0.25, 2.0]` (`1.0` outside dual mode) [design].
pub fn xp_scale_mult(g: &Game) -> f64 {
    g.dual_rules()
        .map_or(1.0, |r| f64::from(fnv_install::clamp_xp_scale(r.xp_scale)))
}

/// Target Karma value to present for one of the 6 Karma-gated Fallout 3 companion
/// recruitment quests (`Fallout3.esm`) [design].
fn karma_for_hire_quest(edid: &str) -> Option<f64> {
    if edid.eq_ignore_ascii_case("FollowersHireFawkes")
        || edid.eq_ignore_ascii_case("FollowersHireCross")
    {
        Some(KARMA_GOOD_OVERRIDE)
    } else if edid.eq_ignore_ascii_case("FollowersHireJericho")
        || edid.eq_ignore_ascii_case("FollowersHireClover")
    {
        Some(KARMA_EVIL_OVERRIDE)
    } else if edid.eq_ignore_ascii_case("FollowersHireRL3")
        || edid.eq_ignore_ascii_case("FollowersHireButch")
    {
        Some(KARMA_NEUTRAL_OVERRIDE)
    } else {
        None
    }
}

/// Target Karma value to present when re-hiring one of the 6 Karma-gated Fallout 3
/// companions through the shared `Followers` quest (`Fallout3.esm`) [design].
fn karma_for_follower_edid(edid: &str) -> Option<f64> {
    if edid.eq_ignore_ascii_case("MQ08Fawkes") || edid.eq_ignore_ascii_case("StarPaladinCross") {
        Some(KARMA_GOOD_OVERRIDE)
    } else if edid.eq_ignore_ascii_case("Jericho") || edid.eq_ignore_ascii_case("Clover") {
        Some(KARMA_EVIL_OVERRIDE)
    } else if edid.eq_ignore_ascii_case("RL3Follower") || edid.eq_ignore_ascii_case("Butch") {
        Some(KARMA_NEUTRAL_OVERRIDE)
    } else {
        None
    }
}

/// If the Charisma Bobblehead perk (`ignores_companion_karma`) is active in Fallout 3
/// and this dialogue line belongs to one of the 6 Karma-gated companion recruitment
/// quests (or a `Followers` re-hire line spoken by one of those 6 companions), return the
/// Karma value that satisfies that companion's requirement (so acceptance lines match and
/// rejection lines evaluate false) [design].
pub fn companion_karma_override(g: &Game, quest: Option<FormId>, speaker: FormId) -> Option<f64> {
    if !g.data.is_fallout3() || !crate::dual_bobbleheads::ignores_companion_karma(g) {
        return None;
    }
    let quest_id = quest?;
    let quest_edid = g.data.runtime_edid(quest_id)?;
    if let Some(v) = karma_for_hire_quest(&quest_edid) {
        return Some(v);
    }
    if quest_edid.eq_ignore_ascii_case("Followers") {
        let base_id = crate::functions::base_of(g, speaker).unwrap_or(speaker);
        let speaker_edid = g.data.runtime_edid(base_id)?;
        return karma_for_follower_edid(&speaker_edid);
    }
    None
}

/// Returns `true` when `c` is a `GetActorValue` / `GetBaseActorValue` /
/// `GetPermanentActorValue` condition querying `Karma` (`AV 23`).
pub fn is_karma_av_condition(c: &Condition) -> bool {
    if !AV_CONDITION_FUNCTIONS.contains(&c.function) {
        return false;
    }
    match c.params.first() {
        Some(ArgValue::Enum(code)) => *code == av::KARMA,
        Some(ArgValue::Value(Value::Num(n))) => (*n - f64::from(av::KARMA)).abs() < 1e-6,
        _ => false,
    }
}
