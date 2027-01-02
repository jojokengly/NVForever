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

/// A created reference taken out whole leaves nothing in the indices, and its number can be
/// given to another; a placed reference's number and one never given are left alone.
#[test]
fn a_removed_created_reference_frees_its_number() {
    let mut forms = FormStore::default();
    let (item, other, cell) = (FormId(0x0001_0001), FormId(0x0001_0003), FormId(0x200));
    forms.sigs.insert(item, *b"MISC");
    forms.sigs.insert(other, *b"ACTI");
    let placed = RefTable::default();
    let mut w = World::new(&forms, &placed, SimConfig::default());
    let id = w.place(item, Some(cell), [1.0; 3], [0.0; 3], 3).unwrap();
    w.set_default_open(id, true).unwrap();
    let in_cell = |w: &World| {
        let mut out = Vec::new();
        w.changed_in_cell(cell, &mut out);
        out
    };
    assert_eq!(in_cell(&w), [id]);
    let (drawn, serial) = (w.non_actor_created_gen(), w.presence_serial());

    assert!(w.remove_created(id));
    assert!(w.peek(id).is_none() && w.get(id).is_err());
    assert_eq!((w.created().count(), w.non_actor_created().count()), (0, 0));
    assert!(in_cell(&w).is_empty());
    assert!(w.non_actor_created_gen() != drawn && w.presence_serial() > serial, "the drawing and presence readers see it go");
    assert!(!w.remove_created(id), "once");
    assert!(!w.remove_created(FormId::PLAYER_REF));

    w.place_as(id, other, None, [2.0; 3], [0.0; 3]).unwrap();
    let s = w.peek(id).unwrap();
    assert_eq!((s.base, s.count, s.pos), (other, 1, [2.0; 3]));
    assert!(!w.default_open(id), "nothing of the old one is left");
}

/// [`World::created_actors`] is what looking through every created reference finds, in the
/// same order, whatever was made, deleted, brought back, retired, taken out and given another
/// base before, and whatever forms came and went, asked often or seldom.
#[test]
fn created_actors_are_those_a_look_through_every_created_reference_finds() {
    const BASES: [(FormId, [u8; 4]); 6] = [
        (FormId(0x101), *b"NPC_"),
        (FormId(0x102), *b"CREA"),
        (FormId(0x103), *b"LVLN"),
        (FormId(0x104), *b"LVLC"),
        (FormId(0x105), *b"MISC"),
        (FormId(0x106), *b"ACTI"),
    ];
    // A form of the running game alone: an actor, an item, or not there.
    const RUNTIME: FormId = FormId(0x107);
    fn plain(w: &World) -> Vec<FormId> {
        let actor = |base| matches!(w.forms.sig(base).as_ref(), Some(b"NPC_" | b"CREA" | b"LVLN" | b"LVLC"));
        w.created().filter(|(_, s)| !s.deleted() && actor(s.base)).map(|(id, _)| id).collect()
    }
    let placed = RefTable::default();
    let mut most = 0;
    for seed in 0..60u32 {
        let mut state = seed;
        let mut draw = |n: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) % n
        };
        let mut forms = FormStore::default();
        forms.sigs.extend(BASES);
        let mut w = World::new(&forms, &placed, SimConfig::default());
        let mut made: Vec<FormId> = Vec::new();
        // Seldom asked, more is noted than there are references.
        let ask_one_in = [1, 4, 90][seed as usize % 3];
        for _ in 0..400 {
            let base = BASES[draw(6) as usize].0;
            if made.is_empty() || draw(4) == 0 {
                made.push(w.place(base, None, [0.0; 3], [0.0; 3], 1).unwrap());
            }
            let one = made[draw(made.len() as u32) as usize];
            match draw(12) {
                0 => {
                    assert!(w.remove_created(one));
                    // A co-op guest gives the number again.
                    if draw(2) == 0 {
                        w.place_as(one, base, None, [1.0; 3], [0.0; 3]).unwrap();
                    } else {
                        made.retain(|m| *m != one);
                    }
                }
                1 => {
                    w.set_deleted(one, true).unwrap();
                    assert!(w.retire_deleted(one));
                    made.retain(|m| *m != one);
                }
                2..=4 => w.set_deleted(one, draw(2) == 0).unwrap(),
                // SetBaseForm.
                5 => w.get(one).unwrap().base = base,
                6 => w.get(one).unwrap().base = RUNTIME,
                7 if draw(4) == 0 => forms.remove_runtime_base(RUNTIME),
                8 if draw(4) == 0 => {
                    let sig = [*b"NPC_", *b"MISC"][draw(2) as usize];
                    forms.upsert_runtime_base(crate::forms::BaseForm { id: RUNTIME, sig, edid: None, name: None, script: None, prompt: None, voice_filter: false, data: BaseData::Static });
                }
                _ => w.get(one).unwrap().pos[0] += 1.0,
            }
            if draw(ask_one_in) == 0 {
                let want = plain(&w);
                assert_eq!(w.created_actors(), want, "seed {seed}");
                assert_eq!(w.created_actors(), want, "seed {seed}, asked again");
                most = most.max(want.len());
            }
        }
        // A restored world starts a set of its own.
        let again = World::restore(&forms, &placed, &w.snapshot()).unwrap();
        assert_eq!(again.created_actors(), plain(&again), "seed {seed}, restored");
    }
    assert!(most > 5, "at most {most} actors at once");
}

/// Items made and moved after the actors leave nothing to look through: the set holds the
/// actors alone, and only what was written since is read again.
#[test]
fn the_set_of_created_actors_holds_no_items() {
    let mut forms = FormStore::default();
    let (item, npc) = (FormId(0x0001_0001), FormId(0x0001_0002));
    forms.sigs.insert(item, *b"MISC");
    forms.sigs.insert(npc, *b"NPC_");
    let placed = RefTable::default();
    let mut w = World::new(&forms, &placed, SimConfig::default());
    for _ in 0..200 {
        w.place(item, None, [0.0; 3], [0.0; 3], 1).unwrap();
    }
    let actor = w.place(npc, None, [0.0; 3], [0.0; 3], 1).unwrap();
    assert_eq!(w.created_actors(), [actor]);
    let noted = |w: &World| {
        let idx = w.created_actor_index.lock().unwrap();
        (idx.built, idx.actors.len(), idx.dirty.len())
    };
    assert_eq!(noted(&w), (true, 1, 0));
    w.get(actor).unwrap().pos[0] = 5.0;
    let _ = w.get(FormId::PLAYER_REF);
    assert_eq!(noted(&w), (true, 1, 1), "a placed reference or the player is not noted");
    assert_eq!(w.created_actors(), [actor]);
    assert_eq!(noted(&w), (true, 1, 0));
}
