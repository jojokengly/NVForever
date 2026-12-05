mod quarantine_controls {
    use super::*;
    include!("world_query_quarantine_tests.rs");
}

use crate::*;
use fnv_collide::{CollisionObject, Iso, Motion, Shape};
use rapier3d::prelude::*;

fn shape(motion:Motion) -> CollisionObject {
    CollisionObject {node:None,node_block:0,node_transform:Iso::IDENTITY,body_transform:Iso::IDENTITY,
        motion,layer:1,mass:10.,friction:0.5,restitution:0.,shape:Shape::Box {half_extents:[10.;3]}.into(),shell:0.,material:None,wind:false}
}
fn pose(id:u32, position:[f32;3])->RefPose {RefPose {form_id:id,position,rotation:[1.,0.,0.,0.,1.,0.,0.,0.,1.],scale:1.}}
fn world()->(PhysWorld,RigidBodyHandle) {
    let mut w=PhysWorld::new(PhysParams {gravity:0.,..Default::default()});
    w.add_ref(&pose(99,[1000.,0.,500.]),&[shape(Motion::Dynamic)]);
    w.add_ref(&pose(98,[0.;3]),&[CollisionObject {shape:Shape::Box {half_extents:[70.;3]}.into(),..shape(Motion::Static)}]);
    w.step();let handle=w.refs[&99][0];assert!(!w.w.bodies[handle].is_sleeping());assert_eq!(w.stats().bodies_awake,1);(w,handle)
}

#[test]
fn nonzero_user_torque_survives_query_and_produces_later_angular_motion() {
    let (mut w,h)=world();
    w.w.bodies[h].add_torque(rapier3d::math::Vector::new(1.,2.,3.),true);
    let torque=w.w.bodies[h].user_torque();let angular=w.w.bodies[h].angvel();let body=w.ref_bodies(99)[0];let steps=w.steps();
    assert!(torque.length_squared()>0.);
    for _ in 0..3 {w.mark_dirty_bodies();w.update_queries();assert_eq!(w.steps(),steps);assert_eq!(w.ref_bodies(99)[0],body);assert_eq!(w.w.bodies[h].user_torque(),torque);assert_eq!(w.w.bodies[h].angvel(),angular);}
    w.step();assert!((w.w.bodies[h].angvel()-angular).length_squared()>0.,"nonzero queued torque acts only on the later real step");
}

#[test]
fn actually_sleeping_body_struck_while_new_asleep_clutter_is_pending_keeps_both_intents() {
    let (mut w,h)=world();for _ in 0..240 {w.step();}
    assert!(w.w.bodies[h].is_sleeping(),"real simulation put the initially awake body to sleep");
    w.insert_ref(PreparedRef::new(&w.params,&pose(100,[3000.,0.,500.]),&[shape(Motion::Dynamic)]).asleep());
    let fresh=w.ref_bodies(100)[0];assert!(fresh.sleeping);assert!(!w.pending_sleep.is_empty());
    let sleeping=w.ref_bodies(99)[0];
    assert!(w.push_ref(99,sleeping.translation,[400.,0.,0.],1000.).is_some());
    assert!(w.struck.contains(&h));let pushed=w.ref_bodies(99)[0];assert!(!pushed.sleeping);assert!(pushed.linvel[0]>0.);
    let steps=w.steps();w.update_queries();assert_eq!(w.steps(),steps);assert_eq!(w.ref_bodies(99)[0],pushed);
    assert_eq!(w.ref_bodies(100)[0],fresh);assert!(w.pending_sleep.is_empty());
    w.step();assert!(w.ref_bodies(99)[0].translation[0]>pushed.translation[0]);assert_eq!(w.ref_bodies(100)[0],fresh);
}

#[test]
fn new_real_position_and_velocity_kinematic_contacts_keep_unintegrated_motion_targets() {
    for position_based in [true,false] {
        let (mut w,_)=world();
        let builder=if position_based {RigidBodyBuilder::kinematic_position_based()} else {RigidBodyBuilder::kinematic_velocity_based()};
        let h=w.insert_body(builder.translation(rapier3d::math::Vector::new(0.,0.,1.15)));
        let collider=w.w.insert_collider(ColliderBuilder::cuboid(0.25,0.25,0.25).active_collision_types(ActiveCollisionTypes::all()),Some(h));
        if position_based {w.w.bodies[h].set_next_kinematic_translation(rapier3d::math::Vector::new(1.,0.,1.15));}
        else {w.w.bodies[h].set_linvel(rapier3d::math::Vector::new(0.5,0.,0.),false);}
        let current=*w.w.bodies[h].position();let target=*w.w.bodies[h].next_position();let velocity=w.w.bodies[h].linvel();let steps=w.steps();
        w.mark_dirty_bodies();w.update_queries();
        assert_eq!(w.steps(),steps);assert_eq!(*w.w.bodies[h].position(),current);assert_eq!(w.w.bodies[h].linvel(),velocity);
        assert!(w.w.contact_pairs_with(collider).next().is_some(),"real narrow-phase contact with the fixed support");
        assert_eq!(w.stats().bodies_awake,2,"old dynamic plus new real kinematic registered");
        assert_eq!(*w.w.bodies[h].next_position(),target,"query cannot consume a queued position target");
        w.step();assert!(w.w.bodies[h].position().translation.x>current.translation.x);
    }
}

