//! Mods that show the corner messages in tiles of their own: `ShowOff:OnShowCornerMessage`
//! and a moved `HUDMainMenu/Messages` (docs/spec-notes/ext-showoff.md), and the words every
//! kind of corner-message handler is given, on a synthetic plugin and menu written for the test.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_extender::traits::*;
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::script_input::KeyCodeWords;
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use fnv_ui::MemSource;

const KEYS_MESSAGE: u32 = 0x331;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let npcs = top(b"NPC_", &record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player"))]));
    let keys = top(b"MESG", &record(b"MESG", 0, KEYS_MESSAGE, &[sub(b"EDID", z("TestKeysMessage")), sub(b"DESC", z("Press &sUActnVats; now")), sub(b"DNAM", u32s(&[0]))]));
    let plugins = vec![Plugin::parse(&[tes4(), npcs, keys].concat(), "Empty.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    let src = MemSource::default().with(
        "menus\\hud.xml",
        r#"<menu name="HUDMainMenu"> <rect name="Messages"> <locus> 1 </locus> </rect>
             <text name="Mine"> <string> none </string> <filename> none </filename> <user0> 0 </user0> <user1> 0 </user1> </text> </menu>"#,
    );
    g.ui_tree.load_menu(&src, "menus\\hud.xml").unwrap();
    g.ui_tree.update();
    g.ui_files = Some(Box::new(src));
    g
}

/// The three kinds of corner-message handler, each printing the text it is given.
const PRINTERS: [&str; 3] = [
    r#"SetShowOffOnCornerMessageEventHandler 1 (Begin Function {string_var text, int kind, string_var icon, string_var sound, float seconds}
PrintC "set %z" text
End)"#,
    r#"SetEventHandler "ITR:OnCornerMessage" (Begin Function {string_var text, int type, string_var icon, string_var sound, float seconds, int meta}
PrintC "itr %z" text
End)"#,
    r#"SetEventHandlerAlt "ShowOff:OnShowCornerMessage" (Begin Function {string_var text, string_var icon, string_var sound, float seconds}
PrintC "event %z" text
End)"#,
];

/// #11134: every kind of handler is given a message's words with the codes replaced, as the
/// corner shows them: queue-time handlers (`SetShowOffOnCornerMessageEventHandler` and
/// `ITR:OnCornerMessage`) inside the call that queues it, and show-time
/// `ShowOff:OnShowCornerMessage` as each message starts displaying (#11364).
#[test]
fn the_handlers_get_the_bound_keys_not_their_codes() {
    let f = fixture();
    let mut g = game(&f);
    for handler in PRINTERS {
        g.run_source(handler, RunCtx::default()).unwrap();
    }
    let show = |g: &mut Game| {
        g.console_out.clear();
        g.run_source("ShowMessage TestKeysMessage\nPrintC \"after the call\"", RunCtx::default()).unwrap();
        g.console_out.clone()
    };
    // The engine gives the words of the keys bound now; here two made-up sets.
    // With the corner queue empty, the first message starts showing at once.
    g.input.key_words = Some(KeyCodeWords::new(|text| text.replace("&sUActnVats;", "V")));
    assert_eq!(show(&mut g), ["set Press V now", "itr Press V now", "event Press V now", "after the call"]);
    // Queued while the first is still showing: queue-time handlers hear it at once, while
    // `ShowOff:OnShowCornerMessage` waits until the first message finishes (#11364).
    g.input.key_words = Some(KeyCodeWords::new(|text| text.replace("&sUActnVats;", "Left Ctrl")));
    assert_eq!(show(&mut g), ["set Press Left Ctrl now", "itr Press Left Ctrl now", "after the call"]);
    g.console_out.clear();
    g.time += fnv_extender::nvse_hud::CORNER_SECONDS;
    g.tick();
    assert_eq!(g.console_out, ["event Press Left Ctrl now"]);

    // A text that is no record's (MessageEx, a line of the engine's) has its player codes
    // replaced here too; a code that names nothing stays.
    g.player.name = Some("Sample".into());
    g.console_out.clear();
    g.notify_corner_message("&PCName;: &sUActnVats; &NoSuchCode; & on", "", 2.0);
    assert_eq!(g.console_out[0], "set Sample: Left Ctrl &NoSuchCode; & on");
    g.console_out.clear();
    g.show_corner_message("&PCName;: &sUActnVats; &NoSuchCode; & on", "", 2.0);
    assert_eq!(g.console_out, ["event Sample: Left Ctrl &NoSuchCode; & on"]);

    // Without the engine (a headless run) the key codes stay as written.
    g.input.key_words = None;
    assert_eq!(show(&mut g)[0], "set Press &sUActnVats; now");
}

