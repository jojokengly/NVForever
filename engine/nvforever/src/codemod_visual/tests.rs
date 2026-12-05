use super::*;
use bevy::{ecs::system::RunSystemOnce, time::TimeUpdateStrategy, transform::TransformPlugin};
use fnv_game::nif_blocks::{ModelView, SceneEdit};
use nvf_assets::{
    actor::{ActorCtx, ActorParts, PreparedSkeleton, spawn_actor},
    model::ModelCtx,
};
use nvf_play::hitvol::ActorParts as HitParts;
use nvf_play::{codemods::Launch, control::Pov, script::fixtures};

const CAPE_COMPONENT: &[u8] =
    include_bytes!("../../../../examples/codemods/cape/test-component.wasm");
const CAPE_MANIFEST: &str = include_str!("../../../../examples/codemods/cape/codemod.toml");
const CAPE_NIF: &[u8] = include_bytes!("../../../../examples/codemods/cape/cape.nif");
const ANCHOR: &str = "Bip01 Spine2";

fn spawn_rig(
    mut commands: Commands,
    mut parts: ResMut<ActorParts>,
    mut models: ModelCtx,
) -> Entity {
    let mut ctx = ActorCtx {
        cache: &mut parts,
        models: &mut models,
    };
    let part = ctx
        .part("meshes/cape.nif")
        .expect("decode and prepare the synthetic cape");
    assert!(!part.shapes.is_empty());
    assert_eq!(part.extra_data.float_data(None, "gravity"), Some(368.0));
    let skel = Arc::new(PreparedSkeleton {
        names: vec![Some("Actor Root".into()), Some(ANCHOR.into())],
        parents: vec![None, Some(0)],
        locals: vec![Transform::IDENTITY, Transform::from_xyz(0., 0., 90.)],
        by_name: [(ANCHOR.into(), 1)].into(),
        ..default()
    });
    let root = commands
        .spawn(Transform::from_rotation(Quat::from_rotation_x(
            -std::f32::consts::FRAC_PI_2,
        )))
        .id();
    let uses = [PartUse {
        part,
        materials: vec![],
        layers: vec![],
        meshes: vec![],
        hidden_shapes: vec![],
        hidden_indices: vec![],
        allow_partial_skin: false,
        by_ancestor: false,
        no_shadow: false,
    }];
    let actor = spawn_actor(&mut commands, root, Transform::IDENTITY, &skel, &uses);
    assert!(
        !actor.drawn.is_empty(),
        "the armor must really skin to the actor"
    );
    worn_model_extras(&mut commands, &actor, PLAYER, &uses, |_| {
        Some(FormId(0x01000800))
    });
    commands
        .entity(actor.root)
        .insert(nvf_play::RefVisual(PLAYER));
    commands.insert_resource(PlayerBody::synthetic_script_models(
        (
            actor.root,
            ActorRig {
                reference: PLAYER,
                base: FormId::PLAYER_BASE.0,
                body: FormId::PLAYER_BASE.0,
                skeleton: "authored.nif".into(),
                skel,
                nodes: actor.nodes,
                base_scale: 1.0,
            },
        ),
        None,
    ));
    actor.root
}

fn scene(app: &mut App, read: impl FnOnce(&mut fnv_game::nif_blocks::SceneMirror)) {
    read(
        &mut app
            .world_mut()
            .resource_mut::<ScriptState>()
            .rt
            .as_mut()
            .unwrap()
            .game
            .scene,
    );
}

