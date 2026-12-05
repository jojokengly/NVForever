use super::*;

#[test]
fn non_actor_created_index_tracks_non_actors_and_ignores_dynamic_actors() {
    let mut forms = FormStore::default();
    let item_base = FormId(0x0001_0001);
    let npc_base = FormId(0x0001_0002);
    forms.sigs.insert(item_base, *b"MISC");
    forms.sigs.insert(npc_base, *b"NPC_");
    let placed = RefTable::default();
    let mut w = World::new(&forms, &placed, SimConfig::default());

    let epoch1 = w.created_epoch();
    let gen0 = w.non_actor_created_gen();
    assert_eq!(w.non_actor_created().count(), 0);

    // Placing an NPC dynamic ref must not enter non_actor_created or bump non_actor_created_gen.
    let npc_ref = w.place(npc_base, None, [0.0; 3], [0.0; 3], 1).unwrap();
    assert_eq!(w.non_actor_created_gen(), gen0);
    assert_eq!(w.non_actor_created().count(), 0);
    // Mutating the dynamic NPC via get() also leaves non_actor_created_gen unchanged.
    w.get(npc_ref).unwrap().pos[0] = 5.0;
    assert_eq!(w.non_actor_created_gen(), gen0);

    // Placing a non-actor dynamic ref enters non_actor_created and bumps non_actor_created_gen.
    let drop_ref = w.place(item_base, None, [1.0, 2.0, 3.0], [0.0; 3], 1).unwrap();
    let gen1 = w.non_actor_created_gen();
    assert!(gen1 > gen0);
    assert_eq!(w.non_actor_created().map(|(id, _)| id).collect::<Vec<_>>(), vec![drop_ref]);

    // Mutating the non-actor dynamic ref via get() bumps non_actor_created_gen.
    w.get(drop_ref).unwrap().pos[0] = 42.0;
    let gen2 = w.non_actor_created_gen();
    assert!(gen2 > gen1);

    // Snapshot & restore rebuilds non_actor_created (excluding actors) and assigns a fresh created_epoch.
    let snap = w.snapshot();
    let w2 = World::restore(&forms, &placed, &snap).unwrap();
    assert_ne!(w2.created_epoch(), epoch1);
    assert_eq!(w2.non_actor_created().map(|(id, _)| id).collect::<Vec<_>>(), vec![drop_ref]);
}


#[test]
fn changed_ids_cover_pose_classification_deletion_alias_and_history_fallback() {
    let item = FormId(0x101);
    let actor = FormId(0x102);
    let scenery = FormId(0x103);
    let alias = FormId(0xFF00_D000);
    let mut forms = FormStore::default();
    forms.sigs.extend([(item, *b"MISC"), (actor, *b"LVLN"), (scenery, *b"STAT")]);
    let placed = RefTable::default();
    let mut world = World::new(&forms, &placed, SimConfig::default());
    let mut ids = Vec::new();
    let (start, complete) = world.non_actor_created_changes(None, &mut ids);
    assert!(!complete && ids.is_empty());

    let reference = world.place(item, None, [0.0; 3], [0.0; 3], 1).unwrap();
    let (added, complete) = world.non_actor_created_changes(Some(start), &mut ids);
    assert!(complete);
    assert_eq!(ids, [reference]);

    world.set_actor_pose(reference, Some(FormId(0x104)), [3.0, 4.0, 5.0], 1.5).unwrap();
    world.get(reference).unwrap().shot = true;
    let (posed, complete) = world.non_actor_created_changes(Some(added), &mut ids);
    assert!(complete);
    assert_eq!(ids, [reference]);
    let state = world.non_actor_created_ref(reference).unwrap();
    assert_eq!((state.cell, state.pos, state.rot[2], state.shot), (Some(FormId(0x104)), [3.0, 4.0, 5.0], 1.5, true));

    world.get(reference).unwrap().base = actor;
    let (as_actor, complete) = world.non_actor_created_changes(Some(posed), &mut ids);
    assert!(complete);
    assert_eq!(ids, [reference]);
    assert!(world.non_actor_created_ref(reference).is_none());
    world.get(reference).unwrap().base = item;
    world.set_deleted(reference, true).unwrap();
    let (deleted, complete) = world.non_actor_created_changes(Some(as_actor), &mut ids);
    assert!(complete);
    assert_eq!(ids, [reference]);
    assert!(world.non_actor_created_ref(reference).unwrap().deleted());

    let at = world.place_temporary_scene_base(
        alias, TemporarySceneBase { original: scenery, model_override: None }, None, [0.0; 3], [0.0; 3], 1,
    ).unwrap();
    let (before_overflow, complete) = world.non_actor_created_changes(Some(deleted), &mut ids);
    assert!(complete);
    assert!(!ids.is_empty() && ids.iter().all(|&id| id == at));
    assert_eq!(world.non_actor_created_ref(at).unwrap().base, alias);

    for i in 0..NON_ACTOR_CREATED_HISTORY {
        world.get(at).unwrap().pos[0] = i as f32;
        world.non_actor_created_gen(); // Publish each coalesced write without consuming the feed.
    }
    let (_, complete) = world.non_actor_created_changes(Some(before_overflow), &mut ids);
    assert!(complete && ids.len() == NON_ACTOR_CREATED_HISTORY);
    world.set_enabled(at, false).unwrap();
    let (latest, complete) = world.non_actor_created_changes(Some(before_overflow), &mut ids);
    assert!(!complete && ids.is_empty());
    assert_eq!(world.non_actor_created().map(|(id, _)| id).collect::<Vec<_>>(), [reference, at]);

    let restored = World::restore(&forms, &placed, &world.snapshot()).unwrap();
    let (restored_cursor, complete) = restored.non_actor_created_changes(Some(latest), &mut ids);
    assert!(!complete && ids.is_empty());
    assert!(restored.non_actor_created_ref(reference).is_none());
    assert_eq!(restored.deleted_base(reference), Some(item));
    let (_, complete) = restored.non_actor_created_changes(Some(restored_cursor), &mut ids);
    assert!(complete && ids.is_empty());
}
