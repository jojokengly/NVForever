//! SetClass (an actor's base takes another class, read back by GetIsClass and GetClass)
//! and JIP's auxiliary variables with no owner (a getter gives the unset value instead of
//! stopping the statement) on a synthetic plugin.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

#[path = "common/set_class_receivers.rs"]
mod receiver_tests;

const CLASS_A: u32 = 0x900;
const CLASS_B: u32 = 0x901;
const NPC: u32 = 0x902;
const MISC: u32 = 0x903;
const QUST_NAMED: u32 = 0x904;
const QUST_UNNAMED: u32 = 0x905;
const FLST_ALIAS: u32 = 0x906;
const MISC_B: u32 = 0x907;

fn plugin_bytes() -> Vec<u8> {
    let npc_data = [50i32.to_le_bytes().to_vec(), vec![5; 7]].concat();
    let npcs = [
        record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), sub(b"DATA", npc_data.clone())]),
        record(b"NPC_", 0, NPC, &[sub(b"EDID", z("TestNpc")), sub(b"CNAM", CLASS_A.to_le_bytes().to_vec()), sub(b"DATA", npc_data)]),
    ]
    .concat();
    let classes = [record(b"CLAS", 0, CLASS_A, &[sub(b"EDID", z("ClassA"))]), record(b"CLAS", 0, CLASS_B, &[sub(b"EDID", z("ClassB"))])].concat();
    let misc = [record(b"MISC", 0, MISC, &[sub(b"EDID", z("TestMisc"))]), record(b"MISC", 0, MISC_B, &[sub(b"EDID", z("TestMiscB"))])].concat();
    let flst = record(b"FLST", 0, FLST_ALIAS, &[
        sub(b"EDID", z("TestAliasList")),
        sub(b"LNAM", MISC.to_le_bytes().to_vec()),
        sub(b"LNAM", MISC_B.to_le_bytes().to_vec()),
    ]);
    // QUST DATA: flags (u8), priority (u8), pad (2 bytes), quest_delay (f32).
    let qdata = [vec![1u8, 0, 0, 0], 0.0f32.to_le_bytes().to_vec()].concat();
    let qusts = [
        record(
            b"QUST",
            0,
            QUST_NAMED,
            &[
                sub(b"EDID", z("TestNamedQuest")),
                sub(b"FULL", z("Test Quest")),
                sub(b"DATA", qdata.clone()),
                sub(b"QOBJ", 10i32.to_le_bytes().to_vec()),
                sub(b"NNAM", z("Do thing")),
            ],
        ),
        record(b"QUST", 0, QUST_UNNAMED, &[sub(b"EDID", z("TestUnnamedQuest")), sub(b"DATA", qdata)]),
    ]
    .concat();
    [tes4(), top(b"CLAS", &classes), top(b"NPC_", &npcs), top(b"MISC", &misc), top(b"FLST", &flst), top(b"QUST", &qusts)].concat()
}

