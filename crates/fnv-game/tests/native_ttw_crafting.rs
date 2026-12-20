//! Hermetic Native TTW W2-C unified crafting, FO3 schematics, Weapon Repair Kit,
//! ammo-type variant bridging, and reserved FormID window tests.

mod common;

use common::{record, sub, tes4, top, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::crafting::missing;
use fnv_game::dual_crafting::{
    apply_fo3_schematics, capture_fo3_schematics, dual_crafting_data, ensure_crafting_benches,
    is_dual_crafting_bench, mount_dual_crafting, resolve_station_category,
    resolve_station_category_for, schematic_output_condition, schematic_output_count,
    unlocked_schematic_recipes, CraftingStationKind, CAMPFIRE_BASE, CAMPFIRE_NIF,
    DC_CAMPFIRE_RECIPES, DC_RELOADING_BENCH_RECIPES, DC_STATIONS, DC_WORKBENCH_RECIPES,
    FO3_SCHEMATICS, MOJAVE_WORKBENCH_RECIPES, PLACED_BENCH_REF_END, PLACED_BENCH_REF_START,
    RELOADING_BENCH_BASE, RELOADING_BENCH_NIF, WORKBENCH_BASE,
};
use fnv_game::game::{Game, GameConfig};
use fnv_game::repair::kit_condition;
use fnv_game::GameData;
use fnv_install::{DualRuleset, DualWastelandRules};
use fnv_save::{
    is_crafting_form, is_cross_game_companion_ref, CRAFTING_FORM_END, CRAFTING_FORM_START,
};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;
use std::collections::BTreeMap;

fn player_npc() -> Vec<u8> {
    let data = [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat();
    record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), sub(b"DATA", data)])
}

fn misc_rec(fid: u32, edid: &str, name: &str, value: i32, weight: f32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    record(
        b"MISC",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn alch_rec(fid: u32, edid: &str, name: &str, value: i32, weight: f32) -> Vec<u8> {
    let mut enit = value.to_le_bytes().to_vec();
    enit.extend_from_slice(&[0u8; 16]);
    record(
        b"ALCH",
        0,
        fid,
        &[
            sub(b"EDID", z(edid)),
            sub(b"FULL", z(name)),
            sub(b"DATA", weight.to_le_bytes().to_vec()),
            sub(b"ENIT", enit),
        ],
    )
}

fn weap_rec(fid: u32, edid: &str, name: &str, value: i32, health: i32, weight: f32, damage: i16) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(&health.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    data.extend_from_slice(&damage.to_le_bytes());
    data.push(24);
    record(
        b"WEAP",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn ammo_rec(fid: u32, edid: &str, name: &str, value: i32, weight: f32, effects: &[u32]) -> Vec<u8> {
    let mut data = 1.0f32.to_le_bytes().to_vec();
    data.extend_from_slice(&[0u8; 4]); // flags + pad
    data.extend_from_slice(&value.to_le_bytes());
    data.push(20);
    let mut dat2 = 1u32.to_le_bytes().to_vec();
    dat2.extend_from_slice(&0u32.to_le_bytes());
    dat2.extend_from_slice(&weight.to_le_bytes());
    let mut subs = vec![
        sub(b"EDID", z(edid)),
        sub(b"FULL", z(name)),
        sub(b"DATA", data),
        sub(b"DAT2", dat2),
    ];
    for &ef in effects {
        subs.push(sub(b"RCIL", ef.to_le_bytes().to_vec()));
    }
    record(b"AMMO", 0, fid, &subs)
}

fn amef_rec(fid: u32, edid: &str, name: &str, effect_type: u32, op: u32, value: f32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&effect_type.to_le_bytes());
    data.extend_from_slice(&op.to_le_bytes());
    data.extend_from_slice(&value.to_le_bytes());
    record(
        b"AMEF",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn rcct_rec(fid: u32, edid: &str, name: &str, subcat: bool) -> Vec<u8> {
    record(
        b"RCCT",
        0,
        fid,
        &[
            sub(b"EDID", z(edid)),
            sub(b"FULL", z(name)),
            sub(b"DATA", vec![u8::from(subcat)]),
        ],
    )
}

fn rcpe_rec(
    fid: u32,
    edid: &str,
    name: &str,
    cat: u32,
    subcat: u32,
    inputs: &[(u32, u32)],
    outputs: &[(u32, u32)],
) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&(-1i32).to_le_bytes()); // no skill
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&cat.to_le_bytes());
    data.extend_from_slice(&subcat.to_le_bytes());
    let mut subs = vec![sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)];
    for &(item, qty) in inputs {
        subs.push(sub(b"RCIL", item.to_le_bytes().to_vec()));
        subs.push(sub(b"RCQY", qty.to_le_bytes().to_vec()));
    }
    for &(item, qty) in outputs {
        subs.push(sub(b"RCOD", item.to_le_bytes().to_vec()));
        subs.push(sub(b"RCQY", qty.to_le_bytes().to_vec()));
    }
    record(b"RCPE", 0, fid, &subs)
}

fn flst_rec(fid: u32, edid: &str, members: &[u32]) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", z(edid))];
    for &m in members {
        subs.push(sub(b"LNAM", m.to_le_bytes().to_vec()));
    }
    record(b"FLST", 0, fid, &subs)
}

