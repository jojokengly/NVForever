//! Integration tests for ShowOff `WriteToJSON` `"/-"` array append, `FileExists`
//! visibility of `GameRoot\Data\...` files written via `WriteToJSON`, and canonical
//! `.fos` save-name delivery to xNVSE `SaveGame` / `LoadGame` handlers.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::mod_files;
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;
use std::sync::Mutex;

static ROOTS_LOCK: Mutex<()> = Mutex::new(());

fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(6 + data.len());
    b.extend_from_slice(tag);
    b.extend_from_slice(&(data.len() as u16).to_le_bytes());
    b.extend_from_slice(data);
    b
}

fn record(tag: &[u8; 4], flags: u32, id: u32, subs: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = subs.iter().flat_map(|s| s.iter().copied()).collect();
    let mut b = Vec::with_capacity(24 + body.len());
    b.extend_from_slice(tag);
    b.extend_from_slice(&(body.len() as u32).to_le_bytes());
    b.extend_from_slice(&flags.to_le_bytes());
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&body);
    b
}

fn top(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(24 + body.len());
    b.extend_from_slice(b"GRUP");
    b.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
    b.extend_from_slice(tag);
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(body);
    b
}

fn tes4() -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.34f32.to_le_bytes());
    hedr.extend_from_slice(&0u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    record(b"TES4", 1, 0, &[sub(b"HEDR", &hedr)])
}