fn with_game(f: impl FnOnce(&mut Game)) {
    let plugins = vec![Plugin::parse(&plugin_bytes(), "Classes.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = fnv_extender::new_game(&data, world, GameConfig::default());
    f(&mut g);
}

fn q(g: &mut Game, body: &str) -> f64 {
    match g.run_query(&format!("Begin Function {{ }}\n{body}\nEnd\n"), Default::default()).unwrap_or_else(|e| panic!("{body}: {e}")) {
        XVal::Num(x) => x,
        XVal::Ref(r) => f64::from(r),
        other => panic!("{body}: {other:?}"),
    }
}

/// [documented: SetClass, "Changes the class of the actor to the parameter"]
#[test]
fn set_class_changes_what_the_class_getters_read() {
    with_game(|g| {
        assert_eq!(q(g, "SetFunctionValue (TestNpc.GetIsClass ClassA)"), 1.0);
        q(g, "TestNpc.SetClass ClassB");
        assert_eq!(q(g, "SetFunctionValue (TestNpc.GetIsClass ClassB)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (TestNpc.GetIsClass ClassA)"), 0.0);
        assert_eq!(q(g, "ref r\nlet r := GetClass TestNpc\nSetFunctionValue r"), f64::from(CLASS_B));
        // Non-CLAS or null class argument aborts at runtime (even in default non-strict
        // mode) and leaves the actor's class unchanged (w4g_05).
        assert_eq!(
            g.run_query("Begin Function { }\nTestNpc.SetClass TestMisc\nSetFunctionValue 91\nEnd\n", Default::default()),
            Err("setclass requires a CLAS form".into()),
        );
        assert_eq!(
            g.run_query("ref rNull\nBegin Function { }\nlet rNull := 0\nTestNpc.SetClass rNull\nSetFunctionValue 91\nEnd\n", Default::default()),
            Err("setclass requires a CLAS form".into()),
        );
        assert_eq!(q(g, "SetFunctionValue (TestNpc.GetIsClass ClassB)"), 1.0);
    });
}

/// A getter with an empty ref variable for its owner, on a script with no calling
/// reference, gives the unset value, and the `let` takes it [documented:
/// AuxiliaryVariableGetFloat, "return 0 if the variable is not defined"; hypothesis: no
/// owner alike]; a setter gives 0 and keeps nothing.
#[test]
fn aux_variables_without_an_owner_read_as_unset() {
    with_game(|g| {
        assert_eq!(q(g, "float f\nref r\nlet f := 5\nlet f := AuxVarGetFlt \"*x\" 0 r\nSetFunctionValue f"), 0.0);
        assert_eq!(q(g, "ref r\nSetFunctionValue (AuxVarSetFlt \"*x\" 3 0 r)"), 0.0);
        assert_eq!(q(g, "ref r\nSetFunctionValue (AuxiliaryVariableGetSize \"*x\" r)"), 0.0);
        assert_eq!(q(g, "float f\nref r\nlet f := 5\nlet f := RefMapArrayGetFloat \"*m\" r\nSetFunctionValue f"), 0.0);
    });
}

/// SetFormDescription with a specifier and no value after it leaves the text as it was
/// and the script goes on; with the value the specifier is filled [observed: #2430 probe
/// 2026-11-14, Toughness: "test %.0f left" alone unchanged, with 12.6 "test 13 left"].
#[test]
fn set_form_description_needs_its_values() {
    with_game(|g| {
        let desc = |g: &mut Game| match g.run_query("Begin Function { }\nSetFunctionValue (GetFormDescription TestMisc)\nEnd\n", Default::default()).unwrap() {
            XVal::Str(s) => s,
            other => panic!("{other:?}"),
        };
        q(g, "SetFormDescription TestMisc \"nvf reset\"");
        assert_eq!(desc(g), "nvf reset");
        assert_eq!(q(g, "SetFormDescription TestMisc \"test %.0f left\"\nSetFunctionValue 7"), 7.0, "the script goes on");
        assert_eq!(desc(g), "nvf reset");
        q(g, "float f\nlet f := 12.6\nSetFormDescription TestMisc \"test %.0f left\" f");
        assert_eq!(desc(g), "test 13 left");
    });
}

/// GPCDEx answers as GetPlayerControlsDisabledAltEx [observed: #2430 probe 2026-11-14].
#[test]
fn gpcdex_reads_the_disabled_controls() {
    with_game(|g| {
        assert_eq!(q(g, "SetFunctionValue (GPCDEx 2 4)"), 0.0);
        q(g, "DisablePlayerControlsAltEx 4");
        assert_eq!(q(g, "SetFunctionValue (GPCDEx 2 4)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (GPCDEx 2 8)"), 0.0);
        assert_eq!(q(g, "SetFunctionValue (GPCDEx 1 4)"), 1.0);
        q(g, "EnablePlayerControlsAltEx 4");
        assert_eq!(q(g, "SetFunctionValue (GPCDEx 2 4)"), 0.0);
        assert_eq!(q(g, "short s\nif GPCDEx 2 4 && GPCDEx 2 8\nlet s := 1\nendif\nSetFunctionValue 3"), 3.0, "legacy if with two calls compiles");
    });
}

/// `GetQuestFlag` / `SetQuestFlag` flag 5 (shown in Pip-Boy): running named quest starts 0
/// before objectives are displayed, `SetQuestFlag q 5 1` sets 1, and `SetQuestFlag q 5 0`
/// clears back to 0 even when objectives are displayed [observed:
/// `w6d2_26_quest_flag_5_clear_and_all_bits`].
#[test]
fn set_quest_flag_5_clears_and_respects_initial_state() {
    with_game(|g| {
        q(g, "StartQuest TestNamedQuest\nStartQuest TestUnnamedQuest");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 0)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 4)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 0.0);
        q(g, "SetQuestFlag TestNamedQuest 5 1");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);
        q(g, "SetQuestFlag TestNamedQuest 5 0");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 0.0);

        // Even after an objective is displayed, explicit SetQuestFlag 5 0 stays 0.
        q(g, "SetObjectiveDisplayed TestNamedQuest 10 1");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 0.0);
        q(g, "SetQuestFlag TestNamedQuest 5 1");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);

        // Setting flag 7 does not clobber flag 5; OOB flag 8 reads 0.
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 7)"), 0.0);
        q(g, "SetQuestFlag TestNamedQuest 7 1");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 7)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 8)"), 0.0);
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestUnnamedQuest 0)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestUnnamedQuest 5)"), 0.0);
    });
}

/// Compiled-script regression exercising the `ListRemoveNth` alias and omitted-argument call
/// through the real script VM consumer [observed: `fix_qf_02_listremoventhform`].
#[test]
fn list_remove_nth_alias_and_omitted_arg_remove_index_zero() {
    with_game(|g| {
        assert_eq!(q(g, "ref r\nlet r := ListRemoveNth TestAliasList\nSetFunctionValue (r == TestMisc)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (ListGetCount TestAliasList)"), 1.0);
        assert_eq!(q(g, "ref r\nlet r := ListRemoveNth TestAliasList -1\nSetFunctionValue (r == TestMiscB)"), 1.0);
        assert_eq!(q(g, "SetFunctionValue (ListGetCount TestAliasList)"), 0.0);
        assert_eq!(q(g, "ref r\nlet r := ListRemoveNth TestAliasList\nSetFunctionValue (r == 0)"), 1.0);
    });
}