fn note_rec(fid: u32, edid: &str, name: &str) -> Vec<u8> {
    record(b"NOTE", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(name))])
}

fn cell_rec(fid: u32, edid: &str) -> Vec<u8> {
    record(b"CELL", 0, fid, &[sub(b"EDID", z(edid))])
}

fn synthetic_fo3_esm() -> Vec<u8> {
    let miscs = [
        misc_rec(0x0000_000F, "Caps001", "Bottle Cap", 1, 0.0),
        misc_rec(0x0003_1944, "SpareParts", "Scrap Metal", 10, 1.0),
        misc_rec(0x0005_B6D0, "Wrench01", "Wrench", 5, 2.0),
        misc_rec(0x0002_210A, "WonderGlue", "Wonderglue", 5, 0.5),
    ]
    .concat();
    let weaps = weap_rec(0x0000_080B, "WeapChineseAssaultRifle", "Chinese Assault Rifle", 500, 125, 7.0, 11);
    let ammos = ammo_rec(0x0000_4240, "Ammo556mm", "5.56mm Round", 2, 0.0, &[]);
    let alchs = alch_rec(0x0001_51A3, "WaterPurified", "Purified Water", 20, 1.0);
    let notes = [
        note_rec(0x0003_3BC7, "SchematicsDartGunNote", "Schematics - Dart Gun"),
        note_rec(0x000C_33B0, "SchematicsDartGunNote10", "Schematics - Dart Gun"),
        note_rec(0x0003_3BCA, "SchematicsRailwayRifleNote", "Schematics - Railway Rifle"),
    ]
    .concat();
    let cells = [
        cell_rec(0x0000_3A2A, "MegatonCratersideSupply"),
        cell_rec(0x0002_107F, "RCHangar"),
        cell_rec(0x0002_4D6B, "UnderworldConcourse"),
        cell_rec(0x0001_7F34, "Tenpenny01"),
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &player_npc()),
        top(b"MISC", &miscs),
        top(b"WEAP", &weaps),
        top(b"AMMO", &ammos),
        top(b"ALCH", &alchs),
        top(b"NOTE", &notes),
        top(b"CELL", &cells),
    ]
    .concat()
}

