//! School mastery, spell cost scaling, armor spell effectiveness,
//! delivery specs, active magic effects, resistances, summons, and bound gear.

use std::collections::{BTreeMap, BTreeSet};

use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

use super::{
    execute_effect, BirthsignKind, BoundSlot, CastDelivery, EffectActorSnapshot,
    EffectExecOutcome, EffectItemDef, EnchantmentDef, EnchantmentType, MagicSchool,
    OblivionMagicData, OblivionMagicEffectDef, PlayableRace, PotionDef, ResistKind, SpellDef,
    SpellType, SummonTargetKind, ARMOR_SPELL_EFFECTIVENESS_MAX, ARMOR_SPELL_EFFECTIVENESS_MIN,
    DEFAULT_PROJECTILE_SPEED, DEFAULT_TOUCH_REACH, GREATER_POWER_COOLDOWN_SECS,
    MAX_ACTIVE_POTIONS, MGEF_FLAG_NO_AREA, MGEF_FLAG_NO_DURATION, MGEF_FLAG_NO_MAGNITUDE,
    MIN_SPELL_COST_MULT, POISON_APPLY_SOUND_VFS, POTION_DRINK_SOUND_VFS, SPELL_CAST_FATIGUE_COST,
    SPELL_COST_MULT_BASE, SPELL_COST_MULT_PER_SKILL, UNITS_PER_FOOT,
};
use crate::rpg::{MasteryTier, OblivionAttribute, OblivionCharacterState, OblivionSkill};

// ---- 1. School Mastery, Cost Scaling & Armor Spell Effectiveness -------------

/// Canonical Oblivion spell cost multiplier `[documented: UESP Oblivion Spell Cost]`:
/// `(1.4 - 0.012 * skill).max(0.2)` (`1.4×` at 0, `0.8×` at 50, `0.2×` at 100).
pub fn spell_cost_multiplier(skill: u8) -> f32 {
    (SPELL_COST_MULT_BASE - SPELL_COST_MULT_PER_SKILL * f32::from(skill.min(100)))
        .max(MIN_SPELL_COST_MULT)
}

/// Computes effective Magicka cost for a spell with `base_cost` cast at `skill`
/// `[documented: UESP Oblivion Spell Cost]`.
pub fn scaled_spell_cost(base_cost: f32, skill: u8) -> f32 {
    if !base_cost.is_finite() || base_cost <= 0.0 {
        return 0.0;
    }
    base_cost * spell_cost_multiplier(skill)
}

/// Computes Luck-adjusted casting cost using `ModifiedSkill = clamp(skill + 0.4 * (luck - 50), 0, 100)`
/// (`GAP-14`). `[documented: UESP Oblivion:Spell Making]`
pub fn scaled_spell_cost_with_luck(base_cost: f32, skill: u8, luck: u8) -> f32 {
    if !base_cost.is_finite() || base_cost <= 0.0 {
        return 0.0;
    }
    let mod_skill = (f32::from(skill) + 0.4 * (f32::from(luck) - 50.0)).clamp(0.0, 100.0);
    let mult = (SPELL_COST_MULT_BASE - SPELL_COST_MULT_PER_SKILL * mod_skill).max(MIN_SPELL_COST_MULT);
    base_cost * mult
}

/// Computes base Magicka cost for one `EFIT` effect entry
/// (`magnitude^1.28 * duration * area * 0.1 * range_mult`, `[documented: UESP/CS Wiki]`;
/// `0.15` area factor floor `[design]`).
pub fn effect_base_magicka_cost(effect: &EffectItemDef, mgef: Option<&OblivionMagicEffectDef>) -> f32 {
    let base = mgef.map_or(1.0, |m| m.base_cost).max(0.0);
    if base == 0.0 {
        return 0.0;
    }
    let no_mag = mgef.is_some_and(|m| m.has_flag(MGEF_FLAG_NO_MAGNITUDE));
    let no_dur = mgef.is_some_and(|m| m.has_flag(MGEF_FLAG_NO_DURATION));
    let no_area = mgef.is_some_and(|m| m.has_flag(MGEF_FLAG_NO_AREA));

    let mag_factor = if no_mag || effect.magnitude == 0 {
        1.0
    } else {
        (effect.magnitude as f32).powf(1.28)
    };
    let dur_factor = if no_dur || effect.duration <= 1 {
        1.0
    } else {
        effect.duration as f32
    };
    let area_factor = if no_area || effect.area == 0 {
        1.0
    } else {
        ((effect.area as f32) * 0.15).max(1.0)
    };
    (base * mag_factor * dur_factor * area_factor * 0.1 * effect.delivery.range_cost_mult()).max(0.0)
}

/// Computes the dominant magic school and base Magicka cost for a spell.
pub fn spell_dominant_school_and_base_cost(
    spell: &SpellDef,
    magic_data: &OblivionMagicData,
) -> (MagicSchool, f32) {
    if spell.effects.is_empty() {
        return (MagicSchool::Alteration, spell.cost as f32);
    }
    let mut best_school = MagicSchool::Alteration;
    let mut best_effect_cost = -1.0f32;
    let mut total_base_cost = 0.0f32;
    for eff in &spell.effects {
        let mgef = magic_data.effect_by_sig(eff.effect_sig);
        let cost = effect_base_magicka_cost(eff, mgef);
        total_base_cost += cost;
        if cost > best_effect_cost {
            best_effect_cost = cost;
            if let Some(m) = mgef {
                best_school = m.school;
            }
        }
    }
    let base_cost = if spell.cost > 0 { spell.cost as f32 } else { total_base_cost };
    (best_school, base_cost)
}

/// Returns `true` when `skill_level` meets or exceeds `spell_mastery`.
pub const fn can_cast_mastery(spell_mastery: MasteryTier, skill_level: u8) -> bool {
    let tier = MasteryTier::from_skill_level(skill_level);
    (tier as u8) >= (spell_mastery as u8)
}

/// Oblivion armor spell-effectiveness fraction (`GAP-11`, `[documented: UESP Oblivion:Magic Overview]`):
/// - `1.0` (100%) when wearing no armor (note: a Shield worn with 2H/Bow/Unarmed imposes 0% penalty!).
/// - `0.80..=0.95` (80% at low armor skill, scaling linearly to the hard cap of 95% at armor skill 50–100).
///   Never reaches `1.0` while wearing any armor piece (including Bound Armor).
pub fn armor_spell_effectiveness(
    wears_heavy: bool,
    wears_light: bool,
    heavy_armor_skill: u8,
    light_armor_skill: u8,
) -> f32 {
    if !wears_heavy && !wears_light {
        return 1.0;
    }
    let effective_skill = match (wears_heavy, wears_light) {
        (true, false) => f32::from(heavy_armor_skill.min(100)),
        (false, true) => f32::from(light_armor_skill.min(100)),
        (true, true) => {
            0.5 * (f32::from(heavy_armor_skill.min(100)) + f32::from(light_armor_skill.min(100)))
        }
        (false, false) => 100.0,
    };
    // Vanilla reaches the 95% hard cap at Journeyman armor skill (50..=100).
    let frac = (effective_skill / 50.0).clamp(0.0, 1.0);
    ARMOR_SPELL_EFFECTIVENESS_MIN
        + frac * (ARMOR_SPELL_EFFECTIVENESS_MAX - ARMOR_SPELL_EFFECTIVENESS_MIN)
}

/// Scales an effect's magnitude by armor spell-effectiveness (clamped `0.80..=1.0`).
pub fn apply_spell_effectiveness(magnitude: f32, effectiveness: f32) -> f32 {
    if !magnitude.is_finite() {
        return 0.0;
    }
    magnitude * effectiveness.clamp(ARMOR_SPELL_EFFECTIVENESS_MIN, 1.0)
}

/// Scales a duration-only effect's duration by armor spell-effectiveness via `floor()` (`GAP-11`).
/// `[documented: UESP Oblivion:Magic Overview]`
pub fn apply_duration_effectiveness(duration: f32, effectiveness: f32) -> f32 {
    if !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }
    let eff = effectiveness.clamp(ARMOR_SPELL_EFFECTIVENESS_MIN, 1.0);
    if eff >= 1.0 - 1e-5 {
        duration
    } else {
        (duration * eff).floor().max(1.0)
    }
}

