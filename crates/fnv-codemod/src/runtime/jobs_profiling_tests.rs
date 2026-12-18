//! Narrowly scoped tests for Code Mods `0.5.4` runtime scalability:
//! - Bounded cooperative jobs, per-owner work quota, fuel guard deferral, and lifecycle cleanup
//! - Per-mod actual guest fuel/timing profiling across tiers
//! - Resource budget snapshots and cross-mod conflict/usage diagnostics

use super::{
    gameplay_tests::WorldFixture,
    tests::{fixture, host, MANIFEST},
    *,
};
use crate::modifiers::{BlendMode, Layer, LayerName, LayerRow};
use crate::owned_handles::{HandleKind, OwnedResource};
use std::collections::BTreeSet;
use std::sync::{
    atomic::{AtomicU32, Ordering as AtomicOrdering},
    Arc,
};
use std::time::Duration;

fn manifest_with(id: &str, perms: &str) -> Manifest {
    let raw = MANIFEST
        .replace("id = \"hello\"", &format!("id = \"{id}\""))
        .replace("name = \"Hello\"", &format!("name = \"{id}\""));
    let full = if perms.is_empty() {
        raw
    } else {
        format!("{raw}\npermissions = [{perms}]")
    };
    Manifest::parse(&full).unwrap()
}

#[test]
fn host_jobs_respect_bounds_quota_fuel_guard_and_cleanup() {
    let mut h = host();
    let wasm = fixture("", "", "", "", "");
    let m_a = manifest_with("job-alpha", "");
    let m_b = manifest_with("job-beta", "");
    h.load(&m_a, &wasm).unwrap();
    h.load(&m_b, &wasm).unwrap();

    h.set_host_job_quota("job-alpha", 2, 30).unwrap();

    let steps_a = Arc::new(AtomicU32::new(0));
    let steps_a_cb = Arc::clone(&steps_a);
    let job_a = h
        .spawn_host_job(
            "job-alpha",
            HostJobSpec::new("scan_cells").with_priority(5),
            move |ctx| {
                let n = steps_a_cb.fetch_add(1, AtomicOrdering::Relaxed) + 1;
                assert_eq!(ctx.step, u64::from(n));
                if n >= 5 {
                    HostJobOutcome::Complete
                } else {
                    HostJobOutcome::yield_work(15)
                }
            },
        )
        .unwrap();

    let job_b = h
        .spawn_host_job("job-beta", HostJobSpec::new("background"), |_| {
            HostJobOutcome::yield_work(10)
        })
        .unwrap();

    // Foreign mod cannot cancel job_a.
    assert_eq!(
        h.cancel_host_job("job-beta", job_a).unwrap_err(),
        HostJobError::NotFound
    );

    // Tick 1: job-alpha takes 2 steps (2 * 15 = 30 work quota), job-beta runs up to its default 8 steps.
    let s1 = h.step_host_jobs(0.016);
    assert_eq!(steps_a.load(AtomicOrdering::Relaxed), 2);
    assert!(s1.steps_run >= 3);
    assert_eq!(h.host_job_metrics("job-alpha").steps_last_tick, 2);
    assert_eq!(h.host_job_metrics("job-alpha").work_last_tick, 30);

    // Simulate low remaining fuel below JOB_FUEL_RESERVE -> fuel guard defers job-alpha cleanly.
    h.mods[0].frame_fuel = JOB_FUEL_RESERVE;
    let _ = h.step_host_jobs(0.016);
    assert_eq!(steps_a.load(AtomicOrdering::Relaxed), 2);
    assert_eq!(h.host_job_metrics("job-alpha").fuel_guarded_ticks, 1);

    // Reset frame fuel -> resumes and finishes across subsequent ticks.
    h.begin_frame(GameTime {
        frame: 2,
        ..Default::default()
    });
    let _ = h.step_host_jobs(0.016);
    assert_eq!(steps_a.load(AtomicOrdering::Relaxed), 4);

    h.begin_frame(GameTime {
        frame: 3,
        ..Default::default()
    });
    let _ = h.step_host_jobs(0.016);
    assert_eq!(steps_a.load(AtomicOrdering::Relaxed), 5);
    assert_eq!(h.host_job_metrics("job-alpha").completed_jobs, 1);
    assert_eq!(h.host_job_metrics("job-alpha").active_jobs, 0);

    // Unloading job-beta must cancel & drop its active job automatically.
    assert_eq!(h.host_job_metrics("job-beta").active_jobs, 1);
    assert!(h.unload("job-beta").unwrap());
    assert_eq!(h.host_job_metrics("job-beta").active_jobs, 0);
    assert_eq!(h.host_job_metrics("job-beta").cancelled_jobs, 1);
    let _ = job_b;
}

