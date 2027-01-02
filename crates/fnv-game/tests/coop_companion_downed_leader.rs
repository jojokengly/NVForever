//! [design] A companion defends surviving players while its leader is down (#8009).
use crate::common;

use common::*;
use fnv_game::awareness::{Cause, State, Timers};
use fnv_game::detection::{Band, Detection};
use fnv_game::provocation::{Grudge, Why};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const FIGHTER: u32 = 0x800;
const CALM: u32 = 0x801;
const HOST: FormId = FormId::PLAYER_REF;
const GUEST: FormId = FormId(0x302);
const FOE: FormId = FormId(0x300);
const MATE: FormId = FormId(0x301);
const HERE: u32 = 0x200;

fn acbs() -> fnv_esm::raw::Subrecord {
    let mut d = 0u32.to_le_bytes().to_vec();
    d.extend([0u8; 16]);
    d.extend(0i16.to_le_bytes());
    d.extend(0u16.to_le_bytes());
    sub(b"ACBS", d)
}

/// AIDT: Aggression, Confidence (byte 1).
fn aidt(aggression: u8) -> fnv_esm::raw::Subrecord {
    let mut d = vec![aggression, 2, 50, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    d.extend(0i32.to_le_bytes());
    sub(b"AIDT", d)
}

fn npc(fid: u32, edid: &str, aggression: u8) -> Vec<u8> {
    record(b"NPC_", 0, fid, &[sub(b"EDID", z(edid)), acbs(), aidt(aggression), sub(b"DATA", [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat())])
}

fn placed(fid: FormId, base: u32, x: f32) -> Vec<u8> {
    let data = [x, 0.0, 0.0, 0.0, 0.0, 0.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    record(b"ACHR", 0, fid.0, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)])
}

fn plugin_bytes() -> Vec<u8> {
    let npcs = [npc(0x7, "Player", 0), npc(FIGHTER, "TestFighter", 2), npc(CALM, "TestSettler", 0)].concat();
    let c = record(b"CELL", 0, HERE, &[sub(b"EDID", z("TestHere"))]);
    let refs = [placed(FOE, FIGHTER, 300.0), placed(MATE, CALM, 600.0), placed(GUEST, CALM, 100.0)].concat();
    let cells = [c, group(HERE.to_le_bytes(), 6, &group(HERE.to_le_bytes(), 9, &refs))].concat();
    [tes4(), top(b"NPC_", &npcs), top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cells)))].concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let plugins = vec![Plugin::parse(&plugin_bytes(), "CoopDowned.esm".into()).unwrap()];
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
    let mut g = fnv_extender::new_game(&f.data, world, GameConfig::default());
    g.new_game();
    g.player_entered(Some(FormId(HERE)));
    g.coop_game = true;
    g.coop_actors.insert(GUEST, "Guest".into());
    g.coop_party.stand_ins.insert(1, GUEST);
    g.extra.entry(MATE).or_default().teammate = true;
    g
}

#[test]
fn downed_host_leaves_guest_and_companion_in_the_fight() {
    let f = fixture();
    let mut g = game(&f);
    g.extra.entry(HOST).or_default().dead = true;
    assert!(!g.would_attack(FOE, HOST));
    assert!(g.would_attack(FOE, GUEST));
    assert!(g.would_attack(MATE, FOE));
    assert!(g.would_attack(FOE, MATE));
}

#[test]
fn a_mod_reads_the_current_guest_leader_on_the_host() {
    use fnv_script::vm::XVal;

    let f = fixture();
    let mut g = game(&f);
    let ask = |g: &mut Game, on, args: &[XVal]| {
        let ctx = fnv_game::functions::Ctx {
            unit: "mod".into(),
            opcode: 0,
            on,
            self_ref: None,
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        };
        g.invoke_gameplay_extender("GetCoopLeader", &ctx, args)
            .unwrap()
    };
    assert_eq!(ask(&mut g, Some(MATE), &[]), Ok(XVal::Num(0.0)));
    g.coop_party.claim(MATE, 1).unwrap();
    assert_eq!(
        ask(&mut g, Some(MATE), &[]),
        Ok(XVal::Num(f64::from(GUEST.0)))
    );
    assert_eq!(ask(&mut g, Some(FOE), &[]), Ok(XVal::Num(0.0)));
    assert!(ask(&mut g, None, &[]).is_err());
    assert!(ask(&mut g, Some(MATE), &[XVal::Num(1.0)]).is_err());
    g.coop_party.stand_ins.clear();
    assert_eq!(ask(&mut g, Some(MATE), &[]), Ok(XVal::Num(0.0)));
    g.coop_guest = true;
    assert!(ask(&mut g, Some(MATE), &[]).is_err());
}

