//! Native TTW Wave 2 deep cross-wasteland companion parity (`W2-B`) [design].
//!
//! Covers all 8 Fallout 3 companions and all 8 Fallout: New Vegas companions across BOTH
//! wastelands:
//! - Synthetic active companion perks in `fnv_save::RPG_FORM_START`
//!   (`0xFE7D_C001..=0xFE7D_C008` for FO3 companions, `0xFE7D_C011..=0xFE7D_C018` for FNV
//!   companions projected into DC), applied idempotently via `g.lu3.perk_edits`,
//!   `g.player.perks`, and `av_permanent` deltas with zero edits to `data.rs`.
//! - Cross-wasteland dismissal destination routing (`OriginalHome`, `Lucky38Suite`,
//!   `MegatonHouse`, `TenpennySuite`), atomic persistence in
//!   `<saves>/dual/<playthrough_id>/dismissed_companions.json` with backwards-compatible
//!   reading of Wave 1's `returning_companions.json`, and cell-entry respawning with
//!   `teammate = false`, `waiting = true`, and inventory intact.
//! - Classic TTW `1 Humanoid + 1 Non-Humanoid` follower-slot classification and
//!   enforcement gated on `DualWastelandRules::companion_slot_limit`.

use crate::actor_values as av;
use crate::data::{EntryPointDef, PerkDef, PerkEffect, PerkEntry};
use crate::dual_wasteland::{
    register_cross_game_companion_sim_and_meta, PortableModelInfo,
};
use crate::game::Game;
use crate::perks::{
    ADD_VALUE, ACTION_POINT_COST, CALCULATE_GUN_SPREAD, CALCULATE_MY_CRITICAL_HIT_CHANCE,
    CALCULATE_MY_CRITICAL_HIT_DAMAGE, CALCULATE_WEAPON_DAMAGE, GET_MAX_CARRY_WEIGHT,
    HAS_IMPROVED_DETECTION, HAS_IMPROVED_ITEM_DETECTION, HAS_IMPROVED_SPOTTING,
    MODIFY_DAMAGE_THRESHOLD_DEFENDER, MODIFY_ITEM_DAMAGE, MODIFY_RECOVERED_HEALTH,
    MULTIPLY_VALUE, RELOAD_SPEED, SET_VALUE,
};
use fnv_install::{guard_write, EngineHome, GameKind};
use fnv_save::{
    read_returning_companions, CrossGameCompanionBinding, CrossGameItemBinding,
    PortableCompanion, SaveError, CROSS_GAME_COMPANION_BASE, CROSS_GAME_COMPANION_END,
    CROSS_GAME_COMPANION_REF_BASE, CROSS_GAME_COMPANION_REF_END, RPG_FORM_START,
};
use fnv_sim::forms::{BaseData, Item};
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// File name of the Wave 2 dismissed-companions store under
/// `<saves>/dual/<playthrough_id>/` [design].
pub const DISMISSED_COMPANIONS_FILENAME: &str = "dismissed_companions.json";

/// Synthetic companion perk FormIDs inside `RPG_FORM_START` (`0xFE7D_C000..0xFE7D_D000`).
pub const PERK_FAWKES: FormId = FormId(RPG_FORM_START + 0x01); // 0xFE7D_C001
pub const PERK_CHARON: FormId = FormId(RPG_FORM_START + 0x02); // 0xFE7D_C002
pub const PERK_DOGMEAT: FormId = FormId(RPG_FORM_START + 0x03); // 0xFE7D_C003
pub const PERK_CLOVER: FormId = FormId(RPG_FORM_START + 0x04); // 0xFE7D_C004
pub const PERK_JERICHO: FormId = FormId(RPG_FORM_START + 0x05); // 0xFE7D_C005
pub const PERK_CROSS: FormId = FormId(RPG_FORM_START + 0x06); // 0xFE7D_C006
pub const PERK_RL3: FormId = FormId(RPG_FORM_START + 0x07); // 0xFE7D_C007
pub const PERK_BUTCH: FormId = FormId(RPG_FORM_START + 0x08); // 0xFE7D_C008

pub const PERK_BOONE_MIRROR: FormId = FormId(RPG_FORM_START + 0x11); // 0xFE7D_C011
pub const PERK_EDE_MIRROR: FormId = FormId(RPG_FORM_START + 0x12); // 0xFE7D_C012
pub const PERK_VERONICA_MIRROR: FormId = FormId(RPG_FORM_START + 0x13); // 0xFE7D_C013
pub const PERK_CASS_MIRROR: FormId = FormId(RPG_FORM_START + 0x14); // 0xFE7D_C014
pub const PERK_ARCADE_MIRROR: FormId = FormId(RPG_FORM_START + 0x15); // 0xFE7D_C015
pub const PERK_RAUL_MIRROR: FormId = FormId(RPG_FORM_START + 0x16); // 0xFE7D_C016
pub const PERK_LILY_MIRROR: FormId = FormId(RPG_FORM_START + 0x17); // 0xFE7D_C017
pub const PERK_REX_MIRROR: FormId = FormId(RPG_FORM_START + 0x18); // 0xFE7D_C018

/// Co-op puppet reference range skipped when inspecting player companions.
const COOP_PUPPET_RANGE: std::ops::Range<u32> = 0xFE00_C000..0xFE00_C100;

/// Classic TTW follower slot classification [design].
///
/// Matches classic TTW: `Dogmeat`, `Sergeant RL-3`, `ED-E`, and `Rex` occupy the
/// `NonHumanoid` slot; `Fawkes`, `Lily`, `Charon`, `Jericho`, `Clover`, `Star Paladin
/// Cross`, `Butch`, `Boone`, `Veronica`, `Cass`, `Arcade`, and `Raul` occupy the
/// `Humanoid` slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanionSlotClass {
    Humanoid,
    NonHumanoid,
}

/// Active teammate counts partitioned by [`CompanionSlotClass`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompanionSlotUsage {
    pub humanoid: usize,
    pub non_humanoid: usize,
}

