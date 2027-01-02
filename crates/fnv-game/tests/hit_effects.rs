//! Hit effects on a synthetic plugin (no game data): a weapon's or a creature's magic
//! item applied by a hit drains health by the second, the target's resistance cuts it, a
//! second hit starts the time again (a Script effect's runs out from the first hit,
//! #9071), the drain kills, and a death ends the effects
//! without "No Death Dispel". docs/spec-notes/hit-effects.md.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::combat::HitInfo;
use fnv_game::functions::{actor_value, set_actor_value_current, Ctx};
use fnv_game::game::{event, Game, GameConfig};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const CELL: u32 = 0x200;
const POISON_FX: u32 = 0x850;
const BURN_FX: u32 = 0x851;
const POISON: u32 = 0x860;
const BURNING: u32 = 0x861;
const DEADLY: u32 = 0x862;
const REPEL_FX: u32 = 0x852;
const REPEL_SCRIPT: u32 = 0x870;
const REPELLING: u32 = 0x863;
const STING: u32 = 0x864;
const QUEST: u32 = 0x910;
const FRIEND: u32 = 0x830;
const FRIEND_REF: u32 = 0x320;
/// The Combat topics with a line each (line id = topic id + 0x100).
const ON_FIRE: u32 = 0xA00;
const POISONED: u32 = 0xA01;
const HIT: u32 = 0xA02;

const P: FormId = FormId::PLAYER_REF;
const HEALTH: u16 = 16;
const FIRE_RESISTANCE: u16 = 52;
const POISON_RESISTANCE: u16 = 19;

fn f32b(v: f32) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

/// MGEF DATA (72 bytes): flags, resistance, archetype 0 (Value Modifier) and actor value.
fn mgef(fid: u32, edid: &str, flags: u32, resist: i32, av: i32) -> Vec<u8> {
    let data = [
        u32s(&[flags]),
        f32b(0.0),
        u32s(&[0]),
        (-1i32).to_le_bytes().to_vec(),
        resist.to_le_bytes().to_vec(),
        vec![0; 4],
        vec![0; 4],
        f32b(1.0),
        vec![0; 24],
        vec![0; 8],
        u32s(&[0]),
        av.to_le_bytes().to_vec(),
    ]
    .concat();
    assert_eq!(data.len(), 72);
    record(b"MGEF", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", data)])
}

/// A Script effect (archetype 1) running `script`; MGEF DATA as in [`mgef`].
fn script_mgef(fid: u32, edid: &str, script: u32) -> Vec<u8> {
    let data = [
        u32s(&[1]),
        f32b(0.0),
        u32s(&[script]),
        (-1i32).to_le_bytes().to_vec(),
        (-1i32).to_le_bytes().to_vec(),
        vec![0; 4],
        vec![0; 4],
        f32b(1.0),
        vec![0; 24],
        vec![0; 8],
        u32s(&[1]),
        (-1i32).to_le_bytes().to_vec(),
    ]
    .concat();
    record(b"MGEF", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", data)])
}

/// An effect script (as `MS03MoleRatRepellantScript`, whose payoff is at the finish):
/// ScriptEffectFinish does `DamageAV Health 30` on the target.
fn repel_script() -> Vec<u8> {
    const DAMAGE_ACTOR_VALUE: u16 = 0x1181;
    let damage = st(DAMAGE_ACTOR_VALUE, &[le16(2), le16(HEALTH), vec![b'n'], 30i32.to_le_bytes().to_vec()].concat());
    record(b"SCPT", 0, REPEL_SCRIPT, &[vec![sub(b"EDID", z("RepelScript"))], unit(0x100, &script(&[(event::SCRIPT_EFFECT_FINISH, None, damage)]), &[], &[])].concat())
}

/// EFID + EFIT (magnitude, area, duration, type Touch, actor value).
fn effect(base: u32, magnitude: u32, duration: u32, av: i32) -> Vec<fnv_esm::raw::Subrecord> {
    vec![sub(b"EFID", base.to_le_bytes().to_vec()), sub(b"EFIT", [u32s(&[magnitude, 0, duration, 1]), av.to_le_bytes().to_vec()].concat())]
}

fn spel(fid: u32, edid: &str, kind: u32, effects: Vec<Vec<fnv_esm::raw::Subrecord>>) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", z(edid)), sub(b"SPIT", [u32s(&[kind, 0, 0]), vec![0; 4]].concat())];
    subs.extend(effects.into_iter().flatten());
    record(b"SPEL", 0, fid, &subs)
}

/// A sting as CazadorPoison's (hit-effects.md §2): fire for the player alone, and poison
/// for everybody but the player.
fn sting() -> Vec<u8> {
    // GetIsReference player (function 136) == `value`, on the subject.
    let is_player = |value: f32| {
        let mut d = vec![0; 4];
        d.extend(value.to_le_bytes());
        d.extend(136u16.to_le_bytes());
        d.extend([0, 0]);
        d.extend(0x14u32.to_le_bytes());
        d.extend([0; 12]);
        sub(b"CTDA", d)
    };
    let mut players = effect(BURN_FX, 1, 5, 16);
    players.push(is_player(1.0));
    let mut others = effect(POISON_FX, 3, 5, 16);
    others.push(is_player(0.0));
    spel(STING, "Sting", 5, vec![players, others])
}

fn ench(fid: u32, edid: &str, effects: Vec<Vec<fnv_esm::raw::Subrecord>>) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", z(edid)), sub(b"ENIT", [u32s(&[2, 0, 0]), vec![0; 4]].concat())];
    subs.extend(effects.into_iter().flatten());
    record(b"ENCH", 0, fid, &subs)
}

