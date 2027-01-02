use crate::codemods::{
    Launch,
    m3b_tests::{discover, installed},
};
use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use nvf_play::codemod_hooks::CodemodLaunchHooks;
use nvf_play::pause::{
    PauseView,
    codemod_test_support::{answer, check_permission, check_tab, package},
};

fn connect(app: &mut App) {
    let launch = app.world_mut().remove_resource::<Launch>().unwrap();
    crate::install_launch(app, launch);
}

#[test]
fn pause_two_new_guests_record_callback_event_and_queued_order() {
    use crate::codemods::{self, Saved, Session, m3b_tests::script_app};
    use fnv_codemod::modifiers::TierKind;
    use fnv_game::code_mod::Event;
    use fnv_sim::FormId;
    use nvf_play::script::ScriptState;
    let tmp = tempfile::tempdir().unwrap();
    let home = fnv_install::EngineHome::new(tmp.path());
    for (id, callback, loaded, cell) in [
        ("a-survivor", "8", "9", "1"),
        ("b-new", "2", "5", "4"),
        ("c-new", "3", "6", "7"),
    ] {
        let source = include_str!("../codemods/live_order.wat")
            .replace("__OPEN__", "0")
            .replace("__CB__", callback)
            .replace("__EV__", loaded)
            .replace("__CELL__", cell);
        installed(
            &home,
            id,
            &["events", "ui", "config", "save"],
            &wat::parse_str(source).unwrap(),
        );
    }
    let mut launch = discover(&home);
    launch
        .set_enabled("a-survivor", Some("config, events, save, ui"))
        .unwrap();
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    let globals = rt.game.ui_tree.globals();
    rt.game
        .ui_tree
        .set_trait(globals, "x", fnv_ui::Value::Num(0.0));
    rt.codemods = Session::start(Some(&launch), Saved::default(), &mut rt.game)
        .map(|s| s as Box<dyn nvf_play::codemod_hooks::CodemodSession>);
    let host = codemods::visual_host(&script).unwrap();
    let survivor = host
        .lock()
        .unwrap()
        .scope_owner("a-survivor", TierKind::Gameplay);
    assert!(
        survivor.is_some(),
        "{:?}",
        codemods::tests::console(script.rt.as_mut().unwrap(), "codemods")
    );
    let survivor = survivor.unwrap();
    let mut app = script_app(launch, script);
    app.init_resource::<PauseView>();
    app.world_mut()
        .resource_mut::<Launch>()
        .set_enabled("b-new", Some("config, events, save, ui"))
        .unwrap();
    connect(&mut app);
    let world = app.world_mut();
    world
        .resource_mut::<ScriptState>()
        .rt
        .as_mut()
        .unwrap()
        .game
        .queue_code_mod_event(Event::Cell {
            cell: FormId(0x1234),
            attached: true,
        });
    package(world, 2);
    answer(world, true);
    let script = world.resource::<ScriptState>();
    assert_eq!(
        script
            .rt
            .as_ref()
            .unwrap()
            .game
            .ui_tree
            .get_float("globals()/x"),
        Some(2536.0)
    );
    assert_eq!(
        host.lock()
            .unwrap()
            .scope_owner("a-survivor", TierKind::Gameplay),
        Some(survivor)
    );
    world.resource_scope(|world, mut sim: Mut<nvf_play::sim::SimState>| {
        let mut script = world.resource_mut::<ScriptState>();
        nvf_play::script::with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            rt.game.run_code_mod_stage(None)
        });
    });
    assert_eq!(
        world
            .resource::<ScriptState>()
            .rt
            .as_ref()
            .unwrap()
            .game
            .ui_tree
            .get_float("globals()/x"),
        Some(2_536_147.0)
    );
}