#[test]
fn host_jobs_enforce_per_owner_active_cap() {
    let mut h = host();
    let wasm = fixture("", "", "", "", "");
    let m = manifest_with("job-cap", "");
    h.load(&m, &wasm).unwrap();

    for i in 0..MAX_HOST_JOBS_PER_OWNER {
        h.spawn_host_job("job-cap", HostJobSpec::new(format!("j{i}")), |_| {
            HostJobOutcome::yield_work(1)
        })
        .unwrap();
    }
    assert_eq!(
        h.spawn_host_job("job-cap", HostJobSpec::new("overflow"), |_| {
            HostJobOutcome::Complete
        })
        .unwrap_err(),
        HostJobError::OwnerQuota
    );
    h.shutdown();
    assert_eq!(h.host_job_metrics("job-cap").active_jobs, 0);
}

#[test]
fn runtime_diagnostics_track_guest_fuel_budgets_and_cross_mod_conflicts() {
    let mut h = host();
    // Guest gameplay does real arithmetic work so actual Wasmtime fuel > 0.
    let busy_wasm = fixture(
        "",
        "",
        "",
        "(local $i i32) (loop $l (local.set $i (i32.add (local.get $i) (i32.const 1))) (br_if $l (i32.lt_s (local.get $i) (i32.const 200))))",
        "nop",
    );
    let m1 = manifest_with("diag-one", "\"visual.bones\", \"hooks\"");
    let m2 = manifest_with("diag-two", "\"hooks\"");

    let fx = WorldFixture::new();
    let mut game = fx.game();
    h.load_in_game(&m1, &busy_wasm, &mut game).unwrap();
    h.load_in_game(&m2, &busy_wasm, &mut game).unwrap();

    h.begin_frame(GameTime {
        frame: 1,
        ..Default::default()
    });
    h.config_changed_in_game("diag-one", "k", &mut game).unwrap();
    h.visual_frame(0.016, Duration::from_millis(5)).unwrap();

    // Register overlapping modifier layers (diag-two overrides diag-one) and colliding actor claims.
    let owner1 = h.scope_owner("diag-one", crate::modifiers::TierKind::Gameplay).unwrap();
    let owner2 = h.scope_owner("diag-two", crate::modifiers::TierKind::Gameplay).unwrap();
    let layer_name = LayerName::new("weather_override").unwrap();
    h.scope_upsert_layers(
        &owner1.mod_id, owner1.tier,
        vec![LayerRow {
            target: "weather.fog.start".into(),
            name: layer_name.clone(),
            layer: Layer {
                priority: 5,
                weight: 1.0,
                mode: BlendMode::Add,
                value: 100.0,
            },
        }],
    )
    .unwrap();
    h.scope_upsert_layers(
        &owner2.mod_id, owner2.tier,
        vec![LayerRow {
            target: "weather.fog.start".into(),
            name: layer_name,
            layer: Layer {
                priority: 10,
                weight: 1.0,
                mode: BlendMode::Override,
                value: 500.0,
            },
        }],
    )
    .unwrap();

    // Shared actor PoseClaim conflict on actor 0x00000014.
    h.scope_insert_handle(
        &owner1.mod_id, owner1.tier,
        OwnedResource::new(HandleKind::PoseClaim, 0x14),
        BTreeSet::new(),
    )
    .unwrap();
    h.scope_insert_handle(
        &owner2.mod_id, owner2.tier,
        OwnedResource::new(HandleKind::PoseClaim, 0x14),
        BTreeSet::new(),
    )
    .unwrap();

    // Simulate matching hook registrations on both mods.
    h.mods[0].gameplay.as_mut().unwrap().store.data_mut().extensions.hooks = 0b0000_0001;
    h.mods[1].gameplay.as_mut().unwrap().store.data_mut().extensions.hooks = 0b0000_0001;

    let snap = h.devtools_snapshot();
    let diag = &snap.diagnostics;
    assert_eq!(diag.totals.total_mods, 2);
    assert_eq!(diag.totals.active_mods, 2);
    assert!(diag.totals.total_conflicts >= 2);
    assert!(diag.totals.memory_used_bytes > 0);

    let d1 = diag.mods.iter().find(|m| m.mod_id == "diag-one").unwrap();
    let d2 = diag.mods.iter().find(|m| m.mod_id == "diag-two").unwrap();
    assert!(d1.gameplay.total_fuel > 0, "expected actual guest fuel");
    assert!(d1.gameplay.calls >= 1);
    assert!(d1.visual.active);
    assert!(d1.visual.calls >= 1);
    assert!(d1.memory_used_bytes > 0 && d1.memory_cap_bytes > 0);
    assert_eq!(d1.registered_hooks, vec!["damage".to_string()]);
    assert!(d1.conflict_count >= 2);
    assert!(d2.conflict_count >= 2);

    assert!(diag.diagnostics.iter().any(|d| {
        d.category == DiagnosticCategory::ModifierOverlap
            && d.severity == DiagnosticSeverity::Conflict
            && d.winner_mod_id.as_deref() == Some("diag-two")
    }));
    assert!(diag.diagnostics.iter().any(|d| {
        d.category == DiagnosticCategory::ActorClaim
            && d.severity == DiagnosticSeverity::Conflict
            && d.resource.contains("pose-claim:0x00000014")
    }));
    assert!(diag.diagnostics.iter().any(|d| {
        d.category == DiagnosticCategory::HookChain
            && d.resource == "damage"
    }));
}

