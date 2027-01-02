//! Reference-level display renaming (`SetRefName`): overrides a single placed reference's
//! display name across `LNGetName` (`Host::form_text`), `Game::sync_world_names`
//! (`World::renamed`), and `Game::show_book_menu` without renaming its base form, sibling
//! references of the same base, or `GetName`. Clearing with `""` or an omitted argument
//! restores the base form's name. Synthetic plugin [design]; no game data.

use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const CONT_BASE: u32 = 0x900;
const BOOK_BASE: u32 = 0x901;
const CELL: u32 = 0x910;
const CONT_REF_A: u32 = 0x920;
const CONT_REF_B: u32 = 0x921;
const BOOK_REF_A: u32 = 0x922;
const BOOK_REF_B: u32 = 0x923;

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord { sig: *sig, data, extended: false }
}

fn z(s: &str) -> Vec<u8> {
    [s.as_bytes(), &[0]].concat()
}

fn record(sig: &[u8; 4], id: u32, subs: &[Subrecord]) -> Vec<u8> {
    let body = write_subrecords(subs);
    [&sig[..], &(body.len() as u32).to_le_bytes(), &[0; 4], &id.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &body].concat()
}

fn group(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
    let size = (24 + body.len()) as u32;
    [b"GRUP", &size.to_le_bytes()[..], &label[..], &gtype.to_le_bytes()[..], &[0; 8], body].concat()
}

fn plugin_bytes() -> Vec<u8> {
    let tes4 = record(b"TES4", 0, &[sub(b"HEDR", vec![0; 12])]);
    let player = record(b"NPC_", 0x7, &[sub(b"EDID", z("Player")), sub(b"FULL", z("Courier"))]);
    let cont = record(b"CONT", CONT_BASE, &[sub(b"EDID", z("SynCrate")), sub(b"FULL", z("Wooden Crate"))]);
    let book = record(
        b"BOOK",
        BOOK_BASE,
        &[sub(b"EDID", z("SynManual")), sub(b"FULL", z("Field Manual")), sub(b"DESC", z("Original manual text."))],
    );
    let refr = |id: u32, edid: &str, base: u32| {
        record(b"REFR", id, &[sub(b"EDID", z(edid)), sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])])
    };
    let cell = record(b"CELL", CELL, &[sub(b"EDID", z("SynRoom")), sub(b"DATA", vec![1])]);
    let placed = [
        refr(CONT_REF_A, "CrateRefA", CONT_BASE),
        refr(CONT_REF_B, "CrateRefB", CONT_BASE),
        refr(BOOK_REF_A, "ManualRefA", BOOK_BASE),
        refr(BOOK_REF_B, "ManualRefB", BOOK_BASE),
    ]
    .concat();
    let cell_children = group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 9, &placed));
    let cell_top = group(*b"CELL", 0, &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, cell_children].concat())));
    [tes4, group(*b"NPC_", 0, &player), group(*b"CONT", 0, &cont), group(*b"BOOK", 0, &book), cell_top].concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let plugins = vec![Plugin::parse(&plugin_bytes(), "SetRefName.esm".into()).unwrap()];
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

fn run(g: &mut Game, body: &str) -> XVal {
    g.run_query(&format!("Begin Function {{ }}\n{body}\nEnd\n"), RunCtx::default()).unwrap_or_else(|e| panic!("{body}: {e}"))
}

fn str_val(g: &mut Game, expr: &str) -> String {
    match run(g, &format!("string_var sOut\nlet sOut := {expr}\nSetFunctionValue sOut")) {
        XVal::Str(s) => s,
        v => panic!("{expr}: {v:?}"),
    }
}

#[test]
fn set_ref_name_isolates_reference_and_clears_on_empty_or_omitted() {
    let f = fixture();
    let world = World::new(&f.forms, &f.refs, SimConfig::default());
    let mut g = fnv_extender::new_game(&f.data, world, GameConfig { strict: true, ..GameConfig::default() });

    // Before rename: both sibling refs report the base form's FULL name.
    assert_eq!(str_val(&mut g, "CrateRefA.LNGetName"), "Wooden Crate");
    assert_eq!(str_val(&mut g, "CrateRefB.LNGetName"), "Wooden Crate");
    assert_eq!(str_val(&mut g, "CrateRefA.GetName"), "Wooden Crate");

    // A text is no form: no name, and the line goes on [observed: #11418]. A sort that
    // compares by it, as a mod sorts its file names, keeps every entry.
    assert_eq!(str_val(&mut g, "LNGetName \"some file.ini\""), "");
    let sorted = run(
        &mut g,
        "array_var aOut\nlet aOut := Ar_CustomSort (Ar_List \"b\", \"a\", \"c\") ({array_var x, array_var y} => (LNGetName (*x)) < (LNGetName (*y)))\nSetFunctionValue (Ar_Size aOut)",
    );
    assert!(matches!(sorted, XVal::Num(n) if n == 3.0), "{sorted:?}");

    // Rename only CrateRefA: LNGetName and World::renamed see it; sibling CrateRefB and GetName do not.
    run(&mut g, "CrateRefA.SetRefName \"Locked Supply Crate\"");
    g.sync_world_names();
    assert_eq!(str_val(&mut g, "CrateRefA.LNGetName"), "Locked Supply Crate");
    assert_eq!(str_val(&mut g, "CrateRefB.LNGetName"), "Wooden Crate");
    assert_eq!(str_val(&mut g, "CrateRefA.GetName"), "Wooden Crate");
    assert_eq!(g.ref_name(FormId(CONT_REF_A)), Some("Locked Supply Crate"));
    assert_eq!(g.ref_name(FormId(CONT_REF_B)), None);
    assert_eq!(g.world.renamed(FormId(CONT_REF_A)), Some("Locked Supply Crate"));
    assert_eq!(g.world.renamed(FormId(CONT_REF_B)), None);
    assert_eq!(g.world.renamed(FormId(CONT_BASE)), None);

    // Clear with empty string -> restores base name everywhere.
    run(&mut g, "CrateRefA.SetRefName \"\"");
    g.sync_world_names();
    assert_eq!(str_val(&mut g, "CrateRefA.LNGetName"), "Wooden Crate");
    assert_eq!(g.ref_name(FormId(CONT_REF_A)), None);
    assert_eq!(g.world.renamed(FormId(CONT_REF_A)), None);

    // Rename again, then clear with omitted argument.
    run(&mut g, "CrateRefA.SetRefName \"Temp Name\"");
    assert_eq!(str_val(&mut g, "CrateRefA.LNGetName"), "Temp Name");
    run(&mut g, "CrateRefA.SetRefName");
    g.sync_world_names();
    assert_eq!(str_val(&mut g, "CrateRefA.LNGetName"), "Wooden Crate");
    assert_eq!(g.world.renamed(FormId(CONT_REF_A)), None);

    // Book menu uses reference-only SetRefName for ManualRefA without changing ManualRefB.
    run(&mut g, "ManualRefA.SetRefName \"Annotated Field Manual\"");
    assert!(g.show_book_menu(FormId(BOOK_BASE), Some(FormId(BOOK_REF_A)), true));
    assert_eq!(g.open_book.as_ref().unwrap().title, "Annotated Field Manual");
    assert!(g.show_book_menu(FormId(BOOK_BASE), Some(FormId(BOOK_REF_B)), true));
    assert_eq!(g.open_book.as_ref().unwrap().title, "Field Manual");
}
