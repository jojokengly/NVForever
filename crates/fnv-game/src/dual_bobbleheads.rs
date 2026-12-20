//! Fallout 3 Bobblehead dual-mode handler for Native TTW (`docs/design/native-ttw.md`
//! §W2-D.4) [design].
//!
//! All 20 `BobbleheadPlaced*` (`ACTI`) and `Bobblehead*` (`MISC`) FormIDs and EDIDs below
//! were verified read-only against `Fallout3.esm` [observed].
//!
//! - **`BobbleheadMode::Fallout3`:** returns [`BobbleheadPickupOutcome::VanillaPassthrough`]
//!   so vanilla FO3 scripts grant `+1 SPECIAL` / `+10 Skill`.
//! - **`BobbleheadMode::TtwPerks`:** keeps the inventory trophy `MISC` item (so Megaton and
//!   Tenpenny `BobbleheadDisplay*` stands remain 100% functional) and grants the matching
//!   synthetic passive mini-perk (`0xFE7D_C100..=0xFE7D_C113`, persisted in
//!   `PlayerState::perks` and `PlayerState::foreign_perks` for cross-wasteland transfer).

use crate::actor_values as av;
use crate::game::Game;
use fnv_install::{BobbleheadMode, GameKind};
use fnv_save::PortablePerk;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// Base FormID for the 20 synthetic Bobblehead perks (`0xFE7D_C100..=0xFE7D_C113`),
/// strictly inside `fnv_save::RPG_FORM_START..RPG_FORM_END`.
pub const BOBBLEHEAD_PERK_BASE: u32 = 0xFE7D_C100;

/// Definition of one Fallout 3 Bobblehead and its TTW passive mini-perk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BobbleheadEntry {
    pub perk_id: FormId,
    pub perk_edid: &'static str,
    pub perk_name: &'static str,
    pub description: &'static str,
    pub placed_acti_id: FormId,
    pub placed_edid: &'static str,
    pub trophy_misc_id: FormId,
    pub trophy_edid: &'static str,
    pub vanilla_av: u16,
    pub vanilla_bonus: f64,
}

