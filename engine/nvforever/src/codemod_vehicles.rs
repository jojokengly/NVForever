//! Articulated multi-node `.glb` / `.gltf` & procedural vehicle renderer for
//! Code Mods 0.2 Phase 2D (`engine/nvforever`).
//!
//! Spawns each active vehicle from `Phase2dBridge::render_snapshot()`, tracks
//! named glTF child nodes (`part_name -> (Entity, base_transform)`), syncs the
//! chassis pose via similarity conjugation (`Rx(-90°) * q * Rx(+90°)`) so Y-up
//! `.glb` vehicles sit cleanly upright in Bevy space, and applies real-time
//! `set-part-transform` offsets for spinning wheels, steering wheels, rotors,
//! and aiming turrets.

use bevy::prelude::*;
use nvf_play::codemod_p2a::fnv_codemod::owned_handles::HandleToken;
use nvf_play::codemod_p2a::Phase2aBridge;
use nvf_play::codemod_p2d::{PartTransform, Phase2dBridge};
use std::collections::{BTreeMap, BTreeSet};

struct RenderedVehicle {
    root: Entity,
    asset: String,
    parts: BTreeMap<String, (Entity, Transform)>,
    ref_id: u32,
}

#[derive(Resource, Default)]
pub struct CodemodVehiclesRenderState {
    vehicles: BTreeMap<HandleToken, RenderedVehicle>,
}

impl CodemodVehiclesRenderState {
    pub(crate) fn editor_collider(&self, id: u32) -> Option<HandleToken> {
        self.vehicles.iter().find_map(|(&token, v)| (v.ref_id == id).then_some(token))
    }

    pub(crate) fn editor_token(&self, root: Entity) -> Option<HandleToken> {
        self.vehicles.iter().find_map(|(&token, v)| (v.root == root).then_some(token))
    }
}

fn view_rotation(q: [f32; 4]) -> Quat {
    let raw = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    let game_q = if raw.length_squared() > 1e-8 {
        raw.normalize()
    } else {
        Quat::IDENTITY
    };
    let z_to_y = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    (z_to_y * game_q * z_to_y.conjugate()).normalize()
}

fn chassis_transform(pos: [f32; 3], rot: [f32; 4]) -> Transform {
    Transform {
        translation: nvf_play::space::to_bevy(pos),
        rotation: view_rotation(rot),
        scale: Vec3::ONE,
    }
}

