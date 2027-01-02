//! Integration tests for Native MCM (Phases 1–3):
//! - Virtual 19-child `StartMenu/MCM` tree (zero external `MCM.xml` files)
//! - Synthetic `The Mod Configuration Menu.esp` shim (`IsModLoaded`, `GetModIndex`,
//!   `GetFormFromMod` / `BuildRef` for `0x0AE6` `MCMMods` and `0x0B0D` `MCMVersion`)
//! - `McmDriver` state-machine handshakes (`open`, `select_mod`, `activate_option`,
//!   scale modal `_ShowScale` 1->2 + `commit_scale`, `MCM_Info` via `StartMenu/MCM/*:9/string`)
//! - Vanilla-unchanged guarantee when `GameConfig::native_mcm == false`
//! - Native MCM Extender (`Data/MCM/*.json`) `auxVar` + `uiTrait` + `configINI` round-trip.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{menus, Game, GameConfig, InstKey, RunCtx};
use fnv_game::mcm_driver::{McmDriver, McmOptionType};
use fnv_game::mcm_json::{
    parse_mcm_json, parse_translation_ini, read_option_value, read_option_value_cached,
    requirements_met, write_option_value_cached, IniCache, McmJsonOption, McmJsonRequirement,
    McmJsonVar, MAX_VAR_KEY_INDEX,
};
use fnv_game::mcm_shim::{
    effective_mcm_mod_index, has_registered_legacy_mods, real_mcm_mod_index,
    should_suppress_quest, should_suppress_scriptrunner_file, synthetic_form_sig,
    synthetic_global_value, synthetic_shim_active, synthetic_slot_occupied,
    MCM_PLUGIN_NAME, SYNTHETIC_MCM_MODS_LIST, SYNTHETIC_MCM_MOD_INDEX,
    SYNTHETIC_MCM_VERSION_GLOBAL,
};
use fnv_game::{ui_loading, GameData};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use fnv_ui::MemSource;
use serde_json::Value as Json;
use std::collections::BTreeMap;

const QUEST: u32 = 0x0100_0800;
const SCRIPT: u32 = 0x0100_0900;
const REG_ITEM: u32 = 0x0100_0A00;

/// Realistic legacy MCM mod script (combines FOV Slider + JAM patterns):
/// - Checks `IsModLoaded "The Mod Configuration Menu.esp"`
/// - Registers `REG_ITEM` on `MCMMods` (`0x0AE6`) via `GetFormFromMod`
/// - Populates a toggle option (type 5) + scale option (type 2) + `StartMenu/MCM/*:9/string`
/// - Handles `_NewValue` and `_ShowScale` 1 -> 2 handshake.
const SOURCE: &str = r#"scn NativeMcmProbeScript
short iRegistered
short iToggle
float fFov
short iModIdx
ref rList

Begin MenuMode 1013
  if IsModLoaded "The Mod Configuration Menu.esp" == 0
    return
  endif
  if iRegistered == 0
    set iModIdx to GetModIndex "The Mod Configuration Menu.esp"
    let rList := GetFormFromMod "The Mod Configuration Menu.esp" "0AE6"
    ListAddForm rList NativeMcmItem
    set iRegistered to 1
  endif
  if GetMCMFloat 0 0 "_ActiveMod" != GetSelfModIndex
    return
  endif
  if GetMCMFloat 0 0 "_Reset" == 1
    SetMCMFloat 0 0 "_Reset" 0
    SetMCMString 1 1 "_title" "Enable Feature"
    SetMCMFloat 1 1 "_enable" 1
    SetMCMFloat 1 1 "_type" 5
    SetMCMFloat 1 1 "_value" iToggle
    SetMCMString 1 2 "_title" "Field of View"
    SetMCMFloat 1 2 "_enable" 1
    SetMCMFloat 1 2 "_type" 2
    SetMCMFloat 1 2 "_value" fFov
    SetUIString "StartMenu/MCM/*:9/string" "Native MCM help line"
  endif
  if GetMCMFloat 0 0 "_ShowScale" == 1
    SetMCMFloat 0 0 "_ShowScale" 2
    SetUIString "StartMenu/MCM/*:2/_Title" "Field of View"
    SetUIFloat "StartMenu/MCM/_Value" fFov
    SetUIFloat "StartMenu/MCM/_ValueMin" 50
    SetUIFloat "StartMenu/MCM/_ValueMax" 120
    SetUIFloat "StartMenu/MCM/_ValueIncrement" 5
    SetUIFloat "StartMenu/MCM/_ValueDecimal" 0
  endif
  if GetMCMFloat 0 0 "_NewValue" == 1
    SetMCMFloat 0 0 "_NewValue" 0
    if GetMCMFloat 0 0 "_ActiveOption" == 1
      set iToggle to GetMCMFloat 0 0 "_Value"
    elseif GetMCMFloat 0 0 "_ActiveOption" == 2
      set fFov to GetMCMFloat 0 0 "_Value"
    endif
    SetMCMFloat 0 0 "_Reset" 1
  endif
End
"#;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let bytes = script(&[(0, None, st(0x7FFF, &le16(0)))]);
    let mut subs = unit(
        1,
        &bytes,
        &[
            (1, "iRegistered", 1),
            (2, "iToggle", 1),
            (3, "fFov", 0),
            (4, "iModIdx", 1),
            (5, "rList", 0),
        ],
        &[REG_ITEM],
    );
    subs.push(sub(b"SCTX", SOURCE.as_bytes().to_vec()));
    let scpt = record(
        b"SCPT",
        0,
        SCRIPT & 0xFF_FFFF,
        &[vec![sub(b"EDID", z("NativeMcmProbeScript"))], subs].concat(),
    );
    let data = sub(b"DATA", [vec![1u8, 0, 0, 0], 0.01f32.to_le_bytes().to_vec()].concat());
    let qust = record(
        b"QUST",
        0,
        QUEST & 0xFF_FFFF,
        &[
            sub(b"EDID", z("NativeMcmProbeQuest")),
            sub(b"SCRI", (SCRIPT & 0xFF_FFFF).to_le_bytes().to_vec()),
            data,
        ],
    );
    let misc_data = sub(b"DATA", [42i32.to_le_bytes().to_vec(), 0.0f32.to_le_bytes().to_vec()].concat());
    let misc = record(
        b"MISC",
        0,
        REG_ITEM & 0xFF_FFFF,
        &[sub(b"EDID", z("NativeMcmItem")), sub(b"FULL", z("Probe Mod")), misc_data],
    );
    let plugin = [
        tes4(),
        top(b"SCPT", &scpt),
        top(b"QUST", &qust),
        top(b"MISC", &misc),
    ]
    .concat();
    let plugins = vec![
        Plugin::parse(&tes4(), "Base.esm".into()).unwrap(),
        Plugin::parse(&plugin, "ProbeMod.esp".into()).unwrap(),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);
    Fixture { data, forms, refs }
}

/// #11462: the list a mod puts itself on in the start menu's frames is the session's, so a
/// save read after them leaves it listed, as MCM's own list does.
#[test]
fn a_legacy_mod_stays_listed_through_a_load() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let game = || fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    let mut before = game();
    before.list_edits.insert(SYNTHETIC_MCM_MODS_LIST, vec![FormId(REG_ITEM)]);
    let mut after = game();
    after.put_session(before.take_session());
    assert_eq!(after.list_edits.get(&SYNTHETIC_MCM_MODS_LIST), Some(&vec![FormId(REG_ITEM)]));
    assert!(fnv_game::mcm_shim::has_registered_legacy_mods(&after));
}

#[test]
fn native_mcm_runs_legacy_mod_with_zero_mcm_files() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();

    // Open Native MCM — mounts virtual 19-child tree with zero XML files on disk.
    g.menu = Some(menus::START);
    McmDriver::open(&mut g);
    g.frames(2);

    // Verify synthetic shim answered IsModLoaded, GetModIndex (254), and registered REG_ITEM in 0xFE000AE6.
    let key = InstKey::Quest { quest: FormId(QUEST) };
    assert_eq!(g.var(key, 1).num(), 1.0); // iRegistered
    assert_eq!(g.var(key, 4).num(), f64::from(SYNTHETIC_MCM_MOD_INDEX)); // iModIdx
    assert_eq!(g.var(key, 5).as_form(), Some(SYNTHETIC_MCM_MODS_LIST.0)); // rList

    let snap = McmDriver::snapshot(&g);
    assert!(snap.open);
    assert_eq!(snap.mods.len(), 1);
    assert_eq!(snap.mods[0].name, "Probe Mod");
    assert_eq!(snap.mods[0].mod_index, 1);

    // Select the mod and tick MenuMode 1013 so it populates its page.
    McmDriver::select_mod(&mut g, 1, 0);
    g.frames(2);
    let snap = McmDriver::snapshot(&g);
    assert_eq!(snap.options.len(), 2);
    assert_eq!(snap.options[0].title, "Enable Feature");
    assert_eq!(snap.options[0].kind, McmOptionType::Checkbox);
    assert_eq!(snap.options[1].title, "Field of View");
    assert_eq!(snap.options[1].kind, McmOptionType::ScaleInt);
    assert_eq!(snap.info_text, "Native MCM help line");

    // Flip toggle option 1 -> mod updates iToggle to 1.
    McmDriver::activate_option(&mut g, 1);
    g.frames(2);
    assert_eq!(g.var(key, 2).num(), 1.0); // iToggle

    // Activate scale option 2 -> mod opens scale modal (_ShowScale 1 -> 2).
    McmDriver::activate_option(&mut g, 2);
    g.frames(2);
    let snap = McmDriver::snapshot(&g);
    let scale = snap.scale_modal.expect("scale modal opened");
    assert_eq!(scale.title, "Field of View");
    assert_eq!(scale.mins[0], 50.0);
    assert_eq!(scale.maxs[0], 120.0);
    assert_eq!(scale.increments[0], 5.0);

    // Commit new FOV value 95 -> mod updates fFov.
    McmDriver::commit_scale(&mut g, [95.0, 0.0, 0.0], false);
    g.frames(2);
    assert_eq!(g.var(key, 3).num(), 95.0); // fFov
}

fn eval(g: &mut Game<'_>, expr: &str) -> fnv_script::vm::XVal {
    g.run_query(
        &format!("scn NativeMcmEval\nBegin Function {{}}\nSetFunctionValue ({expr})\nEnd\n"),
        RunCtx::default(),
    )
    .unwrap()
}

