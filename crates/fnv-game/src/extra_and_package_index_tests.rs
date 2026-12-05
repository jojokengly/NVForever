use crate::data::GameData;
use crate::game::{Game, GameConfig};
use fnv_esm::{LoadOrder, Schema};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::collections::BTreeSet;
use std::sync::Arc;

fn empty_game() -> (GameData, FormStore, RefTable) {
    let plugins: &[fnv_esm::Plugin] = &[];
    let lo = LoadOrder::new(plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalog: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalog, &refs);
    (data, forms, refs)
}

#[test]
fn extra_index_tracks_sparse_flags_across_cold_build_and_live_mutations() {
    let (data, forms, refs) = empty_game();
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    let a = FormId(0x0000_6001);
    let b = FormId(0x0000_6002);
    let c = FormId(0x0000_6003);

    // Pre-populate before lazy index initialization.
    g.extra.entry(a).or_default().teammate = true;
    g.extra.entry(a).or_default().marked_for_delete = true;
    g.extra.entry(b).or_default().burning = Some(5.0);

    assert_eq!(g.teammates_indexed(), vec![a]);
    assert_eq!(g.marked_for_delete_refs(), vec![a]);
    assert!(g.extra.index.initialized);
    assert!(g.extra.index.burning.contains(&b));
    assert_eq!(g.teammates_indexed(), g.teammates());

    // Live mutations after initialization stay synchronized.
    g.extra.entry(c).or_default().teammate = true;
    assert_eq!(g.teammates_indexed(), vec![a, c]);

    g.extra.entry(a).or_default().teammate = false;
    assert_eq!(g.teammates_indexed(), vec![c]);

    g.extra.entry(c).or_default().marked_for_delete = true;
    assert_eq!(g.marked_for_delete_refs(), vec![a, c]);

    g.extra.entry(b).or_default().burning = None;
    g.extra.refresh_index();
    assert!(g.extra.index.burning.is_empty());

    g.extra.get_mut(&c).unwrap().av_damage.insert(crate::actor_values::FATIGUE, 30.0);
    g.tick_knockouts(0.25);
    assert!(g.extra.get(&c).unwrap().av_damage[&crate::actor_values::FATIGUE] < 30.0);

    g.extra.remove(&c);
    assert!(g.teammates_indexed().is_empty());
    assert_eq!(g.marked_for_delete_refs(), vec![a]);
    assert!(g.extra.index.fatigue_damaged.is_empty());

    g.extra.values_mut().for_each(|e| {
        e.marked_for_delete = false;
        e.dead = true;
    });
    assert!(g.marked_for_delete_refs().is_empty());
    assert_eq!(g.teammates_indexed(), g.teammates());
    assert!(g.teammates_indexed().is_empty());

    // Knockouts & concussions stay fast when sparse sets are empty.
    assert!(g.tick_knockouts(0.016).is_empty());
    g.tick_concussions();
    assert!(g.destruction_tick(0.016).is_empty());
}

