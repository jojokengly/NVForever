//! #10680: a guest Doc Mitchell never finished with gets what he gives, once. Records made
//! up for the tests; only the editor IDs the code looks for are the game's.

use super::*;
use crate::common::*;
use crate::coop::HostQuestState;
use crate::coop_rewards::Gift;
use crate::game::{GameConfig, RunCtx};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::FunctionTable;
use fnv_sim::forms::FormStore;
use fnv_sim::{SimConfig, World};

const ME: FormId = FormId::PLAYER_REF;
const DOCS: FormId = FormId(0x200);
const ELSEWHERE: FormId = FormId(0x201);
const VCG00: FormId = FormId(0x300);
const VCG01: FormId = FormId(0x301);
const PIPBOY: FormId = FormId(0x401);
const GLOVE: FormId = FormId(0x402);
const SUIT: FormId = FormId(0x403);
const JACKET: FormId = FormId(0x404);
const STIMPAK: FormId = FormId(0x411);
const CAPS: FormId = FormId(0x412);
const PINS: FormId = FormId(0x413);
const PISTOL: FormId = FormId(0x420);
const ROUNDS: FormId = FormId(0x421);
const LASER: FormId = FormId(0x422);
const NOTE: FormId = FormId(0x430);
/// What a character with no tagged skill gets of the records above.
const KIT: [(FormId, i32); 8] = [(PIPBOY, 1), (GLOVE, 1), (SUIT, 1), (STIMPAK, 4), (CAPS, 18), (PINS, 6), (PISTOL, 1), (ROUNDS, 30)];

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let quest = |id: FormId, edid: &str, stages: &[(i16, u8)], objectives: &[i32]| {
        let mut subs = vec![sub(b"EDID", z(edid)), sub(b"DATA", vec![0; 8])];
        for (i, flags) in stages {
            subs.extend([sub(b"INDX", i.to_le_bytes().to_vec()), sub(b"QSDT", vec![*flags])]);
        }
        for o in objectives {
            subs.extend([sub(b"QOBJ", o.to_le_bytes().to_vec()), sub(b"NNAM", z("Made up"))]);
        }
        record(b"QUST", 0, id.0, &subs)
    };
    let worn = |id: FormId, edid: &str, slots: u32| {
        let data = [1i32.to_le_bytes().to_vec(), 100i32.to_le_bytes().to_vec(), 1f32.to_le_bytes().to_vec()].concat();
        record(b"ARMO", 0, id.0, &[sub(b"EDID", z(edid)), sub(b"BMDT", [slots.to_le_bytes(), [0; 4]].concat()), sub(b"DATA", data)])
    };
    let misc = |id: FormId, edid: &str| record(b"MISC", 0, id.0, &[sub(b"EDID", z(edid)), sub(b"DATA", vec![0; 8])]);
    let marker = record(b"REFR", 0, 0x210, &[sub(b"EDID", z(crate::runner::NEW_GAME_START)), sub(b"NAME", u32s(&[CAPS.0])), sub(b"DATA", vec![0; 24])]);
    let docs = [record(b"CELL", 0, DOCS.0, &[sub(b"DATA", vec![1])]), group(DOCS.0.to_le_bytes(), 6, &group(DOCS.0.to_le_bytes(), 8, &marker))].concat();
    let cells = [docs, record(b"CELL", 0, ELSEWHERE.0, &[sub(b"DATA", vec![1])])].concat();
    let bytes = [
        tes4(),
        top(b"NPC_", &record(b"NPC_", 0, 7, &[sub(b"EDID", z("Player"))])),
        top(b"QUST", &[quest(VCG00, "VCG00", &[(0, 0), (100, 0)], &[]), quest(VCG01, "VCG01", &[(0, 0), (10, 0), (200, crate::quest::STAGE_COMPLETE)], &[10, 50])].concat()),
        top(b"ARMO", &[worn(PIPBOY, "PipBoy", 0x40), worn(GLOVE, "PipBoyGlove", 0x10), worn(SUIT, "VaultSuit21", 0x04), worn(JACKET, "MadeUpJacket", 0x04)].concat()),
        top(
            b"MISC",
            &[(STIMPAK, "Stimpak"), (CAPS, "Caps001"), (PINS, "Lockpick"), (PISTOL, "CondNV9mmPistolLoot"), (ROUNDS, "Ammo9mm75"), (LASER, "CondLaserPistolLoot")].iter().flat_map(|(i, e)| misc(*i, e)).collect::<Vec<u8>>(),
        ),
        top(b"NOTE", &record(b"NOTE", 0, NOTE.0, &[sub(b"EDID", z(COURIER_NOTE)), sub(b"DATA", vec![1])])),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cells))),
    ]
    .concat();
    let plugins = [Plugin::parse(&bytes, "Opening.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalogue = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let (forms, refs) = (FormStore::build(&lo, &schema), RefTable::build(&lo, &schema));
    let data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    Fixture { data, forms, refs }
}

impl Fixture {
    /// A game whose player stands in `cell` with nothing. VCG01 runs with no stage done, as
    /// in every game from its first frame (it is start-game-enabled).
    fn game(&self, cell: FormId) -> Game<'_> {
        let mut g = Game::new(&self.data, World::new(&self.forms, &self.refs, SimConfig::default()), GameConfig::default());
        let me = g.world.get(ME).unwrap();
        me.cell = Some(cell);
        me.inventory = Some(Default::default());
        g.quests.entry(VCG01).or_default().running = true;
        g
    }

    /// A new game whose opening took the Pip-Boy: VCG01 begun, the controls held.
    fn in_the_opening(&self) -> Game<'_> {
        let mut g = self.game(DOCS);
        g.quests.get_mut(&VCG01).unwrap().stages_done = [0].into();
        g.run_source("DisablePlayerControls", RunCtx { quest: Some(VCG01), ..Default::default() }).unwrap();
        g.player.in_chargen = true;
        g
    }

    fn load(&self, s: &GameSnapshot) -> Game<'_> {
        Game::restore(&self.data, World::restore(&self.forms, &self.refs, &s.sim).unwrap(), GameConfig::default(), s).unwrap()
    }
}