#[test]
fn vanilla_default_leaves_absent_mcm_unloaded() {
    let f = fixture();
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    g.menu = Some(menus::START);
    g.frames(2);
    let key = InstKey::Quest { quest: FormId(QUEST) };
    // With native_mcm = false (default), IsModLoaded returns 0 and the mod does not register.
    assert!(!g.cfg.native_mcm);
    assert_eq!(g.var(key, 1).num(), 0.0);
    assert!(!synthetic_shim_active(&g));
    assert_eq!(effective_mcm_mod_index(&g), None);
    assert_eq!(synthetic_form_sig(&g, SYNTHETIC_MCM_MODS_LIST), None);
    assert_eq!(synthetic_global_value(&g, SYNTHETIC_MCM_VERSION_GLOBAL), None);
    assert!(!has_registered_legacy_mods(&g));
    assert!(!should_suppress_scriptrunner_file(g.cfg.native_mcm, "nvse/plugins/scripts/gr_mcmextender.txt"));
    assert!(g.ui_tree.find_tile("StartMenu/MCM").is_none());

    // Direct script queries also see MCM absent (GetModIndex=255, IsModLoaded=0, BuildRef=0).
    assert_eq!(eval(&mut g, r#"GetModIndex "The Mod Configuration Menu.esp""#).num().unwrap(), 255.0);
    assert_eq!(eval(&mut g, r#"IsModLoaded "The Mod Configuration Menu.esp""#).num().unwrap(), 0.0);
    assert_eq!(eval(&mut g, "BuildRef 254 2790"), fnv_script::vm::XVal::Ref(0));
}

#[test]
fn synthetic_shim_refuses_occupied_0xfe_slot_in_255_plugin_load_order() {
    // Build a full 255-plugin load order (indices 0..=254) without MCM ESP, where the real
    // plugin at index 254 (0xFE) owns a real GLOB at 0xFE000B0D (42.0) and a real MISC at
    // 0xFE000AE6. Synthetic 0xFE activation must be refused so neither form is aliased.
    let mut plugins = Vec::with_capacity(255);
    plugins.push(Plugin::parse(&tes4(), "Base.esm".into()).unwrap());
    for idx in 1..254 {
        plugins.push(Plugin::parse(&tes4(), format!("Filler{idx:03}.esp")).unwrap());
    }
    let real_glob = record(
        b"GLOB",
        0,
        0x0B0D,
        &[
            sub(b"EDID", z("RealSlot254Global")),
            sub(b"FNAM", vec![b'f']),
            sub(b"FLTV", 42.0f32.to_le_bytes().to_vec()),
        ],
    );
    let real_misc = record(
        b"MISC",
        0,
        0x0AE6,
        &[sub(b"EDID", z("RealSlot254Misc")), sub(b"FULL", z("Real Item"))],
    );
    let slot254_bytes = [tes4(), top(b"GLOB", &real_glob), top(b"MISC", &real_misc)].concat();
    plugins.push(Plugin::parse(&slot254_bytes, "Slot254.esp".into()).unwrap());
    assert_eq!(plugins.len(), 255);

    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);

    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.new_game();

    assert!(synthetic_slot_occupied(&g));
    assert!(!synthetic_shim_active(&g));
    assert_eq!(effective_mcm_mod_index(&g), None);
    assert_eq!(synthetic_form_sig(&g, SYNTHETIC_MCM_MODS_LIST), None);
    assert_eq!(synthetic_global_value(&g, SYNTHETIC_MCM_VERSION_GLOBAL), None);

    // Real plugin forms at 0xFE000AE6 and 0xFE000B0D remain intact and are NOT shadowed.
    assert_eq!(g.data.sig(SYNTHETIC_MCM_MODS_LIST), Some(*b"MISC"));
    assert_eq!(g.world.global(SYNTHETIC_MCM_VERSION_GLOBAL).unwrap(), 42.0);
    assert_eq!(eval(&mut g, "GetGlobalValue RealSlot254Global").num().unwrap(), 42.0);
    assert_eq!(eval(&mut g, r#"GetModIndex "The Mod Configuration Menu.esp""#).num().unwrap(), 255.0);
    assert_eq!(eval(&mut g, r#"IsModLoaded "The Mod Configuration Menu.esp""#).num().unwrap(), 0.0);
}

#[test]
fn mcm_driver_snapshot_rejects_invalid_scale_bounds() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();
    McmDriver::open(&mut g);

    // Reversed bounds (min > max) -> scale_modal must be rejected gracefully (None).
    g.ui_tree.set("StartMenu/MCM/_ShowScale", fnv_ui::Value::Num(2.0));
    g.ui_tree.set("StartMenu/MCM/_Value", fnv_ui::Value::Num(50.0));
    g.ui_tree.set("StartMenu/MCM/_ValueMin", fnv_ui::Value::Num(100.0));
    g.ui_tree.set("StartMenu/MCM/_ValueMax", fnv_ui::Value::Num(10.0));
    g.ui_tree.set("StartMenu/MCM/_ValueIncrement", fnv_ui::Value::Num(1.0));
    assert!(McmDriver::snapshot(&g).scale_modal.is_none());

    // Zero or negative increment -> rejected gracefully (None).
    g.ui_tree.set("StartMenu/MCM/_ValueMin", fnv_ui::Value::Num(10.0));
    g.ui_tree.set("StartMenu/MCM/_ValueMax", fnv_ui::Value::Num(100.0));
    g.ui_tree.set("StartMenu/MCM/_ValueIncrement", fnv_ui::Value::Num(0.0));
    assert!(McmDriver::snapshot(&g).scale_modal.is_none());
    g.ui_tree.set("StartMenu/MCM/_ValueIncrement", fnv_ui::Value::Num(-5.0));
    assert!(McmDriver::snapshot(&g).scale_modal.is_none());

    // NaN / infinite bounds -> rejected gracefully (None).
    g.ui_tree.set("StartMenu/MCM/_ValueIncrement", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/_ValueMax", fnv_ui::Value::Num(f64::NAN));
    assert!(McmDriver::snapshot(&g).scale_modal.is_none());
    g.ui_tree.set("StartMenu/MCM/_ValueMax", fnv_ui::Value::Num(f64::INFINITY));
    assert!(McmDriver::snapshot(&g).scale_modal.is_none());
}

#[test]
fn native_mcm_json_binds_auxvar_uitrait_and_ini() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();
    McmDriver::open(&mut g);

    let json = r#"{
        "modName": "DemoMenu",
        "displayName": "$name",
        "saveFile": "DemoMenu_Config.ini",
        "submenus": {
            "1": {
                "listTitle": "View",
                "options": {
                    "1": {
                        "title": "$primary",
                        "type": 2,
                        "enable": 1,
                        "vars": [{
                            "form": "00000014",
                            "auxVar": "*_DemoMenu_Val1",
                            "key": 0,
                            "configINI": "View:Primary",
                            "uiTrait": "StartMenu/MCM/_Value",
                            "default": 75
                        }],
                        "scale": { "valueMin": 10, "valueMax": 160, "valueIncrement": 1, "valueDecimal": 0 }
                    }
                }
            }
        }
    }"#;
    let tr: BTreeMap<String, String> = parse_translation_ini("$name=Demo View Menu\n$primary=Primary Angle\n");
    let m = parse_mcm_json(json, &tr).unwrap();
    let opt = &m.submenus[0].options[0];
    let tmp = std::env::temp_dir().join(format!("nvf-mcm-json-int-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // Default value before any write.
    assert_eq!(read_option_value(&g, m.save_file.as_deref(), opt, Some(&tmp)), 75.0);

    // Cached write 102 -> updates AuxVar, uiTrait, INI, and IniCache simultaneously.
    let mut cache = IniCache::default();
    write_option_value_cached(&mut g, m.save_file.as_deref(), opt, 102.0, Some(&tmp), &mut cache);
    assert_eq!(read_option_value_cached(&g, m.save_file.as_deref(), opt, Some(&tmp), &mut cache), 102.0);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value"), Some(102.0));
    assert!(tmp.join("DemoMenu_Config.ini").exists());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn native_mcm_json_rejects_and_guards_out_of_range_var_keys() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();

    let json = format!(
        r#"{{
            "modName": "SampleKeyBounds",
            "displayName": "Sample Key Bounds",
            "submenus": {{
                "1": {{
                    "listTitle": "Bounds",
                    "options": {{
                        "1": {{ "title": "Huge1e12", "type": 2, "vars": [{{ "form": "00000014", "auxVar": "*_Sample_B", "key": 1e12, "default": 1 }}] }},
                        "2": {{ "title": "Saturating1e30", "type": 2, "vars": [{{ "form": "00000014", "auxVar": "*_Sample_B", "key": 1e30, "default": 2 }}] }},
                        "3": {{ "title": "Negative", "type": 2, "vars": [{{ "form": "00000014", "auxVar": "*_Sample_B", "key": -1, "default": 3 }}] }},
                        "4": {{ "title": "AboveMax", "type": 2, "vars": [{{ "form": "00000014", "auxVar": "*_Sample_B", "key": {}, "default": 4 }}] }},
                        "5": {{ "title": "AtMax", "type": 2, "vars": [{{ "form": "00000014", "auxVar": "*_Sample_B", "key": {}, "default": 5 }}] }}
                    }}
                }}
            }}
        }}"#,
        MAX_VAR_KEY_INDEX + 1,
        MAX_VAR_KEY_INDEX
    );
    let m = parse_mcm_json(&json, &BTreeMap::new()).unwrap();
    let opts = &m.submenus[0].options;
    assert_eq!(opts.len(), 1);
    assert_eq!(opts[0].title, "AtMax");

    let mut cache = IniCache::default();
    write_option_value_cached(&mut g, None, &opts[0], 42.0, None, &mut cache);
    assert_eq!(read_option_value_cached(&g, None, &opts[0], None, &mut cache), 42.0);

    // Direct writer guard: even bypassing parse_mcm_json with MAX_VAR_KEY_INDEX + 1 or usize::MAX
    // must neither allocate nor panic.
    for bad_key in [MAX_VAR_KEY_INDEX + 1, usize::MAX] {
        let bad_opt = McmJsonOption {
            id: 99,
            title: "DirectBad".into(),
            mouse: String::new(),
            kind: McmOptionType::ScaleInt,
            enabled: true,
            visible_disabled: false,
            indent: 0,
            suffix: String::new(),
            scale: None,
            scales: Vec::new(),
            strings: Vec::new(),
            static_string: None,
            image: None,
            vars: vec![McmJsonVar {
                form: Some("00000014".into()),
                aux_var: Some("*_Sample_Direct".into()),
                key: bad_key,
                config_ini: None,
                ini_path: None,
                global: None,
                ui_trait: None,
                num_var: None,
                default: 9.0,
                has_default: true,
            }],
            call: None,
        };
        write_option_value_cached(&mut g, None, &bad_opt, 123.0, None, &mut cache);
        assert!(g
            .ext
            .jip
            .aux
            .get(&0x14)
            .and_then(|m| m.get("*_sample_direct"))
            .is_none());
    }
}

#[test]
fn native_mcm_json_rejects_path_traversal_and_absolute_paths() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();

    let tmp = std::env::temp_dir().join(format!("nvf-mcm-json-escape-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let config_dir = tmp.join("config");
    let data_dir = tmp.join("data");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    let outside_ini = tmp.join("escaped.ini");
    std::fs::write(tmp.join("present.txt"), "sentinel").unwrap();

    let abs_ini = outside_ini.to_string_lossy().replace('\\', "/");
    for json in [
        r#"{
            "modName": "EscSave",
            "saveFile": "../escaped.ini",
            "submenus": { "1": { "listTitle": "T", "options": {
                "1": { "title": "O", "type": 2, "vars": [{ "configINI": "Main:V", "default": 1 }] }
            }}}
        }"#.to_owned(),
        format!(
            r#"{{
                "modName": "EscIniPath",
                "saveFile": "safe.ini",
                "submenus": {{ "1": {{ "listTitle": "T", "options": {{
                    "1": {{ "title": "O", "type": 2, "vars": [{{ "iniPath": "{abs_ini}", "configINI": "Main:V", "default": 1 }}] }}
                }}}}}}
            }}"#
        ),
        r#"{
            "modName": "EscWinSep",
            "saveFile": "..\\escaped.ini",
            "submenus": { "1": { "listTitle": "T", "options": {
                "1": { "title": "O", "type": 2, "vars": [{ "configINI": "Main:V", "default": 1 }] }
            }}}
        }"#.to_owned(),
    ] {
        let m = parse_mcm_json(&json, &BTreeMap::new()).unwrap();
        let opt = &m.submenus[0].options[0];
        let mut cache = IniCache::default();
        write_option_value_cached(&mut g, m.save_file.as_deref(), opt, 99.0, Some(&config_dir), &mut cache);
        assert!(!outside_ini.exists(), "mod {} must not write outside config_dir", m.mod_name);
        assert!(!config_dir.join("safe.ini").exists(), "unsafe iniPath must fail closed in {}", m.mod_name);
        assert_eq!(cache.load_count(), 0);
        assert_eq!(read_option_value_cached(&g, m.save_file.as_deref(), opt, Some(&config_dir), &mut cache), 1.0);
    }

    // requirements[].file must also reject parent traversal and absolute paths even if the target exists.
    let abs_present = tmp.join("present.txt").to_string_lossy().replace('\\', "/");
    assert!(!requirements_met(&g, Some(&data_dir), &[McmJsonRequirement::File("../present.txt".into())]));
    assert!(!requirements_met(&g, Some(&data_dir), &[McmJsonRequirement::File(r"..\present.txt".into())]));
    assert!(!requirements_met(&g, Some(&data_dir), &[McmJsonRequirement::File(abs_present)]));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn native_mcm_json_requirements_resolve_supported_dlls_and_reject_unknown() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();

    assert!(requirements_met(
        &g,
        None,
        &[
            McmJsonRequirement::Plugin("ProbeMod.esp".into()),
            McmJsonRequirement::Dll { file: "jip_nvse".into(), min_version: Some("57.2".into()) },
            McmJsonRequirement::Dll { file: "NVSE/Plugins/JohnnyGuitar.dll".into(), min_version: None },
            McmJsonRequirement::Nvse("6.4.9".into()),
        ],
    ));

    // Unknown/unsupported DLL must be rejected.
    assert!(!requirements_met(
        &g,
        None,
        &[McmJsonRequirement::Dll { file: "unsupported_custom_extender.dll".into(), min_version: None }],
    ));

    // Supported DLL requesting a version newer than NVForever implements must be rejected.
    assert!(!requirements_met(
        &g,
        None,
        &[McmJsonRequirement::Dll { file: "jip_nvse".into(), min_version: Some("999.0".into()) }],
    ));

    // NVSE version newer than 6.4.9 or malformed must be rejected.
    assert!(!requirements_met(&g, None, &[McmJsonRequirement::Nvse("6.5.0".into())]));
    assert!(!requirements_met(&g, None, &[McmJsonRequirement::Nvse("invalid".into())]));

    // Missing plugin must be rejected.
    assert!(!requirements_met(&g, None, &[McmJsonRequirement::Plugin("Absent.esp".into())]));

    // Presence-only and versioned requirements for observed built-in plugins pass at
    // their exact observed version and reject higher minimums cleanly.
    for (dll, ver, too_high) in [
        ("Plugins+", "17600", "17601"),
        ("JIP PP LN", "57.55", "57.56"),
        ("Extensions for NVSE", "20", "21"),
        ("CacheUI", "125", "126"),
    ] {
        assert!(
            requirements_met(&g, None, &[McmJsonRequirement::Dll { file: dll.into(), min_version: None }]),
            "presence-only requirement for {dll} should pass",
        );
        assert!(
            requirements_met(
                &g,
                None,
                &[McmJsonRequirement::Dll { file: dll.into(), min_version: Some(ver.into()) }],
            ),
            "observed version {ver} for {dll} should pass",
        );
        assert!(
            !requirements_met(
                &g,
                None,
                &[McmJsonRequirement::Dll { file: dll.into(), min_version: Some(too_high.into()) }],
            ),
            "version {too_high} above observed {ver} for {dll} must be rejected",
        );
    }
}

#[test]
fn native_mcm_json_registered_names_and_stems_share_bounds() {
    let f = fixture();
    let g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    let accepts = |file: &str, version: &str| {
        requirements_met(&g, None, &[McmJsonRequirement::Dll {
            file: file.into(),
            min_version: Some(version.into()),
        }])
    };
    for (registered, alias, floor, future) in [
        ("ShowOffNVSE Plugin", r"NVSE\Plugins\ShowOff_NVSE.DlL", "184", "185"),
        ("UI Organizer Plugin", r"NVSE\Plugins\UI_Organizer.dLl", "230", "231"),
        ("lStewieAl's Tweaks", "NVSE/Plugins/nvse_stewie_tweaks.dll", "960", "976"),
        ("JIP NVSE Plugin", "JIP_NVSE", "57.30", "57.301"),
        ("Engine Optimizations", "EngineOptimizations", "100", "101"),
        ("JohnnyGuitarNVSE", "JohnnyGuitar", "528", "529"),
        ("Improved Console", "improved_console", "3", "4"),
        ("SUP NVSE Plugin", "supnvse.dll", "855", "856"),
        ("AnhNVSE", "AnhNVSE.dll", "131", "132"),
        ("ClimateControl", "ClimateControl.dll", "0", "1"),
        ("MLF", "mlf.dll", "7", "8"),
        ("ttw_nvse", "ttw_nvse.dll", "333", "334"),
        ("Book Menu Restored", "BookMenuRestored.dll", "1", "2"),
        ("Plugins+", "VanillaPluginsPlus.dll", "17600", "17601"),
        ("Extensions for NVSE", "nvse_extender.dll", "20", "21"),
        ("CacheUI", "CacheUI.dll", "125", "126"),
    ] {
        for name in [registered, alias, &registered.to_ascii_uppercase()] {
            assert!(accepts(name, floor), "{name} {floor}");
            assert!(!accepts(name, future), "{name} {future}");
        }
    }
    assert!(accepts("stewie_tweaks", "906"));
    assert!(accepts("uio", "230"));
    assert!(!accepts("uio", "231"));
    assert!(accepts("JIP LN NVSE", "v57.3"));
    assert!(!accepts("JIP LN NVSE", "57.54"));
    assert!(accepts("JIP PP LN", "57.54"));
    assert!(accepts("JIP PP LN", "57.55"));
    assert!(!accepts("JIP PP LN", "57.56"));
    for bad in ["", " ", "-1", "NaN", "inf", "vv1", "1e1", "1..0", "57.3x"] {
        assert!(!accepts("JIP NVSE Plugin", bad), "{bad:?}");
    }
    // Script lookups still accept only registered names and retain their observed versions.
    assert_eq!(fnv_script::vm::plugin_version("ui organizer plugin"), Some(230.0));
    assert_eq!(fnv_script::vm::plugin_version("sup nvse plugin"), Some(855.0));
    assert_eq!(fnv_script::vm::plugin_version("anhnvse"), Some(131.0));
    assert_eq!(fnv_script::vm::plugin_version("climatecontrol"), Some(0.0));
    assert_eq!(fnv_script::vm::plugin_version("mlf"), Some(7.0));
    assert_eq!(fnv_script::vm::plugin_version("ttw_nvse"), Some(333.0));
    assert_eq!(fnv_script::vm::plugin_version("book menu restored"), Some(1.0));
    assert_eq!(fnv_script::vm::plugin_version("jip pp ln"), Some(57.55));
    assert_eq!(fnv_script::vm::plugin_version("extensions for nvse"), Some(20.0));
    assert_eq!(fnv_script::vm::plugin_version("plugins+"), Some(17600.0));
    assert_eq!(fnv_script::vm::plugin_version("cacheui"), Some(125.0));
    assert_eq!(fnv_script::vm::plugin_version("uio"), None);
    assert_eq!(fnv_script::vm::plugin_version("jip_nvse.dll"), None);
}

#[test]
fn plugin_version_overrides_ini_and_runtime_override_builtins_and_hide_plugins() {
    let f = fixture();
    // Includes UTF-8 BOM, inline comments on section headers, malformed header,
    // duplicate key, and repeated [PluginVersions] section.
    let ini = "\u{FEFF}[PluginVersions] ; first block
; override JIP PP LN to 57.3, hide SUP by registered name, add a custom plugin
JIP PP LN = 57.3 ; inline comment
SUP NVSE Plugin = -1
ClimateControl = -1
CustomModPlugin = 10
BadValue = nope
[Other] ; commented section header must exit PluginVersions
JIP PP LN = 1.0
LeakedKey = 99
[Unclosed
StillIgnored = 88
[PluginVersions]
CustomModPlugin = 42.5
";
    let overrides = fnv_game::game::parse_plugin_version_overrides(ini);
    assert_eq!(overrides.get("jip pp ln"), Some(&57.3));
    assert_eq!(overrides.get("sup nvse plugin"), Some(&-1.0));
    assert_eq!(overrides.get("climatecontrol"), Some(&-1.0));
    assert_eq!(overrides.get("custommodplugin"), Some(&42.5));
    assert!(!overrides.contains_key("badvalue"));
    assert!(!overrides.contains_key("leakedkey"));
    assert!(!overrides.contains_key("stillignored"));

    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    g.set_plugin_version_overrides(overrides);
    let eval = |g: &mut fnv_game::game::Game, body: &str| {
        let src = format!("Begin Function {{ }}\n{body}\nEnd\n");
        g.run_query(&src, Default::default()).unwrap()
    };
    assert_eq!(eval(&mut g, "SetFunctionValue (GetPluginVersion \"JIP PP LN\")"), fnv_script::vm::XVal::Num(57.3));
    assert_eq!(eval(&mut g, "SetFunctionValue (IsPluginInstalled \"JIP PP LN\")"), fnv_script::vm::XVal::Num(1.0));
    assert_eq!(eval(&mut g, "SetFunctionValue (IsPluginInstalled \"ClimateControl\")"), fnv_script::vm::XVal::Num(0.0));
    assert_eq!(eval(&mut g, "SetFunctionValue (GetPluginVersion \"ClimateControl\")"), fnv_script::vm::XVal::Num(-1.0));
    assert_eq!(eval(&mut g, "SetFunctionValue (IsPluginInstalled \"CustomModPlugin\")"), fnv_script::vm::XVal::Num(1.0));
    assert_eq!(eval(&mut g, "SetFunctionValue (GetPluginVersion \"CustomModPlugin\")"), fnv_script::vm::XVal::Num(42.5));
    // MCM JSON requirements respect the same generic overrides, including DLL aliases.
    assert!(requirements_met(&g, None, &[McmJsonRequirement::Dll { file: "JIP PP LN".into(), min_version: Some("57.3".into()) }]));
    assert!(!requirements_met(&g, None, &[McmJsonRequirement::Dll { file: "JIP PP LN".into(), min_version: Some("57.54".into()) }]));
    assert!(!requirements_met(&g, None, &[McmJsonRequirement::Dll { file: "ClimateControl".into(), min_version: None }]));
    assert!(!requirements_met(&g, None, &[McmJsonRequirement::Dll { file: "NVSE\\Plugins\\supnvse.dll".into(), min_version: None }]));
    assert!(requirements_met(&g, None, &[McmJsonRequirement::Dll { file: "CustomModPlugin".into(), min_version: Some("42".into()) }]));
}

#[test]
fn native_mcm_json_conditional_plugins_follow_game_state() {
    let f = fixture();
    for native_mcm in [false, true] {
        let cfg = GameConfig { native_mcm, ..GameConfig::default() };
        let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
        let mcm = McmJsonRequirement::Dll { file: "MCM.dLl".into(), min_version: Some("1.5".into()) };
        assert_eq!(requirements_met(&g, None, &[mcm]), native_mcm);
        let yui = [McmJsonRequirement::Dll { file: "NVSE/Plugins/Yui.DLL".into(), min_version: Some("140".into()) }];
        g.set_yui_config(None);
        assert!(!requirements_met(&g, None, &yui));
        g.set_yui_config(Some(fnv_game::yui_ini::YuiConfig::parse(b"")));
        assert!(requirements_met(&g, None, &yui));
        let pn = [McmJsonRequirement::Dll { file: "NVSE/Plugins/pn_nvse.dll".into(), min_version: Some("2".into()) }];
        assert!(!requirements_met(&g, None, &pn));
        assert!(g.mod_files.write_bytes("NVSE/Plugins/pn_nvse.dll", b""));
        assert!(requirements_met(&g, None, &pn));
        assert!(!requirements_met(
            &g,
            None,
            &[McmJsonRequirement::Dll { file: "pn_nvse".into(), min_version: Some("3".into()) }],
        ));
    }
}

#[test]
fn native_mcm_json_parsed_requirements_fail_closed() {
    let f = fixture();
    let g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    let accepts = |last: Json| {
        let json = serde_json::json!({"modName":"Fixture", "requirements":[
            {"type":"plugin","file":"ProbeMod.esp"},
            {"type":"dll","name":"JIP NVSE Plugin","version":57.3},
            {"type":"dll","file":"showoffnvse.dll","version":"184"},
            last
        ]});
        parse_mcm_json(&json.to_string(), &BTreeMap::new())
            .is_ok_and(|m| requirements_met(&g, None, &m.requirements))
    };
    assert!(accepts(serde_json::json!({"type":"dll","name":"UI Organizer Plugin"})));
    assert!(accepts(serde_json::json!({"type":"dll","name":"UI Organizer Plugin","version":230})));
    assert!(!accepts(serde_json::json!({"type":"dll","name":"UI Organizer Plugin","version":231})));
    assert!(accepts(serde_json::json!({"type":"dll","name":"SUP NVSE Plugin","version":855})));
    assert!(!accepts(serde_json::json!({"type":"dll","name":"SUP NVSE Plugin","version":856})));
    assert!(accepts(serde_json::json!({"type":"dll","name":"Plugins+","version":17600})));
    assert!(!accepts(serde_json::json!({"type":"dll","name":"Plugins+","version":17601})));
    assert!(!accepts(serde_json::json!({"type":"dll","name":"Unknown Plugin"})));
    for bad in serde_json::json!([null, false, {}, [], "", "  ", -1, 185]).as_array().unwrap() {
        assert!(!accepts(serde_json::json!({"type":"dll","name":"ShowOffNVSE Plugin","version":bad})));
    }
}

#[test]
fn native_mcm_json_invokes_post_change_udf_callback() {
    let udf_id: u32 = 0x0100_0B50;
    let udf_src = "scn NativeMcmCallbackUdf\nBegin Function {}\n  SetUIFloat \"StartMenu/MCM/_Value1\" 77\nEnd\n";
    let bytes = script(&[(0, None, st(0x7FFF, &le16(0)))]);
    let mut subs = unit(1, &bytes, &[], &[]);
    subs.push(sub(b"SCTX", udf_src.as_bytes().to_vec()));
    let scpt = record(
        b"SCPT",
        0,
        udf_id & 0xFF_FFFF,
        &[vec![sub(b"EDID", z("NativeMcmCallbackUdf"))], subs].concat(),
    );
    let plugin = [tes4(), top(b"SCPT", &scpt)].concat();
    let plugins = vec![
        Plugin::parse(&tes4(), "Base.esm".into()).unwrap(),
        Plugin::parse(&plugin, "UdfMod.esp".into()).unwrap(),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);

    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.new_game();
    McmDriver::open(&mut g);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value1"), Some(0.0));

    let json = r#"{
        "modName": "UdfMod",
        "displayName": "UDF Mod",
        "submenus": {
            "1": {
                "listTitle": "Main",
                "options": {
                    "1": {
                        "title": "Toggle",
                        "type": 5,
                        "enable": 1,
                        "vars": [{ "uiTrait": "StartMenu/MCM/_Value", "default": 0 }],
                        "call": { "type": "udf", "value": "NativeMcmCallbackUdf" }
                    }
                }
            }
        }
    }"#;
    let m = parse_mcm_json(json, &BTreeMap::new()).unwrap();
    let opt = &m.submenus[0].options[0];
    fnv_game::mcm_json::write_option_value(&mut g, None, opt, 1.0, None);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value"), Some(1.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value1"), Some(77.0));
}

