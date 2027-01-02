//! A call on an empty reference (#10586; docs/spec-notes/scripts.md §4.2): on a line of its
//! own it stops a quest script and a function without a calling object, and in an object's
//! script it acts on what the last call did; in a `set` or an `if` every script goes on
//! [observed: captures p169 to p172, p180, p196 and p197]. Made-up plugin, scripts from source.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::{game::RunCtx, trace::EventKind, Game, GameConfig, GameData};
use fnv_script::{vm::XVal, FunctionTable};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const ROOM: FormId = FormId(0x900);
const BOX: FormId = FormId(0x920);
const OTHER: FormId = FormId(0x921);

/// One line under test per value of `iLine`; 0 is none. `iBefore` and `iAfter` count the
/// runs that reach the lines around it, `iSecond` those of the second block.
const QUEST: &str = "scn LinesScript
ref rNone
ref rOther
int iLine
int iBefore
int iAfter
int iSecond
int iValue
Begin GameMode
  set iBefore to iBefore + 1
  set iValue to 7
  if iLine == 1
    rNone.Disable
  elseif iLine == 2
    rNone.TogglePurgeOnUnload 1
  elseif iLine == 3
    player.GetDisabled
    rNone.Disable
  elseif iLine == 4
    set rOther to LinesOther
    rOther.GetDisabled
    rNone.TogglePurgeOnUnload 1
  elseif iLine == 5
    set iValue to rNone.IsInventoryRef
  elseif iLine == 6
    if rNone.IsInventoryRef == 0
      set iValue to 8
    endif
  elseif iLine == 7
    set iValue to rNone.GetDisabled
  elseif iLine == 8
    Call LinesGameFunction
  elseif iLine == 9
    Call LinesExtenderFunction
  elseif iLine == 10
    LinesOther.GetDisabled
    Call LinesGameFunction
  elseif iLine == 11
    LinesOther.GetDisabled
    Call LinesExtenderFunction
  endif
  set iAfter to iAfter + 1
End
Begin GameMode
  set iSecond to iSecond + 1
End
";

/// The same for the script of a placed box.
const OBJECT: &str = "scn LinesBoxScript
ref rNone
ref rOther
float fX
int iLine
int iAfter
int iSecond
Begin GameMode
  if iLine == 1
    rNone.Disable
  elseif iLine == 2
    rNone.SetRefCount 5
  elseif iLine == 3
    set fX to player.GetPos X
    rNone.Disable
  elseif iLine == 4
    player.GetDisabled
    rNone.SetRefCount 5
  elseif iLine == 5
    set rOther to LinesOther
    rOther.GetDisabled
    rNone.Disable
  elseif iLine == 6
    Call LinesGameFunction
  elseif iLine == 7
    Call LinesExtenderFunction
  elseif iLine == 8
    LinesOther.GetDisabled
    set rOther to GetLinkedRef
    rOther.Disable
  elseif iLine == 9
    set rOther to GetLinkedRef
    LinesOther.GetDisabled
    rOther.Disable
  elseif iLine == 10
    LinesOther.GetDisabled
    GetDisabled
    rNone.SetRefCount 5
  elseif iLine == 11
    LinesOther.GetDisabled
    if GetDisabled == 0
      rNone.Disable
    endif
  elseif iLine == 12
    LinesOther.GetDisabled
    set fX to player.GetPos X
    rNone.Disable
  elseif iLine == 13
    rNone.DamageObject 5
  endif
  set iAfter to iAfter + 1
End
Begin GameMode
  set iSecond to iSecond + 1
End
Begin OnActivate
  rNone.Disable
End
";

const GAME_FUNCTION: &str = "scn LinesGameFunction
ref rNone
Begin Function {}
  set LinesEntered to LinesEntered + 1
  rNone.Disable
  set LinesPassed to LinesPassed + 1
End
";
const EXTENDER_FUNCTION: &str = "scn LinesExtenderFunction
ref rNone
Begin Function {}
  set LinesEntered to LinesEntered + 1
  rNone.SetRefCount 5
  set LinesPassed to LinesPassed + 1
End
";

