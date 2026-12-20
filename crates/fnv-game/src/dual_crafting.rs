//! Native TTW W2-C unified cross-wasteland crafting, ammo-type bridging, FO3
//! schematics, and physical DC reloading-bench / campfire station placement [design].
//!
//! - When `g.dual_rules()` is `None` (single-game FNV, single-game FO3, classic MPI TTW),
//!   every entry point short-circuits immediately: `0` injected recipes, `0` injected
//!   categories, `0` projected items, and `0` placed benches.
//! - All synthetic base/recipe/category/effect/ammo-list/item FormIDs sit strictly
//!   inside `CRAFTING_FORM_START..CRAFTING_FORM_END` (`0xFE7D_B000..0xFE7D_C000`).
//! - Dynamic placed station world references (`World::place_as`, which requires
//!   `FormId::is_dynamic()`) sit strictly inside `PLACED_BENCH_REF_START..PLACED_BENCH_REF_END`
//!   (`0xFF7E_B800..0xFF7E_B900`), disjoint from `CROSS_GAME_COMPANION_REF`
//!   (`0xFF7D_0000..0xFF7E_0000`) and table refs (`0xFF7F_A000+`).

use crate::crafting::{RecipeCategoryDef, RecipeDef};
use crate::game::Game;
use fnv_esm::raw::{GROUP_HEADER_SIZE, GRUP, RECORD_HEADER_SIZE};
use fnv_esm::{Plugin, Subrecord};
use fnv_save::CRAFTING_FORM_START;
use fnv_sim::forms::{BaseData, BaseForm, Item, ItemKind};
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

// ---------------------------------------------------------------------------
// Sub-windows inside CRAFTING_FORM_START..CRAFTING_FORM_END (0xFE7D_B000..0xFE7D_C000)
// ---------------------------------------------------------------------------

/// Bridged FNV `RCCT` recipe categories (32 slots).
pub const CRAFTING_CAT_BASE: u32 = CRAFTING_FORM_START; // 0xFE7D_B000
pub const CRAFTING_CAT_END: u32 = 0xFE7D_B020;

/// Bridged FNV `RCPE` recipes (352 slots).
pub const CRAFTING_RECIPE_BASE: u32 = 0xFE7D_B020;
pub const CRAFTING_RECIPE_END: u32 = 0xFE7D_B180;

/// Bridged FNV `AMEF` ammo effects (384 slots).
pub const CRAFTING_AMEF_BASE: u32 = 0xFE7D_B180;
pub const CRAFTING_AMEF_END: u32 = 0xFE7D_B300;

/// Projected FNV-only crafting items (`MISC`/`ALCH`/`AMMO`/`WEAP`/`ARMO`/`IMOD`/`BOOK`/`KEYM`/`NOTE`, 1,024 slots).
pub const CRAFTING_ITEM_BASE: u32 = 0xFE7D_B300;
pub const CRAFTING_ITEM_END: u32 = 0xFE7D_B700;

/// Bridged FNV `AmmoList*` FormLists (256 slots).
pub const CRAFTING_AMMO_LIST_BASE: u32 = 0xFE7D_B700;
pub const CRAFTING_AMMO_LIST_END: u32 = 0xFE7D_B800;

/// Synthetic `ACTI` base forms for DC stations (16 slots).
pub const RELOADING_BENCH_BASE: FormId = FormId(0xFE7D_B801);
pub const CAMPFIRE_BASE: FormId = FormId(0xFE7D_B802);
pub const WORKBENCH_BASE: FormId = FormId(0xFE7D_B803);

/// The 7 FO3 Schematic `RCPE` recipes (32 slots).
pub const CRAFTING_SCHEMATIC_RECIPE_BASE: u32 = 0xFE7D_B900;
pub const CRAFTING_SCHEMATIC_RECIPE_END: u32 = 0xFE7D_B920;

/// Projected FO3 schematic output/ingredient items when mounted in Mojave (64 slots).
pub const CRAFTING_SCHEMATIC_ITEM_BASE: u32 = 0xFE7D_B920;
pub const CRAFTING_SCHEMATIC_ITEM_END: u32 = 0xFE7D_B960;

// Well-known bridged top-level `RCCT` slots inside `CRAFTING_CAT_BASE..CRAFTING_CAT_END`.
pub const DC_WORKBENCH_RECIPES: FormId = FormId(CRAFTING_CAT_BASE);
pub const DC_CAMPFIRE_RECIPES: FormId = FormId(CRAFTING_CAT_BASE + 1);
pub const DC_RELOADING_BENCH_RECIPES: FormId = FormId(CRAFTING_CAT_BASE + 2);

// Native Mojave `RCCT` FormIDs [observed: FalloutNV.esm].
pub const MOJAVE_WORKBENCH_RECIPES: FormId = FormId(0x0013_B2C1);
pub const MOJAVE_CAMPFIRE_RECIPES: FormId = FormId(0x0013_B2C0);
pub const MOJAVE_RELOADING_BENCH_RECIPES: FormId = FormId(0x0015_3621);

/// Verified native Bethesda mesh paths (zero TTW assets).
pub const RELOADING_BENCH_NIF: &str = r"meshes\clutter\reloadingbench\reloadingbench.nif";
pub const CAMPFIRE_NIF: &str = r"meshes\clutter\camps\campfire01.nif";

/// Dynamic world-reference window for placed DC Reloading Benches & Campfires.
/// (`World::place_as` requires `FormId::is_dynamic()`, i.e. `0xFF...`.)
pub const PLACED_BENCH_REF_START: u32 = 0xFF7E_B800;
pub const PLACED_BENCH_REF_END: u32 = 0xFF7E_B900;

/// Which kind of crafting station a reference or menu request belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CraftingStationKind {
    Workbench,
    ReloadingBench,
    Campfire,
}

/// Physical DC hub station placement entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DcCraftingStation {
    pub id: &'static str,
    pub kind: CraftingStationKind,
    pub cell_edid: &'static str,
    pub anchor_ref: Option<FormId>,
    pub base: FormId,
    pub ref_id: FormId,
    pub offset: [f32; 3],
    pub fallback_pos: [f32; 3],
    pub heading_rad: f32,
}