fn z(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let npcs = record(b"NPC_", 0, 0x7, &[sub(b"EDID", &z("Player"))]);
    let bytes = [tes4(), top(b"NPC_", &npcs)].concat();
    let plugins = vec![Plugin::parse(&bytes, "JsonAppendTest.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let world = World::new(&f.forms, &f.refs, SimConfig::default());
    Game::new(&f.data, world, GameConfig { strict: true, ..GameConfig::default() })
}

fn q(g: &mut Game, body: &str) -> XVal {
    g.run_query(&format!("Begin Function {{ }}\n{body}\nEnd\n"), RunCtx::default())
        .unwrap_or_else(|e| panic!("{body}: {e}"))
}

fn n(g: &mut Game, expr: &str) -> f64 {
    let body = if expr.contains('\n') {
        expr.to_string()
    } else {
        format!("SetFunctionValue ({expr})")
    };
    match q(g, &body) {
        XVal::Num(x) => x,
        XVal::Ref(r) => f64::from(r),
        v => panic!("{expr}: {v:?}"),
    }
}

fn s(g: &mut Game, body: &str) -> String {
    match q(g, body) {
        XVal::Str(t) => t,
        v => panic!("{body}: {v:?}"),
    }
}

#[test]
fn writetojson_append_on_missing_and_existing_array_round_trips() {
    let f = fixture();
    let mut g = game(&f);

    // Appending with "/-" to a missing/null file promotes the root to a JSON array `[e1]`
    // instead of an object `{"-": e1}`, and a second "/-" appends `[e1, e2]`.
    assert_eq!(
        n(
            &mut g,
            r#"
array_var a1
let a1 := Ar_Map "id"::"Easy Pete" "loc"::"Goodsprings"
let a1["time"] := 85562118
SetFunctionValue (WriteToJSON a1 "Data\DialogueHistory\fresh_append.json" "/-" 0 1 0)
"#,
        ),
        1.0
    );
    assert_eq!(
        n(
            &mut g,
            r#"
array_var a2
let a2 := Ar_Map "id"::"Sunny Smiles" "loc"::"Goodsprings"
let a2["time"] := 85562200
SetFunctionValue (WriteToJSON a2 "Data\DialogueHistory\fresh_append.json" "/-" 0 1 0)
"#,
        ),
        1.0
    );
    assert_eq!(
        n(
            &mut g,
            r#"
array_var aRead
let aRead := ReadFromJSON "Data\DialogueHistory\fresh_append.json" "" 0 1
SetFunctionValue (Ar_Size aRead)
"#,
        ),
        2.0
    );
    assert_eq!(
        s(
            &mut g,
            r#"
array_var aRead
let aRead := ReadFromJSON "Data\DialogueHistory\fresh_append.json" "" 0 1
string_var who
let who := aRead[0]["id"]
SetFunctionValue who
"#,
        ),
        "Easy Pete"
    );
    assert_eq!(
        s(
            &mut g,
            r#"
array_var aRead
let aRead := ReadFromJSON "Data\DialogueHistory\fresh_append.json" "" 0 1
string_var who
let who := aRead[1]["id"]
SetFunctionValue who
"#,
        ),
        "Sunny Smiles"
    );
}

#[test]
fn fileexists_sees_writetojson_data_files_in_session_and_across_cold_reload() {
    let _guard = ROOTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = std::env::temp_dir().join(format!("nvf_diahist_persist_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mods_dir = tmp.join("home").join("mods");
    let data_dir = tmp.join("game").join("Data");
    std::fs::create_dir_all(&mods_dir).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();

    mod_files::set_roots(mod_files::Roots {
        write: Some(mods_dir.clone()),
        read: vec![mods_dir.clone(), data_dir.clone()],
        ..Default::default()
    });
    let f = fixture();

    // Session 1: save a dialogue entry to Data\DialogueHistory\quicksave.json via WriteToJSON
    // and verify FileExists sees both the file and folder immediately in-session.
    {
        let mut g = game(&f);
        assert_eq!(n(&mut g, r#"FileExists "DialogueHistory\quicksave.json""#), 0.0);
        assert_eq!(
            n(
                &mut g,
                r#"
array_var aEntry
let aEntry := Ar_Map "id"::"Easy Pete" "loc"::"Goodsprings"
WriteToJSON (Ar_Construct "array") "Data\DialogueHistory\quicksave.json" "" 0 1 0
WriteToJSON aEntry "Data\DialogueHistory\quicksave.json" "/-" 0 1 0
array_var aAll
let aAll := ReadFromJSON "Data\DialogueHistory\quicksave.json" "" 0 1
SetFunctionValue (WriteToJSON aAll "Data\DialogueHistory\quicksave.json" "" 0 1 1 1)
"#,
            ),
            1.0
        );
        assert_eq!(n(&mut g, r#"FileExists "DialogueHistory\quicksave.json""#), 1.0);
        assert_eq!(n(&mut g, r#"FileExists "DialogueHistory" 1"#), 1.0);
    }

    // Session 2 (fresh Game = cold --load): FileExists must see the file written under
    // GameRoot\Data\DialogueHistory\quicksave.json so OnLoadGame does NOT overwrite it with [].
    {
        let mut g = game(&f);
        assert_eq!(n(&mut g, r#"FileExists "DialogueHistory\quicksave.json""#), 1.0);
        assert_eq!(n(&mut g, r#"FileExists "DialogueHistory" 1"#), 1.0);
        assert_eq!(n(&mut g, r#"FileExists "DialogueHistory\nonexistent.json""#), 0.0);
        assert_eq!(
            s(
                &mut g,
                r#"
array_var aAll
let aAll := ReadFromJSON "Data\DialogueHistory\quicksave.json" "" 0 1
string_var who
let who := aAll[0]["id"]
SetFunctionValue who
"#,
            ),
            "Easy Pete"
        );
    }

    mod_files::set_roots(mod_files::Roots::default());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn savegame_and_loadgame_events_canonicalize_save_name_to_fos_and_persist_dialogue_history() {
    let _guard = ROOTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = std::env::temp_dir().join(format!("nvf_diahist_events_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let mods_dir = tmp.join("home").join("mods");
    let data_dir = tmp.join("game").join("Data");
    std::fs::create_dir_all(&mods_dir).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();

    mod_files::set_roots(mod_files::Roots {
        write: Some(mods_dir.clone()),
        read: vec![mods_dir.clone(), data_dir.clone()],
        ..Default::default()
    });
    let f = fixture();

    let register_handlers = r#"
SetEventHandler "SaveGame" (Begin Function {string_var sSaveName}
    string_var sJson
    let sJson := sv_Construct "Data\DialogueHistory\%z.json" (sSaveName[0:-5])
    array_var aJSON
    let aJSON := ReadFromJSON (Player.AuxVarGetStr "*DiaHist_Save") "" 0 1
    CloseFileSO (Player.AuxVarGetStr "*DiaHist_Save") 1
    Player.AuxVarSetStr "*DiaHist_Save" sJson
    if eval (Ar_Size aJSON) > 0 || FileExists (sJson[5:-1])
        WriteToJSON aJSON sJson "" 0 1 1 1
    endif
End)
SetEventHandler "LoadGame" (Begin Function {string_var sSaveName}
    string_var sRel
    let sRel := sv_Construct "DialogueHistory\%z.json" (sSaveName[0:-5])
    string_var sFull
    let sFull := "Data\" + sRel
    CloseFileSO (Player.AuxVarGetStr "*DiaHist_Save") 1
    Player.AuxVarSetStr "*DiaHist_Save" sFull
    if eval FileExists sRel == 0
        WriteToJSON (Ar_Construct "array") sFull "" 0 1 0
    endif
End)
"#;

    // Session 1: NewGame initializes _NewGame.json, dialogue appends via "/-", and SaveGame
    // receives bare stem "quicksave" (as nvf-play save.rs sends) -> canonicalized to
    // "quicksave.fos" -> writes Data\DialogueHistory\quicksave.json.
    {
        let mut g = game(&f);
        q(&mut g, register_handlers);
        q(
            &mut g,
            r#"
Player.AuxVarSetStr "*DiaHist_Save" "Data\DialogueHistory\_NewGame.json"
WriteToJSON (Ar_Construct "array") "Data\DialogueHistory\_NewGame.json" "" 0 1 0
array_var aEntry
let aEntry := Ar_Map "id"::"Easy Pete" "loc"::"Goodsprings"
WriteToJSON aEntry (Player.AuxVarGetStr "*DiaHist_Save") "/-" 0 1 0
"#,
        );
        assert_eq!(g.dispatch_event("SaveGame", vec![XVal::Str("quicksave".into())], None), 1);
        assert_eq!(
            s(&mut g, r#"SetFunctionValue (Player.AuxVarGetStr "*DiaHist_Save")"#),
            r"Data\DialogueHistory\quicksave.json"
        );
    }

    // Session 2 (cold --load): LoadGame receives "quicksave.nvfsave" (as nvf-play script.rs
    // sends) -> canonicalized to "quicksave.fos" -> FileExists finds quicksave.json ->
    // ReadFromJSON recovers the saved conversation entry intact!
    {
        let mut g = game(&f);
        q(&mut g, register_handlers);
        assert_eq!(g.dispatch_event("LoadGame", vec![XVal::Str("quicksave.nvfsave".into())], None), 1);
        assert_eq!(
            s(&mut g, r#"SetFunctionValue (Player.AuxVarGetStr "*DiaHist_Save")"#),
            r"Data\DialogueHistory\quicksave.json"
        );
        assert_eq!(
            n(
                &mut g,
                r#"
array_var aJSON
let aJSON := ReadFromJSON (Player.AuxVarGetStr "*DiaHist_Save") "" 0 1
SetFunctionValue (Ar_Size aJSON)
"#,
            ),
            1.0
        );
        assert_eq!(
            s(
                &mut g,
                r#"
array_var aJSON
let aJSON := ReadFromJSON (Player.AuxVarGetStr "*DiaHist_Save") "" 0 1
string_var who
let who := aJSON[0]["id"]
SetFunctionValue who
"#,
            ),
            "Easy Pete"
        );
        // Existing `.fos` suffix passes through unchanged (no double `.fos.fos`).
        assert_eq!(g.dispatch_event("LoadGame", vec![XVal::Str("manual.fos".into())], None), 1);
        assert_eq!(
            s(&mut g, r#"SetFunctionValue (Player.AuxVarGetStr "*DiaHist_Save")"#),
            r"Data\DialogueHistory\manual.json"
        );
    }

    mod_files::set_roots(mod_files::Roots::default());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn canonical_save_event_name_handles_utf8_paths_and_bare_suffixes() {
    let f = fixture();
    let mut g = game(&f);
    q(
        &mut g,
        r#"
SetEventHandler "SaveGame" (Begin Function {string_var sSaveName}
    Player.AuxVarSetStr "*LastSaveEventName" sSaveName
End)
"#,
    );

    let cases = [
        ("é123", "é123.fos"),
        ("café_123", "café_123.fos"),
        ("café.nvfsave", "café.fos"),
        ("テスト", "テスト.fos"),
        ("my.save.nvfsave", "my.save.fos"),
        ("saves/quicksave.nvfsave", "quicksave.fos"),
        (r"C:\saves\slot2.nvfsave", "slot2.fos"),
        ("slot1.fos", "slot1.fos"),
        (".fos", ""),
        (".nvfsave", ""),
        ("", ""),
    ];

    for (input, expected) in cases {
        assert_eq!(g.dispatch_event("SaveGame", vec![XVal::Str(input.into())], None), 1, "input={input:?}");
        assert_eq!(
            s(&mut g, r#"SetFunctionValue (Player.AuxVarGetStr "*LastSaveEventName")"#),
            expected,
            "input={input:?}"
        );
    }
}