/// A Combat topic with one line anyone can say.
fn topic(id: u32, edid: &str) -> Vec<u8> {
    let ty = fnv_game::data::topic_type::COMBAT;
    let dial = record(b"DIAL", 0, id, &[sub(b"EDID", z(edid)), sub(b"FULL", z(edid)), sub(b"PNAM", f32b(50.0)), sub(b"DATA", vec![ty, 0])]);
    let trdt = [u32s(&[0, 50]), vec![0; 4], vec![1, 0, 0, 0], vec![0; 8]].concat();
    let line = [
        sub(b"DATA", vec![ty, 0, 0, 0]),
        sub(b"QSTI", u32s(&[QUEST])),
        sub(b"TRDT", trdt),
        sub(b"NAM1", z(edid)),
        sub(b"NAM2", z("")),
        sub(b"NAM3", z("")),
        sub(b"NEXT", vec![]),
    ];
    [dial, group(id.to_le_bytes(), 7, &record(b"INFO", 0, id + 0x100, &line))].concat()
}

fn plugin_bytes() -> Vec<u8> {
    // Flags: 1 Hostile, 4 Detrimental, bit 28 No Death Dispel.
    let mgefs = [
        mgef(POISON_FX, "Poison", 1 | 4, POISON_RESISTANCE as i32, 16),
        mgef(BURN_FX, "FireDamage", 1 | 4 | (1 << 28), FIRE_RESISTANCE as i32, 16),
        script_mgef(REPEL_FX, "RepelEffect", REPEL_SCRIPT),
    ]
    .concat();
    let spels = [spel(POISON, "CrPoison", 5, vec![effect(POISON_FX, 4, 5, 16)]), spel(DEADLY, "Deadly", 5, vec![effect(POISON_FX, 60, 5, 16)]), sting()].concat();
    let enchs = [ench(BURNING, "Burning", vec![effect(BURN_FX, 2, 5, 16)]), ench(REPELLING, "Repelling", vec![effect(REPEL_FX, 0, 5, -1)])].concat();
    let player = record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), sub(b"DATA", [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat())]);
    let friend = record(b"NPC_", 0, FRIEND, &[sub(b"EDID", z("Friend")), sub(b"DATA", [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat())]);
    let quest = record(b"QUST", 0, QUEST, &[sub(b"EDID", z("Lines")), sub(b"DATA", [vec![1, 50, 0, 0], f32b(0.0)].concat())]);
    let topics = [topic(ON_FIRE, "OnFire"), topic(POISONED, "Poisoned"), topic(HIT, "Hit")].concat();
    let placed = record(b"ACHR", 0, FRIEND_REF, &[sub(b"NAME", u32s(&[FRIEND])), sub(b"DATA", vec![0; 24])]);
    let cell = [record(b"CELL", 0, CELL, &[sub(b"EDID", z("TestCell"))]), group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 9, &placed))].concat();
    [
        tes4(),
        top(b"SCPT", &repel_script()),
        top(b"NPC_", &[player, friend].concat()),
        top(b"MGEF", &mgefs),
        top(b"SPEL", &spels),
        top(b"ENCH", &enchs),
        top(b"QUST", &quest),
        top(b"DIAL", &topics),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell))),
    ]
    .concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let plugins = vec![Plugin::parse(&plugin_bytes(), "Hits.esm".into()).unwrap()];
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

