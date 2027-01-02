//! GPU-skinned secondary motion for custom skeletons and outfits.
//! Profiles supply target aliases and parent frames for both channels.

use nvf_assets::actor::{ChannelBoneRules, PartialSkinFallbackRules};
use crate::limbs::ActorRig;
use bevy::math::Affine3A;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use nvf_assets::actor::{
    attach_held_nodes, LimbShape, LiveBone, LiveSkeleton, PreparedSkeleton,
};
use std::collections::HashMap;

/// Minimum primary vertex weight included when fitting spheres to a mesh.
const FIT_MIN_WEIGHT: f32 = 0.15;
/// Maximum distance (NIF game units) for cloth-over-skin primary weight transfer.
const CLOTH_TRANSFER_RADIUS: f32 = 2.5;
/// Half-width around the midline midline (NIF game units) over which outer cloth
/// blends both primary channels to prevent tearing/clipping.
const MIDLINE_HALF_WIDTH: f32 = 4.5;
/// Maximum fraction of primary weight transferred onto the secondary front-tip joint.
const MAX_FRONT_SPLIT: f32 = 0.65;
/// Maximum number of vertices sampled for debug weight visualization.
const MAX_WEIGHT_SAMPLES: usize = 240;
/// Weight threshold above which a shape is considered to already carry native weights
/// for a given bone family.
const EXISTING_WEIGHT_EPS: f32 = 0.01;
/// Weight threshold above which a vertex counts as influenced for weight dots / fits.
const SAMPLE_WEIGHT_EPS: f32 = 0.05;

/// Immutable snapshot of a shape's original `(Mesh3d, SkinnedMesh)` before any
/// soft-body reweighting or joint injection. Always rebuild from this snapshot so
/// repeated re-rigs never accumulate stale bones or weights.
#[derive(Component, Clone, Debug)]
pub struct OriginalSkinSnapshot {
    pub mesh: Mesh3d,
    pub skinned: SkinnedMesh,
}

/// Fitted primary sphere in the configured parent’s local space.
#[derive(Debug, Clone, Copy)]
pub struct PrimarySphereFit {
    pub local_center: Vec3,
    pub radius: f32,
    #[allow(dead_code)]
    pub measured: bool,
}

/// Classification of a vertex weight sample for debug weight rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightKind {
    Stiff,
    Chest,
    Secondary,
}

/// Strided vertex sample used for debug weight dot rendering.
#[derive(Debug, Clone, Copy)]
pub struct WeightDotSample {
    pub joint_entity: Entity,
    pub local_pos: Vec3,
    pub kind: WeightKind,
    pub weight: f32,
}

/// Manual fitting parameters blended against mesh-measured primary spheres.
///
/// Decoupled from CodeMod profile types so `rig.rs` stays self-contained.
#[derive(Debug, Clone, Copy)]
pub struct FitFallback {
    /// Blend weight in `[0.0, 2.0]`: `0.0` uses pure manual fallback, `1.0` uses
    /// pure measured fit, and values `> 1.0` proportionally scale the measured radius.
    pub fit_to_body: f32,
    /// Fallback primary sphere radius in NIF game units.
    pub primary_size: f32,
    /// Forward offset adjustment (+Y in NIF root space) in game units.
    pub primary_forward: f32,
    /// Downward offset adjustment (-Z in NIF root space) in game units.
    pub primary_down: f32,
    /// Inward offset adjustment toward the sternum in game units.
    pub primary_inward: f32,
}

impl Default for FitFallback {
    fn default() -> Self {
        Self {
            fit_to_body: 1.0,
            primary_size: 4.5,
            primary_forward: 0.0,
            primary_down: 0.0,
            primary_inward: 0.0,
        }
    }
}

/// Resolved soft-body joint entities, bind poses, fitted spheres, and weight samples
/// produced when rigging an actor.
#[derive(Component, Debug, Clone)]
pub struct SoftBodyRigSpec {
    pub spine2: Option<Entity>,
    pub pelvis: Option<Entity>,
    pub primary_l: Option<Entity>,
    pub primary_r: Option<Entity>,
    /// Indices in [`LiveSkeleton`] for `BoneOverrides`.
    pub primary_l_idx: Option<u32>,
    pub primary_r_idx: Option<u32>,
    /// Synthetic secondary front-tip joint entities under the configured primary joints
    /// for secondary front-tip motion, also registered on [`LiveSkeleton`] via [`attach_held_nodes`].
    pub primary_front_l: Option<Entity>,
    pub primary_front_r: Option<Entity>,
    pub primary_front_l_bind: Transform,
    pub primary_front_r_bind: Transform,
    pub secondary_l: Option<Entity>,
    pub secondary_r: Option<Entity>,
    pub secondary_l_idx: Option<u32>,
    pub secondary_r_idx: Option<u32>,
    pub secondary_l_bind: Transform,
    pub secondary_r_bind: Transform,
    pub male_primary_l: Option<Entity>,
    pub male_primary_r: Option<Entity>,
    pub male_primary_l_idx: Option<u32>,
    pub male_primary_r_idx: Option<u32>,
    pub male_primary_l_bind: Transform,
    pub male_primary_r_bind: Transform,
    /// `false` when the base skeleton lacks the configured primary joints, reported in
    /// `SoftBodyStats::missing_skeleton_actors` for CodeMods to surface warnings.
    pub has_native_primary_bones: bool,
    pub fit_l: PrimarySphereFit,
    pub fit_r: PrimarySphereFit,
    /// Up to ~240 evenly sampled torso/pelvis vertices for debug weight dots.
    pub weight_samples: Vec<WeightDotSample>,
    /// Holder entity passed to [`attach_held_nodes`] (parented to `actor_root` so
    /// despawning the actor automatically retires all synthetic bone indices).
    pub synthetic_holder: Option<Entity>,
    /// Every synthetic joint entity spawned by [`build_actor_soft_body_rig`],
    /// explicitly tracked for leak-free retirement via [`restore_and_retire_rig`].
    pub owned_synthetic_entities: Vec<Entity>,
    /// Every shape entity whose `Mesh3d` / `SkinnedMesh` was replaced on this build.
    pub modified_shapes: Vec<Entity>,
    /// Sorted list of original [`LimbShape`] entity IDs attached to the actor.
    /// Immune to `attach_held_nodes` incrementing [`LiveSkeleton::generation`] while
    /// detecting any outfit swap (including equal-count swaps).
    pub shape_signature: Vec<Entity>,
}

/// Resolve aliases in profile order, distinguishing base joints from attached ones.
fn channel_bones(skel: &LiveSkeleton, channel: &ChannelBoneRules, base_count: usize) -> (Option<u32>, Option<u32>, bool) {
    let l = find_live_bone_ci(skel, &channel.left_bones);
    let r = find_live_bone_ci(skel, &channel.right_bones);
    let both_native = matches!(
        (l, r),
        (Some(li), Some(ri)) if (li as usize) < base_count && (ri as usize) < base_count
    );
    (l, r, both_native)
}

/// Inject `add_weight` for `new_joint` into a 4-slot vertex skin palette, replacing
/// the lowest-weight slot if needed (or updating the existing slot if already present)
/// and renormalizing so the 4 weights sum to `1.0`.
pub fn inject_bone_weight(
    joints: &mut [u16; 4],
    weights: &mut [f32; 4],
    new_joint: u16,
    add_weight: f32,
) {
    for w in weights.iter_mut() {
        if !w.is_finite() || *w < 0.0 {
            *w = 0.0;
        }
    }

    if !add_weight.is_finite() || add_weight <= 0.0 {
        renormalize_weights(weights);
        return;
    }

    let w_new = add_weight.clamp(0.0, 1.0);

    if let Some(slot) = joints.iter().position(|&j| j == new_joint) {
        let target = weights[slot].max(w_new).clamp(0.0, 1.0);
        let other_sum: f32 = weights
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != slot)
            .map(|(_, &w)| w)
            .sum();
        if target >= 1.0 - 1e-6 || other_sum <= 1e-6 {
            *weights = [0.0; 4];
            weights[slot] = 1.0;
            joints[slot] = new_joint;
            return;
        }
        let scale = (1.0 - target) / other_sum;
        for (i, w) in weights.iter_mut().enumerate() {
            if i == slot {
                *w = target;
            } else {
                *w *= scale;
            }
        }
        renormalize_weights(weights);
        return;
    }

    // Find lowest-weight slot (first zero slot wins on ties).
    let mut slot = 0;
    let mut min_w = weights[0];
    for (i, &w) in weights.iter().enumerate().skip(1) {
        if w < min_w {
            min_w = w;
            slot = i;
        }
    }

    let other_sum: f32 = weights
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != slot)
        .map(|(_, &w)| w)
        .sum();
    joints[slot] = new_joint;
    if w_new >= 1.0 - 1e-6 || other_sum <= 1e-6 {
        *weights = [0.0; 4];
        weights[slot] = 1.0;
        return;
    }
    let scale = (1.0 - w_new) / other_sum;
    for (i, w) in weights.iter_mut().enumerate() {
        if i == slot {
            *w = w_new;
        } else {
            *w *= scale;
        }
    }
    renormalize_weights(weights);
}

/// Fit left and right primary spheres in the configured parent’s local space from skinned shapes
/// carrying primary weights, blended with `fit` by `fit.fit_to_body`.
#[cfg(test)]
pub fn fit_primary_spheres(
    shapes: &[&LimbShape],
    spine2_bind_world: Affine3A,
    fit: FitFallback,
) -> (PrimarySphereFit, PrimarySphereFit) {
    let identity = vec![Affine3A::IDENTITY; shapes.len()];
    fit_primary_spheres_with_transforms(&PartialSkinFallbackRules::default(), shapes, &identity, spine2_bind_world, fit, None, None)
}

/// Transform-aware variant of [`fit_primary_spheres`] that maps each shape's vertex
/// space into skeleton bind-world space via `shape_transforms[si]`.
///
/// When no mesh vertices carry primary weights, uses `fallback_base_l` / `fallback_base_r`
/// (typically the configured primary joints’ bind positions in parent
/// local space) as the base fallback centers before applying `fit`'s manual offsets.
fn fit_primary_spheres_with_transforms(
    rules: &PartialSkinFallbackRules,
    shapes: &[&LimbShape],
    shape_transforms: &[Affine3A],
    spine2_bind_world: Affine3A,
    fit: FitFallback,
    fallback_base_l: Option<Vec3>,
    fallback_base_r: Option<Vec3>,
) -> (PrimarySphereFit, PrimarySphereFit) {
    let spine2_inv = safe_affine_inverse(spine2_bind_world);
    let (right_local, fwd_local, up_local) = local_character_axes(spine2_inv);

    let manual_radius = fit.primary_size.max(0.5);
    let base_l =
        fallback_base_l.unwrap_or(-5.0 * right_local + 6.5 * fwd_local + 3.5 * up_local);
    let base_r =
        fallback_base_r.unwrap_or(5.0 * right_local + 6.5 * fwd_local + 3.5 * up_local);
    let manual_l = base_l
        + fit.primary_inward * right_local
        + fit.primary_forward * fwd_local
        - fit.primary_down * up_local;
    let manual_r = base_r
        - fit.primary_inward * right_local
        + fit.primary_forward * fwd_local
        - fit.primary_down * up_local;

    let mut samples_l: Vec<(Vec3, f32)> = Vec::new();
    let mut samples_r: Vec<(Vec3, f32)> = Vec::new();

    // Prefer skin shapes so bulky outer clothing doesn't skew measured spheres.
    collect_primary_fit_samples(
        rules,
        shapes,
        shape_transforms,
        true,
        spine2_inv,
        &mut samples_l,
        &mut samples_r,
    );
    if samples_l.is_empty() {
        let mut dummy_r = Vec::new();
        collect_primary_fit_samples(
            rules,
            shapes,
            shape_transforms,
            false,
            spine2_inv,
            &mut samples_l,
            &mut dummy_r,
        );
    }
    if samples_r.is_empty() {
        let mut dummy_l = Vec::new();
        collect_primary_fit_samples(
            rules,
            shapes,
            shape_transforms,
            false,
            spine2_inv,
            &mut dummy_l,
            &mut samples_r,
        );
    }

    let t = fit.fit_to_body.clamp(0.0, 2.0);
    let fit_l = finalize_sphere_fit(&samples_l, manual_l, manual_radius, t);
    let fit_r = finalize_sphere_fit(&samples_r, manual_r, manual_radius, t);
    (fit_l, fit_r)
}

/// Restore every shape modified by `spec` back to its [`OriginalSkinSnapshot`],
/// despawn the synthetic holder and all explicitly owned synthetic joint entities,
/// and remove [`SoftBodyRigSpec`] from `actor_root`.
pub fn restore_and_retire_rig(
    commands: &mut Commands,
    actor_root: Entity,
    spec: &SoftBodyRigSpec,
    snapshots: &Query<&OriginalSkinSnapshot>,
) {
    for &shape_ent in &spec.modified_shapes {
        if let Ok(snap) = snapshots.get(shape_ent) {
            commands
                .entity(shape_ent)
                .try_insert((snap.mesh.clone(), snap.skinned.clone()))
                .try_remove::<OriginalSkinSnapshot>();
        }
    }
    if let Some(holder) = spec.synthetic_holder {
        commands.entity(holder).try_despawn();
    }
    for &ent in &spec.owned_synthetic_entities {
        commands.entity(ent).try_despawn();
    }
    commands.entity(actor_root).try_remove::<SoftBodyRigSpec>();
}

type RigShapeEntry<'a> = (
    Entity,
    &'a LimbShape,
    &'a Mesh3d,
    &'a SkinnedMesh,
    Option<&'a OriginalSkinSnapshot>,
);