#[test]
fn codemod_cape_runs_in_production_mirror_and_bone_override_schedule() {
    let (mut app, files) = crate::outfits::tests::asset_fixture_with(|data| {
        std::fs::write(data.join("meshes/cape.nif"), CAPE_NIF).unwrap();
    });
    app.add_plugins((
        MinimalPlugins,
        TransformPlugin,
        crate::nif_mirror::NifMirrorPlugin,
        crate::limbs::LimbsPlugin,
    ))
    .insert_resource(PlayerControl {
        pov: Pov::Third,
        ..default()
    })
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(
        1.0 / 60.0,
    )));
    let package = tempfile::tempdir().unwrap();
    std::fs::write(package.path().join("codemod.toml"), CAPE_MANIFEST).unwrap();
    std::fs::write(package.path().join("mod.wasm"), CAPE_COMPONENT).unwrap();
    let mut launch = Launch::discover(
        None,
        Arc::new(fnv_vfs::Vfs::open(files.path(), &[]).unwrap()),
        &[],
        Some(package.path()),
    )
    .unwrap();
    install(&mut app, &mut launch);
    fixtures::insert_codemod_save_fixture(&mut app, &launch);
    app.world_mut()
        .spawn((Transform::from_xyz(0., 105., 180.), PlayerCamera));
    let root = app.world_mut().run_system_once(spawn_rig).unwrap();
    let host = nvf_play::codemods::visual_host(app.world().resource::<ScriptState>()).unwrap();
    assert!(host.lock().unwrap().visual_active("cape"));
    let skel = app.world().get::<LiveSkeleton>(root).unwrap();
    let anchor = skel.bone(ANCHOR).unwrap();
    let bones: [_; 4] = std::array::from_fn(|i| {
        let index = skel.bone(&format!("Cape{}", i + 1)).unwrap();
        let bone = skel.get(index).unwrap();
        (index, bone.entity, bone.bind)
    });
    let (_, rig) = app.world().resource::<PlayerBody>().third_rig().unwrap();
    app.world_mut().entity_mut(root).insert((
        rig,
        InheritedVisibility::VISIBLE,
        crate::limbs::LimbRig {
            data: FormId(1),
            chains: vec![(
                0,
                fnv_combat::data::Limb::Torso,
                vec![bones[0].1, bones[1].1],
                None,
            )],
            radii: vec![],
        },
    ));
    app.init_resource::<HitParts>();
    scene(&mut app, |scene| scene.watch(FormId::PLAYER_REF));
    app.update();

    let mut previous: Option<[Vec3; 4]> = None;
    let mut moved = [false; 4];
    for frame in 0..12 {
        let translation = [frame as f32 * 0.25, 0.0, 90.0];
        scene(&mut app, |scene| {
            scene.push_edit(SceneEdit::ForModel {
                view: ModelView::ThirdPerson,
                edit: Box::new(SceneEdit::Translation {
                    r: FormId::PLAYER_REF,
                    node: ANCHOR.into(),
                    v: translation,
                }),
            });
        });
        app.update();
        let world = app.world();
        let base = world.resource::<BoneOverrides>();
        assert_eq!(
            base.local_transform(root, anchor)
                .unwrap()
                .translation
                .to_array(),
            translation
        );
        let positions = bones.map(|(index, entity, bind)| {
            assert_eq!(base.local_transform(root, index), Some(bind));
            let parent = world.get::<ChildOf>(entity).unwrap().parent();
            let local = world.get::<Transform>(entity).unwrap();
            let applied = world.get::<GlobalTransform>(entity).unwrap().translation();
            let expected = world
                .get::<GlobalTransform>(parent)
                .unwrap()
                .transform_point(local.translation);
            assert!(
                applied.abs_diff_eq(expected, 0.0001),
                "the same frame propagated the overlay"
            );
            applied
        });
        let segment = &world.resource::<HitParts>().by_ref[&PLAYER].segments[0];
        let base_point = |index| {
            Vec3::from(space::to_game(
                base.world_transform(root, index).unwrap().translation,
            ))
        };
        assert!(Vec3::from(segment.a).abs_diff_eq(base_point(bones[0].0), 0.0001));
        assert!(Vec3::from(segment.b).abs_diff_eq(base_point(bones[1].0), 0.0001));
        if let Some(previous) = previous {
            for (i, (&previous, &current)) in previous.iter().zip(&positions).enumerate() {
                let step = current.distance(previous);
                assert!(
                    step < 10.0,
                    "Cape{} jumped {step} units in one frame",
                    i + 1
                );
                moved[i] |= step > 0.0001;
            }
        }
        previous = Some(positions);
        scene(&mut app, |scene| {
            let published = scene
                .node_for_model(FormId::PLAYER_REF, ModelView::ThirdPerson, ANCHOR)
                .unwrap();
            assert_eq!(published.translation, translation);
        });
    }
    assert_eq!(moved, [true; 4]);
    assert!(
        bones
            .iter()
            .all(|&(_, e, bind)| *app.world().get::<Transform>(e).unwrap() != bind)
    );
    assert!(
        host.lock().unwrap().visual_active("cape"),
        "the real Wasm tier is still active"
    );

    app.world_mut().resource_mut::<PlayerControl>().pov = Pov::First;
    app.update();
    for (_, entity, bind) in bones {
        assert_eq!(app.world().get::<Transform>(entity), Some(&bind));
    }
    app.world_mut().resource_mut::<PlayerControl>().pov = Pov::Third;
    app.update();
    assert_ne!(app.world().get::<Transform>(bones[0].1), Some(&bones[0].2));

    assert!(app.world_mut().despawn(root));
    app.update();
    assert!(
        app.world()
            .resource::<BoneOverrides>()
            .local_transform(root, anchor)
            .is_none()
    );
    let new_root = app.world_mut().run_system_once(spawn_rig).unwrap();
    app.update();
    let skel = app.world().get::<LiveSkeleton>(new_root).unwrap();
    let bone = skel.get(skel.bone("Cape1").unwrap()).unwrap();
    let (entity, bind) = (bone.entity, bone.bind);
    assert_ne!(app.world().get::<Transform>(entity), Some(&bind));
    host.lock().unwrap().shutdown();
    app.update();
    assert_eq!(app.world().get::<Transform>(entity), Some(&bind));
    assert!(!host.lock().unwrap().visual_active("cape"));
    assert!(app.world().resource::<VisualActors>().by_ref.is_empty());
}