#[test]
fn hitvol_only_dirty_skips_character_refresh_but_flushes_for_casts() {
    let mut w = PhysWorld::new(PhysParams { gravity: 0.0, ..Default::default() });
    w.add_ref(&pose(98, [0.0, 0.0, -70.0]), &[CollisionObject { shape: Shape::Box { half_extents: [500.0, 500.0, 70.0] }.into(), ..shape(Motion::Static) }]);
    let mut ch = w.add_character(1, CharacterParams::default(), [0.0, 0.0, 0.5]);
    w.step();
    let before = w.refresh_stats();
    // Moving an actor hit volume marks only HitVolume dirty.
    w.set_actor_volume(200, HitVolume { feet: [200.0, 0.0, 0.0], radius: 22.0, height: 120.0, dead: false });
    let _ = w.move_character(&mut ch, CharacterInput { velocity: [100.0, 0.0], ..Default::default() });
    let after_move = w.refresh_stats();
    assert_eq!(after_move.refreshes, before.refreshes, "character move must skip HitVolume-only broad-phase refresh");
    // A subsequent raycast (`Cast`) still flushes the pending hit volume and hits it.
    let hit = w.queries().ray([100.0, 0.0, 60.0], [1.0, 0.0, 0.0], 200.0, &Filter::default());
    assert!(hit.is_some_and(|h| matches!(h.owner, Owner::Actor { form_id: 200, .. })), "cast must flush pending hit volume");
    let after_cast = w.refresh_stats();
    assert_eq!(after_cast.refreshes, before.refreshes + 1);
}


