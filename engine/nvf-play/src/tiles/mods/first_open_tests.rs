use super::*;
use fnv_script::vm::XVal;

fn read_trigger(game: &mut fnv_game::Game<'_>) -> f64 {
    use fnv_game::ui_functions::call;
    // MCM checks the pause column through GetUIFloat before its stage reads the
    // trigger through GetMCMFloat. The first read evaluates pending tile expressions.
    let path = XVal::Str(format!("{COLUMN}/childcount"));
    assert_eq!(call(game, "GetUIFloat", &[path]).unwrap().unwrap(), XVal::Num(8.0));
    let args = [XVal::Num(4.0), XVal::Num(0.0), XVal::Str("_clicked".into())];
    call(game, "GetMCMFloat", &args).unwrap().unwrap().num().unwrap()
}

#[test]
fn trigger_survives_script_ui_reads_and_respects_unclick_mask() {
    let mut state = crate::script::ScriptState::over_no_plugins();
    let game = &mut state.rt.as_mut().unwrap().game;
    let src = fnv_ui::MemSource::default().with(
        r"menus\options\start_menu.xml",
        r#"<menu name="StartMenu">
            <class>&StartMenu;</class>
            <rect name="NOGLOW_BRANCH"><rect name="main_container"/></rect>
            <rect name="MCM">
                <_Menu>0</_Menu>
                <_UnClick>1</_UnClick>
                <rect name="Options"/>
                <rect name="Scale"/>
                <rect name="List"/>
                <hotrect name="MCM_Trigger">
                    <_clicked>
                        <sub src="parent()" trait="_UnClick"/>
                        <add src="me()" trait="clicked"/>
                        <max>0</max>
                        <min>1</min>
                    </_clicked>
                </hotrect>
            </rect>
        </menu>"#,
    );
    game.ui_tree.load_menu(&src, r"menus\options\start_menu.xml").unwrap();
    game.ui_tree.update();

    let mut page = ModsPage { frames: CLICK_AT + WAIT_FOR, ..Default::default() };
    tick(game, &mut page);
    assert!(page.clicking);
    assert_eq!(read_trigger(game), 0.0);

    assert!(game.ui_tree.set_float(&format!("{MCM}/_UnClick"), 0.0));
    tick(game, &mut page);
    assert_eq!(read_trigger(game), 1.0);

    assert!(game.ui_tree.set_float(&format!("{MCM}/_Menu"), 1.0));
    tick(game, &mut page);
    assert!(page.mcm_open);
    assert!(!page.clicking);
    assert_eq!(read_trigger(game), 0.0);
}

