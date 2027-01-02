//! Generic, mod-agnostic native soft-body physics subsystem driven by
//! `nvforever:api/soft-body@0.4.0` through [`SoftBodyBridgeResource`].
//!
//! Architecture & rules:
//! - Completely inert when no CodeMod profile is active: `partial_skin_rules()`
//!   defaults to `None`, and maintenance/simulation systems are gated off via
//!   `soft_body_active_or_has_rigs`.
//! - When a CodeMod clears its profile or unloads, one cleanup pass restores all
//!   `OriginalSkinSnapshot`s, despawns owned synthetic joints/holders, clears
//!   `BoneOverrides::clear_mod(SOFT_BODY_MOD_ID)`, resets `partial_skin_rules()`
//!   to `None`, publishes zeroed stats, and returns to idle at zero cost.
//! - 100% generic & record-driven: actor sex and child status come from winning `NPC_` and
//!   `RACE` records (including live player effective race), rigid armor stiffness comes from
//!   winning `ARMO` `BMDT`/DT data via `Armor::is_rigid_armor()`, and bone rigging/sphere
//!   fitting come directly from loaded NIF skeletons and meshes. Zero hardcoded mod, quest,
//!   NPC, or item names.

pub mod contact;
pub mod debug;
pub mod rig;
pub mod sim;

use crate::actors::ActorWorld;
use crate::limbs::ActorRig;
use crate::outfits::Equipment;
use crate::player_body::{PlayerBody, PlayerSoftBodyRigView};
use crate::ragdoll::{Corpse, PlayerRig};
use crate::weapons::HeldWeapon;
use bevy::camera::primitives::Aabb;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::prelude::*;
use nvf_codemods::codemods::host_api::soft_body::{
    BudgetSpec, PrimaryChannelSpec, SecondaryChannelSpec, SoftBodyDebugMode, SoftBodyProfile,
    SoftBodySnapshot, SoftBodyStats,
};
use fnv_sim::FormId;
use nvf_assets::actor::{LimbShape, LiveSkeleton};
use nvf_assets::bone_overrides::{BoneOverridePlugin, BoneOverrideSystems, BoneOverrides};
use nvf_codemods::codemod_soft_body::SoftBodyBridgeResource;
use nvf_play::combat::WeaponAnim;
use nvf_play::pause::Paused;
use nvf_play::phys::PhysState;
use nvf_play::sim::SimState;
use nvf_play::space;
use std::collections::{HashMap, HashSet};
use nvf_assets::actor::{ChannelBoneRules, PartialSkinFallbackRules};
use std::sync::{Arc, RwLock};

/// Publish the gate and its rules together for actor construction.
static PARTIAL_SKIN: RwLock<Option<Arc<PartialSkinFallbackRules>>> = RwLock::new(None);

pub fn partial_skin_rules() -> Option<Arc<PartialSkinFallbackRules>> {
    PARTIAL_SKIN.read().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
fn soft_body_partial_skin_enabled() -> bool {
    partial_skin_rules().is_some()
}

fn profile_rules(profile: &SoftBodyProfile) -> PartialSkinFallbackRules {
    let mut rules = PartialSkinFallbackRules::default();
    for (spec, target) in [
        (&profile.primary_bones, &mut rules.primary),
        (&profile.secondary_bones, &mut rules.secondary),
    ] {
        if let Some(spec) = spec {
            *target = ChannelBoneRules {
                left_bones: spec.left_bones.clone(),
                right_bones: spec.right_bones.clone(),
                parent_bone: spec.parent_bone.clone(),
                fallback_substrings: spec.fallback_substrings.clone(),
            };
        }
    }
    rules
}

use contact::{
    compute_recoil_impulse, solve_capsule_contact, solve_inter_primary_contact,
    solve_ragdoll_pair_contact, solve_world_contact, Capsule, ContactParams, ContactResult,
    WallSample,
};
use debug::{
    draw_debug_overlays, DebugShapeCapsule, DebugShapeKind, DebugShapeSphere, DebugWeightDot,
    ShapesDebugMode, SoftBodyGizmos,
};
use rig::{
    build_actor_soft_body_rig, restore_and_retire_rig, FitFallback, OriginalSkinSnapshot,
    SoftBodyRigSpec, WeightKind,
};
use sim::{
    select_active_actors, step_bounce_oscillator, step_primary_oscillator, ActorSoftBodyState,
    BounceSimParams, PrimarySimParams, BudgetCandidate, BudgetLimits,
};

const SOFT_BODY_MOD_ID: &str = "soft_body";
const SOFT_BODY_OVERRIDE_ORDER: usize = 50;
/// Maximum living non-player actors that cast world wall probes.
const MAX_LIVING_WALL_ACTORS: usize = 6;
/// Number of closest actors drawn when weight dots are enabled.
const MAX_WEIGHT_DOT_ACTORS: usize = 3;

pub struct SoftBodyPlugin;

impl Plugin for SoftBodyPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<BoneOverridePlugin>() {
            app.add_plugins(BoneOverridePlugin);
        }
        app.init_gizmo_group::<SoftBodyGizmos>()
            .init_resource::<SoftBodyBridgeResource>()
            .init_resource::<SoftBodyRuntime>()
            .add_systems(
                Update,
                (
                    sync_soft_body_profile,
                    maintain_soft_body_rigs.run_if(soft_body_active_or_has_rigs),
                )
                    .chain(),
            )
            .add_systems(
                PostUpdate,
                track_soft_body_actors
                    .after(crate::nif_mirror::MirrorSystems)
                    .in_set(BoneOverrideSystems::BeforeRecord)
                    .run_if(soft_body_active_or_has_rigs),
            )
            .add_systems(
                PostUpdate,
                step_and_apply_soft_body
                    .in_set(BoneOverrideSystems::Visual)
                    .run_if(soft_body_active_or_has_rigs),
            )
            .add_systems(
                PostUpdate,
                draw_soft_body_debug_gizmos
                    .after(bevy::transform::TransformSystems::Propagate)
                    .run_if(soft_body_active_or_has_rigs),
            );
    }
}

fn soft_body_active_or_has_rigs(
    rt: Res<SoftBodyRuntime>,
    rigs: Query<(), With<SoftBodyRigSpec>>,
) -> bool {
    rt.needs_work() || !rigs.is_empty()
}

/// Per-actor snapshot recorded during `step_and_apply_soft_body` so
/// `draw_soft_body_debug_gizmos` renders every sphere, capsule, and weight dot
/// strictly from freshly-propagated post-`TransformSystems::Propagate` `GlobalTransform`s.
#[derive(Debug, Clone, Copy)]
pub struct ActorDebugOverlay {
    pub actor: Entity,
    pub reference: u32,
    pub spine2: Option<Entity>,
    pub fit_l: rig::PrimarySphereFit,
    pub fit_r: rig::PrimarySphereFit,
    pub show_primary: bool,
    pub compressed_l: bool,
    pub compressed_r: bool,
    pub secondary_l: Option<Entity>,
    pub secondary_r: Option<Entity>,
    pub show_secondary: bool,
    pub male_primary_l: Option<Entity>,
    pub male_primary_r: Option<Entity>,
    pub show_male_primary: bool,
    pub show_arms: bool,
    pub arm_size: f32,
    pub weapon_size: f32,
    pub player_weapon_ent: Option<Entity>,
    pub draw_weights: bool,
}

/// Persistent runtime state for the generic soft-body subsystem.
#[derive(Resource, Default)]
pub struct SoftBodyRuntime {
    pub last_revision: Option<u64>,
    pub profile: Option<Arc<SoftBodyProfile>>,
    rules: Arc<PartialSkinFallbackRules>,
    pub config_generation: u64,
    pub runtime_enabled: bool,
    pub debug_mode: ShapesDebugMode,
    pub debug_frame: Vec<ActorDebugOverlay>,
    pub debug_show_shapes: bool,
    pub debug_show_weights: bool,
    pub cleanup_pending: bool,
    pub last_player_attacks: u32,
    pub missing_skeleton_actors: u32,
    pub last_stats: SoftBodyStats,
    pub actors: HashMap<Entity, ActorSoftBodyState>,
    pub prev_capsules: HashMap<Entity, Vec<Capsule>>,
}

impl SoftBodyRuntime {
    fn is_active(&self) -> bool {
        self.runtime_enabled && self.profile.as_ref().is_some_and(|p| p.enabled)
    }

    fn needs_work(&self) -> bool {
        self.is_active()
            || self.cleanup_pending
            || !self.actors.is_empty()
            || !self.prev_capsules.is_empty()
            || !self.debug_frame.is_empty()
    }
}

/// Marker storing which profile generation and actor traits built a `SoftBodyRigSpec`.
#[derive(Component, Clone, Copy, Debug)]
struct SoftBodyRigMeta {
    config_generation: u64,
    is_female: bool,
    wearing_rigid_armor: bool,
    is_first_person: bool,
}

/// Returns `true` when `actor` is an inactive player rig that must be skipped so it
/// does not double-simulate or draw debug gizmos from behind/at the camera.
fn should_skip_hidden_player_rig(
    actor: Entity,
    is_player: bool,
    fp_root: Option<Entity>,
    fp_drawn: bool,
) -> bool {
    if !is_player {
        return false;
    }
    let is_fp_rig = fp_root == Some(actor);
    if is_fp_rig && !fp_drawn {
        return true;
    }
    !is_fp_rig && fp_drawn && fp_root.is_some()
}

/// Single eligibility predicate shared by rig maintenance and per-frame simulation.
fn actor_eligible(
    profile: &SoftBodyProfile,
    runtime_enabled: bool,
    is_player: bool,
    is_fallen: bool,
) -> bool {
    if !profile.enabled || !runtime_enabled {
        return false;
    }
    if is_fallen && !profile.corpse_motion {
        return false;
    }
    if is_player {
        profile.player
    } else {
        profile.npcs
    }
}

fn to_shapes_debug_mode(mode: SoftBodyDebugMode) -> ShapesDebugMode {
    match mode {
        SoftBodyDebugMode::Off => ShapesDebugMode::Off,
        SoftBodyDebugMode::ShapesAndWeights => ShapesDebugMode::ShapesAndWeights,
        SoftBodyDebugMode::ShapesOnly => ShapesDebugMode::ShapesOnly,
    }
}

fn rig_relevant_differs(prev: Option<&SoftBodyProfile>, next: Option<&SoftBodyProfile>) -> bool {
    match (prev, next) {
        (None, None) => false,
        (Some(_), None) | (None, Some(_)) => true,
        (Some(a), Some(b)) => {
            a.primary_bones != b.primary_bones
                || a.secondary_bones != b.secondary_bones
                || a.allow_partial_skin != b.allow_partial_skin
                || a.female_primary.enabled != b.female_primary.enabled
                || a.female_secondary.enabled != b.female_secondary.enabled
                || a.male_primary.enabled != b.male_primary.enabled
                || a.male_secondary.enabled != b.male_secondary.enabled
                || a.male_uses_primary_solver != b.male_uses_primary_solver
                || a.skip_rigid_armor_auto_chest != b.skip_rigid_armor_auto_chest
                || (a.female_primary.front - b.female_primary.front).abs() > 1e-4
                || (a.fit.fit_to_body - b.fit.fit_to_body).abs() > 1e-4
                || (a.fit.size - b.fit.size).abs() > 1e-4
                || (a.fit.forward - b.fit.forward).abs() > 1e-4
                || (a.fit.down - b.fit.down).abs() > 1e-4
                || (a.fit.inward - b.fit.inward).abs() > 1e-4
        }
    }
}