#[test]
fn guest_job_telemetry_sanitizes_bounds_and_merges_with_host_jobs() {
    let mut telemetry = super::jobs::GuestJobTelemetry::default();
    let long_name = "a\x00b".repeat(40);
    let mut active = Vec::new();
    for i in 0..(MAX_HOST_JOBS_PER_OWNER + 5) {
        active.push(HostJobSnapshot {
            id: (i + 1) as u64,
            mod_id: "forged-mod".into(),
            name: if i == 0 {
                long_name.clone()
            } else {
                format!("job-{i}")
            },
            priority: i as i32,
            status: HostJobStatus::Yielded,
            steps_run: 1,
            work_units: 4,
        });
    }
    telemetry.update(
        "real-mod",
        OwnerJobMetrics {
            mod_id: "forged-mod".into(),
            active_jobs: 999,
            max_jobs: 999,
            steps_last_tick: 999,
            work_last_tick: 999_999,
            work_quota_per_tick: 999_999,
            max_steps_per_tick: 999,
            total_steps: 10,
            total_work_units: 40,
            completed_jobs: 2,
            cancelled_jobs: 1,
            failed_jobs: 0,
            throttled_ticks: 1,
            fuel_guarded_ticks: 3,
        },
        active,
    );

    assert!(telemetry.synced);
    assert_eq!(telemetry.active.len(), MAX_HOST_JOBS_PER_OWNER);
    assert_eq!(telemetry.metrics.mod_id, "real-mod");
    assert_eq!(telemetry.metrics.active_jobs, MAX_HOST_JOBS_PER_OWNER);
    assert_eq!(telemetry.metrics.max_jobs, MAX_HOST_JOBS_PER_OWNER);
    assert_eq!(telemetry.metrics.steps_last_tick, MAX_OWNER_STEPS_PER_TICK);
    assert_eq!(telemetry.metrics.work_last_tick, MAX_OWNER_WORK_QUOTA_PER_TICK);
    assert_eq!(
        telemetry.metrics.work_quota_per_tick,
        MAX_OWNER_WORK_QUOTA_PER_TICK
    );
    assert_eq!(telemetry.metrics.max_steps_per_tick, MAX_OWNER_STEPS_PER_TICK);
    assert_eq!(telemetry.active[0].mod_id, "real-mod");
    assert!(telemetry.active.iter().all(|j| j.name.len() <= super::jobs::MAX_HOST_JOB_NAME_BYTES));
    assert!(telemetry.active.iter().all(|j| !j.name.chars().any(char::is_control)));

    let host_idle = OwnerJobMetrics {
        mod_id: "real-mod".into(),
        max_jobs: MAX_HOST_JOBS_PER_OWNER,
        ..Default::default()
    };
    let merged = super::jobs::merge_owner_metrics(host_idle, Some(&telemetry));
    assert_eq!(merged.active_jobs, MAX_HOST_JOBS_PER_OWNER);
    assert_eq!(merged.fuel_guarded_ticks, 3);
    assert_eq!(merged.completed_jobs, 2);
}

#[test]
fn v05_luau_jobs_respect_fuel_reserve_reentrancy_and_devtools_telemetry() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = r#"
id = "luau-jobs-test"
name = "Luau Jobs Test"
version = "0.1.0"
api = "0.5"
runtime = "luau"
scripts = ["main.luau"]
authors = ["Test"]
license = "MIT OR Apache-2.0"
description = "Tests cooperative jobs telemetry, event ordering, fuel reserve, and reentrancy."
function-prefix = "LuauJobsTest_"
permissions = ["events", "save"]
script-permissions = ["events", "save"]
"#;
    let script = r#"
local step_count = 0
local log_seq = {}

local function push_log(entry)
    table.insert(log_seq, entry)
    storage.set("seq", table.concat(log_seq, ","))
end