/// A quest that resets itself in its first run.
const RESETS: &str = "scn ResetsScript
int iKept
int iRuns
Begin GameMode
  set iRuns to iRuns + 1
  if ResetsBegun == 0
    set ResetsBegun to 1
    set iKept to 5
    ResetQuest ResetsQuest
    set ResetsEnded to 1
  endif
End
";

/// An encounter from a levelled list that holds nobody.
const ENCOUNTER: &str = "scn EncounterScript
ref rActor
int iWanted
int iPlaced
Begin GameMode
  if iWanted == 1
    set rActor to player.PlaceLeveledActorAtMe LinesNobody
    set iPlaced to iPlaced + 1
    rActor.SetOwnership
    set iWanted to 0
  endif
End
";

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn scpt(id: u32, name: &str, source: &str) -> Vec<u8> {
    let vars: Vec<(&str, u8)> = source
        .lines()
        .take_while(|l| !l.starts_with("Begin"))
        .filter_map(|l| l.split_once(' '))
        .filter(|(kind, _)| *kind != "scn")
        .map(|(kind, name)| (name, u8::from(kind == "int")))
        .collect();
    let vars: Vec<(u32, &str, u8)> = (1..).zip(vars).map(|(i, (name, int))| (i, name, int)).collect();
    let mut fields = vec![sub(b"EDID", z(name))];
    // The bytes hold a function the table does not know, so the script runs from its source.
    fields.extend(unit(0, &script(&[(0, None, st(0x7FFF, &le16(0)))]), &vars, &[]));
    fields.push(sub(b"SCTX", source.as_bytes().to_vec()));
    record(b"SCPT", 0, id, &fields)
}

fn fixture() -> Fixture {
    let edid = |s: &str| sub(b"EDID", z(s));
    let glob = |id: u32, name: &str| record(b"GLOB", 0, id, &[edid(name), sub(b"FNAM", vec![b'f']), sub(b"FLTV", 0f32.to_le_bytes().to_vec())]);
    let quest = |id: u32, name: &str, script: u32| {
        record(b"QUST", 0, id, &[edid(name), sub(b"SCRI", u32s(&[script])), sub(b"DATA", [vec![1, 0, 0, 0], 0.01f32.to_le_bytes().to_vec()].concat())])
    };
    let placed = |id: FormId, name: &str, base: u32| record(b"REFR", 0, id.0, &[edid(name), sub(b"NAME", u32s(&[base])), sub(b"DATA", vec![0; 24])]);
    let scripts = [
        scpt(0x811, "LinesScript", QUEST),
        scpt(0x813, "ResetsScript", RESETS),
        scpt(0x815, "EncounterScript", ENCOUNTER),
        scpt(0x821, "LinesBoxScript", OBJECT),
        scpt(0x830, "LinesGameFunction", GAME_FUNCTION),
        scpt(0x831, "LinesExtenderFunction", EXTENDER_FUNCTION),
    ];
    let count = scripts.len();
    let room = [record(b"CELL", 0, ROOM.0, &[edid("LinesRoom"), sub(b"DATA", vec![1])]), {
        let refs = [placed(BOX, "LinesBox", 0x820), placed(OTHER, "LinesOther", 0x822)].concat();
        group(ROOM.0.to_le_bytes(), 6, &group(ROOM.0.to_le_bytes(), 8, &refs))
    }]
    .concat();
    let bytes = [
        tes4(),
        top(b"GLOB", &[glob(0x840, "LinesEntered"), glob(0x841, "LinesPassed"), glob(0x842, "ResetsBegun"), glob(0x843, "ResetsEnded")].concat()),
        top(b"SCPT", &scripts.concat()),
        top(b"ACTI", &[record(b"ACTI", 0, 0x820, &[edid("LinesBoxBase"), sub(b"SCRI", u32s(&[0x821]))]), record(b"ACTI", 0, 0x822, &[edid("LinesOtherBase")])].concat()),
        top(b"NPC_", &record(b"NPC_", 0, 7, &[edid("Player")])),
        top(b"LVLN", &record(b"LVLN", 0, 0x850, &[edid("LinesNobody"), sub(b"LVLD", vec![0]), sub(b"LVLF", vec![0])])),
        top(b"QUST", &[quest(0x810, "LinesQuest", 0x811), quest(0x812, "ResetsQuest", 0x813), quest(0x814, "EncounterQuest", 0x815)].concat()),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &room))),
    ]
    .concat();
    let plugins = [Plugin::parse(&bytes, "Lines.esm".into()).unwrap()];
    let order = LoadOrder::new(&plugins).unwrap();
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(schemas.join("fnv")).unwrap();
    let functions = schemas.join("script/functions.json");
    let catalogue = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&order, &schema);
    let refs = RefTable::build(&order, &schema);
    let data = GameData::build(&order, &schema, FunctionTable::load(&functions).unwrap(), &catalogue, &refs);
    assert_eq!(data.issues.count("script_source_does_not_compile"), 0, "{:?}", data.issues.to_json());
    assert_eq!(data.issues.count("script_compiled_from_source"), count as u64, "{:?}", data.issues.to_json());
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let cfg = GameConfig { strict: false, frame_seconds: 0.1, ..Default::default() };
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), cfg);
    g.new_game();
    g.player_entered(Some(ROOM));
    g
}