/// Join a host: the guest's own game as it is kept.
fn join(g: &mut Game) -> GameSnapshot {
    let own = g.snapshot();
    g.coop_guest = true;
    own
}

fn carried(g: &Game) -> Vec<(FormId, i32)> {
    let mut out: Vec<(FormId, i32)> = Vec::new();
    for (item, _, n) in player_groups(g) {
        out.push((item, n));
    }
    out.sort();
    out
}

fn wears(g: &Game, item: FormId) -> bool {
    g.world.peek(ME).unwrap().inventory.as_ref().unwrap().is_equipped(item)
}

fn sorted(v: &[(FormId, i32)]) -> Vec<(FormId, i32)> {
    let mut v = v.to_vec();
    v.sort();
    v
}

/// The host's opening quest as heard.
fn host_runs_opening(g: &mut Game, running: bool) {
    g.coop_host_story.quests.insert(VCG01, HostQuestState { running, ended: !running, stage: if running { 10 } else { 200 }, ..Default::default() });
}

#[test]
fn a_guest_whose_opening_took_the_pip_boy_gets_docs_things_once() {
    let f = fixture();
    let mut g = f.in_the_opening();
    let own = join(&mut g);
    assert!(g.controls_locked()[1], "its own opening holds the Pip-Boy");
    host_runs_opening(&mut g, false);
    let given = g.give_opening_kit(&own, Some(ELSEWHERE)).expect("the host is past it");
    assert_eq!(sorted(&given), sorted(&[KIT.as_slice(), &[(NOTE, 1)]].concat()));
    assert_eq!(carried(&g), sorted(&KIT));
    assert!([PIPBOY, GLOVE, SUIT].iter().all(|i| wears(&g, *i)));
    assert!(g.player.notes.contains(&NOTE));
    assert_eq!(g.controls_locked(), [false; 7], "the opening's hold is over");
    assert!(!g.player.in_chargen);
    // Once: not again as the game goes on, nor after the connection was lost and found.
    g.world.remove_item(ME, STIMPAK, 4).unwrap();
    assert_eq!(g.give_opening_kit(&own, None), Some(vec![]));
    assert_eq!(g.world.item_count(ME, STIMPAK).unwrap(), 0);
}