const HANDLER: &str = r#"
SetEventHandlerAlt "ShowOff:OnShowCornerMessage" (Begin Function { string_var sText, string_var sIcon, string_var sSound, float fTime }
    SetUIString "HUDMainMenu/Mine/string" $sText
    SetUIString "HUDMainMenu/Mine/filename" $sIcon
    SetUIFloat "HUDMainMenu/Mine/user0" fTime
    SetUIFloat "HUDMainMenu/Mine/user1" ((GetUIFloat "HUDMainMenu/Mine/user1") + 1)
End)
"#;

/// A listener gets each corner message once as it is shown: one NVForever shows itself
/// (via `show_corner_message`, e.g. a challenge or "Game saved") and ones scripts queue
/// (`MessageEx`, `MessageExAlt`), paced one at a time rather than bursting, with the
/// default icon's path for a message without one (#9376, #11364).
#[test]
fn a_mod_is_told_of_every_corner_message() {
    let f = fixture();
    let mut g = game(&f);
    let told = |g: &Game| {
        let get = |t: &str| g.ui_tree.get_string(&format!("HUDMainMenu/Mine/{t}")).unwrap_or_default();
        (get("string"), get("filename"), g.ui_tree.get_float("HUDMainMenu/Mine/user0"), g.ui_tree.get_float("HUDMainMenu/Mine/user1"))
    };
    let default = "Interface\\Icons\\Message Icons\\glow_message_vaultboy_neutral.dds".to_string();
    // Nothing listens yet: nothing is kept for later.
    g.show_corner_message("Too early", "", 2.0);
    g.run_source(HANDLER, RunCtx::default()).unwrap();
    g.tick();
    assert_eq!(told(&g).3, Some(0.0));

    // Engine-originated corner lines arrive at show time via `show_corner_message`.
    g.show_corner_message("Trail Walker 3000/10000", "", 2.0);
    g.tick();
    g.tick();
    assert_eq!(told(&g), ("Trail Walker 3000/10000".into(), default.clone(), Some(2.0), Some(1.0)));
    g.show_corner_message("With icon", "icons\\own.dds", 4.0);
    g.tick();
    assert_eq!(told(&g), ("With icon".into(), "icons\\own.dds".into(), Some(4.0), Some(2.0)));

    // Script-queued messages: the first shows immediately on an empty headless queue;
    // a second queued while it is still active waits until the first finishes.
    g.run_source("MessageEx \"From a script\"", RunCtx::default()).unwrap();
    g.tick();
    assert_eq!((told(&g).0, told(&g).3), ("From a script".to_string(), Some(3.0)));
    g.run_source("MessageExAlt 5 \"Styled\"", RunCtx::default()).unwrap();
    g.tick();
    assert_eq!((told(&g).0, told(&g).3), ("From a script".to_string(), Some(3.0)));
    g.time += fnv_extender::nvse_hud::CORNER_SECONDS;
    g.tick();
    assert_eq!(told(&g), ("Styled".into(), default.clone(), Some(5.0), Some(4.0)));

    // ClearMessageQueue drops waiting messages so they never fire ShowOff:OnShowCornerMessage.
    g.run_source("MessageEx \"Dropped\"\nClearMessageQueue", RunCtx::default()).unwrap();
    g.time += 10.0;
    g.tick();
    assert_eq!(told(&g), ("Styled".into(), default, Some(5.0), Some(4.0)));
}

