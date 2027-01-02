use crate::codemods::{
    tests::{console, fixture, open_dev},
    Saved, Session,
};
use bevy::prelude::*;
use fnv_install::EngineHome;
use fnv_save::{CodeModRngState, CodeModSaveState, EngineSnapshot, PluginEntry, SaveHeader, SaveKind};
use nvf_play::codemod_hooks::{
    CodemodDialogueHooks, CodemodSession, CodemodVehicleHooks,
};
use nvf_play::save::{
    read_for_load, save_now, PendingLoad, SaveBody, SaveConfig, SaveHooks, SaveRequest, SaveWrites,
};
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::io;
use tracing_subscriber::util::SubscriberInitExt;

fn play_world(dir: &Path) -> World {
    let play = nvf_play::script_draw::tests::play_over(&[]);
    let mut world = World::new();
    world.insert_resource(ScriptState::over_plugins(play.lo.plugins));
    world.insert_resource(SimState::new(play.lo, play.schema, play.index));
    world.insert_resource(play);
    world.insert_resource(SaveConfig::with_dir(Some(dir.to_owned())));
    world.init_resource::<SaveHooks>();
    world.init_resource::<SaveWrites>();
    world
}

fn write_now(world: &mut World, name: &str, plugins: &[PluginEntry]) -> PathBuf {
    save_now(
        world,
        &SaveRequest {
            name: name.into(),
            kind: SaveKind::Manual,
        },
    )
    .unwrap();
    let (path, mut header, bytes) = world
        .resource_mut::<SaveWrites>()
        .pop_waiting_for_test()
        .unwrap();
    header.plugins = plugins.to_vec();
    fnv_save::write(&path, &header, &[], &bytes, false).unwrap();
    path
}

#[test]
#[ignore = "run with NVF_M3A_COMPONENT pointing to the compiled M3a fixture"]
fn gameplay_lifecycle_events_round_trip_through_the_code_mod_save_sidecar() {
    let component = std::env::var_os("NVF_M3A_COMPONENT").expect("compiled M3a fixture");
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("guest");
    std::fs::create_dir(&folder).unwrap();
    std::fs::copy(component, folder.join("mod.wasm")).unwrap();
    let manifest = r#"id = "lifecycle-budget"
name = "Lifecycle"
version = "0.1.0"
api = "0.1"
component = "mod.wasm"
authors = ["Fixture"]
license = "MIT"
description = "Records lifecycle events in save storage."
function-prefix = "Lifecycle_"
permissions = ["game.read", "game.write", "events", "hooks", "save", "ui", "config"]
"#;
    fnv_codemod::Manifest::parse(manifest).expect("valid lifecycle fixture manifest");
    std::fs::write(folder.join("codemod.toml"), manifest).unwrap();
    let launch = crate::codemods::Launch::discover(
        Some(&EngineHome::new(dir.path())),
        Arc::new(fnv_vfs::Vfs::open(dir.path(), &[]).unwrap()),
        &[],
        Some(&folder),
    ).unwrap();
    let mut world = play_world(dir.path());
    {
        let mut script = world.resource_mut::<ScriptState>();
        let rt = script.rt.as_mut().unwrap();
        rt.codemods = Session::start(Some(&launch), Saved::default(), &mut rt.game)
            .map(|s| s as Box<dyn CodemodSession>);
        rt.game.queue_code_mod_event(fnv_game::code_mod::Event::NewGame);
        rt.game.run_code_mod_stage(None);
    }
    let path = write_now(&mut world, "events", &[]);
    let (header, body, _) = read_for_load(&path, &[]).unwrap();
    assert_eq!(body.codemods["lifecycle-budget"].storage["trace"], b"NS");
    let mut restored = play_world(dir.path());
    restore_codemods(&mut restored, Some(&launch), header, body);
    let path = write_now(&mut restored, "events-reloaded", &[]);
    let (_, body, _) = read_for_load(&path, &[]).unwrap();
    assert_eq!(body.codemods["lifecycle-budget"].storage["trace"], b"NSLS");
}