/// The player with Health 100 and no resistances.
fn game(f: &Fixture) -> Game<'_> {
    let world = World::new(&f.forms, &f.refs, SimConfig::default());
    let mut g = fnv_extender::new_game(&f.data, world, GameConfig { strict: true, ..GameConfig::default() });
    g.player_entered(Some(FormId(CELL)));
    for (code, v) in [(HEALTH, 100.0), (FIRE_RESISTANCE, 0.0), (POISON_RESISTANCE, 0.0)] {
        set_actor_value_current(&mut g, P, code, v).unwrap();
    }
    g
}

fn health(g: &mut Game) -> f64 {
    actor_value(g, P, HEALTH).unwrap()
}

#[test]
fn records_are_read() {
    let f = fixture();
    let m = &f.data.magic_effects[&FormId(POISON_FX)];
    assert_eq!(m.resistance, Some(POISON_RESISTANCE));
    assert!(!m.has(fnv_game::data::MagicEffectDef::NO_DEATH_DISPEL));
    assert!(f.data.magic_effects[&FormId(BURN_FX)].has(fnv_game::data::MagicEffectDef::NO_DEATH_DISPEL));
}

#[test]
fn a_hit_effect_drains_health_by_the_second() {
    let f = fixture();
    let mut g = game(&f);
    let applied = g.apply_hit_effect(P, FormId(BURNING), None);
    assert_eq!(applied.len(), 1);
    g.frames(60);
    assert!((health(&mut g) - 98.0).abs() < 1e-3, "{}", health(&mut g));
    g.frames(300);
    assert!((health(&mut g) - 90.0).abs() < 1e-3, "{}", health(&mut g));
    assert!(g.effects.is_empty());
}

/// A burn's drain on the player is damage taken: the difficulty scales it as a hit
/// (docs/spec-notes/difficulty.md §3.4): 10 over 5 s at Normal, 20 at Very Hard, 5 at
/// Very Easy, and Custom's NPC Damage (here 250%: 25).
#[test]
fn the_difficulty_scales_a_drain_on_the_player() {
    use fnv_game::difficulty::{CustomDifficulty, Difficulty};
    let f = fixture();
    for (d, custom, lost) in [
        (Difficulty::Normal, None, 10.0),
        (Difficulty::VeryHard, None, 20.0),
        (Difficulty::VeryEasy, None, 5.0),
        (Difficulty::Custom, Some(CustomDifficulty { taken: 2.5, ..CustomDifficulty::default() }), 25.0),
    ] {
        let mut g = game(&f);
        if let Some(c) = custom {
            g.set_custom_difficulty(c);
        }
        g.set_difficulty(d);
        g.apply_hit_effect(P, FormId(BURNING), None);
        g.frames(360);
        assert!((100.0 - health(&mut g) - lost).abs() < 1e-3, "{d:?}: lost {}", 100.0 - health(&mut g));
    }
}

#[test]
fn resistance_cuts_the_magnitude() {
    let f = fixture();
    let mut g = game(&f);
    set_actor_value_current(&mut g, P, POISON_RESISTANCE, 50.0).unwrap();
    g.apply_hit_effect(P, FormId(POISON), None);
    g.frames(360);
    // 4 a second for 5 seconds, half resisted.
    assert!((health(&mut g) - 90.0).abs() < 1e-3, "{}", health(&mut g));
    // Fully resisted: nothing starts.
    set_actor_value_current(&mut g, P, POISON_RESISTANCE, 100.0).unwrap();
    assert!(g.apply_hit_effect(P, FormId(POISON), None).is_empty());
    assert!(g.effects.is_empty());
}