/// Build the soft-body rig for an actor: fits primary spheres, transfers primary weights
/// from skin onto close outer clothing (with midline bridging), splits forward-most
/// primary vertices onto synthetic `front_tip.*` tip joints, auto-rigs missing secondary
/// (`generated_secondary.*`) for both configurations, auto-rigs missing male primary channel (`generated_primary.*`) when
/// not wearing rigid armor, uploads modified GPU-skinned meshes/bindposes, registers
/// synthetic joints via [`attach_held_nodes`], and collects debug weight samples.
///
/// Always rebuilds from each shape's [`OriginalSkinSnapshot`] when present (never from
/// a previously mutated [`SkinnedMesh`]), and restores the original snapshot if a shape
/// no longer requires modification.
///
/// Returns `None` for children (`is_child == true`) or when no enabled channel's
/// configured parent bone exists on the skeleton.
#[allow(clippy::too_many_arguments)]
pub fn build_actor_soft_body_rig(
    rules: &PartialSkinFallbackRules,
    commands: &mut Commands,
    actor_root: Entity,
    rig: &ActorRig,
    live_skel: &LiveSkeleton,
    shapes: &[RigShapeEntry<'_>],
    meshes: &mut Assets<Mesh>,
    bindposes: &mut Assets<SkinnedMeshInverseBindposes>,
    is_female: bool,
    is_child: bool,
    wearing_rigid_armor: bool,
    enable_primary: bool,
    enable_secondary: bool,
    enable_male_primary: bool,
    enable_male_secondary: bool,
    f_front: f32,
    fit: FitFallback,
) -> Option<SoftBodyRigSpec> {
    if is_child {
        return None;
    }

    let spine2_skel_idx = find_skel_bone_ci(&rig.skel, &rules.primary.parent_bone);
    let spine2_ent = spine2_skel_idx.and_then(|i| rig.nodes.get(i).copied());
    let pelvis_skel_idx = find_skel_bone_ci(&rig.skel, &rules.secondary.parent_bone);
    let pelvis_ent = pelvis_skel_idx.and_then(|i| rig.nodes.get(i).copied());

    let primary_requested = if is_female {
        enable_primary
    } else {
        enable_male_primary
    };
    let secondary_requested = if is_female {
        enable_secondary
    } else {
        enable_male_secondary
    };
    let has_required_parent = if primary_requested || secondary_requested {
        (primary_requested && spine2_ent.is_some())
            || (secondary_requested && pelvis_ent.is_some())
    } else {
        spine2_ent.is_some() || pelvis_ent.is_some()
    };
    if !has_required_parent {
        return None;
    }

    let want_primary = is_female && enable_primary && spine2_ent.is_some();
    let want_secondary = secondary_requested && pelvis_ent.is_some();
    let want_male_primary =
        !is_female && enable_male_primary && !wearing_rigid_armor && spine2_ent.is_some();

    let spine2_bind_world = spine2_skel_idx
        .and_then(|i| rig.skel.bind_world.get(i).copied())
        .unwrap_or(Affine3A::IDENTITY);
    let pelvis_bind_world = pelvis_skel_idx
        .and_then(|i| rig.skel.bind_world.get(i).copied())
        .unwrap_or(Affine3A::IDENTITY);
    let spine2_inv = safe_affine_inverse(spine2_bind_world);
    let pelvis_inv = safe_affine_inverse(pelvis_bind_world);
    let (right_s, fwd_s, up_s) = local_character_axes(spine2_inv);
    let (right_p, fwd_p, up_p) = local_character_axes(pelvis_inv);

    let base_count = rig.nodes.len();
    let mut shape_signature: Vec<Entity> = shapes.iter().map(|&(e, _, _, _, _)| e).collect();
    shape_signature.sort_unstable();

    let shape_transforms: Vec<Affine3A> = shapes
        .iter()
        .map(|&(_, shape, _, cur_skinned, snapshot)| {
            let orig_skinned = snapshot.map_or(cur_skinned, |s| &s.skinned);
            shape_to_skel_bind(shape, &rig.skel, orig_skinned, bindposes)
        })
        .collect();

    let (primary_l_idx, primary_r_idx, has_native_primary_bones) = if spine2_ent.is_some() {
        channel_bones(live_skel, &rules.primary, base_count)
    } else {
        (None, None, false)
    };
    let primary_l_ent = primary_l_idx.and_then(|i| live_skel.get(i)).map(|b| b.entity);
    let primary_r_ent = primary_r_idx.and_then(|i| live_skel.get(i)).map(|b| b.entity);

    let (native_secondary_l_idx, native_secondary_r_idx, _) = if pelvis_ent.is_some() {
        channel_bones(live_skel, &rules.secondary, base_count)
    } else {
        (None, None, false)
    };
    let (native_male_primary_l_idx, native_male_primary_r_idx) = (primary_l_idx, primary_r_idx);
    let live_name = |idx: Option<u32>| idx.and_then(|i| live_skel.get(i))
        .and_then(|b| b.name.as_deref()).unwrap_or_default();
    let left_name = live_name(primary_l_idx);
    let right_name = live_name(primary_r_idx);

    let bind_fallback_center = |idx: Option<u32>| -> Option<Vec3> {
        let bw = rig.skel.bind_world.get(idx? as usize).copied()?;
        (bw.is_finite() && bw.matrix3.determinant().abs() > 1e-12)
            .then(|| spine2_inv.transform_point3(Vec3::from(bw.translation)))
    };
    let fallback_l = bind_fallback_center(primary_l_idx);
    let fallback_r = bind_fallback_center(primary_r_idx);

    let limb_refs: Vec<&LimbShape> = shapes.iter().map(|&(_, s, _, _, _)| s).collect();
    let (fit_l, fit_r) = if spine2_ent.is_some() {
        fit_primary_spheres_with_transforms(
            rules,
            &limb_refs,
            &shape_transforms,
            spine2_bind_world,
            fit,
            fallback_l,
            fallback_r,
        )
    } else {
        let fallback = PrimarySphereFit {
            local_center: Vec3::ZERO,
            radius: fit.primary_size.max(0.5),
            measured: false,
        };
        (fallback, fallback)
    };

    // Resolve primary bind world transforms (works for base bones and outfit-added bones).
    let primary_l_bind_world = resolve_bone_bind_world(
        left_name,
        primary_l_idx,
        &rig.skel,
        shapes,
        &shape_transforms,
        bindposes,
        spine2_bind_world * Affine3A::from_translation(fit_l.local_center),
    );
    let primary_r_bind_world = resolve_bone_bind_world(
        right_name,
        primary_r_idx,
        &rig.skel,
        shapes,
        &shape_transforms,
        bindposes,
        spine2_bind_world * Affine3A::from_translation(fit_r.local_center),
    );
    let primary_l_inv_bind = Mat4::from(primary_l_bind_world).inverse();
    let primary_r_inv_bind = Mat4::from(primary_r_bind_world).inverse();

    // Collect skin primary samples for cloth-over-skin weight transfer.
    let transfer_grid = if want_primary && primary_l_ent.is_some() && primary_r_ent.is_some() {
        build_skin_transfer_grid(rules, shapes, &shape_transforms, spine2_bind_world, fit_l, fit_r)
    } else {
        None
    };

    // Determine which shapes already have native primary or secondary weights.
    let mut shape_has_primary = vec![false; shapes.len()];
    let mut shape_has_secondary = vec![false; shapes.len()];
    for (si, &(_, shape, _, _, _)) in shapes.iter().enumerate() {
        if shape.cap {
            continue;
        }
        let mesh_cow = shape.mesh();
        if let Some((joints, weights)) = mesh_skin_weights(&mesh_cow) {
            shape_has_primary[si] =
                has_weighted_bone_matching(shape, joints, weights, |n| rules.primary.matches(n));
            shape_has_secondary[si] =
                has_weighted_bone_matching(shape, joints, weights, |n| rules.secondary.matches(n));
        }
    }

    let need_secondary_rigging = want_secondary
        && shapes
            .iter()
            .enumerate()
            .any(|(si, &(_, s, _, _, _))| !s.cap && !shape_has_secondary[si]);
    let need_male_primary_rigging = want_male_primary
        && shapes
            .iter()
            .enumerate()
            .any(|(si, &(_, s, _, _, _))| !s.cap && !shape_has_primary[si]);

    let mut synthetic_bones: Vec<(Entity, LiveBone)> = Vec::new();
    let mut owned_synthetic_entities: Vec<Entity> = Vec::new();
    let mut next_live_idx = live_skel.generation();

    // 1. Secondary front-of-primary tip joints (`front_tip.L`, `front_tip.R`).
    let mut primary_front_l = None;
    let mut primary_front_r = None;
    let mut primary_front_l_bind = Transform::IDENTITY;
    let mut primary_front_r_bind = Transform::IDENTITY;
    let mut primary_front_l_inv_bind = Mat4::IDENTITY;
    let mut primary_front_r_inv_bind = Mat4::IDENTITY;

    if want_primary && f_front > 0.0 {
        if let (Some(bl_ent), Some(br_ent)) = (primary_l_ent, primary_r_ent) {
            let bl_fwd = safe_affine_inverse(primary_l_bind_world)
                .transform_vector3(Vec3::Y)
                .normalize_or(Vec3::Y);
            let br_fwd = safe_affine_inverse(primary_r_bind_world)
                .transform_vector3(Vec3::Y)
                .normalize_or(Vec3::Y);

            let off_l = (fit_l.radius * 0.65).clamp(1.5, 6.0);
            let off_r = (fit_r.radius * 0.65).clamp(1.5, 6.0);
            primary_front_l_bind = Transform::from_translation(bl_fwd * off_l);
            primary_front_r_bind = Transform::from_translation(br_fwd * off_r);

            let fl_world =
                primary_l_bind_world * Affine3A::from_translation(primary_front_l_bind.translation);
            let fr_world =
                primary_r_bind_world * Affine3A::from_translation(primary_front_r_bind.translation);
            primary_front_l_inv_bind = Mat4::from(fl_world).inverse();
            primary_front_r_inv_bind = Mat4::from(fr_world).inverse();

            let fl_ent = commands
                .spawn((
                    Name::new("front_tip.L"),
                    primary_front_l_bind,
                    Visibility::Inherited,
                    ChildOf(bl_ent),
                ))
                .id();
            let fr_ent = commands
                .spawn((
                    Name::new("front_tip.R"),
                    primary_front_r_bind,
                    Visibility::Inherited,
                    ChildOf(br_ent),
                ))
                .id();

            primary_front_l = Some(fl_ent);
            primary_front_r = Some(fr_ent);
            owned_synthetic_entities.push(fl_ent);
            owned_synthetic_entities.push(fr_ent);

            synthetic_bones.push((
                bl_ent,
                LiveBone {
                    name: Some("front_tip.L".to_owned()),
                    entity: fl_ent,
                    parent: None,
                    bind: primary_front_l_bind,
                },
            ));
            next_live_idx += 1;
            synthetic_bones.push((
                br_ent,
                LiveBone {
                    name: Some("front_tip.R".to_owned()),
                    entity: fr_ent,
                    parent: None,
                    bind: primary_front_r_bind,
                },
            ));
            next_live_idx += 1;
        }
    }

    // 2. Secondary bones (`generated_secondary.L`/`R` synthetic if native missing).
    let mut secondary_l = native_secondary_l_idx
        .and_then(|i| live_skel.get(i))
        .map(|b| b.entity);
    let mut secondary_r = native_secondary_r_idx
        .and_then(|i| live_skel.get(i))
        .map(|b| b.entity);
    let mut secondary_l_idx = native_secondary_l_idx;
    let mut secondary_r_idx = native_secondary_r_idx;
    let mut secondary_l_bind = native_secondary_l_idx
        .and_then(|i| live_skel.get(i))
        .map(|b| b.bind)
        .unwrap_or(Transform::IDENTITY);
    let mut secondary_r_bind = native_secondary_r_idx
        .and_then(|i| live_skel.get(i))
        .map(|b| b.bind)
        .unwrap_or(Transform::IDENTITY);
    let secondary_l_name;
    let secondary_r_name;
    let secondary_l_inv_bind;
    let secondary_r_inv_bind;

    let secondary_l_center_local = -4.8 * right_p - 5.5 * fwd_p - 2.0 * up_p;
    let secondary_r_center_local = 4.8 * right_p - 5.5 * fwd_p - 2.0 * up_p;

    if let Some(pelvis_ent) =
        pelvis_ent.filter(|_| need_secondary_rigging && (secondary_l.is_none() || secondary_r.is_none()))
    {
        secondary_l_bind = Transform::from_translation(secondary_l_center_local);
        secondary_r_bind = Transform::from_translation(secondary_r_center_local);
        secondary_l_inv_bind =
            Mat4::from(pelvis_bind_world * Affine3A::from_translation(secondary_l_center_local))
                .inverse();
        secondary_r_inv_bind =
            Mat4::from(pelvis_bind_world * Affine3A::from_translation(secondary_r_center_local))
                .inverse();

        let bl_ent = commands
            .spawn((
                Name::new("generated_secondary.L"),
                secondary_l_bind,
                Visibility::Inherited,
                ChildOf(pelvis_ent),
            ))
            .id();
        let br_ent = commands
            .spawn((
                Name::new("generated_secondary.R"),
                secondary_r_bind,
                Visibility::Inherited,
                ChildOf(pelvis_ent),
            ))
            .id();

        secondary_l = Some(bl_ent);
        secondary_r = Some(br_ent);
        secondary_l_idx = Some(next_live_idx);
        next_live_idx += 1;
        secondary_r_idx = Some(next_live_idx);
        next_live_idx += 1;
        secondary_l_name = "generated_secondary.L".to_owned();
        secondary_r_name = "generated_secondary.R".to_owned();
        owned_synthetic_entities.push(bl_ent);
        owned_synthetic_entities.push(br_ent);

        synthetic_bones.push((
            pelvis_ent,
            LiveBone {
                name: Some(secondary_l_name.clone()),
                entity: bl_ent,
                parent: None,
                bind: secondary_l_bind,
            },
        ));
        synthetic_bones.push((
            pelvis_ent,
            LiveBone {
                name: Some(secondary_r_name.clone()),
                entity: br_ent,
                parent: None,
                bind: secondary_r_bind,
            },
        ));
    } else {
        secondary_l_name = secondary_l_idx
            .and_then(|i| live_skel.get(i))
            .and_then(|b| b.name.clone())
            .unwrap_or_default();
        secondary_r_name = secondary_r_idx
            .and_then(|i| live_skel.get(i))
            .and_then(|b| b.name.clone())
            .unwrap_or_default();
        secondary_l_inv_bind = Mat4::from(resolve_bone_bind_world(
            &secondary_l_name,
            secondary_l_idx,
            &rig.skel,
            shapes,
            &shape_transforms,
            bindposes,
            pelvis_bind_world * Affine3A::from_translation(secondary_l_center_local),
        ))
        .inverse();
        secondary_r_inv_bind = Mat4::from(resolve_bone_bind_world(
            &secondary_r_name,
            secondary_r_idx,
            &rig.skel,
            shapes,
            &shape_transforms,
            bindposes,
            pelvis_bind_world * Affine3A::from_translation(secondary_r_center_local),
        ))
        .inverse();
    }

    // 3. Male primary channel bones (`generated_primary.L`/`R` synthetic if native missing and not rigid armor).
    let mut male_primary_l = if want_male_primary {
        native_male_primary_l_idx
            .and_then(|i| live_skel.get(i))
            .map(|b| b.entity)
    } else {
        None
    };
    let mut male_primary_r = if want_male_primary {
        native_male_primary_r_idx
            .and_then(|i| live_skel.get(i))
            .map(|b| b.entity)
    } else {
        None
    };
    let mut male_primary_l_idx = if want_male_primary {
        native_male_primary_l_idx
    } else {
        None
    };
    let mut male_primary_r_idx = if want_male_primary {
        native_male_primary_r_idx
    } else {
        None
    };
    let mut male_primary_l_bind = male_primary_l_idx
        .and_then(|i| live_skel.get(i))
        .map(|b| b.bind)
        .unwrap_or(Transform::IDENTITY);
    let mut male_primary_r_bind = male_primary_r_idx
        .and_then(|i| live_skel.get(i))
        .map(|b| b.bind)
        .unwrap_or(Transform::IDENTITY);
    let male_primary_l_name;
    let male_primary_r_name;
    let male_primary_l_inv_bind;
    let male_primary_r_inv_bind;

    let male_primary_l_center_local = -5.0 * right_s + 6.5 * fwd_s + 4.0 * up_s;
    let male_primary_r_center_local = 5.0 * right_s + 6.5 * fwd_s + 4.0 * up_s;

    if let Some(spine2_ent) = spine2_ent
        .filter(|_| need_male_primary_rigging && (male_primary_l.is_none() || male_primary_r.is_none()))
    {
        male_primary_l_bind = Transform::from_translation(male_primary_l_center_local);
        male_primary_r_bind = Transform::from_translation(male_primary_r_center_local);
        male_primary_l_inv_bind =
            Mat4::from(spine2_bind_world * Affine3A::from_translation(male_primary_l_center_local))
                .inverse();
        male_primary_r_inv_bind =
            Mat4::from(spine2_bind_world * Affine3A::from_translation(male_primary_r_center_local))
                .inverse();

        let cl_ent = commands
            .spawn((
                Name::new("generated_primary.L"),
                male_primary_l_bind,
                Visibility::Inherited,
                ChildOf(spine2_ent),
            ))
            .id();
        let cr_ent = commands
            .spawn((
                Name::new("generated_primary.R"),
                male_primary_r_bind,
                Visibility::Inherited,
                ChildOf(spine2_ent),
            ))
            .id();

        male_primary_l = Some(cl_ent);
        male_primary_r = Some(cr_ent);
        male_primary_l_idx = Some(next_live_idx);
        next_live_idx += 1;
        male_primary_r_idx = Some(next_live_idx);
        male_primary_l_name = "generated_primary.L".to_owned();
        male_primary_r_name = "generated_primary.R".to_owned();
        owned_synthetic_entities.push(cl_ent);
        owned_synthetic_entities.push(cr_ent);

        synthetic_bones.push((
            spine2_ent,
            LiveBone {
                name: Some(male_primary_l_name.clone()),
                entity: cl_ent,
                parent: None,
                bind: male_primary_l_bind,
            },
        ));
        synthetic_bones.push((
            spine2_ent,
            LiveBone {
                name: Some(male_primary_r_name.clone()),
                entity: cr_ent,
                parent: None,
                bind: male_primary_r_bind,
            },
        ));
    } else {
        male_primary_l_name = male_primary_l_idx
            .and_then(|i| live_skel.get(i))
            .and_then(|b| b.name.clone())
            .unwrap_or_default();
        male_primary_r_name = male_primary_r_idx
            .and_then(|i| live_skel.get(i))
            .and_then(|b| b.name.clone())
            .unwrap_or_default();
        male_primary_l_inv_bind = Mat4::from(resolve_bone_bind_world(
            &male_primary_l_name,
            male_primary_l_idx,
            &rig.skel,
            shapes,
            &shape_transforms,
            bindposes,
            spine2_bind_world * Affine3A::from_translation(male_primary_l_center_local),
        ))
        .inverse();
        male_primary_r_inv_bind = Mat4::from(resolve_bone_bind_world(
            &male_primary_r_name,
            male_primary_r_idx,
            &rig.skel,
            shapes,
            &shape_transforms,
            bindposes,
            spine2_bind_world * Affine3A::from_translation(male_primary_r_center_local),
        ))
        .inverse();
    }

    // Register synthetic bones on LiveSkeleton so BoneOverrides and name lookups find them.
    // Parent holder to `actor_root` so despawning the actor automatically fires HeldNodesOwner::on_remove.
    let synthetic_holder = if !synthetic_bones.is_empty() {
        let holder = commands
            .spawn((Name::new("SoftBodySyntheticHolder"), ChildOf(actor_root)))
            .id();
        attach_held_nodes(commands, actor_root, holder, synthetic_bones);
        Some(holder)
    } else {
        None
    };

    // Per-shape GPU skin reweighting pass.
    let mut final_shape_data: Vec<RigShapeData> = Vec::with_capacity(shapes.len());
    let mut modified_shapes: Vec<Entity> = Vec::new();

    for (si, &(shape_ent, shape, cur_mesh, cur_skinned, snapshot)) in shapes.iter().enumerate() {
        if shape.cap {
            continue;
        }
        let mesh_cow = shape.mesh();
        let (Some(positions), Some((orig_joints, orig_weights))) =
            (mesh_positions(&mesh_cow), mesh_skin_weights(&mesh_cow))
        else {
            continue;
        };

        // Always rebuild from immutable original `(Mesh3d, SkinnedMesh)` snapshot.
        let (orig_mesh, orig_skinned) = match snapshot {
            Some(snap) => (&snap.mesh, &snap.skinned),
            None => (cur_mesh, cur_skinned),
        };

        let mut bones = shape.bones.clone();
        let mut joint_entities = orig_skinned.joints.clone();
        let mut inv_binds: Vec<Mat4> = bindposes
            .get(&orig_skinned.inverse_bindposes)
            .map(|b| b.iter().copied().collect())
            .unwrap_or_else(|| vec![Mat4::IDENTITY; joint_entities.len()]);
        align_skin_palette(&mut bones, &mut joint_entities, &mut inv_binds);

        let s_xf = shape_transforms[si];
        let s_xf_mat = Mat4::from(s_xf);
        let orig_palette_len = joint_entities.len();
        let mut joints = orig_joints.to_vec();
        let mut weights = orig_weights.to_vec();
        let mut modified = false;

        // A. Cloth-over-skin primary weight transfer + midline bridging, with automatic
        //    Gaussian fallback for non-rigid shapes that lack native or transferred weights.
        let mut shape_got_primary_weights = shape_has_primary[si];
        if !shape.is_skin {
            if let (Some(grid), Some(bl_ent), Some(br_ent)) =
                (transfer_grid.as_ref(), primary_l_ent, primary_r_ent)
            {
                let mut bl_slot = bones
                    .iter()
                    .position(|b| rules.primary.matches_left(b))
                    .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
                let mut br_slot = bones
                    .iter()
                    .position(|b| rules.primary.matches_right(b))
                    .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));

                for (vi, pos) in positions.iter().enumerate() {
                    let p = s_xf.transform_point3(Vec3::from_array(*pos));
                    if let Some((w_l, w_r)) = grid.sample(p) {
                        let cur_l = bl_slot
                            .map(|s| weight_of_joint(&joints[vi], &weights[vi], s))
                            .unwrap_or(0.0);
                        let cur_r = br_slot
                            .map(|s| weight_of_joint(&joints[vi], &weights[vi], s))
                            .unwrap_or(0.0);
                        let add_l = if w_l > cur_l + 0.005 { w_l } else { 0.0 };
                        let add_r = if w_r > cur_r + 0.005 { w_r } else { 0.0 };

                        if add_l > 0.02 {
                            let slot = bl_slot.or_else(|| {
                                bl_slot = ensure_palette_joint(
                                    &mut bones,
                                    &mut joint_entities,
                                    &mut inv_binds,
                                    left_name,
                                    bl_ent,
                                    primary_l_inv_bind * s_xf_mat,
                                );
                                bl_slot
                            });
                            if let Some(s) = slot {
                                inject_bone_weight(&mut joints[vi], &mut weights[vi], s, add_l);
                                modified = true;
                                shape_got_primary_weights = true;
                            }
                        }
                        if add_r > 0.02 {
                            let slot = br_slot.or_else(|| {
                                br_slot = ensure_palette_joint(
                                    &mut bones,
                                    &mut joint_entities,
                                    &mut inv_binds,
                                    right_name,
                                    br_ent,
                                    primary_r_inv_bind * s_xf_mat,
                                );
                                br_slot
                            });
                            if let Some(s) = slot {
                                inject_bone_weight(&mut joints[vi], &mut weights[vi], s, add_r);
                                modified = true;
                                shape_got_primary_weights = true;
                            }
                        }
                    }
                }
            }
        }

        // A2. Automatic Gaussian female primary fallback when a non-rigid shape lacks
        //     native or transferred primary weights (e.g. outfits replacing upper-body skin).
        if want_primary && !wearing_rigid_armor && !shape_got_primary_weights {
            if let (Some(bl_ent), Some(br_ent)) = (primary_l_ent, primary_r_ent) {
                let mut bl_slot = bones
                    .iter()
                    .position(|b| rules.primary.matches_left(b))
                    .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
                let mut br_slot = bones
                    .iter()
                    .position(|b| rules.primary.matches_right(b))
                    .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
                let r_l = fit_l.radius.max(3.5);
                let r_r = fit_r.radius.max(3.5);
                let center_z =
                    0.5 * (fit_l.local_center.dot(up_s) + fit_r.local_center.dot(up_s));
                let r_max = r_l.max(r_r);

                for (vi, pos) in positions.iter().enumerate() {
                    let p_skel = s_xf.transform_point3(Vec3::from_array(*pos));
                    let local = spine2_inv.transform_point3(p_skel);
                    let dx = local.dot(right_s);
                    let dy = local.dot(fwd_s);
                    let dz = local.dot(up_s);

                    // Restrict strictly to the front chest region.
                    if dy <= 1.0 || dx.abs() > 13.5 || (dz - center_z).abs() > r_max * 2.2 {
                        continue;
                    }
                    let front_fade = ((dy - 1.0) / 2.5).clamp(0.0, 1.0);

                    let d_l = local - fit_l.local_center;
                    let dist_sq_l = (d_l.dot(right_s) / (r_l * 1.15)).powi(2)
                        + (d_l.dot(fwd_s) / (r_l * 1.25)).powi(2)
                        + (d_l.dot(up_s) / (r_l * 1.15)).powi(2);
                    let w_l = ((-0.5 * dist_sq_l).exp() * front_fade * 0.85).clamp(0.0, 0.85);

                    let d_r = local - fit_r.local_center;
                    let dist_sq_r = (d_r.dot(right_s) / (r_r * 1.15)).powi(2)
                        + (d_r.dot(fwd_s) / (r_r * 1.25)).powi(2)
                        + (d_r.dot(up_s) / (r_r * 1.15)).powi(2);
                    let w_r = ((-0.5 * dist_sq_r).exp() * front_fade * 0.85).clamp(0.0, 0.85);

                    if w_l >= 0.02 && dx <= 1.5 {
                        let dst = bl_slot.or_else(|| {
                            bl_slot = ensure_palette_joint(
                                &mut bones,
                                &mut joint_entities,
                                &mut inv_binds,
                                left_name,
                                bl_ent,
                                primary_l_inv_bind * s_xf_mat,
                            );
                            bl_slot
                        });
                        if let Some(s) = dst {
                            inject_bone_weight(&mut joints[vi], &mut weights[vi], s, w_l);
                            modified = true;
                        }
                    }

                    if w_r >= 0.02 && dx >= -1.5 {
                        let dst = br_slot.or_else(|| {
                            br_slot = ensure_palette_joint(
                                &mut bones,
                                &mut joint_entities,
                                &mut inv_binds,
                                right_name,
                                br_ent,
                                primary_r_inv_bind * s_xf_mat,
                            );
                            br_slot
                        });
                        if let Some(s) = dst {
                            inject_bone_weight(&mut joints[vi], &mut weights[vi], s, w_r);
                            modified = true;
                        }
                    }
                }
            }
        }

        // B. Secondary front-of-primary tip split (`front_tip.L`, `front_tip.R`).
        if want_primary && f_front > 0.0 {
            if let (Some(fl_ent), Some(fr_ent)) = (primary_front_l, primary_front_r) {
                let bl_slot = bones
                    .iter()
                    .position(|b| rules.primary.matches_left(b))
                    .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
                let br_slot = bones
                    .iter()
                    .position(|b| rules.primary.matches_right(b))
                    .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
                let mut fl_slot = None;
                let mut fr_slot = None;

                for (vi, pos) in positions.iter().enumerate() {
                    let p_skel = s_xf.transform_point3(Vec3::from_array(*pos));
                    let local_p = spine2_inv.transform_point3(p_skel);

                    if let Some(bl) = bl_slot {
                        let wb = weight_of_joint(&joints[vi], &weights[vi], bl);
                        if wb >= SAMPLE_WEIGHT_EPS {
                            let fwd_frac = ((local_p - fit_l.local_center).dot(fwd_s)
                                / fit_l.radius.max(0.5))
                            .clamp(0.0, 1.0);
                            let split = (fwd_frac * fwd_frac * f_front).clamp(0.0, MAX_FRONT_SPLIT);
                            if split * wb >= 0.01 {
                                let dst = fl_slot.or_else(|| {
                                    fl_slot = ensure_palette_joint(
                                        &mut bones,
                                        &mut joint_entities,
                                        &mut inv_binds,
                                        "front_tip.L",
                                        fl_ent,
                                        primary_front_l_inv_bind * s_xf_mat,
                                    );
                                    fl_slot
                                });
                                if let Some(fl) = dst {
                                    if split_bone_weight(
                                        &mut joints[vi],
                                        &mut weights[vi],
                                        bl,
                                        fl,
                                        split,
                                    ) {
                                        modified = true;
                                    }
                                }
                            }
                        }
                    }

                    if let Some(br) = br_slot {
                        let wb = weight_of_joint(&joints[vi], &weights[vi], br);
                        if wb >= SAMPLE_WEIGHT_EPS {
                            let fwd_frac = ((local_p - fit_r.local_center).dot(fwd_s)
                                / fit_r.radius.max(0.5))
                            .clamp(0.0, 1.0);
                            let split = (fwd_frac * fwd_frac * f_front).clamp(0.0, MAX_FRONT_SPLIT);
                            if split * wb >= 0.01 {
                                let dst = fr_slot.or_else(|| {
                                    fr_slot = ensure_palette_joint(
                                        &mut bones,
                                        &mut joint_entities,
                                        &mut inv_binds,
                                        "front_tip.R",
                                        fr_ent,
                                        primary_front_r_inv_bind * s_xf_mat,
                                    );
                                    fr_slot
                                });
                                if let Some(fr) = dst {
                                    if split_bone_weight(
                                        &mut joints[vi],
                                        &mut weights[vi],
                                        br,
                                        fr,
                                        split,
                                    ) {
                                        modified = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // C. Automatic secondary Gaussian weighting (only when shape lacks existing secondary weights).
        if want_secondary && !shape_has_secondary[si] {
            if let (Some(bl_ent), Some(br_ent)) = (secondary_l, secondary_r) {
                let mut bl_slot = None;
                let mut br_slot = None;

                for (vi, pos) in positions.iter().enumerate() {
                    let p_skel = s_xf.transform_point3(Vec3::from_array(*pos));
                    let local = pelvis_inv.transform_point3(p_skel);
                    let dx = local.dot(right_p);
                    let dy = local.dot(fwd_p);
                    let dz = local.dot(up_p);

                    // Restrict strictly to rear-pelvis / upper-thigh region.
                    if dy >= -1.0 || !(-14.0..=6.0).contains(&dz) || dx.abs() > 14.0 {
                        continue;
                    }
                    let rear_fade = ((-dy - 1.0) / 3.0).clamp(0.0, 1.0);

                    let d_l = local - secondary_l_center_local;
                    let dist_sq_l = (d_l.dot(right_p) / 6.5).powi(2)
                        + (d_l.dot(fwd_p) / 6.0).powi(2)
                        + (d_l.dot(up_p) / 7.5).powi(2);
                    let w_l = ((-0.5 * dist_sq_l).exp() * rear_fade * 0.60).clamp(0.0, 0.60);

                    let d_r = local - secondary_r_center_local;
                    let dist_sq_r = (d_r.dot(right_p) / 6.5).powi(2)
                        + (d_r.dot(fwd_p) / 6.0).powi(2)
                        + (d_r.dot(up_p) / 7.5).powi(2);
                    let w_r = ((-0.5 * dist_sq_r).exp() * rear_fade * 0.60).clamp(0.0, 0.60);

                    if w_l >= 0.02 && dx <= 2.0 {
                        let dst = bl_slot.or_else(|| {
                            bl_slot = ensure_palette_joint(
                                &mut bones,
                                &mut joint_entities,
                                &mut inv_binds,
                                &secondary_l_name,
                                bl_ent,
                                secondary_l_inv_bind * s_xf_mat,
                            );
                            bl_slot
                        });
                        if let Some(s) = dst {
                            inject_bone_weight(&mut joints[vi], &mut weights[vi], s, w_l);
                            modified = true;
                        }
                    }

                    if w_r >= 0.02 && dx >= -2.0 {
                        let dst = br_slot.or_else(|| {
                            br_slot = ensure_palette_joint(
                                &mut bones,
                                &mut joint_entities,
                                &mut inv_binds,
                                &secondary_r_name,
                                br_ent,
                                secondary_r_inv_bind * s_xf_mat,
                            );
                            br_slot
                        });
                        if let Some(s) = dst {
                            inject_bone_weight(&mut joints[vi], &mut weights[vi], s, w_r);
                            modified = true;
                        }
                    }
                }
            }
        }

        // D. Automatic male primary channel Gaussian weighting (skipped when wearing rigid armor).
        if want_male_primary && !shape_has_primary[si] {
            if let (Some(cl_ent), Some(cr_ent)) = (male_primary_l, male_primary_r) {
                let mut cl_slot = None;
                let mut cr_slot = None;

                for (vi, pos) in positions.iter().enumerate() {
                    let p_skel = s_xf.transform_point3(Vec3::from_array(*pos));
                    let local = spine2_inv.transform_point3(p_skel);
                    let dx = local.dot(right_s);
                    let dy = local.dot(fwd_s);
                    let dz = local.dot(up_s);

                    // Restrict strictly to front upper torso / primary channel.
                    if dy <= 1.5 || !(-3.0..=11.0).contains(&dz) || dx.abs() > 12.5 {
                        continue;
                    }
                    let front_fade = ((dy - 1.5) / 2.5).clamp(0.0, 1.0);

                    let d_l = local - male_primary_l_center_local;
                    let dist_sq_l = (d_l.dot(right_s) / 4.5).powi(2)
                        + (d_l.dot(fwd_s) / 5.5).powi(2)
                        + (d_l.dot(up_s) / 5.0).powi(2);
                    let w_l = ((-0.5 * dist_sq_l).exp() * front_fade * 0.55).clamp(0.0, 0.55);

                    let d_r = local - male_primary_r_center_local;
                    let dist_sq_r = (d_r.dot(right_s) / 4.5).powi(2)
                        + (d_r.dot(fwd_s) / 5.5).powi(2)
                        + (d_r.dot(up_s) / 5.0).powi(2);
                    let w_r = ((-0.5 * dist_sq_r).exp() * front_fade * 0.55).clamp(0.0, 0.55);

                    if w_l >= 0.02 && dx <= 1.5 {
                        let dst = cl_slot.or_else(|| {
                            cl_slot = ensure_palette_joint(
                                &mut bones,
                                &mut joint_entities,
                                &mut inv_binds,
                                &male_primary_l_name,
                                cl_ent,
                                male_primary_l_inv_bind * s_xf_mat,
                            );
                            cl_slot
                        });
                        if let Some(s) = dst {
                            inject_bone_weight(&mut joints[vi], &mut weights[vi], s, w_l);
                            modified = true;
                        }
                    }

                    if w_r >= 0.02 && dx >= -1.5 {
                        let dst = cr_slot.or_else(|| {
                            cr_slot = ensure_palette_joint(
                                &mut bones,
                                &mut joint_entities,
                                &mut inv_binds,
                                &male_primary_r_name,
                                cr_ent,
                                male_primary_r_inv_bind * s_xf_mat,
                            );
                            cr_slot
                        });
                        if let Some(s) = dst {
                            inject_bone_weight(&mut joints[vi], &mut weights[vi], s, w_r);
                            modified = true;
                        }
                    }
                }
            }
        }

        // Copy positions before consuming `mesh_cow` (fixes E0505).
        let positions_vec = positions.to_vec();

        if modified {
            assert_eq!(
                joint_entities.len(),
                inv_binds.len(),
                "SkinnedMesh joints and inverse_bindposes lengths must match"
            );
            let mut new_mesh = mesh_cow.into_owned();
            new_mesh.insert_attribute(
                Mesh::ATTRIBUTE_JOINT_INDEX,
                VertexAttributeValues::Uint16x4(joints.clone()),
            );
            new_mesh.insert_attribute(
                Mesh::ATTRIBUTE_JOINT_WEIGHT,
                VertexAttributeValues::Float32x4(weights.clone()),
            );
            let _ = new_mesh.generate_skinned_mesh_bounds();
            let mesh_handle = meshes.add(new_mesh);
            let binds_handle = if joint_entities.len() != orig_palette_len {
                bindposes.add(SkinnedMeshInverseBindposes::from(inv_binds))
            } else {
                orig_skinned.inverse_bindposes.clone()
            };
            let new_skinned = SkinnedMesh {
                inverse_bindposes: binds_handle,
                joints: joint_entities,
            };
            // Always re-insert the immutable original snapshot (even when `snapshot` is
            // `Some`) so a same-frame `restore_and_retire_rig` + `build_actor_soft_body_rig`
            // does not lose `OriginalSkinSnapshot` when the deferred removal flushes.
            commands.entity(shape_ent).try_insert((
                OriginalSkinSnapshot {
                    mesh: orig_mesh.clone(),
                    skinned: orig_skinned.clone(),
                },
                Mesh3d(mesh_handle),
                new_skinned,
            ));
            modified_shapes.push(shape_ent);
        } else if snapshot.is_some() {
            // Shape no longer needs modification: restore original snapshot.
            commands
                .entity(shape_ent)
                .try_insert((orig_mesh.clone(), orig_skinned.clone()))
                .try_remove::<OriginalSkinSnapshot>();
        }

        final_shape_data.push(RigShapeData {
            positions: positions_vec,
            shape_to_skel: s_xf,
            bones,
            joints,
            weights,
        });
    }

    let torso_pelvis_frame = TorsoPelvisFrame {
        has_spine2: spine2_ent.is_some(),
        has_pelvis: pelvis_ent.is_some(),
        spine2_inv,
        pelvis_inv,
        right_s,
        fwd_s,
        up_s,
        right_p,
        fwd_p,
        up_p,
    };
    let weight_samples =
        collect_weight_samples(rules, &final_shape_data, spine2_ent, pelvis_ent, &torso_pelvis_frame);

    Some(SoftBodyRigSpec {
        spine2: spine2_ent,
        pelvis: pelvis_ent,
        primary_l: primary_l_ent,
        primary_r: primary_r_ent,
        primary_l_idx,
        primary_r_idx,
        primary_front_l,
        primary_front_r,
        primary_front_l_bind,
        primary_front_r_bind,
        secondary_l,
        secondary_r,
        secondary_l_idx,
        secondary_r_idx,
        secondary_l_bind,
        secondary_r_bind,
        male_primary_l,
        male_primary_r,
        male_primary_l_idx,
        male_primary_r_idx,
        male_primary_l_bind,
        male_primary_r_bind,
        has_native_primary_bones,
        fit_l,
        fit_r,
        weight_samples,
        synthetic_holder,
        owned_synthetic_entities,
        modified_shapes,
        shape_signature,
    })
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn find_live_bone_ci(skel: &LiveSkeleton, candidates: &[String]) -> Option<u32> {
    for target in candidates {
        if let Some((idx, _)) = skel
            .bones()
            .find(|(_, b)| b.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(target)))
        {
            return Some(idx);
        }
    }
    None
}

fn find_skel_bone_ci(skel: &PreparedSkeleton, target: &str) -> Option<usize> {
    if let Some(&idx) = skel.by_name.get(target) {
        return Some(idx);
    }
    skel.names
        .iter()
        .position(|n| n.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(target)))
}

fn safe_affine_inverse(a: Affine3A) -> Affine3A {
    let m = Mat4::from(a);
    if m.is_finite() && m.determinant().abs() > 1e-6 {
        a.inverse()
    } else {
        Affine3A::IDENTITY
    }
}

/// Transform NIF actor-root axes (`+X` right, `+Y` forward, `+Z` up) into a bone's
/// local frame so body fitting works across both identity and rotated Biped bones.
fn local_character_axes(inv_bone_world: Affine3A) -> (Vec3, Vec3, Vec3) {
    let right = inv_bone_world.transform_vector3(Vec3::X).normalize_or(Vec3::X);
    let fwd = inv_bone_world.transform_vector3(Vec3::Y).normalize_or(Vec3::Y);
    let up = inv_bone_world.transform_vector3(Vec3::Z).normalize_or(Vec3::Z);
    (right, fwd, up)
}

fn mesh_positions(mesh: &Mesh) -> Option<&[[f32; 3]]> {
    match mesh.attribute(Mesh::ATTRIBUTE_POSITION)? {
        VertexAttributeValues::Float32x3(v) => Some(v.as_slice()),
        _ => None,
    }
}

struct RigShapeData {
    positions: Vec<[f32; 3]>,
    shape_to_skel: Affine3A,
    bones: Vec<String>,
    joints: Vec<[u16; 4]>,
    weights: Vec<[f32; 4]>,
}

type SkinWeightSlices<'a> = (&'a [[u16; 4]], &'a [[f32; 4]]);

fn mesh_skin_weights(mesh: &Mesh) -> Option<SkinWeightSlices<'_>> {
    match (
        mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX)?,
        mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT)?,
    ) {
        (VertexAttributeValues::Uint16x4(j), VertexAttributeValues::Float32x4(w))
            if j.len() == w.len() =>
        {
            Some((j.as_slice(), w.as_slice()))
        }
        _ => None,
    }
}

fn weight_of_joint(joints: &[u16; 4], weights: &[f32; 4], target: u16) -> f32 {
    let mut sum = 0.0;
    for i in 0..4 {
        if joints[i] == target && weights[i].is_finite() && weights[i] > 0.0 {
            sum += weights[i];
        }
    }
    sum
}

fn renormalize_weights(weights: &mut [f32; 4]) {
    let sum: f32 = weights.iter().copied().sum();
    if sum > 1e-6 && sum.is_finite() {
        let inv = 1.0 / sum;
        for w in weights.iter_mut() {
            *w *= inv;
        }
    }
}

fn split_bone_weight(
    joints: &mut [u16; 4],
    weights: &mut [f32; 4],
    src_joint: u16,
    dst_joint: u16,
    split_frac: f32,
) -> bool {
    let Some(src_slot) = joints
        .iter()
        .enumerate()
        .find_map(|(i, &j)| (j == src_joint && weights[i] > 0.0).then_some(i))
    else {
        return false;
    };
    let move_w = weights[src_slot] * split_frac.clamp(0.0, MAX_FRONT_SPLIT);
    if move_w < 0.01 {
        return false;
    }

    if let Some(dst_slot) = joints.iter().position(|&j| j == dst_joint) {
        weights[src_slot] = (weights[src_slot] - move_w).max(0.0);
        weights[dst_slot] += move_w;
        renormalize_weights(weights);
        return true;
    }

    // Replace the lowest-weight slot other than `src_slot`.
    let mut dst_slot = if src_slot == 0 { 1 } else { 0 };
    let mut min_w = weights[dst_slot];
    for (i, &w) in weights.iter().enumerate() {
        if i != src_slot && w < min_w {
            min_w = w;
            dst_slot = i;
        }
    }
    joints[dst_slot] = dst_joint;
    weights[src_slot] = (weights[src_slot] - move_w).max(0.0);
    weights[dst_slot] = move_w;
    renormalize_weights(weights);
    true
}

fn has_weighted_bone_matching(
    shape: &LimbShape,
    joints: &[[u16; 4]],
    weights: &[[f32; 4]],
    pred: impl Fn(&str) -> bool,
) -> bool {
    let mut matched = vec![false; shape.bones.len()];
    let mut any = false;
    for (i, name) in shape.bones.iter().enumerate() {
        if pred(name) {
            matched[i] = true;
            any = true;
        }
    }
    if !any {
        return false;
    }
    for (j, w) in joints.iter().zip(weights.iter()) {
        for slot in 0..4 {
            let bi = j[slot] as usize;
            if bi < matched.len() && matched[bi] && w[slot] > EXISTING_WEIGHT_EPS {
                return true;
            }
        }
    }
    false
}

/// Computes the transform mapping a skinned shape's vertex space (`v_mesh`) into
/// skeleton-root bind-world space (`v_skel`), recovering any non-identity
/// `NiSkinData` overall skin transform via `bind_world[k] * inv_bind[k]`.
///
/// Falls back to [`Affine3A::IDENTITY`] when no matching finite bone/inverse-bind
/// pair exists.
fn shape_to_skel_bind(
    shape: &LimbShape,
    skel: &PreparedSkeleton,
    orig_skinned: &SkinnedMesh,
    bindposes: &Assets<SkinnedMeshInverseBindposes>,
) -> Affine3A {
    let Some(inv_binds) = bindposes.get(&orig_skinned.inverse_bindposes) else {
        return Affine3A::IDENTITY;
    };
    for (i, bone_name) in shape.bones.iter().enumerate() {
        let Some(skel_idx) = find_skel_bone_ci(skel, bone_name) else {
            continue;
        };
        let Some(&bind_world) = skel.bind_world.get(skel_idx) else {
            continue;
        };
        let Some(&inv_bind) = inv_binds.get(i) else {
            continue;
        };
        if !bind_world.is_finite()
            || bind_world.matrix3.determinant().abs() <= 1e-12
            || !inv_bind.is_finite()
            || inv_bind.determinant().abs() <= 1e-12
        {
            continue;
        }
        let candidate = bind_world * Affine3A::from_mat4(inv_bind);
        if candidate.is_finite() && candidate.matrix3.determinant().abs() > 1e-12 {
            return candidate;
        }
    }
    Affine3A::IDENTITY
}

fn collect_primary_fit_samples(
    rules: &PartialSkinFallbackRules,
    shapes: &[&LimbShape],
    shape_transforms: &[Affine3A],
    want_skin: bool,
    spine2_inv: Affine3A,
    out_l: &mut Vec<(Vec3, f32)>,
    out_r: &mut Vec<(Vec3, f32)>,
) {
    for (si, &shape) in shapes.iter().enumerate() {
        if shape.cap || shape.is_skin != want_skin {
            continue;
        }
        let s_xf = shape_transforms
            .get(si)
            .copied()
            .unwrap_or(Affine3A::IDENTITY);
        let l_idx = shape
            .bones
            .iter()
            .position(|b| rules.primary.matches_left(b))
            .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
        let r_idx = shape
            .bones
            .iter()
            .position(|b| rules.primary.matches_right(b))
            .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
        if l_idx.is_none() && r_idx.is_none() {
            continue;
        }
        let mesh_cow = shape.mesh();
        let (Some(positions), Some((joints, weights))) =
            (mesh_positions(&mesh_cow), mesh_skin_weights(&mesh_cow))
        else {
            continue;
        };
        for (vi, pos) in positions.iter().enumerate() {
            let p_skel = s_xf.transform_point3(Vec3::from_array(*pos));
            let p_local = spine2_inv.transform_point3(p_skel);
            if let Some(li) = l_idx {
                let w = weight_of_joint(&joints[vi], &weights[vi], li);
                if w >= FIT_MIN_WEIGHT {
                    out_l.push((p_local, w));
                }
            }
            if let Some(ri) = r_idx {
                let w = weight_of_joint(&joints[vi], &weights[vi], ri);
                if w >= FIT_MIN_WEIGHT {
                    out_r.push((p_local, w));
                }
            }
        }
    }
}

fn finalize_sphere_fit(
    samples: &[(Vec3, f32)],
    manual_center: Vec3,
    manual_radius: f32,
    fit_to_body: f32,
) -> PrimarySphereFit {
    let w_sum: f32 = samples.iter().map(|&(_, w)| w).sum();
    if samples.is_empty() || w_sum <= 1e-6 {
        return PrimarySphereFit {
            local_center: manual_center,
            radius: manual_radius,
            measured: false,
        };
    }

    let c_meas = samples
        .iter()
        .fold(Vec3::ZERO, |acc, &(p, w)| acc + p * w)
        / w_sum;

    let mut dists: Vec<f32> = samples.iter().map(|&(p, _)| (p - c_meas).length()).collect();
    dists.sort_by(|a, b| a.total_cmp(b));
    let p85_idx = (((dists.len() - 1) as f32) * 0.85).round() as usize;
    let r_p85 = dists[p85_idx.min(dists.len() - 1)];
    let r_rms = (samples
        .iter()
        .map(|&(p, w)| w * (p - c_meas).length_squared())
        .sum::<f32>()
        / w_sum)
        .sqrt();
    let r_meas = (0.5 * r_p85 + 0.5 * r_rms).max(0.5);

    let (local_center, radius) = if fit_to_body <= 1.0 {
        (
            manual_center.lerp(c_meas, fit_to_body),
            manual_radius + (r_meas - manual_radius) * fit_to_body,
        )
    } else {
        (c_meas, (r_meas * fit_to_body).max(0.5))
    };

    PrimarySphereFit {
        local_center,
        radius,
        measured: true,
    }
}

fn resolve_bone_bind_world(
    bone_name: &str,
    live_idx: Option<u32>,
    skel: &PreparedSkeleton,
    shapes: &[RigShapeEntry<'_>],
    shape_transforms: &[Affine3A],
    bindposes: &Assets<SkinnedMeshInverseBindposes>,
    fallback: Affine3A,
) -> Affine3A {
    if let Some(idx) = live_idx {
        if let Some(&bw) = skel.bind_world.get(idx as usize) {
            if bw.is_finite() && bw.matrix3.determinant().abs() > 1e-12 {
                return bw;
            }
        }
    }
    for (si, &(_, shape, _, cur_skinned, snapshot)) in shapes.iter().enumerate() {
        let orig_skinned = snapshot.map_or(cur_skinned, |s| &s.skinned);
        if let Some(j) = shape
            .bones
            .iter()
            .position(|b| b.eq_ignore_ascii_case(bone_name))
        {
            if let Some(&inv_bind) = bindposes
                .get(&orig_skinned.inverse_bindposes)
                .and_then(|b| b.get(j))
            {
                if inv_bind.is_finite() && inv_bind.determinant().abs() > 1e-6 {
                    let s_xf = shape_transforms
                        .get(si)
                        .copied()
                        .unwrap_or(Affine3A::IDENTITY);
                    let bw = s_xf * Affine3A::from_mat4(inv_bind.inverse());
                    if Mat4::from(bw).is_finite() {
                        return bw;
                    }
                }
            }
        }
    }
    fallback
}

fn align_skin_palette(
    bones: &mut Vec<String>,
    joints: &mut [Entity],
    inv_binds: &mut Vec<Mat4>,
) {
    let n = joints.len();
    if bones.len() < n {
        bones.resize_with(n, String::new);
    } else if bones.len() > n {
        bones.truncate(n);
    }
    if inv_binds.len() < n {
        inv_binds.resize(n, Mat4::IDENTITY);
    } else if inv_binds.len() > n {
        inv_binds.truncate(n);
    }
}

fn ensure_palette_joint(
    bones: &mut Vec<String>,
    joints: &mut Vec<Entity>,
    inv_binds: &mut Vec<Mat4>,
    bone_name: &str,
    entity: Entity,
    inv_bind: Mat4,
) -> Option<u16> {
    if let Some(idx) = bones.iter().position(|b| b.eq_ignore_ascii_case(bone_name)) {
        return (idx <= u16::MAX as usize).then_some(idx as u16);
    }
    if let Some(idx) = joints.iter().position(|&e| e == entity) {
        return (idx <= u16::MAX as usize).then_some(idx as u16);
    }
    let idx = joints.len();
    if idx > u16::MAX as usize {
        return None;
    }
    bones.push(bone_name.to_owned());
    joints.push(entity);
    inv_binds.push(inv_bind);
    Some(idx as u16)
}

struct SkinTransferSample {
    pos: Vec3,
    w_l: f32,
    w_r: f32,
}

struct SkinTransferGrid {
    samples: Vec<SkinTransferSample>,
    cells: HashMap<(i32, i32, i32), Vec<usize>>,
    aabb_min: Vec3,
    aabb_max: Vec3,
    midpoint: Vec3,
    lateral_axis: Vec3,
    fwd_axis: Vec3,
    chest_radius: f32,
}

impl SkinTransferGrid {
    fn cell_of(p: Vec3) -> (i32, i32, i32) {
        let inv = 1.0 / CLOTH_TRANSFER_RADIUS;
        (
            (p.x * inv).floor() as i32,
            (p.y * inv).floor() as i32,
            (p.z * inv).floor() as i32,
        )
    }

    fn sample(&self, p: Vec3) -> Option<(f32, f32)> {
        if p.x < self.aabb_min.x
            || p.y < self.aabb_min.y
            || p.z < self.aabb_min.z
            || p.x > self.aabb_max.x
            || p.y > self.aabb_max.y
            || p.z > self.aabb_max.z
        {
            return None;
        }
        let (cx, cy, cz) = Self::cell_of(p);
        let r2 = CLOTH_TRANSFER_RADIUS * CLOTH_TRANSFER_RADIUS;
        let mut acc_l = 0.0;
        let mut acc_r = 0.0;
        let mut acc_w = 0.0;

        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(bucket) = self.cells.get(&(cx + dx, cy + dy, cz + dz)) else {
                        continue;
                    };
                    for &idx in bucket {
                        let s = &self.samples[idx];
                        let d2 = (p - s.pos).length_squared();
                        if d2 > r2 {
                            continue;
                        }
                        let dist = d2.sqrt();
                        let alpha = 1.0 - dist / CLOTH_TRANSFER_RADIUS;
                        let kw = alpha * alpha + 1e-4;
                        acc_l += s.w_l * kw;
                        acc_r += s.w_r * kw;
                        acc_w += kw;
                    }
                }
            }
        }

        if acc_w <= 0.0 {
            return None;
        }

        let mut w_l = (acc_l / acc_w).clamp(0.0, 1.0);
        let mut w_r = (acc_r / acc_w).clamp(0.0, 1.0);

        // Midline-bridging blend so cloth spanning between L and R moves smoothly
        // with both primary instead of tearing or clipping to one side.
        let rel = p - self.midpoint;
        let x_rel = rel.dot(self.lateral_axis).abs();
        let fwd_rel = rel.dot(self.fwd_axis);
        if x_rel < MIDLINE_HALF_WIDTH && fwd_rel > -self.chest_radius * 0.5 {
            let bridge = (1.0 - x_rel / MIDLINE_HALF_WIDTH).clamp(0.0, 1.0) * 0.85;
            let avg = 0.5 * (w_l + w_r);
            w_l += (avg - w_l) * bridge;
            w_r += (avg - w_r) * bridge;
        }

        (w_l + w_r >= 0.02).then_some((w_l, w_r))
    }
}

fn build_skin_transfer_grid(
    rules: &PartialSkinFallbackRules,
    shapes: &[RigShapeEntry<'_>],
    shape_transforms: &[Affine3A],
    spine2_bind_world: Affine3A,
    fit_l: PrimarySphereFit,
    fit_r: PrimarySphereFit,
) -> Option<SkinTransferGrid> {
    let mut samples: Vec<SkinTransferSample> = Vec::new();
    let mut cells: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
    let mut aabb_min = Vec3::splat(f32::INFINITY);
    let mut aabb_max = Vec3::splat(f32::NEG_INFINITY);

    for (si, &(_, shape, _, _, _)) in shapes.iter().enumerate() {
        if shape.cap || !shape.is_skin {
            continue;
        }
        let s_xf = shape_transforms
            .get(si)
            .copied()
            .unwrap_or(Affine3A::IDENTITY);
        let l_idx = shape
            .bones
            .iter()
            .position(|b| rules.primary.matches_left(b))
            .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
        let r_idx = shape
            .bones
            .iter()
            .position(|b| rules.primary.matches_right(b))
            .and_then(|i| (i <= u16::MAX as usize).then_some(i as u16));
        if l_idx.is_none() && r_idx.is_none() {
            continue;
        }
        let mesh_cow = shape.mesh();
        let (Some(positions), Some((joints, weights))) =
            (mesh_positions(&mesh_cow), mesh_skin_weights(&mesh_cow))
        else {
            continue;
        };
        for (vi, pos) in positions.iter().enumerate() {
            let w_l = l_idx
                .map(|i| weight_of_joint(&joints[vi], &weights[vi], i))
                .unwrap_or(0.0);
            let w_r = r_idx
                .map(|i| weight_of_joint(&joints[vi], &weights[vi], i))
                .unwrap_or(0.0);
            if w_l + w_r < 0.02 {
                continue;
            }
            let p = s_xf.transform_point3(Vec3::from_array(*pos));
            aabb_min = aabb_min.min(p);
            aabb_max = aabb_max.max(p);
            let s_idx = samples.len();
            samples.push(SkinTransferSample { pos: p, w_l, w_r });
            cells
                .entry(SkinTransferGrid::cell_of(p))
                .or_default()
                .push(s_idx);
        }
    }

    if samples.is_empty() {
        return None;
    }

    let c_l = spine2_bind_world.transform_point3(fit_l.local_center);
    let c_r = spine2_bind_world.transform_point3(fit_r.local_center);
    let midpoint = 0.5 * (c_l + c_r);
    let lateral_axis = (c_r - c_l).normalize_or(Vec3::X);
    let fwd_axis = Vec3::Y;
    let chest_radius = fit_l.radius.max(fit_r.radius).max(1.0);
    let pad = Vec3::splat(CLOTH_TRANSFER_RADIUS);

    Some(SkinTransferGrid {
        samples,
        cells,
        aabb_min: aabb_min - pad,
        aabb_max: aabb_max + pad,
        midpoint,
        lateral_axis,
        fwd_axis,
        chest_radius,
    })
}

#[derive(Clone, Copy)]
struct TorsoPelvisFrame {
    has_spine2: bool,
    has_pelvis: bool,
    spine2_inv: Affine3A,
    pelvis_inv: Affine3A,
    right_s: Vec3,
    fwd_s: Vec3,
    up_s: Vec3,
    right_p: Vec3,
    fwd_p: Vec3,
    up_p: Vec3,
}

fn collect_weight_samples(
    rules: &PartialSkinFallbackRules,
    shape_data: &[RigShapeData],
    spine2_ent: Option<Entity>,
    pelvis_ent: Option<Entity>,
    frame: &TorsoPelvisFrame,
) -> Vec<WeightDotSample> {
    let mut eligible_total = 0usize;
    let shape_flags: Vec<(Vec<bool>, Vec<bool>)> = shape_data
        .iter()
        .map(|data| {
            let chest = data.bones.iter().map(|n| rules.primary.matches(n) || matches!(n.as_str(), "front_tip.L" | "front_tip.R" | "generated_primary.L" | "generated_primary.R")).collect();
            let secondary = data.bones.iter().map(|n| rules.secondary.matches(n) || matches!(n.as_str(), "generated_secondary.L" | "generated_secondary.R")).collect();
            (chest, secondary)
        })
        .collect();

    for (data, (chest_mask, secondary_mask)) in shape_data.iter().zip(shape_flags.iter()) {
        for (vi, pos) in data.positions.iter().enumerate() {
            let p = data.shape_to_skel.transform_point3(Vec3::from_array(*pos));
            let (wc, wb) =
                sum_kind_weights(&data.joints[vi], &data.weights[vi], chest_mask, secondary_mask);
            if wc >= SAMPLE_WEIGHT_EPS
                || wb >= SAMPLE_WEIGHT_EPS
                || is_in_torso_pelvis_band(p, frame)
            {
                eligible_total += 1;
            }
        }
    }

    if eligible_total == 0 {
        return Vec::new();
    }

    let stride = (eligible_total / MAX_WEIGHT_SAMPLES).max(1);
    let mut out = Vec::with_capacity(eligible_total.min(MAX_WEIGHT_SAMPLES));
    let mut seen = 0usize;

    for (data, (chest_mask, secondary_mask)) in shape_data.iter().zip(shape_flags.iter()) {
        for (vi, pos) in data.positions.iter().enumerate() {
            let p = data.shape_to_skel.transform_point3(Vec3::from_array(*pos));
            let (wc, wb) =
                sum_kind_weights(&data.joints[vi], &data.weights[vi], chest_mask, secondary_mask);
            if wc < SAMPLE_WEIGHT_EPS
                && wb < SAMPLE_WEIGHT_EPS
                && !is_in_torso_pelvis_band(p, frame)
            {
                continue;
            }
            let take = seen.is_multiple_of(stride);
            seen += 1;
            if !take {
                continue;
            }

            let sample = if wc >= wb && wc >= SAMPLE_WEIGHT_EPS {
                let Some(s_ent) = spine2_ent else {
                    continue;
                };
                WeightDotSample {
                    joint_entity: s_ent,
                    local_pos: frame.spine2_inv.transform_point3(p),
                    kind: WeightKind::Chest,
                    weight: wc.min(1.0),
                }
            } else if wb >= SAMPLE_WEIGHT_EPS {
                let Some(p_ent) = pelvis_ent else {
                    continue;
                };
                WeightDotSample {
                    joint_entity: p_ent,
                    local_pos: frame.pelvis_inv.transform_point3(p),
                    kind: WeightKind::Secondary,
                    weight: wb.min(1.0),
                }
            } else {
                let (joint_entity, local_pos) = match (spine2_ent, pelvis_ent) {
                    (Some(s_ent), Some(p_ent)) => {
                        let p_s = frame.spine2_inv.transform_point3(p);
                        let p_p = frame.pelvis_inv.transform_point3(p);
                        if p_s.length_squared() <= p_p.length_squared() {
                            (s_ent, p_s)
                        } else {
                            (p_ent, p_p)
                        }
                    }
                    (Some(s_ent), None) => (s_ent, frame.spine2_inv.transform_point3(p)),
                    (None, Some(p_ent)) => (p_ent, frame.pelvis_inv.transform_point3(p)),
                    (None, None) => continue,
                };
                WeightDotSample {
                    joint_entity,
                    local_pos,
                    kind: WeightKind::Stiff,
                    weight: 0.0,
                }
            };
            out.push(sample);
            if out.len() >= MAX_WEIGHT_SAMPLES {
                return out;
            }
        }
    }

    out
}

fn sum_kind_weights(
    joints: &[u16; 4],
    weights: &[f32; 4],
    chest_mask: &[bool],
    secondary_mask: &[bool],
) -> (f32, f32) {
    let mut wc = 0.0;
    let mut wb = 0.0;
    for i in 0..4 {
        let w = weights[i];
        if !w.is_finite() || w <= 0.0 {
            continue;
        }
        let bi = joints[i] as usize;
        if chest_mask.get(bi).copied().unwrap_or(false) {
            wc += w;
        } else if secondary_mask.get(bi).copied().unwrap_or(false) {
            wb += w;
        }
    }
    (wc, wb)
}

fn is_in_torso_pelvis_band(p: Vec3, frame: &TorsoPelvisFrame) -> bool {
    match (frame.has_spine2, frame.has_pelvis) {
        (true, true) => {
            let p_s = frame.spine2_inv.transform_point3(p);
            let p_p = frame.pelvis_inv.transform_point3(p);
            let zp = p_p.dot(frame.up_p);
            let zs = p_s.dot(frame.up_s);
            if zp < -14.0 || zs > 12.0 {
                return false;
            }
            let near_spine2 =
                p_s.dot(frame.right_s).abs() <= 14.5 && p_s.dot(frame.fwd_s).abs() <= 15.0;
            let near_pelvis =
                p_p.dot(frame.right_p).abs() <= 14.5 && p_p.dot(frame.fwd_p).abs() <= 15.0;
            near_spine2 || near_pelvis
        }
        (true, false) => {
            let p_s = frame.spine2_inv.transform_point3(p);
            let zs = p_s.dot(frame.up_s);
            (-14.0..=12.0).contains(&zs)
                && p_s.dot(frame.right_s).abs() <= 14.5
                && p_s.dot(frame.fwd_s).abs() <= 15.0
        }
        (false, true) => {
            let p_p = frame.pelvis_inv.transform_point3(p);
            let zp = p_p.dot(frame.up_p);
            (-14.0..=12.0).contains(&zp)
                && p_p.dot(frame.right_p).abs() <= 14.5
                && p_p.dot(frame.fwd_p).abs() <= 15.0
        }
        (false, false) => false,
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::RenderAssetUsages;
    use bevy::ecs::system::SystemState;
    use bevy::ecs::world::CommandQueue;
    use bevy::mesh::PrimitiveTopology;
    use nvf_assets::actor::spawn_actor;
    use std::sync::Arc;

    fn make_skel(bones: &[(&str, Option<usize>, Transform)]) -> Arc<PreparedSkeleton> {
        let mut names = Vec::with_capacity(bones.len());
        let mut parents = Vec::with_capacity(bones.len());
        let mut locals = Vec::with_capacity(bones.len());
        let mut bind_world = Vec::with_capacity(bones.len());
        let mut by_name = HashMap::new();

        for (i, &(name, parent, local)) in bones.iter().enumerate() {
            names.push(Some(name.to_owned()));
            parents.push(parent);
            locals.push(local);
            let local_aff = Affine3A::from_scale_rotation_translation(
                local.scale,
                local.rotation,
                local.translation,
            );
            let world = match parent {
                Some(p) => bind_world[p] * local_aff,
                None => local_aff,
            };
            bind_world.push(world);
            by_name.insert(name.to_owned(), i);
        }

        Arc::new(PreparedSkeleton {
            names,
            parents,
            locals,
            bind_world,
            by_name,
            bbx_half_width: None,
        })
    }

    fn make_skinned_limb(
        positions: Vec<[f32; 3]>,
        joints: Vec<[u16; 4]>,
        weights: Vec<[f32; 4]>,
        bones: Vec<&str>,
        is_skin: bool,
    ) -> LimbShape {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_JOINT_INDEX,
            VertexAttributeValues::Uint16x4(joints),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_JOINT_WEIGHT,
            VertexAttributeValues::Float32x4(weights),
        );
        LimbShape {
            cap: false,
            partitions: Arc::default(),
            cpu: Arc::new(mesh),
            shaped: None,
            bones: bones.into_iter().map(str::to_owned).collect(),
            binds: None,
            is_skin,
        }
    }

    fn spawn_shape_entity(
        world: &mut World,
        shape: &LimbShape,
        inv_binds: Vec<Mat4>,
        joint_entities: Vec<Entity>,
    ) -> (Entity, Mesh3d, SkinnedMesh) {
        let mesh_h = world.resource_mut::<Assets<Mesh>>().add(shape.mesh().into_owned());
        let binds_h = world
            .resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
            .add(SkinnedMeshInverseBindposes::from(inv_binds));
        let mesh3d = Mesh3d(mesh_h);
        let skinned = SkinnedMesh {
            inverse_bindposes: binds_h,
            joints: joint_entities,
        };
        let ent = world.spawn((mesh3d.clone(), skinned.clone())).id();
        (ent, mesh3d, skinned)
    }

    fn spawn_test_actor(world: &mut World, skel: Arc<PreparedSkeleton>) -> (Entity, ActorRig) {
        let world_parent = world.spawn(Transform::IDENTITY).id();
        let mut queue = CommandQueue::default();
        let spawned = {
            let mut commands = Commands::new(&mut queue, world);
            spawn_actor(&mut commands, world_parent, Transform::IDENTITY, &skel, &[])
        };
        queue.apply(world);
        let rig = ActorRig {
            reference: 0x0000_0014,
            base: 1,
            body: 1,
            skeleton: "skeleton.nif".to_owned(),
            skel,
            nodes: spawned.nodes,
            base_scale: 1.0,
        };
        (spawned.root, rig)
    }

    fn retire_with_query(world: &mut World, actor_root: Entity, spec: &SoftBodyRigSpec) {
        let mut state: SystemState<(Commands, Query<&OriginalSkinSnapshot>)> =
            SystemState::new(world);
        let (mut commands, snapshots) = state.get_mut(world).unwrap();
        restore_and_retire_rig(&mut commands, actor_root, spec, &snapshots);
        state.apply(world);
        world.flush();
    }

    #[test]
    fn inject_bone_weight_maintains_four_slots_and_unit_sum() {
        let mut j = [0u16, 1, 2, 3];
        let mut w = [0.50f32, 0.30, 0.15, 0.05];
        inject_bone_weight(&mut j, &mut w, 4, 0.40);
        assert!(j.contains(&4));
        assert!(!j.contains(&3), "lowest-weight slot should be replaced");
        let sum: f32 = w.iter().sum();
        assert!((sum - 1.0).abs() < 1e-5, "sum was {sum}");

        // Re-injecting an existing bone must not duplicate it.
        inject_bone_weight(&mut j, &mut w, 4, 0.60);
        assert_eq!(j.iter().filter(|&&id| id == 4).count(), 1);
        let sum2: f32 = w.iter().sum();
        assert!((sum2 - 1.0).abs() < 1e-5, "sum2 was {sum2}");

        // Degenerate zero-weight vertex recovers cleanly to [1, 0, 0, 0].
        let mut zj = [0u16; 4];
        let mut zw = [0.0f32; 4];
        inject_bone_weight(&mut zj, &mut zw, 7, 0.25);
        assert!(zj.contains(&7));
        let zsum: f32 = zw.iter().sum();
        assert!((zsum - 1.0).abs() < 1e-5, "zsum was {zsum}");

        // Zero addition preserves existing weights normalized.
        inject_bone_weight(&mut j, &mut w, 9, 0.0);
        assert!(!j.contains(&9));
        let sum3: f32 = w.iter().sum();
        assert!((sum3 - 1.0).abs() < 1e-5, "sum3 was {sum3}");
    }

    #[test]
    fn bone_lookup_helpers_case_insensitive_and_variants() {
        let mut world = World::new();
        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::IDENTITY),
            ("Bip01 Spine2", Some(1), Transform::IDENTITY),
            ("SOFT_PRIMARY.l", Some(2), Transform::IDENTITY),
            ("soft_primary.R", Some(2), Transform::IDENTITY),
            ("SOFT_SECONDARY.l", Some(1), Transform::IDENTITY),
            ("soft_secondary.R", Some(1), Transform::IDENTITY),
            ("Panel.L", Some(2), Transform::IDENTITY),
            ("Panel.R", Some(2), Transform::IDENTITY),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);
        let live = world.get::<LiveSkeleton>(root).unwrap();

        let mut rules = PartialSkinFallbackRules::default();
        assert_eq!(channel_bones(live, &rules.primary, rig.nodes.len()), (Some(3), Some(4), true));
        assert_eq!(channel_bones(live, &rules.secondary, rig.nodes.len()), (Some(5), Some(6), true));
        rules.primary.left_bones = vec!["Panel.L".into(), "absent".into()];
        rules.primary.right_bones = vec!["Panel.R".into()];
        assert_eq!(channel_bones(live, &rules.primary, rig.nodes.len()), (Some(7), Some(8), true));
        rules.primary.left_bones.clear();
        assert_eq!(channel_bones(live, &rules.primary, rig.nodes.len()), (None, Some(8), false));
    }

    #[test]
    fn fit_primary_spheres_recovers_synthetic_sphere_and_respects_fallback() {
        let spine2_world = Affine3A::from_translation(Vec3::new(0.0, 0.0, 100.0));
        let center_l_local = Vec3::new(-4.5, 6.0, 3.0);
        let center_r_local = Vec3::new(4.5, 6.0, 3.0);
        let radius = 3.2f32;

        let dirs = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];
        let mut positions = Vec::new();
        let mut joints = Vec::new();
        let mut weights = Vec::new();

        for d in dirs {
            let wl = spine2_world.transform_point3(center_l_local + d * radius);
            positions.push(wl.to_array());
            joints.push([0, 0, 0, 0]);
            weights.push([1.0, 0.0, 0.0, 0.0]);

            let wr = spine2_world.transform_point3(center_r_local + d * radius);
            positions.push(wr.to_array());
            joints.push([1, 0, 0, 0]);
            weights.push([1.0, 0.0, 0.0, 0.0]);
        }

        let shape = make_skinned_limb(
            positions,
            joints,
            weights,
            vec!["soft_primary.L", "soft_primary.R"],
            true,
        );

        let fit_measured = FitFallback {
            fit_to_body: 1.0,
            primary_size: 9.0,
            primary_forward: 2.0,
            primary_down: 1.0,
            primary_inward: 0.5,
        };
        let (fl, fr) = fit_primary_spheres(&[&shape], spine2_world, fit_measured);
        assert!(fl.measured && fr.measured);
        assert!((fl.local_center - center_l_local).length() < 1e-3);
        assert!((fr.local_center - center_r_local).length() < 1e-3);
        assert!((fl.radius - radius).abs() < 1e-3);
        assert!((fr.radius - radius).abs() < 1e-3);

        // At fit_to_body == 0.0, returns pure manual fallback.
        let fit_manual = FitFallback {
            fit_to_body: 0.0,
            ..fit_measured
        };
        let (ml, mr) = fit_primary_spheres(&[&shape], spine2_world, fit_manual);
        assert!((ml.radius - 9.0).abs() < 1e-4);
        assert!((mr.radius - 9.0).abs() < 1e-4);
        assert!((ml.local_center.x - (-4.5)).abs() < 1e-4);
        assert!((mr.local_center.x - 4.5).abs() < 1e-4);

        // At fit_to_body == 1.5, scales measured radius proportionally.
        let fit_scaled = FitFallback {
            fit_to_body: 1.5,
            ..fit_measured
        };
        let (sl, sr) = fit_primary_spheres(&[&shape], spine2_world, fit_scaled);
        assert!((sl.radius - radius * 1.5).abs() < 1e-3);
        assert!((sr.radius - radius * 1.5).abs() < 1e-3);
    }

    #[test]
    fn auto_secondary_rigs_rear_pelvis_only_and_skips_native() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let shape = make_skinned_limb(
            vec![
                [-4.8, -5.5, 58.0], // rear left pelvis
                [4.8, -5.5, 58.0],  // rear right pelvis
                [0.0, 6.0, 60.0],   // front pelvis (untouched)
                [0.0, 0.0, 125.0],  // head (untouched)
            ],
            vec![[0, 0, 0, 0]; 4],
            vec![[1.0, 0.0, 0.0, 0.0]; 4],
            vec!["Bip01 Pelvis"],
            true,
        );
        let (shape_ent, orig_mesh, orig_skinned) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![Mat4::from(rig.skel.bind_world[1]).inverse()],
            vec![rig.nodes[1]],
        );

        let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[(shape_ent, &shape, &orig_mesh, &orig_skinned, None)],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        false,
                        true,
                        false,
                        false,
                        0.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });

        let spec = spec.expect("expected rig spec");
        assert!(spec.secondary_l.is_some() && spec.secondary_r.is_some());
        assert!(spec.synthetic_holder.is_some());
        assert_eq!(spec.owned_synthetic_entities.len(), 2);
        assert_eq!(spec.modified_shapes, vec![shape_ent]);
        assert!(world.get::<OriginalSkinSnapshot>(shape_ent).is_some());

        let new_mesh_h = world.get::<Mesh3d>(shape_ent).unwrap().0.clone();
        let new_mesh = world.resource::<Assets<Mesh>>().get(&new_mesh_h).unwrap();
        let (j, w) = mesh_skin_weights(new_mesh).unwrap();
        // Rear vertices gained secondary slots (1 and 2) and still sum to 1.0.
        assert!(weight_of_joint(&j[0], &w[0], 1) > 0.1);
        assert!(weight_of_joint(&j[1], &w[1], 2) > 0.1);
        assert!((w[0].iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert!((w[1].iter().sum::<f32>() - 1.0).abs() < 1e-5);
        // Front and head vertices stayed purely on pelvis slot 0.
        assert_eq!(w[2], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(w[3], [1.0, 0.0, 0.0, 0.0]);

        // Shape carrying native secondary weights must NOT trigger synthetic secondary bones.
        let skel_nat = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
            ("soft_secondary.L", Some(1), Transform::from_xyz(-4.8, -5.5, -2.0)),
            ("soft_secondary.R", Some(1), Transform::from_xyz(4.8, -5.5, -2.0)),
        ]);
        let (root_nat, rig_nat) = spawn_test_actor(&mut world, skel_nat);
        let shape_nat = make_skinned_limb(
            vec![[-4.8, -5.5, 58.0], [4.8, -5.5, 58.0]],
            vec![[1, 0, 0, 0], [2, 0, 0, 0]],
            vec![[0.5, 0.5, 0.0, 0.0], [0.5, 0.5, 0.0, 0.0]],
            vec!["Bip01 Pelvis", "soft_secondary.L", "soft_secondary.R"],
            true,
        );
        let (shape_nat_ent, orig_nat_mesh, orig_nat_skinned) = spawn_shape_entity(
            &mut world,
            &shape_nat,
            vec![Mat4::IDENTITY; 3],
            vec![rig_nat.nodes[1], rig_nat.nodes[3], rig_nat.nodes[4]],
        );
        let spec_nat = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root_nat).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root_nat,
                        &rig_nat,
                        live,
                        &[(shape_nat_ent, &shape_nat, &orig_nat_mesh, &orig_nat_skinned, None)],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        false,
                        true,
                        false,
                        false,
                        0.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });
        let spec_nat = spec_nat.unwrap();
        assert!(spec_nat.synthetic_holder.is_none());
        assert!(spec_nat.owned_synthetic_entities.is_empty());
        assert!(spec_nat.modified_shapes.is_empty());
        assert_eq!(spec_nat.secondary_l, Some(rig_nat.nodes[3]));
        assert_eq!(spec_nat.secondary_r, Some(rig_nat.nodes[4]));
        assert_eq!(world.get::<Mesh3d>(shape_nat_ent).unwrap().0, orig_nat_mesh.0);
    }

    #[test]
    fn male_primary_auto_rig_respects_rigid_armor_flag() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let shape = make_skinned_limb(
            vec![
                [-5.0, 6.5, 94.0], // front left sample
                [5.0, 6.5, 94.0],  // front right sample
                [0.0, -6.0, 94.0], // back (untouched)
            ],
            vec![[0, 0, 0, 0]; 3],
            vec![[1.0, 0.0, 0.0, 0.0]; 3],
            vec!["Bip01 Spine2"],
            true,
        );
        let (bare_ent, orig_mesh, orig_skinned) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![Mat4::from(rig.skel.bind_world[2]).inverse()],
            vec![rig.nodes[2]],
        );

        // Rigid armor skips male primary channel rigging completely.
        let armored_spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[(bare_ent, &shape, &orig_mesh, &orig_skinned, None)],
                        &mut meshes,
                        &mut binds,
                        false,
                        false,
                        true,
                        false,
                        false,
                        true,
                        false,
                        0.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });
        let armored_spec = armored_spec.unwrap();
        assert!(armored_spec.male_primary_l.is_none());
        assert!(armored_spec.male_primary_r.is_none());
        assert!(armored_spec.synthetic_holder.is_none());
        assert!(armored_spec.modified_shapes.is_empty());
        assert_eq!(world.get::<Mesh3d>(bare_ent).unwrap().0, orig_mesh.0);

        // Non-rigid clothing / base mesh gets synthetic `generated_primary.L`/`R` weights.
        let bare_spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[(bare_ent, &shape, &orig_mesh, &orig_skinned, None)],
                        &mut meshes,
                        &mut binds,
                        false,
                        false,
                        false,
                        false,
                        false,
                        true,
                        false,
                        0.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });
        let bare_spec = bare_spec.unwrap();
        assert!(bare_spec.male_primary_l.is_some() && bare_spec.male_primary_r.is_some());
        let new_mesh_h = world.get::<Mesh3d>(bare_ent).unwrap().0.clone();
        assert_ne!(new_mesh_h, orig_mesh.0);
        let new_mesh = world.resource::<Assets<Mesh>>().get(&new_mesh_h).unwrap();
        let (j, w) = mesh_skin_weights(new_mesh).unwrap();
        assert!(weight_of_joint(&j[0], &w[0], 1) > 0.1);
        assert!(weight_of_joint(&j[1], &w[1], 2) > 0.1);
        assert_eq!(w[2], [1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn cloth_over_skin_transfer_propagates_and_bridges_midline() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let mut rules = PartialSkinFallbackRules::default();
        rules.primary.parent_bone = "Frame".into();
        rules.secondary.parent_bone = "Anchor".into();
        rules.primary.left_bones = vec!["Unused".into(), "panel.l".into()];
        rules.primary.right_bones = vec!["panel.r".into()];
        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Anchor", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Frame", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
            ("Panel.L", Some(2), Transform::from_xyz(-4.0, 6.0, 3.0)),
            ("Panel.R", Some(2), Transform::from_xyz(4.0, 6.0, 3.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let skin_shape = make_skinned_limb(
            vec![
                [-4.0, 9.5, 93.0], // L primary peak (clearly forward of centroid)
                [4.0, 9.5, 93.0],  // R primary peak
                [-4.0, 5.5, 93.0], // L primary base
                [4.0, 5.5, 93.0],  // R primary base
                [-0.5, 7.5, 93.0], // midline left side
                [0.5, 7.5, 93.0],  // midline right side
            ],
            vec![
                [0, 0, 0, 0],
                [1, 0, 0, 0],
                [0, 0, 0, 0],
                [1, 0, 0, 0],
                [0, 0, 0, 0],
                [1, 0, 0, 0],
            ],
            vec![[1.0, 0.0, 0.0, 0.0]; 6],
            vec!["Panel.L", "Panel.R"],
            true,
        );
        let (skin_ent, skin_mesh, skin_skinned) = spawn_shape_entity(
            &mut world,
            &skin_shape,
            vec![
                Mat4::from(rig.skel.bind_world[3]).inverse(),
                Mat4::from(rig.skel.bind_world[4]).inverse(),
            ],
            vec![rig.nodes[3], rig.nodes[4]],
        );

        let cloth_shape = make_skinned_limb(
            vec![
                [-4.0, 8.8, 93.0], // close to L primary
                [0.0, 7.8, 93.0],  // midline bridge midpoint
                [0.0, 0.0, 60.0],  // distant pelvis cloth (untouched)
            ],
            vec![[0, 0, 0, 0]; 3],
            vec![[1.0, 0.0, 0.0, 0.0]; 3],
            vec!["Frame"],
            false,
        );
        let (cloth_ent, cloth_mesh, cloth_skinned) = spawn_shape_entity(
            &mut world,
            &cloth_shape,
            vec![Mat4::from(rig.skel.bind_world[2]).inverse()],
            vec![rig.nodes[2]],
        );

        let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &rules,
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[
                            (skin_ent, &skin_shape, &skin_mesh, &skin_skinned, None),
                            (cloth_ent, &cloth_shape, &cloth_mesh, &cloth_skinned, None),
                        ],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        true,
                        false,
                        false,
                        false,
                        0.5,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });

        let spec = spec.unwrap();
        assert!(spec.has_native_primary_bones);
        assert!(spec.primary_front_l.is_some() && spec.primary_front_r.is_some());

        let cloth_mesh_h = world.get::<Mesh3d>(cloth_ent).unwrap().0.clone();
        let cloth_mesh_asset = world.resource::<Assets<Mesh>>().get(&cloth_mesh_h).unwrap();
        let (cj, cw) = mesh_skin_weights(cloth_mesh_asset).unwrap();
        // Close left cloth vertex got Panel.L (slot 1) and front_tip.L split.
        assert!(weight_of_joint(&cj[0], &cw[0], 1) > 0.1);
        // Midline midpoint blends BOTH Panel.L and Panel.R (slots 1 and 2).
        let c_l = weight_of_joint(&cj[1], &cw[1], 1);
        let c_r = weight_of_joint(&cj[1], &cw[1], 2);
        assert!(
            c_l > 0.1 && c_r > 0.1,
            "expected balanced midline weights, got L={c_l}, R={c_r}"
        );
        // Distant pelvis cloth vertex remained untouched.
        assert_eq!(cw[2], [1.0, 0.0, 0.0, 0.0]);
        // Front-tip split on skin shape stays clamped <= 0.65.
        let skin_mesh_h = world.get::<Mesh3d>(skin_ent).unwrap().0.clone();
        let skin_mesh_asset = world.resource::<Assets<Mesh>>().get(&skin_mesh_h).unwrap();
        let (sj, sw) = mesh_skin_weights(skin_mesh_asset).unwrap();
        assert!(weight_of_joint(&sj[0], &sw[0], 2) > 0.0);
        assert!(weight_of_joint(&sj[0], &sw[0], 2) <= MAX_FRONT_SPLIT + 1e-4);
    }

    #[test]
    fn shape_signature_stable_after_attach_held_nodes_flush() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);
        let gen_before = world.get::<LiveSkeleton>(root).unwrap().generation();

        let shape = make_skinned_limb(
            vec![[-4.8, -5.5, 58.0], [4.8, -5.5, 58.0]],
            vec![[0, 0, 0, 0]; 2],
            vec![[1.0, 0.0, 0.0, 0.0]; 2],
            vec!["Bip01 Pelvis"],
            true,
        );
        let (shape_ent, orig_mesh, orig_skinned) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![Mat4::from(rig.skel.bind_world[1]).inverse()],
            vec![rig.nodes[1]],
        );

        let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[(shape_ent, &shape, &orig_mesh, &orig_skinned, None)],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        false,
                        true,
                        false,
                        false,
                        0.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });
        let spec = spec.unwrap();
        let gen_after = world.get::<LiveSkeleton>(root).unwrap().generation();
        assert!(
            gen_after > gen_before,
            "attach_held_nodes should increment LiveSkeleton::generation"
        );
        assert_eq!(spec.shape_signature, vec![shape_ent]);
    }

    #[test]
    fn restore_and_retire_rig_restores_handles_and_leaks_zero_entities() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);
        let base_bone_count = world.get::<LiveSkeleton>(root).unwrap().bones().count();

        let shape = make_skinned_limb(
            vec![[-4.8, -5.5, 58.0], [4.8, -5.5, 58.0]],
            vec![[0, 0, 0, 0]; 2],
            vec![[1.0, 0.0, 0.0, 0.0]; 2],
            vec!["Bip01 Pelvis"],
            true,
        );
        let (shape_ent, orig_mesh, orig_skinned) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![Mat4::from(rig.skel.bind_world[1]).inverse()],
            vec![rig.nodes[1]],
        );

        for round in 0..2 {
            let cur_mesh = world.get::<Mesh3d>(shape_ent).unwrap().clone();
            let cur_skinned = world.get::<SkinnedMesh>(shape_ent).unwrap().clone();
            let snap = world.get::<OriginalSkinSnapshot>(shape_ent).cloned();
            let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
                world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                    let mut queue = CommandQueue::default();
                    let res = {
                        let mut commands = Commands::new(&mut queue, world);
                        let live = world.get::<LiveSkeleton>(root).unwrap();
                        build_actor_soft_body_rig(
                            &PartialSkinFallbackRules::default(),
                            &mut commands,
                            root,
                            &rig,
                            live,
                            &[(shape_ent, &shape, &cur_mesh, &cur_skinned, snap.as_ref())],
                            &mut meshes,
                            &mut binds,
                            true,
                            false,
                            false,
                            false,
                            true,
                            false,
                            false,
                            0.0,
                            FitFallback::default(),
                        )
                    };
                    queue.apply(world);
                    res
                })
            });
            let spec = spec.unwrap_or_else(|| panic!("round {round} should build"));
            let holder = spec.synthetic_holder.expect("holder spawned");
            let owned = spec.owned_synthetic_entities.clone();
            assert_eq!(owned.len(), 2);
            assert_eq!(world.get::<ChildOf>(holder).unwrap().parent(), root);
            assert_ne!(world.get::<Mesh3d>(shape_ent).unwrap().0, orig_mesh.0);

            world.entity_mut(root).insert(spec.clone());
            retire_with_query(&mut world, root, &spec);

            // Original handles restored and snapshot + rig spec removed.
            assert_eq!(world.get::<Mesh3d>(shape_ent).unwrap().0, orig_mesh.0);
            let restored_skin = world.get::<SkinnedMesh>(shape_ent).unwrap();
            assert_eq!(restored_skin.inverse_bindposes, orig_skinned.inverse_bindposes);
            assert_eq!(restored_skin.joints, orig_skinned.joints);
            assert!(world.get::<OriginalSkinSnapshot>(shape_ent).is_none());
            assert!(world.get::<SoftBodyRigSpec>(root).is_none());

            // Holder and all owned synthetic joint entities despawned, LiveSkeleton clean.
            assert!(world.get_entity(holder).is_err());
            for e in owned {
                assert!(world.get_entity(e).is_err(), "leaked synthetic entity {e:?}");
            }
            assert_eq!(
                world.get::<LiveSkeleton>(root).unwrap().bones().count(),
                base_bone_count
            );
        }
    }

    #[test]
    fn equal_count_outfit_swap_changes_shape_signature() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let shape_a = make_skinned_limb(
            vec![[0.0, 0.0, 60.0]],
            vec![[0, 0, 0, 0]],
            vec![[1.0, 0.0, 0.0, 0.0]],
            vec!["Bip01 Pelvis"],
            false,
        );
        let shape_b = shape_a.clone();
        let (ent_a, mesh_a, skin_a) = spawn_shape_entity(
            &mut world,
            &shape_a,
            vec![Mat4::IDENTITY],
            vec![rig.nodes[1]],
        );
        let (ent_b, mesh_b, skin_b) = spawn_shape_entity(
            &mut world,
            &shape_b,
            vec![Mat4::IDENTITY],
            vec![rig.nodes[1]],
        );

        let build = |w: &mut World, ent, shape: &LimbShape, m: &Mesh3d, s: &SkinnedMesh| {
            w.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
                world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                    let mut queue = CommandQueue::default();
                    let res = {
                        let mut commands = Commands::new(&mut queue, world);
                        let live = world.get::<LiveSkeleton>(root).unwrap();
                        build_actor_soft_body_rig(
                            &PartialSkinFallbackRules::default(),
                            &mut commands,
                            root,
                            &rig,
                            live,
                            &[(ent, shape, m, s, None)],
                            &mut meshes,
                            &mut binds,
                            true,
                            false,
                            false,
                            false,
                            false,
                            false,
                            false,
                            0.0,
                            FitFallback::default(),
                        )
                    };
                    queue.apply(world);
                    res.unwrap()
                })
            })
        };

        let spec_a = build(&mut world, ent_a, &shape_a, &mesh_a, &skin_a);
        let spec_b = build(&mut world, ent_b, &shape_b, &mesh_b, &skin_b);
        assert_eq!(spec_a.shape_signature.len(), spec_b.shape_signature.len());
        assert_ne!(spec_a.shape_signature, spec_b.shape_signature);
    }

    #[test]
    fn shifted_overall_skin_transform_fits_spheres_dots_and_synthetic_binds_accurately() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 40.0)),
            ("soft_primary.L", Some(2), Transform::from_xyz(-4.5, 6.0, 3.0)),
            ("soft_primary.R", Some(2), Transform::from_xyz(4.5, 6.0, 3.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let pelvis_world = rig.skel.bind_world[1];
        let spine2_world = rig.skel.bind_world[2];
        let primary_l_world = rig.skel.bind_world[3];
        let shift = Vec3::new(0.0, 0.0, 60.0);
        let s_xf = Affine3A::from_translation(shift);
        let s_xf_mat = Mat4::from(s_xf);

        let center_l_local = Vec3::new(-4.5, 6.0, 3.0);
        let center_r_local = Vec3::new(4.5, 6.0, 3.0);
        let radius = 3.2_f32;
        let dirs = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];

        let mut positions = Vec::new();
        let mut joints = Vec::new();
        let mut weights = Vec::new();
        let mut true_chest_world = Vec::new();
        let mut true_secondary_world = Vec::new();

        for d in dirs {
            let p_l_skel = spine2_world.transform_point3(center_l_local + d * radius);
            true_chest_world.push(p_l_skel);
            positions.push((p_l_skel - shift).to_array());
            joints.push([1, 0, 0, 0]);
            weights.push([1.0, 0.0, 0.0, 0.0]);

            let p_r_skel = spine2_world.transform_point3(center_r_local + d * radius);
            true_chest_world.push(p_r_skel);
            positions.push((p_r_skel - shift).to_array());
            joints.push([2, 0, 0, 0]);
            weights.push([1.0, 0.0, 0.0, 0.0]);
        }

        // Rear pelvis vertices so synthetic generated_secondary.L/R are injected on the shifted shape.
        for x in [-4.8_f32, 4.8_f32] {
            let p_skel = pelvis_world.transform_point3(Vec3::new(x, -5.5, -2.0));
            true_secondary_world.push(p_skel);
            positions.push((p_skel - shift).to_array());
            joints.push([0, 0, 0, 0]);
            weights.push([1.0, 0.0, 0.0, 0.0]);
        }

        let shape = make_skinned_limb(
            positions.clone(),
            joints,
            weights,
            vec!["Bip01 Pelvis", "soft_primary.L", "soft_primary.R"],
            true,
        );
        let (shape_ent, orig_mesh, orig_skinned) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![
                Mat4::from(pelvis_world).inverse() * s_xf_mat,
                Mat4::from(primary_l_world).inverse() * s_xf_mat,
                Mat4::from(rig.skel.bind_world[4]).inverse() * s_xf_mat,
            ],
            vec![rig.nodes[1], rig.nodes[3], rig.nodes[4]],
        );

        let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[(shape_ent, &shape, &orig_mesh, &orig_skinned, None)],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        true,
                        true,
                        false,
                        false,
                        0.5,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });
        let spec = spec.expect("expected rig spec");

        // (a) Fitted primary spheres recover true Spine2-local centers (not shifted by -60).
        assert!(spec.fit_l.measured && spec.fit_r.measured);
        assert!(
            (spec.fit_l.local_center - center_l_local).length() < 1e-3,
            "fit_l.local_center {:?} != {:?}",
            spec.fit_l.local_center,
            center_l_local
        );
        assert!(
            (spec.fit_r.local_center - center_r_local).length() < 1e-3,
            "fit_r.local_center {:?} != {:?}",
            spec.fit_r.local_center,
            center_r_local
        );
        assert!((spec.fit_l.radius - radius).abs() < 1e-3);
        assert!((spec.fit_r.radius - radius).abs() < 1e-3);

        // (b) Injected synthetic inverse bindposes satisfy (syn_bind_world * syn_inv_bind) * v_mesh == v_skel.
        let new_skinned = world.get::<SkinnedMesh>(shape_ent).unwrap();
        let new_binds = world
            .resource::<Assets<SkinnedMeshInverseBindposes>>()
            .get(&new_skinned.inverse_bindposes)
            .expect("updated inverse bindposes");
        let sample_mesh = Vec3::from_array(positions[0]);
        let sample_skel = s_xf.transform_point3(sample_mesh);

        let fl_ent = spec.primary_front_l.expect("front_tip.L spawned");
        let fl_slot = new_skinned
            .joints
            .iter()
            .position(|&e| e == fl_ent)
            .expect("front_tip.L injected into palette");
        let fl_bind_world =
            primary_l_world * Affine3A::from_translation(spec.primary_front_l_bind.translation);
        let fl_mapped =
            (fl_bind_world * Affine3A::from_mat4(new_binds[fl_slot])).transform_point3(sample_mesh);
        assert!(
            (fl_mapped - sample_skel).length() < 1e-3,
            "front_tip.L skinning {fl_mapped:?} != {sample_skel:?}"
        );

        let bl_ent = spec.secondary_l.expect("generated_secondary.L spawned");
        let bl_slot = new_skinned
            .joints
            .iter()
            .position(|&e| e == bl_ent)
            .expect("generated_secondary.L injected into palette");
        let bl_bind_world =
            pelvis_world * Affine3A::from_translation(spec.secondary_l_bind.translation);
        let bl_mapped =
            (bl_bind_world * Affine3A::from_mat4(new_binds[bl_slot])).transform_point3(sample_mesh);
        assert!(
            (bl_mapped - sample_skel).length() < 1e-3,
            "generated_secondary.L skinning {bl_mapped:?} != {sample_skel:?}"
        );

        // (c) Debug weight dots sit in the true joint-local coordinates.
        let mut chest_dots = 0usize;
        let mut secondary_dots = 0usize;
        for sample in &spec.weight_samples {
            match sample.kind {
                WeightKind::Chest => {
                    chest_dots += 1;
                    assert_eq!(sample.joint_entity, rig.nodes[2]);
                    let world_pos = spine2_world.transform_point3(sample.local_pos);
                    assert!(
                        true_chest_world
                            .iter()
                            .any(|&expected| (world_pos - expected).length() < 1e-3),
                        "chest dot {world_pos:?} did not match any true vertex"
                    );
                }
                WeightKind::Secondary => {
                    secondary_dots += 1;
                    assert_eq!(sample.joint_entity, rig.nodes[1]);
                    let world_pos = pelvis_world.transform_point3(sample.local_pos);
                    assert!(
                        true_secondary_world
                            .iter()
                            .any(|&expected| (world_pos - expected).length() < 1e-3),
                        "secondary dot {world_pos:?} did not match any true vertex"
                    );
                }
                WeightKind::Stiff => {}
            }
        }
        assert!(chest_dots > 0 && secondary_dots > 0);
    }

    #[test]
    fn shape_to_skel_bind_skips_singular_first_palette_entry_and_uses_next_valid() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 40.0)),
        ]);
        let (_root, rig) = spawn_test_actor(&mut world, skel);

        let shape = make_skinned_limb(
            vec![[0.0, 0.0, 0.0]],
            vec![[0, 0, 0, 0]],
            vec![[1.0, 0.0, 0.0, 0.0]],
            vec!["Bip01 Pelvis", "Bip01 Spine2"],
            true,
        );

        let expected_xf = Affine3A::from_rotation_translation(
            Quat::from_rotation_z(0.35),
            Vec3::new(12.0, -7.5, 42.0),
        );
        let valid_inv_bind = Mat4::from(rig.skel.bind_world[2]).inverse() * Mat4::from(expected_xf);

        let (_, _, skinned_mixed) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![Mat4::ZERO, valid_inv_bind],
            vec![rig.nodes[1], rig.nodes[2]],
        );
        let (_, _, skinned_all_singular) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![Mat4::ZERO, Mat4::ZERO],
            vec![rig.nodes[1], rig.nodes[2]],
        );

        let bindposes = world.resource::<Assets<SkinnedMeshInverseBindposes>>();
        let recovered = shape_to_skel_bind(&shape, &rig.skel, &skinned_mixed, bindposes);
        assert!(
            Mat4::from(recovered).abs_diff_eq(Mat4::from(expected_xf), 1e-4),
            "recovered {recovered:?} != expected {expected_xf:?}"
        );

        let fallback = shape_to_skel_bind(&shape, &rig.skel, &skinned_all_singular, bindposes);
        assert_eq!(fallback, Affine3A::IDENTITY);
    }

    #[test]
    fn child_actor_produces_zero_rigging() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 40.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 20.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let res = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let out = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[],
                        &mut meshes,
                        &mut binds,
                        true,
                        true,
                        false,
                        true,
                        true,
                        true,
                        true,
                        1.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                out
            })
        });
        assert!(res.is_none());
    }

    #[test]
    fn same_frame_retire_and_rebuild_preserves_original_skin_snapshot() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);
        let base_bone_count = world.get::<LiveSkeleton>(root).unwrap().bones().count();

        let shape = make_skinned_limb(
            vec![[-4.8, -5.5, 58.0], [4.8, -5.5, 58.0]],
            vec![[0, 0, 0, 0]; 2],
            vec![[1.0, 0.0, 0.0, 0.0]; 2],
            vec!["Bip01 Pelvis"],
            true,
        );
        let (shape_ent, orig_mesh, orig_skinned) = spawn_shape_entity(
            &mut world,
            &shape,
            vec![Mat4::from(rig.skel.bind_world[1]).inverse()],
            vec![rig.nodes[1]],
        );

        let same_frame_retire_and_build =
            |world: &mut World, prev_spec: Option<&SoftBodyRigSpec>| -> SoftBodyRigSpec {
                type RebuildParams = (
                    Commands<'static, 'static>,
                    Query<'static, 'static, &'static OriginalSkinSnapshot>,
                    ResMut<'static, Assets<Mesh>>,
                    ResMut<'static, Assets<SkinnedMeshInverseBindposes>>,
                    Query<'static, 'static, &'static LiveSkeleton>,
                    Query<'static, 'static, (&'static Mesh3d, &'static SkinnedMesh)>,
                );
                let mut state = SystemState::<RebuildParams>::new(world);
                let (mut commands, snapshots, mut meshes, mut binds, live_q, skin_q) =
                    state.get_mut(world).unwrap();
                if let Some(prev) = prev_spec {
                    restore_and_retire_rig(&mut commands, root, prev, &snapshots);
                }
                let live = live_q.get(root).unwrap();
                let (cur_mesh, cur_skinned) = skin_q.get(shape_ent).unwrap();
                let snap = snapshots.get(shape_ent).ok();
                let new_spec = build_actor_soft_body_rig(
                    &PartialSkinFallbackRules::default(),
                    &mut commands,
                    root,
                    &rig,
                    live,
                    &[(shape_ent, &shape, cur_mesh, cur_skinned, snap)],
                    &mut meshes,
                    &mut binds,
                    true,
                    false,
                    false,
                    false,
                    true,
                    false,
                    false,
                    0.0,
                    FitFallback::default(),
                )
                .expect("expected rig spec");
                commands.entity(root).insert(new_spec.clone());
                state.apply(world);
                world.flush();
                new_spec
            };

        let assert_active_invariants = |world: &World, spec: &SoftBodyRigSpec| {
            let snap = world
                .get::<OriginalSkinSnapshot>(shape_ent)
                .expect("OriginalSkinSnapshot must remain present after flush");
            assert_eq!(snap.mesh.0, orig_mesh.0);
            assert_eq!(snap.skinned.inverse_bindposes, orig_skinned.inverse_bindposes);
            assert_eq!(snap.skinned.joints, orig_skinned.joints);
            let cur_skin = world.get::<SkinnedMesh>(shape_ent).unwrap();
            let binds = world
                .resource::<Assets<SkinnedMeshInverseBindposes>>()
                .get(&cur_skin.inverse_bindposes)
                .expect("inverse_bindposes asset must exist");
            assert_eq!(cur_skin.joints.len(), binds.len());
            for &j in &cur_skin.joints {
                assert!(world.get_entity(j).is_ok(), "joint entity {j:?} must exist");
            }
            assert_eq!(spec.modified_shapes, vec![shape_ent]);
        };

        // 1. Initial build -> flush.
        let spec1 = same_frame_retire_and_build(&mut world, None);
        assert_active_invariants(&world, &spec1);

        // 2. Same-frame retire + rebuild (e.g., config change) -> flush.
        let spec2 = same_frame_retire_and_build(&mut world, Some(&spec1));
        assert_active_invariants(&world, &spec2);

        // 3. Second same-frame retire + rebuild -> flush.
        let spec3 = same_frame_retire_and_build(&mut world, Some(&spec2));
        assert_active_invariants(&world, &spec3);

        // 4. Final retire (feature disabled) -> flush.
        let holder = spec3.synthetic_holder.expect("holder spawned");
        let owned = spec3.owned_synthetic_entities.clone();
        retire_with_query(&mut world, root, &spec3);

        assert_eq!(world.get::<Mesh3d>(shape_ent).unwrap().0, orig_mesh.0);
        let restored = world.get::<SkinnedMesh>(shape_ent).unwrap();
        assert_eq!(restored.inverse_bindposes, orig_skinned.inverse_bindposes);
        assert_eq!(restored.joints, orig_skinned.joints);
        assert!(world.get::<OriginalSkinSnapshot>(shape_ent).is_none());
        assert!(world.get::<SoftBodyRigSpec>(root).is_none());
        assert!(world.get_entity(holder).is_err());
        for e in owned {
            assert!(world.get_entity(e).is_err(), "leaked synthetic entity {e:?}");
        }
        assert_eq!(
            world.get::<LiveSkeleton>(root).unwrap().bones().count(),
            base_bone_count
        );
    }

    #[test]
    fn auto_primary_fallback_weights_unweighted_clothing_and_skips_rigid_armor() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
            ("soft_primary.L", Some(2), Transform::from_xyz(-4.5, 6.5, 3.5)),
            ("soft_primary.R", Some(2), Transform::from_xyz(4.5, 6.5, 3.5)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let cloth_shape = make_skinned_limb(
            vec![
                [-4.5, 7.5, 93.5], // front left chest (slightly forward of bone center)
                [4.5, 7.5, 93.5],  // front right chest
                [0.0, -6.0, 93.5], // back (untouched)
                [-16.0, 6.5, 93.5], // shoulder/arm far outside lateral gate (untouched)
            ],
            vec![[0, 0, 0, 0]; 4],
            vec![[1.0, 0.0, 0.0, 0.0]; 4],
            vec!["Bip01 Spine2"],
            false,
        );
        let (cloth_ent, orig_mesh, orig_skinned) = spawn_shape_entity(
            &mut world,
            &cloth_shape,
            vec![Mat4::from(rig.skel.bind_world[2]).inverse()],
            vec![rig.nodes[2]],
        );

        let run_build = |world: &mut World,
                         ent: Entity,
                         shape: &LimbShape,
                         mesh: &Mesh3d,
                         skinned: &SkinnedMesh,
                         rigid: bool| {
            world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
                world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                    let mut queue = CommandQueue::default();
                    let res = {
                        let mut commands = Commands::new(&mut queue, world);
                        let live = world.get::<LiveSkeleton>(root).unwrap();
                        build_actor_soft_body_rig(
                            &PartialSkinFallbackRules::default(),
                            &mut commands,
                            root,
                            &rig,
                            live,
                            &[(ent, shape, mesh, skinned, None)],
                            &mut meshes,
                            &mut binds,
                            true,
                            false,
                            rigid,
                            true,
                            false,
                            false,
                            false,
                            0.5,
                            FitFallback::default(),
                        )
                    };
                    queue.apply(world);
                    res.expect("expected rig spec")
                })
            })
        };

        // 1. Non-rigid clothing without native primary weights gets soft_primary.L/R AND front_tip.L/R
        //    weights strictly on front-chest vertices.
        let cloth_spec = run_build(&mut world, cloth_ent, &cloth_shape, &orig_mesh, &orig_skinned, false);
        assert!(cloth_spec.primary_front_l.is_some() && cloth_spec.primary_front_r.is_some());
        let new_mesh_h = world.get::<Mesh3d>(cloth_ent).unwrap().0.clone();
        assert_ne!(new_mesh_h, orig_mesh.0);
        let new_mesh = world.resource::<Assets<Mesh>>().get(&new_mesh_h).unwrap();
        let new_skinned = world.get::<SkinnedMesh>(cloth_ent).unwrap();
        let (cj, cw) = mesh_skin_weights(new_mesh).unwrap();
        let slot_of = |ent: Entity| {
            new_skinned
                .joints
                .iter()
                .position(|&e| e == ent)
                .map(|i| i as u16)
        };
        let bl_slot = slot_of(rig.nodes[3]).expect("soft_primary.L injected");
        let br_slot = slot_of(rig.nodes[4]).expect("soft_primary.R injected");
        let fl_slot = slot_of(cloth_spec.primary_front_l.unwrap()).expect("front_tip.L injected");
        let fr_slot = slot_of(cloth_spec.primary_front_r.unwrap()).expect("front_tip.R injected");

        assert!(weight_of_joint(&cj[0], &cw[0], bl_slot) > 0.1);
        assert!(weight_of_joint(&cj[0], &cw[0], fl_slot) > 0.0);
        assert!(weight_of_joint(&cj[1], &cw[1], br_slot) > 0.1);
        assert!(weight_of_joint(&cj[1], &cw[1], fr_slot) > 0.0);
        assert!((cw[0].iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert!((cw[1].iter().sum::<f32>() - 1.0).abs() < 1e-5);
        // Back and shoulder vertices stay purely on Bip01 Spine2 (slot 0).
        assert_eq!(cw[2], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(cw[3], [1.0, 0.0, 0.0, 0.0]);

        // 2. Rigid armor skips auto-primary fallback completely.
        let (armor_ent, armor_mesh, armor_skinned) = spawn_shape_entity(
            &mut world,
            &cloth_shape,
            vec![Mat4::from(rig.skel.bind_world[2]).inverse()],
            vec![rig.nodes[2]],
        );
        let armor_spec = run_build(&mut world, armor_ent, &cloth_shape, &armor_mesh, &armor_skinned, true);
        assert!(armor_spec.modified_shapes.is_empty());
        assert_eq!(world.get::<Mesh3d>(armor_ent).unwrap().0, armor_mesh.0);

        // 3. Existing native primary weights are preserved rather than overwritten by fallback.
        let native_shape = make_skinned_limb(
            vec![
                [-4.5, 6.5, 93.5], // native weight 0.30 on soft_primary.L
                [4.5, 6.5, 93.5],  // un-weighted front chest vertex on same shape
            ],
            vec![[1, 0, 0, 0], [0, 0, 0, 0]],
            vec![[0.30, 0.70, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]],
            vec!["Bip01 Spine2", "soft_primary.L", "soft_primary.R"],
            false,
        );
        let (nat_ent, nat_mesh, nat_skinned) = spawn_shape_entity(
            &mut world,
            &native_shape,
            vec![
                Mat4::from(rig.skel.bind_world[2]).inverse(),
                Mat4::from(rig.skel.bind_world[3]).inverse(),
                Mat4::from(rig.skel.bind_world[4]).inverse(),
            ],
            vec![rig.nodes[2], rig.nodes[3], rig.nodes[4]],
        );
        let nat_spec = run_build(&mut world, nat_ent, &native_shape, &nat_mesh, &nat_skinned, false);
        assert!(nat_spec.modified_shapes.is_empty());
        assert_eq!(world.get::<Mesh3d>(nat_ent).unwrap().0, nat_mesh.0);
    }

    #[test]
    fn fallback_sphere_uses_skeleton_primary_bone_center_when_unmeasured() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let bone_l = Vec3::new(-3.2, 8.1, 1.7);
        let bone_r = Vec3::new(3.4, 8.3, 1.9);
        let skel = make_skel(&[
            ("Bip01", None, Transform::IDENTITY),
            ("Bip01 Pelvis", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Bip01 Spine2", Some(1), Transform::from_xyz(0.0, 0.0, 30.0)),
            ("soft_primary.L", Some(2), Transform::from_translation(bone_l)),
            ("soft_primary.R", Some(2), Transform::from_translation(bone_r)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let fit = FitFallback {
            fit_to_body: 1.0,
            primary_size: 4.5,
            primary_forward: 0.75,
            primary_down: 0.5,
            primary_inward: 0.25,
        };
        let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &PartialSkinFallbackRules::default(),
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        true,
                        false,
                        false,
                        false,
                        0.0,
                        fit,
                    )
                };
                queue.apply(world);
                res.expect("expected rig spec")
            })
        });

        assert!(!spec.fit_l.measured && !spec.fit_r.measured);
        let expected_l = bone_l + Vec3::new(fit.primary_inward, fit.primary_forward, -fit.primary_down);
        let expected_r =
            bone_r + Vec3::new(-fit.primary_inward, fit.primary_forward, -fit.primary_down);
        assert!(
            (spec.fit_l.local_center - expected_l).length() < 1e-4,
            "fit_l {:?} != expected {:?}",
            spec.fit_l.local_center,
            expected_l
        );
        assert!(
            (spec.fit_r.local_center - expected_r).length() < 1e-4,
            "fit_r {:?} != expected {:?}",
            spec.fit_r.local_center,
            expected_r
        );
    }

    #[test]
    fn torso_pelvis_band_excludes_outstretched_tpose_arm_vertices() {
        let pelvis_world = Affine3A::from_translation(Vec3::new(0.0, 0.0, 60.0));
        let spine2_world = Affine3A::from_translation(Vec3::new(0.0, 0.0, 90.0));
        let spine2_inv = safe_affine_inverse(spine2_world);
        let pelvis_inv = safe_affine_inverse(pelvis_world);
        let (right_s, fwd_s, up_s) = local_character_axes(spine2_inv);
        let (right_p, fwd_p, up_p) = local_character_axes(pelvis_inv);
        let frame = TorsoPelvisFrame {
            has_spine2: true,
            has_pelvis: true,
            spine2_inv,
            pelvis_inv,
            right_s,
            fwd_s,
            up_s,
            right_p,
            fwd_p,
            up_p,
        };

        // Torso and pelvis vertices pass.
        assert!(is_in_torso_pelvis_band(Vec3::new(0.0, 4.0, 94.0), &frame));
        assert!(is_in_torso_pelvis_band(Vec3::new(-6.0, -5.0, 58.0), &frame));
        assert!(is_in_torso_pelvis_band(Vec3::new(14.0, 0.0, 95.0), &frame));

        // Outstretched T-pose arm/hand vertices at shoulder height are excluded.
        assert!(!is_in_torso_pelvis_band(Vec3::new(-28.0, 0.0, 95.0), &frame));
        assert!(!is_in_torso_pelvis_band(Vec3::new(28.0, 0.0, 95.0), &frame));
        assert!(!is_in_torso_pelvis_band(Vec3::new(28.0, 0.0, 60.0), &frame));
        // Far forward/back vertices are excluded.
        assert!(!is_in_torso_pelvis_band(Vec3::new(0.0, 20.0, 90.0), &frame));
        // Vertices outside vertical band are still excluded.
        assert!(!is_in_torso_pelvis_band(Vec3::new(0.0, 0.0, 120.0), &frame));
        assert!(!is_in_torso_pelvis_band(Vec3::new(0.0, 0.0, 40.0), &frame));
    }

    #[test]
    fn primary_only_rig_builds_when_secondary_parent_is_absent() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let rules = PartialSkinFallbackRules {
            primary: ChannelBoneRules {
                left_bones: vec!["Wing.L".into()],
                right_bones: vec!["Wing.R".into()],
                parent_bone: "UpperFrame".into(),
                fallback_substrings: Vec::new(),
            },
            secondary: ChannelBoneRules {
                left_bones: vec!["Tail.L".into()],
                right_bones: vec!["Tail.R".into()],
                parent_bone: "MissingLowerFrame".into(),
                fallback_substrings: Vec::new(),
            },
        };
        let skel = make_skel(&[
            ("Root", None, Transform::IDENTITY),
            ("UpperFrame", Some(0), Transform::from_xyz(0.0, 0.0, 90.0)),
            ("Wing.L", Some(1), Transform::from_xyz(-4.0, 6.0, 2.0)),
            ("Wing.R", Some(1), Transform::from_xyz(4.0, 6.0, 2.0)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &rules,
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        true,
                        false,
                        false,
                        false,
                        0.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });

        let spec = spec.expect("primary-only rig should build without secondary parent");
        assert_eq!(spec.spine2, Some(rig.nodes[1]));
        assert_eq!(spec.pelvis, None);
        assert_eq!(spec.primary_l, Some(rig.nodes[2]));
        assert_eq!(spec.primary_r, Some(rig.nodes[3]));
        assert!(spec.has_native_primary_bones);
        assert_eq!(spec.secondary_l, None);
        assert_eq!(spec.secondary_r, None);
    }

    #[test]
    fn secondary_only_rig_builds_when_primary_parent_is_absent() {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let rules = PartialSkinFallbackRules {
            primary: ChannelBoneRules {
                left_bones: vec!["Wing.L".into()],
                right_bones: vec!["Wing.R".into()],
                parent_bone: "MissingUpperFrame".into(),
                fallback_substrings: Vec::new(),
            },
            secondary: ChannelBoneRules {
                left_bones: vec!["Tail.L".into()],
                right_bones: vec!["Tail.R".into()],
                parent_bone: "LowerFrame".into(),
                fallback_substrings: Vec::new(),
            },
        };
        let skel = make_skel(&[
            ("Root", None, Transform::IDENTITY),
            ("LowerFrame", Some(0), Transform::from_xyz(0.0, 0.0, 60.0)),
            ("Tail.L", Some(1), Transform::from_xyz(-4.5, -5.0, -1.5)),
            ("Tail.R", Some(1), Transform::from_xyz(4.5, -5.0, -1.5)),
        ]);
        let (root, rig) = spawn_test_actor(&mut world, skel);

        let spec = world.resource_scope::<Assets<Mesh>, _>(|world, mut meshes| {
            world.resource_scope::<Assets<SkinnedMeshInverseBindposes>, _>(|world, mut binds| {
                let mut queue = CommandQueue::default();
                let res = {
                    let mut commands = Commands::new(&mut queue, world);
                    let live = world.get::<LiveSkeleton>(root).unwrap();
                    build_actor_soft_body_rig(
                        &rules,
                        &mut commands,
                        root,
                        &rig,
                        live,
                        &[],
                        &mut meshes,
                        &mut binds,
                        true,
                        false,
                        false,
                        false,
                        true,
                        false,
                        false,
                        0.0,
                        FitFallback::default(),
                    )
                };
                queue.apply(world);
                res
            })
        });

        let spec = spec.expect("secondary-only rig should build without primary parent");
        assert_eq!(spec.spine2, None);
        assert_eq!(spec.pelvis, Some(rig.nodes[1]));
        assert_eq!(spec.primary_l, None);
        assert_eq!(spec.primary_r, None);
        assert_eq!(spec.secondary_l, Some(rig.nodes[2]));
        assert_eq!(spec.secondary_r, Some(rig.nodes[3]));
    }
}
