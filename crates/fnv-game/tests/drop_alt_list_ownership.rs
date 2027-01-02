//! `DropAlt` FormList expansion & `clearOwnership`, and `DropMeAlt` `clearOwnership`.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::inventory::Extra;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const OWNER_NPC: u32 = 0x0000_0F60;
const ITEM_A: u32 = 0x0000_0F61;
const ITEM_B: u32 = 0x0000_0F62;
const LIST_DROP: u32 = 0x0000_0F63;
const CELL_MAIN: u32 = 0x0000_0F64;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let player_npc = record(b"NPC_", 0, 0x07, &[sub(b"EDID", z("Player"))]);
    let owner_npc = record(b"NPC_", 0, OWNER_NPC, &[sub(b"EDID", z("OwnDropOwner"))]);
    let player_achr = record(b"ACHR", 0x400, 0x14, &[sub(b"EDID", z("PlayerREF")), sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]);
    let cell = record(b"CELL", 0, CELL_MAIN, &[sub(b"EDID", z("OwnDropCell")), sub(b"DATA", vec![1])]);
    let placed = group(CELL_MAIN.to_le_bytes(), 6, &group(CELL_MAIN.to_le_bytes(), 8, &player_achr));

    let item_a = record(b"MISC", 0, ITEM_A, &[sub(b"EDID", z("OwnDropItemA")), sub(b"FULL", z("Own A"))]);
    let item_b = record(b"MISC", 0, ITEM_B, &[sub(b"EDID", z("OwnDropItemB")), sub(b"FULL", z("Own B"))]);
    let flst = record(
        b"FLST",
        0,
        LIST_DROP,
        &[
            sub(b"EDID", z("OwnDropList")),
            sub(b"LNAM", ITEM_A.to_le_bytes().to_vec()),
            sub(b"LNAM", ITEM_B.to_le_bytes().to_vec()),
        ],
    );

    let mut bytes = tes4();
    bytes.extend(top(b"NPC_", &[player_npc, owner_npc].concat()));
    bytes.extend(top(b"MISC", &[item_a, item_b].concat()));
    bytes.extend(top(b"FLST", &flst));
    bytes.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, placed].concat()))));

    let plugins = vec![Plugin::parse(&bytes, "OwnDropAlt.esm".into()).unwrap()];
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

fn dropped_owners(g: &Game, base: FormId) -> Vec<Option<FormId>> {
    g.world
        .created()
        .filter(|(_, s)| s.base == base && !s.deleted())
        .map(|(_, s)| s.extra.owner)
        .collect()
}

#[test]
fn drop_alt_expands_form_lists_and_honors_clear_ownership() {
    let f = fixture();
    let mut g = game(&f);
    let owned = Extra { owner: Some(FormId(OWNER_NPC)), ..Extra::default() };
    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_A), 3, owned).unwrap();
    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_B), 2, owned).unwrap();

    // First drop with clearOwnership = 0 keeps ownership on both FormList members.
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropList 1 0\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 2);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_B)).unwrap(), 1);
    assert_eq!(dropped_owners(&g, FormId(ITEM_A)), vec![Some(FormId(OWNER_NPC))]);
    assert_eq!(dropped_owners(&g, FormId(ITEM_B)), vec![Some(FormId(OWNER_NPC))]);

    // Second drop with clearOwnership = 1 clears ownership on newly dropped refs.
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropList 1 1\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 1);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_B)).unwrap(), 0);
    let owners_a = dropped_owners(&g, FormId(ITEM_A));
    let owners_b = dropped_owners(&g, FormId(ITEM_B));
    assert_eq!(owners_a.len(), 2);
    assert_eq!(owners_b.len(), 2);
    assert!(owners_a.contains(&None), "DropAlt clearOwnership=1 must clear owner on ItemA: {owners_a:?}");
    assert!(owners_b.contains(&None), "DropAlt clearOwnership=1 must clear owner on ItemB: {owners_b:?}");
}

#[test]
fn drop_me_alt_honors_clear_ownership() {
    let f = fixture();
    let mut g = game(&f);
    let owned = Extra { owner: Some(FormId(OWNER_NPC)), ..Extra::default() };
    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_A), 2, owned).unwrap();

    g.run_query(
        r#"
        Begin Function {}
            array_var aRefs = PlayerREF.GetInvRefsForItem OwnDropItemA
            ref rInv = aRefs[0]
            rInv.DropMeAlt 1 0
            rInv.DropMeAlt 1 1
        End
        "#,
        RunCtx::default(),
    )
    .unwrap();

    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);
    let owners = dropped_owners(&g, FormId(ITEM_A));
    assert_eq!(owners.len(), 2);
    assert!(owners.contains(&Some(FormId(OWNER_NPC))), "DropMeAlt clearOwnership=0 must preserve owner: {owners:?}");
    assert!(owners.contains(&None), "DropMeAlt clearOwnership=1 must clear owner: {owners:?}");
}