/// Static specification for one of the 16 canonical FO3/FNV companions and its active
/// synthetic perk.
#[derive(Debug, Clone, Copy)]
pub struct CompanionPerkSpec {
    pub origin: GameKind,
    /// Verified base `NPC_`/`CREA` FormID in the companion's native master.
    pub base_form_id: u32,
    /// Alternate base FormIDs (e.g. ED-E upgrades, pre-Nightkin Lily).
    pub alt_base_form_ids: &'static [u32],
    /// Verified base EditorID in the companion's native master.
    pub base_edid: &'static str,
    /// Additional accepted EditorID aliases (case-insensitive).
    pub edid_aliases: &'static [&'static str],
    pub slot_class: CompanionSlotClass,
    pub perk_id: FormId,
    pub perk_edid: &'static str,
    pub perk_name: &'static str,
    pub description: &'static str,
    /// Native FNV perk EditorID (prevents double-stacking when in Mojave).
    pub native_perk_edid: Option<&'static str>,
    /// Native FNV perk FormID, verified against `FalloutNV.esm`.
    pub native_perk_id: Option<u32>,
    /// Entry points: `(point, function, value)`.
    pub entry_points: &'static [(u8, u8, f32)],
    /// Permanent actor-value bonuses applied while the companion is active.
    pub av_bonuses: &'static [(u16, f64)],
    /// Energy resistance percentage bonus (used by Star Paladin Cross's *Second Skin*).
    pub energy_resist_bonus: f64,
}

/// All 16 canonical companion perk definitions (8 FO3 + 8 FNV) [observed: base FormIDs
/// and FNV perk IDs/entry points verified against `Fallout3.esm` & `FalloutNV.esm`;
/// design: FO3 perk bonuses].
pub const COMPANION_PERKS: [CompanionPerkSpec; 16] = [
    // ---- Fallout 3 (8) ----
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0003_D34E,
        alt_base_form_ids: &[],
        base_edid: "MQ08Fawkes",
        edid_aliases: &["Fawkes"],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_FAWKES,
        perk_edid: "NVFTTWPerkFawkes",
        perk_name: "Over-Compensation",
        description: "While Fawkes is an active companion, you gain +25% Radiation Resistance and +15 Max Carry Weight.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[(GET_MAX_CARRY_WEIGHT, ADD_VALUE, 15.0)],
        av_bonuses: &[(av::RAD_RESISTANCE, 25.0)],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0001_56F6,
        alt_base_form_ids: &[],
        base_edid: "Charon",
        edid_aliases: &[],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_CHARON,
        perk_edid: "NVFTTWPerkCharon",
        perk_name: "The Contract",
        description: "While Charon is an active companion, shotguns and rifles deal +10% damage with -15% spread.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[
            (CALCULATE_WEAPON_DAMAGE, MULTIPLY_VALUE, 1.10),
            (CALCULATE_GUN_SPREAD, MULTIPLY_VALUE, 0.85),
        ],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0006_A772,
        alt_base_form_ids: &[],
        base_edid: "FFEU255Dogmeat",
        edid_aliases: &["Dogmeat"],
        slot_class: CompanionSlotClass::NonHumanoid,
        perk_id: PERK_DOGMEAT,
        perk_edid: "NVFTTWPerkDogmeat",
        perk_name: "Man's Best Friend",
        description: "While Dogmeat is an active companion, you gain +1 Perception and +5% Critical Chance.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[(CALCULATE_MY_CRITICAL_HIT_CHANCE, ADD_VALUE, 5.0)],
        av_bonuses: &[(av::PERCEPTION, 1.0)],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0001_56A2,
        alt_base_form_ids: &[],
        base_edid: "Clover",
        edid_aliases: &[],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_CLOVER,
        perk_edid: "NVFTTWPerkClover",
        perk_name: "Get Lucky",
        description: "While Clover is an active companion, you gain +5% Critical Chance and +15% Melee/Unarmed damage.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[
            (CALCULATE_MY_CRITICAL_HIT_CHANCE, ADD_VALUE, 5.0),
            (CALCULATE_WEAPON_DAMAGE, MULTIPLY_VALUE, 1.15),
        ],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0000_0A71,
        alt_base_form_ids: &[],
        base_edid: "Jericho",
        edid_aliases: &[],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_JERICHO,
        perk_edid: "NVFTTWPerkJericho",
        perk_name: "Drill Sergeant",
        description: "While Jericho is an active companion, automatic weapons deal +10% damage and reload +15% faster.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[
            (CALCULATE_WEAPON_DAMAGE, MULTIPLY_VALUE, 1.10),
            (RELOAD_SPEED, MULTIPLY_VALUE, 1.15),
        ],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0001_56E5,
        alt_base_form_ids: &[],
        base_edid: "StarPaladinCross",
        edid_aliases: &["Cross"],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_CROSS,
        perk_edid: "NVFTTWPerkCross",
        perk_name: "Second Skin",
        description: "While Star Paladin Cross is an active companion, you gain +2 DT, +5 DR, and +15% Energy Resistance.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[(MODIFY_DAMAGE_THRESHOLD_DEFENDER, ADD_VALUE, 2.0)],
        av_bonuses: &[(av::DAMAGE_RESISTANCE, 5.0)],
        energy_resist_bonus: 15.0,
    },
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0009_426E,
        alt_base_form_ids: &[],
        base_edid: "RL3Follower",
        edid_aliases: &["RL3", "SergeantRL3"],
        slot_class: CompanionSlotClass::NonHumanoid,
        perk_id: PERK_RL3,
        perk_edid: "NVFTTWPerkRL3",
        perk_name: "Stay Frosty",
        description: "While Sergeant RL-3 is an active companion, Energy Weapons deal +10% damage and V.A.T.S. AP costs are reduced by 20%.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[
            (CALCULATE_WEAPON_DAMAGE, MULTIPLY_VALUE, 1.10),
            (ACTION_POINT_COST, MULTIPLY_VALUE, 0.80),
        ],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::Fallout3,
        base_form_id: 0x0002_7F65,
        alt_base_form_ids: &[],
        base_edid: "Butch",
        edid_aliases: &[],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_BUTCH,
        perk_edid: "NVFTTWPerkButch",
        perk_name: "Tunnel Snakes Rule",
        description: "While Butch is an active companion, you gain +10 Max AP and +15% critical hit damage.",
        native_perk_edid: None,
        native_perk_id: None,
        entry_points: &[(CALCULATE_MY_CRITICAL_HIT_DAMAGE, MULTIPLY_VALUE, 1.15)],
        av_bonuses: &[(av::ACTION_POINTS, 10.0)],
        energy_resist_bonus: 0.0,
    },
    // ---- Fallout: New Vegas (8) ----
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x0009_2BD2,
        alt_base_form_ids: &[],
        base_edid: "CraigBoone",
        edid_aliases: &["Boone"],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_BOONE_MIRROR,
        perk_edid: "NVFTTWMirrorSpotter",
        perk_name: "Spotter",
        description: "While Boone is a companion, hostile targets are highlighted whenever the player is actively aiming.",
        native_perk_edid: Some("Spotting"),
        native_perk_id: Some(0x0015_C60C),
        entry_points: &[(HAS_IMPROVED_SPOTTING, SET_VALUE, 1.0)],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x0010_C769,
        alt_base_form_ids: &[0x0016_94E2, 0x0016_94E0, 0x0015_72E2],
        base_edid: "NVCompanionEdE",
        edid_aliases: &[
            "EDE",
            "ED-E",
            "NVCompanionEdEUpgradeWeapons",
            "NVCompanionEdEUpgradeArmor",
            "NVCompanionEdEDdisabled",
        ],
        slot_class: CompanionSlotClass::NonHumanoid,
        perk_id: PERK_EDE_MIRROR,
        perk_edid: "NVFTTWMirrorEnhancedSensors",
        perk_name: "Enhanced Sensors",
        description: "While ED-E is a companion, the player can detect enemies at an increased range and target cloaked foes in V.A.T.S.",
        native_perk_edid: Some("EnhancedSensors"),
        native_perk_id: Some(0x0015_C60E),
        entry_points: &[(HAS_IMPROVED_DETECTION, SET_VALUE, 1.0)],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x000E_32AA,
        alt_base_form_ids: &[],
        base_edid: "Veronica",
        edid_aliases: &[],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_VERONICA_MIRROR,
        perk_edid: "NVFTTWMirrorScribeAssistant",
        perk_name: "Scribe Assistant",
        description: "While Veronica is a companion, the player can craft Workbench items through Veronica's dialogue.",
        native_perk_edid: Some("ScribeAssistant"),
        native_perk_id: Some(0x0015_C613),
        entry_points: &[],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x0013_3FDD,
        alt_base_form_ids: &[],
        base_edid: "RoseofSharonCassidy",
        edid_aliases: &["Cass"],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_CASS_MIRROR,
        perk_edid: "NVFTTWMirrorWhiskeyRose",
        perk_name: "Whiskey Rose",
        description: "While Cass is a companion, Whiskey grants extra DT and the player ignores alcohol Intelligence loss and addiction penalties.",
        native_perk_edid: Some("WhiskeyRose"),
        native_perk_id: Some(0x0015_C60D),
        entry_points: &[],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x0010_C767,
        alt_base_form_ids: &[],
        base_edid: "VFSArcadeGannon",
        edid_aliases: &["ArcadeGannon", "Arcade"],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_ARCADE_MIRROR,
        perk_edid: "NVFTTWMirrorBetterHealing",
        perk_name: "Better Healing",
        description: "While Arcade is a companion, the player regains more health from all sources.",
        native_perk_edid: Some("BetterHealing"),
        native_perk_id: Some(0x0015_C60B),
        entry_points: &[(MODIFY_RECOVERED_HEALTH, MULTIPLY_VALUE, 1.2)],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x000E_60EF,
        alt_base_form_ids: &[],
        base_edid: "RaulTejada",
        edid_aliases: &["Raul"],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_RAUL_MIRROR,
        perk_edid: "NVFTTWMirrorRegularMaintenance",
        perk_name: "Regular Maintenance",
        description: "While Raul is a companion, weapon and armor condition decays more slowly.",
        native_perk_edid: Some("RegularMaintenance"),
        native_perk_id: Some(0x0015_C610),
        entry_points: &[(MODIFY_ITEM_DAMAGE, MULTIPLY_VALUE, 0.5)],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x0013_D834,
        alt_base_form_ids: &[0x0015_F9BA],
        base_edid: "Lily",
        edid_aliases: &["LilyPreNightkin"],
        slot_class: CompanionSlotClass::Humanoid,
        perk_id: PERK_LILY_MIRROR,
        perk_edid: "NVFTTWMirrorStealthGirl",
        perk_name: "Stealth Girl",
        description: "While Lily is a companion, Stealth Boys last longer and Sneak Attack Critical Hits deal +10% damage.",
        native_perk_edid: Some("StealthGirl"),
        native_perk_id: Some(0x0015_C60F),
        entry_points: &[(CALCULATE_MY_CRITICAL_HIT_DAMAGE, MULTIPLY_VALUE, 1.1)],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
    CompanionPerkSpec {
        origin: GameKind::FalloutNV,
        base_form_id: 0x0011_8E71,
        alt_base_form_ids: &[],
        base_edid: "Rex",
        edid_aliases: &["VNRex"],
        slot_class: CompanionSlotClass::NonHumanoid,
        perk_id: PERK_REX_MIRROR,
        perk_edid: "NVFTTWMirrorSearchAndMark",
        perk_name: "Search and Mark",
        description: "While Rex is a companion, nearby unequipped chems, firearms, and ammo are highlighted while zooming.",
        native_perk_edid: Some("SearchAndMark"),
        native_perk_id: Some(0x0015_C611),
        entry_points: &[(HAS_IMPROVED_ITEM_DETECTION, SET_VALUE, 1.0)],
        av_bonuses: &[],
        energy_resist_bonus: 0.0,
    },
];