/// `GetQuestFlag` flag 5 latches to `1` once a named quest displays an objective and stays
/// `1` after `SetObjectiveDisplayed q 10 0` hides it [observed: `fix_qf_01_getquestflag`].
/// NVForever regressions: `journal_added` persists in `QuestState` snapshots, clears back
/// to `0` on `ResetQuest`, respects explicit `SetQuestFlag 5 0/1` overrides, and returns
/// `0` for null, non-quest, and nonzero unresolved FormIDs.
#[test]
fn get_quest_flag_5_latches_across_hide_reset_override_save_and_absent() {
    let mut saved_json = String::new();
    with_game(|g| {
        q(g, "StartQuest TestNamedQuest");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 0.0);

        // Displaying an objective latches flag 5; hiding it keeps flag 5 latched at 1.
        q(g, "SetObjectiveDisplayed TestNamedQuest 10 1");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);
        q(g, "SetObjectiveDisplayed TestNamedQuest 10 0");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);

        // Save snapshot preserves the journal_added latch.
        let saved = g.snapshot();
        assert!(saved.quests[&fnv_sim::FormId(QUST_NAMED)].journal_added);
        saved_json = serde_json::to_string(&saved).unwrap();

        // Explicit SetQuestFlag 5 0/1 overrides the latch.
        q(g, "SetQuestFlag TestNamedQuest 5 0");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 0.0);
        q(g, "SetQuestFlag TestNamedQuest 5 1");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);

        // Absent (0), non-quest, and genuine nonzero unresolved FormID controls all return 0.
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag 0 5)"), 0.0);
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestMisc 5)"), 0.0);
        let unresolved = 0x0099_9999u32;
        assert_ne!(unresolved, 0);
        assert!(g.world.forms.get(fnv_sim::FormId(unresolved)).is_none());
        assert_eq!(
            fnv_extender::nvse::call(g, &Default::default(), "getquestflag", None, &[XVal::Ref(unresolved), XVal::Num(5.0)]),
            Some(Ok(XVal::Num(0.0))),
            "nonzero unresolved FormID must return 0"
        );
    });

    // Reloading the snapshot into a fresh Game keeps flag 5 latched at 1.
    {
        let plugins = vec![Plugin::parse(&plugin_bytes(), "Classes.esm".into()).unwrap()];
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
        let catalogue: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &catalogue, &refs);
        let reloaded: fnv_game::game::GameSnapshot = serde_json::from_str(&saved_json).unwrap();
        let mut g2 = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() }, &reloaded).unwrap();
        fnv_extender::install();
        assert_eq!(q(&mut g2, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);
    }

    // Separate control: display -> hide -> ResetQuest -> flag 5 returns to 0.
    // (Persistence of explicit SetQuestFlag 5 0/1 overrides across ResetQuest is [hypothesis].)
    with_game(|g| {
        q(g, "StartQuest TestNamedQuest\nSetObjectiveDisplayed TestNamedQuest 10 1\nSetObjectiveDisplayed TestNamedQuest 10 0");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 1.0);
        q(g, "ResetQuest TestNamedQuest");
        assert_eq!(q(g, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 0.0);
    });

    // Winning-record override control: a later plugin removing the quest's FULL name
    // prevents the named-quest objective latch from firing on the same candidate binary.
    {
        let qdata = [vec![1u8, 0, 0, 0], 0.0f32.to_le_bytes().to_vec()].concat();
        let mut hedr = 1.34f32.to_le_bytes().to_vec();
        hedr.extend(1i32.to_le_bytes());
        hedr.extend(0x800u32.to_le_bytes());
        let override_bytes = [
            record(b"TES4", 0, 0, &[sub(b"HEDR", hedr), sub(b"MAST", z("Classes.esm")), sub(b"DATA", vec![0; 8])]),
            top(
                b"QUST",
                &record(
                    b"QUST",
                    0,
                    QUST_NAMED,
                    &[
                        sub(b"EDID", z("TestNamedQuest")),
                        sub(b"DATA", qdata),
                        sub(b"QOBJ", 10i32.to_le_bytes().to_vec()),
                        sub(b"NNAM", z("Do thing")),
                    ],
                ),
            ),
        ]
        .concat();
        let plugins = vec![
            Plugin::parse(&plugin_bytes(), "Classes.esm".into()).unwrap(),
            Plugin::parse(&override_bytes, "Override.esp".into()).unwrap(),
        ];
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
        let catalogue: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &catalogue, &refs);
        let mut g_ovr = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() });
        fnv_extender::install();
        q(&mut g_ovr, "StartQuest TestNamedQuest\nSetObjectiveDisplayed TestNamedQuest 10 1");
        assert_eq!(q(&mut g_ovr, "SetFunctionValue (GetQuestFlag TestNamedQuest 5)"), 0.0);
    }
}