/// Complete table of all 20 verified Fallout 3 Bobbleheads (7 SPECIAL + 13 Skill)
/// [observed: `Fallout3.esm` `ACTI` + `MISC` records].
pub const BOBBLEHEADS: [BobbleheadEntry; 20] = [
    // 7 SPECIAL Bobbleheads
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE),
        perk_edid: "TTWBobbleheadSTR",
        perk_name: "Strength Bobblehead",
        description: "+25 Maximum Carry Weight.",
        placed_acti_id: FormId(0x0004_16C5),
        placed_edid: "BobbleheadPlacedSTR",
        trophy_misc_id: FormId(0x0003_8832),
        trophy_edid: "BobbleheadSTR",
        vanilla_av: av::STRENGTH,
        vanilla_bonus: 1.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 1),
        perk_edid: "TTWBobbleheadPER",
        perk_name: "Perception Bobblehead",
        description: "-15% Weapon Spread.",
        placed_acti_id: FormId(0x0004_16BF),
        placed_edid: "BobbleheadPlacedPER",
        trophy_misc_id: FormId(0x0003_8833),
        trophy_edid: "BobbleheadPER",
        vanilla_av: av::PERCEPTION,
        vanilla_bonus: 1.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 2),
        perk_edid: "TTWBobbleheadEND",
        perk_name: "Endurance Bobblehead",
        description: "+2 DT (or +5 DR in Native armor mode).",
        placed_acti_id: FormId(0x0004_16B7),
        placed_edid: "BobbleheadPlacedEND",
        trophy_misc_id: FormId(0x0003_8834),
        trophy_edid: "BobbleheadEND",
        vanilla_av: av::ENDURANCE,
        vanilla_bonus: 1.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 3),
        perk_edid: "TTWBobbleheadCHA",
        perk_name: "Charisma Bobblehead",
        description: "Ignore Karma limits for FO3 companion recruitment and +10% Companion Nerve.",
        placed_acti_id: FormId(0x0004_16B6),
        placed_edid: "BobbleheadPlacedCHA",
        trophy_misc_id: FormId(0x0003_8850),
        trophy_edid: "BobbleheadCHA",
        vanilla_av: av::CHARISMA,
        vanilla_bonus: 1.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 4),
        perk_edid: "TTWBobbleheadINT",
        perk_name: "Intelligence Bobblehead",
        description: "+1 Skill Point per level.",
        placed_acti_id: FormId(0x0004_16BA),
        placed_edid: "BobbleheadPlacedINT",
        trophy_misc_id: FormId(0x0003_885C),
        trophy_edid: "BobbleheadINT",
        vanilla_av: av::INTELLIGENCE,
        vanilla_bonus: 1.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 5),
        perk_edid: "TTWBobbleheadAGL",
        perk_name: "Agility Bobblehead",
        description: "+10% Movement Speed and +10% AP Regeneration.",
        placed_acti_id: FormId(0x0004_16B3),
        placed_edid: "BobbleheadPlacedAGL",
        trophy_misc_id: FormId(0x0003_88E5),
        trophy_edid: "BobbleheadAGL",
        vanilla_av: av::AGILITY,
        vanilla_bonus: 1.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 6),
        perk_edid: "TTWBobbleheadLUK",
        perk_name: "Luck Bobblehead",
        description: "+3% Critical Hit Chance.",
        placed_acti_id: FormId(0x0004_16BC),
        placed_edid: "BobbleheadPlacedLUK",
        trophy_misc_id: FormId(0x0003_88E6),
        trophy_edid: "BobbleheadLUK",
        vanilla_av: av::LUCK,
        vanilla_bonus: 1.0,
    },
    // 13 Skill Bobbleheads
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 7),
        perk_edid: "TTWBobbleheadBART",
        perk_name: "Barter Bobblehead",
        description: "-5% buy prices and +5% sell prices.",
        placed_acti_id: FormId(0x0004_16B4),
        placed_edid: "BobbleheadPlacedBART",
        trophy_misc_id: FormId(0x0003_88F3),
        trophy_edid: "BobbleheadBART",
        vanilla_av: av::BARTER,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 8),
        perk_edid: "TTWBobbleheadBGUN",
        perk_name: "Big Guns Bobblehead",
        description: "+10% Heavy Weapon damage.",
        placed_acti_id: FormId(0x0004_16B5),
        placed_edid: "BobbleheadPlacedBGUN",
        trophy_misc_id: FormId(0x0003_8906),
        trophy_edid: "BobbleheadBGUN",
        vanilla_av: av::BIG_GUNS,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 9),
        perk_edid: "TTWBobbleheadERGW",
        perk_name: "Energy Weapons Bobblehead",
        description: "+10% Energy Weapon critical damage.",
        placed_acti_id: FormId(0x0004_16B8),
        placed_edid: "BobbleheadPlacedERGW",
        trophy_misc_id: FormId(0x0003_892F),
        trophy_edid: "BobbleheadERGW",
        vanilla_av: av::ENERGY_WEAPONS,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 10),
        perk_edid: "TTWBobbleheadEXPL",
        perk_name: "Explosives Bobblehead",
        description: "+10% Explosive damage.",
        placed_acti_id: FormId(0x0004_16B9),
        placed_edid: "BobbleheadPlacedEXPL",
        trophy_misc_id: FormId(0x0003_8930),
        trophy_edid: "BobbleheadEXPL",
        vanilla_av: av::EXPLOSIVES,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 11),
        perk_edid: "TTWBobbleheadLOCK",
        perk_name: "Lockpick Bobblehead",
        description: "+20% Bobby Pin durability.",
        placed_acti_id: FormId(0x0004_16BB),
        placed_edid: "BobbleheadPlacedLOCK",
        trophy_misc_id: FormId(0x0003_8931),
        trophy_edid: "BobbleheadLOCK",
        vanilla_av: av::LOCKPICK,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 12),
        perk_edid: "TTWBobbleheadMEDI",
        perk_name: "Medicine Bobblehead",
        description: "+10% Stimpak healing.",
        placed_acti_id: FormId(0x0004_16BD),
        placed_edid: "BobbleheadPlacedMEDI",
        trophy_misc_id: FormId(0x0003_8950),
        trophy_edid: "BobbleheadMEDI",
        vanilla_av: av::MEDICINE,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 13),
        perk_edid: "TTWBobbleheadMELE",
        perk_name: "Melee Weapons Bobblehead",
        description: "+10% Melee power-attack damage.",
        placed_acti_id: FormId(0x0004_16BE),
        placed_edid: "BobbleheadPlacedMELE",
        trophy_misc_id: FormId(0x0003_8951),
        trophy_edid: "BobbleheadMELE",
        vanilla_av: av::MELEE_WEAPONS,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 14),
        perk_edid: "TTWBobbleheadREPR",
        perk_name: "Repair Bobblehead",
        description: "-15% weapon and armor wear.",
        placed_acti_id: FormId(0x0004_16C0),
        placed_edid: "BobbleheadPlacedREPR",
        trophy_misc_id: FormId(0x0003_8952),
        trophy_edid: "BobbleheadREPR",
        vanilla_av: av::REPAIR,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 15),
        perk_edid: "TTWBobbleheadSCNC",
        perk_name: "Science Bobblehead",
        description: "+1 Terminal hacking attempt.",
        placed_acti_id: FormId(0x0004_16C1),
        placed_edid: "BobbleheadPlacedSCNC",
        trophy_misc_id: FormId(0x0003_8953),
        trophy_edid: "BobbleheadSCNC",
        vanilla_av: av::SCIENCE,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 16),
        perk_edid: "TTWBobbleheadSGUN",
        perk_name: "Small Guns Bobblehead",
        description: "+5% Gun damage.",
        placed_acti_id: FormId(0x0004_16C2),
        placed_edid: "BobbleheadPlacedSGUN",
        trophy_misc_id: FormId(0x0003_8954),
        trophy_edid: "BobbleheadSGUN",
        vanilla_av: av::GUNS,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 17),
        perk_edid: "TTWBobbleheadSNEK",
        perk_name: "Sneak Bobblehead",
        description: "+10% Sneak critical damage.",
        placed_acti_id: FormId(0x0004_16C3),
        placed_edid: "BobbleheadPlacedSNEK",
        trophy_misc_id: FormId(0x0003_8955),
        trophy_edid: "BobbleheadSNEK",
        vanilla_av: av::SNEAK,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 18),
        perk_edid: "TTWBobbleheadSPCH",
        perk_name: "Speech Bobblehead",
        description: "+5% Speech check bonus / -5 Speech threshold.",
        placed_acti_id: FormId(0x0004_16C4),
        placed_edid: "BobbleheadPlacedSPCH",
        trophy_misc_id: FormId(0x0003_8956),
        trophy_edid: "BobbleheadSPCH",
        vanilla_av: av::SPEECH,
        vanilla_bonus: 10.0,
    },
    BobbleheadEntry {
        perk_id: FormId(BOBBLEHEAD_PERK_BASE + 19),
        perk_edid: "TTWBobbleheadUARM",
        perk_name: "Unarmed Bobblehead",
        description: "+10% Unarmed critical damage.",
        placed_acti_id: FormId(0x0004_16C7),
        placed_edid: "BobbleheadPlacedUARM",
        trophy_misc_id: FormId(0x0003_8958),
        trophy_edid: "BobbleheadUARM",
        vanilla_av: av::UNARMED,
        vanilla_bonus: 10.0,
    },
];