#[test]
fn damaged_refs_match_the_live_scan_before_and_after_index_refresh_and_restore() {
    use crate::common::*;
    use crate::game::RefExtra;
    use fnv_save::fos::{ChangedForm, Fos, TYPE_REFR};

    let mut fixture = crate::combat_style_session_tests::fixture();
    let [base, placed, cell] = [0xD10, 0xD11, 0xD12].map(FormId);
    let reference = record(b"REFR", 0, placed.0, &[sub(b"NAME", u32s(&[base.0])), sub(b"DATA", vec![0; 24])]);
    let cell_records = [
        record(b"CELL", 0, cell.0, &[sub(b"DATA", vec![1])]),
        group(cell.0.to_le_bytes(), 6, &group(cell.0.to_le_bytes(), 9, &reference)),
    ].concat();
    let bytes = [
        tes4(),
        top(b"NPC_", &record(b"NPC_", 0, FormId::PLAYER_BASE.0, &[])),
        top(b"STAT", &record(b"STAT", 0, base.0, &[])),
        top(b"CELL", &group([0; 4], 2, &group([0; 4], 3, &cell_records))),
    ].concat();
    let plugin = "DamageIndex.esm";
    let plugins = [fnv_esm::Plugin::parse(&bytes, plugin.into()).unwrap()];
    let load = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    fixture.forms = FormStore::build(&load, &schema);
    fixture.refs = RefTable::build(&load, &schema);
    fixture.data.sigs.insert(FormId::PLAYER_BASE, *b"NPC_");
    fixture.data.destructibles.insert(base, crate::data::DestructionDef {
        health: 100,
        stages: vec![crate::data::DestructionStage { index: 1, health_percent: 50, ..Default::default() }],
        ..Default::default()
    });
    let mut g = crate::combat_style_session_tests::game(&fixture);
    let created = g.world.place(base, None, [0.0; 3], [0.0; 3], 1).unwrap();
    let [a, b, c] = [0x6001, 0x6002, 0x6003].map(FormId);
    let check = |g: &Game, want: &[FormId]| {
        let actual = g.damaged_refs().collect::<Vec<_>>();
        let scan = g.extra.iter().filter_map(|(&r, e)| e.damage.map(|_| r)).collect::<Vec<_>>();
        assert_eq!(actual, scan);
        assert_eq!(actual, want);
    };

    g.extra.entry(c).or_default().damage = Some(30.0);
    g.extra.entry(a).or_default().damage = Some(0.0);
    check(&g, &[a, c]);
    assert!(!g.extra.index.initialized);
    g.extra.refresh_index();
    check(&g, &[a, c]);

    g.extra.get_mut(&a).unwrap().damage = None;
    g.extra.entry(b).or_default().damage = Some(2.0);
    g.extra.get_mut(&c).unwrap().damage = Some(40.0);
    assert!(g.damage_object(created, 60.0).is_some());
    check(&g, &[b, c, created]);
    g.extra.get_mut(&b).unwrap().damage = None;
    g.extra.insert(b, RefExtra { damage: Some(0.0), ..Default::default() });
    g.extra.remove(&c);
    check(&g, &[b, created]);

    g.call_function(&crate::functions::Ctx {
        unit: "damage index test".into(), opcode: 0x11D8, on: Some(created),
        self_ref: None, action_ref: None, quest: None, inst: None, in_condition: false,
    }, &[]);
    check(&g, &[b]);
    g.extra.refresh_index();
    for (&id, e) in g.extra.iter_mut() {
        e.damage = (id == a).then_some(1.0);
    }
    check(&g, &[a]);
    assert!(!g.extra.index.initialized);
    g.extra.refresh_index();
    for e in g.extra.values_mut() {
        e.damage = None;
    }
    check(&g, &[]);
    g.extra.entry(c).or_default().damage = Some(0.0);
    g.extra.refresh_index();

    let saved = g.snapshot();
    let world = World::restore(&fixture.forms, &fixture.refs, &saved.sim).unwrap();
    let mut g = Game::restore(&fixture.data, world, GameConfig::default(), &saved).unwrap();
    check(&g, &[c]);
    assert!(!g.extra.index.initialized);
    g.extra.refresh_index();
    check(&g, &[c]);

    let mut data = vec![4, b'|', 0x56, b'|']; // One extra, remaining destructible HP.
    data.extend(72.5f32.to_le_bytes());
    data.push(b'|');
    let fos = Fos {
        plugins: vec![plugin.into()],
        changed: vec![ChangedForm { form: placed.0, flags: 1 << 31, kind: TYPE_REFR, data }],
        ..Default::default()
    };
    let options = crate::fos_convert::ConvertOptions {
        plugins: vec![fnv_save::PluginEntry { name: plugin.into(), size: 0 }],
        include_thumbnail: false,
        ..Default::default()
    };
    let imported = crate::fos_convert::convert_fos(&fos, &fixture.data, &fixture.forms, &fixture.refs, &options)
        .unwrap().body.game;
    let world = World::restore(&fixture.forms, &fixture.refs, &imported.sim).unwrap();
    let mut g = Game::restore(&fixture.data, world, GameConfig::default(), &imported).unwrap();
    assert_eq!(g.extra[&placed].damage, Some(27.5));
    check(&g, &[placed]);
    g.extra.refresh_index();
    check(&g, &[placed]);
}