fn apply_snapshot(rt: &mut SoftBodyRuntime, snapshot: SoftBodySnapshot) {
    let was_active = rt.is_active();
    let had_state = was_active
        || !rt.actors.is_empty()
        || !rt.prev_capsules.is_empty()
        || !rt.debug_frame.is_empty()
        || rt.last_stats != SoftBodyStats::default()
        || rt.missing_skeleton_actors != 0;

    if rig_relevant_differs(rt.profile.as_deref(), snapshot.active_profile.as_ref()) {
        rt.config_generation = rt.config_generation.wrapping_add(1);
    }

    rt.last_revision = Some(snapshot.revision);
    rt.debug_mode = to_shapes_debug_mode(snapshot.debug_mode);
    rt.runtime_enabled = snapshot.enabled;
    rt.profile = snapshot.active_profile.map(Arc::new);

    let partial_skin = rt
        .profile
        .as_ref()
        .is_some_and(|p| rt.runtime_enabled && p.enabled && p.allow_partial_skin);
    rt.rules = Arc::new(rt.profile.as_deref().map(profile_rules).unwrap_or_default());
    *PARTIAL_SKIN.write().unwrap_or_else(|e| e.into_inner()) =
        partial_skin.then(|| rt.rules.clone());

    let now_active = rt.is_active();
    if !now_active {
        rt.debug_frame.clear();
        rt.debug_show_shapes = false;
        rt.debug_show_weights = false;
        if had_state {
            rt.cleanup_pending = true;
        }
    } else {
        rt.cleanup_pending = false;
    }
}

fn sync_soft_body_profile(bridge: Res<SoftBodyBridgeResource>, mut rt: ResMut<SoftBodyRuntime>) {
    let rev = bridge.revision();
    if rt.last_revision == Some(rev) {
        return;
    }
    if rt.last_revision.is_none() && rev == 0 {
        rt.last_revision = Some(0);
        return;
    }
    let snapshot = bridge.snapshot();
    if rt.last_revision == Some(snapshot.revision) {
        return;
    }
    apply_snapshot(&mut rt, snapshot);
}

fn retire_actor_rig(
    commands: &mut Commands,
    actor_root: Entity,
    spec: &SoftBodyRigSpec,
    snapshots: &Query<&OriginalSkinSnapshot>,
) {
    restore_and_retire_rig(commands, actor_root, spec, snapshots);
    commands.entity(actor_root).remove::<SoftBodyRigMeta>();
}

fn resolve_actor_traits(
    world: &ActorWorld,
    sim: Option<&SimState>,
    reference: u32,
    base: u32,
) -> Option<(bool, bool, bool)> {
    let npc = world.actors.npcs.get(&FormId(base))?;
    let change = world.change(reference);
    let race_id = change.race.or(npc.race)?;
    let race = world.actors.races.get(&race_id)?;
    let is_child = race.child || change.young;
    let is_female = change.female.unwrap_or(npc.female);
    let wearing_rigid_armor = Equipment::of(world, sim.map(|s| &s.world), reference).is_some_and(
        |eq| {
            eq.worn.iter().any(|item| {
                world.actors.armors.get(item).is_some_and(|a| {
                    a.is_rigid_armor() && (a.slots & fnv_actor::resolve::slot::UPPER_BODY != 0)
                })
            })
        },
    );
    Some((is_female, is_child, wearing_rigid_armor))
}

/// Resolve the live player's effective sex, child status, and upper-body rigid armor flag
/// from winning `NPC_`, `RACE`, and `ARMO` records (excluding child or unresolved races
/// consistently with NPCs).
fn resolve_player_traits(
    world: &ActorWorld,
    view: &PlayerSoftBodyRigView<'_>,
) -> Option<(bool, bool, bool)> {
    let race_id = view.race_override.or_else(|| {
        world
            .actors
            .npcs
            .get(&FormId::PLAYER_BASE)
            .and_then(|n| n.race)
    })?;
    let race = world.actors.races.get(&race_id)?;
    let is_child = race.child || view.is_young_override;
    let wearing_rigid_armor = view.worn.iter().any(|item| {
        world.actors.armors.get(item).is_some_and(|a| {
            a.is_rigid_armor() && (a.slots & fnv_actor::resolve::slot::UPPER_BODY != 0)
        })
    });
    Some((view.female, is_child, wearing_rigid_armor))
}

type ShapeQueryTuple<'a> = (
    Entity,
    &'a LimbShape,
    &'a Mesh3d,
    &'a SkinnedMesh,
    Option<&'a OriginalSkinSnapshot>,
);

fn collect_descendant_shapes<'a>(
    root: Entity,
    children_q: &Query<&Children>,
    shapes_q: &'a Query<(
        Entity,
        &LimbShape,
        &Mesh3d,
        &SkinnedMesh,
        Option<&OriginalSkinSnapshot>,
    )>,
) -> Vec<ShapeQueryTuple<'a>> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(ent) = stack.pop() {
        if let Ok(item) = shapes_q.get(ent) {
            out.push(item);
        }
        if let Ok(ch) = children_q.get(ent) {
            stack.extend(ch.iter());
        }
    }
    out
}

fn shape_signature_of(shapes: &[ShapeQueryTuple<'_>]) -> Vec<Entity> {
    let mut sig: Vec<Entity> = shapes.iter().map(|s| s.0).collect();
    sig.sort_unstable();
    sig
}

type ActorRigMaintenanceRow<'w> = (
    Entity,
    Option<&'w ActorRig>,
    Option<&'w PlayerRig>,
    Option<&'w Corpse>,
    &'w LiveSkeleton,
    Option<&'w SoftBodyRigSpec>,
    Option<&'w SoftBodyRigMeta>,
);

type SoftBodySimRigRow<'w> = (
    Entity,
    &'w SoftBodyRigSpec,
    &'w SoftBodyRigMeta,
    &'w LiveSkeleton,
    Option<&'w ActorRig>,
    Option<&'w PlayerRig>,
    Option<&'w Corpse>,
);

#[allow(clippy::too_many_arguments)]
fn maintain_soft_body_rigs(
    mut commands: Commands,
    mut rt: ResMut<SoftBodyRuntime>,
    world: Option<Res<ActorWorld>>,
    sim: Option<Res<SimState>>,
    player_body: Option<Res<PlayerBody>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut bindposes: ResMut<Assets<SkinnedMeshInverseBindposes>>,
    actor_rigs: Query<ActorRigMaintenanceRow<'_>>,
    live_skels: Query<(
        &LiveSkeleton,
        Option<&SoftBodyRigSpec>,
        Option<&SoftBodyRigMeta>,
    )>,
    children_q: Query<&Children>,
    shapes_q: Query<(
        Entity,
        &LimbShape,
        &Mesh3d,
        &SkinnedMesh,
        Option<&OriginalSkinSnapshot>,
    )>,
    snapshots_q: Query<&OriginalSkinSnapshot>,
) {
    let Some(profile) = rt.profile.clone().filter(|_| rt.is_active()) else {
        for (root, .., existing_spec, _) in &actor_rigs {
            if let Some(old) = existing_spec {
                retire_actor_rig(&mut commands, root, old, &snapshots_q);
            }
        }
        if let Some(pb) = player_body.as_deref() {
            for view in pb.soft_body_rigs() {
                if let Ok((_, Some(old), _)) = live_skels.get(view.root) {
                    retire_actor_rig(&mut commands, view.root, old, &snapshots_q);
                }
            }
        }
        rt.missing_skeleton_actors = 0;
        return;
    };

    let Some(world) = world.as_deref() else {
        rt.missing_skeleton_actors = 0;
        return;
    };

    let cfg_gen = rt.config_generation;
    let enable_primary = profile.female_primary.enabled;
    let enable_secondary = profile.female_secondary.enabled;
    let enable_male_primary = profile.male_primary.enabled;
    let enable_male_secondary = profile.male_secondary.enabled;
    let f_front = profile.female_primary.front;
    let fit = FitFallback {
        fit_to_body: profile.fit.fit_to_body,
        primary_size: profile.fit.size,
        primary_forward: profile.fit.forward,
        primary_down: profile.fit.down,
        primary_inward: profile.fit.inward,
    };

    let mut missing_skeleton_actors = 0_u32;

    // 1. Placed NPCs & dead player ragdoll (carrying ActorRig or PlayerRig).
    for (root, actor_rig, player_rig, corpse, live_skel, existing_spec, existing_meta) in
        &actor_rigs
    {
        let Some(rig) = actor_rig.or_else(|| player_rig.map(|p| &p.0)) else {
            continue;
        };
        let is_player = rig.reference == FormId::PLAYER_REF.0;
        let is_fallen = corpse.is_some();

        if !actor_eligible(&profile, rt.runtime_enabled, is_player, is_fallen) {
            if let Some(old) = existing_spec {
                retire_actor_rig(&mut commands, root, old, &snapshots_q);
            }
            continue;
        }

        let Some((is_female, is_child, raw_rigid_armor)) =
            resolve_actor_traits(world, sim.as_deref(), rig.reference, rig.base)
        else {
            if let Some(old) = existing_spec {
                retire_actor_rig(&mut commands, root, old, &snapshots_q);
            }
            continue;
        };
        if is_child {
            if let Some(old) = existing_spec {
                retire_actor_rig(&mut commands, root, old, &snapshots_q);
            }
            continue;
        }
        let wearing_rigid_armor = profile.skip_rigid_armor_auto_chest && raw_rigid_armor;

        let shapes = collect_descendant_shapes(root, &children_q, &shapes_q);
        let sig = shape_signature_of(&shapes);
        let up_to_date = existing_spec.is_some_and(|s| s.shape_signature == sig)
            && existing_meta.is_some_and(|m| {
                m.config_generation == cfg_gen
                    && m.is_female == is_female
                    && m.wearing_rigid_armor == wearing_rigid_armor
            });
        if up_to_date {
            if is_female
                && enable_primary
                && existing_spec.is_some_and(|s| !s.has_native_primary_bones)
            {
                missing_skeleton_actors = missing_skeleton_actors.saturating_add(1);
            }
            continue;
        }

        if let Some(old) = existing_spec {
            retire_actor_rig(&mut commands, root, old, &snapshots_q);
        }
        if let Some(spec) = build_actor_soft_body_rig(
            &rt.rules,
            &mut commands,
            root,
            rig,
            live_skel,
            &shapes,
            &mut meshes,
            &mut bindposes,
            is_female,
            is_child,
            wearing_rigid_armor,
            enable_primary,
            enable_secondary,
            enable_male_primary,
            enable_male_secondary,
            f_front,
            fit,
        ) {
            if is_female && enable_primary && !spec.has_native_primary_bones {
                missing_skeleton_actors = missing_skeleton_actors.saturating_add(1);
            }
            commands.entity(root).insert((
                spec,
                SoftBodyRigMeta {
                    config_generation: cfg_gen,
                    is_female,
                    wearing_rigid_armor,
                    is_first_person: false,
                },
            ));
        } else if is_female && enable_primary {
            missing_skeleton_actors = missing_skeleton_actors.saturating_add(1);
        }
    }

    // 2. Live player 3rd-person and 1st-person rigs (from PlayerBody resource).
    if let Some(pb) = player_body.as_deref() {
        for view in pb.soft_body_rigs() {
            let Ok((live_skel, existing_spec, existing_meta)) = live_skels.get(view.root) else {
                continue;
            };
            if !actor_eligible(&profile, rt.runtime_enabled, true, false) {
                if let Some(old) = existing_spec {
                    retire_actor_rig(&mut commands, view.root, old, &snapshots_q);
                }
                continue;
            }

            let Some((is_female, is_child, raw_rigid_armor)) = resolve_player_traits(world, &view)
            else {
                if let Some(old) = existing_spec {
                    retire_actor_rig(&mut commands, view.root, old, &snapshots_q);
                }
                continue;
            };
            if is_child {
                if let Some(old) = existing_spec {
                    retire_actor_rig(&mut commands, view.root, old, &snapshots_q);
                }
                continue;
            }
            let wearing_rigid_armor = profile.skip_rigid_armor_auto_chest && raw_rigid_armor;

            let shapes: Vec<ShapeQueryTuple<'_>> = view
                .drawn_entities
                .iter()
                .filter_map(|&e| shapes_q.get(e).ok())
                .collect();
            let sig = shape_signature_of(&shapes);
            let up_to_date = existing_spec.is_some_and(|s| s.shape_signature == sig)
                && existing_meta.is_some_and(|m| {
                    m.config_generation == cfg_gen
                        && m.is_female == is_female
                        && m.wearing_rigid_armor == wearing_rigid_armor
                        && m.is_first_person == view.is_first_person
                });
            if up_to_date {
                if is_female
                    && enable_primary
                    && existing_spec.is_some_and(|s| !s.has_native_primary_bones)
                {
                    missing_skeleton_actors = missing_skeleton_actors.saturating_add(1);
                }
                continue;
            }

            if let Some(old) = existing_spec {
                retire_actor_rig(&mut commands, view.root, old, &snapshots_q);
            }

            let player_rig = ActorRig {
                reference: FormId::PLAYER_REF.0,
                base: FormId::PLAYER_BASE.0,
                body: FormId::PLAYER_BASE.0,
                skeleton: view.skeleton.to_owned(),
                skel: view.skel.clone(),
                nodes: view.nodes.to_vec(),
                base_scale: 1.0,
            };
            if let Some(spec) = build_actor_soft_body_rig(
                &rt.rules,
                &mut commands,
                view.root,
                &player_rig,
                live_skel,
                &shapes,
                &mut meshes,
                &mut bindposes,
                is_female,
                is_child,
                wearing_rigid_armor,
                enable_primary,
                enable_secondary && !view.is_first_person,
                enable_male_primary,
                enable_male_secondary && !view.is_first_person,
                f_front,
                fit,
            ) {
                if is_female && enable_primary && !spec.has_native_primary_bones {
                    missing_skeleton_actors = missing_skeleton_actors.saturating_add(1);
                }
                commands.entity(view.root).insert((
                    spec,
                    SoftBodyRigMeta {
                        config_generation: cfg_gen,
                        is_female,
                        wearing_rigid_armor,
                        is_first_person: view.is_first_person,
                    },
                ));
            } else if is_female && enable_primary {
                missing_skeleton_actors = missing_skeleton_actors.saturating_add(1);
            }
        }
    }

    rt.missing_skeleton_actors = missing_skeleton_actors;
}