fn inactive_record() -> CodeModSaveState {
    CodeModSaveState {
        version: "2.1.0".into(),
        storage: BTreeMap::from([
            ("ref".into(), vec![1, 4, 61, 255]),
            ("opaque".into(), vec![0, 255, 77]),
        ]),
        rng: CodeModRngState {
            seed: [42; 32],
            stream: 85,
            word_pos: (1_u128 << 67) + 907,
        },
    }
}

fn restore_codemods(
    world: &mut World,
    launch: Option<&crate::codemods::Launch>,
    header: SaveHeader,
    body: SaveBody,
) {
    let nvf_play::script::PendingGame(game, path, saved) = PendingLoad {
        path: PathBuf::from("fixture.nvfsave"),
        body,
        code_mod_versions: header.codemods,
        order: None,
    }
    .into_pending_game();
    world.resource_scope(|world, mut sim: Mut<SimState>| {
        let mut script = world.resource_mut::<ScriptState>();
        let rt = script.rt.as_mut().unwrap();
        rt.restore_save(&mut sim, *game).unwrap();
        nvf_play::script::with_world(rt, &mut sim, |rt| {
            rt.codemods = Session::start(launch, saved, &mut rt.game)
        .map(|s| s as Box<dyn CodemodSession>);
            nvf_play::script::run_restored_hooks_for_test(rt, path);
        });
    });
}

#[test]
fn inactive_code_mod_records_survive_load_remapping_and_a_second_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = play_world(dir.path());
    let mut header = SaveHeader::new(SaveKind::Manual);
    header.codemods = vec![("unloaded".into(), "2.1.0".into())];
    header.plugins = ["A.esm", "B.esm"]
        .map(|name| PluginEntry {
            name: name.into(),
            size: 5,
        })
        .into();
    let game = &world.resource::<ScriptState>().rt.as_ref().unwrap().game;
    let mut body = SaveBody::new(game.snapshot(), EngineSnapshot::new());
    body.codemods.insert("unloaded".into(), inactive_record());
    let path = dir.path().join("original.nvfsave");
    fnv_save::write(
        &path,
        &header,
        &[],
        &fnv_game::snapshot_serde::save_body_to_vec(&body).unwrap(),
        false,
    )
    .unwrap();

    let mut plugins = header.plugins.clone();
    plugins.reverse();
    let (header, remapped, order) = read_for_load(&path, &plugins).unwrap();
    assert!(order.is_some());
    assert_eq!(remapped.codemods, body.codemods);
    restore_codemods(&mut world, None, header, remapped);
    let saved = write_now(&mut world, "second-save", &plugins);
    let (header, resaved, _) = read_for_load(&saved, &plugins).unwrap();
    assert_eq!(header.codemods, [("unloaded".into(), "2.1.0".into())]);
    assert_eq!(resaved.codemods, body.codemods);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