fn function(g: &mut Game<'_>, body: &str) -> Result<XVal, String> {
    g.run_query(&format!("Begin Function {{}}\n{body}\nEnd"), RunCtx::default())
}

fn number(g: &mut Game<'_>, expression: &str) -> f64 {
    match function(g, &format!("SetFunctionValue ({expression})")).unwrap() {
        XVal::Num(n) => n,
        v => panic!("{expression}: {v:?}"),
    }
}

/// `quest`'s script runs with the line `line` for some frames: how many more runs came
/// before the line, after it and into the second block, and `iValue`.
fn quest_line(g: &mut Game<'_>, line: u32) -> (f64, f64, f64, f64) {
    let read = |g: &mut Game<'_>| ["iBefore", "iAfter", "iSecond", "iValue"].map(|v| number(g, &format!("LinesQuest.{v}")));
    function(g, &format!("set LinesQuest.iLine to {line}")).unwrap();
    let was = read(g);
    g.frames(5);
    let now = read(g);
    (now[0] - was[0], now[1] - was[1], now[2] - was[2], now[3])
}

fn call_failed(g: &Game<'_>) -> usize {
    g.events.iter().filter(|e| matches!(&e.kind, EventKind::CallFailed { error, .. } if error.contains("empty reference"))).count()
}

#[test]
fn a_quest_script_stops_at_the_line_and_starts_again_at_its_next_run() {
    let f = fixture();
    for line in [1, 2, 3, 4] {
        let mut g = game(&f);
        let (before, after, second, value) = quest_line(&mut g, line);
        assert!(before >= 3.0, "line {line}: the script runs again from its top: {before}");
        assert_eq!((after, second), (0.0, 0.0), "line {line}: neither the rest nor the second block runs");
        assert_eq!(value, 7.0, "line {line}: what was set before the line stays set");
        let (before, after, second, _) = quest_line(&mut g, 0);
        assert!(before >= 3.0 && after == before && second == before, "without the line all of it runs: {before} {after} {second}");
        for r in ["player", "LinesBox", "LinesOther"] {
            assert_eq!(number(&mut g, &format!("{r}.GetDisabled")), 0.0, "line {line}: nothing was disabled: {r}");
        }
    }
}

#[test]
fn a_stop_at_one_of_the_games_functions_is_traced_once() {
    let f = fixture();
    let mut g = game(&f);
    quest_line(&mut g, 1);
    quest_line(&mut g, 8);
    assert_eq!(call_failed(&g), 2, "the quest's script once, the function's once");
    let noise = g.events.iter().filter(|e| matches!(e.kind, EventKind::ScriptError { .. } | EventKind::Skipped { .. } | EventKind::SkippedAt { .. })).count();
    assert_eq!(noise, 0, "{:?}", g.events);
}

