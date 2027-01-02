use fnv_game::common::*;
use fnv_game::{game::GameConfig, Game, GameData};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn build_fixture(bytes: Vec<u8>) -> Fixture {
    let plugins = [Plugin::parse(&bytes, "W6D11.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalogue = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() })
}
use fnv_game::game::RunCtx;
use crate::nvse;
use fnv_script::vm::XVal;

#[test]
fn listremoventhform_negative_and_omitted_indices_remove_first_entry() {
    let bytes = [
        tes4(),
        top(b"MISC", &[
            record(b"MISC", 0, 0x10, &[sub(b"EDID", z("ItemA"))]),
            record(b"MISC", 0, 0x11, &[sub(b"EDID", z("ItemB"))]),
            record(b"MISC", 0, 0x12, &[sub(b"EDID", z("ItemC"))]),
            record(b"MISC", 0, 0x13, &[sub(b"EDID", z("ItemD"))]),
        ].concat()),
        top(b"FLST", &record(b"FLST", 0, 0x100, &[
            sub(b"EDID", z("ListOne")),
            sub(b"LNAM", 0x10u32.to_le_bytes().to_vec()),
            sub(b"LNAM", 0x11u32.to_le_bytes().to_vec()),
            sub(b"LNAM", 0x12u32.to_le_bytes().to_vec()),
            sub(b"LNAM", 0x13u32.to_le_bytes().to_vec()),
        ])),
    ].concat();
    let f = build_fixture(bytes);
    let mut g = game(&f);
    let ctx = RunCtx::default();

    // Positive OOB leaves the list intact and returns 0.
    let r_oob = nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100), XVal::Num(99.0)]).unwrap().unwrap();
    assert_eq!(r_oob, XVal::Ref(0));
    assert_eq!(fnv_game::functions::list_members(&g, FormId(0x100)), vec![FormId(0x10), FormId(0x11), FormId(0x12), FormId(0x13)]);

    // -2, -1, omitted, and 0 each remove index 0 (matches live FNV fix_qf_02_listremoventhform).
    let r_m2 = nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100), XVal::Num(-2.0)]).unwrap().unwrap();
    assert_eq!(r_m2, XVal::Ref(0x10));
    assert_eq!(fnv_game::functions::list_members(&g, FormId(0x100)), vec![FormId(0x11), FormId(0x12), FormId(0x13)]);

    let r_m1 = nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100), XVal::Num(-1.0)]).unwrap().unwrap();
    assert_eq!(r_m1, XVal::Ref(0x11));
    assert_eq!(fnv_game::functions::list_members(&g, FormId(0x100)), vec![FormId(0x12), FormId(0x13)]);

    let r_om = nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100)]).unwrap().unwrap();
    assert_eq!(r_om, XVal::Ref(0x12));
    assert_eq!(fnv_game::functions::list_members(&g, FormId(0x100)), vec![FormId(0x13)]);

    let r_0 = nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100), XVal::Num(0.0)]).unwrap().unwrap();
    assert_eq!(r_0, XVal::Ref(0x13));
    assert!(fnv_game::functions::list_members(&g, FormId(0x100)).is_empty());

    // Empty list returns 0 for 0, -1, and omitted.
    assert_eq!(nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100), XVal::Num(0.0)]).unwrap().unwrap(), XVal::Ref(0));
    assert_eq!(nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100), XVal::Num(-1.0)]).unwrap().unwrap(), XVal::Ref(0));
    assert_eq!(nvse::call(&mut g, &ctx, "listremoventhform", None, &[XVal::Ref(0x100)]).unwrap().unwrap(), XVal::Ref(0));
}