fn stacking_game(f: &Fixture) -> Game<'_> {
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, frame_seconds: 0.02, ..GameConfig::default() });
    let src = MemSource::default().with(
        "menus\\hud.xml",
        r#"<menu name="HUDMainMenu">
            <rect name="Messages"> <locus> 1 </locus> </rect>
            <rect name="RowA"> <visible> 0 </visible> <y> 0 </y> <string> empty </string> </rect>
            <rect name="RowB"> <visible> 0 </visible> <y> 0 </y> <string> empty </string> </rect>
            <rect name="RowC"> <visible> 0 </visible> <y> 0 </y> <string> empty </string> </rect>
            <rect name="RowD"> <visible> 0 </visible> <y> 0 </y> <string> empty </string> </rect>
        </menu>"#,
    );
    g.ui_tree.load_menu(&src, "menus\\hud.xml").unwrap();
    g.ui_tree.update();
    g.ui_files = Some(Box::new(src));
    g
}

// Minimal synthetic stacking handler written for this test:
// picks the first hidden row, shifts already-visible rows down by 20,
// and reveals the chosen row at y = 0 after a 0.20 s delay.
const STACKING_HANDLER: &str = r#"
SetDefaultMessageTime 1.0
SetEventHandlerAlt "ShowOff:OnShowCornerMessage" (Begin Function { string_var sText, string_var sIcon, string_var sSound, float fTime }
    string_var sTarget
    if (GetUIFloat "HUDMainMenu/RowA/visible") == 0
        let sTarget := "HUDMainMenu/RowA"
    elseif (GetUIFloat "HUDMainMenu/RowB/visible") == 0
        let sTarget := "HUDMainMenu/RowB"
    elseif (GetUIFloat "HUDMainMenu/RowC/visible") == 0
        let sTarget := "HUDMainMenu/RowC"
    else
        let sTarget := "HUDMainMenu/RowD"
    endif

    if (GetUIFloat "HUDMainMenu/RowA/visible") == 1
        SetUIFloat "HUDMainMenu/RowA/y" ((GetUIFloat "HUDMainMenu/RowA/y") + 20)
    endif
    if (GetUIFloat "HUDMainMenu/RowB/visible") == 1
        SetUIFloat "HUDMainMenu/RowB/y" ((GetUIFloat "HUDMainMenu/RowB/y") + 20)
    endif
    if (GetUIFloat "HUDMainMenu/RowC/visible") == 1
        SetUIFloat "HUDMainMenu/RowC/y" ((GetUIFloat "HUDMainMenu/RowC/y") + 20)
    endif
    if (GetUIFloat "HUDMainMenu/RowD/visible") == 1
        SetUIFloat "HUDMainMenu/RowD/y" ((GetUIFloat "HUDMainMenu/RowD/y") + 20)
    endif

    CallAfterSeconds 0.20 (Begin Function { string_var sSlot, string_var sMsg }
        SetUIString ($sSlot + "/string") $sMsg
        SetUIFloat ($sSlot + "/y") 0
        SetUIFloat ($sSlot + "/visible") 1
    End) 0 sTarget sText
End)
"#;

fn advance_frames(g: &mut Game<'_>, frames: usize) {
    let dt = g.cfg.frame_seconds;
    for _ in 0..frames {
        g.time += dt;
        g.tick();
        g.ui_tree.update();
    }
}

fn slot_state(g: &Game<'_>, name: &str) -> (i32, i32, String) {
    let vis = g.ui_tree.get_float(&format!("HUDMainMenu/{name}/visible")).unwrap_or(0.0).round() as i32;
    let y = g.ui_tree.get_float(&format!("HUDMainMenu/{name}/y")).unwrap_or(0.0).round() as i32;
    let text = g.ui_tree.get_string(&format!("HUDMainMenu/{name}/string")).unwrap_or_default();
    (vis, y, text)
}