/// Deterministic DC Reloading Bench & Campfire hub placements across the 4 major hubs
/// (Megaton, Rivet City, Underworld, Tenpenny Tower), anchored to verified ESM landmark
/// references so benches and campfires always sit cleanly on ground/floors [design].
pub const DC_STATIONS: &[DcCraftingStation] = &[
    DcCraftingStation {
        id: "megaton_reloading_bench",
        kind: CraftingStationKind::ReloadingBench,
        cell_edid: "MegatonTown",
        anchor_ref: Some(FormId(0x0001_FB3A)), // MegatonGateProtectronREF (open plaza)
        base: RELOADING_BENCH_BASE,
        ref_id: FormId(0xFF7E_B810),
        offset: [-230.0, 210.0, 0.0],
        fallback_pos: [-3285.1, -20651.6, 12919.1],
        heading_rad: 0.0,
    },
    DcCraftingStation {
        id: "megaton_campfire",
        kind: CraftingStationKind::Campfire,
        cell_edid: "MegatonTown",
        anchor_ref: Some(FormId(0x0001_FB3A)), // MegatonGateProtectronREF (open plaza)
        base: CAMPFIRE_BASE,
        ref_id: FormId(0xFF7E_B811),
        offset: [-190.0, 120.0, 0.0],
        fallback_pos: [-3245.1, -20741.6, 12919.1],
        heading_rad: 0.0,
    },
    DcCraftingStation {
        id: "rivet_city_reloading_bench",
        kind: CraftingStationKind::ReloadingBench,
        cell_edid: "RCHangar",
        anchor_ref: Some(FormId(0x000C_0CB5)), // RCGuardPostHangar
        base: RELOADING_BENCH_BASE,
        ref_id: FormId(0xFF7E_B812),
        offset: [80.0, 0.0, 0.0],
        fallback_pos: [2118.9, 1852.4, 321.0],
        heading_rad: std::f32::consts::FRAC_PI_2,
    },
    DcCraftingStation {
        id: "rivet_city_campfire",
        kind: CraftingStationKind::Campfire,
        cell_edid: "RCHangar",
        anchor_ref: Some(FormId(0x000C_0CB5)), // RCGuardPostHangar
        base: CAMPFIRE_BASE,
        ref_id: FormId(0xFF7E_B813),
        offset: [-80.0, 0.0, 0.0],
        fallback_pos: [1958.9, 1852.4, 321.0],
        heading_rad: 0.0,
    },
    DcCraftingStation {
        id: "underworld_reloading_bench",
        kind: CraftingStationKind::ReloadingBench,
        cell_edid: "UnderworldConcourse",
        anchor_ref: Some(FormId(0x0007_423E)), // MS08VictoriaSpawnWinthrop
        base: RELOADING_BENCH_BASE,
        ref_id: FormId(0xFF7E_B814),
        offset: [85.0, 15.0, 0.0],
        fallback_pos: [1904.2, 729.8, 2816.0],
        heading_rad: 0.0,
    },
    DcCraftingStation {
        id: "underworld_campfire",
        kind: CraftingStationKind::Campfire,
        cell_edid: "UnderworldConcourse",
        anchor_ref: Some(FormId(0x0007_423E)), // MS08VictoriaSpawnWinthrop
        base: CAMPFIRE_BASE,
        ref_id: FormId(0xFF7E_B815),
        offset: [-85.0, 15.0, 0.0],
        fallback_pos: [1734.2, 729.8, 2816.0],
        heading_rad: 0.0,
    },
    DcCraftingStation {
        id: "tenpenny_reloading_bench",
        kind: CraftingStationKind::ReloadingBench,
        cell_edid: "Tenpenny01",
        anchor_ref: Some(FormId(0x0001_9138)), // TenpennyGuardDay5Ref
        base: RELOADING_BENCH_BASE,
        ref_id: FormId(0xFF7E_B816),
        offset: [90.0, -30.0, 0.0],
        fallback_pos: [2452.9, 1342.9, 2784.0],
        heading_rad: std::f32::consts::PI,
    },
    DcCraftingStation {
        id: "tenpenny_campfire",
        kind: CraftingStationKind::Campfire,
        cell_edid: "Tenpenny01",
        anchor_ref: Some(FormId(0x0001_9138)), // TenpennyGuardDay5Ref
        base: CAMPFIRE_BASE,
        ref_id: FormId(0xFF7E_B817),
        offset: [-90.0, -30.0, 0.0],
        fallback_pos: [2272.9, 1342.9, 2784.0],
        heading_rad: 0.0,
    },
];

/// Verified Fallout 3 Schematic definition (exact note EDIDs, ingredient EDIDs, and
/// output weapon EDIDs observed in `Fallout3.esm`).
pub struct Fo3SchematicDef {
    pub key: &'static str,
    pub recipe_offset: u32,
    pub display_name: &'static str,
    /// Note EDIDs ordered tier 1..=4 (v1, v2/+10%, v3/+20%, v4/+30% note slot).
    pub note_edids: &'static [&'static str],
    pub output_edid: &'static str,
    pub output_name: &'static str,
    /// `(primary_edid, fallback_edid, count)`.
    pub ingredients: &'static [(&'static str, Option<&'static str>, i32)],
    /// Whether this schematic crafts a thrown/placed explosive batch (Bottlecap Mine, Nuka-Grenade).
    pub batch_explosive: bool,
}

/// All 7 Fallout 3 Schematics [observed: Fallout3.esm `NOTE` & `SchematicsWorkbenchScript`].
pub const FO3_SCHEMATICS: &[Fo3SchematicDef] = &[
    Fo3SchematicDef {
        key: "BottlecapMine",
        recipe_offset: 0,
        display_name: "Bottlecap Mine",
        note_edids: &[
            "SchematicsBottlecapMineNote",
            "SchematicsBottlecapMineNote10",
            "SchematicsBottlecapMineNote20",
        ],
        output_edid: "WeapMineBottlecap",
        output_name: "Bottlecap Mine",
        ingredients: &[
            ("Lunchbox", None, 1),
            ("CherryBomb", None, 1),
            ("SensorModule", None, 1),
            ("Caps001", None, 10),
        ],
        batch_explosive: true,
    },
    Fo3SchematicDef {
        key: "DartGun",
        recipe_offset: 1,
        display_name: "Dart Gun",
        note_edids: &[
            "SchematicsDartGunNote",
            "SchematicsDartGunNote10",
            "SchematicsDartGunNote20",
        ],
        output_edid: "WeapDartGun",
        output_name: "Dart Gun",
        ingredients: &[
            ("PaintGun", None, 1),
            ("RadscorpionPoisonGland", Some("RadscorpionGland"), 1),
            ("ToyCar", None, 1),
            ("SurgicalTubing", None, 1),
        ],
        batch_explosive: false,
    },
    Fo3SchematicDef {
        key: "DeathclawGauntlet",
        recipe_offset: 2,
        display_name: "Deathclaw Gauntlet",
        note_edids: &[
            "SchematicsDeathclawGauntletNote",
            "SchematicsDeathclawGauntletNote10",
            "SchematicsDeathclawGauntletNote20",
        ],
        output_edid: "WeapDeathclawGauntlet",
        output_name: "Deathclaw Gauntlet",
        ingredients: &[
            ("DeathclawHand", None, 1),
            ("LeatherBelt", None, 1),
            ("MedicalBrace", None, 1),
            ("WonderGlue", None, 1),
        ],
        batch_explosive: false,
    },
    Fo3SchematicDef {
        key: "NukaGrenade",
        recipe_offset: 3,
        display_name: "Nuka-Grenade",
        note_edids: &[
            "SchematicsNukaCocktailNote",
            "SchematicsNukaCocktailNote10",
            "SchematicsNukaCocktailNote20",
        ],
        output_edid: "WeapNukaCocktail",
        output_name: "Nuka-Grenade",
        ingredients: &[
            ("MS05NukaColaQtm", Some("NukaColaQuantum"), 1),
            ("TinCan01", Some("TinCan"), 1),
            ("Turpentine", None, 1),
            ("AbraxoCleaner", None, 1),
        ],
        batch_explosive: true,
    },
    Fo3SchematicDef {
        key: "RailwayRifle",
        recipe_offset: 4,
        display_name: "Railway Rifle",
        note_edids: &[
            "SchematicsRailwayRifleNote",
            "SchematicsRailwayRifleNote10",
            "SchematicsRailwayRifleNote20",
        ],
        output_edid: "WeapRailwayRifle",
        output_name: "Railway Rifle",
        ingredients: &[
            ("Crutch", None, 1),
            ("SteamGaugeAssembly", None, 1),
            ("FissionBattery", None, 1),
            ("PressureCooker", None, 1),
        ],
        batch_explosive: false,
    },
    Fo3SchematicDef {
        key: "RockItLauncher",
        recipe_offset: 5,
        display_name: "Rock-It Launcher",
        note_edids: &[
            "SchematicsRockitLauncherNote",
            "SchematicsRockitLauncherNote10",
            "SchematicsRockitLauncherNote20",
            "SchematicsRockitLauncherNote30",
        ],
        output_edid: "WeapRockItLauncher",
        output_name: "Rock-It Launcher",
        ingredients: &[
            ("VacuumCleaner", None, 1),
            ("LeafBlower", None, 1),
            ("FirehoseNozzle", None, 1),
            ("Conductor", None, 1),
        ],
        batch_explosive: false,
    },
    Fo3SchematicDef {
        key: "Shishkebab",
        recipe_offset: 6,
        display_name: "Shishkebab",
        note_edids: &[
            "SchematicsShishkebabNote",
            "SchematicsShishkebabNote10",
            "SchematicsShishkebabNote20",
        ],
        output_edid: "WeapShishkebab",
        output_name: "Shishkebab",
        ingredients: &[
            ("MotorcycleGasTank", None, 1),
            ("PilotLight", None, 1),
            ("LawnmowerBlade", None, 1),
            ("MotorcycleHandbrake", None, 1),
        ],
        batch_explosive: false,
    },
];