fn real_mcm_fixture() -> Fixture {
    const MCM_QUEST: u32 = 0x0100_0810;
    const MCM_SCRIPT: u32 = 0x0100_0910;
    let mcm_source = "scn RealMcmProbeQuestScript\nshort iTicks\nBegin MenuMode 1013\n  set iTicks to iTicks + 1\nEnd\n";
    let bytes = script(&[(0, None, st(0x7FFF, &le16(0)))]);
    let mut subs = unit(1, &bytes, &[(1, "iTicks", 1)], &[]);
    subs.push(sub(b"SCTX", mcm_source.as_bytes().to_vec()));
    let scpt = record(
        b"SCPT",
        0,
        MCM_SCRIPT & 0xFF_FFFF,
        &[vec![sub(b"EDID", z("RealMcmProbeQuestScript"))], subs].concat(),
    );
    let data = sub(b"DATA", [vec![1u8, 0, 0, 0], 0.01f32.to_le_bytes().to_vec()].concat());
    let qust = record(
        b"QUST",
        0,
        MCM_QUEST & 0xFF_FFFF,
        &[
            sub(b"EDID", z("RealMcmProbeQuest")),
            sub(b"SCRI", (MCM_SCRIPT & 0xFF_FFFF).to_le_bytes().to_vec()),
            data,
        ],
    );
    let mcm_plugin = [tes4(), top(b"SCPT", &scpt), top(b"QUST", &qust)].concat();
    let plugins = vec![
        Plugin::parse(&tes4(), "Base.esm".into()).unwrap(),
        Plugin::parse(&mcm_plugin, MCM_PLUGIN_NAME.into()).unwrap(),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);
    Fixture { data, forms, refs }
}