function on_init()
    local jid, err = jobs.spawn({
        name = "batch_scan",
        priority = 5,
        max_steps = 1,
        work_quota = 64,
    }, function(ctx)
        step_count += 1
        if step_count == 1 then
            local ok, re_err = pcall(jobs.step, 0.01)
            storage.set("reentrant_ok", tostring(ok))
            storage.set("reentrant_err", tostring(re_err))
        end
        push_log("job:" .. tostring(step_count))
        if step_count >= 3 then
            return "done"
        end
        return "yield", 12
    end)
    assert(jid ~= nil and err == nil, tostring(err))
end

function on_event(kind, payload)
    if kind == "tick" then
        push_log("tick")
    end
end
"#;
    std::fs::write(dir.path().join("codemod.toml"), manifest).unwrap();
    std::fs::write(dir.path().join("main.luau"), script).unwrap();
    let pkg = Package::open(dir.path()).unwrap();

    let fx = WorldFixture::new();
    let mut game = fx.game();
    let mut h = host();
    h.load_package_in_game(&pkg, dir.path(), None, &mut game)
        .unwrap();

    // Immediately after spawn in on_init(), F8 diagnostics sees the queued guest job.
    let init_snap = h.devtools_snapshot();
    assert_eq!(init_snap.diagnostics.totals.active_jobs, 1);
    assert_eq!(init_snap.diagnostics.active_jobs.len(), 1);
    assert_eq!(init_snap.diagnostics.active_jobs[0].name, "batch_scan");
    assert_eq!(init_snap.diagnostics.active_jobs[0].mod_id, "luau-jobs-test");
    assert_eq!(h.host_job_count(), 1);
    assert_eq!(h.host_job_metrics("luau-jobs-test").active_jobs, 1);

    // Tick 1: normal on_event("tick") runs BEFORE cooperative jobs, and re-entrant jobs.step() fails cleanly.
    game.frame = 1;
    h.gameplay_stage(&mut game, Some(0.016));
    let saved = &h.snapshot()["luau-jobs-test"].storage;
    assert_eq!(saved["seq"], b"tick,job:1");
    assert_eq!(saved["reentrant_ok"], b"false");

    let snap1 = h.devtools_snapshot();
    let row1 = snap1
        .diagnostics
        .mods
        .iter()
        .find(|m| m.mod_id == "luau-jobs-test")
        .unwrap();
    assert_eq!(row1.active_jobs, 1);
    assert_eq!(row1.jobs.steps_last_tick, 1);
    assert_eq!(row1.jobs.work_last_tick, 12);
    assert_eq!(row1.jobs.total_steps, 1);
    assert_eq!(row1.jobs.total_work_units, 12);

    // Simulate same-frame low remaining fuel <= JOB_FUEL_RESERVE: normal tick runs, job defers.
    h.mods[0].frame_fuel = JOB_FUEL_RESERVE;
    h.gameplay_stage(&mut game, Some(0.016));
    assert_eq!(
        h.snapshot()["luau-jobs-test"].storage["seq"],
        b"tick,job:1,tick"
    );
    let snap_guarded = h.devtools_snapshot();
    let row_g = snap_guarded
        .diagnostics
        .mods
        .iter()
        .find(|m| m.mod_id == "luau-jobs-test")
        .unwrap();
    assert_eq!(row_g.jobs.fuel_guarded_ticks, 1);
    assert_eq!(row_g.jobs.steps_last_tick, 0);
    assert_eq!(row_g.jobs.work_last_tick, 0);
    assert!(snap_guarded
        .diagnostics
        .diagnostics
        .iter()
        .any(|d| d.resource == "luau-jobs-test:fuel-guard"));

    // Next two frames replenish fuel -> job completes cleanly and clears F8 active list.
    game.frame = 2;
    h.gameplay_stage(&mut game, Some(0.016));
    // Verify gameplay_frame on the same frame does not clobber job work_last_tick.
    h.gameplay_frame(&mut game);
    let snap2 = h.devtools_snapshot();
    let row2 = snap2
        .diagnostics
        .mods
        .iter()
        .find(|m| m.mod_id == "luau-jobs-test")
        .unwrap();
    assert_eq!(row2.jobs.steps_last_tick, 1);
    assert_eq!(row2.jobs.work_last_tick, 12);

    game.frame = 3;
    h.gameplay_stage(&mut game, Some(0.016));
    let snap3 = h.devtools_snapshot();
    let row3 = snap3
        .diagnostics
        .mods
        .iter()
        .find(|m| m.mod_id == "luau-jobs-test")
        .unwrap();
    assert_eq!(row3.active_jobs, 0);
    assert_eq!(row3.jobs.completed_jobs, 1);
    assert!(snap3.diagnostics.active_jobs.is_empty());
}