/// Cross-game EditorID alias table for matching FNV records to native FO3 records when
/// their EditorIDs differ slightly [observed: Fallout3.esm vs FalloutNV.esm].
pub fn fo3_edid_alias(fnv_edid: &str) -> Option<&'static str> {
    match fnv_edid.to_ascii_lowercase().as_str() {
        "ammo308" => Some("Ammo308Caliber"),
        "ammo32" => Some("Ammo32Caliber"),
        "purifiedwater" => Some("WaterPurified"),
        "dirtywater" => Some("WaterDirty"),
        "radscorpionpoisongland" => Some("RadscorpionGland"),
        "nukacolaquantum" => Some("MS05NukaColaQtm"),
        "tincan" => Some("TinCan01"),
        "wrench" => Some("Wrench01"),
        "scrapmetal" => Some("SpareParts"),
        _ => None,
    }
}

/// Bridged FNV `AMEF` ammo effect metadata for `engine/nvf-play` to push into `CombatForms`.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgedAmmoEffect {
    pub form: FormId,
    pub edid: Option<String>,
    pub name: Option<String>,
    /// `0` Damage Mod, `1` DR Mod, `2` DT Mod, `3` Spread Mod, `4` Weapon Condition Mod, `5` Fatigue Mod.
    pub effect_type: u8,
    /// `0` Add, `1` Multiply, `2` Subtract.
    pub operation: u8,
    pub value: f32,
}

/// Bridged FNV `AMMO` metadata for `engine/nvf-play` to push into `CombatForms::upsert_runtime_ammo`.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgedAmmoDef {
    pub form: FormId,
    pub edid: Option<String>,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub abbrev: Option<String>,
    pub value: i32,
    pub clip_rounds: u32,
    pub weight: f32,
    pub effects: Vec<FormId>,
    pub model: Option<String>,
    pub icon: Option<String>,
}

/// Visual model/icon metadata for projected items (`MISC`/`ALCH`/`AMMO`/`WEAP`).
#[derive(Debug, Clone, PartialEq)]
pub struct BridgedItemModel {
    pub form: FormId,
    pub sig: [u8; 4],
    pub edid: String,
    pub name: Option<String>,
    pub model: Option<String>,
    pub icon: Option<String>,
}

/// Snapshot stored in `GameData`'s runtime overlay when `mount_dual_crafting` runs.
#[derive(Debug, Clone, PartialEq)]
pub struct DualCraftingData {
    pub mounted: bool,
    pub workbench_category: FormId,
    pub campfire_category: FormId,
    pub reloading_bench_category: FormId,
    pub categories: BTreeMap<String, FormId>,
    pub category_names: BTreeMap<FormId, String>,
    pub bridged_recipes_count: usize,
    pub bridged_categories_count: usize,
    pub projected_items_count: usize,
    pub ammo_effects: Vec<BridgedAmmoEffect>,
    pub ammo_defs: Vec<BridgedAmmoDef>,
    pub item_models: Vec<BridgedItemModel>,
    /// Bridged `FLST` FormID -> ordered member `AMMO` FormIDs.
    pub ammo_lists: BTreeMap<FormId, Vec<FormId>>,
    /// Base ammo EDID (lowercase, e.g. `"ammo556mm"`, `"ammo10mm"`, `"ammo308caliber"`) -> bridged `FLST` FormID.
    pub fo3_weapon_ammo_lists: BTreeMap<String, FormId>,
    /// FO3 Schematic key -> registered `RCPE` FormID.
    pub schematic_recipes: BTreeMap<String, FormId>,
    /// Learned FO3 schematic tiers (`1..=4`) synced from `CharacterPassport::fo3_schematics` or notes.
    pub learned_schematics: BTreeMap<String, u8>,
    /// Synthetic station base FormID -> verified NIF path.
    pub station_models: Vec<(FormId, &'static str)>,
}

impl Default for DualCraftingData {
    fn default() -> Self {
        Self {
            mounted: false,
            workbench_category: DC_WORKBENCH_RECIPES,
            campfire_category: DC_CAMPFIRE_RECIPES,
            reloading_bench_category: DC_RELOADING_BENCH_RECIPES,
            categories: BTreeMap::new(),
            category_names: BTreeMap::new(),
            bridged_recipes_count: 0,
            bridged_categories_count: 0,
            projected_items_count: 0,
            ammo_effects: Vec::new(),
            ammo_defs: Vec::new(),
            item_models: Vec::new(),
            ammo_lists: BTreeMap::new(),
            fo3_weapon_ammo_lists: BTreeMap::new(),
            schematic_recipes: BTreeMap::new(),
            learned_schematics: BTreeMap::new(),
            station_models: Vec::new(),
        }
    }
}

/// Report returned by [`mount_dual_crafting`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MountCraftingReport {
    pub mounted: bool,
    pub bridged_categories: usize,
    pub bridged_recipes: usize,
    pub projected_items: usize,
    pub bridged_ammo_effects: usize,
    pub bridged_ammo_defs: usize,
    pub bridged_ammo_lists: usize,
    pub schematic_recipes: usize,
}

/// Canonical output condition for crafting a FO3 Schematic at `repair_skill` and
/// `schematic_tier` (`v1 = 1.0×`, `v2 = 1.10×`, `v3+ = 1.20×`, matching
/// `SchematicsWorkbenchScript`'s tier bonus multiplier, clamped to `0.01..=1.0`).
pub fn schematic_output_condition(repair_skill: f32, schematic_tier: u8) -> f32 {
    if schematic_tier == 0 {
        return 0.0;
    }
    let mult = match schematic_tier {
        1 => 1.0,
        2 => 1.10,
        _ => 1.20,
    };
    ((repair_skill.clamp(0.0, 100.0) / 100.0) * mult).clamp(0.01, 1.0)
}

/// Batch output quantity for a FO3 schematic (`1` for weapons, `tier.clamp(1, 3)` for
/// Bottlecap Mine & Nuka-Grenade matching classic FO3 schematics).
pub fn schematic_output_count(key: &str, schematic_tier: u8) -> u32 {
    let tier = u32::from(schematic_tier.clamp(1, 3));
    if FO3_SCHEMATICS
        .iter()
        .find(|s| s.key.eq_ignore_ascii_case(key))
        .is_some_and(|s| s.batch_explosive)
    {
        tier
    } else {
        1
    }
}

/// Identify whether `id` is a W2-C dual-wasteland crafting station reference or synthetic
/// station base form.
pub fn is_dual_crafting_bench(id: FormId) -> Option<CraftingStationKind> {
    if id == RELOADING_BENCH_BASE {
        return Some(CraftingStationKind::ReloadingBench);
    }
    if id == CAMPFIRE_BASE {
        return Some(CraftingStationKind::Campfire);
    }
    if id == WORKBENCH_BASE {
        return Some(CraftingStationKind::Workbench);
    }
    DC_STATIONS.iter().find(|s| s.ref_id == id).map(|s| s.kind)
}

