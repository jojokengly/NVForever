//! The pause between the responses of one line (#9017): a three-part line said in the
//! conversation with the player and by SayTo, each response followed by
//! `RESPONSE_PAUSE_SECONDS` of silence but the last, and a skip passing over it.

use super::*;
use fnv_game::voice::RESPONSE_PAUSE_SECONDS;

const T_THREE: u32 = 0x9F7;
const I_THREE: u32 = 0xFF7;
const PARTS: [&str; 3] = ["The first part.", "Then the second one", "And the third"];

fn three_part_fixture() -> Fixture {
    let responses = PARTS.iter().enumerate().map(|(k, t)| (k as u8 + 1, *t, 0)).collect();
    let line = L { id: I_THREE, quest: QA, speaker: Some(NPC1), responses, ..L::default() };
    let three = topic(T_THREE, "TopicThreeParts", "Three parts", topic_type::TOPIC, 0, 50.0, vec![line]);
    fixture_bytes(&[plugin_bytes(), top(b"DIAL", &three)].concat())
}

/// The fitted length of each part (no voice files here).
fn lengths() -> [f64; 3] {
    PARTS.map(|t| fnv_game::game::fitted_seconds(t.len()))
}

/// The frames the responses of the line began on.
fn response_frames(g: &Game) -> Vec<u64> {
    g.events.iter().filter(|e| matches!(e.kind, EventKind::ResponseSaid { info, .. } if info == FormId(I_THREE))).map(|e| e.frame).collect()
}

fn line_end_frame(g: &Game) -> Option<u64> {
    g.events.iter().find(|e| matches!(e.kind, EventKind::LineEnded { info, .. } if info == FormId(I_THREE))).map(|e| e.frame)
}

fn near(frames: u64, seconds: f64) -> bool {
    (frames as f64 - seconds * 60.0).abs() <= 2.0
}

#[test]
fn a_three_part_line_lasts_its_parts_and_two_pauses() {
    let f = three_part_fixture();
    let g = game(&f);
    let [a, b, c] = lengths();
    let want = a + b + c + 2.0 * RESPONSE_PAUSE_SECONDS;
    assert!((g.line_seconds(actor(), FormId(I_THREE)) - want).abs() < 1e-9);
    // The time after a part: the later parts and the pauses between them.
    assert!((g.seconds_after_response(actor(), FormId(I_THREE), 0) - (b + c + RESPONSE_PAUSE_SECONDS)).abs() < 1e-9);
    assert!((g.seconds_after_response(actor(), FormId(I_THREE), 1) - c).abs() < 1e-9);
    assert_eq!(g.seconds_after_response(actor(), FormId(I_THREE), 2), 0.0);
    // Each part keeps its own length in the responses' own timing (and their events).
    assert_eq!(g.response_lengths(actor(), FormId(I_THREE)), vec![a, b, c]);
}

#[test]
fn in_a_conversation_each_part_waits_the_pause_after_the_one_before() {
    let f = three_part_fixture();
    let mut g = game(&f);
    let f0 = g.frame;
    assert_eq!(g.start_dialogue(actor(), Some(FormId(T_THREE))), Ok(FormId(I_THREE)));
    let [a, b, c] = lengths();
    // The first part's sound ends, then the pause: the second has not begun yet.
    g.frames((a * 60.0) as u64 + 3);
    assert_eq!(response_frames(&g).len(), 1, "the second part began with no pause");
    assert_eq!(g.dialogue.as_ref().unwrap().line.as_ref().unwrap().response, 0);
    listen(&mut g);
    let at = response_frames(&g);
    assert_eq!(at.len(), 3);
    assert!(near(at[0] - f0, 0.0), "{at:?}");
    assert!(near(at[1] - at[0], a + RESPONSE_PAUSE_SECONDS), "{at:?}");
    assert!(near(at[2] - at[1], b + RESPONSE_PAUSE_SECONDS), "{at:?}");
    // No pause after the last part: the line ends with its sound.
    let end = line_end_frame(&g).expect("the line ended");
    assert!(near(end - at[2], c), "{at:?} then {end}");
}

#[test]
fn a_skip_in_the_pause_starts_the_next_part_at_once() {
    let f = three_part_fixture();
    let mut g = game(&f);
    g.start_dialogue(actor(), Some(FormId(T_THREE))).unwrap();
    let [a, ..] = lengths();
    // Into the pause after the first part.
    g.frames((a * 60.0) as u64 + 6);
    assert_eq!(response_frames(&g).len(), 1);
    let now = g.frame;
    assert!(g.skip_response());
    let at = response_frames(&g);
    assert_eq!(at, vec![at[0], now], "the second part begins on the skip");
    // A skip while a part is said passes over its pause too.
    assert!(g.skip_response());
    assert_eq!(response_frames(&g).last(), Some(&now));
    assert_eq!(response_frames(&g).len(), 3);
}

#[test]
fn a_say_to_line_pauses_between_its_parts_too() {
    let f = three_part_fixture();
    let mut g = game(&f);
    let (speaker, target) = (FormId(NPC1_REF), FormId(NPC2_REF));
    assert_eq!(g.say(speaker, Some(target), FormId(T_THREE), true), Some(FormId(I_THREE)));
    let [a, b, c] = lengths();
    let total = a + b + c + 2.0 * RESPONSE_PAUSE_SECONDS;
    let part = |g: &Game| g.speech.iter().find(|s| s.info == FormId(I_THREE)).map(|s| s.response);
    // Through the first part and the pause after it the first part is the one said.
    g.frames((a * 60.0) as u64 + 3);
    assert_eq!(part(&g), Some(0));
    g.frames((RESPONSE_PAUSE_SECONDS * 60.0) as u64);
    assert_eq!(part(&g), Some(1));
    g.frames((b * 60.0) as u64 + 3);
    assert_eq!(part(&g), Some(1));
    g.frames((RESPONSE_PAUSE_SECONDS * 60.0) as u64);
    assert_eq!(part(&g), Some(2));
    let f0 = g.events.iter().find(|e| matches!(e.kind, EventKind::LineStarted { info, .. } if info == FormId(I_THREE))).unwrap().frame;
    g.frames((c * 60.0) as u64 + 10);
    let end = line_end_frame(&g).expect("the SayTo line ended");
    assert!(near(end - f0, total), "{} frames for {total} s", end - f0);
}
