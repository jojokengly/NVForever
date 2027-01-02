use nvf_play::script::{
    ScriptState,
    startup_trace::{Hook, restored},
};
use std::path::PathBuf;
#[test]
fn code_mod_game_loaded_follows_extender_load_hooks() {
    use crate::codemods::{
        Session,
        tests::{console, fixture, open_dev},
    };
    use fnv_game::game::RunCtx;
    use fnv_ui::MemSource;

    let dir = tempfile::tempdir().unwrap();
    let (_, launch) = open_dev(
        &fnv_install::EngineHome::new(dir.path()),
        &fixture("", "unreachable", ""),
    );
    let mut rt = ScriptState::over_no_plugins().rt.unwrap();
    let source = MemSource::default().with(
        "menus/startup.xml",
        "<menu name=\"HUDMainMenu\"><_order>0</_order></menu>",
    );
    rt.game
        .ui_tree
        .load_menu(&source, "menus/startup.xml")
        .unwrap();
    rt.game
        .run_query(
            r#"
Begin Function {}
SetEventHandler "LoadGame" (Begin Function {string_var name}
    SetUIFloat "HUDMainMenu/_order" 1
End)
SetEventHandler "PostLoadGame" (Begin Function {int success}
    SetUIFloat "HUDMainMenu/_order" (GetUIFloat "HUDMainMenu/_order" + 1)
End)
End
"#,
            RunCtx::default(),
        )
        .unwrap();
    rt.codemods = Session::start(Some(&launch), Default::default(), &mut rt.game)
        .map(|s| s as Box<dyn nvf_play::codemod_hooks::CodemodSession>);
    assert!(console(&mut rt, "codemods").contains("loaded"));
    assert_eq!(rt.game.ui_tree.get_float("HUDMainMenu/_order"), Some(0.0));

    let seen = restored(&mut rt, PathBuf::from("code-mod-order.nvfsave"));
    assert_eq!(
        seen,
        [Hook::LoadEvent, Hook::PostLoadEvent, Hook::CodeModLoad]
    );
    assert_eq!(rt.game.ui_tree.get_float("HUDMainMenu/_order"), Some(2.0));
    assert!(console(&mut rt, "codemods").contains("faulted"));
}
