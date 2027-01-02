//! `GetAllItems` optional `typeCode`, `noNonPlayable`, `noQuestItems`, and `noEquipped`
//! exclusion flags.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use std::path::Path;

const WEAP_NORM: u32 = 0x0000_0F50;
const WEAP_NOPLAY: u32 = 0x0000_0F51;
const WEAP_QUEST: u32 = 0x0000_0F52;
const ARMO_EQUIP: u32 = 0x0000_0F53;
const CELL_MAIN: u32 = 0x0000_0F54;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let npc = record(b"NPC_", 0, 0x07, &[sub(b"EDID", z("Player"))]);
    let achr = record(b"ACHR", 0x400, 0x14, &[sub(b"EDID", z("PlayerREF")), sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]);
    let cell = record(b"CELL", 0, CELL_MAIN, &[sub(b"EDID", z("OwnGaiCell")), sub(b"DATA", vec![1])]);
    let placed = group(CELL_MAIN.to_le_bytes(), 6, &group(CELL_MAIN.to_le_bytes(), 8, &achr));

    let weap_norm = record(b"WEAP", 0, WEAP_NORM, &[sub(b"EDID", z("OwnGaiNorm")), sub(b"FULL", z("Own Norm"))]);
    let weap_noplay = record(b"WEAP", 0, WEAP_NOPLAY, &[sub(b"EDID", z("OwnGaiNoPlay")), sub(b"FULL", z("Own NoPlay"))]);
    let weap_quest = record(b"WEAP", 0, WEAP_QUEST, &[sub(b"EDID", z("OwnGaiQuest")), sub(b"FULL", z("Own Quest"))]);
    let mut bmdt = vec![0u8; 8];
    bmdt[0..4].copy_from_slice(&4u32.to_le_bytes()); // upper body slot
    let armo_equip = record(b"ARMO", 0, ARMO_EQUIP, &[sub(b"EDID", z("OwnGaiEquip")), sub(b"FULL", z("Own Equip")), sub(b"BMDT", bmdt)]);

    let mut bytes = tes4();
    bytes.extend(top(b"NPC_", &npc));
    bytes.extend(top(b"WEAP", &[weap_norm, weap_noplay, weap_quest].concat()));
    bytes.extend(top(b"ARMO", &armo_equip));
    bytes.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, placed].concat()))));

    let plugins = vec![Plugin::parse(&bytes, "OwnGetAllItems.esm".into()).unwrap()];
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
fn get_all_items_honors_non_playable_quest_and_equipped_exclusions() {
    let f = fixture();
    let mut g = game(&f);

    let out = g
        .run_query(
            r#"
            Begin Function {}
                LNSetIsPlayable 0 OwnGaiNoPlay
                SetQuestItem 1 OwnGaiQuest
                PlayerREF.AddItem OwnGaiNorm 1 1
                PlayerREF.AddItem OwnGaiNoPlay 1 1
                PlayerREF.AddItem OwnGaiQuest 1 1
                PlayerREF.AddItem OwnGaiEquip 1 1
                PlayerREF.EquipItem OwnGaiEquip 0 1
                array_var a0 = PlayerREF.GetAllItems 0 0 0 0
                array_var aNP = PlayerREF.GetAllItems 0 1 0 0
                array_var aQ = PlayerREF.GetAllItems 0 0 1 0
                array_var aEq = PlayerREF.GetAllItems 0 0 0 1
                array_var aAll = PlayerREF.GetAllItems 0 1 1 1
                array_var aWeap = PlayerREF.GetAllItems 40 1 1 0
                int m0 = ((Ar_Find OwnGaiNorm a0) >= 0) + ((Ar_Find OwnGaiNoPlay a0) >= 0) * 2 + ((Ar_Find OwnGaiQuest a0) >= 0) * 4 + ((Ar_Find OwnGaiEquip a0) >= 0) * 8
                int mNP = ((Ar_Find OwnGaiNorm aNP) >= 0) + ((Ar_Find OwnGaiNoPlay aNP) >= 0) * 2 + ((Ar_Find OwnGaiQuest aNP) >= 0) * 4 + ((Ar_Find OwnGaiEquip aNP) >= 0) * 8
                int mQ = ((Ar_Find OwnGaiNorm aQ) >= 0) + ((Ar_Find OwnGaiNoPlay aQ) >= 0) * 2 + ((Ar_Find OwnGaiQuest aQ) >= 0) * 4 + ((Ar_Find OwnGaiEquip aQ) >= 0) * 8
                int mEq = ((Ar_Find OwnGaiNorm aEq) >= 0) + ((Ar_Find OwnGaiNoPlay aEq) >= 0) * 2 + ((Ar_Find OwnGaiQuest aEq) >= 0) * 4 + ((Ar_Find OwnGaiEquip aEq) >= 0) * 8
                int mAll = ((Ar_Find OwnGaiNorm aAll) >= 0) + ((Ar_Find OwnGaiNoPlay aAll) >= 0) * 2 + ((Ar_Find OwnGaiQuest aAll) >= 0) * 4 + ((Ar_Find OwnGaiEquip aAll) >= 0) * 8
                int mWeap = ((Ar_Find OwnGaiNorm aWeap) >= 0) + ((Ar_Find OwnGaiNoPlay aWeap) >= 0) * 2 + ((Ar_Find OwnGaiQuest aWeap) >= 0) * 4 + ((Ar_Find OwnGaiEquip aWeap) >= 0) * 8
                SetFunctionValue (sv_Construct "%g|%g|%g|%g|%g|%g" m0 mNP mQ mEq mAll mWeap)
            End
            "#,
            RunCtx::default(),
        )
        .unwrap();

    assert_eq!(out, XVal::Str("15|13|11|7|1|1".into()));
}

