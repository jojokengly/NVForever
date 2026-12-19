//! Native Fallout 3 gameplay rules and FNV/TTW zero-regression tests (FO3-P3).
//!
//! Synthetic plugins only — no local game paths.

mod common;

use common::{record, sub, tes4, top, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{self as av, BIG_GUNS, GUNS, SKILLS, SURVIVAL};
use fnv_game::chargen::{skill_name, SpecialSheet, TagSheet};
use fnv_game::experience::{self, DEFAULT_FO3_MAX_LEVEL, DEFAULT_MAX_LEVEL};
use fnv_game::game::{Game, GameConfig};
use fnv_game::levelup::{self, skill_points, skill_points_fo3, DEFAULT_FO3_SKILL_POINTS_BASE, DEFAULT_FO3_SKILL_POINTS_INTERVAL};
use fnv_game::repair::{self, Gear, MergeSettings};
use fnv_game::GameData;
use fnv_install::GameKind;
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;
use std::collections::BTreeSet;

fn gmst_int(fid: u32, edid: &str, value: i32) -> Vec<u8> {
    record(b"GMST", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", value.to_le_bytes().to_vec())])
}

fn avif(code: u16, edid: &str, full: &str) -> Vec<u8> {
    let fid = 0x4B0 + u32::from(code - av::BARTER);
    record(b"AVIF", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(full))])
}

