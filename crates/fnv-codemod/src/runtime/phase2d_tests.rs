//! Code-mod API 0.2 Phase 2D 3-way parity tests (`Rust == Luau == QuickJS`):
//! `vehicles` (`vehicles.control`), `events-v02::vehicle-impact`, permission
//! denials, and owner retirement on unload.

use super::{gameplay_tests::WorldFixture, tests::host, *};
use crate::modifiers::OwnerScope;
use crate::owned_handles::HandleToken;
use crate::phase2b::EventV02;
use crate::phase2d::{Phase2dAction, Phase2dCommand, Phase2dHost, VehicleState};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

const P2D_WASM: &[u8] =
    include_bytes!("../../tests/fixtures/rust-sdk-v02-p2d/p2d_fixture.wasm");
const P2D_LUAU: &str = include_str!("../../tests/fixtures/rust-sdk-v02-p2d/p2d.luau");
const P2D_JS: &str = include_str!("../../tests/fixtures/rust-sdk-v02-p2d/p2d.js");
const ID: &str = "p2d-parity";

#[derive(Default)]
struct RecordingPhase2dHost {
    actions: Mutex<Vec<Phase2dAction>>,
}

impl RecordingPhase2dHost {
    fn snapshot(&self) -> Vec<Phase2dAction> {
        self.actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Phase2dHost for RecordingPhase2dHost {
    fn apply_actions(&self, actions: &[Phase2dAction]) {
        self.actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(actions.iter().cloned());
    }

    fn get_vehicle_state(
        &self,
        _owner: &OwnerScope,
        _token: HandleToken,
    ) -> Result<VehicleState, String> {
        Ok(VehicleState {
            pos: [100.0, 200.0, 50.0],
            rpm: 1200.0,
            speed_kmh: 18.0,
            ..VehicleState::default()
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum Guest {
    Rust,
    Luau,
    Js,
}

fn p2d_package(dir: &Path, id: &str, guest: Guest, permissions: &str) -> Package {
    let runtime = match guest {
        Guest::Rust => {
            fs::write(dir.join("mod.wasm"), P2D_WASM).unwrap();
            "component = \"mod.wasm\"".to_owned()
        }
        Guest::Luau => {
            fs::write(dir.join("main.luau"), P2D_LUAU).unwrap();
            "runtime = \"luau\"\nscripts = [\"main.luau\"]".to_owned()
        }
        Guest::Js => {
            fs::write(dir.join("main.js"), P2D_JS).unwrap();
            "runtime = \"js\"\nscripts = [\"main.js\"]".to_owned()
        }
    };
    fs::write(
        dir.join("codemod.toml"),
        format!(
            r#"id = "{id}"
name = "Phase 2D parity"
version = "1.0.0"
api = "0.2"
{runtime}
authors = ["Test"]
license = "MIT"
description = "Phase 2D 3-way parity fixture"
permissions = [{permissions}]
function-prefix = "P2d_"
"#
        ),
    )
    .unwrap();
    Package::open(dir).unwrap()
}

fn normalize_commands(actions: &[Phase2dAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            Phase2dAction::Command { command, .. } => Some(match command {
                Phase2dCommand::DefineVehicle { spec } => {
                    format!(
                        "define:{}:{}:{:?}:{}:{}",
                        spec.vehicle_key,
                        spec.asset,
                        spec.drive_kind,
                        spec.wheels.len(),
                        spec.seats.len()
                    )
                }
                Phase2dCommand::SpawnVehicle { vehicle_key, pos, .. } => {
                    format!("spawn:{}:{:.0},{:.0},{:.0}", vehicle_key, pos[0], pos[1], pos[2])
                }
                Phase2dCommand::SetControls { controls, .. } => {
                    format!(
                        "controls:{:.2},{:.2},{:.2},{}",
                        controls.throttle, controls.steer, controls.brake, controls.handbrake
                    )
                }
                Phase2dCommand::ApplyForce { force, .. } => {
                    format!("force:{:.0},{:.0},{:.0}", force[0], force[1], force[2])
                }
                Phase2dCommand::ApplyTorque { torque, .. } => {
                    format!("torque:{:.0},{:.0},{:.0}", torque[0], torque[1], torque[2])
                }
                Phase2dCommand::SetPartTransform { part_name, local_pos, .. } => {
                    format!("part:{}:{:.0},{:.0},{:.0}", part_name, local_pos[0], local_pos[1], local_pos[2])
                }
                Phase2dCommand::MountActor { seat_index, actor, .. } => {
                    format!("mount:{seat_index}:{actor}")
                }
                Phase2dCommand::DismountActor { actor, .. } => {
                    format!("dismount:{actor}")
                }
                Phase2dCommand::OpenVehicleTrunk { .. } => "trunk".to_owned(),
            }),
            Phase2dAction::Scope(ScopeEvent::OwnerRetired { .. }) => Some("owner-retired".to_owned()),
            _ => None,
        })
        .collect()
}

fn run_guest(guest: Guest) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let pkg = p2d_package(dir.path(), ID, guest, r#""vehicles.control", "events""#);
    let world = WorldFixture::new();
    let mut h = host();
    let rec = Arc::new(RecordingPhase2dHost::default());
    h.set_phase2d_host(Arc::clone(&rec) as Arc<dyn Phase2dHost>).unwrap();
    let mut game = world.game();
    h.load_package_in_game(&pkg, dir.path(), None, &mut game).unwrap();
    h.dispatch_event_v02(
        Some(&mut game),
        EventV02::VehicleImpact {
            owner_mod_id: Some(ID.to_owned()),
            handle_token: 1,
            hit_ref: Some(99),
            impulse: 640.0,
            point: [10.0, 20.0, 30.0],
            normal: [0.0, -1.0, 0.0],
        },
    );
    let _ = h.unload_in_game(ID, &mut game);
    normalize_commands(&rec.snapshot())
}

#[test]
fn phase2d_three_way_rust_luau_js_parity() {
    let rust = run_guest(Guest::Rust);
    let luau = run_guest(Guest::Luau);
    let js = run_guest(Guest::Js);
    assert_eq!(rust, luau, "Rust vs Luau Phase 2D traces diverged");
    assert_eq!(rust, js, "Rust vs QuickJS Phase 2D traces diverged");
    assert_eq!(
        rust,
        vec![
            "define:desert-buggy:assets/buggy.glb:Wheeled:4:2",
            "spawn:desert-buggy:100,200,50",
            "controls:0.80,-0.25,0.00,false",
            "force:0,5000,0",
            "torque:0,0,200",
            "part:wheel_fl:0,0,2",
            "mount:0:20",
            "trunk",
            "dismount:20",
            "controls:0.00,0.00,1.00,true",
            "owner-retired",
        ]
    );
}

#[test]
fn phase2d_permission_denied_without_vehicles_control() {
    for guest in [Guest::Luau, Guest::Js] {
        let dir = tempfile::tempdir().unwrap();
        let pkg = p2d_package(dir.path(), ID, guest, r#""events""#);
        let world = WorldFixture::new();
        let mut h = host();
        let rec = Arc::new(RecordingPhase2dHost::default());
        h.set_phase2d_host(Arc::clone(&rec) as Arc<dyn Phase2dHost>).unwrap();
        let mut game = world.game();
        let res = h.load_package_in_game(&pkg, dir.path(), None, &mut game);
        assert!(
            res.is_err(),
            "expected permission denial without vehicles.control for {guest:?}"
        );
    }
}

#[test]
fn phase2d_api_01_non_leak_luau_and_js() {
    for (runtime, file, src) in [
        (
            "luau",
            "main.luau",
            "function on_init()\n  assert(vehicles == nil, 'vehicles leaked into api 0.1')\nend\n",
        ),
        (
            "js",
            "main.js",
            "function onInit() {\n  if (nvforever.vehicles !== undefined) throw new Error('vehicles leaked into api 0.1');\n}\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(file), src).unwrap();
        fs::write(
            dir.path().join("codemod.toml"),
            format!(
                r#"id = "p2d-v01-nonleak"
name = "Phase 2D v0.1 non-leak"
version = "1.0.0"
api = "0.1"
runtime = "{runtime}"
scripts = ["{file}"]
authors = ["Test"]
license = "MIT"
description = "Ensures vehicles API is absent under api = 0.1"
permissions = []
function-prefix = "P2d_"
"#
            ),
        )
        .unwrap();
        let pkg = Package::open(dir.path()).unwrap();
        let world = WorldFixture::new();
        let mut h = host();
        let mut game = world.game();
        h.load_package_in_game(&pkg, dir.path(), None, &mut game)
            .unwrap_or_else(|e| panic!("api 0.1 {runtime} non-leak failed: {e:#}"));
    }
}