/// Build the runtime [`PerkDef`] for a [`CompanionPerkSpec`].
pub fn build_companion_perk_def(spec: &CompanionPerkSpec) -> PerkDef {
    let entries = spec
        .entry_points
        .iter()
        .enumerate()
        .map(|(idx, &(point, function, value))| PerkEntry {
            rank: 0,
            priority: 100,
            ordinal: idx as u32,
            effect: PerkEffect::EntryPoint(EntryPointDef {
                point,
                function,
                value: Some(value),
                param_type: Some(1),
                raw: value.to_le_bytes().to_vec(),
                conditions: Some(Vec::new()),
                ..EntryPointDef::default()
            }),
        })
        .collect();
    PerkDef {
        name: spec.perk_name.into(),
        description: spec.description.into(),
        icon: None,
        is_trait: false,
        min_level: 1,
        ranks: 1,
        playable: false,
        hidden: false,
        conditions: Some(Vec::new()),
        entries,
    }
}

/// Look up a [`CompanionPerkSpec`] by EditorID (case-insensitive, checks aliases).
pub fn companion_spec_by_edid(edid: &str) -> Option<&'static CompanionPerkSpec> {
    let trimmed = edid.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_suffix("REF")
        .or_else(|| trimmed.strip_suffix("Ref"))
        .or_else(|| trimmed.strip_suffix("ref"))
        .unwrap_or(trimmed);
    COMPANION_PERKS.iter().find(|spec| {
        spec.base_edid.eq_ignore_ascii_case(trimmed)
            || spec.base_edid.eq_ignore_ascii_case(stripped)
            || spec
                .edid_aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(trimmed) || a.eq_ignore_ascii_case(stripped))
    })
}

/// Look up a [`CompanionPerkSpec`] by native base FormID in `origin` (or any game if
/// `origin` is `None`).
pub fn companion_spec_by_form_id(
    base_form_id: u32,
    origin: Option<GameKind>,
) -> Option<&'static CompanionPerkSpec> {
    COMPANION_PERKS.iter().find(|spec| {
        origin.is_none_or(|o| spec.origin == o)
            && (spec.base_form_id == base_form_id
                || spec.alt_base_form_ids.contains(&base_form_id))
    })
}

