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
    requirements_met, write_option_value_cached, IniCache, McmJsonRequirement,
};
use fnv_game::mcm_shim::{
    effective_mcm_mod_index, has_registered_legacy_mods, should_suppress_scriptrunner_file,
    synthetic_form_sig, synthetic_global_value, synthetic_shim_active, synthetic_slot_occupied,
    SYNTHETIC_MCM_MODS_LIST, SYNTHETIC_MCM_MOD_INDEX, SYNTHETIC_MCM_VERSION_GLOBAL,
};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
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

#[test]
fn native_mcm_runs_legacy_mod_with_zero_mcm_files() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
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
    assert_eq!(snap.options[0].kind, McmOptionType::Toggle);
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
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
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
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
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
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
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
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();
    McmDriver::open(&mut g);

    let json = r#"{
        "modName": "EFOV",
        "displayName": "$name",
        "saveFile": "EFOV_Config.ini",
        "submenus": {
            "1": {
                "listTitle": "FOV",
                "options": {
                    "1": {
                        "title": "$fov",
                        "type": 2,
                        "enable": 1,
                        "vars": [{
                            "form": "00000014",
                            "auxVar": "*_EFOV_FOVP1",
                            "key": 0,
                            "configINI": "FOV:1stPerson",
                            "uiTrait": "StartMenu/MCM/_Value",
                            "default": 75
                        }],
                        "scale": { "valueMin": 10, "valueMax": 160, "valueIncrement": 1, "valueDecimal": 0 }
                    }
                }
            }
        }
    }"#;
    let tr: BTreeMap<String, String> = parse_translation_ini("$name=Enhanced FOV\n$fov=1st Person\n");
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
    assert!(tmp.join("EFOV_Config.ini").exists());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn native_mcm_json_requirements_resolve_supported_dlls_and_reject_unknown() {
    let f = fixture();
    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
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

    // Unversioned supported plugins (UIO, SUP, ClimateControl, AnhNVSE):
    // presence-only requirements pass, while versioned requirements are rejected cleanly.
    for dll in ["ui_organizer", "uio.dll", "supnvse", "climatecontrol", "anhnvse"] {
        assert!(
            requirements_met(&g, None, &[McmJsonRequirement::Dll { file: dll.into(), min_version: None }]),
            "presence-only requirement for {dll} should pass",
        );
        assert!(
            !requirements_met(
                &g,
                None,
                &[McmJsonRequirement::Dll { file: dll.into(), min_version: Some("1.0".into()) }],
            ),
            "versioned requirement for unversioned plugin {dll} must be rejected",
        );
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
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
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
