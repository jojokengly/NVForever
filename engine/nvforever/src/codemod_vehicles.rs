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
const MAX_INITIAL_VISUAL_FRAMES: u32 = 60;

#[derive(Clone, Copy, Debug)]
struct BoundVisualEntry {
    entity: Entity,
    in_cell_space: bool,
    /// `true` for container roots (`DroppedRoot` / `ScriptDrawnRoot`) whose `Transform`
    /// is directly `(-cell_origin) * ref_pose`, with child `RefVisual` shapes in local NIF space.
    direct_root: bool,
    /// Game Z-up rotation mapping NIF model forward onto physics `+Y` (from `SetModelTransform`).
    model_rot: Quat,
    base_tf: Transform,
    cell_origin: Vec3,
    ref_scale: f32,
    bind_pos: [f32; 3],
    bind_rot: [f32; 4],
}

struct RenderedVehicle {
    model_rot: Quat,
    model_scale: f32,
    root: Entity,
    bound_ref: Option<u32>,
    bound_visuals: Vec<BoundVisualEntry>,
    asset: String,
    is_nif: bool,
    parts: BTreeMap<String, (Entity, Transform)>,
    overridden_parts: BTreeSet<String>,
    ref_id: u32,
    last_collider_pos: [f32; 3],
    last_authoritative: ([f32; 3], [f32; 4]),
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
    pending_bound_visuals: BTreeMap<HandleToken, u32>,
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
            bound_ref: None,
            bound_visuals: Vec::new(),
            asset: "assets/a.glb".into(),
            is_nif: false,
            parts: BTreeMap::from([("hood".into(), (node, Transform::IDENTITY))]),
            overridden_parts: BTreeSet::new(),
            ref_id: 0,
            last_collider_pos: [0.0; 3],
            last_authoritative: ([0.0; 3], [0.0, 0.0, 0.0, 1.0]),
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

fn bound_visual_transform(
    entry: &BoundVisualEntry,
    cur_pos: [f32; 3],
    cur_rot: [f32; 4],
    cur_cell_origin: Vec3,
) -> Transform {
    if entry.direct_root && entry.in_cell_space {
        let cur_world = bevy::math::Affine3A::from_scale_rotation_translation(
            Vec3::splat(entry.ref_scale),
            (game_quat(cur_rot) * entry.model_rot).normalize(),
            Vec3::from_array(cur_pos),
        );
        let local = bevy::math::Affine3A::from_translation(-cur_cell_origin) * cur_world;
        Transform::from_matrix(Mat4::from(local))
    } else if entry.in_cell_space {
        let have = bevy::math::Affine3A::from_rotation_translation(
            (game_quat(entry.bind_rot) * entry.model_rot).normalize(),
            Vec3::from_array(entry.bind_pos),
        );
        let want = bevy::math::Affine3A::from_rotation_translation(
            (game_quat(cur_rot) * entry.model_rot).normalize(),
            Vec3::from_array(cur_pos),
        );
        let orig_world = bevy::math::Affine3A::from_translation(entry.cell_origin)
            * bevy::math::Affine3A::from_mat4(entry.base_tf.to_matrix());
        let cur_world = want * have.inverse() * orig_world;
        let local = bevy::math::Affine3A::from_translation(-cur_cell_origin) * cur_world;
        Transform::from_matrix(Mat4::from(local))
    } else {
        let have = bevy::math::Affine3A::from_rotation_translation(
            view_rotation(entry.bind_rot),
            nvf_play::space::to_bevy(entry.bind_pos),
        );
        let want = bevy::math::Affine3A::from_rotation_translation(
            view_rotation(cur_rot),
            nvf_play::space::to_bevy(cur_pos),
        );
        Transform::from_matrix(Mat4::from(want * have.inverse()) * entry.base_tf.to_matrix())
    }
}

fn alloc_synthetic_ref_id(
    state: &mut CodemodVehiclesRenderState,
    p4b: Option<&nvf_codemods::codemod_p4b::Phase4bBridge>,
    phys: Option<&nvf_play::phys::PhysState>,
    sim: Option<&nvf_play::sim::SimState>,
    active_bound_refs: &BTreeSet<u32>,
) -> Option<u32> {
    for _ in 0..0x0010_0000u32 {
        let seq = state.next_ref_seq & 0x000F_FFFF;
        state.next_ref_seq = state.next_ref_seq.wrapping_add(1);
        let candidate = VEHICLE_VATS_REF_BASE | seq;
        let in_local = active_bound_refs.contains(&candidate)
            || state.vehicles.values().any(|rv| rv.ref_id == candidate);
        let in_p4b = p4b.is_some_and(|b| {
            b.vehicle_token_for_ref(candidate).is_some()
                || b.rig_token_for_ref(candidate).is_some()
        });
        let in_phys = phys.is_some_and(|p| p.world.has_ref(candidate));
        let in_sim = sim.is_some_and(|s| {
            let fid = fnv_sim::FormId(candidate);
            s.refs.get(fid).is_some() || s.world.peek(fid).is_some()
        });
        if !in_local && !in_p4b && !in_phys && !in_sim {
            return Some(candidate);
        }
    }
    None
}

fn collect_bound_ref_parts(
    roots: &[BoundVisualEntry],
    ref_nodes_q: &Query<(Entity, &nvf_play::RefNodes)>,
    children_q: &Query<&Children>,
    names_q: &Query<(Entity, &Name, &ChildOf)>,
    transforms: &Query<&mut Transform>,
) -> BTreeMap<String, (Entity, Transform)> {
    let mut parts: BTreeMap<String, (Entity, Transform)> = BTreeMap::new();
    // First traverse each root's live `Children` hierarchy (cycle-safe, no fixed node count cap)
    // so stale `RefNodes` entries pointing to reparented-out entities are rejected (R4-M01).
    let mut reachable_by_root: Vec<(Entity, BTreeSet<Entity>)> = Vec::with_capacity(roots.len());
    let mut named_descendants: Vec<(Entity, String, Transform)> = Vec::new();
    for entry in roots {
        let mut reachable = BTreeSet::new();
        let mut stack = vec![entry.entity];
        while let Some(node) = stack.pop() {
            if !reachable.insert(node) {
                continue;
            }
            if let Ok(children) = children_q.get(node) {
                for child in children.iter() {
                    if !reachable.contains(&child) {
                        if let Ok((_, name, _)) = names_q.get(child) {
                            if let Ok(base_tf) = transforms.get(child) {
                                named_descendants.push((
                                    child,
                                    name.as_str().to_owned(),
                                    *base_tf,
                                ));
                            }
                        }
                        stack.push(child);
                    }
                }
            }
        }
        reachable_by_root.push((entry.entity, reachable));
    }
    // RefNodes is authoritative first for valid live descendants of that root (NIF rigs omit
    // `Name` components), checking both the root and any reachable rig child (e.g. under
    // DroppedRoot / ScriptDrawnRoot) while ignoring stale mappings outside `reachable`.
    let has_children = |e: Entity| children_q.get(e).is_ok_and(|c| !c.is_empty());
    for (_, reachable) in &reachable_by_root {
        for &holder in reachable {
            if let Ok((_, rn)) = ref_nodes_q.get(holder) {
                for (name, &entity) in &rn.nodes {
                    if !reachable.contains(&entity) {
                        continue;
                    }
                    if let Ok(base_tf) = transforms.get(entity) {
                        if let Some((existing, existing_tf)) = parts.get_mut(name) {
                            if *existing != entity {
                                if !has_children(*existing) && has_children(entity) {
                                    *existing = entity;
                                    *existing_tf = *base_tf;
                                } else {
                                    debug!(
                                        "codemod[vehicles]: duplicate RefNodes part name '{name}' on bound ref"
                                    );
                                }
                            }
                        } else {
                            parts.insert(name.clone(), (entity, *base_tf));
                        }
                    }
                }
            }
        }
    }
    // Insert any remaining reachable `Name` descendants not already mapped via `RefNodes`,
    // still upgrading a childless duplicate to a parent entity that has children.
    for (child, name, base_tf) in named_descendants {
        if let Some((existing, existing_tf)) = parts.get_mut(&name) {
            if *existing != child {
                if !has_children(*existing) && has_children(child) {
                    *existing = child;
                    *existing_tf = base_tf;
                } else {
                    debug!(
                        "codemod[vehicles]: duplicate child part name '{name}' on bound ref"
                    );
                }
            }
        } else {
            parts.insert(name, (child, base_tf));
        }
    }
    parts
}

#[allow(clippy::type_complexity)]
fn has_matching_or_draw_only_ancestor(
    mut entity: Entity,
    esm_ref: u32,
    parents_q: &Query<&ChildOf>,
    ref_visuals: &Query<(Entity, &nvf_play::RefVisual, Option<&ChildOf>), Without<nvf_play::DrawOnly>>,
    draw_only_q: &Query<(), With<nvf_play::DrawOnly>>,
) -> bool {
    let mut seen = BTreeSet::new();
    while let Ok(parent) = parents_q.get(entity) {
        let p = parent.parent();
        if !seen.insert(p) {
            break;
        }
        if draw_only_q.contains(p) {
            return true;
        }
        if let Ok((_, rv, _)) = ref_visuals.get(p) {
            if rv.0 == esm_ref {
                return true;
            }
        }
        entity = p;
    }
    false
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn find_bound_ref_roots(
    esm_ref: u32,
    dropped_roots_q: &Query<(Entity, &nvf_play::dropped::DroppedRoot, Option<&ChildOf>), Without<nvf_play::DrawOnly>>,
    script_drawn_roots_q: &Query<(Entity, &nvf_play::script_draw::ScriptDrawnRoot, Option<&ChildOf>), Without<nvf_play::DrawOnly>>,
    ref_visuals: &Query<(Entity, &nvf_play::RefVisual, Option<&ChildOf>), Without<nvf_play::DrawOnly>>,
    ref_nodes_q: &Query<(Entity, &nvf_play::RefNodes)>,
    cells_q: &Query<Entity, Or<(With<nvf_play::RenderCell>, With<nvf_play::DrawOnlyCell>)>>,
    draw_only_q: &Query<(), With<nvf_play::DrawOnly>>,
    parents_q: &Query<&ChildOf>,
) -> Vec<(Entity, bool, bool)> {
    let mut seen = BTreeSet::new();
    let mut roots = Vec::new();
    // Runtime-created (`PlaceAtMe` / dropped) and script-enabled references mount their
    // `RefVisual` shapes as local-space children under `DroppedRoot` / `ScriptDrawnRoot`
    // (direct child of `RenderCell`). Always drive the container root so child meshes keep
    // their local NIF transforms intact instead of double-transforming or switching space.
    for (e, dr, parent) in dropped_roots_q.iter() {
        if dr.0 != esm_ref {
            continue;
        }
        if has_matching_or_draw_only_ancestor(e, esm_ref, parents_q, ref_visuals, draw_only_q) {
            continue;
        }
        let in_cell_space = parent.map(ChildOf::parent).is_some_and(|p| cells_q.contains(p));
        if seen.insert(e) {
            roots.push((e, in_cell_space, true));
        }
    }
    for (e, sr, parent) in script_drawn_roots_q.iter() {
        if sr.0 != esm_ref {
            continue;
        }
        if has_matching_or_draw_only_ancestor(e, esm_ref, parents_q, ref_visuals, draw_only_q) {
            continue;
        }
        let in_cell_space = parent.map(ChildOf::parent).is_some_and(|p| cells_q.contains(p));
        if seen.insert(e) {
            roots.push((e, in_cell_space, true));
        }
    }
    if !roots.is_empty() {
        return roots;
    }
    for (e, rn) in ref_nodes_q.iter() {
        // Require the RefNodes entity to carry a matching non-DrawOnly RefVisual (R2-H05).
        if rn.reference != esm_ref || draw_only_q.contains(e) {
            continue;
        }
        let Ok((_, rv, parent)) = ref_visuals.get(e) else {
            continue;
        };
        if rv.0 != esm_ref {
            continue;
        }
        if has_matching_or_draw_only_ancestor(e, esm_ref, parents_q, ref_visuals, draw_only_q) {
            continue;
        }
        let in_cell_space = parent.map(ChildOf::parent).is_some_and(|p| cells_q.contains(p));
        if seen.insert(e) {
            roots.push((e, in_cell_space, false));
        }
    }
    for (e, rv, parent) in ref_visuals.iter() {
        if rv.0 != esm_ref || !seen.insert(e) {
            continue;
        }
        if has_matching_or_draw_only_ancestor(e, esm_ref, parents_q, ref_visuals, draw_only_q) {
            continue;
        }
        let in_cell_space = parent.map(ChildOf::parent).is_some_and(|p| cells_q.contains(p));
        roots.push((e, in_cell_space, false));
    }
    roots
}

fn restore_bound_parts(
    parts: &BTreeMap<String, (Entity, Transform)>,
    overridden_parts: &BTreeSet<String>,
    transforms: &mut Query<&mut Transform>,
) {
    for name in overridden_parts {
        let Some((entity, base_tf)) = parts.get(name) else {
            continue;
        };
        if let Ok(mut part_tf) = transforms.get_mut(*entity) {
            *part_tf = *base_tf;
        }
    }
}

fn restore_bound_root_to_authoritative(
    rv: &RenderedVehicle,
    transforms: &mut Query<&mut Transform>,
    commands: &mut Commands,
    parents_q: &Query<&ChildOf>,
    sim: Option<&nvf_play::sim::SimState>,
    drawn: Option<&mut nvf_play::dropped::Drawn>,
) {
    let Some(esm_ref) = rv.bound_ref else { return };
    let sim_pose = sim
        .and_then(|s| s.world.peek(fnv_sim::FormId(esm_ref)))
        .map(|r| {
            let mat_rm = fnv_world::transform::ref_rotation(r.rot);
            let mat = Mat3::from_cols_array(&mat_rm).transpose();
            (r.pos, Quat::from_mat3(&mat).normalize())
        });
    for entry in &rv.bound_visuals {
        let (auth_pos, auth_rot) = match sim_pose {
            Some((pos, ref_q)) => (pos, (ref_q * entry.model_rot.conjugate()).normalize().to_array()),
            None => rv.last_authoritative,
        };
        let cur_cell_origin = if entry.in_cell_space {
            parents_q
                .get(entry.entity)
                .ok()
                .map(ChildOf::parent)
                .and_then(|p| transforms.get(p).ok())
                .map(|t| t.translation)
                .unwrap_or(entry.cell_origin)
        } else {
            Vec3::ZERO
        };
        if let Ok(mut root_tf) = transforms.get_mut(entry.entity) {
            *root_tf = bound_visual_transform(entry, auth_pos, auth_rot, cur_cell_origin);
            if entry.in_cell_space && !entry.direct_root && sim.is_some() {
                let baked = bevy::math::Affine3A::from_scale_rotation_translation(
                    Vec3::splat(entry.ref_scale),
                    (game_quat(auth_rot) * entry.model_rot).normalize(),
                    Vec3::from_array(auth_pos),
                );
                commands
                    .entity(entry.entity)
                    .insert(nvf_play::moved::Baked(baked));
            }
        }
    }
    if let Some(d) = drawn {
        d.invalidate_pose(esm_ref);
    }
}

// The two hubs can be children of different axles. Stop before the chassis,
// whose transform places the whole model in the world.
fn wheel_delta(world: &World, root: Entity, parts: &BTreeMap<String, (Entity, Transform)>) -> Option<Vec3> {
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

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn drive_vehicles(
    (bridge2d, bridge2a, p4b, mut staged, mut drawn): (
        Option<Res<Phase2dBridge>>,
        Option<Res<Phase2aBridge>>,
        Option<Res<nvf_codemods::codemod_p4b::Phase4bBridge>>,
        Option<ResMut<nvf_play::phys::StagedPhys>>,
        Option<ResMut<nvf_play::dropped::Drawn>>,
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
    mut transforms: Query<&mut Transform>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    (
        dropped_roots_q,
        script_drawn_roots_q,
        ref_visuals,
        ref_nodes_q,
        cells_q,
        children_q,
        names_q,
        draw_only_q,
        parents_q,
    ): (
        Query<(Entity, &nvf_play::dropped::DroppedRoot, Option<&ChildOf>), Without<nvf_play::DrawOnly>>,
        Query<(Entity, &nvf_play::script_draw::ScriptDrawnRoot, Option<&ChildOf>), Without<nvf_play::DrawOnly>>,
        Query<(Entity, &nvf_play::RefVisual, Option<&ChildOf>), Without<nvf_play::DrawOnly>>,
        Query<(Entity, &nvf_play::RefNodes)>,
        Query<Entity, Or<(With<nvf_play::RenderCell>, With<nvf_play::DrawOnlyCell>)>>,
        Query<&Children>,
        Query<(Entity, &Name, &ChildOf)>,
        Query<(), With<nvf_play::DrawOnly>>,
        Query<&ChildOf>,
    ),
) {
    let Some(bridge2d) = bridge2d else { return };
    let mut assets = nif_ctx.into_assets();
    let mut snapshot = bridge2d.render_snapshot();
    // One that waits in another place is not here to be seen or hit.
    snapshot.retain(|v| !v.away);
    let active_tokens: BTreeSet<HandleToken> = snapshot.iter().map(|v| v.token).collect();
    let active_bound_refs: BTreeSet<u32> = snapshot.iter().filter_map(|v| v.bound_ref).collect();
    state
        .pending_bound_visuals
        .retain(|t, _| active_tokens.contains(t));

    // 1. Despawn retired or unloaded vehicles cleanly (preserving bound ESM refs).
    let stale: Vec<HandleToken> = state
        .vehicles
        .keys()
        .copied()
        .filter(|t| !active_tokens.contains(t))
        .collect();
    for tok in stale {
        if let Some(rv) = state.vehicles.remove(&tok) {
            if rv.bound_ref.is_some() {
                restore_bound_parts(&rv.parts, &rv.overridden_parts, &mut transforms);
                restore_bound_root_to_authoritative(
                    &rv,
                    &mut transforms,
                    &mut commands,
                    &parents_q,
                    sim.as_deref(),
                    drawn.as_deref_mut(),
                );
            } else {
                commands.entity(rv.root).try_despawn();
                if let Some(phys) = phys.as_deref_mut() {
                    phys.world.remove_ref(rv.ref_id);
                }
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

    // 2. Spawn new vehicles (or attach to existing bound ESM refs) and sync poses.
    for item in snapshot {
        if item.bound_ref.is_some() && !item.bound_pose_ready {
            // Wait until pre_physics_vehicles validates the target ref and seeds its authoritative pose.
            continue;
        }
        // Detect streaming detachment for an already-attached bound vehicle.
        // If `dropped::sync_drawn` / `script_draw` replaced the container root in the same
        // frame (e.g. driving a `PlaceAtMe` vehicle across an exterior cell boundary), keep
        // the binding alive and let root reconciliation below adopt the replacement root.
        if let Some(existing) = state.vehicles.get(&item.token) {
            if let Some(esm_ref) = existing.bound_ref {
                let any_alive = existing.bound_visuals.iter().any(|b| {
                    dropped_roots_q.contains(b.entity)
                        || script_drawn_roots_q.contains(b.entity)
                        || ref_visuals.contains(b.entity)
                        || ref_nodes_q.contains(b.entity)
                });
                if !any_alive {
                    let replacement_roots = find_bound_ref_roots(
                        esm_ref,
                        &dropped_roots_q,
                        &script_drawn_roots_q,
                        &ref_visuals,
                        &ref_nodes_q,
                        &cells_q,
                        &draw_only_q,
                        &parents_q,
                    );
                    if replacement_roots.is_empty() {
                        if let Some(old) = state.vehicles.remove(&item.token) {
                            restore_bound_parts(&old.parts, &old.overridden_parts, &mut transforms);
                        }
                        if let Some(p4b) = p4b.as_deref() {
                            p4b.unbind_vehicle_ref(item.token);
                        }
                        bridge2d.report_bound_visual_lost(item.token);
                        continue;
                    }
                }
            }
        }
        let tf = chassis_transform(item.pos, item.rot, Quat::IDENTITY, 1.0);
        let needs_spawn = match state.vehicles.get(&item.token) {
            Some(existing) => {
                existing.bound_ref != item.bound_ref
                    || existing.asset != item.asset
                    || p4b.as_deref().is_some_and(|bridge| {
                        !bridge.update_vehicle_pose(
                            item.token,
                            item.phys_id,
                            existing.ref_id,
                            item.pos,
                        )
                    })
            }
            None => true,
        };
        if needs_spawn {
            if let Some(old) = state.vehicles.remove(&item.token) {
                if old.bound_ref.is_some() {
                    restore_bound_parts(&old.parts, &old.overridden_parts, &mut transforms);
                    restore_bound_root_to_authoritative(
                        &old,
                        &mut transforms,
                        &mut commands,
                        &parents_q,
                        sim.as_deref(),
                        drawn.as_deref_mut(),
                    );
                } else {
                    commands.entity(old.root).try_despawn();
                    if let Some(phys) = phys.as_deref_mut() {
                        phys.world.remove_ref(old.ref_id);
                    }
                }
                if let Some(p4b) = p4b.as_deref() {
                    p4b.unbind_vehicle_ref(item.token);
                }
            }
            if let Some(esm_ref) = item.bound_ref {
                let roots = find_bound_ref_roots(
                    esm_ref,
                    &dropped_roots_q,
                    &script_drawn_roots_q,
                    &ref_visuals,
                    &ref_nodes_q,
                    &cells_q,
                    &draw_only_q,
                    &parents_q,
                );
                let ref_scale = sim
                    .as_deref()
                    .map(|s| s.ref_scale(esm_ref))
                    .unwrap_or(1.0);
                let bound_model_rot =
                    nvf_codemods::codemod_p2d::nif_model_forward_quat(item.model.as_ref());
                let (bind_ref_pos, bind_ref_rot) =
                    item.bind_origin_pose.unwrap_or((item.pos, item.rot));
                let bound_visuals: Vec<BoundVisualEntry> = roots
                    .into_iter()
                    .filter_map(|(entity, in_cell_space, direct_root)| {
                        let base_tf = *transforms.get(entity).ok()?;
                        let cell_origin = if in_cell_space {
                            parents_q
                                .get(entity)
                                .ok()
                                .map(ChildOf::parent)
                                .and_then(|p| transforms.get(p).ok())
                                .map(|t| t.translation)
                                .unwrap_or(Vec3::ZERO)
                        } else {
                            Vec3::ZERO
                        };
                        Some(BoundVisualEntry {
                            entity,
                            in_cell_space,
                            direct_root,
                            model_rot: bound_model_rot,
                            base_tf,
                            cell_origin,
                            ref_scale,
                            bind_pos: bind_ref_pos,
                            bind_rot: bind_ref_rot,
                        })
                    })
                    .collect();
                if bound_visuals.is_empty() {
                    let waited = state.pending_bound_visuals.entry(item.token).or_insert(0);
                    *waited = waited.saturating_add(1);
                    if *waited >= MAX_INITIAL_VISUAL_FRAMES {
                        state.pending_bound_visuals.remove(&item.token);
                        warn!(
                            "codemod[vehicles]: retiring bound ref {esm_ref:#x} after {MAX_INITIAL_VISUAL_FRAMES} frames without a live visual entity"
                        );
                        if let Some(p4b) = p4b.as_deref() {
                            p4b.unbind_vehicle_ref(item.token);
                        }
                        bridge2d.report_bound_visual_lost(item.token);
                    }
                    continue;
                }
                state.pending_bound_visuals.remove(&item.token);
                let root = bound_visuals[0].entity;
                let parts = collect_bound_ref_parts(
                    &bound_visuals,
                    &ref_nodes_q,
                    &children_q,
                    &names_q,
                    &transforms,
                );
                if let Some(phys) = phys.as_deref_mut() {
                    phys.world.set_vehicle_own_refs(item.phys_id, [esm_ref]);
                }
                if let Some(p4b) = p4b.as_deref() {
                    p4b.bind_vehicle_ref(item.token, esm_ref);
                    p4b.bind_vehicle_body(item.phys_id, esm_ref);
                    p4b.update_bound_object_pose(esm_ref, item.pos);
                }
                state.vehicles.insert(
                    item.token,
                    RenderedVehicle {
                        model_rot: Quat::IDENTITY,
                        model_scale: 1.0,
                        root,
                        bound_ref: Some(esm_ref),
                        bound_visuals,
                        asset: item.asset,
                        is_nif: false,
                        parts,
                        overridden_parts: BTreeSet::new(),
                        ref_id: esm_ref,
                        last_collider_pos: item.pos,
                        last_authoritative: (item.pos, item.rot),
                    },
                );
            } else {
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
                            (
                                e,
                                spawned_parts
                                    .into_iter()
                                    .map(|(k, (ent, part_tf, _))| (k, (ent, part_tf)))
                                    .collect(),
                            )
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
                let Some(ref_id) = alloc_synthetic_ref_id(
                    &mut state,
                    p4b.as_deref(),
                    phys.as_deref(),
                    sim.as_deref(),
                    &active_bound_refs,
                ) else {
                    warn!(
                        "codemod[vehicles]: synthetic VATS ref ID range exhausted for vehicle token {}",
                        item.token.get()
                    );
                    commands.entity(root).try_despawn();
                    continue;
                };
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
                        bound_ref: None,
                        bound_visuals: Vec::new(),
                        asset: item.asset,
                        is_nif,
                        parts,
                        overridden_parts: BTreeSet::new(),
                        ref_id,
                        last_collider_pos: item.pos,
                        last_authoritative: (item.pos, item.rot),
                    },
                );
            }
        }

        if let Some(rv) = state.vehicles.get_mut(&item.token) {
            rv.last_authoritative = (item.pos, item.rot);
            if rv.bound_ref.is_none() {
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
                    *root_tf = chassis_transform(item.pos, item.rot, rv.model_rot, rv.model_scale);
                }
            } else {
                // Reconcile changed root sets (partial despawn, cell boundary handoff, or newly streamed sibling) (R2-H05).
                if let Some(esm_ref) = rv.bound_ref {
                    let current_roots = find_bound_ref_roots(
                        esm_ref,
                        &dropped_roots_q,
                        &script_drawn_roots_q,
                        &ref_visuals,
                        &ref_nodes_q,
                        &cells_q,
                        &draw_only_q,
                        &parents_q,
                    );
                    let cur_set: BTreeSet<Entity> =
                        current_roots.iter().map(|(e, _, _)| *e).collect();
                    let old_set: BTreeSet<Entity> =
                        rv.bound_visuals.iter().map(|b| b.entity).collect();
                    let bound_model_rot =
                        nvf_codemods::codemod_p2d::nif_model_forward_quat(item.model.as_ref());
                    if cur_set != old_set {
                        let ref_scale = sim
                            .as_deref()
                            .map(|s| s.ref_scale(esm_ref))
                            .unwrap_or(1.0);
                        let mut reconciled: Vec<BoundVisualEntry> = rv
                            .bound_visuals
                            .iter()
                            .copied()
                            .filter(|b| cur_set.contains(&b.entity))
                            .collect();
                        for (entity, in_cell_space, direct_root) in current_roots {
                            if old_set.contains(&entity) {
                                continue;
                            }
                            let Ok(base_tf) = transforms.get(entity).copied() else {
                                continue;
                            };
                            let cell_origin = if in_cell_space {
                                parents_q
                                    .get(entity)
                                    .ok()
                                    .map(ChildOf::parent)
                                    .and_then(|p| transforms.get(p).ok())
                                    .map(|t| t.translation)
                                    .unwrap_or(Vec3::ZERO)
                            } else {
                                Vec3::ZERO
                            };
                            reconciled.push(BoundVisualEntry {
                                entity,
                                in_cell_space,
                                direct_root,
                                model_rot: bound_model_rot,
                                base_tf,
                                cell_origin,
                                ref_scale,
                                bind_pos: item.pos,
                                bind_rot: item.rot,
                            });
                        }
                        rv.bound_visuals = reconciled;
                        if let Some(first) = rv.bound_visuals.first() {
                            rv.root = first.entity;
                        }
                    }
                    for entry in &mut rv.bound_visuals {
                        entry.model_rot = bound_model_rot;
                    }
                }
                // Reconcile `rv.parts` against the live hierarchy so despawned or reparented
                // nodes lose vehicle ownership and same-name replacements are adopted (R3-M02).
                let current_parts = collect_bound_ref_parts(
                    &rv.bound_visuals,
                    &ref_nodes_q,
                    &children_q,
                    &names_q,
                    &transforms,
                );
                let mut next_parts = BTreeMap::new();
                for (name, (old_entity, saved_base_tf)) in &rv.parts {
                    match current_parts.get(name) {
                        Some((cur_entity, _)) if cur_entity == old_entity => {
                            next_parts.insert(name.clone(), (*old_entity, *saved_base_tf));
                        }
                        _ => {
                            if rv.overridden_parts.remove(name) {
                                if let Ok(mut old_tf) = transforms.get_mut(*old_entity) {
                                    *old_tf = *saved_base_tf;
                                }
                            }
                        }
                    }
                }
                for (name, (cur_entity, cur_tf)) in current_parts {
                    next_parts.entry(name).or_insert((cur_entity, cur_tf));
                }
                rv.parts = next_parts;
                let cur_rot_q = game_quat(item.rot);
                for entry in &rv.bound_visuals {
                    let cur_cell_origin = if entry.in_cell_space {
                        parents_q
                            .get(entry.entity)
                            .ok()
                            .map(ChildOf::parent)
                            .and_then(|p| transforms.get(p).ok())
                            .map(|t| t.translation)
                            .unwrap_or(entry.cell_origin)
                    } else {
                        Vec3::ZERO
                    };
                    if let Ok(mut root_tf) = transforms.get_mut(entry.entity) {
                        *root_tf = bound_visual_transform(
                            entry,
                            item.pos,
                            item.rot,
                            cur_cell_origin,
                        );
                        // Keep `moved::Baked` aligned with the rendered pose so `RefRepose`
                        // after unbind does not double-transform placed visual entities.
                        if entry.in_cell_space && !entry.direct_root && sim.is_some() {
                            let baked = bevy::math::Affine3A::from_scale_rotation_translation(
                                Vec3::splat(entry.ref_scale),
                                (cur_rot_q * entry.model_rot).normalize(),
                                Vec3::from_array(item.pos),
                            );
                            commands
                                .entity(entry.entity)
                                .insert(nvf_play::moved::Baked(baked));
                        }
                    }
                }
            }
            let use_nif_space = rv.bound_ref.is_some() || rv.is_nif;
            let mut touched_parts = Vec::new();
            for (part_name, (entity, base_tf)) in &rv.parts {
                if let Some(ov) = item.part_transforms.get(part_name) {
                    if let Ok(mut part_tf) = transforms.get_mut(*entity) {
                        *part_tf = if use_nif_space {
                            apply_part_override_nif(*base_tf, *ov)
                        } else {
                            apply_part_override(*base_tf, *ov, rv.model_rot, rv.model_scale)
                        };
                    }
                    touched_parts.push(part_name.clone());
                }
            }
            for name in touched_parts {
                rv.overridden_parts.insert(name);
            }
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
    fn bound_ref_attaches_without_duplicate_updates_parts_and_preserves_entity_on_unbind() {
        const BOUND_REF: u32 = 0x0000_0042;
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "bound-veh-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(77).unwrap();
        let p2d = Phase2dBridge::new();
        let p4b = nvf_codemods::codemod_p4b::Phase4bBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "rigged-car".into(),
                        name: "Rigged Car".into(),
                        asset: "assets/unused.glb".into(),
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
                command: Phase2dCommand::BindRef {
                    token: veh_tok,
                    vehicle_key: "rigged-car".into(),
                    target_ref: BOUND_REF,
                },
            },
        ]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.insert_resource(p4b.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        // Give the bound ref a static collider so we can prove unbind does not remove it.
        app.world_mut()
            .resource_mut::<nvf_play::phys::PhysState>()
            .world
            .add_static_box(BOUND_REF, [1000.0, 0.0, 0.0], [10.0, 10.0, 10.0]);

        // Place a cell, a DrawOnly decoy (must be ignored), and the real RefVisual + RefNodes root.
        let cell_origin = Vec3::new(1000.0, 0.0, 0.0);
        let cell = app
            .world_mut()
            .spawn((
                nvf_play::RenderCell::Interior(0x200),
                Transform::from_translation(cell_origin),
            ))
            .id();
        let _decoy = app
            .world_mut()
            .spawn((
                nvf_play::RefVisual(BOUND_REF),
                nvf_play::DrawOnly,
                Transform::IDENTITY,
                ChildOf(cell),
            ))
            .id();
        let wheel_base = Transform::from_xyz(10.0, 20.0, 0.0);
        let turret_base = Transform::from_xyz(0.0, 0.0, 30.0);
        let wheel = app.world_mut().spawn(wheel_base).id();
        let turret = app
            .world_mut()
            .spawn((Name::new("turret"), turret_base))
            .id();
        let mut nodes = std::collections::HashMap::new();
        nodes.insert("wheel_fl".to_owned(), wheel);
        let ref_root = app
            .world_mut()
            .spawn((
                nvf_play::RefVisual(BOUND_REF),
                nvf_play::RefNodes {
                    reference: BOUND_REF,
                    nodes,
                },
                Transform::from_scale(Vec3::splat(1.25)),
                ChildOf(cell),
            ))
            .id();
        app.world_mut()
            .entity_mut(ref_root)
            .add_children(&[wheel, turret]);
        // Seed initial authoritative pose so `bound_pose_ready` is true (as pre_physics_vehicles does).
        p2d.test_set_vehicle_pose(veh_tok, [1000.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);

        let meshes_before = app.world_mut().query::<&Mesh3d>().iter(app.world()).count();
        app.update();
        let meshes_after = app.world_mut().query::<&Mesh3d>().iter(app.world()).count();
        assert_eq!(meshes_after, meshes_before, "bind_ref must not spawn a duplicate mesh");

        let phys_id = p2d.render_snapshot()[0].phys_id;
        {
            let state = app.world().resource::<CodemodVehiclesRenderState>();
            let rv = &state.vehicles[&veh_tok];
            assert_eq!(rv.root, ref_root);
            assert_eq!(rv.ref_id, BOUND_REF);
            assert_eq!(rv.bound_ref, Some(BOUND_REF));
            assert!(rv.bound_visuals[0].in_cell_space);
        }
        assert_eq!(p4b.vehicle_token_for_ref(BOUND_REF), Some(veh_tok));
        assert_eq!(p4b.vehicle_token_for_hit(phys_id), Some(veh_tok));

        // Move vehicle and override both a RefNodes child and a Name child.
        let new_pos = [1050.0, -40.0, 12.0];
        let yaw = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        p2d.test_set_vehicle_pose(veh_tok, new_pos, yaw.to_array());
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "wheel_fl".into(),
                    local_pos: [0.0, 0.0, -4.0],
                    local_rot: [0.0, 0.0, 0.0, 1.0],
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "turret".into(),
                    local_pos: [2.0, 0.0, 0.0],
                    local_rot: Quat::from_rotation_z(0.5).to_array(),
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
        ]);
        app.update();

        let root_tf = *app.world().get::<Transform>(ref_root).unwrap();
        assert!((root_tf.translation - (Vec3::from_array(new_pos) - cell_origin)).length() < 1e-4);
        assert!(root_tf.rotation.dot(yaw).abs() > 1.0 - 1e-5);
        assert!((root_tf.scale - Vec3::splat(1.25)).length() < 1e-4);
        assert_eq!(
            app.world().get::<Transform>(wheel).unwrap().translation,
            wheel_base.translation + Vec3::new(0.0, 0.0, -4.0)
        );
        assert_eq!(
            app.world().get::<Transform>(turret).unwrap().translation,
            turret_base.translation + Vec3::new(2.0, 0.0, 0.0)
        );

        // UnbindRef preserves the placed entity at its final pose, restores child base transforms,
        // clears VATS bindings, and keeps the static collider intact.
        p2d.apply_actions(&[Phase2dAction::Command {
            owner,
            command: Phase2dCommand::UnbindRef { token: veh_tok },
        }]);
        app.update();

        assert!(app.world().get_entity(ref_root).is_ok(), "bound RefVisual must not be despawned");
        let final_tf = *app.world().get::<Transform>(ref_root).unwrap();
        assert!((final_tf.translation - (Vec3::from_array(new_pos) - cell_origin)).length() < 1e-4);
        assert_eq!(*app.world().get::<Transform>(wheel).unwrap(), wheel_base);
        assert_eq!(*app.world().get::<Transform>(turret).unwrap(), turret_base);
        assert_eq!(p4b.vehicle_token_for_ref(BOUND_REF), None);
        assert_eq!(p4b.vehicle_token_for_hit(phys_id), None);
        assert!(app
            .world_mut()
            .resource_mut::<nvf_play::phys::PhysState>()
            .world
            .remove_ref(BOUND_REF));
    }

    #[test]
    fn multi_shape_bound_ref_moves_coherently_and_retires_on_stream_out() {
        const BOUND_REF: u32 = 0x0000_0055;
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "multishape-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(91).unwrap();
        let p2d = Phase2dBridge::new();
        let p4b = nvf_codemods::codemod_p4b::Phase4bBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "multi-car".into(),
                        name: "Multi Car".into(),
                        asset: "assets/unused.glb".into(),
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
                owner,
                command: Phase2dCommand::BindRef {
                    token: veh_tok,
                    vehicle_key: "multi-car".into(),
                    target_ref: BOUND_REF,
                },
            },
        ]);
        p2d.test_set_vehicle_pose(veh_tok, [1000.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.insert_resource(p4b.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        let cell = app
            .world_mut()
            .spawn((
                nvf_play::RenderCell::Interior(0x201),
                Transform::from_translation(Vec3::new(1000.0, 0.0, 0.0)),
            ))
            .id();
        let shape_a = app
            .world_mut()
            .spawn((
                nvf_play::RefVisual(BOUND_REF),
                Transform::from_xyz(0.0, 20.0, 0.0),
                ChildOf(cell),
            ))
            .id();
        let shape_b = app
            .world_mut()
            .spawn((
                nvf_play::RefVisual(BOUND_REF),
                Transform::from_xyz(0.0, -20.0, 10.0),
                ChildOf(cell),
            ))
            .id();

        app.update();
        assert_eq!(
            app.world().resource::<CodemodVehiclesRenderState>().vehicles[&veh_tok]
                .bound_visuals
                .len(),
            2
        );
        p2d.test_set_vehicle_pose(veh_tok, [1050.0, 0.0, 5.0], [0.0, 0.0, 0.0, 1.0]);
        app.update();
        let tf_a = *app.world().get::<Transform>(shape_a).unwrap();
        let tf_b = *app.world().get::<Transform>(shape_b).unwrap();
        assert!((tf_a.translation - Vec3::new(50.0, 20.0, 5.0)).length() < 1e-4);
        assert!((tf_b.translation - Vec3::new(50.0, -20.0, 15.0)).length() < 1e-4);

        // Simulate cell stream-out: both RefVisual entities vanish -> vehicle retired & handle reclaimed.
        app.world_mut().despawn(shape_a);
        app.world_mut().despawn(shape_b);
        app.update();
        assert!(!app
            .world()
            .resource::<CodemodVehiclesRenderState>()
            .vehicles
            .contains_key(&veh_tok));
        assert_eq!(p4b.vehicle_token_for_ref(BOUND_REF), None);
        assert!(!p2d.is_ref_bound(BOUND_REF));
    }

    #[test]
    fn synthetic_vats_ref_id_skips_occupied_bound_and_p4b_refs() {
        let mut state = CodemodVehiclesRenderState::default();
        let p4b = nvf_codemods::codemod_p4b::Phase4bBridge::new();
        let mut phys = nvf_play::phys::PhysState::default();
        let occupied_local = VEHICLE_VATS_REF_BASE;
        let occupied_p4b = VEHICLE_VATS_REF_BASE | 1;
        let occupied_phys = VEHICLE_VATS_REF_BASE | 2;
        let occupied_sim_placed = VEHICLE_VATS_REF_BASE | 3;
        let mut bound = BTreeSet::new();
        bound.insert(occupied_local);
        p4b.bind_vehicle_ref(HandleToken::new(55).unwrap(), occupied_p4b);
        assert!(phys
            .world
            .add_static_box(occupied_phys, [0.0; 3], [10.0; 3]));
        // Unmaterialized placement in `sim.refs` only (not in `sim.world` or `PhysWorld`) (R3-M01).
        let sim = nvf_play::sim::SimState::over_placed([nvf_play::sim::placed_ref(
            occupied_sim_placed,
        )]);
        assert!(sim.world.peek(fnv_sim::FormId(occupied_sim_placed)).is_none());
        let allocated =
            alloc_synthetic_ref_id(&mut state, Some(&p4b), Some(&phys), Some(&sim), &bound)
                .unwrap();
        assert_ne!(allocated, occupied_local);
        assert_ne!(allocated, occupied_p4b);
        assert_ne!(allocated, occupied_phys);
        assert_ne!(allocated, occupied_sim_placed);
        assert_eq!(allocated, VEHICLE_VATS_REF_BASE | 4);
    }

    #[test]
    fn initial_absent_bound_visual_retires_after_retry_budget() {
        const BOUND_REF: u32 = 0x0000_0066;
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "missing-vis-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(92).unwrap();
        let p2d = Phase2dBridge::new();
        let p4b = nvf_codemods::codemod_p4b::Phase4bBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "ghost-car".into(),
                        name: "Ghost Car".into(),
                        asset: "assets/unused.glb".into(),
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
                owner,
                command: Phase2dCommand::BindRef {
                    token: veh_tok,
                    vehicle_key: "ghost-car".into(),
                    target_ref: BOUND_REF,
                },
            },
        ]);
        p2d.test_set_vehicle_pose(veh_tok, [0.0; 3], [0.0, 0.0, 0.0, 1.0]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.insert_resource(p4b);
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        for _ in 0..MAX_INITIAL_VISUAL_FRAMES {
            app.update();
        }
        assert!(!p2d.is_ref_bound(BOUND_REF));
        assert!(!app
            .world()
            .resource::<CodemodVehiclesRenderState>()
            .pending_bound_visuals
            .contains_key(&veh_tok));
    }

    #[test]
    fn nested_ref_visual_and_despawned_part_replacement() {
        const BOUND_REF: u32 = 0x0000_0077;
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "nested-part-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(93).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "nested-car".into(),
                        name: "Nested Car".into(),
                        asset: "assets/unused.glb".into(),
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
                command: Phase2dCommand::BindRef {
                    token: veh_tok,
                    vehicle_key: "nested-car".into(),
                    target_ref: BOUND_REF,
                },
            },
        ]);
        p2d.test_set_vehicle_pose(veh_tok, [1000.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        let cell = app
            .world_mut()
            .spawn((
                nvf_play::RenderCell::Interior(0x202),
                Transform::from_translation(Vec3::new(1000.0, 0.0, 0.0)),
            ))
            .id();
        let root = app
            .world_mut()
            .spawn((
                nvf_play::RefVisual(BOUND_REF),
                Transform::IDENTITY,
                ChildOf(cell),
            ))
            .id();
        // Untagged intermediate node between two RefVisual(BOUND_REF) entities (R2-H05).
        let mid = app.world_mut().spawn(Transform::IDENTITY).id();
        let nested_child = app
            .world_mut()
            .spawn((nvf_play::RefVisual(BOUND_REF), Transform::from_xyz(0.0, 10.0, 0.0)))
            .id();
        let old_wheel = app
            .world_mut()
            .spawn((Name::new("wheel_fl"), Transform::from_xyz(5.0, 0.0, 0.0)))
            .id();
        app.world_mut().entity_mut(mid).add_child(nested_child);
        app.world_mut()
            .entity_mut(root)
            .add_children(&[mid, old_wheel]);

        app.update();
        assert_eq!(
            app.world().resource::<CodemodVehiclesRenderState>().vehicles[&veh_tok]
                .bound_visuals
                .len(),
            1,
            "nested RefVisual under untagged intermediate node must not be added as a separate root"
        );

        // Move root and ensure nested child local transform was NOT double-transformed.
        p2d.test_set_vehicle_pose(veh_tok, [1040.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
        app.update();
        assert!((app.world().get::<Transform>(root).unwrap().translation.x - 40.0).abs() < 1e-4);
        assert!((app.world().get::<Transform>(nested_child).unwrap().translation.x).abs() < 1e-4);

        // Replace despawned named part child (R2-M03).
        app.world_mut().despawn(old_wheel);
        let new_wheel_base = Transform::from_xyz(7.0, 0.0, 0.0);
        let new_wheel = app
            .world_mut()
            .spawn((Name::new("wheel_fl"), new_wheel_base))
            .id();
        app.world_mut().entity_mut(root).add_child(new_wheel);
        p2d.apply_actions(&[Phase2dAction::Command {
            owner,
            command: Phase2dCommand::SetPartTransform {
                token: veh_tok,
                part_name: "wheel_fl".into(),
                local_pos: [0.0, 0.0, 3.0],
                local_rot: [0.0, 0.0, 0.0, 1.0],
                local_scale: [1.0, 1.0, 1.0],
            },
        }]);
        app.update();
        assert_eq!(
            app.world().get::<Transform>(new_wheel).unwrap().translation,
            new_wheel_base.translation + Vec3::new(0.0, 0.0, 3.0)
        );
    }

    #[test]
    fn reparented_part_loses_vehicle_ownership_and_adopts_replacement() {
        const BOUND_REF: u32 = 0x0000_0088;
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "reparent-part-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(94).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "reparent-car".into(),
                        name: "Reparent Car".into(),
                        asset: "assets/unused.glb".into(),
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
                command: Phase2dCommand::BindRef {
                    token: veh_tok,
                    vehicle_key: "reparent-car".into(),
                    target_ref: BOUND_REF,
                },
            },
        ]);
        p2d.test_set_vehicle_pose(veh_tok, [1000.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        let cell = app
            .world_mut()
            .spawn((
                nvf_play::RenderCell::Interior(0x203),
                Transform::from_translation(Vec3::new(1000.0, 0.0, 0.0)),
            ))
            .id();
        let root = app
            .world_mut()
            .spawn((
                nvf_play::RefVisual(BOUND_REF),
                Transform::IDENTITY,
                ChildOf(cell),
            ))
            .id();
        let old_wheel_base = Transform::from_xyz(5.0, 0.0, 0.0);
        let old_wheel = app
            .world_mut()
            .spawn((Name::new("wheel_fl"), old_wheel_base))
            .id();
        app.world_mut().entity_mut(root).add_child(old_wheel);

        // Initial bind and override drive `old_wheel`.
        p2d.apply_actions(&[Phase2dAction::Command {
            owner: owner.clone(),
            command: Phase2dCommand::SetPartTransform {
                token: veh_tok,
                part_name: "wheel_fl".into(),
                local_pos: [0.0, 0.0, 4.0],
                local_rot: [0.0, 0.0, 0.0, 1.0],
                local_scale: [1.0, 1.0, 1.0],
            },
        }]);
        app.update();
        assert_eq!(
            app.world().get::<Transform>(old_wheel).unwrap().translation,
            old_wheel_base.translation + Vec3::new(0.0, 0.0, 4.0)
        );

        // Reparent `old_wheel` outside the vehicle hierarchy WITHOUT despawning it, and spawn a
        // replacement `wheel_fl` under `root` (R3-M02).
        app.world_mut().entity_mut(old_wheel).remove::<ChildOf>();
        let replacement_base = Transform::from_xyz(8.0, 0.0, 0.0);
        let replacement = app
            .world_mut()
            .spawn((Name::new("wheel_fl"), replacement_base))
            .id();
        app.world_mut().entity_mut(root).add_child(replacement);

        app.update();
        assert_eq!(
            *app.world().get::<Transform>(old_wheel).unwrap(),
            old_wheel_base,
            "reparented live part must restore its rest transform and stop being driven"
        );
        assert_eq!(
            app.world().get::<Transform>(replacement).unwrap().translation,
            replacement_base.translation + Vec3::new(0.0, 0.0, 4.0),
            "replacement part with the same name must be adopted and driven"
        );
    }

    #[test]
    fn reparented_ref_nodes_part_loses_vehicle_ownership_and_adopts_replacement() {
        const BOUND_REF: u32 = 0x0000_0089;
        let owner = OwnerScope::new(
            SessionEpoch(1),
            "reparent-ref-nodes-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let veh_tok = HandleToken::new(95).unwrap();
        let p2d = Phase2dBridge::new();
        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "reparent-rn-car".into(),
                        name: "Reparent RefNodes Car".into(),
                        asset: "assets/unused.glb".into(),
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
                command: Phase2dCommand::BindRef {
                    token: veh_tok,
                    vehicle_key: "reparent-rn-car".into(),
                    target_ref: BOUND_REF,
                },
            },
        ]);
        p2d.test_set_vehicle_pose(veh_tok, [1000.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);

        let mut app = App::new();
        app.insert_resource(p2d.clone());
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        let cell = app
            .world_mut()
            .spawn((
                nvf_play::RenderCell::Interior(0x204),
                Transform::from_translation(Vec3::new(1000.0, 0.0, 0.0)),
            ))
            .id();
        let old_wheel_base = Transform::from_xyz(5.0, 0.0, 0.0);
        let old_wheel = app.world_mut().spawn(old_wheel_base).id();
        let intact_wheel_base = Transform::from_xyz(-5.0, 0.0, 0.0);
        let intact_wheel = app.world_mut().spawn(intact_wheel_base).id();
        let shadow_base = Transform::from_xyz(12.0, 0.0, 0.0);
        let shadow_wheel_fr = app
            .world_mut()
            .spawn((Name::new("wheel_fr"), shadow_base))
            .id();

        let mut nodes = std::collections::HashMap::new();
        nodes.insert("wheel_fl".to_owned(), old_wheel);
        nodes.insert("wheel_fr".to_owned(), intact_wheel);
        let root = app
            .world_mut()
            .spawn((
                nvf_play::RefVisual(BOUND_REF),
                nvf_play::RefNodes {
                    reference: BOUND_REF,
                    nodes,
                },
                Transform::IDENTITY,
                ChildOf(cell),
            ))
            .id();
        app.world_mut()
            .entity_mut(root)
            .add_children(&[old_wheel, intact_wheel, shadow_wheel_fr]);

        p2d.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "wheel_fl".into(),
                    local_pos: [0.0, 0.0, 4.0],
                    local_rot: [0.0, 0.0, 0.0, 1.0],
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::SetPartTransform {
                    token: veh_tok,
                    part_name: "wheel_fr".into(),
                    local_pos: [0.0, 0.0, 2.0],
                    local_rot: [0.0, 0.0, 0.0, 1.0],
                    local_scale: [1.0, 1.0, 1.0],
                },
            },
        ]);
        app.update();
        assert_eq!(
            app.world().get::<Transform>(old_wheel).unwrap().translation,
            old_wheel_base.translation + Vec3::new(0.0, 0.0, 4.0)
        );
        assert_eq!(
            app.world().get::<Transform>(intact_wheel).unwrap().translation,
            intact_wheel_base.translation + Vec3::new(0.0, 0.0, 2.0)
        );
        assert_eq!(
            *app.world().get::<Transform>(shadow_wheel_fr).unwrap(),
            shadow_base,
            "RefNodes must retain precedence over same-name child for valid descendants"
        );

        // Reparent `old_wheel` outside the bound hierarchy WITHOUT despawning it and leave
        // `RefNodes` stale (still pointing `"wheel_fl"` -> `old_wheel`), then add a live
        // replacement `Name("wheel_fl")` child under `root` (R4-M01).
        app.world_mut().entity_mut(old_wheel).remove::<ChildOf>();
        let replacement_base = Transform::from_xyz(8.0, 0.0, 0.0);
        let replacement = app
            .world_mut()
            .spawn((Name::new("wheel_fl"), replacement_base))
            .id();
        app.world_mut().entity_mut(root).add_child(replacement);

        app.update();
        assert_eq!(
            *app.world().get::<Transform>(old_wheel).unwrap(),
            old_wheel_base,
            "stale RefNodes entry for reparented live part must restore rest transform and lose ownership"
        );
        assert_eq!(
            app.world().get::<Transform>(replacement).unwrap().translation,
            replacement_base.translation + Vec3::new(0.0, 0.0, 4.0),
            "live replacement wheel_fl child must be adopted and driven over stale RefNodes"
        );
        assert_eq!(
            app.world().get::<Transform>(intact_wheel).unwrap().translation,
            intact_wheel_base.translation + Vec3::new(0.0, 0.0, 2.0),
            "still-attached RefNodes member must continue receiving overrides"
        );
        assert_eq!(
            *app.world().get::<Transform>(shadow_wheel_fr).unwrap(),
            shadow_base,
            "still-attached RefNodes member must keep precedence over same-name child"
        );
    }

    #[test]
    fn dropped_root_bound_vehicle_moves_container_root_not_child_meshes() {
        let mut app = App::new();
        app.init_resource::<CodemodVehiclesRenderState>();
        app.init_resource::<nvf_play::dropped::Drawn>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, drive_vehicles);

        let owner = OwnerScope::new(
            SessionEpoch(1),
            "dropped-root-test",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let bridge = Phase2dBridge::new();
        let tok = HandleToken::new(99).unwrap();
        let esm_ref = 0xFF00_0001u32;
        let bind_pos = [-71529.8, 2312.1, 8377.2];
        let bind_rot = [0.0, 0.0, 0.0, 1.0];
        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: owner.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: VehicleSpec {
                        vehicle_key: "buggy".into(),
                        name: "Buggy".into(),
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
                command: Phase2dCommand::BindRef {
                    token: tok,
                    vehicle_key: "buggy".into(),
                    target_ref: esm_ref,
                },
            },
        ]);
        bridge.test_set_vehicle_pose(tok, bind_pos, bind_rot);
        app.insert_resource(bridge.clone());

        let cell_a_origin = Vec3::new(-73728.0, 0.0, 0.0);
        let cell_a = app
            .world_mut()
            .spawn((
                nvf_play::RenderCell::Exterior { world: 0x3C, x: -18, y: 0 },
                Transform::from_translation(cell_a_origin),
            ))
            .id();
        let dropped_root_a = app
            .world_mut()
            .spawn((
                nvf_play::dropped::DroppedRoot(esm_ref),
                Transform::from_translation(Vec3::from_array(bind_pos) - cell_a_origin),
                ChildOf(cell_a),
            ))
            .id();
        let child_local = Transform::from_xyz(0.0, 12.0, 24.0);
        let child_shape = app
            .world_mut()
            .spawn((nvf_play::RefVisual(esm_ref), child_local, ChildOf(dropped_root_a)))
            .id();

        // First attach + drive within cell A.
        app.update();
        let driven_pos = [-71400.0, 2450.0, 8380.0];
        bridge.test_set_vehicle_pose(tok, driven_pos, bind_rot);
        app.update();

        let root_a_pos = app.world().get::<Transform>(dropped_root_a).unwrap().translation;
        assert!(
            (root_a_pos - (Vec3::from_array(driven_pos) - cell_a_origin)).length() < 1e-2,
            "DroppedRoot must move directly in cell-local Game Z-up space, got {root_a_pos:?}"
        );
        assert_eq!(
            *app.world().get::<Transform>(child_shape).unwrap(),
            child_local,
            "child RefVisual meshes under DroppedRoot must keep their local NIF transforms untouched"
        );

        // Simulate exterior cell-boundary crossing: old DroppedRoot despawns and new DroppedRoot
        // spawns under adjacent cell B in the same frame.
        let cell_b_origin = Vec3::new(-69632.0, 0.0, 0.0);
        let cell_b = app
            .world_mut()
            .spawn((
                nvf_play::RenderCell::Exterior { world: 0x3C, x: -17, y: 0 },
                Transform::from_translation(cell_b_origin),
            ))
            .id();
        let cross_pos = [-69500.0, 2500.0, 8382.0];
        app.world_mut().entity_mut(dropped_root_a).despawn();
        let dropped_root_b = app
            .world_mut()
            .spawn((
                nvf_play::dropped::DroppedRoot(esm_ref),
                Transform::from_translation(Vec3::from_array(cross_pos) - cell_b_origin),
                ChildOf(cell_b),
            ))
            .id();
        let child_shape_b = app
            .world_mut()
            .spawn((nvf_play::RefVisual(esm_ref), child_local, ChildOf(dropped_root_b)))
            .id();
        app.world_mut().resource_mut::<nvf_play::dropped::Drawn>().0.insert(
            esm_ref,
            nvf_play::dropped::DrawnRef {
                root: dropped_root_b,
                cell_entity: cell_b,
                at: nvf_play::dropped::Placed {
                    cell: nvf_play::RenderCell::Exterior { world: 0x3C, x: -17, y: 0 },
                    pos: cross_pos,
                    rot: [0.0; 3],
                },
                base: fnv_sim::FormId(0x100),
                dirty: false,
            },
        );
        bridge.test_set_vehicle_pose(tok, cross_pos, bind_rot);

        app.update();
        assert!(
            !bridge.render_snapshot().is_empty(),
            "crossing into an adjacent cell must seamlessly adopt the new DroppedRoot without retiring the bound vehicle"
        );
        let root_b_pos = app.world().get::<Transform>(dropped_root_b).unwrap().translation;
        assert!(
            (root_b_pos - (Vec3::from_array(cross_pos) - cell_b_origin)).length() < 1e-2,
            "replacement DroppedRoot in adjacent cell must track the driven pose, got {root_b_pos:?}"
        );
        assert_eq!(
            *app.world().get::<Transform>(child_shape_b).unwrap(),
            child_local,
            "replacement child RefVisual must preserve its local NIF transform"
        );

        // Unbinding restores authoritative pose and sets finite dirty flag on Drawn entry.
        bridge.apply_actions(&[Phase2dAction::Command {
            owner,
            command: Phase2dCommand::UnbindRef { token: tok },
        }]);
        app.update();
        let drawn_entry = &app.world().resource::<nvf_play::dropped::Drawn>().0[&esm_ref];
        assert!(drawn_entry.dirty, "unbind must mark Drawn entry dirty for clean reconciliation");
        assert!(drawn_entry.at.pos.iter().all(|c| c.is_finite()), "unbind must keep Drawn pos finite");
    }
}