#[test]
fn unchanged_part_updates_match_unconditional_standalone_submissions() {
    fn ray_bits(hit: RayHit) -> (Owner, u32, [u32; 3], [u32; 3], Option<u32>, u32) {
        (hit.owner, hit.distance.to_bits(), hit.point.map(f32::to_bits), hit.normal.map(f32::to_bits), hit.material, hit.shell.to_bits())
    }

    fn sweep_bits(hit: SweepHit) -> (Owner, u32, [u32; 3], [u32; 3]) {
        (hit.owner, hit.fraction.to_bits(), hit.point.map(f32::to_bits), hit.normal.map(f32::to_bits))
    }

    fn compare(optimized: &mut PhysWorld, oracle: &mut PhysWorld) {
        let floor = [80.0, 20.0, 100.0];
        let filter = Filter::default();
        let toward_actor = [1.0, 0.0, 0.0];
        let actor_ray = [-80.0, 0.0, 32.0];
        assert_eq!(
            optimized.queries_for_ray(actor_ray, toward_actor, 200.0, &filter).ray(actor_ray, toward_actor, 200.0, &filter).map(ray_bits),
            oracle.queries_for_ray(actor_ray, toward_actor, 200.0, &filter).ray(actor_ray, toward_actor, 200.0, &filter).map(ray_bits),
        );
        let a = optimized.queries();
        let b = oracle.queries();
        let down = [0.0, 0.0, -1.0];
        let floor_hit = a.ray(floor, down, 200.0, &filter).unwrap();
        assert_eq!(floor_hit.material, Some(11));
        assert_eq!(Some(ray_bits(floor_hit)), b.ray(floor, down, 200.0, &filter).map(ray_bits));
        for z in [20.0, 32.0, 70.0] {
            let origin = [-80.0, 0.0, z];
            assert_eq!(
                a.ray_all(origin, toward_actor, 200.0, &filter).into_iter().map(ray_bits).collect::<Vec<_>>(),
                b.ray_all(origin, toward_actor, 200.0, &filter).into_iter().map(ray_bits).collect::<Vec<_>>(),
            );
            let ball = Shape::Sphere { radius: 2.0 };
            let from = Iso { translation: origin, ..Iso::IDENTITY };
            assert_eq!(
                a.sweep(&ball, &from, [200.0, 0.0, 0.0], &filter).unwrap().map(sweep_bits),
                b.sweep(&ball, &from, [200.0, 0.0, 0.0], &filter).unwrap().map(sweep_bits),
            );
        }
    }

    let mut fast = PhysWorld::new(PhysParams { gravity: 0.0, ..Default::default() });
    let mesh = Shape::TriMesh {
        vertices: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 100.0, 0.0], [0.0, 100.0, 0.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
        materials: vec![11, 22],
    };
    fast.add_ref(&pose(98, [0.0; 3]), &[CollisionObject { shape: mesh.into(), ..shape(Motion::Static) }]);
    let mut slow = fast.snapshot();
    slow.skip_unchanged_hitvol_parts = false;
    let torso = PartCapsule { part: 2, a: [0.0, 0.0, 20.0], b: [0.0, 0.0, 45.0], radius: 10.0 };
    let arm = PartCapsule { part: 4, a: [3.0, -4.0, 68.0], b: [5.0, 4.0, 72.0], radius: 5.0 };
    let mut volume = HitVolume { feet: [0.0; 3], radius: 15.0, height: 90.0, dead: false };

    for w in [&mut fast, &mut slow] {
        // Two coincident actors and two coincident segments exercise tie-breaking
        // independently of broad-phase traversal.
        w.set_actor_parts(202, volume, &[torso, arm, torso]);
        w.set_actor_parts(201, volume, &[torso, arm, torso]);
    }
    compare(&mut fast, &mut slow);
    let hit = fast.queries().ray([-80.0, 0.0, 32.0], [1.0, 0.0, 0.0], 200.0, &Filter::default()).unwrap();
    assert!(matches!(hit.owner, Owner::Actor { form_id: 201, part: 2, .. }));

    let before = fast.refresh_stats();
    let arm_moved = PartCapsule { a: [8.0, -4.0, 68.0], ..arm };
    for w in [&mut fast, &mut slow] {
        w.set_actor_parts(201, volume, &[torso, arm_moved, torso]);
    }
    assert_eq!(fast.refresh_stats().hitvol_written - before.hitvol_written, 1);
    assert_eq!(fast.refresh_stats().hitvol_skipped - before.hitvol_skipped, 2);
    compare(&mut fast, &mut slow);

    // Several incoming radii cross 0.5 relative to the retained shape, but each
    // comparison is against the preceding request. Submit twice before one cast.
    for radius in [10.25, 10.5, 10.75, 10.125] {
        for w in [&mut fast, &mut slow] {
            let requested = PartCapsule { radius, ..torso };
            w.set_actor_parts(201, volume, &[requested, arm, torso]);
            w.set_actor_parts(201, volume, &[requested, arm_moved, torso]);
        }
        compare(&mut fast, &mut slow);
    }

    volume.feet[0] = 20.25;
    for w in [&mut fast, &mut slow] {
        w.set_actor_parts(201, volume, &[torso, arm, torso]);
        w.step();
    }
    compare(&mut fast, &mut slow);

    volume.dead = true;
    for w in [&mut fast, &mut slow] {
        w.set_actor_parts(201, volume, &[arm, torso]); // Replacement and changed segment IDs.
        w.set_actor_parts(202, volume, &[PartCapsule { radius: f32::NAN, ..arm }]); // Whole-volume fallback.
    }
    compare(&mut fast, &mut slow);

    // Compare the inline sizes against the old precomputed vector in both kinds
    // of actor, with the same pose skipping rules in each world.
    for standalone in [false, true] {
        let mut inline = PhysWorld::new(PhysParams { gravity: 0.0, ..Default::default() });
        inline.set_standalone_hit_volumes(standalone);
        inline.add_ref(&pose(98, [0.0; 3]), &[CollisionObject {
            shape: Shape::TriMesh {
                vertices: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 100.0, 0.0], [0.0, 100.0, 0.0]],
                triangles: vec![[0, 1, 2], [0, 2, 3]],
                materials: vec![11, 22],
            }.into(),
            ..shape(Motion::Static)
        }]);
        let mut prepared = inline.snapshot();
        let mut v = HitVolume { feet: [0.0; 3], radius: 15.0, height: 90.0, dead: false };
        let signed = PartCapsule { a: [-0.0, 0.0, 20.0], ..torso };
        let long = PartCapsule { b: [0.0, 0.0, 48.0], ..torso };
        let invalid = PartCapsule { radius: f32::NAN, ..arm };
        for (i, parts) in [
            vec![torso, arm], vec![signed, arm], vec![long, arm], vec![torso, arm],
            vec![arm, torso], vec![invalid, torso], vec![invalid], vec![torso, arm],
        ].iter().enumerate() {
            v.dead = i >= 5;
            v.feet[0] = if i >= 4 { 20.25 } else { 0.0 };
            for _ in 0..2 {
                inline.set_actor_parts(201, v, parts);
                prepared.set_actor_parts_with_prepared_sizes(201, v, parts);
                assert_eq!(inline.hitvol_pending, prepared.hitvol_pending);
                assert_eq!(inline.hitvol_pose_epoch, prepared.hitvol_pose_epoch);
                assert_eq!(inline.hitvol_colliders_changed, prepared.hitvol_colliders_changed);
            }
            let sizes: Vec<_> = inline.actors[&201].requested_sizes().collect();
            assert_eq!(sizes, prepared.actors[&201].requested_sizes().collect::<Vec<_>>());
            compare(&mut inline, &mut prepared);
            for &(handle, _, _, _) in &sizes {
                let a = inline.w.colliders[handle].position();
                let b = prepared.w.colliders[handle].position();
                assert_eq!(a.translation.to_array().map(f32::to_bits), b.translation.to_array().map(f32::to_bits));
                assert_eq!(a.rotation.to_array().map(f32::to_bits), b.rotation.to_array().map(f32::to_bits));
            }
            inline.step();
            prepared.step();
            compare(&mut inline, &mut prepared);
        }
    }
}
