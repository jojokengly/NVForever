#[test]
fn load_menu_surfaces_missing_and_older_code_mods_before_loading() {
    use crate::codemods::tests::{fixture, open_dev};

    let dir = tempfile::tempdir().unwrap();
    let home = fnv_install::EngineHome::new(dir.path());
    let (_, launch) = open_dev(&home, &fixture("", "", ""));
    let mut app = bevy::prelude::App::new();
    crate::install_launch(&mut app, launch);
    nvf_play::pause::codemod_test_support::check_load_menu(app);
}