#[test]
fn repaired_stopped_mcm_opens_window_and_diagnostic_reports_quest_state() {
    use fnv_esm::raw::{write_subrecords, Subrecord};
    let sub = |sig: &[u8; 4], data: Vec<u8>| Subrecord { sig: *sig, data, extended: false };
    let z = |s: &str| [s.as_bytes(), &[0]].concat();
    let rec = |sig: &[u8; 4], fid: u32, subs: &[Subrecord]| {
        let p = write_subrecords(subs);
        [&sig[..], &(p.len() as u32).to_le_bytes(), &0u32.to_le_bytes(), &fid.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &p].concat()
    };
    let top = |sig: &[u8; 4], body: &[u8]| [&b"GRUP"[..], &((24 + body.len()) as u32).to_le_bytes(), &sig[..], &0i32.to_le_bytes(), &[0; 8], body].concat();
    let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
    let tp = write_subrecords(&[sub(b"HEDR", hedr)]);
    let tes4 = [&b"TES4"[..], &(tp.len() as u32).to_le_bytes(), &1u32.to_le_bytes(), &0u32.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &tp].concat();

    const MCM_INSTALLED: u32 = 0x900;
    const MCM_SCRIPT: u32 = 0x901;
    const MCM_QUEST: u32 = 0x902;
    const MCM_MODS_LIST: u32 = 0x903;

    let glob = rec(b"GLOB", MCM_INSTALLED, &[sub(b"EDID", z("MCMInstalled")), sub(b"FNAM", vec![b's']), sub(b"FLTV", 1f32.to_le_bytes().to_vec())]);
    // Quest script header (type = 1, enabled = 1) compiled from SCTX.
    let schr = [0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec()].concat();
    let source = concat!(
        "scn MCMTestScript\n",
        "string_var s\n",
        "short iInstallCheck\n",
        "short iMenu\n",
        "Begin MenuMode 1013\n",
        "    set iInstallCheck to 1\n",
        "    if GetUIFloat \"StartMenu/MCM/MCM_Trigger/_clicked\" == 1\n",
        "        set iMenu to 1\n",
        "        SetUIFloat \"StartMenu/MCM/_Menu\" 1\n",
        "    endif\n",
        "End\n",
    );
    let scpt = rec(b"SCPT", MCM_SCRIPT, &[sub(b"EDID", z("MCMTestScript")), sub(b"SCHR", schr), sub(b"SCDA", vec![]), sub(b"SCTX", source.as_bytes().to_vec())]);
    let qust = rec(
        b"QUST",
        MCM_QUEST,
        &[sub(b"EDID", z("MCM")), sub(b"SCRI", MCM_SCRIPT.to_le_bytes().to_vec()), sub(b"DATA", [vec![1, 50, 0, 0], 0f32.to_le_bytes().to_vec()].concat())],
    );
    let flst = rec(b"FLST", MCM_MODS_LIST, &[sub(b"EDID", z("MCMMods"))]);
    let plugin = fnv_esm::Plugin::parse(&[tes4, top(b"GLOB", &glob), top(b"SCPT", &scpt), top(b"QUST", &qust), top(b"FLST", &flst)].concat(), "McmDiagTest.esm".into()).unwrap();

    let mut state = crate::script::ScriptState::over_plugins(&[plugin]);
    let game = &mut state.rt.as_mut().unwrap().game;
    let src = fnv_ui::MemSource::default().with(
        r"menus\options\start_menu.xml",
        r#"<menu name="StartMenu">
            <class>&StartMenu;</class>
            <rect name="NOGLOW_BRANCH"><rect name="main_container"/></rect>
            <rect name="MCM">
                <visible>0</visible>
                <_Menu>0</_Menu>
                <hotrect name="MCM_Trigger">
                    <visible>1</visible>
                    <_clicked><copy src="me()" trait="clicked"/></_clicked>
                </hotrect>
            </rect>
        </menu>"#,
    );
    game.ui_tree.load_menu(&src, r"menus\options\start_menu.xml").unwrap();
    game.ui_tree.update();

    let mcm_id = fnv_sim::FormId(MCM_QUEST);
    let script_id = fnv_sim::FormId(MCM_SCRIPT);
    assert!(game.stop_quest(mcm_id));
    let diag_stopped = mcm_not_open_diagnostic(game);
    assert!(diag_stopped.contains("MCM quest running false"), "{diag_stopped}");
    assert!(diag_stopped.contains("MCMInstalled 1"), "{diag_stopped}");
    assert!(diag_stopped.contains("iInstallCheck 0"), "{diag_stopped}");
    assert!(diag_stopped.contains("iMenu 0"), "{diag_stopped}");
    assert!(diag_stopped.contains("script disabled false"), "{diag_stopped}");

    game.other.jip10.disabled_scripts.insert(script_id);
    let diag_disabled = mcm_not_open_diagnostic(game);
    assert!(diag_disabled.contains("script disabled true"), "{diag_disabled}");
    game.other.jip10.disabled_scripts.remove(&script_id);

    // Save repair restarts the stopped Start-Game-Enabled MCM quest, allowing MenuMode 1013
    // to run and open StartMenu/MCM/_Menu when the Mods page clicks MCM_Trigger.
    assert!(fnv_game::save_repairs::after_restore(game).is_empty());
    assert!(game.quest_state(mcm_id).running);

    let mut page = ModsPage { frames: CLICK_AT + WAIT_FOR, ..Default::default() };
    tick(game, &mut page);
    assert!(page.mcm_open, "repaired MCM quest must open StartMenu/MCM/_Menu on Mods page tick");
    assert!(!page.clicking);
    let diag_after = mcm_not_open_diagnostic(game);
    assert!(diag_after.contains("MCM quest running true"), "{diag_after}");
    assert!(diag_after.contains("iInstallCheck 1"), "{diag_after}");
    assert!(diag_after.contains("iMenu 1"), "{diag_after}");
}
