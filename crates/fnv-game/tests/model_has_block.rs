//! Source VM queries against authored published scene trees; no installed data.
use crate::common::model_has_block::*;
use fnv_game::game::{Game, GameSnapshot};
use fnv_game::nif_blocks::ModelView;
use fnv_script::vm::XVal;
use fnv_sim::{FormId, World};

#[test]
fn published_reference_names_are_exact_and_instance_local() {
    with_game(|g| {
        g.scene.set_tree(FIRST, tree("OwnedAttachment"));
        g.scene.set_tree(SECOND, tree("OtherAttachment"));
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::FirstPerson, tree("FirstOnly"));
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::ThirdPerson, tree("ThirdOnly"));
        g.scene.use_separate_player_models();
        assert_eq!(has(g, "OwnedRefA", "OwnedAttachment"), XVal::Num(1.0));
        assert_eq!(has(g, "OwnedRefB", "OwnedAttachment"), XVal::Num(0.0));
        assert_eq!(has(g, "OwnedRefA", "ownedattachment"), XVal::Num(0.0));
        assert_eq!(has(g, "OwnedRefA", "Missing"), XVal::Num(0.0));
        assert_eq!(has(g, "OwnedRefA", ""), XVal::Num(0.0));
        assert_eq!(has(g, "PlayerREF", "ThirdOnly"), XVal::Num(1.0));
        assert_eq!(has(g, "PlayerREF", "FirstOnly"), XVal::Num(0.0), "retain the mirror's existing default model");
        g.scene.set_tree(FIRST, tree(""));
        assert_eq!(has(g, "OwnedRefA", ""), XVal::Num(0.0), "retain the file helper's empty-name result even with an unnamed scene node");
        assert!(g.scene.take_edits().is_empty(), "queries do not queue scene edits");
    });
}

#[test]
fn source_vm_sees_insert_rename_and_remove_without_a_new_publication() {
    with_game(|g| {
        g.scene.set_tree(FIRST, tree("OwnedRoot"));
        assert_eq!(query(g, "InsertNode OwnedRefA 3 \"OwnedRoot|Added\"\nSetFunctionValue (ModelHasBlock OwnedRefA \"Added\")"), XVal::Num(1.0));
        assert_eq!(query(g, "OwnedRefA.RenameNifBlock \"Added\" \"Renamed\"\nSetFunctionValue (ModelHasBlock OwnedRefA \"Renamed\")"), XVal::Num(1.0));
        assert_eq!(has(g, "OwnedRefA", "Added"), XVal::Num(0.0));
        assert_eq!(query(g, "OwnedRefA.RemoveNifBlock \"Renamed\"\nSetFunctionValue (ModelHasBlock OwnedRefA \"Renamed\")"), XVal::Num(0.0));
        assert_eq!(has(g, "OwnedRefA", "OwnedRoot"), XVal::Num(1.0));
        assert_eq!(g.scene.take_edits().len(), 3, "only the three explicit mutations queue edits");
    });
}

#[test]
fn empty_and_invalid_objects_do_not_become_the_running_self() {
    with_game(|g| {
        g.scene.set_tree(FormId::PLAYER_REF, tree("SelfOnly"));
        g.scene.set_tree(FormId(0), tree("SelfOnly"));
        g.scene.set_tree(FormId(0xDEAD), tree("SelfOnly"));
        assert_eq!(has(g, "PlayerREF", "SelfOnly"), XVal::Num(1.0));
        assert_eq!(has(g, "empty", "SelfOnly"), XVal::Num(0.0));
        assert_eq!(has(g, "0", "SelfOnly"), XVal::Num(0.0));
        assert_eq!(has(g, "57005", "SelfOnly"), XVal::Num(0.0));
        assert_eq!(has(g, "OwnedModel", "SelfOnly"), XVal::Num(0.0));
        assert!(g.scene.take_edits().is_empty());
    });
}