#[test]
fn a_new_game_that_never_began_keeps_its_pip_boy_and_gets_the_rest() {
    let f = fixture();
    let mut g = f.game(DOCS);
    for i in [PIPBOY, GLOVE] {
        g.world.add_item(ME, i, 1).unwrap();
        g.world.equip(ME, i).unwrap();
    }
    let own = join(&mut g);
    g.give_opening_kit(&own, None).unwrap();
    assert_eq!(carried(&g), sorted(&KIT), "one Pip-Boy, one glove");
}

#[test]
fn a_character_past_the_opening_or_of_another_start_gets_nothing() {
    let f = fixture();
    let none = |g: &mut Game, why: &str| {
        let own = join(g);
        assert_eq!(g.give_opening_kit(&own, None), Some(vec![]), "{why}");
        assert!(carried(g).is_empty(), "{why}");
    };
    let mut g = f.in_the_opening();
    g.quests.get_mut(&VCG01).unwrap().completed = true;
    none(&mut g, "the quest is complete");
    let mut g = f.in_the_opening();
    g.quests.get_mut(&VCG01).unwrap().objectives.insert(LAST_OBJECTIVE, crate::quest::ObjectiveState { displayed: true, completed: true });
    none(&mut g, "his last line was said");
    none(&mut f.game(ELSEWHERE), "another start, elsewhere");
    let mut g = f.game(ELSEWHERE);
    g.player.level = Some(8);
    g.player.xp = 9000.0;
    none(&mut g, "a grown character of another start");
    // A game that is no guest's is left alone.
    let mut g = f.in_the_opening();
    let own = g.snapshot();
    assert_eq!(g.give_opening_kit(&own, None), Some(vec![]));
    assert!(carried(&g).is_empty());
}

/// Its opening stays unfinished in its own save while it grows beside its hosts.
#[test]
fn a_guest_that_grew_in_co_op_is_still_owed_its_unfinished_opening() {
    let f = fixture();
    let mut g = f.in_the_opening();
    g.player.level = Some(8);
    g.player.xp = 9000.0;
    let own = join(&mut g);
    g.give_opening_kit(&own, None).unwrap();
    assert_eq!(carried(&g), sorted(&KIT));
}

/// A new game that never began its opening has no stage done to tell by, and its own save
/// keeps the XP and levels of the host's game: it is owed the kit each time it joins.
#[test]
fn a_never_begun_game_that_earned_xp_in_co_op_is_owed_the_kit_again() {
    let f = fixture();
    for (level, xp) in [(1, 10.0), (2, 200.0), (9, 9000.0)] {
        let mut g = f.game(DOCS);
        let own = join(&mut g);
        g.give_opening_kit(&own, None).unwrap();
        // It plays on in the host's world, elsewhere, and saves there.
        g.world.get(ME).unwrap().cell = Some(ELSEWHERE);
        g.player.level = Some(level);
        g.player.xp = xp;
        let mut now = g.snapshot();
        g.coop_story_to_undo().undo_on(&mut now);
        let mut again = f.load(&own.with_character_of(&now));
        assert_eq!((again.player.level, again.player.xp), (Some(level), xp));
        assert!(carried(&again).is_empty(), "its own save has none of it");
        let own = join(&mut again);
        again.give_opening_kit(&own, None).unwrap();
        assert_eq!(carried(&again), sorted(&KIT), "level {level}");
    }
}