fn synthetic_fnv_esm() -> Vec<u8> {
    let miscs = [
        misc_rec(0x0003_1944, "SpareParts", "Scrap Metal", 10, 1.0),
        misc_rec(0x0005_B6D0, "Wrench01", "Wrench", 5, 2.0),
        misc_rec(0x0002_210A, "WonderGlue", "Wonderglue", 5, 0.5),
        misc_rec(0x0013_B2B1, "ScrapElectronics", "Scrap Electronics", 15, 1.0),
        misc_rec(0x0013_B2B2, "DuctTape", "Duct Tape", 10, 0.5),
        misc_rec(0x0013_E444, "Case556mm", "5.56mm Case", 0, 0.01),
    ]
    .concat();
    let alchs = [
        alch_rec(0x0014_0A68, "NVRepairKit", "Weapon Repair Kit", 50, 1.0),
        alch_rec(0x0001_51A3, "PurifiedWater", "Purified Water", 20, 1.0),
        alch_rec(0x0015_3625, "HardcoreRation", "Campfire Ration", 25, 0.5),
    ]
    .concat();
    let amefs = [
        amef_rec(0x0016_0C68, "AmmoEffect556APDTReduction", "Dam. Thresh. Reduction", 2, 2, 15.0),
        amef_rec(0x0015_82E7, "AmmoEffectAPDamagePenalty", "Damage Penalty", 0, 1, 0.95),
    ]
    .concat();
    let ammos = [
        ammo_rec(0x0000_4240, "Ammo556mm", "5.56mm Round", 2, 0.03, &[]),
        ammo_rec(
            0x0014_0A9F,
            "Ammo556mmArmorPiercing",
            "5.56mm, Armor Piercing",
            4,
            0.03,
            &[0x0016_0C68, 0x0015_82E7],
        ),
    ]
    .concat();
    let flsts = flst_rec(
        0x0015_37EA,
        "AmmoList556mm",
        &[0x0000_4240, 0x0014_0A9F],
    );
    let rccts = [
        rcct_rec(0x0013_B2C1, "WorkbenchRecipes", "Workbench", false),
        rcct_rec(0x0013_B2C0, "CampfireRecipes", "Campfire", false),
        rcct_rec(0x0015_3621, "ReloadingBenchRecipes", "Reloading Bench", false),
        rcct_rec(0x0013_E44E, "AmmoSubRecipes", "Ammo", true),
    ]
    .concat();
    let rcpes = [
        // Workbench: Weapon Repair Kit (mix of FO3 native + FNV-only items)
        rcpe_rec(
            0x0014_0A67,
            "RecipeWeaponRepairKit",
            "Weapon Repair Kit",
            0x0013_B2C1,
            0,
            &[
                (0x0003_1944, 1), // SpareParts (native FO3!)
                (0x0013_B2B1, 1), // ScrapElectronics (projected)
                (0x0005_B6D0, 1), // Wrench01 (native FO3!)
                (0x0002_210A, 1), // WonderGlue (native FO3!)
                (0x0013_B2B2, 2), // DuctTape (projected)
            ],
            &[(0x0014_0A68, 1)], // NVRepairKit (projected)
        ),
        // Reloading Bench: 5.56mm AP
        rcpe_rec(
            0x0014_0A9E,
            "Recipe556mmAP",
            "5.56mm, Armor Piercing",
            0x0015_3621,
            0x0013_E44E,
            &[(0x0013_E444, 1)],
            &[(0x0014_0A9F, 1)],
        ),
        // Campfire: Ration using PurifiedWater (aliased to FO3 WaterPurified!)
        rcpe_rec(
            0x0015_3626,
            "RecipeCampfireRation",
            "Campfire Ration",
            0x0013_B2C0,
            0,
            &[(0x0001_51A3, 1)],
            &[(0x0015_3625, 1)],
        ),
    ]
    .concat();
    [
        tes4(),
        top(b"MISC", &miscs),
        top(b"ALCH", &alchs),
        top(b"AMEF", &amefs),
        top(b"AMMO", &ammos),
        top(b"FLST", &flsts),
        top(b"RCCT", &rccts),
        top(b"RCPE", &rcpes),
    ]
    .concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn build_fixture(master_name: &str, bytes: Vec<u8>) -> Fixture {
    let plugin = Plugin::parse(&bytes, master_name.into()).unwrap();
    let plugins = vec![plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let table_json: Json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let table = FunctionTable::load(&path).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &table_json, &refs);
    Fixture { data, forms, refs }
}

fn make_game<'a>(fix: &'a Fixture, dual_rules: Option<DualWastelandRules>) -> Game<'a> {
    let world = World::new(&fix.forms, &fix.refs, SimConfig::default());
    let cfg = GameConfig {
        dual_rules,
        ..Default::default()
    };
    Game::new(&fix.data, world, cfg)
}