#[test]
fn in_a_set_or_an_if_a_quest_script_goes_on() {
    let f = fixture();
    let mut g = game(&f);
    for (line, expected) in [(5, 0.0), (6, 8.0), (7, 0.0)] {
        let (before, after, second, value) = quest_line(&mut g, line);
        assert!(before >= 3.0 && after == before && second == before, "line {line}: {before} {after} {second}");
        assert_eq!(value, expected, "line {line}");
    }
}

#[test]
fn a_function_a_quest_script_calls_stops_and_its_caller_goes_on() {
    let f = fixture();
    for line in [8, 9] {
        let mut g = game(&f);
        let (before, after, second, _) = quest_line(&mut g, line);
        assert!(before >= 3.0 && after == before && second == before, "line {line}: {before} {after} {second}");
        assert!(number(&mut g, "LinesEntered") >= 3.0, "line {line}");
        assert_eq!(number(&mut g, "LinesPassed"), 0.0, "line {line}");
    }
}

#[test]
fn a_function_is_as_it_was_after_its_callers_call_on_a_reference() {
    // The original goes on there [observed: captures w4g_05 and w4g_06]; on what the call
    // acts is not known, so ours acts on nothing. An extender's still stops the function.
    let f = fixture();
    for (line, goes_on) in [(10, true), (11, false)] {
        let mut g = game(&f);
        let (before, after, _, _) = quest_line(&mut g, line);
        assert!(before >= 3.0 && after == before, "line {line}: {before} {after}");
        assert_eq!(number(&mut g, "LinesPassed"), if goes_on { number(&mut g, "LinesEntered") } else { 0.0 }, "line {line}");
        acted_on(&mut g, None, line);
    }
}

/// The one of the placed references and the player that `Disable` or the count reached.
fn acted_on(g: &mut Game<'_>, on: Option<&str>, line: u32) {
    for r in ["LinesBox", "LinesOther", "player"] {
        let acted = number(g, &format!("{r}.GetDisabled")) + number(g, &format!("{r}.GetRefCount == 5"));
        assert_eq!(acted > 0.0, on == Some(r), "line {line}: {r}");
    }
}

#[test]
fn an_objects_script_goes_on_and_the_call_acts_on_what_the_last_one_did() {
    let f = fixture();
    // The line, then the one its last call acts on [observed: captures p169 to p172, p196
    // and p197].
    for (line, on) in [
        (1, "LinesBox"),
        (2, "LinesBox"),
        (3, "LinesBox"),
        (4, "player"),
        (5, "LinesOther"),
        // The shape of the caravan site's trigger in Cass's quest: the trigger goes, the
        // actor called on before stays.
        (8, "LinesBox"),
        (9, "LinesOther"),
        (10, "LinesBox"),
    ] {
        let mut g = game(&f);
        object_line(&mut g, line);
        acted_on(&mut g, Some(on), line);
        assert_eq!(call_failed(&g), 0, "line {line}");
    }
}

#[test]
fn a_result_script_that_sets_off_such_an_object_meets_no_failure() {
    // What the script sweep counts (script-sweep's totals, #10655): the result script's only
    // failed call was the one in the script of the object it activates.
    let f = fixture();
    let mut g = game(&f);
    g.run_source("LinesBox.Activate player 1", RunCtx::default()).unwrap();
    assert_eq!(number(&mut g, "LinesBox.GetDisabled"), 1.0);
    assert_eq!(failures(&g), Vec::<String>::new());
}

#[test]
fn a_call_that_fails_is_still_reported() {
    let f = fixture();
    // Where the script goes on as it did on an empty reference (6, 11, 12), and where the
    // call acts on the box and fails there (13).
    for (line, error) in [(6, "called on an empty reference"), (11, "called on an empty reference"), (12, "called on an empty reference"), (13, "has no destruction data")] {
        let mut g = game(&f);
        object_line(&mut g, line);
        let met = failures(&g);
        assert!(met.len() == 1 && met[0].contains(error), "line {line}: {met:?}");
    }
    let mut g = game(&f);
    g.run_source("ref rNone\nrNone.Disable", RunCtx::default()).unwrap();
    assert_eq!(failures(&g).len(), 1);
}