#[test]
fn host_forget_and_save_restore_drop_session_model_publications() {
    with_game(|g| {
        g.scene.set_tree(FIRST, tree("SessionOnly"));
        assert_eq!(has(g, "OwnedRefA", "SessionOnly"), XVal::Num(1.0));
        g.scene.forget(FIRST);
        assert_eq!(has(g, "OwnedRefA", "SessionOnly"), XVal::Num(0.0), "unpublished model after unload");
        g.scene.set_tree(FIRST, tree("Rebuilt"));
        assert_eq!(has(g, "OwnedRefA", "Rebuilt"), XVal::Num(1.0));
        g.world.set_deleted(FIRST, true).unwrap();
        g.scene.forget(FIRST);
        assert_eq!(has(g, "OwnedRefA", "Rebuilt"), XVal::Num(0.0), "host removes a deleted reference's model");
        g.scene.set_tree(SECOND, tree("SavedSession"));
        assert_eq!(has(g, "OwnedRefB", "SavedSession"), XVal::Num(1.0));
        let bytes = serde_json::to_vec(&g.checked_snapshot().unwrap()).unwrap();
        let snapshot: GameSnapshot = serde_json::from_slice(&bytes).unwrap();
        let world = World::restore(g.world.forms, g.world.placed, &snapshot.sim).unwrap();
        let mut back = Game::restore(g.data, world, g.cfg, &snapshot).unwrap();
        assert_eq!(has(&mut back, "OwnedRefB", "SavedSession"), XVal::Num(0.0));
        assert_eq!(has(g, "OwnedRefB", "SavedSession"), XVal::Num(1.0), "saving does not mutate the running mirror");
        back.scene.set_tree(SECOND, tree("AfterLoad"));
        assert_eq!(has(&mut back, "OwnedRefB", "AfterLoad"), XVal::Num(1.0));
    });
}

#[test]
fn base_weapon_insert_node_replays_into_equipped_player_weapon_and_pc_model_selector() {
    with_game(|g| {
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::FirstPerson, tree("##SightingNode"));
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::ThirdPerson, tree("##SightingNode"));
        g.scene.use_separate_player_models();

        // Base weapon form InsertNode before equipping replays into PlayerREF once equipped.
        g.world.add_item(FormId::PLAYER_REF, RIFLE, 1).unwrap();

        assert_eq!(query(g, "InsertNode OwnedRifle 3 \"##SightingNode|^##ISMover\"\nSetFunctionValue (ModelHasBlock OwnedRifle \"##ISMover\")"), XVal::Num(1.0));
        assert_eq!(has(g, "PlayerREF", "##ISMover"), XVal::Num(0.0), "not equipped yet");

        g.world.equip(FormId::PLAYER_REF, RIFLE).unwrap();
        g.tick();
        assert_eq!(has(g, "PlayerREF", "##ISMover"), XVal::Num(1.0), "replayed into equipped player weapon tree (3P default)");
        assert_eq!(query(g, "SetFunctionValue (ModelHasBlock PlayerREF \"##ISMover\" 2)"), XVal::Num(1.0), "replayed into FirstPerson (pcModel=2)");
        assert!(
            g.scene.take_edits().iter().any(|e| matches!(e, fnv_game::nif_blocks::SceneEdit::ForModel { view: ModelView::FirstPerson, edit } if matches!(edit.as_ref(), fnv_game::nif_blocks::SceneEdit::Insert { r, target, name, as_parent: true } if *r == FormId::PLAYER_REF && target == "##SightingNode" && name == "##ISMover"))),
            "queued as-parent Insert edit on PlayerREF FirstPerson"
        );
    });
}