#[test]
fn mirror_publishes_base_pose_even_across_a_visual_override() {
    use fnv_game::game::RunCtx;
    use fnv_script::vm::XVal;

    let (mut app, _files) = crate::outfits::tests::asset_fixture();
    app.add_plugins((
        TransformPlugin,
        crate::nif_mirror::NifMirrorPlugin,
        BoneOverridePlugin,
    ))
    .insert_resource(fixtures::over_plugins(&[]));
    let parent = app.world_mut().spawn(Transform::IDENTITY).id();
    let skel = Arc::new(PreparedSkeleton {
        names: vec![Some("Actor Root".into()), Some(ANCHOR.into())],
        parents: vec![None, Some(0)],
        locals: vec![Transform::IDENTITY, Transform::from_xyz(0., 0., 90.)],
        by_name: [(ANCHOR.into(), 1)].into(),
        ..default()
    });
    let actor = app
        .world_mut()
        .run_system_once(move |mut commands: Commands| {
            let actor = spawn_actor(&mut commands, parent, Transform::IDENTITY, &skel, &[]);
            commands.insert_resource(PlayerBody::synthetic_script_models(
                (
                    actor.root,
                    ActorRig {
                        reference: PLAYER,
                        base: FormId::PLAYER_BASE.0,
                        body: FormId::PLAYER_BASE.0,
                        skeleton: "".into(),
                        skel: skel.clone(),
                        nodes: actor.nodes.clone(),
                        base_scale: 1.0,
                    },
                ),
                None,
            ));
            actor
        })
        .unwrap();
    let root = actor.root;
    let bone = actor.nodes[1];
    app.world_mut()
        .resource_mut::<BoneOverrides>()
        .track_actor(root);
    app.add_systems(
        PostUpdate,
        (move |mut overrides: ResMut<BoneOverrides>| {
            overrides.set_local_override("authored", 0, root, 1, Transform::from_xyz(42., 0., 90.));
        })
        .in_set(BoneOverrideSystems::Visual),
    );
    scene(&mut app, |scene| scene.watch(FormId::PLAYER_REF));
    app.update();

    for x in [10.0, 20.0] {
        let world = app.world_mut();
        let mut script = world.resource_mut::<ScriptState>();
        let game = &mut script.rt.as_mut().unwrap().game;
        fnv_game::nvse::call(
            game,
            &RunCtx::default(),
            "setnifblocktranslation",
            Some(FormId::PLAYER_REF),
            &[
                XVal::Str(ANCHOR.into()),
                XVal::Num(x),
                XVal::Num(0.),
                XVal::Num(90.),
                XVal::Num(1.),
            ],
        )
        .unwrap()
        .unwrap();
        app.update();
        app.update(); // An unedited publication must also see the restored base.
        let world = app.world();
        let expected = Vec3::new(x as f32, 0., 90.);
        assert_eq!(
            world
                .resource::<BoneOverrides>()
                .local_transform(root, 1)
                .unwrap()
                .translation,
            expected
        );
        assert_eq!(
            world.get::<GlobalTransform>(bone).unwrap().translation().x,
            42.0
        );
        scene(&mut app, |scene| {
            assert_eq!(
                scene
                    .node_for_model(FormId::PLAYER_REF, ModelView::ThirdPerson, ANCHOR)
                    .unwrap()
                    .translation,
                expected.to_array()
            );
        });
    }
}

#[test]
fn codemod_world_queries_use_live_static_physics_and_water() {
    use fnv_phys::WaterArea;

    let mut world = World::new();
    let mut phys = PhysState::default();
    let heights = vec![0.0; fnv_world::land::SIDE * fnv_world::land::SIDE];
    phys.world.add_terrain((0, 0), &heights);
    phys.world.set_water(WaterArea::Exterior(0, 0), Some(64.0));
    world.insert_resource(phys);
    let start = wit_vec(Vec3::new(512.0, 512.0, 128.0));
    let end = wit_vec(Vec3::new(512.0, 512.0, -16.0));
    let adapter = Adapter::default();
    assert!(
        adapter.raycast(start, end).is_none(),
        "outside the render callback"
    );
    adapter.with_frame(&mut world, || {
        let hit = adapter
            .raycast(start, end)
            .expect("the segment hits static terrain");
        assert!(hit.point.z.abs() < 2.0);
        assert!(hit.normal.z > 0.99);
        assert_eq!(adapter.water_height_at(start), Some(64.0));
        assert_eq!(
            adapter.water_height_at(wit_vec(Vec3::new(-512.0, 512.0, 128.0))),
            None
        );
        assert!(adapter.raycast(start, start).is_none());
    });
}