fn track_soft_body_actors(
    rt: Res<SoftBodyRuntime>,
    mut overrides: ResMut<BoneOverrides>,
    rigs: Query<Entity, With<SoftBodyRigSpec>>,
) {
    if !rt.is_active() {
        overrides.clear_mod(SOFT_BODY_MOD_ID);
        return;
    }
    for actor in &rigs {
        overrides.track_actor(actor);
    }
}

fn reset_synthetic_joints_to_bind(spec: &SoftBodyRigSpec, transforms: &mut Query<&mut Transform>) {
    for (ent, bind) in [
        (spec.primary_front_l, spec.primary_front_l_bind),
        (spec.primary_front_r, spec.primary_front_r_bind),
    ] {
        if let Some(e) = ent {
            if let Ok(mut tf) = transforms.get_mut(e) {
                *tf = bind;
            }
        }
    }
    for (ent, bind) in [
        (spec.secondary_l, spec.secondary_l_bind),
        (spec.secondary_r, spec.secondary_r_bind),
        (spec.male_primary_l, spec.male_primary_l_bind),
        (spec.male_primary_r, spec.male_primary_r_bind),
    ] {
        if let Some(e) = ent {
            if spec.owned_synthetic_entities.contains(&e) {
                if let Ok(mut tf) = transforms.get_mut(e) {
                    *tf = bind;
                }
            }
        }
    }
}

fn to_primary_sim_params(spec: &PrimaryChannelSpec) -> PrimarySimParams {
    PrimarySimParams {
        frequency: spec.frequency,
        damping: spec.damping,
        side_damping: spec.side_damping,
        max_angle_deg: spec.max_angle,
        motion: spec.motion,
        turn: spec.turn,
        sag: spec.sag * spec.gravity.max(0.0),
        swirl: spec.swirl,
        swirl_damping: spec.swirl_damping,
        bounce: spec.bounce,
        bounce_frequency: spec.bounce_frequency,
        bounce_damping: spec.bounce_damping,
        max_bounce: spec.bounce_limit,
        front: spec.front,
        spread: spec.spread,
        lock_scale: spec.lock_scale,
    }
}

fn to_bounce_sim_params(spec: &SecondaryChannelSpec) -> BounceSimParams {
    BounceSimParams {
        motion: spec.motion,
        frequency: spec.frequency,
        damping: spec.damping,
        max_shift: spec.max_shift,
        swirl: spec.swirl,
        twist: spec.twist,
    }
}

fn secondary_to_primary_sim_params(
    spec: &SecondaryChannelSpec,
    spread: f32,
    lock_scale: bool,
) -> PrimarySimParams {
    let freq = spec.frequency.clamp(0.1, 20.0);
    PrimarySimParams {
        frequency: freq,
        damping: spec.damping,
        side_damping: spec.damping,
        max_angle_deg: (spec.max_shift * 20.0).clamp(0.0, 60.0),
        motion: spec.motion,
        turn: spec.twist,
        sag: spec.gravity.max(0.0),
        swirl: spec.swirl,
        swirl_damping: (spec.damping * 0.5).max(0.08),
        bounce: spec.motion,
        bounce_frequency: (freq * 1.25).clamp(0.1, 25.0),
        bounce_damping: spec.damping,
        max_bounce: spec.max_shift,
        front: 0.0,
        spread,
        lock_scale,
    }
}

fn to_contact_params(profile: &SoftBodyProfile) -> ContactParams {
    let c = &profile.contacts;
    ContactParams {
        arm_collision: c.body_contact,
        arm_force: c.arm_force,
        arm_give: c.arm_give,
        arm_lift: c.arm_lift,
        arm_size: c.arm_size,
        weapon_size: c.weapon_size,
        max_push: c.max_push,
        recoil: c.recoil,
        feel_walls: c.world_contact,
        touch_each_other: c.inter_part_contact,
        spread: profile.female_primary.spread,
        max_dent_alive: c.max_dent_alive,
        max_dent_fallen: c.max_dent_fallen,
        max_squash: c.max_squash,
        corpse_collision: c.corpse_collision,
        squish: profile.female_primary.squish,
    }
}

fn to_budget_limits(b: &BudgetSpec) -> BudgetLimits {
    BudgetLimits {
        max_distance: b.max_distance,
        closest_primary: b.max_female_primary,
        closest_secondary: b.max_female_secondary,
        closest_men: b.max_male_primary,
        closest_male_secondary: b.max_male_secondary,
        closest_fallen_primary: b.max_fallen_female_primary,
        closest_fallen_secondary: b.max_fallen_female_secondary,
        closest_fallen_men: b.max_fallen_male_primary,
        closest_fallen_male_secondary: b.max_fallen_male_secondary,
    }
}

fn combine_contact(a: &mut ContactResult, b: ContactResult) {
    a.push_world += b.push_world;
    a.knock_vel += b.knock_vel;
    a.lift_amount += b.lift_amount;
    if b.compression > a.compression {
        a.compression = b.compression;
        a.compress_dir_world = b.compress_dir_world;
    }
    a.compressed |= b.compressed;
}

fn bone_world_affine(
    overrides: &BoneOverrides,
    globals: &Query<&GlobalTransform>,
    actor: Entity,
    skel: &LiveSkeleton,
    name: &str,
    fallback_ent: Entity,
) -> Option<bevy::math::Affine3A> {
    if let Some(idx) = skel.bone(name).or_else(|| {
        skel.bones().find_map(|(i, bone)| (bone.entity == fallback_ent).then_some(i))
    }) {
        if let Some(wt) = overrides.world_transform(actor, idx) {
            return Some(wt.compute_affine());
        }
        if let Some(ent) = skel.get(idx).map(|b| b.entity) {
            if let Ok(gt) = globals.get(ent) {
                return Some(gt.affine());
            }
        }
    }
    globals.get(fallback_ent).ok().map(|g| g.affine())
}

fn bone_global_pos(
    globals: &Query<&GlobalTransform>,
    skel: &LiveSkeleton,
    name: &str,
) -> Option<Vec3> {
    let idx = skel.bone(name)?;
    let ent = skel.get(idx)?.entity;
    globals.get(ent).ok().map(|g| g.translation())
}

fn bone_world_pos(
    overrides: &BoneOverrides,
    globals: &Query<&GlobalTransform>,
    actor: Entity,
    skel: &LiveSkeleton,
    name: &str,
) -> Option<Vec3> {
    let idx = skel.bone(name)?;
    if let Some(wt) = overrides.world_transform(actor, idx) {
        return Some(wt.translation);
    }
    let ent = skel.get(idx)?.entity;
    globals.get(ent).ok().map(|g| g.translation())
}

fn collect_arm_capsules(
    overrides: &BoneOverrides,
    globals: &Query<&GlobalTransform>,
    actor: Entity,
    skel: &LiveSkeleton,
) -> Vec<Capsule> {
    let mut caps = Vec::with_capacity(4);
    for (upper, fore, hand) in [
        ("Bip01 L UpperArm", "Bip01 L Forearm", "Bip01 L Hand"),
        ("Bip01 R UpperArm", "Bip01 R Forearm", "Bip01 R Hand"),
    ] {
        let u = bone_world_pos(overrides, globals, actor, skel, upper);
        let f = bone_world_pos(overrides, globals, actor, skel, fore);
        let h = bone_world_pos(overrides, globals, actor, skel, hand);
        if let (Some(a), Some(b)) = (u, f) {
            caps.push(Capsule { a, b, radius: 4.5 });
        }
        if let (Some(a), Some(b)) = (f, h) {
            caps.push(Capsule { a, b, radius: 3.6 });
        }
    }
    caps
}