#[test]
fn a_second_hit_starts_the_time_again() {
    let f = fixture();
    let mut g = game(&f);
    g.apply_hit_effect(P, FormId(BURNING), None);
    g.frames(180);
    let again = g.apply_hit_effect(P, FormId(BURNING), None);
    assert!(again.len() == 1 && again[0].extended);
    assert_eq!(g.effects.len(), 1);
    assert!((g.effects[0].duration - 8.0).abs() < 1e-3, "{}", g.effects[0].duration);
    g.frames(600);
    // 2 a second for 3 + 5 seconds.
    assert!((health(&mut g) - 84.0).abs() < 1e-2, "{}", health(&mut g));
}

/// The Repellent Stick's case (#9071): a Script effect from a hit is not started again
/// by the hits that follow; it finishes (and its ScriptEffectFinish runs, once) its
/// duration after the first hit, while the player keeps hitting. A hit after it ended
/// starts a new one.
#[test]
fn a_script_effect_runs_out_from_the_first_hit() {
    let f = fixture();
    let mut g = game(&f);
    let first = g.apply_hit_effect(P, FormId(REPELLING), None);
    assert!(first.len() == 1 && !first[0].extended);
    // A hit every second for four seconds: still the one effect, its time unchanged.
    for _ in 0..4 {
        g.frames(60);
        let again = g.apply_hit_effect(P, FormId(REPELLING), None);
        assert!(again.len() == 1 && again[0].extended, "{again:?}");
        assert_eq!(g.effects.len(), 1);
        assert!((g.effects[0].duration - 5.0).abs() < 1e-3, "{}", g.effects[0].duration);
    }
    assert!((health(&mut g) - 100.0).abs() < 1e-3, "no finish yet: {}", health(&mut g));
    // 5 s after the first hit (1 s after the last) it has finished, once.
    g.frames(70);
    assert!(g.effects.is_empty());
    assert!((health(&mut g) - 70.0).abs() < 1e-3, "{}", health(&mut g));
    // A new hit starts a new effect.
    let next = g.apply_hit_effect(P, FormId(REPELLING), None);
    assert!(next.len() == 1 && !next[0].extended);
    g.frames(310);
    assert!((health(&mut g) - 40.0).abs() < 1e-3, "{}", health(&mut g));
}

#[test]
fn the_drain_kills_and_death_ends_effects_without_no_death_dispel() {
    let f = fixture();
    let mut g = game(&f);
    g.apply_hit_effect(P, FormId(BURNING), None);
    g.apply_hit_effect(P, FormId(DEADLY), None);
    assert_eq!(g.effects.len(), 2);
    g.frames(120);
    assert!(g.is_dead(P));
    // The poison ended with the death; the burn goes on.
    assert_eq!(g.effects.len(), 1);
    assert_eq!(g.effects[0].source, FormId(BURNING));
    // A dead target takes no new effect.
    assert!(g.apply_hit_effect(P, FormId(POISON), None).is_empty());
}

fn ask(g: &mut Game, opcode: u16) -> f64 {
    let ctx = Ctx { unit: "test".into(), opcode, on: Some(P), self_ref: None, action_ref: None, quest: None, inst: None, in_condition: false };
    g.call_function(&ctx, &[]).num()
}

/// A wound, then a drain kills: the wound is not the killing blow (#1588).
#[test]
fn a_drains_death_has_no_killing_hit() {
    const GET_HIT_LOCATION: u16 = 0x1187;
    const GET_CAUSE_OF_DEATH: u16 = 0x118D;
    const GET_KILLING_BLOW_LIMB: u16 = 0x11F0;
    let f = fixture();
    let mut g = game(&f);
    assert!(!g.hit(P, 10.0, HitInfo { location: 3, ..HitInfo::default() }).died);
    g.apply_hit_effect(P, FormId(DEADLY), None);
    g.frames(180);
    assert!(g.is_dead(P));
    assert_eq!(ask(&mut g, GET_KILLING_BLOW_LIMB), -1.0);
    assert_eq!(ask(&mut g, GET_CAUSE_OF_DEATH), -1.0);
    assert_eq!(ask(&mut g, GET_HIT_LOCATION), 3.0);
}

/// The player's death by their own effect, or a companion's, earns no kill credit (#1614).
#[test]
fn a_players_death_by_a_drain_earns_no_credit() {
    use fnv_game::misc_stats::TOTAL_THINGS_KILLED;
    let mate = FormId(0x7777);
    for caster in [P, mate] {
        let f = fixture();
        let mut g = game(&f);
        g.extra.entry(mate).or_default().teammate = true;
        g.apply_hit_effect(P, FormId(DEADLY), Some(caster));
        g.frames(180);
        assert!(g.is_dead(P));
        assert_eq!(g.extra[&P].killer, Some(caster));
        assert_eq!(g.player.xp, 0.0);
        assert_eq!(g.misc_stat(TOTAL_THINGS_KILLED), 0.0);
    }
}

