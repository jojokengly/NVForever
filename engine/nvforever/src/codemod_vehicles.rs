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
use nvf_codemods::codemod_p2a::fnv_codemod::owned_handles::HandleToken;
use nvf_codemods::codemod_p2a::fnv_codemod::phase2d::{ModelForward, ModelTransform};
use nvf_codemods::codemod_p2a::Phase2aBridge;
use nvf_codemods::codemod_p2d::{PartTransform, Phase2dBridge};
use std::collections::{BTreeMap, BTreeSet};

/// Synthetic world-reference FormID base for spawned Code Mods vehicles so VATS
/// object targeting maps `FormId -> HandleToken` without aliasing raw tokens.
const VEHICLE_VATS_REF_BASE: u32 = 0x7E90_0000;

struct RenderedVehicle {
    model_rot: Quat,
    model_scale: f32,
    root: Entity,
    asset: String,
    is_nif: bool,
    parts: BTreeMap<String, (Entity, Transform, Visibility)>,
    part_interp: BTreeMap<String, (PartTransform, PartTransform)>,
    last_interp_step: Option<u64>,
    ref_id: u32,
    last_collider_pos: [f32; 3],
}

fn vehicle_collider_box(center: [f32; 3]) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
    let [cx, cy, cz] = center;
    let (hx, hy, hz) = (48.0, 90.0, 28.0);
    let verts = vec![
        [cx - hx, cy - hy, cz - hz],
        [cx + hx, cy - hy, cz - hz],
        [cx + hx, cy + hy, cz - hz],
        [cx - hx, cy + hy, cz - hz],
        [cx - hx, cy - hy, cz + hz],
        [cx + hx, cy - hy, cz + hz],
        [cx + hx, cy + hy, cz + hz],
        [cx - hx, cy + hy, cz + hz],
    ];
    let indices = vec![
        [0, 1, 2], [0, 2, 3], [4, 6, 5], [4, 7, 6],
        [0, 5, 1], [0, 4, 5], [2, 7, 3], [2, 6, 7],
        [0, 3, 7], [0, 7, 4], [1, 5, 6], [1, 6, 2],
    ];
    (verts, indices)
}

#[derive(Resource, Default)]
pub struct CodemodVehiclesRenderState {
    vehicles: BTreeMap<HandleToken, RenderedVehicle>,
    next_ref_seq: u32,
}

impl CodemodVehiclesRenderState {
    #[cfg(test)]
    pub(crate) fn preview_fixture(token: HandleToken, root: Entity, node: Entity) -> Self {
        let mut state = Self::default();
        state.vehicles.insert(token, RenderedVehicle {
            model_rot: Quat::IDENTITY,
            model_scale: 1.0,
            root,
            asset: "assets/a.glb".into(),
            is_nif: false,
            parts: BTreeMap::from([("hood".into(), (node, Transform::IDENTITY, Visibility::Inherited))]),
            part_interp: BTreeMap::new(),
            last_interp_step: None,
            ref_id: 0,
            last_collider_pos: [0.0; 3],
        });
        state
    }

    pub(crate) fn preview_target(&self, token: HandleToken, node: Option<&str>) -> Option<Entity> {
        let vehicle = self.vehicles.get(&token)?;
        match node {
            Some(name) => vehicle.parts.get(name).map(|part| part.0),
            None => Some(vehicle.root),
        }
    }
}

