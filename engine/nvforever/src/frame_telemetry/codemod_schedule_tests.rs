use super::{finish_for_exit, FrameTelemetryPlugin};
use bevy::{diagnostic::FrameCount, prelude::*};
use fnv_install::EngineHome;
use fnv_save::SaveKind;
use nvf_play::{
    codemods::Launch,
    save::{read_for_load, SaveConfig, SavePlugin, SaveRequest},
    script::fixtures::insert_codemod_save_fixture,
};
use serde_json::Value;
use std::{fs, path::Path, process::Command, sync::Arc};

const OWNED_HOME: &str = "NVF_CODEMOD_TELEMETRY_TEST_HOME";
const MOD_ID: &str = "telemetry-save";
const SAVE: &str = "telemetry-schedule";

#[test]
fn before_save_codemod_time_is_collected_on_the_save_frame() {
    // Isolate the real plugin's environment configuration and output paths.
    if let Some(home) = std::env::var_os(OWNED_HOME) {
        run_schedule(Path::new(&home));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::before_save_codemod_time_is_collected_on_the_save_frame"),
        ])
        .env(OWNED_HOME, &home)
        .env("NVFOREVER_HOME", &home)
        .env("NVF_PLAY_TEST_FRAME_TELEMETRY", "60")
        .env("NVF_PLAY_TEST_FRAME_TELEMETRY_GPU", "0")
        .env_remove("NVF_PLAY_TEST_FRAME_TELEMETRY_RUN_ID")
        .env_remove("NVF_PLAY_TEST_FRAME_TELEMETRY_SCENARIO_ID")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "save schedule child failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    // An invocation that selected no tests would also exit successfully.
    assert!(home.join("saves").join(format!("{SAVE}.nvfsave")).is_file());
}

fn run_schedule(home: &Path) {
    let data = home.parent().unwrap().join("staged-game/Data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("FalloutNV.esm"), []).unwrap();
    let home = EngineHome::new(home);
    fs::create_dir_all(home.saves()).unwrap();
    let guest = home.root.join("guest");
    fs::create_dir(&guest).unwrap();
    fs::write(
        guest.join("codemod.toml"),
        r#"id = "telemetry-save"
name = "Telemetry Save"
version = "0.1.0"
api = "0.1"
runtime = "script-host"
scripts = ["main.lua"]
authors = ["Fixture"]
license = "MIT"
description = "Records a marker only during BeforeSave."
permissions = ["events", "save"]
function-prefix = "TelemetrySave_"
"#,
    )
    .unwrap();
    fs::write(
        guest.join("main.lua"),
        r#"
function on_init()
    events.subscribe("before-save")
end
function on_event(kind)
    assert(kind == "before-save")
    storage.set("before-save", "ran")
end
"#,
    )
    .unwrap();
    let launch = Launch::discover(
        Some(&home),
        Arc::new(fnv_vfs::Vfs::open(&data, &[]).unwrap()),
        &[],
        Some(&guest),
    )
    .unwrap();

    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::log::LogPlugin::default(),
        FrameTelemetryPlugin(data),
        SavePlugin,
    ));
    let path = app.world().resource::<SaveConfig>().path_of(SAVE).unwrap();
    assert!(path.starts_with(home.saves()));
    insert_codemod_save_fixture(&mut app, &launch);
    app.update();
    let save_frame = app.world().resource::<FrameCount>().0;
    app.world_mut().write_message(SaveRequest {
        name: SAVE.into(),
        kind: SaveKind::Manual,
    });
    app.update();
    app.world_mut().write_message(AppExit::Success);
    app.update();
    finish_for_exit(app.world_mut());

    let (_, body, _) = read_for_load(&path, &[]).unwrap();
    assert_eq!(body.codemods[MOD_ID].storage["before-save"], b"ran");
    let capture_path = fs::read_dir(home.logs())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let capture = fs::read_to_string(capture_path).unwrap();
    let frames: Vec<Value> = capture
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["type"] == "frame")
        .collect();
    assert_eq!(frames.len(), 3, "{capture}");
    for (frame, expected) in frames.iter().zip(save_frame - 1..=save_frame + 1) {
        assert_eq!(frame["main_frame"], expected, "{frame}");
        if expected == save_frame {
            assert!(
                frame["codemod_ns"][MOD_ID]
                    .as_u64()
                    .is_some_and(|ns| ns > 0),
                "{frame}"
            );
        } else {
            assert_eq!(frame["codemod_ns"][MOD_ID], 0, "{frame}");
        }
    }
}
