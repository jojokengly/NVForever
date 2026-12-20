//! Hermetic Native TTW Wave 2 deep cross-wasteland companion parity tests (`W2-B`).

mod common;

use common::{group, record, sub, tes4, top, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{ACTION_POINTS, CARRY_WEIGHT, DAMAGE_RESISTANCE, PERCEPTION, RAD_RESISTANCE};
use fnv_game::companion_wheel::Command;
use fnv_game::dual_companions::{
    can_recruit_companion_form, can_recruit_in_dual_mode, classify_companion_actor,
    classify_companion_edid, companion_slot_usage, dismiss_companion_to,
    dual_dismissed_path, dual_energy_resistance_bonus, has_scribe_assistant, has_whiskey_rose,
    read_dismissed_companions, rehire_dismissed_companion, spawn_dismissed_in_cell,
    sync_dual_companion_perks, write_dismissed_companions, CompanionSlotClass, DismissDestination,
    DismissedCompanionRecord, COMPANION_PERKS, PERK_ARCADE_MIRROR, PERK_BOONE_MIRROR,
    PERK_BUTCH, PERK_CASS_MIRROR, PERK_CHARON, PERK_CLOVER, PERK_CROSS, PERK_DOGMEAT,
    PERK_EDE_MIRROR, PERK_FAWKES, PERK_JERICHO, PERK_LILY_MIRROR, PERK_RAUL_MIRROR,
    PERK_REX_MIRROR, PERK_RL3, PERK_VERONICA_MIRROR,
};
use fnv_game::dual_wasteland::{apply_passport, export_passport, PortableModelInfo};
use fnv_game::functions::actor_value;
use fnv_game::game::{Game, GameConfig};
use fnv_game::perks::{
    ACTION_POINT_COST, CALCULATE_GUN_SPREAD, CALCULATE_MY_CRITICAL_HIT_CHANCE,
    CALCULATE_MY_CRITICAL_HIT_DAMAGE, CALCULATE_WEAPON_DAMAGE, GET_MAX_CARRY_WEIGHT,
    HAS_IMPROVED_DETECTION, HAS_IMPROVED_ITEM_DETECTION, HAS_IMPROVED_SPOTTING,
    MODIFY_DAMAGE_THRESHOLD_DEFENDER, MODIFY_ITEM_DAMAGE, MODIFY_RECOVERED_HEALTH, RELOAD_SPEED,
};
use fnv_game::GameData;
use fnv_install::{DualRuleset, DualWastelandRules, EngineHome, GameKind};
use fnv_save::{
    dual_returning_path, write_returning_companions, ReturningCompanion, RPG_FORM_END,
    RPG_FORM_START,
};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

fn npc_rec(fid: u32, edid: &str, name: &str) -> Vec<u8> {
    let data = [150i32.to_le_bytes().to_vec(), vec![5; 7]].concat();
    record(
        b"NPC_",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn crea_rec(fid: u32, edid: &str, name: &str) -> Vec<u8> {
    let mut data = vec![0u8; 44];
    data[0] = 0; // creature type
    data[1..3].copy_from_slice(&10u16.to_le_bytes()); // level
    data[6..8].copy_from_slice(&200u16.to_le_bytes()); // health
    record(
        b"CREA",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn cell_rec(fid: u32, edid: &str) -> Vec<u8> {
    record(b"CELL", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", vec![1])])
}

fn achr_rec(fid: u32, base: u32) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..6 {
        data.extend_from_slice(&0f32.to_le_bytes());
    }
    record(
        b"ACHR",
        0,
        fid,
        &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)],
    )
}

fn acre_rec(fid: u32, base: u32) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..6 {
        data.extend_from_slice(&0f32.to_le_bytes());
    }
    record(
        b"ACRE",
        0,
        fid,
        &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)],
    )
}