#[test]
fn final_package_snapshot_matches_live_ordered_union() {
    use crate::game::RefExtra;
    use crate::common::*;

    let [cell_a, cell_b, actor_a, actor_b, prop, base, package, next] =
        [0x901, 0x902, 0x910, 0x911, 0x912, 0x913, 0x914, 0x915].map(FormId);
    let mut forms = FormStore::default();
    forms.sigs.insert(base, *b"NPC_");
    let (mut data, _, _) = empty_game();
    let place = |sig: &[u8; 4], id: FormId| record(sig, 0, id.0, &[sub(b"NAME", u32s(&[base.0])), sub(b"DATA", vec![0; 24])]);
    let cell = |id: FormId, placed: &[u8]| [
        record(b"CELL", 0, id.0, &[sub(b"DATA", vec![1])]),
        group(id.0.to_le_bytes(), 6, &group(id.0.to_le_bytes(), 9, placed)),
    ].concat();
    let cells = [
        cell(cell_a, &[place(b"ACHR", actor_a), place(b"REFR", prop)].concat()),
        cell(cell_b, &place(b"ACHR", actor_b)),
    ].concat();
    let body = [tes4(), top(b"CELL", &group([0; 4], 2, &group([0; 4], 3, &cells)))].concat();
    let plugins = [fnv_esm::Plugin::parse(&body, "PackageSnapshot.esm".into()).unwrap()];
    let schema = Schema::load_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fnv")).unwrap();
    let refs = RefTable::build(&LoadOrder::new(&plugins).unwrap(), &schema);
    data.scripted_by_cell.insert(cell_a, vec![prop, actor_a, actor_a]);
    data.scripted_by_cell.insert(cell_b, vec![actor_b]);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.loaded_cells = [cell_a].into();

    let oracle = |g: &Game| {
        let is_placed_actor = |r: &FormId| g.world.placed.get(*r).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE"));
        let mut out: BTreeSet<_> = g.loaded_cells.iter().filter_map(|c| g.world.placed.by_cell.get(c))
            .flatten().copied().filter(is_placed_actor).collect();
        out.extend(g.moved.iter().copied().filter(is_placed_actor));
        out.extend(g.world.created().filter(|(_, s)| !s.deleted() && s.base == base).map(|(r, _)| r));
        out.retain(|&r| g.cell_of(r).is_some_and(|c| g.loaded_cells.contains(&c)));
        out.extend(g.extra.iter().filter(|(r, e)| is_placed_actor(r) && e.current_package.is_some()).map(|(&r, _)| r));
        out.into_iter().collect::<Vec<_>>()
    };
    let verify = |g: &Game| {
        let got = g.package_actor_snapshot();
        let want = oracle(g);
        assert_eq!(got.iter().copied().collect::<Vec<_>>(), want);
        let created = g.world.actor_created();
        let expected_slots: Vec<_> = want.into_iter().map(|reference| {
            let slot = (!created.contains(&reference)).then(|| g.world.placed.get_with_slot(reference)).flatten().map(|(slot, _)| slot);
            (reference, slot)
        }).collect();
        let actual_slots: Vec<_> = g.package_admission().iter().map(|actor| (actor.reference, actor.slot())).collect();
        assert_eq!(actual_slots, expected_slots);
        assert_eq!(g.active_refs(), g.scripted_refs_in(&g.loaded_cells));
        got
    };

    // Before the lazy index exists, use live extras for the same ordered union.
    g.extra.entry(actor_b).or_default().current_package = Some(package);
    assert_eq!(verify(&g).iter().copied().collect::<Vec<_>>(), [actor_a, actor_b]);
    g.extra.entry(actor_b).or_default().current_package = None;
    g.extra.refresh_index();
    let first = verify(&g);
    assert_eq!(first.iter().copied().collect::<Vec<_>>(), [actor_a]);
    assert!(Arc::ptr_eq(&first, &verify(&g)));
    g.extra.set_current_package(actor_b, Some(package));
    let started = verify(&g);
    assert_eq!(started.iter().copied().collect::<Vec<_>>(), [actor_a, actor_b]);
    g.extra.set_current_package(actor_b, Some(next));
    assert!(Arc::ptr_eq(&started, &verify(&g)));
    g.extra.entry(actor_b).or_default().current_package = Some(package);
    assert!(Arc::ptr_eq(&started, &verify(&g)));
    let scans = g.authored_package_scans();
    // A same-cell mutation and a loaded-cell change invalidate only the base.
    g.world.get(actor_a).unwrap().pos[0] = 3.0;
    let _ = verify(&g);
    g.loaded_cells.insert(cell_b);
    let _ = verify(&g);
    g.loaded_cells.remove(&cell_b);
    let _ = verify(&g);
    assert_eq!(g.authored_package_scans(), scans);
    g.extra.entry(actor_b).or_default().current_package = None;
    assert_eq!(verify(&g).iter().copied().collect::<Vec<_>>(), [actor_a]);
    g.extra.refresh_index();
    g.extra.insert(prop, RefExtra { current_package: Some(package), ..Default::default() });
    let _ = verify(&g);

    g.world.set_actor_pose(actor_a, Some(cell_b), [1.0; 3], 0.0).unwrap();
    g.world.set_actor_pose(actor_b, Some(cell_a), [1.0; 3], 0.0).unwrap();
    g.moved.extend([actor_a, actor_b]);
    let created = g.world.place(base, Some(cell_a), [0.0; 3], [0.0; 3], 1).unwrap();
    g.moved.insert(created);
    assert_eq!(verify(&g).iter().copied().collect::<Vec<_>>(), [actor_b, created]);
    let replacement = g.world.peek(created).unwrap().clone();
    *g.world.get(actor_a).unwrap() = replacement;
    g.world.set_deleted(created, true).unwrap();
    assert_eq!(verify(&g).iter().copied().collect::<Vec<_>>(), [actor_a, actor_b]);

    g.extra.values_mut().for_each(|e| e.current_package = Some(next));
    g.loaded_cells = [cell_b].into();
    let _ = verify(&g);
    let restored_world = World::restore(&forms, &refs, &g.world.snapshot()).unwrap();
    let restored = Game::restore(&data, restored_world, GameConfig::default(), &g.snapshot()).unwrap();
    assert_eq!(*verify(&g), *verify(&restored));
    // Replacement on the same Game must evict both halves of admission.
    let previous = verify(&g);
    g.world = World::new(&forms, &refs, SimConfig::default());
    assert!(!Arc::ptr_eq(&previous, &verify(&g)));
}

