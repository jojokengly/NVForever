//! Code-mod API 0.2: version selection, preflight, `mod-scope`, retirement,
//! and Rust-vs-Lua parity.
use super::{
    gameplay_tests::WorldFixture,
    tests::{fixture, host, MANIFEST},
    v02::mod_scope,
    *,
};
use crate::modifiers::{BlendMode, Layer, LayerName, LayerRow};
use crate::owned_handles::{HandleKind, HandleToken, OwnedResource};
use fnv_game::functions::Ctx;
use fnv_sim::FormId;
use std::fs;
use std::path::Path;

const SCOPE_WASM: &[u8] = include_bytes!("../../tests/fixtures/rust-sdk-v02/scope_fixture.wasm");
const SCOPE_LUA: &str = include_str!("../../tests/fixtures/rust-sdk-v02/scope.lua");
const ID: &str = "scope-parity";

fn manifest_v02() -> Manifest {
    Manifest::parse(&MANIFEST.replace("api = \"0.1\"", "api = \"0.2\"")).unwrap()
}

fn with_permissions(manifest: &str, permissions: &str) -> String {
    format!("{manifest}\npermissions = [{permissions}]")
}

fn import(name: &str) -> String {
    format!(r#"(import "{name}" (instance))"#)
}

#[test]
fn wit_roots_keep_frozen_01_copies_identical() {
    let frozen = include_str!("../../../../schemas/codemod/wit/world.wit");
    for copy in [
        include_str!("../../../../schemas/codemod/wit-v02/deps/api-0.1.0/world.wit"),
        include_str!("../../../nvforever-codemod/wit/world.wit"),
        include_str!("../../../nvforever-codemod/wit-v02/deps/api-0.1.0/world.wit"),
    ] {
        assert!(copy.lines().eq(frozen.lines()));
    }
    let v02 = include_str!("../../../../schemas/codemod/wit-v02/world.wit");
    assert!(include_str!("../../../nvforever-codemod/wit-v02/world.wit")
        .lines()
        .eq(v02.lines()));
    assert!(v02.contains("package nvforever:api@0.2.0;"));
    assert!(frozen.contains("package nvforever:api@0.1.0;"));
}

#[test]
fn manifest_api_version_gates_capability_tokens() {
    let v01 = Manifest::parse(&with_permissions(MANIFEST, "\"game.read\", \"visual.world\"")).unwrap();
    assert_eq!(v01.api_version().unwrap(), ApiVersion::V01);
    let error = Manifest::parse(&with_permissions(MANIFEST, "\"vfx.draw\"")).unwrap_err();
    assert!(error.to_string().contains("requires api = \"0.2\""), "{error}");

    let all = crate::capabilities::tokens(ApiVersion::V02)
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let v02 = Manifest::parse(&with_permissions(
        &MANIFEST.replace("api = \"0.1\"", "api = \"0.2\""),
        &all,
    ))
    .unwrap();
    assert_eq!(v02.api_version().unwrap(), ApiVersion::V02);
    assert_eq!(v02.permissions.len(), 21);
    assert_eq!(v02.api, "0.2");

    for api in ["0.3", "1.0", "0.2.0", ""] {
        let error = Manifest::parse(&MANIFEST.replace("api = \"0.1\"", &format!("api = \"{api}\"")))
            .unwrap_err();
        assert!(error.to_string().contains("unsupported code-mod API"), "{api}: {error}");
    }
    let script = r#"
id = "lua-two"
name = "Lua two"
version = "1.0.0"
api = "0.2"
runtime = "script-host"
scripts = ["main.lua"]
authors = ["Test"]
license = "MIT"
description = "Lua 0.2"
permissions = ["audio.play"]
function-prefix = "LuaTwo_"
"#;
    assert_eq!(Manifest::parse(script).unwrap().api_version().unwrap(), ApiVersion::V02);
    assert!(Manifest::parse(&script.replace("api = \"0.2\"", "api = \"0.1\"")).is_err());
    assert_eq!(crate::API_VERSION, "0.1");
    assert_eq!(crate::API_VERSIONS, ["0.1", "0.2"]);
}

#[test]
fn preflight_keeps_01_strict_and_admits_02_imports_only_for_02_manifests() {
    let v01 = Manifest::parse(MANIFEST).unwrap();
    let v02 = manifest_v02();
    let scope = fixture(&import("nvforever:api/mod-scope@0.2.0"), "", "", "", "");
    let error = host().load(&v01, &scope).unwrap_err();
    assert!(format!("{error:#}").contains("requires api = \"0.2\""), "{error:#}");
    let mut loaded = host();
    loaded.load(&v02, &scope).unwrap();
    assert!(loaded.gameplay_active("hello"));

    let types = fixture(&import("nvforever:api/modifier-types@0.2.0"), "", "", "", "");
    assert!(host().load(&v01, &types).is_err());
    host().load(&v02, &types).unwrap();

    for (name, message) in [
        ("nvforever:api/forms@0.2.0", "unavailable in code-mod API 0.2"),
        ("nvforever:api/mod-scope@0.3.0", "incompatible with code-mod API 0.2"),
        ("nvforever:api/mod-scope@0.2.0-rc1", "incompatible with code-mod API 0.2"),
        ("nvforever:api/weather@0.2.0", "unavailable in code-mod API 0.2"),
    ] {
        let error = host().load(&v02, &fixture(&import(name), "", "", "", "")).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{name}: {error:#}");
    }

    // Inherited 0.1 interfaces keep their 0.1 permission checks in 0.2.
    let storage = fixture(&import("nvforever:api/storage@0.1.0"), "", "", "", "");
    let error = host().load(&v02, &storage).unwrap_err();
    assert!(format!("{error:#}").contains("interface storage requires permission save"));
    let granted = Manifest::parse(&with_permissions(
        &MANIFEST.replace("api = \"0.1\"", "api = \"0.2\""),
        "\"save\"",
    ))
    .unwrap();
    host().load(&granted, &storage).unwrap();
}

#[test]
fn legacy_void_storage_remove_shim_stays_on_the_01_path() {
    let wasm = wat::parse_str(
        r#"
        (component
          (import "nvforever:api/storage@0.1.0" (instance $storage
            (export "remove" (func (param "key" string)))))
          (core module $mem (memory (export "memory") 1))
          (core instance $abi (instantiate $mem))
          (alias core export $abi "memory" (core memory $memory))
          (core func $lower (canon lower (func $storage "remove") (memory $memory)))
          (core module $guest
            (import "abi" "memory" (memory 1))
            (import "abi" "remove" (func $remove (param i32 i32)))
            (func (export "init") (result i32) i32.const 0)
            (func (export "shutdown")))
          (core instance $host (export "memory" (memory $memory)) (export "remove" (func $lower)))
          (core instance $guest-inst (instantiate $guest (with "abi" (instance $host))))
          (func (export "init") (result (result (error string)))
            (canon lift (core func $guest-inst "init") (memory $memory)))
          (func (export "on-shutdown") (canon lift (core func $guest-inst "shutdown"))))
    "#,
    )
    .unwrap();
    let v01 = Manifest::parse(&with_permissions(MANIFEST, "\"save\"")).unwrap();
    host().load(&v01, &wasm).unwrap();
    let v02 = Manifest::parse(&with_permissions(
        &MANIFEST.replace("api = \"0.1\"", "api = \"0.2\""),
        "\"save\"",
    ))
    .unwrap();
    let error = host().load(&v02, &wasm).unwrap_err();
    assert!(format!("{error:#}").contains("link component imports"), "{error:#}");
}

#[test]
fn api_version_import_reports_the_manifest_spelling() {
    let wasm = fixture("", "", "", "", "");
    for (manifest, expected) in [(Manifest::parse(MANIFEST).unwrap(), "0.1"), (manifest_v02(), "0.2")] {
        let mut host = host();
        host.load(&manifest, &wasm).unwrap();
        let data = host.mods[0].gameplay.as_mut().unwrap().store.data_mut();
        assert_eq!(codemod::Host::api_version(data), expected);
    }
}

fn seed_layers(host: &mut Host, id: &str, tier: TierKind, rows: &[(&str, &str)]) {
    let rows = rows
        .iter()
        .map(|(target, name)| LayerRow {
            target: (*target).to_owned(),
            name: LayerName::new(name).unwrap(),
            layer: Layer {
                priority: 0,
                weight: 1.0,
                mode: BlendMode::Add,
                value: 1.0,
            },
        })
        .collect();
    host.scope_upsert_layers(id, tier, rows).unwrap();
}

fn seed_handle(
    host: &mut Host,
    id: &str,
    tier: TierKind,
    kind: HandleKind,
    depends_on: &[u64],
) -> HandleToken {
    let deps = depends_on.iter().map(|t| HandleToken::new(*t).unwrap()).collect();
    let next = host.with_scope(|s| s.handles().len()) as u64;
    host.scope_insert_handle(id, tier, OwnedResource::new(kind, 100 + next), deps)
        .unwrap()
}

#[test]
fn mod_scope_imports_map_errors_and_reject_hook_stage() {
    let mut host = host();
    host.load(&manifest_v02(), &fixture("", "", "", "", "")).unwrap();
    seed_layers(&mut host, "hello", TierKind::Gameplay, &[("fog", "storm")]);
    let light = seed_handle(&mut host, "hello", TierKind::Gameplay, HandleKind::Light, &[]);
    let data = host.mods[0].gameplay.as_mut().unwrap().store.data_mut();
    let invalid = mod_scope::Host::clear_layer(data, "has space".into()).unwrap_err();
    assert_eq!(invalid.code, ErrorCode::InvalidArg);
    for (token, kind) in [
        (0, v02::modifier_types::HandleKind::Light),
        (light.get(), v02::modifier_types::HandleKind::Beam),
        (light.get() + 1, v02::modifier_types::HandleKind::Light),
    ] {
        let error = mod_scope::Host::release_handle(
            data,
            v02::modifier_types::OwnedHandle { token, kind },
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::NotFound);
    }
    data.in_hook = true;
    assert_eq!(
        mod_scope::Host::clear_layer(data, "storm".into()).unwrap_err().code,
        ErrorCode::WrongStage
    );
    data.in_hook = false;
    assert!(mod_scope::Host::clear_layer(data, "storm".into()).unwrap());
    assert!(!mod_scope::Host::clear_layer(data, "storm".into()).unwrap());
    mod_scope::Host::release_handle(
        data,
        v02::modifier_types::OwnedHandle {
            token: light.get(),
            kind: v02::modifier_types::HandleKind::Light,
        },
    )
    .unwrap();
    assert!(host.with_scope(|s| s.handles().is_empty() && s.layers().is_empty()));
}

#[derive(Clone, Copy, Debug)]
enum Guest {
    Rust,
    Lua,
}

fn scope_package(dir: &Path, guest: Guest) -> Package {
    let runtime = match guest {
        Guest::Rust => {
            fs::write(dir.join("mod.wasm"), SCOPE_WASM).unwrap();
            "component = \"mod.wasm\"".to_owned()
        }
        Guest::Lua => {
            fs::write(dir.join("main.lua"), SCOPE_LUA).unwrap();
            "runtime = \"script-host\"\nscripts = [\"main.lua\"]".to_owned()
        }
    };
    fs::write(
        dir.join("codemod.toml"),
        format!(
            r#"id = "{ID}"
name = "Scope parity"
version = "1.0.0"
api = "0.2"
{runtime}
authors = ["Test"]
license = "MIT"
description = "mod-scope parity fixture"
permissions = ["script.functions"]
function-prefix = "Scope_"
"#
        ),
    )
    .unwrap();
    Package::open(dir).unwrap()
}

fn ctx() -> Ctx {
    Ctx {
        unit: "scope parity".into(),
        opcode: 0,
        on: Some(FormId(0x14)),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    }
}

fn owner(generation: u64) -> OwnerScope {
    OwnerScope::new(
        SessionEpoch::FIRST,
        ID,
        InstanceGeneration(generation),
        TierKind::Gameplay,
    )
}

fn token(raw: u64) -> HandleToken {
    HandleToken::new(raw).unwrap()
}

/// Runs one fixed scenario and returns the committed scope trace plus every
/// guest-visible result.
fn scope_scenario(guest: Guest) -> (Vec<ScopeEvent>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let package = scope_package(dir.path(), guest);
    let world = WorldFixture::combat();
    let mut game = world.game();
    let recorder = RecordingScopeAdapter::default();
    let mut host = host();
    host.set_scope_adapter(Box::new(recorder.clone())).unwrap();
    host.load_package_in_game(&package, dir.path(), None, &mut game)
        .unwrap_or_else(|e| panic!("{guest:?}: {e:#}"));
    let gameplay = TierKind::Gameplay;
    seed_layers(
        &mut host,
        ID,
        gameplay,
        &[("fog.start", "storm"), ("fog.end", "storm"), ("wind.speed", "calm")],
    );
    seed_handle(&mut host, ID, gameplay, HandleKind::Light, &[]); // 1
    seed_handle(&mut host, ID, gameplay, HandleKind::Beam, &[1]); // 2
    seed_handle(&mut host, ID, gameplay, HandleKind::Sound, &[]); // 3

    let clear = |name: &str| ("Scope_Clear", vec![XVal::Str(name.into())]);
    let release = |token: f64, kind: &str| {
        (
            "Scope_Release",
            vec![XVal::Num(token), XVal::Str(kind.into())],
        )
    };
    let mut results = Vec::new();
    for (function, args) in [
        clear("storm"),
        clear("storm"),
        clear("bad name"),
        release(3.0, "sound"),
        release(3.0, "sound"),
        release(1.0, "beam"),
        release(99.0, "light"),
        release(1.0, "light"),
    ] {
        let value = host.call_function(&mut game, function, &ctx(), args);
        results.push(match value {
            Ok(XVal::Str(text)) => text,
            other => panic!("{guest:?} {function}: {other:?}"),
        });
    }

    // Hot reload retires generation 1, including resources it still holds.
    seed_handle(&mut host, ID, gameplay, HandleKind::Vehicle, &[]); // 4
    host.reload_in_game(&package, &mut game).unwrap();
    assert_eq!(host.scope_owner(ID, gameplay), Some(owner(2)));

    // A gameplay trap retires generation 2 after rolling back its call.
    seed_layers(&mut host, ID, gameplay, &[("camera.fov", "zoom")]);
    seed_handle(&mut host, ID, gameplay, HandleKind::Tether, &[]); // 5
    seed_handle(&mut host, ID, gameplay, HandleKind::Rope, &[5]); // 6
    let trapped = host.call_function(&mut game, "Scope_Trap", &ctx(), Vec::new());
    results.push(format!("trap:{}", trapped.is_err()));
    assert!(!host.gameplay_active(ID));
    assert_eq!(host.scope_owner(ID, gameplay), None);

    // Reload after the fault, then unload explicitly.
    host.reload_in_game(&package, &mut game).unwrap();
    seed_layers(&mut host, ID, gameplay, &[("music.volume", "duck")]);
    seed_handle(&mut host, ID, gameplay, HandleKind::DialogueTree, &[]); // 7
    assert!(host.unload_in_game(ID, &mut game).unwrap());
    assert!(!host.unload_in_game(ID, &mut game).unwrap());
    assert!(!host.gameplay_active(ID));
    assert!(host.with_scope(|s| s.handles().is_empty() && s.layers().is_empty()));
    (recorder.take(), results)
}

#[test]
fn rust_and_lua_v02_guests_produce_identical_mod_scope_traces() {
    let (rust_events, rust_results) = scope_scenario(Guest::Rust);
    let (lua_events, lua_results) = scope_scenario(Guest::Lua);
    assert_eq!(rust_results, lua_results);
    assert_eq!(rust_events, lua_events);

    assert_eq!(
        rust_results,
        [
            "ok:true",
            "ok:false",
            "err:invalid-arg:layer names are 1 to 64 bytes of [A-Za-z0-9_.:-]",
            "ok",
            "err:not-found:sound handle 3 is not owned by this mod",
            "err:not-found:beam handle 1 is not owned by this mod",
            "err:not-found:light handle 99 is not owned by this mod",
            "ok",
            "trap:true",
        ]
    );
    let resource = |kind, token: u64| OwnedResource::new(kind, 100 + token - 1);
    assert_eq!(
        rust_events,
        [
            ScopeEvent::LayersCleared {
                owner: owner(1),
                name: LayerName::new("storm").unwrap(),
                targets: vec!["fog.end".into(), "fog.start".into()],
            },
            ScopeEvent::HandlesReleased {
                owner: owner(1),
                released: vec![(token(3), resource(HandleKind::Sound, 3))],
            },
            ScopeEvent::HandlesReleased {
                owner: owner(1),
                released: vec![
                    (token(2), resource(HandleKind::Beam, 2)),
                    (token(1), resource(HandleKind::Light, 1)),
                ],
            },
            ScopeEvent::OwnerRetired {
                owner: owner(1),
                reason: RetireReason::Reload,
                targets: vec!["wind.speed".into()],
                released: vec![(token(4), OwnedResource::new(HandleKind::Vehicle, 100))],
            },
            ScopeEvent::OwnerRetired {
                owner: owner(2),
                reason: RetireReason::GameplayTrap,
                targets: vec!["camera.fov".into()],
                released: vec![
                    (token(6), OwnedResource::new(HandleKind::Rope, 101)),
                    (token(5), OwnedResource::new(HandleKind::Tether, 100)),
                ],
            },
            ScopeEvent::OwnerRetired {
                owner: owner(3),
                reason: RetireReason::Unload,
                targets: vec!["music.volume".into()],
                released: vec![(token(7), OwnedResource::new(HandleKind::DialogueTree, 100))],
            },
        ]
    );
}

#[test]
fn rust_v02_fixture_preflights_with_its_02_imports() {
    let dir = tempfile::tempdir().unwrap();
    let package = scope_package(dir.path(), Guest::Rust);
    let info = host().check(&package).unwrap();
    assert!(info.imports.iter().any(|i| i == "nvforever:api/mod-scope@0.2.0"));
    assert!(info.exports.iter().any(|e| e == "call-function"));
    // The same component is refused under an 0.1 manifest before it runs.
    let manifest = fs::read_to_string(dir.path().join("codemod.toml"))
        .unwrap()
        .replace("api = \"0.2\"", "api = \"0.1\"");
    fs::write(dir.path().join("codemod.toml"), manifest).unwrap();
    let error = host().check(&Package::open(dir.path()).unwrap()).unwrap_err();
    assert!(format!("{error:#}").contains("requires api = \"0.2\""), "{error:#}");
}

#[test]
fn bundled_lua_hosts_are_selected_by_api_version() {
    assert_eq!(
        script_host::bundled(ApiVersion::V01),
        include_bytes!("../../assets/script_host.wasm")
    );
    assert_ne!(script_host::bundled(ApiVersion::V01), script_host::bundled(ApiVersion::V02));
    let world = WorldFixture::combat();
    let mut game = world.game();
    for (api, probe) in [
        ("0.1", "assert(mod_scope == nil, 'v01 has no mod_scope')"),
        ("0.2", "assert(type(mod_scope.clear_layer) == 'function')"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("codemod.toml"),
            format!(
                "id = \"lua-pick\"\nname = \"Lua\"\nversion = \"1.0.0\"\napi = \"{api}\"\n\
                 runtime = \"script-host\"\nscripts = [\"main.lua\"]\nauthors = [\"T\"]\n\
                 license = \"MIT\"\ndescription = \"d\"\nfunction-prefix = \"Lua_\"\n"
            ),
        )
        .unwrap();
        fs::write(dir.path().join("main.lua"), format!("function on_init() {probe} end")).unwrap();
        let package = Package::open(dir.path()).unwrap();
        let info = host().check(&package).unwrap();
        assert_eq!(
            info.imports.iter().any(|i| i.ends_with("@0.2.0")),
            api == "0.2",
            "{api}: {:?}",
            info.imports
        );
        let mut host = host();
        host.load_package_in_game(&package, dir.path(), None, &mut game)
            .unwrap_or_else(|e| panic!("{api}: {e:#}"));
        let data = host.mods[0].gameplay.as_mut().unwrap().store.data_mut();
        assert_eq!(codemod::Host::api_version(data), api);
    }
}

fn retired(events: &[ScopeEvent]) -> Vec<(TierKind, u64, RetireReason, usize)> {
    events
        .iter()
        .filter_map(|event| match event {
            ScopeEvent::OwnerRetired {
                owner,
                reason,
                released,
                ..
            } => Some((owner.tier, owner.generation.0, *reason, released.len())),
            _ => None,
        })
        .collect()
}

fn recording_host() -> (Host, RecordingScopeAdapter) {
    let recorder = RecordingScopeAdapter::default();
    let mut host = host();
    host.set_scope_adapter(Box::new(recorder.clone())).unwrap();
    (host, recorder)
}

#[test]
fn visual_fault_retires_only_the_visual_scope() {
    let (mut host, recorder) = recording_host();
    let manifest = super::tests::visual_manifest("hello");
    host.load(&manifest, &fixture("", "", "", "", "unreachable")).unwrap();
    seed_handle(&mut host, "hello", TierKind::Visual, HandleKind::Light, &[]);
    seed_handle(&mut host, "hello", TierKind::Gameplay, HandleKind::Sound, &[]);
    host.visual_frame_with_clock(0.016, Duration::from_millis(2), || Duration::ZERO);
    assert!(!host.visual_active("hello"));
    assert!(host.gameplay_active("hello"));
    assert_eq!(
        retired(&recorder.take()),
        [(TierKind::Visual, 1, RetireReason::VisualFault, 1)]
    );
    host.shutdown();
    assert_eq!(
        retired(&recorder.take()),
        [(TierKind::Gameplay, 1, RetireReason::Shutdown, 1)]
    );
}

#[test]
fn visual_eviction_retires_the_visual_scope_and_gameplay_trap_retires_both() {
    let (mut host, recorder) = recording_host();
    let manifest = Manifest::parse(&format!(
        "{MANIFEST}\npermissions = [\"visual.bones\"]\n[limits]\nmemory-mb = 1"
    ))
    .unwrap();
    let wasm = fixture(
        "",
        "",
        "i32.const 5 memory.grow drop",
        "i32.const 10 memory.grow drop",
        "",
    );
    host.load(&manifest, &wasm).unwrap();
    seed_handle(&mut host, "hello", TierKind::Visual, HandleKind::Decal, &[]);
    host.config_changed("hello", "x").unwrap();
    assert!(!host.visual_active("hello"));
    assert_eq!(
        retired(&recorder.take()),
        [(TierKind::Visual, 1, RetireReason::VisualEviction, 1)]
    );

    let (mut host, recorder) = recording_host();
    host.load(
        &super::tests::visual_manifest("hello"),
        &fixture("", "", "", "unreachable", ""),
    )
    .unwrap();
    seed_handle(&mut host, "hello", TierKind::Visual, HandleKind::Light, &[]);
    seed_handle(&mut host, "hello", TierKind::Gameplay, HandleKind::Sound, &[]);
    assert!(host.config_changed("hello", "x").is_err());
    assert_eq!(
        retired(&recorder.take()),
        [
            (TierKind::Gameplay, 1, RetireReason::GameplayTrap, 1),
            (TierKind::Visual, 1, RetireReason::GameplayTrap, 1),
        ]
    );
}

#[test]
fn failed_init_retires_its_new_generation() {
    let (mut host, recorder) = recording_host();
    assert!(host
        .load(&manifest_v02(), &fixture("", "", "unreachable", "", ""))
        .is_err());
    assert_eq!(
        retired(&recorder.take()),
        [(TierKind::Gameplay, 1, RetireReason::InitFailed, 0)]
    );
}

#[test]
fn restore_stages_validation_then_starts_a_new_session() {
    let (mut host, recorder) = recording_host();
    host.load(&manifest_v02(), &fixture("", "", "", "", "")).unwrap();
    seed_handle(&mut host, "hello", TierKind::Gameplay, HandleKind::RuntimeForm, &[]);
    let good = CodeModSaveState {
        version: "1.0.0".into(),
        storage: BTreeMap::from([("key".into(), vec![1])]),
        rng: fnv_save::CodeModRngState {
            seed: [0; 32],
            stream: 0,
            word_pos: 0,
        },
    };
    let mut bad = good.clone();
    bad.rng.word_pos = 1 << 68;
    let error = host
        .restore(BTreeMap::from([
            ("hello".into(), good.clone()),
            ("zzz-missing".into(), bad),
        ]))
        .unwrap_err();
    let _ = error;
    // Nothing changed: same session, live owner kept, storage untouched.
    assert_eq!(host.session_epoch(), SessionEpoch::FIRST);
    assert!(host.snapshot()["hello"].storage.is_empty());
    assert!(recorder.take().is_empty());

    host.restore(BTreeMap::from([("hello".into(), good)])).unwrap();
    assert_eq!(host.session_epoch(), SessionEpoch(2));
    assert_eq!(host.snapshot()["hello"].storage["key"], vec![1]);
    assert_eq!(
        retired(&recorder.take()),
        [(TierKind::Gameplay, 1, RetireReason::Restore, 1)]
    );
    let owner = host.scope_owner("hello", TierKind::Gameplay).unwrap();
    assert_eq!(owner.session, SessionEpoch(2));
    assert_eq!(owner.generation, InstanceGeneration(1));
    // The rebound store owns new resources in the new session.
    let fresh = seed_handle(&mut host, "hello", TierKind::Gameplay, HandleKind::Light, &[]);
    assert!(host.with_scope(|s| s.handles().get(&owner, fresh, HandleKind::Light).is_ok()));
}

#[test]
fn host_drop_is_the_retirement_backstop() {
    let (mut host, recorder) = recording_host();
    host.load(&manifest_v02(), &fixture("", "", "", "", "")).unwrap();
    seed_handle(&mut host, "hello", TierKind::Gameplay, HandleKind::Sound, &[]);
    drop(host);
    assert_eq!(
        retired(&recorder.take()),
        [(TierKind::Gameplay, 1, RetireReason::Dropped, 1)]
    );
}