fn weap_rec(fid: u32, edid: &str, name: &str, value: i32, health: i32, weight: f32, dmg: i16) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(&health.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    data.extend_from_slice(&dmg.to_le_bytes());
    data.push(12);
    record(
        b"WEAP",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn alch_stimpak(fid: u32) -> Vec<u8> {
    record(
        b"ALCH",
        0,
        fid,
        &[
            sub(b"EDID", z("Stimpak")),
            sub(b"FULL", z("Stimpak")),
            sub(b"DATA", 0.0f32.to_le_bytes().to_vec()),
            sub(b"ETYP", 11u32.to_le_bytes().to_vec()),
        ],
    )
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

const FO3_FAWKES_REF: FormId = FormId(0x0010_0001);
const FO3_CHARON_REF: FormId = FormId(0x0010_0002);
const FO3_DOGMEAT_REF: FormId = FormId(0x0010_0003);
const FO3_CLOVER_REF: FormId = FormId(0x0010_0004);
const FO3_JERICHO_REF: FormId = FormId(0x0010_0005);
const FO3_CROSS_REF: FormId = FormId(0x0010_0006);
const FO3_RL3_REF: FormId = FormId(0x0010_0007);
const FO3_BUTCH_REF: FormId = FormId(0x0010_0008);

const FNV_BOONE_REF: FormId = FormId(0x0020_0001);
const FNV_EDE_REF: FormId = FormId(0x0020_0002);
const FNV_VERONICA_REF: FormId = FormId(0x0020_0003);
const FNV_CASS_REF: FormId = FormId(0x0020_0004);
const FNV_ARCADE_REF: FormId = FormId(0x0020_0005);
const FNV_RAUL_REF: FormId = FormId(0x0020_0006);
const FNV_LILY_REF: FormId = FormId(0x0020_0007);
const FNV_REX_REF: FormId = FormId(0x0020_0008);

const FO3_RIFLE: FormId = FormId(0x0000_080B);
const STIMPAK: FormId = FormId(0x0001_5169);

fn fo3_bytes() -> Vec<u8> {
    let npcs = [
        npc_rec(0x0000_0007, "Player", "Player"),
        npc_rec(0x0001_56F6, "Charon", "Charon"),
        npc_rec(0x0001_56A2, "Clover", "Clover"),
        npc_rec(0x0000_0A71, "Jericho", "Jericho"),
        npc_rec(0x0001_56E5, "StarPaladinCross", "Star Paladin Cross"),
        npc_rec(0x0002_7F65, "Butch", "Butch"),
    ]
    .concat();
    let creas = [
        crea_rec(0x0003_D34E, "MQ08Fawkes", "Fawkes"),
        crea_rec(0x0006_A772, "FFEU255Dogmeat", "Dogmeat"),
        crea_rec(0x0009_426E, "RL3Follower", "Sergeant RL-3"),
    ]
    .concat();
    let children = [
        achr_rec(FO3_CHARON_REF.0, 0x0001_56F6),
        achr_rec(FO3_CLOVER_REF.0, 0x0001_56A2),
        achr_rec(FO3_JERICHO_REF.0, 0x0000_0A71),
        achr_rec(FO3_CROSS_REF.0, 0x0001_56E5),
        achr_rec(FO3_BUTCH_REF.0, 0x0002_7F65),
        acre_rec(FO3_FAWKES_REF.0, 0x0003_D34E),
        acre_rec(FO3_DOGMEAT_REF.0, 0x0006_A772),
        acre_rec(FO3_RL3_REF.0, 0x0009_426E),
    ]
    .concat();
    let persistent = group(0x0002_0001u32.to_le_bytes(), 8, &children);
    let cell_children = group(0x0002_0001u32.to_le_bytes(), 6, &persistent);
    let cells = [
        cell_rec(0x0001_51E3, "MegatonPlayerHouse"),
        cell_rec(0x0001_70E7, "Tenpenny03Player"),
        cell_rec(0x0002_0001, "Underworld"),
        cell_children,
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &npcs),
        top(b"CREA", &creas),
        top(b"WEAP", &weap_rec(FO3_RIFLE.0, "WeapChineseAssaultRifle", "Chinese Assault Rifle", 500, 125, 7.0, 11)),
        top(b"ALCH", &alch_stimpak(STIMPAK.0)),
        top(b"CELL", &cells),
    ]
    .concat()
}

fn fnv_bytes() -> Vec<u8> {
    let npcs = [
        npc_rec(0x0000_0007, "Player", "Player"),
        npc_rec(0x0009_2BD2, "CraigBoone", "Boone"),
        npc_rec(0x000E_32AA, "Veronica", "Veronica"),
        npc_rec(0x0013_3FDD, "RoseofSharonCassidy", "Cass"),
        npc_rec(0x0010_C767, "VFSArcadeGannon", "Arcade Gannon"),
        npc_rec(0x000E_60EF, "RaulTejada", "Raul"),
    ]
    .concat();
    let creas = [
        crea_rec(0x0010_C769, "NVCompanionEdE", "ED-E"),
        crea_rec(0x0013_D834, "Lily", "Lily"),
        crea_rec(0x0011_8E71, "Rex", "Rex"),
    ]
    .concat();
    let children = [
        achr_rec(FNV_BOONE_REF.0, 0x0009_2BD2),
        achr_rec(FNV_VERONICA_REF.0, 0x000E_32AA),
        achr_rec(FNV_CASS_REF.0, 0x0013_3FDD),
        achr_rec(FNV_ARCADE_REF.0, 0x0010_C767),
        achr_rec(FNV_RAUL_REF.0, 0x000E_60EF),
        acre_rec(FNV_EDE_REF.0, 0x0010_C769),
        acre_rec(FNV_LILY_REF.0, 0x0013_D834),
        acre_rec(FNV_REX_REF.0, 0x0011_8E71),
    ]
    .concat();
    let persistent = group(0x0020_0100u32.to_le_bytes(), 8, &children);
    let cell_children = group(0x0020_0100u32.to_le_bytes(), 6, &persistent);
    let cells = [
        cell_rec(0x0010_F23C, "Lucky38SuiteFloor22"),
        cell_rec(0x0020_0100, "NovacMotel"),
        cell_children,
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &npcs),
        top(b"CREA", &creas),
        top(b"WEAP", &weap_rec(0x0008_0001, "WeapNVHuntingRifle", "Hunting Rifle", 200, 100, 6.0, 26)),
        top(b"ALCH", &alch_stimpak(STIMPAK.0)),
        top(b"CELL", &cells),
    ]
    .concat()
}

fn dual_cfg(ruleset: DualRuleset) -> GameConfig {
    GameConfig {
        unified_fnv_rules: ruleset == DualRuleset::UnifiedFnv,
        dual_rules: Some(DualWastelandRules::for_ruleset(ruleset)),
        ..GameConfig::default()
    }
}

fn hire(g: &mut Game, actor: FormId) {
    let e = g.extra.entry(actor).or_default();
    e.teammate = true;
    e.dead = false;
}

fn dismiss_raw(g: &mut Game, actor: FormId) {
    g.extra.entry(actor).or_default().teammate = false;
}

#[test]
fn companion_perk_ids_live_inside_rpg_window_and_are_unique() {
    let mut seen = std::collections::BTreeSet::new();
    for spec in &COMPANION_PERKS {
        assert!(
            spec.perk_id.0 >= RPG_FORM_START && spec.perk_id.0 < RPG_FORM_END,
            "{} perk {:?} outside RPG window",
            spec.perk_edid,
            spec.perk_id
        );
        assert!(seen.insert(spec.perk_id), "duplicate perk ID {:?}", spec.perk_id);
    }
    assert_eq!(seen.len(), 16);
}

#[test]
fn all_eight_fo3_companion_perks_grant_apply_and_revoke_idempotently() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut g = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    let p = FormId::PLAYER_REF;

    let base_rad = actor_value(&mut g, p, RAD_RESISTANCE).unwrap();
    let base_per = actor_value(&mut g, p, PERCEPTION).unwrap();
    let base_dr = actor_value(&mut g, p, DAMAGE_RESISTANCE).unwrap();
    let base_ap = actor_value(&mut g, p, ACTION_POINTS).unwrap();
    let base_carry = g.entry_point(p, GET_MAX_CARRY_WEIGHT, 200.0).0;

    // 1. Fawkes: +25 Rad Resist & +15 Max Carry Weight
    hire(&mut g, FO3_FAWKES_REF);
    sync_dual_companion_perks(&mut g);
    sync_dual_companion_perks(&mut g); // idempotent!
    assert!(g.player.perks.contains_key(&PERK_FAWKES));
    assert!((actor_value(&mut g, p, RAD_RESISTANCE).unwrap() - (base_rad + 25.0)).abs() < 1e-6);
    assert!((g.entry_point(p, GET_MAX_CARRY_WEIGHT, 200.0).0 - (base_carry + 15.0)).abs() < 1e-6);
    dismiss_raw(&mut g, FO3_FAWKES_REF);
    sync_dual_companion_perks(&mut g);
    assert!(!g.player.perks.contains_key(&PERK_FAWKES));
    assert!((actor_value(&mut g, p, RAD_RESISTANCE).unwrap() - base_rad).abs() < 1e-6);
    assert!((g.entry_point(p, GET_MAX_CARRY_WEIGHT, 200.0).0 - base_carry).abs() < 1e-6);

    // 2. Charon: +10% Weapon Damage & -15% Spread
    hire(&mut g, FO3_CHARON_REF);
    sync_dual_companion_perks(&mut g);
    assert!(g.player.perks.contains_key(&PERK_CHARON));
    assert!((g.entry_point(p, CALCULATE_WEAPON_DAMAGE, 100.0).0 - 110.0).abs() < 1e-3);
    assert!((g.entry_point(p, CALCULATE_GUN_SPREAD, 1.0).0 - 0.85).abs() < 1e-3);
    dismiss_raw(&mut g, FO3_CHARON_REF);

    // 3. Dogmeat: +1 Perception & +5% Crit Chance
    hire(&mut g, FO3_DOGMEAT_REF);
    sync_dual_companion_perks(&mut g);
    assert!(g.player.perks.contains_key(&PERK_DOGMEAT));
    assert!((actor_value(&mut g, p, PERCEPTION).unwrap() - (base_per + 1.0)).abs() < 1e-6);
    assert!((g.entry_point(p, CALCULATE_MY_CRITICAL_HIT_CHANCE, 10.0).0 - 15.0).abs() < 1e-3);
    dismiss_raw(&mut g, FO3_DOGMEAT_REF);
    sync_dual_companion_perks(&mut g);
    assert!((actor_value(&mut g, p, PERCEPTION).unwrap() - base_per).abs() < 1e-6);

    // 4. Clover: +5% Crit Chance & +15% Damage
    hire(&mut g, FO3_CLOVER_REF);
    sync_dual_companion_perks(&mut g);
    assert!(g.player.perks.contains_key(&PERK_CLOVER));
    assert!((g.entry_point(p, CALCULATE_MY_CRITICAL_HIT_CHANCE, 10.0).0 - 15.0).abs() < 1e-3);
    assert!((g.entry_point(p, CALCULATE_WEAPON_DAMAGE, 100.0).0 - 115.0).abs() < 1e-3);
    dismiss_raw(&mut g, FO3_CLOVER_REF);

    // 5. Jericho: +10% Damage & +15% Reload Speed
    hire(&mut g, FO3_JERICHO_REF);
    sync_dual_companion_perks(&mut g);
    assert!(g.player.perks.contains_key(&PERK_JERICHO));
    assert!((g.entry_point(p, CALCULATE_WEAPON_DAMAGE, 100.0).0 - 110.0).abs() < 1e-3);
    assert!((g.entry_point(p, RELOAD_SPEED, 1.0).0 - 1.15).abs() < 1e-3);
    dismiss_raw(&mut g, FO3_JERICHO_REF);

    // 6. Star Paladin Cross: +2 DT, +5 DR, +15% Energy Resistance
    hire(&mut g, FO3_CROSS_REF);
    sync_dual_companion_perks(&mut g);
    assert!(g.player.perks.contains_key(&PERK_CROSS));
    assert!((g.entry_point(p, MODIFY_DAMAGE_THRESHOLD_DEFENDER, 10.0).0 - 12.0).abs() < 1e-3);
    assert!((actor_value(&mut g, p, DAMAGE_RESISTANCE).unwrap() - (base_dr + 5.0)).abs() < 1e-6);
    assert!((dual_energy_resistance_bonus(&g) - 15.0).abs() < 1e-6);
    dismiss_raw(&mut g, FO3_CROSS_REF);
    sync_dual_companion_perks(&mut g);
    assert!((actor_value(&mut g, p, DAMAGE_RESISTANCE).unwrap() - base_dr).abs() < 1e-6);
    assert_eq!(dual_energy_resistance_bonus(&g), 0.0);

    // 7. Sergeant RL-3: +10% Damage & -20% AP Cost
    hire(&mut g, FO3_RL3_REF);
    sync_dual_companion_perks(&mut g);
    assert!(g.player.perks.contains_key(&PERK_RL3));
    assert!((g.entry_point(p, CALCULATE_WEAPON_DAMAGE, 100.0).0 - 110.0).abs() < 1e-3);
    assert!((g.entry_point(p, ACTION_POINT_COST, 25.0).0 - 20.0).abs() < 1e-3);
    dismiss_raw(&mut g, FO3_RL3_REF);

    // 8. Butch: +10 Max AP & +15% Crit Damage
    hire(&mut g, FO3_BUTCH_REF);
    sync_dual_companion_perks(&mut g);
    assert!(g.player.perks.contains_key(&PERK_BUTCH));
    assert!((actor_value(&mut g, p, ACTION_POINTS).unwrap() - (base_ap + 10.0)).abs() < 1e-6);
    assert!((g.entry_point(p, CALCULATE_MY_CRITICAL_HIT_DAMAGE, 100.0).0 - 115.0).abs() < 1e-3);

    // Marking teammate dead revokes perk cleanly.
    g.extra.entry(FO3_BUTCH_REF).or_default().dead = true;
    sync_dual_companion_perks(&mut g);
    assert!(!g.player.perks.contains_key(&PERK_BUTCH));
    assert!((actor_value(&mut g, p, ACTION_POINTS).unwrap() - base_ap).abs() < 1e-6);
    assert!(actor_value(&mut g, p, CARRY_WEIGHT).unwrap() > 0.0);
}