fn player_npc() -> Vec<u8> {
    let data = [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat();
    record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), sub(b"DATA", data)])
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn build_fixture(plugins_spec: &[(&str, Vec<u8>)]) -> Fixture {
    let plugins: Vec<Plugin> = plugins_spec.iter().map(|(name, bytes)| Plugin::parse(bytes, (*name).into()).unwrap()).collect();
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

fn fo3_master(extra_gmsts: &[(&str, i32)]) -> Vec<u8> {
    let mut gmsts = Vec::new();
    for (i, (edid, val)) in extra_gmsts.iter().enumerate() {
        gmsts.extend(gmst_int(0x200 + i as u32, edid, *val));
    }
    let mut avifs = Vec::new();
    avifs.extend(avif(BIG_GUNS, "AVBigGuns", "Big Guns"));
    avifs.extend(avif(GUNS, "AVSmallGuns", "Small Guns"));
    avifs.extend(avif(SURVIVAL, "AVSurvival", "Survival"));
    let mut out = [tes4(), top(b"NPC_", &player_npc()), top(b"AVIF", &avifs)].concat();
    if !gmsts.is_empty() {
        out.extend(top(b"GMST", &gmsts));
    }
    out
}

fn fnv_master(extra_gmsts: &[(&str, i32)]) -> Vec<u8> {
    let mut gmsts = Vec::new();
    for (i, (edid, val)) in extra_gmsts.iter().enumerate() {
        gmsts.extend(gmst_int(0x200 + i as u32, edid, *val));
    }
    let mut avifs = Vec::new();
    avifs.extend(avif(BIG_GUNS, "AVBigGuns", "Big Guns - OBSOLETE"));
    avifs.extend(avif(GUNS, "AVSmallGuns", "Guns"));
    avifs.extend(avif(SURVIVAL, "AVThrowing", "Survival"));
    let mut out = [tes4(), top(b"NPC_", &player_npc()), top(b"AVIF", &avifs)].concat();
    if !gmsts.is_empty() {
        out.extend(top(b"GMST", &gmsts));
    }
    out
}

#[test]
fn game_kind_detection_distinguishes_fo3_fnv_and_ttw() {
    let fo3 = build_fixture(&[("Fallout3.esm", fo3_master(&[]))]);
    assert_eq!(fo3.data.game_kind(), GameKind::Fallout3);
    assert!(fo3.data.is_fallout3());

    let fnv = build_fixture(&[("FalloutNV.esm", fnv_master(&[]))]);
    assert_eq!(fnv.data.game_kind(), GameKind::FalloutNV);
    assert!(!fnv.data.is_fallout3());

    // TTW keeps FalloutNV.esm at index 0 with Fallout3.esm loaded after it.
    let ttw = build_fixture(&[("FalloutNV.esm", fnv_master(&[])), ("Fallout3.esm", [tes4()].concat())]);
    assert_eq!(ttw.data.game_kind(), GameKind::FalloutNV);
    assert!(!ttw.data.is_fallout3());

    // Case-insensitive base master match.
    let fo3_case = build_fixture(&[("fallout3.esm", fo3_master(&[]))]);
    assert_eq!(fo3_case.data.game_kind(), GameKind::Fallout3);
    assert!(fo3_case.data.is_fallout3());
}

#[test]
fn skills_and_avif_names_switch_cleanly_between_fo3_and_fnv() {
    let fo3 = build_fixture(&[("Fallout3.esm", fo3_master(&[]))]);
    let fo3_world = World::new(&fo3.forms, &fo3.refs, SimConfig::default());
    let fo3_game = Game::new(&fo3.data, fo3_world, GameConfig::default());

    assert!(av::is_active_skill(BIG_GUNS, true));
    assert!(!av::is_active_skill(SURVIVAL, true));
    assert_eq!(skill_name(&fo3_game, GUNS), "Small Guns");
    assert_eq!(skill_name(&fo3_game, BIG_GUNS), "Big Guns");

    let fo3_tags = TagSheet::of_player(&fo3_game);
    assert_eq!(fo3_tags.skills.len(), 13);
    assert!(fo3_tags.skills.contains(&BIG_GUNS));
    assert!(!fo3_tags.skills.contains(&SURVIVAL));

    let fo3_level_skills = levelup::menu_skills(&fo3_game);
    assert_eq!(fo3_level_skills.len(), 13);
    assert!(fo3_level_skills.contains(&BIG_GUNS));
    assert!(!fo3_level_skills.contains(&SURVIVAL));

    let fnv = build_fixture(&[("FalloutNV.esm", fnv_master(&[]))]);
    let fnv_world = World::new(&fnv.forms, &fnv.refs, SimConfig::default());
    let fnv_game = Game::new(&fnv.data, fnv_world, GameConfig::default());

    assert!(!av::is_active_skill(BIG_GUNS, false));
    assert!(av::is_active_skill(SURVIVAL, false));
    assert_eq!(skill_name(&fnv_game, GUNS), "Guns");

    let fnv_tags = TagSheet::of_player(&fnv_game);
    assert_eq!(fnv_tags.skills.len(), 13);
    assert!(!fnv_tags.skills.contains(&BIG_GUNS));
    assert!(fnv_tags.skills.contains(&SURVIVAL));

    let fnv_level_skills = levelup::menu_skills(&fnv_game);
    assert_eq!(fnv_level_skills.len(), 13);
    assert!(!fnv_level_skills.contains(&BIG_GUNS));
    assert!(fnv_level_skills.contains(&SURVIVAL));

    // All 14 codes still belong to SKILLS range.
    let union: BTreeSet<u16> = fo3_tags.skills.into_iter().chain(fnv_tags.skills).collect();
    assert_eq!(union.len(), SKILLS.count());
}

fn set_player_int(g: &mut Game, target_int: i32) {
    let mut sheet = SpecialSheet::of_player(g);
    sheet.values[4] = target_int; // Strength=0, Perception=1, Endurance=2, Charisma=3, Intelligence=4
    sheet.apply(g);
}

#[test]
fn skill_points_follow_fo3_gmst_formula_while_fnv_stays_unchanged() {
    assert_eq!(skill_points_fo3(DEFAULT_FO3_SKILL_POINTS_BASE, DEFAULT_FO3_SKILL_POINTS_INTERVAL, 1), 11);
    assert_eq!(skill_points_fo3(DEFAULT_FO3_SKILL_POINTS_BASE, DEFAULT_FO3_SKILL_POINTS_INTERVAL, 5), 15);
    assert_eq!(skill_points_fo3(DEFAULT_FO3_SKILL_POINTS_BASE, DEFAULT_FO3_SKILL_POINTS_INTERVAL, 10), 20);

    // Base FO3 (defaults: iLevelUpSkillPointsBase=11, iLevelUpSkillPointsInterval=1 => 10 + INT).
    let fo3 = build_fixture(&[("Fallout3.esm", fo3_master(&[]))]);
    let fo3_world = World::new(&fo3.forms, &fo3.refs, SimConfig::default());
    let mut g = Game::new(&fo3.data, fo3_world, GameConfig::default());
    set_player_int(&mut g, 7);
    assert_eq!(levelup::points_for(&mut g, 2), 17);
    assert_eq!(levelup::points_for(&mut g, 3), 17);

    // Custom tweak override still wins over the FO3 formula.
    g.tweaks.skill_points = Some((12, 0.5));
    assert_eq!(levelup::points_for(&mut g, 3), 16);

    // Explicit FO3 GMST overrides are honored.
    let fo3_mod = build_fixture(&[(
        "Fallout3.esm",
        fo3_master(&[("iLevelUpSkillPointsBase", 13), ("iLevelUpSkillPointsInterval", 2)]),
    )]);
    let world_mod = World::new(&fo3_mod.forms, &fo3_mod.refs, SimConfig::default());
    let mut g_mod = Game::new(&fo3_mod.data, world_mod, GameConfig::default());
    set_player_int(&mut g_mod, 6);
    // 13 + (6 - 1) * 2 = 23
    assert_eq!(levelup::points_for(&mut g_mod, 2), 23);

    // FNV formula stays 100% unchanged (INT 5: 13 even / 12 odd).
    let fnv = build_fixture(&[("FalloutNV.esm", fnv_master(&[]))]);
    let fnv_world = World::new(&fnv.forms, &fnv.refs, SimConfig::default());
    let mut g_fnv = Game::new(&fnv.data, fnv_world, GameConfig::default());
    set_player_int(&mut g_fnv, 5);
    assert_eq!(levelup::points_for(&mut g_fnv, 2), skill_points(5, 2));
    assert_eq!(levelup::points_for(&mut g_fnv, 3), skill_points(5, 3));
    assert_eq!(levelup::points_for(&mut g_fnv, 2), 13);
    assert_eq!(levelup::points_for(&mut g_fnv, 3), 12);
}

#[test]
fn perk_cadence_and_max_level_follow_fo3_defaults_and_gmst_overrides() {
    // Base FO3: perk every level, max level 20 (even with non-Broken-Steel DLCs).
    let fo3 = build_fixture(&[
        ("Fallout3.esm", fo3_master(&[])),
        ("Anchorage.esm", [tes4()].concat()),
        ("ThePitt.esm", [tes4()].concat()),
        ("PointLookout.esm", [tes4()].concat()),
        ("Zeta.esm", [tes4()].concat()),
    ]);
    let g_fo3 = Game::new(&fo3.data, World::new(&fo3.forms, &fo3.refs, SimConfig::default()), GameConfig::default());
    assert!(levelup::perk_due(&g_fo3, 2));
    assert!(levelup::perk_due(&g_fo3, 3));
    assert!(levelup::perk_due(&g_fo3, 4));
    assert_eq!(experience::max_level(&g_fo3), DEFAULT_FO3_MAX_LEVEL);
    assert_eq!(experience::max_level(&g_fo3), 20);

    // BrokenSteel.esm raises iMaxCharacterLevel to 30 via GMST; custom iLevelsPerPerk override also applies.
    let fo3_bs = build_fixture(&[
        ("Fallout3.esm", fo3_master(&[])),
        ("BrokenSteel.esm", [tes4(), top(b"GMST", &[gmst_int(0x300, "iMaxCharacterLevel", 30), gmst_int(0x301, "iLevelsPerPerk", 2)].concat())].concat()),
    ]);
    let g_bs = Game::new(&fo3_bs.data, World::new(&fo3_bs.forms, &fo3_bs.refs, SimConfig::default()), GameConfig::default());
    assert_eq!(experience::max_level(&g_bs), 30);
    assert!(levelup::perk_due(&g_bs, 2));
    assert!(!levelup::perk_due(&g_bs, 3));

    // FNV: perk every 2 levels, max level 30 (+5 per FNV story DLC).
    let fnv = build_fixture(&[("FalloutNV.esm", fnv_master(&[])), ("DeadMoney.esm", [tes4()].concat())]);
    let g_fnv = Game::new(&fnv.data, World::new(&fnv.forms, &fnv.refs, SimConfig::default()), GameConfig::default());
    assert!(levelup::perk_due(&g_fnv, 2));
    assert!(!levelup::perk_due(&g_fnv, 3));
    assert!(levelup::perk_due(&g_fnv, 4));
    assert_eq!(DEFAULT_MAX_LEVEL, 30);
    assert_eq!(experience::max_level(&g_fnv), 35);
}

#[test]
fn repair_caps_and_vendor_rules_differ_cleanly_for_fo3_vs_fnv() {
    let s = MergeSettings::default();
    assert!((repair::max_repair_condition_fo3(0.0) - 0.40).abs() < 1e-6);
    assert!((repair::max_repair_condition_fo3(50.0) - 0.70).abs() < 1e-6);
    assert!((repair::max_repair_condition_fo3(100.0) - 1.00).abs() < 1e-6);

    // At Repair 50 (FO3 cap = 70%), merging two 65% items stops at 70% in FO3,
    // whereas FNV lets it go past 70%.
    let fo3_res = repair::merged_condition_for(&s, 0.65, 0.65, 50.0, true);
    let fnv_res = repair::merged_condition_for(&s, 0.65, 0.65, 50.0, false);
    assert!((fo3_res - 0.70).abs() < 1e-6, "fo3 capped: {fo3_res}");
    assert!(fnv_res > 0.75, "fnv uncapped: {fnv_res}");
    assert_eq!(fnv_res, repair::merged_condition(&s, 0.65, 0.65, 50.0));

    // Never lowers an item that is already above the player's FO3 repair cap.
    assert!((repair::merged_condition_for(&s, 0.85, 0.50, 0.0, true) - 0.85).abs() < 1e-6);

    // FO3 armour has DT == 0: vendors still list damaged armour with positive health.
    assert!(repair::vendor_lists_for(Gear::Armor, Some(100), Some(0.0), 0.5, true));
    assert!(repair::vendor_lists_for(Gear::Armor, Some(100), None, 0.5, true));
    assert!(!repair::vendor_lists_for(Gear::Armor, Some(0), Some(0.0), 0.5, true));
    assert!(!repair::vendor_lists_for(Gear::Armor, Some(100), Some(0.0), 1.0, true));

    // FNV still requires DT >= 1.0 for vendor armour repair.
    assert!(!repair::vendor_lists_for(Gear::Armor, Some(100), Some(0.0), 0.5, false));
    assert!(repair::vendor_lists_for(Gear::Armor, Some(100), Some(1.0), 0.5, false));
}

#[test]
fn empty_repu_list_in_fo3_is_handled_gracefully() {
    let fo3 = build_fixture(&[("Fallout3.esm", fo3_master(&[]))]);
    let g = Game::new(&fo3.data, World::new(&fo3.forms, &fo3.refs, SimConfig::default()), GameConfig::default());
    assert!(g.data.reputations.is_empty());
    assert!(g.player.reputation.is_empty());
    assert!(g.shown_reputation().is_empty());
    assert_eq!(fnv_game::functions::reputation_level(0.0, 0.0), 0);
}

#[test]
fn fo3_disables_companion_wheel_and_companion_nerve() {
    let fo3 = build_fixture(&[("Fallout3.esm", fo3_master(&[]))]);
    let mut g = Game::new(&fo3.data, World::new(&fo3.forms, &fo3.refs, SimConfig::default()), GameConfig::default());
    let companion = fnv_sim::FormId(0x0001_0001);
    g.set_mod_companion(companion, true);
    assert!(g.is_teammate(companion));
    assert!(!g.has_companion_wheel(companion));
    assert!(!g.open_companion_wheel(companion));
    assert_eq!(g.companion_nerve(companion), 0.0);

    // Control: New Vegas keeps both Companion Wheel and Companion Nerve.
    let fnv = build_fixture(&[("FalloutNV.esm", fo3_master(&[]))]);
    let mut g_nv = Game::new(&fnv.data, World::new(&fnv.forms, &fnv.refs, SimConfig::default()), GameConfig::default());
    g_nv.set_mod_companion(companion, true);
    assert!(g_nv.is_teammate(companion));
    assert!(g_nv.has_companion_wheel(companion));
    assert!(g_nv.companion_nerve(companion) > 0.0);
}

#[test]
fn disabled_radio_station_ignores_start_radio_conversation_until_enabled() {
    use common::group;
    use fnv_game::functions::Ctx;
    use fnv_script::vm::{ArgValue, Value};
    use fnv_sim::FormId;

    const CELL_ID: u32 = 0x0000_0D00;
    const TACT_ID: u32 = 0x0000_0D01;
    const STATION_REF: u32 = 0x0000_0D02;
    const TOPIC_ID: u32 = 0x0000_0D03;
    const INITIALLY_DISABLED: u32 = 0x0000_0800;

    let cell = record(b"CELL", 0, CELL_ID, &[sub(b"EDID", z("Vault101d")), sub(b"DATA", vec![1])]);
    let refr = record(
        b"REFR",
        INITIALLY_DISABLED,
        STATION_REF,
        &[sub(b"EDID", z("DLC02OutcastRadioSignalREF")), sub(b"NAME", TACT_ID.to_le_bytes().to_vec())],
    );
    let mut cell_block = cell;
    cell_block.extend(group(CELL_ID.to_le_bytes(), 6, &group(CELL_ID.to_le_bytes(), 8, &refr)));

    let mut master = fo3_master(&[]);
    master.extend(top(b"TACT", &record(b"TACT", 0, TACT_ID, &[sub(b"EDID", z("DLC02OutcastRadioSignal"))])));
    master.extend(top(b"DIAL", &record(b"DIAL", 0, TOPIC_ID, &[sub(b"EDID", z("RadioHello"))])));
    master.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell_block))));

    let f = build_fixture(&[("Fallout3.esm", master)]);
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());

    let start_ctx = Ctx {
        unit: "test".into(),
        opcode: 0x11D6,
        on: Some(FormId(STATION_REF)),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };
    g.call_function(&start_ctx, &[ArgValue::Value(Value::Ref(TOPIC_ID))]);
    assert!(
        g.take_radio_conversations().is_empty(),
        "disabled radio transmitter must not enqueue StartRadioConversation"
    );

    // Enabling the transmitter (`0x1021`) allows subsequent StartRadioConversation calls through.
    let enable_ctx = Ctx { opcode: 0x1021, ..start_ctx.clone() };
    g.call_function(&enable_ctx, &[]);
    g.call_function(&start_ctx, &[ArgValue::Value(Value::Ref(TOPIC_ID))]);
    assert_eq!(g.take_radio_conversations(), vec![(FormId(STATION_REF), Some(FormId(TOPIC_ID)))]);

    // Disabling the transmitter (`0x1022`) suppresses StartRadioConversation again.
    let disable_ctx = Ctx { opcode: 0x1022, ..start_ctx.clone() };
    g.call_function(&disable_ctx, &[]);
    g.call_function(&start_ctx, &[ArgValue::Value(Value::Ref(TOPIC_ID))]);
    assert!(g.take_radio_conversations().is_empty());
}