fn game_quat(q: [f32; 4]) -> Quat {
    let raw = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    if raw.length_squared() > 1e-8 {
        raw.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn slerp_shortest(a: Quat, b: Quat, alpha: f32) -> Quat {
    let b = if a.dot(b) < 0.0 { -b } else { b };
    a.slerp(b, alpha).normalize()
}

fn view_rotation(q: [f32; 4]) -> Quat {
    let z_to_y = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    (z_to_y * game_quat(q) * z_to_y.conjugate()).normalize()
}

fn apply_part_override_nif(base: Transform, ov: PartTransform) -> Transform {
    Transform {
        translation: base.translation + Vec3::from_array(ov.local_pos),
        rotation: (base.rotation * game_quat(ov.local_rot)).normalize(),
        scale: Vec3::new(
            base.scale.x * ov.local_scale[0],
            base.scale.y * ov.local_scale[1],
            base.scale.z * ov.local_scale[2],
        ),
    }
}

// The two hubs can be children of different axles. Stop before the chassis,
// whose transform places the whole model in the world.
fn wheel_delta(
    world: &World,
    root: Entity,
    parts: &BTreeMap<String, (Entity, Transform, Visibility)>,
) -> Option<Vec3> {
    let position = |name: &str| -> Option<Vec3> {
        let mut node = parts.get(name)?.0;
        let mut point = Vec3::ZERO;
        while node != root {
            point = world.get::<Transform>(node)?.transform_point(point);
            node = world.get::<ChildOf>(node)?.parent();
        }
        Some(point)
    };
    Some(position("wheel_fl")? - position("wheel_rl")?)
}

/// Detect `.glb` axis orientation and metre-vs-game-unit scale ONCE from wheel hub markers.
fn detect_model_convention(delta: Option<Vec3>) -> (Quat, f32) {
    if let Some(delta) = delta {
        let (dx, dz) = (delta.x, delta.z);
        let span = dx.abs().max(dz.abs());
        let rot = if dx.abs() > dz.abs() && dx > 0.0 {
            // +X forward in glTF -> rotate +90 deg around Bevy +Y to align with Bevy -Z (engine +Y).
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
        } else {
            Quat::IDENTITY
        };
        let scale = if span > 0.2 && span < 15.0 { 70.0 } else { 1.0 };
        return (rot, scale);
    }
    (Quat::IDENTITY, 1.0)
}

/// The model's scale and facing: what its mod set (`vehicles.set-model-transform`), and the
/// guess from its wheel nodes for whatever it left out.
fn model_convention(
    delta: Option<Vec3>,
    set: &ModelTransform,
) -> (Quat, f32) {
    let (detected_rot, detected_scale) = detect_model_convention(delta);
    // Each rotation turns the model's forward axis onto Bevy -Z (engine +Y).
    let rot = match set.forward {
        None => detected_rot,
        Some(ModelForward::NegZ) => Quat::IDENTITY,
        Some(ModelForward::PosX) => Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        Some(ModelForward::NegX) => Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
        Some(ModelForward::PosZ) => Quat::from_rotation_y(std::f32::consts::PI),
    };
    (rot, set.scale.unwrap_or(detected_scale))
}

fn chassis_transform(pos: [f32; 3], rot: [f32; 4], model_rot: Quat, model_scale: f32) -> Transform {
    Transform {
        translation: nvf_play::space::to_bevy(pos),
        rotation: (view_rotation(rot) * model_rot).normalize(),
        scale: Vec3::splat(model_scale),
    }
}

fn apply_part_override(
    base: Transform,
    ov: PartTransform,
    model_rot: Quat,
    model_scale: f32,
) -> Transform {
    let inv_rot = model_rot.conjugate();
    let inv_scale = if model_scale > 1e-4 { 1.0 / model_scale } else { 1.0 };
    let delta_pos = (inv_rot * nvf_play::space::to_bevy(ov.local_pos)) * inv_scale;
    let delta_rot = (inv_rot * view_rotation(ov.local_rot) * model_rot).normalize();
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

fn is_zero_scale(ov: PartTransform) -> bool {
    ov.local_scale[0].abs() < 1e-4
        && ov.local_scale[1].abs() < 1e-4
        && ov.local_scale[2].abs() < 1e-4
}

fn interpolate_part_transform(prev: PartTransform, cur: PartTransform, alpha: f32) -> PartTransform {
    PartTransform {
        local_pos: Vec3::from_array(prev.local_pos)
            .lerp(Vec3::from_array(cur.local_pos), alpha)
            .to_array(),
        local_rot: slerp_shortest(game_quat(prev.local_rot), game_quat(cur.local_rot), alpha)
            .to_array(),
        local_scale: cur.local_scale,
    }
}

fn apply_part_override_with_visibility(
    base: Transform,
    ov: PartTransform,
    is_nif: bool,
    model_rot: Quat,
    model_scale: f32,
) -> (Transform, Visibility) {
    let mut tf = if is_nif {
        apply_part_override_nif(base, ov)
    } else {
        apply_part_override(base, ov, model_rot, model_scale)
    };
    let vis = if is_zero_scale(ov) {
        tf.scale = Vec3::ZERO;
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    (tf, vis)
}

fn apply_vehicle_parts(
    rv: &mut RenderedVehicle,
    part_transforms: &BTreeMap<String, PartTransform>,
    alpha: f32,
    advance_step: bool,
    transforms: &mut Query<&mut Transform>,
    visibilities: &mut Query<&mut Visibility>,
) {
    let is_nif = rv.is_nif;
    for (part_name, (entity, base_tf, base_vis)) in &rv.parts {
        if let Some(ov) = part_transforms.get(part_name) {
            let (prev, cur) = if advance_step {
                match rv.part_interp.get_mut(part_name) {
                    Some((prev, cur))
                        if !is_zero_scale(*prev)
                            && !is_zero_scale(*cur)
                            && !is_zero_scale(*ov) =>
                    {
                        *prev = *cur;
                        *cur = *ov;
                        (*prev, *cur)
                    }
                    _ => {
                        rv.part_interp.insert(part_name.clone(), (*ov, *ov));
                        (*ov, *ov)
                    }
                }
            } else {
                match rv.part_interp.get(part_name) {
                    Some(&(prev, cur))
                        if is_zero_scale(*ov) == is_zero_scale(cur)
                            && (is_zero_scale(*ov) || !is_zero_scale(prev)) =>
                    {
                        (prev, cur)
                    }
                    _ => {
                        rv.part_interp.insert(part_name.clone(), (*ov, *ov));
                        (*ov, *ov)
                    }
                }
            };
            let interp_ov = interpolate_part_transform(prev, cur, alpha);
            let (next_tf, next_vis) = apply_part_override_with_visibility(
                *base_tf,
                interp_ov,
                is_nif,
                rv.model_rot,
                rv.model_scale,
            );
            if let Ok(mut part_tf) = transforms.get_mut(*entity) {
                *part_tf = next_tf;
            }
            if let Ok(mut vis) = visibilities.get_mut(*entity) {
                *vis = next_vis;
            }
        } else if rv.part_interp.remove(part_name).is_some() {
            if let Ok(mut part_tf) = transforms.get_mut(*entity) {
                *part_tf = *base_tf;
            }
            if let Ok(mut vis) = visibilities.get_mut(*entity) {
                *vis = *base_vis;
            }
        }
    }
}

/// Guarantee `MountedVehiclePresentation` is cleared whenever the code-mod host is inactive
/// (preserving `world_generation` when `Phase2dBridge` is still present so clean teardown
/// restores POV while a save switch does not).
pub fn clear_stale_vehicle_presentation(
    mut pres: Option<ResMut<nvf_play::codemod_hooks::MountedVehiclePresentation>>,
    bridge2d: Option<Res<Phase2dBridge>>,
) {
    let Some(pres) = pres.as_deref_mut() else { return };
    if pres.active || pres.phys_id != 0 || pres.vehicle_token != 0 || pres.bound_ref.is_some() {
        let world_generation = bridge2d
            .as_deref()
            .map_or(pres.world_generation, Phase2dBridge::world_generation);
        *pres = nvf_play::codemod_hooks::MountedVehiclePresentation {
            world_generation,
            ..Default::default()
        };
    }
}

/// Synchronize interpolated vehicle chassis visuals and `MountedVehiclePresentation` in
/// `VehiclePresentationSet` (strictly after `ActivePhysStepSet` advances `PhysState` and
/// strictly before `sync_vehicle_pov` -> `BodySet` -> `place_camera`).
///
/// Kept separate from `drive_vehicles` (which spawns/evicts glTF/NIF assets after
/// `PlaySet::Scripts` and `CodemodHotReloadEvictSet`) so camera, seated driver, and chassis
/// rendering always share the exact same frame-N `draw_alpha` pose with zero schedule cycles.
pub fn sync_vehicle_presentation(
    bridge2d: Option<Res<Phase2dBridge>>,
    mut mounted_pres: Option<ResMut<nvf_play::codemod_hooks::MountedVehiclePresentation>>,
    phys: Option<Res<nvf_play::phys::PhysState>>,
    mut state: ResMut<CodemodVehiclesRenderState>,
    mut transforms: Query<&mut Transform>,
    mut visibilities: Query<&mut Visibility>,
) {
    let Some(bridge2d) = bridge2d else {
        if let Some(pres) = mounted_pres.as_deref_mut() {
            let world_generation = pres.world_generation;
            *pres = nvf_play::codemod_hooks::MountedVehiclePresentation {
                world_generation,
                ..Default::default()
            };
        }
        return;
    };
    let world_generation = bridge2d.world_generation();
    let alpha = phys.as_deref().map_or(1.0, |p| p.draw_alpha()).clamp(0.0, 1.0);
    let phys_step = phys.as_deref().map(|p| p.world.steps());
    let snapshot = bridge2d.render_snapshot();
    let mut active_mounted: Option<nvf_play::codemod_hooks::MountedVehiclePresentation> = None;

    for item in snapshot {
        let render_pos = Vec3::from_array(item.prev_pos)
            .lerp(Vec3::from_array(item.pos), alpha)
            .to_array();
        let render_rot_q = slerp_shortest(game_quat(item.prev_rot), game_quat(item.rot), alpha);
        let render_rot = render_rot_q.to_array();

        if item.mounted_by_player {
            let seat_world = Vec3::from_array(render_pos)
                + render_rot_q * Vec3::from_array(item.player_seat_local);
            let fwd = render_rot_q * Vec3::Y;
            let query_ref_id = state.vehicles.get(&item.token).map(|rv| rv.ref_id);
            active_mounted = Some(nvf_play::codemod_hooks::MountedVehiclePresentation {
                active: true,
                phys_id: item.phys_id,
                query_ref_id,
                vehicle_token: item.token.get(),
                world_generation,
                bound_ref: None,
                chassis_pos: render_pos,
                chassis_rot: render_rot,
                speed_kmh: item.speed_kmh,
                half_extents: item.half_extents,
                seat_world_pos: seat_world.to_array(),
                seat_heading: fwd.x.atan2(fwd.y),
            });
        }

        if let Some(rv) = state.vehicles.get_mut(&item.token) {
            if let Ok(mut root_tf) = transforms.get_mut(rv.root) {
                *root_tf = chassis_transform(render_pos, render_rot, rv.model_rot, rv.model_scale);
            }
            let advance_step = match (phys_step, rv.last_interp_step) {
                (Some(step), Some(last)) => step != last,
                (Some(_), None) | (None, _) => true,
            };
            if let Some(step) = phys_step {
                rv.last_interp_step = Some(step);
            }
            apply_vehicle_parts(
                rv,
                &item.part_transforms,
                alpha,
                advance_step,
                &mut transforms,
                &mut visibilities,
            );
        }
    }

    if let Some(pres) = mounted_pres.as_deref_mut() {
        *pres = active_mounted.unwrap_or(nvf_play::codemod_hooks::MountedVehiclePresentation {
            world_generation,
            ..Default::default()
        });
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn drive_vehicles(
    (bridge2d, bridge2a, p4b, mut staged): (
        Option<Res<Phase2dBridge>>,
        Option<Res<Phase2aBridge>>,
        Option<Res<nvf_codemods::codemod_p4b::Phase4bBridge>>,
        Option<ResMut<nvf_play::phys::StagedPhys>>,
    ),
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut state: ResMut<CodemodVehiclesRenderState>,
    mut commands: Commands,
    nif_ctx: crate::codemod_content::CodemodNifCtx,
    mut materials: ResMut<Assets<StandardMaterial>>,
    (mut pbr_materials, mut asset_cache): (
        Option<ResMut<Assets<crate::codemod_gltf_pbr::CodemodPbrMaterial>>>,
        Option<ResMut<crate::codemod_gltf_pbr::CodemodAssetCache>>,
    ),
    (mut transforms, mut visibilities): (Query<&mut Transform>, Query<&mut Visibility>),
) {
    let Some(bridge2d) = bridge2d else { return };
    let mut assets = nif_ctx.into_assets();
    let alpha = phys.as_deref().map_or(1.0, |p| p.draw_alpha()).clamp(0.0, 1.0);
    let mut snapshot = bridge2d.render_snapshot();
    // One that waits in another place is not here to be seen or hit.
    snapshot.retain(|v| !v.away);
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
            if let Some(phys) = phys.as_deref_mut() {
                phys.world.remove_ref(rv.ref_id);
            }
            // Left behind a seamless door, the box is in that place's world.
            if let Some(beyond) = staged.as_deref_mut().and_then(|s| s.0.as_deref_mut()) {
                beyond.world.remove_ref(rv.ref_id);
            }
        }
        if let Some(p4b) = p4b.as_deref() {
            p4b.unbind_vehicle_ref(tok);
        }
    }

    // 2. Spawn new vehicles and sync chassis + articulated part transforms.
    for item in snapshot {
        let render_pos = Vec3::from_array(item.prev_pos)
            .lerp(Vec3::from_array(item.pos), alpha)
            .to_array();
        let render_rot = slerp_shortest(game_quat(item.prev_rot), game_quat(item.rot), alpha).to_array();
        let tf = chassis_transform(render_pos, render_rot, Quat::IDENTITY, 1.0);
        let needs_spawn = match state.vehicles.get(&item.token) {
            Some(existing) => existing.asset != item.asset || p4b.as_deref().is_some_and(|bridge| {
                !bridge.update_vehicle_pose(item.token, item.phys_id, existing.ref_id, item.pos)
            }),
            None => true,
        };
        if needs_spawn {
            if let Some(old) = state.vehicles.remove(&item.token) {
                commands.entity(old.root).try_despawn();
                if let Some(phys) = phys.as_deref_mut() {
                    phys.world.remove_ref(old.ref_id);
                }
                if let Some(p4b) = p4b.as_deref() {
                    p4b.unbind_vehicle_ref(item.token);
                }
            }
            let lower = item.asset.to_ascii_lowercase();
            let is_nif = crate::codemod_content::is_game_nif_asset_path(&item.asset);
            let (root, parts) = if is_nif {
                match crate::codemod_content::spawn_game_nif_with_vis(
                    &mut commands,
                    &mut assets,
                    &item.asset,
                    tf,
                    Visibility::Visible,
                    None,
                ) {
                    Ok((e, spawned_parts)) => {
                        commands
                            .entity(e)
                            .insert(crate::place_layers::InCurrentPlace);
                        (e, spawned_parts)
                    }
                    Err(e) => {
                        warn!(
                            "codemod[vehicles]: failed to load NIF {} for mod {}: {e}",
                            item.asset, item.mod_id
                        );
                        bridge2d.report_load_failed(item.token);
                        continue;
                    }
                }
            } else if (lower.ends_with(".glb") || lower.ends_with(".gltf"))
                && bridge2a.is_some()
            {
                let b2a = bridge2a.as_deref().unwrap();
                let (meshes, images, inverse_bindposes) = assets.split_for_gltf();
                match crate::codemod_gltf::load_and_spawn_gltf(
                    &mut commands,
                    b2a,
                    &item.mod_id,
                    &item.asset,
                    None,
                    tf,
                    Visibility::Visible,
                    asset_cache.as_deref_mut(),
                    meshes,
                    &mut materials,
                    pbr_materials.as_deref_mut(),
                    images,
                    inverse_bindposes,
                ) {
                    Ok((e, spawned_parts)) => (
                        e,
                        spawned_parts
                            .into_iter()
                            .map(|(k, (pe, ptf))| (k, (pe, ptf, Visibility::Inherited)))
                            .collect(),
                    ),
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
                let mesh_h = assets.meshes_mut().add(
                    crate::codemod_vfx::procedural_mesh(&item.asset)
                        .unwrap_or_else(|| Mesh::from(Cuboid::new(96.0, 48.0, 180.0))),
                );
                let mat_h = materials.add(StandardMaterial {
                    base_color: Color::srgb(0.65, 0.35, 0.18),
                    perceptual_roughness: 0.7,
                    ..default()
                });
                let e = commands
                    .spawn((
                        Mesh3d(mesh_h),
                        MeshMaterial3d(mat_h),
                        tf,
                        Visibility::Visible,
                        crate::place_layers::InCurrentPlace,
                    ))
                    .id();
                (e, BTreeMap::new())
            };
            if let Some(model) = item.model {
                // ChildOf and the node transforms exist once the spawn commands have run.
                let token = item.token;
                commands.queue(move |world: &mut World| {
                    world.resource_scope(|world, mut state: Mut<CodemodVehiclesRenderState>| {
                        let Some(rv) = state.vehicles.get_mut(&token).filter(|v| v.root == root) else { return };
                        let delta = if !rv.is_nif && (model.scale.is_none() || model.forward.is_none()) {
                            wheel_delta(world, root, &rv.parts)
                        } else {
                            None
                        };
                        (rv.model_rot, rv.model_scale) = model_convention(delta, &model);
                        if let Some(mut chassis) = world.get_mut::<Transform>(root) {
                            chassis.rotation = (tf.rotation * rv.model_rot).normalize();
                            chassis.scale = Vec3::splat(rv.model_scale);
                        }
                    });
                });
            }
            let ref_id = VEHICLE_VATS_REF_BASE.wrapping_add(state.next_ref_seq);
            state.next_ref_seq = state.next_ref_seq.wrapping_add(1);
            if let Some(phys) = phys.as_deref_mut() {
                let (verts, indices) = vehicle_collider_box(item.pos);
                // For queries only, and not ground to the vehicle's own wheels: it would stand
                // on the box and rise with it as the box follows.
                phys.world.add_query_trimesh(ref_id, &verts, &indices);
                phys.world.set_vehicle_own_refs(item.phys_id, [ref_id]);
                phys.world.update_queries();
            }
            if let Some(p4b) = p4b.as_deref() {
                p4b.bind_vehicle_ref(item.token, ref_id);
                p4b.bind_vehicle_body(item.phys_id, ref_id);
                p4b.update_bound_object_pose(ref_id, item.pos);
            }
            state.vehicles.insert(
                item.token,
                RenderedVehicle {
                    model_rot: Quat::IDENTITY,
                    model_scale: 1.0,
                    root,
                    asset: item.asset,
                    is_nif,
                    parts,
                    part_interp: BTreeMap::new(),
                    last_interp_step: None,
                    ref_id,
                    last_collider_pos: item.pos,
                },
            );
        }

        if let Some(rv) = state.vehicles.get_mut(&item.token) {
            let dx = item.pos[0] - rv.last_collider_pos[0];
            let dy = item.pos[1] - rv.last_collider_pos[1];
            let dz = item.pos[2] - rv.last_collider_pos[2];
            if dx * dx + dy * dy + dz * dz > 16.0 {
                if let Some(phys) = phys.as_deref_mut() {
                    phys.world.remove_ref(rv.ref_id);
                    let (verts, indices) = vehicle_collider_box(item.pos);
                    phys.world.add_query_trimesh(rv.ref_id, &verts, &indices);
                    phys.world.set_vehicle_own_refs(item.phys_id, [rv.ref_id]);
                    phys.world.update_queries();
                }
                rv.last_collider_pos = item.pos;
            }
            if let Ok(mut root_tf) = transforms.get_mut(rv.root) {
                *root_tf = chassis_transform(render_pos, render_rot, rv.model_rot, rv.model_scale);
            }
            apply_vehicle_parts(
                rv,
                &item.part_transforms,
                alpha,
                false,
                &mut transforms,
                &mut visibilities,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mod_model_transform_needs_no_wheel_nodes_and_unset_fields_keep_the_guess() {
        assert_eq!(model_convention(None, &ModelTransform::default()), (Quat::IDENTITY, 1.0));
        for (forward, axis) in [
            (ModelForward::PosX, Vec3::X),
            (ModelForward::NegX, Vec3::NEG_X),
            (ModelForward::PosZ, Vec3::Z),
            (ModelForward::NegZ, Vec3::NEG_Z),
        ] {
            let set = ModelTransform { scale: Some(70.0), forward: Some(forward) };
            let (rot, scale) = model_convention(None, &set);
            assert_eq!(scale, 70.0);
            assert!((rot * axis - Vec3::NEG_Z).length() < 1e-5, "{forward:?}");
        }
        // Metre +X wheel nodes: a scale alone keeps the detected facing, and vice versa.
        let delta = Some(Vec3::X * 3.07);
        let detected = detect_model_convention(delta);
        assert!((detected.0 * Vec3::X - Vec3::NEG_Z).length() < 1e-5);
        assert_eq!(model_convention(delta, &ModelTransform::default()), detected);
        let scaled = model_convention(delta, &ModelTransform { scale: Some(35.0), forward: None });
        assert_eq!(scaled, (detected.0, 35.0));
        let facing = ModelTransform { scale: None, forward: Some(ModelForward::NegZ) };
        assert_eq!(model_convention(delta, &facing), (Quat::IDENTITY, 70.0));
        assert_eq!(detect_model_convention(Some(Vec3::NEG_Z * 3.0)), (Quat::IDENTITY, 70.0));
    }

    use nvf_codemods::codemod_p2a::fnv_codemod::modifiers::{
        InstanceGeneration, OwnerScope, SessionEpoch, TierKind,
    };
    use nvf_codemods::codemod_p2a::fnv_codemod::owned_handles::{HandleKind, OwnedResource};
    use nvf_codemods::codemod_p2a::fnv_codemod::phase2d::{
        DriveKind, Phase2dAction, Phase2dCommand, Phase2dHost, VehicleSpec,
    };
    use nvf_codemods::codemod_p2a::fnv_codemod::phase4b::{
        Phase4bCommand, Phase4bHost, VatsPartSpec, VatsTarget,
    };
    use nvf_codemods::codemod_p2a::fnv_codemod::ScopeEvent;

    #[test]
    fn nested_wheel_markers_set_the_chassis_on_first_draw_and_stay_cached() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir(&assets).unwrap();
        // The hubs coincide in their own axle frames. In model space their
        // separation is +3 along X after the common parent's scale and turn.
        std::fs::write(assets.join("cart.gltf"), r#"{
            "asset":{"version":"2.0"},
            "scenes":[{"nodes":[0]}],
            "nodes":[
                {"mesh":0,"scale":[0.1,0.1,0.1],"rotation":[0,0.70710678,0,0.70710678],"children":[1,2]},
                {"translation":[0,0,15],"children":[3]},
                {"translation":[0,0,-15],"children":[4]},
                {"name":"wheel_fl"},{"name":"wheel_rl"}
            ],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":36}],
            "buffers":[{"byteLength":36,"uri":"data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA"}]
        }"#).unwrap();
        let assets_bridge = Phase2aBridge::default();
        assets_bridge.register_package_root("driver", dir.path().to_path_buf());
        let vehicles = Phase2dBridge::new();
        let owner = OwnerScope::new(SessionEpoch(1), "driver", InstanceGeneration(1), TierKind::Gameplay);
        let apply = |command| vehicles.apply_actions(&[Phase2dAction::Command { owner: owner.clone(), command }]);
        apply(Phase2dCommand::DefineVehicle {
            spec: VehicleSpec {
                vehicle_key: "cart".into(), name: "Cart".into(), asset: "assets/cart.gltf".into(),
                drive_kind: DriveKind::Wheeled, mass: 900.0, half_extents: [10.0; 3],
                com_offset: [0.0; 3], wheels: vec![], seats: vec![], trunk_capacity: None, tuning: None,
            },
        });
        let rot = [0.0, 0.0, 1.0, 0.0];
        let spawn = |id| {
            let token = HandleToken::new(id).unwrap();
            apply(Phase2dCommand::SpawnVehicle {
                token, vehicle_key: "cart".into(), pos: [0.0; 3], rot,
            });
            token
        };
        let untouched = spawn(1);
        apply(Phase2dCommand::SetModelTransform {
            vehicle_key: "cart".into(), transform: ModelTransform { scale: Some(35.0), forward: None },
        });
        let scaled = spawn(2);
        apply(Phase2dCommand::SetModelTransform {
            vehicle_key: "cart".into(), transform: ModelTransform { scale: None, forward: Some(ModelForward::NegZ) },
        });
        let facing = spawn(3);

        for cached in [false, true] {
            let mut app = App::new();
            app.insert_resource(assets_bridge.clone())
                .insert_resource(vehicles.clone())
                .init_resource::<CodemodVehiclesRenderState>()
                .init_resource::<Assets<Mesh>>()
                .init_resource::<Assets<StandardMaterial>>()
                .init_resource::<Assets<Image>>()
                .add_systems(Update, drive_vehicles);
            if cached {
                use crate::codemod_gltf_pbr::{CodemodAssetCache, CodemodPbrMaterial};
                use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
                app.init_resource::<CodemodAssetCache>()
                    .init_resource::<Assets<CodemodPbrMaterial>>()
                    .init_resource::<Assets<SkinnedMeshInverseBindposes>>();
            }
            for _ in 0..2 {
                app.update();
                let world = app.world();
                let state = world.resource::<CodemodVehiclesRenderState>();
                let chassis = |token: HandleToken| world.get::<Transform>(state.vehicles[&token].root).unwrap();
                assert_eq!(chassis(untouched).scale, Vec3::ONE);
                let pose = view_rotation(rot);
                assert!((chassis(untouched).rotation * Vec3::X - pose * Vec3::X).length() < 1e-5);
                assert_eq!(chassis(scaled).scale, Vec3::splat(35.0));
                assert!((chassis(scaled).rotation * Vec3::X - pose * Vec3::NEG_Z).length() < 1e-5);
                assert!((chassis(facing).rotation * Vec3::X - pose * Vec3::X).length() < 1e-5);
                assert_eq!(chassis(facing).scale, Vec3::splat(70.0));
            }
        }
    }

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
        let actions = [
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
        ];
        p2d.apply_actions(&actions);

        let p4b = nvf_codemods::codemod_p4b::Phase4bBridge::new();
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

        // 1. Run production `drive_vehicles` (NO manual bind_vehicle_ref or collider setup!).
        app.update();

        // A new host can reuse the same token and asset without an intervening render tick.
        let old_body = p2d.render_snapshot()[0].phys_id;
        assert_eq!(p4b.vehicle_token_for_hit(old_body), Some(veh_tok));
        p2d.restore_from_save(None);
        p2d.apply_actions(&actions);
        let new_body = p2d.render_snapshot()[0].phys_id;
        assert_ne!(old_body, new_body);
        app.update();
        assert_eq!(p4b.vehicle_token_for_hit(old_body), None);
        assert_eq!(p4b.vehicle_token_for_hit(new_body), Some(veh_tok));

        // 2. Run production VATS candidate discovery (`classic_targets_for` via `classic_vats_discover_objects`).
        let discovered = {
            let mut phys = app.world_mut().resource_mut::<nvf_play::phys::PhysState>();
            nvf_play::vats_mode::classic_vats_discover_objects(
                1000.0,
                [0.0, 1.0, 0.0],
                Some(&nvf_codemods::hooks_impl::combat_hooks_from_p4b(p4b.clone())),
                &mut phys,
                [0.0, 0.0, 112.0],
            )
        };
        assert_eq!(discovered.len(), 1, "spawned vehicle with custom weakpoint must be discovered by VATS");
        let ref_id = discovered[0];
        assert_ne!(ref_id, veh_tok.get() as u32, "synthetic FormId must be distinct from raw HandleToken");
        assert_eq!(p4b.vehicle_token_for_ref(ref_id), Some(veh_tok));
        assert!(p4b.bound_object_pose(ref_id).is_some());

        // The player in another place: not drawn, not a target, no box there or beyond the door.
        let outside = app.world().resource::<nvf_play::phys::PhysState>().location();
        p2d.set_here(outside);
        app.update();
        p2d.set_here(nvf_play::Location { interior: Some(0x900), ..outside });
        app.update();
        assert_eq!(p4b.vehicle_token_for_ref(ref_id), None);
        assert!(app.world().resource::<CodemodVehiclesRenderState>().vehicles.is_empty());
        assert!(!app.world_mut().resource_mut::<nvf_play::phys::PhysState>().world.remove_ref(ref_id));
        p2d.set_here(outside);
        app.update();
        let ref_id = app.world().resource::<CodemodVehiclesRenderState>().vehicles[&veh_tok].ref_id;
        assert_eq!(p4b.vehicle_token_for_ref(ref_id), Some(veh_tok), "back with the player");

        // 3. Despawn vehicle via Phase2dBridge + production `drive_vehicles` -> binding AND PhysWorld collider removed!
        p2d.apply_actions(&[Phase2dAction::Scope(ScopeEvent::HandlesReleased {
            owner,
            released: vec![(veh_tok, OwnedResource::new(HandleKind::Vehicle, 0))],
        })]);
        app.update();

        assert_eq!(p4b.vehicle_token_for_hit(new_body), None);
        assert_eq!(p4b.vehicle_token_for_ref(ref_id), None, "despawned vehicle binding must be removed");
        assert_eq!(p4b.bound_object_pose(ref_id), None, "despawned vehicle pose must be removed");
        let removed_again = app
            .world_mut()
            .resource_mut::<nvf_play::phys::PhysState>()
            .world
            .remove_ref(ref_id);
        assert!(!removed_again, "despawned vehicle PhysWorld collider must already be removed");
    }

    #[test]
    fn synthetic_nif_vehicle_missing_model_retires_without_placeholder_box() {
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "veh-nif-missing",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let tok = HandleToken::new(199).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "nif_buggy".into(),
                        name: "Missing NIF Vehicle".into(),
                        asset: "game:/meshes/missing_dlc_test.nif".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 900.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
                        wheels: vec![],
                        seats: vec![],
                        trunk_capacity: None,
                        tuning: None,
                    },
                },
            },
            Phase2dAction::Command {
                owner,
                command: Phase2dCommand::SpawnVehicle {
                    token: tok,
                    vehicle_key: "nif_buggy".into(),
                    pos: [0.0, 0.0, 32.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);

        let mut app = App::new();
        app.insert_resource(p2d.clone())
            .init_resource::<CodemodVehiclesRenderState>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, drive_vehicles);
        app.update();

        let state = app.world().resource::<CodemodVehiclesRenderState>();
        assert!(
            !state.vehicles.contains_key(&tok),
            "missing NIF vehicle must not enter rendered state with a placeholder box"
        );
        let mesh_count = app
            .world_mut()
            .query::<&Mesh3d>()
            .iter(app.world())
            .count();
        assert_eq!(mesh_count, 0, "no fallback Cuboid mesh may be spawned");
    }

    #[test]
    fn double_dot_filename_nif_vehicle_missing_model_spawns_no_placeholder_box() {
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "veh-nif-doubledot",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let tok = HandleToken::new(200).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "nif_doubledot".into(),
                        name: "Double Dot NIF Vehicle".into(),
                        asset: "game:/meshes/part..v2.nif".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 900.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
                        wheels: vec![],
                        seats: vec![],
                        trunk_capacity: None,
                        tuning: None,
                    },
                },
            },
            Phase2dAction::Command {
                owner,
                command: Phase2dCommand::SpawnVehicle {
                    token: tok,
                    vehicle_key: "nif_doubledot".into(),
                    pos: [0.0, 0.0, 32.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);

        let mut app = App::new();
        app.insert_resource(p2d.clone())
            .init_resource::<CodemodVehiclesRenderState>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, drive_vehicles);
        app.update();

        let state = app.world().resource::<CodemodVehiclesRenderState>();
        assert!(
            !state.vehicles.contains_key(&tok),
            "missing double-dot NIF vehicle must not enter rendered state"
        );
        let mesh_count = app
            .world_mut()
            .query::<&Mesh3d>()
            .iter(app.world())
            .count();
        assert_eq!(mesh_count, 0, "no fallback Cuboid mesh may be spawned");
    }

    #[test]
    fn legacy_package_nif_vehicle_uses_fallback_box_while_broken_game_nif_fails() {
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "veh-legacy-nif",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let tok_legacy = HandleToken::new(301).unwrap();
        let tok_broken = HandleToken::new(302).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "legacy_pkg_car".into(),
                        name: "Legacy Package NIF Vehicle".into(),
                        asset: "assets/meshes/legacy_car.nif".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 900.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
                        wheels: vec![],
                        seats: vec![],
                        trunk_capacity: None,
                        tuning: None,
                    },
                },
            },
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "broken_game_car".into(),
                        name: "Broken Game NIF Vehicle".into(),
                        asset: "game:/../escape.nif".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 900.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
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
                    token: tok_legacy,
                    vehicle_key: "legacy_pkg_car".into(),
                    pos: [0.0, 0.0, 32.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner,
                command: Phase2dCommand::SpawnVehicle {
                    token: tok_broken,
                    vehicle_key: "broken_game_car".into(),
                    pos: [200.0, 0.0, 32.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);

        let mut app = App::new();
        app.insert_resource(p2d)
            .init_resource::<CodemodVehiclesRenderState>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, drive_vehicles);
        app.update();

        let state = app.world().resource::<CodemodVehiclesRenderState>();
        assert!(
            state.vehicles.contains_key(&tok_legacy),
            "legacy package assets/*.nif vehicle must reach the compatibility fallback box"
        );
        assert!(
            !state.vehicles.contains_key(&tok_broken),
            "malformed game:/ .nif vehicle must fail strictly without entering rendered state"
        );
        let mesh_count = app
            .world_mut()
            .query::<&Mesh3d>()
            .iter(app.world())
            .count();
        assert_eq!(mesh_count, 1, "only legacy package assets/*.nif vehicle spawns a fallback box");
    }

    #[test]
    fn high2_and_med5_schedule_order_interpolation_and_host_teardown() {
        use nvf_play::codemod_hooks::MountedVehiclePresentation;
        use nvf_play::control::{place_camera, sync_vehicle_pov, BodyView, Pov, VehicleCameraState};
        use nvf_play::player::{ActivePhysStepSet, BodySet, Player, VehiclePresentationSet};

        #[derive(Resource, Default)]
        struct Log(Vec<&'static str>);

        fn active_step(mut log: ResMut<Log>) {
            log.0.push("active");
        }
        fn body_step(mut log: ResMut<Log>, ctrl: Res<nvf_play::control::PlayerControl>) {
            log.0.push(if ctrl.pov == Pov::Third { "body:third" } else { "body:first" });
        }

        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<Log>()
            .init_resource::<nvf_play::phys::PhysState>()
            .init_resource::<CodemodVehiclesRenderState>()
            .init_resource::<MountedVehiclePresentation>()
            .init_resource::<VehicleCameraState>()
            .init_resource::<BodyView>()
            .init_resource::<nvf_play::control::PlayerControl>()
            .insert_resource(Player {
                heading: 0.0,
                pitch: 0.0,
                eye_height: 112.0,
                feet: [0.0; 3],
                body_eye: None,
                body_view: None,
                placed: None,
            })
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .configure_sets(Update, ActivePhysStepSet)
            .configure_sets(Update, VehiclePresentationSet.after(ActivePhysStepSet).before(BodySet))
            .configure_sets(Update, BodySet.after(VehiclePresentationSet).before(place_camera))
            .add_systems(Update, active_step.in_set(ActivePhysStepSet))
            .add_systems(Update, sync_vehicle_presentation.in_set(VehiclePresentationSet))
            .add_systems(Update, sync_vehicle_pov.after(VehiclePresentationSet).before(BodySet))
            .add_systems(Update, body_step.in_set(BodySet))
            .add_systems(Update, place_camera.after(BodySet))
            .add_systems(Update, drive_vehicles.after(place_camera));
        app.world_mut()
            .spawn((nvf_play::PlayerCamera, Transform::default()));

        let owner = OwnerScope::new(
            SessionEpoch(1),
            "high2-order-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let bridge = Phase2dBridge::new();
        let tok = HandleToken::new(301).unwrap();
        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "sched_car".into(),
                        name: "SchedCar".into(),
                        asset: "procedural:box".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 1000.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
                        wheels: vec![],
                        seats: vec![nvf_codemods::codemod_p2a::fnv_codemod::phase2d::SeatSpec {
                            role: nvf_codemods::codemod_p2a::fnv_codemod::phase2d::SeatRole::Driver,
                            local_pos: [0.0, 0.0, 18.0],
                            exit_offset: [-90.0, 0.0, 20.0],
                        }],
                        trunk_capacity: None,
                        tuning: None,
                    },
                },
            },
            Phase2dAction::Command {
                owner,
                command: Phase2dCommand::SpawnVehicle {
                    token: tok,
                    vehicle_key: "sched_car".into(),
                    pos: [0.0; 3],
                    rot: Quat::IDENTITY.to_array(),
                },
            },
        ]);
        bridge.test_mount_player(tok, 0);
        app.insert_resource(bridge.clone());

        // 0-step, 1-step, and 2-step cadence proving monotonic interpolation and exact set order.
        let mut last_x = -1.0f32;
        for (prev_x, cur_x, alpha) in [(0.0, 100.0, 0.2), (100.0, 200.0, 0.5), (200.0, 400.0, 0.8)] {
            app.world_mut().resource_mut::<Log>().0.clear();
            bridge.test_set_vehicle_interp_pose(
                tok,
                [prev_x, 0.0, 0.0],
                Quat::IDENTITY.to_array(),
                [cur_x, 0.0, 0.0],
                Quat::IDENTITY.to_array(),
            );
            {
                let mut phys = app.world_mut().resource_mut::<nvf_play::phys::PhysState>();
                phys.stepper.accumulated = f64::from(phys.world.params.dt) * f64::from(alpha);
            }
            app.update();
            assert_eq!(app.world().resource::<Log>().0, vec!["active", "body:third"]);
            let x = app.world().resource::<MountedVehiclePresentation>().chassis_pos[0];
            assert!(x > last_x, "expected monotonic interpolated pose, got {x} <= {last_x}");
            last_x = x;
        }

        // MED-5: host deactivation / teardown clears MountedVehiclePresentation and restores POV.
        app.world_mut().remove_resource::<Phase2dBridge>();
        app.update();
        assert!(!app.world().resource::<MountedVehiclePresentation>().active);
        assert_eq!(app.world().resource::<nvf_play::control::PlayerControl>().pov, Pov::First);
    }

    #[test]
    fn sync_vehicle_presentation_interpolates_parts_and_toggles_hidden_visibility() {
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "interp-parts-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(404).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "interp_part_car".into(),
                        name: "InterpPartCar".into(),
                        asset: "procedural:box".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 1000.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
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
                    vehicle_key: "interp_part_car".into(),
                    pos: [0.0; 3],
                    rot: Quat::IDENTITY.to_array(),
                },
            },
        ]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<nvf_play::codemod_hooks::MountedVehiclePresentation>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.add_systems(Update, sync_vehicle_presentation);

        let wheel_base = Transform::from_xyz(10.0, 20.0, 5.0);
        let lamp_base = Transform::from_xyz(0.0, 50.0, 12.0);
        let root = app
            .world_mut()
            .spawn((Transform::IDENTITY, Visibility::Inherited))
            .id();
        let wheel = app
            .world_mut()
            .spawn((Name::new("WheelPivot"), wheel_base, Visibility::Inherited, ChildOf(root)))
            .id();
        let lamp = app
            .world_mut()
            .spawn((Name::new("LampNode"), lamp_base, Visibility::Hidden, ChildOf(root)))
            .id();

        app.world_mut()
            .resource_mut::<CodemodVehiclesRenderState>()
            .vehicles
            .insert(
                veh_tok,
                RenderedVehicle {
                    model_rot: Quat::IDENTITY,
                    model_scale: 1.0,
                    root,
                    asset: "procedural:box".into(),
                    is_nif: true,
                    parts: BTreeMap::from([
                        ("WheelPivot".into(), (wheel, wheel_base, Visibility::Inherited)),
                        ("LampNode".into(), (lamp, lamp_base, Visibility::Hidden)),
                    ]),
                    part_interp: BTreeMap::new(),
                    last_interp_step: None,
                    ref_id: VEHICLE_VATS_REF_BASE | 1,
                    last_collider_pos: [0.0; 3],
                },
            );

        // First override seeds prev = cur (no jump from uninitialized state), while untouched
        // initially-Hidden lamp stays Hidden.
        p2d.apply_actions(&[Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::SetPartTransform {
                token: veh_tok,
                part_name: "WheelPivot".into(),
                local_pos: [0.0, 0.0, 0.0],
                local_rot: Quat::IDENTITY.to_array(),
                local_scale: [1.0, 1.0, 1.0],
            },
        }]);
        app.update();
        assert!((app.world().get::<Transform>(wheel).unwrap().translation - wheel_base.translation).length() < 1e-4);
        assert_eq!(*app.world().get::<Visibility>(lamp).unwrap(), Visibility::Hidden);

        // Second override at draw_alpha = 0.5 on a new physics step interpolates smoothly
        // halfway between prev and cur, while unhiding an initially-Hidden node switches it
        // to Visibility::Inherited immediately.
        let target_rot = Quat::from_rotation_z(0.8);
        {
            let mut phys = app.world_mut().resource_mut::<nvf_play::phys::PhysState>();
            phys.world.step();
            phys.stepper.accumulated = f64::from(phys.world.params.dt) * 0.5;
        }
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "WheelPivot".into(),
                    local_pos: [0.0, 0.0, 10.0],
                    local_rot: target_rot.to_array(),
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "LampNode".into(),
                    local_pos: [0.0, 0.0, 0.0],
                    local_rot: Quat::IDENTITY.to_array(),
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
        ]);
        app.update();

        let wh_tf = *app.world().get::<Transform>(wheel).unwrap();
        let expected_pos = wheel_base.translation + Vec3::new(0.0, 0.0, 5.0);
        let expected_rot = slerp_shortest(Quat::IDENTITY, target_rot, 0.5);
        assert!(
            (wh_tf.translation - expected_pos).length() < 1e-3,
            "expected interpolated pos {expected_pos:?}, got {:?}",
            wh_tf.translation
        );
        assert!(
            wh_tf.rotation.angle_between(expected_rot) < 1e-3,
            "expected interpolated rot {expected_rot:?}, got {:?}",
            wh_tf.rotation
        );
        assert_eq!(*app.world().get::<Visibility>(lamp).unwrap(), Visibility::Inherited);

        // All-zero hide sentinel hides the part cleanly with Visibility::Hidden.
        p2d.apply_actions(&[Phase2dAction::Command {
            owner,
            command: Phase2dCommand::SetPartTransform {
                token: veh_tok,
                part_name: "LampNode".into(),
                local_pos: [0.0, 0.0, 0.0],
                local_rot: Quat::IDENTITY.to_array(),
                local_scale: [0.0, 0.0, 0.0],
            },
        }]);
        app.update();
        assert_eq!(app.world().get::<Transform>(lamp).unwrap().scale, Vec3::ZERO);
        assert_eq!(*app.world().get::<Visibility>(lamp).unwrap(), Visibility::Hidden);
    }

    #[test]
    fn part_interp_settles_on_unchanged_sample_across_alpha_resets() {
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "interp-settle-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(405).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "settle_car".into(),
                        name: "SettleCar".into(),
                        asset: "procedural:box".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 1000.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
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
                    vehicle_key: "settle_car".into(),
                    pos: [0.0; 3],
                    rot: Quat::IDENTITY.to_array(),
                },
            },
        ]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<nvf_play::codemod_hooks::MountedVehiclePresentation>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.add_systems(Update, sync_vehicle_presentation);

        let wheel_base = Transform::from_xyz(10.0, 20.0, 5.0);
        let root = app
            .world_mut()
            .spawn((Transform::IDENTITY, Visibility::Inherited))
            .id();
        let wheel = app
            .world_mut()
            .spawn((Name::new("WheelPivot"), wheel_base, Visibility::Inherited, ChildOf(root)))
            .id();

        app.world_mut()
            .resource_mut::<CodemodVehiclesRenderState>()
            .vehicles
            .insert(
                veh_tok,
                RenderedVehicle {
                    model_rot: Quat::IDENTITY,
                    model_scale: 1.0,
                    root,
                    asset: "procedural:box".into(),
                    is_nif: true,
                    parts: BTreeMap::from([(
                        "WheelPivot".into(),
                        (wheel, wheel_base, Visibility::Inherited),
                    )]),
                    part_interp: BTreeMap::new(),
                    last_interp_step: None,
                    ref_id: VEHICLE_VATS_REF_BASE | 2,
                    last_collider_pos: [0.0; 3],
                },
            );

        let set_part = |pos: [f32; 3], rot: Quat| {
            p2d.apply_actions(&[Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "WheelPivot".into(),
                    local_pos: pos,
                    local_rot: rot.to_array(),
                    local_scale: [1.0, 1.0, 1.0],
                },
            }]);
        };
        let set_alpha = |app: &mut App, alpha: f32| {
            let mut phys = app.world_mut().resource_mut::<nvf_play::phys::PhysState>();
            phys.stepper.accumulated = f64::from(phys.world.params.dt) * f64::from(alpha);
        };

        let rot_b = Quat::from_rotation_z(0.8);
        let pos_b = [0.0, 0.0, 10.0];

        // Step 0: seed sample A.
        set_part([0.0, 0.0, 0.0], Quat::IDENTITY);
        set_alpha(&mut app, 0.0);
        app.update();
        assert!((app.world().get::<Transform>(wheel).unwrap().translation - wheel_base.translation).length() < 1e-4);

        // Step 1: advance to B and verify smooth interpolation across alpha = 0.25, 0.5, 0.75.
        app.world_mut().resource_mut::<nvf_play::phys::PhysState>().world.step();
        set_part(pos_b, rot_b);
        for alpha in [0.25_f32, 0.5_f32, 0.75_f32] {
            set_alpha(&mut app, alpha);
            app.update();
            let tf = *app.world().get::<Transform>(wheel).unwrap();
            let expected_pos = wheel_base.translation + Vec3::new(0.0, 0.0, 10.0 * alpha);
            let expected_rot = slerp_shortest(Quat::IDENTITY, rot_b, alpha);
            assert!(
                (tf.translation - expected_pos).length() < 1e-3,
                "step 1 alpha={alpha}: expected pos {expected_pos:?}, got {:?}",
                tf.translation
            );
            assert!(
                tf.rotation.angle_between(expected_rot) < 1e-3,
                "step 1 alpha={alpha}: expected rot {expected_rot:?}, got {:?}",
                tf.rotation
            );
        }

        // Step 2: unchanged sample B must shift (A, B) -> (B, B) and never replay A.
        app.world_mut().resource_mut::<nvf_play::phys::PhysState>().world.step();
        let expected_b_pos = wheel_base.translation + Vec3::from_array(pos_b);
        for alpha in [0.0_f32, 0.25_f32, 0.5_f32, 1.0_f32] {
            set_alpha(&mut app, alpha);
            app.update();
            let tf = *app.world().get::<Transform>(wheel).unwrap();
            assert!(
                (tf.translation - expected_b_pos).length() < 1e-3,
                "step 2 alpha={alpha}: expected settled pos {expected_b_pos:?}, got {:?}",
                tf.translation
            );
            assert!(
                tf.rotation.angle_between(rot_b) < 1e-3,
                "step 2 alpha={alpha}: expected settled rot {rot_b:?}, got {:?}",
                tf.rotation
            );
        }
    }

    #[test]
    fn game_nif_vehicle_spawns_app_culled_parts_hidden_toggles_and_restores_on_clear() {
        use bevy::asset::RenderAssetUsages;
        use bevy::ecs::system::RunSystemOnce;
        use bevy::math::Affine3A;
        use bevy::mesh::PrimitiveTopology;
        use nvf_assets::model::{ModelNode, PreparedModel, PreparedShape};
        use nvf_assets::NifMaterial;

        let owner = OwnerScope::new(
            SessionEpoch(1),
            "game-nif-culled-parts-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(406).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "nif_buggy".into(),
                        name: "NifBuggy".into(),
                        asset: "game:/meshes/test_vehicle.nif".into(),
                        drive_kind: DriveKind::Wheeled,
                        mass: 1000.0,
                        half_extents: [42.0, 84.0, 14.0],
                        com_offset: [0.0; 3],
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
                    vehicle_key: "nif_buggy".into(),
                    pos: [0.0; 3],
                    rot: Quat::IDENTITY.to_array(),
                },
            },
        ]);

        let mut app = App::new();
        crate::particles::model_ctx_resources(app.world_mut());
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<nvf_play::codemod_hooks::MountedVehiclePresentation>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.insert_resource(p2d.clone());
        app.add_systems(Update, (drive_vehicles, sync_vehicle_presentation).chain());

        let make_tri = |offset_z: f32| {
            let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
            m.insert_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![
                    [0.0, 0.0, offset_z],
                    [10.0, 0.0, offset_z],
                    [0.0, 10.0, offset_z],
                ],
            );
            m
        };
        let body_mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(make_tri(0.0));
        let lamp_mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(make_tri(4.0));
        let spoiler_mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(make_tri(8.0));
        let mat = app.world_mut().resource_mut::<Assets<NifMaterial>>().add(NifMaterial::default());
        let blank_shape = |mesh, name: &str, node| PreparedShape {
            mesh,
            material: mat.clone(),
            transform: Affine3A::IDENTITY,
            name: Some(name.to_owned()),
            ancestors: vec![],
            node,
            own: Affine3A::IDENTITY,
            cpu: None,
            segments: vec![],
            external_emittance: false,
            look: nvf_assets::material_anim::Look::stored([0.0; 3], 1.0, 1.0),
            missing_diffuse: None,
            block: 1,
            skin: None,
            hidden_at_rest: false,
        };

        let lamp_group_base = Vec3::new(0.0, 24.0, 8.0);
        let prepared = PreparedModel {
            nodes: vec![
                ModelNode {
                    name: Some("ChassisNode".into()),
                    parent: None,
                    local: Affine3A::IDENTITY,
                    billboard: None,
                    addon: None,
                    damage_stages: None,
                },
                ModelNode {
                    name: Some("HeadlightGroup".into()),
                    parent: Some(0),
                    local: Affine3A::from_translation(lamp_group_base),
                    billboard: None,
                    addon: None,
                    damage_stages: None,
                },
            ],
            shapes: vec![blank_shape(body_mesh, "BodyMesh", Some(0))],
            hidden_shapes: vec![
                blank_shape(lamp_mesh, "LampBulb", Some(1)),
                blank_shape(spoiler_mesh, "SpoilerMesh", Some(0)),
            ],
            hidden_shape_self: vec![false, true],
            hidden_nodes: vec![false, true],
            ..Default::default()
        };
        app.world_mut()
            .resource_mut::<nvf_assets::ModelCache>()
            .insert_test_model("meshes/test_vehicle.nif", prepared);

        // (a) Initial spawn through `drive_vehicles` -> `spawn_game_nif_with_vis` preserves
        // APP_CULLED ancestor nodes and self-hidden shapes as `Visibility::Hidden`.
        app.update();
        let (headlight_e, bulb_e, spoiler_e, body_e) = {
            let state = app.world().resource::<CodemodVehiclesRenderState>();
            let rv = state.vehicles.get(&veh_tok).expect("game:/ NIF vehicle spawned");
            assert!(rv.is_nif);
            let (hl_e, _, hl_vis) = rv.parts["HeadlightGroup"];
            let (bu_e, _, bu_vis) = rv.parts["LampBulb"];
            let (sp_e, _, sp_vis) = rv.parts["SpoilerMesh"];
            let (bd_e, _, bd_vis) = rv.parts["BodyMesh"];
            assert_eq!(hl_vis, Visibility::Hidden);
            assert_eq!(bu_vis, Visibility::Inherited);
            assert_eq!(sp_vis, Visibility::Hidden);
            assert_eq!(bd_vis, Visibility::Inherited);
            (hl_e, bu_e, sp_e, bd_e)
        };
        assert_eq!(*app.world().get::<Visibility>(headlight_e).unwrap(), Visibility::Hidden);
        assert_eq!(app.world().get::<ChildOf>(bulb_e).unwrap().parent(), headlight_e);
        assert_eq!(*app.world().get::<Visibility>(bulb_e).unwrap(), Visibility::Inherited);
        assert_eq!(*app.world().get::<Visibility>(spoiler_e).unwrap(), Visibility::Hidden);
        assert_eq!(*app.world().get::<Visibility>(body_e).unwrap(), Visibility::Inherited);

        // (b) Applying a visible `SetPartTransform` reveals the APP_CULLED parts cleanly.
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "HeadlightGroup".into(),
                    local_pos: [0.0, 0.0, 3.0],
                    local_rot: Quat::IDENTITY.to_array(),
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "SpoilerMesh".into(),
                    local_pos: [0.0, 0.0, 0.0],
                    local_rot: Quat::IDENTITY.to_array(),
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
        ]);
        app.update();
        assert_eq!(*app.world().get::<Visibility>(headlight_e).unwrap(), Visibility::Inherited);
        assert!(
            (app.world().get::<Transform>(headlight_e).unwrap().translation
                - (lamp_group_base + Vec3::new(0.0, 0.0, 3.0)))
            .length()
                < 1e-4
        );
        assert_eq!(*app.world().get::<Visibility>(spoiler_e).unwrap(), Visibility::Inherited);

        // (c) Applying `[0, 0, 0]` hides both APP_CULLED parts (and a visible part).
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "HeadlightGroup".into(),
                    local_pos: [0.0, 0.0, 0.0],
                    local_rot: Quat::IDENTITY.to_array(),
                    local_scale: [0.0, 0.0, 0.0],
                },
            },
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "SpoilerMesh".into(),
                    local_pos: [0.0, 0.0, 0.0],
                    local_rot: Quat::IDENTITY.to_array(),
                    local_scale: [0.0, 0.0, 0.0],
                },
            },
            Phase2dAction::Command {
                owner,
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "BodyMesh".into(),
                    local_pos: [0.0, 0.0, 0.0],
                    local_rot: Quat::IDENTITY.to_array(),
                    local_scale: [0.0, 0.0, 0.0],
                },
            },
        ]);
        app.update();
        assert_eq!(*app.world().get::<Visibility>(headlight_e).unwrap(), Visibility::Hidden);
        assert_eq!(app.world().get::<Transform>(headlight_e).unwrap().scale, Vec3::ZERO);
        assert_eq!(*app.world().get::<Visibility>(spoiler_e).unwrap(), Visibility::Hidden);
        assert_eq!(app.world().get::<Transform>(spoiler_e).unwrap().scale, Vec3::ZERO);
        assert_eq!(*app.world().get::<Visibility>(body_e).unwrap(), Visibility::Hidden);
        assert_eq!(app.world().get::<Transform>(body_e).unwrap().scale, Vec3::ZERO);

        // (d) Clearing part overrides restores each part's original Transform and initial Visibility
        // (`Visibility::Hidden` for APP_CULLED parts, `Visibility::Inherited` for visible parts).
        let empty_parts = BTreeMap::new();
        app.world_mut()
            .run_system_once(
                move |mut state: ResMut<CodemodVehiclesRenderState>,
                      mut transforms: Query<&mut Transform>,
                      mut visibilities: Query<&mut Visibility>| {
                    let rv = state.vehicles.get_mut(&veh_tok).unwrap();
                    apply_vehicle_parts(
                        rv,
                        &empty_parts,
                        1.0,
                        true,
                        &mut transforms,
                        &mut visibilities,
                    );
                },
            )
            .unwrap();
        assert_eq!(*app.world().get::<Visibility>(headlight_e).unwrap(), Visibility::Hidden);
        assert!(
            (app.world().get::<Transform>(headlight_e).unwrap().translation - lamp_group_base)
                .length()
                < 1e-4
        );
        assert_eq!(app.world().get::<Transform>(headlight_e).unwrap().scale, Vec3::ONE);
        assert_eq!(*app.world().get::<Visibility>(spoiler_e).unwrap(), Visibility::Hidden);
        assert_eq!(app.world().get::<Transform>(spoiler_e).unwrap().scale, Vec3::ONE);
        assert_eq!(*app.world().get::<Visibility>(body_e).unwrap(), Visibility::Inherited);
        assert_eq!(app.world().get::<Transform>(body_e).unwrap().scale, Vec3::ONE);
    }
}