/// Resolve the canonical `RCCT` category FormID for `station` in Capital Wasteland
/// (synthetic bridged sub-window `0xFE7D_B000..0xFE7D_B020`).
pub fn resolve_station_category(station: CraftingStationKind) -> FormId {
    match station {
        CraftingStationKind::Workbench => DC_WORKBENCH_RECIPES,
        CraftingStationKind::Campfire => DC_CAMPFIRE_RECIPES,
        CraftingStationKind::ReloadingBench => DC_RELOADING_BENCH_RECIPES,
    }
}

/// Resolve the active `RCCT` category FormID for `station` in `g`: native Mojave
/// `RCCT` FormIDs in Fallout: New Vegas, bridged `0xFE7D_B0xx` FormIDs in DC when
/// unified crafting is mounted.
pub fn resolve_station_category_for(g: &Game, station: CraftingStationKind) -> Option<FormId> {
    if !g.dual_rules().is_some_and(|r| r.unified_crafting) {
        return None;
    }
    if g.data.is_fallout3() {
        Some(resolve_station_category(station))
    } else {
        Some(match station {
            CraftingStationKind::Workbench => MOJAVE_WORKBENCH_RECIPES,
            CraftingStationKind::Campfire => MOJAVE_CAMPFIRE_RECIPES,
            CraftingStationKind::ReloadingBench => MOJAVE_RELOADING_BENCH_RECIPES,
        })
    }
}

/// Read the mounted [`DualCraftingData`] snapshot from `g`, if any.
pub fn dual_crafting_data(g: &Game) -> Option<DualCraftingData> {
    g.data.dual_crafting()
}

/// Capture the player's learned FO3 schematic tiers (`BTreeMap<schematic_key, tier>`)
/// from owned `NOTE`s (in DC) merged with any passport-imported schematic tiers.
pub fn capture_fo3_schematics(g: &Game) -> BTreeMap<String, u8> {
    let mut out = g
        .data
        .dual_crafting()
        .map(|d| d.learned_schematics)
        .unwrap_or_default();
    for def in FO3_SCHEMATICS {
        let mut owned_count: u8 = 0;
        for note_edid in def.note_edids {
            if let Some(nid) = g.data.resolve_edid_any(note_edid) {
                let has = g.player.notes.contains(&nid)
                    || g.world.inspect_inventory(FormId::PLAYER_REF).is_ok_and(|inv| inv.count(nid) > 0);
                if has {
                    owned_count = owned_count.saturating_add(1);
                }
            }
        }
        if owned_count > 0 {
            let entry = out.entry(def.key.to_string()).or_insert(0);
            if owned_count > *entry {
                *entry = owned_count;
            }
        }
    }
    out
}

/// Apply learned FO3 schematic tiers from [`fnv_save::CharacterPassport::fo3_schematics`]
/// into `g`'s dual-crafting overlay (and mark any matching native FO3 schematic notes when
/// present in `g.data`).
pub fn apply_fo3_schematics(g: &mut Game, map: &BTreeMap<String, u8>) {
    if map.is_empty() {
        return;
    }
    let mut data = g.data.dual_crafting().unwrap_or_default();
    for (key, &tier) in map {
        if tier == 0 {
            continue;
        }
        let canonical = FO3_SCHEMATICS
            .iter()
            .find(|s| s.key.eq_ignore_ascii_case(key))
            .map(|s| s.key.to_string())
            .unwrap_or_else(|| key.clone());
        let entry = data.learned_schematics.entry(canonical.clone()).or_insert(0);
        if tier > *entry {
            *entry = tier;
        }
        if let Some(def) = FO3_SCHEMATICS.iter().find(|s| s.key == canonical) {
            for note_edid in def.note_edids.iter().take(usize::from(tier)) {
                if let Some(nid) = g.data.by_edid(note_edid) {
                    g.player.notes.insert(nid);
                }
            }
        }
    }
    g.data.set_dual_crafting(Some(data));
}

/// Check whether FO3 schematic `key` is unlocked via either `CharacterPassport` tiers or
/// owned FO3 schematic notes.
pub fn is_schematic_unlocked(g: &Game, key: &str) -> bool {
    schematic_tier(g, key) > 0
}

/// Return the player's learned tier (`0` if unlearned, `1..=4` if learned) for schematic `key`.
pub fn schematic_tier(g: &Game, key: &str) -> u8 {
    let mut best = g
        .data
        .dual_crafting()
        .and_then(|d| {
            d.learned_schematics
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, &v)| v)
        })
        .unwrap_or(0);
    if let Some(def) = FO3_SCHEMATICS.iter().find(|s| s.key.eq_ignore_ascii_case(key)) {
        let mut owned: u8 = 0;
        for note_edid in def.note_edids {
            if let Some(nid) = g.data.resolve_edid_any(note_edid) {
                let has = g.player.notes.contains(&nid)
                    || g.world.inspect_inventory(FormId::PLAYER_REF).is_ok_and(|inv| inv.count(nid) > 0);
                if has {
                    owned = owned.saturating_add(1);
                }
            }
        }
        best = best.max(owned);
    }
    best
}

/// Return all FO3 schematic recipes unlocked by the player for the given Workbench category.
pub fn unlocked_schematic_recipes(g: &Game, workbench_category: FormId) -> Vec<RecipeDef> {
    if !g.dual_rules().is_some_and(|r| r.unified_crafting) {
        return Vec::new();
    }
    let Some(data) = g.data.dual_crafting() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for def in FO3_SCHEMATICS {
        if schematic_tier(g, def.key) == 0 {
            continue;
        }
        if let Some(&fid) = data.schematic_recipes.get(def.key) {
            if let Some(recipe) = g.data.recipe(fid) {
                if recipe.listed_under(workbench_category) {
                    out.push(recipe);
                }
            }
        }
    }
    out
}

/// Mount unified dual-wasteland crafting onto `g` according to `g.dual_rules()`.
///
/// - Single-game guard: when `g.dual_rules()` is `None` or `unified_crafting == false`,
///   does nothing and returns `MountCraftingReport::default()`.
/// - Capital Wasteland (`g.data.is_fallout3()`): performs a fast targeted record scan of
///   the read-only secondary `FalloutNV.esm` (when `fnv_esm_path` is provided), bridges
///   `RCCT`/`RCPE`/`AMEF`/`AMMO`/`FLST`, projects FNV-only items into
///   `0xFE7D_B300..0xFE7D_B700`, registers synthetic `ACTI` station base forms, and
///   registers all 7 FO3 Schematics under `DC_WORKBENCH_RECIPES`.
/// - Mojave Wasteland (`!g.data.is_fallout3()`): registers all 7 FO3 Schematics under
///   native `MOJAVE_WORKBENCH_RECIPES` (`0x0013_B2C1`).
pub fn mount_dual_crafting(g: &mut Game, fnv_esm_path: Option<&Path>) -> MountCraftingReport {
    if !g.dual_rules().is_some_and(|r| r.unified_crafting) {
        return MountCraftingReport::default();
    }

    let mut report = MountCraftingReport {
        mounted: true,
        ..Default::default()
    };
    let mut state = g.data.dual_crafting().unwrap_or_default();
    state.mounted = true;

    if g.data.is_fallout3() {
        state.workbench_category = DC_WORKBENCH_RECIPES;
        state.campfire_category = DC_CAMPFIRE_RECIPES;
        state.reloading_bench_category = DC_RELOADING_BENCH_RECIPES;

        // Register synthetic DC station ACTI base forms (idempotent).
        register_station_bases(g, &mut state);

        // Ensure the 3 core station categories exist even when fnv_esm_path is None (e.g., synthetic tests).
        ensure_dc_core_categories(g, &mut state, &mut report);

        if let Some(path) = fnv_esm_path {
            if let Ok(scan) = scan_fnv_crafting_plugin(path) {
                import_fnv_crafting_scan(g, &scan, &mut state, &mut report);
            } else {
                tracing::warn!("dual crafting: failed to scan secondary FNV master at {}", path.display());
            }
        }

        // Register all 7 FO3 Schematics under DC WorkbenchRecipes.
        register_fo3_schematics(g, DC_WORKBENCH_RECIPES, &mut state, &mut report);
    } else {
        state.workbench_category = MOJAVE_WORKBENCH_RECIPES;
        state.campfire_category = MOJAVE_CAMPFIRE_RECIPES;
        state.reloading_bench_category = MOJAVE_RELOADING_BENCH_RECIPES;

        // Register all 7 FO3 Schematics under native Mojave WorkbenchRecipes (0x0013B2C1).
        register_fo3_schematics(g, MOJAVE_WORKBENCH_RECIPES, &mut state, &mut report);
    }

    g.data.set_dual_crafting(Some(state));
    report
}

