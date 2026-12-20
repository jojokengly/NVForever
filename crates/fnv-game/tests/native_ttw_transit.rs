//! Hermetic tests for Native TTW W2-A physical train stations, ticket/Science bypass,
//! time-skip math, anchor-relative placement, and arrival mode passport invariants.

mod common;

use common::{record, sub, tes4, top, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::SCIENCE;
use fnv_game::dual_transit::{
    apply_travel_time_skip, buy_rail_ticket, check_transit_ticket, compute_travel_time_skip,
    ensure_transit_stations, ensure_transit_stations_with_ground, hack_rail_ticket, has_rail_pass,
    is_transit_ref, player_science, transit_prompt, TransitTicketResult, BASE_ARCH_STAT,
    BASE_BOXCAR_DOOR, BASE_DOOR_TO_CAPITAL, BASE_DOOR_TO_MOJAVE, BASE_FACADE_STAT,
    BASE_KIOSK_TO_CAPITAL, BASE_KIOSK_TO_MOJAVE, BASE_LAMP_STAT, BASE_TURNSTILE_STAT,
    FREESIDE_CAR_REF, FREESIDE_KIOSK_REF, MEGATON_ARCH_REF, MEGATON_DOOR_REF, MEGATON_KIOSK_REF,
    RAIL_PASS_BASE, TRANSIT_REF_BASE, TRANSIT_REF_END, TRANSIT_STATIONS,
};
use fnv_game::dual_wasteland::CAPS_FORM;
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_install::{DualRuleset, DualWastelandRules, GameKind, MojaveFirstArrival};
use fnv_save::{
    is_cross_game_companion_ref, is_transit_form, CharacterPassport, TRANSIT_FORM_END,
    TRANSIT_FORM_START,
};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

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

fn glob_rec(fid: u32, edid: &str, value: f32) -> Vec<u8> {
    record(
        b"GLOB",
        0,
        fid,
        &[
            sub(b"EDID", z(edid)),
            sub(b"FNAM", b"f".to_vec()),
            sub(b"FLTV", value.to_le_bytes().to_vec()),
        ],
    )
}

fn cell_rec(fid: u32, edid: &str) -> Vec<u8> {
    record(
        b"CELL",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(edid)), sub(b"DATA", vec![0x01])],
    )
}

fn fo3_plugin() -> Vec<u8> {
    let miscs = misc_rec(0x0000_000F, "Caps001", "Bottle Cap", 1, 0.0);
    let globs = [
        glob_rec(0x0000_0037, "GameYear", 2277.0),
        glob_rec(0x0000_0039, "GameDaysPassed", 1.0),
    ]
    .concat();
    let cells = [
        cell_rec(0x0000_10EC, "MegatonTown"),
        cell_rec(0x0000_0DAE, "RivetCityExterior04"),
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &player_npc()),
        top(b"MISC", &miscs),
        top(b"GLOB", &globs),
        top(b"CELL", &cells),
    ]
    .concat()
}