/// Converts raw magnitude + spell effectiveness to max affected actor level for level-based
/// Illusion & Turn Undead spells (`Calm`, `Frenzy`, `Demoralize`, `Command`, `Turn Undead`) (`GAP-11`).
///
/// Hardcoded Oblivion rule: `Magnitude >= 100` (`Level 25`) affects **ALL** levels (`u32::MAX`)
/// ONLY when `effectiveness >= 1.0` (`100%`). Wearing ANY armor drops `100 -> 95` (`floor(95/4) = 23`),
/// breaking the infinite-level exception!
/// `[documented: UESP Oblivion:Magic Overview, Oblivion:Magical Effects]`
pub fn mind_control_max_level(raw_magnitude: u32, effectiveness: f32) -> u32 {
    let eff = effectiveness.clamp(ARMOR_SPELL_EFFECTIVENESS_MIN, 1.0);
    if raw_magnitude >= 100 && eff >= 1.0 - 1e-5 {
        return u32::MAX;
    }
    let scaled = ((raw_magnitude as f32) * eff).floor();
    (scaled / 4.0).floor().max(0.0) as u32
}

/// Computes effective `Feather` carry-weight reduction, capped at `current_carried_weight`
/// so real encumbrance never drops below `0.0` (`GAP-18`).
/// `[documented: UESP Oblivion:Feather]`
pub fn apply_feather_capped(current_carried_weight: f32, magnitude: f32) -> f32 {
    if !current_carried_weight.is_finite() || !magnitude.is_finite() {
        return 0.0;
    }
    magnitude.max(0.0).min(current_carried_weight.max(0.0))
}

/// Errors returned when attempting to cast a spell, scroll, or staff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CastError {
    #[error("spell has no effects")]
    EmptySpell,
    #[error("skill mastery {have:?} is below required {required:?}")]
    MasteryTooLow { required: MasteryTier, have: MasteryTier },
    #[error("insufficient Magicka (need {needed}, have {have})")]
    InsufficientMagicka { needed: u32, have: u32 },
    #[error("insufficient staff charge (need {needed}, have {have})")]
    InsufficientCharge { needed: u32, have: u32 },
}

/// Result of a successful Oblivion spell cast.
#[derive(Debug, Clone, PartialEq)]
pub struct CastOutcome {
    pub school: MagicSchool,
    pub magicka_cost: f32,
    pub effectiveness: f32,
    pub skill_levels_gained: u8,
    pub xp_awarded: f32,
    pub delivery_specs: Vec<DeliverySpec>,
}

/// Casts a spell on `OblivionCharacterState`: checks mastery tier, deducts
/// skill-scaled Magicka, resolves delivery specs, and awards school XP when
/// the cast hits a valid target (or is `OnSelf`).
pub fn cast_spell(
    state: &mut OblivionCharacterState,
    spell: &SpellDef,
    magic_data: &OblivionMagicData,
    effectiveness: f32,
    hit_valid_target: bool,
) -> Result<CastOutcome, CastError> {
    if spell.effects.is_empty() {
        return Err(CastError::EmptySpell);
    }
    let is_power = matches!(spell.spell_type, SpellType::Power | SpellType::LesserPower);
    let (school, base_cost) = spell_dominant_school_and_base_cost(spell, magic_data);
    let skill_level = state.skill(school.as_skill());
    // Greater & Lesser Powers ignore school mastery requirements, armor Spell Effectiveness,
    // Magicka cost (for Greater Powers), and grant 0 magic XP (`GAP-14`).
    if !is_power && !can_cast_mastery(spell.mastery, skill_level) {
        return Err(CastError::MasteryTooLow {
            required: spell.mastery,
            have: MasteryTier::from_skill_level(skill_level),
        });
    }
    let cost = if spell.spell_type == SpellType::Power {
        0.0
    } else if spell.spell_type == SpellType::LesserPower {
        base_cost.max(0.0)
    } else {
        scaled_spell_cost_with_luck(base_cost, skill_level, state.attribute(OblivionAttribute::Luck))
    };
    if state.magicka + 1e-4 < cost {
        return Err(CastError::InsufficientMagicka {
            needed: cost.ceil() as u32,
            have: state.magicka.floor().max(0.0) as u32,
        });
    }
    state.magicka = (state.magicka - cost).max(0.0);
    // Flat 1 point Fatigue cost per cast (`fFatigueCastBase = 1.0`).
    state.fatigue = (state.fatigue - SPELL_CAST_FATIGUE_COST).max(0.0);

    let delivery_specs: Vec<DeliverySpec> = spell
        .effects
        .iter()
        .map(|eff| resolve_delivery(eff, magic_data.effect_by_sig(eff.effect_sig), spell.ignores_los()))
        .collect();

    let has_self = delivery_specs.iter().any(|d| d.delivery == CastDelivery::OnSelf);
    let xp_awarded = if is_power {
        0.0
    } else if hit_valid_target || has_self {
        school.cast_xp()
    } else {
        0.0
    };
    let skill_levels_gained = if xp_awarded > 0.0 {
        state.add_skill_xp(school.as_skill(), xp_awarded)
    } else {
        0
    };

    Ok(CastOutcome {
        school,
        magicka_cost: cost,
        effectiveness: if is_power {
            1.0
        } else {
            effectiveness.clamp(ARMOR_SPELL_EFFECTIVENESS_MIN, 1.0)
        },
        skill_levels_gained,
        xp_awarded,
        delivery_specs,
    })
}

// ---- 2. Delivery Modes & Projectile / AoE Specs ------------------------------

/// Resolved delivery geometry for W2.5 VFX & combat hit integration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DeliverySpec {
    pub delivery: CastDelivery,
    pub projectile_speed: f32,
    pub touch_reach: f32,
    pub area_radius: f32,
    pub ignores_los: bool,
}

/// Resolves projectile speed, touch reach, and AoE radius for an `EFIT` effect.
pub fn resolve_delivery(
    effect: &EffectItemDef,
    mgef: Option<&OblivionMagicEffectDef>,
    ignores_los: bool,
) -> DeliverySpec {
    // [documented: UESP CS FMagicProjectileBaseSpeed] MGEF.projectile_speed is a
    // multiplier of `fMagicProjectileBaseSpeed` (default 1000.0 u/s), NOT units/sec.
    // All 145 Oblivion.esm MGEFs store 1.0 here.
    let raw_speed = mgef.map_or(0.0, |m| m.projectile_speed);
    let projectile_speed = match effect.delivery {
        CastDelivery::OnTarget => {
            if raw_speed > 0.0 && raw_speed.is_finite() {
                raw_speed * DEFAULT_PROJECTILE_SPEED
            } else {
                DEFAULT_PROJECTILE_SPEED
            }
        }
        CastDelivery::OnSelf | CastDelivery::OnTouch => 0.0,
    };
    let touch_reach = match effect.delivery {
        CastDelivery::OnTouch => DEFAULT_TOUCH_REACH,
        CastDelivery::OnSelf | CastDelivery::OnTarget => 0.0,
    };
    let no_area = mgef.is_some_and(|m| m.has_flag(MGEF_FLAG_NO_AREA));
    let area_radius = if no_area || effect.area == 0 {
        0.0
    } else {
        (effect.area as f32) * UNITS_PER_FOOT
    };
    DeliverySpec { delivery: effect.delivery, projectile_speed, touch_reach, area_radius, ignores_los }
}

// ---- 3. Active Effects, Timers, Dispel, Reflect / Absorb / Resist ------------

/// Per-actor percentage resistances and spell-deflection stats (clamped `0..=100`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ResistProfile {
    pub magic: f32,
    pub fire: f32,
    pub frost: f32,
    pub shock: f32,
    pub poison: f32,
    pub disease: f32,
    pub paralysis: f32,
    pub spell_reflect: f32,
    pub spell_absorb: f32,
}