#[test]
fn pause_toggle_preserves_other_guest_quest_and_initialized_trunk() {
    use crate::codemods::{self, Saved, Session, m3b_tests::script_app};
    use fnv_codemod::modifiers::TierKind;
    use fnv_codemod::owned_handles::HandleToken;
    use fnv_codemod::phase2c1::{Phase2c1Action, Phase2c1Command, Phase2c1Host, QuestSpec};
    use fnv_codemod::phase2d::{
        DriveKind, Phase2dAction, Phase2dCommand, Phase2dHost, VehicleSpec,
    };
    use fnv_sim::FormId;
    use nvf_play::script::ScriptState;

    let tmp = tempfile::tempdir().unwrap();
    let home = fnv_install::EngineHome::new(tmp.path());
    for (id, open) in [("a-survivor", false), ("b-toggle", true)] {
        let wasm = wat::parse_str(
            include_str!("../codemods/live_shutdown.wat")
                .replace("__OPEN__", if open { "1" } else { "0" }),
        )
        .unwrap();
        let folder = installed(&home, id, &["ui", "events", "config", "save"], &wasm);
        std::fs::write(
            folder.join("config.toml"),
            "[count]\ntype='int'\ndefault=4\nmin=1\nmax=10\n",
        )
        .unwrap();
    }
    let quests = crate::codemod_p2c1::Phase2c1Bridge::new();
    let vehicles = crate::codemod_p2d::Phase2dBridge::new();
    let mut launch = discover(&home);
    launch.set_phase2c1_bridge(quests.clone());
    launch.set_phase2d_bridge(vehicles.clone());
    for id in ["a-survivor", "b-toggle"] {
        launch
            .set_enabled(id, Some("config, events, save, ui"))
            .unwrap();
    }
    let mut script = ScriptState::over_no_plugins();
    let rt = script.rt.as_mut().unwrap();
    let globals = rt.game.ui_tree.globals();
    rt.game
        .ui_tree
        .set_trait(globals, "x", fnv_ui::Value::Num(1.0));
    rt.game.ui_tree.set_trait_str(globals, "string", "original");
    rt.codemods = Session::start(Some(&launch), Saved::default(), &mut rt.game)
        .map(|s| s as Box<dyn nvf_play::codemod_hooks::CodemodSession>);
    assert_eq!(rt.game.boxes.len(), 1);
    let host = codemods::visual_host(&script).unwrap();
    let owner = host
        .lock()
        .unwrap()
        .scope_owner("a-survivor", TierKind::Gameplay)
        .unwrap();
    let quest = HandleToken::new(100).unwrap();
    quests.apply_actions(&[
        Phase2c1Action::Command(Phase2c1Command::RegisterQuest {
            owner: owner.clone(),
            token: quest,
            spec: QuestSpec {
                quest_key: "quest".into(),
                title: "Quest".into(),
                description: "Test".into(),
                priority: 50,
                active: true,
            },
        }),
        Phase2c1Action::Command(Phase2c1Command::SetQuestStage {
            owner: owner.clone(),
            quest_key: "quest".into(),
            stage: 10,
            log_entry: None,
        }),
    ]);
    let vehicle = HandleToken::new(101).unwrap();
    vehicles.apply_actions(&[
        Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::DefineVehicle {
                spec: VehicleSpec {
                    vehicle_key: "buggy".into(),
                    name: "Buggy".into(),
                    asset: "assets/buggy.glb".into(),
                    drive_kind: DriveKind::Wheeled,
                    mass: 900.0,
                    half_extents: [42.0, 84.0, 14.0],
                    com_offset: [0.0; 3],
                    wheels: vec![],
                    seats: vec![],
                    trunk_capacity: Some(250.0),
                    tuning: None,
                },
            },
        },
        Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::SpawnVehicle {
                token: vehicle,
                vehicle_key: "buggy".into(),
                pos: [0.0; 3],
                rot: [0.0, 0.0, 0.0, 1.0],
            },
        },
        Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::OpenVehicleTrunk { token: vehicle },
        },
    ]);
    let mut app = script_app(launch, script);
    app.init_resource::<PauseView>()
        .init_resource::<nvf_play::furniture::PlayerSeat>()
        .insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        })
        .insert_resource(State::new(nvf_play::PlayState::Playing))
        .init_resource::<NextState<nvf_play::PlayState>>()
        .insert_resource(vehicles.clone());
    connect(&mut app);
    let world = app.world_mut();
    world
        .run_system_once(crate::codemod_p2d::post_physics_vehicles)
        .unwrap();
    let trunk = vehicles.test_trunk_id(vehicle).unwrap();
    world
        .resource_mut::<nvf_play::sim::SimState>()
        .world
        .inventory_mut(FormId(trunk))
        .unwrap()
        .add(FormId(0x1234), 7);
    let check_state = |world: &World| {
        assert_eq!(quests.quests_snapshot()[0].stage, 10);
        let section = vehicles
            .build_save_section(world.resource::<nvf_play::sim::SimState>())
            .unwrap();
        assert_eq!(section.vehicles[0].trunk_items[0].item, 0x1234);
        assert_eq!(section.vehicles[0].trunk_items[0].count, 7);
        let host = codemods::visual_host(world.resource::<ScriptState>()).unwrap();
        assert_eq!(
            host.lock()
                .unwrap()
                .scope_owner("a-survivor", TierKind::Gameplay),
            Some(owner.clone())
        );
    };
    check_state(world);
    package(world, 2);
    assert!(!world.resource::<Launch>().enabled("b-toggle"));
    check_state(world);
    {
        let script = world.resource::<ScriptState>();
        let rt = script.rt.as_ref().unwrap();
        assert!(rt.game.boxes.is_empty());
        let saved = rt.codemods.as_ref().unwrap().snapshot();
        assert_eq!(saved["b-toggle"].storage["shutdown-count"], [1]);
        assert!(!saved["a-survivor"].storage.contains_key("shutdown-count"));
    }
    package(world, 2);
    answer(world, true);
    assert!(world.resource::<Launch>().enabled("b-toggle"));
    check_state(world);
    let script = world.resource::<ScriptState>();
    let rt = script.rt.as_ref().unwrap();
    assert_eq!(rt.game.boxes.len(), 1);
    assert_eq!(
        rt.codemods.as_ref().unwrap().snapshot()["b-toggle"].storage["shutdown-count"],
        [1]
    );
}