/// Resolve the [`CompanionPerkSpec`] for a live actor reference in `g`.
pub fn companion_spec_for_actor(g: &Game, actor: FormId) -> Option<&'static CompanionPerkSpec> {
    let base_id = crate::functions::base_of(g, actor)?;
    if let Some(e) = g.data.edid_of.get(&base_id) {
        if let Some(spec) = companion_spec_by_edid(e) {
            return Some(spec);
        }
    }
    if let Some(b) = g.world.forms.get(base_id) {
        if let Some(ref e) = b.edid {
            if let Some(spec) = companion_spec_by_edid(e) {
                return Some(spec);
            }
        }
    }
    let kind = g.data.game_kind();
    companion_spec_by_form_id(base_id.0, Some(kind))
}

fn adjust_player_perm_av(g: &mut Game, code: u16, delta: f64) {
    if delta.abs() < 1e-9 {
        return;
    }
    let e = g.extra.entry(FormId::PLAYER_REF).or_default();
    let next = e.av_permanent.get(&code).copied().unwrap_or(0.0) + delta;
    if next.abs() < 1e-9 {
        e.av_permanent.remove(&code);
    } else {
        e.av_permanent.insert(code, next);
    }
}

fn player_holds_native_perk(g: &Game, spec: &CompanionPerkSpec) -> bool {
    if let Some(nid) = spec.native_perk_id {
        if g.player.perks.contains_key(&FormId(nid)) {
            return true;
        }
    }
    if let Some(nedid) = spec.native_perk_edid {
        if let Some(id) = g.data.by_edid(nedid) {
            if g.player.perks.contains_key(&id) {
                return true;
            }
        }
    }
    false
}

/// Idempotently grant active teammates' synthetic companion perks and revoke dismissed or
/// dead teammates' perks.
///
/// Strictly a no-op when `g.dual_rules().is_none()`. When `companion_perks_both_wastes`
/// is disabled on an active dual-wasteland session, revokes any previously granted dual
/// companion perks cleanly.
pub fn sync_dual_companion_perks(g: &mut Game) {
    let Some(rules) = g.dual_rules() else {
        return;
    };
    let enabled = rules.companion_perks_both_wastes;
    let game_kind = g.data.game_kind();

    let mut wanted: BTreeSet<FormId> = BTreeSet::new();
    if enabled {
        for mate in g.teammates() {
            if COOP_PUPPET_RANGE.contains(&mate.0) || g.is_dead(mate) {
                continue;
            }
            if let Some(spec) = companion_spec_for_actor(g, mate) {
                // Avoid double-stacking a mirrored FNV perk when the player already holds
                // the native FalloutNV.esm companion perk.
                if game_kind == GameKind::FalloutNV
                    && spec.origin == GameKind::FalloutNV
                    && player_holds_native_perk(g, spec)
                {
                    continue;
                }
                wanted.insert(spec.perk_id);
            }
        }
    }

    let mut carry_dirty = false;
    for spec in &COMPANION_PERKS {
        let should_have = wanted.contains(&spec.perk_id);
        let currently_has = g.player.perks.contains_key(&spec.perk_id);
        if should_have && !currently_has {
            g.lu3
                .perk_edits
                .insert(spec.perk_id, build_companion_perk_def(spec));
            g.player.perks.insert(spec.perk_id, 1);
            if !g.player.perk_order.contains(&spec.perk_id) {
                g.player.perk_order.push(spec.perk_id);
            }
            for &(code, delta) in spec.av_bonuses {
                adjust_player_perm_av(g, code, delta);
            }
            if spec
                .entry_points
                .iter()
                .any(|(pt, _, _)| *pt == GET_MAX_CARRY_WEIGHT)
            {
                carry_dirty = true;
            }
        } else if !should_have && currently_has {
            g.player.perks.remove(&spec.perk_id);
            g.player.perk_order.retain(|p| *p != spec.perk_id);
            for &(code, delta) in spec.av_bonuses {
                adjust_player_perm_av(g, code, -delta);
            }
            g.lu3.perk_edits.remove(&spec.perk_id);
            if spec
                .entry_points
                .iter()
                .any(|(pt, _, _)| *pt == GET_MAX_CARRY_WEIGHT)
            {
                carry_dirty = true;
            }
        } else if should_have && !g.lu3.perk_edits.contains_key(&spec.perk_id) {
            // Re-hydrate session definition after a reload without double-applying AV bonuses.
            g.lu3
                .perk_edits
                .insert(spec.perk_id, build_companion_perk_def(spec));
        }
    }
    if carry_dirty {
        crate::functions::actor::sync_carry(g, FormId::PLAYER_REF, av::CARRY_WEIGHT);
    }
}

/// Active Energy Resistance percentage bonus from dual companion perks (e.g. `+15.0`
/// while Star Paladin Cross's *Second Skin* is active).
pub fn dual_energy_resistance_bonus(g: &Game) -> f64 {
    if g.dual_rules().is_none() {
        return 0.0;
    }
    COMPANION_PERKS
        .iter()
        .filter(|s| s.energy_resist_bonus > 0.0 && g.player.perks.contains_key(&s.perk_id))
        .map(|s| s.energy_resist_bonus)
        .sum()
}

/// Whether the player holds Veronica's *Scribe Assistant* (native or mirrored).
pub fn has_scribe_assistant(g: &Game) -> bool {
    g.player.perks.contains_key(&PERK_VERONICA_MIRROR)
        || g.data
            .by_edid("ScribeAssistant")
            .is_some_and(|id| g.player.perks.contains_key(&id))
}

/// Whether the player holds Cass's *Whiskey Rose* (native or mirrored).
pub fn has_whiskey_rose(g: &Game) -> bool {
    g.player.perks.contains_key(&PERK_CASS_MIRROR)
        || g.data
            .by_edid("WhiskeyRose")
            .is_some_and(|id| g.player.perks.contains_key(&id))
}

// ---- Follower Slot Classification & Enforcement --------------------------------------------

/// Classify a companion by EditorID according to classic TTW's `1 Humanoid + 1 Non-Humanoid`
/// rule.
pub fn classify_companion_edid(edid: &str) -> CompanionSlotClass {
    match companion_spec_by_edid(edid) {
        Some(spec) => spec.slot_class,
        None => CompanionSlotClass::Humanoid,
    }
}

/// Classify a live companion reference by its base EditorID, base FormID, or actor type.
pub fn classify_companion_actor(g: &Game, actor: FormId) -> CompanionSlotClass {
    if let Some(spec) = companion_spec_for_actor(g, actor) {
        return spec.slot_class;
    }
    if g.is_human_npc(actor) {
        CompanionSlotClass::Humanoid
    } else {
        CompanionSlotClass::NonHumanoid
    }
}