/// Outcome of [`intercept_bobblehead_pickup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BobbleheadPickupOutcome {
    /// Either not a bobblehead, outside Native TTW, or `BobbleheadMode::Fallout3`.
    VanillaPassthrough,
    /// Intercepted under `BobbleheadMode::TtwPerks`: vanilla `+1/+10` stat bonus is
    /// suppressed, trophy `MISC` item is preserved in inventory, and `perk_id` is granted.
    GrantedPerk {
        perk_id: FormId,
        perk_edid: &'static str,
        perk_name: &'static str,
        trophy_misc_id: FormId,
        trophy_added: bool,
        already_had: bool,
    },
}

/// Look up a bobblehead entry by its placed `ACTI` ID or inventory trophy `MISC` ID.
pub fn find_bobblehead(form_id: FormId) -> Option<&'static BobbleheadEntry> {
    BOBBLEHEADS
        .iter()
        .find(|b| b.placed_acti_id == form_id || b.trophy_misc_id == form_id)
}

/// Look up a bobblehead entry by its synthetic perk FormID (`0xFE7D_C100..=0xFE7D_C113`).
pub fn find_bobblehead_by_perk(perk_id: FormId) -> Option<&'static BobbleheadEntry> {
    BOBBLEHEADS.iter().find(|b| b.perk_id == perk_id)
}