#[test]
fn code_mod_settings_permission_prompt_requires_acceptance_and_tracks_permission_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let home = fnv_install::EngineHome::new(tmp.path());
    let folder = installed(&home, "new-mod", &["ui"], &[]);
    let prefs = home.root.join("codemods.ini");
    let mut app = App::new();
    crate::install_launch(&mut app, discover(&home));
    app.init_resource::<PauseView>();
    let world = app.world_mut();
    package(world, 0);
    check_permission(world);
    assert!(!prefs.exists());
    assert!(!world.resource::<Launch>().enabled("new-mod"));
    answer(world, false);
    assert!(!prefs.exists());

    package(world, 0);
    answer(world, true);
    assert!(
        std::fs::read_to_string(&prefs)
            .unwrap()
            .contains("[CodeModPermissions]\nnew-mod=ui")
    );
    assert!(world.resource::<Launch>().enabled("new-mod"));
    assert!(discover(&home).enabled("new-mod"));

    let manifest = folder.join("codemod.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("[\"ui\"]", "[\"ui\", \"config\"]");
    std::fs::write(&manifest, text).unwrap();
    assert!(!discover(&home).enabled("new-mod"));

    package(world, 0);
    assert!(!world.resource::<Launch>().enabled("new-mod"));
}

#[test]
fn player_settings_and_packages_share_one_tab() {
    let temp = tempfile::tempdir().unwrap();
    let home = fnv_install::EngineHome::new(temp.path());
    installed(&home, "asset-pack", &["ui"], &[]);
    let mut app = App::new();
    crate::install_launch(&mut app, discover(&home));
    check_tab(app);
}

#[test]
fn network_approval_defaults_off_and_invalidates_when_allow_hosts_change() {
    let temp = tempfile::tempdir().unwrap();
    let home = fnv_install::EngineHome::new(temp.path());
    let folder = home.root.join("codemods").join("net-bridge-mod");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("mod.wasm"), b"\0asm\x01\0\0\0").unwrap();
    let manifest_path = folder.join("codemod.toml");
    let write_manifest = |hosts: &str| {
        std::fs::write(
            &manifest_path,
            format!(
                r#"id = "net-bridge-mod"
name = "Net Bridge"
version = "1.0.0"
api = "0.4"
component = "mod.wasm"
authors = ["Tester"]
license = "MIT"
description = "Tests Pillar 5 opt-in"
permissions = ["net.localhost", "net.http"]
function-prefix = "nb"

[network]
allow_hosts = [{hosts}]
"#
            ),
        )
        .unwrap();
    };
    write_manifest(r#""127.0.0.1:8080""#);

    let mut launch = discover(&home);
    let bridge = crate::codemod_p4c_bridge::Phase4cBridge::new();
    launch.set_phase4c_bridge(bridge.clone());
    // Enable the mod itself: network access MUST STILL be strictly OFF!
    let perms = crate::codemods::permissions(launch.packages().next().unwrap().1);
    launch.set_enabled("net-bridge-mod", Some(&perms)).unwrap();
    assert!(!launch.network_approved("net-bridge-mod"));
    assert!(!bridge.is_mod_approved("net-bridge-mod"));

    let mut app = App::new();
    crate::install_launch(&mut app, launch);
    app.init_resource::<PauseView>();
    let world = app.world_mut();
    let ui_rows = world.resource::<CodemodLaunchHooks>().0.settings_rows();
    assert_eq!(ui_rows.len(), 2);
    assert_eq!(ui_rows[1].label, "Network access");
    assert_eq!(ui_rows[1].value, "Off");
    assert!(ui_rows[1].detail.contains("127.0.0.1:8080"));

    // Opt in via the settings UI modal -> approved & synced live to Phase4cBridge.
    package(world, 1);
    answer(world, true);
    assert!(
        world
            .resource::<Launch>()
            .network_approved("net-bridge-mod")
    );
    assert!(bridge.is_mod_approved("net-bridge-mod"));
    assert!(discover(&home).network_approved("net-bridge-mod"));

    // Mod update changes allow_hosts -> prior approval MUST automatically invalidate!
    write_manifest(r#""127.0.0.1:8080", "api.example.com:443""#);
    let reloaded = discover(&home);
    assert!(!reloaded.network_approved("net-bridge-mod"));
}