/// Count currently active teammates in each follower slot (excluding co-op puppets).
pub fn companion_slot_usage(g: &Game) -> CompanionSlotUsage {
    let mut usage = CompanionSlotUsage::default();
    for mate in g.teammates() {
        if COOP_PUPPET_RANGE.contains(&mate.0) || g.is_dead(mate) {
            continue;
        }
        match classify_companion_actor(g, mate) {
            CompanionSlotClass::Humanoid => usage.humanoid += 1,
            CompanionSlotClass::NonHumanoid => usage.non_humanoid += 1,
        }
    }
    usage
}

fn parse_candidate_slot_class(g: &Game, candidate_edid_or_form: &str) -> CompanionSlotClass {
    let trimmed = candidate_edid_or_form.trim();
    if let Some(spec) = companion_spec_by_edid(trimmed) {
        return spec.slot_class;
    }
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"));
    if let Some(h) = hex {
        if let Ok(raw) = u32::from_str_radix(h, 16) {
            if let Some(spec) = companion_spec_by_form_id(raw, None) {
                return spec.slot_class;
            }
            return classify_companion_actor(g, FormId(raw));
        }
    }
    if let Some(id) = g.data.by_edid(trimmed) {
        return classify_companion_actor(g, id);
    }
    CompanionSlotClass::Humanoid
}

/// Whether `candidate_edid_or_form` can be recruited under the active dual-wasteland
/// follower-slot rule (`1 Humanoid + 1 Non-Humanoid` when `companion_slot_limit == true`;
/// unlimited when `false` or outside dual mode).
pub fn can_recruit_in_dual_mode(g: &Game, candidate_edid_or_form: &str) -> bool {
    let Some(rules) = g.dual_rules() else {
        return true;
    };
    if !rules.companion_slot_limit {
        return true;
    }
    let usage = companion_slot_usage(g);
    match parse_candidate_slot_class(g, candidate_edid_or_form) {
        CompanionSlotClass::Humanoid => usage.humanoid < 1,
        CompanionSlotClass::NonHumanoid => usage.non_humanoid < 1,
    }
}

/// FormID variant of [`can_recruit_in_dual_mode`].
pub fn can_recruit_companion_form(g: &Game, candidate: FormId) -> bool {
    let Some(rules) = g.dual_rules() else {
        return true;
    };
    if !rules.companion_slot_limit {
        return true;
    }
    let usage = companion_slot_usage(g);
    match classify_companion_actor(g, candidate) {
        CompanionSlotClass::Humanoid => usage.humanoid < 1,
        CompanionSlotClass::NonHumanoid => usage.non_humanoid < 1,
    }
}

// ---- Cross-Wasteland Dismissal Destination Routing -----------------------------------------

/// Destination home where a dismissed companion waits to be re-hired [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DismissDestination {
    OriginalHome,
    Lucky38Suite,
    MegatonHouse,
    TenpennySuite,
}

impl DismissDestination {
    pub const ALL: [DismissDestination; 4] = [
        DismissDestination::OriginalHome,
        DismissDestination::Lucky38Suite,
        DismissDestination::MegatonHouse,
        DismissDestination::TenpennySuite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DismissDestination::OriginalHome => "Original Home",
            DismissDestination::Lucky38Suite => "Lucky 38 Presidential Suite",
            DismissDestination::MegatonHouse => "Megaton House",
            DismissDestination::TenpennySuite => "Tenpenny Tower Suite",
        }
    }

    /// Wasteland hosting this destination (`None` for [`Self::OriginalHome`], which uses
    /// the companion's native `origin`).
    pub fn wasteland(self) -> Option<GameKind> {
        match self {
            DismissDestination::OriginalHome => None,
            DismissDestination::Lucky38Suite => Some(GameKind::FalloutNV),
            DismissDestination::MegatonHouse | DismissDestination::TenpennySuite => {
                Some(GameKind::Fallout3)
            }
        }
    }

    /// Canonical display cell EDID for player home destinations.
    pub fn cell_edid(self) -> Option<&'static str> {
        match self {
            DismissDestination::OriginalHome => None,
            DismissDestination::Lucky38Suite => Some("Lucky38PresidentialSuite"),
            DismissDestination::MegatonHouse => Some("MegatonPlayerHouse"),
            DismissDestination::TenpennySuite => Some("TenpennyTowerSuitePlayer"),
        }
    }

    /// Verified base-game ESM cell EDID (`FalloutNV.esm` / `Fallout3.esm`).
    pub fn esm_cell_edid(self) -> Option<&'static str> {
        match self {
            DismissDestination::OriginalHome => None,
            // Observed: FalloutNV.esm CELL 0x0010F23C `Lucky38SuiteFloor22`.
            DismissDestination::Lucky38Suite => Some("Lucky38SuiteFloor22"),
            // Observed: Fallout3.esm CELL 0x000151E3 `MegatonPlayerHouse`.
            DismissDestination::MegatonHouse => Some("MegatonPlayerHouse"),
            // Observed: Fallout3.esm CELL 0x000170E7 `Tenpenny03Player`.
            DismissDestination::TenpennySuite => Some("Tenpenny03Player"),
        }
    }

    /// Match either the canonical plan cell EDID or the verified ESM cell EDID.
    pub fn matches_cell(self, cell_edid: &str) -> bool {
        match self {
            DismissDestination::OriginalHome => false,
            DismissDestination::Lucky38Suite => {
                cell_edid.eq_ignore_ascii_case("Lucky38PresidentialSuite")
                    || cell_edid.eq_ignore_ascii_case("Lucky38SuiteFloor22")
                    || cell_edid.eq_ignore_ascii_case("Lucky38Penthouse")
            }
            DismissDestination::MegatonHouse => {
                cell_edid.eq_ignore_ascii_case("MegatonPlayerHouse")
            }
            DismissDestination::TenpennySuite => {
                cell_edid.eq_ignore_ascii_case("TenpennyTowerSuitePlayer")
                    || cell_edid.eq_ignore_ascii_case("Tenpenny03Player")
            }
        }
    }
}

/// Whether a dismissal home is unlocked for selection. `OriginalHome` is always available.
pub fn companion_home_unlocked(
    destination: DismissDestination,
    owns_megaton_house: bool,
    owns_tenpenny_suite: bool,
    visited_lucky38: bool,
) -> bool {
    match destination {
        DismissDestination::OriginalHome => true,
        DismissDestination::Lucky38Suite => visited_lucky38,
        DismissDestination::MegatonHouse => owns_megaton_house,
        DismissDestination::TenpennySuite => owns_tenpenny_suite,
    }
}