fn tes4_with_masters(masters: &[&str]) -> Vec<u8> {
    let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
    let mut subs = vec![sub(b"HEDR", hedr)];
    for m in masters {
        subs.push(sub(b"MAST", z(m)));
        subs.push(sub(b"DATA", 0u64.to_le_bytes().to_vec()));
    }
    record(b"TES4", 1, 0, &subs)
}

#[test]
fn get_all_items_cloned_quest_override_absent_and_multi_copy_equipped() {
    const AUTH_QUEST: u32 = 0x0000_0F60;
    const OVERRIDE_ITEM: u32 = 0x0000_0F61;
    const MULTI_ARMOR: u32 = 0x0000_0F62;
    const REMAPPED_NORM: u32 = 0x0000_0F63;
    const CELL_B: u32 = 0x0000_0F64;

    let npc = record(b"NPC_", 0, 0x07, &[sub(b"EDID", z("Player"))]);
    let achr = record(b"ACHR", 0x400, 0x14, &[sub(b"EDID", z("PlayerREF")), sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]);
    let cell = record(b"CELL", 0, CELL_B, &[sub(b"EDID", z("OwnGaiCellB")), sub(b"DATA", vec![1])]);
    let placed = group(CELL_B.to_le_bytes(), 6, &group(CELL_B.to_le_bytes(), 8, &achr));

    // Authored quest item (header flag 0x0400 = Quest Item).
    let auth_quest = record(b"WEAP", 0x0400, AUTH_QUEST, &[sub(b"EDID", z("OwnAuthQuest")), sub(b"FULL", z("Auth Quest"))]);
    // Authored quest item in base plugin, overridden to non-quest in winning plugin.
    let ov_base = record(b"WEAP", 0x0400, OVERRIDE_ITEM, &[sub(b"EDID", z("OwnOvItem")), sub(b"FULL", z("Ov Base"))]);
    let remapped = record(b"WEAP", 0, REMAPPED_NORM, &[sub(b"EDID", z("OwnRemappedWeap")), sub(b"FULL", z("Remapped"))]);
    let mut bmdt = vec![0u8; 8];
    bmdt[0..4].copy_from_slice(&4u32.to_le_bytes());
    let multi_armor = record(b"ARMO", 0, MULTI_ARMOR, &[sub(b"EDID", z("OwnMultiArmo")), sub(b"FULL", z("Multi Armor")), sub(b"BMDT", bmdt)]);

    let mut base_bytes = tes4();
    base_bytes.extend(top(b"NPC_", &npc));
    base_bytes.extend(top(b"WEAP", &[auth_quest, ov_base, remapped].concat()));
    base_bytes.extend(top(b"ARMO", &multi_armor));
    base_bytes.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, placed].concat()))));

    // Winning override clears the 0x0400 quest flag on OVERRIDE_ITEM.
    let ov_win = record(b"WEAP", 0, OVERRIDE_ITEM, &[sub(b"EDID", z("OwnOvItem")), sub(b"FULL", z("Ov Winning"))]);
    let mut patch_bytes = tes4_with_masters(&["OwnGaiBase.esm"]);
    patch_bytes.extend(top(b"WEAP", &ov_win));

    let plugins = vec![
        Plugin::parse(&base_bytes, "OwnGaiBase.esm".into()).unwrap(),
        Plugin::parse(&patch_bytes, "OwnGaiPatch.esp".into()).unwrap(),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&functions).unwrap(), &json, &refs);
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() });

    let out = g
        .run_query(
            r#"
            Begin Function {}
                ref rCloneInherited = TempCloneForm OwnAuthQuest 0
                ref rCloneCleared = TempCloneForm OwnAuthQuest 0
                SetQuestItem 0 rCloneCleared
                PlayerREF.AddItem OwnAuthQuest 1 1
                PlayerREF.AddItem rCloneInherited 1 1
                PlayerREF.AddItem rCloneCleared 1 1
                PlayerREF.AddItem OwnOvItem 1 1
                PlayerREF.AddItem OwnRemappedWeap 1 1
                PlayerREF.AddItem OwnMultiArmo 2 1
                PlayerREF.EquipItem OwnMultiArmo 0 1

                array_var aQ = PlayerREF.GetAllItems 0 0 1 0
                int hasOrig = (Ar_Find OwnAuthQuest aQ) >= 0
                int hasClInh = (Ar_Find rCloneInherited aQ) >= 0
                int hasClClr = (Ar_Find rCloneCleared aQ) >= 0
                int hasOv = (Ar_Find OwnOvItem aQ) >= 0
                int hasRemap = (Ar_Find OwnRemappedWeap aQ) >= 0

                array_var aEq = PlayerREF.GetAllItems 0 0 0 1
                int hasMultiEq = (Ar_Find OwnMultiArmo aEq) >= 0

                SetFunctionValue (sv_Construct "%g|%g|%g|%g|%g|%g" hasOrig hasClInh hasClClr hasOv hasRemap hasMultiEq)
            End
            "#,
            RunCtx::default(),
        )
        .unwrap();

    // Orig & inherited clone excluded by noQuestItems; explicitly cleared clone, winning non-quest override,
    // and remapped normal item included; multi-copy equipped armor excluded by noEquipped.
    assert_eq!(out, XVal::Str("0|0|1|1|1|0".into()));

    // Absent / unknown subject record returns an empty array cleanly.
    let absent = g
        .run_query(
            r#"
            Begin Function {}
                array_var aAbsent = GetAllItems 0 1 1 1
                SetFunctionValue (Ar_Size aAbsent)
            End
            "#,
            RunCtx { self_ref: Some(fnv_sim::FormId(0x0000_0F99)), ..Default::default() },
        )
        .unwrap();
    assert_eq!(absent, XVal::Num(0.0));
}