fn external_mcm_ui_files() -> MemSource {
    MemSource::default()
        .with(
            "menus\\options\\start_menu.xml",
            r#"<menu name="StartMenu"><class>&StartMenu;</class><include src="includes_StartMenu.xml"/></menu>"#,
        )
        .with("menus\\prefabs\\includes_StartMenu.xml", r#"<include src="MCM\MCM.xml"/>"#)
        .with(
            "menus\\prefabs\\MCM\\MCM.xml",
            r#"<rect name="MCM"><visible>1</visible><rect name="ExternalBanner"><visible>1</visible></rect></rect>"#,
        )
}

#[test]
fn real_mcm_xml_is_preserved_when_off_and_unloaded_when_on() {
    let f = real_mcm_fixture();
    let mcm_quest = FormId(0x0100_0810);
    let key = InstKey::Quest { quest: mcm_quest };
    let paths = || vec!["menus\\options\\start_menu.xml".to_string()];

    // native_mcm = false (default): external StartMenu/MCM stays intact and visible,
    // real MCM quest runs, and MCM Extender runner files are not suppressed.
    let mut g_off = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    g_off.new_game();
    g_off.menu = Some(menus::START);
    ui_loading::load(&mut g_off, Box::new(external_mcm_ui_files()), paths());
    ui_loading::sync(&mut g_off, true, false);
    assert_eq!(real_mcm_mod_index(&g_off), Some(1));
    assert_eq!(effective_mcm_mod_index(&g_off), Some(1));
    assert!(!synthetic_shim_active(&g_off));
    assert!(!should_suppress_quest(&g_off, mcm_quest));
    assert!(!should_suppress_scriptrunner_file(g_off.cfg.native_mcm, "nvse/plugins/scripts/gr_mcmextender.txt"));
    assert_eq!(g_off.ui_tree.get_float("StartMenu/MCM/visible"), Some(1.0));
    assert!(g_off.ui_tree.get_float("StartMenu/MCM/_nvf_virtual_mcm").is_none());
    assert!(g_off.ui_tree.find_tile("StartMenu/MCM/ExternalBanner").is_some());
    g_off.frames(2);
    assert!(g_off.var(key, 1).num() > 0.0);

    // native_mcm = true: external StartMenu/MCM is unloaded and replaced by exactly one
    // hidden virtual 19-child StartMenu/MCM tree, real MCM quest and runner scripts are
    // suppressed, and the real plugin's FormID/index remain preserved.
    let cfg_on = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g_on = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg_on);
    g_on.new_game();
    g_on.menu = Some(menus::START);
    ui_loading::load(&mut g_on, Box::new(external_mcm_ui_files()), paths());
    ui_loading::sync(&mut g_on, true, false);
    assert_eq!(real_mcm_mod_index(&g_on), Some(1));
    assert_eq!(effective_mcm_mod_index(&g_on), Some(1));
    assert!(!synthetic_shim_active(&g_on));
    assert!(should_suppress_quest(&g_on, mcm_quest));
    assert!(should_suppress_scriptrunner_file(g_on.cfg.native_mcm, "nvse/plugins/scripts/gr_mcmextender.txt"));

    let start = g_on.ui_tree.menu("StartMenu").expect("StartMenu loaded");
    let live_mcm: Vec<_> = g_on
        .ui_tree
        .tile(start)
        .children
        .iter()
        .copied()
        .filter(|&c| g_on.ui_tree.is_live(c) && g_on.ui_tree.tile(c).name.eq_ignore_ascii_case("MCM"))
        .collect();
    assert_eq!(live_mcm.len(), 1);
    let mcm = live_mcm[0];
    assert_eq!(g_on.ui_tree.get_float("StartMenu/MCM/_nvf_virtual_mcm"), Some(1.0));
    assert_eq!(g_on.ui_tree.get_float("StartMenu/MCM/visible"), Some(0.0));
    assert!(g_on.ui_tree.find_tile("StartMenu/MCM/ExternalBanner").is_none());
    let children: Vec<String> = g_on
        .ui_tree
        .tile(mcm)
        .children
        .iter()
        .copied()
        .filter(|&c| g_on.ui_tree.is_live(c))
        .map(|c| g_on.ui_tree.tile(c).name.clone())
        .collect();
    assert_eq!(children, fnv_ui::mcm_virtual::MCM_CHILDREN);
    g_on.frames(2);
    assert_eq!(g_on.var(key, 1).num(), 0.0);
}

#[test]
fn native_mcm_legacy_color_enable2_prefix_value_text_and_active_menu() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();
    g.menu = Some(menus::START);
    McmDriver::open(&mut g);

    // Multi-menu selection writes _ActiveMenu = mod_index2 (not sub_menu).
    McmDriver::select_mod_menu(&mut g, 7, 42, 3);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_ActiveMod"), Some(7.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_ActiveMenu"), Some(42.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_ActiveSubMenu"), Some(3.0));

    // Populate Option1 as Color (_type == 9, _value1..3 = 12, 180, 240),
    // Option2 as greyed-out (_enable == 2),
    // Option3 with _prefix + value/text/string (*:1/*:3/value/*:1/string) fallback.
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_enable", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_type", fnv_ui::Value::Num(9.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_title", fnv_ui::Value::Str("HUD Accent".into()));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_value1", fnv_ui::Value::Num(12.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_value2", fnv_ui::Value::Num(180.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_value3", fnv_ui::Value::Num(240.0));

    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option2/_enable", fnv_ui::Value::Num(2.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option2/_type", fnv_ui::Value::Num(5.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option2/_title", fnv_ui::Value::Str("Locked Toggle".into()));

    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_enable", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_type", fnv_ui::Value::Num(2.5));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_title", fnv_ui::Value::Str("Speed Mult".into()));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_prefix", fnv_ui::Value::Str("x".into()));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/value/text/string", fnv_ui::Value::Str("1.50".into()));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_suffix", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_suffixText", fnv_ui::Value::Str("x".into()));
    g.ui_tree.update_values();

    let snap = McmDriver::snapshot(&g);
    assert_eq!(snap.options.len(), 3);
    assert_eq!(snap.options[0].kind, McmOptionType::Color);
    assert_eq!(snap.options[0].color_values, Some([12, 180, 240]));
    assert!(!snap.options[1].enabled);
    assert!(snap.options[1].visible_disabled);
    assert_eq!(snap.options[2].prefix, "x");
    assert_eq!(snap.options[2].value_text, "1.50");
    assert_eq!(snap.options[2].suffix, "x");

    // Negative control: _enable == 2 option refuses activation.
    McmDriver::activate_option(&mut g, 2);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_NewValue"), Some(0.0));

    // Activating Option1 (_type == 9) opens color_modal seeded with [12, 180, 240] and signals _ShowScale = 1.
    McmDriver::activate_option(&mut g, 1);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_ShowScale"), Some(1.0));
    let snap = McmDriver::snapshot(&g);
    let cm = snap.color_modal.expect("color_modal must open for _type == 9");
    assert_eq!(cm.title, "HUD Accent");
    assert_eq!(cm.rgb, [12, 180, 240]);
    assert!(snap.scale_modal.is_none());

    // Committing a new RGB color writes _Value1..3, packed _Value, clears modals, and sets _NewValue = 1.
    McmDriver::commit_color(&mut g, [255, 64, 128]);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value1"), Some(255.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value2"), Some(64.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value3"), Some(128.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value"), Some(255_064_128.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_NewValue"), Some(1.0));
    assert!(McmDriver::snapshot(&g).color_modal.is_none());
}