fn temp_esm_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("nvf-w2c-{name}-{}.esm", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn fnv_reloading_and_campfire_recipes_bridge_to_fo3_native_ingredients() {
    let fnv_path = temp_esm_file("bridge", &synthetic_fnv_esm());
    let fix = build_fixture("Fallout3.esm", synthetic_fo3_esm());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let mut g = make_game(&fix, Some(rules));

    let report = mount_dual_crafting(&mut g, Some(&fnv_path));
    assert!(report.mounted);
    assert_eq!(report.bridged_categories, 4);
    assert_eq!(report.bridged_recipes, 3);
    assert_eq!(report.schematic_recipes, 7);
    assert!(report.projected_items >= 4);

    // Workbench, Campfire, and Reloading Bench categories are registered in overlay.
    assert_eq!(
        resolve_station_category_for(&g, CraftingStationKind::Workbench),
        Some(DC_WORKBENCH_RECIPES)
    );
    assert_eq!(
        resolve_station_category_for(&g, CraftingStationKind::Campfire),
        Some(DC_CAMPFIRE_RECIPES)
    );
    assert_eq!(
        resolve_station_category_for(&g, CraftingStationKind::ReloadingBench),
        Some(DC_RELOADING_BENCH_RECIPES)
    );
    assert!(g.data.recipe_category(DC_RELOADING_BENCH_RECIPES).is_some());

    // Weapon Repair Kit recipe remaps SpareParts / Wrench01 / WonderGlue directly to FO3 native IDs.
    let wb_recipes = g.data.recipes_in_category(DC_WORKBENCH_RECIPES);
    let wrk = wb_recipes
        .iter()
        .find(|r| r.edid.as_deref() == Some("RecipeWeaponRepairKit"))
        .expect("Weapon Repair Kit recipe should be bridged into DC Workbench");
    assert!(wrk.ingredients.iter().any(|&(id, _)| id == FormId(0x0003_1944))); // SpareParts
    assert!(wrk.ingredients.iter().any(|&(id, _)| id == FormId(0x0005_B6D0))); // Wrench01
    assert!(wrk.ingredients.iter().any(|&(id, _)| id == FormId(0x0002_210A))); // WonderGlue

    // Campfire ration remapped PurifiedWater -> FO3 native WaterPurified (0x0001_51A3).
    let cf_recipes = g.data.recipes_in_category(DC_CAMPFIRE_RECIPES);
    let ration = cf_recipes
        .iter()
        .find(|r| r.edid.as_deref() == Some("RecipeCampfireRation"))
        .expect("Campfire ration recipe should be bridged");
    assert_eq!(ration.ingredients, vec![(FormId(0x0001_51A3), 1)]);

    // Give the player the exact ingredients and verify crafting produces a usable NVRepairKit.
    for &(item, qty) in &wrk.ingredients {
        g.world.add_item(FormId::PLAYER_REF, item, qty).unwrap();
    }
    assert!(missing(
        wrk,
        1,
        |_| 0.0,
        |i| g.world.inspect_inventory(FormId::PLAYER_REF).map_or(0, |inv| inv.count(i) as i64)
    )
    .is_empty());
    let kit_fid = wrk.outputs[0].0;
    assert!(is_crafting_form(kit_fid.0));
    g.world.add_item(FormId::PLAYER_REF, kit_fid, 1).unwrap();
    assert!(g.is_weapon_repair_kit(kit_fid));

    // DC benches place cleanly and idempotently in loaded hub cells.
    let rivet_hangar = g.data.by_edid("RCHangar").unwrap();
    g.loaded_cells.insert(rivet_hangar);
    let placed = ensure_crafting_benches(&mut g, Some(rivet_hangar));
    assert_eq!(placed.len(), 2);
    assert!(placed.iter().any(|&id| is_dual_crafting_bench(id) == Some(CraftingStationKind::ReloadingBench)));
    assert!(placed.iter().any(|&id| is_dual_crafting_bench(id) == Some(CraftingStationKind::Campfire)));
    assert!(ensure_crafting_benches(&mut g, Some(rivet_hangar)).is_empty());

    let state = dual_crafting_data(&g).unwrap();
    assert!(state.station_models.contains(&(RELOADING_BENCH_BASE, RELOADING_BENCH_NIF)));
    assert!(state.station_models.contains(&(CAMPFIRE_BASE, CAMPFIRE_NIF)));

    let _ = std::fs::remove_file(&fnv_path);
}

#[test]
fn weapon_repair_kit_works_in_dc_on_equipped_fo3_weapon() {
    let fnv_path = temp_esm_file("wrk", &synthetic_fnv_esm());
    let fix = build_fixture("Fallout3.esm", synthetic_fo3_esm());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let mut g = make_game(&fix, Some(rules));
    mount_dual_crafting(&mut g, Some(&fnv_path));

    let kit_fid = g.data.resolve_edid_any("NVRepairKit").expect("projected NVRepairKit");
    assert!(g.is_weapon_repair_kit(kit_fid));

    let car_fid = FormId(0x0000_080B); // WeapChineseAssaultRifle
    g.world.add_item_at_condition(FormId::PLAYER_REF, car_fid, 1, Some(0.40)).unwrap();
    g.world.equip(FormId::PLAYER_REF, car_fid).unwrap();
    g.world.add_item(FormId::PLAYER_REF, kit_fid, 2).unwrap();
    let base_repair = fnv_game::functions::actor_value(&mut g, FormId::PLAYER_REF, fnv_game::actor_values::REPAIR).unwrap_or(0.0);
    g.player.skill_points.insert(fnv_game::actor_values::REPAIR, 50.0 - base_repair);
    let repair_now = fnv_game::functions::actor_value(&mut g, FormId::PLAYER_REF, fnv_game::actor_values::REPAIR).unwrap();
    assert!((repair_now - 50.0).abs() < 1e-6, "expected Repair 50, got {repair_now}");

    let (from, to) = g.apply_weapon_repair_kit(kit_fid, None).unwrap();
    assert!((from - 0.40).abs() < 1e-6);
    assert!((to - kit_condition(0.40, 50.0)).abs() < 1e-6);
    assert!((to - 0.60).abs() < 1e-6);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, kit_fid).unwrap(), 1);

    let _ = std::fs::remove_file(&fnv_path);
}

