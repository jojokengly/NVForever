//! End-to-end tests for T204 Oblivion Navigation Overhaul (`ClassicPgrd`, `Hybrid`,
//! and `RuntimeNavMesh`) across synthetic multi-level geometry, live NPC AI, Quest
//! Pilot steering/routing, `TES4F Features & Tweaks` UI persistence, and real
//! installed `Oblivion.esm` cells.

use bevy::prelude::*;
use fnv_nav::graph::DoorEdge;
use fnv_nav::pathgrid::PathGrids;
use fnv_nav::{NavGraph, OblivionNavMode, PathError, PathParams, Place, Space};
use fnv_phys::{PhysParams, PhysWorld};
use fnv_sim::FormId;
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use nvf_oblivion::ai::{
    apply_authoritative_game_sync, apply_npc_live_steering, step_scripted_ai_with_nav,
    OblivionAiSystemState, OblivionNpcAiState,
};
use nvf_oblivion::nav::{
    current_oblivion_nav_mode, load_persisted_nav_mode, set_oblivion_nav_mode, OblivionNavSettings,
};
use nvf_oblivion::navmesh::OblivionRuntimeNavCache;
use nvf_oblivion::oblivion_options::{
    OblivionExtraSettings, OblivionOptionsState, OptionCommand, OptionId, FEATURES_OPTIONS,
};
use nvf_oblivion::pilot::{route_for_mode, steer_pilot_walk_for_mode};
use nvf_play::phys::PhysState;
use nvf_play::player::MoveIntent;
use nvf_play::settings::SettingsFile;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Build a realistic multi-level synthetic interior in Rapier `PhysState`:
/// - Ground floor `z = 0`, `x in [0, 640]`, `y in [0, 480]`
/// - Overlapping upper balcony `z = 144`, `x in [360, 640]`, `y in [0, 480]`
/// - Five climbable stair treads along `y in [360, 480]` rising from `x=140 (z=0)` to `x=360 (z=144)`
/// - Central pillar at `(220, 140)`
/// - Partition wall at `x = 420` (ground floor only, `z in [0, 128]`) with narrow doorway at `y in [120, 180]`
fn synthetic_multilevel_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    // Ground floor slab
    assert!(phys.world.add_static_box(1, [320.0, 240.0, -8.0], [320.0, 240.0, 8.0]));
    // Overlapping upper balcony (132u headroom beneath it), x in [336, 640]
    assert!(phys.world.add_static_box(2, [488.0, 240.0, 138.0], [152.0, 240.0, 6.0]));
    // 5 non-overlapping climbable stair steps along north edge, centered on columns 120..312
    for step in 0..5 {
        let top_z = (step + 1) as f32 * 28.8;
        let cx = 120.0 + step as f32 * 48.0;
        assert!(phys.world.add_static_box(
            10 + step as u32,
            [cx, 420.0, top_z * 0.5],
            [24.0, 60.0, top_z * 0.5],
        ));
    }
    // Central ground-floor pillar at (220, 140)
    assert!(phys.world.add_static_box(20, [220.0, 140.0, 64.0], [30.0, 36.0, 64.0]));
    // Partition wall on ground floor at x=420 with narrow 64u doorway at y in [112, 176]
    assert!(phys.world.add_static_box(21, [420.0, 52.0, 64.0], [14.0, 56.0, 64.0]));
    assert!(phys.world.add_static_box(22, [420.0, 268.0, 64.0], [14.0, 88.0, 64.0]));
    phys.world.update_queries();
    phys
}