#[test]
fn native_mcm_json_numvar_multiscale_color_action_and_defaults() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();

    let json = r#"{
        "modName": "FullExt",
        "displayName": "Full Extender Demo",
        "saveFile": "FullExt.ini",
        "submenus": {
            "0": {
                "listTitle": "Main",
                "columns": 2,
                "enable": 1,
                "options": {
                    "1": {
                        "title": "Quest Toggle (numVar)",
                        "type": 5,
                        "enable": 1,
                        "vars": [ { "form": "NativeMcmProbeQuest", "numVar": "iToggle", "default": 1 } ]
                    },
                    "2": {
                        "title": "Offsets (MultiScale)",
                        "type": 8,
                        "enable": 1,
                        "strings": ["X", "Y", "Z"],
                        "scales": [
                            { "valueMin": -10, "valueMax": 10, "valueIncrement": 1, "valueDecimal": 0 },
                            { "valueMin": -20, "valueMax": 20, "valueIncrement": 0.5, "valueDecimal": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 5, "valueDecimal": 0 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FE_Off", "key": 0, "configINI": "Pos:X", "default": 2 },
                            { "form": "00000014", "auxVar": "*_FE_Off", "key": 1, "configINI": "Pos:Y", "default": -3.5 },
                            { "form": "00000014", "auxVar": "*_FE_Off", "key": 2, "configINI": "Pos:Z", "default": 50 }
                        ]
                    },
                    "3": {
                        "title": "Packed RGB Color",
                        "type": 9,
                        "enable": 1,
                        "vars": [ { "form": "00000014", "auxVar": "*_FE_Color", "key": 0, "configINI": "Color:Packed", "default": 255182066 } ]
                    },
                    "4": {
                        "title": "3-Var RGB Color",
                        "type": 9,
                        "enable": 1,
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FE_RGB", "key": 0, "default": 10 },
                            { "form": "00000014", "auxVar": "*_FE_RGB", "key": 1, "default": 20 },
                            { "form": "00000014", "auxVar": "*_FE_RGB", "key": 2, "default": 30 }
                        ]
                    },
                    "5": {
                        "title": "Disabled Row",
                        "type": 5,
                        "enable": 2,
                        "vars": [ { "form": "00000014", "auxVar": "*_FE_Dis", "key": 0, "default": 1 } ]
                    },
                    "6": {
                        "title": "Trigger Action",
                        "type": 6,
                        "enable": 1,
                        "vars": [ { "form": "00000014", "auxVar": "*_FE_Act", "key": 0 } ]
                    }
                }
            }
        }
    }"#;

    let parsed = parse_mcm_json(json, &BTreeMap::new()).expect("valid full JSON");
    let sm = &parsed.submenus[0];
    assert_eq!(sm.columns, 2);
    assert_eq!(sm.options.len(), 6);
    assert!(sm.options[4].visible_disabled && !sm.options[4].enabled);

    let tmp = std::env::temp_dir().join(format!("nvf-mcm-json-full-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let mut cache = IniCache::default();

    // 1. numVar writes & reads directly through the live Quest script variable `iToggle`.
    let qkey = InstKey::Quest { quest: FormId(QUEST) };
    assert_eq!(g.var(qkey, 2).num(), 0.0);
    write_option_value_cached(&mut g, parsed.save_file.as_deref(), &sm.options[0], 1.0, Some(&tmp), &mut cache);
    assert_eq!(g.var(qkey, 2).num(), 1.0);
    assert_eq!(read_option_value_cached(&g, parsed.save_file.as_deref(), &sm.options[0], Some(&tmp), &mut cache), 1.0);

    // 2. MultiScale writes & reads all 3 channels into AuxVars and INI.
    fnv_game::mcm_json::write_option_values_cached(&mut g, parsed.save_file.as_deref(), &sm.options[1], [4.0, -7.5, 85.0], Some(&tmp), &mut cache);
    let got_multi = fnv_game::mcm_json::read_option_values_cached_with_fallback(&g, parsed.save_file.as_deref(), &sm.options[1], Some(&tmp), None, &mut cache);
    assert_eq!(got_multi, [4.0, -7.5, 85.0]);

    // 3. Packed RGB Color (single var) round-trips RRRGGGBBB cleanly.
    fnv_game::mcm_json::write_option_values_cached(&mut g, parsed.save_file.as_deref(), &sm.options[2], [12.0, 34.0, 56.0], Some(&tmp), &mut cache);
    let got_packed = fnv_game::mcm_json::read_option_values_cached_with_fallback(&g, parsed.save_file.as_deref(), &sm.options[2], Some(&tmp), None, &mut cache);
    assert_eq!(got_packed, [12.0, 34.0, 56.0]);
    assert_eq!(read_option_value_cached(&g, parsed.save_file.as_deref(), &sm.options[2], Some(&tmp), &mut cache), 12_034_056.0);

    // 4. 3-var RGB Color writes all 3 AuxVar slots independently.
    fnv_game::mcm_json::write_option_values_cached(&mut g, parsed.save_file.as_deref(), &sm.options[3], [99.0, 150.0, 210.0], Some(&tmp), &mut cache);
    let got_rgb3 = fnv_game::mcm_json::read_option_values_cached_with_fallback(&g, parsed.save_file.as_deref(), &sm.options[3], Some(&tmp), None, &mut cache);
    assert_eq!(got_rgb3, [99.0, 150.0, 210.0]);

    // 5. Action writes 1.0 to its bound var.
    write_option_value_cached(&mut g, parsed.save_file.as_deref(), &sm.options[5], 1.0, Some(&tmp), &mut cache);
    assert_eq!(read_option_value_cached(&g, parsed.save_file.as_deref(), &sm.options[5], Some(&tmp), &mut cache), 1.0);

    // 6. reset_submenu_defaults resets enabled options (1, 2, 3, 4) and skips enable==2 (5) & Action (6).
    write_option_value_cached(&mut g, parsed.save_file.as_deref(), &sm.options[0], 0.0, Some(&tmp), &mut cache);
    let reset_count = fnv_game::mcm_json::reset_submenu_defaults(&mut g, parsed.save_file.as_deref(), sm, Some(&tmp), &mut cache);
    assert_eq!(reset_count, 4);
    assert_eq!(g.var(qkey, 2).num(), 1.0);
    assert_eq!(
        fnv_game::mcm_json::read_option_values_cached_with_fallback(&g, parsed.save_file.as_deref(), &sm.options[1], Some(&tmp), None, &mut cache),
        [2.0, -3.5, 50.0]
    );
    assert_eq!(
        fnv_game::mcm_json::read_option_values_cached_with_fallback(&g, parsed.save_file.as_deref(), &sm.options[2], Some(&tmp), None, &mut cache),
        [255.0, 182.0, 66.0]
    );
    assert_eq!(
        fnv_game::mcm_json::read_option_values_cached_with_fallback(&g, parsed.save_file.as_deref(), &sm.options[3], Some(&tmp), None, &mut cache),
        [10.0, 20.0, 30.0]
    );
    // Disabled option (enable == 2) was NOT touched by reset_submenu_defaults.
    assert!(g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_fe_dis")).is_none());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn legacy_mcm_black_rgb_hidden_enable_zero_and_type6_toggle_roundtrip() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();
    let src = MemSource::default().with(
        "menus\\options\\start_menu.xml",
        r#"<menu name="StartMenu"><class>&StartMenu;</class><rect name="NOGLOW_BRANCH"><rect name="main_container"></rect></rect></menu>"#,
    );
    g.ui_tree.load_menu(&src, "menus\\options\\start_menu.xml").unwrap();
    McmDriver::open(&mut g);

    // Option 1: explicit black [0, 0, 0] via _value1..3 while presentation _RGB stays amber (255182066).
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_enable", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_type", fnv_ui::Value::Num(9.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_title", fnv_ui::Value::Str("Shadow Color".into()));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_value1", fnv_ui::Value::Num(0.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_value2", fnv_ui::Value::Num(0.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_value3", fnv_ui::Value::Num(0.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option1/_RGB", fnv_ui::Value::Num(255_182_066.0));

    // Option 2: _enable == 0 with non-empty title on non-header must be excluded from snapshot.
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option2/_enable", fnv_ui::Value::Num(0.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option2/_type", fnv_ui::Value::Num(5.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option2/_title", fnv_ui::Value::Str("Hidden Row".into()));

    // Option 3: legacy _type == 6 custom-label toggle starts at 1 and flips 1 -> 0 -> 1.
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_enable", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_type", fnv_ui::Value::Num(6.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_title", fnv_ui::Value::Str("Custom Switch".into()));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_value", fnv_ui::Value::Num(1.0));
    // Option 4: legacy _type == 4 is Toggle (OFF/ON), _type == 5 is Checkbox (§2.3).
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option4/_enable", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option4/_type", fnv_ui::Value::Num(4.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option4/_title", fnv_ui::Value::Str("Legacy Toggle".into()));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option5/_enable", fnv_ui::Value::Num(1.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option5/_type", fnv_ui::Value::Num(5.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option5/_title", fnv_ui::Value::Str("Legacy Check".into()));
    g.ui_tree.update_values();

    let snap = McmDriver::snapshot(&g);
    assert_eq!(snap.options.len(), 4, "_enable == 0 non-header option must be excluded");
    assert_eq!(snap.options[0].id, 1);
    assert_eq!(snap.options[0].color_values, Some([0, 0, 0]), "black [0,0,0] must not become amber");
    assert_eq!(snap.options[2].kind, McmOptionType::Toggle, "legacy _type == 4 must be Toggle");
    assert_eq!(snap.options[3].kind, McmOptionType::Checkbox, "legacy _type == 5 must be Checkbox");

    // Activating Option 1 opens color modal initialized to [0, 0, 0] with initializing = true.
    McmDriver::activate_option(&mut g, 1);
    let snap2 = McmDriver::snapshot(&g);
    let cm = snap2.color_modal.expect("color modal open");
    assert_eq!(cm.rgb, [0, 0, 0]);
    assert!(cm.initializing);
    McmDriver::commit_color(&mut g, [0, 0, 0]);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value"), Some(0.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value1"), Some(0.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value2"), Some(0.0));
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value3"), Some(0.0));

    // Legacy _type == 6 flips 1 -> 0, then 0 -> 1.
    McmDriver::activate_option(&mut g, 3);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value"), Some(0.0));
    g.ui_tree.set("StartMenu/MCM/MCM_Options/Option3/_value", fnv_ui::Value::Num(0.0));
    McmDriver::activate_option(&mut g, 3);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value"), Some(1.0));
}

#[test]
fn json_partial_defaults_cardinalities_normalization_numvar_types_and_packed_global_guard() {
    use fnv_esm::raw::Subrecord;
    use fnv_script::vm::Value as ScriptValue;

    let base = Plugin::parse(&tes4(), "FalloutNV.esm".into()).unwrap();
    // Script with iCount (Int, idx 1), rTarget (FloatOrRef, idx 2), sName (Other "string_var", idx 3)
    // plus a GLOB (0x0100_0900, TestPackedGlob) for testing packed RGB f32 precision guard.
    let schr = [
        0u32.to_le_bytes(),
        0u32.to_le_bytes(),
        0u32.to_le_bytes(),
        3u32.to_le_bytes(),
        1u32.to_le_bytes(),
    ]
    .concat();
    let slsd_int = |idx: u32| [idx.to_le_bytes().as_slice(), &[0u8; 12], &[1u8], &[0u8; 7]].concat();
    let slsd_float = |idx: u32| [idx.to_le_bytes().as_slice(), &[0u8; 12], &[0u8], &[0u8; 7]].concat();
    let slsd_other = |idx: u32| [idx.to_le_bytes().as_slice(), &[0u8; 12], &[2u8], &[0u8; 7]].concat();
    let scpt = record(
        b"SCPT",
        0,
        0x0800,
        &[
            Subrecord { sig: *b"EDID", data: z("TypeCheckScpt"), extended: false },
            Subrecord { sig: *b"SCHR", data: schr, extended: false },
            Subrecord { sig: *b"SLSD", data: slsd_int(1), extended: false },
            Subrecord { sig: *b"SCVR", data: z("iCount"), extended: false },
            Subrecord { sig: *b"SLSD", data: slsd_float(2), extended: false },
            Subrecord { sig: *b"SCVR", data: z("rTarget"), extended: false },
            Subrecord { sig: *b"SLSD", data: slsd_other(3), extended: false },
            Subrecord { sig: *b"SCVR", data: z("sName"), extended: false },
        ],
    );
    let qust = record(
        b"QUST",
        0,
        0x0801,
        &[
            Subrecord { sig: *b"EDID", data: z("TypeCheckQuest"), extended: false },
            Subrecord { sig: *b"SCRI", data: 0x0100_0800u32.to_le_bytes().to_vec(), extended: false },
            Subrecord { sig: *b"DATA", data: vec![1, 0, 0, 0, 0, 0, 0, 0], extended: false },
        ],
    );
    let glob = record(
        b"GLOB",
        0,
        0x0900,
        &[
            Subrecord { sig: *b"EDID", data: z("TestPackedGlob"), extended: false },
            Subrecord { sig: *b"FNAM", data: vec![b'f'], extended: false },
            Subrecord { sig: *b"FLTV", data: 42.0f32.to_le_bytes().to_vec(), extended: false },
        ],
    );
    let plugin = Plugin::parse(
        &[tes4(), top(b"GLOB", &glob), top(b"SCPT", &scpt), top(b"QUST", &qust)].concat(),
        "TypeCheck.esp".into(),
    )
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(root.join("schemas/fnv")).unwrap();
    let functions_path = root.join("schemas/script/functions.json");
    let functions_json: Json =
        serde_json::from_str(&std::fs::read_to_string(&functions_path).unwrap()).unwrap();
    let plugins = [base, plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(
        &lo,
        &schema,
        FunctionTable::load(&functions_path).unwrap(),
        &functions_json,
        &refs,
    );
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.new_game();
    let qkey = InstKey::Quest { quest: FormId(0x0100_0801) };
    // Put a live Ref in rTarget (idx 2) and sentinel value in sName (idx 3).
    g.store_raw(qkey, Some(FormId(0x0100_0800)), 2, ScriptValue::Ref(0x0000_0014));
    g.store_raw(qkey, Some(FormId(0x0100_0800)), 3, ScriptValue::Num(777.0));

    let json = r#"{
        "modName": "EdgeRules",
        "displayName": "Edge Rules",
        "submenus": {
            "0": {
                "listTitle": "Rules",
                "options": {
                    "1": {
                        "title": "Partial Color Default",
                        "type": 9,
                        "vars": [
                            { "form": "00000014", "auxVar": "*_ER_RGB", "key": 0, "default": 200 },
                            { "form": "00000014", "auxVar": "*_ER_RGB", "key": 1 },
                            { "form": "00000014", "auxVar": "*_ER_RGB", "key": 2 }
                        ]
                    },
                    "2": {
                        "title": "OutOfBounds Slider Default",
                        "type": 2,
                        "scale": { "valueMin": 0, "valueMax": 100, "valueIncrement": 5, "valueDecimal": 0 },
                        "vars": [ { "form": "00000014", "auxVar": "*_ER_Sld", "key": 0, "default": 500 } ]
                    },
                    "3": {
                        "title": "Bad Sparse Scales",
                        "type": 8,
                        "scale1": { "valueMin": 0, "valueMax": 10, "valueIncrement": 1 },
                        "scale3": { "valueMin": 0, "valueMax": 10, "valueIncrement": 1 }
                    },
                    "4": {
                        "title": "Bad Cardinality Multi",
                        "type": 8,
                        "scales": [
                            { "valueMin": 0, "valueMax": 10, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 10, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 10, "valueIncrement": 1 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_ER_M", "key": 0 },
                            { "form": "00000014", "auxVar": "*_ER_M", "key": 1 }
                        ]
                    },
                    "5": {
                        "title": "Bad 2-Var Color",
                        "type": 9,
                        "vars": [
                            { "form": "00000014", "auxVar": "*_ER_C2", "key": 0 },
                            { "form": "00000014", "auxVar": "*_ER_C2", "key": 1 }
                        ]
                    },
                    "6": {
                        "title": "NonNumeric StringVar",
                        "type": 2,
                        "vars": [ { "form": "TypeCheckQuest", "numVar": "sName" } ]
                    },
                    "7": {
                        "title": "LiveRef FloatOrRef",
                        "type": 2,
                        "vars": [ { "form": "TypeCheckQuest", "numVar": "rTarget" } ]
                    },
                    "8": {
                        "title": "Packed RGB Global Guard",
                        "type": 9,
                        "vars": [ { "form": "00000014", "auxVar": "*_ER_Pack", "key": 0, "global": "TestPackedGlob" } ]
                    },
                    "9": {
                        "title": "Packed RGB Global Only",
                        "type": 9,
                        "vars": [ { "global": "TestPackedGlob", "default": 255182066 } ]
                    },
                    "10": {
                        "title": "Partial MultiScale",
                        "type": 8,
                        "scales": [
                            { "valueMin": 0, "valueMax": 10, "valueIncrement": 1, "valueDecimal": 0 },
                            { "valueMin": 0, "valueMax": 10, "valueIncrement": 5, "valueDecimal": 0 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_ER_MS", "key": 0, "configINI": "MS:Ch0", "default": 2 },
                            { "form": "00000014", "auxVar": "*_ER_MS", "key": 1, "configINI": "MS:Ch1" }
                        ]
                    },
                    "11": {
                        "title": "Malformed Vars Array",
                        "type": 9,
                        "vars": [ 123, { "form": "00000014", "auxVar": "*_ER_Bad", "key": 0 } ]
                    }
                }
            }
        }
    }"#;
    let parsed = parse_mcm_json(json, &BTreeMap::new()).expect("valid mod");
    let opts = &parsed.submenus[0].options;
    // Options 3, 4, 5, and 11 (malformed vars) must have been rejected by parser validation.
    let ids: Vec<u32> = opts.iter().map(|o| o.id).collect();
    assert_eq!(ids, vec![1, 2, 6, 7, 8, 9, 10]);

    let tmp = std::env::temp_dir().join(format!("nvf-mcm-partial-ms-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let save_file = Some("PartialMs.ini");
    let mut cache = IniCache::default();
    // 1. Partial color default: set [10, 140, 80], then reset -> [200, 140, 80] (G/B preserved!).
    fnv_game::mcm_json::write_option_values_cached(&mut g, save_file, &opts[0], [10.0, 140.0, 80.0], Some(&tmp), &mut cache);
    assert_eq!(opts[0].explicit_channel_defaults(), Some([Some(200.0), None, None]));
    // 10. Seed Partial MultiScale channel 1 directly to an unnormalized value 7.0 (step=5) with NO INI file.
    g.ext.jip.aux.entry(0x14).or_default().insert("*_er_ms".into(), vec![fnv_script::vm::XVal::Num(9.0), fnv_script::vm::XVal::Num(7.0)]);

    // Reset: opts[0] (Partial Color), opts[1] (OutOfBounds Slider), opts[6] (Partial MultiScale) reset;
    // opts[5] (Packed RGB Global Only with lossy default 255182066) fails cleanly and is NOT counted!
    let reset = fnv_game::mcm_json::reset_submenu_defaults_with_fallback(&mut g, save_file, &parsed.submenus[0], Some(&tmp), None, &mut cache);
    assert_eq!(reset, 3);
    assert_eq!(
        fnv_game::mcm_json::read_option_values_cached_with_fallback(&g, save_file, &opts[0], Some(&tmp), None, &mut cache),
        [200.0, 140.0, 80.0]
    );
    // Partial MultiScale channel 0 reset to 2.0, while untouched channel 1 stayed 7.0 (NOT snapped to 5.0
    // and NOT persisted to PartialMs.ini!).
    assert_eq!(
        g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_er_ms")),
        Some(&vec![fnv_script::vm::XVal::Num(2.0), fnv_script::vm::XVal::Num(7.0)])
    );
    let ini_text = std::fs::read_to_string(tmp.join("PartialMs.ini")).unwrap_or_default();
    assert!(ini_text.contains("Ch0=2"), "declared channel 0 must persist; got {ini_text:?}");
    assert!(!ini_text.contains("Ch1"), "undeclared channel 1 must NOT be written as an override; got {ini_text:?}");

    // 2. Out-of-bounds default 500 on [0..=100] slider normalized to 100.0.
    assert_eq!(read_option_value_cached(&g, save_file, &opts[1], Some(&tmp), &mut cache), 100.0);

    // 6 & 7. numVar refuses VarType::Other and live ScriptValue::Ref without overwriting them.
    write_option_value_cached(&mut g, save_file, &opts[2], 99.0, Some(&tmp), &mut cache);
    assert_eq!(g.var(qkey, 3), ScriptValue::Num(777.0), "string_var/Other must not be overwritten");
    write_option_value_cached(&mut g, save_file, &opts[3], 99.0, Some(&tmp), &mut cache);
    assert_eq!(g.var(qkey, 2), ScriptValue::Ref(0x0000_0014), "live Ref variable must not be overwritten");

    // 8. Packed RGB 255_182_066 cannot round-trip in f32 GLOB -> global stays 42.0 while AuxVar gets exact 255_182_066.
    assert!(fnv_game::mcm_json::write_option_values_cached(&mut g, save_file, &opts[4], [255.0, 182.0, 66.0], Some(&tmp), &mut cache));
    assert_eq!(g.world.global(FormId(0x0100_0900)).unwrap(), 42.0, "lossy packed RGB must not corrupt f32 global");
    assert_eq!(
        g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_er_pack")).and_then(|v| v.first()),
        Some(&fnv_script::vm::XVal::Num(255_182_066.0))
    );
    // 9. Packed RGB backed ONLY by f32 GLOB rejects write and returns false.
    assert!(!fnv_game::mcm_json::write_option_values_cached(&mut g, save_file, &opts[5], [255.0, 182.0, 66.0], Some(&tmp), &mut cache));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn json_missing_trait_unavailable_ini_malformed_ini_and_packed_global_plus_ini_precedence() {
    use fnv_esm::raw::Subrecord;

    let base = Plugin::parse(&tes4(), "FalloutNV.esm".into()).unwrap();
    let glob = record(
        b"GLOB",
        0,
        0x0910,
        &[
            Subrecord { sig: *b"EDID", data: z("PackIniGlob"), extended: false },
            Subrecord { sig: *b"FNAM", data: vec![b'f'], extended: false },
            Subrecord { sig: *b"FLTV", data: 42.0f32.to_le_bytes().to_vec(), extended: false },
        ],
    );
    let plugin = Plugin::parse(&[tes4(), top(b"GLOB", &glob)].concat(), "PackIni.esp".into()).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(root.join("schemas/fnv")).unwrap();
    let functions_path = root.join("schemas/script/functions.json");
    let functions_json: Json =
        serde_json::from_str(&std::fs::read_to_string(&functions_path).unwrap()).unwrap();
    let plugins = [base, plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(
        &lo,
        &schema,
        FunctionTable::load(&functions_path).unwrap(),
        &functions_json,
        &refs,
    );
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.new_game();

    let json = r#"{
        "modName": "WriteContract",
        "displayName": "Write Contract",
        "saveFile": "WriteContract.ini",
        "submenus": {
            "0": {
                "listTitle": "Main",
                "options": {
                    "1": {
                        "title": "Missing Trait Only",
                        "type": 2,
                        "vars": [ { "uiTrait": "StartMenu/Missing/_val", "default": 5 } ]
                    },
                    "2": {
                        "title": "Ini Only",
                        "type": 2,
                        "vars": [ { "configINI": "Main:Val", "default": 7 } ]
                    },
                    "3": {
                        "title": "Malformed Ini Key",
                        "type": 2,
                        "vars": [ { "configINI": "MalformedNoColon", "default": 8 } ]
                    },
                    "4": {
                        "title": "Packed Global Plus Ini",
                        "type": 9,
                        "vars": [ { "global": "PackIniGlob", "configINI": "Color:Packed", "default": 255182066 } ]
                    }
                }
            }
        }
    }"#;
    let parsed = parse_mcm_json(json, &BTreeMap::new()).expect("valid mod");
    let sm = &parsed.submenus[0];
    let tmp = std::env::temp_dir().join(format!("nvf-mcm-write-contract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let mut cache = IniCache::default();

    // 1. Missing uiTrait-only binding returns false and is NOT counted by reset_submenu_defaults.
    assert!(!write_option_value_cached(&mut g, parsed.save_file.as_deref(), &sm.options[0], 10.0, Some(&tmp), &mut cache));

    // 2. configINI-only binding with config_dir = None returns false (not silent success).
    assert!(!write_option_value_cached(&mut g, parsed.save_file.as_deref(), &sm.options[1], 10.0, None, &mut cache));

    // 3. Malformed section:key without ':' returns Err / false (not silent Ok).
    assert!(!write_option_value_cached(&mut g, parsed.save_file.as_deref(), &sm.options[2], 10.0, Some(&tmp), &mut cache));

    // 4. Single-variable packed RGB with BOTH global and configINI writes exact 255_182_066 to INI
    //    (skipping lossy f32 global) and reads back [255, 182, 66] from INI instead of stale global 42.0!
    assert!(fnv_game::mcm_json::write_option_values_cached(
        &mut g,
        parsed.save_file.as_deref(),
        &sm.options[3],
        [255.0, 182.0, 66.0],
        Some(&tmp),
        &mut cache
    ));
    assert_eq!(g.world.global(FormId(0x0100_0910)).unwrap(), 42.0);
    assert_eq!(
        fnv_game::mcm_json::read_option_values_cached_with_fallback(
            &g,
            parsed.save_file.as_deref(),
            &sm.options[3],
            Some(&tmp),
            None,
            &mut cache
        ),
        [255.0, 182.0, 66.0]
    );

    // Submenu reset with config_dir = Some(&tmp) resets ONLY opts 2 (Ini Only) and 4 (Packed Global+Ini),
    // NOT opt 1 (missing uiTrait) or opt 3 (malformed configINI).
    let reset = fnv_game::mcm_json::reset_submenu_defaults_with_fallback(
        &mut g,
        parsed.save_file.as_deref(),
        sm,
        Some(&tmp),
        None,
        &mut cache,
    );
    assert_eq!(reset, 2);

    // 5. Fresh shared AuxVar masked writes: editing ONLY channel 1 (or channel 2 of 3-var RGB)
    //    must initialize absent sibling slots from their declared defaults (NOT 0.0) without
    //    writing untouched INI keys!
    let fresh_json = r#"{
        "modName": "FreshShared",
        "displayName": "Fresh Shared",
        "saveFile": "FreshShared.ini",
        "submenus": {
            "0": {
                "listTitle": "Main",
                "options": {
                    "1": {
                        "title": "Fresh Multi",
                        "type": 8,
                        "scales": [
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FS_XYZ", "key": 0, "configINI": "P:X", "default": 20 },
                            { "form": "00000014", "auxVar": "*_FS_XYZ", "key": 1, "configINI": "P:Y", "default": 40 },
                            { "form": "00000014", "auxVar": "*_FS_XYZ", "key": 2, "configINI": "P:Z", "default": 60 }
                        ]
                    },
                    "2": {
                        "title": "Fresh RGB3",
                        "type": 9,
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FS_RGB", "key": 0, "default": 255 },
                            { "form": "00000014", "auxVar": "*_FS_RGB", "key": 1, "default": 182 },
                            { "form": "00000014", "auxVar": "*_FS_RGB", "key": 2, "default": 66 }
                        ]
                    },
                    "3": {
                        "title": "Partial Channel Failure",
                        "type": 8,
                        "scales": [
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FS_PF", "key": 0 },
                            { "uiTrait": "StartMenu/Missing/_pf" }
                        ]
                    },
                    "4": {
                        "title": "Incomplete AuxVar Missing Form",
                        "type": 2,
                        "vars": [ { "auxVar": "*_FS_NoForm", "key": 0 } ]
                    }
                }
            }
        }
    }"#;
    let fresh = parse_mcm_json(fresh_json, &BTreeMap::new()).expect("fresh mod");
    let fopts = &fresh.submenus[0].options;
    // Option 4 (auxVar without form) must be rejected during parsing.
    assert_eq!(fopts.iter().map(|o| o.id).collect::<Vec<_>>(), vec![1, 2, 3]);

    // Drag ONLY channel 1 of fresh MultiScale to 75 -> [20, 75, 60] (X=20 and Z=60 preserved, only Y in INI!).
    assert!(fnv_game::mcm_json::write_option_channels_cached(
        &mut g,
        fresh.save_file.as_deref(),
        &fopts[0],
        [20.0, 75.0, 60.0],
        [false, true, false],
        Some(&tmp),
        &mut cache,
    ));
    assert_eq!(
        g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_fs_xyz")),
        Some(&vec![
            fnv_script::vm::XVal::Num(20.0),
            fnv_script::vm::XVal::Num(75.0),
            fnv_script::vm::XVal::Num(60.0),
        ])
    );
    let fs_ini = std::fs::read_to_string(tmp.join("FreshShared.ini")).unwrap_or_default();
    assert!(fs_ini.contains("Y=75") && !fs_ini.contains("X=") && !fs_ini.contains("Z="));

    // Edit ONLY channel 2 (B) of fresh 3-var RGB to 100 -> [255, 182, 100].
    assert!(fnv_game::mcm_json::write_option_channels_cached(
        &mut g,
        fresh.save_file.as_deref(),
        &fopts[1],
        [255.0, 182.0, 100.0],
        [false, false, true],
        Some(&tmp),
        &mut cache,
    ));
    assert_eq!(
        g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_fs_rgb")),
        Some(&vec![
            fnv_script::vm::XVal::Num(255.0),
            fnv_script::vm::XVal::Num(182.0),
            fnv_script::vm::XVal::Num(100.0),
        ])
    );

    // Partial channel failure: channel 0 writable AuxVar, channel 1 missing uiTrait -> preflight
    // rejects before mutating channel 0, leaving *_fs_pf completely absent (atomic failure).
    assert!(!fnv_game::mcm_json::write_option_channels_cached(
        &mut g,
        fresh.save_file.as_deref(),
        &fopts[2],
        [10.0, 20.0, 0.0],
        [true, true, false],
        Some(&tmp),
        &mut cache,
    ));
    assert!(
        g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_fs_pf")).is_none(),
        "failed multi-channel commit must not leave channel 0 mutated behind"
    );

    // 6. Fresh shared AuxVar with distinct installed fallback Data/Config INI values vs JSON
    //    defaults: editing ONLY Y to 75 via write_option_channels_cached_with_fallback preserves
    //    installed fallback X=35 and Z=85 in the AuxVar without writing X= or Z= into home INI!
    let fb_dir = tmp.join("FallbackConfig");
    let home_dir = tmp.join("HomeConfig");
    std::fs::create_dir_all(&fb_dir).unwrap();
    std::fs::create_dir_all(&home_dir).unwrap();
    std::fs::write(
        fb_dir.join("FreshFallback.ini"),
        "[P]\nX=35\nY=45\nZ=85\n[C]\nR=10\nG=120\nB=200\n",
    )
    .unwrap();
    let fb_json = r#"{
        "modName": "FreshFallback",
        "displayName": "Fresh Fallback",
        "saveFile": "FreshFallback.ini",
        "submenus": {
            "0": {
                "listTitle": "Main",
                "options": {
                    "1": {
                        "title": "Fallback Multi",
                        "type": 8,
                        "scales": [
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FB_XYZ", "key": 0, "configINI": "P:X", "default": 20 },
                            { "form": "00000014", "auxVar": "*_FB_XYZ", "key": 1, "configINI": "P:Y", "default": 40 },
                            { "form": "00000014", "auxVar": "*_FB_XYZ", "key": 2, "configINI": "P:Z", "default": 60 }
                        ]
                    },
                    "2": {
                        "title": "Fallback RGB3",
                        "type": 9,
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FB_RGB", "key": 0, "configINI": "C:R", "default": 255 },
                            { "form": "00000014", "auxVar": "*_FB_RGB", "key": 1, "configINI": "C:G", "default": 182 },
                            { "form": "00000014", "auxVar": "*_FB_RGB", "key": 2, "configINI": "C:B", "default": 66 }
                        ]
                    },
                    "3": {
                        "title": "Empty Var Entry",
                        "type": 9,
                        "vars": [
                            { "form": "00000014", "auxVar": "*_FB_E", "key": 0 },
                            {},
                            { "form": "00000014", "auxVar": "*_FB_E", "key": 2 }
                        ]
                    }
                }
            }
        }
    }"#;
    let fb_mod = parse_mcm_json(fb_json, &BTreeMap::new()).expect("fallback mod");
    // Option 3 (empty {} entry in vars[]) must be rejected during parsing.
    assert_eq!(fb_mod.submenus[0].options.iter().map(|o| o.id).collect::<Vec<_>>(), vec![1, 2]);
    let mut fb_cache = IniCache::default();
    assert!(fnv_game::mcm_json::write_option_channels_cached_with_fallback(
        &mut g,
        fb_mod.save_file.as_deref(),
        &fb_mod.submenus[0].options[0],
        [35.0, 75.0, 85.0],
        [false, true, false],
        Some(&home_dir),
        Some(&fb_dir),
        &mut fb_cache,
    ));
    assert_eq!(
        g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_fb_xyz")),
        Some(&vec![
            fnv_script::vm::XVal::Num(35.0),
            fnv_script::vm::XVal::Num(75.0),
            fnv_script::vm::XVal::Num(85.0),
        ]),
        "installed fallback Data/Config values (35, 85) must survive editing only Y"
    );
    let home_ini = std::fs::read_to_string(home_dir.join("FreshFallback.ini")).unwrap_or_default();
    assert!(
        home_ini.contains("Y=75")
            && home_ini.contains("X=35")
            && home_ini.contains("Z=85")
            && home_ini.contains("R=10")
            && home_ini.contains("G=120")
            && home_ini.contains("B=200"),
        "first home save must copy installed Data/Config keys so scripts retain untouched settings; got:\n{home_ini}"
    );
    assert_eq!(
        fb_cache.read_f64(&home_dir.join("FreshFallback.ini"), "P:X"),
        Some(35.0),
        "IniCache on home INI must see copied sibling keys immediately"
    );

    // Same for fresh 3-var RGB: edit ONLY G to 180 -> AuxVar preserves fallback R=10 and B=200.
    assert!(fnv_game::mcm_json::write_option_channels_cached_with_fallback(
        &mut g,
        fb_mod.save_file.as_deref(),
        &fb_mod.submenus[0].options[1],
        [10.0, 180.0, 200.0],
        [false, true, false],
        Some(&home_dir),
        Some(&fb_dir),
        &mut fb_cache,
    ));
    assert_eq!(
        g.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_fb_rgb")),
        Some(&vec![
            fnv_script::vm::XVal::Num(10.0),
            fnv_script::vm::XVal::Num(180.0),
            fnv_script::vm::XVal::Num(200.0),
        ])
    );
    let home_ini2 = std::fs::read_to_string(home_dir.join("FreshFallback.ini")).unwrap_or_default();
    assert!(
        home_ini2.contains("G=180")
            && home_ini2.contains("R=10")
            && home_ini2.contains("B=200")
            && home_ini2.contains("X=35")
            && home_ini2.contains("Y=75")
            && home_ini2.contains("Z=85"),
        "second edit on copied home INI must preserve all untouched keys; got:\n{home_ini2}"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn mid_commit_io_failure_rolls_back_auxvar_global_numvar_uitrait_ini_and_cache() {
    // Build a synthetic plugin with a QUST/SCPT (with a previously-absent numVar + auxVar)
    // and an un-overridden GLOB (42.0 inherited from plugin, absent from runtime globals map).
    const RB_GLOB: u32 = 0x0100_0B00;
    let bytes = script(&[(0, None, st(0x7FFF, &le16(0)))]);
    let mut subs = unit(1, &bytes, &[(1, "iToggle", 1)], &[]);
    subs.push(sub(b"SCTX", b"scn RbScript\nshort iToggle\n".to_vec()));
    let scpt = record(
        b"SCPT",
        0,
        SCRIPT & 0xFF_FFFF,
        &[vec![sub(b"EDID", z("RbScript"))], subs].concat(),
    );
    let qdata = sub(b"DATA", [vec![1u8, 0, 0, 0], 0.01f32.to_le_bytes().to_vec()].concat());
    let qust = record(
        b"QUST",
        0,
        QUEST & 0xFF_FFFF,
        &[
            sub(b"EDID", z("RbQuest")),
            sub(b"SCRI", (SCRIPT & 0xFF_FFFF).to_le_bytes().to_vec()),
            qdata,
        ],
    );
    let glob = record(
        b"GLOB",
        0,
        RB_GLOB & 0xFF_FFFF,
        &[
            sub(b"EDID", z("RbGlobal")),
            sub(b"FNAM", vec![b'f']),
            sub(b"FLTV", 42.0f32.to_le_bytes().to_vec()),
        ],
    );
    let plugin = [tes4(), top(b"GLOB", &glob), top(b"SCPT", &scpt), top(b"QUST", &qust)].concat();
    let plugins = vec![
        Plugin::parse(&tes4(), "Base.esm".into()).unwrap(),
        Plugin::parse(&plugin, "RollbackMod.esp".into()).unwrap(),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);

    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.new_game();
    let src = MemSource::default().with(
        "menus\\options\\start_menu.xml",
        r#"<menu name="StartMenu"><class>&StartMenu;</class><rect name="NOGLOW_BRANCH"><rect name="main_container"></rect></rect></menu>"#,
    );
    g.ui_tree.load_menu(&src, "menus\\options\\start_menu.xml").unwrap();
    McmDriver::open(&mut g);

    // Deliberately leave `RbGlobal` un-overridden in `World::globals` and `RbQuest.iToggle`
    // un-materialized in `Game::instances` so we can verify exact save-snapshot equivalence
    // (no phantom overrides or newly materialized script instances/vars after failed saves).
    let qkey = InstKey::Quest { quest: FormId(QUEST) };
    g.ui_tree.set("StartMenu/MCM/_Value", fnv_ui::Value::Num(17.0));
    g.ui_tree.update_values();
    g.ext.jip.aux.entry(QUEST).or_default().insert("*_rb_aux".into(), vec![fnv_script::vm::XVal::Num(21.0)]);

    let before_snap = g.snapshot();
    assert!(
        !before_snap.sim.globals.contains_key(&FormId(RB_GLOB)),
        "RbGlobal must start inherited without a runtime override"
    );
    assert!(
        !before_snap.instances.iter().any(|(k, _)| *k == qkey),
        "RbQuest script instance must start absent before any edit"
    );
    let before_snap_json = serde_json::to_string(&before_snap).unwrap();

    let tmp = std::env::temp_dir().join(format!("nvf-mcm-rollback-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let ok_ini = tmp.join("Ok.ini");
    let bad_dir_ini = tmp.join("BadDir.ini");
    let ro_ini = tmp.join("ReadOnly.ini");
    let unreached_ini = tmp.join("Unreached.ini");
    std::fs::create_dir_all(&bad_dir_ini).unwrap();
    let orig_bytes = b"; keep verbatim\n[Main]\nCh0=11\n";
    let unreached_bytes = b"; must stay untouched\n[Color]\nB=9\n";
    std::fs::write(&ok_ini, orig_bytes).unwrap();
    std::fs::write(&unreached_ini, unreached_bytes).unwrap();
    std::fs::write(&ro_ini, b"[Color]\nG=22\n").unwrap();
    let mut ro_perms = std::fs::metadata(&ro_ini).unwrap().permissions();
    ro_perms.set_readonly(true);
    std::fs::set_permissions(&ro_ini, ro_perms).unwrap();

    let mut cache = IniCache::default();
    assert_eq!(cache.read_f64(&ok_ini, "Main:Ch0"), Some(11.0));
    let loads_before = cache.load_count();

    let json = r#"{
        "modName": "RollbackMod",
        "displayName": "Rollback Mod",
        "saveFile": "Ok.ini",
        "submenus": {
            "0": {
                "listTitle": "Main",
                "options": {
                    "1": {
                        "title": "Read-Stage Fail Multi",
                        "type": 8,
                        "scales": [
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 }
                        ],
                        "vars": [
                            {
                                "form": "RbQuest",
                                "numVar": "iToggle",
                                "global": "RbGlobal",
                                "auxVar": "*_RB_Aux",
                                "key": 0,
                                "uiTrait": "StartMenu/MCM/_Value",
                                "configINI": "Main:Ch0"
                            },
                            {
                                "iniPath": "BadDir.ini",
                                "configINI": "Main:Ch1"
                            }
                        ]
                    },
                    "2": {
                        "title": "Mid-Flush Write Fail RGB",
                        "type": 9,
                        "vars": [
                            {
                                "iniPath": "Nested/NewlyCreated.ini",
                                "configINI": "Color:R"
                            },
                            {
                                "iniPath": "ReadOnly.ini",
                                "configINI": "Color:G"
                            },
                            {
                                "form": "RbQuest",
                                "numVar": "iToggle",
                                "global": "RbGlobal",
                                "iniPath": "Unreached.ini",
                                "configINI": "Color:B"
                            }
                        ]
                    },
                    "3": {
                        "title": "Mid-Flush Existing INI Rollback Multi",
                        "type": 8,
                        "scales": [
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 },
                            { "valueMin": 0, "valueMax": 100, "valueIncrement": 1 }
                        ],
                        "vars": [
                            {
                                "iniPath": "Ok.ini",
                                "configINI": "Main:Ch0"
                            },
                            {
                                "iniPath": "ReadOnly.ini",
                                "configINI": "Color:G"
                            }
                        ]
                    }
                }
            }
        }
    }"#;
    let parsed = parse_mcm_json(json, &BTreeMap::new()).expect("valid rollback mod");
    let opts = &parsed.submenus[0].options;

    // 1. Read-stage I/O failure (`BadDir.ini` is an existing directory):
    //    fails before mutating any in-memory state, save snapshot, cache, or disk file.
    assert!(!fnv_game::mcm_json::write_option_channels_cached_with_fallback(
        &mut g,
        parsed.save_file.as_deref(),
        &opts[0],
        [88.0, 99.0, 0.0],
        [true, true, false],
        Some(&tmp),
        None,
        &mut cache,
    ));
    assert_eq!(serde_json::to_string(&g.snapshot()).unwrap(), before_snap_json);
    assert_eq!(g.ui_tree.get_float("StartMenu/MCM/_Value"), Some(17.0));
    assert_eq!(
        g.ext.jip.aux.get(&QUEST).and_then(|m| m.get("*_rb_aux")),
        Some(&vec![fnv_script::vm::XVal::Num(21.0)]),
    );
    assert_eq!(std::fs::read(&ok_ini).unwrap(), orig_bytes);
    assert_eq!(cache.read_f64(&ok_ini, "Main:Ch0"), Some(11.0));
    assert_eq!(cache.load_count(), loads_before);

    // 2. Actual mid-flush `fs::write` failure (`ReadOnly.ini` passes read staging, fails write):
    //    Channel 0 writes `Ok.ini` (or creates `Nested/NewlyCreated.ini`), Channel 1 fails on
    //    `ReadOnly.ini`, and Channel 2 (`Unreached.ini`) is never touched.
    if std::fs::OpenOptions::new().write(true).open(&ro_ini).is_err() {
        let new_dir = tmp.join("Nested");
        let new_ini = new_dir.join("NewlyCreated.ini");
        assert!(!new_ini.exists());
        assert!(!fnv_game::mcm_json::write_option_channels_cached_with_fallback(
            &mut g,
            parsed.save_file.as_deref(),
            &opts[1],
            [50.0, 60.0, 70.0],
            [true, true, true],
            Some(&tmp),
            None,
            &mut cache,
        ));
        assert!(!new_ini.exists(), "newly created INI file must be removed on mid-flush rollback");
        assert!(!new_dir.exists(), "newly created empty parent dir must be removed on rollback");
        assert_eq!(std::fs::read(&unreached_ini).unwrap(), unreached_bytes);
        assert_eq!(
            serde_json::to_string(&g.snapshot()).unwrap(),
            before_snap_json,
            "failed mid-flush commit must not materialize global overrides or script instances"
        );

        // Existing `Ok.ini` written on Channel 0 must roll back verbatim when Channel 1 fails write.
        assert!(!fnv_game::mcm_json::write_option_channels_cached_with_fallback(
            &mut g,
            parsed.save_file.as_deref(),
            &opts[2],
            [77.0, 88.0, 0.0],
            [true, true, false],
            Some(&tmp),
            None,
            &mut cache,
        ));
        assert_eq!(std::fs::read(&ok_ini).unwrap(), orig_bytes);
        assert_eq!(cache.read_f64(&ok_ini, "Main:Ch0"), Some(11.0));
        assert_eq!(serde_json::to_string(&g.snapshot()).unwrap(), before_snap_json);
    }

    let mut rw_perms = std::fs::metadata(&ro_ini).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    rw_perms.set_readonly(false);
    let _ = std::fs::set_permissions(&ro_ini, rw_perms);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn script_ini_write_menu_save_script_read_and_next_script_write_preserve_both_keys_and_numvar_warns_once() {
    use fnv_game::mcm_json::{
        parse_mcm_json, read_option_value_cached_with_fallback,
        write_option_channels_cached_with_fallback, write_option_value_cached_with_fallback,
        IniCache,
    };

    let tmp = std::env::temp_dir().join(format!(
        "nvf-mcm-script-ini-sync-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let mods_root = tmp.join("mods");
    let config_dir = mods_root.join("Config");
    std::fs::create_dir_all(&config_dir).unwrap();

    // Configure write + config roots just like a live game session so script `SetINIFloat`
    // writes to `<home>/mods/Config` AND populates `g.mod_files.written`.
    let plugins = vec![Plugin::parse(&tes4(), "Base.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.new_game();
    let prev_roots = fnv_game::mod_files::Roots {
        read: vec![],
        write: Some(mods_root.clone()),
        config: Some(config_dir.clone()),
        ..Default::default()
    };
    fnv_game::mod_files::set_roots(prev_roots);

    let json = r#"{
        "modName": "SyncMod",
        "displayName": "Sync Mod",
        "saveFile": "SyncMod.ini",
        "submenus": {
            "0": {
                "listTitle": "Main",
                "options": {
                    "1": {
                        "title": "Single Toggle",
                        "type": 5,
                        "vars": [{ "configINI": "Main:MenuSingle", "default": 0 }]
                    },
                    "2": {
                        "title": "Multi Scale",
                        "type": 8,
                        "scales": [
                            { "title": "A", "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 },
                            { "title": "B", "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 }
                        ],
                        "vars": [
                            { "configINI": "Main:MultiA", "default": 10 },
                            { "configINI": "Main:MultiB", "default": 20 }
                        ]
                    },
                    "3": {
                        "title": "Missing NumVar",
                        "type": 5,
                        "vars": [{ "form": "00000014", "numVar": "iDoesNotExist", "default": 0 }]
                    }
                }
            }
        }
    }"#;
    let parsed = parse_mcm_json(json, &BTreeMap::new()).expect("parse sync mod");
    let opts = &parsed.submenus[0].options;
    let mut cache = IniCache::default();

    // 1. Script writes `Main:ScriptFirst = 11` via SetINIFloat (populates ModFiles::written + disk).
    assert!(matches!(
        fnv_game::mod_files::call(
            &mut g,
            "setinifloat",
            &[
                fnv_script::vm::XVal::Str("Main:ScriptFirst".into()),
                fnv_script::vm::XVal::Num(11.0),
                fnv_script::vm::XVal::Str("SyncMod.ini".into()),
            ]
        ),
        Some(Ok(_))
    ));
    assert_eq!(
        fnv_game::mod_files::call(
            &mut g,
            "getinifloat",
            &[
                fnv_script::vm::XVal::Str("Main:ScriptFirst".into()),
                fnv_script::vm::XVal::Str("SyncMod.ini".into()),
            ]
        ),
        Some(Ok(fnv_script::vm::XVal::Num(11.0)))
    );

    // 2. Menu writes `Main:MenuSingle = 1` (single-channel path).
    assert!(write_option_value_cached_with_fallback(
        &mut g,
        parsed.save_file.as_deref(),
        &opts[0],
        1.0,
        Some(&config_dir),
        None,
        &mut cache,
    ));

    // 3. Script immediately reads `Main:MenuSingle` -> must see 1 (not stale pre-menu text!).
    assert_eq!(
        fnv_game::mod_files::call(
            &mut g,
            "getinifloat",
            &[
                fnv_script::vm::XVal::Str("Main:MenuSingle".into()),
                fnv_script::vm::XVal::Str("SyncMod.ini".into()),
            ]
        ),
        Some(Ok(fnv_script::vm::XVal::Num(1.0))),
        "script GetINIFloat must see single-channel menu save immediately"
    );

    // 4. Script writes another key `Main:ScriptSecond = 22` -> must NOT clobber `MenuSingle=1`!
    assert!(matches!(
        fnv_game::mod_files::call(
            &mut g,
            "setinifloat",
            &[
                fnv_script::vm::XVal::Str("Main:ScriptSecond".into()),
                fnv_script::vm::XVal::Num(22.0),
                fnv_script::vm::XVal::Str("SyncMod.ini".into()),
            ]
        ),
        Some(Ok(_))
    ));

    // 5. Menu writes multi-channel `Main:MultiA = 33, Main:MultiB = 44`.
    assert!(write_option_channels_cached_with_fallback(
        &mut g,
        parsed.save_file.as_deref(),
        &opts[1],
        [33.0, 44.0, 0.0],
        [true, true, false],
        Some(&config_dir),
        None,
        &mut cache,
    ));
    assert_eq!(
        fnv_game::mod_files::call(
            &mut g,
            "getinifloat",
            &[
                fnv_script::vm::XVal::Str("Main:MultiA".into()),
                fnv_script::vm::XVal::Str("SyncMod.ini".into()),
            ]
        ),
        Some(Ok(fnv_script::vm::XVal::Num(33.0))),
        "script GetINIFloat must see multi-channel menu save immediately"
    );

    // 6. Script writes `Main:ScriptThird = 55` -> all six keys must survive on disk!
    assert!(matches!(
        fnv_game::mod_files::call(
            &mut g,
            "setinifloat",
            &[
                fnv_script::vm::XVal::Str("Main:ScriptThird".into()),
                fnv_script::vm::XVal::Num(55.0),
                fnv_script::vm::XVal::Str("SyncMod.ini".into()),
            ]
        ),
        Some(Ok(_))
    ));

    let disk_text = std::fs::read_to_string(config_dir.join("SyncMod.ini")).unwrap();
    for expected in ["ScriptFirst=11", "MenuSingle=1", "ScriptSecond=22", "MultiA=33", "MultiB=44", "ScriptThird=55"] {
        assert!(
            disk_text.contains(expected),
            "expected {expected:?} in SyncMod.ini after interleaved script+menu writes; got:\n{disk_text}"
        );
    }

    // 7. Missing numVar read warns at most once per visit across repeated frames, and resets on clear().
    assert_eq!(cache.warned_num_var_count(), 0);
    for _ in 0..5 {
        let _ = read_option_value_cached_with_fallback(
            &g,
            parsed.save_file.as_deref(),
            &opts[2],
            Some(&config_dir),
            None,
            &mut cache,
        );
    }
    assert_eq!(cache.warned_num_var_count(), 1, "missing numVar must latch once per visit");
    cache.clear();
    assert_eq!(cache.warned_num_var_count(), 0, "closing Mods page clears per-visit warning latch");

    // 8. Cross-option shared AuxVar sibling preservation: editing option at key 1 on an
    //    uninitialized AuxVar preserves sibling option at key 0 from INI/fallback instead of
    //    zero-filling slot 0!
    let shared_ini = config_dir.join("SharedAux.ini");
    std::fs::write(&shared_ini, "[Main]\nFirst=0.6\nSecond=0.4\n").unwrap();
    let shared_json = r#"{
        "modName": "SharedAuxMod",
        "displayName": "Shared Aux Mod",
        "saveFile": "SharedAux.ini",
        "submenus": {
            "0": {
                "listTitle": "Main",
                "options": {
                    "1": {
                        "title": "Second Slot",
                        "type": 2.5,
                        "scale": { "valueDecimal": 1, "valueIncrement": 0.1, "valueMin": 0.0, "valueMax": 2.0 },
                        "vars": [{ "form": "00000014", "auxVar": "*_Shared_CrossOpt", "key": 1, "configINI": "Main:Second", "default": 0.4 }]
                    },
                    "2": {
                        "title": "First Slot",
                        "type": 2.5,
                        "scale": { "valueDecimal": 1, "valueIncrement": 0.1, "valueMin": 0.0, "valueMax": 2.0 },
                        "vars": [{ "form": "00000014", "auxVar": "*_Shared_CrossOpt", "key": 0, "configINI": "Main:First", "default": 0.6 }]
                    }
                }
            }
        }
    }"#;
    let shared_mod = parse_mcm_json(shared_json, &BTreeMap::new()).expect("parse shared aux mod");
    let mut shared_cache = IniCache::default();
    assert!(fnv_game::mcm_json::write_mod_option_value_cached_with_fallback(
        &mut g,
        &shared_mod,
        &shared_mod.submenus[0].options[0],
        0.5,
        Some(&config_dir),
        None,
        &mut shared_cache,
    ));
    assert_eq!(
        read_option_value_cached_with_fallback(
            &g,
            shared_mod.save_file.as_deref(),
            &shared_mod.submenus[0].options[0],
            Some(&config_dir),
            None,
            &mut shared_cache,
        ),
        0.5,
        "edited option at key 1 must hold 0.5"
    );
    assert_eq!(
        read_option_value_cached_with_fallback(
            &g,
            shared_mod.save_file.as_deref(),
            &shared_mod.submenus[0].options[1],
            Some(&config_dir),
            None,
            &mut shared_cache,
        ),
        0.6,
        "sibling option at key 0 must keep 0.6 instead of being zero-filled when AuxVar grows"
    );

    // 9. Multi-channel cross-option sibling preservation + cross-submenu Defaults reset +
    //    packed single-var Color INI-over-global precedence when seeding siblings.
    const LOSSY_COLOR_GLOB: u32 = 0x0100_0C10;
    let color_glob = record(
        b"GLOB",
        0,
        LOSSY_COLOR_GLOB & 0xFF_FFFF,
        &[
            sub(b"EDID", z("LossyColorGlob")),
            sub(b"FNAM", vec![b'f']),
            // Intentionally different/lossy global value (111111111) vs exact INI (255128064).
            sub(b"FLTV", 111_111_111.0f32.to_le_bytes().to_vec()),
        ],
    );
    let c_plugin = [tes4(), top(b"GLOB", &color_glob)].concat();
    let c_plugins = vec![
        Plugin::parse(&tes4(), "Base.esm".into()).unwrap(),
        Plugin::parse(&c_plugin, "ColorPrec.esp".into()).unwrap(),
    ];
    let c_lo = LoadOrder::new(&c_plugins).unwrap();
    let c_forms = FormStore::build(&c_lo, &schema);
    let c_refs = RefTable::build(&c_lo, &schema);
    let c_data = GameData::build(&c_lo, &schema, FunctionTable::load(&p).unwrap(), &j, &c_refs);
    let mut cg = fnv_extender::new_game(&c_data, World::new(&c_forms, &c_refs, SimConfig::default()), cfg);
    cg.new_game();

    let multi_cross_ini = config_dir.join("MultiCross.ini");
    std::fs::write(
        &multi_cross_ini,
        "[Main]\nPackedColor=255128064\nSub0Scalar=42\nMsX=10\nMsY=20\nSub1Scalar=99\n",
    )
    .unwrap();
    let multi_cross_json = r#"{
        "modName": "MultiCrossMod",
        "displayName": "Multi Cross Mod",
        "saveFile": "MultiCross.ini",
        "submenus": {
            "0": {
                "listTitle": "Page 0",
                "options": {
                    "1": {
                        "title": "Packed Color Slot 0",
                        "type": 9,
                        "vars": [{ "form": "00000014", "auxVar": "*_MC_Aux", "key": 0, "global": "01000C10", "configINI": "Main:PackedColor", "default": 100100100 }]
                    },
                    "2": {
                        "title": "Sub0 Scalar Slot 0 (Reset Aux)",
                        "type": 2,
                        "scale": { "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 },
                        "vars": [{ "form": "00000014", "auxVar": "*_Reset_Aux", "key": 0, "configINI": "Main:Sub0Scalar", "default": 5 }]
                    },
                    "3": {
                        "title": "MultiScale Slots 1..2",
                        "type": 8,
                        "scales": [
                            { "title": "X", "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 },
                            { "title": "Y", "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_MC_Aux", "key": 1, "configINI": "Main:MsX", "default": 10 },
                            { "form": "00000014", "auxVar": "*_MC_Aux", "key": 2, "configINI": "Main:MsY", "default": 20 }
                        ]
                    }
                }
            },
            "1": {
                "listTitle": "Page 1",
                "options": {
                    "1": {
                        "title": "Sub1 Reset Target Slot 2",
                        "type": 2,
                        "scale": { "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 },
                        "vars": [{ "form": "00000014", "auxVar": "*_Reset_Aux", "key": 2, "configINI": "Main:Sub1Scalar", "default": 15 }]
                    }
                }
            }
        }
    }"#;
    let mc_mod = parse_mcm_json(multi_cross_json, &BTreeMap::new()).expect("parse multi cross mod");
    let mut mc_cache = IniCache::default();

    // 9a. MultiScale edit on slots 1..2 must seed sibling Packed Color slot 0 using exact INI
    //     precedence (`255128064`), NOT the lossy `GLOB` (`111111111`) and NOT `0.0`!
    assert!(fnv_game::mcm_json::write_mod_option_channels_cached_with_fallback(
        &mut cg,
        &mc_mod,
        &mc_mod.submenus[0].options[2],
        [10.0, 77.0, 0.0],
        [false, true, false],
        Some(&config_dir),
        None,
        &mut mc_cache,
    ));
    assert_eq!(
        cg.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_mc_aux")),
        Some(&vec![
            fnv_script::vm::XVal::Num(255_128_064.0),
            fnv_script::vm::XVal::Num(10.0),
            fnv_script::vm::XVal::Num(77.0),
        ]),
        "multi-channel edit must preserve cross-option Packed Color slot 0 with exact INI precedence"
    );

    // 9b. Resetting submenu 1 to defaults (key 2 -> default 15) must preserve cross-submenu
    //     sibling in submenu 0 (key 0 -> INI value 42) instead of zero-filling slot 0!
    assert_eq!(
        fnv_game::mcm_json::reset_mod_submenu_defaults_with_fallback(
            &mut cg,
            &mc_mod,
            1,
            Some(&config_dir),
            None,
            &mut mc_cache,
        ),
        1
    );
    assert_eq!(
        read_option_value_cached_with_fallback(
            &cg,
            mc_mod.save_file.as_deref(),
            &mc_mod.submenus[0].options[1],
            Some(&config_dir),
            None,
            &mut mc_cache,
        ),
        42.0,
        "resetting submenu 1 must preserve submenu 0 sibling at key 0 (42) instead of zero-filling"
    );
    assert_eq!(
        read_option_value_cached_with_fallback(
            &cg,
            mc_mod.save_file.as_deref(),
            &mc_mod.submenus[1].options[0],
            Some(&config_dir),
            None,
            &mut mc_cache,
        ),
        15.0,
        "submenu 1 option must reset to its declared default 15"
    );

    // 9c. Sparse masked MultiScale (keys 0 & 2) with an unrelated sibling option at key 1:
    //     editing ONLY key 0 (mask [true, false, false]) expands the shared AuxVar to length 3
    //     for intra-option key 2 AND must preserve the cross-option sibling at key 1 (55) instead
    //     of zero-filling slot 1!
    let sparse_ini = config_dir.join("SparseMask.ini");
    std::fs::write(&sparse_ini, "[Main]\nK0=10\nK1=55\nK2=30\n").unwrap();
    let sparse_json = r#"{
        "modName": "SparseMaskMod",
        "displayName": "Sparse Mask Mod",
        "saveFile": "SparseMask.ini",
        "submenus": {
            "0": {
                "listTitle": "Page 0",
                "options": {
                    "1": {
                        "title": "Sparse MultiScale (keys 0 & 2)",
                        "type": 8,
                        "scales": [
                            { "title": "A", "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 },
                            { "title": "C", "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 }
                        ],
                        "vars": [
                            { "form": "00000014", "auxVar": "*_Sparse_Aux", "key": 0, "configINI": "Main:K0", "default": 10 },
                            { "form": "00000014", "auxVar": "*_Sparse_Aux", "key": 2, "configINI": "Main:K2", "default": 30 }
                        ]
                    },
                    "2": {
                        "title": "Middle Sibling (key 1)",
                        "type": 2,
                        "scale": { "valueDecimal": 0, "valueIncrement": 1, "valueMin": 0, "valueMax": 100 },
                        "vars": [
                            { "form": "00000014", "auxVar": "*_Sparse_Aux", "key": 1, "configINI": "Main:K1", "default": 5 }
                        ]
                    }
                }
            }
        }
    }"#;
    let sparse_mod = parse_mcm_json(sparse_json, &BTreeMap::new()).expect("parse sparse mask mod");
    let mut sparse_cache = IniCache::default();
    assert!(fnv_game::mcm_json::write_mod_option_channels_cached_with_fallback(
        &mut cg,
        &sparse_mod,
        &sparse_mod.submenus[0].options[0],
        [88.0, 30.0, 0.0],
        [true, false, false],
        Some(&config_dir),
        None,
        &mut sparse_cache,
    ));
    assert_eq!(
        cg.ext.jip.aux.get(&0x14).and_then(|m| m.get("*_sparse_aux")),
        Some(&vec![
            fnv_script::vm::XVal::Num(88.0),
            fnv_script::vm::XVal::Num(55.0),
            fnv_script::vm::XVal::Num(30.0),
        ]),
        "sparse masked MultiScale (key 0 dirty, key 2 intra-option) must preserve cross-option sibling at key 1 (55)"
    );

    fnv_game::mod_files::set_roots(fnv_game::mod_files::Roots::default());
    let _ = std::fs::remove_dir_all(&tmp);
}
