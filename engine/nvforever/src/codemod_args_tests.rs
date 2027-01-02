use super::{codemod_devtools::CodemodDevToolsConfig, install_code_mods, restart_args, Args, GameData};
use bevy::{diagnostic::FrameCount, prelude::*};
use nvf_codemods::{
    codemod_p3f::Phase3fBridge, codemod_p3g::Phase3gBridge, codemod_p4b::Phase4bBridge,
    codemods::session_frame, CodemodsPlugin,
};
use nvf_play::{
    codemod_hooks::{CodemodCombatHooks, CodemodLaunchHooks, CodemodModalHooks},
    script::ScriptState,
};
use clap::Parser;
use std::sync::Arc;

// Build the production pair, but never run Startup (settings, saves, devices).
fn compose_play(app: &mut App) {
    // As in nvf-play/tests/play_schedule.rs, register render assets without a GPU.
    app.add_plugins(
        DefaultPlugins
            .build()
            .set(bevy::render::RenderPlugin {
                render_creation: bevy::render::settings::WgpuSettings { backends: None, ..default() }.into(),
                ..default()
            })
            .set(WindowPlugin { primary_window: None, ..default() })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::log::LogPlugin>()
            .disable::<bevy::audio::AudioPlugin>()
            .disable::<bevy::clipboard::ClipboardPlugin>(),
    );
    super::install_play_plugins(app, nvf_play::script_draw::tests::play_over(&[]).0);
    assert!(app.is_plugin_added::<nvf_play::PlayPlugin>());
    assert!(app.is_plugin_added::<CodemodsPlugin>());
    app.finish();
    app.cleanup();
}

#[test]
fn play_dispatches_frames_and_syncs_modal_and_combat_bridges() {
    let temp = tempfile::tempdir().unwrap();
    let args = Args::try_parse_from(["nvforever", "--play"]).unwrap();
    let config = CodemodDevToolsConfig { dev_mode: true, ..default() };
    let mut app = App::new();
    app.insert_resource(GameData::new(
        Arc::new(fnv_vfs::Vfs::open(temp.path(), &[]).unwrap()),
        Arc::default(),
    ));
    install_code_mods(&mut app, &args, &config, || Some(fnv_install::EngineHome::new(temp.path())));
    let combat = app.world().resource::<Phase4bBridge>().clone();
    let menus = app.world().resource::<Phase3fBridge>().clone();
    let tools = app.world().resource::<Phase3gBridge>().clone();
    // The table the residents were built over (main.rs) is the simulation's too: a second one
    // takes hundreds of megabytes with a big load order.
    let refs: &'static fnv_sim::RefTable = Box::leak(Box::default());
    app.insert_resource(nvf_play::sim::PlacedTable(refs));
    compose_play(&mut app);
    assert!(std::ptr::eq(app.world().resource::<nvf_play::sim::SimState>().refs, refs));
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    rt.codemods = app.world().resource::<CodemodLaunchHooks>().0.start_session(default(), &mut rt.game);
    assert!(rt.codemods.as_ref().unwrap().is_host_active());
    app.insert_resource(script);

    for (frame, modal, devtools) in [(13, true, false), (14, false, true), (15, false, false)] {
        menus.set_modal_open(modal);
        tools.set_devtools_open(devtools);
        let pose = [frame as f32, 2.0, 3.0];
        combat.update_bound_object_pose(42, pose);
        app.insert_resource(FrameCount(frame));
        app.world_mut().run_schedule(PreUpdate);
        let world = app.world();
        assert_eq!(session_frame(world.resource::<ScriptState>()), Some(frame));
        let flags = world.resource::<CodemodModalHooks>();
        assert_eq!(flags.has_modal_open(), modal);
        assert_eq!(flags.is_devtools_open(), devtools);
        assert_eq!(world.resource::<CodemodCombatHooks>().0.bound_object_pose(42), Some(pose));
    }
}