#[test]
fn base_weapon_attach_model_without_pipe_replays_into_equipped_player_weapon_and_detaches_on_unequip() {
    with_game(|g| {
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::FirstPerson, tree("Weapon"));
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::ThirdPerson, tree("Weapon"));
        g.scene.use_separate_player_models();
        g.scene.set_model_nodes(
            "opt/lens.nif",
            vec![
                fnv_game::nif_blocks::SceneNode {
                    name: "LensRoot".into(),
                    parent: None,
                    translation: [0.0; 3],
                    rotation: [0.0; 3],
                    scale: 1.0,
                    flags: 0,
                    material: None,
                    info: None,
                },
                fnv_game::nif_blocks::SceneNode {
                    name: "NewIS".into(),
                    parent: Some(0),
                    translation: [0.0; 3],
                    rotation: [0.0; 3],
                    scale: 1.0,
                    flags: 0,
                    material: None,
                    info: None,
                },
            ],
        );

        g.world.add_item(FormId::PLAYER_REF, RIFLE, 1).unwrap();
        // Bare model path (no `|`) attaches to the weapon's root node ("Weapon" on PlayerREF).
        query(g, "AttachModel OwnedRifle 1 \"opt\\lens.nif\"");
        let _ = g.scene.take_attachment_changes();
        assert_eq!(has(g, "PlayerREF", "LensRoot"), XVal::Num(0.0), "not equipped yet");

        g.world.equip(FormId::PLAYER_REF, RIFLE).unwrap();
        g.tick();
        assert_eq!(query(g, "SetFunctionValue (ModelHasBlock PlayerREF \"LensRoot\" 2)"), XVal::Num(1.0));
        assert_eq!(query(g, "SetFunctionValue (ModelHasBlock PlayerREF \"NewIS\" 2)"), XVal::Num(1.0));
        let changes = g.scene.take_attachment_changes();
        assert!(
            changes.iter().any(|c| c.reference == FormId::PLAYER_REF
                && c.view == ModelView::FirstPerson
                && c.target == "Weapon"
                && c.model == "opt\\lens.nif"
                && c.mode == 3),
            "expected FirstPerson Weapon attachment on equip, got {changes:?}"
        );

        // Unequipping detaches the replayed base-weapon model cleanly (mode = 2).
        g.world.unequip(FormId::PLAYER_REF, RIFLE).unwrap();
        g.tick();
        let detach = g.scene.take_attachment_changes();
        assert!(
            detach.iter().any(|c| c.reference == FormId::PLAYER_REF
                && c.view == ModelView::FirstPerson
                && c.target == "Weapon"
                && c.model == "opt\\lens.nif"
                && c.mode == 2),
            "expected FirstPerson Weapon detach on unequip, got {detach:?}"
        );
    });
}

#[test]
fn swapping_between_weapons_sharing_attach_model_reattaches_fresh_nodes() {
    with_game(|g| {
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::FirstPerson, tree("Weapon"));
        g.scene.set_tree_for(FormId::PLAYER_REF, ModelView::ThirdPerson, tree("Weapon"));
        g.scene.use_separate_player_models();
        g.scene.set_model_nodes(
            "opt/lens.nif",
            vec![
                fnv_game::nif_blocks::SceneNode {
                    name: "LensRoot".into(),
                    parent: None,
                    translation: [0.0; 3],
                    rotation: [0.0; 3],
                    scale: 1.0,
                    flags: 0,
                    material: None,
                    info: None,
                },
                fnv_game::nif_blocks::SceneNode {
                    name: "NewIS".into(),
                    parent: Some(0),
                    translation: [0.0; 3],
                    rotation: [0.0; 3],
                    scale: 1.0,
                    flags: 0,
                    material: None,
                    info: None,
                },
            ],
        );

        g.world.add_item(FormId::PLAYER_REF, RIFLE, 1).unwrap();
        g.world.add_item(FormId::PLAYER_REF, RIFLE2, 1).unwrap();
        query(g, "AttachModel OwnedRifle 1 \"opt\\lens.nif\"");
        query(g, "AttachModel OwnedRifle2 1 \"opt\\lens.nif\"");
        let _ = g.scene.take_attachment_changes();

        g.world.equip(FormId::PLAYER_REF, RIFLE).unwrap();
        g.tick();
        let _ = g.scene.take_attachment_changes();
        // Mutate the attached node name on RIFLE (as B42 Optics does on first ADS).
        query(g, "PlayerREF.RenameNifBlock \"NewIS\" \"##SightingNode\" 2");
        assert_eq!(query(g, "SetFunctionValue (ModelHasBlock PlayerREF \"NewIS\" 2)"), XVal::Num(0.0));

        // Swapping directly to RIFLE2 (which shares the same AttachModel NIF) must detach
        // the mutated instance (mode 2) and attach a fresh one (mode 3) so NewIS is present.
        g.world.equip(FormId::PLAYER_REF, RIFLE2).unwrap();
        g.tick();
        let changes: Vec<u8> = g
            .scene
            .take_attachment_changes()
            .into_iter()
            .filter(|c| {
                c.reference == FormId::PLAYER_REF
                    && c.view == ModelView::FirstPerson
                    && c.target == "Weapon"
                    && c.model == "opt\\lens.nif"
            })
            .map(|c| c.mode)
            .collect();
        assert_eq!(changes, vec![2, 3], "expected detach (2) then re-attach (3) on weapon swap");
        assert_eq!(
            query(g, "SetFunctionValue (ModelHasBlock PlayerREF \"NewIS\" 2)"),
            XVal::Num(1.0),
            "fresh attached model must restore NewIS after swapping weapons"
        );
    });
}