#[test]
fn sync_dual_companion_perks_is_noop_outside_dual_or_when_disabled() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut single = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    hire(&mut single, FO3_FAWKES_REF);
    sync_dual_companion_perks(&mut single);
    assert!(single.player.perks.is_empty());

    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.companion_perks_both_wastes = false;
    let mut off = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        GameConfig {
            unified_fnv_rules: true,
            dual_rules: Some(rules),
            ..GameConfig::default()
        },
    );
    hire(&mut off, FO3_FAWKES_REF);
    sync_dual_companion_perks(&mut off);
    assert!(off.player.perks.is_empty());
}

#[test]
fn all_eight_fnv_companion_perks_remain_active_when_projected_into_dc() {
    let fnv_fx = build_fixture("FalloutNV.esm", fnv_bytes());
    let fo3_fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut fnv_g = Game::new(
        &fnv_fx.data,
        World::new(&fnv_fx.forms, &fnv_fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    for mate in [
        FNV_BOONE_REF,
        FNV_EDE_REF,
        FNV_VERONICA_REF,
        FNV_CASS_REF,
        FNV_ARCADE_REF,
        FNV_RAUL_REF,
        FNV_LILY_REF,
        FNV_REX_REF,
    ] {
        hire(&mut fnv_g, mate);
    }

    let passport = export_passport(
        &mut fnv_g,
        "dw-fnv-perks",
        GameKind::Fallout3,
        DualRuleset::UnifiedFnv,
        100.0,
        14.0,
        &[],
        &[],
        |_| PortableModelInfo::default(),
    );
    assert_eq!(passport.companions.len(), 8);

    let mut fo3_g = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    let _ = apply_passport(&mut fo3_g, &passport, &[], &[]);
    sync_dual_companion_perks(&mut fo3_g);

    let p = FormId::PLAYER_REF;
    for perk in [
        PERK_BOONE_MIRROR,
        PERK_EDE_MIRROR,
        PERK_VERONICA_MIRROR,
        PERK_CASS_MIRROR,
        PERK_ARCADE_MIRROR,
        PERK_RAUL_MIRROR,
        PERK_LILY_MIRROR,
        PERK_REX_MIRROR,
    ] {
        assert!(fo3_g.player.perks.contains_key(&perk), "missing mirrored perk {perk:?}");
    }
    assert_eq!(fo3_g.entry_point(p, HAS_IMPROVED_SPOTTING, 0.0).0, 1.0);
    assert_eq!(fo3_g.entry_point(p, HAS_IMPROVED_DETECTION, 0.0).0, 1.0);
    assert_eq!(fo3_g.entry_point(p, HAS_IMPROVED_ITEM_DETECTION, 0.0).0, 1.0);
    assert!((fo3_g.entry_point(p, MODIFY_RECOVERED_HEALTH, 100.0).0 - 120.0).abs() < 1e-3);
    assert!((fo3_g.entry_point(p, MODIFY_ITEM_DAMAGE, 100.0).0 - 50.0).abs() < 1e-3);
    assert!((fo3_g.entry_point(p, CALCULATE_MY_CRITICAL_HIT_DAMAGE, 100.0).0 - 110.0).abs() < 1e-3);
    assert!(has_scribe_assistant(&fo3_g));
    assert!(has_whiskey_rose(&fo3_g));
}

#[test]
fn companion_wheel_gated_in_dc_and_all_commands_work_without_vnpc_followers() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());

    // Single-game FO3 stays disabled.
    let mut single = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    hire(&mut single, FO3_CHARON_REF);
    assert!(!single.has_companion_wheel(FO3_CHARON_REF));
    assert_eq!(single.companion_nerve(FO3_CHARON_REF), 0.0);

    // Dual-mode FO3 with companion_wheel_in_dc == false stays disabled.
    let mut dual_off = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::Native),
    );
    hire(&mut dual_off, FO3_CHARON_REF);
    assert!(!dual_off.has_companion_wheel(FO3_CHARON_REF));
    assert_eq!(dual_off.companion_nerve(FO3_CHARON_REF), 0.0);

    // Dual-mode FO3 with companion_wheel_in_dc == true enables wheel + Nerve + all 8 commands.
    let mut dual_on = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    hire(&mut dual_on, FO3_CHARON_REF);
    assert!(dual_on.has_companion_wheel(FO3_CHARON_REF));
    assert!(dual_on.companion_nerve(FO3_CHARON_REF) > 0.0);

    // Give player a Stimpak and damage Charon so UseStimpak is enabled.
    let _ = dual_on.world.add_item(FormId::PLAYER_REF, STIMPAK, 2);
    dual_on.extra.entry(FO3_CHARON_REF).or_default().av_damage.insert(16, 40.0);

    assert!(dual_on.open_companion_wheel(FO3_CHARON_REF));
    let buttons = dual_on.wheel_buttons(FO3_CHARON_REF);
    assert_eq!(buttons.len(), 8);
    assert!(buttons.iter().all(|b| b.enabled), "all 8 buttons enabled without VNPCFollowers");

    // 1. Stay/Follow toggles dual_wheel_states.waiting and told_to_wait.
    assert!(dual_on.wheel_command(Command::StayFollow).is_ok());
    assert!(dual_on.companions.dual_wheel_states[&FO3_CHARON_REF].waiting);
    assert!(dual_on.told_to_wait(FO3_CHARON_REF));
    assert!(dual_on.wheel_command(Command::StayFollow).is_ok());
    assert!(!dual_on.companions.dual_wheel_states[&FO3_CHARON_REF].waiting);

    // 2. Aggressive/Passive toggles state and is_passive_teammate.
    assert!(dual_on.is_passive_teammate(FO3_CHARON_REF));
    assert!(dual_on.wheel_command(Command::AggressivePassive).is_ok());
    assert!(!dual_on.is_passive_teammate(FO3_CHARON_REF));

    // 3. Near/Far
    assert!(dual_on.wheel_command(Command::NearFar).is_ok());
    assert!(dual_on.companions.dual_wheel_states[&FO3_CHARON_REF].following_long);

    // 4. Ranged/Melee
    assert!(dual_on.wheel_command(Command::RangedMelee).is_ok());
    assert!(dual_on.companions.dual_wheel_states[&FO3_CHARON_REF].ranged);

    // 5. BackUp
    assert!(dual_on.wheel_command(Command::BackUp).is_ok());
    assert!(dual_on.take_back_up(FO3_CHARON_REF).is_some());

    // 6. UseStimpak consumes 1 Stimpak.
    assert!(dual_on.wheel_command(Command::UseStimpak).is_ok());
    assert_eq!(dual_on.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().count(STIMPAK), 1);

    // 7. OpenInventory pushes companion container.
    assert!(dual_on.wheel_command(Command::OpenInventory).is_ok());
    assert_eq!(dual_on.teammate_containers, vec![FO3_CHARON_REF]);

    // 8. Talk closes the wheel cleanly (foreign proxy ref succeeds with FormId(0) even without topics).
    let foreign_ref = FormId(fnv_save::CROSS_GAME_COMPANION_REF_BASE);
    hire(&mut dual_on, foreign_ref);
    assert!(dual_on.close_companion_wheel());
    assert!(dual_on.open_companion_wheel(foreign_ref));
    let talk_res = dual_on.wheel_command(Command::Talk);
    assert!(talk_res.is_ok());
    assert!(dual_on.wheel_companion().is_none());
}

