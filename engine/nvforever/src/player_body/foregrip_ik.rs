//! First-person left support arm two-bone IK for weapon-local foregrip attachments
//! (`fnv_codemod::phase5::Loadout::grip`).
//!
//! Runs inside [`super::pose_rig_with`] after clips, pitch, true iron sights / 3D lens
//! alignment, and viewmodel sway have posed the skeleton and before `Animator::apply`
//! writes transforms to ECS, so the support hand tracks the moving weapon without
//! disturbing the firing hand (`Bip01 R *`) or `Weapon` node [design].

use super::{
    blocks, Frame, IdleSlot, Rig, View, WeaponPhase, TAG_EQUIP, TAG_FURNITURE, TAG_PIPBOY,
    TAG_RELOAD, TAG_SPECIAL,
};
use bevy::math::Affine3A;
use bevy::prelude::*;
use nvf_assets::actor::PreparedSkeleton;
use nvf_assets::anim_blend::Animator;
use nvf_assets::anim_play::Clip;
use std::sync::Arc;

const LEFT_UPPER_ARM: &str = "Bip01 L UpperArm";
const LEFT_FOREARM: &str = "Bip01 L Forearm";
const LEFT_HAND: &str = "Bip01 L Hand";

/// Foregrip hand target in the first-person weapon NIF local frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ForegripTarget {
    pub pos: Vec3,
}

impl ForegripTarget {
    /// Convert a `phase5::Attachment` in weapon NIF local space into a validated target.
    pub(super) fn from_attachment(
        att: nvf_codemods::codemod_p2a::fnv_codemod::phase5::Attachment,
    ) -> Option<Self> {
        let pos = Vec3::from_array(att.pos);
        (pos.is_finite() && pos.length_squared() <= 1e8).then_some(Self { pos })
    }
}

fn is_ancestor(skel: &PreparedSkeleton, ancestor: usize, mut node: usize) -> bool {
    for _ in 0..256 {
        let Some(parent) = skel.parents.get(node).copied().flatten() else {
            return false;
        };
        if parent == ancestor {
            return true;
        }
        node = parent;
    }
    false
}