/// #10477 (owner decision 2026-12-28): a character with an OnFire line says none when it is
/// set on fire, and burns as before; its Poisoned and Hit lines are still said, and so is the
/// OnFire line when a script asks for it.
#[test]
fn catching_fire_is_not_cried_out() {
    let f = fixture();
    let friend = FormId(FRIEND_REF);
    // A new game, so that the lines' quest runs.
    let started = || {
        let mut g = game(&f);
        g.new_game();
        g.player_entered(Some(FormId(CELL)));
        for who in [P, friend] {
            for (code, v) in [(HEALTH, 100.0), (FIRE_RESISTANCE, 0.0), (POISON_RESISTANCE, 0.0)] {
                set_actor_value_current(&mut g, who, code, v).unwrap();
            }
        }
        g
    };
    let mut g = started();
    assert_eq!(g.apply_hit_effect(friend, FormId(BURNING), Some(P)).len(), 1);
    assert!(g.combat_lines.said.is_empty(), "{:?}", g.combat_lines.said);
    assert!(g.speech.is_empty(), "no line, so no subtitle");
    g.frames(360);
    assert!((actor_value(&mut g, friend, HEALTH).unwrap() - 90.0).abs() < 1e-3, "2 a second for 5 seconds");
    assert!(g.speech.is_empty());

    // The topic still works for a script.
    assert_eq!(g.say(friend, None, FormId(ON_FIRE), false), Some(FormId(ON_FIRE + 0x100)));
    assert_eq!(g.speech.len(), 1);

    // The other lines are as they were.
    let mut g = started();
    g.apply_hit_effect(friend, FormId(POISON), Some(P));
    assert_eq!(g.combat_lines.said, [("Poisoned", friend, Some(FormId(POISONED + 0x100)))]);
    let mut g = started();
    g.apply_hit_effect(P, FormId(BURNING), None);
    g.hit(P, 20.0, HitInfo::default());
    assert_eq!(g.combat_lines.said, [("Hit", P, Some(FormId(HIT + 0x100)))], "a burning player still grunts when hit");
}

/// An effect of a hit whose conditions fail is listed inactive and did nothing: it is no
/// part of what the hit gives back, not on the first hit nor when a later one refreshes
/// it, and says no line (#10601). Failed before: the sting on the player named the poison
/// meant for everybody else, and the player said Poisoned.
#[test]
fn an_effect_whose_conditions_fail_is_no_part_of_the_hit() {
    let f = fixture();
    let friend = FormId(FRIEND_REF);
    let mut g = game(&f);
    g.new_game();
    g.player_entered(Some(FormId(CELL)));
    for who in [P, friend] {
        for (code, v) in [(HEALTH, 100.0), (FIRE_RESISTANCE, 0.0), (POISON_RESISTANCE, 0.0)] {
            set_actor_value_current(&mut g, who, code, v).unwrap();
        }
    }
    let of = |applied: Vec<fnv_game::aid::Applied>| applied.iter().map(|a| (a.effect, a.extended, a.inactive)).collect::<Vec<_>>();
    assert_eq!(of(g.apply_hit_effect(P, FormId(STING), Some(friend))), [(FormId(BURN_FX), false, false)]);
    assert_eq!(g.effects.iter().filter(|e| e.target == P && e.inactive).count(), 1, "the other line waits, inactive");
    assert!(g.combat_lines.said.is_empty(), "{:?}", g.combat_lines.said);
    assert_eq!(of(g.apply_hit_effect(P, FormId(STING), Some(friend))), [(FormId(BURN_FX), true, false)], "a second hit");
    assert!(g.combat_lines.said.is_empty(), "{:?}", g.combat_lines.said);

    // On anybody else it is the other line that takes, and says so.
    assert_eq!(of(g.apply_hit_effect(friend, FormId(STING), Some(P))), [(FormId(POISON_FX), false, false)]);
    assert_eq!(g.combat_lines.said, [("Poisoned", friend, Some(FormId(POISONED + 0x100)))]);
}