#[test]
fn no_codemods_wins_over_a_dev_folder_before_discovery() {
    let args = Args::try_parse_from([
        "nvforever",
        "--play",
        "--codemod",
        "missing-test-folder",
        "--no-codemods",
    ])
    .unwrap();
    let mut app = App::new();
    // The early opt-out must not read the dev folder or touch a VFS resource.
    install_code_mods(&mut app, &args, &CodemodDevToolsConfig::default(), || {
        panic!("the opt-out must not open the home")
    });
    compose_play(&mut app);
    assert!(
        app.world().contains_resource::<CodemodLaunchHooks>(),
        "no-launch hooks stay installed to preserve parked save data and show load warnings"
    );
    assert!(!app.world().resource::<CodemodLaunchHooks>().0.has_launch());
    assert_eq!(app.world().resource::<CodemodLaunchHooks>().0.package_rows(), 0);
    assert!(!app.world().resource::<CodemodModalHooks>().has_modal_open());
    assert!(!app
        .world()
        .contains_resource::<nvf_codemods::codemods::Launch>());
}

#[test]
fn a_dev_package_is_discovered_and_the_arguments_survive_load_handoff() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("codemod.toml"),
        include_str!("../../../examples/codemods/hello/codemod.toml"),
    )
    .unwrap();
    let argv = [
        "--play",
        "--codemod",
        folder.path().to_str().unwrap(),
        "--cell",
        "Goodsprings",
    ];
    let args = Args::try_parse_from(std::iter::once("nvforever").chain(argv)).unwrap();
    let mut app = App::new();
    app.insert_resource(GameData::new(
        Arc::new(fnv_vfs::Vfs::open(folder.path(), &[]).unwrap()),
        Arc::default(),
    ));
    install_code_mods(&mut app, &args, &CodemodDevToolsConfig::default(), || {
        Some(fnv_install::EngineHome::new(folder.path()))
    });
    assert!(app
        .world()
        .contains_resource::<nvf_codemods::codemods::Launch>());
    let forwarded = restart_args(&argv.map(String::from));
    assert_eq!(forwarded, argv[..3]);
}

/// #8186: developer mode is decided from the arguments before the code mods are installed,
/// so a start with no mod leaves a `Launch` (and the visual adapter) that a refresh fills.
#[test]
fn developer_mode_with_no_mod_at_start_gives_a_launch_a_refresh_fills() {
    for developer in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let home = fnv_install::EngineHome::new(temp.path());
        std::fs::create_dir_all(temp.path()).unwrap();
        let args = Args::try_parse_from(["nvforever", "--play"]).unwrap();
        let config = CodemodDevToolsConfig { dev_mode: developer, ..Default::default() };
        let mut app = App::new();
        app.insert_resource(GameData::new(
            Arc::new(fnv_vfs::Vfs::open(temp.path(), &[]).unwrap()),
            Arc::default(),
        ));
        // The order of `run_with_args`: the code mods, then the dev tools.
        install_code_mods(&mut app, &args, &config, || Some(home.clone()));
        super::register_codemod_devtools(&mut app, config);
        assert_eq!(app.world().contains_resource::<nvf_codemods::codemods::Launch>(), developer);
        assert_eq!(app.world().contains_resource::<super::codemod_visual::VisualRuntime>(), developer);
        if !developer {
            continue;
        }
        let folder = temp.path().join("codemods/alpha");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("codemod.toml"),
            "id='alpha'\nname='alpha'\nversion='0.1.0'\napi='0.1'\ncomponent='mod.wasm'\nauthors=['a']\nlicense='MIT'\ndescription='d'\npermissions=[]\nfunction-prefix='A_'\n",
        )
        .unwrap();
        std::fs::write(folder.join("mod.wasm"), wat::parse_str("(component)").unwrap()).unwrap();
        std::fs::write(
            temp.path().join("codemods.ini"),
            "[CodeMods]\nalpha=1\n[CodeModPermissions]\nalpha=\n",
        )
        .unwrap();
        let mut launch = app.world_mut().resource_mut::<nvf_codemods::codemods::Launch>();
        nvf_codemods::codemods::refresh_mods(&mut launch, None, None)
            .expect("developer mode")
            .unwrap();
        assert_eq!(launch.load_order(), ["alpha"]);
    }
}