#[ignore = "run with NVF_HELLO_COMPONENT pointing to the compiled Rust hello example"]
fn hello_console_reload_and_save_load_keep_storage_and_reset_instance_state() {
    let bytes =
        std::fs::read(std::env::var_os("NVF_HELLO_COMPONENT").expect("compiled hello example"))
            .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (folder, launch) = open_dev(&EngineHome::new(dir.path()), &bytes);
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = subscriber.set_default();
    let mut world = play_world(dir.path());
    {
        let mut script = world.resource_mut::<ScriptState>();
        let rt = script.rt.as_mut().unwrap();
        let saved = Saved {
            records: BTreeMap::from([("unloaded".into(), inactive_record())]),
            versions: vec![
                ("unloaded".into(), "2.1.0".into()),
                ("hello".into(), "2.0.0".into()),
            ],
            runtime_forms_v1: None,
            codemod_world_v1: None,
            codemod_vehicles_v1: None,
        };
        rt.codemods = Session::start(Some(&launch), saved, &mut rt.game)
            .map(|s| s as Box<dyn CodemodSession>);
        assert_eq!(
            console(rt, "Hello_Add 2 3"),
            "codemod[hello]: Hello_Add >> 5"
        );
        std::fs::write(folder.join("mod.wasm"), b"invalid component").unwrap();
        assert!(console(rt, "codemod reload hello").contains("reload failed"));
        assert_eq!(
            console(rt, "hello_add 3 4"),
            "codemod[hello]: hello_add >> 7"
        );
        std::fs::write(folder.join("mod.wasm"), fixture("unreachable", "", "")).unwrap();
        assert!(console(rt, "codemod reload hello").contains("init failed"));
        assert!(console(rt, "codemods").contains("faulted"));
        assert!(console(rt, "Hello_Add 2 3")
            .to_ascii_lowercase()
            .contains("unknown function"));
        std::fs::write(folder.join("mod.wasm"), &bytes).unwrap();
        assert_eq!(
            console(rt, "codemod reload hello"),
            "codemod[hello]: reloaded 0.1.0"
        );
        assert_eq!(
            console(rt, "Hello_Add 2 3"),
            "codemod[hello]: Hello_Add >> 5"
        );
    }

    let path = write_now(&mut world, "hello-round-trip", &[]);
    let (header, body, _) = read_for_load(&path, &[]).unwrap();
    assert_eq!(
        header.codemods,
        [
            ("hello".into(), "0.1.0".into()),
            ("unloaded".into(), "2.1.0".into())
        ]
    );
    assert_eq!(body.codemods["hello"].storage["calls"], 3_u64.to_le_bytes());
    assert_eq!(body.codemods["unloaded"], inactive_record());
    let expected_rng = body.codemods["hello"].rng.clone();
    let mut next = play_world(dir.path());
    restore_codemods(&mut next, Some(&launch), header, body);
    let mut script = next.resource_mut::<ScriptState>();
    let rt = script.rt.as_mut().unwrap();
    assert_eq!(
        console(rt, "Hello_Add 2 3"),
        "codemod[hello]: Hello_Add >> 5"
    );
    let saved = rt.codemods.as_ref().unwrap().snapshot();
    assert_eq!(saved["hello"].storage["calls"], 4_u64.to_le_bytes());
    assert_eq!(saved["hello"].rng.seed, expected_rng.seed);
    assert_eq!(saved["hello"].rng.stream, expected_rng.stream);
    assert_eq!(saved["hello"].rng.word_pos, expected_rng.word_pos + 1);
    assert_eq!(saved["unloaded"], inactive_record());

    let output = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    for line in [
        "codemod[unloaded]: save used 2.1.0, but the mod is missing or inactive",
        "codemod[hello]: save used 2.0.0, but loaded version 0.1.0 is older",
        "codemod[hello]: Hello_Add: saved calls 2, instance calls 2",
        "codemod[hello]: Hello_Add: saved calls 3, instance calls 1",
        "codemod[hello]: game-loaded: saved calls 3",
        "codemod[hello]: Hello_Add: saved calls 4, instance calls 1",
    ] {
        assert!(output.contains(line), "{line} missing from {output}");
    }
}