#[test]
fn downed_guest_leader_leaves_companion_defending_host() {
    let f = fixture();
    let mut g = game(&f);
    g.coop_party.claim(MATE, 1).unwrap();
    g.extra.entry(GUEST).or_default().dead = true;
    assert_eq!(g.follow_target(MATE), GUEST);
    assert!(!g.would_attack(FOE, GUEST));
    assert!(g.would_attack(FOE, HOST));
    assert!(g.would_attack(MATE, FOE));
}

#[test]
fn a_downed_guest_leaders_companion_defends_a_third_player() {
    let f = fixture();
    let mut g = game(&f);
    let at = |g: &mut Game, x: f32| g.world.place(FormId(CALM), Some(FormId(HERE)), [x, 0.0, 0.0], [0.0; 3], 1).unwrap();
    let (survivor, foe) = (at(&mut g, 150.0), at(&mut g, 200.0));
    g.coop_actors.insert(survivor, "Survivor".into());
    g.coop_party.claim(MATE, 1).unwrap();
    // A calm actor a script set on the third player alone; the host is up.
    g.awareness.forced.insert((foe, survivor));
    g.extra.entry(GUEST).or_default().dead = true;
    assert!(!g.would_attack(foe, HOST));
    assert!(g.would_attack(foe, survivor));
    assert!(g.would_attack(MATE, foe));
    assert!(g.would_attack(foe, MATE));
}

#[test]
fn a_guest_who_is_not_here_does_not_count_as_fought() {
    let f = fixture();
    let mut g = game(&f);
    fighting(&mut g, GUEST);
    detect(&mut g, HOST);
    assert!(g.fights_the_players_side(FOE));
    // Loading: its stand-in is disabled, before awareness forgets it.
    g.world.set_enabled(GUEST, false).unwrap();
    assert!(!g.fights_the_players_side(FOE));
    assert_eq!(g.teammates_assist(), 0);
}

#[test]
fn wipe_ends_party_defense() {
    let f = fixture();
    let mut g = game(&f);
    g.extra.entry(HOST).or_default().dead = true;
    g.extra.entry(GUEST).or_default().dead = true;
    assert!(!g.would_attack(FOE, HOST));
    assert!(!g.would_attack(FOE, GUEST));
    assert!(!g.would_attack(MATE, FOE));
}

#[test]
fn revived_leader_is_again_the_player_the_companion_assists() {
    let f = fixture();
    let mut g = game(&f);
    g.coop_party.claim(MATE, 1).unwrap();
    g.extra.entry(GUEST).or_default().dead = true;
    assert!(!g.would_attack(FOE, GUEST));
    g.extra.entry(GUEST).or_default().dead = false;
    assert_eq!(g.follow_target(MATE), GUEST);
    assert!(g.would_attack(FOE, GUEST));
    assert!(g.would_attack(MATE, FOE));
    fighting(&mut g, HOST);
    detect(&mut g, HOST);
    assert_eq!(g.teammates_assist(), 0);
    detect(&mut g, GUEST);
    assert_eq!(g.teammates_assist(), 1);
}

fn detected() -> Detection {
    Detection { value: 5.0, band: Band::Detected, ..Default::default() }
}

fn detect(g: &mut Game, player: FormId) {
    g.detection.pairs.insert((MATE, player), (detected(), g.time));
}