/// Record persisted in `<saves>/dual/<playthrough_id>/dismissed_companions.json` [design].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DismissedCompanionRecord {
    pub companion: PortableCompanion,
    pub destination: DismissDestination,
    pub dest_wasteland: GameKind,
}

/// Path to `dismissed_companions.json` under `home`.
pub fn dual_dismissed_path(home: &EngineHome, playthrough_id: &str) -> Result<PathBuf, SaveError> {
    fnv_save::validate_playthrough_id(playthrough_id)
        .map_err(|_| SaveError::BadName(playthrough_id.to_string()))?;
    Ok(home
        .dual_playthrough_dir(playthrough_id)
        .join(DISMISSED_COMPANIONS_FILENAME))
}

/// Atomically write `dismissed_companions.json` with `fnv_install::guard_write`.
pub fn write_dismissed_companions(
    path: &Path,
    records: &[DismissedCompanionRecord],
) -> Result<(), SaveError> {
    guard_write(path, None)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| SaveError::Io(parent.to_path_buf(), e))?;
    }
    let bytes = serde_json::to_vec_pretty(records)
        .map_err(|e| SaveError::Json(path.to_path_buf(), e))?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp).map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.write_all(&bytes)
            .map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.sync_all().map_err(|e| SaveError::Io(tmp.clone(), e))?;
    }
    fs::rename(&tmp, path).map_err(|e| SaveError::Io(path.to_path_buf(), e))?;
    Ok(())
}

/// Read `dismissed_companions.json`, falling back to Wave 1's sibling
/// `returning_companions.json` when the Wave 2 file does not yet exist.
pub fn read_dismissed_companions(path: &Path) -> Result<Vec<DismissedCompanionRecord>, SaveError> {
    match fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| SaveError::Json(path.to_path_buf(), e))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let legacy = path.with_file_name("returning_companions.json");
            let returning = read_returning_companions(&legacy)?;
            Ok(returning
                .into_iter()
                .map(|r| DismissedCompanionRecord {
                    dest_wasteland: r.origin,
                    destination: DismissDestination::OriginalHome,
                    companion: PortableCompanion {
                        origin: r.origin,
                        origin_ref_id: r.origin_ref_id,
                        origin_base_id: 0,
                        edid: String::new(),
                        name: r.name,
                        is_creature: false,
                        female: false,
                        race_edid: None,
                        skeleton: None,
                        creature_models: Vec::new(),
                        creature_anims: Vec::new(),
                        creature_kind: None,
                        base_scale: 1.0,
                        look: None,
                        level: 1,
                        base_health: 150.0,
                        health_damage: 0.0,
                        essential: true,
                        waiting: true,
                        special: [5; 7],
                        items: r.items,
                        home_cell_edid: r.home_cell_edid,
                        home_pos: r.home_pos.unwrap_or([0.0; 3]),
                    },
                })
                .collect())
        }
        Err(e) => Err(SaveError::Io(path.to_path_buf(), e)),
    }
}