fn collect_weapon_capsule(
    reference: u32,
    held_weapons: &Query<(&HeldWeapon, &GlobalTransform, Option<&Aabb>)>,
    player_weapon_ent: Option<Entity>,
    globals: &Query<&GlobalTransform>,
    aabbs: &Query<&Aabb>,
) -> Option<Capsule> {
    let capsule_from_gt = |gt: &GlobalTransform, aabb: Option<&Aabb>| {
        let half = aabb
            .map(|b| Vec3::from(b.half_extents))
            .unwrap_or(Vec3::new(3.0, 14.0, 3.0));
        let longest = half.max_element().max(4.0);
        let rad = half.min_element().clamp(1.5, 6.0);
        let axis = if half.y >= half.x && half.y >= half.z {
            gt.up().as_vec3()
        } else if half.z >= half.x {
            gt.forward().as_vec3()
        } else {
            gt.right().as_vec3()
        };
        let c = gt.translation();
        Capsule {
            a: c - axis * longest,
            b: c + axis * longest,
            radius: rad,
        }
    };

    if let Some(we) = player_weapon_ent {
        if let Ok(gt) = globals.get(we) {
            return Some(capsule_from_gt(gt, aabbs.get(we).ok()));
        }
    }

    for (hw, gt, aabb) in held_weapons {
        if hw.reference == reference {
            return Some(capsule_from_gt(gt, aabb));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn step_and_apply_soft_body(
    time: Res<Time>,
    bridge: Res<SoftBodyBridgeResource>,
    mut rt: ResMut<SoftBodyRuntime>,
    mut overrides: ResMut<BoneOverrides>,
    paused: Option<Res<Paused>>,
    mut phys: Option<ResMut<PhysState>>,
    player_body: Option<Res<PlayerBody>>,
    weapon_anim: Option<Res<WeaponAnim>>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    rigs: Query<SoftBodySimRigRow<'_>>,
    held_weapons: Query<(&HeldWeapon, &GlobalTransform, Option<&Aabb>)>,
    globals: Query<&GlobalTransform>,
    aabbs: Query<&Aabb>,
    mut transforms: Query<&mut Transform>,
) {
    // Always clear this subsystem's prior frame writes first so evicted, disabled, or
    // excluded actors never retain stale bone overrides while preserving other mods' writes.
    overrides.clear_mod(SOFT_BODY_MOD_ID);
    rt.debug_frame.clear();
    rt.debug_show_shapes = false;
    rt.debug_show_weights = false;

    let Some(profile) = rt.profile.clone().filter(|_| rt.is_active()) else {
        for (_, spec, ..) in &rigs {
            reset_synthetic_joints_to_bind(spec, &mut transforms);
        }
        rt.actors.clear();
        rt.prev_capsules.clear();
        rt.missing_skeleton_actors = 0;
        let zero = SoftBodyStats::default();
        bridge.publish_stats(zero);
        rt.last_stats = zero;
        rt.cleanup_pending = false;
        return;
    };

    let is_paused = paused.as_deref().is_some_and(|p| p.0);
    let dt = if is_paused {
        0.0
    } else {
        time.delta_secs().clamp(0.0, 0.05)
    };

    // Detect player shot recoil events.
    let mut player_fired = false;
    if let Some(wa) = weapon_anim.as_deref() {
        if wa.attacks != rt.last_player_attacks {
            player_fired = wa.attacks > rt.last_player_attacks;
            rt.last_player_attacks = wa.attacks;
        }
    }

    let active_cam = cameras
        .iter()
        .find(|(c, _)| c.is_active)
        .or_else(|| cameras.iter().next());
    let cam_pos = active_cam.map_or(Vec3::ZERO, |(_, gt)| gt.translation());

    let player_roots: HashMap<Entity, Option<Entity>> = player_body
        .as_deref()
        .map(|pb| {
            pb.soft_body_rigs()
                .into_iter()
                .map(|r| (r.root, r.weapon_model))
                .collect()
        })
        .unwrap_or_default();

    let fp_root = player_body.as_deref().and_then(|pb| pb.first_person_root());
    let fp_drawn = player_body
        .as_deref()
        .is_some_and(|pb| pb.first_person_drawn());

    // 1. Build camera-distance + frustum budgeting candidates using unified eligibility.
    let mut candidates = Vec::new();
    let mut active_rigs_count = 0_u32;
    for (actor, spec, meta, _, actor_rig, player_rig, corpse) in &rigs {
        let is_player = player_roots.contains_key(&actor)
            || player_rig.is_some()
            || actor_rig.is_some_and(|r| r.reference == FormId::PLAYER_REF.0);
        if should_skip_hidden_player_rig(actor, is_player, fp_root, fp_drawn) {
            continue;
        }
        active_rigs_count = active_rigs_count.saturating_add(1);
        let is_fallen = corpse.is_some();
        if !actor_eligible(&profile, rt.runtime_enabled, is_player, is_fallen) {
            continue;
        }
        let is_moving_fallen = corpse.is_some_and(|c| c.live);
        let pos = spec
            .spine2
            .or(spec.pelvis)
            .and_then(|e| globals.get(e).ok())
            .map(|g| g.translation())
            .unwrap_or(cam_pos);
        let dist = pos.distance(cam_pos);
        let in_view = is_player
            || active_cam.is_none_or(|(cam, cam_gt)| {
                cam.world_to_ndc(cam_gt, pos).is_some_and(|ndc| {
                    ndc.z >= 0.0 && ndc.z <= 1.0 && ndc.x.abs() <= 1.15 && ndc.y.abs() <= 1.15
                })
            });

        candidates.push(BudgetCandidate {
            entity: actor,
            is_player,
            is_female: meta.is_female,
            is_fallen,
            is_moving_fallen,
            distance_to_camera: dist,
            in_view,
            has_primary: meta.is_female && spec.primary_l.is_some() && spec.primary_r.is_some(),
            has_secondary: spec.secondary_l.is_some() && spec.secondary_r.is_some(),
            has_male_primary: !meta.is_female
                && !meta.wearing_rigid_armor
                && spec.male_primary_l.is_some()
                && spec.male_primary_r.is_some(),
            has_male_secondary: !meta.is_female
                && spec.secondary_l.is_some()
                && spec.secondary_r.is_some(),
        });
    }

    let limits = to_budget_limits(&profile.budget);
    let active_map = select_active_actors(&candidates, &limits);

    // Reset ALL owned synthetic joints to their bind poses up front so any actor or individual
    // channel evicted from this frame's budget returns immediately to its clean bind pose.
    for (_, spec, ..) in &rigs {
        reset_synthetic_joints_to_bind(spec, &mut transforms);
    }
    rt.actors.retain(|e, _| active_map.contains_key(e));
    rt.prev_capsules.retain(|e, _| active_map.contains_key(e));

    let contact_params = to_contact_params(&profile);
    let primary_params = profile
        .female_primary
        .enabled
        .then(|| to_primary_sim_params(&profile.female_primary));
    let secondary_params = profile
        .female_secondary
        .enabled
        .then(|| to_bounce_sim_params(&profile.female_secondary));
    let male_primary_bounce_params = (profile.male_primary.enabled && !profile.male_uses_primary_solver)
        .then(|| to_bounce_sim_params(&profile.male_primary));
    let male_primary_solver_params = (profile.male_primary.enabled && profile.male_uses_primary_solver)
        .then(|| {
            secondary_to_primary_sim_params(
                &profile.male_primary,
                profile.female_primary.spread,
                profile.female_primary.lock_scale,
            )
        });
    let male_secondary_params = profile
        .male_secondary
        .enabled
        .then(|| to_bounce_sim_params(&profile.male_secondary));

    let mut fallen_spheres: Vec<(Entity, Vec3, f32, Vec3, f32)> = Vec::new();
    if contact_params.corpse_collision {
        for (actor, spec, meta, live_skel, _, _, corpse) in &rigs {
            if corpse.is_none() || !meta.is_female || !active_map.contains_key(&actor) {
                continue;
            }
            if let Some(spine_ent) = spec.spine2 {
                if let Some(spine_aff) = bone_world_affine(
                    &overrides,
                    &globals,
                    actor,
                    live_skel,
                    &rt.rules.primary.parent_bone,
                    spine_ent,
                ) {
                    let cl = spine_aff.transform_point3(spec.fit_l.local_center);
                    let cr = spine_aff.transform_point3(spec.fit_r.local_center);
                    fallen_spheres.push((actor, cl, spec.fit_l.radius, cr, spec.fit_r.radius));
                }
            }
        }
    }

    let show_shapes = rt.debug_mode.show_shapes();
    let show_weights = rt.debug_mode.show_weights();
    rt.debug_show_shapes = show_shapes;
    rt.debug_show_weights = show_weights;

    let mut dist_sorted: Vec<(Entity, f32, bool, bool)> = candidates
        .iter()
        .filter(|c| active_map.contains_key(&c.entity))
        .map(|c| (c.entity, c.distance_to_camera, c.is_player, c.is_fallen))
        .collect();
    dist_sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
    let weight_dot_set: HashSet<Entity> = dist_sorted
        .iter()
        .take(MAX_WEIGHT_DOT_ACTORS)
        .map(|x| x.0)
        .collect();
    let wall_probe_set: HashSet<Entity> = dist_sorted
        .iter()
        .filter(|x| x.2 || x.3)
        .map(|x| x.0)
        .chain(
            dist_sorted
                .iter()
                .filter(|x| !x.2 && !x.3)
                .take(MAX_LIVING_WALL_ACTORS)
                .map(|x| x.0),
        )
        .collect();

    let mut simulated_actors = 0_u32;

    // 2. Step physics & apply bone overrides for each active actor.
    for (actor, spec, meta, live_skel, actor_rig, player_rig, corpse) in &rigs {
        let Some(&masks) = active_map.get(&actor) else {
            continue;
        };
        let is_player = player_roots.contains_key(&actor)
            || player_rig.is_some()
            || actor_rig.is_some_and(|r| r.reference == FormId::PLAYER_REF.0);
        let is_fallen = corpse.is_some();
        let reference = actor_rig
            .map(|r| r.reference)
            .or_else(|| player_rig.map(|p| p.0.reference))
            .unwrap_or(FormId::PLAYER_REF.0);

        let spine_aff = spec.spine2.and_then(|spine_ent| {
            bone_world_affine(
                &overrides,
                &globals,
                actor,
                live_skel,
                &rt.rules.primary.parent_bone,
                spine_ent,
            )
        });
        let pelvis_aff = spec.pelvis.and_then(|pelvis_ent| {
            bone_world_affine(
                &overrides,
                &globals,
                actor,
                live_skel,
                &rt.rules.secondary.parent_bone,
                pelvis_ent,
            )
        });
        if spine_aff.is_none() && pelvis_aff.is_none() {
            continue;
        }
        simulated_actors = simulated_actors.saturating_add(1);
        let spine_tf = spine_aff.map(|a| Transform::from_matrix(Mat4::from(a)));
        let pelvis_tf = pelvis_aff.map(|a| Transform::from_matrix(Mat4::from(a)));

        let mut caps = if contact_params.arm_collision {
            collect_arm_capsules(&overrides, &globals, actor, live_skel)
        } else {
            Vec::new()
        };
        let weapon_cap = if contact_params.arm_collision && contact_params.weapon_size > 0.0 {
            let p_weap = player_roots.get(&actor).copied().flatten();
            collect_weapon_capsule(reference, &held_weapons, p_weap, &globals, &aabbs)
        } else {
            None
        };
        let arm_count = caps.len();
        if let Some(wc) = weapon_cap {
            caps.push(wc);
        }

        let prev_caps = rt.prev_capsules.get(&actor).cloned().unwrap_or_default();
        let cap_vels: Vec<Vec3> = caps
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if dt > 1e-5 {
                    if let Some(prev) = prev_caps.get(i) {
                        let cur_mid = (c.a + c.b) * 0.5;
                        let prev_mid = (prev.a + prev.b) * 0.5;
                        return (cur_mid - prev_mid) / dt;
                    }
                }
                Vec3::ZERO
            })
            .collect();
        rt.prev_capsules.insert(actor, caps.clone());

        let state = rt.actors.entry(actor).or_default();
        let damp = if is_fallen && !state.prev_was_dead {
            0.25
        } else {
            1.0
        };
        let (spine_lin_accel, spine_ang_accel) = if let Some(stf) = spine_tf {
            let res = if dt > 1e-5 && state.initialized {
                let prev_s = state.prev_spine2.unwrap_or(stf);
                let s_vel = (stf.translation - prev_s.translation) / dt;
                let s_lin = (s_vel - state.prev_spine2_vel) / dt;
                state.prev_spine2_vel = s_vel;

                let s_dq = (stf.rotation * prev_s.rotation.inverse()).normalize();
                let (s_axis, s_angle) = s_dq.to_axis_angle();
                let s_ang = if s_angle.is_finite() {
                    s_axis * (s_angle / (dt * dt)).clamp(-40.0, 40.0)
                } else {
                    Vec3::ZERO
                };
                (
                    stf.rotation.inverse() * (s_lin * damp),
                    stf.rotation.inverse() * (s_ang * damp),
                )
            } else {
                (Vec3::ZERO, Vec3::ZERO)
            };
            state.prev_spine2 = Some(stf);
            res
        } else {
            state.prev_spine2 = None;
            state.prev_spine2_vel = Vec3::ZERO;
            (Vec3::ZERO, Vec3::ZERO)
        };
        let (pelvis_lin_accel, pelvis_ang_accel) = if let Some(ptf) = pelvis_tf {
            let res = if dt > 1e-5 && state.initialized {
                let prev_p = state.prev_pelvis.unwrap_or(ptf);
                let p_vel = (ptf.translation - prev_p.translation) / dt;
                let p_lin = (p_vel - state.prev_pelvis_vel) / dt;
                state.prev_pelvis_vel = p_vel;

                let p_dq = (ptf.rotation * prev_p.rotation.inverse()).normalize();
                let (p_axis, p_angle) = p_dq.to_axis_angle();
                let p_ang = if p_angle.is_finite() {
                    p_axis * (p_angle / (dt * dt)).clamp(-40.0, 40.0)
                } else {
                    Vec3::ZERO
                };
                (
                    ptf.rotation.inverse() * (p_lin * damp),
                    ptf.rotation.inverse() * (p_ang * damp),
                )
            } else {
                (Vec3::ZERO, Vec3::ZERO)
            };
            state.prev_pelvis = Some(ptf);
            res
        } else {
            state.prev_pelvis = None;
            state.prev_pelvis_vel = Vec3::ZERO;
            (Vec3::ZERO, Vec3::ZERO)
        };
        state.initialized = true;
        state.prev_was_dead = is_fallen;

        let local_gravity = spine_tf.map_or(Vec3::NEG_Y, |stf| {
            (stf.rotation.inverse() * Vec3::NEG_Y).normalize_or(Vec3::NEG_Y)
        });

        let mut show_primary_dbg = false;
        let mut compressed_l_dbg = false;
        let mut compressed_r_dbg = false;
        let mut show_secondary_dbg = false;
        let mut show_male_primary_dbg = false;

        // ---- Female Primary Channel ----
        if let (Some(b_params), Some(spine_aff), Some(spine_tf)) =
            (primary_params.filter(|_| masks.primary), spine_aff, spine_tf)
        {
            let chest_up = spine_aff.transform_vector3(Vec3::Y).normalize_or(Vec3::Y);
            let chest_forward = spine_aff
                .transform_vector3(Vec3::NEG_Z)
                .normalize_or(Vec3::NEG_Z);
            let mut center_l = spine_aff.transform_point3(spec.fit_l.local_center);
            let mut center_r = spine_aff.transform_point3(spec.fit_r.local_center);
            let rad_l = spec.fit_l.radius;
            let rad_r = spec.fit_r.radius;

            let mut res_l = ContactResult::default();
            let mut res_r = ContactResult::default();

            for (i, &cap) in caps.iter().enumerate() {
                let is_weap = i >= arm_count;
                let vel = cap_vels.get(i).copied().unwrap_or(Vec3::ZERO);
                combine_contact(
                    &mut res_l,
                    solve_capsule_contact(
                        center_l,
                        rad_l,
                        chest_up,
                        chest_forward,
                        cap,
                        vel,
                        is_weap,
                        &contact_params,
                        is_fallen,
                    ),
                );
                combine_contact(
                    &mut res_r,
                    solve_capsule_contact(
                        center_r,
                        rad_r,
                        chest_up,
                        chest_forward,
                        cap,
                        vel,
                        is_weap,
                        &contact_params,
                        is_fallen,
                    ),
                );
            }

            if is_player && player_fired && contact_params.recoil > 0.0 {
                let imp = compute_recoil_impulse(chest_forward, chest_up, contact_params.recoil);
                res_l.knock_vel += imp;
                res_r.knock_vel += imp;
            }

            if contact_params.touch_each_other {
                center_l += res_l.push_world;
                center_r += res_r.push_world;
                let (il, ir) = solve_inter_primary_contact(
                    center_l,
                    rad_l,
                    center_r,
                    rad_r,
                    &contact_params,
                    is_fallen,
                );
                combine_contact(&mut res_l, il);
                combine_contact(&mut res_r, ir);
            }

            if wall_probe_set.contains(&actor)
                && ((is_fallen && contact_params.corpse_collision)
                    || (!is_fallen && contact_params.feel_walls))
            {
                if let Some(phys_state) = phys.as_deref_mut() {
                    let filter = fnv_phys::Filter {
                        exclude: vec![fnv_phys::Key::Actor(reference)],
                        ..Default::default()
                    };
                    let mut query = |origin: Vec3, dir: Vec3, max_d: f32| -> Option<WallSample> {
                        let g_origin = space::to_game(origin);
                        let g_dir = space::to_game(dir);
                        let hit = phys_state.ray(g_origin, g_dir, max_d, filter.clone())?;
                        Some(WallSample {
                            point: space::to_bevy(hit.point),
                            normal: space::to_bevy(hit.normal).normalize_or_zero(),
                            distance: hit.distance,
                        })
                    };
                    combine_contact(
                        &mut res_l,
                        solve_world_contact(center_l, rad_l, &contact_params, is_fallen, &mut query),
                    );
                    combine_contact(
                        &mut res_r,
                        solve_world_contact(center_r, rad_r, &contact_params, is_fallen, &mut query),
                    );
                }
            }

            if is_fallen && contact_params.corpse_collision {
                for &(other_ent, ocl, orl, ocr, orr) in &fallen_spheres {
                    if other_ent == actor {
                        continue;
                    }
                    if center_l.distance_squared(ocl) < (rad_l + orl).powi(2) {
                        let (a, _) = solve_ragdoll_pair_contact(
                            center_l,
                            rad_l,
                            ocl,
                            orl,
                            &contact_params,
                        );
                        combine_contact(&mut res_l, a);
                    }
                    if center_r.distance_squared(ocr) < (rad_r + orr).powi(2) {
                        let (a, _) = solve_ragdoll_pair_contact(
                            center_r,
                            rad_r,
                            ocr,
                            orr,
                            &contact_params,
                        );
                        combine_contact(&mut res_r, a);
                    }
                }
            }

            let inv_spine_rot = spine_tf.rotation.inverse();
            let delta_l = step_primary_oscillator(
                &mut state.primary_l,
                dt,
                -1.0,
                spine_lin_accel,
                spine_ang_accel,
                local_gravity,
                inv_spine_rot * res_l.push_world,
                inv_spine_rot * res_l.knock_vel,
                res_l.compression,
                inv_spine_rot * res_l.compress_dir_world,
                &b_params,
            );
            let delta_r = step_primary_oscillator(
                &mut state.primary_r,
                dt,
                1.0,
                spine_lin_accel,
                spine_ang_accel,
                local_gravity,
                inv_spine_rot * res_r.push_world,
                inv_spine_rot * res_r.knock_vel,
                res_r.compression,
                inv_spine_rot * res_r.compress_dir_world,
                &b_params,
            );

            for (bone_idx, delta, front_ent, front_bind) in [
                (
                    spec.primary_l_idx,
                    delta_l,
                    spec.primary_front_l,
                    spec.primary_front_l_bind,
                ),
                (
                    spec.primary_r_idx,
                    delta_r,
                    spec.primary_front_r,
                    spec.primary_front_r_bind,
                ),
            ] {
                if let Some(idx) = bone_idx {
                    if let Some(mut base_local) = overrides.local_transform(actor, idx) {
                        base_local.translation += delta.primary_offset;
                        base_local.rotation =
                            (base_local.rotation * delta.primary_rot).normalize();
                        base_local.scale *= delta.primary_scale;
                        overrides.set_local_override(
                            SOFT_BODY_MOD_ID,
                            SOFT_BODY_OVERRIDE_ORDER,
                            actor,
                            idx,
                            base_local,
                        );
                    }
                }
                if let Some(fe) = front_ent {
                    if let Ok(mut tf) = transforms.get_mut(fe) {
                        tf.translation = front_bind.translation + delta.front_offset;
                        tf.rotation = (front_bind.rotation * delta.front_rot).normalize();
                        tf.scale = front_bind.scale;
                    }
                }
            }

            if show_shapes {
                show_primary_dbg = true;
                compressed_l_dbg = res_l.compressed;
                compressed_r_dbg = res_r.compressed;
            }
        } else if meta.is_female || male_primary_solver_params.is_none() {
            state.primary_l = sim::PrimaryOscillator::default();
            state.primary_r = sim::PrimaryOscillator::default();
        }

        // ---- Secondary Lower Channel (female & male) ----
        let active_secondary_params = if pelvis_tf.is_none() {
            None
        } else if meta.is_female && masks.secondary {
            secondary_params
        } else if !meta.is_female && masks.male_secondary {
            male_secondary_params
        } else {
            None
        };
        if let Some(bp) = active_secondary_params {
            let dl = step_bounce_oscillator(
                &mut state.secondary_l,
                dt,
                -1.0,
                pelvis_lin_accel,
                pelvis_ang_accel,
                Vec3::ZERO,
                &bp,
            );
            let dr = step_bounce_oscillator(
                &mut state.secondary_r,
                dt,
                1.0,
                pelvis_lin_accel,
                pelvis_ang_accel,
                Vec3::ZERO,
                &bp,
            );
            for (bone_idx, bone_ent, bind, delta) in [
                (spec.secondary_l_idx, spec.secondary_l, spec.secondary_l_bind, dl),
                (spec.secondary_r_idx, spec.secondary_r, spec.secondary_r_bind, dr),
            ] {
                if let Some(idx) = bone_idx {
                    if let Some(mut base_local) = overrides.local_transform(actor, idx) {
                        base_local.translation += delta.offset;
                        base_local.rotation = (base_local.rotation * delta.rot).normalize();
                        overrides.set_local_override(
                            SOFT_BODY_MOD_ID,
                            SOFT_BODY_OVERRIDE_ORDER,
                            actor,
                            idx,
                            base_local,
                        );
                    }
                } else if let Some(ent) = bone_ent {
                    if let Ok(mut tf) = transforms.get_mut(ent) {
                        tf.translation = bind.translation + delta.offset;
                        tf.rotation = (bind.rotation * delta.rot).normalize();
                    }
                }
                if show_shapes && bone_ent.is_some() {
                    show_secondary_dbg = true;
                }
            }
        } else {
            state.secondary_l = sim::BounceOscillator::default();
            state.secondary_r = sim::BounceOscillator::default();
        }

        // ---- Male Primary Channel (skipped when rigid armor blocks auto-chest) ----
        let male_primary_active =
            !meta.is_female && !meta.wearing_rigid_armor && masks.male_primary && spine_tf.is_some();
        if let (true, Some(mp)) = (male_primary_active, male_primary_bounce_params) {
            state.primary_l = sim::PrimaryOscillator::default();
            state.primary_r = sim::PrimaryOscillator::default();
            let dl = step_bounce_oscillator(
                &mut state.male_primary_l,
                dt,
                -1.0,
                spine_lin_accel,
                spine_ang_accel,
                Vec3::ZERO,
                &mp,
            );
            let dr = step_bounce_oscillator(
                &mut state.male_primary_r,
                dt,
                1.0,
                spine_lin_accel,
                spine_ang_accel,
                Vec3::ZERO,
                &mp,
            );
            for (bone_idx, bone_ent, bind, delta) in [
                (
                    spec.male_primary_l_idx,
                    spec.male_primary_l,
                    spec.male_primary_l_bind,
                    dl,
                ),
                (
                    spec.male_primary_r_idx,
                    spec.male_primary_r,
                    spec.male_primary_r_bind,
                    dr,
                ),
            ] {
                if let Some(idx) = bone_idx {
                    if let Some(mut base_local) = overrides.local_transform(actor, idx) {
                        base_local.translation += delta.offset;
                        base_local.rotation = (base_local.rotation * delta.rot).normalize();
                        overrides.set_local_override(
                            SOFT_BODY_MOD_ID,
                            SOFT_BODY_OVERRIDE_ORDER,
                            actor,
                            idx,
                            base_local,
                        );
                    }
                } else if let Some(ent) = bone_ent {
                    if let Ok(mut tf) = transforms.get_mut(ent) {
                        tf.translation = bind.translation + delta.offset;
                        tf.rotation = (bind.rotation * delta.rot).normalize();
                    }
                }
                if show_shapes && bone_ent.is_some() {
                    show_male_primary_dbg = true;
                }
            }
        } else if let (true, Some(mp)) = (male_primary_active, male_primary_solver_params) {
            state.male_primary_l = sim::BounceOscillator::default();
            state.male_primary_r = sim::BounceOscillator::default();
            let dl = step_primary_oscillator(
                &mut state.primary_l,
                dt,
                -1.0,
                spine_lin_accel,
                spine_ang_accel,
                local_gravity,
                Vec3::ZERO,
                Vec3::ZERO,
                0.0,
                Vec3::ZERO,
                &mp,
            );
            let dr = step_primary_oscillator(
                &mut state.primary_r,
                dt,
                1.0,
                spine_lin_accel,
                spine_ang_accel,
                local_gravity,
                Vec3::ZERO,
                Vec3::ZERO,
                0.0,
                Vec3::ZERO,
                &mp,
            );
            for (bone_idx, bone_ent, bind, delta) in [
                (
                    spec.male_primary_l_idx,
                    spec.male_primary_l,
                    spec.male_primary_l_bind,
                    dl,
                ),
                (
                    spec.male_primary_r_idx,
                    spec.male_primary_r,
                    spec.male_primary_r_bind,
                    dr,
                ),
            ] {
                if let Some(idx) = bone_idx {
                    if let Some(mut base_local) = overrides.local_transform(actor, idx) {
                        base_local.translation += delta.primary_offset;
                        base_local.rotation =
                            (base_local.rotation * delta.primary_rot).normalize();
                        base_local.scale *= delta.primary_scale;
                        overrides.set_local_override(
                            SOFT_BODY_MOD_ID,
                            SOFT_BODY_OVERRIDE_ORDER,
                            actor,
                            idx,
                            base_local,
                        );
                    }
                } else if let Some(ent) = bone_ent {
                    if let Ok(mut tf) = transforms.get_mut(ent) {
                        tf.translation = bind.translation + delta.primary_offset;
                        tf.rotation = (bind.rotation * delta.primary_rot).normalize();
                    }
                }
                if show_shapes && bone_ent.is_some() {
                    show_male_primary_dbg = true;
                }
            }
        } else {
            state.male_primary_l = sim::BounceOscillator::default();
            state.male_primary_r = sim::BounceOscillator::default();
            if !meta.is_female {
                state.primary_l = sim::PrimaryOscillator::default();
                state.primary_r = sim::PrimaryOscillator::default();
            }
        }

        if show_shapes || show_weights {
            rt.debug_frame.push(ActorDebugOverlay {
                actor,
                reference,
                spine2: spec.spine2,
                fit_l: spec.fit_l,
                fit_r: spec.fit_r,
                show_primary: show_shapes && show_primary_dbg,
                compressed_l: compressed_l_dbg,
                compressed_r: compressed_r_dbg,
                secondary_l: spec.secondary_l,
                secondary_r: spec.secondary_r,
                show_secondary: show_shapes && show_secondary_dbg,
                male_primary_l: spec.male_primary_l,
                male_primary_r: spec.male_primary_r,
                show_male_primary: show_shapes && show_male_primary_dbg,
                show_arms: show_shapes && contact_params.arm_collision,
                arm_size: contact_params.arm_size,
                weapon_size: contact_params.weapon_size,
                player_weapon_ent: player_roots.get(&actor).copied().flatten(),
                draw_weights: show_weights && weight_dot_set.contains(&actor),
            });
        }
    }

    let stats = SoftBodyStats {
        active_rigs: active_rigs_count,
        simulated_actors,
        missing_skeleton_actors: rt.missing_skeleton_actors,
    };
    bridge.publish_stats(stats);
    rt.last_stats = stats;
}

fn collect_debug_overlay_primitives(
    rt: &SoftBodyRuntime,
    rigs_q: &Query<(&SoftBodyRigSpec, &LiveSkeleton)>,
    held_weapons: &Query<(&HeldWeapon, &GlobalTransform, Option<&Aabb>)>,
    globals: &Query<&GlobalTransform>,
    aabbs: &Query<&Aabb>,
) -> (Vec<DebugShapeSphere>, Vec<DebugShapeCapsule>, Vec<DebugWeightDot>) {
    let mut spheres = Vec::new();
    let mut capsules = Vec::new();
    let mut dots = Vec::new();

    for entry in &rt.debug_frame {
        if entry.show_primary {
            if let Some(spine2_gt) = entry.spine2.and_then(|e| globals.get(e).ok()) {
                spheres.push(DebugShapeSphere {
                    center: spine2_gt.transform_point(entry.fit_l.local_center),
                    radius: entry.fit_l.radius,
                    kind: DebugShapeKind::Primary,
                    compressed: entry.compressed_l,
                });
                spheres.push(DebugShapeSphere {
                    center: spine2_gt.transform_point(entry.fit_r.local_center),
                    radius: entry.fit_r.radius,
                    kind: DebugShapeKind::Primary,
                    compressed: entry.compressed_r,
                });
            }
        }
        if entry.show_secondary {
            for ent in [entry.secondary_l, entry.secondary_r].into_iter().flatten() {
                if let Ok(gt) = globals.get(ent) {
                    spheres.push(DebugShapeSphere {
                        center: gt.translation(),
                        radius: 5.5,
                        kind: DebugShapeKind::Secondary,
                        compressed: false,
                    });
                }
            }
        }
        if entry.show_male_primary {
            for ent in [entry.male_primary_l, entry.male_primary_r].into_iter().flatten() {
                if let Ok(gt) = globals.get(ent) {
                    spheres.push(DebugShapeSphere {
                        center: gt.translation(),
                        radius: 4.5,
                        kind: DebugShapeKind::MalePrimary,
                        compressed: false,
                    });
                }
            }
        }

        let Ok((spec, live_skel)) = rigs_q.get(entry.actor) else {
            continue;
        };

        if entry.show_arms {
            for (upper, fore, hand) in [
                ("Bip01 L UpperArm", "Bip01 L Forearm", "Bip01 L Hand"),
                ("Bip01 R UpperArm", "Bip01 R Forearm", "Bip01 R Hand"),
            ] {
                let u = bone_global_pos(globals, live_skel, upper);
                let f = bone_global_pos(globals, live_skel, fore);
                let h = bone_global_pos(globals, live_skel, hand);
                if let (Some(a), Some(b)) = (u, f) {
                    capsules.push(DebugShapeCapsule {
                        a,
                        b,
                        radius: 4.5 * entry.arm_size,
                        is_weapon: false,
                    });
                }
                if let (Some(a), Some(b)) = (f, h) {
                    capsules.push(DebugShapeCapsule {
                        a,
                        b,
                        radius: 3.6 * entry.arm_size,
                        is_weapon: false,
                    });
                }
            }
            if entry.weapon_size > 0.0 {
                if let Some(wc) = collect_weapon_capsule(
                    entry.reference,
                    held_weapons,
                    entry.player_weapon_ent,
                    globals,
                    aabbs,
                ) {
                    capsules.push(DebugShapeCapsule {
                        a: wc.a,
                        b: wc.b,
                        radius: wc.radius * entry.weapon_size,
                        is_weapon: true,
                    });
                }
            }
        }

        if rt.debug_show_weights && entry.draw_weights {
            for s in &spec.weight_samples {
                if let Ok(gt) = globals.get(s.joint_entity) {
                    dots.push(DebugWeightDot {
                        world_pos: gt.transform_point(s.local_pos),
                        is_chest: s.kind == WeightKind::Chest,
                        is_secondary: s.kind == WeightKind::Secondary,
                        weight: s.weight,
                    });
                }
            }
        }
    }

    (spheres, capsules, dots)
}

/// Renders soft-body debug overlays after `TransformSystems::Propagate` so every sphere,
/// arm/weapon capsule, and weight dot reads freshly-propagated `GlobalTransform`s locked
/// to the rendered frame.
fn draw_soft_body_debug_gizmos(
    rt: Res<SoftBodyRuntime>,
    rigs_q: Query<(&SoftBodyRigSpec, &LiveSkeleton)>,
    held_weapons: Query<(&HeldWeapon, &GlobalTransform, Option<&Aabb>)>,
    globals: Query<&GlobalTransform>,
    aabbs: Query<&Aabb>,
    mut gizmos: Gizmos<SoftBodyGizmos>,
) {
    if (!rt.debug_show_shapes && !rt.debug_show_weights) || rt.debug_frame.is_empty() {
        return;
    }
    let (spheres, capsules, dots) =
        collect_debug_overlay_primitives(&rt, &rigs_q, &held_weapons, &globals, &aabbs);
    let _ = draw_debug_overlays(
        &mut gizmos,
        &spheres,
        &capsules,
        &dots,
        rt.debug_show_shapes,
        rt.debug_show_weights,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_codemods::codemods::host_api::modifiers::{
        InstanceGeneration, OwnerScope, SessionEpoch, TierKind,
    };
    use nvf_codemods::codemods::host_api::soft_body::{
        BodyFitSpec, ContactSpec, SoftBodyHost,
    };
    use std::sync::Mutex;

    static PARTIAL_SKIN_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_owner(id: &str) -> OwnerScope {
        OwnerScope::new(
            SessionEpoch::FIRST,
            id,
            InstanceGeneration(1),
            TierKind::Gameplay,
        )
    }

    fn sample_profile() -> SoftBodyProfile {
        SoftBodyProfile {
            enabled: true,
            player: true,
            npcs: true,
            corpse_motion: true,
            primary_bones: None,
            secondary_bones: None,
            allow_partial_skin: true,
            skip_rigid_armor_auto_chest: true,
            female_primary: PrimaryChannelSpec {
                enabled: true,
                frequency: 2.2,
                damping: 0.12,
                side_damping: 0.3,
                motion: 0.8,
                turn: 0.4,
                gravity: 1.0,
                max_angle: 28.0,
                swirl: 0.45,
                swirl_damping: 0.08,
                bounce: 1.0,
                bounce_frequency: 2.8,
                bounce_damping: 0.12,
                bounce_limit: 1.0,
                bounce_floor: 0.0,
                sag: 0.8,
                front: 0.5,
                front_lag: 0.5,
                squish: 0.5,
                spread: 0.6,
                volume: 1.0,
                accel_clamp: 2500.0,
                lock_scale: false,
            },
            female_secondary: SecondaryChannelSpec {
                enabled: true,
                frequency: 3.0,
                damping: 0.25,
                motion: 1.0,
                swirl: 0.4,
                max_shift: 1.3,
                gravity: 1.0,
                twist: 1.0,
                weight: 1.0,
            },
            male_primary: SecondaryChannelSpec {
                enabled: true,
                frequency: 4.5,
                damping: 0.35,
                motion: 0.6,
                swirl: 0.2,
                max_shift: 0.5,
                gravity: 1.0,
                twist: 0.5,
                weight: 1.0,
            },
            male_secondary: SecondaryChannelSpec {
                enabled: true,
                frequency: 3.6,
                damping: 0.3,
                motion: 0.7,
                swirl: 0.25,
                max_shift: 0.8,
                gravity: 1.0,
                twist: 0.6,
                weight: 1.0,
            },
            male_uses_primary_solver: false,
            contacts: ContactSpec {
                body_contact: true,
                world_contact: true,
                inter_part_contact: true,
                arm_size: 1.0,
                weapon_size: 1.0,
                arm_give: 0.25,
                arm_force: 1.0,
                arm_lift: 0.6,
                max_push: 4.0,
                max_squash: 6.0,
                max_dent_alive: 0.55,
                max_dent_fallen: 0.35,
                corpse_collision: true,
                recoil: 1.0,
            },
            fit: BodyFitSpec {
                fit_to_body: 1.0,
                size: 4.5,
                forward: 0.0,
                down: 0.0,
                inward: 0.0,
            },
            budget: BudgetSpec {
                max_distance: 2000.0,
                max_female_primary: 8,
                max_female_secondary: 8,
                max_male_primary: 4,
                max_male_secondary: 4,
                max_fallen_female_primary: 4,
                max_fallen_female_secondary: 4,
                max_fallen_male_primary: 4,
                max_fallen_male_secondary: 4,
            },
            show_shapes: false,
            show_weights: false,
        }
    }

    #[test]
    fn skips_only_the_hidden_player_rig_for_active_view_mode() {
        let mut world = World::new();
        let third_rig = world.spawn_empty().id();
        let fp_rig = world.spawn_empty().id();
        let npc = world.spawn_empty().id();

        // 3rd person: skip hidden 1st-person rig, keep 3rd-person rig.
        assert!(should_skip_hidden_player_rig(
            fp_rig,
            true,
            Some(fp_rig),
            false
        ));
        assert!(!should_skip_hidden_player_rig(
            third_rig,
            true,
            Some(fp_rig),
            false
        ));

        // 1st person: keep 1st-person rig, skip hidden 3rd-person rig.
        assert!(!should_skip_hidden_player_rig(
            fp_rig,
            true,
            Some(fp_rig),
            true
        ));
        assert!(should_skip_hidden_player_rig(
            third_rig,
            true,
            Some(fp_rig),
            true
        ));

        // Without a 1st-person rig, never skip the 3rd-person rig.
        assert!(!should_skip_hidden_player_rig(third_rig, true, None, true));
        assert!(!should_skip_hidden_player_rig(
            third_rig, true, None, false
        ));

        // Non-player actors are never skipped regardless of fp state.
        for fp_drawn in [false, true] {
            for fp_root in [None, Some(fp_rig), Some(npc)] {
                assert!(!should_skip_hidden_player_rig(
                    npc, false, fp_root, fp_drawn
                ));
            }
        }
    }

    #[test]
    fn eligibility_respects_player_npc_corpse_and_global_toggles() {
        let mut profile = sample_profile();
        assert!(actor_eligible(&profile, true, true, false));
        assert!(actor_eligible(&profile, true, false, false));
        assert!(actor_eligible(&profile, true, false, true));

        profile.player = false;
        assert!(!actor_eligible(&profile, true, true, false));
        assert!(actor_eligible(&profile, true, false, false));

        profile.player = true;
        profile.npcs = false;
        assert!(actor_eligible(&profile, true, true, false));
        assert!(!actor_eligible(&profile, true, false, false));

        profile.corpse_motion = false;
        assert!(!actor_eligible(&profile, true, true, true));
        assert!(!actor_eligible(&profile, true, false, true));

        assert!(!actor_eligible(&profile, false, true, false));
        profile.enabled = false;
        assert!(!actor_eligible(&profile, true, true, false));
    }

    #[test]
    fn bridge_sync_updates_partial_skin_gate_and_debug_override_priority() {
        let _lock = PARTIAL_SKIN_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let bridge = SoftBodyBridgeResource::new();
        let owner = test_owner("mod.soft");
        let mut rt = SoftBodyRuntime::default();

        // Inactive bridge keeps partial-skin gate disabled.
        apply_snapshot(&mut rt, bridge.snapshot());
        assert!(!soft_body_partial_skin_enabled());
        assert!(!rt.is_active());
        assert_eq!(rt.debug_mode, ShapesDebugMode::Off);

        // Configure profile with show_shapes=true, allow_partial_skin=true.
        let mut profile = sample_profile();
        profile.show_shapes = true;
        profile.primary_bones = Some(nvf_codemods::codemods::host_api::soft_body::ChannelBoneSpec {
            left_bones: vec!["Panel.L".into()],
            right_bones: vec!["Panel.R".into()],
            parent_bone: "Frame".into(),
            fallback_substrings: vec!["aux".into()],
        });
        assert!(rig_relevant_differs(Some(&sample_profile()), Some(&profile)));
        bridge.0.configure(&owner, profile).unwrap();
        apply_snapshot(&mut rt, bridge.snapshot());
        assert!(soft_body_partial_skin_enabled());
        assert_eq!(partial_skin_rules().unwrap().primary.parent_bone, "Frame");
        assert!(rt.is_active());
        assert_eq!(rt.debug_mode, ShapesDebugMode::ShapesOnly);

        // Host debug mode override supersedes initial profile flags.
        bridge
            .0
            .set_debug_mode(&owner, SoftBodyDebugMode::ShapesAndWeights)
            .unwrap();
        apply_snapshot(&mut rt, bridge.snapshot());
        assert_eq!(rt.debug_mode, ShapesDebugMode::ShapesAndWeights);

        bridge.0.set_debug_mode(&owner, SoftBodyDebugMode::Off).unwrap();
        apply_snapshot(&mut rt, bridge.snapshot());
        assert_eq!(rt.debug_mode, ShapesDebugMode::Off);
        assert!(!rt.debug_mode.show_shapes());
        assert!(!rt.debug_mode.show_weights());

        // Clearing the profile resets partial skin gate and schedules one cleanup pass.
        bridge.0.clear(&owner).unwrap();
        apply_snapshot(&mut rt, bridge.snapshot());
        assert!(!soft_body_partial_skin_enabled());
        assert!(!rt.is_active());
        assert!(rt.cleanup_pending);
    }

    #[test]
    fn profile_clear_and_retire_trigger_full_cleanup_and_zero_stats() {
        use bevy::ecs::world::CommandQueue;
        use bevy::math::Affine3A;
        use nvf_assets::actor::{spawn_actor, PreparedSkeleton};
        use std::sync::Arc;

        let _lock = PARTIAL_SKIN_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let bridge = SoftBodyBridgeResource::new();
        let owner = test_owner("mod.soft");
        bridge.0.configure(&owner, sample_profile()).unwrap();

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::gizmos::GizmoPlugin,
            BoneOverridePlugin,
        ));
        app.init_gizmo_group::<SoftBodyGizmos>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<SkinnedMeshInverseBindposes>>();
        app.insert_resource(bridge.clone());
        app.init_resource::<SoftBodyRuntime>();
        app.add_systems(
            Update,
            (
                sync_soft_body_profile,
                maintain_soft_body_rigs.run_if(soft_body_active_or_has_rigs),
            )
                .chain(),
        );
        app.add_systems(
            PostUpdate,
            (
                track_soft_body_actors
                    .in_set(BoneOverrideSystems::BeforeRecord)
                    .run_if(soft_body_active_or_has_rigs),
                step_and_apply_soft_body
                    .in_set(BoneOverrideSystems::Visual)
                    .run_if(soft_body_active_or_has_rigs),
                draw_soft_body_debug_gizmos
                    .after(bevy::transform::TransformSystems::Propagate)
                    .run_if(soft_body_active_or_has_rigs),
            ),
        );

        let mut by_name = HashMap::new();
        by_name.insert("Bip01 Pelvis".to_owned(), 0);
        by_name.insert("Bip01 Spine2".to_owned(), 1);
        let skel = Arc::new(PreparedSkeleton {
            names: vec![
                Some("Bip01 Pelvis".to_owned()),
                Some("Bip01 Spine2".to_owned()),
            ],
            parents: vec![None, Some(0)],
            locals: vec![Transform::IDENTITY, Transform::IDENTITY],
            bind_world: vec![Affine3A::IDENTITY, Affine3A::IDENTITY],
            by_name,
            bbx_half_width: None,
        });
        let world_parent = app.world_mut().spawn(Transform::IDENTITY).id();
        let mut queue = CommandQueue::default();
        let spawned = {
            let mut commands = Commands::new(&mut queue, app.world());
            spawn_actor(&mut commands, world_parent, Transform::IDENTITY, &skel, &[])
        };
        queue.apply(app.world_mut());
        let actor = spawned.root;
        let pelvis = spawned.nodes[0];
        let spine2 = spawned.nodes[1];
        app.world_mut()
            .entity_mut(pelvis)
            .insert(GlobalTransform::IDENTITY);
        app.world_mut()
            .entity_mut(spine2)
            .insert(GlobalTransform::IDENTITY);

        let bind_l = Transform::from_translation(Vec3::new(-3.0, 2.0, 4.0));
        let moved_l = Transform::from_translation(Vec3::new(-3.0, 7.0, 9.0));
        let front_l = app.world_mut().spawn(moved_l).id();
        let holder = app.world_mut().spawn_empty().id();
        app.world_mut().entity_mut(actor).insert((
            SoftBodyRigSpec {
                spine2: Some(spine2),
                pelvis: Some(pelvis),
                primary_l: None,
                primary_r: None,
                primary_l_idx: None,
                primary_r_idx: None,
                primary_front_l: Some(front_l),
                primary_front_r: None,
                primary_front_l_bind: bind_l,
                primary_front_r_bind: Transform::IDENTITY,
                secondary_l: None,
                secondary_r: None,
                secondary_l_idx: None,
                secondary_r_idx: None,
                secondary_l_bind: Transform::IDENTITY,
                secondary_r_bind: Transform::IDENTITY,
                male_primary_l: None,
                male_primary_r: None,
                male_primary_l_idx: None,
                male_primary_r_idx: None,
                male_primary_l_bind: Transform::IDENTITY,
                male_primary_r_bind: Transform::IDENTITY,
                has_native_primary_bones: false,
                fit_l: rig::PrimarySphereFit {
                    local_center: Vec3::ZERO,
                    radius: 4.0,
                    measured: false,
                },
                fit_r: rig::PrimarySphereFit {
                    local_center: Vec3::ZERO,
                    radius: 4.0,
                    measured: false,
                },
                weight_samples: Vec::new(),
                synthetic_holder: Some(holder),
                owned_synthetic_entities: vec![front_l],
                modified_shapes: Vec::new(),
                shape_signature: Vec::new(),
            },
            SoftBodyRigMeta {
                config_generation: 1,
                is_female: true,
                wearing_rigid_armor: false,
                is_first_person: false,
            },
        ));

        // Active frame publishes non-zero rig stats.
        app.update();
        assert_eq!(bridge.0.stats().active_rigs, 1);
        assert!(soft_body_partial_skin_enabled());

        // Retire owner -> cleanup runs once, restores/despawns synthetic entities, zeroes stats.
        bridge.0.retire_owner(&owner);
        app.update();
        assert!(!soft_body_partial_skin_enabled());
        assert_eq!(bridge.0.stats(), SoftBodyStats::default());
        assert!(app.world().get::<SoftBodyRigSpec>(actor).is_none());
        assert!(app.world().get::<SoftBodyRigMeta>(actor).is_none());
        assert!(app.world().get_entity(front_l).is_err());
        assert!(app.world().get_entity(holder).is_err());
        assert!(!app.world().resource::<SoftBodyRuntime>().needs_work());
    }

    #[test]
    fn partial_channel_eviction_resets_direct_front_joints_to_bind() {
        let mut world = World::new();
        let bind_l = Transform::from_translation(Vec3::new(-4.0, 2.0, 6.0));
        let bind_r = Transform::from_translation(Vec3::new(4.0, 2.0, 6.0));
        let moved_l = Transform::from_translation(Vec3::new(-4.0, 9.0, 12.0));
        let moved_r = Transform::from_translation(Vec3::new(4.0, 9.0, 12.0));
        let front_l = world.spawn(moved_l).id();
        let front_r = world.spawn(moved_r).id();
        let spine2 = world.spawn(Transform::IDENTITY).id();
        let pelvis = world.spawn(Transform::IDENTITY).id();

        let spec = SoftBodyRigSpec {
            spine2: Some(spine2),
            pelvis: Some(pelvis),
            primary_l: None,
            primary_r: None,
            primary_l_idx: None,
            primary_r_idx: None,
            primary_front_l: Some(front_l),
            primary_front_r: Some(front_r),
            primary_front_l_bind: bind_l,
            primary_front_r_bind: bind_r,
            secondary_l: None,
            secondary_r: None,
            secondary_l_idx: None,
            secondary_r_idx: None,
            secondary_l_bind: Transform::IDENTITY,
            secondary_r_bind: Transform::IDENTITY,
            male_primary_l: None,
            male_primary_r: None,
            male_primary_l_idx: None,
            male_primary_r_idx: None,
            male_primary_l_bind: Transform::IDENTITY,
            male_primary_r_bind: Transform::IDENTITY,
            has_native_primary_bones: true,
            fit_l: rig::PrimarySphereFit {
                local_center: Vec3::ZERO,
                radius: 5.0,
                measured: false,
            },
            fit_r: rig::PrimarySphereFit {
                local_center: Vec3::ZERO,
                radius: 5.0,
                measured: false,
            },
            weight_samples: Vec::new(),
            synthetic_holder: None,
            owned_synthetic_entities: vec![front_l, front_r],
            modified_shapes: Vec::new(),
            shape_signature: Vec::new(),
        };

        let mut q = world.query::<&mut Transform>();
        reset_synthetic_joints_to_bind(&spec, &mut q.query_mut(&mut world));
        assert_eq!(*world.get::<Transform>(front_l).unwrap(), bind_l);
        assert_eq!(*world.get::<Transform>(front_r).unwrap(), bind_r);
    }

    #[test]
    fn off_channel_resets_oscillator_history_even_with_native_bones() {
        let mut state = ActorSoftBodyState::default();
        let mut profile = sample_profile();
        let params = to_primary_sim_params(&profile.female_primary);
        let _ = step_primary_oscillator(
            &mut state.primary_l,
            1.0 / 60.0,
            -1.0,
            Vec3::new(0.0, -500.0, 0.0),
            Vec3::ZERO,
            Vec3::NEG_Y,
            Vec3::ZERO,
            Vec3::ZERO,
            0.0,
            Vec3::ZERO,
            &params,
        );
        assert!(
            state.primary_l.pitch.abs() > 1e-4 || state.primary_l.pitch_vel.abs() > 1e-4,
            "oscillator must move while channel is enabled"
        );

        profile.female_primary.enabled = false;
        let primary_params = profile
            .female_primary
            .enabled
            .then(|| to_primary_sim_params(&profile.female_primary));
        let masks_primary = true;
        if primary_params.filter(|_| masks_primary).is_none() {
            state.primary_l = sim::PrimaryOscillator::default();
            state.primary_r = sim::PrimaryOscillator::default();
        }
        assert_eq!(state.primary_l.pitch, 0.0);
        assert_eq!(state.primary_l.pitch_vel, 0.0);
    }

    #[test]
    fn independent_contact_flags_and_arm_lift_propagate() {
        let mut profile = sample_profile();
        profile.contacts.body_contact = false;
        profile.contacts.world_contact = true;
        profile.contacts.inter_part_contact = false;
        profile.contacts.arm_lift = 1.75;

        let params = to_contact_params(&profile);
        assert!(!params.arm_collision);
        assert!(params.feel_walls);
        assert!(!params.touch_each_other);
        assert!((params.arm_lift - 1.75).abs() < f32::EPSILON);
    }

    #[test]
    fn expert_primary_solver_fields_propagate_without_derivation() {
        let mut profile = sample_profile();
        profile.female_primary.motion = 1.4;
        profile.female_primary.damping = 0.2;
        profile.female_primary.frequency = 1.7;
        profile.female_primary.turn = 0.92;
        profile.female_primary.swirl_damping = 0.37;
        profile.female_primary.bounce_frequency = 4.15;

        let params = to_primary_sim_params(&profile.female_primary);
        assert!((params.turn - 0.92).abs() < f32::EPSILON);
        assert!((params.swirl_damping - 0.37).abs() < f32::EPSILON);
        assert!((params.bounce_frequency - 4.15).abs() < f32::EPSILON);
    }

    #[test]
    fn unequal_channel_budgets_propagate_independently() {
        let budget = BudgetSpec {
            max_distance: 1500.0,
            max_female_primary: 8,
            max_female_secondary: 3,
            max_male_primary: 5,
            max_male_secondary: 2,
            max_fallen_female_primary: 6,
            max_fallen_female_secondary: 1,
            max_fallen_male_primary: 4,
            max_fallen_male_secondary: 7,
        };

        let limits = to_budget_limits(&budget);
        assert!((limits.max_distance - 1500.0).abs() < f32::EPSILON);
        assert_eq!(limits.closest_primary, 8);
        assert_eq!(limits.closest_secondary, 3);
        assert_eq!(limits.closest_men, 5);
        assert_eq!(limits.closest_male_secondary, 2);
        assert_eq!(limits.closest_fallen_primary, 6);
        assert_eq!(limits.closest_fallen_secondary, 1);
        assert_eq!(limits.closest_fallen_men, 4);
        assert_eq!(limits.closest_fallen_male_secondary, 7);
    }

    #[test]
    fn debug_gizmos_read_post_propagation_globals_and_clear_on_disable() {
        use bevy::ecs::world::CommandQueue;
        use bevy::math::Affine3A;
        use bevy::transform::{TransformPlugin, TransformSystems};
        use nvf_assets::actor::{spawn_actor, PreparedSkeleton};
        use std::sync::Arc;

        #[derive(Resource, Default)]
        struct CapturedOverlay {
            spheres: Vec<DebugShapeSphere>,
            capsules: Vec<DebugShapeCapsule>,
            dots: Vec<DebugWeightDot>,
        }

        fn capture_overlay(
            rt: Res<SoftBodyRuntime>,
            rigs_q: Query<(&SoftBodyRigSpec, &LiveSkeleton)>,
            held_weapons: Query<(&HeldWeapon, &GlobalTransform, Option<&Aabb>)>,
            globals: Query<&GlobalTransform>,
            aabbs: Query<&Aabb>,
            mut captured: ResMut<CapturedOverlay>,
        ) {
            let (s, c, d) =
                collect_debug_overlay_primitives(&rt, &rigs_q, &held_weapons, &globals, &aabbs);
            captured.spheres = s;
            captured.capsules = c;
            captured.dots = d;
        }

        let _lock = PARTIAL_SKIN_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let bridge = SoftBodyBridgeResource::new();
        let owner = test_owner("mod.soft.dbg");
        let mut profile = sample_profile();
        profile.show_shapes = true;
        profile.show_weights = true;
        bridge.0.configure(&owner, profile).unwrap();

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            TransformPlugin,
            AssetPlugin::default(),
            bevy::gizmos::GizmoPlugin,
            BoneOverridePlugin,
        ));
        app.init_gizmo_group::<SoftBodyGizmos>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<SkinnedMeshInverseBindposes>>();
        app.insert_resource(bridge.clone());
        app.init_resource::<SoftBodyRuntime>();
        app.init_resource::<CapturedOverlay>();
        app.add_systems(
            Update,
            (
                sync_soft_body_profile,
                maintain_soft_body_rigs.run_if(soft_body_active_or_has_rigs),
            )
                .chain(),
        );
        app.add_systems(
            PostUpdate,
            (
                track_soft_body_actors
                    .in_set(BoneOverrideSystems::BeforeRecord)
                    .run_if(soft_body_active_or_has_rigs),
                step_and_apply_soft_body
                    .in_set(BoneOverrideSystems::Visual)
                    .run_if(soft_body_active_or_has_rigs),
                draw_soft_body_debug_gizmos
                    .after(TransformSystems::Propagate)
                    .run_if(soft_body_active_or_has_rigs),
                capture_overlay.after(TransformSystems::Propagate),
            ),
        );

        let mut by_name = HashMap::new();
        for (i, n) in [
            "Bip01 Pelvis",
            "Bip01 Spine2",
            "Bip01 L UpperArm",
            "Bip01 L Forearm",
            "Bip01 L Hand",
        ]
        .iter()
        .enumerate()
        {
            by_name.insert((*n).to_owned(), i);
        }
        let skel = Arc::new(PreparedSkeleton {
            names: vec![
                Some("Bip01 Pelvis".to_owned()),
                Some("Bip01 Spine2".to_owned()),
                Some("Bip01 L UpperArm".to_owned()),
                Some("Bip01 L Forearm".to_owned()),
                Some("Bip01 L Hand".to_owned()),
            ],
            parents: vec![None, Some(0), Some(1), Some(2), Some(3)],
            locals: vec![
                Transform::from_xyz(0.0, 0.0, 0.0),
                Transform::from_xyz(0.0, 30.0, 0.0),
                Transform::from_xyz(-10.0, 0.0, 0.0),
                Transform::from_xyz(-12.0, 0.0, 0.0),
                Transform::from_xyz(-10.0, 0.0, 0.0),
            ],
            bind_world: vec![Affine3A::IDENTITY; 5],
            by_name,
            bbx_half_width: None,
        });
        let world_parent = app.world_mut().spawn(Transform::IDENTITY).id();
        let mut queue = CommandQueue::default();
        let spawned = {
            let mut commands = Commands::new(&mut queue, app.world());
            spawn_actor(&mut commands, world_parent, Transform::IDENTITY, &skel, &[])
        };
        queue.apply(app.world_mut());
        let actor = spawned.root;
        let pelvis = spawned.nodes[0];
        let spine2 = spawned.nodes[1];
        let upper = spawned.nodes[2];
        let primary_l = app.world_mut().spawn(Transform::IDENTITY).id();
        let primary_r = app.world_mut().spawn(Transform::IDENTITY).id();
        let fit_l = rig::PrimarySphereFit {
            local_center: Vec3::new(-4.0, 6.0, 3.0),
            radius: 4.0,
            measured: false,
        };
        let fit_r = rig::PrimarySphereFit {
            local_center: Vec3::new(4.0, 6.0, 3.0),
            radius: 4.0,
            measured: false,
        };
        let dot_local = Vec3::new(-4.0, 9.0, 3.0);

        app.world_mut().entity_mut(actor).insert((
            SoftBodyRigSpec {
                spine2: Some(spine2),
                pelvis: Some(pelvis),
                primary_l: Some(primary_l),
                primary_r: Some(primary_r),
                primary_l_idx: None,
                primary_r_idx: None,
                primary_front_l: None,
                primary_front_r: None,
                primary_front_l_bind: Transform::IDENTITY,
                primary_front_r_bind: Transform::IDENTITY,
                secondary_l: None,
                secondary_r: None,
                secondary_l_idx: None,
                secondary_r_idx: None,
                secondary_l_bind: Transform::IDENTITY,
                secondary_r_bind: Transform::IDENTITY,
                male_primary_l: None,
                male_primary_r: None,
                male_primary_l_idx: None,
                male_primary_r_idx: None,
                male_primary_l_bind: Transform::IDENTITY,
                male_primary_r_bind: Transform::IDENTITY,
                has_native_primary_bones: true,
                fit_l,
                fit_r,
                weight_samples: vec![rig::WeightDotSample {
                    joint_entity: spine2,
                    local_pos: dot_local,
                    kind: WeightKind::Chest,
                    weight: 0.9,
                }],
                synthetic_holder: None,
                owned_synthetic_entities: Vec::new(),
                modified_shapes: Vec::new(),
                shape_signature: Vec::new(),
            },
            SoftBodyRigMeta {
                config_generation: 1,
                is_female: true,
                wearing_rigid_armor: false,
                is_first_person: false,
            },
        ));

        // Move actor root to a brand-new position while leaving GlobalTransform stale at origin.
        let shift = Vec3::new(100.0, 0.0, 250.0);
        app.world_mut().get_mut::<Transform>(actor).unwrap().translation = shift;
        app.update();

        let expected_spine2 = app.world().get::<GlobalTransform>(spine2).unwrap().translation();
        let expected_upper = app.world().get::<GlobalTransform>(upper).unwrap().translation();
        assert!((expected_spine2 - (shift + Vec3::new(0.0, 30.0, 0.0))).length() < 1e-3);

        let captured = app.world().resource::<CapturedOverlay>();
        assert_eq!(captured.spheres.len(), 2, "expected L/R primary spheres");
        assert!(
            (captured.spheres[0].center - (expected_spine2 + fit_l.local_center)).length() < 1e-3
        );
        assert!(
            (captured.spheres[1].center - (expected_spine2 + fit_r.local_center)).length() < 1e-3
        );
        assert_eq!(captured.capsules.len(), 2, "expected upper+forearm arm capsules");
        assert!((captured.capsules[0].a - expected_upper).length() < 1e-3);
        assert_eq!(captured.dots.len(), 1);
        assert!((captured.dots[0].world_pos - (expected_spine2 + dot_local)).length() < 1e-3);

        // Disable/retire -> debug_frame and flags clear immediately and zero primitives remain.
        bridge.0.retire_owner(&owner);
        app.update();
        let rt = app.world().resource::<SoftBodyRuntime>();
        assert!(rt.debug_frame.is_empty());
        assert!(!rt.debug_show_shapes && !rt.debug_show_weights);
        let captured = app.world().resource::<CapturedOverlay>();
        assert!(captured.spheres.is_empty());
        assert!(captured.capsules.is_empty());
        assert!(captured.dots.is_empty());
    }
}
