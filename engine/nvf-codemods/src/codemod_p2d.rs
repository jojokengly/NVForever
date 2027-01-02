//! Live engine bridge for Code Mods 0.2 Phase 2D (`vehicles` / `vehicles.control`).
//!
//! Connects `fnv_codemod::Host` to `fnv_phys::PhysWorld` rigid-body vehicles,
//! reciprocal seat occupancy (`PlayerSeat` + NPC seating + `character_spot` safe dismount),
//! persistent vehicle trunk containers (`OpenContainer`), `events-v02::vehicle-impact`
//! dispatch, and bounded `.nvfsave` `codemod_vehicles_v1` persistence.

use bevy::prelude::*;
use fnv_codemod::modifiers::OwnerScope;
use fnv_codemod::owned_handles::HandleToken;
use fnv_codemod::phase2b::EventV02;
use fnv_codemod::phase2d::{
    AiDriveSpec, DriveKind, ModelForward, ModelTransform, Phase2dAction, Phase2dCommand,
    Phase2dHost, VehicleControls, VehicleJointKind, VehicleJointSpec, VehicleJointTarget,
    VehicleSpec, VehicleState, VehicleUsePrompt, WheelState, CODEMOD_VEHICLE_TRUNK_FORM_BASE,
    CODEMOD_VEHICLE_TRUNK_FORM_END, MAX_VEHICLE_DEFS_PER_MOD,
};
use fnv_codemod::ScopeEvent;
use fnv_phys::{
    DriveKind as PhysDriveKind, VehicleAiDrive as PhysVehicleAiDrive,
    VehicleControls as PhysVehicleControls, VehicleJointKind as PhysVehicleJointKind,
    VehicleJointSpec as PhysVehicleJointSpec, VehicleJointTarget as PhysVehicleJointTarget,
    VehicleSpawnSpec, VehicleTuning as PhysVehicleTuning, WheelSpec as PhysWheelSpec,
    VEHICLE_PHYS_ID_BASE,
};
use fnv_game::vehicle_riders::{SeatPlace, SeatPose};
use fnv_save::{CodemodVehiclesSection, SavedCodemodVehicle, SavedVehiclePlace, SavedVehicleSeat, SavedVehicleTrunkItem};
use fnv_sim::forms::{BaseData, BaseForm};
use fnv_sim::FormId;
use fnv_world::transform::{ref_angles, ref_rotation};
use nvf_play::Location;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

const PLAYER_REF: u32 = 0x14;
const MAX_PHYS_SLOTS: u32 = 0x0FFF;
/// Game units around a vehicle whose collision has to be loaded too, for its wheels
/// [design].
const HOLD_MARGIN: f32 = 64.0;
const MAX_PENDING_MOUNTS: usize = 64;
const MAX_PENDING_DISMOUNTS: usize = 64;
const MAX_PENDING_TRUNK_OPENS: usize = 4;
const MAX_BIND_RETRY_FRAMES: u32 = 120;

/// Rotation in Game Z-up space mapping a NIF model's authored forward axis
/// onto `fnv-phys::vehicles`'s forward axis (`+Y`), honoring `SetModelTransform`.
pub fn nif_model_forward_quat(model: Option<&ModelTransform>) -> Quat {
    match model.and_then(|m| m.forward) {
        Some(ModelForward::PosX) => Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        Some(ModelForward::NegX) => Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2),
        Some(ModelForward::PosZ) => Quat::from_rotation_z(std::f32::consts::PI),
        None | Some(ModelForward::NegZ) => Quat::IDENTITY,
    }
}

fn unit_quat(q: [f32; 4]) -> Quat {
    let raw = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    if raw.length_squared() > 1e-8 {
        raw.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Convert a reference's world NIF orientation `R_ref` into the physics chassis
/// orientation `R_phys = R_ref * R_model^-1` so physics `+Y` aligns with the
/// model's authored nose without snapping on bind.
fn phys_quat_from_ref(ref_rot: [f32; 4], model: Option<&ModelTransform>) -> [f32; 4] {
    let q = (unit_quat(ref_rot) * nif_model_forward_quat(model).conjugate()).normalize();
    [q.x, q.y, q.z, q.w]
}

/// Convert physics chassis orientation `R_phys` back into the reference's world
/// NIF orientation `R_ref = R_phys * R_model` for `sim.world` and static collider restore.
fn ref_quat_from_phys(phys_rot: [f32; 4], model: Option<&ModelTransform>) -> [f32; 4] {
    let q = (unit_quat(phys_rot) * nif_model_forward_quat(model)).normalize();
    [q.x, q.y, q.z, q.w]
}

fn ref_rot_row_major_from_quat(q: [f32; 4]) -> [f32; 9] {
    let unit = unit_quat(q);
    Mat3::from_quat(unit).transpose().to_cols_array()
}

fn ref_angles_from_quat(q: [f32; 4]) -> [f32; 3] {
    ref_angles(&ref_rot_row_major_from_quat(q))
}

fn ref_quat_from_angles(rot_euler: [f32; 3]) -> [f32; 4] {
    let mat_rm = ref_rotation(rot_euler);
    let mat = Mat3::from_cols_array(&mat_rm).transpose();
    Quat::from_mat3(&mat).normalize().to_array()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartTransform {
    pub local_pos: [f32; 3],
    pub local_rot: [f32; 4],
    pub local_scale: [f32; 3],
}

pub(crate) struct VehicleSeatSnapshot {
    pub use_prompt: VehicleUsePrompt,
    pub bound_ref: Option<u32>,
    pub name: String,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub half_extents: [f32; 3],
    pub has_trunk: bool,
    pub seats: Vec<SeatSnapshot>,
}

pub(crate) struct SeatSnapshot {
    pub role: fnv_codemod::phase2d::SeatRole,
    pub local_pos: [f32; 3],
    pub occupant: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct VehicleRenderItem {
    pub token: HandleToken,
    /// The vehicle's body in `PhysState` (to tie its VATS box to it).
    pub phys_id: u32,
    /// Existing placed world reference bound via `vehicle-ref-binding`, if any.
    pub bound_ref: Option<u32>,
    /// True once a bound reference has been validated and initialized with an authoritative pose.
    pub bound_pose_ready: bool,
    /// Initial authoritative world pose recorded when a bound ref was first validated.
    pub bind_origin_pose: Option<([f32; 3], [f32; 4])>,
    pub mod_id: String,
    pub asset: String,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub model: Option<ModelTransform>,
    pub part_transforms: BTreeMap<String, PartTransform>,
    /// It waits in a place the player is not in: neither drawn nor hit.
    pub away: bool,
}

#[derive(Clone, Debug)]
struct LiveVehicle {
    owner: OwnerScope,
    token: HandleToken,
    phys_id: u32,
    bound_ref: Option<u32>,
    bound_is_container: bool,
    suspended_static_ref: Option<u32>,
    bind_retry_frames: u32,
    bind_origin_pose: Option<([f32; 3], [f32; 4])>,
    trunk_base: Option<u32>,
    trunk_id: Option<u32>,
    trunk_world: Option<u64>,
    vehicle_key: String,
    spec: VehicleSpec,
    spawned_in_phys: bool,
    trunk_initialized: bool,
    restored_trunk_items: Vec<SavedVehicleTrunkItem>,
    controls: VehicleControls,
    model: Option<ModelTransform>,
    use_prompt: VehicleUsePrompt,
    power_limit: f32,
    power_dirty: bool,
    pass_through: Option<Vec<u32>>,
    pending_shot_boxes: Option<Vec<fnv_phys::vehicles::ShotBox>>,
    /// What the mod set last, for a body made anew: the two requests above are used up.
    kept_pass_through: Vec<u32>,
    kept_shot_boxes: Vec<fnv_phys::vehicles::ShotBox>,
    ai_drive: Option<AiDriveSpec>,
    ai_drive_dirty: bool,
    pending_forces: Vec<([f32; 3], [f32; 3])>,
    pending_torques: Vec<[f32; 3]>,
    seats: Vec<Option<u32>>,
    part_transforms: BTreeMap<String, PartTransform>,
    last_state: VehicleState,
    /// Where it stands: the player's place when it was spawned, or the save's.
    place: Option<Location>,
}

/// Whether `a` and `b` are one place: an interior is the same from whichever worldspace.
fn same_place(a: Location, b: Location) -> bool {
    a.interior == b.interior && (a.interior.is_some() || a.world == b.world)
}

fn seat_place(at: Location) -> SeatPlace {
    match at.interior {
        Some(cell) => SeatPlace::Interior(FormId(cell)),
        None => SeatPlace::World(FormId(at.world)),
    }
}

#[derive(Clone, Debug)]
struct LiveVehicleJoint {
    owner: OwnerScope,
    token: HandleToken,
    spec: VehicleJointSpec,
    spawned_in_phys: bool,
    target_rest_length: f32,
    winch_dirty: bool,
}

struct PendingDismount {
    actor: u32,
    veh_pos: [f32; 3],
    veh_rot: [f32; 4],
    exit_offset: [f32; 3],
    place: Option<Location>,
}

struct PendingRefRestore {
    world_generation: u64,
    target_ref: u32,
    phys_id: u32,
    final_pos: [f32; 3],
    final_rot: [f32; 4],
    was_suspended: bool,
}

type PendingRefPoseWrite = (u64, u32, [f32; 3], [f32; 4], bool);

#[derive(Default)]
struct Phase2dState {
    world_generation: u64,
    defs: BTreeMap<(String, String), VehicleSpec>,
    model_transforms: BTreeMap<(String, String), ModelTransform>,
    shot_boxes: BTreeMap<(String, String), Vec<fnv_phys::vehicles::ShotBox>>,
    vehicles: BTreeMap<HandleToken, LiveVehicle>,
    joints: BTreeMap<HandleToken, LiveVehicleJoint>,
    phys_to_token: BTreeMap<u32, HandleToken>,
    bound_refs: BTreeMap<u32, HandleToken>,
    pending_mount: Vec<(OwnerScope, HandleToken, u32, u32)>,
    pending_dismount: Vec<(OwnerScope, HandleToken, u32)>,
    pending_trunk_open: Vec<(OwnerScope, HandleToken)>,
    pending_despawn_phys: Vec<u32>,
    pending_restore_refs: Vec<PendingRefRestore>,
    pending_ref_pose_writes: Vec<PendingRefPoseWrite>,
    pending_despawn_joints: Vec<u64>,
    pending_joint_broken_events: Vec<EventV02>,
    pending_cleanup_trunks: Vec<(u32, Option<u32>, Option<u64>)>,
    pending_dismount_actors: Vec<PendingDismount>,
    pending_npc_dismount_poses: Vec<(u32, SeatPose)>,
    /// NPCs a save had in a seat, until they are seen to exist (#11266).
    restored_riders: Vec<(HandleToken, usize, u32)>,
    saved_vehicles: Vec<SavedCodemodVehicle>,
    finished_handles: Vec<(OwnerScope, HandleToken)>,
    next_phys_offset: u32,
    next_trunk_offset: u32,
    holding_player_seat: bool,
    /// The player's place.
    here: Option<Location>,
}

impl Phase2dState {
    fn set_here(&mut self, here: Location) {
        self.here = Some(here);
        for v in self.vehicles.values_mut() {
            v.place.get_or_insert(here);
        }
    }

    /// Whether `v` waits in a place the player is not in.
    fn is_away(&self, v: &LiveVehicle) -> bool {
        self.here.zip(v.place).is_some_and(|(here, place)| !same_place(place, here))
    }

    fn alloc_phys_id(&mut self) -> u32 {
        for _ in 0..MAX_PHYS_SLOTS {
            let id = VEHICLE_PHYS_ID_BASE + (self.next_phys_offset % MAX_PHYS_SLOTS);
            self.next_phys_offset = self.next_phys_offset.wrapping_add(1);
            if !self.phys_to_token.contains_key(&id) {
                return id;
            }
        }
        VEHICLE_PHYS_ID_BASE
    }

    fn alloc_trunk_id(&mut self) -> u32 {
        let span = CODEMOD_VEHICLE_TRUNK_FORM_END - CODEMOD_VEHICLE_TRUNK_FORM_BASE;
        for _ in 0..span {
            let id = CODEMOD_VEHICLE_TRUNK_FORM_BASE + (self.next_trunk_offset % span);
            self.next_trunk_offset = self.next_trunk_offset.wrapping_add(1);
            if !self.vehicles.values().any(|v| v.trunk_base == Some(id))
                && !self.pending_cleanup_trunks.iter().any(|(base, _, _)| *base == id) {
                return id;
            }
        }
        CODEMOD_VEHICLE_TRUNK_FORM_BASE
    }

    fn is_seated(&self, actor: u32) -> bool {
        self.vehicles.values().any(|v| v.seats.contains(&Some(actor)))
    }

    fn retire_joint(&mut self, token: HandleToken, reason: Option<&str>) {
        let Some(j) = self.joints.remove(&token) else {
            return;
        };
        if j.spawned_in_phys {
            self.pending_despawn_joints.push(token.get());
        }
        if let Some(reason_str) = reason {
            self.pending_joint_broken_events.push(EventV02::VehicleJointBroken {
                owner_mod_id: Some(j.owner.mod_id.to_string()),
                handle_token: token.get(),
                vehicle_a_token: j.spec.vehicle_a.get(),
                reason: reason_str.to_owned(),
            });
            self.finished_handles.push((j.owner, token));
        }
    }

    fn retire_vehicle(&mut self, token: HandleToken) {
        let coupled_joints: Vec<HandleToken> = self
            .joints
            .iter()
            .filter(|(_, j)| {
                j.spec.vehicle_a == token
                    || matches!(j.spec.target, VehicleJointTarget::Vehicle(b) if b == token)
            })
            .map(|(&jt, _)| jt)
            .collect();
        for jt in coupled_joints {
            self.retire_joint(jt, Some("endpoint-removed"));
        }
        let Some(v) = self.vehicles.remove(&token) else {
            return;
        };
        self.phys_to_token.remove(&v.phys_id);
        if let Some(bound) = v.bound_ref {
            if self.bound_refs.get(&bound) == Some(&token) {
                self.bound_refs.remove(&bound);
            }
            if v.spawned_in_phys || v.suspended_static_ref.is_some() {
                self.pending_restore_refs.push(PendingRefRestore {
                    world_generation: self.world_generation,
                    target_ref: bound,
                    phys_id: v.phys_id,
                    final_pos: v.last_state.pos,
                    final_rot: ref_quat_from_phys(v.last_state.rot, v.model.as_ref()),
                    was_suspended: v.suspended_static_ref.is_some(),
                });
            }
        } else {
            if v.spawned_in_phys {
                self.pending_despawn_phys.push(v.phys_id);
            }
            if let Some(base) = v.trunk_base {
                self.pending_cleanup_trunks.push((base, v.trunk_id, v.trunk_world));
            }
        }
        for (idx, occ) in v.seats.iter().enumerate() {
            if let Some(actor) = occ {
                let exit = v
                    .spec
                    .seats
                    .get(idx)
                    .map(|s| s.exit_offset)
                    .unwrap_or([-90.0, 0.0, 24.0]);
                self.pending_dismount_actors.push(PendingDismount {
                    actor: *actor,
                    veh_pos: v.last_state.pos,
                    veh_rot: v.last_state.rot,
                    exit_offset: exit,
                    place: v.place,
                });
            }
        }
    }

    fn apply_command(&mut self, owner: OwnerScope, cmd: Phase2dCommand) {
        match cmd {
            Phase2dCommand::DefineVehicle { spec } => {
                let mod_id = owner.mod_id.to_string();
                let mod_count = self
                    .defs
                    .keys()
                    .filter(|(m, _)| m == &mod_id)
                    .count();
                let key = (mod_id, spec.vehicle_key.clone());
                if mod_count < MAX_VEHICLE_DEFS_PER_MOD || self.defs.contains_key(&key) {
                    self.defs.insert(key, spec);
                }
            }
            Phase2dCommand::SetModelTransform {
                vehicle_key,
                transform,
            } => {
                let key = (owner.mod_id.to_string(), vehicle_key);
                if self.defs.contains_key(&key) {
                    self.model_transforms.insert(key, transform);
                }
            }
            Phase2dCommand::SetUsePrompt { token, prompt } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    v.use_prompt = prompt;
                }
            }
            Phase2dCommand::SetPowerLimit { token, limit } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    v.power_limit = limit;
                    v.power_dirty = true;
                }
            }
            Phase2dCommand::SetPassThrough { token, refs } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    v.kept_pass_through = refs.clone();
                    v.pass_through = Some(refs);
                }
            }
            Phase2dCommand::SetShotBoxes { vehicle_key, boxes } => {
                let key = (owner.mod_id.to_string(), vehicle_key);
                if !self.defs.contains_key(&key) {
                    return;
                }
                let boxes: Vec<_> = boxes
                    .into_iter()
                    .map(|b| fnv_phys::vehicles::ShotBox {
                        center: b.center,
                        half_extents: b.half_extents,
                    })
                    .collect();
                for v in self
                    .vehicles
                    .values_mut()
                    .filter(|v| v.owner == owner && v.vehicle_key == key.1)
                {
                    v.kept_shot_boxes = boxes.clone();
                    v.pending_shot_boxes = Some(boxes.clone());
                }
                if boxes.is_empty() {
                    self.shot_boxes.remove(&key);
                } else {
                    self.shot_boxes.insert(key, boxes);
                }
            }
            Phase2dCommand::SpawnVehicle {
                token,
                vehicle_key,
                pos,
                rot,
            } => {
                let mod_id = owner.mod_id.to_string();
                let Some(spec) = self.defs.get(&(mod_id.clone(), vehicle_key.clone())).cloned()
                else {
                    self.finished_handles.push((owner, token));
                    return;
                };
                // Check for saved pose & trunk contents for this (mod_id, vehicle_key).
                let mut spawn_pos = pos;
                let mut spawn_rot = rot;
                let mut restored_trunk_items = Vec::new();
                let mut seats = vec![None; spec.seats.len()];
                let mut place = None;
                if let Some(idx) = self
                    .saved_vehicles
                    .iter()
                    .position(|s| s.mod_id == mod_id && s.vehicle_key == vehicle_key)
                {
                    let saved = self.saved_vehicles.remove(idx);
                    spawn_pos = saved.pos;
                    spawn_rot = saved.rot;
                    place = saved.place.map(|p| Location { world: p.world, interior: p.interior });
                    restored_trunk_items = saved.trunk_items;
                    // Its NPCs are back in their seats; the player's seat is not saved.
                    for s in saved.seats {
                        let slot = seats.get_mut(s.seat as usize).filter(|slot| slot.is_none());
                        if let Some(slot) = slot.filter(|_| s.actor != PLAYER_REF && !self.is_seated(s.actor)) {
                            *slot = Some(s.actor);
                            self.restored_riders.push((token, s.seat as usize, s.actor));
                        }
                    }
                }
                let phys_id = self.alloc_phys_id();
                let trunk_base = spec.trunk_capacity.map(|_| self.alloc_trunk_id());
                let def_key = (mod_id, vehicle_key.clone());
                let model = self.model_transforms.get(&def_key).copied();
                let pending_shot_boxes = self.shot_boxes.get(&def_key).cloned();
                let wheel_count = spec.wheels.len();
                self.phys_to_token.insert(phys_id, token);
                self.vehicles.insert(
                    token,
                    LiveVehicle {
                        owner,
                        token,
                        phys_id,
                        bound_ref: None,
                        bound_is_container: false,
                        suspended_static_ref: None,
                        bind_retry_frames: 0,
                        bind_origin_pose: None,
                        trunk_base,
                        trunk_id: None,
                        trunk_world: None,
                        vehicle_key,
                        spec,
                        spawned_in_phys: false,
                        trunk_initialized: false,
                        restored_trunk_items,
                        model,
                        use_prompt: VehicleUsePrompt::Default,
                        power_limit: 1.0,
                        power_dirty: false,
                        pass_through: None,
                        kept_pass_through: Vec::new(),
                        kept_shot_boxes: pending_shot_boxes.clone().unwrap_or_default(),
                        pending_shot_boxes,
                        controls: VehicleControls::default(),
                        ai_drive: None,
                        ai_drive_dirty: false,
                        pending_forces: Vec::new(),
                        pending_torques: Vec::new(),
                        seats,
                        part_transforms: BTreeMap::new(),
                        last_state: VehicleState {
                            pos: spawn_pos,
                            rot: spawn_rot,
                            wheels: vec![WheelState::default(); wheel_count],
                            ..VehicleState::default()
                        },
                        place,
                    },
                );
            }
            Phase2dCommand::BindRef {
                token,
                vehicle_key,
                target_ref,
            } => {
                if target_ref == 0 || self.bound_refs.contains_key(&target_ref) {
                    self.finished_handles.push((owner, token));
                    return;
                }
                let mod_id = owner.mod_id.to_string();
                let Some(spec) = self.defs.get(&(mod_id.clone(), vehicle_key.clone())).cloned()
                else {
                    self.finished_handles.push((owner, token));
                    return;
                };
                let phys_id = self.alloc_phys_id();
                let model = self
                    .model_transforms
                    .get(&(mod_id.clone(), vehicle_key.clone()))
                    .copied();
                let pending_shot_boxes =
                    self.shot_boxes.get(&(mod_id, vehicle_key.clone())).cloned();
                let seat_count = spec.seats.len();
                let wheel_count = spec.wheels.len();
                self.phys_to_token.insert(phys_id, token);
                self.bound_refs.insert(target_ref, token);
                self.vehicles.insert(
                    token,
                    LiveVehicle {
                        owner,
                        token,
                        phys_id,
                        bound_ref: Some(target_ref),
                        bound_is_container: false,
                        suspended_static_ref: None,
                        bind_retry_frames: 0,
                        bind_origin_pose: None,
                        // Never allocate a synthetic transient trunk for a bound world reference.
                        trunk_base: None,
                        trunk_id: None,
                        trunk_world: None,
                        vehicle_key,
                        spec,
                        spawned_in_phys: false,
                        trunk_initialized: false,
                        restored_trunk_items: Vec::new(),
                        model,
                        use_prompt: VehicleUsePrompt::Default,
                        power_limit: 1.0,
                        power_dirty: false,
                        pass_through: None,
                        kept_pass_through: Vec::new(),
                        kept_shot_boxes: pending_shot_boxes.clone().unwrap_or_default(),
                        pending_shot_boxes,
                        controls: VehicleControls::default(),
                        ai_drive: None,
                        ai_drive_dirty: false,
                        pending_forces: Vec::new(),
                        pending_torques: Vec::new(),
                        seats: vec![None; seat_count],
                        part_transforms: BTreeMap::new(),
                        last_state: VehicleState {
                            pos: [0.0; 3],
                            rot: [0.0, 0.0, 0.0, 1.0],
                            wheels: vec![WheelState::default(); wheel_count],
                            ..VehicleState::default()
                        },
                        place: None,
                    },
                );
            }
            Phase2dCommand::UnbindRef { token } => {
                if self
                    .vehicles
                    .get(&token)
                    .is_some_and(|v| v.owner == owner && v.bound_ref.is_some())
                {
                    self.retire_vehicle(token);
                }
            }
            Phase2dCommand::SetControls { token, controls } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    v.controls = controls;
                    if v.ai_drive.is_some() {
                        v.ai_drive = None;
                        v.ai_drive_dirty = true;
                    }
                }
            }
            Phase2dCommand::ApplyForce {
                token,
                force,
                local_point,
            } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    if v.pending_forces.len() < 16 {
                        v.pending_forces.push((force, local_point));
                    }
                }
            }
            Phase2dCommand::ApplyTorque { token, torque } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    if v.pending_torques.len() < 16 {
                        v.pending_torques.push(torque);
                    }
                }
            }
            Phase2dCommand::SetPartTransform {
                token,
                part_name,
                local_pos,
                local_rot,
                local_scale,
            } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    if v.part_transforms.len() < 64 || v.part_transforms.contains_key(&part_name) {
                        v.part_transforms.insert(
                            part_name,
                            PartTransform {
                                local_pos,
                                local_rot,
                                local_scale,
                            },
                        );
                    }
                }
            }
            Phase2dCommand::MountActor {
                token,
                seat_index,
                actor,
            } => {
                if self.pending_mount.len() < MAX_PENDING_MOUNTS {
                    self.pending_mount.push((owner, token, seat_index, actor));
                }
            }
            Phase2dCommand::DismountActor { token, actor } => {
                if self.pending_dismount.len() < MAX_PENDING_DISMOUNTS {
                    self.pending_dismount.push((owner, token, actor));
                }
            }
            Phase2dCommand::OpenVehicleTrunk { token } => {
                if self.pending_trunk_open.len() < MAX_PENDING_TRUNK_OPENS {
                    self.pending_trunk_open.push((owner, token));
                }
            }
            Phase2dCommand::AiDriveTo { token, spec } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    v.ai_drive = Some(spec);
                    v.ai_drive_dirty = true;
                }
            }
            Phase2dCommand::ClearAiDrive { token } => {
                if let Some(v) = self.vehicles.get_mut(&token).filter(|v| v.owner == owner) {
                    v.ai_drive = None;
                    v.ai_drive_dirty = true;
                }
            }
            Phase2dCommand::AttachVehicleJoint { token, spec } => {
                let target_rest_length = spec.rest_length;
                self.joints.insert(
                    token,
                    LiveVehicleJoint {
                        owner,
                        token,
                        spec,
                        spawned_in_phys: false,
                        target_rest_length,
                        winch_dirty: false,
                    },
                );
            }
            Phase2dCommand::DetachVehicleJoint { token } => {
                self.retire_joint(token, None);
            }
            Phase2dCommand::SetWinchLength { token, rest_length } => {
                if let Some(j) = self.joints.get_mut(&token).filter(|j| j.owner == owner) {
                    if matches!(j.spec.kind, VehicleJointKind::Winch) {
                        j.target_rest_length = rest_length;
                        j.winch_dirty = true;
                    }
                }
            }
        }
    }

    fn apply_scope(&mut self, event: ScopeEvent) {
        match event {
            ScopeEvent::HandlesReleased { released, .. } => {
                for (tok, _) in released {
                    self.retire_joint(tok, None);
                    self.retire_vehicle(tok);
                }
            }
            ScopeEvent::OwnerRetired { owner, .. } => {
                let joints_to_retire: Vec<HandleToken> = self
                    .joints
                    .values()
                    .filter(|j| j.owner == owner)
                    .map(|j| j.token)
                    .collect();
                for jtok in joints_to_retire {
                    self.retire_joint(jtok, None);
                }
                let to_retire: Vec<HandleToken> = self
                    .vehicles
                    .values()
                    .filter(|v| v.owner == owner)
                    .map(|v| v.token)
                    .collect();
                for tok in to_retire {
                    self.retire_vehicle(tok);
                }
                self.model_transforms
                    .retain(|(m, _), _| m.as_str() != owner.mod_id.as_ref());
                self.shot_boxes
                    .retain(|(m, _), _| m.as_str() != owner.mod_id.as_ref());
                self.defs
                    .retain(|(m, _), _| m.as_str() != owner.mod_id.as_ref());
                self.pending_mount.retain(|(o, _, _, _)| o != &owner);
                self.pending_dismount.retain(|(o, _, _)| o != &owner);
                self.pending_trunk_open.retain(|(o, _)| o != &owner);
            }
            _ => {}
        }
    }
}