impl ResistProfile {
    pub fn get(&self, kind: ResistKind) -> f32 {
        let v = match kind {
            ResistKind::Magic => self.magic,
            ResistKind::Fire => self.fire,
            ResistKind::Frost => self.frost,
            ResistKind::Shock => self.shock,
            ResistKind::Poison => self.poison,
            ResistKind::Disease => self.disease,
            ResistKind::Paralysis => self.paralysis,
        };
        if v.is_finite() { v.clamp(0.0, 100.0) } else { 0.0 }
    }

    /// Computes final resistance multiplier in `[0.0, 1.0]` combining
    /// `ResistMagic` and any specific elemental/poison/disease/paralysis resist
    /// multiplicatively `[documented: UESP Resist Magic]`.
    pub fn damage_multiplier(&self, resist_av: i32) -> f32 {
        let magic_mult = 1.0 - self.get(ResistKind::Magic) / 100.0;
        let specific_mult = match ResistKind::from_tes4_av(resist_av) {
            Some(ResistKind::Magic) | None => 1.0,
            Some(kind) => 1.0 - self.get(kind) / 100.0,
        };
        (magic_mult * specific_mult).clamp(0.0, 1.0)
    }

    pub fn reflect_pct(&self) -> f32 {
        if self.spell_reflect.is_finite() {
            self.spell_reflect.clamp(0.0, 100.0)
        } else {
            0.0
        }
    }

    pub fn absorb_pct(&self) -> f32 {
        if self.spell_absorb.is_finite() {
            self.spell_absorb.clamp(0.0, 100.0)
        } else {
            0.0
        }
    }
}

/// Origin category of an active magic effect for Oblivion's `Dispel` exclusions (`GAP-15`).
///
/// Only `Spell` (Magicka-cast spells) can be dispelled; Abilities, Diseases, Poisons,
/// Potions, Enchantments, Scrolls, and Lesser Powers are NEVER removed by `Dispel`.
/// `[documented: UESP Oblivion:Dispel]`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActiveEffectSourceKind {
    #[default]
    Spell,
    Potion,
    Poison,
    Enchantment,
    Ability,
    Disease,
    Scroll,
    Power,
}

/// Reversible temporary deltas recorded when a timed `OnSelf`/`OnTouch`/`OnTarget`
/// effect is applied, so expiry restores every stat/flag/cap cleanly (`M6`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActiveEffectRevert {
    pub max_health_delta: f32,
    pub max_magicka_delta: f32,
    pub max_fatigue_delta: f32,
    pub temp_health_delta: f32,
    pub temp_magicka_delta: f32,
    pub temp_fatigue_delta: f32,
    pub attribute_deltas: Vec<(OblivionAttribute, f32)>,
    pub skill_deltas: Vec<(OblivionSkill, f32)>,
    pub resist_updates: Vec<(ResistKind, f32)>,
    pub weakness_updates: Vec<(ResistKind, f32)>,
    pub resist_normal_weapons_delta: f32,
    pub weakness_normal_weapons_delta: f32,
    pub reflect_damage_delta: f32,
    pub reflect_spell_delta: f32,
    pub absorb_spell_delta: f32,
    pub armor_rating_delta: f32,
    pub encumbrance_bonus_delta: f32,
    pub magicka_multiplier_delta: f32,
    pub chameleon_delta: f32,
    pub light_radius: f32,
    pub detect_life_radius: f32,
    pub telekinesis_range: f32,
    pub sets_paralyzed: bool,
    pub sets_silenced: bool,
    pub sets_invisible: bool,
    pub sets_water_breathing: bool,
    pub sets_water_walking: bool,
    pub sets_night_eye: bool,
    pub sets_stunted_magicka: bool,
}

/// One active timed or permanent Oblivion magic effect on an actor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveMagicEffect {
    pub id: u64,
    pub source: FormId,
    pub effect_sig: [u8; 4],
    pub school: MagicSchool,
    pub magnitude: f32,
    pub remaining_secs: f32,
    pub permanent: bool,
    pub is_hostile: bool,
    pub resist_value: i32,
    /// Actual casting cost of the originating spell (`Dispel` checks `cost <= 5 * mag`, `GAP-15`).
    #[serde(default)]
    pub actual_cast_cost: f32,
    /// Origin kind (`Dispel` removes only `ActiveEffectSourceKind::Spell`, `GAP-15`).
    #[serde(default)]
    pub source_kind: ActiveEffectSourceKind,
    /// Reversible state deltas applied when this timed effect expires or is dispelled (`M6`).
    #[serde(default)]
    pub revert: ActiveEffectRevert,
}

/// Outcome of resolving an incoming magic effect against Reflect, Absorb, and Resist.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IncomingEffectOutcome {
    Applied { id: u64, effective_magnitude: f32 },
    Reflected { reflected_magnitude: f32 },
    Absorbed { magicka_restored: f32 },
    Resisted,
}

// ---- 4. Conjuration Summons & Bound Gear -------------------------------------

/// Active Conjuration summon slot (Oblivion allows 1 active summon per caster).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ActiveSummon {
    #[serde(default)]
    pub target_kind: SummonTargetKind,
    pub creature_id: FormId,
    pub source_spell: FormId,
    pub remaining_secs: f32,
}

/// Active conjured bound weapon or armor piece (always unbreakable while active).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ActiveBoundItem {
    pub item_id: FormId,
    pub source_spell: FormId,
    pub slot: BoundSlot,
    pub remaining_secs: f32,
    pub unbreakable: bool,
}

/// One active timed potion entry (capped at [`MAX_ACTIVE_POTIONS`] = 4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivePotion {
    pub id: u64,
    pub potion_id: FormId,
    pub name: String,
    pub remaining_secs: f32,
    pub effects: Vec<EffectItemDef>,
}

/// Errors returned when attempting to drink a potion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PotionError {
    #[error("maximum active potion limit reached ({active}/{max})")]
    PotionCapReached { active: usize, max: usize },
    #[error("potion has no effects")]
    EmptyPotion,
}

/// Outcome of successfully drinking a potion.
#[derive(Debug, Clone, PartialEq)]
pub struct DrinkPotionOutcome {
    pub active_potion_id: u64,
    pub active_potion_count: usize,
    pub sound_path: String,
    pub immediate_effect_ids: Vec<u64>,
}

/// Poison currently applied to the equipped melee weapon or bow (1 charge).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppliedWeaponPoison {
    pub potion_id: FormId,
    pub name: String,
    pub charges: u8,
    pub effects: Vec<EffectItemDef>,
    pub apply_sound_path: String,
}

/// Result of triggering an applied weapon poison on a hit.
#[derive(Debug, Clone, PartialEq)]
pub struct PoisonHitOutcome {
    pub potion_id: FormId,
    pub outcomes: Vec<EffectExecOutcome>,
    pub resisted_all: bool,
    pub sound_path: String,
    /// Oblivion poisons never attribute kills to the player (`0` murder bounty, `GAP-04`).
    pub no_murder_bounty: bool,
}

/// Aggregated constant-effect bonuses contributed by currently worn enchanted apparel.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApparelEnchantSummary {
    pub resists: ResistProfile,
    pub weaknesses: ResistProfile,
    pub resist_normal_weapons: f32,
    pub reflect_damage: f32,
    pub armor_rating_bonus: f32,
    pub encumbrance_bonus: f32,
    pub magicka_multiplier_bonus: f32,
    pub chameleon: f32,
    pub water_breathing: bool,
    pub water_walking: bool,
    pub night_eye: bool,
    pub attribute_bonuses: [f32; 8],
    pub skill_bonuses: [f32; 21],
}

/// Outcome of striking a target with an enchanted melee weapon or bow.
#[derive(Debug, Clone, PartialEq)]
pub struct EnchantedWeaponStrikeOutcome {
    pub charge_consumed: f32,
    pub remaining_charge: f32,
    pub outcomes: Vec<EffectExecOutcome>,
}

/// Events emitted when advancing `OblivionMagicState` timers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MagicTickReport {
    pub expired_effects: Vec<ActiveMagicEffect>,
    pub expired_summon: Option<ActiveSummon>,
    pub expired_bound_items: Vec<ActiveBoundItem>,
    pub expired_potions: Vec<ActivePotion>,
}

