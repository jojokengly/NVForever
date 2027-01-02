//! A mod that moves a gas cloud's hits out of its script and into xNVSE event handlers
//! (#10828): `SetEventHandler "OnHitWith"` with a base form as `first` and a form list as
//! `second`, set from the start menu under GetGameRestarted, on a placed activator whose
//! own script has no hit block. Made-up records.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::combat::{HitInfo, ObjectHit};
use fnv_game::game::{GameSnapshot, RunCtx};
use fnv_game::{Game, GameConfig, GameData};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const ROOM: u32 = 0x200;
const CLOUD: u32 = 0x810;
const OTHER_CLOUD: u32 = 0x811;
const SPARKS: u32 = 0x820;
const IGNITER: FormId = FormId(0x821);
const DULL: FormId = FormId(0x822);
const CLOUD_REF: FormId = FormId(0x300);
const OTHER_REF: FormId = FormId(0x301);
const BOOTS: u32 = 0xA00;
const LIT: u32 = 0xA01;
const BOOT_SCRIPT: u32 = 0xB00;
const CLOUD_SCRIPT: u32 = 0xB01;
const QUEST: u32 = 0xC00;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

/// A script compiled from its source (`string_var` makes it an extender's).
fn source(id: u32, name: &str, kind: u16, body: &str) -> Vec<u8> {
    let mut fields = vec![sub(b"EDID", z(name))];
    fields.extend(unit(kind, &script(&[(0, None, Vec::new())]), &[], &[]));
    fields.push(sub(b"SCTX", format!("scn {name}\nstring_var sourceMarker\n{body}\n").into_bytes()));
    record(b"SCPT", 0, id, &fields)
}

/// An activator that burns down and goes off: 10 health, a stage at half (Cap Damage,
/// Destroy, 50 a second) and one at nothing left (Disable).
fn cloud(id: u32, name: &str) -> Vec<u8> {
    let stage = |percent: u8, index: u8, flags: u8, dps: i32| {
        sub(b"DSTD", [vec![percent, index, index, flags], dps.to_le_bytes().to_vec(), vec![0; 12]].concat())
    };
    record(
        b"ACTI",
        0,
        id,
        &[
            sub(b"EDID", z(name)),
            sub(b"SCRI", CLOUD_SCRIPT.to_le_bytes().to_vec()),
            sub(b"DEST", [10i32.to_le_bytes().to_vec(), vec![2, 0, 0, 0]].concat()),
            stage(60, 0, 1 | 4, 50),
            sub(b"DSTF", Vec::new()),
            stage(0, 1, 2, 0),
            sub(b"DSTF", Vec::new()),
        ],
    )
}

fn fixture() -> Fixture {
    let globals = [(BOOTS, "GasBoots"), (LIT, "GasLit")]
        .map(|(id, name)| record(b"GLOB", 0, id, &[sub(b"EDID", z(name)), sub(b"FNAM", vec![b'f']), sub(b"FLTV", 0f32.to_le_bytes().to_vec())]))
        .concat();
    let scripts = [
        source(
            BOOT_SCRIPT,
            "GasBootScript",
            1,
            r#"
begin MenuMode 4
  if GetGameRestarted == 0
    return
  endif
  set GasBoots to GasBoots + 1
  SetEventHandler "OnHitWith" (begin function {ref rTarget, ref rWeapon}
    rTarget.do 5
  end) "first"::MadeUpCloud "second"::MadeUpSparks
end"#,
        ),
        source(CLOUD_SCRIPT, "GasCloudScript", 0, "begin OnDestructionStageChange\n  set GasLit to GasLit + 1\nend"),
    ]
    .concat();
    let weapon = |id: FormId, name: &str| record(b"WEAP", 0, id.0, &[sub(b"EDID", z(name))]);
    let place = |id: FormId, name: &str, base: u32| {
        record(b"REFR", 0, id.0, &[sub(b"EDID", z(name)), sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])])
    };
    let placed = [place(CLOUD_REF, "MadeUpCloudRef", CLOUD), place(OTHER_REF, "OtherCloudRef", OTHER_CLOUD)].concat();
    let cell = [
        record(b"CELL", 0, ROOM, &[sub(b"EDID", z("MadeUpGasRoom")), sub(b"DATA", vec![1])]),
        group(ROOM.to_le_bytes(), 6, &group(ROOM.to_le_bytes(), 9, &placed)),
    ]
    .concat();
    let quest = record(
        b"QUST",
        0,
        QUEST,
        &[
            sub(b"EDID", z("MadeUpGasQuest")),
            sub(b"SCRI", BOOT_SCRIPT.to_le_bytes().to_vec()),
            sub(b"DATA", [vec![fnv_game::quest::START_GAME_ENABLED, 0, 0, 0], 5f32.to_le_bytes().to_vec()].concat()),
        ],
    );
    let bytes = [
        tes4(),
        top(b"NPC_", &record(b"NPC_", 0, 7, &[sub(b"EDID", z("Player"))])),
        top(b"GLOB", &globals),
        top(b"SCPT", &scripts),
        top(b"ACTI", &[cloud(CLOUD, "MadeUpCloud"), cloud(OTHER_CLOUD, "MadeUpOtherCloud")].concat()),
        top(b"WEAP", &[weapon(IGNITER, "MadeUpIgniter"), weapon(DULL, "MadeUpDull")].concat()),
        top(b"FLST", &record(b"FLST", 0, SPARKS, &[sub(b"EDID", z("MadeUpSparks")), sub(b"LNAM", IGNITER.0.to_le_bytes().to_vec())])),
        top(b"QUST", &quest),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell))),
    ]
    .concat();
    let plugins = [Plugin::parse(&bytes, "MadeUpGas.esm".into()).unwrap()];
    let order = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let functions = root.join("script/functions.json");
    let catalogue = serde_json::from_slice(&std::fs::read(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&order, &schema);
    let refs = RefTable::build(&order, &schema);
    let data = GameData::build(&order, &schema, FunctionTable::load(&functions).unwrap(), &catalogue, &refs);
    for s in &data.source_units {
        assert!(s.error.is_none() && s.unknown_functions.is_empty(), "{s:?}");
    }
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() });
    g.new_game();
    g
}