/// Intercept activation or pickup of a Fallout 3 Bobblehead.
///
/// - When `g.dual_rules()` is `None` or `bobblehead_mode == BobbleheadMode::Fallout3`,
///   returns [`BobbleheadPickupOutcome::VanillaPassthrough`] without mutating `g`.
/// - When `bobblehead_mode == BobbleheadMode::TtwPerks`, grants the matching synthetic
///   passive mini-perk (and stores a [`PortablePerk`] entry in `player.foreign_perks` so
///   it survives DC <-> Mojave transfers), keeps the trophy `MISC` item in the player's
///   inventory for Megaton/Tenpenny display stands, and returns `GrantedPerk`.
pub fn intercept_bobblehead_pickup(g: &mut Game, form_id: FormId) -> BobbleheadPickupOutcome {
    let Some(rules) = g.dual_rules() else {
        return BobbleheadPickupOutcome::VanillaPassthrough;
    };
    if rules.bobblehead_mode != BobbleheadMode::TtwPerks {
        return BobbleheadPickupOutcome::VanillaPassthrough;
    }
    let Some(entry) = find_bobblehead(form_id) else {
        return BobbleheadPickupOutcome::VanillaPassthrough;
    };

    // Register runtime metadata so the perk name & EDID resolve across UI/logs.
    g.data.upsert_runtime_form_meta(
        entry.perk_id,
        *b"PERK",
        Some(entry.perk_edid.to_string()),
        Some(entry.perk_name.to_string()),
        None,
    );

    let already_had = g.player.perks.contains_key(&entry.perk_id);
    if !already_had {
        g.player.perks.insert(entry.perk_id, 1);
        if !g.player.foreign_perks.iter().any(|p| p.origin_form_id == entry.perk_id.0) {
            g.player.foreign_perks.push(PortablePerk {
                origin: GameKind::Fallout3,
                origin_form_id: entry.perk_id.0,
                edid: entry.perk_edid.to_string(),
                rank: 1,
            });
        }
    }

    // Keep the trophy item in the player's inventory so Megaton/Tenpenny display stands work.
    let have_trophy = g.world.item_count(FormId::PLAYER_REF, entry.trophy_misc_id).unwrap_or(0);
    let trophy_added = if have_trophy <= 0 {
        g.world.add_item(FormId::PLAYER_REF, entry.trophy_misc_id, 1).is_ok()
    } else {
        false
    };

    if !already_had && entry.perk_id.0 == BOBBLEHEAD_PERK_BASE {
        crate::functions::actor::sync_carry(g, FormId::PLAYER_REF, av::CARRY_WEIGHT);
    }

    BobbleheadPickupOutcome::GrantedPerk {
        perk_id: entry.perk_id,
        perk_edid: entry.perk_edid,
        perk_name: entry.perk_name,
        trophy_misc_id: entry.trophy_misc_id,
        trophy_added,
        already_had,
    }
}

/// Aggregated passive bonuses from collected TTW-mode Bobblehead perks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BobbleheadBonuses {
    pub carry_weight: f64,
    pub spread_mult: f64,
    pub bonus_dt: f64,
    pub bonus_dr: f64,
    pub ignore_companion_karma: bool,
    pub companion_nerve_bonus: f64,
    pub skill_points_per_level: i32,
    pub move_speed_mult: f64,
    pub ap_regen_mult: f64,
    pub crit_chance_bonus: f64,
    pub buy_price_mult: f64,
    pub sell_price_mult: f64,
    pub heavy_weapon_damage_mult: f64,
    pub energy_crit_damage_mult: f64,
    pub explosive_damage_mult: f64,
    pub bobby_pin_durability_mult: f64,
    pub stimpak_heal_mult: f64,
    pub melee_power_attack_mult: f64,
    pub gear_wear_mult: f64,
    pub extra_hacking_attempts: i32,
    pub gun_damage_mult: f64,
    pub sneak_crit_damage_mult: f64,
    pub speech_threshold_reduction: i32,
    pub unarmed_crit_damage_mult: f64,
}