/// Place physical DC Reloading Benches & Campfires into loaded DC hub cells via
/// `World::place_as`. Idempotent and strictly no-op when `g.dual_rules()` is `None`,
/// `unified_crafting == false`, or outside Fallout 3.
pub fn ensure_crafting_benches(g: &mut Game, active_cell: Option<FormId>) -> Vec<FormId> {
    if !g.data.is_fallout3() || !g.dual_rules().is_some_and(|r| r.unified_crafting) {
        return Vec::new();
    }
    let mut state = g.data.dual_crafting().unwrap_or_default();
    register_station_bases(g, &mut state);
    g.data.set_dual_crafting(Some(state));

    let mut made = Vec::new();
    for station in DC_STATIONS {
        let Some(cell) = g.data.by_edid(station.cell_edid) else { continue };
        if let Some(target) = active_cell {
            if cell != target {
                continue;
            }
        } else if !g.loaded_cells.contains(&cell) {
            continue;
        }
        if let Some(existing) = g
            .world
            .peek(station.ref_id)
            .filter(|s| s.base == station.base && s.cell == Some(cell) && !s.deleted())
        {
            if !existing.enabled() {
                let _ = g.world.set_enabled(station.ref_id, true);
            }
            continue;
        }
        let pos = station
            .anchor_ref
            .and_then(|aid| g.world.peek(aid).map(|s| s.pos))
            .map(|a| [a[0] + station.offset[0], a[1] + station.offset[1], a[2] + station.offset[2]])
            .unwrap_or(station.fallback_pos);
        match g
            .world
            .place_as(station.ref_id, station.base, Some(cell), pos, [0.0, 0.0, station.heading_rad])
        {
            Ok(r) => {
                tracing::info!(
                    "dual crafting: placed {} ({r}) in {} at ({:.1}, {:.1}, {:.1})",
                    station.id,
                    station.cell_edid,
                    pos[0],
                    pos[1],
                    pos[2]
                );
                made.push(r);
            }
            Err(e) => {
                tracing::warn!("dual crafting: failed to place {} ({}): {e}", station.id, station.ref_id);
            }
        }
    }
    made
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn register_station_bases(g: &Game, state: &mut DualCraftingData) {
    let entries = [
        (RELOADING_BENCH_BASE, "DualReloadingBench", "Reloading Bench", RELOADING_BENCH_NIF),
        (CAMPFIRE_BASE, "DualCampfire", "Campfire", CAMPFIRE_NIF),
    ];
    for (fid, edid, name, nif) in entries {
        g.world.forms.upsert_runtime_base(BaseForm {
            id: fid,
            sig: *b"ACTI",
            edid: Some(edid.to_string()),
            name: Some(name.to_string()),
            script: None,
            prompt: None,
            voice_filter: false,
            data: BaseData::Activator,
        });
        g.data.upsert_runtime_form_meta(
            fid,
            *b"ACTI",
            Some(edid.to_string()),
            Some(name.to_string()),
            None,
        );
        if !state.station_models.iter().any(|(id, _)| *id == fid) {
            state.station_models.push((fid, nif));
        }
    }
}

fn ensure_dc_core_categories(
    g: &Game,
    state: &mut DualCraftingData,
    report: &mut MountCraftingReport,
) {
    let core = [
        (DC_WORKBENCH_RECIPES, "WorkbenchRecipes", "Workbench"),
        (DC_CAMPFIRE_RECIPES, "CampfireRecipes", "Campfire"),
        (DC_RELOADING_BENCH_RECIPES, "ReloadingBenchRecipes", "Reloading Bench"),
    ];
    for (fid, edid, name) in core {
        let def = RecipeCategoryDef {
            name: name.to_string(),
            subcategory: false,
        };
        g.data.upsert_runtime_recipe_category(fid, def);
        g.data.upsert_runtime_form_meta(
            fid,
            *b"RCCT",
            Some(edid.to_string()),
            Some(name.to_string()),
            None,
        );
        let key = edid.to_ascii_lowercase();
        if state.categories.insert(key, fid).is_none() {
            report.bridged_categories += 1;
            state.bridged_categories_count += 1;
        }
        state.category_names.insert(fid, name.to_string());
    }
}

#[allow(dead_code)]
fn cell_anchor_pos(g: &Game, cell: FormId) -> Option<[f32; 3]> {
    g.world
        .placed
        .by_cell
        .get(&cell)?
        .iter()
        .copied()
        .find_map(|r| g.world.peek(r).filter(|s| s.enabled() && !s.deleted()).map(|s| s.pos))
}

fn item_kind_from_sig(sig: [u8; 4]) -> Option<ItemKind> {
    match &sig {
        b"WEAP" => Some(ItemKind::Weapon),
        b"ARMO" => Some(ItemKind::Armor),
        b"AMMO" => Some(ItemKind::Ammo),
        b"ALCH" => Some(ItemKind::Aid),
        b"BOOK" => Some(ItemKind::Book),
        b"KEYM" => Some(ItemKind::Key),
        b"MISC" => Some(ItemKind::Misc),
        b"NOTE" => Some(ItemKind::Note),
        b"LIGH" => Some(ItemKind::Light),
        b"IMOD" => Some(ItemKind::ItemMod),
        b"CHIP" => Some(ItemKind::CasinoChip),
        b"CCRD" => Some(ItemKind::CaravanCard),
        b"CMNY" => Some(ItemKind::CaravanMoney),
        _ => None,
    }
}

fn zstr(b: &[u8]) -> String {
    fnv_util::text::decode_z(b).trim().to_string()
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .and_then(|s| <[u8; 4]>::try_from(s).ok())
        .map(u32::from_le_bytes)
}

fn i32_at(b: &[u8], off: usize) -> Option<i32> {
    u32_at(b, off).map(|v| v as i32)
}

fn f32_at(b: &[u8], off: usize) -> Option<f32> {
    u32_at(b, off).map(f32::from_bits)
}

// ---------------------------------------------------------------------------
// Fast targeted secondary ESM scan (zero full world build)
// ---------------------------------------------------------------------------

struct RawRcct {
    fnv_form: u32,
    edid: String,
    name: String,
    subcategory: bool,
}

struct RawRcpe {
    fnv_form: u32,
    edid: String,
    name: String,
    skill: Option<(u16, u32)>,
    category: Option<u32>,
    subcategory: Option<u32>,
    ingredients: Vec<(u32, i32)>,
    outputs: Vec<(u32, i32)>,
}

struct RawAmef {
    fnv_form: u32,
    edid: Option<String>,
    name: Option<String>,
    effect_type: u8,
    operation: u8,
    value: f32,
}

struct RawItem {
    sig: [u8; 4],
    edid: String,
    name: Option<String>,
    model: Option<String>,
    icon: Option<String>,
    value: Option<i32>,
    weight: Option<f32>,
    // AMMO-only fields
    short_name: Option<String>,
    abbrev: Option<String>,
    clip_rounds: u32,
    ammo_effects: Vec<u32>,
}

struct RawFlst {
    fnv_form: u32,
    edid: String,
    members: Vec<u32>,
}

#[derive(Default)]
struct FnvCraftingScan {
    rccts: Vec<RawRcct>,
    rcpes: Vec<RawRcpe>,
    amefs: Vec<RawAmef>,
    items: BTreeMap<u32, RawItem>,
    ammo_lists: Vec<RawFlst>,
}

const WANTED_GROUPS: &[[u8; 4]] = &[
    *b"RCCT", *b"RCPE", *b"AMEF", *b"AMMO", *b"MISC", *b"ALCH", *b"WEAP", *b"ARMO", *b"IMOD",
    *b"BOOK", *b"KEYM", *b"NOTE", *b"FLST",
];

/// Fast targeted read-only scan of `FalloutNV.esm` (or a synthetic test ESM) that reads
/// only `TES4` plus the top-level `GRUP`s needed for crafting and ammo bridging.
fn scan_fnv_crafting_plugin(path: &Path) -> Result<FnvCraftingScan, String> {
    let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("stat {}: {e}", path.display()))?
        .len();
    let mut filtered = Vec::with_capacity(2 * 1024 * 1024);
    let mut hdr = [0u8; RECORD_HEADER_SIZE];
    let mut pos: u64 = 0;

    while pos + RECORD_HEADER_SIZE as u64 <= file_len {
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| format!("seek {pos}: {e}"))?;
        file.read_exact(&mut hdr)
            .map_err(|e| format!("read header at {pos}: {e}"))?;
        let sig: [u8; 4] = [hdr[0], hdr[1], hdr[2], hdr[3]];
        let size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
        if sig == GRUP {
            if size < GROUP_HEADER_SIZE as u64 {
                return Err(format!("invalid GRUP size {size} at {pos}"));
            }
            let label = [hdr[8], hdr[9], hdr[10], hdr[11]];
            let gtype = i32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
            if gtype == 0 && WANTED_GROUPS.contains(&label) {
                file.seek(SeekFrom::Start(pos))
                    .map_err(|e| format!("seek group {pos}: {e}"))?;
                let len = usize::try_from(size).map_err(|_| "GRUP too large".to_string())?;
                let start = filtered.len();
                filtered.resize(start + len, 0);
                file.read_exact(&mut filtered[start..start + len])
                    .map_err(|e| format!("read group at {pos}: {e}"))?;
            }
            pos += size;
        } else {
            let total = RECORD_HEADER_SIZE as u64 + size;
            if sig == *b"TES4" {
                file.seek(SeekFrom::Start(pos))
                    .map_err(|e| format!("seek TES4: {e}"))?;
                let len = usize::try_from(total).map_err(|_| "TES4 too large".to_string())?;
                let start = filtered.len();
                filtered.resize(start + len, 0);
                file.read_exact(&mut filtered[start..start + len])
                    .map_err(|e| format!("read TES4: {e}"))?;
            }
            pos += total;
        }
    }

    let plugin = Plugin::parse(&filtered, "FalloutNV.esm".into())
        .map_err(|e| format!("parse filtered FNV master: {e}"))?;
    let mut scan = FnvCraftingScan::default();

    fnv_esm::raw::visit_records(&plugin.nodes, &mut |rec, _| {
        let sig = rec.header.sig;
        let fid = rec.header.form_id;
        if sig == *b"TES4" || (rec.header.flags & fnv_esm::raw::record_flags::DELETED) != 0 {
            return;
        }
        let Ok(subs) = rec.subrecords() else {
            return;
        };
        match &sig {
            b"RCCT" => scan.rccts.push(parse_rcct(fid, &subs)),
            b"RCPE" => scan.rcpes.push(parse_rcpe(fid, &subs)),
            b"AMEF" => {
                if let Some(a) = parse_amef(fid, &subs) {
                    scan.amefs.push(a);
                }
            }
            b"FLST" => {
                let fl = parse_flst(fid, &subs);
                if fl.edid.to_ascii_lowercase().starts_with("ammolist") {
                    scan.ammo_lists.push(fl);
                }
            }
            _ => {
                if item_kind_from_sig(sig).is_some() {
                    if let Some(it) = parse_item(fid, sig, &subs) {
                        scan.items.insert(fid, it);
                    }
                }
            }
        }
    });

    Ok(scan)
}