/// Dismiss a companion (native or cross-wasteland) to `destination`, returning a
/// [`DismissedCompanionRecord`] ready to persist in `dismissed_companions.json`.
///
/// Clears `teammate`, sets `waiting = true` in `dual_wheel_states`, disables a foreign
/// proxy ref if abroad, and refreshes active dual companion perks.
pub fn dismiss_companion_to(
    g: &mut Game,
    companion_ref: FormId,
    origin: GameKind,
    origin_ref_id: u32,
    destination: DismissDestination,
    active_cross_game: &[CrossGameItemBinding],
    model_lookup: impl Fn(FormId) -> PortableModelInfo,
) -> Option<DismissedCompanionRecord> {
    let base_id = crate::functions::base_of(g, companion_ref)?;
    let def = g.data.runtime_actor(base_id);
    let is_creature = def
        .as_ref()
        .map(|d| &d.sig == b"CREA")
        .unwrap_or_else(|| g.data.sig(base_id) == Some(*b"CREA"));
    let edid = g
        .data
        .edid_of
        .get(&base_id)
        .cloned()
        .or_else(|| g.world.forms.get(base_id).and_then(|b| b.edid.clone()))
        .unwrap_or_else(|| format!("Companion{:08X}", base_id.0));
    let name = g
        .data
        .full_names
        .get(&base_id)
        .cloned()
        .or_else(|| g.world.forms.get(base_id).and_then(|b| b.name.clone()))
        .unwrap_or_else(|| edid.clone());

    let mut items = Vec::new();
    let cross_by_id: std::collections::BTreeMap<u32, &fnv_save::PortableItem> = active_cross_game
        .iter()
        .map(|b| (b.form_id, &b.item))
        .collect();
    if let Some(inv) = g.world.peek(companion_ref).and_then(|r| r.inventory.as_ref()) {
        for (item_id, extra, count) in inv.groups() {
            if count <= 0 || extra.live {
                continue;
            }
            if fnv_save::is_cross_game_form(item_id.0) {
                if let Some(orig) = cross_by_id.get(&item_id.0) {
                    let mut carried = (*orig).clone();
                    carried.count = count;
                    carried.condition = extra.condition;
                    carried.mods = extra.mods;
                    carried.equipped = extra.equipped;
                    items.push(carried);
                    continue;
                }
            }
            let Some(base) = g.world.forms.get(item_id) else {
                continue;
            };
            let BaseData::Item(ref sim_item) = base.data else {
                continue;
            };
            if sim_item.non_playable_biped() {
                continue;
            }
            let item_edid = base
                .edid
                .clone()
                .or_else(|| g.data.edid_of.get(&item_id).cloned())
                .unwrap_or_else(|| format!("Form{:08X}", item_id.0));
            let item_name = base
                .name
                .clone()
                .or_else(|| g.data.full_names.get(&item_id).cloned());
            let weapon = (sim_item.kind == fnv_sim::forms::ItemKind::Weapon).then(|| {
                let wt = sim_item.weapon_traits.unwrap_or_default();
                fnv_save::PortableWeaponData {
                    damage: sim_item.weapon_damage.unwrap_or(0.0).round() as i32,
                    skill: wt.skill,
                    automatic: wt.automatic,
                    fire_rate: wt.fire_rate,
                    shots_per_sec: wt.shots_per_sec,
                    attack_mult: if wt.attack_mult > 0.0 { wt.attack_mult } else { 1.0 },
                    max_range: wt.max_range,
                    clip_size: 0,
                    anim_type: None,
                    ammo_edid: wt.ammo.and_then(|id| g.data.edid_of.get(&id).cloned()),
                    projectile_edid: sim_item
                        .projectile
                        .and_then(|id| g.data.edid_of.get(&id).cloned()),
                    model: None,
                    first_person_model: None,
                    hand_grip: None,
                }
            });
            let armor = (sim_item.kind == fnv_sim::forms::ItemKind::Armor).then(|| {
                fnv_save::PortableArmorData {
                    dr: sim_item.armor_dr.unwrap_or(0.0),
                    dt: sim_item.armor_dt.unwrap_or(0.0),
                    slots: sim_item.slots.unwrap_or(0),
                    armor_class: match sim_item.armor_class {
                        fnv_sim::forms::ArmorClass::Medium => 1,
                        fnv_sim::forms::ArmorClass::Heavy => 2,
                        fnv_sim::forms::ArmorClass::Light => 0,
                    },
                    power_armor: sim_item.power_armor,
                    modulates_voice: sim_item.modulates_voice,
                    worn_male: None,
                    worn_female: None,
                }
            });
            items.push(fnv_save::PortableItem {
                origin: g.data.game_kind(),
                origin_form_id: item_id.0,
                edid: item_edid,
                name: item_name,
                kind: crate::dual_wasteland::portable_kind_from_item(sim_item.kind),
                count,
                condition: extra.condition,
                mods: extra.mods,
                equipped: extra.equipped,
                value: sim_item.value,
                weight: sim_item.weight,
                health: sim_item.health,
                icon: sim_item.icon.clone(),
                weapon,
                armor,
            });
        }
    }

    let models = model_lookup(base_id);
    let mut special = [5u8; 7];
    if !is_creature {
        for (i, code) in av::SPECIALS.enumerate() {
            special[i] =
                crate::functions::actor::actor_value_base(g, companion_ref, code)
                    .round()
                    .clamp(1.0, 10.0) as u8;
        }
    }
    let home_pos = g.world.peek(companion_ref).map(|r| r.pos).unwrap_or([0.0; 3]);
    let home_cell_edid = g
        .world
        .peek(companion_ref)
        .and_then(|r| r.cell)
        .and_then(|cid| g.data.edid_of.get(&cid).cloned());
    let health_damage = g
        .extra
        .get(&companion_ref)
        .and_then(|e| e.av_damage.get(&av::HEALTH).copied())
        .unwrap_or(0.0);

    let dest_wasteland = destination.wasteland().unwrap_or(origin);

    let e = g.extra.entry(companion_ref).or_default();
    e.teammate = false;
    g.companions
        .dual_wheel_states
        .entry(companion_ref)
        .or_default()
        .waiting = true;
    g.set_ref_var_named(companion_ref, crate::companion_wheel::var::WAITING, 1.0);
    if fnv_save::is_cross_game_companion_ref(companion_ref.0) {
        let _ = g.world.set_enabled(companion_ref, false);
    }
    sync_dual_companion_perks(g);

    Some(DismissedCompanionRecord {
        companion: PortableCompanion {
            origin,
            origin_ref_id,
            origin_base_id: base_id.0,
            edid,
            name,
            is_creature,
            female: def.as_ref().is_some_and(|d| d.female),
            race_edid: def
                .as_ref()
                .and_then(|d| d.race)
                .and_then(|r| g.data.edid_of.get(&r).cloned()),
            skeleton: models.actor_skeleton,
            creature_models: models.creature_models,
            creature_anims: models.creature_anims,
            creature_kind: models.creature_kind,
            base_scale: models.actor_base_scale.unwrap_or(1.0),
            look: models.npc_look.and_then(|l| serde_json::to_value(l).ok()),
            level: def.as_ref().map_or(1, |d| d.level_raw.max(1) as i32),
            base_health: def.as_ref().map_or(150.0, |d| d.base_health.max(50) as f32),
            health_damage,
            essential: def.as_ref().is_some_and(|d| d.essential),
            waiting: true,
            special,
            items,
            home_cell_edid,
            home_pos,
        },
        destination,
        dest_wasteland,
    })
}

fn resolve_home_cell(g: &Game, dest: DismissDestination, cell_edid: &str) -> Option<FormId> {
    g.data
        .by_edid(cell_edid)
        .or_else(|| dest.esm_cell_edid().and_then(|e| g.data.by_edid(e)))
        .or_else(|| dest.cell_edid().and_then(|e| g.data.by_edid(e)))
}

fn record_matches_cell(rec: &DismissedCompanionRecord, cell_edid: &str, dest_kind: GameKind) -> bool {
    if rec.dest_wasteland != dest_kind {
        return false;
    }
    match rec.destination {
        DismissDestination::OriginalHome => rec
            .companion
            .home_cell_edid
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(cell_edid)),
        dest => dest.matches_cell(cell_edid),
    }
}

fn restore_items_on_actor(
    g: &mut Game,
    holder: FormId,
    items: &[fnv_save::PortableItem],
    dest_kind: GameKind,
    existing_cross_game: &mut Vec<CrossGameItemBinding>,
) {
    let mut old_items = Vec::new();
    if let Some(inv) = g.world.peek(holder).and_then(|r| r.inventory.as_ref()) {
        for (id, _, n) in inv.groups() {
            if n > 0 {
                old_items.push((id, n));
            }
        }
    }
    for (id, n) in old_items {
        let _ = g.world.remove_item(holder, id, n);
    }
    let mut to_equip = Vec::new();
    for item in items {
        if item.count <= 0 {
            continue;
        }
        let expected_kind = crate::dual_wasteland::item_kind_from_portable(item.kind);
        let matches_kind = |fid: FormId| {
            g.world
                .forms
                .get(fid)
                .is_some_and(|b| matches!(&b.data, BaseData::Item(it) if it.kind == expected_kind))
        };
        let target_id = if item.origin == dest_kind && matches_kind(FormId(item.origin_form_id)) {
            FormId(item.origin_form_id)
        } else if !item.edid.is_empty() {
            if let Some(id) = g.data.by_edid(&item.edid).filter(|&id| matches_kind(id)) {
                id
            } else {
                let Some(alloc) = allocate_item_id(g, item, existing_cross_game) else {
                    continue;
                };
                let binding = CrossGameItemBinding {
                    form_id: alloc,
                    item: item.clone(),
                };
                crate::dual_wasteland::register_cross_game_sim_and_meta(g, &binding);
                if !existing_cross_game.iter().any(|b| b.form_id == alloc) {
                    existing_cross_game.push(binding);
                }
                FormId(alloc)
            }
        } else {
            let Some(alloc) = allocate_item_id(g, item, existing_cross_game) else {
                continue;
            };
            let binding = CrossGameItemBinding {
                form_id: alloc,
                item: item.clone(),
            };
            crate::dual_wasteland::register_cross_game_sim_and_meta(g, &binding);
            if !existing_cross_game.iter().any(|b| b.form_id == alloc) {
                existing_cross_game.push(binding);
            }
            FormId(alloc)
        };
        let _ = g.world.add_item_extra(
            holder,
            target_id,
            item.count,
            Extra {
                condition: item.condition,
                mods: item.mods,
                ..Extra::default()
            },
        );
        if item.equipped {
            to_equip.push(target_id);
        }
    }
    for eq in to_equip {
        let _ = g.world.equip(holder, eq);
    }
}