fn apply_part_override(base: Transform, ov: PartTransform) -> Transform {
    let delta_pos = nvf_play::space::to_bevy(ov.local_pos);
    let delta_rot = view_rotation(ov.local_rot);
    let scale = Vec3::new(
        base.scale.x * ov.local_scale[0],
        base.scale.y * ov.local_scale[1],
        base.scale.z * ov.local_scale[2],
    );
    Transform {
        translation: base.translation + delta_pos,
        rotation: (base.rotation * delta_rot).normalize(),
        scale,
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn drive_vehicles(
    (bridge2d, bridge2a, p4b): (
        Option<Res<Phase2dBridge>>,
        Option<Res<Phase2aBridge>>,
        Option<Res<nvf_play::codemod_p4b::Phase4bBridge>>,
    ),
    mut state: ResMut<CodemodVehiclesRenderState>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    (mut pbr_materials, mut asset_cache, mut inverse_bindposes): crate::codemod_gltf_pbr::CodemodGltfCacheParams,
    mut transforms: Query<&mut Transform>,
) {
    let Some(bridge2d) = bridge2d else { return };
    let snapshot = bridge2d.render_snapshot();
    let active_tokens: BTreeSet<HandleToken> = snapshot.iter().map(|v| v.token).collect();

    // 1. Despawn retired or unloaded vehicles cleanly.
    let stale: Vec<HandleToken> = state
        .vehicles
        .keys()
        .copied()
        .filter(|t| !active_tokens.contains(t))
        .collect();
    for tok in stale {
        if let Some(rv) = state.vehicles.remove(&tok) {
            commands.entity(rv.root).try_despawn();
        }
        if let Some(p4b) = p4b.as_deref() {
            p4b.unbind_vehicle_ref(tok);
        }
    }

    // 2. Spawn new vehicles and sync chassis + articulated part transforms.
    for item in snapshot {
        let tf = chassis_transform(item.pos, item.rot);
        let needs_spawn = match state.vehicles.get(&item.token) {
            Some(existing) => existing.asset != item.asset || existing.ref_id != item.phys_id,
            None => true,
        };
        if needs_spawn {
            if let Some(old) = state.vehicles.remove(&item.token) {
                commands.entity(old.root).try_despawn();
                if let Some(p4b) = p4b.as_deref() {
                    p4b.unbind_vehicle_ref(item.token);
                }
            }
            let lower = item.asset.to_ascii_lowercase();
            let (root, parts) = if (lower.ends_with(".glb") || lower.ends_with(".gltf"))
                && bridge2a.is_some()
            {
                let b2a = bridge2a.as_deref().unwrap();
                match crate::codemod_gltf::load_and_spawn_gltf(
                    &mut commands,
                    b2a,
                    &item.mod_id,
                    &item.asset,
                    None,
                    tf,
                    Visibility::Visible,
                    asset_cache.as_deref_mut(),
                    &mut meshes,
                    &mut materials,
                    pbr_materials.as_deref_mut(),
                    &mut images,
                    inverse_bindposes.as_deref_mut(),
                ) {
                    Ok(spawned) => spawned,
                    Err(e) => {
                        warn!(
                            "codemod[vehicles]: failed to load glTF {} for mod {}: {e}",
                            item.asset, item.mod_id
                        );
                        bridge2d.report_load_failed(item.token);
                        continue;
                    }
                }
            } else {
                let mesh_h = meshes.add(
                    crate::codemod_vfx::procedural_mesh(&item.asset)
                        .unwrap_or_else(|| Mesh::from(Cuboid::new(96.0, 48.0, 180.0))),
                );
                let mat_h = materials.add(StandardMaterial {
                    base_color: Color::srgb(0.65, 0.35, 0.18),
                    perceptual_roughness: 0.7,
                    ..default()
                });
                let e = commands
                    .spawn((Mesh3d(mesh_h), MeshMaterial3d(mat_h), tf, Visibility::Visible))
                    .id();
                (e, BTreeMap::new())
            };
            // [design] Target the real chassis. A second static picking box is
            // terrain to the vehicle's own suspension rays and contact solver.
            let ref_id = item.phys_id;
            if let Some(p4b) = p4b.as_deref() {
                p4b.bind_vehicle_ref(item.token, ref_id);
                p4b.update_bound_object_pose(ref_id, item.pos);
            }
            state.vehicles.insert(
                item.token,
                RenderedVehicle {
                    root,
                    asset: item.asset,
                    parts,
                    ref_id,
                },
            );
        }

        if let Some(rv) = state.vehicles.get_mut(&item.token) {
            if let Some(p4b) = p4b.as_deref() {
                p4b.update_bound_object_pose(rv.ref_id, item.pos);
            }
            if let Ok(mut root_tf) = transforms.get_mut(rv.root) {
                *root_tf = tf;
            }
            for (part_name, (entity, base_tf)) in &rv.parts {
                if let Some(ov) = item.part_transforms.get(part_name) {
                    if let Ok(mut part_tf) = transforms.get_mut(*entity) {
                        *part_tf = apply_part_override(*base_tf, *ov);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::codemod_p2a::fnv_codemod::modifiers::{
        InstanceGeneration, OwnerScope, SessionEpoch, TierKind,
    };
    use nvf_play::codemod_p2a::fnv_codemod::owned_handles::{HandleKind, OwnedResource};
    use nvf_play::codemod_p2a::fnv_codemod::phase2d::{
        DriveKind, Phase2dAction, Phase2dCommand, Phase2dHost, VehicleSpec,
    };
    use nvf_play::codemod_p2a::fnv_codemod::phase4b::{
        Phase4bCommand, Phase4bHost, VatsPartSpec, VatsTarget,
    };
    use nvf_play::codemod_p2a::fnv_codemod::ScopeEvent;

    #[test]
    fn spawned_vehicle_is_discovered_by_vats_and_cleaned_up_on_despawn() {
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "veh-vats-e2e",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(88).unwrap();
        let wp_tok = HandleToken::new(89).unwrap();

        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "buggy".into(),
                        name: "Test Buggy".into(),
                        asset: "procedural:box".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 900.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0, 0.0, -8.0],
                        wheels: vec![],
                        seats: vec![],
                        trunk_capacity: None,
                        tuning: None,
                    },
                },
            },
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: veh_tok,
                    vehicle_key: "buggy".into(),
                    pos: [0.0, 180.0, 40.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);

        let p4b = nvf_play::codemod_p4b::Phase4bBridge::new();
        p4b.execute(Phase4bCommand::RegisterVatsPart {
            owner: owner.clone(),
            token: wp_tok,
            target: VatsTarget::Vehicle(veh_tok),
            spec: VatsPartSpec {
                part_id: "engine".into(),
                display_name: "Engine Block".into(),
                bone_or_node: "Hood".into(),
                local_offset: [0.0, 0.0, 10.0],
                hit_radius: 20.0,
                hit_chance_mod: 0.0,
                damage_mult: 2.0,
                max_hp: 50.0,
                destructible: true,
            },
        })
        .unwrap();

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.insert_resource(p4b.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        // Match the body installed by the pre-physics bridge. These mounts
        // straddle the chassis, but lie inside the former picking proxy.
        let id = p2d.render_snapshot()[0].phys_id;
        let wheel = |x, y| fnv_phys::WheelSpec {
            mount: [x, y, -18.0],
            radius: 22.0,
            travel: 26.0,
            stiffness: 38_000.0,
            damping: 4_200.0,
            steerable: y > 0.0,
            driven: true,
            max_steer_rad: 0.55,
            grip: 2.2,
        };
        app.world_mut()
            .resource_mut::<nvf_play::phys::PhysState>()
            .world
            .add_vehicle(id, fnv_phys::VehicleSpawnSpec {
                drive_kind: fnv_phys::DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [42.0, 84.0, 14.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: vec![wheel(-46., 72.), wheel(46., 72.), wheel(-46., -68.), wheel(46., -68.)],
                tuning: Default::default(),
                position: [0., 180., 40.],
                rotation: [0., 0., 0., 1.],
            })
            .unwrap();
        app.update();

        // 2. Run production VATS candidate discovery (`classic_targets_for` via `classic_vats_discover_objects`).
        let discovered = {
            let mut phys = app.world_mut().resource_mut::<nvf_play::phys::PhysState>();
            nvf_play::vats_mode::classic_vats_discover_objects(
                1000.0,
                [0.0, 1.0, 0.0],
                Some(&p4b),
                &mut phys,
                [0.0, 0.0, 112.0],
            )
        };
        assert_eq!(discovered.len(), 1, "spawned vehicle with custom weakpoint must be discovered by VATS");
        let ref_id = discovered[0];
        assert_ne!(ref_id, veh_tok.get() as u32, "synthetic FormId must be distinct from raw HandleToken");
        assert_eq!(p4b.vehicle_token_for_ref(ref_id), Some(veh_tok));
        assert!(p4b.bound_object_pose(ref_id).is_some());

        assert_eq!(ref_id, id);
        assert_eq!(app.world().resource::<CodemodVehiclesRenderState>().editor_collider(id), Some(veh_tok));
        {
            let mut phys = app.world_mut().resource_mut::<nvf_play::phys::PhysState>();
            phys.world.step();
            let body = phys.world.vehicle_state(id).unwrap();
            assert!(body.wheels.iter().all(|wheel| !wheel.grounded));
            assert!(body.pos[2] <= 40., "rendering must not lift an airborne chassis");
        }

        // The bridge owns the physics body. The renderer only retires its binding.
        p2d.apply_actions(&[Phase2dAction::Scope(ScopeEvent::HandlesReleased {
            owner,
            released: vec![(veh_tok, OwnedResource::new(HandleKind::Vehicle, 0))],
        })]);
        app.update();

        assert_eq!(p4b.vehicle_token_for_ref(ref_id), None, "despawned vehicle binding must be removed");
        assert_eq!(p4b.bound_object_pose(ref_id), None, "despawned vehicle pose must be removed");
        let mut phys = app.world_mut().resource_mut::<nvf_play::phys::PhysState>();
        assert!(!phys.world.remove_ref(ref_id), "no duplicate static collider");
        assert!(phys.world.remove_vehicle(id), "physics retains ownership until its next sync");
    }
}