fn parse_rcct(fnv_form: u32, subs: &[Subrecord]) -> RawRcct {
    let mut edid = String::new();
    let mut name = String::new();
    let mut subcategory = false;
    for s in subs {
        match &s.sig {
            b"EDID" => edid = zstr(&s.data),
            b"FULL" => name = zstr(&s.data),
            b"DATA" => subcategory = s.data.first().is_some_and(|f| f & 1 != 0),
            _ => {}
        }
    }
    RawRcct { fnv_form, edid, name, subcategory }
}

fn parse_rcpe(fnv_form: u32, subs: &[Subrecord]) -> RawRcpe {
    let mut edid = String::new();
    let mut name = String::new();
    let mut skill = None;
    let mut category = None;
    let mut subcategory = None;
    let mut ingredients = Vec::new();
    let mut outputs = Vec::new();
    let mut last: Option<bool> = None;

    for s in subs {
        match &s.sig {
            b"EDID" => edid = zstr(&s.data),
            b"FULL" => name = zstr(&s.data),
            b"DATA" => {
                let sk = i32_at(&s.data, 0).filter(|&k| k >= 0);
                let lv = u32_at(&s.data, 4).unwrap_or(0);
                skill = sk.map(|k| (k as u16, lv));
                category = u32_at(&s.data, 8).filter(|&x| x != 0);
                subcategory = u32_at(&s.data, 12).filter(|&x| x != 0);
            }
            b"RCIL" | b"RCOD" => {
                let is_input = &s.sig == b"RCIL";
                if let Some(item) = u32_at(&s.data, 0).filter(|&x| x != 0) {
                    if is_input {
                        ingredients.push((item, 1));
                    } else {
                        outputs.push((item, 1));
                    }
                    last = Some(is_input);
                } else {
                    last = None;
                }
            }
            b"RCQY" => {
                let n = i32_at(&s.data, 0).unwrap_or(1);
                let list = match last.take() {
                    Some(true) => &mut ingredients,
                    Some(false) => &mut outputs,
                    None => continue,
                };
                if let Some(e) = list.last_mut() {
                    e.1 = n;
                }
            }
            _ => {}
        }
    }

    RawRcpe {
        fnv_form,
        edid,
        name,
        skill,
        category,
        subcategory,
        ingredients,
        outputs,
    }
}

fn parse_amef(fnv_form: u32, subs: &[Subrecord]) -> Option<RawAmef> {
    let mut edid = None;
    let mut name = None;
    let mut effect_type = 0u8;
    let mut operation = 0u8;
    let mut value = 0.0f32;
    let mut has_data = false;
    for s in subs {
        match &s.sig {
            b"EDID" => edid = Some(zstr(&s.data)),
            b"FULL" => name = Some(zstr(&s.data)),
            b"DATA" if s.data.len() >= 12 => {
                effect_type = u32_at(&s.data, 0).unwrap_or(0) as u8;
                operation = u32_at(&s.data, 4).unwrap_or(0) as u8;
                value = f32_at(&s.data, 8).unwrap_or(0.0);
                has_data = true;
            }
            _ => {}
        }
    }
    has_data.then_some(RawAmef {
        fnv_form,
        edid,
        name,
        effect_type,
        operation,
        value,
    })
}

fn parse_flst(fnv_form: u32, subs: &[Subrecord]) -> RawFlst {
    let mut edid = String::new();
    let mut members = Vec::new();
    for s in subs {
        match &s.sig {
            b"EDID" => edid = zstr(&s.data),
            b"LNAM" => {
                if let Some(m) = u32_at(&s.data, 0).filter(|&x| x != 0) {
                    members.push(m);
                }
            }
            _ => {}
        }
    }
    RawFlst { fnv_form, edid, members }
}