/// Previously applied racial and birthsign passive bonuses, tracked so
/// [`OblivionMagicState::apply_race_and_birthsign`] is idempotent `[design]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OriginBonusSummary {
    pub magicka_bonus: f32,
    pub resists: ResistProfile,
    pub weaknesses: ResistProfile,
    pub water_breathing: bool,
    pub stunted_magicka: bool,
    pub attribute_deltas: [u8; 8],
}

/// Complete serializable Oblivion magic runtime state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OblivionMagicState {
    pub next_effect_id: u64,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub active_effects: Vec<ActiveMagicEffect>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub active_summon: Option<ActiveSummon>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub bound_items: BTreeMap<BoundSlot, ActiveBoundItem>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub active_potions: Vec<ActivePotion>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub active_poison: Option<AppliedWeaponPoison>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub apparel_enchant_effects: Vec<ActiveMagicEffect>,
    #[serde(default)]
    pub apparel_summary: ApparelEnchantSummary,
    #[serde(default)]
    pub applied_origin_bonus: OriginBonusSummary,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub race_id: Option<FormId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub birthsign_id: Option<FormId>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub power_cooldowns: BTreeMap<FormId, f32>,
    pub resists: ResistProfile,
    #[serde(default)]
    pub weaknesses: ResistProfile,
    #[serde(default)]
    pub resist_normal_weapons: f32,
    #[serde(default)]
    pub weakness_normal_weapons: f32,
    #[serde(default)]
    pub reflect_damage: f32,
    #[serde(default)]
    pub stunted_magicka: bool,
    #[serde(default)]
    pub magicka_multiplier_bonus: f32,
    #[serde(default)]
    pub encumbrance_bonus: f32,
    #[serde(default)]
    pub armor_rating_bonus: f32,
    #[serde(default)]
    pub innate_water_breathing: bool,
    #[serde(default)]
    pub innate_water_walking: bool,
    #[serde(default)]
    pub innate_night_eye: bool,
    #[serde(default)]
    pub water_breathing: bool,
    #[serde(default)]
    pub water_walking: bool,
    #[serde(default)]
    pub night_eye: bool,
    #[serde(default)]
    pub paralyzed: bool,
    #[serde(default)]
    pub silenced: bool,
    #[serde(default)]
    pub invisible: bool,
    #[serde(default)]
    pub chameleon: f32,
    #[serde(skip_serializing_if = "BTreeSet::is_empty", default)]
    pub known_effect_sigs: BTreeSet<[u8; 4]>,
    pub at_spellmaking_altar: bool,
    pub at_enchanting_altar: bool,
}

impl OblivionMagicState {
    fn alloc_id(&mut self) -> u64 {
        self.next_effect_id = self.next_effect_id.saturating_add(1);
        self.next_effect_id
    }