fn synthetic_zigzag_pgrd(cell: u32) -> PathGrid {
    // Deliberately zig-zags across the open south corridor (y=240..310) on ground floor,
    // and intentionally OMITS any PGRD points on the upper balcony (`z = 144`)!
    let pts = [
        [60.0, 260.0, 0.0],
        [150.0, 310.0, 0.0],
        [240.0, 240.0, 0.0],
        [330.0, 310.0, 0.0],
        [370.0, 260.0, 0.0],
    ];
    PathGrid {
        cell,
        form_id: cell + 1,
        points: pts
            .iter()
            .map(|&pos| PathGridPoint {
                pos,
                connection_count: 2,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency: vec![vec![1], vec![0, 2], vec![1, 3], vec![2, 4], vec![3]],
        inter_cell: Vec::new(),
        ref_links: Vec::new(),
    }
}

#[test]
fn three_way_synthetic_multilevel_stairs_pillar_doorway_and_off_grid() {
    let cell = 0x5555_0001;
    let space = Space::Interior(cell);
    let mut phys = synthetic_multilevel_phys();
    let mut cache = OblivionRuntimeNavCache::default();
    let nav = NavGraph::default();
    let params = PathParams::default();

    // Build a PathGrids with only the ground-floor zig-zag PGRD (zero balcony nodes!).
    let mut grid = PathGrids::default();
    let _ = &mut grid; // Empty PathGrids simulates a missing-PGRD interior cell!

    let ground_start = Place { space, pos: [80.0, 140.0, 0.0] };
    let through_door_goal = Place { space, pos: [540.0, 144.0, 0.0] };
    let balcony_goal = Place { space, pos: [520.0, 140.0, 144.0] };

    // 1. ClassicPgrd fails with NoTriangle when a cell lacks PGRD nodes.
    assert!(matches!(
        route_for_mode(
            OblivionNavMode::ClassicPgrd,
            &grid,
            ground_start,
            through_door_goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        ),
        Err(PathError::NoTriangle { .. })
    ));

    // 2. Hybrid bridges the missing-PGRD cell seamlessly around the pillar & through the narrow doorway!
    let (hybrid_path, hybrid_src) = route_for_mode(
        OblivionNavMode::Hybrid,
        &grid,
        ground_start,
        through_door_goal,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
    )
    .expect("Hybrid mode must bridge missing-PGRD interior via physics/local navmesh");
    assert_eq!(hybrid_src, "hybrid");
    assert!(hybrid_path.legs[0].points.len() >= 2);

    // 3. RuntimeNavMesh routes from ground floor -> around pillar -> up 2.5D stairs -> overlapping upper balcony!
    let (navmesh_path, navmesh_src) = route_for_mode(
        OblivionNavMode::RuntimeNavMesh,
        &grid,
        ground_start,
        balcony_goal,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
    )
    .expect("RuntimeNavMesh must route up 2.5D stairs onto overlapping upper balcony");
    assert_eq!(navmesh_src, "runtime_navmesh");
    assert!(
        navmesh_path.legs[0].points.iter().any(|p| p[1] >= 360.0),
        "balcony route must traverse north stairs: {:?}",
        navmesh_path.legs[0].points
    );
    assert!((navmesh_path.end().unwrap()[2] - 144.0).abs() < 1.0);
}

#[test]
fn both_npc_ai_and_pilot_steering_consume_all_three_nav_modes() {
    let cell = 0x5555_0002;
    let space = Space::Interior(cell);
    let mut phys = synthetic_multilevel_phys();
    let mut cache = OblivionRuntimeNavCache::default();

    // --- Part A: Live Oblivion NPC AI (`step_scripted_ai_with_nav` + `apply_npc_live_steering`) ---
    let make_ai_state = |with_grid: bool| {
        let mut sys = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [80.0, 260.0, 0.0],
            ..Default::default()
        };
        if with_grid {
            sys.pathgrids.insert(cell, synthetic_zigzag_pgrd(cell));
        }
        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x9001),
            cell_id: cell,
            pos: [60.0, 260.0, 0.0],
            move_speed: 140.0,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x9100)),
            Some(fnv_game::oblivion_systems::OblivionPackageType::Travel),
            None,
            Some(cell),
            Some([370.0, 260.0, 0.0]),
            None,
        );
        sys.npcs.insert(npc.form_id, npc);
        sys
    };

    // ClassicPgrd keeps the raw 5-point PGRD zig-zag and tags "classic_pgrd".
    let mut sys_classic = make_ai_state(true);
    step_scripted_ai_with_nav(
        &mut sys_classic,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        space,
        Some(&mut phys),
        Some(&mut cache),
        &[],
    );
    let npc_c = &sys_classic.npcs[&FormId(0x9001)];
    assert_eq!(npc_c.last_route_source, "classic_pgrd");
    assert!(npc_c.path_waypoints.len() >= 4, "classic keeps raw PGRD zig-zag");

    // Hybrid string-pulls the open PGRD zig-zag down to direct 2-point segment and tags "hybrid"!
    let mut sys_hybrid = make_ai_state(true);
    step_scripted_ai_with_nav(
        &mut sys_hybrid,
        0.1,
        |_| (false, false),
        OblivionNavMode::Hybrid,
        space,
        Some(&mut phys),
        Some(&mut cache),
        &[],
    );
    let npc_h = &sys_hybrid.npcs[&FormId(0x9001)];
    assert_eq!(npc_h.last_route_source, "hybrid");
    assert_eq!(
        npc_h.path_waypoints.len(),
        2,
        "Hybrid must string-pull open zig-zag PGRD to direct segment: {:?}",
        npc_h.path_waypoints
    );

    // RuntimeNavMesh plans directly from Rapier collision even with ZERO PGRD and tags "runtime_navmesh"!
    let mut sys_nav = make_ai_state(false);
    step_scripted_ai_with_nav(
        &mut sys_nav,
        0.1,
        |_| (false, false),
        OblivionNavMode::RuntimeNavMesh,
        space,
        Some(&mut phys),
        Some(&mut cache),
        &[],
    );
    let npc_n = &sys_nav.npcs[&FormId(0x9001)];
    assert_eq!(npc_n.last_route_source, "runtime_navmesh");
    assert!(npc_n.pos[0] > 65.0, "NPC must advance along RuntimeNavMesh path");

    // Live NPC obstacle steering: heading straight into central pillar (220, 140) from (155, 140).
    let mut pillar_npc = OblivionNpcAiState {
        form_id: FormId(0x9002),
        cell_id: cell,
        pos: [170.0, 140.0, 0.0],
        ..Default::default()
    };
    let prev = [155.0, 140.0, 0.0];
    // ClassicPgrd: zero steering deflection (faithful baseline).
    assert!(!apply_npc_live_steering(
        OblivionNavMode::ClassicPgrd,
        &mut pillar_npc,
        prev,
        &mut phys,
        &[],
    ));
    // Hybrid: deflects smoothly laterally around pillar!
    assert!(apply_npc_live_steering(
        OblivionNavMode::Hybrid,
        &mut pillar_npc,
        prev,
        &mut phys,
        &[],
    ));
    assert!((pillar_npc.pos[1] - 140.0).abs() > 3.0);

    // --- Part B: Quest Pilot live walk steering (`steer_pilot_walk_for_mode`) ---
    let mut intent = MoveIntent::default();
    let base_heading = std::f32::consts::FRAC_PI_2; // +X
    let mut h_classic = base_heading;
    assert!(!steer_pilot_walk_for_mode(
        OblivionNavMode::ClassicPgrd,
        [155.0, 140.0, 0.0],
        [1.0, 0.0],
        [360.0, 140.0, 0.0],
        &mut phys,
        &[],
        &None,
        1.0,
        &mut intent,
        &mut h_classic,
    ));
    assert_eq!(h_classic, base_heading);

    let mut h_hybrid = base_heading;
    assert!(steer_pilot_walk_for_mode(
        OblivionNavMode::Hybrid,
        [155.0, 140.0, 0.0],
        [1.0, 0.0],
        [360.0, 140.0, 0.0],
        &mut phys,
        &[],
        &None,
        1.0,
        &mut intent,
        &mut h_hybrid,
    ));
    assert!(
        (h_hybrid - base_heading).abs() > 0.25,
        "Hybrid pilot steering must deflect heading around central pillar"
    );
}