fn parse_item(_fnv_form: u32, sig: [u8; 4], subs: &[Subrecord]) -> Option<RawItem> {
    let mut edid = String::new();
    let mut name = None;
    let mut model = None;
    let mut icon = None;
    let mut value = None;
    let mut weight = None;
    let mut short_name = None;
    let mut abbrev = None;
    let mut clip_rounds = 0u32;
    let mut ammo_effects = Vec::new();

    for s in subs {
        match &s.sig {
            b"EDID" => edid = zstr(&s.data),
            b"FULL" => name = Some(zstr(&s.data)),
            b"MODL" => model = Some(zstr(&s.data)),
            b"ICON" => icon = Some(zstr(&s.data)),
            b"ONAM" if sig == *b"AMMO" => short_name = Some(zstr(&s.data)),
            b"QNAM" if sig == *b"AMMO" => abbrev = Some(zstr(&s.data)),
            b"RCIL" if sig == *b"AMMO" => {
                if let Some(ef) = u32_at(&s.data, 0).filter(|&x| x != 0) {
                    ammo_effects.push(ef);
                }
            }
            b"DATA" => {
                if sig == *b"AMMO" {
                    // AMMO DATA: f32 speed, u8 flags, [u8;3] pad, i32 value, u8 clip_rounds
                    value = i32_at(&s.data, 8);
                    clip_rounds = s.data.get(12).copied().map_or(0, u32::from);
                } else if sig == *b"MISC" || sig == *b"KEYM" {
                    value = i32_at(&s.data, 0);
                    weight = f32_at(&s.data, 4);
                } else if sig == *b"ALCH" {
                    weight = f32_at(&s.data, 0);
                }
            }
            b"DAT2" if sig == *b"AMMO" => {
                // AMMO DAT2: u32 proj_per_shot, formid proj, f32 weight, ...
                weight = f32_at(&s.data, 8);
            }
            b"ENIT" if sig == *b"ALCH" => {
                value = i32_at(&s.data, 0);
            }
            _ => {}
        }
    }
    if edid.is_empty() {
        return None;
    }
    Some(RawItem {
        sig,
        edid,
        name,
        model,
        icon,
        value,
        weight,
        short_name,
        abbrev,
        clip_rounds,
        ammo_effects,
    })
}

fn import_fnv_crafting_scan(
    g: &Game,
    scan: &FnvCraftingScan,
    state: &mut DualCraftingData,
    report: &mut MountCraftingReport,
) {
    // 1. Bridge RCCT categories (deterministic order: top 3 pinned, remaining sorted by FNV FormID).
    let mut rcct_map: BTreeMap<u32, FormId> = BTreeMap::new();
    let mut next_cat = CRAFTING_CAT_BASE + 3;
    let mut sorted_rccts: Vec<&RawRcct> = scan.rccts.iter().collect();
    sorted_rccts.sort_by_key(|c| c.fnv_form);
    for c in sorted_rccts {
        let target = if c.fnv_form == MOJAVE_WORKBENCH_RECIPES.0
            || c.edid.eq_ignore_ascii_case("WorkbenchRecipes")
        {
            DC_WORKBENCH_RECIPES
        } else if c.fnv_form == MOJAVE_CAMPFIRE_RECIPES.0
            || c.edid.eq_ignore_ascii_case("CampfireRecipes")
        {
            DC_CAMPFIRE_RECIPES
        } else if c.fnv_form == MOJAVE_RELOADING_BENCH_RECIPES.0
            || c.edid.eq_ignore_ascii_case("ReloadingBenchRecipes")
        {
            DC_RELOADING_BENCH_RECIPES
        } else {
            if next_cat >= CRAFTING_CAT_END {
                continue;
            }
            let f = FormId(next_cat);
            next_cat += 1;
            f
        };
        rcct_map.insert(c.fnv_form, target);
        g.data.upsert_runtime_recipe_category(
            target,
            RecipeCategoryDef {
                name: c.name.clone(),
                subcategory: c.subcategory,
            },
        );
        g.data.upsert_runtime_form_meta(
            target,
            *b"RCCT",
            (!c.edid.is_empty()).then(|| c.edid.clone()),
            (!c.name.is_empty()).then(|| c.name.clone()),
            None,
        );
        let key = c.edid.to_ascii_lowercase();
        if !key.is_empty() && state.categories.insert(key, target).is_none() {
            report.bridged_categories += 1;
            state.bridged_categories_count += 1;
        }
        state.category_names.insert(target, c.name.clone());
    }

    // 2. Collect every FNV item FormID referenced by RCPE recipes or AmmoList* FLSTs.
    let mut needed_items: BTreeSet<u32> = BTreeSet::new();
    for r in &scan.rcpes {
        for &(id, _) in &r.ingredients {
            needed_items.insert(id);
        }
        for &(id, _) in &r.outputs {
            needed_items.insert(id);
        }
    }
    for fl in &scan.ammo_lists {
        for &m in &fl.members {
            needed_items.insert(m);
        }
    }
    // Also always include NVRepairKit if present in scan.
    for (&fid, it) in &scan.items {
        if it.edid.eq_ignore_ascii_case("NVRepairKit") {
            needed_items.insert(fid);
        }
    }

    // 3. Bridge AMEF records referenced by any needed AMMO.
    let mut needed_amefs: BTreeSet<u32> = BTreeSet::new();
    for &iid in &needed_items {
        if let Some(it) = scan.items.get(&iid) {
            if it.sig == *b"AMMO" {
                needed_amefs.extend(it.ammo_effects.iter().copied());
            }
        }
    }
    let mut amef_map: BTreeMap<u32, FormId> = BTreeMap::new();
    let mut next_amef = CRAFTING_AMEF_BASE;
    let mut sorted_amefs: Vec<&RawAmef> = scan.amefs.iter().collect();
    sorted_amefs.sort_by_key(|a| a.fnv_form);
    for a in sorted_amefs {
        if !needed_amefs.contains(&a.fnv_form) || next_amef >= CRAFTING_AMEF_END {
            continue;
        }
        let target = FormId(next_amef);
        next_amef += 1;
        amef_map.insert(a.fnv_form, target);
        state.ammo_effects.push(BridgedAmmoEffect {
            form: target,
            edid: a.edid.clone(),
            name: a.name.clone(),
            effect_type: a.effect_type,
            operation: a.operation,
            value: a.value,
        });
        report.bridged_ammo_effects += 1;
    }

    // 4. Map needed FNV items to native FO3 FormIDs by EDID (or alias) when available,
    //    otherwise project into CRAFTING_ITEM_BASE..CRAFTING_ITEM_END.
    let mut item_map: BTreeMap<u32, FormId> = BTreeMap::new();
    let mut next_item = CRAFTING_ITEM_BASE;
    for &fnv_id in &needed_items {
        let Some(it) = scan.items.get(&fnv_id) else {
            continue;
        };
        let native_match = g
            .data
            .by_edid(&it.edid)
            .or_else(|| fo3_edid_alias(&it.edid).and_then(|a| g.data.by_edid(a)))
            .filter(|&fid| g.data.sig(fid) == Some(it.sig));
        if let Some(fo3_fid) = native_match {
            item_map.insert(fnv_id, fo3_fid);
            continue;
        }
        if next_item >= CRAFTING_ITEM_END {
            continue;
        }
        let Some(kind) = item_kind_from_sig(it.sig) else {
            continue;
        };
        let target = FormId(next_item);
        next_item += 1;
        item_map.insert(fnv_id, target);

        let mut sim_item = Item::minimal(kind, it.value, it.weight);
        sim_item.icon = it.icon.clone();
        g.world.forms.upsert_runtime_base(BaseForm {
            id: target,
            sig: it.sig,
            edid: Some(it.edid.clone()),
            name: it.name.clone(),
            script: None,
            prompt: None,
            voice_filter: false,
            data: BaseData::Item(sim_item),
        });
        g.data.upsert_runtime_form_meta(
            target,
            it.sig,
            Some(it.edid.clone()),
            it.name.clone(),
            None,
        );
        state.item_models.push(BridgedItemModel {
            form: target,
            sig: it.sig,
            edid: it.edid.clone(),
            name: it.name.clone(),
            model: it.model.clone(),
            icon: it.icon.clone(),
        });
        if it.sig == *b"AMMO" {
            let effects: Vec<FormId> = it
                .ammo_effects
                .iter()
                .filter_map(|ef| amef_map.get(ef).copied())
                .collect();
            state.ammo_defs.push(BridgedAmmoDef {
                form: target,
                edid: Some(it.edid.clone()),
                name: it.name.clone(),
                short_name: it.short_name.clone(),
                abbrev: it.abbrev.clone(),
                value: it.value.unwrap_or(0),
                clip_rounds: it.clip_rounds,
                weight: it.weight.unwrap_or(0.0),
                effects,
                model: it.model.clone(),
                icon: it.icon.clone(),
            });
            report.bridged_ammo_defs += 1;
        }
        report.projected_items += 1;
        state.projected_items_count += 1;
    }

    // 5. Bridge AmmoList* FLST records and index by their base native FO3 ammo EDID.
    let mut next_flst = CRAFTING_AMMO_LIST_BASE;
    let mut sorted_flsts: Vec<&RawFlst> = scan.ammo_lists.iter().collect();
    sorted_flsts.sort_by_key(|f| f.fnv_form);
    for fl in sorted_flsts {
        if next_flst >= CRAFTING_AMMO_LIST_END {
            continue;
        }
        let members: Vec<FormId> = fl
            .members
            .iter()
            .filter_map(|m| item_map.get(m).copied())
            .collect();
        if members.is_empty() {
            continue;
        }
        let target = FormId(next_flst);
        next_flst += 1;
        g.data.upsert_runtime_form_meta(
            target,
            *b"FLST",
            Some(fl.edid.clone()),
            None,
            None,
        );
        // The first entry of every FNV AmmoList* is the standard round shared with FO3.
        if let Some(&first_fnv) = fl.members.first() {
            if let Some(base_it) = scan.items.get(&first_fnv) {
                let fo3_key = fo3_edid_alias(&base_it.edid)
                    .unwrap_or(&base_it.edid)
                    .to_ascii_lowercase();
                state.fo3_weapon_ammo_lists.insert(fo3_key, target);
            }
        }
        state.ammo_lists.insert(target, members);
        report.bridged_ammo_lists += 1;
    }

    // 6. Bridge RCPE recipes (deterministic sorted order).
    let mut next_rcpe = CRAFTING_RECIPE_BASE;
    let mut sorted_rcpes: Vec<&RawRcpe> = scan.rcpes.iter().collect();
    sorted_rcpes.sort_by_key(|r| r.fnv_form);
    for r in sorted_rcpes {
        if next_rcpe >= CRAFTING_RECIPE_END {
            continue;
        }
        let Some(cat) = r.category.and_then(|c| rcct_map.get(&c).copied()) else {
            continue;
        };
        let subcat = r.subcategory.and_then(|s| rcct_map.get(&s).copied());
        let ingredients: Vec<(FormId, i32)> = r
            .ingredients
            .iter()
            .filter_map(|&(iid, qty)| item_map.get(&iid).map(|&fid| (fid, qty)))
            .collect();
        let outputs: Vec<(FormId, i32)> = r
            .outputs
            .iter()
            .filter_map(|&(oid, qty)| item_map.get(&oid).map(|&fid| (fid, qty)))
            .collect();
        if ingredients.len() != r.ingredients.len() || outputs.len() != r.outputs.len() || outputs.is_empty() {
            continue;
        }
        let target = FormId(next_rcpe);
        next_rcpe += 1;
        let def = RecipeDef {
            form: target,
            edid: (!r.edid.is_empty()).then(|| r.edid.clone()),
            name: r.name.clone(),
            conditions: Vec::new(),
            skill: r.skill,
            category: Some(cat),
            subcategory: subcat,
            ingredients,
            outputs,
        };
        g.data.upsert_runtime_recipe(target, def);
        g.data.upsert_runtime_form_meta(
            target,
            *b"RCPE",
            (!r.edid.is_empty()).then(|| r.edid.clone()),
            (!r.name.is_empty()).then(|| r.name.clone()),
            None,
        );
        report.bridged_recipes += 1;
        state.bridged_recipes_count += 1;
    }
}