fn fighting(g: &mut Game, target: FormId) {
    let a = g.awareness.actors.entry(FOE).or_default();
    a.observe(target, &detected(), [0.0; 3], g.time, &Timers::default());
    a.state = State::Combat;
}

#[test]
fn companion_assists_a_detected_survivor_when_guest_leader_is_down() {
    let f = fixture();
    let mut g = game(&f);
    g.coop_party.claim(MATE, 1).unwrap();
    g.extra.entry(GUEST).or_default().dead = true;
    fighting(&mut g, HOST);
    assert_eq!(g.teammates_assist(), 0);
    detect(&mut g, HOST);
    assert_eq!(g.teammates_assist(), 1);
    assert!(g.awareness.get(MATE).unwrap().alarms.iter().any(|x| x.owner == FOE && x.cause == Cause::Ally));
}

#[test]
fn settling_forgets_downed_host_but_keeps_the_guest_fight() {
    let f = fixture();
    let mut g = game(&f);
    fighting(&mut g, HOST);
    fighting(&mut g, GUEST);
    g.extra.entry(HOST).or_default().dead = true;
    g.settle_awareness();
    let targets = &g.awareness.get(FOE).unwrap().targets;
    assert!(!targets.contains_key(&HOST));
    assert!(targets.contains_key(&GUEST));
    assert!(g.fights_the_players_side(FOE));
    detect(&mut g, GUEST);
    assert_eq!(g.teammates_assist(), 1);
}

/// A neutral shopkeeper the guest hit forgets the guest while it is down and has nobody
/// else to fight; once the guest is up its reason holds again, unless its fight was ended.
#[test]
fn a_revived_players_fight_is_on_again() {
    let f = fixture();
    let mut g = game(&f);
    g.coop_actors.insert(GUEST, "Guest".into());
    let fight = |g: &mut Game| {
        g.provocations.grudges.insert((MATE, GUEST), Grudge { why: Why::Assault, since: g.time });
        g.awareness.forced.extend([(FOE, GUEST), (MATE, GUEST)]);
        g.awareness.actors.entry(MATE).or_default().observe(GUEST, &detected(), [0.0; 3], g.time, &Timers::default());
        g.awareness.actors.get_mut(&MATE).unwrap().state = State::Combat;
    };
    let down = |g: &mut Game, on: bool| {
        g.extra.entry(GUEST).or_default().dead = on;
        g.settle_awareness();
    };
    fight(&mut g);
    down(&mut g, true);
    assert!(!g.provocations.holds(MATE, GUEST) && !g.awareness.forced.contains(&(FOE, GUEST)), "peace while it is down");
    down(&mut g, true);
    down(&mut g, false);
    assert!(g.provocations.holds(MATE, GUEST), "the one it hit fights again");
    assert!(g.awareness.forced.contains(&(FOE, GUEST)), "so does the one a script sent");
    assert!(g.awareness.forced.contains(&(MATE, GUEST)), "one with both reasons has both");
    assert!(g.provocations.downed.is_empty());
    // A script ends the fight meanwhile: it stays ended.
    down(&mut g, true);
    g.stop_combat(MATE);
    g.stop_combat(FOE);
    down(&mut g, false);
    assert!(!g.provocations.holds(MATE, GUEST) && !g.awareness.forced.contains(&(FOE, GUEST)));
    // Restrained for a scene and freed again while the guest is down: calm, as without the
    // downing (#7362).
    fight(&mut g);
    down(&mut g, true);
    for on in [true, false] {
        g.extra.entry(MATE).or_default().restrained = on;
        g.settle_awareness();
    }
    down(&mut g, false);
    assert!(!g.provocations.holds(MATE, GUEST) && !g.awareness.forced.contains(&(MATE, GUEST)), "its fight ended");
    assert!(g.awareness.forced.contains(&(FOE, GUEST)), "the other's did not");
    g.stop_combat(FOE);
    // A guest who leaves while down takes the fight along: the next one gets its number.
    fight(&mut g);
    down(&mut g, true);
    g.forget_guest_detection(GUEST);
    down(&mut g, false);
    assert!(!g.provocations.holds(MATE, GUEST) && !g.awareness.forced.contains(&(FOE, GUEST)));
}

