//! The loaded mods that register with MCM and are not on the native Mods page's list, each
//! with why (`fnv_game::mcm_shim::missing_legacy_mods`, #10551). Five made-up plugins with
//! the same registration: one that works, one whose script stops before it, one whose source
//! does not compile, one whose quest never starts, and one that asks for a condition that is
//! not met. A sixth names the list in a comment only.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{menus, GameConfig};
use fnv_game::mcm_driver::McmDriver;
use fnv_game::mcm_shim::{missing_legacy_mods, registered_legacy_mods};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

/// A plugin without masters: a registration item, a script and its quest, their editor ids
/// after `tag`. `before` runs in front of the registration, whose `ITEM` is the item.
fn mcm_mod(tag: &str, before: &str, register: &str, quest_starts: bool) -> Vec<u8> {
    let register = register.replace("ITEM", &format!("Probe{tag}Item"));
    let source = format!(
        "scn Probe{tag}Script\nshort iDone\nref rList\nref rNone\n\nBegin MenuMode 1013\n  if iDone == 0\n{before}\n{register}\n    set iDone to 1\n  endif\nEnd\n"
    );
    // The bytes hold a function the table does not know, so the script runs from its source.
    let bytes = script(&[(0, None, st(0x7FFF, &le16(0)))]);
    let mut subs = unit(1, &bytes, &[(1, "iDone", 1), (2, "rList", 0), (3, "rNone", 0)], &[0xA00]);
    subs.push(sub(b"SCTX", source.into_bytes()));
    let scpt = record(b"SCPT", 0, 0x900, &[vec![sub(b"EDID", z(&format!("Probe{tag}Script")))], subs].concat());
    let data = sub(b"DATA", [vec![u8::from(quest_starts), 0, 0, 0], 0.01f32.to_le_bytes().to_vec()].concat());
    let qust = record(b"QUST", 0, 0x800, &[sub(b"EDID", z(&format!("Probe{tag}Quest"))), sub(b"SCRI", 0x900u32.to_le_bytes().to_vec()), data]);
    let value = sub(b"DATA", [1i32.to_le_bytes().to_vec(), 0.0f32.to_le_bytes().to_vec()].concat());
    let misc = record(b"MISC", 0, 0xA00, &[sub(b"EDID", z(&format!("Probe{tag}Item"))), sub(b"FULL", z(&format!("Probe Mod {tag}"))), value]);
    [tes4(), top(b"SCPT", &scpt), top(b"QUST", &qust), top(b"MISC", &misc)].concat()
}

#[test]
fn the_mods_missing_from_the_native_page_are_named_with_why() {
    let by_number = "    set rList to BuildRef (GetModIndex \"The Mod Configuration Menu.esp\") 2790\n    ListAddForm rList ITEM";
    let by_text = "    let rList := GetFormFromMod \"The Mod Configuration Menu.esp\" \"000AE6\"\n    ListAddForm rList ITEM";
    // The stand-in for the game's file, then the mods at 1 to 6.
    let mods = [
        ("Listed.esp", mcm_mod("Listed", "", by_number, true)),
        // An extender's function called on a reference that holds nothing stops a quest script
        // [observed: capture p169, scripts.md §4.2].
        ("Stops.esp", mcm_mod("Stops", "    rNone.TogglePurgeOnUnload 1", by_number, true)),
        ("NoCompile.esp", mcm_mod("NoCompile", "    set iNotDeclared to 1", by_text, true)),
        ("NotStarted.esp", mcm_mod("NotStarted", "", by_text, false)),
        ("Waits.esp", mcm_mod("Waits", "    if iDone == 0\n      return\n    endif", by_text, true)),
        ("Comment.esp", mcm_mod("Comment", "", "    ; ListAddForm rList ITEM, on form 2790", true)),
    ];
    let mut plugins = vec![Plugin::parse(&tes4(), "Base.esm".into()).unwrap()];
    plugins.extend(mods.iter().map(|(name, bytes)| Plugin::parse(bytes, (*name).into()).unwrap()));
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let functions = root.join("script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&functions).unwrap(), &j, &refs);

    let cfg = GameConfig { native_mcm: true, ..GameConfig::default() };
    let mut g = fnv_extender::new_game(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.new_game();
    g.menu = Some(menus::START);
    McmDriver::open(&mut g);
    g.frames(3);

    let listed: Vec<u32> = registered_legacy_mods(&g).iter().map(|m| m.mod_index).collect();
    assert_eq!(listed, [1]);
    let missing = missing_legacy_mods(&g);
    let whys: Vec<(&str, &str)> = missing.iter().map(|m| (m.plugin.as_str(), m.why.as_str())).collect();
    assert_eq!(whys.iter().map(|w| w.0).collect::<Vec<_>>(), ["Stops.esp", "NoCompile.esp", "NotStarted.esp", "Waits.esp"]);
    assert_eq!(whys[0].1, "its script's last error: togglepurgeonunload called on no reference");
    assert!(whys[1].1.starts_with("its script did not compile (line "), "{}", whys[1].1);
    assert_eq!(whys[2].1, "its quest is not running, so its script did not run");
    assert_eq!(whys[3].1, "no error seen in its script");
    assert!(missing[0].script.starts_with("Stops.esp|"), "{}", missing[0].script);
}