#[test]
fn fo3_schematics_carried_in_passport_appear_in_mojave_workbench_menu() {
    let fix = build_fixture("FalloutNV.esm", synthetic_fnv_esm());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let mut g = make_game(&fix, Some(rules));

    mount_dual_crafting(&mut g, None);
    assert!(unlocked_schematic_recipes(&g, MOJAVE_WORKBENCH_RECIPES).is_empty());

    let mut passport_schematics = BTreeMap::new();
    passport_schematics.insert("DartGun".to_string(), 2);
    passport_schematics.insert("RailwayRifle".to_string(), 3);
    passport_schematics.insert("BottlecapMine".to_string(), 3);
    apply_fo3_schematics(&mut g, &passport_schematics);

    let unlocked = unlocked_schematic_recipes(&g, MOJAVE_WORKBENCH_RECIPES);
    assert_eq!(unlocked.len(), 3);
    assert!(unlocked.iter().any(|r| r.edid.as_deref() == Some("DualSchematicDartGun")));
    assert!(unlocked.iter().any(|r| r.edid.as_deref() == Some("DualSchematicRailwayRifle")));
    assert!(unlocked.iter().any(|r| r.edid.as_deref() == Some("DualSchematicBottlecapMine")));

    // Capture round-trips cleanly back into passport format.
    let captured = capture_fo3_schematics(&g);
    assert_eq!(captured.get("DartGun"), Some(&2));
    assert_eq!(captured.get("RailwayRifle"), Some(&3));

    // Condition scaling matches SchematicsWorkbenchScript v1/v2/v3 bonus (+10%/+20%).
    assert!((schematic_output_condition(50.0, 1) - 0.50).abs() < 1e-6);
    assert!((schematic_output_condition(50.0, 2) - 0.55).abs() < 1e-6);
    assert!((schematic_output_condition(50.0, 3) - 0.60).abs() < 1e-6);
    assert!((schematic_output_condition(95.0, 3) - 1.00).abs() < 1e-6);
    assert_eq!(schematic_output_condition(50.0, 0), 0.0);

    // Explosive schematics scale batch count by tier.
    assert_eq!(schematic_output_count("BottlecapMine", 3), 3);
    assert_eq!(schematic_output_count("DartGun", 3), 1);
}