#[derive(Resource, Clone, Default)]
pub struct Phase2dBridge {
    inner: Arc<Mutex<Phase2dState>>,
}

impl Phase2dBridge {
    pub(crate) fn vehicles_snapshot(&self) -> Vec<VehicleSeatSnapshot> {
        let st = self.lock();
        st.vehicles
            .values()
            .filter(|v| !st.is_away(v))
            .map(|v| VehicleSeatSnapshot {
                use_prompt: v.use_prompt.clone(),
                bound_ref: v.bound_ref,
                name: v.spec.name.clone(),
                pos: v.last_state.pos,
                rot: v.last_state.rot,
                half_extents: v.spec.half_extents,
                has_trunk: if v.bound_ref.is_some() {
                    v.bound_is_container
                } else {
                    v.spec.trunk_capacity.is_some()
                },
                seats: v
                    .spec
                    .seats
                    .iter()
                    .zip(&v.seats)
                    .map(|(seat, &occupant)| SeatSnapshot {
                        role: seat.role,
                        local_pos: seat.local_pos,
                        occupant,
                    })
                    .collect(),
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn test_trunk_id(&self, token: HandleToken) -> Option<u32> {
        self.lock().vehicles.get(&token).and_then(|v| v.trunk_id)
    }

    #[doc(hidden)]
    pub fn test_set_vehicle_pose(&self, token: HandleToken, pos: [f32; 3], rot: [f32; 4]) {
        if let Some(v) = self.lock().vehicles.get_mut(&token) {
            v.last_state.pos = pos;
            v.last_state.rot = rot;
            if v.bound_ref.is_some() && v.bind_origin_pose.is_none() {
                v.bind_origin_pose = Some((pos, rot));
            }
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Phase2dState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn render_snapshot(&self) -> Vec<VehicleRenderItem> {
        let st = self.lock();
        st.vehicles
            .values()
            .map(|v| VehicleRenderItem {
                token: v.token,
                phys_id: v.phys_id,
                bound_ref: v.bound_ref,
                bound_pose_ready: v.bound_ref.is_none() || v.bind_origin_pose.is_some(),
                bind_origin_pose: v.bind_origin_pose,
                mod_id: v.owner.mod_id.to_string(),
                model: v.model,
                asset: v.spec.asset.clone(),
                pos: v.last_state.pos,
                rot: v.last_state.rot,
                part_transforms: v.part_transforms.clone(),
                away: st.is_away(v),
            })
            .collect()
    }

    /// The player is in `here`. A vehicle just spawned stands in the player's place.
    pub fn set_here(&self, here: Location) {
        self.lock().set_here(here);
    }

    /// Snapshot live 2D.1 vehicle joint endpoint segments `(anchor_a_world, anchor_b_world)`
    /// for Pillar 7 (`3G`) DevTools wireframe gizmos.
    pub fn snapshot_joint_segments(&self) -> Vec<([f32; 3], [f32; 3])> {
        let st = self.lock();
        let mut out = Vec::new();
        for joint in st.joints.values() {
            let Some(va) = st.vehicles.get(&joint.spec.vehicle_a).filter(|v| !st.is_away(v)) else {
                continue;
            };
            let pa = [
                va.last_state.pos[0] + joint.spec.anchor_a[0],
                va.last_state.pos[1] + joint.spec.anchor_a[1],
                va.last_state.pos[2] + joint.spec.anchor_a[2],
            ];
            let pb = match joint.spec.target {
                fnv_codemod::phase2d::VehicleJointTarget::Vehicle(tok_b) => {
                    let Some(vb) = st.vehicles.get(&tok_b) else {
                        continue;
                    };
                    [
                        vb.last_state.pos[0] + joint.spec.anchor_b[0],
                        vb.last_state.pos[1] + joint.spec.anchor_b[1],
                        vb.last_state.pos[2] + joint.spec.anchor_b[2],
                    ]
                }
                fnv_codemod::phase2d::VehicleJointTarget::WorldRef(_) => joint.spec.anchor_b,
            };
            out.push((pa, pb));
        }
        out
    }

    pub fn report_load_failed(&self, token: HandleToken) {
        let mut st = self.lock();
        if let Some(owner) = st.vehicles.get(&token).map(|v| v.owner.clone()) {
            st.finished_handles.push((owner, token));
            st.retire_vehicle(token);
        }
    }

    /// Retire a bound vehicle whose world visual entity disappeared (e.g. cell streamed out),
    /// releasing its Rapier body and reclaiming the handle cleanly.
    pub fn report_bound_visual_lost(&self, token: HandleToken) {
        let mut st = self.lock();
        if let Some(owner) = st
            .vehicles
            .get(&token)
            .filter(|v| v.bound_ref.is_some())
            .map(|v| v.owner.clone())
        {
            st.finished_handles.push((owner, token));
            st.retire_vehicle(token);
        }
    }

    pub fn build_save_section(&self, sim: &nvf_play::sim::SimState) -> Option<CodemodVehiclesSection> {
        let st = self.lock();
        let mut vehicles: Vec<SavedCodemodVehicle> = Vec::new();
        for v in st.vehicles.values() {
            if v.bound_ref.is_some() {
                continue;
            }
            if vehicles.len() >= fnv_save::MAX_CODEMOD_SAVED_VEHICLES {
                break;
            }
            if !is_valid_saved_vehicle_pose(v.last_state.pos, v.last_state.rot) {
                warn!(
                    "codemod[vehicles]: omitting vehicle {}:{} from save due to non-finite or overflowing pose (pos={:?}, rot={:?})",
                    v.owner.mod_id, v.vehicle_key, v.last_state.pos, v.last_state.rot
                );
                continue;
            }
            let mut trunk_items = Vec::new();
            if v.trunk_base.is_some() {
                if !v.trunk_initialized {
                    trunk_items = v
                        .restored_trunk_items
                        .iter()
                        .take(fnv_save::MAX_CODEMOD_TRUNK_ITEMS)
                        .cloned()
                        .collect();
                } else if let Some(Ok(inv)) = v.trunk_id.map(|tid| sim.world.inspect_inventory(FormId(tid))) {
                    for (item_id, count) in inv.iter() {
                        if item_id.0 != 0 && count > 0 {
                            trunk_items.push(SavedVehicleTrunkItem {
                                item: item_id.0,
                                count: count as u32,
                            });
                            if trunk_items.len() >= fnv_save::MAX_CODEMOD_TRUNK_ITEMS {
                                break;
                            }
                        }
                    }
                }
            }
            // Who is in no save (the player aside, a mod's own references) has no seat in it.
            let kept = |a: u32| a != PLAYER_REF && !fnv_save::is_codemod_runtime_form(a) && !sim.world.is_transient_reference(FormId(a));
            let seats = v
                .seats
                .iter()
                .enumerate()
                .filter_map(|(seat, actor)| Some(SavedVehicleSeat { seat: seat as u32, actor: actor.filter(|a| kept(*a))? }))
                .take(fnv_save::MAX_CODEMOD_SAVED_SEATS)
                .collect();
            vehicles.push(SavedCodemodVehicle {
                mod_id: v.owner.mod_id.to_string(),
                vehicle_key: v.vehicle_key.clone(),
                pos: v.last_state.pos,
                rot: v.last_state.rot,
                trunk_items,
                seats,
                place: v.place.map(|p| SavedVehiclePlace { world: p.world, interior: p.interior }),
            });
        }
        // Preserve inert tombstones for uninstalled mods within remaining budget.
        for saved in &st.saved_vehicles {
            if vehicles.len() >= fnv_save::MAX_CODEMOD_SAVED_VEHICLES {
                break;
            }
            if !is_valid_saved_vehicle_pose(saved.pos, saved.rot) {
                warn!(
                    "codemod[vehicles]: omitting saved vehicle tombstone {}:{} from save due to non-finite or overflowing pose (pos={:?}, rot={:?})",
                    saved.mod_id, saved.vehicle_key, saved.pos, saved.rot
                );
                continue;
            }
            if !vehicles
                .iter()
                .any(|v| v.mod_id == saved.mod_id && v.vehicle_key == saved.vehicle_key)
            {
                let mut entry = saved.clone();
                entry.trunk_items.truncate(fnv_save::MAX_CODEMOD_TRUNK_ITEMS);
                vehicles.push(entry);
            }
        }
        if vehicles.is_empty() {
            return None;
        }
        Some(CodemodVehiclesSection {
            version: CodemodVehiclesSection::CURRENT_VERSION,
            vehicles,
        })
    }

    pub fn restore_from_save(&self, section: Option<CodemodVehiclesSection>) {
        let mut st = self.lock();
        st.world_generation = st.world_generation.wrapping_add(1);
        let active_joints: Vec<HandleToken> = st.joints.keys().copied().collect();
        for jtok in active_joints {
            st.retire_joint(jtok, None);
        }
        let mut old_bound_phys = std::collections::BTreeSet::new();
        for v in st.vehicles.values() {
            if v.bound_ref.is_some() && v.spawned_in_phys {
                old_bound_phys.insert(v.phys_id);
            }
        }
        old_bound_phys.extend(st.pending_restore_refs.iter().map(|r| r.phys_id));
        let active: Vec<HandleToken> = st.vehicles.keys().copied().collect();
        for tok in active {
            st.retire_vehicle(tok);
        }
        // Drop all outgoing bound-ref restore & pose writeback entries so poses from the
        // previous save never contaminate the newly loaded world, while still despawning
        // every outgoing Rapier vehicle body (including ones already retired into
        // `pending_restore_refs`) (R2-H01, R3-M03).
        old_bound_phys.extend(st.pending_restore_refs.iter().map(|r| r.phys_id));
        st.pending_restore_refs.clear();
        st.pending_ref_pose_writes.clear();
        for pid in old_bound_phys {
            if !st.pending_despawn_phys.contains(&pid) {
                st.pending_despawn_phys.push(pid);
            }
        }
        st.bound_refs.clear();
        st.model_transforms.clear();
        st.shot_boxes.clear();
        st.defs.clear();
        st.pending_mount.clear();
        st.pending_dismount.clear();
        st.pending_trunk_open.clear();
        st.pending_joint_broken_events.clear();
        st.pending_dismount_actors.clear();
        st.pending_npc_dismount_poses.clear();
        st.restored_riders.clear();
        st.holding_player_seat = false;
        st.saved_vehicles = section.map(|s| s.vehicles).unwrap_or_default();
    }
}

impl Phase2dHost for Phase2dBridge {
    fn apply_actions(&self, actions: &[Phase2dAction]) {
        let mut st = self.lock();
        for action in actions {
            match action {
                Phase2dAction::Command { owner, command } => {
                    st.apply_command(owner.clone(), command.clone());
                }
                Phase2dAction::Scope(ev) => st.apply_scope(ev.clone()),
            }
        }
    }

    fn get_vehicle_state(
        &self,
        owner: &OwnerScope,
        token: HandleToken,
    ) -> Result<VehicleState, String> {
        let st = self.lock();
        let v = st
            .vehicles
            .get(&token)
            .filter(|v| &v.owner == owner)
            .ok_or_else(|| format!("vehicle handle {} not found", token.get()))?;
        Ok(v.last_state.clone())
    }

    fn power_limit(&self, owner: &OwnerScope, token: HandleToken) -> Result<f32, String> {
        self.lock()
            .vehicles
            .get(&token)
            .filter(|v| &v.owner == owner)
            .map(|v| v.power_limit)
            .ok_or_else(|| "unknown vehicle".into())
    }

    fn steering(&self, owner: &OwnerScope, token: HandleToken) -> Result<f32, String> {
        let st = self.lock();
        let v = st
            .vehicles
            .get(&token)
            .filter(|v| &v.owner == owner)
            .ok_or_else(|| "unknown vehicle".to_owned())?;
        let local = v.ai_drive.is_none()
            && v.spec.seats.iter().zip(&v.seats).any(|(seat, actor)| {
                seat.role == fnv_codemod::phase2d::SeatRole::Driver && *actor == Some(PLAYER_REF)
            });
        Ok(if local { v.controls.steer } else { 0.0 })
    }

    fn validate_mount(
        &self,
        owner: &OwnerScope,
        token: HandleToken,
        seat_index: u32,
        actor: u32,
    ) -> Result<(), String> {
        let st = self.lock();
        let Some(v) = st.vehicles.get(&token).filter(|v| &v.owner == owner) else {
            // Vehicle may have been spawned in the same still-open transaction.
            return Ok(());
        };
        let Some(slot) = v.seats.get(seat_index as usize) else {
            return Err(format!(
                "seat_index {seat_index} out of range for vehicle '{}' ({} seats)",
                v.vehicle_key,
                v.seats.len()
            ));
        };
        if let Some(existing) = *slot {
            if existing != actor {
                return Err(format!("seat {seat_index} is already occupied"));
            }
        }
        Ok(())
    }

    fn validate_open_trunk(&self, owner: &OwnerScope, token: HandleToken) -> Result<(), String> {
        let st = self.lock();
        let Some(v) = st.vehicles.get(&token).filter(|v| &v.owner == owner) else {
            return Ok(());
        };
        if let Some(bound_ref) = v.bound_ref {
            if !v.bound_is_container {
                return Err(format!(
                    "bound reference {bound_ref:#x} for vehicle '{}' is not a container (CONT)",
                    v.vehicle_key
                ));
            }
            return Ok(());
        }
        if v.trunk_base.is_none() {
            return Err(format!("vehicle '{}' has no trunk configured", v.vehicle_key));
        }
        Ok(())
    }

    fn validate_winch_joint(&self, owner: &OwnerScope, token: HandleToken) -> Result<(), String> {
        let st = self.lock();
        let Some(j) = st.joints.get(&token).filter(|j| &j.owner == owner) else {
            return Ok(());
        };
        if !matches!(j.spec.kind, VehicleJointKind::Winch) {
            return Err("set_winch_length requires a winch joint".into());
        }
        Ok(())
    }

    fn drain_finished_handles(&self) -> Vec<(OwnerScope, HandleToken)> {
        let mut st = self.lock();
        std::mem::take(&mut st.finished_handles)
    }

    fn is_ref_bound(&self, target_ref: u32) -> bool {
        self.lock().bound_refs.contains_key(&target_ref)
    }

    fn has_definition(&self, owner: &OwnerScope, vehicle_key: &str) -> bool {
        self.lock()
            .defs
            .contains_key(&(owner.mod_id.to_string(), vehicle_key.to_owned()))
    }

    fn definition_count(&self, owner: &OwnerScope) -> usize {
        let mod_id = owner.mod_id.as_ref();
        self.lock()
            .defs
            .keys()
            .filter(|(m, _)| m.as_str() == mod_id)
            .count()
    }
}

fn is_valid_saved_vehicle_pose(pos: [f32; 3], rot: [f32; 4]) -> bool {
    let rot_len_sq =
        rot[0] * rot[0] + rot[1] * rot[1] + rot[2] * rot[2] + rot[3] * rot[3];
    pos.iter().all(|x| x.is_finite())
        && rot.iter().all(|x| x.is_finite())
        && rot_len_sq.is_finite()
}

fn rotate_vec3_by_quat(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let raw = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    let quat = if raw.length_squared() > 1e-8 {
        raw.normalize()
    } else {
        Quat::IDENTITY
    };
    let r = quat * Vec3::from_array(v);
    [r.x, r.y, r.z]
}

fn transform_point(pos: [f32; 3], rot: [f32; 4], local: [f32; 3]) -> [f32; 3] {
    let r = rotate_vec3_by_quat(rot, local);
    [pos[0] + r[0], pos[1] + r[1], pos[2] + r[2]]
}

/// The compass heading of a vehicle: the way its front (+Y) points.
fn vehicle_heading(rot: [f32; 4]) -> f32 {
    let [x, y, _] = rotate_vec3_by_quat(rot, [0.0, 1.0, 0.0]);
    x.atan2(y)
}

fn to_phys_spawn_spec(spec: &VehicleSpec, pos: [f32; 3], rot: [f32; 4]) -> VehicleSpawnSpec {
    let t = spec.tuning.unwrap_or_default();
    VehicleSpawnSpec {
        drive_kind: match spec.drive_kind {
            DriveKind::Wheeled => PhysDriveKind::Wheeled,
            DriveKind::Bike => PhysDriveKind::Bike,
            DriveKind::HoverBoat => PhysDriveKind::HoverBoat,
            DriveKind::VtolAircraft => PhysDriveKind::VtolAircraft,
        },
        mass: spec.mass,
        half_extents: spec.half_extents,
        com_offset: spec.com_offset,
        wheels: spec
            .wheels
            .iter()
            .map(|w| PhysWheelSpec {
                mount: w.mount,
                radius: w.radius,
                travel: w.travel,
                stiffness: w.stiffness,
                damping: w.damping,
                steerable: w.steerable,
                driven: w.driven,
                max_steer_rad: w.max_steer_rad,
                grip: w.grip,
            })
            .collect(),
        tuning: PhysVehicleTuning {
            engine_force: t.engine_force,
            brake_force: t.brake_force,
            max_speed_units: t.max_speed_units,
            anti_roll: t.anti_roll,
            bike_lean_max_rad: t.bike_lean_max_rad,
            hover_height: t.hover_height,
            buoyancy_strength: t.buoyancy_strength,
            vtol_lift_force: t.vtol_lift_force,
            vtol_torque: t.vtol_torque,
            linear_drag: t.linear_drag,
            angular_drag: t.angular_drag,
            impact_threshold: fnv_phys::vehicles::DEFAULT_IMPACT_IMPULSE_NS,
        },
        position: pos,
        rotation: rot,
    }
}

fn find_safe_dismount_spot(
    phys: &mut nvf_play::phys::PhysState,
    veh_pos: [f32; 3],
    veh_rot: [f32; 4],
    exit_offset: [f32; 3],
) -> [f32; 3] {
    let candidates = [
        transform_point(veh_pos, veh_rot, exit_offset),
        transform_point(veh_pos, veh_rot, [-exit_offset[0], exit_offset[1], exit_offset[2]]),
        transform_point(veh_pos, veh_rot, [0.0, -140.0, 24.0]),
        transform_point(veh_pos, veh_rot, [0.0, 0.0, 96.0]),
    ];
    if let Some(ch) = phys.player.as_ref() {
        for cand in candidates {
            if let Ok(spot) = phys.world.character_spot(ch, cand) {
                return spot;
            }
        }
    }
    candidates[0]
}

fn reconcile_bound_ref_suspension(v: &mut LiveVehicle, phys: &mut nvf_play::phys::PhysState) {
    let Some(bound) = v.bound_ref else {
        return;
    };
    if phys.world.has_active_ref_collision(bound) {
        let (ref_pos, rot_mat) = phys.ref_built_pose(bound).unwrap_or_else(|| {
            let ref_rot = ref_quat_from_phys(v.last_state.rot, v.model.as_ref());
            (v.last_state.pos, ref_rot_row_major_from_quat(ref_rot))
        });
        if phys.world.suspend_ref_collision(bound, ref_pos, &rot_mat) {
            v.suspended_static_ref = Some(bound);
        }
    } else if phys.world.is_ref_collision_suspended(bound) {
        v.suspended_static_ref = Some(bound);
    }
}

/// Pre-physics sync: spawn/despawn vehicle bodies in `PhysWorld`, push controls/forces/torques,
/// and apply pending mount/dismount transitions (updating `PlayerSeat`).
pub(crate) fn pre_physics_vehicles(
    bridge: Option<Res<Phase2dBridge>>,
    p2c: Option<Res<crate::codemod_p2c::Phase2cBridge>>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    phys: Option<ResMut<nvf_play::phys::PhysState>>,
    staged: Option<ResMut<nvf_play::phys::StagedPhys>>,
    mut seat: ResMut<nvf_play::furniture::PlayerSeat>,
    mut player: ResMut<nvf_play::player::Player>,
) {
    let Some(bridge) = bridge else { return };
    let Some(mut phys) = phys else { return };
    let mut st = bridge.lock();

    let resolve_actor = |raw: u32| -> u32 {
        if raw == PLAYER_REF {
            return PLAYER_REF;
        }
        p2c.as_deref()
            .map(|b| b.resolve_world_ref(raw))
            .unwrap_or(raw)
    };

    let here = phys.location();
    st.set_here(here);

    // 1. Remove retired vehicle joints and rigid bodies from PhysWorld, restore bound refs,
    // and clean up the place beyond a seamless door.
    let (gone_joints, gone) = (std::mem::take(&mut st.pending_despawn_joints), std::mem::take(&mut st.pending_despawn_phys));
    for &jid in &gone_joints {
        phys.world.remove_vehicle_joint(jid);
    }
    for &pid in &gone {
        phys.world.remove_vehicle(pid);
    }
    let current_gen = st.world_generation;
    let restores = std::mem::take(&mut st.pending_restore_refs);
    for r in restores {
        phys.world.remove_vehicle(r.phys_id);
        if r.world_generation != current_gen {
            continue;
        }
        if r.was_suspended {
            let rot_mat = ref_rot_row_major_from_quat(r.final_rot);
            phys.world
                .restore_ref_collision_at(r.target_ref, r.final_pos, &rot_mat);
        }
        if r.final_pos.iter().all(|c| c.is_finite())
            && r.final_rot.iter().all(|c| c.is_finite())
        {
            st.pending_ref_pose_writes.push((
                r.world_generation,
                r.target_ref,
                r.final_pos,
                r.final_rot,
                true,
            ));
        }
    }
    if !(gone_joints.is_empty() && gone.is_empty() && st.vehicles.is_empty()) {
        if let Some(beyond) = staged.and_then(|s| s.into_inner().0.as_deref_mut()) {
            for &jid in &gone_joints {
                beyond.world.remove_vehicle_joint(jid);
            }
            for &pid in &gone {
                beyond.world.remove_vehicle(pid);
            }
            for v in st.vehicles.values() {
                if beyond.world.vehicle_state(v.phys_id).is_none() {
                    continue;
                }
                if st.is_away(v) {
                    beyond.world.hold_vehicle(v.phys_id);
                } else {
                    // Left over from another way out of there: its body is in this world.
                    beyond.world.remove_vehicle(v.phys_id);
                }
            }
            beyond.world.drain_vehicle_joints_broken();
        }
    }

    // 2. Spawn new vehicles into PhysWorld and push controls/AI/forces/torques. One whose
    // place the player is not in has no body before the player is there; one whose body
    // went with the physics world of a place left by a seamless door gets a new one.
    let mut new_bodies = BTreeSet::new();
    let tokens: Vec<HandleToken> = st.vehicles.keys().copied().collect();
    for tok in tokens {
        enum BindCheck {
            NotBound,
            Ready {
                pos: [f32; 3],
                rot_quat: [f32; 4],
                is_container: bool,
            },
            Retry,
            Retire(&'static str),
        }
        let check = match st.vehicles.get(&tok).and_then(|v| {
            if !v.spawned_in_phys {
                v.bound_ref
            } else {
                None
            }
        }) {
            None => BindCheck::NotBound,
            Some(target_ref) => match sim.as_deref() {
                None => BindCheck::Retry,
                Some(sim_ref) => {
                    let fid = FormId(target_ref);
                    let resolved = if let Some(r) = sim_ref.world.peek(fid) {
                        if r.deleted() || !sim_ref.world.is_enabled(fid).unwrap_or(r.enabled()) {
                            Err("bound reference is disabled or deleted")
                        } else {
                            Ok((r.base, r.pos, r.rot))
                        }
                    } else if let Some(p) = sim_ref.refs.get(fid) {
                        if !sim_ref
                            .world
                            .is_enabled(fid)
                            .unwrap_or(!p.initially_disabled())
                        {
                            Err("bound reference is disabled")
                        } else {
                            Ok((p.base, p.pos, p.rot))
                        }
                    } else {
                        Err("bound reference does not exist in world")
                    };
                    match resolved {
                        Err(reason) => BindCheck::Retire(reason),
                        Ok((base, pos, rot_euler)) => {
                            if !pos.iter().all(|c| c.is_finite())
                                || !rot_euler.iter().all(|c| c.is_finite())
                            {
                                BindCheck::Retire("bound reference pose is non-finite")
                            } else {
                                let is_container = sim_ref
                                    .forms
                                    .get(base)
                                    .is_some_and(|b| &b.sig == b"CONT");
                                BindCheck::Ready {
                                    pos,
                                    rot_quat: ref_quat_from_angles(rot_euler),
                                    is_container,
                                }
                            }
                        }
                    }
                }
            },
        };
        match check {
            BindCheck::Retry => {
                let retire_now = if let Some(v) = st.vehicles.get_mut(&tok) {
                    v.bind_retry_frames = v.bind_retry_frames.saturating_add(1);
                    if v.bind_retry_frames >= MAX_BIND_RETRY_FRAMES {
                        Some((v.owner.clone(), v.bound_ref))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((owner, bound)) = retire_now {
                    warn!(
                        "codemod[vehicles]: retiring bound ref {:?} after waiting {MAX_BIND_RETRY_FRAMES} frames without SimState",
                        bound
                    );
                    st.finished_handles.push((owner, tok));
                    st.retire_vehicle(tok);
                }
                continue;
            }
            BindCheck::Retire(reason) => {
                if let Some((owner, bound)) = st
                    .vehicles
                    .get(&tok)
                    .map(|v| (v.owner.clone(), v.bound_ref))
                {
                    warn!("codemod[vehicles]: retiring bound ref {:?}: {reason}", bound);
                    st.finished_handles.push((owner, tok));
                    st.retire_vehicle(tok);
                }
                continue;
            }
            BindCheck::Ready {
                pos,
                rot_quat,
                is_container,
            } => {
                if let Some(v) = st.vehicles.get_mut(&tok) {
                    let phys_rot = phys_quat_from_ref(rot_quat, v.model.as_ref());
                    v.last_state.pos = pos;
                    v.last_state.rot = phys_rot;
                    v.bind_origin_pose = Some((pos, phys_rot));
                    v.bound_is_container = is_container;
                }
            }
            BindCheck::NotBound => {}
        }

        let Some(v) = st.vehicles.get_mut(&tok) else { continue };
        let mut just_spawned = false;
        if !same_place(*v.place.get_or_insert(here), here) {
            // Pushes do not add up while it waits, as on a held body.
            v.pending_forces.clear();
            v.pending_torques.clear();
            continue;
        }
        if phys.world.vehicle_state(v.phys_id).is_none() {
            v.spawned_in_phys = false;
        }
        if !v.spawned_in_phys {
            let spawn_spec = to_phys_spawn_spec(&v.spec, v.last_state.pos, v.last_state.rot);
            match phys.world.add_vehicle(v.phys_id, spawn_spec) {
                Ok(()) => {
                    v.spawned_in_phys = true;
                    just_spawned = true;
                    new_bodies.insert(tok);
                    // The body knows nothing of what was set on one before it.
                    v.power_dirty = true;
                    v.pass_through.get_or_insert_with(|| v.kept_pass_through.clone());
                    v.pending_shot_boxes.get_or_insert_with(|| v.kept_shot_boxes.clone());
                    if let Some(bound) = v.bound_ref {
                        phys.world.set_vehicle_world_ref(v.phys_id, Some(bound));
                        phys.world.set_vehicle_own_refs(v.phys_id, [bound]);
                    }
                }
                Err(e) => {
                    warn!("codemod[vehicles]: failed to spawn physics body for {}: {e}", v.vehicle_key);
                    let owner = v.owner.clone();
                    st.finished_handles.push((owner, tok));
                    st.retire_vehicle(tok);
                    continue;
                }
            }
        }
        reconcile_bound_ref_suspension(v, &mut phys);
        let exclusions = match p2c.as_deref() {
            Some(bridge) => bridge.take_vehicle_exclusions(&mut v.pass_through),
            None => v.pass_through.take(),
        };
        if let Some(mut refs) = exclusions {
            if let Some(bound) = v.bound_ref {
                if !refs.contains(&bound) {
                    refs.push(bound);
                }
            }
            phys.world.set_vehicle_pass_through(v.phys_id, refs);
        } else if just_spawned {
            if let Some(bound) = v.bound_ref {
                phys.world.set_vehicle_pass_through(v.phys_id, [bound]);
            }
        }
        if v.power_dirty {
            phys.world.set_vehicle_power_limit(v.phys_id, v.power_limit);
            v.power_dirty = false;
        }
        if let Some(boxes) = v.pending_shot_boxes.take() {
            phys.world.set_vehicle_shot_boxes(v.phys_id, &boxes);
        }
        if just_spawned || v.ai_drive_dirty {
            v.ai_drive_dirty = false;
            if let Some(ref ai) = v.ai_drive {
                let _ = phys.world.set_vehicle_ai_drive(
                    v.phys_id,
                    PhysVehicleAiDrive {
                        waypoints: ai.waypoints.clone(),
                        max_speed_kmh: ai.max_speed,
                        loop_route: ai.loop_route,
                        arrival_radius: ai.arrival_radius,
                        cruise_altitude: ai.cruise_altitude,
                        current_waypoint: 0,
                        completed: false,
                    },
                );
            } else {
                phys.world.clear_vehicle_ai_drive(v.phys_id);
            }
        }
        if v.ai_drive.is_none() {
            let controls = PhysVehicleControls {
                throttle: v.controls.throttle,
                steer: v.controls.steer,
                brake: v.controls.brake,
                handbrake: v.controls.handbrake,
                pitch: v.controls.pitch,
                roll: v.controls.roll,
                lift: v.controls.lift,
            };
            phys.world.set_vehicle_controls(v.phys_id, controls);
        }
        for (f, lp) in v.pending_forces.drain(..) {
            let _ = phys.world.apply_vehicle_force(v.phys_id, f, lp);
        }
        for t in v.pending_torques.drain(..) {
            let _ = phys.world.apply_vehicle_torque(v.phys_id, t);
        }
    }

    // A joint of an earlier body went with that body: it is made again.
    for j in st.joints.values_mut().filter(|j| j.spawned_in_phys) {
        let b = match j.spec.target {
            VehicleJointTarget::Vehicle(b) => Some(b),
            VehicleJointTarget::WorldRef(_) => None,
        };
        if new_bodies.contains(&j.spec.vehicle_a) || b.is_some_and(|b| new_bodies.contains(&b)) {
            (j.spawned_in_phys, j.winch_dirty) = (false, matches!(j.spec.kind, VehicleJointKind::Winch));
        }
    }

    // 2b. Spawn new vehicle joints & apply winch length updates into PhysWorld. A joint
    // waits while a vehicle of it waits without a body here.
    let joint_tokens: Vec<HandleToken> = st.joints.keys().copied().collect();
    for jtok in joint_tokens {
        let Some((spec, spawned, target_len, winch_dirty)) = st
            .joints
            .get(&jtok)
            .map(|j| (j.spec, j.spawned_in_phys, j.target_rest_length, j.winch_dirty))
        else {
            continue;
        };
        let Some(a) = st.vehicles.get(&spec.vehicle_a) else {
            warn!("codemod[vehicles]: retiring joint {} because endpoint is missing", jtok.get());
            st.retire_joint(jtok, Some("endpoint-removed"));
            continue;
        };
        let has_body = |v: &LiveVehicle| v.spawned_in_phys && phys.world.vehicle_state(v.phys_id).is_some();
        let mut waits = !has_body(a);
        let target_phys = match spec.target {
            VehicleJointTarget::Vehicle(vb) => {
                let Some(b) = st.vehicles.get(&vb) else {
                    warn!("codemod[vehicles]: retiring joint {} because endpoint is missing", jtok.get());
                    st.retire_joint(jtok, Some("endpoint-removed"));
                    continue;
                };
                if a.place.zip(b.place).is_some_and(|(a, b)| !same_place(a, b)) {
                    warn!("codemod[vehicles]: retiring joint {} between vehicles in two places", jtok.get());
                    st.retire_joint(jtok, Some("invalid-target"));
                    continue;
                }
                waits |= !has_body(b);
                PhysVehicleJointTarget::Vehicle(b.phys_id)
            }
            VehicleJointTarget::WorldRef(raw) => {
                // While the vehicle waits, the reference is not loaded either; whether a new
                // body waits is only known once it has been here a frame (`hold_vehicles`).
                waits |= !spawned && (phys.world.vehicle_held(a.phys_id) || new_bodies.contains(&spec.vehicle_a));
                PhysVehicleJointTarget::WorldRef(p2c.as_deref().map(|b| b.resolve_world_ref(raw)).unwrap_or(raw))
            }
        };
        let va_phys = a.phys_id;
        if waits {
            continue;
        }
        if !spawned {
            let phys_spec = PhysVehicleJointSpec {
                kind: match spec.kind {
                    VehicleJointKind::Hitch => PhysVehicleJointKind::Hitch,
                    VehicleJointKind::TowChain => PhysVehicleJointKind::TowChain,
                    VehicleJointKind::Winch => PhysVehicleJointKind::Winch,
                },
                vehicle_a: va_phys,
                target: target_phys,
                anchor_a: spec.anchor_a,
                anchor_b: spec.anchor_b,
                rest_length: spec.rest_length,
                break_force: spec.break_force,
                winch_speed: spec.winch_speed,
            };
            match phys.world.add_vehicle_joint(jtok.get(), phys_spec) {
                Ok(()) => {
                    if let Some(j) = st.joints.get_mut(&jtok) {
                        j.spawned_in_phys = true;
                        if j.winch_dirty {
                            let _ = phys.world.set_vehicle_winch_length(jtok.get(), target_len);
                            j.winch_dirty = false;
                        }
                    }
                }
                Err(e) => {
                    warn!("codemod[vehicles]: failed to attach joint {}: {e}", jtok.get());
                    st.retire_joint(jtok, Some("invalid-target"));
                }
            }
        } else if winch_dirty {
            let _ = phys.world.set_vehicle_winch_length(jtok.get(), target_len);
            if let Some(j) = st.joints.get_mut(&jtok) {
                j.winch_dirty = false;
            }
        }
    }

    // 3. Process pending mounts (refuse overwriting an already-occupied seat).
    let pending_mounts = std::mem::take(&mut st.pending_mount);
    for (owner, tok, seat_idx, raw_actor) in pending_mounts {
        let actor = resolve_actor(raw_actor);
        let seat_available = st
            .vehicles
            .get(&tok)
            .filter(|v| v.owner == owner)
            .and_then(|v| v.seats.get(seat_idx as usize))
            .is_some_and(|slot| slot.is_none() || *slot == Some(actor));
        if !seat_available {
            continue;
        }
        // Remove actor from any other vehicle seat first.
        for other in st.vehicles.values_mut() {
            for slot in &mut other.seats {
                if *slot == Some(actor) {
                    *slot = None;
                }
            }
        }
        if let Some(v) = st.vehicles.get_mut(&tok).filter(|v| v.owner == owner) {
            if let Some(slot) = v.seats.get_mut(seat_idx as usize) {
                *slot = Some(actor);
                if actor == PLAYER_REF {
                    let seat_local = v
                        .spec
                        .seats
                        .get(seat_idx as usize)
                        .map(|s| s.local_pos)
                        .unwrap_or([0.0, 0.0, 20.0]);
                    let world_seat = transform_point(v.last_state.pos, v.last_state.rot, seat_local);
                    seat.hold = Some(world_seat);
                    seat.seated = true;
                    seat.leave = false;
                    player.feet = world_seat;
                    st.holding_player_seat = true;
                }
            }
        }
    }

    // 4. Process explicit dismounts.
    let pending_dismounts = std::mem::take(&mut st.pending_dismount);
    for (owner, tok, raw_actor) in pending_dismounts {
        let actor = resolve_actor(raw_actor);
        if let Some(v) = st.vehicles.get_mut(&tok).filter(|v| v.owner == owner) {
            let mut found_exit = None;
            for (idx, slot) in v.seats.iter_mut().enumerate() {
                if *slot == Some(actor) {
                    *slot = None;
                    found_exit = Some((
                        v.last_state.pos,
                        v.last_state.rot,
                        v.spec
                            .seats
                            .get(idx)
                            .map(|s| s.exit_offset)
                            .unwrap_or([-90.0, 0.0, 24.0]),
                        v.place,
                    ));
                }
            }
            if let Some((vp, vr, exit, place)) = found_exit {
                st.pending_dismount_actors.push(PendingDismount {
                    actor,
                    veh_pos: vp,
                    veh_rot: vr,
                    exit_offset: exit,
                    place,
                });
            }
        }
    }

    // 5. Execute all queued dismounts (player AND companion/NPCs, including on despawn/unload/reload!).
    let dismounts = std::mem::take(&mut st.pending_dismount_actors);
    for d in dismounts {
        // In a place whose collision is not in, the clear spots cannot be told.
        let elsewhere = d.actor != PLAYER_REF && d.place.is_some_and(|p| !same_place(p, here));
        let spot = if elsewhere {
            transform_point(d.veh_pos, d.veh_rot, d.exit_offset)
        } else {
            find_safe_dismount_spot(&mut phys, d.veh_pos, d.veh_rot, d.exit_offset)
        };
        if d.actor == PLAYER_REF {
            seat.hold = None;
            seat.seated = false;
            seat.leave = false;
            st.holding_player_seat = false;
            player.feet = spot;
            let p = &mut *phys;
            if let Some(c) = p.player.as_mut() {
                p.world.place_character(c, spot);
                c.grounded = true;
                c.ground_gap = Some(0.0);
            }
            p.prev_feet = spot;
        } else {
            let p = &mut *phys;
            if let Some(npc_ch) = p.npcs.get_mut(&d.actor) {
                p.world.place_character(&mut npc_ch.ch, spot);
                npc_ch.ch.grounded = true;
                npc_ch.ch.ground_gap = Some(0.0);
            }
            st.pending_npc_dismount_poses.push((d.actor, SeatPose { pos: spot, heading: vehicle_heading(d.veh_rot), place: d.place.map(seat_place) }));
        }
    }

    // 6. Publish all seats after transfers and dismounts, including the vacated vehicle.
    let mut player_seat_pos = None;
    for v in st.vehicles.values() {
        phys.world
            .set_vehicle_occupants(v.phys_id, v.seats.iter().flatten().copied());
        for (idx, occ) in v.seats.iter().enumerate() {
            if *occ == Some(PLAYER_REF) {
                let local = v
                    .spec
                    .seats
                    .get(idx)
                    .map(|s| s.local_pos)
                    .unwrap_or([0.0, 0.0, 20.0]);
                player_seat_pos = Some(transform_point(v.last_state.pos, v.last_state.rot, local));
            }
        }
    }
    if let Some(pos) = player_seat_pos {
        seat.hold = Some(pos);
        seat.seated = true;
        seat.leave = false;
        st.holding_player_seat = true;
    } else if st.holding_player_seat {
        seat.hold = None;
        seat.seated = false;
        st.holding_player_seat = false;
    }
}

/// A vehicle stays as it is while the collision where it stands is not loaded: the player
/// is in another place, or too far off. It goes on from there once it is (#11266) [design].
/// Vehicles joined to one that is held are held with it. Run between the physics'
/// streaming and its steps, so a door's travel lets nothing fall for a frame.
pub(crate) fn hold_vehicles(bridge: Option<Res<Phase2dBridge>>, phys: Option<ResMut<nvf_play::phys::PhysState>>) {
    let (Some(bridge), Some(mut phys)) = (bridge, phys) else { return };
    let mut st = bridge.lock();
    if st.vehicles.is_empty() {
        return;
    }
    let here = phys.location();
    for v in st.vehicles.values_mut() {
        if v.spawned_in_phys && v.place.is_none_or(|p| same_place(p, here)) {
            reconcile_bound_ref_suspension(v, &mut phys);
        }
    }
    let mut held: BTreeSet<HandleToken> = st.vehicles.values().filter(|v| {
        let ground = if v.seats.contains(&Some(PLAYER_REF)) {
            // The cell under the player is always loaded first.
            phys.ready_at(v.last_state.pos)
        } else {
            let [x, y, _] = v.spec.half_extents;
            phys.ready_near(v.last_state.pos, x.hypot(y) + HOLD_MARGIN)
        };
        v.place.is_some_and(|p| !same_place(p, here)) || !ground
    }).map(|v| v.token).collect();
    let joined: Vec<_> = st.joints.values().filter_map(|j| match j.spec.target {
        VehicleJointTarget::Vehicle(b) => Some((j.spec.vehicle_a, b)),
        VehicleJointTarget::WorldRef(_) => None,
    }).collect();
    while joined.iter().any(|(a, b)| held.contains(a) != held.contains(b) && held.insert(*a) | held.insert(*b)) {}
    for v in st.vehicles.values() {
        let hold = held.contains(&v.token);
        if hold == phys.world.vehicle_held(v.phys_id) {
            continue;
        }
        if hold {
            phys.world.hold_vehicle(v.phys_id);
        } else {
            phys.world.release_vehicle(v.phys_id, v.last_state.pos, v.last_state.rot);
        }
    }
}

/// `Fallout3HavokMaterial` 2, dirt [documented: nif.xml]. The default landscape texture
/// counts as dirt, as it does for footsteps [design].
const DIRT: u32 = 2;

/// Post-physics sync: pull committed vehicle telemetry from `PhysWorld`, update mounted
/// actor poses, dispatch `events-v02::vehicle-impact`, and service trunk open/cleanup.
#[allow(clippy::too_many_arguments)]
pub(crate) fn post_physics_vehicles(
    time: Res<Time>,
    bridge: Option<Res<Phase2dBridge>>,
    p2c: Option<Res<crate::codemod_p2c::Phase2cBridge>>,
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut seat: ResMut<nvf_play::furniture::PlayerSeat>,
    mut player: ResMut<nvf_play::player::Player>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut open_container: MessageWriter<nvf_play::OpenContainer>,
    mut repose: Option<ResMut<Messages<nvf_play::RefRepose>>>,
    mut active_menu: Option<ResMut<nvf_play::menu::ActiveMenu>>,
    state: Res<State<nvf_play::PlayState>>,
    mut next_state: ResMut<NextState<nvf_play::PlayState>>,
    ground: (Option<Res<nvf_play::PlayWorld>>, Option<Res<nvf_play::Location>>),
    mut land_materials: Local<nvf_play::land_material::LandMaterials>,
) {
    let Some(bridge) = bridge else { return };
    // The plugins and the worldspace, for what the land under a wheel is made of.
    let ground = ground.0.as_deref().zip(ground.1.as_deref());
    let mut impacts_to_dispatch: Vec<EventV02> = Vec::new();
    let mut seated_player_tick: Option<([f32; 3], [f32; 3], bool)> = None;
    let mut trunks_to_open: Vec<(OwnerScope, HandleToken)> = Vec::new();
    let trunks_to_cleanup: Vec<(u32, Option<u32>, Option<u64>)>;
    let mut npc_seat_updates: Vec<(u32, SeatPose)> = Vec::new();
    let npc_dismount_updates: Vec<(u32, SeatPose)>;
    let have_phys = phys.is_some();
    let mut ref_pose_writes: Vec<PendingRefPoseWrite> = Vec::new();
    let current_gen;

    {
        let mut st = bridge.lock();
        current_gen = st.world_generation;
        // A saved rider the game does not have (its plugin is gone) leaves the seat free.
        if let Some(sim) = sim.as_deref() {
            for (token, seat, actor) in std::mem::take(&mut st.restored_riders) {
                let there = sim.world.peek(FormId(actor)).is_some() || sim.refs.get(FormId(actor)).is_some();
                let slot = st.vehicles.get_mut(&token).and_then(|v| v.seats.get_mut(seat));
                if let Some(slot) = slot.filter(|slot| !there && **slot == Some(actor)) {
                    *slot = None;
                }
            }
        }
        if let Some(phys) = phys.as_deref_mut() {
            // 1. Read committed telemetry from PhysWorld.
            let here = phys.location();
            for v in st.vehicles.values_mut() {
                let away = v.place.is_some_and(|p| !same_place(p, here));
                if !v.spawned_in_phys && !away {
                    continue;
                }
                if away || phys.world.vehicle_held(v.phys_id) {
                    (v.last_state.linear_vel, v.last_state.angular_vel, v.last_state.speed_kmh) = ([0.0; 3], [0.0; 3], 0.0);
                } else if let Some(tel) = phys.world.vehicle_state(v.phys_id) {
                    v.last_state = VehicleState {
                        pos: tel.pos,
                        rot: tel.rot,
                        linear_vel: tel.linear_vel,
                        angular_vel: tel.angular_vel,
                        speed_kmh: tel.speed_kmh,
                        rpm: tel.rpm,
                        altitude: tel.altitude,
                        submerged: tel.submerged,
                        wheels: tel
                            .wheels
                            .into_iter()
                            .map(|w| WheelState {
                                grounded: w.grounded,
                                material: match w.land {
                                    Some(cell) => Some(
                                        ground
                                            .and_then(|(d, l)| land_materials.at(d, l.world, cell, w.contact_pos))
                                            .unwrap_or(DIRT),
                                    ),
                                    None => w.material,
                                },
                                slip: w.slip,
                                travel: w.travel,
                                contact_pos: w.contact_pos,
                                spin_rad: w.spin_rad,
                            })
                            .collect(),
                    };
                    if let Some(bound) = v.bound_ref {
                        if tel.pos.iter().all(|c| c.is_finite())
                            && tel.rot.iter().all(|c| c.is_finite())
                        {
                            let ref_rot = ref_quat_from_phys(tel.rot, v.model.as_ref());
                            ref_pose_writes.push((current_gen, bound, tel.pos, ref_rot, false));
                        }
                    }
                }
                // Keep mounted player & NPCs locked to authoritative seat pose.
                for (idx, occ) in v.seats.iter().enumerate() {
                    let Some(actor) = occ else { continue };
                    let local = v
                        .spec
                        .seats
                        .get(idx)
                        .map(|s| s.local_pos)
                        .unwrap_or([0.0, 0.0, 20.0]);
                    let world_pos = transform_point(v.last_state.pos, v.last_state.rot, local);
                    if *actor == PLAYER_REF {
                        seat.hold = Some(world_pos);
                        player.feet = world_pos;
                        let p = &mut *phys;
                        if let Some(c) = p.player.as_mut() {
                            p.world.place_character(c, world_pos);
                        }
                        p.prev_feet = world_pos;
                        let grounded = v.last_state.wheels.iter().any(|w| w.grounded);
                        seated_player_tick = Some((world_pos, v.last_state.linear_vel, grounded));
                    } else {
                        npc_seat_updates.push((*actor, SeatPose { pos: world_pos, heading: vehicle_heading(v.last_state.rot), place: v.place.map(seat_place) }));
                    }
                }
            }

            // 2. Drain vehicle impacts from PhysWorld -> EventV02::VehicleImpact.
            for imp in phys.world.drain_vehicle_impacts() {
                let Some(&tok) = st.phys_to_token.get(&imp.vehicle_id) else { continue };
                let Some(v) = st.vehicles.get(&tok) else { continue };
                let hit_ref = imp.hit_ref.map(|raw| {
                    p2c.as_deref()
                        .map(|b| b.resolve_bridge_ref(raw))
                        .unwrap_or(raw)
                });
                impacts_to_dispatch.push(EventV02::VehicleImpact {
                    owner_mod_id: Some(v.owner.mod_id.to_string()),
                    handle_token: tok.get(),
                    hit_ref,
                    impulse: imp.impulse,
                    point: imp.point,
                    normal: imp.normal,
                });
            }

            // 2b. Drain AI arrival events from PhysWorld -> EventV02::VehicleAiArrived.
            for arr in phys.world.drain_vehicle_ai_arrivals() {
                let Some(&tok) = st.phys_to_token.get(&arr.vehicle_id) else { continue };
                let Some(v) = st.vehicles.get(&tok) else { continue };
                impacts_to_dispatch.push(EventV02::VehicleAiArrived {
                    owner_mod_id: Some(v.owner.mod_id.to_string()),
                    handle_token: tok.get(),
                    waypoint_index: arr.waypoint_index,
                    completed: arr.completed,
                });
            }

            // 2c. Drain broken-joint events from PhysWorld -> reclaim handle & dispatch.
            for brk in phys.world.drain_vehicle_joints_broken() {
                let Some(jtok) = HandleToken::new(brk.joint_id) else { continue };
                if let Some(j) = st.joints.remove(&jtok) {
                    impacts_to_dispatch.push(EventV02::VehicleJointBroken {
                        owner_mod_id: Some(j.owner.mod_id.to_string()),
                        handle_token: jtok.get(),
                        vehicle_a_token: j.spec.vehicle_a.get(),
                        reason: brk.reason.as_str().to_owned(),
                    });
                    st.finished_handles.push((j.owner, jtok));
                }
            }
        }
        impacts_to_dispatch.append(&mut st.pending_joint_broken_events);

        // 3. Collect pending trunk opens, cleanups, and authoritative bound ref pose writes.
        let pending_trunks = std::mem::take(&mut st.pending_trunk_open);
        trunks_to_open.extend(pending_trunks);
        trunks_to_cleanup = std::mem::take(&mut st.pending_cleanup_trunks);
        npc_dismount_updates = std::mem::take(&mut st.pending_npc_dismount_poses);
        ref_pose_writes.append(&mut st.pending_ref_pose_writes);
    }

    // 4. Apply authoritative bound-ref poses, NPC seat/dismount positions, trunk open/cleanup in SimState.
    if let Some(sim) = sim.as_deref_mut() {
        for (gen, ref_id, pos, rot_quat, emit_repose) in ref_pose_writes {
            if gen != current_gen {
                continue;
            }
            let fid = FormId(ref_id);
            let valid = if let Some(r) = sim.world.peek(fid) {
                !r.deleted() && sim.world.is_enabled(fid).unwrap_or(r.enabled())
            } else if let Some(p) = sim.refs.get(fid) {
                sim.world.is_enabled(fid).unwrap_or(!p.initially_disabled())
            } else {
                false
            };
            if !valid {
                continue;
            }
            if let Ok(r) = sim.world.get(fid) {
                r.pos = pos;
                r.rot = ref_angles_from_quat(rot_quat);
            }
            if emit_repose {
                if let Some(repose) = repose.as_deref_mut() {
                    repose.write(nvf_play::RefRepose { form_id: ref_id });
                }
            }
        }
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).filter(|_| have_phys) {
            // The game holds them there: their cell and heading, the AI and the drawing go
            // by it (`fnv_game::vehicle_riders`, #11266).
            if !(npc_seat_updates.is_empty() && npc_dismount_updates.is_empty() && rt.game.vehicle_riders().is_empty()) {
                let seats = npc_seat_updates.into_iter().map(|(a, at)| (FormId(a), at)).collect();
                let exits: Vec<_> = npc_dismount_updates.into_iter().map(|(a, at)| (FormId(a), at)).collect();
                nvf_play::script::with_world(rt, sim, |rt| rt.game.seat_riders(&seats, &exits));
            }
        } else {
            for (npc, at) in npc_seat_updates.into_iter().chain(npc_dismount_updates) {
                if let Ok(r) = sim.world.get(FormId(npc)) {
                    (r.pos, r.rot[2]) = (at.pos, at.heading);
                }
            }
        }
        for (owner, token) in trunks_to_open {
            let vehicle = {
                let st = bridge.lock();
                st.vehicles.get(&token).filter(|v| v.owner == owner).cloned()
            };
            let Some(vehicle) = vehicle else { continue };
            if let Some(bound_ref) = vehicle.bound_ref {
                let fid = FormId(bound_ref);
                let is_cont = sim
                    .world
                    .peek(fid)
                    .map(|r| r.base)
                    .or_else(|| sim.refs.get(fid).map(|p| p.base))
                    .and_then(|b| sim.forms.get(b))
                    .is_some_and(|b| &b.sig == b"CONT");
                if !is_cont || sim.world.inspect_inventory(fid).is_err() {
                    warn!(
                        "codemod[vehicles]: bound ref {bound_ref:#x} is not an accessible CONT; refusing to open synthetic trunk"
                    );
                    continue;
                }
                if *state.get() == nvf_play::PlayState::Playing {
                    open_container.write(nvf_play::OpenContainer { container: fid.0 });
                }
                continue;
            }
            let Some(base) = vehicle.trunk_base else { continue };
            let fid = if let Some(tid) = vehicle.trunk_id {
                let fid = FormId(tid);
                if vehicle.trunk_world != Some(sim.world.instance_id())
                    || !sim.world.is_transient_reference(fid)
                    || !sim.world.peek(fid).is_some_and(|r| r.base == FormId(base))
                    || sim.world.inspect_inventory(fid).is_err()
                {
                    warn!("codemod vehicle trunk reference is unavailable");
                    continue;
                }
                fid
            } else {
                let base_id = FormId(base);
                sim.forms.upsert_runtime_base(BaseForm {
                    id: base_id,
                    sig: *b"CONT",
                    edid: Some(format!("CodemodVehicleTrunk_{base:08X}")),
                    name: Some(format!("{} Trunk", vehicle.spec.name)),
                    script: None,
                    prompt: None,
                    voice_filter: false,
                    data: BaseData::Container(fnv_sim::forms::Container {
                        respawns: false,
                        entries: Vec::new(),
                    }),
                });
                let fid = match sim.world.place(base_id, None, vehicle.last_state.pos, [0.0; 3], 1) {
                    Ok(fid) => fid,
                    Err(error) => {
                        warn!("codemod vehicle trunk placement failed: {error}");
                        sim.forms.remove_runtime_base(base_id);
                        continue;
                    }
                };
                sim.world.mark_transient_reference(fid).expect("newly created trunk reference");
                let mut success = true;
                for it in &vehicle.restored_trunk_items {
                    let count = i32::try_from(it.count).unwrap_or(i32::MAX);
                    match sim.world.add_item(fid, FormId(it.item), count) {
                        Ok(added) if added == [(FormId(it.item), count)] => {}
                        Ok(_) => {
                            warn!("codemod vehicle trunk restore did not add the saved stack");
                            success = false;
                            break;
                        }
                        Err(error) => {
                            warn!("codemod vehicle trunk restore failed: {error}");
                            success = false;
                            break;
                        }
                    }
                }
                if !success {
                    let _ = sim.world.remove_all_items(fid);
                    let _ = sim.world.set_deleted(fid, true);
                    sim.forms.remove_runtime_base(base_id);
                    continue;
                }
                {
                    let mut st = bridge.lock();
                    let Some(v) = st.vehicles.get_mut(&token).filter(|v| v.owner == owner) else {
                        let _ = sim.world.remove_all_items(fid);
                        let _ = sim.world.set_deleted(fid, true);
                        sim.forms.remove_runtime_base(base_id);
                        continue;
                    };
                    v.trunk_id = Some(fid.0);
                    v.trunk_world = Some(sim.world.instance_id());
                    v.trunk_initialized = true;
                    v.restored_trunk_items.clear();
                }
                fid
            };
            if *state.get() == nvf_play::PlayState::Playing {
                open_container.write(nvf_play::OpenContainer { container: fid.0 });
            }
        }
        for (base, tid, world_id) in trunks_to_cleanup {
            if let Some(fid) = tid.map(FormId) {
                let owned_here = world_id == Some(sim.world.instance_id())
                    && sim.world.is_transient_reference(fid)
                    && sim.world.peek(fid).is_some_and(|reference| reference.base == FormId(base));
                if owned_here {
                    if let Some(am) = active_menu.as_deref_mut() {
                        if am.0.as_ref().is_some_and(|m| {
                            matches!(m.mode, nvf_play::menu::Mode::Container(id) if id == fid)
                        }) {
                            am.0 = None;
                            if *state.get() == nvf_play::PlayState::Menu {
                                next_state.set(nvf_play::PlayState::Playing);
                            }
                        }
                    }
                    let _ = sim.world.remove_all_items(fid);
                    let _ = sim.world.set_deleted(fid, true);
                }
            }
            if !bridge.lock().vehicles.values().any(|v| v.trunk_base == Some(base)) {
                sim.forms.remove_runtime_base(FormId(base));
            }
        }
    }

    // 5. Dispatch vehicle-impact events and seated player movement-tick (only while Playing!).
    let playing = *state.get() == nvf_play::PlayState::Playing;
    let dt = time.delta_secs().clamp(0.0, 0.25);
    if !impacts_to_dispatch.is_empty() || (playing && seated_player_tick.is_some()) {
        if let (Some(rt), Some(sim)) = (
            script.as_deref_mut().and_then(|s| s.rt.as_mut()),
            sim.as_deref_mut(),
        ) {
            for ev in impacts_to_dispatch {
                crate::codemods::dispatch_event_v02(rt, sim, ev);
            }
            if playing {
                if let Some((feet, velocity, grounded)) = seated_player_tick {
                    crate::codemods::dispatch_event_v02(
                        rt,
                        sim,
                        EventV02::MovementTick {
                            actor: PLAYER_REF,
                            dt,
                            feet,
                            velocity,
                            grounded,
                            swimming: false,
                            sliding: false,
                            wall_normal: None,
                        },
                    );
                }
            }
        }
    }
}

pub struct CodemodPhase2dPlugin;

impl Plugin for CodemodPhase2dPlugin {
    fn build(&self, app: &mut App) {
        nvf_play::ScriptStep::CodeModVehicles.configure(app);
        app.add_systems(
            Update,
            (
                pre_physics_vehicles
                    .in_set(nvf_play::PlaySet::Input),
                hold_vehicles
                    .in_set(nvf_play::PlaySet::Physics)
                    .after(nvf_play::phys::PhysSystems)
                    .before(nvf_play::player::StepSet),
                post_physics_vehicles
                    .in_set(nvf_play::ScriptStep::CodeModVehicles)
                    .after(nvf_play::PlaySet::Physics),
            )
                .run_if(crate::codemods::host_active_or_standalone),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
    use fnv_codemod::phase2d::{SeatRole, SeatSpec};

    fn owner(mod_id: &str) -> OwnerScope {
        OwnerScope::new(SessionEpoch(1), mod_id, InstanceGeneration(1), TierKind::Gameplay)
    }

    fn sample_spec(with_trunk: bool) -> VehicleSpec {
        VehicleSpec {
            vehicle_key: "buggy".into(),
            name: "Buggy".into(),
            asset: "assets/buggy.glb".into(),
            drive_kind: DriveKind::Wheeled,
            mass: 900.0,
            half_extents: [42.0, 84.0, 14.0],
            com_offset: [0.0, 0.0, -8.0],
            wheels: vec![],
            seats: vec![SeatSpec {
                role: SeatRole::Driver,
                local_pos: [-16.0, -6.0, 16.0],
                exit_offset: [-98.0, 0.0, 28.0],
            }],
            trunk_capacity: with_trunk.then_some(250.0),
            tuning: None,
        }
    }

    /// The plugins' side of a game whose one exterior cell, (0, 0) of worldspace 0x3C, has
    /// a landscape texture of its own in each quadrant but the default one in the north-west.
    fn painted_land() -> nvf_play::PlayWorld {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        let sub = |sig: &[u8; 4], data: Vec<u8>| Subrecord { sig: *sig, data, extended: false };
        let record = |sig: &[u8; 4], flags: u32, id: u32, subs: &[Subrecord]| {
            let body = write_subrecords(subs);
            [&sig[..], &(body.len() as u32).to_le_bytes(), &flags.to_le_bytes(), &id.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &body].concat()
        };
        let group = |sig: &[u8; 4], body: &[u8]| [&b"GRUP"[..], &((24 + body.len()) as u32).to_le_bytes(), sig, &0i32.to_le_bytes(), &[0; 8], body].concat();
        const LAND: u32 = 0x900;
        let [dirt, sand, stone, heavy] = [0x801u32, 0x802, 0x803, 0x804];
        let textures = [(dirt, 2u8), (sand, 18), (stone, 0), (heavy, 10)]
            .map(|(id, material)| record(b"LTEX", 0, id, &[sub(b"HNAM", vec![material, 30, 30])]))
            .concat();
        let layer = |sig: &[u8; 4], texture: u32, quadrant: u8, layer: i16| sub(sig, [&texture.to_le_bytes()[..], &[quadrant, 0], &layer.to_le_bytes()].concat());
        let opaque = (0u16..289).flat_map(|p| [&p.to_le_bytes()[..], &[0; 2], &1.0f32.to_le_bytes()].concat()).collect();
        let land = record(b"LAND", 0, LAND, &[
            // South-west: sand painted over dirt. South-east: stone. North-east: heavy stone.
            layer(b"BTXT", dirt, 0, -1),
            layer(b"ATXT", sand, 0, 0),
            sub(b"VTXT", opaque),
            layer(b"BTXT", stone, 1, -1),
            layer(b"BTXT", heavy, 3, -1),
        ]);
        let hedr = [&1.34f32.to_le_bytes()[..], &0i32.to_le_bytes(), &0x1000u32.to_le_bytes()].concat();
        let bytes = [record(b"TES4", 1, 0, &[sub(b"HEDR", hedr)]), group(b"LTEX", &textures), group(b"LAND", &land)].concat();
        let plugins: &'static [fnv_esm::Plugin] = Box::leak(Box::new([fnv_esm::Plugin::parse(&bytes, "Test.esm".into()).unwrap()]));
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
        let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap()));
        let mut index = fnv_world::WorldIndex::default();
        let space = fnv_world::Worldspace { grid: [((0, 0), 0x910)].into(), ..Default::default() };
        index.worldspaces.insert(0x3C, space);
        index.cells.insert(0x910, fnv_world::Cell { land: Some(LAND), ..Default::default() });
        nvf_play::PlayWorld(nvf_play::PlayData {
            lo, schema, index: Box::leak(Box::new(index)),
            world: 0x3C, interior: None, eye: [0.0; 3], heading_deg: 0.0, pitch_deg: 0.0,
            auto_walk: 0.0, start_at_cell_spot: false, packages: false,
        })
    }

    #[test]
    fn wheels_on_open_ground_read_the_landscape_texture_under_them() {
        use fnv_codemod::phase2d::WheelSpec;
        use nvf_play::phys::PhysState;

        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.init_resource::<Messages<nvf_play::OpenContainer>>();
        world.init_resource::<NextState<nvf_play::PlayState>>();
        world.insert_resource(State::new(nvf_play::PlayState::Playing));
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0, pitch: 0.0, eye_height: 0.0, feet: [0.0; 3],
            body_eye: None, body_view: None, placed: None,
        });
        world.insert_resource(painted_land());
        world.insert_resource(nvf_play::Location { world: 0x3C, interior: None });
        let vehicles = Phase2dBridge::new();
        world.insert_resource(vehicles.clone());

        // A wheel in each quadrant, round the middle of the cell.
        let middle = fnv_world::CELL_SIZE / 2.0;
        let mut spec = sample_spec(false);
        for (x, y) in [(-60.0, -60.0), (60.0, -60.0), (-60.0, 60.0), (60.0, 60.0)] {
            spec.wheels.push(WheelSpec {
                mount: [x, y, 0.0], radius: 20.0, travel: 40.0, stiffness: 1000.0,
                damping: 0.0, steerable: false, driven: false, max_steer_rad: 0.0, grip: 1.0,
            });
        }
        let own = owner("driver");
        let token = HandleToken::new(1).unwrap();
        let apply = |command| vehicles.lock().apply_command(own.clone(), command);
        apply(Phase2dCommand::DefineVehicle { spec });
        apply(Phase2dCommand::SpawnVehicle {
            token, vehicle_key: "buggy".into(), pos: [middle, middle, 40.0], rot: [0.0, 0.0, 0.0, 1.0],
        });
        {
            let mut phys = world.resource_mut::<PhysState>();
            phys.world.add_terrain((0, 0), &[0.0; fnv_world::land::SIDE * fnv_world::land::SIDE]);
            phys.world.update_queries();
        }
        world.run_system_once(pre_physics_vehicles).unwrap();
        world.resource_mut::<PhysState>().world.step();
        world.run_system_once(post_physics_vehicles).unwrap();
        let state = vehicles.get_vehicle_state(&own, token).unwrap();
        assert!(state.wheels.iter().all(|w| w.grounded));
        assert_eq!(state.surfaces().1, ["sand", "road", "dirt", "rock"]);
    }

    #[test]
    fn vehicle_exclusions_follow_spawns_through_world_sync() {
        use crate::codemod_p2c::{sync_phase2c_world, Phase2cBridge};
        use fnv_codemod::phase2c::{Phase2cAction, Phase2cCommand, Phase2cHost, SpawnRefSpec};
        use fnv_codemod::phase2d::WheelSpec;
        use nvf_play::phys::PhysState;
        use nvf_play::sim::test_world::{item_base, sim};

        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0, pitch: 0.0, eye_height: 0.0, feet: [0.0; 3],
            body_eye: None, body_view: None, placed: None,
        });
        world.insert_resource(nvf_play::script::ScriptState::over_no_plugins());
        world.insert_resource(sim(vec![item_base(123)], vec![]));
        let content = Phase2cBridge::default();
        let vehicles = Phase2dBridge::new();
        world.insert_resource(content.clone());
        world.insert_resource(vehicles.clone());
        let own = owner("driver");
        let alias = content.allocate_world_ref(123).unwrap();
        content.apply_actions(&[Phase2cAction::Command(Phase2cCommand::SpawnWorldRef {
            owner: own.clone(),
            token: HandleToken::new(1).unwrap(),
            ref_id: alias,
            spec: SpawnRefSpec {
                base: 123, cell: None, position: [30.0, 0.0, -5.0], rotation: [0.0; 3], scale: 1.0,
            },
        })]);

        let token = HandleToken::new(2).unwrap();
        let apply = |command| vehicles.lock().apply_command(own.clone(), command);
        let mut spec = sample_spec(false);
        for x in [-30.0, 30.0] {
            spec.wheels.push(WheelSpec {
                mount: [x, 0.0, 0.0], radius: 20.0, travel: 40.0, stiffness: 1000.0,
                damping: 0.0, steerable: false, driven: false, max_steer_rad: 0.0, grip: 1.0,
            });
        }
        apply(Phase2dCommand::DefineVehicle { spec });
        apply(Phase2dCommand::SpawnVehicle {
            token, vehicle_key: "buggy".into(), pos: [0.0, 0.0, 40.0], rot: [0.0, 0.0, 0.0, 1.0],
        });
        apply(Phase2dCommand::SetPassThrough { token, refs: vec![42, alias] });
        let car = vehicles.render_snapshot()[0].phys_id;
        let pad = |world: &mut World, id, x| {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(phys.world.add_static_box(id, [x, 0.0, -5.0], [10.0, 10.0, 5.0]));
            phys.world.update_queries();
        };
        let grounded = |world: &mut World| {
            world.run_system_once(pre_physics_vehicles).unwrap();
            let mut phys = world.resource_mut::<PhysState>();
            phys.world.step();
            let wheels = phys.world.vehicle_state(car).unwrap().wheels;
            [wheels[0].grounded, wheels[1].grounded]
        };
        pad(&mut world, 42, -30.0);
        assert_eq!(grounded(&mut world), [false, false]);
        world.run_system_once(sync_phase2c_world).unwrap();
        let live = content.resolve_world_ref(alias);
        assert_ne!(live, alias);
        pad(&mut world, live, 30.0);
        assert_eq!(grounded(&mut world), [false, false]);
        assert!(vehicles.lock().vehicles[&token].pass_through.is_none());
        apply(Phase2dCommand::SetPassThrough { token, refs: vec![] });
        assert_eq!(grounded(&mut world), [true, true]);
    }

    #[test]
    fn vehicle_settings_are_local_and_unoccupied_steering_is_neutral() {
        use nvf_play::codemod_hooks::{VehicleHooks, VehicleUsePromptView};

        let bridge = Phase2dBridge::new();
        let own = owner("test");
        let token = HandleToken::new(1).unwrap();
        let apply = |command| bridge.lock().apply_command(own.clone(), command);
        apply(Phase2dCommand::DefineVehicle {
            spec: sample_spec(true),
        });
        apply(Phase2dCommand::SpawnVehicle {
            token,
            vehicle_key: "buggy".into(),
            pos: [0.0; 3],
            rot: [0.0, 0.0, 0.0, 1.0],
        });
        assert_eq!(bridge.power_limit(&own, token), Ok(1.0));
        assert_eq!(bridge.render_snapshot()[0].model, None);
        assert_eq!(
            bridge.vehicles_snapshot()[0].use_prompt,
            VehicleUsePrompt::Default
        );
        for (prompt, expected) in [
            (VehicleUsePrompt::Label("Board".into()), VehicleUsePromptView::Label("Board".into())),
            (VehicleUsePrompt::None, VehicleUsePromptView::None),
            (VehicleUsePrompt::Default, VehicleUsePromptView::Default),
        ] {
            apply(Phase2dCommand::SetUsePrompt { token, prompt });
            assert_eq!(bridge.seat_snapshots()[0].use_prompt, expected);
        }
        apply(Phase2dCommand::SetControls {
            token,
            controls: VehicleControls {
                steer: -0.5,
                ..Default::default()
            },
        });
        assert_eq!(bridge.steering(&own, token), Ok(0.0));
        bridge.lock().vehicles.get_mut(&token).unwrap().seats[0] = Some(PLAYER_REF);
        assert_eq!(bridge.steering(&own, token), Ok(-0.5));
        apply(Phase2dCommand::AiDriveTo {
            token,
            spec: AiDriveSpec {
                waypoints: vec![[1.0; 3]],
                max_speed: 20.0,
                loop_route: false,
                arrival_radius: 1.0,
                cruise_altitude: None,
            },
        });
        assert_eq!(bridge.steering(&own, token), Ok(0.0));
        apply(Phase2dCommand::ClearAiDrive { token });
        bridge.lock().vehicles.get_mut(&token).unwrap().seats[0] = Some(42);
        assert_eq!(bridge.steering(&own, token), Ok(0.0));
        apply(Phase2dCommand::SetPowerLimit { token, limit: 0.25 });
        assert_eq!(bridge.power_limit(&own, token), Ok(0.25));
        assert!(bridge.power_limit(&owner("other"), token).is_err());
        apply(Phase2dCommand::SetPowerLimit { token, limit: 1.0 });
        assert_eq!(bridge.power_limit(&own, token), Ok(1.0));
    }

    #[test]
    fn stale_trunk_cleanup_does_not_touch_replacement_world_references() {
        use crate::codemods::m3b_tests::{discover, installed, script_app, sim};
        use nvf_play::script::ScriptState;
        let tmp = tempfile::tempdir().unwrap();
        let home = fnv_install::EngineHome::new(tmp.path());
        installed(&home, "trunk-fixture", &["ui"], &[]);
        let bridge = Phase2dBridge::new();
        let own = owner("vehicle-a");
        let token = HandleToken::new(1).unwrap();
        let commands = || [
            Phase2dAction::Command { owner: own.clone(), command: Phase2dCommand::DefineVehicle { spec: sample_spec(true) } },
            Phase2dAction::Command { owner: own.clone(), command: Phase2dCommand::SpawnVehicle {
                token, vehicle_key: "buggy".into(), pos: [0.0; 3], rot: [0.0, 0.0, 0.0, 1.0],
            }},
            Phase2dAction::Command { owner: own.clone(), command: Phase2dCommand::OpenVehicleTrunk { token } },
        ];
        let mut app = script_app(discover(&home), ScriptState::over_no_plugins());
        app.init_resource::<nvf_play::furniture::PlayerSeat>()
            .insert_resource(nvf_play::player::Player { heading: 0.0, pitch: 0.0, eye_height: 0.0, feet: [0.0; 3], body_eye: None, body_view: None, placed: None })
            .insert_resource(State::new(nvf_play::PlayState::Playing))
            .init_resource::<NextState<nvf_play::PlayState>>()
            .insert_resource(bridge.clone());
        let world = app.world_mut();
        // Capture an incoming save with an ordinary container before starting the
        // outgoing world; both worlds allocate their first dynamic reference alike.
        let mut incoming = sim();
        let ordinary_base = FormId(0x1235);
        incoming.forms.upsert_runtime_base(BaseForm {
            id: ordinary_base, sig: *b"CONT", edid: None, name: None, script: None, prompt: None,
            voice_filter: false, data: BaseData::Container(fnv_sim::forms::Container { respawns: false, entries: vec![] }),
        });
        let incoming_id = incoming.world.place(ordinary_base, None, [0.0; 3], [0.0; 3], 1).unwrap();
        incoming.world.inventory_mut(incoming_id).unwrap().add(FormId(0x1234), 7);
        let incoming_save = {
            let mut script = world.resource_mut::<ScriptState>();
            nvf_play::script::with_world(script.rt.as_mut().unwrap(), &mut incoming, |rt| rt.game.snapshot())
        };
        bridge.apply_actions(&commands());
        world.run_system_once(post_physics_vehicles).unwrap();
        let old = FormId(bridge.test_trunk_id(token).unwrap());
        let old_base = FormId(bridge.lock().vehicles[&token].trunk_base.unwrap());
        assert_eq!(old, incoming_id);
        bridge.restore_from_save(None);
        world.resource_scope(|world, mut sim: Mut<nvf_play::sim::SimState>| {
            sim.forms.upsert_runtime_base(BaseForm {
                id: ordinary_base, sig: *b"CONT", edid: None, name: None, script: None, prompt: None,
                voice_filter: false, data: BaseData::Container(fnv_sim::forms::Container { respawns: false, entries: vec![] }),
            });
            let mut script = world.resource_mut::<ScriptState>();
            script.rt.as_mut().unwrap().restore_save(&mut sim, incoming_save).unwrap();
        });
        world.insert_resource(State::new(nvf_play::PlayState::Menu));
        world.insert_resource(nvf_play::menu::ActiveMenu(Some(nvf_play::menu::model::MenuModel::test_empty(nvf_play::menu::Mode::Container(old)))));
        world.run_system_once(post_physics_vehicles).unwrap();
        assert!(matches!(world.resource::<nvf_play::menu::ActiveMenu>().0.as_ref().map(|m| &m.mode), Some(nvf_play::menu::Mode::Container(id)) if *id == old));
        assert_eq!(world.resource::<nvf_play::sim::SimState>().world.inspect_inventory(old).unwrap().iter().collect::<Vec<_>>(), vec![(FormId(0x1234), 7)]);
        assert!(world.resource::<nvf_play::sim::SimState>().forms.get(old_base).is_none());
        {
            let mut sim = world.resource_mut::<nvf_play::sim::SimState>();
            sim.world.number_created_from(old.0 + 1);
        }
        world.insert_resource(State::new(nvf_play::PlayState::Playing));
        // A newly opened trunk in another restored world may reuse the old numeric ID.
        bridge.apply_actions(&commands());
        world.run_system_once(post_physics_vehicles).unwrap();
        let old = FormId(bridge.test_trunk_id(token).unwrap());
        let old_base = FormId(bridge.lock().vehicles[&token].trunk_base.unwrap());
        let mut older_world = sim();
        let mut older_save = {
            let mut script = world.resource_mut::<ScriptState>();
            nvf_play::script::with_world(script.rt.as_mut().unwrap(), &mut older_world, |rt| rt.game.snapshot())
        };
        older_save.sim.next_dynamic = old.0;
        bridge.restore_from_save(Some(CodemodVehiclesSection {
            version: 1, vehicles: vec![SavedCodemodVehicle {
                mod_id: "vehicle-a".into(), vehicle_key: "buggy".into(), pos: [0.0; 3],
                rot: [0.0, 0.0, 0.0, 1.0], trunk_items: vec![SavedVehicleTrunkItem { item: 0x1234, count: 9 }], seats: vec![], place: None,
            }],
        }));
        world.resource_scope(|world, mut sim: Mut<nvf_play::sim::SimState>| {
            use fnv_sim::forms::{Item, ItemKind};
            sim.forms.upsert_runtime_base(BaseForm {
                id: FormId(0x1234), sig: *b"MISC", edid: None, name: None, script: None, prompt: None, voice_filter: false,
                data: BaseData::Item(Item { kind: ItemKind::Misc, value: Some(1), money: None, auto_worth: None, weight: Some(0.5),
                    slots: None, projectile: None, health: None, non_playable: false, cant_drop: false,
                    armor_class: Default::default(), power_armor: false, armor_dr: None, armor_dt: None,
                    weapon_damage: None, weight_mods: [0.0; 3], drawable: false, not_for_npcs: false,
                    thrown: false, quest_item: false, icon: None, placed_count: None, teaches: None,
                    cant_be_taken: false, modulates_voice: false, weapon_traits: None }),
            });
            let mut script = world.resource_mut::<ScriptState>();
            script.rt.as_mut().unwrap().restore_save(&mut sim, older_save).unwrap();
        });
        world.insert_resource(nvf_play::menu::ActiveMenu(Some(nvf_play::menu::model::MenuModel::test_empty(nvf_play::menu::Mode::Container(old)))));
        bridge.apply_actions(&commands());
        world.run_system_once(post_physics_vehicles).unwrap();
        assert_eq!(bridge.test_trunk_id(token), Some(old.0));
        assert_eq!(world.resource::<nvf_play::sim::SimState>().world.inspect_inventory(old).unwrap().iter().collect::<Vec<_>>(), vec![(FormId(0x1234), 9)]);
        assert!(matches!(world.resource::<nvf_play::menu::ActiveMenu>().0.as_ref().map(|m| &m.mode), Some(nvf_play::menu::Mode::Container(id)) if *id == old));
        let new_base = FormId(bridge.lock().vehicles[&token].trunk_base.unwrap());
        assert_ne!(new_base, old_base);
        assert!(world.resource::<nvf_play::sim::SimState>().forms.get(old_base).is_none());
        assert!(world.resource::<nvf_play::sim::SimState>().forms.get(new_base).is_some());
    }

    #[test]
    fn trunk_open_retry_snapshot_and_restore_keep_only_vehicle_section() {
        use crate::codemods::m3b_tests::{discover, installed, script_app};
        use nvf_play::script::ScriptState;
        use fnv_sim::forms::{Item, ItemKind};
        let tmp = tempfile::tempdir().unwrap();
        let home = fnv_install::EngineHome::new(tmp.path());
        installed(&home, "trunk-fixture", &["ui"], &[]);
        let bridge = Phase2dBridge::new();
        let own = owner("vehicle-a");
        let other = owner("vehicle-b");
        let token = HandleToken::new(1).unwrap();
        let other_token = HandleToken::new(2).unwrap();
        let item_id = FormId(0x1234);
        bridge.restore_from_save(Some(CodemodVehiclesSection {
            version: 1,
            vehicles: vec![SavedCodemodVehicle {
                mod_id: "vehicle-a".into(), vehicle_key: "buggy".into(),
                pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 0.0, 1.0],
                trunk_items: vec![SavedVehicleTrunkItem { item: item_id.0, count: 7 }], seats: vec![], place: None,
            }],
        }));
        for (scope, tok) in [(own.clone(), token), (other.clone(), other_token)] {
            bridge.apply_actions(&[
                Phase2dAction::Command { owner: scope.clone(), command: Phase2dCommand::DefineVehicle { spec: sample_spec(true) } },
                Phase2dAction::Command { owner: scope, command: Phase2dCommand::SpawnVehicle {
                    token: tok, vehicle_key: "buggy".into(), pos: [0.0; 3], rot: [0.0, 0.0, 0.0, 1.0],
                }},
            ]);
        }
        let mut app = script_app(discover(&home), ScriptState::over_no_plugins());
        app.init_resource::<nvf_play::furniture::PlayerSeat>()
            .insert_resource(nvf_play::player::Player { heading: 0.0, pitch: 0.0, eye_height: 0.0, feet: [0.0; 3], body_eye: None, body_view: None, placed: None })
            .insert_resource(State::new(nvf_play::PlayState::Playing))
            .init_resource::<NextState<nvf_play::PlayState>>()
            .insert_resource(bridge.clone());
        let world = app.world_mut();
        let open = |owner: OwnerScope, token| Phase2dAction::Command {
            owner, command: Phase2dCommand::OpenVehicleTrunk { token },
        };
        let base = bridge.lock().vehicles[&token].trunk_base.unwrap();
        bridge.apply_actions(&[open(own.clone(), token)]);
        world.run_system_once(post_physics_vehicles).unwrap();
        assert!(bridge.test_trunk_id(token).is_none());
        assert!(!bridge.lock().vehicles[&token].trunk_initialized);
        assert_eq!(bridge.build_save_section(world.resource::<nvf_play::sim::SimState>()).unwrap().vehicles[0].trunk_items[0].count, 7);
        assert!(world.resource::<nvf_play::sim::SimState>().forms.get(FormId(base)).is_none());
        assert_eq!(world.resource::<Messages<nvf_play::OpenContainer>>().len(), 0);

        let ordinary = {
        let mut sim = world.resource_mut::<nvf_play::sim::SimState>();
        sim.forms.upsert_runtime_base(BaseForm {
            id: item_id, sig: *b"MISC", edid: None, name: None, script: None, prompt: None, voice_filter: false,
            data: BaseData::Item(Item { kind: ItemKind::Misc, value: Some(1), money: None, auto_worth: None, weight: Some(0.5),
                slots: None, projectile: None, health: None, non_playable: false, cant_drop: false,
                armor_class: Default::default(), power_armor: false, armor_dr: None, armor_dt: None,
                weapon_damage: None, weight_mods: [0.0; 3], drawable: false, not_for_npcs: false,
                thrown: false, quest_item: false, icon: None, placed_count: None, teaches: None,
                cant_be_taken: false, modulates_voice: false, weapon_traits: None }),
        });
        // An ordinary dynamic container must remain in generic snapshots.
        let ordinary_base = FormId(0x1235);
        sim.forms.upsert_runtime_base(BaseForm {
            id: ordinary_base, sig: *b"CONT", edid: None, name: None, script: None, prompt: None,
            voice_filter: false, data: BaseData::Container(fnv_sim::forms::Container { respawns: false, entries: vec![] }),
        });
        sim.world.place(ordinary_base, None, [0.0; 3], [0.0; 3], 1).unwrap()
        };
        bridge.apply_actions(&[open(own.clone(), token), open(other.clone(), other_token)]);
        world.run_system_once(post_physics_vehicles).unwrap();
        let first = FormId(bridge.test_trunk_id(token).unwrap());
        let second = FormId(bridge.test_trunk_id(other_token).unwrap());
        assert_ne!(first, second);
        {
            let mut sim = world.resource_mut::<nvf_play::sim::SimState>();
            sim.world.set_carry_bonus(first, 4.0);
            sim.world.set_carry_bonus(ordinary, 5.0);
        }
        let sim = world.resource::<nvf_play::sim::SimState>();
        assert_eq!(sim.world.inspect_inventory(first).unwrap().iter().collect::<Vec<_>>(), vec![(item_id, 7)]);
        let snapshot = sim.world.snapshot();
        assert!(snapshot.refs.contains_key(&ordinary));
        assert!(!snapshot.refs.contains_key(&first) && !snapshot.refs.contains_key(&second));
        assert_eq!(snapshot.carry_bonus.get(&ordinary), Some(&5.0));
        assert!(!snapshot.carry_bonus.contains_key(&first));
        let saved = bridge.build_save_section(sim).unwrap();
        assert_eq!(saved.version, 1);
        assert_eq!(saved.vehicles.iter().find(|v| v.mod_id == "vehicle-a").unwrap().trunk_items[0].count, 7);
        assert_eq!(saved.vehicles.iter().find(|v| v.mod_id == "vehicle-a").unwrap().pos, [1.0, 2.0, 3.0]);
        bridge.apply_actions(&[Phase2dAction::Scope(fnv_codemod::ScopeEvent::OwnerRetired {
            owner: own.clone(), reason: fnv_codemod::RetireReason::Unload, targets: vec![], released: vec![],
        })]);
        world.run_system_once(post_physics_vehicles).unwrap();
        let sim = world.resource::<nvf_play::sim::SimState>();
        assert!(sim.world.snapshot().refs.contains_key(&ordinary));
        assert!(!sim.world.snapshot().deleted_created.contains_key(&first));
        assert!(sim.world.inspect_inventory(second).is_ok());
        let encoded = serde_json::to_vec(&saved).unwrap();
        let decoded: CodemodVehiclesSection = serde_json::from_slice(&encoded).unwrap();
        bridge.restore_from_save(Some(decoded));
        assert_eq!(bridge.lock().saved_vehicles.iter().find(|v| v.mod_id == "vehicle-a").unwrap().trunk_items[0].count, 7);
        world.run_system_once(post_physics_vehicles).unwrap();
        bridge.apply_actions(&[
            Phase2dAction::Command { owner: own.clone(), command: Phase2dCommand::DefineVehicle { spec: sample_spec(true) } },
            Phase2dAction::Command { owner: own.clone(), command: Phase2dCommand::SpawnVehicle {
                token, vehicle_key: "buggy".into(), pos: [0.0; 3], rot: [0.0, 0.0, 0.0, 1.0],
            }},
            open(own, token),
        ]);
        world.run_system_once(post_physics_vehicles).unwrap();
        let restored = FormId(bridge.test_trunk_id(token).unwrap());
        assert_ne!(restored, first);
        let sim = world.resource::<nvf_play::sim::SimState>();
        assert_eq!(sim.world.inspect_inventory(restored).unwrap().iter().collect::<Vec<_>>(), vec![(item_id, 7)]);
        let section = bridge.build_save_section(sim).unwrap();
        assert_eq!(section.vehicles.iter().find(|v| v.mod_id == "vehicle-a").unwrap().trunk_items[0].count, 7);
    }

    /// An NPC over its seat's whole life (#11266): in, along with the vehicle, kept in the
    /// save and back in the seat after the load, out at the exit. The player's own
    /// `PlayerSeat` is untouched by it.
    #[test]
    fn an_npc_rides_gets_out_and_is_back_in_its_seat_after_a_load() {
        use nvf_play::phys::PhysState;
        use nvf_play::script::ScriptState;
        use nvf_play::sim::{test_world, SimState};
        const NPC: u32 = 0x801;
        const GONE: u32 = 0x899;

        let new_world = || {
            let mut base = test_world::item_base(0x800);
            (base.sig, base.data) = (*b"NPC_", BaseData::Actor(fnv_sim::forms::ActorBase { entries: Vec::new(), attributes: None }));
            let mut npc = test_world::placed(NPC, 0x800);
            (npc.sig, npc.pos) = (*b"ACHR", [500.0, 500.0, 0.0]);
            let mut world = World::new();
            world.init_resource::<Time>();
            world.init_resource::<PhysState>();
            world.init_resource::<nvf_play::furniture::PlayerSeat>();
            world.init_resource::<Messages<nvf_play::OpenContainer>>();
            world.init_resource::<NextState<nvf_play::PlayState>>();
            world.insert_resource(State::new(nvf_play::PlayState::Playing));
            world.insert_resource(nvf_play::player::Player {
                heading: 0.0, pitch: 0.0, eye_height: 0.0, feet: [7.0; 3],
                body_eye: None, body_view: None, placed: None,
            });
            world.insert_resource(ScriptState::over_no_plugins());
            world.insert_resource(test_world::sim(vec![base], vec![npc]));
            world
        };
        let own = owner("driver");
        let token = HandleToken::new(1).unwrap();
        let mut spec = sample_spec(false);
        spec.seats.push(spec.seats[0]);
        spec.seats[1].local_pos = [16.0, -6.0, 16.0];
        let spawn = |bridge: &Phase2dBridge| {
            let commands = [
                Phase2dCommand::DefineVehicle { spec: spec.clone() },
                Phase2dCommand::SpawnVehicle { token, vehicle_key: "buggy".into(), pos: [0.0, 0.0, 40.0], rot: [0.0, 0.0, 0.0, 1.0] },
            ];
            bridge.apply_actions(&commands.map(|command| Phase2dAction::Command { owner: own.clone(), command }));
        };
        let frame = |world: &mut World| {
            world.run_system_once(pre_physics_vehicles).unwrap();
            world.run_system_once(post_physics_vehicles).unwrap();
        };
        let place = |world: &World, id: u32| {
            let r = world.resource::<SimState>().world.peek(FormId(id)).unwrap();
            (r.pos, r.rot[2])
        };
        let rides = |world: &World| world.resource::<ScriptState>().rt.as_ref().unwrap().game.vehicle_rider(FormId(NPC)).map(|r| (r.pose.pos, r.pose.heading));
        let near = |a: ([f32; 3], f32), b: ([f32; 3], f32)| a.0.iter().zip(b.0).all(|(a, b)| (a - b).abs() < 0.01) && (a.1 - b.1).abs() < 0.001;

        let bridge = Phase2dBridge::new();
        let mut world = new_world();
        world.insert_resource(bridge.clone());
        spawn(&bridge);
        let mount = Phase2dAction::Command { owner: own.clone(), command: Phase2dCommand::MountActor { token, seat_index: 1, actor: NPC } };
        bridge.apply_actions(&[mount]);
        frame(&mut world);
        assert!(near(place(&world, NPC), ([16.0, -6.0, 56.0], 0.0)), "{:?}", place(&world, NPC));
        assert_eq!(rides(&world), Some(place(&world, NPC)));
        assert!(world.resource::<ScriptState>().rt.as_ref().unwrap().game.teleported.contains(&FormId(NPC)), "the AI hears of it");

        // The vehicle drives on and turns a quarter to the right (its front now east).
        let quarter = Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2).to_array();
        let phys_id = bridge.render_snapshot()[0].phys_id;
        world.resource_mut::<PhysState>().world.remove_vehicle(phys_id);
        bridge.test_set_vehicle_pose(token, [1000.0, 200.0, 40.0], quarter);
        bridge.lock().vehicles.get_mut(&token).unwrap().spawned_in_phys = false;
        frame(&mut world);
        let driven = ([994.0, 184.0, 56.0], std::f32::consts::FRAC_PI_2);
        assert!(near(place(&world, NPC), driven), "{:?}", place(&world, NPC));

        // Saved and loaded, by way of the save's own format.
        bridge.lock().vehicles.get_mut(&token).unwrap().seats[0] = Some(PLAYER_REF);
        let section = bridge.build_save_section(world.resource::<SimState>()).unwrap();
        assert_eq!(section.vehicles[0].seats, [SavedVehicleSeat { seat: 1, actor: NPC }], "not the player's");
        let section: CodemodVehiclesSection = serde_json::from_value(serde_json::to_value(section).unwrap()).unwrap();
        let loaded = Phase2dBridge::new();
        loaded.restore_from_save(Some(section.clone()));
        let mut after = new_world();
        after.insert_resource(loaded.clone());
        spawn(&loaded);
        frame(&mut after);
        assert!(near(place(&after, NPC), driven), "{:?}", place(&after, NPC));
        assert_eq!(rides(&after), Some(place(&after, NPC)));
        assert_eq!(loaded.lock().vehicles[&token].seats, [None, Some(NPC)]);
        let seat = after.resource::<nvf_play::furniture::PlayerSeat>();
        assert!(seat.hold.is_none() && !seat.seated);
        assert_eq!(after.resource::<nvf_play::player::Player>().feet, [7.0; 3]);

        // Out at the seat's exit place, turned by the vehicle, and no longer held.
        let out = Phase2dAction::Command { owner: own.clone(), command: Phase2dCommand::DismountActor { token, actor: NPC } };
        loaded.apply_actions(&[out]);
        frame(&mut after);
        let exit = transform_point([1000.0, 200.0, 40.0], quarter, [-98.0, 0.0, 28.0]);
        assert!(near(place(&after, NPC), (exit, std::f32::consts::FRAC_PI_2)), "{:?}", place(&after, NPC));
        assert_eq!(rides(&after), None);

        // A saved rider the loaded game does not have leaves its seat free.
        let mut orphan = section;
        orphan.vehicles[0].seats[0].actor = GONE;
        let bridge = Phase2dBridge::new();
        bridge.restore_from_save(Some(orphan));
        let mut world = new_world();
        world.insert_resource(bridge.clone());
        spawn(&bridge);
        frame(&mut world);
        assert_eq!(bridge.lock().vehicles[&token].seats, [None, None]);
    }

    use nvf_play::phys::cells::{PhysCell, Space};
    use nvf_play::phys::{LoadedCell, PhysState, StagedPhys, SwapArrival};
    use nvf_play::script::ScriptState;
    use nvf_play::sim::{test_world, SimState};
    const NPC: u32 = 0x801;
    const HOUSE: u32 = 0x900;

    fn rolling_spec() -> VehicleSpec {
        let wheel = |x: f32, y: f32| fnv_codemod::phase2d::WheelSpec {
            mount: [x, y, -14.0], radius: 22.0, travel: 24.0, stiffness: 24_000.0, damping: 3_200.0,
            steerable: y > 0.0, driven: y < 0.0, max_steer_rad: 0.5, grip: 1.6,
        };
        VehicleSpec { wheels: vec![wheel(-40.0, 70.0), wheel(40.0, 70.0), wheel(-40.0, -70.0), wheel(40.0, -70.0)], ..sample_spec(false) }
    }

    /// Ground of 8000 by 8000 units in the first exterior cell.
    fn floor(phys: &mut PhysState) {
        let solid = fnv_phys::primitive::Primitive { bounds: [4000.0, 4000.0, 20.0], kind: fnv_phys::primitive::PrimitiveKind::Box, layer: Some(u32::from(fnv_phys::layers::GROUND)) };
        let solid = fnv_phys::primitive::primitive_object(&solid, fnv_phys::primitive::BoundsMeaning::HalfExtents).unwrap();
        let pose = fnv_phys::RefPose { form_id: 1, position: [2000.0, 2000.0, -20.0], rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], scale: 1.0 };
        phys.world.add_ref(&pose, &[solid]);
        phys.cells.insert(PhysCell::Exterior(0, 0), LoadedCell { refs: vec![1], ..Default::default() });
    }