#[test]
fn chargen_name_offered_and_karma_titles_match_fallout3() {
    let gmst_str = |fid: u32, edid: &str, val: &str| {
        record(b"GMST", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", z(val))])
    };
    let glob = |fid: u32, edid: &str, val: f32| {
        record(b"GLOB", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FNAM", vec![b'f']), sub(b"FLTV", val.to_le_bytes().to_vec())])
    };

    let mut fo3_bytes = fo3_master(&[]);
    fo3_bytes.extend(top(
        b"GLOB",
        &[
            glob(0x400, "KarmaVeryEvil", -750.0),
            glob(0x401, "KarmaEvil", -250.0),
            glob(0x402, "KarmaGood", 250.0),
            glob(0x403, "KarmaVeryGood", 750.0),
        ]
        .concat(),
    ));
    let bs_bytes = [
        tes4(),
        top(b"GMST", &gmst_str(0x410, "sKarmicTitleNeutral21", "Soldier of Fortune")),
    ]
    .concat();

    let fo3 = build_fixture(&[("Fallout3.esm", fo3_bytes), ("BrokenSteel.esm", bs_bytes)]);
    let mut g_fo3 = Game::new(&fo3.data, World::new(&fo3.forms, &fo3.refs, SimConfig::default()), GameConfig::default());
    assert_eq!(fnv_game::chargen::name_offered(&g_fo3), "Lone Wanderer");
    // Level 1 in FO3+BrokenSteel must not walk up to Broken Steel's Level 21 title.
    assert_eq!(g_fo3.player_karma(), Some(("Neutral", "Neutral".to_string())));
    g_fo3.player.level = Some(21);
    assert_eq!(g_fo3.player_karma(), Some(("Neutral", "Soldier of Fortune".to_string())));

    // Control: FNV still offers "Courier".
    let fnv = build_fixture(&[("FalloutNV.esm", fnv_master(&[]))]);
    let g_fnv = Game::new(&fnv.data, World::new(&fnv.forms, &fnv.refs, SimConfig::default()), GameConfig::default());
    assert_eq!(fnv_game::chargen::name_offered(&g_fnv), "Courier");
}

#[test]
fn fallout3_skill_books_grant_one_point_and_two_with_comprehension() {
    use fnv_sim::FormId;

    const BOOK_ID: u32 = 0x0000_0E10;
    const PERK_ID: u32 = 0x0000_0E11;
    // BOOK DATA: flags(u8=0), skill(i8=BIG_GUNS-32 = 1), value(u32), weight(f32)
    let book_data = [vec![0u8, (BIG_GUNS - av::BARTER) as u8], 10u32.to_le_bytes().to_vec(), 1.0f32.to_le_bytes().to_vec()].concat();
    let book = record(b"BOOK", 0, BOOK_ID, &[sub(b"EDID", z("BigBookOfScience")), sub(b"DATA", book_data)]);
    // Comprehension-style perk: entry point 11 (Adjust Book Skill Points), function 2 (Add), +1.0
    let perk = record(
        b"PERK",
        0,
        PERK_ID,
        &[
            sub(b"EDID", z("Comprehension")),
            sub(b"PRKE", vec![2, 0, 0]),
            sub(b"DATA", vec![11, 2, 1]),
            sub(b"EPFT", vec![1]),
            sub(b"EPFD", 1.0f32.to_le_bytes().to_vec()),
            sub(b"PRKF", vec![]),
        ],
    );

    let mut fo3_bytes = fo3_master(&[]);
    fo3_bytes.extend(top(b"BOOK", &book));
    fo3_bytes.extend(top(b"PERK", &perk));
    let fo3 = build_fixture(&[("Fallout3.esm", fo3_bytes)]);
    let mut g_fo3 = Game::new(&fo3.data, World::new(&fo3.forms, &fo3.refs, SimConfig::default()), GameConfig::default());

    let r1 = g_fo3.read_book(FormId::PLAYER_REF, FormId(BOOK_ID)).expect("FO3 book read");
    assert_eq!(r1.worth, 1.0);
    assert_eq!(r1.points, 1.0);
    g_fo3.player.perks.insert(FormId(PERK_ID), 1);
    let r2 = g_fo3.read_book(FormId::PLAYER_REF, FormId(BOOK_ID)).expect("FO3 book with Comprehension");
    assert_eq!(r2.worth, 2.0);
    assert_eq!(r2.points, 2.0);

    // Control: FNV still defaults to +3 (+4 with Comprehension).
    let mut fnv_bytes = fnv_master(&[]);
    fnv_bytes.extend(top(b"BOOK", &book));
    fnv_bytes.extend(top(b"PERK", &perk));
    let fnv = build_fixture(&[("FalloutNV.esm", fnv_bytes)]);
    let mut g_fnv = Game::new(&fnv.data, World::new(&fnv.forms, &fnv.refs, SimConfig::default()), GameConfig::default());
    let r_nv1 = g_fnv.read_book(FormId::PLAYER_REF, FormId(BOOK_ID)).expect("FNV book read");
    assert_eq!(r_nv1.points, 3.0);
    g_fnv.player.perks.insert(FormId(PERK_ID), 1);
    let r_nv2 = g_fnv.read_book(FormId::PLAYER_REF, FormId(BOOK_ID)).expect("FNV book with Comprehension");
    assert_eq!(r_nv2.points, 4.0);
}

#[test]
fn fallout3_game_condition_curves_and_rock_it_launcher_rearm() {
    use fnv_sim::FormId;

    const ROCK_IT: u32 = 0x0000_434B;
    const JUNK_FLST: u32 = 0x0006_B20D;
    const TIN_CAN: u32 = 0x0003_4067;

    let weap = record(
        b"WEAP",
        0,
        ROCK_IT,
        &[
            sub(b"EDID", z("WeapRockItLauncher")),
            sub(b"NAM0", JUNK_FLST.to_le_bytes().to_vec()),
            sub(b"DATA", vec![0; 15]),
        ],
    );
    let flst = record(b"FLST", 0, JUNK_FLST, &[sub(b"EDID", z("RockItLauncherAmmo")), sub(b"LNAM", TIN_CAN.to_le_bytes().to_vec())]);
    let misc = record(b"MISC", 0, TIN_CAN, &[sub(b"EDID", z("TinCan"))]);

    let mut fo3_bytes = fo3_master(&[]);
    fo3_bytes.extend(top(b"MISC", &misc));
    fo3_bytes.extend(top(b"FLST", &flst));
    fo3_bytes.extend(top(b"WEAP", &weap));

    let fo3 = build_fixture(&[("Fallout3.esm", fo3_bytes)]);
    let g_fo3 = Game::new(&fo3.data, World::new(&fo3.forms, &fo3.refs, SimConfig::default()), GameConfig::default());

    assert!((g_fo3.weapon_condition_mult(0.5) - 0.83).abs() < 1e-5);
    assert!((g_fo3.weapon_condition_mult_for(0.5, true) - 0.75).abs() < 1e-5);
    assert!((g_fo3.armor_condition_mult(0.5) - 0.60).abs() < 1e-5);
    assert!((g_fo3.armor_condition_mult(0.0) - 0.20).abs() < 1e-5);
    assert_eq!(g_fo3.accepted_ammo(FormId(ROCK_IT)), vec![FormId(TIN_CAN)]);

    // Control: FNV keeps 75%/50% buffers.
    let fnv = build_fixture(&[("FalloutNV.esm", fnv_master(&[]))]);
    let g_fnv = Game::new(&fnv.data, World::new(&fnv.forms, &fnv.refs, SimConfig::default()), GameConfig::default());
    assert!((g_fnv.weapon_condition_mult(0.75) - 1.0).abs() < 1e-5);
    assert!((g_fnv.armor_condition_mult(0.5) - 1.0).abs() < 1e-5);
}

#[test]
fn fallout3_esm_v094_shorter_subrecords_decode_cleanly() {
    use common::group;

    // Exercise the observed shorter Fallout 3 v0.94 subrecords (P2-3):
    // CELL.XCLL (36B), INFO.DATA (3B), INFO.TRDT (16B), PACK.PKDD (12B), PACK.PTDT (12B),
    // WEAP.DNAM (120B & 124B), NPC_.DATA (25B), DOBJ.DATA (84B = 21 FormIDs).
    let mut master = fo3_master(&[]);
    let cell = record(
        b"CELL",
        0,
        0x0000_0F01,
        &[sub(b"EDID", z("Fo3ShortXcll")), sub(b"DATA", vec![1]), sub(b"XCLL", vec![0u8; 36])],
    );
    let mut cell_block = cell;
    cell_block.extend(group(0x0000_0F01u32.to_le_bytes(), 6, &[]));
    master.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell_block))));
    master.extend(top(
        b"WEAP",
        &[
            record(b"WEAP", 0, 0x0000_0F02, &[sub(b"EDID", z("Fo3Weap120")), sub(b"DATA", vec![0; 15]), sub(b"DNAM", vec![0; 120])]),
            record(b"WEAP", 0, 0x0000_0F03, &[sub(b"EDID", z("Fo3Weap124")), sub(b"DATA", vec![0; 15]), sub(b"DNAM", vec![0; 124])]),
        ]
        .concat(),
    ));
    master.extend(top(
        b"PACK",
        &record(b"PACK", 0, 0x0000_0F04, &[sub(b"EDID", z("Fo3ShortPack")), sub(b"PKDD", vec![0; 12]), sub(b"PTDT", vec![0; 12])]),
    ));
    master.extend(top(b"NPC_", &record(b"NPC_", 0, 0x0000_0F05, &[sub(b"EDID", z("Fo3Npc25")), sub(b"DATA", vec![0; 25])])));
    master.extend(top(b"DOBJ", &record(b"DOBJ", 0, 0x0000_0F06, &[sub(b"DATA", vec![0; 84])])));
    let dial = record(b"DIAL", 0, 0x0000_0F07, &[sub(b"EDID", z("Fo3ShortDial"))]);
    let info = record(
        b"INFO",
        0,
        0x0000_0F08,
        &[sub(b"DATA", vec![0; 3]), sub(b"TRDT", vec![0; 16]), sub(b"NAM1", z("Hi"))],
    );
    let mut dial_block = dial;
    dial_block.extend(group(0x0000_0F07u32.to_le_bytes(), 7, &info));
    master.extend(top(b"DIAL", &dial_block));

    let f = build_fixture(&[("Fallout3.esm", master)]);
    assert!(f.data.is_fallout3());
    assert!(f.forms.item(fnv_sim::FormId(0x0000_0F02)).is_some());
    assert!(f.forms.item(fnv_sim::FormId(0x0000_0F03)).is_some());
    assert!(f.data.infos.contains_key(&fnv_sim::FormId(0x0000_0F08)));
}