#[test]
fn drop_alt_ondrop_ordering_duplicate_and_missing_list_members() {
    const LIST_DUP: u32 = 0x0000_0F65;
    const LIST_MISSING: u32 = 0x0000_0F66;
    const ABSENT_ITEM: u32 = 0x0000_0F69;

    let player_npc = record(b"NPC_", 0, 0x07, &[sub(b"EDID", z("Player"))]);
    let owner_npc = record(b"NPC_", 0, OWNER_NPC, &[sub(b"EDID", z("OwnDropOwner"))]);
    let player_achr = record(b"ACHR", 0x400, 0x14, &[sub(b"EDID", z("PlayerREF")), sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]);
    let cell = record(b"CELL", 0, CELL_MAIN, &[sub(b"EDID", z("OwnDropCell")), sub(b"DATA", vec![1])]);
    let placed = group(CELL_MAIN.to_le_bytes(), 6, &group(CELL_MAIN.to_le_bytes(), 8, &player_achr));

    let item_a = record(b"MISC", 0, ITEM_A, &[sub(b"EDID", z("OwnDropItemA")), sub(b"FULL", z("Own A"))]);
    let item_b = record(b"MISC", 0, ITEM_B, &[sub(b"EDID", z("OwnDropItemB")), sub(b"FULL", z("Own B"))]);
    let flst_dup = record(
        b"FLST",
        0,
        LIST_DUP,
        &[
            sub(b"EDID", z("OwnDropDupList")),
            sub(b"LNAM", ITEM_A.to_le_bytes().to_vec()),
            sub(b"LNAM", ITEM_A.to_le_bytes().to_vec()),
        ],
    );
    let flst_missing = record(
        b"FLST",
        0,
        LIST_MISSING,
        &[
            sub(b"EDID", z("OwnDropMissingList")),
            sub(b"LNAM", ITEM_B.to_le_bytes().to_vec()),
            sub(b"LNAM", ABSENT_ITEM.to_le_bytes().to_vec()),
        ],
    );

    let mut bytes = tes4();
    bytes.extend(top(b"NPC_", &[player_npc, owner_npc].concat()));
    bytes.extend(top(b"MISC", &[item_a, item_b].concat()));
    bytes.extend(top(b"FLST", &[flst_dup, flst_missing].concat()));
    bytes.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, placed].concat()))));

    let plugins = vec![Plugin::parse(&bytes, "OwnDropAltEvents.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&functions).unwrap(), &json, &refs);
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() });

    let owned = Extra { owner: Some(FormId(OWNER_NPC)), ..Extra::default() };
    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_A), 3, owned).unwrap();

    g.run_source(
        r#"
        SetEventHandler "OnDrop" (Begin Function {ref rActor, ref rDropped}
            ref rOwner = rDropped.GetOwner
            int iHasOwner = rOwner != 0
            PrintC "%i|%g" rActor iHasOwner
        End)
        PlayerREF.DropAlt OwnDropMissingList 1 1
        "#,
        RunCtx::default(),
    )
    .unwrap();
    // 1) Missing/absent list members drop nothing and fire 0 OnDrop events.
    assert!(g.console_out.is_empty(), "missing list members must not fire OnDrop: {:?}", g.console_out);

    // 2) Single drop with clearOwnership = 0 fires OnDrop once seeing owner intact (1).
    // 3) Duplicate FormList [ItemA, ItemA] drops 1 per entry (2 total) with clearOwnership = 1,
    //    clearing ownership BEFORE note_created & OnDrop so both handlers observe owner == 0 (0).
    g.run_source(
        r#"
        PlayerREF.DropAlt OwnDropItemA 1 0
        PlayerREF.DropAlt OwnDropDupList 1 1
        "#,
        RunCtx::default(),
    )
    .unwrap();

    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);
    assert_eq!(g.console_out, ["00000014|1", "00000014|0", "00000014|0"]);
}

#[test]
fn drop_alt_omitted_zero_and_negative_quantity_drop_all() {
    let f = fixture();
    let mut g = game(&f);
    let owned = Extra { owner: Some(FormId(OWNER_NPC)), ..Extra::default() };

    // 1) Omitted quantity drops the entire stack of a single item.
    g.world.add_item(FormId::PLAYER_REF, FormId(ITEM_A), 3).unwrap();
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropItemA\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);

    // 2) Zero quantity drops the entire stack of a single item.
    g.world.add_item(FormId::PLAYER_REF, FormId(ITEM_A), 4).unwrap();
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropItemA 0\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);

    // 3) Negative quantity drops the entire stack of a single item.
    g.world.add_item(FormId::PLAYER_REF, FormId(ITEM_A), 2).unwrap();
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropItemA -3\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);

    // 4) Omitted, zero, and negative quantities drop the entire stack of every FormList member.
    g.world.add_item(FormId::PLAYER_REF, FormId(ITEM_A), 3).unwrap();
    g.world.add_item(FormId::PLAYER_REF, FormId(ITEM_B), 2).unwrap();
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropList\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_B)).unwrap(), 0);

    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_A), 2, owned).unwrap();
    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_B), 3, owned).unwrap();
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropList 0 1\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_B)).unwrap(), 0);
    assert!(dropped_owners(&g, FormId(ITEM_A)).iter().all(Option::is_none));
    assert!(dropped_owners(&g, FormId(ITEM_B)).iter().all(Option::is_none));

    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_A), 2, owned).unwrap();
    g.world.add_item_extra(FormId::PLAYER_REF, FormId(ITEM_B), 2, owned).unwrap();
    g.run_query("Begin Function {}\nPlayerREF.DropAlt OwnDropList -1 1\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_A)).unwrap(), 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_B)).unwrap(), 0);
    assert!(dropped_owners(&g, FormId(ITEM_A)).iter().all(Option::is_none));
    assert!(dropped_owners(&g, FormId(ITEM_B)).iter().all(Option::is_none));
}