/// The game a player loads into: the start menu's frames, then a save of a game whose
/// player stands in the room, with the session handed over.
fn loaded(f: &Fixture) -> Game<'_> {
    let mut saved = game(f);
    saved.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(ROOM));
    let mut startup = started(f);
    load(f, &mut startup, &saved)
}

/// A game after the start menu's frames.
fn started(f: &Fixture) -> Game<'_> {
    let mut startup = game(f);
    startup.came_through_start_menu(4, 0.02);
    assert_eq!(startup.world.global(FormId(BOOTS)).unwrap(), 1.0, "the start menu's block ran once");
    startup
}

/// Loads a save of `saved` over the running game `now`.
fn load<'a>(f: &'a Fixture, now: &mut Game<'a>, saved: &Game<'a>) -> Game<'a> {
    let bytes = serde_json::to_vec(&saved.checked_snapshot().unwrap()).unwrap();
    let snapshot: GameSnapshot = serde_json::from_slice(&bytes).unwrap();
    let session = now.take_session();
    let world = World::restore(&f.forms, &f.refs, &snapshot.sim).unwrap();
    let mut g = fnv_extender::restore(&f.data, world, GameConfig { strict: true, ..Default::default() }, &snapshot).unwrap();
    g.put_session(session);
    g.player_entered(Some(FormId(ROOM)));
    g
}

fn hit(g: &mut Game<'_>, target: FormId, weapon: FormId) -> ObjectHit {
    g.object_hit(target, HitInfo { attacker: Some(FormId::PLAYER_REF), weapon: Some(weapon), location: -1, ..HitInfo::default() })
}

fn lit(g: &Game<'_>) -> f32 {
    g.world.global(FormId(LIT)).unwrap()
}

#[test]
fn an_on_hit_with_handler_filtered_by_base_form_and_form_list_lights_a_placed_cloud() {
    let f = fixture();
    let mut g = loaded(&f);
    assert_eq!(hit(&mut g, CLOUD_REF, DULL), ObjectHit::default());
    assert_eq!(hit(&mut g, OTHER_REF, IGNITER), ObjectHit::default());
    assert_eq!(lit(&g), 0.0, "neither a weapon outside the list nor another base form");

    assert_eq!(hit(&mut g, CLOUD_REF, IGNITER), ObjectHit { blocks: false, handlers: 1, own_handlers: 1 });
    assert_eq!(lit(&g), 1.0, "the handler's damage reached the first stage: {:?}", g.events);
    assert!(g.extra.get(&CLOUD_REF).is_some_and(|e| e.destroyed && e.burning.is_some()));
    // It burns down and is gone.
    for _ in 0..20 {
        g.destruction_tick(0.05);
    }
    assert_eq!(lit(&g), 2.0);
    assert!(!g.present(CLOUD_REF));
}

/// A handler without a filter for the object (a mod's hit marker) hears its hits, but
/// nothing of the object's own took them.
#[test]
fn a_handler_of_every_hit_is_not_the_objects_own() {
    let f = fixture();
    let mut g = loaded(&f);
    let set = |g: &mut Game<'_>, filter: &str| {
        g.run_query(&format!("Begin Function {{}}\nSetEventHandler \"OnHit\" (begin function {{ref rA, ref rB}}\nend) {filter}\nEnd\n"), RunCtx::default()).unwrap();
    };
    set(&mut g, "");
    let marked = hit(&mut g, OTHER_REF, DULL);
    assert_eq!((marked, marked.taken()), (ObjectHit { blocks: false, handlers: 1, own_handlers: 0 }, false));
    set(&mut g, "\"first\"::OtherCloudRef");
    let own = hit(&mut g, OTHER_REF, DULL);
    assert_eq!((own, own.taken()), (ObjectHit { blocks: false, handlers: 2, own_handlers: 1 }, true));
}

#[test]
fn the_handler_works_before_a_load_and_once_after_each_of_two() {
    let f = fixture();
    let once = ObjectHit { blocks: false, handlers: 1, own_handlers: 1 };
    let mut before = started(&f);
    before.player_entered(Some(FormId(ROOM)));
    assert_eq!(hit(&mut before, CLOUD_REF, IGNITER), once);

    // A save made in a game that has the function already names it by the same handle.
    let mut first = loaded(&f);
    let saved = loaded(&f);
    let mut second = load(&f, &mut first, &saved);
    assert_eq!(second.handlers.len(), 1);
    assert_eq!(hit(&mut second, CLOUD_REF, IGNITER), once);
    assert_eq!(lit(&second), 1.0);
}

#[test]
fn a_function_text_made_while_the_game_runs_goes_with_the_old_game() {
    let f = fixture();
    let mut now = started(&f);
    now.run_query("Begin Function {}\nSetEventHandler \"OnHitWith\" (begin function {ref rA, ref rB}\nset GasLit to 9\nend)\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(now.handlers.len(), 2);
    let saved = game(&f);
    let g = load(&f, &mut now, &saved);
    assert_eq!(g.handlers.len(), 1, "only the loaded script's own function is kept");
}