/// The errors of the failed calls and the scripts' errors.
fn failures(g: &Game<'_>) -> Vec<String> {
    g.events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::CallFailed { error, .. } | EventKind::ScriptError { error, .. } => Some(error.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn an_objects_script_is_as_it_was_where_nobody_has_measured_it() {
    // A function it calls (6 and 7: an extender's call stops that function); a call in an
    // `if` (11) or one on another reference in a `set` (12) after a call on a reference.
    let f = fixture();
    for line in [6, 7, 11, 12] {
        let mut g = game(&f);
        object_line(&mut g, line);
        acted_on(&mut g, None, line);
        assert_eq!(number(&mut g, "LinesPassed"), f64::from(u8::from(line == 6)), "line {line}");
    }
}

/// The box's script runs once with the line `line`, and goes on past it.
fn object_line(g: &mut Game<'_>, line: u32) {
    g.frames(2);
    let was = number(g, "LinesBox.iAfter");
    function(g, &format!("set LinesBox.iLine to {line}")).unwrap();
    g.frames(1);
    assert_eq!(number(g, "LinesBox.iAfter") - was, 1.0, "line {line}: the script goes on");
}

#[test]
fn a_function_no_script_calls_stops_unless_a_call_on_a_reference_came_before() {
    let f = fixture();
    for (call, error) in [
        ("rNone.Disable", "Disable called on an empty reference"),
        ("rNone.SetRefCount 5", "setrefcount called on no reference"),
    ] {
        let mut g = game(&f);
        for before in ["", "set fX to player.GetPos X"] {
            let ran = function(&mut g, &format!("ref rNone\nfloat fX\n{before}\n{call}\nset LinesPassed to 1"));
            assert_eq!(ran.unwrap_err(), error, "{before}");
            assert_eq!(number(&mut g, "LinesPassed"), 0.0, "{call} after {before:?}");
        }
        function(&mut g, &format!("ref rNone\nLinesOther.GetDisabled\n{call}\nset LinesPassed to 1")).unwrap();
        assert_eq!(number(&mut g, "LinesPassed"), 1.0, "{call}");
        let acted = number(&mut g, "LinesOther.GetDisabled") + number(&mut g, "LinesOther.GetRefCount == 5");
        assert!(acted > 0.0, "{call} acts on the reference of the call before");
    }
}

#[test]
fn a_result_script_is_as_it_was() {
    // Not measured: one of the game's functions is skipped, an extender's stops the script.
    let f = fixture();
    let mut g = game(&f);
    g.run_source("ref rNone\nLinesOther.GetDisabled\nrNone.Disable\nset LinesPassed to 1", RunCtx::default()).unwrap();
    assert_eq!((number(&mut g, "LinesPassed"), number(&mut g, "LinesOther.GetDisabled")), (1.0, 0.0));
    g.run_source("ref rNone\nrNone.TogglePurgeOnUnload 1\nset LinesPassed to 2", RunCtx::default()).unwrap();
    assert_eq!(number(&mut g, "LinesPassed"), 1.0);
}

#[test]
fn a_quest_that_resets_itself_finishes_its_run_and_keeps_running() {
    let f = fixture();
    let mut g = game(&f);
    g.frames(3);
    assert_eq!(number(&mut g, "ResetsEnded"), 1.0, "the run it reset itself in goes on");
    assert_eq!(number(&mut g, "ResetsQuest.iKept"), 0.0, "its variables are 0 afterwards");
    let runs = number(&mut g, "ResetsQuest.iRuns");
    g.frames(3);
    assert!(number(&mut g, "ResetsQuest.iRuns") > runs, "it runs again");
}

#[test]
fn an_encounter_whose_list_gives_nobody_is_placed_once() {
    // In the original a script like this one would place its encounter again on every run
    // should the list give nobody and the variable stay empty. Ours always makes the
    // reference, an actor or not, so the script gets past the line.
    let f = fixture();
    let mut g = game(&f);
    function(&mut g, "set EncounterQuest.iWanted to 1").unwrap();
    g.frames(5);
    assert_eq!((number(&mut g, "EncounterQuest.iPlaced"), number(&mut g, "EncounterQuest.iWanted")), (1.0, 0.0));
}