impl Default for BobbleheadBonuses {
    fn default() -> Self {
        Self {
            carry_weight: 0.0,
            spread_mult: 1.0,
            bonus_dt: 0.0,
            bonus_dr: 0.0,
            ignore_companion_karma: false,
            companion_nerve_bonus: 0.0,
            skill_points_per_level: 0,
            move_speed_mult: 1.0,
            ap_regen_mult: 1.0,
            crit_chance_bonus: 0.0,
            buy_price_mult: 1.0,
            sell_price_mult: 1.0,
            heavy_weapon_damage_mult: 1.0,
            energy_crit_damage_mult: 1.0,
            explosive_damage_mult: 1.0,
            bobby_pin_durability_mult: 1.0,
            stimpak_heal_mult: 1.0,
            melee_power_attack_mult: 1.0,
            gear_wear_mult: 1.0,
            extra_hacking_attempts: 0,
            gun_damage_mult: 1.0,
            sneak_crit_damage_mult: 1.0,
            speech_threshold_reduction: 0,
            unarmed_crit_damage_mult: 1.0,
        }
    }
}

/// Compute aggregate passive bonuses from `perks` containing TTW bobblehead perk IDs.
pub fn bobblehead_bonuses(perks: &BTreeMap<FormId, u8>) -> BobbleheadBonuses {
    let has = |offset: u32| perks.get(&FormId(BOBBLEHEAD_PERK_BASE + offset)).copied().unwrap_or(0) > 0;
    let mut b = BobbleheadBonuses::default();
    if has(0) {
        b.carry_weight = 25.0;
    }
    if has(1) {
        b.spread_mult = 0.85;
    }
    if has(2) {
        b.bonus_dt = 2.0;
        b.bonus_dr = 5.0;
    }
    if has(3) {
        b.ignore_companion_karma = true;
        b.companion_nerve_bonus = 0.10;
    }
    if has(4) {
        b.skill_points_per_level = 1;
    }
    if has(5) {
        b.move_speed_mult = 1.10;
        b.ap_regen_mult = 1.10;
    }
    if has(6) {
        b.crit_chance_bonus = 3.0;
    }
    if has(7) {
        b.buy_price_mult = 0.95;
        b.sell_price_mult = 1.05;
    }
    if has(8) {
        b.heavy_weapon_damage_mult = 1.10;
    }
    if has(9) {
        b.energy_crit_damage_mult = 1.10;
    }
    if has(10) {
        b.explosive_damage_mult = 1.10;
    }
    if has(11) {
        b.bobby_pin_durability_mult = 1.20;
    }
    if has(12) {
        b.stimpak_heal_mult = 1.10;
    }
    if has(13) {
        b.melee_power_attack_mult = 1.10;
    }
    if has(14) {
        b.gear_wear_mult = 0.85;
    }
    if has(15) {
        b.extra_hacking_attempts = 1;
    }
    if has(16) {
        b.gun_damage_mult = 1.05;
    }
    if has(17) {
        b.sneak_crit_damage_mult = 1.10;
    }
    if has(18) {
        b.speech_threshold_reduction = 5;
    }
    if has(19) {
        b.unarmed_crit_damage_mult = 1.10;
    }
    b
}

/// Active bobblehead bonuses for `g` (default zeros/1.0 outside `TtwPerks` mode).
pub fn active_bobblehead_bonuses(g: &Game) -> BobbleheadBonuses {
    if !g.dual_rules().is_some_and(|r| r.bobblehead_mode == BobbleheadMode::TtwPerks) {
        return BobbleheadBonuses::default();
    }
    bobblehead_bonuses(&g.player.perks)
}

/// Whether the Charisma Bobblehead passive is active, waiving FO3 companion recruitment
/// Karma restrictions in `BobbleheadMode::TtwPerks`.
pub fn ignores_companion_karma(g: &Game) -> bool {
    active_bobblehead_bonuses(g).ignore_companion_karma
}