/// One measuring round of the engine's (`nvforever` detection.rs): `near` is measured by
/// the settler, a downed player is not among the loaded, then the states settle.
fn measuring_round(g: &mut Game, near: bool) {
    g.time += 0.25;
    g.detection.measures_player = true;
    let up = !g.is_dead(GUEST);
    if near && up {
        g.detection.record(MATE, GUEST, detected(), g.time);
        g.observe_threat(MATE, GUEST, &detected(), [100.0, 0.0, 0.0]);
    }
    g.detection.forget_older_than(g.time - 1.0);
    let mut loaded = std::collections::BTreeSet::from([HOST, MATE]);
    if near && up {
        loaded.insert(GUEST);
    }
    g.lose_unmeasured(&loaded);
    g.settle_awareness();
}

/// The guest, whom a script set the settler on and the settler has measured, goes down for two rounds.
fn ordered_settlers_guest_goes_down(g: &mut Game) {
    g.extra.entry(MATE).or_default().teammate = false;
    g.stop_combat(MATE);
    assert!(!g.would_attack(MATE, GUEST), "only the script sets it on");
    assert!(g.start_combat(MATE, GUEST));
    measuring_round(g, true);
    assert!(g.awareness.forced.contains(&(MATE, GUEST)) && g.awareness.state(MATE).in_combat());
    g.extra.entry(GUEST).or_default().dead = true;
    for _ in 0..2 {
        measuring_round(g, true);
        assert!(!g.awareness.forced.contains(&(MATE, GUEST)) && !g.awareness.state(MATE).in_combat(), "calm while it is down");
    }
}

/// #11299: the round that measures leaves a downed guest out of the loaded, and the order
/// was dropped there, before [`Game::settle_awareness`] could keep it for the revive.
#[test]
fn a_scripts_order_on_a_guest_outlives_the_rounds_it_is_down() {
    let f = fixture();
    let mut g = game(&f);
    ordered_settlers_guest_goes_down(&mut g);
    g.extra.entry(GUEST).or_default().dead = false;
    for _ in 0..2 {
        measuring_round(&mut g, true);
    }
    assert!(g.awareness.forced.contains(&(MATE, GUEST)), "the order is on again");
    assert!(g.awareness.state(MATE).in_combat(), "and it fights the guest it sees");

    // Ended by a script while the guest is down: it stays ended.
    ordered_settlers_guest_goes_down(&mut g);
    g.stop_combat(MATE);
    g.extra.entry(GUEST).or_default().dead = false;
    measuring_round(&mut g, true);
    assert!(!g.awareness.forced.contains(&(MATE, GUEST)));
}

/// #11299: a guest that gets up and is put somewhere else (it respawned by another player)
/// leaves the order behind; one that walks off does not.
#[test]
fn a_scripts_order_does_not_follow_a_guest_that_respawns_elsewhere() {
    let f = fixture();
    let move_guest = |g: &mut Game, x: f32| g.world.get(GUEST).unwrap().pos = [x, 0.0, 0.0];
    for (steps, follows) in [(&[100.0, 400.0, 700.0, 1400.0][..], true), (&[100.0, 4000.0][..], false)] {
        let mut g = game(&f);
        ordered_settlers_guest_goes_down(&mut g);
        g.extra.entry(GUEST).or_default().dead = false;
        for &x in steps {
            move_guest(&mut g, x);
            measuring_round(&mut g, true);
        }
        measuring_round(&mut g, true);
        assert_eq!(g.awareness.forced.contains(&(MATE, GUEST)), follows, "{steps:?}");
    }
    // In another area it is not loaded with the settler, and the order goes as any other's.
    let mut g = game(&f);
    ordered_settlers_guest_goes_down(&mut g);
    g.extra.entry(GUEST).or_default().dead = false;
    for _ in 0..2 {
        measuring_round(&mut g, false);
    }
    assert!(!g.awareness.forced.contains(&(MATE, GUEST)));
}