#[test]
fn tes4f_options_row_cycles_persists_and_restores_default() {
    assert!(FEATURES_OPTIONS.contains(&OptionId::OblivionNavigation));
    assert_eq!(OptionId::OblivionNavigation.label(), "Oblivion Navigation");

    let dir = std::env::temp_dir().join(format!("nvf-t204-options-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ini = dir.join("NVForever.ini");

    set_oblivion_nav_mode(OblivionNavMode::Hybrid);
    let mut app = App::new();
    app.insert_resource(SettingsFile(Some(ini.clone())))
        .init_resource::<OblivionNavSettings>()
        .init_resource::<OblivionExtraSettings>()
        .init_resource::<OblivionOptionsState>();

    // Step from Hybrid -> RuntimeNavMesh via live option command queue.
    {
        let mut st = app.world_mut().resource_mut::<OblivionOptionsState>();
        st.open = true;
        st.pending.push(OptionCommand::Step(OptionId::OblivionNavigation, 1));
    }
    nvf_oblivion::oblivion_options::apply_option_command(
        app.world_mut(),
        OptionCommand::Step(OptionId::OblivionNavigation, 1),
    );
    assert_eq!(current_oblivion_nav_mode(), OblivionNavMode::RuntimeNavMesh);
    assert_eq!(load_persisted_nav_mode(&ini), Some(OblivionNavMode::RuntimeNavMesh));

    // Step again -> ClassicPgrd.
    nvf_oblivion::oblivion_options::apply_option_command(
        app.world_mut(),
        OptionCommand::Step(OptionId::OblivionNavigation, 1),
    );
    assert_eq!(current_oblivion_nav_mode(), OblivionNavMode::ClassicPgrd);
    assert_eq!(load_persisted_nav_mode(&ini), Some(OblivionNavMode::ClassicPgrd));

    // Restore defaults on Features page -> back to Hybrid.
    nvf_oblivion::oblivion_options::apply_option_command(
        app.world_mut(),
        OptionCommand::ResetPage(nvf_oblivion::oblivion_options::OptionsPage::Features, None),
    );
    assert_eq!(current_oblivion_nav_mode(), OblivionNavMode::Hybrid);
    assert_eq!(load_persisted_nav_mode(&ini), Some(OblivionNavMode::Hybrid));

    let _ = std::fs::remove_dir_all(&dir);
}

fn find_installed_oblivion_esm() -> Option<PathBuf> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let p = PathBuf::from(root).join("Data").join("Oblivion.esm");
    p.exists().then_some(p)
}

#[test]
fn installed_oblivion_esm_three_way_prison_skingrad_and_off_grid_bridge() {
    let Some(esm) = find_installed_oblivion_esm() else {
        eprintln!("skipping installed Oblivion.esm nav test (Oblivion.esm not found)");
        return;
    };

    let plugins = [fnv_esm::Plugin::open(&esm).expect("open Oblivion.esm")];
    let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = fnv_esm::Schema::load_dir(&schema_dir).expect("TES4 schema");
    let ix = fnv_world::WorldIndex::build(&lo, &schema);
    let refs = fnv_sim::RefTable::build(&lo, &schema);
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(&lo, &schema, &ix, &mut nav);

    let params = PathParams {
        opens_doors: true,
        open_locked: true,
        ..Default::default()
    };

    // 1. Imperial Prison (`0x0001FBB9`, `ImperialDungeon01`):
    //    Known Blade log `Unreachable` case: player at crumble wall `[4, 3780, -711]` vs
    //    `CGAssassin03Ref` (`0x000178C3`) on disconnected holding-room PGRD ledge!
    let prison = Space::Interior(0x0001_FBB9);
    let wall = Place { space: prison, pos: [4.0, 3780.0, -711.0] };
    let marker = Place {
        space: prison,
        pos: refs.get(FormId(0x0001_78C1)).expect("CGAmbushAMarker3").pos,
    };
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    // Provide a continuous floor slab covering ImperialDungeon01's PGRD footprint plus an
    // off-grid eastern wing to exercise live RuntimeNavMesh + Hybrid LOS on real Oblivion.esm coords!
    assert!(phys.world.add_static_box(
        100,
        [2000.0, 3400.0, -720.0],
        [3600.0, 2400.0, 8.0],
    ));
    phys.world.update_queries();
    let mut cache = OblivionRuntimeNavCache::default();

    // All 3 modes succeed on the real Imperial Prison interior route `wall -> CGAmbushAMarker3`!
    for (mode, expected_src) in [
        (OblivionNavMode::ClassicPgrd, "classic_pgrd"),
        (OblivionNavMode::Hybrid, "hybrid"),
        (OblivionNavMode::RuntimeNavMesh, "runtime_navmesh"),
    ] {
        let (path, src) = route_for_mode(
            mode,
            &grid,
            wall,
            marker,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .unwrap_or_else(|e| panic!("ImperialDungeon01 {mode:?} route failed: {e:?}"));
        assert_eq!(src, expected_src);
        assert_eq!(path.legs[0].space, prison);
    }

    // 2. Known `NoTriangle` off-grid target inside ImperialDungeon01 (well outside PGRD 1024u snap):
    //    ClassicPgrd fails with `NoTriangle`, while Hybrid AND RuntimeNavMesh bridge it cleanly!
    let off_grid_goal = Place {
        space: prison,
        pos: [4500.0, 3780.0, -711.0],
    };
    assert!(
        matches!(
            route_for_mode(
                OblivionNavMode::ClassicPgrd,
                &grid,
                wall,
                off_grid_goal,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[],
            ),
            Err(PathError::NoTriangle { .. })
        ),
        "ClassicPgrd must faithfully report NoTriangle on an off-grid interior spot"
    );
    let (_, hybrid_off_src) = route_for_mode(
        OblivionNavMode::Hybrid,
        &grid,
        wall,
        off_grid_goal,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
    )
    .expect("Hybrid must bridge off-grid interior target");
    assert_eq!(hybrid_off_src, "hybrid");

    let (_, nav_off_src) = route_for_mode(
        OblivionNavMode::RuntimeNavMesh,
        &grid,
        wall,
        off_grid_goal,
        &params,
        &nav,
        &mut phys,
        Some(&mut cache),
        &[],
    )
    .expect("RuntimeNavMesh must route off-grid interior target");
    assert_eq!(nav_off_src, "runtime_navmesh");

    // 3. Real Castle Skingrad Dungeon (`SkingradPCCellDoorRef` `0x000937E7` cell) cross-space
    //    portal bridge out to Tamriel under RuntimeNavMesh & Hybrid!
    let skingrad_door = refs.get(FormId(0x0009_37E7)).expect("SkingradPCCellDoorRef");
    let skingrad_cell = skingrad_door.cell.expect("Skingrad dungeon cell").0;
    let skingrad_space = Space::Interior(skingrad_cell);
    let skingrad_start = Place {
        space: skingrad_space,
        pos: [skingrad_door.pos[0], skingrad_door.pos[1], skingrad_door.pos[2] - 75.0],
    };
    let tamriel_goal = Place {
        space: Space::World(60),
        pos: refs.get(FormId(0x0000_7A67)).expect("Tamriel ref").pos,
    };
    let mut skingrad_phys = PhysState::default();
    skingrad_phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    assert!(skingrad_phys.world.add_static_box(
        200,
        [skingrad_start.pos[0], skingrad_start.pos[1], skingrad_start.pos[2] - 8.0],
        [2000.0, 2000.0, 8.0],
    ));
    skingrad_phys.world.update_queries();
    let mut skingrad_cache = OblivionRuntimeNavCache::default();

    for (mode, expected_src) in [
        (OblivionNavMode::ClassicPgrd, "classic_pgrd"),
        (OblivionNavMode::Hybrid, "hybrid"),
        (OblivionNavMode::RuntimeNavMesh, "runtime_navmesh"),
    ] {
        let (path, src) = route_for_mode(
            mode,
            &grid,
            skingrad_start,
            tamriel_goal,
            &params,
            &nav,
            &mut skingrad_phys,
            Some(&mut skingrad_cache),
            &[],
        )
        .unwrap_or_else(|e| panic!("Castle Skingrad -> Tamriel {mode:?} route failed: {e:?}"));
        assert_eq!(src, expected_src);
        assert!(path.legs.len() >= 2, "must traverse load doors out of Castle Skingrad");
        assert_eq!(path.legs.last().unwrap().space, Space::World(60));
    }

    // Sanity check unused import warning suppression if DoorEdge is verified via portals:
    let _portal_sample: Option<DoorEdge> = grid
        .portal_edges(&params, &nav)
        .next()
        .map(|(_, _, e)| e);
    assert!(_portal_sample.is_some());
    let _unused: BTreeMap<u32, PathGrid> = BTreeMap::new();
}