fn fnv_plugin() -> Vec<u8> {
    let miscs = misc_rec(0x0000_000F, "Caps001", "Bottle Cap", 1, 0.0);
    let globs = [
        glob_rec(0x0000_0037, "GameYear", 2281.0),
        glob_rec(0x0000_0039, "GameDaysPassed", 1.0),
    ]
    .concat();
    let cells = [
        cell_rec(0x0012_DA68, "FreesideNorthBodyguards"),
        cell_rec(0x000D_AEBB, "Goodsprings"),
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &player_npc()),
        top(b"MISC", &miscs),
        top(b"GLOB", &globs),
        top(b"CELL", &cells),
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

#[test]
fn transit_stations_not_placed_in_single_game_mode() {
    let fix = build_fixture("Fallout3.esm", fo3_plugin());
    let world = World::new(&fix.forms, &fix.refs, SimConfig::default());
    let mut g = Game::new(&fix.data, world, GameConfig::default());
    let megaton = fix.data.by_edid("MegatonTown").unwrap();
    g.loaded_cells.insert(megaton);

    let made = ensure_transit_stations(&mut g, Some(megaton));
    assert!(made.is_empty(), "single-game mode must place 0 transit refs");
    for id in [MEGATON_DOOR_REF, MEGATON_KIOSK_REF, MEGATON_ARCH_REF] {
        assert!(g.world.peek(id).is_none());
    }
}

#[test]
fn ticket_purchase_deducts_500_caps_and_grants_pass() {
    let fix = build_fixture("Fallout3.esm", fo3_plugin());
    let world = World::new(&fix.forms, &fix.refs, SimConfig::default());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let cfg = GameConfig {
        dual_rules: Some(rules),
        ..GameConfig::default()
    };
    let mut g = Game::new(&fix.data, world, cfg);
    let _ = g.world.add_item(FormId::PLAYER_REF, CAPS_FORM, 750);

    match check_transit_ticket(&mut g) {
        TransitTicketResult::NeedTicket {
            cost,
            player_caps,
            science_req,
            ..
        } => {
            assert_eq!(cost, 500);
            assert_eq!(player_caps, 750);
            assert_eq!(science_req, 50);
        }
        other => panic!("expected NeedTicket, got {other:?}"),
    }
    let res = buy_rail_ticket(&mut g);
    assert_eq!(
        res,
        TransitTicketResult::BoardNow {
            cost: 500,
            via_science: false,
        }
    );
    assert!(has_rail_pass(&g));
    let left_caps = g
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .map_or(0, |inv| inv.count(CAPS_FORM));
    assert_eq!(left_caps, 250);
    assert_eq!(check_transit_ticket(&mut g), TransitTicketResult::AlreadyHasPass);
}

#[test]
fn science_50_hacks_free_pass() {
    let fix = build_fixture("Fallout3.esm", fo3_plugin());
    let world = World::new(&fix.forms, &fix.refs, SimConfig::default());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let cfg = GameConfig {
        dual_rules: Some(rules),
        ..GameConfig::default()
    };
    let mut g = Game::new(&fix.data, world, cfg);
    let _ = g.world.add_item(FormId::PLAYER_REF, CAPS_FORM, 20);
    let cur_sci = player_science(&mut g);
    let delta = f64::from(50 - cur_sci);
    *g.extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .av_permanent
        .entry(SCIENCE)
        .or_insert(0.0) += delta;

    let res = hack_rail_ticket(&mut g);
    assert_eq!(
        res,
        TransitTicketResult::BoardNow {
            cost: 0,
            via_science: true,
        }
    );
    assert!(has_rail_pass(&g));
    let left_caps = g
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .map_or(0, |inv| inv.count(CAPS_FORM));
    assert_eq!(left_caps, 20, "Science bypass must not spend caps");
}

#[test]
fn insufficient_caps_and_low_science_refused() {
    let fix = build_fixture("Fallout3.esm", fo3_plugin());
    let world = World::new(&fix.forms, &fix.refs, SimConfig::default());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let cfg = GameConfig {
        dual_rules: Some(rules),
        ..GameConfig::default()
    };
    let mut g = Game::new(&fix.data, world, cfg);
    let _ = g.world.add_item(FormId::PLAYER_REF, CAPS_FORM, 100);
    let cur_sci = player_science(&mut g);
    let delta = f64::from(25 - cur_sci);
    *g.extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .av_permanent
        .entry(SCIENCE)
        .or_insert(0.0) += delta;

    match buy_rail_ticket(&mut g) {
        TransitTicketResult::NeedTicket {
            cost,
            player_caps,
            science_req,
            ..
        } => {
            assert_eq!(cost, 500);
            assert_eq!(player_caps, 100);
            assert_eq!(science_req, 50);
        }
        other => panic!("expected NeedTicket for low caps, got {other:?}"),
    }
    match hack_rail_ticket(&mut g) {
        TransitTicketResult::NeedTicket {
            science,
            science_req,
            ..
        } => {
            assert_eq!(science, 25);
            assert_eq!(science_req, 50);
        }
        other => panic!("expected NeedTicket for low science, got {other:?}"),
    }
    assert!(!has_rail_pass(&g));
}

#[test]
fn first_trip_dc_to_mojave_applies_9_year_skip_and_second_trip_applies_14_days() {
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let mut passport = CharacterPassport::new(
        "dw-time-001",
        GameKind::Fallout3,
        GameKind::FalloutNV,
        DualRuleset::UnifiedFnv,
    );
    passport.visited_mojave = false;

    let first = compute_travel_time_skip(&passport, GameKind::Fallout3, GameKind::FalloutNV, &rules);
    assert!(first.first_mojave_visit);
    assert!((first.years - 9.0).abs() < 1e-4);
    assert!((first.days - 0.0).abs() < 1e-4);

    // Apply onto a Fallout 3 / Mojave Game and verify globals advance.
    let fix = build_fixture("Fallout3.esm", fo3_plugin());
    let world = World::new(&fix.forms, &fix.refs, SimConfig::default());
    let mut g = Game::new(&fix.data, world, GameConfig::default());
    apply_travel_time_skip(&mut g, first);
    let year_id = fix.data.by_edid("GameYear").unwrap();
    let days_id = fix.data.by_edid("GameDaysPassed").unwrap();
    assert!((g.world.global(year_id).unwrap() - 2286.0).abs() < 1e-3);
    assert!((g.world.global(days_id).unwrap() - 1.0).abs() < 1e-3);

    // Second trip (Mojave -> DC and DC -> Mojave again) skips 14 days only.
    passport.visited_mojave = true;
    let back = compute_travel_time_skip(&passport, GameKind::FalloutNV, GameKind::Fallout3, &rules);
    assert!(!back.first_mojave_visit);
    assert!((back.years - 0.0).abs() < 1e-4);
    assert!((back.days - 14.0).abs() < 1e-4);
    apply_travel_time_skip(&mut g, back);
    assert!((g.world.global(year_id).unwrap() - 2286.0).abs() < 1e-3);
    assert!((g.world.global(days_id).unwrap() - 15.0).abs() < 1e-3);
}

#[test]
fn doc_mitchell_vs_direct_train_handoff_args_well_formed() {
    let mut doc_passport = CharacterPassport::new(
        "dw-arr-doc",
        GameKind::Fallout3,
        GameKind::FalloutNV,
        DualRuleset::UnifiedFnv,
    );
    doc_passport.rail_pass = true;
    doc_passport.arrival_mode = Some(MojaveFirstArrival::DocMitchellOpening);
    doc_passport.travel_years_skip = 9.0;
    let json = serde_json::to_string(&doc_passport).unwrap();
    let rt: CharacterPassport = serde_json::from_str(&json).unwrap();
    assert_eq!(rt.arrival_mode, Some(MojaveFirstArrival::DocMitchellOpening));
    assert!(rt.rail_pass);
    assert!((rt.travel_years_skip - 9.0).abs() < 1e-4);

    let mut direct_passport = doc_passport.clone();
    direct_passport.arrival_mode = Some(MojaveFirstArrival::DirectTrain);
    let json_d = serde_json::to_string(&direct_passport).unwrap();
    let rt_d: CharacterPassport = serde_json::from_str(&json_d).unwrap();
    assert_eq!(rt_d.arrival_mode, Some(MojaveFirstArrival::DirectTrain));
    assert_eq!(rt_d.destination, GameKind::FalloutNV);
}

#[test]
fn station_placement_uses_anchor_and_ground_snap_idempotently() {
    let fix = build_fixture("FalloutNV.esm", fnv_plugin());
    let world = World::new(&fix.forms, &fix.refs, SimConfig::default());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::Native);
    let cfg = GameConfig {
        dual_rules: Some(rules),
        ..GameConfig::default()
    };
    let mut g = Game::new(&fix.data, world, cfg);
    let freeside = fix.data.by_edid("FreesideNorthBodyguards").unwrap();
    g.loaded_cells.insert(freeside);

    let made = ensure_transit_stations_with_ground(&mut g, Some(freeside), |_| Some(1000.0));
    assert_eq!(made.len(), 3, "Freeside North should place car, kiosk, lamp");
    assert!(is_transit_ref(FREESIDE_CAR_REF));
    assert!(is_transit_ref(FREESIDE_KIOSK_REF));

    let car_state = g.world.peek(FREESIDE_CAR_REF).unwrap();
    assert!((car_state.pos[2] - 1000.0).abs() < 1e-3, "must snap flush to ground z");

    // Second call is idempotent.
    let made_again = ensure_transit_stations(&mut g, Some(freeside));
    assert!(made_again.is_empty());

    // Prompt checks: interactive vs decorative.
    let (_, buy_lbl) = transit_prompt(false, 500, FREESIDE_KIOSK_REF).unwrap();
    assert!(buy_lbl.contains("500 Caps"));
    let (_, board_lbl) = transit_prompt(true, 500, FREESIDE_CAR_REF).unwrap();
    assert_eq!(board_lbl, "Board Cross-Country Train");
    assert!(transit_prompt(true, 500, MEGATON_ARCH_REF).is_none());
}

#[test]
fn all_transit_base_forms_stay_inside_w2a_window_and_refs_are_dynamic() {
    for base in [
        BASE_DOOR_TO_MOJAVE,
        BASE_DOOR_TO_CAPITAL,
        BASE_KIOSK_TO_MOJAVE,
        BASE_KIOSK_TO_CAPITAL,
        BASE_ARCH_STAT,
        BASE_FACADE_STAT,
        BASE_TURNSTILE_STAT,
        BASE_BOXCAR_DOOR,
        BASE_LAMP_STAT,
        RAIL_PASS_BASE,
    ] {
        assert!(
            is_transit_form(base.0) && base.0 >= TRANSIT_FORM_START && base.0 < TRANSIT_FORM_END,
            "base {base} outside W2-A sub-window"
        );
    }
    for st in TRANSIT_STATIONS {
        for p in st.props {
            assert!(is_transit_form(p.slot_id));
            assert!(p.ref_id.is_dynamic(), "ref {} must be dynamic for place_as", p.ref_id);
            assert!(p.ref_id.0 >= TRANSIT_REF_BASE && p.ref_id.0 < TRANSIT_REF_END);
            assert!(!is_cross_game_companion_ref(p.ref_id.0));
        }
    }
}