#[test]
fn a_host_in_the_opening_hands_docs_things_out_itself() {
    let f = fixture();
    let mut g = f.in_the_opening();
    let own = join(&mut g);
    assert!(!g.opening_kit_may_be_settled(false), "nothing heard of the host's opening");
    host_runs_opening(&mut g, true);
    assert!(g.opening_kit_may_be_settled(false));
    assert_eq!(g.give_opening_kit(&own, Some(DOCS)), None, "his lines are still to come");
    assert!(carried(&g).is_empty());
    // His last line on the host reaches this guest as hand-outs; it had joined after the first.
    for (item, count) in [(STIMPAK, 4), (CAPS, 18)] {
        g.take_coop_gift(&Gift { batch: 1, item, count, quest: Some(VCG01), stage: None }, &mut None).unwrap();
    }
    let given = g.give_opening_kit(&own, None).expect("the host left the house");
    assert_eq!(sorted(&given), sorted(&KIT[..3]), "only what he gave before it joined");
    assert_eq!(g.world.item_count(ME, STIMPAK).unwrap(), 4);
}

#[test]
fn a_host_still_in_the_intro_is_waited_for_but_a_skipped_opening_is_not() {
    let f = fixture();
    let mut g = f.in_the_opening();
    let own = join(&mut g);
    g.coop_host_story.quests.insert(VCG00, HostQuestState { running: true, ..Default::default() });
    assert_eq!(g.give_opening_kit(&own, Some(DOCS)), None);
    // A mod that skips the opening leaves it running: the host is out in the world.
    assert!(!g.give_opening_kit(&own, Some(ELSEWHERE)).unwrap().is_empty());
}

#[test]
fn the_kit_follows_the_guests_own_tags_and_leaves_its_clothes_on() {
    let f = fixture();
    let mut g = f.in_the_opening();
    g.player.tag_skills = [crate::actor_values::ENERGY_WEAPONS, crate::actor_values::LOCKPICK].into();
    g.world.add_item(ME, JACKET, 1).unwrap();
    g.world.equip(ME, JACKET).unwrap();
    let own = join(&mut g);
    g.give_opening_kit(&own, None).unwrap();
    let mut count = |i| g.world.item_count(ME, i).unwrap();
    assert_eq!((count(LASER), count(PISTOL), count(PINS), count(SUIT)), (1, 0, 12, 1));
    assert!(wears(&g, JACKET) && !wears(&g, SUIT) && wears(&g, PIPBOY));
}

/// Leaving and joining again from the guest's own save: that save has none of the kit (its
/// own Doc Mitchell gives it), keeps what the guest found, and is owed the kit again.
#[test]
fn the_guests_own_save_has_none_of_it_and_joining_again_gives_it_back() {
    let f = fixture();
    let mut g = f.in_the_opening();
    let own = join(&mut g);
    g.give_opening_kit(&own, None).unwrap();
    g.world.add_item(ME, JACKET, 1).unwrap();
    g.world.add_item(ME, CAPS, 7).unwrap();
    let mut now = g.snapshot();
    let undone = g.coop_story_to_undo().undo_on(&mut now);
    assert!(g.coop_story.untold(&undone.items).is_empty(), "no message that it is not kept");
    let saved = own.with_character_of(&now);
    let mut again = f.load(&saved);
    assert_eq!(carried(&again), sorted(&[(JACKET, 1), (CAPS, 7)]));
    assert!(!again.player.notes.contains(&NOTE));
    let own = join(&mut again);
    again.give_opening_kit(&own, None).unwrap();
    assert_eq!(again.world.item_count(ME, CAPS).unwrap(), 25);
    assert!(wears(&again, PIPBOY) && wears(&again, GLOVE));
    assert!(again.player.notes.contains(&NOTE));
    assert_eq!(again.world.item_count(ME, JACKET).unwrap(), 1);
}
