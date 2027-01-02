//! The tweak Show Who Is Speaking (`fnv_game::line_speaker`): a line the actor spoken to
//! says for somebody else in the room shows that one. The shape is the Think Tank's
//! (dialogue.md §4.1) with our own ids and texts: every line has GetIsID on the actor, and
//! some name another as their fixed speaker (ANAM).

use super::*;
use fnv_game::line_speaker::said_for;

const T_ROOM: u32 = 0xC40;
const T_REPLY: u32 = 0xC41;
const HIS: u32 = 0xC50;
const HERS: u32 = 0xC51;
const HIS_AGAIN: u32 = 0xC52;
/// Hers by the fixed speaker, and her own GetIsID beside his: either may say it.
const SHARED: u32 = 0xC53;
/// Hers, and anyone of the faction may say it.
const GROUP: u32 = 0xC54;
const HER_IDLE: u32 = 0xC60;

fn him() -> FormId {
    FormId(NPC1_REF)
}

fn her() -> FormId {
    FormId(NPC2_REF)
}

fn is_id(base: u32) -> Subrecord {
    ctda(EQ, 1.0, 0x48, base, 0)
}

/// Each line its own text: a follow-up that repeats the last one's is passed over in silence.
fn said(id: u32, speaker: u32, conds: Vec<Subrecord>) -> L {
    let text = match id {
        HIS => "A line of ours.",
        HERS => "Another, for her.",
        _ => "One more.",
    };
    L { id, quest: QA, speaker: Some(speaker), conds, responses: vec![(1, text, 0)], ..L::default() }
}

/// His line, hers said through him, which offers a choice; the choice's line is his again.
fn room() -> Fixture {
    let talk = topic(T_ROOM, "RoomTalk", "", topic_type::TOPIC, 0, 50.0, vec![
        L { follow: vec![HERS], ..said(HIS, NPC1, vec![is_id(NPC1)]) },
        L { choices: vec![T_REPLY], ..said(HERS, NPC2, vec![is_id(NPC1)]) },
        said(SHARED, NPC2, vec![is_id(NPC1), is_id(NPC2)]),
        said(GROUP, NPC2, vec![ctda(EQ, 1.0, GET_IN_FACTION, CREW, 0)]),
    ]);
    let reply = topic(T_REPLY, "RoomReply", "A reply.", topic_type::TOPIC, 0, 50.0, vec![said(HIS_AGAIN, NPC1, vec![is_id(NPC1)])]);
    let mut f = fixture_bytes(&[plugin_bytes(), top(b"DIAL", &[talk, reply].concat())].concat());
    f.data.full_names.insert(FormId(NPC1), "Him".into());
    f.data.full_names.insert(FormId(NPC2), "Her".into());
    f.data.infos.get_mut(&FormId(HERS)).unwrap().responses[0].speaker_idle = Some(FormId(HER_IDLE));
    let idle = fnv_game::data::IdleDef { model: Some("Idles\\Ours.kf".into()), ..Default::default() };
    f.data.idles.insert(FormId(HER_IDLE), idle);
    f
}

/// The fixture's patrol marker stands on her base too: gone, so there is one of her.
fn room_game(f: &Fixture) -> Game<'_> {
    let mut g = game(f);
    g.world.set_enabled(FormId(PATROL_REF), false).unwrap();
    g
}

/// The talk opened on his line, with the tweak as given.
fn talking(f: &Fixture, on: bool) -> Game<'_> {
    let mut g = room_game(f);
    g.tweaks.show_line_speaker = on;
    assert_eq!(g.start_dialogue(him(), Some(FormId(T_ROOM))), Ok(FormId(HIS)));
    assert_eq!(g.shown_speaker(), Some(him()), "his own line");
    g
}

fn saying(g: &Game) -> Option<u32> {
    g.dialogue.as_ref()?.line.as_ref().map(|l| l.info.0)
}

/// Runs until `info` is being said.
fn until(g: &mut Game, info: u32) {
    for _ in 0..3000 {
        if saying(g) == Some(info) {
            return;
        }
        g.frames(1);
    }
    panic!("{info:X} was not said");
}