#[test]
fn dismissal_routing_persists_and_spawns_boone_at_megaton_and_charon_at_lucky38() {
    let dir = std::env::temp_dir().join(format!("nvf-ttw-dismiss-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = EngineHome::new(&dir);
    let pid = "dw-dismiss-01";
    let dismissed_path = dual_dismissed_path(&home, pid).unwrap();

    // Backwards-compatibility: reading absent dismissed_companions.json loads returning_companions.json.
    let legacy_path = dual_returning_path(&home, pid).unwrap();
    write_returning_companions(
        &legacy_path,
        &[ReturningCompanion {
            origin: GameKind::Fallout3,
            origin_ref_id: FO3_CHARON_REF.0,
            name: "Charon".into(),
            home_cell_edid: Some("Underworld".into()),
            home_pos: Some([1.0, 2.0, 3.0]),
            items: Vec::new(),
        }],
    )
    .unwrap();
    let legacy_loaded = read_dismissed_companions(&dismissed_path).unwrap();
    assert_eq!(legacy_loaded.len(), 1);
    assert_eq!(legacy_loaded[0].destination, DismissDestination::OriginalHome);

    let fo3_fx = build_fixture("Fallout3.esm", fo3_bytes());
    let fnv_fx = build_fixture("FalloutNV.esm", fnv_bytes());

    // Dismiss Charon (from FO3) to Lucky38Suite with his Chinese Assault Rifle intact.
    let mut fo3_g = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    hire(&mut fo3_g, FO3_CHARON_REF);
    let _ = fo3_g.world.add_item(FO3_CHARON_REF, FO3_RIFLE, 1);
    let charon_rec = dismiss_companion_to(
        &mut fo3_g,
        FO3_CHARON_REF,
        GameKind::Fallout3,
        FO3_CHARON_REF.0,
        DismissDestination::Lucky38Suite,
        &[],
        |_| PortableModelInfo::default(),
    )
    .unwrap();
    assert!(!fo3_g.is_teammate(FO3_CHARON_REF));
    assert_eq!(charon_rec.companion.items.len(), 1);

    // Dismiss Boone (from FNV) to MegatonHouse with his Hunting Rifle intact.
    let mut fnv_g = Game::new(
        &fnv_fx.data,
        World::new(&fnv_fx.forms, &fnv_fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    hire(&mut fnv_g, FNV_BOONE_REF);
    let _ = fnv_g.world.add_item(FNV_BOONE_REF, FormId(0x0008_0001), 1);
    let boone_rec = dismiss_companion_to(
        &mut fnv_g,
        FNV_BOONE_REF,
        GameKind::FalloutNV,
        FNV_BOONE_REF.0,
        DismissDestination::MegatonHouse,
        &[],
        |_| PortableModelInfo::default(),
    )
    .unwrap();
    assert!(!fnv_g.is_teammate(FNV_BOONE_REF));
    assert_eq!(boone_rec.companion.items.len(), 1);

    // Persist both records to dismissed_companions.json and read back.
    let records: Vec<DismissedCompanionRecord> = vec![charon_rec, boone_rec];
    write_dismissed_companions(&dismissed_path, &records).unwrap();
    let loaded = read_dismissed_companions(&dismissed_path).unwrap();
    assert_eq!(loaded, records);

    // Entering Lucky38PresidentialSuite in Mojave spawns Charon with teammate=false, waiting=true, rifle intact.
    let spawned_l38 = spawn_dismissed_in_cell(&mut fnv_g, "Lucky38PresidentialSuite", &loaded);
    assert_eq!(spawned_l38.len(), 1);
    let charon_proxy = spawned_l38[0];
    assert!(!fnv_g.is_teammate(charon_proxy));
    assert!(fnv_g.companions.dual_wheel_states[&charon_proxy].waiting);
    let charon_inv = fnv_g.world.peek(charon_proxy).unwrap().inventory.as_ref().unwrap();
    assert_eq!(charon_inv.groups().map(|(_, _, n)| n).sum::<i32>(), 1);
    assert!(rehire_dismissed_companion(&mut fnv_g, charon_proxy));
    assert!(fnv_g.is_teammate(charon_proxy));

    // Entering MegatonPlayerHouse in DC spawns Boone with teammate=false, waiting=true, rifle intact.
    let spawned_meg = spawn_dismissed_in_cell(&mut fo3_g, "MegatonPlayerHouse", &loaded);
    assert_eq!(spawned_meg.len(), 1);
    let boone_proxy = spawned_meg[0];
    assert!(!fo3_g.is_teammate(boone_proxy));
    assert!(fo3_g.companions.dual_wheel_states[&boone_proxy].waiting);
    let boone_inv = fo3_g.world.peek(boone_proxy).unwrap().inventory.as_ref().unwrap();
    assert_eq!(boone_inv.groups().map(|(_, _, n)| n).sum::<i32>(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn follower_slot_classifier_and_limit_enforcement() {
    for edid in ["FFEU255Dogmeat", "Dogmeat", "RL3Follower", "NVCompanionEdE", "Rex"] {
        assert_eq!(classify_companion_edid(edid), CompanionSlotClass::NonHumanoid, "{edid}");
    }
    for edid in [
        "MQ08Fawkes",
        "Lily",
        "Charon",
        "Jericho",
        "Clover",
        "StarPaladinCross",
        "Butch",
        "CraigBoone",
        "Veronica",
        "RoseofSharonCassidy",
        "VFSArcadeGannon",
        "RaulTejada",
    ] {
        assert_eq!(classify_companion_edid(edid), CompanionSlotClass::Humanoid, "{edid}");
    }

    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut limited = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    assert!(can_recruit_in_dual_mode(&limited, "MQ08Fawkes"));
    assert!(can_recruit_in_dual_mode(&limited, "FFEU255Dogmeat"));

    // Hire Fawkes (Humanoid) -> blocks another Humanoid, still allows Non-Humanoid.
    hire(&mut limited, FO3_FAWKES_REF);
    assert_eq!(classify_companion_actor(&limited, FO3_FAWKES_REF), CompanionSlotClass::Humanoid);
    assert_eq!(companion_slot_usage(&limited).humanoid, 1);
    assert!(!can_recruit_in_dual_mode(&limited, "Charon"));
    assert!(!can_recruit_companion_form(&limited, FO3_CHARON_REF));
    assert!(can_recruit_in_dual_mode(&limited, "FFEU255Dogmeat"));
    assert!(can_recruit_companion_form(&limited, FO3_DOGMEAT_REF));

    // Hire Dogmeat (Non-Humanoid) -> both slots full.
    hire(&mut limited, FO3_DOGMEAT_REF);
    let usage = companion_slot_usage(&limited);
    assert_eq!((usage.humanoid, usage.non_humanoid), (1, 1));
    assert!(!can_recruit_in_dual_mode(&limited, "RL3Follower"));
    assert!(!can_recruit_in_dual_mode(&limited, "CraigBoone"));

    // Unlimited mode (companion_slot_limit == false) allows recruiting everyone.
    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.companion_slot_limit = false;
    let mut unlimited = Game::new(
        &fx.data,
        World::new(&fx.forms, &fx.refs, SimConfig::default()),
        GameConfig {
            unified_fnv_rules: true,
            dual_rules: Some(rules),
            ..GameConfig::default()
        },
    );
    hire(&mut unlimited, FO3_FAWKES_REF);
    hire(&mut unlimited, FO3_DOGMEAT_REF);
    assert!(can_recruit_in_dual_mode(&unlimited, "Charon"));
    assert!(can_recruit_in_dual_mode(&unlimited, "RL3Follower"));
    assert!(can_recruit_companion_form(&unlimited, FO3_CROSS_REF));
}

#[test]
fn spawn_dismissed_skips_occupied_world_form_when_allocating_item_id() {
    let fnv_fx = build_fixture("FalloutNV.esm", fnv_bytes());
    let mut fo3_fx = build_fixture("Fallout3.esm", fo3_bytes());
    let occupied = FormId(fnv_save::CROSS_GAME_FORM_BASE);
    fo3_fx.forms.bases.insert(
        occupied,
        fnv_sim::forms::BaseForm {
            id: occupied,
            sig: *b"MISC",
            edid: Some("PreExistingWorldForm".into()),
            name: Some("Occupied".into()),
            prompt: None,
            script: None,
            voice_filter: false,
            data: fnv_sim::forms::BaseData::Item(fnv_sim::forms::Item::minimal(
                fnv_sim::forms::ItemKind::Misc,
                Some(1),
                Some(1.0),
            )),
        },
    );

    let mut fnv_g = Game::new(
        &fnv_fx.data,
        World::new(&fnv_fx.forms, &fnv_fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    hire(&mut fnv_g, FNV_BOONE_REF);
    let _ = fnv_g.world.add_item(FNV_BOONE_REF, FormId(0x0008_0001), 1);
    let boone_rec = dismiss_companion_to(
        &mut fnv_g,
        FNV_BOONE_REF,
        GameKind::FalloutNV,
        FNV_BOONE_REF.0,
        DismissDestination::MegatonHouse,
        &[],
        |_| PortableModelInfo::default(),
    )
    .unwrap();

    let mut fo3_g = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        dual_cfg(DualRuleset::UnifiedFnv),
    );
    let spawned = spawn_dismissed_in_cell(&mut fo3_g, "MegatonPlayerHouse", &[boone_rec]);
    assert_eq!(spawned.len(), 1);
    let boone_inv = fo3_g.world.peek(spawned[0]).unwrap().inventory.as_ref().unwrap();
    let item_ids: Vec<FormId> = boone_inv.groups().map(|(id, _, _)| id).collect();
    assert_eq!(item_ids.len(), 1);
    assert_ne!(item_ids[0], occupied, "allocate_item_id must never collide with g.world.forms");
    assert_eq!(item_ids[0], FormId(fnv_save::CROSS_GAME_FORM_BASE + 1));
    let existing_edid = fo3_g.world.forms.get(occupied).and_then(|b| b.edid.clone());
    assert_eq!(
        existing_edid.as_deref(),
        Some("PreExistingWorldForm"),
        "pre-existing world form must stay untouched"
    );
}