#[test]
fn showoff_on_show_corner_message_spaced_control_stacks_cleanly() {
    let f = fixture();
    let mut g = stacking_game(&f);
    g.run_source(STACKING_HANDLER, RunCtx::default()).unwrap();

    g.run_source("MessageEx \"Notice One\"", RunCtx::default()).unwrap();
    advance_frames(&mut g, 100); // 2.00 s (MessageEx always uses 2 s, ignoring SetDefaultMessageTime)
    g.run_source("MessageEx \"Notice Two\"", RunCtx::default()).unwrap();
    advance_frames(&mut g, 100); // 2.00 s
    g.run_source("MessageEx \"Notice Three\"", RunCtx::default()).unwrap();
    advance_frames(&mut g, 50); // 1.00 s (past 0.20 s reveal delay)

    assert_eq!(slot_state(&g, "RowA"), (1, 40, "Notice One".into()));
    assert_eq!(slot_state(&g, "RowB"), (1, 20, "Notice Two".into()));
    assert_eq!(slot_state(&g, "RowC"), (1, 0, "Notice Three".into()));
    assert_eq!(slot_state(&g, "RowD"), (0, 0, "empty".into()));
}

/// #11364: bursting multiple corner messages while an earlier notice is still showing
/// must pace `ShowOff:OnShowCornerMessage` one at a time (at `MessageEx`'s fixed 2.0 s
/// spacing even when `SetDefaultMessageTime 1.0` is set) so stateless HUD notification
/// replacers neither drop notices nor overlap boxes at y=0.
#[test]
fn showoff_on_show_corner_message_paces_burst_without_slot_overlap() {
    let f = fixture();
    let mut g = stacking_game(&f);
    g.run_source(STACKING_HANDLER, RunCtx::default()).unwrap();

    g.run_source("MessageEx \"Notice One\"", RunCtx::default()).unwrap();
    advance_frames(&mut g, 5); // 0.10 s: RowA is still pending its 0.20 s reveal (visible == 0)
    g.run_source("MessageEx \"Notice Two\"\nMessageEx \"Notice Three\"", RunCtx::default()).unwrap();
    advance_frames(&mut g, 250); // 5.00 s: enough for all 3 notices at fixed 2.0 s spacing + reveal delay

    let s1 = slot_state(&g, "RowA");
    let s2 = slot_state(&g, "RowB");
    let s3 = slot_state(&g, "RowC");
    let s4 = slot_state(&g, "RowD");
    assert_eq!(
        (s1, s2, s3, s4),
        (
            (1, 40, "Notice One".into()),
            (1, 20, "Notice Two".into()),
            (1, 0, "Notice Three".into()),
            (0, 0, "empty".into()),
        ),
        "ShowOff:OnShowCornerMessage burst overlapped slots or dropped notices"
    );
}

#[test]
fn showoff_on_show_corner_message_does_not_double_expand_codes_and_expands_at_show_time() {
    let f = fixture();
    let mut g = game(&f);
    let handler = r#"SetEventHandlerAlt "ShowOff:OnShowCornerMessage" (Begin Function {string_var text, string_var icon, string_var sound, float seconds}
PrintC "event %z" text
End)"#;
    g.run_source(handler, RunCtx::default()).unwrap();
    g.player.name = Some("A &PCName;".into());
    g.input.key_words = Some(KeyCodeWords::new(|text| text.replace("&sUActnVats;", "V")));

    g.code_mod_show_message("&PCName;".into());
    assert_eq!(g.console_out, ["event A &PCName;"]);

    g.console_out.clear();
    g.code_mod_show_message("&sUActnVats;".into());
    assert!(g.console_out.is_empty());

    g.input.key_words = Some(KeyCodeWords::new(|text| text.replace("&sUActnVats;", "Left Ctrl")));
    g.time += fnv_extender::nvse_hud::CORNER_SECONDS;
    g.tick();
    assert_eq!(g.console_out, ["event Left Ctrl"]);
}