#[test]
fn drop_alt_and_drop_me_alt_run_item_ondrop_block_alongside_event_handler() {
    const GLOB_DROP_COUNT: u32 = 0x0000_0F70;
    const ITEM_SCRIPT: u32 = 0x0000_0F71;
    const SCRIPTED_ITEM: u32 = 0x0000_0F72;

    let player_npc = record(b"NPC_", 0, 0x07, &[sub(b"EDID", z("Player"))]);
    let owner_npc = record(b"NPC_", 0, OWNER_NPC, &[sub(b"EDID", z("OwnDropOwner"))]);
    let player_achr = record(
        b"ACHR",
        0x400,
        0x14,
        &[sub(b"EDID", z("PlayerREF")), sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])],
    );
    let cell = record(b"CELL", 0, CELL_MAIN, &[sub(b"EDID", z("OwnDropCell")), sub(b"DATA", vec![1])]);
    let placed = group(CELL_MAIN.to_le_bytes(), 6, &group(CELL_MAIN.to_le_bytes(), 8, &player_achr));

    let glob = record(
        b"GLOB",
        0,
        GLOB_DROP_COUNT,
        &[sub(b"EDID", z("OwnDropBlockCount")), sub(b"FNAM", vec![b'f']), sub(b"FLTV", 0.0f32.to_le_bytes().to_vec())],
    );
    // Begin OnDrop PlayerREF ; set OwnDropBlockCount to OwnDropBlockCount + 1 ; End
    let inc_glob = set(var(b'G', 1), ex(&[var(b'G', 1), a("1"), a("+")]));
    let body = script(&[(0x06, Some([le16(1), vec![b'r'], le16(2)].concat()), inc_glob)]);
    let scpt_subs = [vec![sub(b"EDID", z("OwnDropItemScript"))], unit(0, &body, &[], &[GLOB_DROP_COUNT, 0x14])].concat();
    let scpt = record(b"SCPT", 0, ITEM_SCRIPT, &scpt_subs);

    let item = record(
        b"MISC",
        0,
        SCRIPTED_ITEM,
        &[
            sub(b"EDID", z("OwnDropScriptedItem")),
            sub(b"FULL", z("Own Scripted")),
            sub(b"SCRI", ITEM_SCRIPT.to_le_bytes().to_vec()),
        ],
    );

    let mut bytes = tes4();
    bytes.extend(top(b"GLOB", &glob));
    bytes.extend(top(b"SCPT", &scpt));
    bytes.extend(top(b"NPC_", &[player_npc, owner_npc].concat()));
    bytes.extend(top(b"MISC", &item));
    bytes.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, placed].concat()))));

    let plugins = vec![Plugin::parse(&bytes, "OwnDropBlock.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&functions).unwrap(), &json, &refs);
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() });

    let owned = Extra { owner: Some(FormId(OWNER_NPC)), ..Extra::default() };
    g.world.add_item_extra(FormId::PLAYER_REF, FormId(SCRIPTED_ITEM), 2, owned).unwrap();

    g.run_source(
        r#"
        SetEventHandler "OnDrop" (Begin Function {ref rActor, ref rDropped}
            ref rOwner = rDropped.GetOwner
            int iHasOwner = rOwner != 0
            PrintC "%i|%g" rActor iHasOwner
        End)
        PlayerREF.DropAlt OwnDropScriptedItem 1 1
        "#,
        RunCtx::default(),
    )
    .unwrap();

    assert_eq!(g.world.global(FormId(GLOB_DROP_COUNT)).unwrap(), 1.0, "DropAlt must run the item's Begin OnDrop block");
    assert_eq!(g.console_out, ["00000014|0"], "DropAlt must clear ownership before SetEventHandler OnDrop without double-dispatch");

    g.run_query(
        r#"
        Begin Function {}
            array_var aRefs = PlayerREF.GetInvRefsForItem OwnDropScriptedItem
            ref rInv = aRefs[0]
            rInv.DropMeAlt 1 1
        End
        "#,
        RunCtx::default(),
    )
    .unwrap();

    assert_eq!(g.world.global(FormId(GLOB_DROP_COUNT)).unwrap(), 2.0, "DropMeAlt must run the item's Begin OnDrop block");
    assert_eq!(g.console_out, ["00000014|0", "00000014|0"], "DropMeAlt must clear ownership before SetEventHandler OnDrop without double-dispatch");
}