#[test]
fn engine_save_writer_omits_non_finite_vehicle_pose_and_reader_recovers_corrupt_optional_sections() {
    use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
    use fnv_codemod::owned_handles::HandleToken;
    use fnv_codemod::phase2c::{MiscDef, Phase2cAction, Phase2cCommand, Phase2cHost, RuntimeFormSpec};
    use fnv_codemod::phase2d::{
        DriveKind, Phase2dAction, Phase2dCommand, Phase2dHost, SeatRole, SeatSpec, VehicleSpec,
    };
    use fnv_save::{CodemodWorldSection, SavedCodemodMarker};
    use std::collections::BTreeSet;

    let dir = tempfile::tempdir().unwrap();
    let mut world = play_world(dir.path());
    let owner = OwnerScope::new(
        SessionEpoch(1),
        "save-test-mod",
        InstanceGeneration(1),
        TierKind::Gameplay,
    );

    // Populate all three optional mod save sections on actual engine resources:
    // - runtime_forms_v1 via Phase2cBridge
    // - codemod_world_v1 via Phase2c1Bridge
    // - codemod_vehicles_v1 via Phase2dBridge (one valid vehicle + one NaN-pose vehicle)
    let p2c = crate::codemod_p2c::Phase2cBridge::default();
    let rf_id = p2c
        .allocate_runtime_form("save-test-mod", "tin_can", fnv_codemod::phase2c::RuntimeFormKind::Misc)
        .expect("allocate runtime form");
    p2c.apply_actions(&[Phase2cAction::Command(Phase2cCommand::DefineRuntimeForm {
        owner: owner.clone(),
        token: HandleToken::new(10).unwrap(),
        form_id: rf_id,
        spec: RuntimeFormSpec::Misc(MiscDef {
            key: "tin_can".into(),
            clone_from: None,
            name: "Tin Lid".into(),
            model: None,
            value: Some(1),
            weight: Some(0.1),
        }),
    })]);
    world.insert_resource(CodemodDialogueHooks(Arc::new(p2c.clone())));
    world.insert_resource(p2c);

    let p2c1 = crate::codemod_p2c1::Phase2c1Bridge::new();
    p2c1.import_world_section(
        Some(CodemodWorldSection {
            version: CodemodWorldSection::CURRENT_VERSION,
            quests: vec![],
            markers: vec![SavedCodemodMarker {
                mod_id: "save-test-mod".into(),
                marker_key: "camp".into(),
                discovered: true,
            }],
            active_effects: vec![],
        }),
        &BTreeSet::new(),
    );
    world.insert_resource(crate::hooks_impl::world_hooks_from_p2c1(p2c1.clone()));
    world.insert_resource(p2c1);

    let p2d = crate::codemod_p2d::Phase2dBridge::new();
    let veh_spec = |key: &str| VehicleSpec {
        vehicle_key: key.into(),
        name: key.into(),
        asset: "assets/buggy.glb".into(),
        drive_kind: DriveKind::Wheeled,
        mass: 900.0,
        half_extents: [42.0, 84.0, 14.0],
        com_offset: [0.0, 0.0, -8.0],
        wheels: vec![],
        seats: vec![SeatSpec {
            role: SeatRole::Driver,
            local_pos: [-16.0, -6.0, 16.0],
            exit_offset: [-98.0, 0.0, 28.0],
        }],
        trunk_capacity: None,
        tuning: None,
    };
    let good_tok = HandleToken::new(1).unwrap();
    let bad_tok = HandleToken::new(2).unwrap();
    p2d.apply_actions(&[
        Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::DefineVehicle {
                spec: veh_spec("good_buggy"),
            },
        },
        Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::SpawnVehicle {
                token: good_tok,
                vehicle_key: "good_buggy".into(),
                pos: [12.0, 34.0, 56.0],
                rot: [0.0, 0.0, 0.0, 1.0],
            },
        },
        Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::DefineVehicle {
                spec: veh_spec("nan_buggy"),
            },
        },
        Phase2dAction::Command {
            owner,
            command: Phase2dCommand::SpawnVehicle {
                token: bad_tok,
                vehicle_key: "nan_buggy".into(),
                pos: [0.0, 0.0, 0.0],
                rot: [0.0, 0.0, 0.0, 1.0],
            },
        },
    ]);
    p2d.test_set_vehicle_pose(bad_tok, [f32::NAN, 1.0, 2.0], [0.0, 0.0, f32::INFINITY, 1.0]);
    world.insert_resource(CodemodVehicleHooks(Arc::new(p2d.clone())));
    world.insert_resource(p2d);

    // 1. Engine writer (`save_now` -> `build_save_section` + `fnv_save::write`) omits the
    //    non-finite vehicle, preserves valid sibling sections + valid vehicle, and round-trips
    //    through `read_for_load` and `fnv_save::read_body`.
    let plugins = [
        PluginEntry {
            name: "A.esm".into(),
            size: 5,
        },
        PluginEntry {
            name: "B.esm".into(),
            size: 5,
        },
    ];
    let written_path = write_now(&mut world, "engine-writer-valid-and-omitted-nan", &plugins);
    let (_, body_id, order_id) = read_for_load(&written_path, &plugins).unwrap();
    assert!(order_id.is_none());
    assert_eq!(body_id.runtime_forms_v1.as_ref().unwrap().bindings.len(), 1);
    assert_eq!(body_id.codemod_world_v1.as_ref().unwrap().markers.len(), 1);
    let vehicles = &body_id.codemod_vehicles_v1.as_ref().unwrap().vehicles;
    assert_eq!(vehicles.len(), 1);
    assert_eq!(vehicles[0].vehicle_key, "good_buggy");
    assert_eq!(vehicles[0].pos, [12.0, 34.0, 56.0]);

    // 2. Actual save reader (`read_for_load` on both identity and reordered plugin lists, plus
    //    `fnv_save::read_body`) recovers when optional sections contain bad versions or invalid
    //    numbers (`null` pose float from NaN serialization), while preserving base + siblings.
    let saved_file = fnv_save::read(&written_path).unwrap();
    let mut raw_body: serde_json::Value = serde_json::from_slice(&saved_file.body).unwrap();
    raw_body["codemod_vehicles_v1"] = serde_json::json!({
        "version": 1,
        "vehicles": [{
            "mod_id": "save-test-mod",
            "vehicle_key": "nan_buggy",
            "pos": [null, 0.0, 0.0],
            "rot": [0.0, 0.0, 0.0, 1.0]
        }]
    });
    raw_body["codemod_world_v1"] = serde_json::json!({
        "version": 99,
        "markers": []
    });
    let corrupt_opt_path = dir.path().join("corrupt-optional-sections.nvfsave");
    fnv_save::write(
        &corrupt_opt_path,
        &saved_file.header,
        &[],
        &serde_json::to_vec(&raw_body).unwrap(),
        false,
    )
    .unwrap();

    let (_, recovered_id, _) = read_for_load(&corrupt_opt_path, &plugins).unwrap();
    assert!(recovered_id.codemod_vehicles_v1.is_none());
    assert!(recovered_id.codemod_world_v1.is_none());
    assert_eq!(recovered_id.runtime_forms_v1.as_ref().unwrap().bindings.len(), 1);

    let mut reordered = plugins.to_vec();
    reordered.reverse();
    let (_, recovered_reordered, order_reordered) = read_for_load(&corrupt_opt_path, &reordered).unwrap();
    assert!(order_reordered.is_some());
    assert!(recovered_reordered.codemod_vehicles_v1.is_none());
    assert!(recovered_reordered.codemod_world_v1.is_none());
    assert_eq!(recovered_reordered.runtime_forms_v1.as_ref().unwrap().bindings.len(), 1);

    // 3. Mandatory/base corruption remains an error in `read_for_load`.
    let mut bad_base_body = raw_body;
    bad_base_body["engine"]["format"] = serde_json::json!("nvf.engine.state/999");
    let bad_base_path = dir.path().join("corrupt-base.nvfsave");
    fnv_save::write(
        &bad_base_path,
        &saved_file.header,
        &[],
        &serde_json::to_vec(&bad_base_body).unwrap(),
        false,
    )
    .unwrap();
    assert!(read_for_load(&bad_base_path, &plugins).is_err());
    assert!(read_for_load(&bad_base_path, &reordered).is_err());
}