fn safe_rotation_arc(from: Vec3, to: Vec3, fallback_axis: Vec3) -> Quat {
    if from.length_squared() <= 1e-8 || to.length_squared() <= 1e-8 {
        return Quat::IDENTITY;
    }
    if from.dot(to) < -0.9999 {
        let axis = fallback_axis
            .try_normalize()
            .unwrap_or_else(|| from.any_orthonormal_vector());
        Quat::from_axis_angle(axis, std::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(from, to)
    }
}

/// Compute the active blend weight (`0.0..=1.0`) for first-person foregrip IK.
///
/// Returns `0.0` (skipping IK so the clips' posed locals stay intact) when not in first
/// person, when no weapon model is drawn in hand, during melee blocks / land-mine grips,
/// while a special idle, Pip-Boy, or script sequence is active, or while a reload/equip
/// layer owns the arms; fades smoothly as blocking layers blend out.
pub(super) fn ik_weight(
    rig: &Rig,
    f: &Frame,
    special: &IdleSlot<Arc<Clip>>,
    sequences: &[crate::script_sequences::Sample],
    pipboy: Option<f32>,
    target: Option<ForegripTarget>,
) -> f32 {
    if rig.view != View::First || target.is_none() || rig.weapon_model.is_none() {
        return 0.0;
    }
    if !f.hands.in_hand || f.hands.phase != WeaponPhase::Drawn {
        return 0.0;
    }
    if f.prefix == "1lm" || (f.aiming && blocks(f.prefix)) {
        return 0.0;
    }
    if special.covers()
        || special.shown().next().is_some()
        || pipboy.is_some()
        || sequences
            .iter()
            .any(|s| s.request.stopped.is_none() && s.weight > 0.0)
    {
        return 0.0;
    }
    let mut block_ease = 0.0f32;
    for layer in &rig.animator.layers {
        if matches!(
            layer.tag,
            TAG_RELOAD | TAG_EQUIP | TAG_PIPBOY | TAG_FURNITURE
        ) {
            block_ease = block_ease.max(layer.ease);
        } else if layer.tag >= TAG_SPECIAL {
            block_ease = block_ease.max((layer.weight * layer.shown_ease()).clamp(0.0, 1.0));
        }
    }
    (1.0 - block_ease).clamp(0.0, 1.0)
}

/// Apply two-bone IK to the first-person left support arm (`Bip01 L UpperArm` ->
/// `Bip01 L Forearm` -> `Bip01 L Hand`) so the left hand meets `target` in weapon NIF
/// local space without modifying `Weapon` or the right firing arm.
pub(super) fn apply(
    rig: &mut Rig,
    f: &Frame,
    special: &IdleSlot<Arc<Clip>>,
    sequences: &[crate::script_sequences::Sample],
    pipboy: Option<f32>,
    target: Option<ForegripTarget>,
) {
    let weight = ik_weight(rig, f, special, sequences, pipboy, target);
    if weight <= 1e-4 {
        return;
    }
    let Some(target) = target.filter(|t| t.pos.is_finite()) else {
        return;
    };
    let Some(weapon_in_rig) = rig.weapon_node_at(Transform::IDENTITY, &[]) else {
        return;
    };
    let target_rig = weapon_in_rig.transform_point3(target.pos);
    if !target_rig.is_finite() {
        return;
    }

    let (Some(weapon_parent), Some(weapon_node)) = (rig.weapon_parent, rig.weapon_node) else {
        return;
    };
    let skel = &rig.animator.skel;
    let (Some(&upper), Some(&fore), Some(&hand)) = (
        skel.by_name.get(LEFT_UPPER_ARM),
        skel.by_name.get(LEFT_FOREARM),
        skel.by_name.get(LEFT_HAND),
    ) else {
        return;
    };
    if !is_ancestor(skel, upper, fore) || !is_ancestor(skel, fore, hand) {
        return;
    }
    // Never disturb the firing hand / weapon chain even on a non-standard skeleton.
    if upper == weapon_parent
        || upper == weapon_node
        || is_ancestor(skel, upper, weapon_parent)
        || is_ancestor(skel, upper, weapon_node)
    {
        return;
    }

    let looking_rot = rig
        .looking
        .or(rig.translate)
        .map_or(Quat::IDENTITY, |b| {
            rig.animator.model_space(b).to_scale_rotation_translation().1
        });
    solve_left_arm(&mut rig.animator, upper, fore, hand, target_rig, looking_rot, weight);
}

fn solve_left_arm(
    a: &mut Animator,
    upper: usize,
    fore: usize,
    hand: usize,
    target_rig: Vec3,
    looking_rot: Quat,
    weight: f32,
) {
    let m_upper_parent = a.skel.parents[upper].map_or(Affine3A::IDENTITY, |p| a.model_space(p));
    let m_upper = m_upper_parent * super::affine(a.locals[upper]);
    let m_fore = a.model_space(fore);
    let m_hand = a.model_space(hand);

    let p_upper = Vec3::from(m_upper.translation);
    let p_fore = Vec3::from(m_fore.translation);
    let p_hand = Vec3::from(m_hand.translation);
    let l1 = (p_fore - p_upper).length();
    let l2 = (p_hand - p_fore).length();
    if !l1.is_finite() || !l2.is_finite() || l1 <= 1e-4 || l2 <= 1e-4 {
        return;
    }

    let dir = (target_rig - p_upper).normalize_or(Vec3::Y);
    let anat_dir = (looking_rot * Vec3::new(-0.75, -0.25, -1.0))
        .normalize_or(Vec3::new(-0.75, -0.25, -1.0).normalize());
    let anat_perp = (anat_dir - dir * anat_dir.dot(dir)).normalize_or_zero();
    let anim_elbow = p_fore - p_upper;
    let anim_perp = anim_elbow - dir * anim_elbow.dot(dir);
    let bend_dir = if anim_perp.length_squared() > 1e-4 * l1 * l1 {
        let anim_n = anim_perp.normalize();
        if anat_perp.length_squared() > 0.5 && anim_n.dot(anat_perp) > -0.25 {
            (anim_n * 0.75 + anat_perp * 0.25).normalize_or(anim_n)
        } else if anat_perp.length_squared() > 0.5 {
            anat_perp
        } else {
            anim_n
        }
    } else if anat_perp.length_squared() > 0.5 {
        anat_perp
    } else {
        dir.any_orthonormal_vector()
    };
    let pole = p_upper + bend_dir * (l1 + l2);
    let bend_normal = dir
        .cross(bend_dir)
        .try_normalize().unwrap_or_else(|| dir.any_orthonormal_vector());

    let (new_fore, new_hand) =
        crate::codemod_anim_ik::solve_two_bone_ik(p_upper, p_fore, p_hand, target_rig, Some(pole));

    let orig_upper_local = a.locals[upper].rotation;
    let orig_fore_local = a.locals[fore].rotation;

    let old_u = (p_fore - p_upper).normalize_or_zero();
    let new_u = (new_fore - p_upper).normalize_or_zero();
    let delta_upper = safe_rotation_arc(old_u, new_u, bend_normal);
    let r_upper_parent = m_upper_parent.to_scale_rotation_translation().1;
    let r_upper = m_upper.to_scale_rotation_translation().1;
    let target_upper_local = (r_upper_parent.inverse() * delta_upper * r_upper).normalize();
    if !target_upper_local.is_finite() {
        return;
    }

    // Temporarily pose `upper` at full IK so `model_space` accounts for any intermediate
    // twist bones (e.g. `Bip01 L ForeTwist`) before solving `fore`.
    a.locals[upper].rotation = target_upper_local;

    let m_fore_parent_2 = a.skel.parents[fore].map_or(Affine3A::IDENTITY, |p| a.model_space(p));
    let m_fore_2 = m_fore_parent_2 * super::affine(a.locals[fore]);
    let m_hand_2 = a.model_space(hand);
    let p_fore_2 = Vec3::from(m_fore_2.translation);
    let p_hand_2 = Vec3::from(m_hand_2.translation);

    let old_f = (p_hand_2 - p_fore_2).normalize_or_zero();
    let new_f = (new_hand - p_fore_2).normalize_or_zero();
    let delta_fore = safe_rotation_arc(old_f, new_f, bend_normal);
    let r_fore_parent_2 = m_fore_parent_2.to_scale_rotation_translation().1;
    let r_fore_2 = m_fore_2.to_scale_rotation_translation().1;
    let target_fore_local = (r_fore_parent_2.inverse() * delta_fore * r_fore_2).normalize();
    if !target_fore_local.is_finite() {
        a.locals[upper].rotation = orig_upper_local;
        return;
    }

    a.locals[upper].rotation = orig_upper_local.slerp(target_upper_local, weight).normalize();
    a.locals[fore].rotation = orig_fore_local.slerp(target_fore_local, weight).normalize();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player_body::{SightsLine, View};
    use fnv_actor::idle_play::{IdleKeys, IdlePlay};
    use fnv_actor::player_clips::{Stance, WeaponHands, UNARMED};
    use fnv_game::idles::IdleSource;
    use nvf_assets::anim_blend::Mode;
    use fnv_nif::anim::{Channel, TransformTrack};
    use std::collections::HashMap;

    fn test_frame() -> Frame {
        Frame {
            inertia: false,
            pipboy_manual: false,
            crouch_jump: false,
            aim_fade: None,
            stance_fade: None,
            move_fade: None,
            land_stretch: None,
            hands_pace: None,
            equip_at: None,
            dt: 1.0 / 60.0,
            aim_dt: 1.0 / 60.0,
            aim_cut: false,
            stance: Stance::Stand,
            dirs: None,
            mirror_left: false,
            fast: false,
            female: false,
            limping: false,
            toddler: false,
            prefix: "2ha",
            grip: None,
            drawn: Some("2ha"),
            hands: WeaponHands {
                in_hand: true,
                phase: WeaponPhase::Drawn,
                time: 0.0,
            },
            airborne: 0.0,
            landing: false,
            turn_rate: 0.0,
            pitch: 0.0,
            upright: false,
            aiming: false,
            speed: 0.0,
            sprint_share: 0.0,
            attack: None,
            reload: None,
            jam: None,
            jam_now: false,
            attack_now: false,
            reload_now: false,
            reload_round_now: false,
            reload_rate: 1.0,
            attack_rate: 1.0,
            equip_rate: 1.0,
            spin_now: false,
            wind_now: false,
            throw_held: false,
            attack_held: false,
        }
    }

    fn first_person_rig(with_foretwist: bool) -> (Rig, usize, usize, usize, usize, usize) {
        let mut names = vec![
            "Scene Root",
            "Bip01 Looking",
            "Bip01 Translate",
            "Bip01 L Clavicle",
            LEFT_UPPER_ARM,
            LEFT_FOREARM,
        ];
        let mut parents = vec![None, Some(0), Some(1), Some(2), Some(3), Some(4)];
        let mut locals = vec![
            Transform::IDENTITY,
            Transform::from_xyz(0.0, 0.0, 118.0),
            Transform::from_xyz(0.0, 0.0, -118.0),
            Transform::from_xyz(-8.0, 0.0, 110.0),
            Transform::from_xyz(-6.0, 0.0, 0.0),
            Transform::from_xyz(0.0, 18.0, -4.0),
        ];
        let hand_parent = if with_foretwist {
            names.push("Bip01 L ForeTwist");
            parents.push(Some(5));
            locals.push(Transform::from_rotation(Quat::from_rotation_y(0.35)));
            6
        } else {
            5
        };
        let hand_idx = names.len();
        names.push(LEFT_HAND);
        parents.push(Some(hand_parent));
        locals.push(Transform::from_xyz(0.0, 17.0, 0.0));

        let r_hand_idx = names.len();
        names.push("Bip01 R Hand");
        parents.push(Some(2));
        locals.push(Transform::from_xyz(8.0, 16.0, 102.0));

        let weapon_idx = names.len();
        names.push("Weapon");
        parents.push(Some(r_hand_idx));
        locals.push(Transform::from_xyz(0.0, 4.0, 2.0) * Transform::from_rotation(Quat::from_rotation_z(0.15)));

        let by_name: HashMap<String, usize> = names
            .iter()
            .enumerate()
            .map(|(i, n)| ((*n).to_string(), i))
            .collect();
        let skel = Arc::new(PreparedSkeleton {
            names: names.iter().map(|n| Some((*n).to_string())).collect(),
            parents,
            locals,
            by_name,
            ..Default::default()
        });
        let nodes = vec![Entity::PLACEHOLDER; names.len()];
        let rig = Rig {
            view: View::First,
            root: Entity::PLACEHOLDER,
            lens: None,
            folder: String::new(),
            skeleton: String::new(),
            animator: Animator::new(skel, nodes, None),
            clips: HashMap::new(),
            clip_info_by_path: HashMap::new(),
            variants: HashMap::new(),
            overrides: super::super::Overrides::default(),
            script: super::super::RigScript::default(),
            power_armor: false,
            active_clip: None,
            pipboy_clip: None,
            head: None,
            eye_local: Vec3::ZERO,
            looking: Some(1),
            camera: None,
            script_turn: None,
            clip_turn: None,
            posed_root: None,
            script_used: None,
            translate: Some(2),
            weapon_node: Some(weapon_idx),
            weapon_parent: Some(r_hand_idx),
            holstered_weapon: None,
            furniture_logged: None,
            idle_weapon_logged: None,
            idle_share_logged: None,
            attached: None,
            weapon_model: Some(Entity::from_bits(99)),
            weapon_hidden: false,
            weapon_emitter: None,
            weapon_materials: None,
            weapon_parts: Vec::new(),
            idle_logged: false,
            crouch_kept: false,
            sights_turned: None,
            muzzle: None,
            muzzle_entity: None,
            casing: None,
            casing_entity: None,
            sighting: None,
            sighting_entity: None,
            sighting2: None,
            sighting2_entity: None,
            scope_eye: None,
            use_lens: false,
            no_first_person_is: false,
            behind_scope: false,
            sight_relief: None,
            sights_line: SightsLine::default(),
            drawn: Vec::new(),
            spawned_forms: Vec::new(),
            shown: None,
            seen: None,
            furniture: None,
            furniture_over: None,
            since_attack: f32::INFINITY,
            attack_loop: None,
            wound_up: None,
            wound_hit: None,
            began: None,
            attack_eject: None,
            ejected: false,
            carry: None,
        };
        (rig, 4, 5, hand_idx, r_hand_idx, weapon_idx)
    }

    fn dummy_clip(name: &str) -> Arc<Clip> {
        Arc::new(Clip {
            name: name.into(),
            start: 0.0,
            stop: 1.0,
            frequency: 1.0,
            cycle_type: 2,
            tracks: vec![(
                LEFT_UPPER_ARM.into(),
                Arc::new(TransformTrack {
                    translation: Channel::Static(None),
                    rotation: Channel::Static(None),
                    euler: None,
                    scale: Channel::Static(None),
                    per_cycle: None,
                }),
            )],
            priorities: vec![50],
            skipped: 0,
            accum_root: None,
            text_keys: Vec::new(),
            visibility: Vec::new(),
            emitters: Vec::new(),
            materials: Vec::new(),
            free: Vec::new(),
            head_track: None,
            free_visibility: Vec::new(),
            lights: Vec::new(),
        })
    }

    #[test]
    fn foregrip_ik_places_left_hand_at_weapon_local_target_and_leaves_firing_hand_undisturbed() {
        for with_foretwist in [false, true] {
            let (mut rig, upper, fore, hand, r_hand, weapon) = first_person_rig(with_foretwist);
            // Simulate pitch + sights/sway transform on Looking and Translate before IK.
            rig.animator.locals[1].rotation = Quat::from_rotation_x(0.22);
            rig.animator.locals[2].translation += Vec3::new(-1.5, 2.0, 1.0);
            rig.animator.locals[2].rotation = Quat::from_rotation_z(-0.08);

            let before_r_hand = rig.animator.model_space(r_hand);
            let before_weapon = rig.animator.model_space(weapon);
            let before_l1 = (Vec3::from(rig.animator.model_space(fore).translation)
                - Vec3::from(rig.animator.model_space(upper).translation))
                .length();
            let before_l2 = (Vec3::from(rig.animator.model_space(hand).translation)
                - Vec3::from(rig.animator.model_space(fore).translation))
                .length();

            let grip_local = Vec3::new(0.5, 5.0, -2.5);
            let expected_world = rig
                .weapon_node_at(Transform::IDENTITY, &[])
                .unwrap()
                .transform_point3(grip_local);
            let f = test_frame();
            let special = IdleSlot::default();
            apply(
                &mut rig,
                &f,
                &special,
                &[],
                None,
                Some(ForegripTarget { pos: grip_local }),
            );

            let solved_hand = Vec3::from(rig.animator.model_space(hand).translation);
            let solved_fore = Vec3::from(rig.animator.model_space(fore).translation);
            let solved_upper = Vec3::from(rig.animator.model_space(upper).translation);
            assert!(
                (solved_hand - expected_world).length() < 1e-3,
                "left hand must reach weapon-local foregrip target (twist={with_foretwist}): got {solved_hand:?}, want {expected_world:?}"
            );
            assert!(((solved_fore - solved_upper).length() - before_l1).abs() < 1e-3);
            assert!(((solved_hand - solved_fore).length() - before_l2).abs() < 1e-3);
            assert_eq!(rig.animator.model_space(r_hand), before_r_hand);
            assert_eq!(rig.animator.model_space(weapon), before_weapon);

            // The more distant socket exceeds this skeleton's reach. The hand
            // should point at it at full extension without stretching either bone.
            let far = ForegripTarget { pos: Vec3::new(0.5, 8.0, -2.5) };
            let far_world = rig.weapon_node_at(Transform::IDENTITY, &[]).unwrap()
                .transform_point3(far.pos);
            let reach = before_l1 + before_l2;
            assert!(solved_upper.distance(far_world) > reach);
            apply(&mut rig, &f, &special, &[], None, Some(far));
            let wrist = Vec3::from(rig.animator.model_space(hand).translation);
            let elbow = Vec3::from(rig.animator.model_space(fore).translation);
            let extended = solved_upper + (far_world - solved_upper).normalize() * reach;
            assert!(wrist.distance(extended) < 1e-3);
            assert!((elbow.distance(solved_upper) - before_l1).abs() < 1e-3);
            assert!((wrist.distance(elbow) - before_l2).abs() < 1e-3);
            assert_eq!(rig.animator.model_space(r_hand), before_r_hand);
            assert_eq!(rig.animator.model_space(weapon), before_weapon);
        }
    }

    #[test]
    fn foregrip_ik_clamps_unreachable_target_without_nan() {
        let (mut rig, upper, fore, hand, _, _) = first_person_rig(false);
        let f = test_frame();
        let special = IdleSlot::default();
        apply(
            &mut rig,
            &f,
            &special,
            &[],
            None,
            Some(ForegripTarget {
                pos: Vec3::new(0.0, 200.0, 0.0),
            }),
        );
        for b in [upper, fore, hand] {
            let m = rig.animator.model_space(b);
            assert!(Vec3::from(m.translation).is_finite());
            assert!(rig.animator.locals[b].rotation.is_finite());
        }
    }

    #[test]
    fn foregrip_ik_skips_and_restores_on_reload_idle_pipboy_and_removal() {
        let (mut rig, upper, fore, hand, _, _) = first_person_rig(false);
        let f = test_frame();
        let special = IdleSlot::default();
        let grip = Some(ForegripTarget {
            pos: Vec3::new(0.5, 8.0, -2.5),
        });

        rig.animator.pose();
        let animated_hand = Vec3::from(rig.animator.model_space(hand).translation);
        let animated_upper = rig.animator.locals[upper].rotation;
        let animated_fore = rig.animator.locals[fore].rotation;

        // 1. Active foregrip moves the left hand onto the grip.
        apply(&mut rig, &f, &special, &[], None, grip);
        assert!(Vec3::from(rig.animator.model_space(hand).translation).distance(animated_hand) > 1.0);

        // 2. Removal (`grip = None`) after `pose()` restores exact animated pose.
        rig.animator.pose();
        apply(&mut rig, &f, &special, &[], None, None);
        assert_eq!(rig.animator.locals[upper].rotation, animated_upper);
        assert_eq!(rig.animator.locals[fore].rotation, animated_fore);

        // 3. Busy reloading (`TAG_RELOAD` at ease = 1.0) skips IK and restores clip pose.
        let reload_clip = dummy_clip("reload");
        rig.animator.begin();
        let li = rig.animator.restart(&reload_clip, TAG_RELOAD, 1.0, Mode::Once, 0.0);
        rig.animator.layers[li].ease = 1.0;
        rig.animator.end();
        rig.animator.pose();
        apply(&mut rig, &f, &special, &[], None, grip);
        assert_eq!(rig.animator.locals[upper].rotation, animated_upper);
        assert_eq!(rig.animator.locals[fore].rotation, animated_fore);

        // 4. Reload fading out blends smoothly back toward foregrip (`ease = 0.5 -> weight = 0.5`).
        rig.animator.layers[li].ease = 0.5;
        rig.animator.pose();
        apply(&mut rig, &f, &special, &[], None, grip);
        let blended_hand = Vec3::from(rig.animator.model_space(hand).translation);
        assert!(blended_hand.distance(animated_hand) > 0.2);

        // 5. Pip-Boy or special idle or unequipped/third-person skips IK.
        rig.animator.layers.clear();
        rig.animator.pose();
        apply(&mut rig, &f, &special, &[], Some(0.2), grip);
        assert_eq!(rig.animator.locals[upper].rotation, animated_upper);

        let mut covering_idle = IdleSlot::default();
        let keys = IdleKeys::read(0.0, 1.0, &[]);
        covering_idle.start_clip(IdleSource::Script, dummy_clip("idle"), IdlePlay::new(keys, Some(1)));
        rig.animator.pose();
        apply(&mut rig, &f, &covering_idle, &[], None, grip);
        assert_eq!(rig.animator.locals[upper].rotation, animated_upper);

        let mut holstered = test_frame();
        holstered.hands.in_hand = false;
        holstered.hands.phase = WeaponPhase::Holstered;
        holstered.prefix = UNARMED;
        rig.animator.pose();
        apply(&mut rig, &holstered, &special, &[], None, grip);
        assert_eq!(rig.animator.locals[upper].rotation, animated_upper);

        rig.view = View::Third;
        rig.animator.pose();
        apply(&mut rig, &f, &special, &[], None, grip);
        assert_eq!(rig.animator.locals[upper].rotation, animated_upper);
    }
}