    /// What the three systems read, with one NPC.
    fn waiting_world() -> World {
        let mut base = test_world::item_base(0x800);
        (base.sig, base.data) = (*b"NPC_", BaseData::Actor(fnv_sim::forms::ActorBase { entries: Vec::new(), attributes: None }));
        let mut npc = test_world::placed(NPC, 0x800);
        npc.sig = *b"ACHR";
        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<StagedPhys>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.init_resource::<Messages<nvf_play::OpenContainer>>();
        world.init_resource::<NextState<nvf_play::PlayState>>();
        world.insert_resource(State::new(nvf_play::PlayState::Playing));
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0, pitch: 0.0, eye_height: 0.0, feet: [7.0; 3],
            body_eye: None, body_view: None, placed: None,
        });
        world.insert_resource(ScriptState::over_no_plugins());
        world.insert_resource(test_world::sim(vec![base], vec![npc]));
        world
    }

    /// Frames in the game's order, the place beyond a seamless door stepped with its streaming.
    fn frames(world: &mut World, n: usize) {
        for _ in 0..n {
            world.run_system_once(pre_physics_vehicles).unwrap();
            if let Some(beyond) = world.resource_mut::<StagedPhys>().0.as_deref_mut() {
                beyond.world.step();
            }
            world.run_system_once(hold_vehicles).unwrap();
            world.resource_mut::<PhysState>().world.step();
            world.run_system_once(post_physics_vehicles).unwrap();
        }
    }

    /// The player leaves a driving vehicle with an NPC in it, through a door and by walking
    /// off, for some seconds: both are where they were, and go on once the ground is back.
    /// A save made indoors has the vehicle outside when it is loaded there.
    #[test]
    fn a_vehicle_waits_with_its_npc_while_its_ground_is_not_loaded() {
        let (own, token) = (owner("driver"), HandleToken::new(1).unwrap());
        let spec = rolling_spec();
        let spawn = |bridge: &Phase2dBridge| {
            let commands = [
                Phase2dCommand::DefineVehicle { spec: spec.clone() },
                Phase2dCommand::SpawnVehicle { token, vehicle_key: "buggy".into(), pos: [2000.0, 1000.0, 40.0], rot: [0.0, 0.0, 0.0, 1.0] },
            ];
            bridge.apply_actions(&commands.map(|command| Phase2dAction::Command { owner: own.clone(), command }));
        };
        let car = |bridge: &Phase2dBridge| bridge.lock().vehicles[&token].last_state.clone();
        let npc = |world: &World| world.resource::<SimState>().world.peek(FormId(NPC)).unwrap().pos;

        let bridge = Phase2dBridge::new();
        let mut world = waiting_world();
        world.insert_resource(bridge.clone());
        floor(&mut world.resource_mut::<PhysState>());
        spawn(&bridge);
        let command = |command| Phase2dAction::Command { owner: own.clone(), command };
        bridge.apply_actions(&[
            command(Phase2dCommand::MountActor { token, seat_index: 0, actor: NPC }),
            command(Phase2dCommand::SetControls { token, controls: VehicleControls { throttle: 0.4, ..Default::default() } }),
        ]);
        frames(&mut world, 120);
        let rolling = |s: &VehicleState| s.pos[1] > 1010.0 && s.speed_kmh > 1.0 && s.pos[2] > 0.0;
        assert!(rolling(&car(&bridge)), "{:?}", car(&bridge));

        let indoors = Space::Interior(HOUSE);
        for (space, why) in [(indoors, "through a door"), (Space::Exterior, "walked off")] {
            let (at, seat) = (car(&bridge), npc(&world));
            world.resource_mut::<PhysState>().reset(space);
            frames(&mut world, 300);
            let now = car(&bridge);
            assert_eq!((now.pos, now.rot, now.speed_kmh, npc(&world)), (at.pos, at.rot, 0.0, seat), "{why}");
            world.resource_mut::<PhysState>().reset(Space::Exterior);
            floor(&mut world.resource_mut::<PhysState>());
            frames(&mut world, 60);
            let now = car(&bridge);
            assert!(rolling(&now) && now.pos[1] > at.pos[1] && npc(&world) != seat, "{why}: it goes on: {now:?}");
        }

        // Through a seamless door and back: its physics world goes on beside the player's.
        let cross = |world: &mut World, feet: [f32; 3]| {
            let mut staged = world.resource_mut::<StagedPhys>().0.take().unwrap();
            world.resource_mut::<PhysState>().swap_place(&mut staged, SwapArrival { feet, heading_deg: 0.0 });
            world.resource_mut::<StagedPhys>().0 = Some(staged);
        };
        let mut house = PhysState::default();
        house.reset(indoors);
        world.resource_mut::<StagedPhys>().0 = Some(Box::new(house));
        let (at, seat) = (car(&bridge), npc(&world));
        assert!(at.speed_kmh > 1.0);
        cross(&mut world, [0.0; 3]);
        frames(&mut world, 300);
        let now = car(&bridge);
        assert_eq!((now.pos, now.rot, now.speed_kmh, npc(&world)), (at.pos, at.rot, 0.0, seat), "beyond a seamless door");
        assert!(bridge.render_snapshot()[0].away && bridge.vehicles_snapshot().is_empty(), "not to be seen or entered in the house");
        cross(&mut world, [3000.0, 3000.0, 10.0]);
        frames(&mut world, 1);
        let now = car(&bridge);
        assert!(now.pos.iter().zip(at.pos).all(|(a, b)| (a - b).abs() < 20.0), "no jump: {now:?} after {at:?}");
        frames(&mut world, 60);
        assert!(rolling(&car(&bridge)) && car(&bridge).pos[1] > at.pos[1], "it goes on: {:?}", car(&bridge));
        assert!(!bridge.render_snapshot()[0].away && bridge.vehicles_snapshot().len() == 1);

        // Saved indoors and loaded there: the vehicle is not in the house, and waits.
        world.resource_mut::<PhysState>().reset(indoors);
        frames(&mut world, 10);
        let (at, seat) = (car(&bridge), npc(&world));
        let section = bridge.build_save_section(world.resource::<SimState>()).unwrap();
        assert_eq!(section.vehicles[0].place, Some(SavedVehiclePlace { world: 0, interior: None }));
        let loaded = Phase2dBridge::new();
        loaded.restore_from_save(Some(section));
        let mut after = waiting_world();
        after.insert_resource(loaded.clone());
        after.resource_mut::<PhysState>().space = indoors;
        spawn(&loaded);
        frames(&mut after, 300);
        assert_eq!((car(&loaded).pos, npc(&after)), (at.pos, seat));
        let phys_id = loaded.render_snapshot()[0].phys_id;
        assert!(after.resource::<PhysState>().world.vehicle_state(phys_id).is_none(), "nothing of it in the house");
        after.resource_mut::<PhysState>().reset(Space::Exterior);
        floor(&mut after.resource_mut::<PhysState>());
        frames(&mut after, 60);
        assert!((car(&loaded).pos[2] - at.pos[2]).abs() < 15.0 && car(&loaded).wheels.iter().any(|w| w.grounded), "{:?}", car(&loaded));
    }

    /// A mod hitches its trailer on a load indoors, where neither vehicle has a body: the
    /// hitch waits for them, and is made again when they get new bodies.
    #[test]
    fn a_hitch_waits_for_the_bodies_and_follows_them() {
        let own = owner("driver");
        let [car, trailer, hitch] = [1, 2, 3].map(|t| HandleToken::new(t).unwrap());
        let command = |command| Phase2dAction::Command { owner: own.clone(), command };
        let spawn = |bridge: &Phase2dBridge| {
            bridge.apply_actions(&["car", "trailer"].map(|key| command(Phase2dCommand::DefineVehicle {
                spec: VehicleSpec { vehicle_key: key.into(), ..rolling_spec() },
            })));
            bridge.apply_actions(&[(car, "car", 1000.0), (trailer, "trailer", 760.0)].map(|(token, key, y)| command(Phase2dCommand::SpawnVehicle {
                token, vehicle_key: key.into(), pos: [2000.0, y, 40.0], rot: [0.0, 0.0, 0.0, 1.0],
            })));
        };
        let outside = Phase2dBridge::new();
        let mut world = waiting_world();
        world.insert_resource(outside.clone());
        floor(&mut world.resource_mut::<PhysState>());
        spawn(&outside);
        frames(&mut world, 1);
        let section = outside.build_save_section(world.resource::<SimState>()).unwrap();

        let bridge = Phase2dBridge::new();
        bridge.restore_from_save(Some(section));
        let mut world = waiting_world();
        world.insert_resource(bridge.clone());
        world.resource_mut::<PhysState>().reset(Space::Interior(HOUSE));
        spawn(&bridge);
        bridge.apply_actions(&[command(Phase2dCommand::AttachVehicleJoint {
            token: hitch,
            spec: VehicleJointSpec {
                kind: VehicleJointKind::Hitch, vehicle_a: car, target: VehicleJointTarget::Vehicle(trailer),
                anchor_a: [0.0, -120.0, 0.0], anchor_b: [0.0, 120.0, 0.0], rest_length: 0.0, break_force: 0.0, winch_speed: 0.0,
            },
        })]);
        let made = |bridge: &Phase2dBridge| bridge.lock().joints.get(&hitch).map(|j| j.spawned_in_phys);
        for _ in 0..20 {
            bridge.lock().vehicles.get_mut(&car).unwrap().pending_forces.push(([0.0, 9.0e9, 0.0], [0.0; 3]));
            frames(&mut world, 1);
        }
        assert_eq!(made(&bridge), Some(false), "it waits");
        assert!(bridge.lock().vehicles[&car].pending_forces.is_empty(), "pushes do not add up");

        let apart = |bridge: &Phase2dBridge| {
            let st = bridge.lock();
            let [a, b] = [car, trailer].map(|t| st.vehicles[&t].last_state.pos);
            (a[0] - b[0]).hypot(a[1] - b[1])
        };
        world.resource_mut::<PhysState>().reset(Space::Exterior);
        floor(&mut world.resource_mut::<PhysState>());
        bridge.apply_actions(&[command(Phase2dCommand::SetControls { token: car, controls: VehicleControls { throttle: 1.0, ..Default::default() } })]);
        frames(&mut world, 120);
        let y = bridge.lock().vehicles[&car].last_state.pos[1];
        assert!(made(&bridge) == Some(true) && y > 1010.0 && (apart(&bridge) - 240.0).abs() < 15.0, "{y}, {}", apart(&bridge));

        // Their physics world is let go while the player is elsewhere, and another one comes.
        let mut other = PhysState::default();
        floor(&mut other);
        *world.resource_mut::<PhysState>() = other;
        frames(&mut world, 120);
        let on = bridge.lock().vehicles[&car].last_state.pos[1];
        assert!(made(&bridge) == Some(true) && on > y && (apart(&bridge) - 240.0).abs() < 15.0, "{on}, {}", apart(&bridge));
        assert!(bridge.lock().pending_joint_broken_events.is_empty());
    }

    /// The physics world with a vehicle's body is let go and another one comes: the new body has
    /// the power limit, what it drives through and the shot boxes the mod set on the old one.
    #[test]
    fn a_new_body_has_what_the_mod_set_on_the_old_one() {
        let own = owner("driver");
        let car = HandleToken::new(1).unwrap();
        let bridge = Phase2dBridge::new();
        let mut world = waiting_world();
        world.insert_resource(bridge.clone());
        bridge.apply_actions(&[
            Phase2dCommand::DefineVehicle { spec: rolling_spec() },
            Phase2dCommand::SpawnVehicle { token: car, vehicle_key: "buggy".into(), pos: [2000.0, 1000.0, 40.0], rot: [0.0, 0.0, 0.0, 1.0] },
            Phase2dCommand::SetPowerLimit { token: car, limit: 0.25 },
            Phase2dCommand::SetPassThrough { token: car, refs: vec![0x951] },
            Phase2dCommand::SetShotBoxes { vehicle_key: "buggy".into(), boxes: vec![fnv_codemod::phase2d::ShotBox { center: [0.0, 0.0, 200.0], half_extents: [20.0; 3] }] },
        ].map(|command| Phase2dAction::Command { owner: own.clone(), command }));
        let id = bridge.lock().vehicles[&car].phys_id;
        for body in ["first", "second"] {
            let mut phys = PhysState::default();
            floor(&mut phys);
            *world.resource_mut::<PhysState>() = phys;
            frames(&mut world, 3);
            let at = bridge.lock().vehicles[&car].last_state.pos;
            let mut phys = world.resource_mut::<PhysState>();
            assert_eq!(phys.world.vehicle_power_limit(id), Some(0.25), "{body}");
            assert_eq!(phys.world.vehicle_passes_through(id, 0x951), Some(true), "{body}");
            let shot = phys.world.queries().shot_ray([at[0] + 100.0, at[1], at[2] + 200.0], [-1.0, 0.0, 0.0], 200.0, &fnv_phys::Filter::default(), None);
            assert!(shot.is_some(), "{body}: its box is hit");
        }
    }

    /// A tow chain to an object in the world, attached as the vehicle is spawned, before the
    /// cell of both is in: it waits for the object.
    #[test]
    fn a_tow_chain_to_an_object_waits_for_its_cell() {
        const LOG: u32 = 0x950;
        let own = owner("driver");
        let [car, chain] = [1, 2].map(|t| HandleToken::new(t).unwrap());
        let bridge = Phase2dBridge::new();
        let mut world = waiting_world();
        world.insert_resource(bridge.clone());
        bridge.apply_actions(&[
            Phase2dCommand::DefineVehicle { spec: rolling_spec() },
            Phase2dCommand::SpawnVehicle { token: car, vehicle_key: "buggy".into(), pos: [2000.0, 1000.0, 40.0], rot: [0.0, 0.0, 0.0, 1.0] },
            Phase2dCommand::AttachVehicleJoint {
                token: chain,
                spec: VehicleJointSpec {
                    kind: VehicleJointKind::TowChain, vehicle_a: car, target: VehicleJointTarget::WorldRef(LOG),
                    anchor_a: [0.0, -90.0, 0.0], anchor_b: [0.0; 3], rest_length: 200.0, break_force: 0.0, winch_speed: 0.0,
                },
            },
        ].map(|command| Phase2dAction::Command { owner: own.clone(), command }));
        let made = || bridge.lock().joints.get(&chain).map(|j| j.spawned_in_phys);
        frames(&mut world, 1);
        assert_eq!(made(), Some(false), "not tried with the body just made");
        frames(&mut world, 10);
        assert_eq!(made(), Some(false), "it waits with the vehicle");

        let mut phys = world.resource_mut::<PhysState>();
        floor(&mut phys);
        let log = fnv_phys::primitive::Primitive { bounds: [20.0; 3], kind: fnv_phys::primitive::PrimitiveKind::Box, layer: Some(u32::from(fnv_phys::layers::CLUTTER)) };
        let mut log = fnv_phys::primitive::primitive_object(&log, fnv_phys::primitive::BoundsMeaning::HalfExtents).unwrap();
        (log.motion, log.mass) = (fnv_collide::Motion::Dynamic, 50.0);
        let pose = fnv_phys::RefPose { form_id: LOG, position: [2000.0, 750.0, 25.0], rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], scale: 1.0 };
        phys.world.add_ref(&pose, &[log]);
        frames(&mut world, 3);
        assert_eq!(made(), Some(true));
    }

    #[test]
    fn shot_boxes_see_mount_transfer_and_dismount_in_the_same_step() {
        let bridge = Phase2dBridge::new();
        let mut world = World::new();
        world.insert_resource(bridge.clone());
        world.init_resource::<nvf_play::phys::PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        let apply = |cmd| bridge.lock().apply_command(owner("driver"), cmd);
        apply(Phase2dCommand::DefineVehicle {
            spec: sample_spec(false),
        });
        apply(Phase2dCommand::SetShotBoxes {
            vehicle_key: "buggy".into(),
            boxes: vec![fnv_codemod::phase2d::ShotBox {
                center: [0.0, 0.0, 80.0],
                half_extents: [20.0; 3],
            }],
        });
        let a = HandleToken::new(1).unwrap();
        let b = HandleToken::new(2).unwrap();
        for (token, y) in [(a, 0.0), (b, 400.0)] {
            apply(Phase2dCommand::SpawnVehicle {
                token,
                vehicle_key: "buggy".into(),
                pos: [0.0, y, 40.0],
                rot: [0.0, 0.0, 0.0, 1.0],
            });
        }
        let mount = |token| Phase2dCommand::MountActor {
            token,
            seat_index: 0,
            actor: PLAYER_REF,
        };
        let mut blocked = |command| {
            apply(command);
            world.run_system_once(pre_physics_vehicles).unwrap();
            let mut phys = world.resource_mut::<nvf_play::phys::PhysState>();
            [0.0, 400.0].map(|y| {
                phys.world
                    .queries()
                    .shot_ray(
                        [100.0, y, 120.0],
                        [-1.0, 0.0, 0.0],
                        200.0,
                        &fnv_phys::Filter::default(),
                        Some(PLAYER_REF),
                    )
                    .is_some()
            })
        };
        assert_eq!(blocked(mount(a)), [false, true]);
        assert_eq!(blocked(mount(b)), [true, false]);
        let leave = Phase2dCommand::DismountActor {
            token: b,
            actor: PLAYER_REF,
        };
        assert_eq!(blocked(leave), [true, true]);
    }

    #[test]
    fn mount_validation_rejects_occupied_seat_oob_and_missing_trunk() {
        let bridge = Phase2dBridge::new();
        let own = owner("test-mod");
        let tok = HandleToken::new(1).unwrap();
        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: sample_spec(false),
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: tok,
                    vehicle_key: "buggy".into(),
                    pos: [0.0, 0.0, 40.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);
        // Out-of-bounds seat index rejected.
        assert!(bridge.validate_mount(&own, tok, 1, 0x14).is_err());
        // Missing trunk rejected.
        assert!(bridge.validate_open_trunk(&own, tok).is_err());
        // Seat 0 valid initially, then occupied by 0x14 -> another actor 0x99 rejected.
        assert!(bridge.validate_mount(&own, tok, 0, 0x14).is_ok());
        bridge.lock().vehicles.get_mut(&tok).unwrap().seats[0] = Some(0x14);
        assert!(bridge.validate_mount(&own, tok, 0, 0x99).is_err());
        assert!(bridge.validate_mount(&own, tok, 0, 0x14).is_ok());
    }

    #[test]
    fn save_reload_resave_without_opening_trunk_preserves_items_and_clears_prior_session() {
        let bridge = Phase2dBridge::new();
        let own = owner("wasteland-buggy");
        let tok1 = HandleToken::new(1).unwrap();
        // Restore saved vehicle with trunk items.
        bridge.restore_from_save(Some(CodemodVehiclesSection {
            version: 1,
            vehicles: vec![SavedCodemodVehicle {
                mod_id: "wasteland-buggy".into(),
                vehicle_key: "buggy".into(),
                pos: [10.0, 20.0, 30.0],
                rot: [0.0, 0.0, 0.0, 1.0],
                trunk_items: vec![SavedVehicleTrunkItem { item: 0x00015169, count: 7 }], seats: vec![], place: None,
            }],
        }));
        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: sample_spec(true),
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: tok1,
                    vehicle_key: "buggy".into(),
                    pos: [0.0, 0.0, 0.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);
        // Trunk was NEVER opened (`trunk_initialized == false`), yet restored_trunk_items must survive!
        let st = bridge.lock();
        let v = st.vehicles.get(&tok1).unwrap();
        assert_eq!(v.last_state.pos, [10.0, 20.0, 30.0]);
        assert!(!v.trunk_initialized);
        assert_eq!(v.restored_trunk_items.len(), 1);
        assert_eq!(v.restored_trunk_items[0].count, 7);
        drop(st);

        // Restoring a new save retires prior-session vehicles cleanly.
        bridge.restore_from_save(None);
        assert!(bridge.lock().vehicles.is_empty());
    }

    #[test]
    fn retire_vehicle_queues_npc_dismount_and_load_failure_reclaims_handle() {
        let bridge = Phase2dBridge::new();
        let own = owner("test-mod");
        let tok = HandleToken::new(42).unwrap();
        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: sample_spec(true),
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: tok,
                    vehicle_key: "buggy".into(),
                    pos: [5.0, 6.0, 7.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);
        // Seat an NPC (non-player actor 0x104E83).
        bridge.lock().vehicles.get_mut(&tok).unwrap().seats[0] = Some(0x0010_4E83);
        bridge.report_load_failed(tok);
        let finished = bridge.drain_finished_handles();
        assert_eq!(finished, vec![(own, tok)]);
        let st = bridge.lock();
        assert!(st.vehicles.is_empty());
        assert_eq!(st.pending_dismount_actors.len(), 1);
        assert_eq!(st.pending_dismount_actors[0].actor, 0x0010_4E83);
    }

    #[test]
    fn build_save_section_bounds_vehicles_and_trunk_items_for_save_roundtrip() {
        let play = nvf_play::script_draw::tests::play_over(&[]);
        let sim = nvf_play::sim::SimState::new(play.lo, play.schema, play.index);
        let bridge = Phase2dBridge::new();

        // Pre-load 100 tombstones (some with >256 trunk items) plus 80 live vehicles => 180 > 128.
        let mut tombstones = Vec::new();
        for i in 0..100u32 {
            tombstones.push(SavedCodemodVehicle {
                mod_id: "uninstalled-mod".into(),
                vehicle_key: format!("tomb-{i}"),
                pos: [0.0, 0.0, 0.0],
                rot: [0.0, 0.0, 0.0, 1.0],
                trunk_items: (1..=300u32)
                    .map(|item| SavedVehicleTrunkItem { item, count: 1 })
                    .collect(),
                seats: vec![], place: None,
            });
        }
        bridge.restore_from_save(Some(CodemodVehiclesSection {
            version: 1,
            vehicles: tombstones,
        }));

        let mut actions = Vec::new();
        for i in 0..80u32 {
            let mod_owner = owner(&format!("overflow-mod-{}", i / 8));
            let mut spec = sample_spec(true);
            spec.vehicle_key = format!("live-{i}");
            actions.push(Phase2dAction::Command {
                owner: mod_owner.clone(),
                command: Phase2dCommand::DefineVehicle { spec },
            });
            actions.push(Phase2dAction::Command {
                owner: mod_owner,
                command: Phase2dCommand::SpawnVehicle {
                    token: HandleToken::new(i as u64 + 1).unwrap(),
                    vehicle_key: format!("live-{i}"),
                    pos: [i as f32, 0.0, 10.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            });
        }
        bridge.apply_actions(&actions);
        // Give the first live vehicle >256 restored trunk items.
        {
            let mut st = bridge.lock();
            let first = st.vehicles.get_mut(&HandleToken::new(1).unwrap()).unwrap();
            first.restored_trunk_items = (1..=300u32)
                .map(|item| SavedVehicleTrunkItem { item, count: 2 })
                .collect();
        }

        let section = bridge.build_save_section(&sim).expect("save section");
        assert_eq!(section.vehicles.len(), fnv_save::MAX_CODEMOD_SAVED_VEHICLES);
        // All 80 live vehicles must be emitted before tombstones.
        let live_count = section
            .vehicles
            .iter()
            .filter(|v| v.mod_id.starts_with("overflow-mod-"))
            .count();
        assert_eq!(live_count, 80);
        for v in &section.vehicles {
            assert!(v.trunk_items.len() <= fnv_save::MAX_CODEMOD_TRUNK_ITEMS);
        }

        let mut body = fnv_save::SaveBody::new((), fnv_save::EngineSnapshot::default());
        body.codemod_vehicles_v1 = Some(section);
        let bytes = serde_json::to_vec(&body).expect("serialize SaveBody");
        let parsed: fnv_save::SaveBody<()> =
            serde_json::from_slice(&bytes).expect("round-trip SaveBody must succeed within bounds");
        let rt = parsed.codemod_vehicles_v1.expect("vehicles section present");
        assert_eq!(rt.vehicles.len(), fnv_save::MAX_CODEMOD_SAVED_VEHICLES);
    }

    #[test]
    fn per_tick_command_queues_are_bounded() {
        let bridge = Phase2dBridge::new();
        let own = owner("spam-mod");
        let tok = HandleToken::new(1).unwrap();
        let mut actions = Vec::new();
        for i in 0..200u32 {
            actions.push(Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::MountActor {
                    token: tok,
                    seat_index: 0,
                    actor: i + 1,
                },
            });
            actions.push(Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DismountActor {
                    token: tok,
                    actor: i + 1,
                },
            });
            actions.push(Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::OpenVehicleTrunk { token: tok },
            });
        }
        bridge.apply_actions(&actions);
        let st = bridge.lock();
        assert_eq!(st.pending_mount.len(), MAX_PENDING_MOUNTS);
        assert_eq!(st.pending_dismount.len(), MAX_PENDING_DISMOUNTS);
        assert_eq!(st.pending_trunk_open.len(), MAX_PENDING_TRUNK_OPENS);
    }

    #[test]
    fn retire_vehicle_tears_down_coupled_joints_and_validates_winch_kind() {
        let bridge = Phase2dBridge::new();
        let own = owner("convoy-mod");
        let tractor = HandleToken::new(10).unwrap();
        let trailer = HandleToken::new(11).unwrap();
        let hitch = HandleToken::new(12).unwrap();
        let winch = HandleToken::new(13).unwrap();
        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle {
                    spec: sample_spec(false),
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: tractor,
                    vehicle_key: "buggy".into(),
                    pos: [0.0, 200.0, 40.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: trailer,
                    vehicle_key: "buggy".into(),
                    pos: [0.0, 0.0, 40.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::AttachVehicleJoint {
                    token: hitch,
                    spec: VehicleJointSpec {
                        kind: VehicleJointKind::Hitch,
                        vehicle_a: tractor,
                        target: VehicleJointTarget::Vehicle(trailer),
                        anchor_a: [0.0, -90.0, 0.0],
                        anchor_b: [0.0, 90.0, 0.0],
                        rest_length: 0.0,
                        break_force: 0.0,
                        winch_speed: 0.0,
                    },
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::AttachVehicleJoint {
                    token: winch,
                    spec: VehicleJointSpec {
                        kind: VehicleJointKind::Winch,
                        vehicle_a: tractor,
                        target: VehicleJointTarget::Vehicle(trailer),
                        anchor_a: [0.0, -90.0, 0.0],
                        anchor_b: [0.0, 90.0, 0.0],
                        rest_length: 120.0,
                        break_force: 50_000.0,
                        winch_speed: 60.0,
                    },
                },
            },
        ]);
        // Hitch rejects set_winch_length; winch accepts it.
        assert!(bridge.validate_winch_joint(&own, hitch).is_err());
        assert!(bridge.validate_winch_joint(&own, winch).is_ok());

        // Retiring the trailer tears down both coupled joints, emits broken events, and reclaims both handles.
        bridge.apply_actions(&[Phase2dAction::Scope(ScopeEvent::HandlesReleased {
            owner: own.clone(),
            released: vec![(
                trailer,
                fnv_codemod::owned_handles::OwnedResource::new(
                    fnv_codemod::owned_handles::HandleKind::Vehicle,
                    0,
                ),
            )],
        })]);
        let finished = bridge.drain_finished_handles();
        assert_eq!(finished, vec![(own.clone(), hitch), (own, winch)]);
        let st = bridge.lock();
        assert!(st.joints.is_empty());
        assert_eq!(st.pending_joint_broken_events.len(), 2);
    }

    #[test]
    fn build_save_section_omits_non_finite_poses_and_preserves_valid_vehicles() {
        let play = nvf_play::script_draw::tests::play_over(&[]);
        let sim = nvf_play::sim::SimState::new(play.lo, play.schema, play.index);
        let bridge = Phase2dBridge::new();
        let own = owner("pose-mod");
        let bad_lin = HandleToken::new(1).unwrap();
        let bad_ang = HandleToken::new(2).unwrap();
        let overflow_ang = HandleToken::new(3).unwrap();
        let good = HandleToken::new(4).unwrap();

        let mut spec_bad_lin = sample_spec(false);
        spec_bad_lin.vehicle_key = "bad-lin".into();
        let mut spec_bad_ang = sample_spec(false);
        spec_bad_ang.vehicle_key = "bad-ang".into();
        let mut spec_overflow_ang = sample_spec(false);
        spec_overflow_ang.vehicle_key = "overflow-ang".into();
        let mut spec_good = sample_spec(false);
        spec_good.vehicle_key = "good".into();

        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle { spec: spec_bad_lin },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: bad_lin,
                    vehicle_key: "bad-lin".into(),
                    pos: [f32::NAN, 0.0, 0.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle { spec: spec_bad_ang },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: bad_ang,
                    vehicle_key: "bad-ang".into(),
                    pos: [10.0, 20.0, 30.0],
                    rot: [0.0, f32::INFINITY, 0.0, 1.0],
                },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle { spec: spec_overflow_ang },
            },
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::SpawnVehicle {
                    token: overflow_ang,
                    vehicle_key: "overflow-ang".into(),
                    pos: [10.0, 20.0, 30.0],
                    rot: [1e20_f32, 0.0, 0.0, 0.0],
                },
            },
        ]);

        // When only invalid-pose vehicles exist, the entire section is cleanly omitted.
        assert!(bridge.build_save_section(&sim).is_none());

        // Add one valid sibling vehicle: only the valid vehicle is serialized and round-trips cleanly.
        bridge.apply_actions(&[
            Phase2dAction::Command {
                owner: own.clone(),
                command: Phase2dCommand::DefineVehicle { spec: spec_good },
            },
            Phase2dAction::Command {
                owner: own,
                command: Phase2dCommand::SpawnVehicle {
                    token: good,
                    vehicle_key: "good".into(),
                    pos: [100.0, 200.0, 50.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                },
            },
        ]);

        let section = bridge
            .build_save_section(&sim)
            .expect("valid sibling vehicle must survive omission of invalid poses");
        assert_eq!(section.vehicles.len(), 1);
        assert_eq!(section.vehicles[0].vehicle_key, "good");
        assert_eq!(section.vehicles[0].pos, [100.0, 200.0, 50.0]);

        let mut body = fnv_save::SaveBody::new((), fnv_save::EngineSnapshot::default());
        body.codemod_vehicles_v1 = Some(section);
        let bytes = serde_json::to_vec(&body).expect("serialize SaveBody");
        // Only the emitted vehicle poses are inspected: `game` and the default
        // engine snapshot legitimately serialize `null` elsewhere in the body.
        let doc: serde_json::Value = serde_json::from_slice(&bytes).expect("serialize SaveBody shape");
        assert!(doc["game"].is_null(), "control: base nulls stay outside the vehicle check");
        let vehicles = doc["codemod_vehicles_v1"]["vehicles"]
            .as_array()
            .expect("vehicle entries present");
        assert_eq!(vehicles.len(), 1);
        for vehicle in vehicles {
            let pos = vehicle["pos"].as_array().expect("vehicle pos array");
            let rot = vehicle["rot"].as_array().expect("vehicle rot array");
            assert_eq!(pos.len(), 3, "vehicle pos must have 3 components: {pos:?}");
            assert_eq!(rot.len(), 4, "vehicle rot must have 4 components: {rot:?}");
            assert!(
                pos.iter().all(|c| c.is_number()) && rot.iter().all(|c| c.is_number()),
                "serialized vehicle poses must not emit null floats: pos={pos:?} rot={rot:?}"
            );
        }
        let parsed: fnv_save::SaveBody<()> =
            serde_json::from_slice(&bytes).expect("round-trip SaveBody must succeed");
        let rt = parsed.codemod_vehicles_v1.expect("valid vehicle preserved");
        assert_eq!(rt.vehicles.len(), 1);
        assert_eq!(rt.vehicles[0].vehicle_key, "good");
    }

    #[test]
    fn bind_ref_reads_sim_pose_rejects_duplicates_and_clears_on_unbind_and_release() {
        use nvf_play::phys::PhysState;
        use nvf_play::sim::test_world::{item_base, sim};

        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        let mut sim_state = sim(vec![item_base(0x123)], vec![]);
        let target = sim_state
            .world
            .place(
                FormId(0x123),
                None,
                [100.0, 200.0, 30.0],
                [0.0, 0.0, std::f32::consts::FRAC_PI_2],
                1,
            )
            .unwrap()
            .0;
        world.insert_resource(sim_state);
        let bridge = Phase2dBridge::new();
        world.insert_resource(bridge.clone());

        let own = owner("binder");
        let tok1 = HandleToken::new(1).unwrap();
        let tok_dup = HandleToken::new(2).unwrap();
        let tok2 = HandleToken::new(3).unwrap();
        let apply = |cmd| bridge.lock().apply_command(own.clone(), cmd);

        apply(Phase2dCommand::DefineVehicle {
            spec: sample_spec(true),
        });
        apply(Phase2dCommand::BindRef {
            token: tok1,
            vehicle_key: "buggy".into(),
            target_ref: target,
        });
        assert!(bridge.is_ref_bound(target));

        // Duplicate bind on the same ref is rejected and its handle returned as finished.
        apply(Phase2dCommand::BindRef {
            token: tok_dup,
            vehicle_key: "buggy".into(),
            target_ref: target,
        });
        assert_eq!(bridge.drain_finished_handles(), vec![(own.clone(), tok_dup)]);
        assert_eq!(bridge.render_snapshot().len(), 1);
        assert_eq!(bridge.render_snapshot()[0].bound_ref, Some(target));

        // Bound vehicles are omitted from the spawned-vehicle save section.
        assert!(bridge
            .build_save_section(world.resource::<nvf_play::sim::SimState>())
            .is_none());

        // Pre-physics reads target_ref's pose from SimState and spawns Rapier body there.
        world.run_system_once(pre_physics_vehicles).unwrap();
        let phys_id = bridge.render_snapshot()[0].phys_id;
        {
            let phys = world.resource::<PhysState>();
            let st = phys
                .world
                .vehicle_state(phys_id)
                .expect("bound vehicle in PhysWorld");
            assert!((st.pos[0] - 100.0).abs() < 1e-2);
            assert!((st.pos[1] - 200.0).abs() < 1e-2);
            assert!((st.pos[2] - 30.0).abs() < 1e-2);
            assert!(phys.world.is_vehicle_ref(target));
        }

        // UnbindRef clears bound_refs and queues phys despawn without blocking rebind.
        apply(Phase2dCommand::UnbindRef { token: tok1 });
        assert!(!bridge.is_ref_bound(target));
        assert!(bridge.render_snapshot().is_empty());
        world.run_system_once(pre_physics_vehicles).unwrap();
        {
            let phys = world.resource::<PhysState>();
            assert!(phys.world.vehicle_state(phys_id).is_none());
            assert!(!phys.world.is_vehicle_ref(target));
        }

        // Rebind and release via HandlesReleased also frees bound_refs cleanly.
        apply(Phase2dCommand::BindRef {
            token: tok2,
            vehicle_key: "buggy".into(),
            target_ref: target,
        });
        assert!(bridge.is_ref_bound(target));
        bridge.apply_actions(&[Phase2dAction::Scope(ScopeEvent::HandlesReleased {
            owner: own.clone(),
            released: vec![(
                tok2,
                fnv_codemod::owned_handles::OwnedResource::new(
                    fnv_codemod::owned_handles::HandleKind::Vehicle,
                    u64::from(target),
                ),
            )],
        })]);
        assert!(!bridge.is_ref_bound(target));
        assert!(bridge.render_snapshot().is_empty());

        // Missing target ref is retired cleanly without spawning at origin (H01).
        let tok_missing = HandleToken::new(4).unwrap();
        apply(Phase2dCommand::BindRef {
            token: tok_missing,
            vehicle_key: "buggy".into(),
            target_ref: 0x0009_9999,
        });
        world.run_system_once(pre_physics_vehicles).unwrap();
        assert_eq!(
            bridge.drain_finished_handles(),
            vec![(own.clone(), tok_missing)]
        );
        assert!(!bridge.is_ref_bound(0x0009_9999));

        // Disabled target ref is retired cleanly without spawning (H01).
        let disabled_ref = world
            .resource_mut::<nvf_play::sim::SimState>()
            .world
            .place(FormId(0x123), None, [50.0, 60.0, 70.0], [0.0; 3], 1)
            .unwrap()
            .0;
        world
            .resource_mut::<nvf_play::sim::SimState>()
            .world
            .set_enabled(FormId(disabled_ref), false)
            .unwrap();
        let tok_disabled = HandleToken::new(5).unwrap();
        apply(Phase2dCommand::BindRef {
            token: tok_disabled,
            vehicle_key: "buggy".into(),
            target_ref: disabled_ref,
        });
        world.run_system_once(pre_physics_vehicles).unwrap();
        assert_eq!(
            bridge.drain_finished_handles(),
            vec![(own, tok_disabled)]
        );
        assert!(!bridge.is_ref_bound(disabled_ref));
    }

    #[test]
    fn bind_ref_suspends_static_collider_restores_at_final_pose_and_preserves_cont_trunk() {
        use nvf_play::phys::PhysState;
        use nvf_play::sim::test_world::{item_base, sim};

        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.init_resource::<Messages<nvf_play::OpenContainer>>();
        world.init_resource::<Messages<nvf_play::RefRepose>>();
        world.insert_resource(State::new(nvf_play::PlayState::Playing));
        world.init_resource::<NextState<nvf_play::PlayState>>();
        world.insert_resource(nvf_play::script::ScriptState::over_no_plugins());
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });

        let cont_base = BaseForm {
            id: FormId(0x200),
            sig: *b"CONT",
            edid: Some("TestCont".into()),
            name: Some("Trunk Box".into()),
            script: None,
            prompt: None,
            voice_filter: false,
            data: BaseData::Container(fnv_sim::forms::Container {
                respawns: false,
                entries: vec![],
            }),
        };
        let mut sim_state = sim(vec![item_base(0x123), cont_base], vec![]);
        let cont_ref = sim_state
            .world
            .place(FormId(0x200), None, [0.0, 0.0, 40.0], [0.0; 3], 1)
            .unwrap();
        sim_state
            .world
            .add_item(cont_ref, FormId(0x123), 3)
            .unwrap();
        let non_cont_ref = sim_state
            .world
            .place(FormId(0x123), None, [500.0, 0.0, 40.0], [0.0; 3], 1)
            .unwrap();
        world.insert_resource(sim_state);

        // Add static colliders at the initial parked positions.
        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(phys
                .world
                .add_static_box(cont_ref.0, [0.0, 0.0, 40.0], [20.0, 20.0, 20.0]));
            phys.world.update_queries();
        }

        let bridge = Phase2dBridge::new();
        world.insert_resource(bridge.clone());
        let own = owner("trunk-binder");
        let tok_cont = HandleToken::new(10).unwrap();
        let tok_misc = HandleToken::new(11).unwrap();
        let apply = |cmd| bridge.lock().apply_command(own.clone(), cmd);
        apply(Phase2dCommand::DefineVehicle {
            spec: sample_spec(true),
        });
        apply(Phase2dCommand::BindRef {
            token: tok_cont,
            vehicle_key: "buggy".into(),
            target_ref: cont_ref.0,
        });
        apply(Phase2dCommand::BindRef {
            token: tok_misc,
            vehicle_key: "buggy".into(),
            target_ref: non_cont_ref.0,
        });
        world.run_system_once(pre_physics_vehicles).unwrap();

        // H03: static collider is suspended while bound — world raycast misses old parked spot!
        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(phys.world.is_ref_collision_suspended(cont_ref.0));
            let hit = phys.world.queries().ray(
                [0.0, 0.0, 120.0],
                [0.0, 0.0, -1.0],
                200.0,
                &fnv_phys::Filter::default(),
            );
            assert!(
                hit.is_none_or(|h| h.owner.key() != fnv_phys::Key::Ref(cont_ref.0)),
                "ghost static collider must not be hit while bound"
            );
        }

        // H05: CONT opens original ref without allocating synthetic trunk_base; non-CONT rejected.
        assert!(bridge.validate_open_trunk(&own, tok_cont).is_ok());
        assert!(bridge.validate_open_trunk(&own, tok_misc).is_err());
        assert!(bridge.lock().vehicles[&tok_cont].trunk_base.is_none());
        apply(Phase2dCommand::OpenVehicleTrunk { token: tok_cont });
        world.run_system_once(post_physics_vehicles).unwrap();
        assert_eq!(
            world.resource::<Messages<nvf_play::OpenContainer>>().len(),
            1
        );

        // Move bound vehicle to final pose and unbind: collider restored at final pose,
        // authoritative sim pose updated, RefRepose emitted, and CONT inventory preserved!
        let final_pos = [250.0, -120.0, 40.0];
        bridge.test_set_vehicle_pose(tok_cont, final_pos, [0.0, 0.0, 0.0, 1.0]);
        apply(Phase2dCommand::UnbindRef { token: tok_cont });
        world.run_system_once(pre_physics_vehicles).unwrap();
        world.run_system_once(post_physics_vehicles).unwrap();

        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(!phys.world.is_ref_collision_suspended(cont_ref.0));
            let old_hit = phys.world.queries().ray(
                [0.0, 0.0, 120.0],
                [0.0, 0.0, -1.0],
                200.0,
                &fnv_phys::Filter::default(),
            );
            assert!(
                old_hit.is_none_or(|h| h.owner.key() != fnv_phys::Key::Ref(cont_ref.0)),
                "old parked spot must have no static collider after unbind"
            );
            let new_hit = phys.world.queries().ray(
                [250.0, -120.0, 120.0],
                [0.0, 0.0, -1.0],
                200.0,
                &fnv_phys::Filter::default(),
            );
            assert_eq!(
                new_hit.map(|h| h.owner.key()),
                Some(fnv_phys::Key::Ref(cont_ref.0)),
                "static collider must be restored at final pose after unbind"
            );
        }
        let sim = world.resource::<nvf_play::sim::SimState>();
        let st = sim.world.peek(cont_ref).unwrap();
        assert!((st.pos[0] - final_pos[0]).abs() < 1e-2);
        assert!((st.pos[1] - final_pos[1]).abs() < 1e-2);
        assert!((st.pos[2] - final_pos[2]).abs() < 1e-2);
        assert_eq!(
            sim.world
                .inspect_inventory(cont_ref)
                .unwrap()
                .iter()
                .collect::<Vec<_>>(),
            vec![(FormId(0x123), 3)],
            "bound CONT inventory must survive unbind intact"
        );
        assert_eq!(world.resource::<Messages<nvf_play::RefRepose>>().len(), 1);
    }

    #[test]
    fn switching_saves_never_writes_old_bound_vehicle_pose_into_new_save() {
        use nvf_play::phys::PhysState;
        use nvf_play::sim::test_world::{item_base, sim};

        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.init_resource::<Messages<nvf_play::OpenContainer>>();
        world.init_resource::<Messages<nvf_play::RefRepose>>();
        world.insert_resource(State::new(nvf_play::PlayState::Playing));
        world.init_resource::<NextState<nvf_play::PlayState>>();
        world.insert_resource(nvf_play::script::ScriptState::over_no_plugins());
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });

        // Save A has target ref at [10, 20, 30].
        let mut sim_a = sim(vec![item_base(0x123)], vec![]);
        let target = sim_a
            .world
            .place(FormId(0x123), None, [10.0, 20.0, 30.0], [0.0; 3], 1)
            .unwrap();
        world.insert_resource(sim_a);

        let bridge = Phase2dBridge::new();
        world.insert_resource(bridge.clone());
        let own = owner("two-save");
        let tok = HandleToken::new(1).unwrap();
        let apply = |cmd| bridge.lock().apply_command(own.clone(), cmd);
        apply(Phase2dCommand::DefineVehicle {
            spec: sample_spec(false),
        });
        apply(Phase2dCommand::BindRef {
            token: tok,
            vehicle_key: "buggy".into(),
            target_ref: target.0,
        });
        world.run_system_once(pre_physics_vehicles).unwrap();

        // Verify R2-H02: internal vehicle physics ID maps back to the bound ESM ref.
        let phys_id = bridge.render_snapshot()[0].phys_id;
        assert_eq!(
            world
                .resource::<PhysState>()
                .world
                .resolve_hit_ref_id(phys_id),
            target.0
        );

        // Drive Save A's vehicle far away, then switch to Save B where the same ref sits elsewhere.
        bridge.test_set_vehicle_pose(tok, [900.0, 800.0, 700.0], [0.0, 0.0, 0.0, 1.0]);
        bridge.restore_from_save(None);

        let mut sim_b = sim(vec![item_base(0x123)], vec![]);
        let save_b_pos = [111.0, 222.0, 33.0];
        let target_b = sim_b
            .world
            .place(FormId(0x123), None, save_b_pos, [0.0; 3], 1)
            .unwrap();
        assert_eq!(target_b, target);
        world.insert_resource(sim_b);
        world.run_system_once(pre_physics_vehicles).unwrap();
        world.run_system_once(post_physics_vehicles).unwrap();

        let sim_b = world.resource::<nvf_play::sim::SimState>();
        let st_b = sim_b.world.peek(target_b).unwrap();
        assert_eq!(
            st_b.pos, save_b_pos,
            "Save A's driven bound pose must never leak into Save B"
        );
        assert_eq!(world.resource::<Messages<nvf_play::RefRepose>>().len(), 0);
    }

    #[test]
    fn switching_saves_after_unbind_before_pre_physics_despawns_old_body_without_pose_leak() {
        use nvf_play::phys::PhysState;
        use nvf_play::sim::test_world::{item_base, sim};

        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.init_resource::<Messages<nvf_play::OpenContainer>>();
        world.init_resource::<Messages<nvf_play::RefRepose>>();
        world.insert_resource(State::new(nvf_play::PlayState::Playing));
        world.init_resource::<NextState<nvf_play::PlayState>>();
        world.insert_resource(nvf_play::script::ScriptState::over_no_plugins());
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });

        let mut sim_a = sim(vec![item_base(0x123)], vec![]);
        let target = sim_a
            .world
            .place(FormId(0x123), None, [10.0, 20.0, 30.0], [0.0; 3], 1)
            .unwrap();
        world.insert_resource(sim_a);

        let bridge = Phase2dBridge::new();
        world.insert_resource(bridge.clone());
        let own = owner("two-save-unbind");
        let tok = HandleToken::new(1).unwrap();
        let apply = |cmd| bridge.lock().apply_command(own.clone(), cmd);
        apply(Phase2dCommand::DefineVehicle {
            spec: sample_spec(false),
        });
        apply(Phase2dCommand::BindRef {
            token: tok,
            vehicle_key: "buggy".into(),
            target_ref: target.0,
        });
        world.run_system_once(pre_physics_vehicles).unwrap();
        let phys_id = bridge.render_snapshot()[0].phys_id;
        assert!(world
            .resource::<PhysState>()
            .world
            .vehicle_state(phys_id)
            .is_some());

        // Move and unbind BEFORE the next pre_physics_vehicles, then immediately switch saves (R3-M03).
        bridge.test_set_vehicle_pose(tok, [900.0, 800.0, 700.0], [0.0, 0.0, 0.0, 1.0]);
        apply(Phase2dCommand::UnbindRef { token: tok });
        bridge.restore_from_save(None);

        let mut sim_b = sim(vec![item_base(0x123)], vec![]);
        let save_b_pos = [44.0, 55.0, 66.0];
        let target_b = sim_b
            .world
            .place(FormId(0x123), None, save_b_pos, [0.0; 3], 1)
            .unwrap();
        assert_eq!(target_b, target);
        world.insert_resource(sim_b);
        world.run_system_once(pre_physics_vehicles).unwrap();
        world.run_system_once(post_physics_vehicles).unwrap();

        assert!(
            world
                .resource::<PhysState>()
                .world
                .vehicle_state(phys_id)
                .is_none(),
            "old Rapier vehicle body queued in pending_restore_refs must still be despawned on save switch"
        );
        assert_eq!(
            world
                .resource::<nvf_play::sim::SimState>()
                .world
                .peek(target_b)
                .unwrap()
                .pos,
            save_b_pos,
            "Save A's unbound pose must never contaminate Save B"
        );
    }

    #[test]
    fn late_loaded_and_rebuilt_bound_ref_static_collision_is_suspended_and_restored_on_unbind() {
        use nvf_play::phys::PhysState;
        use nvf_play::sim::test_world::{item_base, sim};

        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<PhysState>();
        world.init_resource::<nvf_play::furniture::PlayerSeat>();
        world.init_resource::<Messages<nvf_play::OpenContainer>>();
        world.init_resource::<Messages<nvf_play::RefRepose>>();
        world.insert_resource(State::new(nvf_play::PlayState::Playing));
        world.init_resource::<NextState<nvf_play::PlayState>>();
        world.insert_resource(nvf_play::script::ScriptState::over_no_plugins());
        world.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });

        let mut sim_state = sim(vec![item_base(0x123)], vec![]);
        let target = sim_state
            .world
            .place(FormId(0x123), None, [0.0, 0.0, 40.0], [0.0; 3], 1)
            .unwrap();
        world.insert_resource(sim_state);

        // Provide a flat ground plane far below the bound ref, but DO NOT insert static
        // collision for `target` before binding it.
        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(phys
                .world
                .add_static_box(0x9999, [0.0, 0.0, -20.0], [2000.0, 2000.0, 20.0]));
            phys.world.update_queries();
        }

        let bridge = Phase2dBridge::new();
        world.insert_resource(bridge.clone());
        let own = owner("late-collider-binder");
        let tok = HandleToken::new(21).unwrap();
        let apply = |cmd| bridge.lock().apply_command(own.clone(), cmd);
        apply(Phase2dCommand::DefineVehicle {
            spec: sample_spec(false),
        });
        apply(Phase2dCommand::BindRef {
            token: tok,
            vehicle_key: "buggy".into(),
            target_ref: target.0,
        });
        world.run_system_once(pre_physics_vehicles).unwrap();

        let phys_id = bridge.render_snapshot()[0].phys_id;
        assert!(world
            .resource::<PhysState>()
            .world
            .vehicle_state(phys_id)
            .is_some());
        assert!(!world
            .resource::<PhysState>()
            .world
            .is_ref_collision_suspended(target.0));
        assert!(bridge.lock().vehicles[&tok].suspended_static_ref.is_none());

        // Late-loaded static collision arrives after the vehicle body already spawned.
        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(phys
                .world
                .add_static_box(target.0, [0.0, 0.0, 40.0], [20.0, 20.0, 20.0]));
            assert!(phys.world.has_active_ref_collision(target.0));
        }

        // Next pre_physics_vehicles reconciles and suspends the late static collision.
        world.run_system_once(pre_physics_vehicles).unwrap();
        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(phys.world.is_ref_collision_suspended(target.0));
            assert!(!phys.world.has_active_ref_collision(target.0));
            let hit = phys.world.queries().ray(
                [0.0, 0.0, 120.0],
                [0.0, 0.0, -1.0],
                200.0,
                &fnv_phys::Filter::default(),
            );
            assert!(
                hit.is_none_or(|h| h.owner.key() != fnv_phys::Key::Ref(target.0)),
                "late-loaded static collider must be suspended before stepping"
            );
        }
        assert_eq!(
            bridge.lock().vehicles[&tok].suspended_static_ref,
            Some(target.0)
        );

        // Apply forward force and step physics to confirm the vehicle drives freely.
        for _ in 0..10 {
            apply(Phase2dCommand::ApplyForce {
                token: tok,
                force: [0.0, 120_000.0, 0.0],
                local_point: [0.0; 3],
            });
            world.run_system_once(pre_physics_vehicles).unwrap();
            world.resource_mut::<PhysState>().world.step();
            world.run_system_once(post_physics_vehicles).unwrap();
        }
        let driven_pos = bridge.render_snapshot()[0].pos;
        assert!(
            driven_pos[1] > 10.0,
            "bound vehicle should drive freely once late static collision is suspended, got {driven_pos:?}"
        );

        // Simulate PhysSystems rebuilding the reference's static collider mid-drive:
        // hold_vehicles (which runs after PhysSystems and before StepSet) must re-suspend it.
        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(phys
                .world
                .add_static_box(target.0, driven_pos, [20.0, 20.0, 20.0]));
            assert!(phys.world.has_active_ref_collision(target.0));
        }
        world.run_system_once(hold_vehicles).unwrap();
        {
            let phys = world.resource::<PhysState>();
            assert!(phys.world.is_ref_collision_suspended(target.0));
            assert!(!phys.world.has_active_ref_collision(target.0));
        }

        // Unbind at a final parked position and confirm static collision is restored there.
        let final_pos = [260.0, -90.0, 40.0];
        bridge.test_set_vehicle_pose(tok, final_pos, [0.0, 0.0, 0.0, 1.0]);
        apply(Phase2dCommand::UnbindRef { token: tok });
        world.run_system_once(pre_physics_vehicles).unwrap();
        world.run_system_once(post_physics_vehicles).unwrap();
        {
            let mut phys = world.resource_mut::<PhysState>();
            assert!(!phys.world.is_ref_collision_suspended(target.0));
            let old_hit = phys.world.queries().ray(
                [0.0, 0.0, 120.0],
                [0.0, 0.0, -1.0],
                200.0,
                &fnv_phys::Filter::default(),
            );
            assert!(
                old_hit.is_none_or(|h| h.owner.key() != fnv_phys::Key::Ref(target.0)),
                "old parked spot must stay clear after unbind"
            );
            let new_hit = phys.world.queries().ray(
                [260.0, -90.0, 120.0],
                [0.0, 0.0, -1.0],
                200.0,
                &fnv_phys::Filter::default(),
            );
            assert_eq!(
                new_hit.map(|h| h.owner.key()),
                Some(fnv_phys::Key::Ref(target.0)),
                "late/rebuilt static collider must be restored at final pose on unbind"
            );
        }
    }
}
