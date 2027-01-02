//! `AddItemAlt` `noMessage` flag: emits `EventKind::ItemAdded` with `silent: false`
//! when `noMessage` is omitted or `0`, and `silent: true` when `noMessage != 0`, across
//! player/non-player recipients, leveled lists, condition preservation, and failed adds.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::trace::EventKind;
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const ITEM_MISC: u32 = 0x0000_0F40;
const ITEM_WEAP: u32 = 0x0000_0F41;
const CELL_MAIN: u32 = 0x0000_0F42;
const CONT_BOX: u32 = 0x0000_0F43;
const CONT_REFR: u32 = 0x0000_0F44;
const LVLI_LIST: u32 = 0x0000_0F45;
const STAT_NON_ITEM: u32 = 0x0000_0F46;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let misc = record(b"MISC", 0, ITEM_MISC, &[sub(b"EDID", z("OwnAddAltMisc")), sub(b"FULL", z("Own Misc"))]);
    let mut weap_data = vec![0u8; 15];
    weap_data[0..4].copy_from_slice(&10u32.to_le_bytes()); // value
    weap_data[4..8].copy_from_slice(&100u32.to_le_bytes()); // health
    let weap = record(
        b"WEAP",
        0,
        ITEM_WEAP,
        &[sub(b"EDID", z("OwnAddAltWeap")), sub(b"FULL", z("Own Weap")), sub(b"DATA", weap_data)],
    );
    let cont = record(b"CONT", 0, CONT_BOX, &[sub(b"EDID", z("OwnAddAltCrate")), sub(b"FULL", z("Own Crate"))]);
    let stat = record(b"STAT", 0, STAT_NON_ITEM, &[sub(b"EDID", z("OwnAddAltStatic"))]);
    let mut lvlo = vec![0u8; 12];
    lvlo[0..2].copy_from_slice(&1u16.to_le_bytes()); // level 1
    lvlo[4..8].copy_from_slice(&ITEM_MISC.to_le_bytes());
    lvlo[8..10].copy_from_slice(&1u16.to_le_bytes()); // count 1
    let lvli = record(
        b"LVLI",
        0,
        LVLI_LIST,
        &[
            sub(b"EDID", z("OwnAddAltLvli")),
            sub(b"LVLD", vec![0]),
            sub(b"LVLF", vec![0]),
            sub(b"LVLO", lvlo),
        ],
    );
    let npc = record(b"NPC_", 0, 0x07, &[sub(b"EDID", z("Player"))]);
    let achr = record(b"ACHR", 0x400, 0x14, &[sub(b"EDID", z("PlayerREF")), sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]);
    let cont_refr = record(b"REFR", 0x400, CONT_REFR, &[sub(b"EDID", z("OwnAddAltCrateRef")), sub(b"NAME", CONT_BOX.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]);
    let cell = record(b"CELL", 0, CELL_MAIN, &[sub(b"EDID", z("OwnAddAltCell")), sub(b"DATA", vec![1])]);
    let placed = group(
        CELL_MAIN.to_le_bytes(),
        6,
        &[group(CELL_MAIN.to_le_bytes(), 8, &achr), group(CELL_MAIN.to_le_bytes(), 9, &cont_refr)].concat(),
    );
    let mut bytes = tes4();
    bytes.extend(top(b"NPC_", &npc));
    bytes.extend(top(b"MISC", &misc));
    bytes.extend(top(b"WEAP", &weap));
    bytes.extend(top(b"CONT", &cont));
    bytes.extend(top(b"STAT", &stat));
    bytes.extend(top(b"LVLI", &lvli));
    bytes.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, placed].concat()))));

    let plugins = vec![Plugin::parse(&bytes, "OwnAddItemAlt.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&functions).unwrap(), &json, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() })
}

#[test]
fn add_item_alt_honors_no_message_silent_flag_across_recipients_lists_and_errors() {
    let f = fixture();
    let mut g = game(&f);

    g.run_query(
        r#"
        Begin Function {}
            PlayerREF.AddItemAlt OwnAddAltMisc 2 -1 0
            PlayerREF.AddItemAlt OwnAddAltMisc 3 -1 0 0
            PlayerREF.AddItemAlt OwnAddAltMisc 4 -1 0 1
            PlayerREF.AddItemAlt OwnAddAltWeap 1 50 1 1
            PlayerREF.AddItemAlt OwnAddAltLvli 2 -1 0 1
            OwnAddAltCrateRef.AddItemAlt OwnAddAltMisc 5 -1 0 1
        End
        "#,
        RunCtx::default(),
    )
    .unwrap();

    // Negative control: adding a non-item STAT fails without emitting a spurious ItemAdded.
    let before_err_count = g.events.len();
    assert!(
        g.run_query("Begin Function {}\nPlayerREF.AddItemAlt OwnAddAltStatic 1 -1 0 0\nEnd\n", RunCtx::default()).is_err(),
        "non-item STAT must fail AddItemAlt"
    );
    assert_eq!(g.events.len(), before_err_count, "failed AddItemAlt must not emit ItemAdded");

    let added: Vec<(FormId, FormId, i32, bool)> = g
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::ItemAdded { to, item, count, silent } => Some((to, item, count, silent)),
            _ => None,
        })
        .collect();

    assert_eq!(
        added,
        vec![
            (FormId::PLAYER_REF, FormId(ITEM_MISC), 2, false),
            (FormId::PLAYER_REF, FormId(ITEM_MISC), 3, false),
            (FormId::PLAYER_REF, FormId(ITEM_MISC), 4, true),
            (FormId::PLAYER_REF, FormId(ITEM_WEAP), 1, true),
            (FormId::PLAYER_REF, FormId(ITEM_MISC), 2, true),
            (FormId(CONT_REFR), FormId(ITEM_MISC), 5, true),
        ]
    );
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_MISC)).unwrap(), 11);
    assert_eq!(g.world.item_count(FormId(CONT_REFR), FormId(ITEM_MISC)).unwrap(), 5);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_WEAP)).unwrap(), 1);
    let inv = g.world.inventory_mut(FormId::PLAYER_REF).unwrap();
    assert!(inv.is_equipped(FormId(ITEM_WEAP)));
    assert_eq!(inv.condition_in_use(FormId(ITEM_WEAP)), Some(0.5));
}