#[test]
fn no_launch_hooks_preserve_saved_codemods_and_warn_on_load_page() {
    let dir = tempfile::tempdir().unwrap();
    // Mirror the real game setup when no code mod is installed or --no-codemods is set:
    // CodemodsPlugin is installed, while no `Launch` resource exists.
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, crate::CodemodsPlugin));
    assert!(!app.world().contains_resource::<crate::codemods::Launch>());
    let hooks = app
        .world()
        .get_resource::<nvf_play::codemod_hooks::CodemodLaunchHooks>()
        .expect("CodemodsPlugin must install no-launch hooks when Launch is absent")
        .clone();
    assert!(!hooks.0.has_launch());
    assert_eq!(hooks.0.package_rows(), 0);
    assert!(hooks.0.settings_rows().is_empty());

    // Build a save containing inactive code-mod storage and header metadata.
    let seed_world = play_world(dir.path());
    let mut header = SaveHeader::new(SaveKind::Manual);
    header.codemods = vec![("unloaded".into(), "2.1.0".into())];
    let game = &seed_world.resource::<ScriptState>().rt.as_ref().unwrap().game;
    let mut body = SaveBody::new(game.snapshot(), EngineSnapshot::new());
    body.codemods.insert("unloaded".into(), inactive_record());
    let first_path = dir.path().join("with-codemod.nvfsave");
    fnv_save::write(
        &first_path,
        &header,
        &[],
        &fnv_game::snapshot_serde::save_body_to_vec(&body).unwrap(),
        false,
    )
    .unwrap();

    // 1. Title-screen load page (`pause.rs:6919`/`7449`) must warn about missing code mods
    //    even with no `Launch` installed.
    let title_warnings = hooks.0.load_menu_warnings(None, &header);
    assert!(
        title_warnings.iter().any(|w| w.contains("unloaded")),
        "expected missing code-mod warning on title load page without Launch, got: {title_warnings:?}"
    );

    // 2. Loading through `CodemodLaunchHooks::start_session` (`script.rs:3648` path) must keep
    //    parked records and header versions alive so re-saving (`save.rs:935`) writes them back.
    let (loaded_header, loaded_body, _) = read_for_load(&first_path, &[]).unwrap();
    let nvf_play::script::PendingGame(snap, path, saved) = PendingLoad {
        path: first_path.clone(),
        body: loaded_body,
        code_mod_versions: loaded_header.codemods.clone(),
        order: None,
    }
    .into_pending_game();

    let mut world = play_world(dir.path());
    world.resource_scope(|world, mut sim: Mut<SimState>| {
        let mut script = world.resource_mut::<ScriptState>();
        let rt = script.rt.as_mut().unwrap();
        rt.restore_save(&mut sim, *snap).unwrap();
        nvf_play::script::with_world(rt, &mut sim, |rt| {
            rt.codemods = hooks.0.start_session(saved, &mut rt.game);
            nvf_play::script::run_restored_hooks_for_test(rt, path);
        });
    });
    assert!(
        world.resource::<ScriptState>().rt.as_ref().unwrap().codemods.is_some(),
        "saved code-mod records must park a session when Launch is absent"
    );

    // In-game load page must also warn while the parked session has no active host.
    let ingame_warnings = hooks
        .0
        .load_menu_warnings(Some(world.resource::<ScriptState>()), &loaded_header);
    assert!(
        ingame_warnings.iter().any(|w| w.contains("unloaded")),
        "expected missing code-mod warning in-game without Launch, got: {ingame_warnings:?}"
    );

    // Re-saving must preserve both the parked storage record and the header's code-mod list.
    let second_path = write_now(&mut world, "resaved-no-launch", &[]);
    let (resaved_header, resaved_body, _) = read_for_load(&second_path, &[]).unwrap();
    assert_eq!(resaved_header.codemods, vec![("unloaded".into(), "2.1.0".into())]);
    assert_eq!(resaved_body.codemods.get("unloaded"), Some(&inactive_record()));

    // 3. Negative control: starting with no Launch and no saved code mods stays `None`.
    let mut clean_world = play_world(dir.path());
    let mut clean_script = clean_world.resource_mut::<ScriptState>();
    let rt = clean_script.rt.as_mut().unwrap();
    assert!(hooks.0.start_session(Saved::default(), &mut rt.game).is_none());
}