fn allocate_item_id(
    g: &Game,
    item: &fnv_save::PortableItem,
    existing: &[CrossGameItemBinding],
) -> Option<u32> {
    if let Some(found) = existing.iter().find(|b| {
        b.item.origin == item.origin
            && b.item.origin_form_id == item.origin_form_id
            && b.item.edid.eq_ignore_ascii_case(&item.edid)
    }) {
        return Some(found.form_id);
    }
    let used: BTreeSet<u32> = existing.iter().map(|b| b.form_id).collect();
    (fnv_save::CROSS_GAME_FORM_BASE..fnv_save::CROSS_GAME_FORM_END)
        .find(|id| !used.contains(id) && g.world.forms.get(FormId(*id)).is_none())
}

fn allocate_companion_pair(
    g: &Game,
    comp: &PortableCompanion,
    existing: &[CrossGameCompanionBinding],
) -> Option<(u32, u32)> {
    if let Some(found) = existing.iter().find(|b| {
        b.companion.origin == comp.origin && b.companion.origin_ref_id == comp.origin_ref_id
    }) {
        return Some((found.base_form_id, found.ref_form_id));
    }
    let used_bases: BTreeSet<u32> = existing.iter().map(|b| b.base_form_id).collect();
    let used_refs: BTreeSet<u32> = existing.iter().map(|b| b.ref_form_id).collect();
    let base = (CROSS_GAME_COMPANION_BASE..CROSS_GAME_COMPANION_END)
        .find(|id| !used_bases.contains(id) && g.world.forms.get(FormId(*id)).is_none())?;
    let rf = (CROSS_GAME_COMPANION_REF_BASE..CROSS_GAME_COMPANION_REF_END)
        .find(|id| !used_refs.contains(id) && g.world.peek(FormId(*id)).is_none())?;
    Some((base, rf))
}

/// Place any dismissed companions assigned to `cell_edid` (e.g.
/// `Lucky38PresidentialSuite`/`Lucky38SuiteFloor22`, `MegatonPlayerHouse`,
/// `TenpennyTowerSuitePlayer`/`Tenpenny03Player`, or a companion's original home cell)
/// inside that cell with `teammate = false`, `waiting = true`, and inventory intact,
/// ready to re-hire!
///
/// Returns the spawned/relocated reference FormIDs.
pub fn spawn_dismissed_in_cell(
    g: &mut Game,
    cell_edid: &str,
    records: &[DismissedCompanionRecord],
) -> Vec<FormId> {
    let dest_kind = g.data.game_kind();
    let mut spawned = Vec::new();
    let mut cross_items: Vec<CrossGameItemBinding> = Vec::new();
    let mut cross_comps: Vec<CrossGameCompanionBinding> = Vec::new();

    for (idx, rec) in records.iter().enumerate() {
        if !record_matches_cell(rec, cell_edid, dest_kind) {
            continue;
        }
        let target_cell = resolve_home_cell(g, rec.destination, cell_edid);
        let offset = (idx as f32) * 96.0;
        let home_pos = if rec.destination == DismissDestination::OriginalHome {
            rec.companion.home_pos
        } else {
            [offset, 0.0, 0.0]
        };

        let actor_ref = if rec.companion.origin == dest_kind
            && g.world.peek(FormId(rec.companion.origin_ref_id)).is_some()
        {
            let native_ref = FormId(rec.companion.origin_ref_id);
            let _ = g.world.set_enabled(native_ref, true);
            if let Ok(s) = g.world.get(native_ref) {
                s.cell = target_cell.or(s.cell);
                s.pos = home_pos;
            }
            g.note_relocated(native_ref, target_cell, home_pos);
            native_ref
        } else {
            let Some((base_id, ref_id)) = allocate_companion_pair(g, &rec.companion, &cross_comps)
            else {
                continue;
            };
            let binding = CrossGameCompanionBinding {
                base_form_id: base_id,
                ref_form_id: ref_id,
                companion: rec.companion.clone(),
            };
            register_cross_game_companion_sim_and_meta(g, &binding);
            let fid_ref = FormId(ref_id);
            let fid_base = FormId(base_id);
            if g.world.peek(fid_ref).is_none() {
                let _ = g
                    .world
                    .place_as(fid_ref, fid_base, target_cell, home_pos, [0.0; 3]);
            } else {
                let _ = g.world.set_enabled(fid_ref, true);
                if let Ok(s) = g.world.get(fid_ref) {
                    s.cell = target_cell.or(s.cell);
                    s.pos = home_pos;
                }
                g.note_relocated(fid_ref, target_cell, home_pos);
            }
            cross_comps.push(binding);
            fid_ref
        };

        {
            let e = g.extra.entry(actor_ref).or_default();
            e.teammate = false;
            e.dead = false;
            if rec.companion.health_damage > 0.0 {
                e.av_damage.insert(av::HEALTH, rec.companion.health_damage);
            } else {
                e.av_damage.remove(&av::HEALTH);
            }
        }
        g.companions
            .dual_wheel_states
            .entry(actor_ref)
            .or_default()
            .waiting = true;
        g.set_ref_var_named(actor_ref, crate::companion_wheel::var::WAITING, 1.0);
        restore_items_on_actor(g, actor_ref, &rec.companion.items, dest_kind, &mut cross_items);
        spawned.push(actor_ref);
    }

    spawned
}

/// Re-hire a dismissed companion waiting in a player home or original home cell,
/// respecting the active dual-wasteland follower slot rule when enabled.
pub fn rehire_dismissed_companion(g: &mut Game, actor_ref: FormId) -> bool {
    if !can_recruit_companion_form(g, actor_ref) {
        return false;
    }
    let e = g.extra.entry(actor_ref).or_default();
    e.teammate = true;
    e.dead = false;
    g.companions
        .dual_wheel_states
        .entry(actor_ref)
        .or_default()
        .waiting = false;
    g.set_ref_var_named(actor_ref, crate::companion_wheel::var::WAITING, 0.0);
    sync_dual_companion_perks(g);
    true
}

/// Ensure a synthetic item fallback exists for tests or callers querying item count.
pub fn item_is_portable(g: &Game, item_id: FormId) -> bool {
    g.world
        .forms
        .get(item_id)
        .is_some_and(|b| matches!(&b.data, BaseData::Item(Item { .. })))
}