#[test]
fn ammo_type_variant_ap_reduces_dt_in_dc() {
    let fnv_path = temp_esm_file("ap", &synthetic_fnv_esm());
    let fix = build_fixture("Fallout3.esm", synthetic_fo3_esm());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let mut g = make_game(&fix, Some(rules));
    mount_dual_crafting(&mut g, Some(&fnv_path));

    let state = dual_crafting_data(&g).unwrap();
    let ap_def = state
        .ammo_defs
        .iter()
        .find(|a| a.edid.as_deref() == Some("Ammo556mmArmorPiercing"))
        .expect("5.56mm AP should be projected into DC");
    assert!(is_crafting_form(ap_def.form.0));

    // Find DT Mod (effect_type == 2) Subtract (operation == 2) = 15.0.
    let dt_effect = ap_def
        .effects
        .iter()
        .filter_map(|ef| state.ammo_effects.iter().find(|e| e.form == *ef))
        .find(|e| e.effect_type == 2 && e.operation == 2)
        .expect("AP ammo must retain DT-reduction AMEF");
    assert!((dt_effect.value - 15.0).abs() < 1e-6);
    let target_dt = 20.0f32;
    let effective_dt = (target_dt - dt_effect.value).max(0.0);
    assert!((effective_dt - 5.0).abs() < 1e-6);

    // AmmoList556mm bridges to base FO3 ammo EDID "ammo556mm" with both standard & AP rounds.
    let list_fid = *state
        .fo3_weapon_ammo_lists
        .get("ammo556mm")
        .expect("AmmoList556mm should map to FO3 ammo556mm");
    let members = state.ammo_lists.get(&list_fid).unwrap();
    assert_eq!(members, &[FormId(0x0000_4240), ap_def.form]);

    let _ = std::fs::remove_file(&fnv_path);
}

#[test]
fn single_game_fo3_and_fnv_inject_zero_recipes_and_benches() {
    let fnv_path = temp_esm_file("single", &synthetic_fnv_esm());

    // Single-game Fallout 3 (dual_rules == None)
    let fo3_fix = build_fixture("Fallout3.esm", synthetic_fo3_esm());
    let mut fo3 = make_game(&fo3_fix, None);
    let r3 = mount_dual_crafting(&mut fo3, Some(&fnv_path));
    assert!(!r3.mounted);
    assert_eq!(r3.bridged_recipes, 0);
    assert_eq!(fo3.data.total_recipes_len(), 0);
    assert_eq!(fo3.data.total_recipe_categories_len(), 0);
    assert!(ensure_crafting_benches(&mut fo3, None).is_empty());

    // Single-game Fallout: New Vegas (dual_rules == None)
    let fnv_fix = build_fixture("FalloutNV.esm", synthetic_fnv_esm());
    let mut fnv = make_game(&fnv_fix, None);
    let rnv = mount_dual_crafting(&mut fnv, None);
    assert!(!rnv.mounted);
    assert_eq!(rnv.schematic_recipes, 0);
    assert!(dual_crafting_data(&fnv).is_none());

    // Dual mode with unified_crafting = false also injects nothing.
    let mut rules_off = DualWastelandRules::for_ruleset(DualRuleset::Native);
    rules_off.unified_crafting = false;
    let mut fo3_off = make_game(&fo3_fix, Some(rules_off));
    assert!(!mount_dual_crafting(&mut fo3_off, Some(&fnv_path)).mounted);
    assert!(ensure_crafting_benches(&mut fo3_off, None).is_empty());

    let _ = std::fs::remove_file(&fnv_path);
}