#[test]
fn a_line_said_for_another_shows_that_one_until_the_next_line() {
    let f = room();
    let mut g = talking(&f, true);
    until(&mut g, HERS);
    assert_eq!(g.shown_speaker(), Some(her()));
    assert_eq!(g.dialogue.as_ref().unwrap().actor, him(), "the conversation stays his");
    listen(&mut g);
    assert_eq!(offered(&g), vec![T_REPLY]);
    assert_eq!(g.shown_speaker(), Some(her()), "the choices answer her");
    assert_eq!(pick(&mut g, T_REPLY), FormId(HIS_AGAIN));
    assert_eq!(g.shown_speaker(), Some(him()), "his line again");
}

#[test]
fn off_by_default_and_then_the_actor_is_shown_as_in_the_original() {
    let f = room();
    assert!(!game(&f).tweaks.show_line_speaker);
    let mut g = talking(&f, false);
    until(&mut g, HERS);
    assert_eq!(g.shown_speaker(), Some(him()));
    // Turned on in the middle of her line it shows her at once.
    g.tweaks.show_line_speaker = true;
    assert_eq!(g.shown_speaker(), Some(her()));
    g.end_dialogue();
    assert_eq!(g.shown_speaker(), None);
}

#[test]
fn the_responses_idle_is_asked_of_the_one_shown() {
    for (on, who) in [(false, him()), (true, her())] {
        let f = room();
        let mut g = talking(&f, on);
        g.idle_requests.clear();
        until(&mut g, HERS);
        let asked: Vec<FormId> = g.idle_requests.iter().filter(|r| r.idle == FormId(HER_IDLE)).map(|r| r.actor).collect();
        assert_eq!(asked, vec![who], "tweak {on}");
    }
}

#[test]
fn one_who_is_gone_dead_or_of_the_same_name_is_not_shown() {
    let f = room();
    let mut g = talking(&f, true);
    assert_eq!(g.line_speaker(him(), FormId(HERS)), Some(her()));
    until(&mut g, HERS);
    g.world.set_enabled(her(), false).unwrap();
    assert_eq!(g.shown_speaker(), Some(him()), "gone in the middle of the line");
    assert_eq!(g.line_speaker(him(), FormId(HERS)), None, "disabled");
    g.world.set_enabled(her(), true).unwrap();
    g.extra.entry(her()).or_default().dead = true;
    assert_eq!(g.shown_speaker(), Some(him()), "dead");
    assert_eq!(g.line_speaker(him(), FormId(HERS)), None, "dead");

    let mut f = room();
    f.data.full_names.insert(FormId(NPC2), "Him".into());
    let g = talking(&f, true);
    assert_eq!(g.line_speaker(him(), FormId(HERS)), None, "two of one name");
}

#[test]
fn one_of_two_in_the_room_or_one_in_another_room_is_not_guessed() {
    let f = room();
    let mut g = talking(&f, true);
    let cell = g.cell_of(him());
    let second = g.world.place(FormId(NPC2), cell, [0.0; 3], [0.0; 3], 1).unwrap();
    assert_eq!(g.line_speaker(him(), FormId(HERS)), None, "two of her");
    // The placed one gone, the one a script made stands for her.
    g.world.set_enabled(her(), false).unwrap();
    assert_eq!(g.line_speaker(him(), FormId(HERS)), Some(second));
    g.world.set_enabled(second, false).unwrap();
    g.world.place(FormId(NPC2), None, [0.0; 3], [0.0; 3], 1).unwrap();
    assert_eq!(g.line_speaker(him(), FormId(HERS)), None, "elsewhere");
}

#[test]
fn only_a_line_his_own_condition_lets_him_say_for_her_counts() {
    let f = room();
    let of = |info: u32, base: u32| said_for(&f.data.infos[&FormId(info)], FormId(base));
    assert_eq!(of(HERS, NPC1), Some(FormId(NPC2)));
    assert_eq!(of(HERS, NPC2), None, "her own");
    assert_eq!(of(HIS, NPC1), None, "his own");
    assert_eq!(of(SHARED, NPC1), None, "a line both are named for");
    assert_eq!(of(GROUP, NPC1), None, "a line of a group");
}