fn weapon_is_heavy(g: &Game, weapon: FormId, raw_skill: Option<u16>) -> bool {
    if raw_skill == Some(av::BIG_GUNS) {
        return true;
    }
    let weight = g.world.forms.get(weapon).and_then(|b| match &b.data {
        fnv_sim::forms::BaseData::Item(it) => it.weight,
        _ => None,
    });
    weight.is_some_and(|w| w >= crate::perks::HEAVY_WEAPON_WEIGHT)
}

/// Synthetic perk entry operations supplied by collected TTW Bobblehead perks for
/// `actor` at perk entry `point`. Strictly empty outside `BobbleheadMode::TtwPerks` or
/// for non-player actors.
pub fn bobblehead_entry_ops(
    g: &Game,
    actor: FormId,
    point: u8,
    tabs: &[Option<FormId>],
) -> Vec<(FormId, crate::perks::Op)> {
    use crate::perks::{self as p, Op};
    if actor != FormId::PLAYER_REF {
        return Vec::new();
    }
    let Some(rules) = g.dual_rules() else {
        return Vec::new();
    };
    if rules.bobblehead_mode != BobbleheadMode::TtwPerks {
        return Vec::new();
    }
    let b = bobblehead_bonuses(&g.player.perks);
    let mut out = Vec::new();
    let weapon = tabs.first().copied().flatten().filter(|f| f.0 != 0);
    let raw_skill = weapon.and_then(|w| {
        let base_w = g.unclone(w);
        g.data.weapon_skills.get(&base_w).map(|&s| s as u16)
    });
    let heavy = weapon.is_some_and(|w| weapon_is_heavy(g, g.unclone(w), raw_skill));

    match point {
        p::GET_MAX_CARRY_WEIGHT => {
            if b.carry_weight != 0.0 {
                out.push((FormId(BOBBLEHEAD_PERK_BASE), Op::Add(b.carry_weight)));
            }
        }
        p::CALCULATE_GUN_SPREAD => {
            if b.spread_mult != 1.0 {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 1), Op::Mul(b.spread_mult)));
            }
        }
        p::MODIFY_DAMAGE_THRESHOLD_DEFENDER => {
            if b.bonus_dt != 0.0 && rules.armor_formula == fnv_install::ArmorFormulaMode::HybridDtDr {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 2), Op::Add(b.bonus_dt)));
            }
        }
        p::CALCULATE_MY_CRITICAL_HIT_CHANCE => {
            if b.crit_chance_bonus != 0.0 {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 6), Op::Add(b.crit_chance_bonus)));
            }
        }
        p::CALCULATE_WEAPON_DAMAGE => {
            if b.heavy_weapon_damage_mult != 1.0 && heavy {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 8), Op::Mul(b.heavy_weapon_damage_mult)));
            }
            if b.explosive_damage_mult != 1.0 && raw_skill == Some(av::EXPLOSIVES) {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 10), Op::Mul(b.explosive_damage_mult)));
            }
            if b.gun_damage_mult != 1.0 && raw_skill == Some(av::GUNS) && !heavy {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 16), Op::Mul(b.gun_damage_mult)));
            }
        }
        p::CALCULATE_MY_CRITICAL_HIT_DAMAGE => {
            if b.energy_crit_damage_mult != 1.0 && raw_skill == Some(av::ENERGY_WEAPONS) {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 9), Op::Mul(b.energy_crit_damage_mult)));
            }
            if b.unarmed_crit_damage_mult != 1.0
                && (raw_skill == Some(av::UNARMED) || weapon == Some(FormId(0x0000_01F4)))
            {
                out.push((FormId(BOBBLEHEAD_PERK_BASE + 19), Op::Mul(b.unarmed_crit_damage_mult)));
            }
        }
        p::MODIFY_ITEM_DAMAGE if b.gear_wear_mult != 1.0 => {
            out.push((FormId(BOBBLEHEAD_PERK_BASE + 14), Op::Mul(b.gear_wear_mult)));
        }
        _ => {}
    }
    out
}