    /// Applies an incoming spell effect, checking `SpellReflect`, `SpellAbsorb`,
    /// and `ResistMagic`/elemental resistance (rolls are in `[0.0, 1.0)`).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_incoming_effect(
        &mut self,
        character: Option<&mut OblivionCharacterState>,
        source: FormId,
        effect: &EffectItemDef,
        mgef: Option<&OblivionMagicEffectDef>,
        caster_base_magicka_cost: f32,
        disable_reflect_absorb: bool,
        roll_reflect: f32,
        roll_absorb: f32,
    ) -> IncomingEffectOutcome {
        self.apply_incoming_effect_with_reflection(
            character,
            source,
            effect,
            mgef,
            caster_base_magicka_cost,
            disable_reflect_absorb,
            false,
            roll_reflect,
            roll_absorb,
        )
    }

    /// Strict UESP defense order (`GAP-12`):
    /// 1. `Reflect Spell` (checked FIRST; never reflects a second time if `already_reflected`).
    /// 2. `Spell Absorption` (checked SECOND; works at `50%` chance against reflected spells;
    ///    restores the spell's Base Magicka Cost).
    /// 3. `Resist Magic` × `Resist Element` (checked LAST, accounting for Weaknesses).
    ///
    /// `[documented: UESP Oblivion:Reflect Spell, Oblivion:Spell Absorption, Oblivion:Magical Effects]`
    #[allow(clippy::too_many_arguments)]
    pub fn apply_incoming_effect_with_reflection(
        &mut self,
        character: Option<&mut OblivionCharacterState>,
        source: FormId,
        effect: &EffectItemDef,
        mgef: Option<&OblivionMagicEffectDef>,
        caster_base_magicka_cost: f32,
        disable_reflect_absorb: bool,
        already_reflected: bool,
        roll_reflect: f32,
        roll_absorb: f32,
    ) -> IncomingEffectOutcome {
        let is_hostile = mgef.is_some_and(OblivionMagicEffectDef::is_hostile);
        let school = mgef.map_or(MagicSchool::Alteration, |m| m.school);
        let resist_value = mgef.map_or(-1, |m| m.resist_value);
        let base_mag = effect.magnitude as f32;

        // 1. Reflect Spell (single-reflect cap: never reflects an already-reflected spell).
        if !disable_reflect_absorb && !already_reflected && is_hostile {
            let reflect = self.resists.reflect_pct();
            if reflect > 0.0 && roll_reflect * 100.0 < reflect {
                return IncomingEffectOutcome::Reflected { reflected_magnitude: base_mag };
            }
        }
        // 2. Spell Absorption (50% penalty on reflected spells -> 200% needed for full immunity).
        if !disable_reflect_absorb {
            let raw_absorb = if self.resists.spell_absorb.is_finite() {
                self.resists.spell_absorb.max(0.0)
            } else {
                0.0
            };
            let effective_absorb = if already_reflected {
                (raw_absorb * 0.5).clamp(0.0, 100.0)
            } else {
                raw_absorb.clamp(0.0, 100.0)
            };
            if effective_absorb > 0.0 && roll_absorb * 100.0 < effective_absorb {
                let restored = caster_base_magicka_cost.max(0.0);
                if let Some(ch) = character {
                    let max_m = ch.max_magicka();
                    ch.magicka = (ch.magicka + restored).min(max_m);
                }
                return IncomingEffectOutcome::Absorbed { magicka_restored: restored };
            }
        }

        // 3. Resist Magic + Elemental Resist (accounting for Weaknesses).
        let mult = if is_hostile {
            let net_magic = (self.resists.get(ResistKind::Magic) - self.weaknesses.get(ResistKind::Magic))
                .clamp(-200.0, 100.0);
            let magic_mult = (1.0 - net_magic / 100.0).clamp(0.0, 3.0);
            let specific_mult = match ResistKind::from_tes4_av(resist_value) {
                Some(ResistKind::Magic) | None => 1.0,
                Some(kind) => {
                    let net = (self.resists.get(kind) - self.weaknesses.get(kind)).clamp(-200.0, 100.0);
                    (1.0 - net / 100.0).clamp(0.0, 3.0)
                }
            };
            (magic_mult * specific_mult).clamp(0.0, 9.0)
        } else {
            1.0
        };
        let effective_magnitude = base_mag * mult;
        if is_hostile && mult <= 0.0 {
            return IncomingEffectOutcome::Resisted;
        }

        let id = self.add_or_refresh_effect(
            source,
            effect.effect_sig,
            school,
            effective_magnitude,
            effect.duration as f32,
            false,
            is_hostile,
            resist_value,
        );
        IncomingEffectOutcome::Applied { id, effective_magnitude }
    }

    /// Inserts an active effect or refreshes an existing `(source, effect_sig)` entry.
    #[allow(clippy::too_many_arguments)]
    pub fn add_or_refresh_effect(
        &mut self,
        source: FormId,
        effect_sig: [u8; 4],
        school: MagicSchool,
        magnitude: f32,
        duration_secs: f32,
        permanent: bool,
        is_hostile: bool,
        resist_value: i32,
    ) -> u64 {
        self.add_or_refresh_effect_detailed(
            source,
            effect_sig,
            school,
            magnitude,
            duration_secs,
            permanent,
            is_hostile,
            resist_value,
            0.0,
            ActiveEffectSourceKind::Spell,
            ActiveEffectRevert::default(),
        )
    }

    /// Inserts or refreshes a timed effect carrying its exact `source_kind`,
    /// `actual_cast_cost`, and `revert` deltas (`M6` + `GAP-15`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_or_refresh_effect_detailed(
        &mut self,
        source: FormId,
        effect_sig: [u8; 4],
        school: MagicSchool,
        magnitude: f32,
        duration_secs: f32,
        permanent: bool,
        is_hostile: bool,
        resist_value: i32,
        actual_cast_cost: f32,
        source_kind: ActiveEffectSourceKind,
        revert: ActiveEffectRevert,
    ) -> u64 {
        if let Some(existing) = self
            .active_effects
            .iter_mut()
            .find(|e| e.source == source && e.effect_sig == effect_sig && e.permanent == permanent)
        {
            existing.magnitude = existing.magnitude.max(magnitude);
            existing.remaining_secs = existing.remaining_secs.max(duration_secs.max(0.0));
            if actual_cast_cost > 0.0 {
                existing.actual_cast_cost = actual_cast_cost;
            }
            return existing.id;
        }
        let id = self.alloc_id();
        self.active_effects.push(ActiveMagicEffect {
            id,
            source,
            effect_sig,
            school,
            magnitude,
            remaining_secs: duration_secs.max(0.0),
            permanent,
            is_hostile,
            resist_value,
            actual_cast_cost,
            source_kind,
            revert,
        });
        id
    }

    /// Dispels non-permanent Magicka-cast spell effects whose `actual_cast_cost <= 5 * max_magnitude`
    /// (`GAP-15`; falls back to `magnitude <= max_magnitude` when `actual_cast_cost == 0`).
    /// Never removes Abilities, Diseases, Poisons, Potions, Enchantments, Scrolls, or Powers.
    /// Returns the removed effects so callers can revert their temporary state deltas.
    pub fn dispel_returning(&mut self, max_magnitude: f32, target_source: Option<FormId>) -> Vec<ActiveMagicEffect> {
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.active_effects.len());
        let cost_cap = 5.0 * max_magnitude.max(0.0);
        for eff in self.active_effects.drain(..) {
            let matches_source = target_source.is_none_or(|src| eff.source == src);
            let dispellable_kind = matches!(eff.source_kind, ActiveEffectSourceKind::Spell);
            let under_cap = if eff.actual_cast_cost > 0.0 {
                eff.actual_cast_cost <= cost_cap + 1e-4
            } else {
                eff.magnitude <= max_magnitude + 1e-4
            };
            if !eff.permanent && dispellable_kind && matches_source && under_cap {
                removed.push(eff);
            } else {
                kept.push(eff);
            }
        }
        self.active_effects = kept;
        removed
    }

    /// Dispels non-permanent Magicka-cast spell effects up to `max_magnitude` (optionally
    /// restricted to `target_source`). Returns the number of effects removed.
    pub fn dispel(&mut self, max_magnitude: f32, target_source: Option<FormId>) -> usize {
        self.dispel_returning(max_magnitude, target_source).len()
    }

    /// Breaks active `Invisibility` when performing an action (`M6` + `GAP-18`).
    /// `Z`-key item grabbing (`is_z_grab == true`) explicitly does NOT break Invisibility.
    /// `[documented: UESP Oblivion:Invisibility]`
    pub fn break_invisibility_on_action(&mut self, is_z_grab: bool) -> bool {
        if is_z_grab || !self.invisible {
            return false;
        }
        self.invisible = false;
        self.active_effects.retain(|e| e.effect_sig != *b"INVI");
        true
    }

    /// Immediately terminates an active Bound Weapon when the player sheathes (`GAP-15`).
    /// `[documented: UESP Oblivion:Bound Weapon]`
    pub fn vanish_bound_weapon_on_sheathe(&mut self) -> Option<ActiveBoundItem> {
        self.bound_items.remove(&BoundSlot::Weapon)
    }

    /// Reverts the temporary state deltas of an expired or dispelled `ActiveMagicEffect` (`M6`).
    pub fn revert_expired_effect(
        &mut self,
        eff: &ActiveMagicEffect,
        character: Option<&mut OblivionCharacterState>,
    ) {
        let r = &eff.revert;
        if let Some(ch) = character {
            if r.max_health_delta != 0.0 {
                ch.max_health = (ch.max_health - r.max_health_delta).max(1.0);
                ch.health = (ch.health - r.max_health_delta).clamp(0.0, ch.max_health);
            } else if r.temp_health_delta != 0.0 {
                ch.health = (ch.health - r.temp_health_delta).clamp(0.0, ch.max_health);
            }
            if r.max_magicka_delta != 0.0 {
                ch.magicka_bonus -= r.max_magicka_delta;
                ch.magicka = (ch.magicka - r.max_magicka_delta).clamp(0.0, ch.max_magicka());
            } else if r.temp_magicka_delta != 0.0 {
                ch.magicka = (ch.magicka - r.temp_magicka_delta).clamp(0.0, ch.max_magicka());
            }
            if r.max_fatigue_delta != 0.0 {
                ch.fatigue = (ch.fatigue - r.max_fatigue_delta).clamp(0.0, ch.max_fatigue());
            } else if r.temp_fatigue_delta != 0.0 {
                ch.fatigue = (ch.fatigue - r.temp_fatigue_delta).clamp(0.0, ch.max_fatigue());
            }
            for &(attr, delta) in &r.attribute_deltas {
                let cur = f32::from(ch.attribute(attr));
                ch.set_attribute(attr, (cur - delta).round().clamp(0.0, 255.0) as u8);
            }
            for &(skill, delta) in &r.skill_deltas {
                if let Some(slot) = ch.skills.get_mut(skill.index()) {
                    *slot = (f32::from(*slot) - delta).round().clamp(0.0, 100.0) as u8;
                }
            }
        }
        for &(rk, delta) in &r.resist_updates {
            add_resist_field(&mut self.resists, rk, -delta);
        }
        for &(wk, delta) in &r.weakness_updates {
            add_resist_field(&mut self.weaknesses, wk, -delta);
        }
        self.resist_normal_weapons -= r.resist_normal_weapons_delta;
        self.weakness_normal_weapons -= r.weakness_normal_weapons_delta;
        self.reflect_damage -= r.reflect_damage_delta;
        self.resists.spell_reflect -= r.reflect_spell_delta;
        self.resists.spell_absorb -= r.absorb_spell_delta;
        self.armor_rating_bonus -= r.armor_rating_delta;
        self.encumbrance_bonus -= r.encumbrance_bonus_delta;
        self.magicka_multiplier_bonus -= r.magicka_multiplier_delta;
        if r.chameleon_delta != 0.0 {
            self.chameleon = (self.chameleon - r.chameleon_delta).clamp(0.0, 100.0);
        }
        if r.sets_paralyzed && !self.active_effects.iter().any(|e| e.revert.sets_paralyzed) {
            self.paralyzed = false;
        }
        if r.sets_silenced && !self.active_effects.iter().any(|e| e.revert.sets_silenced) {
            self.silenced = false;
        }
        if r.sets_invisible && !self.active_effects.iter().any(|e| e.revert.sets_invisible) {
            self.invisible = false;
        }
        if r.sets_water_breathing {
            self.water_breathing = self.innate_water_breathing
                || self.apparel_summary.water_breathing
                || self.active_effects.iter().any(|e| e.revert.sets_water_breathing || e.effect_sig == *b"WABR");
        }
        if r.sets_water_walking {
            self.water_walking = self.innate_water_walking
                || self.apparel_summary.water_walking
                || self.active_effects.iter().any(|e| e.revert.sets_water_walking || e.effect_sig == *b"WAWA");
        }
        if r.sets_night_eye {
            self.night_eye = self.innate_night_eye
                || self.apparel_summary.night_eye
                || self.active_effects.iter().any(|e| e.revert.sets_night_eye || e.effect_sig == *b"NEYE");
        }
        if r.sets_stunted_magicka {
            self.stunted_magicka = self.applied_origin_bonus.stunted_magicka
                || self.active_effects.iter().any(|e| e.revert.sets_stunted_magicka || e.effect_sig == *b"STMA");
        }
    }

    /// Replaces the caster's active Conjuration summon slot, returning any prior summon.
    pub fn summon_creature(
        &mut self,
        creature_id: FormId,
        source_spell: FormId,
        duration_secs: f32,
    ) -> Option<ActiveSummon> {
        self.summon_target(SummonTargetKind::Creature, creature_id, source_spell, duration_secs)
    }

    /// Replaces the caster's active Conjuration summon slot with any target kind
    /// (`Creature`, `Npc`, or resolved `LeveledCreature`), returning any prior summon.
    pub fn summon_target(
        &mut self,
        target_kind: SummonTargetKind,
        creature_id: FormId,
        source_spell: FormId,
        duration_secs: f32,
    ) -> Option<ActiveSummon> {
        self.active_summon.replace(ActiveSummon {
            target_kind,
            creature_id,
            source_spell,
            remaining_secs: duration_secs.max(0.0),
        })
    }

    /// Drinks a potion (`ALCH`), enforcing Oblivion's default maximum of 4 active potions
    /// (`[documented: UESP Oblivion Potions]`).
    pub fn drink_potion(
        &mut self,
        potion: &PotionDef,
        magic_data: &OblivionMagicData,
    ) -> Result<DrinkPotionOutcome, PotionError> {
        self.drink_potion_with_cap(potion, magic_data, MAX_ACTIVE_POTIONS)
    }

    /// Drinks a potion (`ALCH`), enforcing the caller-supplied active potion cap
    /// (`iMagicMaxPotions*` GMST override, which may be below or above `4`; `T103 M1`).
    pub fn drink_potion_with_cap(
        &mut self,
        potion: &PotionDef,
        magic_data: &OblivionMagicData,
        max_active_potions: usize,
    ) -> Result<DrinkPotionOutcome, PotionError> {
        if potion.effects.is_empty() {
            return Err(PotionError::EmptyPotion);
        }
        let cap = if max_active_potions > 0 {
            max_active_potions
        } else {
            MAX_ACTIVE_POTIONS
        };
        if self.active_potions.len() >= cap {
            return Err(PotionError::PotionCapReached {
                active: self.active_potions.len(),
                max: cap,
            });
        }
        let max_dur = potion
            .effects
            .iter()
            .map(|e| e.duration as f32)
            .fold(0.0f32, f32::max);
        let id = self.alloc_id();
        let mut immediate_effect_ids = Vec::with_capacity(potion.effects.len());
        for eff in &potion.effects {
            let mgef = magic_data.effect_by_sig(eff.effect_sig);
            let school = mgef.map_or(MagicSchool::Restoration, |m| m.school);
            let is_hostile = mgef.is_some_and(OblivionMagicEffectDef::is_harmful);
            let resist_value = mgef.map_or(-1, |m| m.resist_value);
            immediate_effect_ids.push(self.add_or_refresh_effect_detailed(
                potion.form_id,
                eff.effect_sig,
                school,
                eff.magnitude as f32,
                eff.duration as f32,
                false,
                is_hostile,
                resist_value,
                0.0,
                ActiveEffectSourceKind::Potion,
                ActiveEffectRevert::default(),
            ));
        }
        self.active_potions.push(ActivePotion {
            id,
            potion_id: potion.form_id,
            name: potion.name.clone(),
            remaining_secs: max_dur,
            effects: potion.effects.clone(),
        });
        Ok(DrinkPotionOutcome {
            active_potion_id: id,
            active_potion_count: self.active_potions.len(),
            sound_path: POTION_DRINK_SOUND_VFS.to_owned(),
            immediate_effect_ids,
        })
    }

    /// Applies a poison (`ALCH` with harmful effects) to the active weapon with 1 charge.
    /// Returns `false` if the item is not a poison.
    pub fn apply_weapon_poison(
        &mut self,
        potion: &PotionDef,
        magic_data: &OblivionMagicData,
    ) -> bool {
        if potion.effects.is_empty() || !potion.is_poison(magic_data) {
            return false;
        }
        self.active_poison = Some(AppliedWeaponPoison {
            potion_id: potion.form_id,
            name: potion.name.clone(),
            charges: 1,
            effects: potion.effects.clone(),
            apply_sound_path: POISON_APPLY_SOUND_VFS.to_owned(),
        });
        true
    }

    /// Consumes 1 charge of the currently applied weapon poison on hit,
    /// checking the target's `ResistPoison` / `WeaknessPoison` modifiers
    /// without double-applying `ResistMagic` / `WeaknessMagic`
    /// (`[documented: UESP Oblivion Poisons]`).
    pub fn consume_poison_hit(
        &mut self,
        magic_data: &OblivionMagicData,
        caster: &EffectActorSnapshot,
        target: &EffectActorSnapshot,
    ) -> Option<PoisonHitOutcome> {
        let mut poison = self.active_poison.take()?;
        if poison.charges == 0 {
            return None;
        }
        poison.charges -= 1;
        // Compute only the poison-specific multiplier so ResistMagic/WeaknessMagic
        // already applied by execute_effect is never multiplied a second time.
        let net_poison = (target.resists.get(ResistKind::Poison)
            - target.weaknesses.get(ResistKind::Poison))
        .clamp(-200.0, 100.0);
        let poison_specific_mult = (1.0 - net_poison / 100.0).clamp(0.0, 3.0);
        let mut outcomes = Vec::with_capacity(poison.effects.len());
        if poison_specific_mult > 0.0 {
            for eff in &poison.effects {
                // GAP-12: `Resist Magic` reduces all poisons EXCEPT Elemental Damage
                // (`FIDG`, `FRDG`, `SHDG`) and `Paralyze` (`PARA`) poisons!
                let exempt_from_resist_magic = matches!(
                    &eff.effect_sig,
                    b"FIDG" | b"FRDG" | b"SHDG" | b"PARA"
                );
                let mut adjusted_target = target.clone();
                if exempt_from_resist_magic {
                    adjusted_target.resists.magic = 0.0;
                    adjusted_target.weaknesses.magic = 0.0;
                }
                let mut res = execute_effect(eff, magic_data, caster, &adjusted_target, 1.0);
                // Apply target's poison-specific resist/weakness only if execute_effect
                // did not already apply AV_RESIST_POISON via the MGEF's resist_value.
                let already_applied = magic_data
                    .effect_by_sig(eff.effect_sig)
                    .is_some_and(|m| m.resist_value == super::AV_RESIST_POISON);
                if !already_applied {
                    res.effective_magnitude *= poison_specific_mult;
                    res.target_health_delta *= poison_specific_mult;
                    res.target_magicka_delta *= poison_specific_mult;
                    res.target_fatigue_delta *= poison_specific_mult;
                }
                outcomes.push(res);
            }
        }
        let resisted_all = poison_specific_mult <= 0.0
            || outcomes.is_empty()
            || outcomes.iter().all(|o| o.effective_magnitude.abs() <= 1e-6);
        let potion_id = poison.potion_id;
        let sound_path = poison.apply_sound_path.clone();
        if poison.charges > 0 {
            self.active_poison = Some(poison);
        }
        Some(PoisonHitOutcome {
            potion_id,
            outcomes,
            resisted_all,
            sound_path,
            no_murder_bounty: true,
        })
    }

    /// Recomputes constant-effect apparel enchantments cleanly without double-stacking
    /// `[design]`, preserving innate racial and active-spell boolean flags.
    pub fn recompute_apparel_enchantments(
        &mut self,
        apparel_enchants: &[(FormId, &EnchantmentDef)],
        magic_data: &OblivionMagicData,
    ) -> ApparelEnchantSummary {
        // Subtract previous apparel contributions before applying the new set.
        let prev = std::mem::take(&mut self.apparel_summary);
        self.resists.magic -= prev.resists.magic;
        self.resists.fire -= prev.resists.fire;
        self.resists.frost -= prev.resists.frost;
        self.resists.shock -= prev.resists.shock;
        self.resists.poison -= prev.resists.poison;
        self.resists.disease -= prev.resists.disease;
        self.resists.paralysis -= prev.resists.paralysis;
        self.resists.spell_reflect -= prev.resists.spell_reflect;
        self.resists.spell_absorb -= prev.resists.spell_absorb;
        self.weaknesses.magic -= prev.weaknesses.magic;
        self.weaknesses.fire -= prev.weaknesses.fire;
        self.weaknesses.frost -= prev.weaknesses.frost;
        self.weaknesses.shock -= prev.weaknesses.shock;
        self.weaknesses.poison -= prev.weaknesses.poison;
        self.weaknesses.disease -= prev.weaknesses.disease;
        self.weaknesses.paralysis -= prev.weaknesses.paralysis;
        self.resist_normal_weapons -= prev.resist_normal_weapons;
        self.reflect_damage -= prev.reflect_damage;
        self.armor_rating_bonus -= prev.armor_rating_bonus;
        self.encumbrance_bonus -= prev.encumbrance_bonus;
        self.magicka_multiplier_bonus -= prev.magicka_multiplier_bonus;
        self.chameleon -= prev.chameleon;
        self.apparel_enchant_effects.clear();

        let neutral = EffectActorSnapshot::default();
        let mut summary = ApparelEnchantSummary::default();
        for &(item_id, ench) in apparel_enchants {
            if ench.enchantment_type != EnchantmentType::Apparel {
                continue;
            }
            for eff in &ench.effects {
                let mgef = magic_data.effect_by_sig(eff.effect_sig);
                let school = mgef.map_or(MagicSchool::Restoration, |m| m.school);
                let resist_value = mgef.map_or(-1, |m| m.resist_value);
                let is_hostile = mgef.is_some_and(OblivionMagicEffectDef::is_harmful);
                let id = self.alloc_id();
                self.apparel_enchant_effects.push(ActiveMagicEffect {
                    id,
                    source: item_id,
                    effect_sig: eff.effect_sig,
                    school,
                    magnitude: eff.magnitude as f32,
                    remaining_secs: 0.0,
                    permanent: true,
                    is_hostile,
                    resist_value,
                    actual_cast_cost: 0.0,
                    source_kind: ActiveEffectSourceKind::Enchantment,
                    revert: ActiveEffectRevert::default(),
                });

                let res = execute_effect(eff, magic_data, &neutral, &neutral, 1.0);
                for (rk, delta) in res.resist_updates {
                    add_resist_field(&mut summary.resists, rk, delta);
                }
                for (wk, delta) in res.weakness_updates {
                    add_resist_field(&mut summary.weaknesses, wk, delta);
                }
                summary.resist_normal_weapons += res.resist_normal_weapons_delta;
                summary.reflect_damage += res.reflect_damage_delta;
                summary.resists.spell_reflect += res.reflect_spell_delta;
                summary.resists.spell_absorb += res.absorb_spell_delta;
                summary.armor_rating_bonus += res.armor_rating_delta;
                summary.encumbrance_bonus += res.encumbrance_bonus_delta;
                summary.magicka_multiplier_bonus += res.magicka_multiplier_delta;
                if let Some(c) = res.flags.chameleon {
                    summary.chameleon += c;
                }
                if res.flags.water_breathing == Some(true) {
                    summary.water_breathing = true;
                }
                if res.flags.water_walking == Some(true) {
                    summary.water_walking = true;
                }
                if res.flags.night_eye == Some(true) {
                    summary.night_eye = true;
                }
                for (attr, d) in res.attribute_deltas {
                    summary.attribute_bonuses[attr.index()] += d;
                }
                for (skill, d) in res.skill_deltas {
                    summary.skill_bonuses[skill.index()] += d;
                }
            }
        }

        self.resists.magic += summary.resists.magic;
        self.resists.fire += summary.resists.fire;
        self.resists.frost += summary.resists.frost;
        self.resists.shock += summary.resists.shock;
        self.resists.poison += summary.resists.poison;
        self.resists.disease += summary.resists.disease;
        self.resists.paralysis += summary.resists.paralysis;
        self.resists.spell_reflect += summary.resists.spell_reflect;
        self.resists.spell_absorb += summary.resists.spell_absorb;
        self.weaknesses.magic += summary.weaknesses.magic;
        self.weaknesses.fire += summary.weaknesses.fire;
        self.weaknesses.frost += summary.weaknesses.frost;
        self.weaknesses.shock += summary.weaknesses.shock;
        self.weaknesses.poison += summary.weaknesses.poison;
        self.weaknesses.disease += summary.weaknesses.disease;
        self.weaknesses.paralysis += summary.weaknesses.paralysis;
        self.resist_normal_weapons += summary.resist_normal_weapons;
        self.reflect_damage += summary.reflect_damage;
        self.armor_rating_bonus += summary.armor_rating_bonus;
        self.encumbrance_bonus += summary.encumbrance_bonus;
        self.magicka_multiplier_bonus += summary.magicka_multiplier_bonus;
        self.chameleon += summary.chameleon;
        let has_active_wb = self.active_effects.iter().any(|e| e.effect_sig == *b"WABR");
        let has_active_ww = self.active_effects.iter().any(|e| e.effect_sig == *b"WAWA");
        let has_active_ne = self.active_effects.iter().any(|e| e.effect_sig == *b"NEYE");
        let non_apparel_wb = self.innate_water_breathing
            || has_active_wb
            || (self.water_breathing && !prev.water_breathing);
        let non_apparel_ww = self.innate_water_walking
            || has_active_ww
            || (self.water_walking && !prev.water_walking);
        let non_apparel_ne = self.innate_night_eye
            || has_active_ne
            || (self.night_eye && !prev.night_eye);
        self.water_breathing = non_apparel_wb || summary.water_breathing;
        self.water_walking = non_apparel_ww || summary.water_walking;
        self.night_eye = non_apparel_ne || summary.night_eye;
        self.apparel_summary = summary.clone();
        summary
    }

    /// Triggers an on-strike weapon enchantment, draining `enchant_cost` charge.
    pub fn strike_with_enchanted_weapon(
        &self,
        weapon_enchant: &EnchantmentDef,
        current_charge: &mut f32,
        magic_data: &OblivionMagicData,
        caster: &EffectActorSnapshot,
        target: &EffectActorSnapshot,
    ) -> Result<EnchantedWeaponStrikeOutcome, CastError> {
        if weapon_enchant.effects.is_empty() {
            return Err(CastError::EmptySpell);
        }
        let cost = weapon_enchant.enchant_cost as f32;
        if *current_charge + 1e-4 < cost {
            return Err(CastError::InsufficientCharge {
                needed: weapon_enchant.enchant_cost,
                have: current_charge.floor().max(0.0) as u32,
            });
        }
        *current_charge = (*current_charge - cost).max(0.0);
        let outcomes = weapon_enchant
            .effects
            .iter()
            .map(|eff| execute_effect(eff, magic_data, caster, target, 1.0))
            .collect();
        Ok(EnchantedWeaponStrikeOutcome {
            charge_consumed: cost,
            remaining_charge: *current_charge,
            outcomes,
        })
    }

    /// Applies verified passive racial bonuses and birthsign bonuses (including
    /// Atronach `stunted_magicka = true`, `50%` Spell Absorption, `+150` Magicka)
    /// `[observed: Oblivion.esm RACE/BSGN/SPLO]`.
    ///
    /// Idempotent: subtracts the previously applied origin bonus before applying
    /// the new selection so repeated calls never double-stack `[design]`.
    pub fn apply_race_and_birthsign(
        &mut self,
        character: &mut OblivionCharacterState,
        race: Option<PlayableRace>,
        birthsign: Option<BirthsignKind>,
    ) {
        // Revert prior origin bonus before applying the new race/birthsign.
        let prev = std::mem::take(&mut self.applied_origin_bonus);
        character.magicka_bonus -= prev.magicka_bonus;
        self.resists.magic -= prev.resists.magic;
        self.resists.fire -= prev.resists.fire;
        self.resists.frost -= prev.resists.frost;
        self.resists.shock -= prev.resists.shock;
        self.resists.disease -= prev.resists.disease;
        self.resists.poison -= prev.resists.poison;
        self.resists.spell_absorb -= prev.resists.spell_absorb;
        self.weaknesses.magic -= prev.weaknesses.magic;
        self.weaknesses.fire -= prev.weaknesses.fire;
        self.weaknesses.frost -= prev.weaknesses.frost;
        self.weaknesses.shock -= prev.weaknesses.shock;
        for (idx, delta) in prev.attribute_deltas.into_iter().enumerate() {
            if delta > 0 {
                character.attributes[idx] = character.attributes[idx].saturating_sub(delta);
            }
        }
        self.race_id = None;
        self.birthsign_id = None;

        let mut next = OriginBonusSummary::default();
        if let Some(r) = race {
            self.race_id = Some(r.form_id());
            let p = r.profile();
            next.magicka_bonus += p.magicka_bonus;
            next.resists.magic += p.resist_magic;
            next.resists.fire += p.resist_fire;
            next.resists.frost += p.resist_frost;
            next.resists.shock += p.resist_shock;
            next.resists.disease += p.resist_disease;
            next.resists.poison += p.resist_poison;
            next.weaknesses.fire += p.weakness_fire;
            next.weaknesses.frost += p.weakness_frost;
            next.weaknesses.shock += p.weakness_shock;
            if p.water_breathing {
                next.water_breathing = true;
            }
        }
        if let Some(b) = birthsign {
            self.birthsign_id = Some(b.form_id());
            let p = b.profile();
            next.magicka_bonus += p.magicka_bonus;
            next.resists.spell_absorb += p.spell_absorb;
            next.weaknesses.magic += p.weakness_magic;
            next.weaknesses.fire += p.weakness_fire;
            if p.stunted_magicka {
                next.stunted_magicka = true;
            }
            for &(attr, bonus) in p.attribute_bonuses {
                let idx = attr.index();
                let before = character.attribute(attr);
                let after = before.saturating_add(bonus);
                character.set_attribute(attr, after);
                next.attribute_deltas[idx] =
                    next.attribute_deltas[idx].saturating_add(character.attribute(attr) - before);
            }
        }

        character.magicka_bonus += next.magicka_bonus;
        self.resists.magic += next.resists.magic;
        self.resists.fire += next.resists.fire;
        self.resists.frost += next.resists.frost;
        self.resists.shock += next.resists.shock;
        self.resists.disease += next.resists.disease;
        self.resists.poison += next.resists.poison;
        self.resists.spell_absorb += next.resists.spell_absorb;
        self.weaknesses.magic += next.weaknesses.magic;
        self.weaknesses.fire += next.weaknesses.fire;
        self.weaknesses.frost += next.weaknesses.frost;
        self.weaknesses.shock += next.weaknesses.shock;

        let has_active_wb = self.active_effects.iter().any(|e| e.effect_sig == *b"WABR");
        self.innate_water_breathing = next.water_breathing;
        self.water_breathing =
            self.innate_water_breathing || self.apparel_summary.water_breathing || has_active_wb;

        let has_active_stma = self.active_effects.iter().any(|e| e.effect_sig == *b"STMA");
        let non_origin_stunted = has_active_stma || (self.stunted_magicka && !prev.stunted_magicka);
        self.stunted_magicka = non_origin_stunted || next.stunted_magicka;

        self.applied_origin_bonus = next;
        character.magicka = character.max_magicka();
        character.clamp_pools();
    }

    /// Advances character Magicka and Fatigue regen, blocking passive Magicka
    /// regeneration when `self.stunted_magicka` is `true` (e.g. Atronach sign)
    /// `[documented: UESP Oblivion Stunted Magicka]`.
    pub fn tick_regen_respecting_stunted(
        &self,
        character: &mut OblivionCharacterState,
        dt_secs: f32,
        running: bool,
    ) {
        if dt_secs <= 0.0 || !dt_secs.is_finite() {
            return;
        }
        let saved_magicka = character.magicka;
        character.tick_regen(dt_secs, running);
        if self.stunted_magicka {
            character.magicka = saved_magicka;
        }
    }

    /// Returns `true` if a 24-hour Greater Power is ready to cast.
    pub fn can_use_greater_power(&self, spell_id: FormId) -> bool {
        self.power_cooldowns.get(&spell_id).copied().unwrap_or(0.0) <= 0.0
    }

    /// Consumes a 24-hour Greater Power if off cooldown, returning `false` otherwise
    /// (`[documented: UESP Oblivion Powers]`).
    pub fn trigger_greater_power(&mut self, spell_id: FormId) -> bool {
        if !self.can_use_greater_power(spell_id) {
            return false;
        }
        self.power_cooldowns.insert(spell_id, GREATER_POWER_COOLDOWN_SECS);
        true
    }

    /// Advances Greater Power cooldown timers by `game_dt_secs` (game-time seconds).
    pub fn tick_power_cooldowns(&mut self, game_dt_secs: f32) {
        if game_dt_secs <= 0.0 || !game_dt_secs.is_finite() {
            return;
        }
        self.power_cooldowns.retain(|_, rem| {
            *rem -= game_dt_secs;
            *rem > 0.0
        });
    }

    /// Equips a conjured bound weapon/armor piece in `slot`, returning any displaced piece.
    pub fn conjure_bound_item(
        &mut self,
        slot: BoundSlot,
        item_id: FormId,
        source_spell: FormId,
        duration_secs: f32,
    ) -> Option<ActiveBoundItem> {
        self.bound_items.insert(
            slot,
            ActiveBoundItem {
                item_id,
                source_spell,
                slot,
                remaining_secs: duration_secs.max(0.0),
                unbreakable: true,
            },
        )
    }

    /// Returns `true` if `item_id` is an active bound item (unbreakable for W2.1 durability).
    pub fn is_bound_item_unbreakable(&self, item_id: FormId) -> bool {
        self.bound_items.values().any(|b| b.item_id == item_id && b.unbreakable)
    }

    /// Advances active effect, summon, and bound-gear timers by `dt_secs`.
    pub fn tick_timers(&mut self, dt_secs: f32) -> MagicTickReport {
        let mut report = MagicTickReport::default();
        if dt_secs <= 0.0 || !dt_secs.is_finite() {
            return report;
        }

        let mut kept_effects = Vec::with_capacity(self.active_effects.len());
        for mut eff in self.active_effects.drain(..) {
            if eff.permanent {
                kept_effects.push(eff);
                continue;
            }
            eff.remaining_secs -= dt_secs;
            if eff.remaining_secs <= 0.0 {
                report.expired_effects.push(eff);
            } else {
                kept_effects.push(eff);
            }
        }
        self.active_effects = kept_effects;

        if let Some(mut summon) = self.active_summon.take() {
            summon.remaining_secs -= dt_secs;
            if summon.remaining_secs <= 0.0 {
                report.expired_summon = Some(summon);
            } else {
                self.active_summon = Some(summon);
            }
        }

        let mut expired_slots = Vec::new();
        for (&slot, item) in &mut self.bound_items {
            item.remaining_secs -= dt_secs;
            if item.remaining_secs <= 0.0 {
                expired_slots.push(slot);
            }
        }
        for slot in expired_slots {
            if let Some(item) = self.bound_items.remove(&slot) {
                report.expired_bound_items.push(item);
            }
        }

        let mut kept_potions = Vec::with_capacity(self.active_potions.len());
        for mut pot in self.active_potions.drain(..) {
            pot.remaining_secs -= dt_secs;
            if pot.remaining_secs <= 0.0 {
                report.expired_potions.push(pot);
            } else {
                kept_potions.push(pot);
            }
        }
        self.active_potions = kept_potions;

        report
    }
}

fn add_resist_field(profile: &mut ResistProfile, kind: ResistKind, delta: f32) {
    match kind {
        ResistKind::Magic => profile.magic += delta,
        ResistKind::Fire => profile.fire += delta,
        ResistKind::Frost => profile.frost += delta,
        ResistKind::Shock => profile.shock += delta,
        ResistKind::Poison => profile.poison += delta,
        ResistKind::Disease => profile.disease += delta,
        ResistKind::Paralysis => profile.paralysis += delta,
    }
}