#[test]
fn newly_eligible_actors_choose_at_the_next_periodic_scan_in_form_id_order() {
    use crate::{data::ActorDef, package::PackageDef, trace::EventKind};

    let (mut data, mut forms, refs) = empty_game();
    let cell = FormId(0x8001);
    let package = FormId(0x8002);
    let base = FormId(0x8003);
    data.package_defs.insert(package, PackageDef::default());
    data.actors.insert(base, ActorDef { packages: vec![package], ..Default::default() });
    data.sigs.insert(base, *b"NPC_");
    forms.sigs.insert(base, *b"NPC_");
    let cfg = GameConfig { package_interval: Some(10.0), ..Default::default() };
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.loaded_cells.insert(cell);
    g.time = 1.0;
    g.tick_packages();
    assert_eq!(g.package_scan_due, 11.0);

    let actors = std::array::from_fn::<_, 4, _>(|_| g.create_at(base, Some(cell), [0.0; 3], [0.0; 3]).unwrap());
    let [_, enabled, resurrected, unpaused] = actors;
    g.world.set_enabled(enabled, false).unwrap();
    g.extra.entry(resurrected).or_default().dead = true;
    g.extra.entry(unpaused).or_default().ai_off = true;

    g.time = 5.0;
    crate::functions::refs::enable_ref(&mut g, enabled, false).unwrap();
    g.resurrect(resurrected, false);
    g.extra.entry(unpaused).or_default().ai_off = false;
    let chosen = |g: &Game| {
        g.events
            .iter()
            .filter_map(|e| match e.kind {
                EventKind::PackageChosen { actor, package: Some(p) } if p == package => Some(actor),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    g.tick_packages();
    assert!(chosen(&g).is_empty());
    assert_eq!(g.package_scan_due, 11.0);

    g.time = 11.0;
    g.tick_packages();
    assert_eq!(chosen(&g), actors);
}

#[test]
fn package_scan_keeps_timer_bits_and_reads_later_actor_state_after_callbacks() {
    use crate::{data::ActorDef, game::RunCtx, package::PackageDef, trace::EventKind};

    let (mut data, mut forms, refs) = empty_game();
    let [cell, package, base] = [0x8101, 0x8102, 0x8103].map(FormId);
    let [first, future, equal, overdue, unordered, dead, disabled, ai_off, later] =
        std::array::from_fn::<_, 9, _>(|i| FormId(0xff00_1000 + i as u32));
    // The first-sight phase derived from this FormID is exactly zero.
    let zero_phase = FormId(0xff00_10c9);
    data.package_defs.insert(package, PackageDef::default());
    data.actors.insert(
        base,
        ActorDef {
            packages: vec![package],
            ..Default::default()
        },
    );
    data.sigs.insert(base, *b"NPC_");
    data.sigs.insert(later, *b"ACHR");
    data.edids.insert("laterscanactor".into(), later);
    forms.sigs.insert(base, *b"NPC_");
    forms.bases.insert(
        base,
        fnv_sim::forms::BaseForm {
            id: base,
            sig: *b"NPC_",
            edid: None,
            name: None,
            script: None,
            prompt: None,
            voice_filter: false,
            data: fnv_sim::forms::BaseData::Actor(fnv_sim::forms::ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        },
    );
    let cfg = GameConfig {
        strict: true,
        package_interval: Some(10.0),
        ..Default::default()
    };
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
    g.loaded_cells.insert(cell);
    for actor in [
        first, future, equal, overdue, unordered, dead, disabled, ai_off, later, zero_phase,
    ] {
        g.world
            .place_as(actor, base, Some(cell), [0.0; 3], [0.0; 3])
            .unwrap();
    }
    assert!(g.world.peek(future).unwrap().outfitted);
    g.world.set_tracking(true);
    let nan = f64::from_bits(0x7ff8_0000_0000_0242);
    for (actor, due) in [
        (future, 21.0),
        (equal, 20.0),
        (overdue, 3.0),
        (unordered, nan),
    ] {
        g.extra.set_package_due(actor, Some(due));
    }
    g.extra.entry(dead).or_default().dead = true;
    g.extra.entry(ai_off).or_default().ai_off = true;
    g.world.set_enabled(disabled, false).unwrap();
    g.run_query(
        r#"
Begin Function { }
SetEventHandler "OnPackageStart" (Begin Function {ref rActor, ref rPackage}
LaterScanActor.SetActorsAI 0
End)
End
"#,
        RunCtx::default(),
    )
    .unwrap();
    let _ = g.world.take_touched();

    let chosen = |g: &Game| {
        g.events
            .iter()
            .filter_map(|e| match e.kind {
                EventKind::PackageChosen {
                    actor,
                    package: Some(p),
                } if p == package => Some(actor),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let due = |g: &Game, actor| {
        g.extra
            .get(&actor)
            .and_then(|e| e.package_due)
            .map(f64::to_bits)
    };
    g.time = 20.0;
    g.tick_packages();
    assert_eq!(chosen(&g), [first, equal, overdue, zero_phase]);
    assert!(g.world.present(later));
    assert!(
        g.ai_off(later),
        "earlier package start pauses AI on a later admitted actor"
    );
    let phase = (first.0.wrapping_mul(2_654_435_761) >> 22) as f64 / 1024.0;
    assert_eq!(due(&g, first), Some((20.0 + 10.0 * phase).to_bits()));
    for (actor, expected) in [
        (future, 21.0_f64),
        (equal, 30.0),
        (overdue, 23.0),
        (unordered, nan),
        (zero_phase, 30.0),
    ] {
        assert_eq!(due(&g, actor), Some(expected.to_bits()), "{actor}");
    }
    assert_eq!(
        g.package_scan_due,
        (20.0 + 10.0 * phase).min(21.0).max(20.25)
    );
    for actor in [dead, disabled, ai_off, later] {
        assert_eq!(due(&g, actor), None);
    }
    assert!(
        g.world.take_touched().contains(&future),
        "pending timers still perform the co-op outfit touch"
    );

    // The unordered timer stays live across the scan. Use finite timers for the save fixture.
    g.extra.set_package_due(unordered, Some(100.0));
    let saved = g.snapshot();
    let world = World::restore(&forms, &refs, &saved.sim).unwrap();
    let mut g = Game::restore(&data, world, cfg, &saved).unwrap();
    g.loaded_cells.insert(cell);
    g.extra.entry(ai_off).or_default().ai_off = false;
    g.time = 30.0;
    g.toggles.actors_ai_off = true;
    g.tick_packages();
    assert_eq!(due(&g, equal), Some(30.0_f64.to_bits()));
    assert_eq!(due(&g, ai_off), None);

    g.toggles.actors_ai_off = false;
    g.time = 40.0;
    g.tick_packages();
    assert_eq!(due(&g, equal), Some(50.0_f64.to_bits()));
    assert!(due(&g, ai_off).is_some());
    assert!(chosen(&g).contains(&ai_off));
}