fn register_fo3_schematics(
    g: &Game,
    workbench_cat: FormId,
    state: &mut DualCraftingData,
    report: &mut MountCraftingReport,
) {
    let mut next_item = CRAFTING_SCHEMATIC_ITEM_BASE;
    for def in FO3_SCHEMATICS {
        let recipe_id = FormId(CRAFTING_SCHEMATIC_RECIPE_BASE + def.recipe_offset);
        if recipe_id.0 >= CRAFTING_SCHEMATIC_RECIPE_END {
            continue;
        }
        let mut ingredients = Vec::with_capacity(def.ingredients.len());
        for &(primary, fallback, qty) in def.ingredients {
            let item_fid = resolve_or_project_schematic_item(
                g,
                primary,
                fallback,
                *b"MISC",
                primary,
                &mut next_item,
            );
            ingredients.push((item_fid, qty));
        }
        let output_fid = resolve_or_project_schematic_item(
            g,
            def.output_edid,
            None,
            *b"WEAP",
            def.output_name,
            &mut next_item,
        );
        let recipe_edid = format!("DualSchematic{}", def.key);
        let recipe = RecipeDef {
            form: recipe_id,
            edid: Some(recipe_edid.clone()),
            name: def.display_name.to_string(),
            conditions: Vec::new(),
            skill: None,
            category: Some(workbench_cat),
            subcategory: None,
            ingredients,
            outputs: vec![(output_fid, 1)],
        };
        g.data.upsert_runtime_recipe(recipe_id, recipe);
        g.data.upsert_runtime_form_meta(
            recipe_id,
            *b"RCPE",
            Some(recipe_edid),
            Some(def.display_name.to_string()),
            None,
        );
        state.schematic_recipes.insert(def.key.to_string(), recipe_id);
        report.schematic_recipes += 1;
    }
}

fn resolve_or_project_schematic_item(
    g: &Game,
    primary_edid: &str,
    fallback_edid: Option<&str>,
    sig: [u8; 4],
    display_name: &str,
    next_item: &mut u32,
) -> FormId {
    if let Some(id) = g
        .data
        .resolve_edid_any(primary_edid)
        .or_else(|| fallback_edid.and_then(|f| g.data.resolve_edid_any(f)))
    {
        return id;
    }
    let fid = FormId((*next_item).min(CRAFTING_SCHEMATIC_ITEM_END - 1));
    if *next_item < CRAFTING_SCHEMATIC_ITEM_END {
        *next_item += 1;
    }
    let kind = item_kind_from_sig(sig).unwrap_or(ItemKind::Misc);
    g.world.forms.upsert_runtime_base(BaseForm {
        id: fid,
        sig,
        edid: Some(primary_edid.to_string()),
        name: Some(display_name.to_string()),
        script: None,
        prompt: None,
        voice_filter: false,
        data: BaseData::Item(Item::minimal(kind, Some(0), Some(1.0))),
    });
    g.data.upsert_runtime_form_meta(
        fid,
        sig,
        Some(primary_edid.to_string()),
        Some(display_name.to_string()),
        None,
    );
    fid
}