#[test]
fn crafting_formids_stay_inside_reserved_subwindow() {
    let fnv_path = temp_esm_file("bounds", &synthetic_fnv_esm());
    let fix = build_fixture("Fallout3.esm", synthetic_fo3_esm());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let mut g = make_game(&fix, Some(rules));
    mount_dual_crafting(&mut g, Some(&fnv_path));

    for fid in [
        DC_WORKBENCH_RECIPES,
        DC_CAMPFIRE_RECIPES,
        DC_RELOADING_BENCH_RECIPES,
        RELOADING_BENCH_BASE,
        CAMPFIRE_BASE,
        WORKBENCH_BASE,
    ] {
        assert!(is_crafting_form(fid.0), "{fid} outside CRAFTING_FORM window");
        assert!(fid.0 >= CRAFTING_FORM_START && fid.0 < CRAFTING_FORM_END);
    }

    let state = dual_crafting_data(&g).unwrap();
    for &fid in state.categories.values() {
        assert!(is_crafting_form(fid.0));
    }
    for &fid in state.schematic_recipes.values() {
        assert!(is_crafting_form(fid.0));
    }
    assert_eq!(state.schematic_recipes.len(), FO3_SCHEMATICS.len());
    for ef in &state.ammo_effects {
        assert!(is_crafting_form(ef.form.0));
    }
    for ad in &state.ammo_defs {
        assert!(is_crafting_form(ad.form.0));
    }
    for &flst in state.ammo_lists.keys() {
        assert!(is_crafting_form(flst.0));
    }
    for station in DC_STATIONS {
        assert!(is_crafting_form(station.base.0));
        assert!(station.ref_id.is_dynamic());
        assert!(station.ref_id.0 >= PLACED_BENCH_REF_START && station.ref_id.0 < PLACED_BENCH_REF_END);
        assert!(!is_cross_game_companion_ref(station.ref_id.0));
        assert_eq!(
            resolve_station_category(station.kind),
            match station.kind {
                CraftingStationKind::Workbench => DC_WORKBENCH_RECIPES,
                CraftingStationKind::Campfire => DC_CAMPFIRE_RECIPES,
                CraftingStationKind::ReloadingBench => DC_RELOADING_BENCH_RECIPES,
            }
        );
    }

    let _ = std::fs::remove_file(&fnv_path);
}

#[test]
fn real_fnv_esm_targeted_crafting_scan_smoke() {
    let Some(dir) = nvf_test_data::data_dir() else {
        return;
    };
    let fnv_esm = dir.join("FalloutNV.esm");
    if !fnv_esm.exists() {
        return;
    }
    let fix = build_fixture("Fallout3.esm", synthetic_fo3_esm());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let mut g = make_game(&fix, Some(rules));

    let report = mount_dual_crafting(&mut g, Some(&fnv_esm));
    assert!(report.mounted);
    assert_eq!(report.bridged_categories, 10, "expected 10 FNV RCCT categories");
    assert!(report.bridged_recipes >= 100, "expected ~105 FNV RCPE recipes, got {}", report.bridged_recipes);
    assert_eq!(report.schematic_recipes, 7);
    assert!(report.bridged_ammo_lists >= 18, "expected ~20 AmmoList* FLSTs, got {}", report.bridged_ammo_lists);
    assert!(g.data.resolve_edid_any("NVRepairKit").is_some());
    assert!(g.data.resolve_edid_any("Ammo556mmArmorPiercing").is_some());
    println!("real FalloutNV.esm scan report: {report:?}");
}
