//! Unified first-class rigid-body vehicle physics for Code Mods 0.2 Phase 2D
//! (`DriveKind::{Wheeled, Bike, HoverBoat, VtolAircraft}`).
//!
//! Runs inside [`PhysWorld::step`] once per fixed substep (across regular, seated, and
//! noclip player branches — never double-stepped). All public coordinates, extents,
//! radii, and velocities are in Fallout New Vegas game units (Z-up, +Y forward, +X right),
//! converted internally to Rapier metres via `self.k = 1.0 / params.units_per_metre`.

use crate::layers;
use crate::world::{Filter, Key, Owner, PhysWorld};
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::prelude::*;
use std::collections::BTreeSet;

/// Dedicated synthetic FormID range for vehicle physics bodies (strictly below
/// `CODEMOD_RUNTIME_FORM_BASE = 0xFE7F_8000` and above `CODEMOD_RECIPE_FORM_END = 0xFE7F_6000`).
pub const VEHICLE_PHYS_ID_BASE: u32 = 0xFE7F_6000;

pub const MAX_VEHICLES_IN_WORLD: usize = 128;
pub const MAX_VEHICLE_WHEELS: usize = 8;
pub const MAX_VEHICLE_LINVEL_MPS: f32 = 120.0;
pub const MAX_VEHICLE_ANGVEL_RAD: f32 = 12.0;
pub const MAX_VEHICLE_FORCE_N: f32 = 1_000_000.0;
pub const MAX_VEHICLE_TORQUE_NM: f32 = 500_000.0;
const MAX_GROUND_KICK_DELTA_MPS: f32 = 1.75;
const MAX_GROUND_KICK_VEL_MPS: f32 = 2.25;
const WHEELIE_TARGET_MAX_RAD: f32 = 0.55;
const WHEELIE_CEILING_RAD: f32 = 0.62;
/// Asymmetric suspension damping multipliers: softer on bump (compression) so sudden
/// road cracks and lips do not spike force into the chassis, firmer on rebound to settle.
const BUMP_DAMP_MULT: f32 = 0.55;
const REBOUND_DAMP_MULT: f32 = 1.15;
/// Maximum grounded upward compression rate (m/s) used to smooth single-tick micro-seam spikes.
const MICRO_SEAM_UP_SLEW_MPS: f32 = 4.5;
const MICRO_SEAM_UP_SLEW_MIN_M: f32 = 0.03;
/// Fixed-step steering rack defaults (normalized units/s; no high-speed attenuation by default
/// so existing mods receive their requested steering angle at all speeds).
const DEFAULT_STEER_INPUT_RATE: f32 = 2.2;
const DEFAULT_STEER_CENTER_RATE: f32 = 3.8;
pub const MAX_IMPACT_EVENTS_PER_WORLD: usize = 64;
pub const DEFAULT_IMPACT_IMPULSE_NS: f32 = 350.0;
pub const MAX_AI_WAYPOINTS: usize = 64;
pub const MAX_VEHICLE_JOINTS_IN_WORLD: usize = 128;
pub const MAX_AI_EVENTS_PER_WORLD: usize = 64;
pub const MAX_JOINT_EVENTS_PER_WORLD: usize = 64;
/// A standing tyre (`VehicleBody::stands_at`) [design]: it stands from below the first speed
/// (m/s over the ground) until above the second, so a push or a hit sets the car going. One
/// that stands is drawn to its place like a spring of `STAND_PER_S2` N/m for each kg it
/// carries: on a 20 degree slope it gives by a quarter of a game unit.
const STAND_BELOW_MPS: f32 = 0.1;
const STAND_UNTIL_MPS: f32 = 0.2;
const STAND_PER_S2: f32 = 900.0;
/// Below this speed over the ground (m/s) a tyre's force against its speed allows for how far
/// the force also turns and tips the car ([`stopping_share`]) [design]. Without it a light,
/// narrow car rocks from side to side at every step and never comes to rest (#11352).
const STAND_EASED_MPS: f32 = 1.0;
/// Farther from its place than this (m) the vehicle was put elsewhere: it stands there.
const STAND_MOVED_M: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DriveKind {
    Wheeled,
    Bike,
    HoverBoat,
    VtolAircraft,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelSpec {
    /// Wheel suspension mount in vehicle-local game units (+X right, +Y forward, +Z up).
    pub mount: [f32; 3],
    /// Wheel radius in game units (> 0).
    pub radius: f32,
    /// Maximum suspension travel in game units (> 0).
    pub travel: f32,
    /// Suspension spring stiffness (N/m).
    pub stiffness: f32,
    /// Suspension damper coefficient (N·s/m).
    pub damping: f32,
    pub steerable: bool,
    pub driven: bool,
    /// Maximum steering angle in radians (`0.0..=1.2`).
    pub max_steer_rad: f32,
    /// Tire friction coefficient (`0.1..=5.0`).
    pub grip: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleTuning {
    /// Total peak drive force across driven wheels or thrust (Newtons).
    pub engine_force: f32,
    /// Total peak braking force across all wheels (Newtons).
    pub brake_force: f32,
    /// Soft top speed in game units/s.
    pub max_speed_units: f32,
    /// Anti-roll bar stiffness (N/m across left/right wheel compression delta).
    pub anti_roll: f32,
    /// Maximum lean angle for `DriveKind::Bike` (radians).
    pub bike_lean_max_rad: f32,
    /// Target hover cushion clearance above water/ground for `DriveKind::HoverBoat` (game units).
    pub hover_height: f32,
    /// Buoyancy multiplier relative to gravity for `DriveKind::HoverBoat`.
    pub buoyancy_strength: f32,
    /// Peak collective vertical lift force for `DriveKind::VtolAircraft` (Newtons).
    /// At `lift == 0.0`, 50% of this value is applied (so `2 * mass * g` hovers cleanly at `lift == 0`).
    pub vtol_lift_force: f32,
    /// Pitch/roll/yaw control torque magnitude for `DriveKind::VtolAircraft` (N·m).
    pub vtol_torque: f32,
    /// Linear aerodynamic/rolling damping coefficient (1/s).
    pub linear_drag: f32,
    /// Angular damping coefficient (1/s).
    pub angular_drag: f32,
    /// Minimum collision impulse (N·s) required to emit a [`VehicleImpact`].
    pub impact_threshold: f32,
}

impl Default for VehicleTuning {
    fn default() -> Self {
        Self {
            engine_force: 14_000.0,
            brake_force: 22_000.0,
            max_speed_units: 1400.0,
            anti_roll: 4_000.0,
            bike_lean_max_rad: 0.45,
            hover_height: 28.0,
            buoyancy_strength: 1.8,
            vtol_lift_force: 22_000.0,
            vtol_torque: 5_000.0,
            linear_drag: 0.18,
            angular_drag: 1.6,
            impact_threshold: DEFAULT_IMPACT_IMPULSE_NS,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VehicleSpawnSpec {
    pub drive_kind: DriveKind,
    /// Chassis mass in kg (`10.0..=100_000.0`).
    pub mass: f32,
    /// Chassis box collider half-extents in game units.
    pub half_extents: [f32; 3],
    /// Local center-of-mass offset in game units.
    pub com_offset: [f32; 3],
    pub wheels: Vec<WheelSpec>,
    pub tuning: VehicleTuning,
    /// Initial world position in game units.
    pub position: [f32; 3],
    /// Initial world orientation quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VehicleControls {
    pub throttle: f32,
    pub steer: f32,
    pub brake: f32,
    pub handbrake: bool,
    pub pitch: f32,
    pub roll: f32,
    pub lift: f32,
}

impl VehicleControls {
    pub fn sanitized(self) -> Self {
        let clamp = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { 0.0 };
        Self {
            throttle: clamp(self.throttle, -1.0, 1.0),
            steer: clamp(self.steer, -1.0, 1.0),
            brake: clamp(self.brake, 0.0, 1.0),
            handbrake: self.handbrake,
            pitch: clamp(self.pitch, -1.0, 1.0),
            roll: clamp(self.roll, -1.0, 1.0),
            lift: clamp(self.lift, -1.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelTelemetry {
    pub grounded: bool,
    /// Havok material of the placed object under the wheel ([`crate::RayHit::material`]).
    pub material: Option<u32>,
    /// The exterior cell whose terrain is under the wheel. Terrain has no material here:
    /// it is the landscape texture's, which the caller looks up.
    pub land: Option<(i32, i32)>,
    pub slip: f32,
    pub travel: f32,
    pub contact_pos: [f32; 3],
    pub spin_rad: f32,
    pub steer_angle: f32,
    pub slip_ratio: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VehicleTelemetry {
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub linear_vel: [f32; 3],
    pub angular_vel: [f32; 3],
    pub speed_kmh: f32,
    pub rpm: f32,
    pub altitude: f32,
    pub submerged: f32,
    pub wheels: Vec<WheelTelemetry>,
    pub steer_norm: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleImpact {
    pub vehicle_id: u32,
    pub hit_ref: Option<u32>,
    pub impulse: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

/// Autonomous waypoint-following plan for a vehicle (Phase 2D.1).
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleAiDrive {
    /// World-space waypoints in game units (`1..=MAX_AI_WAYPOINTS`).
    pub waypoints: Vec<[f32; 3]>,
    /// Target maximum speed in km/h (consistent with [`VehicleTelemetry::speed_kmh`]).
    pub max_speed_kmh: f32,
    /// When true, wraps from the last waypoint back to index 0 continuously.
    pub loop_route: bool,
    /// Horizontal arrival distance threshold in game units (> 0).
    pub arrival_radius: f32,
    /// Optional cruise altitude (world Z in game units) for `DriveKind::VtolAircraft`.
    pub cruise_altitude: Option<f32>,
    pub current_waypoint: usize,
    pub completed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VehicleAiArrived {
    pub vehicle_id: u32,
    pub waypoint_index: u32,
    pub completed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VehicleJointKind {
    Hitch,
    TowChain,
    Winch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VehicleJointTarget {
    Vehicle(u32),
    WorldRef(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleJointSpec {
    pub kind: VehicleJointKind,
    pub vehicle_a: u32,
    pub target: VehicleJointTarget,
    /// Local anchor on `vehicle_a` in game units.
    pub anchor_a: [f32; 3],
    /// Local anchor on `target` in game units.
    pub anchor_b: [f32; 3],
    /// Initial slack/rest length in game units (`>= 0.0`).
    pub rest_length: f32,
    /// Force threshold in Newtons at which the joint snaps (`0.0` = unbreakable).
    pub break_force: f32,
    /// Winch reel rate in game units/s (`>= 0.0`).
    pub winch_speed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VehicleJointBreakReason {
    Overstressed,
    EndpointRemoved,
}

impl VehicleJointBreakReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Overstressed => "overstressed",
            Self::EndpointRemoved => "endpoint-removed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VehicleJointBroken {
    pub joint_id: u64,
    pub vehicle_a: u32,
    pub reason: VehicleJointBreakReason,
}

#[derive(Clone)]
pub(crate) struct ActiveVehicleJoint {
    pub spec: VehicleJointSpec,
    pub body_a: RigidBodyHandle,
    pub body_b: RigidBodyHandle,
    pub rapier_joint: Option<ImpulseJointHandle>,
    pub current_rest_length_u: f32,
    pub target_rest_length_u: f32,
}

#[derive(Clone, Copy, Debug)]
struct PendingForce {
    force_n: [f32; 3],
    local_point_units: [f32; 3],
}

/// A box of a vehicle that only weapon fire meets ([`PhysWorld::set_vehicle_shot_boxes`]): in
/// the vehicle's own axes (x right, y ahead, z up) about its origin, game units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotBox {
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
}

/// Where a ray from `o` along `d` enters the box of half extents `half` about the origin: how
/// far along, and the side's outward normal. `None` when it misses, or starts inside.
fn enters_box(o: Vector, d: Vector, half: Vector) -> Option<(f32, Vector)> {
    let (mut near, mut far, mut normal) = (f32::NEG_INFINITY, f32::INFINITY, Vector::ZERO);
    for (axis, o, d, half) in [
        (Vector::X, o.x, d.x, half.x),
        (Vector::Y, o.y, d.y, half.y),
        (Vector::Z, o.z, d.z, half.z),
    ] {
        if d.abs() < 1e-9 {
            if o.abs() > half {
                return None;
            }
            continue;
        }
        let (a, b) = ((-half - o) / d, (half - o) / d);
        if a.min(b) > near {
            near = a.min(b);
            normal = axis * -d.signum();
        }
        far = far.min(a.max(b));
    }
    (near >= 0.0 && near <= far).then_some((near, normal))
}

#[derive(Clone)]
pub(crate) struct VehicleBody {
    pub body: RigidBodyHandle,
    pub collider: ColliderHandle,
    pub spec: VehicleSpawnSpec,
    pub controls: VehicleControls,
    pub ai_drive: Option<VehicleAiDrive>,
    power_limit: f32,
    /// Only colliders whose contact filter was enabled by pass-through.
    pass_through_hooks: Vec<ColliderHandle>,
    pub occupants: BTreeSet<u32>,
    pub wheel_state: Vec<WheelTelemetry>,
    /// The springs at the last step; none before the first, so a car put on its wheels does
    /// not hop off them.
    prev_compression_m: Option<Vec<f32>>,
    filtered_comp_m: Vec<f32>,
    was_grounded: Vec<bool>,
    prev_up_vel_mps: f32,
    beached_secs: f32,
    steer_actual_norm: f32,
    /// Where on the ground each wheel stands still (world, metres), if it does: static
    /// friction holds it there, up to what the tyre carries (#11352).
    stands_at: Vec<Option<Vector>>,
    pub rpm: f32,
    pub altitude: f32,
    pub submerged: f32,
    pending_forces: Vec<PendingForce>,
    pending_torques: Vec<[f32; 3]>,
    /// Reference colliders that belong to this vehicle (its VATS box): its own wheel and
    /// height rays pass through them ([`PhysWorld::set_vehicle_own_refs`]).
    own_refs: BTreeSet<u32>,
    /// Out of the simulation for now ([`PhysWorld::hold_vehicle`]).
    held: bool,
}

/// A sphere-sweep hit is only ground the wheel would roll on when a ray in the wheel's
/// rolling plane corroborates it on the same surface. When a vehicle leans on flat or sloped
/// ground, the center ray meets that same plane farther out by `sweep_r * (1 / cos_tilt - 1)`,
/// so we extend the probe to reach the hit's tangent plane and compare perpendicular height
/// against both the ray and sphere normals (zero on a shared plane at any lean, large when
/// the sphere grazes a wall or ledge beside a wheel whose center ray hits the floor below).
/// When the center ray misses completely (a narrow transverse road crack with a void beneath),
/// fore and aft probes in the wheel's rolling plane corroborate the seam while an unsupported
/// lateral ledge edge beside the wheel misses all centerline probes and is rejected.
#[allow(clippy::too_many_arguments)]
fn ball_hit_is_rollable_ground(
    q: &crate::world::Queries<'_>,
    origin_u: [f32; 3],
    dir: [f32; 3],
    fwd_w: Vector,
    ray_len: f32,
    ball_distance: f32,
    contact_point: [f32; 3],
    contact_normal: [f32; 3],
    sweep_r: f32,
    filter: &Filter,
) -> bool {
    let Some(n_ball) = Vector::new(contact_normal[0], contact_normal[1], contact_normal[2]).try_normalize() else {
        return false;
    };
    let dir_v = Vector::new(dir[0], dir[1], dir[2]);
    let cos_tilt = (-dir_v).dot(n_ball);
    if cos_tilt <= 0.15 {
        return false;
    }
    let tol = sweep_r * 0.75;
    let plane_dist = ball_distance + sweep_r * (1.0 / cos_tilt - 1.0);
    let probe_len = ray_len
        .max(plane_dist + tol)
        .min(ray_len + sweep_r * 4.0);
    let matches_plane = |r: crate::world::RayHit| -> bool {
        if r.normal[2] < 0.5 {
            return false;
        }
        let Some(n_ray) = Vector::new(r.normal[0], r.normal[1], r.normal[2]).try_normalize() else {
            return false;
        };
        let delta = Vector::new(
            r.point[0] - contact_point[0],
            r.point[1] - contact_point[1],
            r.point[2] - contact_point[2],
        );
        delta.dot(n_ray).abs() <= tol && delta.dot(n_ball).abs() <= tol
    };
    match q.ray(origin_u, dir, probe_len, filter) {
        Some(r) => matches_plane(r),
        None => {
            let fore_off = sweep_r * 0.6;
            [fore_off, -fore_off].into_iter().any(|shift| {
                let probe_origin = [
                    origin_u[0] + fwd_w.x * shift,
                    origin_u[1] + fwd_w.y * shift,
                    origin_u[2] + fwd_w.z * shift,
                ];
                q.ray(probe_origin, dir, probe_len, filter).is_some_and(matches_plane)
            })
        }
    }
}
/// Determine whether at least one rearward wheel is grounded using longitudinal mount geometry
/// (`mount[1]`) rather than slice order in `spec.wheels`.
fn rear_wheel_grounded(wheels: &[WheelSpec], wheel_hits: &[Option<crate::world::RayHit>]) -> bool {
    if wheels.is_empty() {
        return false;
    }
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for w in wheels {
        min_y = min_y.min(w.mount[1]);
        max_y = max_y.max(w.mount[1]);
    }
    if !min_y.is_finite() || !max_y.is_finite() {
        return false;
    }
    let spans_origin = min_y < 0.0 && max_y > 0.0;
    wheels.iter().enumerate().any(|(idx, w)| {
        let is_rear = w.mount[1] <= min_y + 1e-2 || (spans_origin && w.mount[1] < 0.0);
        is_rear && wheel_hits.get(idx).is_some_and(Option::is_some)
    })
}

/// Restoring roll torque (N·m, about local `+Y` forward axis) generated by an axle's
/// anti-roll bar. When the left wheel is more compressed than the right (`comp_l_m > comp_r_m`),
/// returns a positive torque pushing the left side upward and the right side downward.
/// Returns `0.0` when either wheel is airborne or stiffness/geometry/limit are non-positive.
pub fn anti_roll_axle_torque(
    comp_l_m: f32,
    comp_r_m: f32,
    grounded_l: bool,
    grounded_r: bool,
    anti_roll: f32,
    half_track_m: f32,
    max_force_n: f32,
) -> f32 {
    if !grounded_l || !grounded_r || anti_roll <= 0.0 || half_track_m <= 0.0 || max_force_n <= 0.0 {
        return 0.0;
    }
    let diff = comp_l_m - comp_r_m;
    let anti_f = (diff * anti_roll).clamp(-max_force_n, max_force_n);
    2.0 * half_track_m * anti_f
}

/// Pair left-side (`mount[0] < 0`) and right-side (`mount[0] > 0`) wheels into unique
/// one-to-one axles within a longitudinal tolerance so staggered or multi-axle layouts never
/// share a single partner wheel across two opposite wheels.
pub(crate) fn pair_anti_roll_axles(wheels: &[WheelSpec]) -> Vec<(usize, usize)> {
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for w in wheels {
        min_y = min_y.min(w.mount[1]);
        max_y = max_y.max(w.mount[1]);
    }
    let wheelbase_u = if min_y.is_finite() && max_y.is_finite() {
        (max_y - min_y).max(0.0)
    } else {
        0.0
    };
    let axle_tol = 0.4 * wheelbase_u.max(40.0);
    let mut used_right = vec![false; wheels.len()];
    let mut pairs = Vec::new();
    for i in 0..wheels.len() {
        if wheels[i].mount[0] >= 0.0 {
            continue;
        }
        if let Some((j, _)) = wheels
            .iter()
            .enumerate()
            .filter(|(idx, w)| !used_right[*idx] && w.mount[0] > 0.0)
            .filter(|(_, w)| (w.mount[1] - wheels[i].mount[1]).abs() <= axle_tol)
            .min_by(|(_, a), (_, b)| {
                (a.mount[1] - wheels[i].mount[1])
                    .abs()
                    .total_cmp(&(b.mount[1] - wheels[i].mount[1]).abs())
            })
        {
            used_right[j] = true;
            pairs.push((i, j));
        }
    }
    pairs
}

fn finite3(v: [f32; 3]) -> bool {
    v.iter().all(|x| x.is_finite())
}

fn sanitize_quat(q: [f32; 4]) -> Option<Rotation> {
    if !q.iter().all(|x| x.is_finite()) {
        return None;
    }
    let max_abs = q.iter().fold(0.0_f32, |acc, &v| acc.max(v.abs()));
    if max_abs == 0.0 {
        return Some(Rotation::IDENTITY);
    }
    let s = [q[0] / max_abs, q[1] / max_abs, q[2] / max_abs, q[3] / max_abs];
    let s_len = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2] + s[3] * s[3]).sqrt();
    if max_abs < 1e-4 && max_abs * s_len < 1e-4 {
        return Some(Rotation::IDENTITY);
    }
    let inv = s_len.recip();
    Some(Rotation::from_xyzw(s[0] * inv, s[1] * inv, s[2] * inv, s[3] * inv))
}

/// The part of `mass` that a force along `dir` on a tyre has to stop there, when it also
/// gives the car `turn` (rad/s for each N s) and the ground is at `arm` from the centre of
/// mass: 1 for a force through that centre.
fn stopping_share(mass: f32, turn: Vector, arm: Vector, dir: Vector) -> f32 {
    1.0 / (1.0 + mass * turn.cross(arm).dot(dir).max(0.0))
}

fn clamp_vec3(v: Vector, max_len: f32) -> Vector {
    if !v.is_finite() {
        return Vector::ZERO;
    }
    let max_abs = v.x.abs().max(v.y.abs()).max(v.z.abs());
    if max_abs == 0.0 {
        return v;
    }
    let s = v / max_abs;
    let s_len = s.length();
    let len = max_abs * s_len;
    if !len.is_finite() || len > max_len {
        s * (max_len / s_len)
    } else {
        v
    }
}

impl PhysWorld {
    /// Spawn a dynamic rigid-body vehicle in this physics world.
    /// Returns `Err` if the world is at capacity or the spec has non-finite/out-of-range values.
    pub fn add_vehicle(&mut self, vehicle_id: u32, spec: VehicleSpawnSpec) -> Result<(), String> {
        if self.vehicles.len() >= MAX_VEHICLES_IN_WORLD && !self.vehicles.contains_key(&vehicle_id) {
            return Err(format!("vehicle physics capacity ({MAX_VEHICLES_IN_WORLD}) exceeded"));
        }
        if !spec.mass.is_finite() || !(10.0..=100_000.0).contains(&spec.mass) {
            return Err("vehicle mass must be finite and in 10..=100000 kg".into());
        }
        if !finite3(spec.half_extents)
            || spec.half_extents.iter().any(|&e| !(2.0..=1000.0).contains(&e))
        {
            return Err("vehicle half_extents must be finite and in 2..=1000 game units".into());
        }
        if !finite3(spec.com_offset) || !finite3(spec.position) {
            return Err("vehicle com_offset and position must be finite".into());
        }
        let rot = sanitize_quat(spec.rotation)
            .ok_or_else(|| "vehicle rotation quaternion must be finite".to_owned())?;
        if spec.wheels.len() > MAX_VEHICLE_WHEELS {
            return Err(format!("vehicle wheel count {} exceeds {MAX_VEHICLE_WHEELS}", spec.wheels.len()));
        }
        for (idx, w) in spec.wheels.iter().enumerate() {
            if !finite3(w.mount)
                || !w.radius.is_finite()
                || w.radius <= 0.5
                || !w.travel.is_finite()
                || w.travel <= 0.5
                || !w.stiffness.is_finite()
                || w.stiffness < 0.0
                || !w.damping.is_finite()
                || w.damping < 0.0
                || !w.max_steer_rad.is_finite()
                || !w.grip.is_finite()
                || w.grip <= 0.0
            {
                return Err(format!("vehicle wheel {idx} has invalid parameters"));
            }
        }

        // Replace any existing body with the same id cleanly.
        self.remove_vehicle(vehicle_id);

        let k = self.k;
        let hx = spec.half_extents[0] * k;
        let hy = spec.half_extents[1] * k;
        let hz = spec.half_extents[2] * k;

        // Compute box principal moments of inertia for stability, slightly widened for suspension.
        let m = spec.mass;
        let ix = (m / 12.0) * ((2.0 * hy).powi(2) + (2.0 * hz).powi(2)) * 1.15;
        let iy = (m / 12.0) * ((2.0 * hx).powi(2) + (2.0 * hz).powi(2)) * 1.15;
        let iz = (m / 12.0) * ((2.0 * hx).powi(2) + (2.0 * hy).powi(2)) * 1.15;
        let com = Vector::new(
            spec.com_offset[0] * k,
            spec.com_offset[1] * k,
            spec.com_offset[2] * k,
        );
        let mass_props = MassProperties::new(com, m, Vector::new(ix.max(1.0), iy.max(1.0), iz.max(1.0)));

        let owner = Owner::Ref {
            form_id: vehicle_id,
            object: 0,
            layer: layers::PROPS,
        };
        let pose = Pose::from_parts(
            Vector::new(spec.position[0] * k, spec.position[1] * k, spec.position[2] * k),
            rot,
        );
        let rb = RigidBodyBuilder::dynamic()
            .pose(pose)
            .additional_mass_properties(mass_props)
            .ccd_enabled(true)
            .can_sleep(false)
            .linear_damping(spec.tuning.linear_drag.clamp(0.0, 20.0))
            .angular_damping(spec.tuning.angular_drag.clamp(0.0, 20.0))
            .user_data(owner.encode())
            .build();
        let body_handle = self.insert_body(rb);

        let groups = InteractionGroups::new(
            Group::ALL,
            Group::ALL.difference(crate::character::CHARACTER_SOLVER),
            InteractionTestMode::And,
        );
        let (col_hx, col_hy, col_hz, bike_z_lift) = if matches!(spec.drive_kind, DriveKind::Bike) {
            let narrow_hx = (hx * 0.50).max(0.10);
            let lifted_hz = (hz * 0.85).max(0.05);
            (narrow_hx, hy, lifted_hz, hz * 0.15)
        } else {
            (hx, hy, hz, 0.0)
        };
        let border = (col_hz * 0.35)
            .min(0.18)
            .min(col_hx * 0.4)
            .min(col_hy * 0.4)
            .max(0.0);
        let mut collider_builder = ColliderBuilder::round_cuboid(
            (col_hx - border).max(0.05),
            (col_hy - border).max(0.05),
            (col_hz - border).max(0.05),
            border,
        )
        .density(0.0)
        .friction(0.04)
        .restitution(0.0)
        .collision_groups(groups)
        .solver_groups(groups)
        .user_data(owner.encode());
        if bike_z_lift > 0.0 {
            collider_builder = collider_builder.translation(Vector::new(0.0, 0.0, bike_z_lift));
        }
        let collider = collider_builder.build();
        let collider_handle = self.w.insert_collider(collider, Some(body_handle));
        self.mark_dirty(crate::world::DirtyBy::Other);

        let wheel_count = spec.wheels.len();
        self.vehicle_bodies.insert(body_handle, vehicle_id);
        self.vehicles.insert(
            vehicle_id,
            VehicleBody {
                body: body_handle,
                collider: collider_handle,
                spec,
                controls: VehicleControls::default(),
                ai_drive: None,
                power_limit: 1.0,
                pass_through_hooks: Vec::new(),
                occupants: BTreeSet::new(),
                wheel_state: vec![WheelTelemetry::default(); wheel_count],
                prev_compression_m: None,
                filtered_comp_m: vec![0.0; wheel_count],
                was_grounded: vec![false; wheel_count],
                prev_up_vel_mps: 0.0,
                beached_secs: 0.0,
                steer_actual_norm: 0.0,
                stands_at: vec![None; wheel_count],
                rpm: 800.0,
                altitude: 0.0,
                submerged: 0.0,
                pending_forces: Vec::new(),
                pending_torques: Vec::new(),
                own_refs: BTreeSet::new(),
                held: false,
            },
        );
        Ok(())
    }

    /// Remove a vehicle rigid body and collider from the physics world.
    pub fn remove_vehicle(&mut self, vehicle_id: u32) -> bool {
        self.break_joints_for_vehicle(vehicle_id);
        let Some(v) = self.vehicles.remove(&vehicle_id) else {
            return false;
        };
        self.pass_through.remove(&v.body);
        self.vehicle_bodies.remove(&v.body);
        self.shot_boxes.remove(&vehicle_id);
        self.before.forget(v.body);
        self.w.remove_body(v.body);
        self.mark_dirty(crate::world::DirtyBy::Other);
        true
    }

    /// Keep a vehicle where it is, for a place whose collision is not loaded: no gravity,
    /// no drive, and nothing touches it, until [`PhysWorld::release_vehicle`]. Its speed
    /// waits with it; its joints rest (#11266) [design].
    pub fn hold_vehicle(&mut self, vehicle_id: u32) {
        self.set_vehicle_held(vehicle_id, true);
    }

    /// Let a held vehicle go on, from `pos` (game units) and `rot`.
    pub fn release_vehicle(&mut self, vehicle_id: u32, pos: [f32; 3], rot: [f32; 4]) {
        if !self.vehicle_held(vehicle_id) {
            return;
        }
        let k = self.k;
        if let (Some(b), Some(rot)) = (self.w.bodies.get_mut(self.vehicles[&vehicle_id].body), sanitize_quat(rot)) {
            b.set_position(Pose::from_parts(Vector::new(pos[0] * k, pos[1] * k, pos[2] * k), rot), true);
        }
        self.set_vehicle_held(vehicle_id, false);
    }

    pub fn vehicle_held(&self, vehicle_id: u32) -> bool {
        self.vehicles.get(&vehicle_id).is_some_and(|v| v.held)
    }

    fn set_vehicle_held(&mut self, vehicle_id: u32, held: bool) {
        let Some(v) = self.vehicles.get_mut(&vehicle_id).filter(|v| v.held != held) else { return };
        v.held = held;
        if let Some(b) = self.w.bodies.get_mut(v.body) {
            b.set_enabled(!held);
        }
        self.before.forget(v.body);
        self.mark_dirty(crate::world::DirtyBy::Other);
    }

    pub(crate) fn is_vehicle_body(&self, h: RigidBodyHandle) -> bool {
        self.vehicle_bodies.contains_key(&h)
    }

    /// Scale propulsion after driver/AI input, without changing tire or brake tuning.
    pub fn set_vehicle_power_limit(&mut self, id: u32, limit: f32) {
        if let Some(v) = self
            .vehicles
            .get_mut(&id)
            .filter(|_| (0.0..=1.0).contains(&limit))
        {
            v.power_limit = limit;
        }
    }

    /// The limit set by [`PhysWorld::set_vehicle_power_limit`].
    pub fn vehicle_power_limit(&self, id: u32) -> Option<f32> {
        self.vehicles.get(&id).map(|v| v.power_limit)
    }

    /// Whether `other` is among what [`PhysWorld::set_vehicle_pass_through`] was last given.
    pub fn vehicle_passes_through(&self, id: u32, other: u32) -> Option<bool> {
        let body = self.vehicles.get(&id)?.body;
        Some(self.pass_through.get(&body).is_some_and(|refs| refs.contains(&other)))
    }

    pub fn set_vehicle_pass_through(
        &mut self,
        vehicle_id: u32,
        refs: impl IntoIterator<Item = u32>,
    ) -> bool {
        let Some(vehicle) = self.vehicles.get_mut(&vehicle_id) else {
            return false;
        };
        let body = vehicle.body;
        let filter = ActiveHooks::FILTER_CONTACT_PAIRS;
        let refs: BTreeSet<u32> = refs.into_iter().collect();
        if refs.is_empty() {
            self.pass_through.remove(&body);
            for handle in vehicle.pass_through_hooks.drain(..) {
                if let Some(collider) = self.w.colliders.get_mut(handle) {
                    collider.set_active_hooks(collider.active_hooks() & !filter);
                }
            }
        } else if self.pass_through.get(&body) != Some(&refs) {
            let colliders = self
                .w
                .bodies
                .get(body)
                .map(|b| b.colliders().to_vec())
                .unwrap_or_default();
            for handle in colliders {
                let Some(collider) = self.w.colliders.get_mut(handle) else {
                    continue;
                };
                if !collider.active_hooks().contains(filter) {
                    collider.set_active_hooks(collider.active_hooks() | filter);
                    vehicle.pass_through_hooks.push(handle);
                }
            }
            self.pass_through.insert(body, refs);
        }
        true
    }

    pub fn set_vehicle_shot_boxes(&mut self, vehicle_id: u32, boxes: &[ShotBox]) -> bool {
        if !self.vehicles.contains_key(&vehicle_id) || boxes.len() > 4 {
            return false;
        }
        if boxes.is_empty() {
            self.shot_boxes.remove(&vehicle_id);
        } else if boxes.iter().all(|b| {
            b.center.iter().all(|c| c.abs() <= 1000.0)
                && b.half_extents.iter().all(|h| *h > 0.0 && *h <= 1000.0)
        }) {
            self.shot_boxes.insert(vehicle_id, boxes.to_vec());
        } else {
            return false;
        }
        true
    }

    /// [design] A local vehicle body or one of its query colliders has no peer reference.
    pub fn is_vehicle_ref(&self, id: u32) -> bool {
        self.vehicles.contains_key(&id) || self.vehicles.values().any(|v| v.own_refs.contains(&id))
    }

    /// `found`, or the shot box `ray` (physics units, `reach` game units long) meets before it.
    /// All boxes of a vehicle are passed by the fire of who sits in it, by a ray that starts in
    /// one of them, and by one that would strike somebody sitting there: they shield nobody.
    pub(crate) fn meet_shot_boxes(
        &self,
        ray: &Ray,
        reach: f32,
        filter: &Filter,
        shooter: Option<u32>,
        found: Option<crate::RayHit>,
    ) -> Option<(crate::RayHit, bool)> {
        let struck = found.and_then(|h| match h.owner {
            Owner::Actor { form_id, .. } => Some(form_id),
            // The player's own capsule.
            Owner::Character { id: 0 } => Some(0x14),
            Owner::Character { id } => Some(id),
            _ => None,
        });
        let mut best = found.map(|hit| (hit, false));
        for (&id, boxes) in &self.shot_boxes {
            // A held one is not there: nothing else meets it either.
            let Some(v) = self.vehicles.get(&id).filter(|v| !v.held) else {
                continue;
            };
            if !self
                .w
                .colliders
                .get(v.collider)
                .is_some_and(|c| filter.accepts(c, &self.w.bodies))
                || v.occupants
                    .iter()
                    .any(|o| shooter == Some(*o) || struck == Some(*o))
            {
                continue;
            }
            let Some(pose) = self.w.bodies.get(v.body).map(|b| *b.position()) else {
                continue;
            };
            let back = pose.rotation.inverse();
            let (o, d) = (back * (ray.origin - pose.translation), back * ray.dir);
            let place = |b: &ShotBox| {
                (
                    o - crate::convert::vec3(b.center) * self.k,
                    crate::convert::vec3(b.half_extents) * self.k,
                )
            };
            let inside = boxes
                .iter()
                .map(place)
                .any(|(o, half)| o.x.abs() <= half.x && o.y.abs() <= half.y && o.z.abs() <= half.z);
            if inside {
                continue;
            }
            for (o, half) in boxes.iter().map(place) {
                let Some((t, normal)) = enters_box(o, d, half) else {
                    continue;
                };
                let distance = t / self.k;
                if distance > reach || best.is_some_and(|(b, _)| b.distance <= distance) {
                    continue;
                }
                let hit = crate::RayHit {
                    owner: Owner::Ref {
                        form_id: id,
                        object: 0,
                        layer: layers::PROPS,
                    },
                    distance,
                    point: crate::convert::arr3(ray.point_at(t) / self.k),
                    normal: crate::convert::arr3(pose.rotation * normal),
                    material: self.material_of(v.collider, 0),
                    shell: self.shell_of(v.collider),
                };
                best = Some((hit, true));
            }
        }
        best
    }

    pub fn set_vehicle_controls(&mut self, vehicle_id: u32, controls: VehicleControls) -> bool {
        let Some(v) = self.vehicles.get_mut(&vehicle_id) else {
            return false;
        };
        v.ai_drive = None;
        v.controls = controls.sanitized();
        if let Some(b) = self.w.bodies.get_mut(v.body) {
            b.wake_up(true);
        }
        true
    }

    /// Assign an autonomous waypoint route to a vehicle.
    pub fn set_vehicle_ai_drive(
        &mut self,
        vehicle_id: u32,
        mut drive: VehicleAiDrive,
    ) -> Result<(), String> {
        if drive.waypoints.is_empty() || drive.waypoints.len() > MAX_AI_WAYPOINTS {
            return Err(format!("ai_drive waypoints must have 1..={MAX_AI_WAYPOINTS} entries"));
        }
        if drive.waypoints.iter().any(|wp| !finite3(*wp)) {
            return Err("ai_drive waypoints must be finite".into());
        }
        if !drive.max_speed_kmh.is_finite() || drive.max_speed_kmh <= 0.0 {
            return Err("ai_drive max_speed_kmh must be finite and > 0".into());
        }
        if !drive.arrival_radius.is_finite() || drive.arrival_radius <= 0.0 {
            return Err("ai_drive arrival_radius must be finite and > 0".into());
        }
        if let Some(alt) = drive.cruise_altitude {
            if !alt.is_finite() {
                return Err("ai_drive cruise_altitude must be finite".into());
            }
        }
        drive.current_waypoint = drive.current_waypoint.min(drive.waypoints.len() - 1);
        let v = self
            .vehicles
            .get_mut(&vehicle_id)
            .ok_or_else(|| format!("unknown vehicle {vehicle_id}"))?;
        let body_h = v.body;
        v.ai_drive = Some(drive);
        if let Some(b) = self.w.bodies.get_mut(body_h) {
            b.wake_up(true);
        }
        Ok(())
    }

    /// Clear any active AI driving route on a vehicle.
    pub fn clear_vehicle_ai_drive(&mut self, vehicle_id: u32) -> bool {
        let Some(v) = self.vehicles.get_mut(&vehicle_id) else {
            return false;
        };
        v.ai_drive = None;
        true
    }

    /// Drain collected vehicle AI arrival events since the last call.
    pub fn drain_vehicle_ai_arrivals(&mut self) -> Vec<VehicleAiArrived> {
        std::mem::take(&mut self.vehicle_ai_arrivals)
    }

    /// Attach a hitch, tow-chain, or winch joint between a vehicle and another vehicle or
    /// dynamic world reference rigid body.
    pub fn add_vehicle_joint(
        &mut self,
        joint_id: u64,
        spec: VehicleJointSpec,
    ) -> Result<(), String> {
        if self.vehicle_joints.len() >= MAX_VEHICLE_JOINTS_IN_WORLD
            && !self.vehicle_joints.contains_key(&joint_id)
        {
            return Err(format!(
                "vehicle joint capacity ({MAX_VEHICLE_JOINTS_IN_WORLD}) exceeded"
            ));
        }
        if !finite3(spec.anchor_a) || !finite3(spec.anchor_b) {
            return Err("vehicle joint anchors must be finite".into());
        }
        if !spec.rest_length.is_finite() || spec.rest_length < 0.0 {
            return Err("vehicle joint rest_length must be finite and >= 0".into());
        }
        if !spec.break_force.is_finite() || spec.break_force < 0.0 {
            return Err("vehicle joint break_force must be finite and >= 0".into());
        }
        if !spec.winch_speed.is_finite() || spec.winch_speed < 0.0 {
            return Err("vehicle joint winch_speed must be finite and >= 0".into());
        }
        let body_a = self
            .vehicles
            .get(&spec.vehicle_a)
            .map(|v| v.body)
            .ok_or_else(|| format!("unknown vehicle_a {}", spec.vehicle_a))?;
        let body_b = match spec.target {
            VehicleJointTarget::Vehicle(vid_b) => {
                if vid_b == spec.vehicle_a {
                    return Err("cannot attach a vehicle joint to the same vehicle".into());
                }
                self.vehicles
                    .get(&vid_b)
                    .map(|v| v.body)
                    .ok_or_else(|| format!("unknown target vehicle {vid_b}"))?
            }
            VehicleJointTarget::WorldRef(ref_id) => {
                if ref_id == 0 {
                    return Err("world_ref must be non-zero".into());
                }
                self.refs
                    .get(&ref_id)
                    .and_then(|bodies| {
                        bodies
                            .iter()
                            .copied()
                            .find(|&b| self.w.bodies.get(b).is_some_and(|rb| rb.is_dynamic()))
                    })
                    .ok_or_else(|| format!("world_ref {ref_id:#x} has no dynamic rigid body"))?
            }
        };

        self.remove_vehicle_joint(joint_id);

        let k = self.k;
        let rapier_joint = if matches!(spec.kind, VehicleJointKind::Hitch) {
            let pa = Vector::new(spec.anchor_a[0] * k, spec.anchor_a[1] * k, spec.anchor_a[2] * k);
            let pb = Vector::new(spec.anchor_b[0] * k, spec.anchor_b[1] * k, spec.anchor_b[2] * k);
            let j = SphericalJointBuilder::new()
                .local_anchor1(pa)
                .local_anchor2(pb)
                .contacts_enabled(false)
                .build();
            Some(self.w.impulse_joints.insert(body_a, body_b, j, true))
        } else {
            None
        };

        if let Some(b) = self.w.bodies.get_mut(body_a) {
            b.wake_up(true);
        }
        if let Some(b) = self.w.bodies.get_mut(body_b) {
            b.wake_up(true);
        }

        self.vehicle_joints.insert(
            joint_id,
            ActiveVehicleJoint {
                spec,
                body_a,
                body_b,
                rapier_joint,
                current_rest_length_u: spec.rest_length,
                target_rest_length_u: spec.rest_length,
            },
        );
        Ok(())
    }

    /// Remove a vehicle joint cleanly (including any underlying Rapier impulse joint).
    pub fn remove_vehicle_joint(&mut self, joint_id: u64) -> bool {
        let Some(j) = self.vehicle_joints.remove(&joint_id) else {
            return false;
        };
        if let Some(h) = j.rapier_joint {
            self.w.impulse_joints.remove(h, true);
        }
        true
    }

    /// Update the target rest length (game units, `>= 0.0`) of an active winch joint.
    pub fn set_vehicle_winch_length(
        &mut self,
        joint_id: u64,
        rest_length: f32,
    ) -> Result<(), String> {
        if !rest_length.is_finite() || rest_length < 0.0 {
            return Err("winch rest_length must be finite and >= 0".into());
        }
        let j = self
            .vehicle_joints
            .get_mut(&joint_id)
            .ok_or_else(|| format!("unknown vehicle joint {joint_id}"))?;
        if !matches!(j.spec.kind, VehicleJointKind::Winch) {
            return Err("set_vehicle_winch_length requires a winch joint".into());
        }
        j.target_rest_length_u = rest_length;
        let ba = j.body_a;
        let bb = j.body_b;
        if let Some(b) = self.w.bodies.get_mut(ba) {
            b.wake_up(true);
        }
        if let Some(b) = self.w.bodies.get_mut(bb) {
            b.wake_up(true);
        }
        Ok(())
    }

    /// Drain collected broken-joint events since the last call.
    pub fn drain_vehicle_joints_broken(&mut self) -> Vec<VehicleJointBroken> {
        std::mem::take(&mut self.vehicle_joints_broken)
    }

    pub(crate) fn break_joints_for_vehicle(&mut self, vehicle_id: u32) {
        let affected: Vec<(u64, u32)> = self
            .vehicle_joints
            .iter()
            .filter(|(_, j)| {
                j.spec.vehicle_a == vehicle_id
                    || matches!(j.spec.target, VehicleJointTarget::Vehicle(b) if b == vehicle_id)
            })
            .map(|(&id, j)| (id, j.spec.vehicle_a))
            .collect();
        for (jid, va) in affected {
            self.remove_vehicle_joint(jid);
            if self.vehicle_joints_broken.len() < MAX_JOINT_EVENTS_PER_WORLD {
                self.vehicle_joints_broken.push(VehicleJointBroken {
                    joint_id: jid,
                    vehicle_a: va,
                    reason: VehicleJointBreakReason::EndpointRemoved,
                });
            }
        }
    }

    pub(crate) fn break_joints_for_world_ref(&mut self, ref_id: u32) {
        let affected: Vec<(u64, u32)> = self
            .vehicle_joints
            .iter()
            .filter(|(_, j)| matches!(j.spec.target, VehicleJointTarget::WorldRef(r) if r == ref_id))
            .map(|(&id, j)| (id, j.spec.vehicle_a))
            .collect();
        for (jid, va) in affected {
            self.remove_vehicle_joint(jid);
            if self.vehicle_joints_broken.len() < MAX_JOINT_EVENTS_PER_WORLD {
                self.vehicle_joints_broken.push(VehicleJointBroken {
                    joint_id: jid,
                    vehicle_a: va,
                    reason: VehicleJointBreakReason::EndpointRemoved,
                });
            }
        }
    }

    /// Mark reference colliders as part of this vehicle, so its wheel and height rays skip
    /// them (a VATS box around it would otherwise be the "ground" its wheels stand on).
    /// False: no such vehicle.
    pub fn set_vehicle_own_refs(&mut self, vehicle_id: u32, refs: impl IntoIterator<Item = u32>) -> bool {
        let Some(v) = self.vehicles.get_mut(&vehicle_id) else {
            return false;
        };
        v.own_refs = refs.into_iter().collect();
        true
    }

    pub fn set_vehicle_occupants(&mut self, vehicle_id: u32, occupants: impl IntoIterator<Item = u32>) -> bool {
        let Some(v) = self.vehicles.get_mut(&vehicle_id) else {
            return false;
        };
        v.occupants = occupants.into_iter().collect();
        true
    }

    /// Queue a bounded world-space force (Newtons) at a vehicle-local point (game units),
    /// integrated on the next physics substep.
    pub fn apply_vehicle_force(
        &mut self,
        vehicle_id: u32,
        force_n: [f32; 3],
        local_point_units: [f32; 3],
    ) -> Result<(), String> {
        if !finite3(force_n) || !finite3(local_point_units) {
            return Err("force and local_point must be finite".into());
        }
        let v = self
            .vehicles
            .get_mut(&vehicle_id)
            .ok_or_else(|| format!("unknown vehicle {vehicle_id}"))?;
        let clamped = clamp_vec3(Vector::new(force_n[0], force_n[1], force_n[2]), MAX_VEHICLE_FORCE_N);
        if v.pending_forces.len() < 16 {
            v.pending_forces.push(PendingForce {
                force_n: [clamped.x, clamped.y, clamped.z],
                local_point_units,
            });
        }
        if let Some(b) = self.w.bodies.get_mut(v.body) {
            b.wake_up(true);
        }
        Ok(())
    }

    /// Queue a bounded world-space torque (N·m), integrated on the next physics substep.
    pub fn apply_vehicle_torque(&mut self, vehicle_id: u32, torque_nm: [f32; 3]) -> Result<(), String> {
        if !finite3(torque_nm) {
            return Err("torque must be finite".into());
        }
        let v = self
            .vehicles
            .get_mut(&vehicle_id)
            .ok_or_else(|| format!("unknown vehicle {vehicle_id}"))?;
        let clamped = clamp_vec3(
            Vector::new(torque_nm[0], torque_nm[1], torque_nm[2]),
            MAX_VEHICLE_TORQUE_NM,
        );
        if v.pending_torques.len() < 16 {
            v.pending_torques.push([clamped.x, clamped.y, clamped.z]);
        }
        if let Some(b) = self.w.bodies.get_mut(v.body) {
            b.wake_up(true);
        }
        Ok(())
    }

    /// Actual fixed-step normalized steering rack position (`-1.0..=1.0`).
    pub fn vehicle_steering(&self, vid: u32) -> Option<f32> {
        self.vehicles.get(&vid).map(|v| v.steer_actual_norm)
    }

    /// Clamp active vehicle velocities after Rapier integrates forces/torques for the step,
    /// and clear applied forces/torques so they cannot linger across steps.
    pub(crate) fn clamp_vehicle_velocities(&mut self) {
        for v in self.vehicles.values() {
            if let Some(body) = self.w.bodies.get_mut(v.body) {
                let lv = clamp_vec3(body.linvel(), MAX_VEHICLE_LINVEL_MPS);
                let av = clamp_vec3(body.angvel(), MAX_VEHICLE_ANGVEL_RAD);
                body.set_linvel(lv, false);
                body.set_angvel(av, false);
                body.reset_forces(false);
                body.reset_torques(false);
            }
        }
    }

    /// Snapshot committed vehicle telemetry (game units).
    pub fn vehicle_state(&self, vehicle_id: u32) -> Option<VehicleTelemetry> {
        let v = self.vehicles.get(&vehicle_id)?;
        let body = self.w.bodies.get(v.body)?;
        let k = self.k;
        let pose = body.position();
        let pos = [pose.translation.x / k, pose.translation.y / k, pose.translation.z / k];
        let q = pose.rotation;
        let rot = [q.x, q.y, q.z, q.w];
        let still = |x: Vector| if v.held { Vector::ZERO } else { x };
        let lv = still(body.linvel());
        let linear_vel = [lv.x / k, lv.y / k, lv.z / k];
        let av = still(body.angvel());
        let angular_vel = [av.x, av.y, av.z];
        let speed_mps = lv.length();
        let speed_kmh = speed_mps * 3.6;
        Some(VehicleTelemetry {
            pos,
            rot,
            linear_vel,
            angular_vel,
            speed_kmh,
            rpm: v.rpm,
            altitude: v.altitude,
            submerged: v.submerged,
            wheels: v.wheel_state.clone(),
            steer_norm: v.steer_actual_norm,
        })
    }

    /// Drain collected vehicle impact events since the last call.
    pub fn drain_vehicle_impacts(&mut self) -> Vec<VehicleImpact> {
        std::mem::take(&mut self.vehicle_impacts)
    }

    /// Solve suspension, tires, bike gyro, hover/buoyancy, VTOL flight, and queued
    /// forces/torques for every active vehicle. Called ONCE per fixed substep in `PhysWorld::step`.
    pub(crate) fn drive_vehicles(&mut self) {
        if self.vehicles.is_empty() {
            return;
        }
        // Ensure queries see static/terrain geometry before casting wheel/altitude rays.
        if self.dirty {
            self.update_queries_no_hitvol();
        }
        let dt = self.params.dt.max(1e-4);
        let k = self.k;
        let gravity_mps2 = self.params.gravity * k;
        let vehicle_ids: Vec<u32> = self.vehicles.keys().copied().collect();

        for vid in vehicle_ids {
            if let Some(v) = self.vehicles.get_mut(&vid).filter(|v| v.held) {
                v.pending_forces.clear();
                v.pending_torques.clear();
                continue;
            }
            let Some((
                body_h,
                drive_kind,
                mass,
                half_extents,
                wheels,
                tuning,
                power_limit,
                mut controls,
                mut ai_drive,
                occupants,
                prev_comp,
                prev_filtered_comp,
                prev_was_grounded,
                prev_up_vel_mps,
                mut beached_secs,
                steer_actual_norm,
                mut prev_spins,
                pending_forces,
                pending_torques,
            )) = self.vehicles.get_mut(&vid).map(|v| {
                let spins: Vec<f32> = v.wheel_state.iter().map(|w| w.spin_rad).collect();
                (
                    v.body,
                    v.spec.drive_kind,
                    v.spec.mass,
                    v.spec.half_extents,
                    v.spec.wheels.clone(),
                    v.spec.tuning,
                    v.power_limit,
                    v.controls,
                    v.ai_drive.clone(),
                    v.occupants.clone(),
                    v.prev_compression_m.clone(),
                    v.filtered_comp_m.clone(),
                    v.was_grounded.clone(),
                    v.prev_up_vel_mps,
                    v.beached_secs,
                    v.steer_actual_norm,
                    spins,
                    std::mem::take(&mut v.pending_forces),
                    std::mem::take(&mut v.pending_torques),
                )
            })
            else {
                continue;
            };

            let Some((pose, com_m, linvel, angvel, inv_inertia)) = self.w.bodies.get(body_h).map(|b| {
                (*b.position(), b.center_of_mass(), b.linvel(), b.angvel(), b.mass_properties().effective_world_inv_inertia)
            }) else {
                continue;
            };

            let rot = pose.rotation;
            let pos_m = pose.translation;
            let right_w = rot * Vector::new(1.0, 0.0, 0.0);
            let fwd_w = rot * Vector::new(0.0, 1.0, 0.0);
            let up_w = rot * Vector::new(0.0, 0.0, 1.0);
            let max_speed_mps = (tuning.max_speed_units * k).clamp(1.0, MAX_VEHICLE_LINVEL_MPS);
            let fwd_speed_mps = linvel.dot(fwd_w);

            // 0. Autonomous AI waypoint autopilot (Phase 2D.1, stepped once per substep).
            if let Some(ai) = ai_drive.as_mut() {
                let pos_u = [pos_m.x / k, pos_m.y / k, pos_m.z / k];
                let flat_fwd = Vector::new(fwd_w.x, fwd_w.y, 0.0)
                    .try_normalize()
                    .unwrap_or(Vector::new(0.0, 1.0, 0.0));
                let flat_right = Vector::new(flat_fwd.y, -flat_fwd.x, 0.0);

                if !ai.completed && !ai.waypoints.is_empty() {
                    let wp = ai.waypoints[ai.current_waypoint.min(ai.waypoints.len() - 1)];
                    let dx = wp[0] - pos_u[0];
                    let dy = wp[1] - pos_u[1];
                    let horiz_dist = dx.hypot(dy);
                    let target_z = ai.cruise_altitude.unwrap_or(wp[2]);
                    let arrived = if matches!(drive_kind, DriveKind::VtolAircraft) {
                        horiz_dist <= ai.arrival_radius
                            && (target_z - pos_u[2]).abs() <= ai.arrival_radius.max(40.0)
                    } else {
                        horiz_dist <= ai.arrival_radius
                    };
                    if arrived {
                        let arrived_idx = ai.current_waypoint as u32;
                        let is_last = ai.current_waypoint + 1 >= ai.waypoints.len();
                        if ai.loop_route {
                            ai.current_waypoint = if is_last { 0 } else { ai.current_waypoint + 1 };
                            if self.vehicle_ai_arrivals.len() < MAX_AI_EVENTS_PER_WORLD {
                                self.vehicle_ai_arrivals.push(VehicleAiArrived {
                                    vehicle_id: vid,
                                    waypoint_index: arrived_idx,
                                    completed: false,
                                });
                            }
                        } else if !is_last {
                            ai.current_waypoint += 1;
                            if self.vehicle_ai_arrivals.len() < MAX_AI_EVENTS_PER_WORLD {
                                self.vehicle_ai_arrivals.push(VehicleAiArrived {
                                    vehicle_id: vid,
                                    waypoint_index: arrived_idx,
                                    completed: false,
                                });
                            }
                        } else {
                            ai.completed = true;
                            if self.vehicle_ai_arrivals.len() < MAX_AI_EVENTS_PER_WORLD {
                                self.vehicle_ai_arrivals.push(VehicleAiArrived {
                                    vehicle_id: vid,
                                    waypoint_index: arrived_idx,
                                    completed: true,
                                });
                            }
                        }
                    }
                }

                if ai.completed {
                    if matches!(drive_kind, DriveKind::VtolAircraft) {
                        let last_wp = ai.waypoints.last().copied().unwrap_or(pos_u);
                        let target_z_m = ai.cruise_altitude.unwrap_or(last_wp[2]) * k;
                        let z_err_m = target_z_m - pos_m.z;
                        let az = (z_err_m * 2.5 - linvel.z * 2.2).clamp(-6.0, 8.0);
                        let req_force = mass * (gravity_mps2 + az);
                        let collective = req_force / tuning.vtol_lift_force.max(1.0);
                        controls = VehicleControls {
                            throttle: (-fwd_speed_mps * 0.4).clamp(-0.5, 0.5),
                            steer: (angvel.z * 0.6).clamp(-1.0, 1.0),
                            brake: 0.0,
                            handbrake: false,
                            pitch: 0.0,
                            roll: 0.0,
                            lift: ((collective - 0.5) * 2.0).clamp(-1.0, 1.0),
                        };
                    } else {
                        controls = VehicleControls {
                            throttle: 0.0,
                            steer: 0.0,
                            brake: 1.0,
                            handbrake: true,
                            pitch: 0.0,
                            roll: 0.0,
                            lift: 0.0,
                        };
                    }
                } else if !ai.waypoints.is_empty() {
                    let wp = ai.waypoints[ai.current_waypoint.min(ai.waypoints.len() - 1)];
                    let dx = wp[0] - pos_u[0];
                    let dy = wp[1] - pos_u[1];
                    let horiz_dist = dx.hypot(dy);
                    let inv_d = if horiz_dist > 1e-4 { 1.0 / horiz_dist } else { 0.0 };
                    let dir_x = dx * inv_d;
                    let dir_y = dy * inv_d;
                    let fwd_dot = dir_x * flat_fwd.x + dir_y * flat_fwd.y;
                    let right_dot = dir_x * flat_right.x + dir_y * flat_right.y;
                    let heading_err = right_dot.atan2(fwd_dot);
                    let target_mps = (ai.max_speed_kmh / 3.6).min(max_speed_mps);

                    if matches!(drive_kind, DriveKind::VtolAircraft) {
                        let target_z_m = ai.cruise_altitude.unwrap_or(wp[2]) * k;
                        let z_err_m = target_z_m - pos_m.z;
                        let az = (z_err_m * 2.5 - linvel.z * 2.2).clamp(-6.0, 8.0);
                        let req_force = mass * (gravity_mps2 + az);
                        let collective = req_force / tuning.vtol_lift_force.max(1.0);
                        let steer = (heading_err * 1.6 + angvel.z * 0.65).clamp(-1.0, 1.0);
                        let approach_mps = (horiz_dist * k * 0.7).min(target_mps);
                        let desired_mps = if fwd_dot > 0.2 { approach_mps * fwd_dot } else { 0.0 };
                        let throttle = ((desired_mps - fwd_speed_mps) * 0.35).clamp(-0.5, 1.0);
                        controls = VehicleControls {
                            throttle,
                            steer,
                            brake: 0.0,
                            handbrake: false,
                            pitch: 0.0,
                            roll: 0.0,
                            lift: ((collective - 0.5) * 2.0).clamp(-1.0, 1.0),
                        };
                    } else {
                        let steer = (heading_err / 0.55).clamp(-1.0, 1.0);
                        let turn_factor =
                            1.0 - 0.55 * (heading_err.abs() / std::f32::consts::FRAC_PI_2).clamp(0.0, 1.0);
                        let is_final = !ai.loop_route && ai.current_waypoint + 1 >= ai.waypoints.len();
                        let approach_factor = if is_final {
                            let brake_dist = (ai.arrival_radius * 3.0).max(200.0);
                            (horiz_dist / brake_dist).clamp(0.25, 1.0)
                        } else {
                            1.0
                        };
                        let desired_mps = target_mps * turn_factor * approach_factor;
                        let speed_err = desired_mps - fwd_speed_mps;
                        let (throttle, brake) = if speed_err >= 0.0 {
                            ((speed_err / 3.5).clamp(0.18, 1.0), 0.0)
                        } else {
                            (0.0, ((-speed_err) / 5.0).clamp(0.0, 1.0))
                        };
                        controls = VehicleControls {
                            throttle,
                            steer,
                            brake,
                            handbrake: false,
                            pitch: 0.0,
                            roll: 0.0,
                            lift: 0.0,
                        };
                    }
                }
            }

            // Filter out self and any mounted occupant actors/characters from raycasts.
            let mut filter = Filter {
                exclude: vec![Key::Ref(vid)],
                exclude_layers: layers::object_ignores(),
                no_actors: true,
                ..Filter::default()
            };
            for occ in &occupants {
                filter.exclude.push(Key::Character(*occ));
                filter.exclude.push(Key::Actor(*occ));
            }
            filter.exclude.extend(self.vehicles.get(&vid).into_iter().flat_map(|v| v.own_refs.iter().map(|r| Key::Ref(*r))));
            if let Some(refs) = self.pass_through.get(&body_h) {
                filter.exclude.extend(refs.iter().copied().map(Key::Ref));
            }

            // Cast wheel rays (read-only borrow of self via Queries).
            let ray_dir_v = match drive_kind {
                // Blend slightly toward world-down so a leaning bike keeps firm tire contact.
                DriveKind::Bike => ((-up_w) * 0.35 + Vector::new(0.0, 0.0, -0.65))
                    .try_normalize()
                    .unwrap_or(-up_w),
                _ => -up_w,
            };
            let mut wheel_hits: Vec<Option<crate::world::RayHit>> = Vec::with_capacity(wheels.len());
            let chassis_altitude_hit: Option<f32>;
            let chassis_altitude: f32;
            {
                let q = self.queries_no_hitvol();
                let dir = [ray_dir_v.x, ray_dir_v.y, ray_dir_v.z];
                let use_sphere_sweep = matches!(drive_kind, DriveKind::Wheeled | DriveKind::Bike);
                for w in &wheels {
                    let mount_m = pos_m + rot * Vector::new(w.mount[0] * k, w.mount[1] * k, w.mount[2] * k);
                    let ray_len = w.travel + w.radius;
                    if use_sphere_sweep {
                        let sweep_r = (w.radius * 0.40).clamp(4.0, 12.0);
                        // Start the sphere center above the mount along -ray_dir_v so the bottom
                        // of the ball sweeps [0, travel + radius] without starting embedded.
                        let start_m = mount_m - ray_dir_v * (sweep_r * k);
                        let start_u = [start_m.x / k, start_m.y / k, start_m.z / k];
                        let motion_u = [
                            ray_dir_v.x * ray_len,
                            ray_dir_v.y * ray_len,
                            ray_dir_v.z * ray_len,
                        ];
                        let ball = fnv_collide::Shape::Sphere { radius: sweep_r };
                        let from = fnv_collide::Iso {
                            translation: start_u,
                            ..fnv_collide::Iso::IDENTITY
                        };
                        let hit = match q.sweep(&ball, &from, motion_u, &filter) {
                            // Ignore any sphere-sweep hit whose normal points sideways
                            // (`normal.z < 0.5`) at any distance and fall back to the single ray
                            // so low barriers, walls, posts, or neighboring cars cannot cause
                            // artificial compression or lift.
                            Ok(Some(sh))
                                if sh.normal[2] >= 0.5
                                    && sh.fraction > 1e-4
                                    && ball_hit_is_rollable_ground(
                                        &q,
                                        [mount_m.x / k, mount_m.y / k, mount_m.z / k],
                                        dir,
                                        fwd_w,
                                        ray_len,
                                        sh.fraction * ray_len,
                                        sh.point,
                                        sh.normal,
                                        sweep_r,
                                        &filter,
                                    ) =>
                            {
                                let distance = (sh.fraction * ray_len).clamp(0.0, ray_len);
                                let material = if matches!(sh.owner, Owner::Terrain { .. }) {
                                    None
                                } else {
                                    let mat_origin = [
                                        sh.point[0] - ray_dir_v.x * 2.0,
                                        sh.point[1] - ray_dir_v.y * 2.0,
                                        sh.point[2] - ray_dir_v.z * 2.0,
                                    ];
                                    q.ray(mat_origin, dir, 6.0, &filter)
                                        .filter(|r| r.owner.key() == sh.owner.key())
                                        .and_then(|r| r.material)
                                        .or_else(|| {
                                            let n = Vector::new(
                                                sh.normal[0],
                                                sh.normal[1],
                                                sh.normal[2],
                                            )
                                            .try_normalize()?;
                                            let n_origin = [
                                                sh.point[0] + n.x * 2.0,
                                                sh.point[1] + n.y * 2.0,
                                                sh.point[2] + n.z * 2.0,
                                            ];
                                            q.ray(n_origin, [-n.x, -n.y, -n.z], 6.0, &filter)
                                                .filter(|r| r.owner.key() == sh.owner.key())
                                                .and_then(|r| r.material)
                                        })
                                };
                                Some(crate::world::RayHit {
                                    owner: sh.owner,
                                    distance,
                                    point: sh.point,
                                    normal: sh.normal,
                                    material,
                                    shell: 0.0,
                                })
                            }
                            Ok(None) => None,
                            Ok(Some(_)) | Err(_) => {
                                let origin_u = [mount_m.x / k, mount_m.y / k, mount_m.z / k];
                                q.ray(origin_u, dir, ray_len, &filter)
                            }
                        };
                        // Reject vertical wall/side hits and rays that start embedded inside solid
                        // geometry (which report distance 0 and a zero normal); neither is
                        // rollable ground and either would otherwise compress the spring off a wall.
                        let hit = hit.filter(|h| h.normal[2] >= 0.5);
                        wheel_hits.push(hit);
                    } else {
                        let probe_off = w.radius * 0.32;
                        let mut best_hit: Option<crate::world::RayHit> = None;
                        let mut hits_buf: [Option<crate::world::RayHit>; 3] = [None; 3];
                        for (pi, shift) in [0.0f32, probe_off, -probe_off].into_iter().enumerate() {
                            let p_m = mount_m + fwd_w * (shift * k);
                            let origin_u = [p_m.x / k, p_m.y / k, p_m.z / k];
                            if let Some(h) = q.ray(origin_u, dir, ray_len, &filter) {
                                hits_buf[pi] = Some(h);
                                if best_hit.is_none_or(|b| h.distance < b.distance) {
                                    best_hit = Some(h);
                                }
                            }
                        }
                        if let Some(mut best) = best_hit {
                            // Blend normals of nearby footprint probes so curb lips transition smoothly.
                            let blend_band = w.radius * 0.25;
                            let mut normal_sum = Vector::ZERO;
                            let mut probe_hits = 0usize;
                            for h in hits_buf.into_iter().flatten() {
                                if h.distance <= best.distance + blend_band {
                                    if let Some(n) = Vector::new(h.normal[0], h.normal[1], h.normal[2]).try_normalize() {
                                        normal_sum += n;
                                        probe_hits += 1;
                                    }
                                }
                            }
                            if probe_hits > 1 {
                                if let Some(avg_n) = normal_sum.try_normalize() {
                                    best.normal = [avg_n.x, avg_n.y, avg_n.z];
                                }
                            }
                            wheel_hits.push(Some(best));
                        } else {
                            wheel_hits.push(None);
                        }
                    }
                }
                let center_u = [pos_m.x / k, pos_m.y / k, pos_m.z / k];
                chassis_altitude_hit = q
                    .ray(center_u, [0.0, 0.0, -1.0], 20_000.0, &filter)
                    .map(|h| (h.distance - half_extents[2]).max(0.0));
                chassis_altitude = chassis_altitude_hit.unwrap_or(0.0);
            }

            let mut total_impulse = Vector::ZERO;
            let mut total_torque_impulse = Vector::ZERO;
            let mut new_wheel_state = Vec::with_capacity(wheels.len());
            let mut new_prev_comp = vec![0.0f32; wheels.len()];
            let mut new_filtered_comp = vec![0.0f32; wheels.len()];
            let mut new_was_grounded = vec![false; wheels.len()];
            let mut grounded_count = 0usize;
            let mut driven_count = 0usize;
            for w in &wheels {
                if w.driven {
                    driven_count += 1;
                }
            }
            for h in &wheel_hits {
                if h.is_some() {
                    grounded_count += 1;
                }
            }

            // 0.5. Authoritative fixed-step steering rack (no speed attenuation by default so
            // existing mods keep their requested steering angle at all speeds).
            let (steer_actual_norm, wheelbase_m, max_steer_rad) = {
                let mut min_y_m = f32::INFINITY;
                let mut max_y_m = f32::NEG_INFINITY;
                let mut max_steer_rad = 0.0f32;
                for w in &wheels {
                    let y_m = w.mount[1] * k;
                    min_y_m = min_y_m.min(y_m);
                    max_y_m = max_y_m.max(y_m);
                    if w.steerable {
                        max_steer_rad = max_steer_rad.max(w.max_steer_rad.clamp(0.0, 1.2));
                    }
                }
                let wheelbase_m = if min_y_m.is_finite() && max_y_m.is_finite() {
                    (max_y_m - min_y_m).max(0.8)
                } else {
                    0.8
                };
                let target_norm = if max_steer_rad <= 1e-4 {
                    0.0
                } else {
                    controls.steer.clamp(-1.0, 1.0)
                };
                let input_rate = DEFAULT_STEER_INPUT_RATE;
                let center_rate = DEFAULT_STEER_CENTER_RATE;
                let delta = target_norm - steer_actual_norm;
                let returning = target_norm.abs() < steer_actual_norm.abs()
                    || (target_norm * steer_actual_norm < 0.0);
                let max_step = if returning {
                    center_rate * dt
                } else {
                    input_rate * dt
                };
                let next = if target_norm * steer_actual_norm < 0.0 && steer_actual_norm.abs() < max_step {
                    let t_zero = steer_actual_norm.abs() / center_rate;
                    let rem_dt = (dt - t_zero).max(0.0);
                    let rem_step = input_rate * rem_dt;
                    target_norm.signum() * target_norm.abs().min(rem_step)
                } else {
                    steer_actual_norm + delta.clamp(-max_step, max_step)
                };
                (
                    next.clamp(-1.0, 1.0),
                    wheelbase_m,
                    max_steer_rad,
                )
            };

            // A car nobody drives, pushes by script or pulls stands still once it has come to
            // rest; the handbrake holds it against those too.
            let may_stand = matches!(drive_kind, DriveKind::Wheeled | DriveKind::Bike)
                && (controls.handbrake
                    || controls.throttle.abs() <= 1e-3 && pending_forces.is_empty() && !self.is_pulled(vid));
            let mut stands_at = self.vehicles.get_mut(&vid).map(|v| std::mem::take(&mut v.stands_at)).unwrap_or_default();
            stands_at.resize(wheels.len(), None);

            // 1. Raycast N-wheel suspension + combined-traction tire solver.
            let mut total_susp_imp = Vector::ZERO;
            let mut total_susp_torque_imp = Vector::ZERO;
            let mut susp_normal_sum = Vector::ZERO;
            let max_susp_normal_cos = 28.0_f32.to_radians().cos();
            let max_susp_normal_sin = (1.0 - max_susp_normal_cos * max_susp_normal_cos)
                .max(0.0)
                .sqrt();
            let normal_up_ref = match drive_kind {
                // Keep flat-road normals vertical relative to world-up while a bike leans.
                DriveKind::Bike => Vector::Z,
                _ => up_w,
            };
            let max_up_step_m = (MICRO_SEAM_UP_SLEW_MPS * dt).max(MICRO_SEAM_UP_SLEW_MIN_M);
            let first_step = prev_comp.is_none();
            for (idx, w) in wheels.iter().enumerate() {
                let prev_c = prev_comp
                    .as_ref()
                    .and_then(|p| p.get(idx).copied())
                    .unwrap_or(0.0);
                let prev_filt_c = prev_filtered_comp.get(idx).copied().unwrap_or(0.0);
                let was_g = prev_was_grounded.get(idx).copied().unwrap_or(false);
                let prev_spin = prev_spins.get(idx).copied().unwrap_or(0.0);
                // Steered wheel angle follows the fixed-step rack even when airborne.
                let steer_angle = if w.steerable {
                    -steer_actual_norm * w.max_steer_rad.clamp(0.0, 1.2)
                } else {
                    0.0
                };
                let Some(hit) = wheel_hits[idx] else {
                    stands_at[idx] = None;
                    new_wheel_state.push(WheelTelemetry {
                        grounded: false,
                        material: None,
                        land: None,
                        slip: 0.0,
                        travel: 0.0,
                        contact_pos: [0.0; 3],
                        spin_rad: prev_spin,
                        steer_angle,
                        slip_ratio: 0.0,
                    });
                    continue;
                };

                let raw_comp_u = (w.travel + w.radius - hit.distance).clamp(0.0, w.travel);
                let raw_comp_m = raw_comp_u * k;
                let raw_comp_frac = raw_comp_u / w.travel.max(1e-3);
                // Slew-limit grounded upward compression spikes across micro-seams while
                // letting landings (!was_g) and bump-stop bottom-outs (>85%) respond immediately.
                let comp_m = if !was_g || raw_comp_frac > 0.85 || raw_comp_m <= prev_filt_c {
                    raw_comp_m
                } else {
                    raw_comp_m.min(prev_filt_c + max_up_step_m)
                };
                let comp_u = (comp_m / k).clamp(0.0, w.travel);
                new_filtered_comp[idx] = comp_m;
                new_prev_comp[idx] = comp_m;
                new_was_grounded[idx] = true;

                let contact_m = Vector::new(hit.point[0] * k, hit.point[1] * k, hit.point[2] * k);
                let r_arm = contact_m - com_m;
                let v_pt = linvel + angvel.cross(r_arm);

                // Softly clamp hit normals toward up for steep seam edges so vertical asphalt
                // crack lips do not kick the vehicle sideways or backwards.
                let raw_n = Vector::new(hit.normal[0], hit.normal[1], hit.normal[2])
                    .try_normalize()
                    .unwrap_or(normal_up_ref);
                let hit_n = {
                    let d = raw_n.dot(normal_up_ref);
                    if d >= max_susp_normal_cos {
                        raw_n
                    } else if d <= 0.15 {
                        normal_up_ref
                    } else {
                        match (raw_n - normal_up_ref * d).try_normalize() {
                            Some(t) => (normal_up_ref * max_susp_normal_cos + t * max_susp_normal_sin)
                                .try_normalize()
                                .unwrap_or(normal_up_ref),
                            None => normal_up_ref,
                        }
                    }
                };

                // First step uses zero damper velocity so placing a car on its wheels never hops;
                // subsequent contact-reacquisition frames bound damper spikes by closing speed.
                let comp_vel = if first_step {
                    0.0
                } else if !was_g {
                    (-v_pt.dot(hit_n)).clamp(-4.0, 4.0)
                } else {
                    ((comp_m - prev_c) / dt).clamp(-6.0, 6.0)
                };

                // Asymmetric damping: softer in compression (bump) to absorb road seams without jolts,
                // firmer in extension (rebound) so the body settles smoothly without bouncing.
                let damp_eff = w.damping
                    * if comp_vel > 0.0 {
                        BUMP_DAMP_MULT
                    } else {
                        REBOUND_DAMP_MULT
                    };

                // Keep first 85% of travel supple; add gentle progressive bump-stop only above 85%.
                let comp_frac = comp_u / w.travel.max(1e-3);
                let mut spring_f = w.stiffness * comp_m + damp_eff * comp_vel;
                if comp_frac > 0.85 {
                    spring_f += w.stiffness * w.travel * k * (comp_frac - 0.85) * 1.5;
                }
                let f_n = spring_f.clamp(0.0, mass * gravity_mps2 * 4.0);
                let susp_imp = hit_n * (f_n * dt);
                total_susp_imp += susp_imp;
                total_susp_torque_imp += r_arm.cross(susp_imp);
                susp_normal_sum += hit_n;

                // Steered wheel basis on the contact plane (driven by fixed-step rack angle).
                let steer_rot = Rotation::from_axis_angle(up_w, steer_angle);
                let mut wheel_fwd = steer_rot * fwd_w;
                wheel_fwd = (wheel_fwd - hit_n * wheel_fwd.dot(hit_n))
                    .try_normalize()
                    .unwrap_or(fwd_w);
                let wheel_right = wheel_fwd.cross(hit_n).try_normalize().unwrap_or(right_w);

                let v_long = v_pt.dot(wheel_fwd);
                let v_lat = v_pt.dot(wheel_right);

                let limit = if stands_at[idx].is_some() { STAND_UNTIL_MPS } else { STAND_BELOW_MPS };
                let stands = may_stand && v_long.hypot(v_lat) < limit;
                // The locked wheels' lower grip is that of a slide.
                let grip_eff = if controls.handbrake && !w.steerable && !stands {
                    w.grip * 0.3
                } else {
                    w.grip
                }
                .clamp(0.1, 5.0);
                let max_tire_f = f_n * grip_eff;

                // Progressive, rate-independent lateral cornering stiffness capped to prevent overshoot,
                // with #11381's low-speed rotational ease applied to both the stiffness force and cap.
                let denom = (grounded_count.max(1) as f32) * dt;
                let speed = v_long.hypot(v_lat);
                // The tyre's force acts nearer to the height of the centre of mass than the
                // ground, so high-grip cornering does not flip cars.
                let tire_arm = Vector::new(r_arm.x, r_arm.y, r_arm.z * 0.35);
                let share_along = |dir: Vector| {
                    if may_stand && speed < STAND_EASED_MPS {
                        stopping_share(mass, inv_inertia * tire_arm.cross(dir), r_arm, dir)
                    } else {
                        1.0
                    }
                };
                let (ease_lat, ease_long) = (share_along(wheel_right), share_along(wheel_fwd));
                let raw_lat = if may_stand && speed < STAND_EASED_MPS {
                    // Preserve #11381's low-speed lateral damping while a vehicle is coming to rest
                    // so locked rear wheels (0.3x grip) or low-grip tyres do not sag downslope above
                    // STAND_BELOW_MPS and prevent static standing friction from engaging.
                    (-v_lat * mass / denom) * 0.7 * ease_lat
                } else {
                    let corner_k = (f_n * grip_eff * 3.2).max(mass * 3.5);
                    -v_lat * corner_k * ease_lat
                };
                let lat_stop_cap = (v_lat.abs() * mass / denom * ease_lat).min(max_tire_f);
                let mut f_lat = raw_lat.clamp(-lat_stop_cap, lat_stop_cap);

                // Longitudinal drive, brake & rolling resistance.
                let mut f_long = 0.0f32;
                if w.driven && controls.throttle.abs() > 1e-3 && !controls.handbrake {
                    let speed_ratio = (fwd_speed_mps.abs() / max_speed_mps).clamp(0.0, 1.0);
                    let same_dir = controls.throttle * fwd_speed_mps >= 0.0;
                    let taper = if same_dir {
                        (1.0 - speed_ratio).max(0.05)
                    } else {
                        1.0
                    };
                    f_long += controls.throttle
                        * power_limit
                        * (tuning.engine_force / (driven_count.max(1) as f32))
                        * taper;
                }
                let brake_eff = if controls.handbrake { 1.0 } else { controls.brake };
                if brake_eff > 1e-3 {
                    let brake_cap = (tuning.brake_force / (wheels.len().max(1) as f32)) * brake_eff;
                    let stop_f = (-v_long * mass / denom * ease_long).clamp(-brake_cap, brake_cap);
                    f_long += stop_f;
                } else {
                    // Gentle rolling resistance when coasting.
                    f_long += (-v_long * 0.15 * f_n).clamp(-max_tire_f * 0.25, max_tire_f * 0.25);
                }

                // Standing: static friction, drawn to the place it stands at on top of the
                // forces against its speed, along the wheel as across it. Anchor on the
                // wheel's own ray/line rather than the sphere-sweep face contact point so the
                // standing anchor never jumps across adjacent faces.
                if stands {
                    let share = mass / grounded_count.max(1) as f32;
                    let mount_m =
                        pos_m + rot * Vector::new(w.mount[0] * k, w.mount[1] * k, w.mount[2] * k);
                    let anchor_m = mount_m + ray_dir_v * (hit.distance * k);
                    let place = stands_at[idx]
                        .filter(|p| (anchor_m - *p).length() < STAND_MOVED_M)
                        .unwrap_or(anchor_m);
                    let off = anchor_m - place;
                    // No farther than the tyre can pull: then it slips, and its place with it.
                    let off = clamp_vec3(off - hit_n * off.dot(hit_n), max_tire_f / (share * STAND_PER_S2));
                    stands_at[idx] = Some(anchor_m - off);
                    let damp_lat = (-v_lat * 0.7 * ease_lat * share / dt)
                        .clamp(-lat_stop_cap, lat_stop_cap);
                    f_lat = damp_lat - off.dot(wheel_right) * share * STAND_PER_S2;
                    f_long = (-v_long * 0.7 * ease_long / dt - off.dot(wheel_fwd) * STAND_PER_S2) * share;
                } else {
                    stands_at[idx] = None;
                }

                // Combined traction circle clamp.
                let combined = f_long.hypot(f_lat);
                let mut slip = 0.0f32;
                if combined > max_tire_f && combined > 1e-4 {
                    let scale = max_tire_f / combined;
                    f_long *= scale;
                    f_lat *= scale;
                    slip = ((combined - max_tire_f) / max_tire_f.max(1.0)).clamp(0.0, 1.0);
                } else if v_lat.abs() > 1.0 {
                    slip = (v_lat.abs() / (v_long.abs() + 4.0)).clamp(0.0, 1.0);
                }

                let tire_imp = (wheel_fwd * f_long + wheel_right * f_lat) * dt;
                total_impulse += tire_imp;
                let mut tire_torque = tire_arm.cross(tire_imp);
                if matches!(drive_kind, DriveKind::Bike) {
                    // Remove outward roll-opposing torque so lateral tire grip does not fight bike lean.
                    tire_torque -= fwd_w * tire_torque.dot(fwd_w);
                }
                total_torque_impulse += tire_torque;

                let wheel_r_m = (w.radius * k).max(0.05);
                // Keep spin phase unwrapped so interpolation never jumps backward across 2π -> 0.
                let spin_rad = prev_spin + (v_long / wheel_r_m) * dt;
                new_wheel_state.push(WheelTelemetry {
                    grounded: true,
                    material: hit.material,
                    land: match hit.owner {
                        Owner::Terrain { x, y } => Some((x, y)),
                        _ => None,
                    },
                    slip,
                    travel: comp_u,
                    contact_pos: hit.point,
                    spin_rad,
                    steer_angle,
                    slip_ratio: slip,
                });
            }

            // Anti-launch ground-kick clamp: prevent curbs/seams from injecting more than
            // MAX_GROUND_KICK_DELTA_MPS in a single substep or exceeding MAX_GROUND_KICK_VEL_MPS
            // away from flat ground (slope-normal velocity stays zero on smooth hills).
            if grounded_count > 0 && total_susp_imp.z > 0.0 {
                let avg_n = susp_normal_sum.try_normalize().unwrap_or(up_w);
                let v_off_ground = linvel.dot(avg_n);
                let max_imp_delta = mass * MAX_GROUND_KICK_DELTA_MPS;
                let grav_dn = (gravity_mps2 * avg_n.z.max(0.0)) * dt;
                let max_imp_vel = if v_off_ground < MAX_GROUND_KICK_VEL_MPS {
                    mass * (MAX_GROUND_KICK_VEL_MPS - v_off_ground + grav_dn).max(0.0)
                } else {
                    0.0
                };
                let prev_step_budget = if avg_n.z > 0.5
                    && linvel.z > prev_up_vel_mps + MAX_GROUND_KICK_DELTA_MPS
                {
                    0.0
                } else {
                    max_imp_delta
                };
                let allowed_up_imp = max_imp_delta.min(max_imp_vel).min(prev_step_budget);
                if total_susp_imp.z > allowed_up_imp {
                    let scale = (allowed_up_imp / total_susp_imp.z).clamp(0.0, 1.0);
                    total_susp_imp *= scale;
                    total_susp_torque_imp *= scale;
                }
            }
            total_impulse += total_susp_imp;
            total_torque_impulse += total_susp_torque_imp;

            // Beached-chassis auto-assist so rocks/curbs never permanently trap a wheeled vehicle.
            if matches!(drive_kind, DriveKind::Wheeled) {
                if grounded_count < 2
                    && up_w.z > 0.65
                    && linvel.length() < 1.2
                    && controls.throttle.abs() > 0.5
                {
                    beached_secs += dt;
                    if beached_secs > 0.45 {
                        let dir_sign = controls.throttle.signum();
                        total_impulse += up_w * (mass * 0.38) + fwd_w * (mass * 0.6 * dir_sign);
                        beached_secs = 0.0;
                    }
                } else {
                    beached_secs = 0.0;
                }
            }

            // Keep spin phase unwrapped across 2π boundaries during normal driving while bounding
            // absolute magnitude so f32 precision never degrades over long sessions.
            const SPIN_WRAP_LIMIT: f32 = 1024.0 * std::f32::consts::TAU;
            for (ws, ps) in new_wheel_state.iter_mut().zip(prev_spins.iter_mut()) {
                if ws.spin_rad.abs() > SPIN_WRAP_LIMIT {
                    let wrap = (ws.spin_rad / std::f32::consts::TAU).trunc() * std::f32::consts::TAU;
                    ws.spin_rad -= wrap;
                    *ps -= wrap;
                }
            }

            // Anti-roll bar for multi-wheel vehicles (restoring polarity, 1-to-1 axle pairs, grounded only).
            if matches!(drive_kind, DriveKind::Wheeled) && wheels.len() >= 2 && tuning.anti_roll > 0.0 {
                let max_anti_f = mass * gravity_mps2;
                for (i, j) in pair_anti_roll_axles(&wheels) {
                    let half_track_m = (wheels[j].mount[0] - wheels[i].mount[0]).abs() * 0.5 * k;
                    let torque_y = anti_roll_axle_torque(
                        new_prev_comp[i],
                        new_prev_comp[j],
                        wheel_hits[i].is_some(),
                        wheel_hits[j].is_some(),
                        tuning.anti_roll,
                        half_track_m,
                        max_anti_f,
                    );
                    if torque_y != 0.0 && half_track_m > 1e-5 {
                        let anti_f = torque_y / (2.0 * half_track_m);
                        let arm_l = rot * Vector::new(wheels[i].mount[0] * k, wheels[i].mount[1] * k, 0.0);
                        let arm_r = rot * Vector::new(wheels[j].mount[0] * k, wheels[j].mount[1] * k, 0.0);
                        total_torque_impulse += arm_l.cross(up_w * (anti_f * dt));
                        total_torque_impulse += arm_r.cross(-up_w * (anti_f * dt));
                    }
                }
            }

            // 2. DriveKind::Bike speed-dependent lean-banking gyro stabilization + controlled wheelies.
            if matches!(drive_kind, DriveKind::Bike) {
                let speed_factor = (linvel.length() / 4.5).clamp(0.0, 1.0);
                let lean_max = tuning.bike_lean_max_rad.clamp(0.0, 0.75);
                let rack_lean = steer_actual_norm * lean_max;
                let phys_lean = if max_steer_rad > 1e-4 {
                    let steer_rad = steer_actual_norm * max_steer_rad;
                    let a_lat_over_g = (fwd_speed_mps * fwd_speed_mps * steer_rad.tan().abs()
                        / (gravity_mps2 * wheelbase_m))
                        .clamp(0.0, 1.5);
                    steer_actual_norm.signum() * a_lat_over_g.atan().min(lean_max)
                } else {
                    0.0
                };
                let target_lean = (if phys_lean.abs() > rack_lean.abs() {
                    phys_lean
                } else {
                    rack_lean
                }) * speed_factor;
                // Roll angle: dot(right_w, world_up) ≈ -sin(roll). Positive +fwd_w torque leans RIGHT.
                let current_roll = (-right_w.z).clamp(-1.0, 1.0).asin();
                let roll_rate = angvel.dot(fwd_w);
                let bike_iy = ((mass / 12.0)
                    * ((2.0 * half_extents[0] * k).powi(2) + (2.0 * half_extents[2] * k).powi(2))
                    * 1.15)
                    .max(1.0);
                let kp = mass * 30.0;
                let kd = (mass * 6.5).min((bike_iy / dt) * 0.85);
                let lean_torque = ((target_lean - current_roll) * kp - roll_rate * kd)
                    .clamp(-MAX_VEHICLE_TORQUE_NM, MAX_VEHICLE_TORQUE_NM);
                total_torque_impulse += fwd_w * (lean_torque * dt);

                // Controlled nose-up wheelie pitch torque when a rearward wheel is grounded
                // (determined from longitudinal mount geometry, independent of wheel order).
                let rear_grounded = rear_wheel_grounded(&wheels, &wheel_hits);
                let current_pitch = fwd_w.z.clamp(-1.0, 1.0).asin();
                if rear_grounded && controls.throttle > 0.75 && controls.lift > 0.1 {
                    let bike_ix = ((mass / 12.0)
                        * ((2.0 * half_extents[1] * k).powi(2)
                            + (2.0 * half_extents[2] * k).powi(2))
                        * 1.15)
                        .max(1.0);
                    let pitch_rate = angvel.dot(right_w);
                    let w_kp = mass * 16.0;
                    let w_kd = (mass * 4.5).min((bike_ix / dt) * 0.85);
                    let wheelie_torque = if current_pitch > WHEELIE_CEILING_RAD {
                        // Gentle hard ceiling guard: zero nose-up torque and restore downward
                        // with pitch-rate damping so a wheelie can never loop backwards.
                        let excess = current_pitch - WHEELIE_CEILING_RAD;
                        ((-excess * w_kp - pitch_rate * w_kd).min(0.0))
                            .clamp(-MAX_VEHICLE_TORQUE_NM, 0.0)
                    } else {
                        let target_pitch = (controls.lift.clamp(0.0, 1.0) * WHEELIE_TARGET_MAX_RAD)
                            .min(WHEELIE_TARGET_MAX_RAD);
                        ((target_pitch - current_pitch) * w_kp - pitch_rate * w_kd)
                            .clamp(-MAX_VEHICLE_TORQUE_NM, MAX_VEHICLE_TORQUE_NM)
                    };
                    total_torque_impulse += right_w * (wheelie_torque * dt);
                }
            }

            // 3. DriveKind::HoverBoat multi-point buoyancy / hover cushion + thrust/rudder.
            let mut submerged_frac = 0.0f32;
            if matches!(drive_kind, DriveKind::HoverBoat) {
                let corners_local = [
                    [-half_extents[0] * 0.75, half_extents[1] * 0.75, -half_extents[2]],
                    [half_extents[0] * 0.75, half_extents[1] * 0.75, -half_extents[2]],
                    [-half_extents[0] * 0.75, -half_extents[1] * 0.75, -half_extents[2]],
                    [half_extents[0] * 0.75, -half_extents[1] * 0.75, -half_extents[2]],
                ];
                let hover_h_u = tuning.hover_height.max(4.0);
                let corner_force_cap = mass * gravity_mps2 * tuning.buoyancy_strength.clamp(0.5, 6.0) * 0.5;
                let mut submerged_hits = 0u32;
                let mut corner_support: [(Vector, f32); 4] = [(Vector::ZERO, 0.0); 4];

                let mut corner_water: [Option<f32>; 4] = [None; 4];
                let mut corner_p_m: [Vector; 4] = [Vector::ZERO; 4];
                let mut corner_p_u: [[f32; 3]; 4] = [[0.0; 3]; 4];
                for (ci, cl) in corners_local.iter().enumerate() {
                    let p_m = pos_m + rot * Vector::new(cl[0] * k, cl[1] * k, cl[2] * k);
                    let p_u = [p_m.x / k, p_m.y / k, p_m.z / k];
                    corner_p_m[ci] = p_m;
                    corner_p_u[ci] = p_u;
                    corner_water[ci] = self.water_surface_for(p_u);
                }

                {
                    let q = self.queries_no_hitvol();
                    for ci in 0..4 {
                        let p_m = corner_p_m[ci];
                        let p_u = corner_p_u[ci];
                        let water_z = corner_water[ci];
                        let ground_z = q
                            .ray(p_u, [0.0, 0.0, -1.0], hover_h_u + half_extents[2] * 2.0, &filter)
                            .map(|h| p_u[2] - h.distance);
                        let support_z = match (water_z, ground_z) {
                            (Some(wz), Some(gz)) => Some(wz.max(gz)),
                            (Some(wz), None) => Some(wz),
                            (None, Some(gz)) => Some(gz),
                            (None, None) => None,
                        };
                        if let Some(wz) = water_z {
                            if p_u[2] <= wz + hover_h_u * 0.25 {
                                submerged_hits += 1;
                            }
                        }
                        if let Some(sz) = support_z {
                            let target_z = sz + hover_h_u;
                            let depth_u = (target_z - p_u[2]).clamp(0.0, hover_h_u * 2.5);
                            if depth_u > 0.0 {
                                let ratio = depth_u / hover_h_u;
                                let r_arm = p_m - com_m;
                                let v_z = (linvel + angvel.cross(r_arm)).z;
                                let f_up = (mass * gravity_mps2 * 0.25 * tuning.buoyancy_strength * ratio
                                    - v_z * mass * 0.85)
                                    .clamp(0.0, corner_force_cap);
                                corner_support[ci] = (r_arm, f_up);
                            }
                        }
                    }
                }
                submerged_frac = (submerged_hits as f32) / 4.0;
                for (r_arm, f_up) in corner_support {
                    if f_up > 0.0 {
                        let imp = Vector::new(0.0, 0.0, f_up * dt);
                        total_impulse += imp;
                        total_torque_impulse += r_arm.cross(imp);
                    }
                }
                // Horizontal thrust & rudder torque.
                let flat_fwd = Vector::new(fwd_w.x, fwd_w.y, 0.0)
                    .try_normalize()
                    .unwrap_or(Vector::new(0.0, 1.0, 0.0));
                let flat_right = Vector::new(flat_fwd.y, -flat_fwd.x, 0.0);
                let speed_ratio = (linvel.length() / max_speed_mps).clamp(0.0, 1.0);
                let thrust_f = controls.throttle
                    * power_limit
                    * tuning.engine_force
                    * (1.0 - speed_ratio * 0.85);
                total_impulse += flat_fwd * (thrust_f * dt);
                // Keel lateral drag.
                let lat_v = linvel.dot(flat_right);
                total_impulse += flat_right * (-lat_v * mass * 1.4 * dt);
                // Rudder yaw.
                let yaw_t = -controls.steer * tuning.vtol_torque.max(mass * 3.5);
                total_torque_impulse += Vector::new(0.0, 0.0, yaw_t * dt);
            }

            // 4. DriveKind::VtolAircraft collective lift + cyclic pitch/roll/yaw + aero drag.
            if matches!(drive_kind, DriveKind::VtolAircraft) {
                // Only cut collective lift when a downward ray confirms ground contact beneath
                // the aircraft; a missed ray (high altitude / terrain gap / unloaded ground)
                // leaves unmanned aircraft hovering at neutral lift as scripts expect.
                let on_ground =
                    chassis_altitude_hit.is_some_and(|alt| alt <= 2.0) && linvel.length() < 1.5;
                let parked = on_ground
                    && occupants.is_empty()
                    && ai_drive.is_none()
                    && controls.lift.abs() < 1e-3
                    && controls.throttle.abs() < 1e-3;
                let collective = if parked {
                    0.0
                } else {
                    (0.5 + 0.5 * controls.lift).clamp(0.0, 1.0)
                };
                let lift_f = collective * power_limit
                    * tuning.vtol_lift_force.clamp(0.0, MAX_VEHICLE_FORCE_N);
                total_impulse += up_w * (lift_f * dt);
                // Forward cruise thrust.
                if controls.throttle.abs() > 1e-3 {
                    total_impulse +=
                        fwd_w * (controls.throttle * power_limit * tuning.engine_force * dt);
                }
                // Cyclic pitch (around +X right), roll (around +Y forward), yaw (around +Z up).
                let t_mag = tuning.vtol_torque.clamp(0.0, MAX_VEHICLE_TORQUE_NM);
                let ctrl_torque = right_w * (controls.pitch * t_mag)
                    + fwd_w * (controls.roll * t_mag)
                    + up_w * (-controls.steer * t_mag);
                total_torque_impulse += ctrl_torque * dt;
                // Gentle auto-leveling when cyclic pitch/roll inputs are neutral.
                if controls.pitch.abs() < 0.05 && controls.roll.abs() < 0.05 {
                    let level_axis = up_w.cross(Vector::new(0.0, 0.0, 1.0));
                    total_torque_impulse += level_axis * (mass * 6.0 * dt);
                }
                // AI lateral drift damping so VTOL air-taxi tracks waypoints and hovers crisply.
                if ai_drive.is_some() {
                    let flat_fwd = Vector::new(fwd_w.x, fwd_w.y, 0.0)
                        .try_normalize()
                        .unwrap_or(Vector::new(0.0, 1.0, 0.0));
                    let flat_right = Vector::new(flat_fwd.y, -flat_fwd.x, 0.0);
                    let lat_v = linvel.dot(flat_right);
                    let lat_damp = (-lat_v * mass * 2.2).clamp(-tuning.engine_force, tuning.engine_force);
                    total_impulse += flat_right * (lat_damp * dt);
                }
            }

            // 5. Queued external forces & torques from `apply-force` / `apply-torque`.
            for pf in pending_forces {
                let f = Vector::new(pf.force_n[0], pf.force_n[1], pf.force_n[2]);
                let p_w = pos_m + rot * Vector::new(
                    pf.local_point_units[0] * k,
                    pf.local_point_units[1] * k,
                    pf.local_point_units[2] * k,
                );
                let imp = f * dt;
                total_impulse += imp;
                total_torque_impulse += (p_w - com_m).cross(imp);
            }
            for pt in pending_torques {
                let t = Vector::new(pt[0], pt[1], pt[2]);
                total_torque_impulse += t * dt;
            }

            // Apply forces/torques so Rapier integrates them across all TGS-Soft substeps
            // alongside gravity (avoiding sawtooth impulse kicks at rest) and enforce finite
            // velocity clamps.
            if let Some(body) = self.w.bodies.get_mut(body_h) {
                body.reset_forces(false);
                body.reset_torques(false);
                let total_force = total_impulse / dt;
                let total_torque = total_torque_impulse / dt;
                if total_force.length_squared() > 1e-12 && total_force.is_finite() {
                    body.add_force(total_force, true);
                }
                if total_torque.length_squared() > 1e-12 && total_torque.is_finite() {
                    body.add_torque(total_torque, true);
                }
                let lv = clamp_vec3(body.linvel(), MAX_VEHICLE_LINVEL_MPS);
                let av = clamp_vec3(body.angvel(), MAX_VEHICLE_ANGVEL_RAD);
                body.set_linvel(lv, false);
                body.set_angvel(av, false);
            }

            // Update telemetry (RPM, altitude, submerged, wheels).
            let target_rpm = 800.0
                + (controls.throttle.abs() * 2400.0)
                + ((linvel.length() / max_speed_mps).clamp(0.0, 1.2) * 3800.0);
            if let Some(v) = self.vehicles.get_mut(&vid) {
                v.controls = controls;
                v.ai_drive = ai_drive;
                v.wheel_state = new_wheel_state;
                v.prev_compression_m = Some(new_prev_comp);
                v.filtered_comp_m = new_filtered_comp;
                v.was_grounded = new_was_grounded;
                v.prev_up_vel_mps = linvel.z;
                v.beached_secs = beached_secs;
                v.steer_actual_norm = steer_actual_norm;
                v.stands_at = stands_at;
                v.rpm = v.rpm + (target_rpm - v.rpm) * (8.0 * dt).clamp(0.0, 1.0);
                v.altitude = chassis_altitude;
                v.submerged = submerged_frac;
            }
        }
    }

    /// Whether a winch is reeling this vehicle in, or one it hangs on, over any number of
    /// joints, is being driven.
    fn is_pulled(&self, vehicle_id: u32) -> bool {
        let mut met = vec![vehicle_id];
        let mut next = 0;
        while let Some(&id) = met.get(next) {
            next += 1;
            for j in self.vehicle_joints.values() {
                let VehicleJointTarget::Vehicle(b) = j.spec.target else { continue };
                if b == vehicle_id && j.spec.kind == VehicleJointKind::Winch && j.target_rest_length_u < j.current_rest_length_u {
                    return true;
                }
                let other = if j.spec.vehicle_a == id { b } else if b == id { j.spec.vehicle_a } else { continue };
                if met.contains(&other) {
                    continue;
                }
                if self.vehicles.get(&other).is_some_and(|v| v.controls.throttle.abs() > 1e-3 && !v.controls.handbrake) {
                    return true;
                }
                met.push(other);
            }
        }
        false
    }

    /// Solve hitch break checks and tow-chain / winch taut-distance constraints once per substep.
    pub(crate) fn drive_vehicle_joints(&mut self) {
        if self.vehicle_joints.is_empty() {
            return;
        }
        let dt = self.params.dt.max(1e-4);
        let k = self.k;
        let joint_ids: Vec<u64> = self.vehicle_joints.keys().copied().collect();

        for jid in joint_ids {
            let Some((spec, body_a, body_b, rapier_joint, mut curr_rest_u, target_rest_u)) =
                self.vehicle_joints.get(&jid).map(|j| {
                    (
                        j.spec,
                        j.body_a,
                        j.body_b,
                        j.rapier_joint,
                        j.current_rest_length_u,
                        j.target_rest_length_u,
                    )
                })
            else {
                continue;
            };

            let alive_a = self.vehicles.contains_key(&spec.vehicle_a)
                && self.w.bodies.get(body_a).is_some();
            let alive_b = match spec.target {
                VehicleJointTarget::Vehicle(vb) => {
                    self.vehicles.contains_key(&vb) && self.w.bodies.get(body_b).is_some()
                }
                VehicleJointTarget::WorldRef(_) => self.w.bodies.get(body_b).is_some(),
            };
            if !alive_a || !alive_b {
                self.remove_vehicle_joint(jid);
                if self.vehicle_joints_broken.len() < MAX_JOINT_EVENTS_PER_WORLD {
                    self.vehicle_joints_broken.push(VehicleJointBroken {
                        joint_id: jid,
                        vehicle_a: spec.vehicle_a,
                        reason: VehicleJointBreakReason::EndpointRemoved,
                    });
                }
                continue;
            }

            let held_b = matches!(spec.target, VehicleJointTarget::Vehicle(vb) if self.vehicle_held(vb));
            if held_b || self.vehicle_held(spec.vehicle_a) {
                continue;
            }

            let (pose_a, com_a, lv_a, av_a, mass_a) = {
                let b = &self.w.bodies[body_a];
                (*b.position(), b.center_of_mass(), b.linvel(), b.angvel(), b.mass().max(1.0))
            };
            let (pose_b, com_b, lv_b, av_b, mass_b) = {
                let b = &self.w.bodies[body_b];
                (*b.position(), b.center_of_mass(), b.linvel(), b.angvel(), b.mass().max(1.0))
            };
            let pa_local = Vector::new(spec.anchor_a[0] * k, spec.anchor_a[1] * k, spec.anchor_a[2] * k);
            let pb_local = Vector::new(spec.anchor_b[0] * k, spec.anchor_b[1] * k, spec.anchor_b[2] * k);
            let p_a = pose_a.translation + pose_a.rotation * pa_local;
            let p_b = pose_b.translation + pose_b.rotation * pb_local;
            let delta = p_b - p_a;
            let dist_m = delta.length();
            let m_eff = (mass_a * mass_b) / (mass_a + mass_b).max(1e-3);

            match spec.kind {
                VehicleJointKind::Hitch => {
                    if spec.break_force > 0.0 {
                        // Estimate hitch tension from Rapier joint impulse and anchor separation.
                        let mut force_n = 0.0f32;
                        if let Some(jh) = rapier_joint {
                            if let Some(j) = self.w.impulse_joints.get(jh) {
                                let imp_mag = j.impulses.iter().take(3).map(|x| x * x).sum::<f32>().sqrt();
                                if imp_mag.is_finite() {
                                    force_n = force_n.max(imp_mag / dt);
                                }
                            }
                        }
                        if dist_m > 0.02 {
                            let sep_force = dist_m * m_eff * 240.0;
                            force_n = force_n.max(sep_force);
                        }
                        if force_n > spec.break_force {
                            self.remove_vehicle_joint(jid);
                            if self.vehicle_joints_broken.len() < MAX_JOINT_EVENTS_PER_WORLD {
                                self.vehicle_joints_broken.push(VehicleJointBroken {
                                    joint_id: jid,
                                    vehicle_a: spec.vehicle_a,
                                    reason: VehicleJointBreakReason::Overstressed,
                                });
                            }
                        }
                    }
                }
                VehicleJointKind::TowChain | VehicleJointKind::Winch => {
                    if matches!(spec.kind, VehicleJointKind::Winch) {
                        if spec.winch_speed > 0.0 {
                            let max_delta = spec.winch_speed * dt;
                            let diff = target_rest_u - curr_rest_u;
                            curr_rest_u = if diff.abs() <= max_delta {
                                target_rest_u
                            } else {
                                curr_rest_u + diff.signum() * max_delta
                            }
                            .max(0.0);
                        } else {
                            curr_rest_u = target_rest_u.max(0.0);
                        }
                        if let Some(j) = self.vehicle_joints.get_mut(&jid) {
                            j.current_rest_length_u = curr_rest_u;
                        }
                    }

                    let rest_m = (curr_rest_u * k).max(0.0);
                    // Pull ONLY when taut (`dist_m > rest_m`), never push when slack.
                    if dist_m > rest_m && dist_m > 1e-5 {
                        let dir = delta / dist_m;
                        let stretch_m = dist_m - rest_m;
                        let r_a = p_a - com_a;
                        let r_b = p_b - com_b;
                        let v_a = lv_a + av_a.cross(r_a);
                        let v_b = lv_b + av_b.cross(r_b);
                        let v_sep = (v_b - v_a).dot(dir);

                        let k_spring = m_eff * 180.0;
                        let c_damp = m_eff * 18.0;
                        let tension_n = (k_spring * stretch_m + c_damp * v_sep).clamp(0.0, MAX_VEHICLE_FORCE_N);

                        if spec.break_force > 0.0 && tension_n > spec.break_force {
                            self.remove_vehicle_joint(jid);
                            if self.vehicle_joints_broken.len() < MAX_JOINT_EVENTS_PER_WORLD {
                                self.vehicle_joints_broken.push(VehicleJointBroken {
                                    joint_id: jid,
                                    vehicle_a: spec.vehicle_a,
                                    reason: VehicleJointBreakReason::Overstressed,
                                });
                            }
                            continue;
                        }

                        if tension_n > 1e-4 {
                            let imp = dir * (tension_n * dt);
                            if let Some(ba) = self.w.bodies.get_mut(body_a) {
                                ba.apply_impulse(imp, true);
                                ba.apply_torque_impulse(r_a.cross(imp), true);
                            }
                            if let Some(bb) = self.w.bodies.get_mut(body_b) {
                                bb.apply_impulse(-imp, true);
                                bb.apply_torque_impulse(r_b.cross(-imp), true);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Collect significant collision impulses on vehicle bodies after `step_world()`.
    pub(crate) fn collect_vehicle_impacts(&mut self) {
        if self.vehicles.is_empty() {
            return;
        }
        let k = self.k;
        let mut events = Vec::new();
        for (&vid, v) in &self.vehicles {
            let threshold = v.spec.tuning.impact_threshold.max(10.0);
            for pair in self.w.contact_pairs_with(v.collider) {
                let other_c = if pair.collider1 == v.collider {
                    pair.collider2
                } else {
                    pair.collider1
                };
                let other_owner = self
                    .w
                    .colliders
                    .get(other_c)
                    .and_then(|co| Owner::decode(co.user_data));
                let hit_ref = match other_owner {
                    Some(Owner::Ref { form_id, .. }) if form_id == vid => continue,
                    Some(Owner::Ref { form_id, .. }) => Some(form_id),
                    Some(Owner::Actor { form_id, .. }) => {
                        if v.occupants.contains(&form_id) {
                            continue;
                        }
                        Some(form_id)
                    }
                    Some(Owner::Character { id }) => {
                        if v.occupants.contains(&id) {
                            continue;
                        }
                        Some(id)
                    }
                    _ => None,
                };
                let mut best_imp = 0.0f32;
                let mut best_point = [0.0f32; 3];
                let mut best_normal = [0.0f32, 0.0, 1.0];
                for manifold in pair.manifolds() {
                    let n = if pair.collider1 == v.collider {
                        manifold.data.normal
                    } else {
                        -manifold.data.normal
                    };
                    for pt in &manifold.points {
                        let imp = pt.data.impulse.abs();
                        if imp > best_imp {
                            best_imp = imp;
                            let world_p = if pair.collider1 == v.collider {
                                self.w.colliders.get(v.collider).map(|c| c.position().transform_point(pt.local_p1))
                            } else {
                                self.w.colliders.get(v.collider).map(|c| c.position().transform_point(pt.local_p2))
                            };
                            if let Some(wp) = world_p {
                                best_point = [wp.x / k, wp.y / k, wp.z / k];
                            }
                            best_normal = [n.x, n.y, n.z];
                        }
                    }
                }
                if best_imp >= threshold && best_imp.is_finite() {
                    events.push(VehicleImpact {
                        vehicle_id: vid,
                        hit_ref,
                        impulse: best_imp,
                        point: best_point,
                        normal: best_normal,
                    });
                }
            }
        }
        for ev in events {
            if self.vehicle_impacts.len() < MAX_IMPACT_EVENTS_PER_WORLD {
                self.vehicle_impacts.push(ev);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitive::{primitive_object, BoundsMeaning, Primitive, PrimitiveKind};
    use crate::world::{PhysParams, RefPose};

    fn static_box(half_extents: [f32; 3], layer: u8) -> fnv_collide::CollisionObject {
        primitive_object(
            &Primitive {
                bounds: half_extents,
                kind: PrimitiveKind::Box,
                layer: Some(u32::from(layer)),
            },
            BoundsMeaning::HalfExtents,
        )
        .expect("static box")
    }

    fn flat_ground() -> (RefPose, [fnv_collide::CollisionObject; 1]) {
        let pose = RefPose {
            form_id: 1,
            position: [0.0, 0.0, -20.0],
            rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
        };
        (pose, [static_box([5000.0, 5000.0, 20.0], layers::GROUND)])
    }

    fn flat_ground_world() -> PhysWorld {
        let mut w = PhysWorld::new(PhysParams::default());
        let ground = flat_ground();
        w.add_ref(&ground.0, &ground.1);
        w.update_queries();
        w
    }

    fn buggy_wheels() -> Vec<WheelSpec> {
        let mk = |x: f32, y: f32, steerable: bool, driven: bool| WheelSpec {
            mount: [x, y, -20.0],
            radius: 22.0,
            travel: 24.0,
            stiffness: 24_000.0,
            damping: 3_200.0,
            steerable,
            driven,
            max_steer_rad: 0.55,
            grip: 1.6,
        };
        vec![
            mk(-46.0, 72.0, true, false),
            mk(46.0, 72.0, true, false),
            mk(-46.0, -68.0, false, true),
            mk(46.0, -68.0, false, true),
        ]
    }

    /// A moving car whose ground goes away: held it stays, touches nothing and tells of no
    /// speed; let go once the ground is back it drives on with the speed it had. Hitched
    /// to it, a second one held with it is still hitched.
    #[test]
    fn a_held_vehicle_stays_without_ground_and_goes_on_from_there() {
        let mut w = flat_ground_world();
        let (car, trailer) = (VEHICLE_PHYS_ID_BASE + 1, VEHICLE_PHYS_ID_BASE + 2);
        for (id, y) in [(car, 0.0), (trailer, -260.0)] {
            w.add_vehicle(id, VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled, mass: 900.0, half_extents: [52.0, 96.0, 28.0], com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(), tuning: VehicleTuning::default(), position: [0.0, y, 60.0], rotation: [0.0, 0.0, 0.0, 1.0],
            }).unwrap();
        }
        w.add_vehicle_joint(1, VehicleJointSpec {
            kind: VehicleJointKind::Hitch, vehicle_a: car, target: VehicleJointTarget::Vehicle(trailer),
            anchor_a: [0.0, -130.0, 0.0], anchor_b: [0.0, 130.0, 0.0], rest_length: 0.0, break_force: 200_000.0, winch_speed: 0.0,
        }).unwrap();
        w.set_vehicle_controls(car, VehicleControls { throttle: 1.0, ..Default::default() });
        for _ in 0..120 {
            w.step();
        }
        let before = [car, trailer].map(|id| w.vehicle_state(id).unwrap());
        assert!(before[0].speed_kmh > 5.0, "{}", before[0].speed_kmh);

        w.hold_vehicle(car);
        w.hold_vehicle(trailer);
        w.remove_ref(1);
        w.apply_vehicle_force(car, [0.0, 0.0, 1e6], [0.0; 3]).unwrap();
        for _ in 0..300 {
            w.step();
        }
        for (id, was) in [(car, &before[0]), (trailer, &before[1])] {
            let now = w.vehicle_state(id).unwrap();
            assert_eq!((now.pos, now.rot, now.speed_kmh), (was.pos, was.rot, 0.0));
        }
        let down = w.queries().ray([before[0].pos[0], before[0].pos[1], 300.0], [0.0, 0.0, -1.0], 600.0, &Default::default());
        assert!(down.is_none(), "nothing meets it");
        assert!(w.drain_vehicle_joints_broken().is_empty());

        let ground = flat_ground();
        w.add_ref(&ground.0, &ground.1);
        for (id, was) in [(car, &before[0]), (trailer, &before[1])] {
            w.release_vehicle(id, was.pos, was.rot);
        }
        w.step();
        assert!(w.vehicle_state(car).unwrap().speed_kmh > before[0].speed_kmh * 0.8);
        for _ in 0..60 {
            w.step();
        }
        let after = [car, trailer].map(|id| w.vehicle_state(id).unwrap());
        assert!(after[0].pos[1] > before[0].pos[1] + 20.0 && (after[0].pos[2] - before[0].pos[2]).abs() < 15.0, "{:?}", after[0].pos);
        assert!((after[0].pos[1] - after[1].pos[1] - 260.0).abs() < 15.0, "still hitched: {:?} {:?}", after[0].pos, after[1].pos);
        assert!(w.drain_vehicle_joints_broken().is_empty());
    }

    #[test]
    fn clearing_pass_through_restores_only_the_hooks_it_added() {
        let mut w = PhysWorld::new(PhysParams::default());
        let a = VEHICLE_PHYS_ID_BASE + 1;
        let b = a + 1;
        for (id, x) in [(a, 0.0), (b, 300.0)] {
            w.add_vehicle(
                id,
                VehicleSpawnSpec {
                    drive_kind: DriveKind::Wheeled,
                    mass: 900.0,
                    half_extents: [52.0, 96.0, 28.0],
                    com_offset: [0.0; 3],
                    wheels: buggy_wheels(),
                    tuning: VehicleTuning::default(),
                    position: [x, 0.0, 60.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
            )
            .unwrap();
        }
        let ca = w.vehicles[&a].collider;
        let cb = w.vehicles[&b].collider;
        let filter = ActiveHooks::FILTER_CONTACT_PAIRS;
        let other = ActiveHooks::FILTER_INTERSECTION_PAIR;
        w.w.colliders[ca].set_active_hooks(other);
        assert!(w.set_vehicle_pass_through(a, [1]));
        assert!(w.set_vehicle_pass_through(a, [2]));
        assert!(w.set_vehicle_pass_through(b, [3]));
        assert_eq!(w.w.colliders[ca].active_hooks(), filter | other);
        assert!(w.set_vehicle_pass_through(a, []));
        assert_eq!(w.w.colliders[ca].active_hooks(), other);
        assert_eq!(w.w.colliders[cb].active_hooks(), filter);
        assert!(w.pass_through.contains_key(&w.vehicles[&b].body));

        // A filter already owned by another user must survive an enable/clear cycle.
        w.w.colliders[ca].set_active_hooks(filter | other);
        assert!(w.set_vehicle_pass_through(a, [4]));
        assert!(w.set_vehicle_pass_through(a, []));
        assert_eq!(w.w.colliders[ca].active_hooks(), filter | other);
    }

    #[test]
    fn regular_wheels_keep_raw_materials_in_order_and_clear_missed_contacts() {
        let mut w = PhysWorld::new(PhysParams::default());
        for (i, (wheel, code)) in buggy_wheels().iter().zip([34, 18, 19, 4]).enumerate() {
            let mut pad = static_box([40.0, 60.0, 20.0], layers::GROUND);
            pad.material = Some(code);
            w.add_ref(
                &RefPose {
                    form_id: i as u32 + 1,
                    position: [wheel.mount[0], wheel.mount[1], -20.0],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
                &[pad],
            );
        }
        w.update_queries();
        let vid = VEHICLE_PHYS_ID_BASE + 1;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 60.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn buggy");
        let materials = |state: VehicleTelemetry| {
            state.wheels.iter().map(|w| w.material).collect::<Vec<_>>()
        };
        assert_eq!(materials(w.vehicle_state(vid).unwrap()), [None; 4]);
        w.step();
        assert_eq!(
            materials(w.vehicle_state(vid).unwrap()),
            [Some(34), Some(18), Some(19), Some(4)]
        );
        assert!(w.set_vehicle_pass_through(vid, [1]));
        w.step();
        let state = w.vehicle_state(vid).unwrap();
        assert!(!state.wheels[0].grounded);
        assert_eq!(materials(state), [None, Some(18), Some(19), Some(4)]);
        assert!(w.set_vehicle_pass_through(vid, []));
        w.step();
        assert!(w
            .vehicle_state(vid)
            .unwrap()
            .wheels
            .iter()
            .all(|wheel| wheel.grounded));
    }

    #[test]
    fn shot_boxes_do_not_change_movement_or_ordinary_queries() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 1;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 60.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn buggy");
        let any = Filter::default();
        let from = [600.0, 0.0, 155.0];
        let dir = [-1.0, 0.0, 0.0];
        let shot = |w: &mut PhysWorld| w.queries().shot_ray(from, dir, 1200.0, &any, None);
        assert!(shot(&mut w).is_none());
        let before = w.w.colliders.len();
        let cabin = ShotBox {
            center: [0.0, 0.0, 95.0],
            half_extents: [50.0, 80.0, 14.0],
        };
        assert!(!w.set_vehicle_shot_boxes(vid, &[cabin; 5]));
        assert!(w.set_vehicle_shot_boxes(vid, &[cabin]));
        assert_eq!(w.w.colliders.len(), before);
        let hit = shot(&mut w).unwrap();
        assert_eq!(hit.owner.key(), Key::Ref(vid));
        assert!((hit.distance - 550.0).abs() < 0.1);
        assert!(w.queries().ray(from, dir, 1200.0, &any).is_none());
        let ball = fnv_collide::Shape::Sphere { radius: 5.0 };
        let at = fnv_collide::Iso {
            translation: from,
            ..fnv_collide::Iso::IDENTITY
        };
        assert!(w
            .queries()
            .sweep(&ball, &at, dir.map(|d| d * 1200.0), &any)
            .unwrap()
            .is_none());
        let at = w.vehicle_state(vid).unwrap();
        w.hold_vehicle(vid);
        assert!(shot(&mut w).is_none(), "a held vehicle's box is not there");
        w.release_vehicle(vid, at.pos, at.rot);
        assert!(shot(&mut w).is_some());
        assert!(w.set_vehicle_shot_boxes(vid, &[]));
        assert!(shot(&mut w).is_none());
    }

    #[test]
    fn wheeled_buggy_suspension_accelerates_steers_and_brakes_without_nan() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 1;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 60.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn buggy");

        // Settle onto suspension.
        for _ in 0..90 {
            w.step();
        }
        let settled = w.vehicle_state(vid).expect("state");
        assert!(settled.wheels.iter().all(|wh| wh.grounded), "all 4 wheels should be grounded: {:?}", settled.wheels);
        assert!(settled.pos[2] > 20.0 && settled.pos[2] < 80.0, "resting height z={}", settled.pos[2]);

        // Accelerate forward (+Y).
        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, ..Default::default() });
        for _ in 0..120 {
            w.step();
        }
        let driving = w.vehicle_state(vid).expect("driving state");
        assert!(driving.pos[1] > 120.0, "buggy should accelerate along +Y, got y={}", driving.pos[1]);
        assert!(driving.speed_kmh > 10.0, "speed_kmh should exceed 10, got {}", driving.speed_kmh);
        assert!(driving.rpm > 1200.0);

        // Brake to a stop.
        w.set_vehicle_controls(vid, VehicleControls { brake: 1.0, ..Default::default() });
        for _ in 0..180 {
            w.step();
        }
        let braked = w.vehicle_state(vid).expect("braked state");
        assert!(braked.speed_kmh < driving.speed_kmh * 0.4, "braking should slow buggy: {} vs {}", braked.speed_kmh, driving.speed_kmh);
        assert!(braked.pos.iter().all(|v| v.is_finite()));
        assert!(braked.rot.iter().all(|v| v.is_finite()));
    }

    /// A closed box mesh centred on `c`, as large as the renderer's VATS box.
    fn box_mesh(c: [f32; 3]) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let side = |bit: usize, half: f32| if bit == 0 { -half } else { half };
        let verts = (0..8).map(|i| [c[0] + side(i & 1, 48.0), c[1] + side(i & 2, 90.0), c[2] + side(i & 4, 28.0)]).collect();
        let faces = vec![
            [0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4],
            [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5],
        ];
        (verts, faces)
    }

    #[test]
    fn a_vats_box_around_a_vehicle_neither_moves_it_nor_hides_from_rays() {
        // The same buggy bare, and with a box that follows it as the renderer moves it (every
        // 4 units): it must come to rest at the same place, turned the same way.
        const BOX: u32 = 0x7E90_0001;
        let yaw = 0.55f32;
        let run = |boxed: bool| {
            let mut w = flat_ground_world();
            w.add_vehicle(
                9,
                VehicleSpawnSpec {
                    drive_kind: DriveKind::Wheeled,
                    mass: 900.0,
                    half_extents: [42.0, 84.0, 14.0],
                    com_offset: [0.0, 0.0, -10.0],
                    wheels: buggy_wheels(),
                    tuning: VehicleTuning::default(),
                    position: [0.0, 0.0, 60.0],
                    rotation: [0.0, 0.0, (yaw * 0.5).sin(), (yaw * 0.5).cos()],
                },
            )
            .unwrap();
            let mut at = [0.0, 0.0, 60.0];
            let place = |w: &mut PhysWorld, at: [f32; 3]| {
                let (v, f) = box_mesh(at);
                assert!(w.add_query_trimesh(BOX, &v, &f));
                assert!(w.set_vehicle_own_refs(9, [BOX]));
                w.update_queries();
            };
            if boxed {
                place(&mut w, at);
            }
            for _ in 0..300 {
                w.step();
                let pos = w.vehicle_state(9).unwrap().pos;
                if boxed && (0..3).map(|i| (pos[i] - at[i]).powi(2)).sum::<f32>() > 16.0 {
                    at = pos;
                    place(&mut w, at);
                }
            }
            let end = w.vehicle_state(9).unwrap();
            if boxed {
                let past_it = Filter::excluding(Key::Ref(9));
                let hit = w.queries().ray([end.pos[0], end.pos[1], end.pos[2] + 300.0], [0.0, 0.0, -1.0], 600.0, &past_it);
                assert!(matches!(hit.map(|h| h.owner), Some(Owner::Ref { form_id: BOX, .. })), "VATS still finds the box");
            }
            end
        };
        let (bare, boxed) = (run(false), run(true));
        for i in 0..3 {
            assert!((boxed.pos[i] - bare.pos[i]).abs() < 1.0, "the box moved it: {:?}, bare {:?}", boxed.pos, bare.pos);
        }
        for i in 0..4 {
            assert!((boxed.rot[i] - bare.rot[i]).abs() < 0.01, "the box turned it: {:?}, bare {:?}", boxed.rot, bare.rot);
        }
    }

    #[test]
    fn bike_stays_upright_with_lean_gyro() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 2;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Bike,
                mass: 240.0,
                half_extents: [18.0, 65.0, 24.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: vec![
                    WheelSpec {
                        mount: [0.0, 52.0, -14.0],
                        radius: 20.0,
                        travel: 18.0,
                        stiffness: 12_000.0,
                        damping: 1_800.0,
                        steerable: true,
                        driven: false,
                        max_steer_rad: 0.5,
                        grip: 1.8,
                    },
                    WheelSpec {
                        mount: [0.0, -52.0, -14.0],
                        radius: 20.0,
                        travel: 18.0,
                        stiffness: 12_000.0,
                        damping: 1_800.0,
                        steerable: false,
                        driven: true,
                        max_steer_rad: 0.0,
                        grip: 1.8,
                    },
                ],
                tuning: VehicleTuning {
                    engine_force: 5_500.0,
                    brake_force: 8_000.0,
                    ..Default::default()
                },
                position: [0.0, 0.0, 48.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn bike");

        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.7, steer: 0.3, ..Default::default() });
        for _ in 0..120 {
            w.step();
        }
        let st = w.vehicle_state(vid).expect("bike state");
        let q = Rotation::from_xyzw(st.rot[0], st.rot[1], st.rot[2], st.rot[3]);
        let up = q * Vector::new(0.0, 0.0, 1.0);
        assert!(up.z > 0.75, "bike should stay upright while banking, up.z={}", up.z);
        assert!(st.pos[1] > 40.0, "bike should advance forward, y={}", st.pos[1]);
    }

    #[test]
    fn hover_boat_floats_at_water_equilibrium_and_thrusts() {
        let mut w = PhysWorld::new(PhysParams::default());
        w.set_water(crate::water::WaterArea::Interior, Some(100.0));
        let vid = VEHICLE_PHYS_ID_BASE + 3;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::HoverBoat,
                mass: 650.0,
                half_extents: [60.0, 110.0, 24.0],
                com_offset: [0.0, 0.0, -6.0],
                wheels: vec![],
                tuning: VehicleTuning {
                    engine_force: 8_000.0,
                    hover_height: 26.0,
                    buoyancy_strength: 1.8,
                    ..Default::default()
                },
                position: [0.0, 0.0, 130.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn boat");

        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.8, ..Default::default() });
        for _ in 0..150 {
            w.step();
        }
        let st = w.vehicle_state(vid).expect("boat state");
        assert!(st.pos[2] > 95.0 && st.pos[2] < 185.0, "hover-boat should float near water z=100, got {}", st.pos[2]);
        assert!(st.pos[1] > 60.0, "hover-boat should thrust forward, y={}", st.pos[1]);
    }

    #[test]
    fn vtol_aircraft_climbs_and_hovers() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 4;
        let mass = 1200.0;
        let g_mps2 = w.params.gravity / w.params.units_per_metre;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::VtolAircraft,
                mass,
                half_extents: [80.0, 120.0, 40.0],
                com_offset: [0.0, 0.0, 0.0],
                wheels: vec![],
                tuning: VehicleTuning {
                    vtol_lift_force: mass * g_mps2 * 2.0,
                    vtol_torque: mass * 4.0,
                    engine_force: 10_000.0,
                    ..Default::default()
                },
                position: [0.0, 0.0, 60.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn vtol");

        w.set_vehicle_controls(vid, VehicleControls { lift: 1.0, ..Default::default() });
        w.set_vehicle_power_limit(vid, 0.0);
        w.step();
        assert!(w.vehicle_state(vid).unwrap().linear_vel[2] < 0.0);
        w.set_vehicle_power_limit(vid, 1.0);
        w.set_vehicle_controls(vid, VehicleControls { lift: 0.8, throttle: 0.4, ..Default::default() });
        for _ in 0..90 {
            w.step();
        }
        let st = w.vehicle_state(vid).expect("vtol state");
        assert!(st.pos[2] > 180.0, "vtol should climb with positive lift, z={}", st.pos[2]);
        assert!(st.altitude > 100.0, "vtol altitude should reflect climb, alt={}", st.altitude);
    }

    #[test]
    fn apply_force_torque_and_impact_collection_work() {
        let mut w = flat_ground_world();
        // Place a solid wall at y = 160.
        let wall = static_box([300.0, 20.0, 200.0], layers::STATIC);
        w.add_ref(
            &RefPose {
                form_id: 99,
                position: [0.0, 160.0, 100.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[wall],
        );
        w.update_queries();

        let vid = VEHICLE_PHYS_ID_BASE + 5;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 800.0,
                half_extents: [45.0, 60.0, 24.0],
                com_offset: [0.0, 0.0, 0.0],
                wheels: vec![],
                tuning: VehicleTuning {
                    impact_threshold: 50.0,
                    ..Default::default()
                },
                position: [0.0, 0.0, 40.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn");

        // Push into the wall with apply_vehicle_force & apply_vehicle_torque.
        let mut saw_wall_hit = false;
        for _ in 0..90 {
            w.apply_vehicle_force(vid, [0.0, 40_000.0, 0.0], [0.0, 0.0, 0.0]).unwrap();
            w.apply_vehicle_torque(vid, [0.0, 0.0, 500.0]).unwrap();
            w.step();
            for imp in w.drain_vehicle_impacts() {
                if imp.vehicle_id == vid && imp.hit_ref == Some(99) && imp.impulse >= 50.0 {
                    saw_wall_hit = true;
                }
            }
        }
        assert!(saw_wall_hit, "vehicle colliding with wall ref 99 should emit VehicleImpact");
        assert!(w.remove_vehicle(vid));
        assert!(w.vehicle_state(vid).is_none());
    }

    #[test]
    fn wheeled_vehicle_accelerates_smoothly_with_character_in_seat() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 6;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn buggy");

        let mut ch = w.add_character(0x14, crate::CharacterParams::default(), [0.0, 0.0, 50.0]);
        w.set_vehicle_occupants(vid, [0x14]);
        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, ..Default::default() });
        for _ in 0..120 {
            if let Some(st) = w.vehicle_state(vid) {
                // Place kinematic character capsule directly inside the chassis seat every substep.
                w.place_character(&mut ch, st.pos);
            }
            w.step();
        }
        let st = w.vehicle_state(vid).expect("driving state with occupant");
        assert!(st.pos[1] > 150.0, "occupant capsule must not impede forward drive, y={}", st.pos[1]);
        assert!(st.speed_kmh > 15.0, "speed_kmh should exceed 15 with occupant seated, got {}", st.speed_kmh);
        assert!(st.pos[2] > 15.0 && st.pos[2] < 80.0, "occupant capsule must not catapult vehicle, z={}", st.pos[2]);
    }

    #[test]
    fn huge_finite_quat_and_force_torque_rescale_without_overflow() {
        let q = sanitize_quat([1e20, 0.0, 0.0, 0.0]).expect("huge finite quat must normalize");
        let len = (q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w).sqrt();
        assert!((len - 1.0).abs() < 1e-5, "expected unit quat, got {q:?}");
        assert!((q.x - 1.0).abs() < 1e-5, "expected [1,0,0,0], got {q:?}");

        let f = clamp_vec3(Vector::new(1e20, 0.0, 0.0), MAX_VEHICLE_FORCE_N);
        assert!(f.is_finite());
        assert!((f.x - MAX_VEHICLE_FORCE_N).abs() < 1.0, "got {f:?}");

        let t = clamp_vec3(Vector::new(1e20, 0.0, 0.0), MAX_VEHICLE_TORQUE_NM);
        assert!(t.is_finite());
        assert!((t.x - MAX_VEHICLE_TORQUE_NM).abs() < 1.0, "got {t:?}");
    }

    fn trailer_wheels() -> Vec<WheelSpec> {
        let mk = |x: f32, y: f32| WheelSpec {
            mount: [x, y, -16.0],
            radius: 20.0,
            travel: 20.0,
            stiffness: 18_000.0,
            damping: 2_600.0,
            steerable: false,
            driven: false,
            max_steer_rad: 0.0,
            grip: 1.5,
        };
        vec![mk(-42.0, -18.0), mk(42.0, -18.0)]
    }

    const CAR: u32 = VEHICLE_PHYS_ID_BASE + 30;
    const TRAILER: u32 = VEHICLE_PHYS_ID_BASE + 31;

    /// A car whose tyres have `grip` on a slope of `deg` that falls towards +X, its nose
    /// `heading` degrees from +Y, on its wheels; with a trailer hitched on or not.
    fn on_a_slope(deg: f32, heading: f32, grip: f32, trailer: bool) -> PhysWorld {
        let mut w = PhysWorld::new(PhysParams::default());
        let (sin, cos) = deg.to_radians().sin_cos();
        let (normal, down) = (Vector::new(sin, 0.0, cos), Vector::new(cos, 0.0, -sin));
        let centre = normal * -20.0;
        let rotation = [down.x, 0.0, normal.x, 0.0, 1.0, 0.0, down.z, 0.0, normal.z];
        w.add_ref(&RefPose { form_id: 1, position: [centre.x, centre.y, centre.z], rotation, scale: 1.0 }, &[static_box([5000.0, 5000.0, 20.0], layers::GROUND)]);
        w.update_queries();
        let rot = Rotation::from_axis_angle(Vector::Y, deg.to_radians()) * Rotation::from_axis_angle(Vector::Z, heading.to_radians());
        let mut add = |id, mass, half_extents, wheels: Vec<WheelSpec>, at: Vector| {
            let p = rot * at;
            let wheels = wheels.into_iter().map(|x| WheelSpec { grip, ..x }).collect();
            w.add_vehicle(id, VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled, mass, half_extents, com_offset: [0.0, 0.0, -8.0], wheels, tuning: VehicleTuning::default(),
                position: [p.x, p.y, p.z], rotation: [rot.x, rot.y, rot.z, rot.w],
            }).unwrap();
        };
        add(CAR, 1100.0, [52.0, 96.0, 28.0], buggy_wheels(), Vector::new(0.0, 0.0, 58.0));
        if trailer {
            add(TRAILER, 420.0, [46.0, 72.0, 22.0], trailer_wheels(), Vector::new(0.0, -200.0, 50.0));
            w.add_vehicle_joint(1, VehicleJointSpec {
                kind: VehicleJointKind::Hitch, vehicle_a: CAR, target: VehicleJointTarget::Vehicle(TRAILER),
                anchor_a: [0.0, -104.0, -4.0], anchor_b: [0.0, 96.0, -2.0], rest_length: 0.0, break_force: 0.0, winch_speed: 0.0,
            }).unwrap();
        }
        w
    }

    fn steps(w: &mut PhysWorld, seconds: f32) {
        for _ in 0..(seconds / w.params.dt).round() as u32 {
            w.step();
        }
    }

    /// How far (game units) and by how much (degrees) a vehicle moved from `a` to `b`.
    fn moved(a: &VehicleTelemetry, b: &VehicleTelemetry) -> (f32, f32) {
        let d = Vector::from(b.pos) - Vector::from(a.pos);
        let q = |t: &VehicleTelemetry| Rotation::from_xyzw(t.rot[0], t.rot[1], t.rot[2], t.rot[3]);
        (d.length(), (q(a).inverse() * q(b)).to_scaled_axis().length().to_degrees())
    }

    const PARKED: VehicleControls = VehicleControls { throttle: 0.0, steer: 0.0, brake: 0.0, handbrake: true, pitch: 0.0, roll: 0.0, lift: 0.0 };
    const COASTING: VehicleControls = VehicleControls { handbrake: false, ..PARKED };

    /// #11352: a car that stands on a slope its tyres hold stands for a minute, with the
    /// handbrake or only without throttle, across the slope or along it, trailer or none.
    #[test]
    fn a_standing_car_stays_on_a_slope() {
        for deg in [0.0, 8.0, 20.0] {
            for heading in [0.0, 35.0, 90.0, 180.0] {
                for controls in [PARKED, COASTING, VehicleControls { steer: 1.0, ..PARKED }] {
                    for trailer in [false, true] {
                        let mut w = on_a_slope(deg, heading, 1.6, trailer);
                        w.set_vehicle_controls(CAR, PARKED);
                        steps(&mut w, 3.0);
                        w.set_vehicle_controls(CAR, controls);
                        steps(&mut w, 1.0);
                        let ids = if trailer { vec![CAR, TRAILER] } else { vec![CAR] };
                        let before: Vec<_> = ids.iter().map(|&id| w.vehicle_state(id).unwrap()).collect();
                        steps(&mut w, 60.0);
                        for (id, before) in ids.into_iter().zip(before) {
                            assert!(before.wheels.iter().all(|x| x.grounded), "on its wheels");
                            let (units, degrees) = moved(&before, &w.vehicle_state(id).unwrap());
                            assert!(units < 1.0 && degrees < 1.0, "slope {deg}, heading {heading}, handbrake {}, steer {}, trailer {trailer}, {id:x}: {units} units, {degrees} degrees", controls.handbrake, controls.steer);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_car_slides_where_the_slope_is_too_steep_for_its_tyres() {
        // Grip 0.4 holds up to 21.8 degrees.
        for (deg, slides) in [(18.0, false), (26.0, true)] {
            for heading in [0.0, 90.0] {
                let mut w = on_a_slope(deg, heading, 0.4, false);
                w.set_vehicle_controls(CAR, PARKED);
                steps(&mut w, 1.0);
                let before = w.vehicle_state(CAR).unwrap();
                steps(&mut w, 4.0);
                let after = w.vehicle_state(CAR).unwrap();
                let (units, _) = moved(&before, &after);
                assert_eq!(units > 100.0, slides, "slope {deg}, heading {heading}: {units} units");
                assert!(!slides || after.pos[2] < before.pos[2], "down the slope");
            }
        }
    }

    /// #11352: so does a light, narrow car, which rocked from side to side at every step and so
    /// was never slow enough to stand, and a light trailer behind it.
    #[test]
    fn a_light_narrow_car_comes_to_rest_too() {
        let (light, cart) = (CAR + 5, CAR + 6);
        for deg in [0.0f32, 0.3, 8.0, 20.0] {
            for heading in [0.0f32, 60.0, 90.0] {
                for (controls, trailer) in [(PARKED, false), (COASTING, false), (PARKED, true), (COASTING, true)] {
                    let mut w = on_a_slope(deg, 0.0, 1.6, false);
                    let rot = Rotation::from_axis_angle(Vector::Y, deg.to_radians()) * Rotation::from_axis_angle(Vector::Z, heading.to_radians());
                    let beside = Rotation::from_axis_angle(Vector::Y, deg.to_radians()) * Vector::new(600.0, 0.0, 60.0);
                    let wheel = |x: f32, y: f32, steerable: bool| WheelSpec {
                        mount: [x, y, -18.0], radius: 22.0, travel: 26.0, stiffness: 38_000.0, damping: 4_200.0, steerable, driven: true, max_steer_rad: 0.55, grip: 2.2,
                    };
                    let mut add = |id, mass, wheels: Vec<WheelSpec>, back: f32| {
                        let p = beside + rot * Vector::new(0.0, -back, 0.0);
                        w.add_vehicle(id, VehicleSpawnSpec {
                            drive_kind: DriveKind::Wheeled, mass, half_extents: [42.0, 84.0, 14.0], com_offset: [0.0, 0.0, -10.0], wheels,
                            tuning: VehicleTuning { anti_roll: 5_200.0, ..VehicleTuning::default() },
                            position: [p.x, p.y, p.z], rotation: [rot.x, rot.y, rot.z, rot.w],
                        }).unwrap();
                    };
                    add(light, 920.0, vec![wheel(-46.0, 72.0, true), wheel(46.0, 72.0, true), wheel(-46.0, -68.0, false), wheel(46.0, -68.0, false)], 0.0);
                    let mut ids = vec![light];
                    if trailer {
                        add(cart, 420.0, vec![wheel(-46.0, -10.0, false), wheel(46.0, -10.0, false)], 200.0);
                        ids.push(cart);
                        w.add_vehicle_joint(1, VehicleJointSpec {
                            kind: VehicleJointKind::Hitch, vehicle_a: light, target: VehicleJointTarget::Vehicle(cart),
                            anchor_a: [0.0, -104.0, -4.0], anchor_b: [0.0, 96.0, -2.0], rest_length: 0.0, break_force: 0.0, winch_speed: 0.0,
                        }).unwrap();
                    }
                    w.set_vehicle_controls(light, PARKED);
                    steps(&mut w, 3.0);
                    w.set_vehicle_controls(light, controls);
                    steps(&mut w, 1.0);
                    let before: Vec<_> = ids.iter().map(|&id| w.vehicle_state(id).unwrap()).collect();
                    steps(&mut w, 60.0);
                    for (id, before) in ids.into_iter().zip(before) {
                        let (units, degrees) = moved(&before, &w.vehicle_state(id).unwrap());
                        assert!(units < 1.0 && degrees < 1.0, "slope {deg}, heading {heading}, handbrake {}, trailer {trailer}, {id:x}: {units} units, {degrees} degrees", controls.handbrake);
                    }
                }
            }
        }
    }

    /// What moved a standing car before still does: a mod's push, a hit, its own engine.
    #[test]
    fn a_standing_car_wakes_when_pushed_hit_or_driven() {
        let still = |controls| {
            let mut w = on_a_slope(8.0, 0.0, 1.6, false);
            w.set_vehicle_controls(CAR, controls);
            steps(&mut w, 3.0);
            let at = w.vehicle_state(CAR).unwrap();
            (w, at)
        };
        let went = |w: &PhysWorld, at: &VehicleTelemetry| moved(at, &w.vehicle_state(CAR).unwrap()).0;
        // Along the car, less than its tyres could hold: it rolls, but not with the handbrake on.
        for (controls, rolls) in [(COASTING, true), (PARKED, false)] {
            let (mut w, at) = still(controls);
            for _ in 0..120 {
                w.apply_vehicle_force(CAR, [0.0, 3000.0, 0.0], [0.0; 3]).unwrap();
                w.step();
            }
            assert_eq!(went(&w, &at) > 50.0, rolls, "pushed, handbrake {}: {}", controls.handbrake, went(&w, &at));
        }
        for controls in [COASTING, PARKED] {
            let (mut w, at) = still(controls);
            let body = w.vehicles[&CAR].body;
            w.w.bodies.get_mut(body).unwrap().apply_impulse(Vector::new(0.0, 1100.0 * 4.0, 0.0), true);
            steps(&mut w, 2.0);
            assert!(went(&w, &at) > 20.0, "hit, handbrake {}: {}", controls.handbrake, went(&w, &at));
            // And it stands again.
            w.set_vehicle_controls(CAR, PARKED);
            steps(&mut w, 4.0);
            let at = w.vehicle_state(CAR).unwrap();
            steps(&mut w, 20.0);
            assert!(went(&w, &at) < 1.0);
        }
        let (mut w, at) = still(PARKED);
        w.set_vehicle_controls(CAR, VehicleControls { throttle: 0.3, ..COASTING });
        steps(&mut w, 2.0);
        assert!(went(&w, &at) > 100.0, "driven: {}", went(&w, &at));
    }

    /// A standing trailer comes along as easily as before when the car drives off, or a winch
    /// reels it in; what was not set going by either stays.
    #[test]
    fn a_standing_trailer_wakes_when_towed() {
        let mut w = on_a_slope(8.0, 0.0, 1.6, true);
        w.set_vehicle_controls(CAR, PARKED);
        steps(&mut w, 3.0);
        let at = w.vehicle_state(TRAILER).unwrap();
        assert!(!w.is_pulled(TRAILER));
        w.set_vehicle_controls(CAR, VehicleControls { throttle: 0.15, ..COASTING });
        assert!(w.is_pulled(TRAILER) && !w.is_pulled(CAR));
        steps(&mut w, 3.0);
        let (units, _) = moved(&at, &w.vehicle_state(TRAILER).unwrap());
        assert!(units > 100.0, "towed: {units}");

        let mut w = on_a_slope(0.0, 0.0, 1.6, true);
        // The same trailer again, farther back and on no hitch.
        let spec = VehicleSpawnSpec { position: [0.0, -300.0, 50.0], ..w.vehicles[&TRAILER].spec.clone() };
        w.add_vehicle(TRAILER, spec).unwrap();
        w.add_vehicle_joint(2, VehicleJointSpec {
            kind: VehicleJointKind::Winch, vehicle_a: CAR, target: VehicleJointTarget::Vehicle(TRAILER),
            anchor_a: [0.0, -100.0, -4.0], anchor_b: [0.0, 74.0, -4.0], rest_length: 130.0, break_force: 0.0, winch_speed: 20.0,
        }).unwrap();
        w.set_vehicle_controls(CAR, PARKED);
        steps(&mut w, 3.0);
        let (car, trailer) = (w.vehicle_state(CAR).unwrap(), w.vehicle_state(TRAILER).unwrap());
        w.set_vehicle_winch_length(2, 50.0).unwrap();
        assert!(w.is_pulled(TRAILER) && !w.is_pulled(CAR));
        steps(&mut w, 6.0);
        let (units, _) = moved(&trailer, &w.vehicle_state(TRAILER).unwrap());
        assert!(units > 30.0, "reeled in: {units}");
        assert!(moved(&car, &w.vehicle_state(CAR).unwrap()).0 < 1.0, "the car that reels stands");
        assert!(!w.is_pulled(TRAILER), "the winch is done");
    }

    #[test]
    fn ai_wheeled_vehicle_navigates_multi_waypoint_route_and_completes() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 10;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn buggy");

        for _ in 0..60 {
            w.step();
        }
        w.set_vehicle_ai_drive(
            vid,
            VehicleAiDrive {
                waypoints: vec![[0.0, 350.0, 40.0], [220.0, 650.0, 40.0]],
                max_speed_kmh: 35.0,
                loop_route: false,
                arrival_radius: 90.0,
                cruise_altitude: None,
                current_waypoint: 0,
                completed: false,
            },
        )
        .expect("set ai drive");

        let mut arrivals = Vec::new();
        for _ in 0..720 {
            w.step();
            arrivals.extend(w.drain_vehicle_ai_arrivals());
            if arrivals.iter().any(|a| a.completed) {
                break;
            }
        }
        assert!(
            arrivals.iter().any(|a| a.vehicle_id == vid && a.waypoint_index == 0 && !a.completed),
            "expected waypoint 0 arrival, got {arrivals:?}"
        );
        assert!(
            arrivals.iter().any(|a| a.vehicle_id == vid && a.waypoint_index == 1 && a.completed),
            "expected final waypoint 1 completion, got {arrivals:?}"
        );
        // After completion, vehicle should brake to a near-stop.
        for _ in 0..120 {
            w.step();
        }
        let st = w.vehicle_state(vid).expect("state");
        assert!(st.speed_kmh < 5.0, "AI vehicle should brake on final arrival, speed={}", st.speed_kmh);
    }

    #[test]
    fn ai_wheeled_vehicle_looping_route_wraps_cleanly() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 11;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn buggy");
        for _ in 0..45 {
            w.step();
        }
        w.set_vehicle_ai_drive(
            vid,
            VehicleAiDrive {
                waypoints: vec![[0.0, 220.0, 40.0], [180.0, 320.0, 40.0]],
                max_speed_kmh: 40.0,
                loop_route: true,
                arrival_radius: 100.0,
                cruise_altitude: None,
                current_waypoint: 0,
                completed: false,
            },
        )
        .expect("set looping ai drive");

        let mut arrivals = Vec::new();
        for _ in 0..900 {
            w.step();
            arrivals.extend(w.drain_vehicle_ai_arrivals());
            if arrivals.len() >= 3 {
                break;
            }
        }
        assert!(arrivals.len() >= 2, "expected multiple looping arrivals, got {arrivals:?}");
        assert!(
            arrivals.iter().all(|a| !a.completed),
            "looping route must never emit completed=true: {arrivals:?}"
        );
        assert_eq!(arrivals[0].waypoint_index, 0);
        assert_eq!(arrivals[1].waypoint_index, 1);
    }

    #[test]
    fn ai_vtol_aircraft_climbs_and_flies_to_aerial_waypoint() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 12;
        let mass = 600.0;
        let g_mps2 = w.params.gravity / w.params.units_per_metre;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::VtolAircraft,
                mass,
                half_extents: [60.0, 80.0, 30.0],
                com_offset: [0.0, 0.0, 0.0],
                wheels: vec![],
                tuning: VehicleTuning {
                    vtol_lift_force: mass * g_mps2 * 2.0,
                    vtol_torque: mass * 4.0,
                    engine_force: 9_000.0,
                    ..Default::default()
                },
                position: [0.0, 0.0, 60.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn vtol");

        w.set_vehicle_ai_drive(
            vid,
            VehicleAiDrive {
                waypoints: vec![[120.0, 360.0, 280.0]],
                max_speed_kmh: 45.0,
                loop_route: false,
                arrival_radius: 100.0,
                cruise_altitude: Some(280.0),
                current_waypoint: 0,
                completed: false,
            },
        )
        .expect("set vtol ai drive");

        let mut completed = false;
        for _ in 0..720 {
            w.step();
            for ev in w.drain_vehicle_ai_arrivals() {
                if ev.vehicle_id == vid && ev.completed {
                    completed = true;
                }
            }
            if completed {
                break;
            }
        }
        let st = w.vehicle_state(vid).expect("vtol state");
        assert!(completed, "VTOL should arrive at aerial waypoint, final pos={:?}", st.pos);
        assert!(st.pos[2] > 200.0, "VTOL should climb to aerial waypoint z~280, got {}", st.pos[2]);
    }

    #[test]
    fn hitched_trailer_follows_ai_tractor_smoothly() {
        let mut w = flat_ground_world();
        let tractor = VEHICLE_PHYS_ID_BASE + 13;
        let trailer = VEHICLE_PHYS_ID_BASE + 14;
        w.add_vehicle(
            tractor,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 1100.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning {
                    engine_force: 18_000.0,
                    ..Default::default()
                },
                position: [0.0, 220.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn tractor");
        w.add_vehicle(
            trailer,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 420.0,
                half_extents: [46.0, 72.0, 22.0],
                com_offset: [0.0, -6.0, -6.0],
                wheels: trailer_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 20.0, 48.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn trailer");

        w.add_vehicle_joint(
            1,
            VehicleJointSpec {
                kind: VehicleJointKind::Hitch,
                vehicle_a: tractor,
                target: VehicleJointTarget::Vehicle(trailer),
                anchor_a: [0.0, -104.0, -4.0],
                anchor_b: [0.0, 96.0, -2.0],
                rest_length: 0.0,
                break_force: 0.0,
                winch_speed: 0.0,
            },
        )
        .expect("attach hitch");

        w.set_vehicle_ai_drive(
            tractor,
            VehicleAiDrive {
                waypoints: vec![[0.0, 820.0, 40.0]],
                max_speed_kmh: 32.0,
                loop_route: false,
                arrival_radius: 90.0,
                cruise_altitude: None,
                current_waypoint: 0,
                completed: false,
            },
        )
        .expect("set tractor ai drive");

        for _ in 0..360 {
            w.step();
        }
        let st_t = w.vehicle_state(tractor).expect("tractor");
        let st_tr = w.vehicle_state(trailer).expect("trailer");
        assert!(st_t.pos[1] > 420.0, "tractor should drive forward, y={}", st_t.pos[1]);
        assert!(st_tr.pos[1] > 220.0, "hitched trailer should follow tractor, y={}", st_tr.pos[1]);
        let sep = (st_t.pos[1] - st_tr.pos[1]).abs();
        assert!(sep > 140.0 && sep < 260.0, "hitch separation should remain stable (~200u), got {sep}");
        assert!(w.drain_vehicle_joints_broken().is_empty());
    }

    #[test]
    fn winch_reels_towed_dynamic_body_toward_tractor() {
        let mut w = flat_ground_world();
        let tractor = VEHICLE_PHYS_ID_BASE + 15;
        let towed = VEHICLE_PHYS_ID_BASE + 16;
        w.add_vehicle(
            tractor,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 1500.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 400.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn tractor");
        w.add_vehicle(
            towed,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 350.0,
                half_extents: [42.0, 64.0, 22.0],
                com_offset: [0.0, 0.0, -6.0],
                wheels: trailer_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 48.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn towed");

        // Hold tractor with handbrake while reeling the towed body in from 400u -> 160u.
        w.set_vehicle_controls(tractor, VehicleControls { handbrake: true, brake: 1.0, ..Default::default() });
        w.add_vehicle_joint(
            2,
            VehicleJointSpec {
                kind: VehicleJointKind::Winch,
                vehicle_a: tractor,
                target: VehicleJointTarget::Vehicle(towed),
                anchor_a: [0.0, -96.0, 0.0],
                anchor_b: [0.0, 64.0, 0.0],
                rest_length: 250.0,
                break_force: 0.0,
                winch_speed: 120.0,
            },
        )
        .expect("attach winch");
        w.set_vehicle_winch_length(2, 60.0).expect("reel winch in");

        let start_dist = (w.vehicle_state(tractor).unwrap().pos[1] - w.vehicle_state(towed).unwrap().pos[1]).abs();
        for _ in 0..240 {
            w.step();
        }
        let end_dist = (w.vehicle_state(tractor).unwrap().pos[1] - w.vehicle_state(towed).unwrap().pos[1]).abs();
        assert!(
            end_dist < start_dist - 100.0,
            "winch should reel towed body closer: start={start_dist}, end={end_dist}"
        );
    }

    #[test]
    fn joint_snaps_when_break_force_exceeded_and_emits_event() {
        let mut w = flat_ground_world();
        let a = VEHICLE_PHYS_ID_BASE + 17;
        let b = VEHICLE_PHYS_ID_BASE + 18;
        w.add_vehicle(
            a,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 300.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn a");
        w.add_vehicle(
            b,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn b");

        // Attach taut tow-chain with low break_force so immediate stretch snaps it cleanly.
        w.add_vehicle_joint(
            99,
            VehicleJointSpec {
                kind: VehicleJointKind::TowChain,
                vehicle_a: a,
                target: VehicleJointTarget::Vehicle(b),
                anchor_a: [0.0, -96.0, 0.0],
                anchor_b: [0.0, 96.0, 0.0],
                rest_length: 20.0,
                break_force: 500.0,
                winch_speed: 0.0,
            },
        )
        .expect("attach tow-chain");

        let mut broken = Vec::new();
        for _ in 0..10 {
            w.step();
            broken.extend(w.drain_vehicle_joints_broken());
        }
        assert!(
            broken.iter().any(|ev| ev.joint_id == 99
                && ev.vehicle_a == a
                && ev.reason == VehicleJointBreakReason::Overstressed),
            "expected Overstressed break event, got {broken:?}"
        );
        assert!(!w.remove_vehicle_joint(99), "snapped joint should already be removed");
    }

    #[test]
    fn despawning_coupled_vehicle_cleans_up_joint_without_dangling_handles() {
        let mut w = flat_ground_world();
        let a = VEHICLE_PHYS_ID_BASE + 19;
        let b = VEHICLE_PHYS_ID_BASE + 20;
        w.add_vehicle(
            a,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 200.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn a");
        w.add_vehicle(
            b,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 500.0,
                half_extents: [46.0, 72.0, 22.0],
                com_offset: [0.0, 0.0, -6.0],
                wheels: trailer_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn b");

        w.add_vehicle_joint(
            77,
            VehicleJointSpec {
                kind: VehicleJointKind::Hitch,
                vehicle_a: a,
                target: VehicleJointTarget::Vehicle(b),
                anchor_a: [0.0, -100.0, 0.0],
                anchor_b: [0.0, 100.0, 0.0],
                rest_length: 0.0,
                break_force: 0.0,
                winch_speed: 0.0,
            },
        )
        .expect("attach hitch");
        assert_eq!(w.stats().joints, 1);

        assert!(w.remove_vehicle(b));
        assert_eq!(w.stats().joints, 0, "Rapier joint must be removed when coupled vehicle despawns");
        let broken = w.drain_vehicle_joints_broken();
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].joint_id, 77);
        assert_eq!(broken[0].reason, VehicleJointBreakReason::EndpointRemoved);
        // Stepping after removal must stay clean with zero panics.
        for _ in 0..30 {
            w.step();
        }
        assert!(w.vehicle_state(a).is_some());
    }

    #[test]
    fn winch_with_zero_speed_snaps_rest_length_and_reels_immediately() {
        let mut w = flat_ground_world();
        let tractor = VEHICLE_PHYS_ID_BASE + 21;
        let towed = VEHICLE_PHYS_ID_BASE + 22;
        w.add_vehicle(
            tractor,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 1500.0,
                half_extents: [52.0, 96.0, 28.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 400.0, 50.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn tractor");
        w.add_vehicle(
            towed,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 350.0,
                half_extents: [42.0, 64.0, 22.0],
                com_offset: [0.0, 0.0, -6.0],
                wheels: trailer_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, 48.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn towed");

        w.set_vehicle_controls(tractor, VehicleControls { handbrake: true, brake: 1.0, ..Default::default() });
        w.add_vehicle_joint(
            200,
            VehicleJointSpec {
                kind: VehicleJointKind::Winch,
                vehicle_a: tractor,
                target: VehicleJointTarget::Vehicle(towed),
                anchor_a: [0.0, -96.0, 0.0],
                anchor_b: [0.0, 64.0, 0.0],
                rest_length: 250.0,
                break_force: 0.0,
                winch_speed: 0.0,
            },
        )
        .expect("attach zero-speed winch");
        w.set_vehicle_winch_length(200, 60.0).expect("set target length");
        let start_dist = (w.vehicle_state(tractor).unwrap().pos[1] - w.vehicle_state(towed).unwrap().pos[1]).abs();
        for _ in 0..180 {
            w.step();
        }
        let end_dist = (w.vehicle_state(tractor).unwrap().pos[1] - w.vehicle_state(towed).unwrap().pos[1]).abs();
        assert!(
            end_dist < start_dist - 100.0,
            "winch with winch_speed==0 should snap rest length and reel body closer: start={start_dist}, end={end_dist}"
        );
    }

    /// Synthetic calibrated 4-wheel road-car fixture (`1200 kg`, ~1.6 Hz ride, ζ ≈ 0.65).
    /// Static equilibrium height on flat `z = 0` ground is ~`61.2` game units.
    fn calibrated_wheeled_spec(mass: f32) -> (VehicleSpawnSpec, f32) {
        let g = 9.81_f32;
        let corner_m = mass * 0.25;
        let omega = std::f32::consts::TAU * 1.6;
        let stiffness = corner_m * omega * omega;
        let damping = 2.0 * 0.65 * corner_m * omega;
        let mount_z = -20.0;
        let radius = 24.0;
        let travel = 24.0;
        let eq_comp_u = (corner_m * g / stiffness) * 70.0;
        let eq_z = (-mount_z) + travel + radius - eq_comp_u;
        let mk = |x: f32, y: f32, steerable: bool| WheelSpec {
            mount: [x, y, mount_z],
            radius,
            travel,
            stiffness,
            damping,
            steerable,
            driven: true,
            max_steer_rad: if steerable { 0.50 } else { 0.0 },
            grip: 1.6,
        };
        let spec = VehicleSpawnSpec {
            drive_kind: DriveKind::Wheeled,
            mass,
            half_extents: [52.0, 96.0, 24.0],
            com_offset: [0.0, 0.0, -6.0],
            wheels: vec![
                mk(-56.0, 76.0, true),
                mk(56.0, 76.0, true),
                mk(-56.0, -76.0, false),
                mk(56.0, -76.0, false),
            ],
            tuning: VehicleTuning {
                engine_force: mass * 20.0,
                brake_force: mass * 18.5,
                max_speed_units: 2400.0,
                anti_roll: mass * 5.0,
                linear_drag: 0.12,
                angular_drag: 1.6,
                ..Default::default()
            },
            position: [0.0, 0.0, eq_z + 4.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        (spec, eq_z)
    }

    /// Synthetic calibrated light 4-wheel fixture (`180 kg`, ~3.2 Hz ride, ζ ≈ 0.70).
    fn calibrated_light_spec(mass: f32) -> (VehicleSpawnSpec, f32) {
        let g = 9.81_f32;
        let corner_m = mass * 0.25;
        let omega = std::f32::consts::TAU * 3.2;
        let stiffness = corner_m * omega * omega;
        let damping = 2.0 * 0.70 * corner_m * omega;
        let mount_z = -4.0;
        let radius = 12.0;
        let travel = 8.0;
        let eq_comp_u = (corner_m * g / stiffness) * 70.0;
        let eq_z = (-mount_z) + travel + radius - eq_comp_u;
        let mk = |x: f32, y: f32, steerable: bool| WheelSpec {
            mount: [x, y, mount_z],
            radius,
            travel,
            stiffness,
            damping,
            steerable,
            driven: true,
            max_steer_rad: if steerable { 0.52 } else { 0.0 },
            grip: 1.6,
        };
        let spec = VehicleSpawnSpec {
            drive_kind: DriveKind::Wheeled,
            mass,
            half_extents: [36.0, 48.0, 10.0],
            com_offset: [0.0, 0.0, -2.0],
            wheels: vec![
                mk(-42.0, 46.0, true),
                mk(42.0, 46.0, true),
                mk(-42.0, -46.0, false),
                mk(42.0, -46.0, false),
            ],
            tuning: VehicleTuning {
                engine_force: mass * 18.0,
                brake_force: mass * 22.0,
                max_speed_units: 2000.0,
                anti_roll: mass * 10.0,
                linear_drag: 0.12,
                angular_drag: 1.8,
                ..Default::default()
            },
            position: [0.0, 0.0, eq_z + 2.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        (spec, eq_z)
    }

    fn quat_up_z(rot: [f32; 4]) -> f32 {
        let q = Rotation::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
        (q * Vector::Z).z
    }

    fn quat_roll_rad(rot: [f32; 4]) -> f32 {
        let q = Rotation::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
        let right = q * Vector::X;
        (-right.z).clamp(-1.0, 1.0).asin()
    }

    fn fwd_speed_mps(st: &VehicleTelemetry, units_per_metre: f32) -> f32 {
        let q = Rotation::from_xyzw(st.rot[0], st.rot[1], st.rot[2], st.rot[3]);
        let fwd = q * Vector::Y;
        let lv = Vector::new(
            st.linear_vel[0] / units_per_metre,
            st.linear_vel[1] / units_per_metre,
            st.linear_vel[2] / units_per_metre,
        );
        lv.dot(fwd)
    }

    #[test]
    fn p01_static_equilibrium_calibrated_wheeled_and_light_vehicles() {
        for (label, (spec, _eq_z)) in [
            ("wheeled-1200", calibrated_wheeled_spec(1200.0)),
            ("light-180", calibrated_light_spec(180.0)),
        ] {
            let mut w = flat_ground_world();
            let k = w.k;
            let g_mps2 = w.params.gravity * k;
            let weight = spec.mass * g_mps2;
            let half_z = spec.half_extents[2];
            let wheel_specs = spec.wheels.clone();
            let vid = VEHICLE_PHYS_ID_BASE + 101;
            w.add_vehicle(vid, spec).expect("spawn calibrated vehicle");

            // Simulate 10 s at 60 Hz; evaluate the final 2 s.
            let mut vz_sq_sum = 0.0f32;
            let mut support_sum = 0.0f32;
            let mut samples = 0usize;
            for step in 0..600 {
                w.step();
                if step >= 480 {
                    let st = w.vehicle_state(vid).expect("state");
                    assert!(
                        st.wheels.iter().all(|wh| wh.grounded),
                        "{label}: all 4 wheels must be grounded at step {step}: {:?}",
                        st.wheels
                    );
                    assert!(
                        st.pos[2] - half_z > 2.0,
                        "{label}: chassis must not rest on floor, bottom z={}",
                        st.pos[2] - half_z
                    );
                    assert!(quat_up_z(st.rot) > 0.995, "{label}: expected level attitude");
                    let vz_mps = st.linear_vel[2] * k;
                    vz_sq_sum += vz_mps * vz_mps;
                    let total_spring_f: f32 = st
                        .wheels
                        .iter()
                        .zip(&wheel_specs)
                        .map(|(wh, ws)| ws.stiffness * (wh.travel * k))
                        .sum();
                    assert!(
                        st.wheels.iter().zip(&wheel_specs).all(|(wh, ws)| wh.travel < ws.travel * 0.98),
                        "{label}: suspension must not bottom out"
                    );
                    support_sum += total_spring_f;
                    samples += 1;
                }
            }
            let mean_support = support_sum / samples as f32;
            let support_err = (mean_support - weight).abs() / weight;
            assert!(
                support_err < 0.03,
                "{label}: mean support {mean_support:.1} N must be within 3% of weight {weight:.1} N (err={:.2}%)",
                support_err * 100.0
            );
            let vz_rms = (vz_sq_sum / samples as f32).sqrt();
            let last_st = w.vehicle_state(vid).expect("last state");
            assert!(
                vz_rms < 0.05,
                "{label}: vertical RMS velocity {vz_rms:.4} m/s must be < 0.05 (z={:.3}, vz={:.4}, travel={:.3}, support={mean_support:.1}/{weight:.1})",
                last_st.pos[2],
                last_st.linear_vel[2] * k,
                last_st.wheels[0].travel,
            );
        }
    }

    #[test]
    fn p02_anti_roll_bar_torque_opposes_lean_on_both_sides_and_skips_airborne() {
        let anti_roll = 6_000.0;
        let half_track = 0.80;
        let max_force = 12_000.0;

        // Left more compressed (leaning left) -> positive restoring torque about +Y.
        let t_left = anti_roll_axle_torque(0.15, 0.05, true, true, anti_roll, half_track, max_force);
        let expected_left = 2.0 * half_track * (0.10 * anti_roll);
        assert!(t_left > 0.0 && (t_left - expected_left).abs() < 1e-3, "got {t_left}");

        // Right more compressed (leaning right) -> negative restoring torque about +Y.
        let t_right = anti_roll_axle_torque(0.05, 0.15, true, true, anti_roll, half_track, max_force);
        assert!(t_right < 0.0 && (t_right + t_left).abs() < 1e-3, "got {t_right}");

        // Equal compression -> zero torque.
        assert_eq!(anti_roll_axle_torque(0.10, 0.10, true, true, anti_roll, half_track, max_force), 0.0);

        // Either or both wheels airborne -> zero torque (no artificial destabilizing bar force).
        assert_eq!(anti_roll_axle_torque(0.15, 0.0, false, true, anti_roll, half_track, max_force), 0.0);
        assert_eq!(anti_roll_axle_torque(0.15, 0.0, true, false, anti_roll, half_track, max_force), 0.0);
        assert_eq!(anti_roll_axle_torque(0.0, 0.0, false, false, anti_roll, half_track, max_force), 0.0);

        // Force clamp respected.
        let t_clamped = anti_roll_axle_torque(5.0, 0.0, true, true, anti_roll, half_track, max_force);
        assert!((t_clamped - 2.0 * half_track * max_force).abs() < 1e-3);

        // End-to-end check inside PhysWorld::step: left side down (-6 deg about +Y).
        let run_one_step = |ar: f32| {
            let mut w = flat_ground_world();
            let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
            let q = Rotation::from_axis_angle(Vector::Y, -6.0_f32.to_radians());
            spec.position = [0.0, 0.0, eq_z];
            spec.rotation = [q.x, q.y, q.z, q.w];
            spec.tuning.anti_roll = ar;
            let vid = VEHICLE_PHYS_ID_BASE + 102;
            w.add_vehicle(vid, spec).unwrap();
            w.step();
            w.vehicle_state(vid).unwrap().angular_vel[1]
        };
        let wy_no_bar = run_one_step(0.0);
        let wy_with_bar = run_one_step(8_000.0);
        assert!(
            wy_with_bar > wy_no_bar + 1e-3,
            "anti-roll bar must reinforce restoring +Y roll torque when left side is low: with={wy_with_bar}, without={wy_no_bar}"
        );
    }

    #[test]
    fn p03_suspension_drop_settles_smoothly_without_bounce() {
        let mut w = flat_ground_world();
        let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
        let drop_z = eq_z + 14.0; // 0.20 m above rest height
        spec.position = [0.0, 0.0, drop_z];
        let vid = VEHICLE_PHYS_ID_BASE + 103;
        w.add_vehicle(vid, spec).unwrap();

        let mut max_z_after_contact = f32::NEG_INFINITY;
        let mut contacted = false;
        for _ in 0..180 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            if st.wheels.iter().any(|wh| wh.grounded) {
                contacted = true;
            }
            if contacted {
                max_z_after_contact = max_z_after_contact.max(st.pos[2]);
            }
        }
        let st = w.vehicle_state(vid).unwrap();
        assert!(contacted, "vehicle must contact ground");
        assert!(st.wheels.iter().all(|wh| wh.grounded), "all 4 wheels should be grounded after 3 s");
        assert!(
            max_z_after_contact < drop_z + 1.0,
            "must not bounce above drop height: max_z={max_z_after_contact:.2}, drop_z={drop_z:.2}"
        );
        assert!((st.pos[2] - eq_z).abs() < 2.0, "resting z={:.2} vs eq_z={eq_z:.2}", st.pos[2]);
        assert!(
            (st.linear_vel[2] * w.k).abs() < 0.05,
            "expected settled vertical velocity, got {:.4} m/s (z={:.3} vs eq_z={eq_z:.3}, travel={:.3})",
            st.linear_vel[2] * w.k,
            st.pos[2],
            st.wheels[0].travel,
        );
    }

    #[test]
    fn p04_initial_roll_disturbance_decays() {
        let mut w = flat_ground_world();
        let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
        let init_roll = 5.0_f32.to_radians();
        let q = Rotation::from_axis_angle(Vector::Y, init_roll);
        spec.position = [0.0, 0.0, eq_z + 2.0];
        spec.rotation = [q.x, q.y, q.z, q.w];
        let vid = VEHICLE_PHYS_ID_BASE + 104;
        w.add_vehicle(vid, spec).unwrap();

        let mut late_peak = 0.0f32;
        for step in 0..240 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            let roll = quat_roll_rad(st.rot).abs();
            if step >= 90 {
                late_peak = late_peak.max(roll);
            }
        }
        let final_roll = quat_roll_rad(w.vehicle_state(vid).unwrap().rot).abs();
        assert!(
            late_peak < init_roll * 0.5,
            "roll disturbance must decay: late_peak={late_peak:.4}, init={init_roll:.4}"
        );
        assert!(final_roll < 0.01, "final roll {final_roll:.4} rad must be < 0.01 rad");
    }

    #[test]
    fn p05_straight_tracking_has_minimal_lateral_drift() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 105;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..90 {
            w.step();
        }
        w.set_vehicle_controls(
            vid,
            VehicleControls {
                throttle: 0.8,
                steer: 0.0,
                ..Default::default()
            },
        );
        for _ in 0..300 {
            w.step();
        }
        let st = w.vehicle_state(vid).unwrap();
        assert!(st.pos[1] > 2000.0, "expected significant forward travel, y={}", st.pos[1]);
        assert!(
            st.pos[0].abs() < 17.5,
            "lateral drift must remain under 0.25 m (17.5 u), got x={}",
            st.pos[0]
        );
    }

    #[test]
    fn p06_steering_rack_ramps_and_recenters_progressively() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 106;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }

        // Ramp 0 -> +1.0
        w.set_vehicle_controls(vid, VehicleControls { steer: 1.0, ..Default::default() });
        w.step();
        let s1 = w.vehicle_steering(vid).unwrap();
        assert!(s1 > 0.0 && s1 < 0.15, "single step must not snap to full lock: s1={s1}");
        let mut prev = s1;
        for _ in 1..15 {
            w.step();
            let curr = w.vehicle_steering(vid).unwrap();
            assert!(curr >= prev, "rack must ramp monotonically: prev={prev}, curr={curr}");
            prev = curr;
        }
        for _ in 15..60 {
            w.step();
        }
        let s_full = w.vehicle_steering(vid).unwrap();
        assert!(s_full > 0.99, "rack should reach full lock within 1 s at low speed, got {s_full}");
        assert_eq!(w.vehicle_state(vid).unwrap().steer_norm, s_full);

        // Recenter +1.0 -> 0.0
        w.set_vehicle_controls(vid, VehicleControls { steer: 0.0, ..Default::default() });
        w.step();
        let r1 = w.vehicle_steering(vid).unwrap();
        assert!(r1 < s_full && r1 > 0.5, "recentering must be progressive: r1={r1}");
        let mut prev_r = r1;
        for _ in 1..10 {
            w.step();
            let curr_r = w.vehicle_steering(vid).unwrap();
            assert!(curr_r <= prev_r, "recenter must decrease monotonically: prev={prev_r}, curr={curr_r}");
            prev_r = curr_r;
        }
        for _ in 10..60 {
            w.step();
        }
        assert!(
            w.vehicle_steering(vid).unwrap().abs() < 1e-4,
            "rack must center cleanly to zero"
        );
    }

    #[test]
    fn p07_steering_reversal_is_continuous() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let max_rate = DEFAULT_STEER_CENTER_RATE.max(DEFAULT_STEER_INPUT_RATE);
        let dt = w.params.dt;
        let vid = VEHICLE_PHYS_ID_BASE + 107;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }

        w.set_vehicle_controls(vid, VehicleControls { steer: 1.0, ..Default::default() });
        for _ in 0..60 {
            w.step();
        }
        let mut prev = w.vehicle_steering(vid).unwrap();
        assert!(prev > 0.99);

        w.set_vehicle_controls(vid, VehicleControls { steer: -1.0, ..Default::default() });
        let max_step_delta = max_rate * dt + 1e-4;
        for step in 0..90 {
            w.step();
            let curr = w.vehicle_steering(vid).unwrap();
            assert!(curr.is_finite());
            assert!(
                curr <= prev + 1e-5,
                "reversal must decrease monotonically at step {step}: prev={prev}, curr={curr}"
            );
            assert!(
                (curr - prev).abs() <= max_step_delta,
                "reversal jump {:.4} exceeded rate cap {:.4} at step {step}",
                (curr - prev).abs(),
                max_step_delta
            );
            prev = curr;
        }
        assert!(prev < -0.99, "expected full opposite lock after 1.5 s, got {prev}");
    }

    #[test]
    fn p08_slalom_at_speed_stays_upright_without_rollover() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 108;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }

        // Accelerate to ~15 m/s (54 km/h).
        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, ..Default::default() });
        for _ in 0..240 {
            w.step();
            if w.vehicle_state(vid).unwrap().speed_kmh >= 54.0 {
                break;
            }
        }
        assert!(w.vehicle_state(vid).unwrap().speed_kmh >= 45.0, "expected brisk cruise speed");

        // Alternating left/right slalom.
        let mut min_up_z = 1.0f32;
        let mut min_wz = 0.0f32;
        let mut max_wz = 0.0f32;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        for step in 0..240 {
            let steer = if (step / 30) % 2 == 0 { 1.0 } else { -1.0 };
            w.set_vehicle_controls(vid, VehicleControls { throttle: 0.8, steer, ..Default::default() });
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|x| x.is_finite()));
            min_up_z = min_up_z.min(quat_up_z(st.rot));
            min_wz = min_wz.min(st.angular_vel[2]);
            max_wz = max_wz.max(st.angular_vel[2]);
            min_x = min_x.min(st.pos[0]);
            max_x = max_x.max(st.pos[0]);
        }
        assert!(min_up_z > 0.7, "slalom must stay upright without rollover, min up.z={min_up_z}");
        assert!(
            min_wz < -0.05 && max_wz > 0.05,
            "slalom must alternate yaw rate sign: min_wz={min_wz:.3}, max_wz={max_wz:.3}"
        );
        assert!(
            max_x - min_x > 30.0,
            "slalom must produce lateral displacement, span={:.1}",
            max_x - min_x
        );
    }

    #[test]
    fn p09_emergency_turn_at_speed_stays_upright_with_speed_envelope() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 109;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }

        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, ..Default::default() });
        for _ in 0..240 {
            w.step();
            if w.vehicle_state(vid).unwrap().speed_kmh >= 60.0 {
                break;
            }
        }
        assert!(w.vehicle_state(vid).unwrap().speed_kmh >= 50.0, "expected high-speed entry");

        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.5, steer: 1.0, ..Default::default() });
        let mut min_up_z = 1.0f32;
        let mut max_high_speed_steer = 0.0f32;
        for step in 0..180 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|x| x.is_finite()));
            min_up_z = min_up_z.min(quat_up_z(st.rot));
            if step < 45 && fwd_speed_mps(&st, w.params.units_per_metre) > 12.0 {
                max_high_speed_steer = max_high_speed_steer.max(st.steer_norm.abs());
            }
        }
        assert!(
            max_high_speed_steer > 0.7,
            "requested high-speed steering must not be attenuated down: max={max_high_speed_steer}"
        );
        assert!(min_up_z > 0.7, "emergency turn must stay upright, min up.z={min_up_z}");
    }

    #[test]
    fn p10_braking_from_speed_stops_cleanly() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 110;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }

        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, ..Default::default() });
        for _ in 0..240 {
            w.step();
            if w.vehicle_state(vid).unwrap().speed_kmh >= 54.0 {
                break;
            }
        }
        let entry_speed = w.vehicle_state(vid).unwrap().speed_kmh;
        assert!(entry_speed >= 45.0, "expected braking entry speed, got {entry_speed}");

        w.set_vehicle_controls(vid, VehicleControls { brake: 1.0, ..Default::default() });
        let mut min_up_z = 1.0f32;
        let mut min_fwd_mps = f32::INFINITY;
        for _ in 0..240 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            min_up_z = min_up_z.min(quat_up_z(st.rot));
            min_fwd_mps = min_fwd_mps.min(fwd_speed_mps(&st, w.params.units_per_metre));
        }
        let final_speed = w.vehicle_state(vid).unwrap().speed_kmh;
        assert!(min_up_z > 0.85, "braking must not pitch over, min up.z={min_up_z}");
        assert!(min_fwd_mps > -0.2, "braking must not cause accidental reverse, min_fwd={min_fwd_mps}");
        assert!(final_speed < 2.0, "vehicle should stop cleanly, final speed_kmh={final_speed}");
    }

    #[test]
    fn p11_landing_reacquisition_bounds_damper_force() {
        let mut w = flat_ground_world();
        let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
        let start_z = eq_z + 28.0; // 0.40 m drop onto flat ground
        spec.position = [0.0, 0.0, start_z];
        let vid = VEHICLE_PHYS_ID_BASE + 111;
        w.add_vehicle(vid, spec).unwrap();

        let dt = w.params.dt;
        let k = w.k;
        let mut prev_vz_mps = 0.0f32;
        let mut max_az = 0.0f32;
        let mut max_z = start_z;
        let mut saw_airborne = false;
        let mut saw_grounded = false;

        for _ in 0..180 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            if st.wheels.iter().all(|wh| !wh.grounded) {
                saw_airborne = true;
            }
            if st.wheels.iter().any(|wh| wh.grounded) {
                saw_grounded = true;
            }
            let vz_mps = st.linear_vel[2] * k;
            let az = (vz_mps - prev_vz_mps) / dt;
            assert!(az.is_finite(), "vertical acceleration must stay finite");
            max_az = max_az.max(az);
            max_z = max_z.max(st.pos[2]);
            prev_vz_mps = vz_mps;
        }
        assert!(saw_airborne && saw_grounded, "must transition from airborne to grounded");
        assert!(max_az < 60.0, "landing damper spike must stay bounded, max_az={max_az:.2} m/s^2");
        assert!(max_z < start_z + 2.0, "vehicle must not sky-launch on landing, max_z={max_z:.2}");
        assert!(prev_vz_mps.abs() < 0.1, "vehicle should settle after landing, vz={prev_vz_mps:.3}");
    }

    #[test]
    fn p13_step_rate_independence_30_60_120hz() {
        let run_at_hz = |hz: u32| {
            let dt = 1.0 / hz as f32;
            let mut w = PhysWorld::new(PhysParams {
                dt,
                ..PhysParams::default()
            });
            let floor = static_box([10000.0, 10000.0, 20.0], layers::GROUND);
            w.add_ref(
                &RefPose {
                    form_id: 1,
                    position: [0.0, 0.0, -20.0],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
                &[floor],
            );
            w.update_queries();
            let (spec, _) = calibrated_wheeled_spec(1200.0);
            let vid = VEHICLE_PHYS_ID_BASE + 113;
            w.add_vehicle(vid, spec).unwrap();

            let total_steps = (hz as f32 * 2.5) as usize;
            let mut min_up_z = 1.0f32;
            for step in 0..total_steps {
                let t = step as f32 * dt;
                let ctrl = if t < 0.5 {
                    VehicleControls::default()
                } else if t < 1.5 {
                    VehicleControls { throttle: 0.9, ..Default::default() }
                } else {
                    VehicleControls { throttle: 0.7, steer: 0.6, ..Default::default() }
                };
                w.set_vehicle_controls(vid, ctrl);
                w.step();
                let st = w.vehicle_state(vid).unwrap();
                assert!(st.pos.iter().all(|x| x.is_finite()));
                min_up_z = min_up_z.min(quat_up_z(st.rot));
            }
            let st = w.vehicle_state(vid).unwrap();
            assert!(min_up_z > 0.85, "hz={hz}: expected upright trajectory, min up.z={min_up_z}");
            st
        };

        let s30 = run_at_hz(30);
        let s60 = run_at_hz(60);
        let s120 = run_at_hz(120);

        for (hz, s) in [(30, &s30), (120, &s120)] {
            let y_rel = (s.pos[1] - s60.pos[1]).abs() / s60.pos[1].abs().max(1.0);
            let x_rel = (s.pos[0] - s60.pos[0]).abs() / s60.pos[0].abs().max(20.0);
            let spd_rel = (s.speed_kmh - s60.speed_kmh).abs() / s60.speed_kmh.max(1.0);
            assert!(y_rel < 0.25, "hz={hz} forward travel diverged vs 60 Hz: y={:.1} vs {:.1}", s.pos[1], s60.pos[1]);
            assert!(x_rel < 0.35, "hz={hz} lateral path diverged vs 60 Hz: x={:.1} vs {:.1}", s.pos[0], s60.pos[0]);
            assert!(spd_rel < 0.20, "hz={hz} speed diverged vs 60 Hz: {:.1} vs {:.1}", s.speed_kmh, s60.speed_kmh);
        }
    }

    #[test]
    fn p14_sustained_reverse_maintains_negative_longitudinal_speed() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 114;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }
        w.set_vehicle_controls(vid, VehicleControls { throttle: -1.0, ..Default::default() });
        for step in 0..180 {
            w.step();
            if step >= 120 {
                let st = w.vehicle_state(vid).unwrap();
                let v_long = fwd_speed_mps(&st, w.params.units_per_metre);
                assert!(
                    v_long < -3.0,
                    "sustained reverse must stay negative at step {step}, v_long={v_long:.2}"
                );
            }
        }
        let st = w.vehicle_state(vid).unwrap();
        assert!(st.pos[1] < -200.0, "expected reverse displacement along -Y, got y={}", st.pos[1]);
        assert!(st.speed_kmh > 10.0, "expected sustained reverse speed, got {}", st.speed_kmh);
    }

    #[test]
    fn p15_telemetry_records_unwrapped_wheel_spin_and_steering_rack() {
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 115;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }

        let before = w.vehicle_state(vid).unwrap();
        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, steer: 0.5, ..Default::default() });
        w.step();
        let after = w.vehicle_state(vid).unwrap();
        assert!(after.steer_norm > before.steer_norm);

        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, steer: 0.0, ..Default::default() });
        let mut prev_spin = [0.0f32; 4];
        for (i, sp) in prev_spin.iter_mut().enumerate() {
            *sp = after.wheels[i].spin_rad;
        }
        for _ in 0..240 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            if fwd_speed_mps(&st, w.params.units_per_metre) > 0.5 {
                for (i, prev) in prev_spin.iter_mut().enumerate() {
                    if st.wheels[i].grounded {
                        assert!(
                            st.wheels[i].spin_rad >= *prev - 1e-5,
                            "wheel {i} spin wrapped backward: prev={}, curr={}",
                            *prev,
                            st.wheels[i].spin_rad
                        );
                    }
                    *prev = st.wheels[i].spin_rad;
                }
            }
        }
        let final_st = w.vehicle_state(vid).unwrap();
        assert!(
            final_st.wheels[2].spin_rad > std::f32::consts::TAU * 2.0,
            "expected continuous unwrapped spin > 2*TAU, got {}",
            final_st.wheels[2].spin_rad
        );
    }

    #[test]
    fn small_max_steer_rad_and_speed_envelope_hold_forward_and_reverse() {
        for max_steer in [0.0_f32, 0.0001, 0.001, 0.02, 0.045, 0.05] {
            for dir in [1.0_f32, -1.0] {
                let mut w = flat_ground_world();
                let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
                for ws in &mut spec.wheels {
                    if ws.steerable {
                        ws.max_steer_rad = max_steer;
                    }
                }
                spec.position = [0.0, 0.0, eq_z];
                let vid = VEHICLE_PHYS_ID_BASE + 120;
                w.add_vehicle(vid, spec).unwrap();
                let bh = w.vehicles[&vid].body;
                w.w.bodies.get_mut(bh).unwrap().set_linvel(Vector::new(0.0, dir * 15.0, 0.0), true);
                w.set_vehicle_controls(vid, VehicleControls { steer: 1.0, ..Default::default() });
                for _ in 0..10 {
                    w.step();
                }
                let s = w.vehicle_steering(vid).unwrap();
                assert!(s.is_finite(), "max_steer={max_steer}, dir={dir}: non-finite steer {s}");
                if max_steer <= 1e-4 {
                    assert_eq!(s, 0.0, "max_steer={max_steer}, dir={dir}: expected zero steer");
                }
            }
        }

        // Accelerating from low speed with full lock held keeps full requested steering by default.
        let mut w = flat_ground_world();
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 121;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..60 {
            w.step();
        }
        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, steer: 1.0, ..Default::default() });
        let mut reached_high_speed = false;
        for _ in 0..300 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            let v_abs = fwd_speed_mps(&st, w.params.units_per_metre).abs();
            if v_abs > 12.0 {
                assert!(
                    st.steer_norm > 0.95,
                    "steer_norm {:.4} must retain requested full lock at v={:.2} m/s",
                    st.steer_norm,
                    v_abs
                );
                reached_high_speed = true;
            }
        }
        assert!(reached_high_speed, "vehicle should accelerate past 12 m/s during held-lock test");
    }

    #[test]
    fn huge_force_and_torque_clamped_after_step_at_all_rates() {
        for hz in [30u32, 60, 120] {
            let mut w = PhysWorld::new(PhysParams {
                dt: 1.0 / hz as f32,
                ..PhysParams::default()
            });
            let vid = VEHICLE_PHYS_ID_BASE + 122;
            w.add_vehicle(
                vid,
                VehicleSpawnSpec {
                    drive_kind: DriveKind::Wheeled,
                    mass: 10.0,
                    half_extents: [10.0, 10.0, 10.0],
                    com_offset: [0.0; 3],
                    wheels: vec![],
                    tuning: VehicleTuning::default(),
                    position: [0.0, 0.0, 500.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
            )
            .unwrap();
            w.apply_vehicle_force(vid, [1_000_000.0, 0.0, 0.0], [0.0; 3]).unwrap();
            w.apply_vehicle_torque(vid, [0.0, 0.0, 500_000.0]).unwrap();
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            let lv_mps = Vector::new(st.linear_vel[0] * w.k, st.linear_vel[1] * w.k, st.linear_vel[2] * w.k);
            let av = Vector::new(st.angular_vel[0], st.angular_vel[1], st.angular_vel[2]);
            assert!(lv_mps.is_finite() && av.is_finite(), "hz={hz}: non-finite velocity");
            assert!(
                lv_mps.length() <= MAX_VEHICLE_LINVEL_MPS + 1e-2,
                "hz={hz}: post-step linvel {} exceeded cap {}",
                lv_mps.length(),
                MAX_VEHICLE_LINVEL_MPS
            );
            assert!(
                av.length() <= MAX_VEHICLE_ANGVEL_RAD + 1e-2,
                "hz={hz}: post-step angvel {} exceeded cap {}",
                av.length(),
                MAX_VEHICLE_ANGVEL_RAD
            );
        }
    }

    #[test]
    fn bike_high_speed_reversal_follows_progressive_rack() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 123;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Bike,
                mass: 240.0,
                half_extents: [18.0, 65.0, 24.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: vec![
                    WheelSpec {
                        mount: [0.0, 52.0, -14.0],
                        radius: 20.0,
                        travel: 18.0,
                        stiffness: 12_000.0,
                        damping: 1_800.0,
                        steerable: true,
                        driven: false,
                        max_steer_rad: 0.5,
                        grip: 1.8,
                    },
                    WheelSpec {
                        mount: [0.0, -52.0, -14.0],
                        radius: 20.0,
                        travel: 18.0,
                        stiffness: 12_000.0,
                        damping: 1_800.0,
                        steerable: false,
                        driven: true,
                        max_steer_rad: 0.0,
                        grip: 1.8,
                    },
                ],
                tuning: VehicleTuning {
                    engine_force: 6_500.0,
                    brake_force: 8_000.0,
                    bike_lean_max_rad: 0.45,
                    ..Default::default()
                },
                position: [0.0, 0.0, 48.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .unwrap();

        let mut min_up_z = 1.0f32;
        let mut max_abs_roll = 0.0f32;
        let check = |w: &PhysWorld, min_up_z: &mut f32, max_abs_roll: &mut f32| {
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|x| x.is_finite()) && st.rot.iter().all(|x| x.is_finite()));
            *min_up_z = min_up_z.min(quat_up_z(st.rot));
            *max_abs_roll = max_abs_roll.max(quat_roll_rad(st.rot).abs());
        };
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.9, steer: 0.8, ..Default::default() });
        for _ in 0..90 {
            w.step();
            check(&w, &mut min_up_z, &mut max_abs_roll);
        }
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.8, steer: -0.8, ..Default::default() });
        for _ in 0..120 {
            w.step();
            check(&w, &mut min_up_z, &mut max_abs_roll);
        }
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.6, steer: 0.0, ..Default::default() });
        for _ in 0..90 {
            w.step();
            check(&w, &mut min_up_z, &mut max_abs_roll);
        }
        let final_roll = quat_roll_rad(w.vehicle_state(vid).unwrap().rot).abs();
        assert!(min_up_z > 0.7, "bike must not roll over on reversal, min up.z={min_up_z}");
        assert!(max_abs_roll < 0.65, "bike lean excursion must stay bounded, max_abs_roll={max_abs_roll}");
        assert!(final_roll < 0.15, "bike should recover upright after centering, final_roll={final_roll}");
    }

    #[test]
    fn vtol_parked_stays_grounded_occupied_hovers_and_climbs() {
        let mut w = flat_ground_world();
        let mass = 1200.0;
        let g_mps2 = w.params.gravity * w.k;
        let make_spec = |z: f32| VehicleSpawnSpec {
            drive_kind: DriveKind::VtolAircraft,
            mass,
            half_extents: [80.0, 120.0, 40.0],
            com_offset: [0.0; 3],
            wheels: vec![],
            tuning: VehicleTuning {
                vtol_lift_force: mass * g_mps2 * 2.0,
                vtol_torque: mass * 4.0,
                engine_force: 10_000.0,
                ..Default::default()
            },
            position: [0.0, 0.0, z],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };

        // 1. Parked, unoccupied VTOL stays grounded instead of levitating.
        let vid = VEHICLE_PHYS_ID_BASE + 124;
        w.add_vehicle(vid, make_spec(40.0)).unwrap();
        for _ in 0..90 {
            w.step();
        }
        let parked_z = w.vehicle_state(vid).unwrap().pos[2];
        assert!(parked_z < 45.0, "parked unoccupied VTOL must stay grounded, z={parked_z}");

        // 2. Occupied VTOL with lift=0.0 hovers steadily at altitude.
        let vid_hover = VEHICLE_PHYS_ID_BASE + 125;
        let mut hover_spec = make_spec(250.0);
        hover_spec.position = [600.0, 0.0, 250.0];
        w.add_vehicle(vid_hover, hover_spec).unwrap();
        w.set_vehicle_occupants(vid_hover, [0x14]);
        for _ in 0..90 {
            w.step();
        }
        let hover_z = w.vehicle_state(vid_hover).unwrap().pos[2];
        assert!((hover_z - 250.0).abs() < 5.0, "occupied neutral hover should hold altitude ~250, got {hover_z}");

        // 3. Positive lift climbs cleanly.
        w.set_vehicle_controls(vid_hover, VehicleControls { lift: 0.8, ..Default::default() });
        for _ in 0..60 {
            w.step();
        }
        let climbed_z = w.vehicle_state(vid_hover).unwrap().pos[2];
        assert!(climbed_z > hover_z + 100.0, "positive lift must climb: {climbed_z} vs {hover_z}");

        // 4. Dismount while airborne with neutral lift keeps hovering (only grounded idle parks).
        w.set_vehicle_occupants(vid_hover, []);
        w.set_vehicle_controls(vid_hover, VehicleControls::default());
        for _ in 0..180 {
            w.step();
        }
        let after_dismount_z = w.vehicle_state(vid_hover).unwrap().pos[2];
        assert!(
            after_dismount_z > climbed_z - 50.0,
            "airborne unoccupied VTOL with neutral lift must keep hovering: {after_dismount_z} vs {climbed_z}"
        );

        // 5. Unoccupied VTOL with neutral lift over NO ground collider (missed downward ray)
        // must keep hovering instead of cutting collective lift.
        let mut void_world = PhysWorld::new(PhysParams::default());
        let vid_void = VEHICLE_PHYS_ID_BASE + 126;
        void_world.add_vehicle(vid_void, make_spec(250.0)).unwrap();
        for _ in 0..90 {
            void_world.step();
        }
        let void_z = void_world.vehicle_state(vid_void).unwrap().pos[2];
        assert!(
            (void_z - 250.0).abs() < 5.0,
            "unmanned VTOL over missed altitude ray must keep hovering near 250, got {void_z}"
        );
    }

    #[test]
    fn anti_roll_pairs_are_one_to_one_and_skip_staggered_singletons() {
        let mk = |x: f32, y: f32| WheelSpec {
            mount: [x, y, -16.0],
            radius: 20.0,
            travel: 20.0,
            stiffness: 18_000.0,
            damping: 2_600.0,
            steerable: false,
            driven: false,
            max_steer_rad: 0.0,
            grip: 1.5,
        };
        assert_eq!(pair_anti_roll_axles(&[mk(-40.0, 70.0), mk(40.0, 70.0), mk(-40.0, -70.0), mk(40.0, -70.0)]), vec![(0, 1), (2, 3)]);
        assert_eq!(pair_anti_roll_axles(&[mk(-40.0, 70.0), mk(-40.0, -70.0), mk(40.0, 0.0)]), Vec::<(usize, usize)>::new());
        assert_eq!(pair_anti_roll_axles(&[mk(-40.0, 70.0), mk(40.0, 70.0), mk(0.0, -70.0)]), vec![(0, 1)]);
        let staggered = pair_anti_roll_axles(&[mk(-40.0, 70.0), mk(40.0, 60.0), mk(-40.0, -70.0), mk(40.0, -60.0)]);
        assert_eq!(staggered, vec![(0, 1), (2, 3)]);
        assert_ne!(staggered[0].1, staggered[1].1);
    }

    #[test]
    fn positive_com_offset_does_not_shift_chassis_collider_box() {
        let mut w = flat_ground_world();
        let (mut spec, _) = calibrated_wheeled_spec(1500.0);
        spec.com_offset = [0.0, 0.0, 32.0];
        let vid = VEHICLE_PHYS_ID_BASE + 125;
        w.add_vehicle(vid, spec).unwrap();
        let col_h = w.vehicles[&vid].collider;
        let col_z = w
            .w
            .colliders
            .get(col_h)
            .unwrap()
            .position_wrt_parent()
            .copied()
            .unwrap_or_default()
            .translation
            .z;
        assert!(
            col_z.abs() < 1e-5,
            "wheeled collider must not shift up for positive com_offset.z, got {col_z}"
        );
    }

    #[test]
    fn car_standing_and_driving_alongside_vertical_wall_has_no_upward_lift() {
        let mut w = flat_ground_world();
        // Vertical wall right next to the car's left wheels (touching sphere sweep radius).
        let wall = static_box([20.0, 1200.0, 200.0], layers::STATIC);
        let (spec, eq_z) = calibrated_wheeled_spec(1200.0);
        w.add_ref(
            &RefPose {
                form_id: 2,
                position: [-78.0, 400.0, 100.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[wall],
        );
        w.update_queries();
        let vid = VEHICLE_PHYS_ID_BASE + 130;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..90 {
            w.step();
        }
        let standing = w.vehicle_state(vid).unwrap();
        assert!(
            standing.pos[2] < eq_z + 6.0,
            "standing car beside wall must not lift artificially: z={:.2}, eq_z={eq_z:.2}",
            standing.pos[2]
        );
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.4, ..Default::default() });
        let mut max_z = standing.pos[2];
        for _ in 0..120 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            max_z = max_z.max(st.pos[2]);
            assert!(quat_up_z(st.rot) > 0.92, "car beside wall must stay upright");
        }
        assert!(
            max_z < eq_z + 10.0,
            "car driving beside wall must not receive upward lift: max_z={max_z:.2}, eq_z={eq_z:.2}"
        );
    }

    #[test]
    fn car_standing_and_driving_alongside_low_barrier_has_no_upward_lift() {
        let mut w = flat_ground_world();
        // Low 30-unit-high barrier beside the left wheels: top sits below the sphere-sweep start
        // (~50.8 u) and its right face at x = -65.0 is 9.0 u from the wheel center (-56.0), so the
        // 9.6 u ball clips it partway down (fraction > 1e-4) with a sideways normal
        // (normal.z ~ 0.35 < 0.5). Falling back to the single ray keeps the car on flat ground.
        let barrier = static_box([10.0, 1200.0, 15.0], layers::STATIC);
        let (spec, eq_z) = calibrated_wheeled_spec(1200.0);
        w.add_ref(
            &RefPose {
                form_id: 2,
                position: [-75.0, 400.0, 15.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[barrier],
        );
        w.update_queries();
        let vid = VEHICLE_PHYS_ID_BASE + 133;
        w.add_vehicle(vid, spec).unwrap();
        for _ in 0..90 {
            w.step();
        }
        let standing = w.vehicle_state(vid).unwrap();
        assert!(
            standing.pos[2] < eq_z + 2.0,
            "standing car beside low barrier must not lift: z={:.2}, eq_z={eq_z:.2}",
            standing.pos[2]
        );
        assert!(
            quat_up_z(standing.rot) > 0.96,
            "standing car beside low barrier must stay level: up_z={:.3}",
            quat_up_z(standing.rot)
        );
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.4, ..Default::default() });
        let mut max_z = standing.pos[2];
        for _ in 0..120 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            max_z = max_z.max(st.pos[2]);
            assert!(
                quat_up_z(st.rot) > 0.94,
                "car driving beside low barrier must stay upright: up_z={:.3}",
                quat_up_z(st.rot)
            );
        }
        assert!(
            max_z < eq_z + 6.0,
            "car driving beside low barrier must not lift: max_z={max_z:.2}, eq_z={eq_z:.2}"
        );
    }

    /// A wheeled fixture plus the numbers the wall tests need: the wheel middle's |x| and the
    /// wheel sweep-ball radius.
    struct WallFixture {
        name: &'static str,
        spec: VehicleSpawnSpec,
        wheel_x: f32,
        ball_r: f32,
        /// Ceilings for a wheel middle on or over a low ledge:
        /// `(gap, parked, settling) -> (max sideways units, max tilt degrees)`.
        ledge_bounds: fn(f32, bool, bool) -> (f32, f32),
    }

    /// The light 920 kg fixture perched with a wheel on a 30 u ledge. Measured (worst of the
    /// phase): gap -2: 106.3 u / 61.4 deg settling, 98.7 u / 0.5 deg parked run, 1153.3 u /
    /// 19.5 deg driving run (upright buggy driving along its post-ledge yaw); gap 0: 105.2 u /
    /// 61.2 deg settling, 91.7 u / 0.8 deg parked run, 272.8 u / 15.5 deg driving run. Peak
    /// tilt stays well below both rollover and the 93 deg 3-probe ray reference in every phase.
    fn light_ledge_bounds(gap: f32, parked: bool, settling: bool) -> (f32, f32) {
        if settling {
            (130.0, 70.0)
        } else if parked {
            (120.0, 5.0)
        } else if gap == 0.0 {
            (350.0, 25.0)
        } else {
            (1300.0, 30.0)
        }
    }

    fn generic_car_fixture() -> WallFixture {
        let (spec, _) = calibrated_wheeled_spec(1200.0);
        WallFixture {
            name: "generic 1200 kg car",
            spec,
            wheel_x: 56.0,
            ball_r: 9.6,
            ledge_bounds: |_, parked, settling| {
                if settling {
                    (40.0, 32.0)
                } else if parked {
                    (20.0, 5.0)
                } else {
                    (180.0, 25.0)
                }
            },
        }
    }

    /// Synthetic light off-road fixture with the physical parameters of the shipped example
    /// buggy (920 kg, wheel mounts at +/-46, radius 22, travel 26, 38 kN/m), under a neutral
    /// name: the tests use only these numbers, never the example's identity.
    fn light_offroad_fixture() -> WallFixture {
        let mk = |x: f32, y: f32, steerable: bool| WheelSpec {
            mount: [x, y, -18.0],
            radius: 22.0,
            travel: 26.0,
            stiffness: 38_000.0,
            damping: 4_200.0,
            steerable,
            driven: true,
            max_steer_rad: 0.55,
            grip: 2.2,
        };
        let spec = VehicleSpawnSpec {
            drive_kind: DriveKind::Wheeled,
            mass: 920.0,
            half_extents: [42.0, 84.0, 14.0],
            com_offset: [0.0, 0.0, -10.0],
            wheels: vec![
                mk(-46.0, 72.0, true),
                mk(46.0, 72.0, true),
                mk(-46.0, -68.0, false),
                mk(46.0, -68.0, false),
            ],
            tuning: VehicleTuning {
                engine_force: 36_000.0,
                brake_force: 28_000.0,
                max_speed_units: 1600.0,
                anti_roll: 5_200.0,
                linear_drag: 0.12,
                angular_drag: 1.8,
                ..Default::default()
            },
            position: [0.0, 0.0, 64.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        WallFixture { name: "light off-road buggy", spec, wheel_x: 46.0, ball_r: 8.8, ledge_bounds: light_ledge_bounds }
    }

    /// A straight wall (box) beside the left wheels: `gap` is the distance from the left wheel
    /// middle to the wall face (negative: the wheel middle is inside the wall's footprint),
    /// `y0..y1` its longitudinal extent.
    #[derive(Clone, Copy)]
    struct TestWall {
        half_h: f32,
        gap: f32,
        y0: f32,
        y1: f32,
    }

    const SETTLE_STEPS: usize = 90;
    const RUN_STEPS: usize = 300;

    /// One sample per step from spawn: x, y, z, tilt from upright (degrees), forward speed (m/s).
    type Trace = Vec<[f32; 5]>;

    fn run_wall_case(fx: &WallFixture, wall: Option<TestWall>, parked: bool, steps: usize) -> Trace {
        let mut w = flat_ground_world();
        if let Some(t) = wall {
            let hx = 10.0;
            let obj = static_box([hx, (t.y1 - t.y0) * 0.5, t.half_h], layers::STATIC);
            w.add_ref(
                &RefPose {
                    form_id: 2,
                    position: [-(fx.wheel_x + t.gap) - hx, (t.y0 + t.y1) * 0.5, t.half_h],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
                &[obj],
            );
            w.update_queries();
        }
        let vid = VEHICLE_PHYS_ID_BASE + 140;
        w.add_vehicle(vid, fx.spec.clone()).unwrap();
        w.set_vehicle_controls(vid, VehicleControls { handbrake: true, ..Default::default() });
        let mut trace = Trace::with_capacity(SETTLE_STEPS + steps);
        for i in 0..SETTLE_STEPS + steps {
            if i == SETTLE_STEPS && !parked {
                w.set_vehicle_controls(vid, VehicleControls { throttle: 0.5, ..Default::default() });
            }
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            let tilt = quat_up_z(st.rot).clamp(-1.0, 1.0).acos().to_degrees();
            trace.push([
                st.pos[0],
                st.pos[1],
                st.pos[2],
                tilt,
                fwd_speed_mps(&st, w.params.units_per_metre),
            ]);
        }
        trace
    }

    /// Worst deviation of `got` from the matched open-floor `ctl` over steps `range`:
    /// (sideways units, height units, tilt degrees, speed lost in m/s).
    fn deviation(got: &Trace, ctl: &Trace, range: std::ops::Range<usize>) -> [f32; 4] {
        let mut d = [0.0_f32; 4];
        for i in range {
            d[0] = d[0].max((got[i][0] - ctl[i][0]).abs());
            d[1] = d[1].max(got[i][2] - ctl[i][2]);
            d[2] = d[2].max(got[i][3] - ctl[i][3]);
            d[3] = d[3].max(ctl[i][4] - got[i][4]);
        }
        d
    }

    const MAX_SIDE_UNITS: f32 = 6.0;
    const MAX_LIFT_UNITS: f32 = 4.0;
    const MAX_EXTRA_TILT_DEG: f32 = 2.0;
    const MAX_SPEED_LOSS_MPS: f32 = 1.5;

    fn check_dev(label: &str, d: [f32; 4]) -> Result<(), String> {
        if d[0] > MAX_SIDE_UNITS || d[1] > MAX_LIFT_UNITS || d[2] > MAX_EXTRA_TILT_DEG || d[3] > MAX_SPEED_LOSS_MPS {
            Err(format!(
                "{label}: side {:.2}u lift {:.2}u tilt {:.2}deg speed-loss {:.2}m/s",
                d[0], d[1], d[2], d[3]
            ))
        } else {
            Ok(())
        }
    }

    /// From the wheel middle inside the wall to past one ball radius, every 2 units. Faces 44,
    /// 50 and 58 of the 46-unit-wheel fixture are gaps -2, +4 and +12.
    const SWEEP_GAPS: [f32; 9] = [-2.0, 0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0];

    /// Bounds for a wheel middle inside or on the face of a wall taller than the mount: that
    /// wheel has no ground (its tyre is in the wall), so the car settles on the rest with a
    /// bounded lean and slip, but it must never be thrown aside, climb, or roll over.
    fn check_embedded(label: &str, d: [f32; 4]) -> Result<(), String> {
        if d[0] > 20.0 || d[1] > MAX_LIFT_UNITS || d[2] > 12.0 || d[3] > 4.0 {
            Err(format!(
                "{label}: side {:.2}u lift {:.2}u tilt {:.2}deg speed-loss {:.2}m/s",
                d[0], d[1], d[2], d[3]
            ))
        } else {
            Ok(())
        }
    }

    fn sweep_wall(fx: &WallFixture, half_h: f32) {
        // The sweep must reach past one ball radius from the wheel middle.
        assert!(SWEEP_GAPS[SWEEP_GAPS.len() - 1] >= fx.ball_r);
        let mut failures = Vec::new();
        for parked in [true, false] {
            let ctl = run_wall_case(fx, None, parked, RUN_STEPS);
            for gap in SWEEP_GAPS {
                let wall = TestWall { half_h, gap, y0: -3000.0, y1: 3000.0 };
                let got = run_wall_case(fx, Some(wall), parked, RUN_STEPS);
                for (phase, range) in
                    [("settle", 0..SETTLE_STEPS), ("run", SETTLE_STEPS..SETTLE_STEPS + RUN_STEPS)]
                {
                    let d = deviation(&got, &ctl, range);
                    let label = format!(
                        "{} wall={}u gap={gap} parked={parked} {phase}",
                        fx.name,
                        half_h * 2.0
                    );
                    // Wheel middle clear of the wall (gap > 0): strict. Wheel middle on or in
                    // a tall wall: bounded (no ground under that tyre). Wheel middle on or over
                    // a low wall: the tyre stands on the ledge, bounded by its own dedicated test.
                    let verdict = if gap > 0.0 {
                        check_dev(&label, d)
                    } else if half_h * 2.0 > 60.0 {
                        check_embedded(&label, d)
                    } else {
                        continue;
                    };
                    if let Err(e) = verdict {
                        failures.push(e);
                    }
                }
            }
        }
        assert!(failures.is_empty(), "wall sweep failures:\n{}", failures.join("\n"));
    }

    #[test]
    fn generic_car_beside_low_wall_has_no_push_or_climb_at_any_distance() {
        sweep_wall(&generic_car_fixture(), 15.0);
    }

    #[test]
    fn generic_car_beside_tall_wall_has_no_push_or_climb_at_any_distance() {
        sweep_wall(&generic_car_fixture(), 100.0);
    }

    #[test]
    fn light_offroad_car_beside_low_wall_has_no_push_or_climb_at_any_distance() {
        sweep_wall(&light_offroad_fixture(), 15.0);
    }

    #[test]
    fn light_offroad_car_beside_tall_wall_has_no_push_or_climb_at_any_distance() {
        sweep_wall(&light_offroad_fixture(), 100.0);
    }

    /// A wheel middle on or over a 30 u wall is over the wall's top, which is ground the tyre
    /// can stand on (a single ray through the wheel middle reports the same ledge): the
    /// mount is above the ledge, so the wheel is held up by it, that side of the car is raised
    /// and leans onto the ledge, and the tyre then slides off its edge and lands back upright.
    /// Every phase enforces lift <= 30 u (the ledge height, measured <= 21.9 u), sideways
    /// bounds, and non-vacuous tilt ceilings well below rollover (generic car <= 25.3 deg;
    /// light fixture <= 61.4 deg settling, <= 0.8 deg parked run, <= 19.5 deg driving run).
    #[test]
    fn wheel_middle_over_a_low_ledge_is_bounded_by_the_ledge_in_both_phases() {
        for fx in [generic_car_fixture(), light_offroad_fixture()] {
            for gap in [-2.0_f32, 0.0] {
                for parked in [true, false] {
                    let ctl = run_wall_case(&fx, None, parked, RUN_STEPS);
                    let wall = TestWall { half_h: 15.0, gap, y0: -3000.0, y1: 3000.0 };
                    let got = run_wall_case(&fx, Some(wall), parked, RUN_STEPS);
                    assert!(got.iter().all(|s| s.iter().all(|v| v.is_finite())));
                    for (phase, range) in
                        [("settle", 0..SETTLE_STEPS), ("run", SETTLE_STEPS..got.len())]
                    {
                        let d = deviation(&got, &ctl, range);
                        let label = format!("{} gap={gap} parked={parked} {phase}", fx.name);
                        assert!(d[1] <= 30.0, "{label}: rose {:.1} u on a 30 u ledge", d[1]);
                        let (side_max, tilt_max) = (fx.ledge_bounds)(gap, parked, phase == "settle");
                        assert!(
                            d[0] <= side_max,
                            "{label}: slid {:.1} u (ceiling {side_max})",
                            d[0]
                        );
                        assert!(
                            d[2] <= tilt_max,
                            "{label}: tilted {:.1} deg (ceiling {tilt_max})",
                            d[2]
                        );
                    }
                }
            }
        }
    }
    /// Drive from open floor, at about 30 km/h, past the near end of a 30 u wall whose face is
    /// `gap` from the left wheel middle. Asserts the wheels really cross from clear ground to
    /// beside the wall and that the car is not thrown, tilted, lifted or slowed.
    /// Far beyond where the car can get in the run, so the far end is never reached.
    const WALL_LEN: f32 = 12_000.0;

    fn drive_past_wall_end(fx: &WallFixture, gap: f32) {
        const ENTRY_MPS: f32 = 8.33;
        let steps = 300;
        let ctl = run_wall_case(fx, None, false, steps);
        let f = if ctl[SETTLE_STEPS + steps - 1][1] >= ctl[0][1] { 1.0_f32 } else { -1.0 };
        let lead_off = fx.spec.wheels.iter().map(|w| f * w.mount[1]).fold(f32::MIN, f32::max);
        let tail_off = fx.spec.wheels.iter().map(|w| f * w.mount[1]).fold(f32::MAX, f32::min);
        let i0 = (SETTLE_STEPS..ctl.len()).find(|&i| ctl[i][4] >= ENTRY_MPS).expect("reaches 30 km/h");
        // The wall starts 40 u ahead of the lead wheel at the moment the control car is at speed.
        let s_near = f * ctl[i0][1] + lead_off + 40.0;
        let (y0, y1) = if f > 0.0 { (s_near, s_near + WALL_LEN) } else { (-(s_near + WALL_LEN), -s_near) };
        let got = run_wall_case(fx, Some(TestWall { half_h: 15.0, gap, y0, y1 }), false, steps);
        let label = format!("{} gap={gap} wall-end", fx.name);
        // Clear at spawn, and the tail wheel ends beside the wall: the wheels really crossed.
        assert!(f * got[0][1] + lead_off < s_near, "{label}: lead wheel must start clear of the wall");
        let last = got.last().unwrap();
        let s_far = s_near + WALL_LEN;
        let tail_s = f * last[1] + tail_off;
        assert!(
            tail_s >= s_near && tail_s <= s_far,
            "{label}: tail wheel must finish within the wall bounds ({s_near:.0}..={s_far:.0}), at {tail_s:.0}"
        );
        // The driven run itself (not just the control) is at speed when the lead wheel reaches
        // the wall end.
        let j = (SETTLE_STEPS..got.len())
            .find(|&i| f * got[i][1] + lead_off >= s_near)
            .unwrap_or_else(|| panic!("{label}: lead wheel never reached the wall end"));
        assert!(
            got[j][4] >= ENTRY_MPS * 0.9,
            "{label}: wall run speed {:.2} m/s at the wall end, expected about 30 km/h",
            got[j][4]
        );
        // Every sample, including settling, is compared with the matched open-floor control.
        let d = deviation(&got, &ctl, 0..got.len());
        if let Err(e) = check_dev(&label, d) {
            panic!("{e} (entry speed {:.1} m/s at step {i0})", ctl[i0][4]);
        }
    }

    #[test]
    fn generic_car_driving_past_the_end_of_a_low_wall_is_not_thrown_sideways() {
        let fx = generic_car_fixture();
        for gap in [2.0_f32, 4.0, 6.0, 10.0] {
            drive_past_wall_end(&fx, gap);
        }
    }

    #[test]
    fn light_offroad_car_driving_past_the_end_of_a_low_wall_is_not_thrown_sideways() {
        let fx = light_offroad_fixture();
        for gap in [2.0_f32, 4.0, 6.0, 10.0] {
            drive_past_wall_end(&fx, gap);
        }
    }

    /// Negative control for the "ray finds nothing" fallback: with no floor anywhere, a ledge
    /// whose top edge sits beside the left wheels (offset along the axle, within ball reach)
    /// must not ground them, even though the ball touches the edge with an upward-leaning
    /// normal. The ledge under the wheel middle does ground them (positive control).
    #[test]
    fn unsupported_lateral_ledge_edge_does_not_ground_a_wheel() {
        let grounded_left = |ledge_inner_x: f32| -> bool {
            let mut w = PhysWorld::new(PhysParams::default());
            let hx = 50.0;
            w.add_ref(
                &RefPose {
                    form_id: 3,
                    position: [ledge_inner_x - hx, 0.0, -20.0],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
                &[static_box([hx, 1200.0, 20.0], layers::STATIC)],
            );
            w.update_queries();
            let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
            spec.position = [0.0, 0.0, eq_z];
            let vid = VEHICLE_PHYS_ID_BASE + 141;
            w.add_vehicle(vid, spec).unwrap();
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            st.wheels[0].grounded || st.wheels[2].grounded
        };
        // Ledge top z = 0, inner edge 5 u outboard of the left wheel middle (x = -56).
        assert!(!grounded_left(-61.0), "a raised edge beside the wheel must not ground it");
        // Ledge reaching under the wheel middle grounds it.
        assert!(grounded_left(-40.0), "ground under the wheel middle must ground it");
    }

    /// Verify tilted-wheel ground corroboration, transverse void-seam bridging, and rejection
    /// of vertical wall faces on fallback rays.
    #[test]
    fn tilted_wheel_corroborates_ground_and_seam_but_rejects_vertical_wall() {
        let id_rot = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

        // 1. A car rolled 35 deg on flat ground near full suspension extension: the sphere touches
        //    z = 0 within ray_len while the slanted center ray needs > ray_len to reach z = 0.
        //    The downhill wheels must still ground cleanly instead of dropping out mid-lean.
        {
            let mut w = flat_ground_world();
            let (mut spec, _) = calibrated_wheeled_spec(1200.0);
            let roll = Rotation::from_axis_angle(Vector::Y, 35.0_f32.to_radians());
            // Place right-wheel mount (x=+56, z=-20) at height 40.2 u so sphere hits z=0 at
            // ball_distance ~47.0 (<= ray_len 48) while the 35-deg center ray reaches z=0 at ~49.1 u.
            let right_mount = roll * Vector::new(56.0, 76.0, -20.0);
            spec.position = [0.0, 0.0, 40.2 - right_mount.z];
            spec.rotation = [roll.x, roll.y, roll.z, roll.w];
            let vid = VEHICLE_PHYS_ID_BASE + 142;
            w.add_vehicle(vid, spec).unwrap();
            let dir = -(roll * Vector::Z);
            let m_u = [right_mount.x, right_mount.y, 40.2];
            assert!(
                w.queries_no_hitvol()
                    .ray(m_u, [dir.x, dir.y, dir.z], 48.0, &Filter { exclude: vec![Key::Ref(vid)], ..Filter::default() })
                    .is_none(),
                "precondition: slanted center ray within ray_len must miss flat ground"
            );
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(
                st.wheels[1].grounded && st.wheels[3].grounded,
                "downhill wheels of a 35-deg leaning car on flat ground must stay grounded"
            );
        }

        // 2. A narrow 6 u transverse road crack with open void underneath: the center ray misses
        //    into the void, and fore/aft rolling-plane probes corroborate the seam even at 20 deg roll.
        for roll_deg in [0.0_f32, 20.0_f32] {
            let mut w = PhysWorld::new(PhysParams::default());
            // Two road slabs separated by a 6 u crack centered at front-wheel mount y = 76.
            w.add_ref(
                &RefPose { form_id: 4, position: [0.0, -127.0, -20.0], rotation: id_rot, scale: 1.0 },
                &[static_box([400.0, 200.0, 20.0], layers::GROUND)],
            );
            w.add_ref(
                &RefPose { form_id: 5, position: [0.0, 279.0, -20.0], rotation: id_rot, scale: 1.0 },
                &[static_box([400.0, 200.0, 20.0], layers::GROUND)],
            );
            w.update_queries();
            let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
            let roll = Rotation::from_axis_angle(Vector::Y, roll_deg.to_radians());
            let right_mount = roll * Vector::new(56.0, 76.0, -20.0);
            spec.position = if roll_deg == 0.0 {
                [0.0, 0.0, eq_z]
            } else {
                [0.0, 0.0, 38.0 - right_mount.z]
            };
            spec.rotation = [roll.x, roll.y, roll.z, roll.w];
            let vid = VEHICLE_PHYS_ID_BASE + 143;
            let mount_world = [
                spec.position[0] + right_mount.x,
                spec.position[1] + right_mount.y,
                spec.position[2] + right_mount.z,
            ];
            let dir = -(roll * Vector::Z);
            w.add_vehicle(vid, spec).unwrap();
            assert!(
                w.queries_no_hitvol()
                    .ray(mount_world, [dir.x, dir.y, dir.z], 80.0, &Filter { exclude: vec![Key::Ref(vid)], ..Filter::default() })
                    .is_none(),
                "precondition: center ray at roll={roll_deg} deg must miss into the 6 u void crack"
            );
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(
                st.wheels[1].grounded,
                "transverse 6 u void seam must stay grounded at roll={roll_deg} deg"
            );
        }

        // 3. A rolled car whose wheel cast points into a vertical wall face (normal.z == 0) must
        //    not ground off the vertical face via the single-ray fallback.
        {
            let mut w = PhysWorld::new(PhysParams::default());
            // Vertical wall face at x = -40 (z = 0..200), no floor underneath.
            w.add_ref(
                &RefPose { form_id: 6, position: [-60.0, 0.0, 100.0], rotation: id_rot, scale: 1.0 },
                &[static_box([20.0, 600.0, 100.0], layers::STATIC)],
            );
            w.update_queries();
            let (mut spec, _) = calibrated_wheeled_spec(1200.0);
            // Roll +55 deg so -up_w = (-sin 55, 0, -cos 55) points left-and-down into x = -40.
            let roll = Rotation::from_axis_angle(Vector::Y, 55.0_f32.to_radians());
            spec.position = [20.0, 0.0, 100.0];
            spec.rotation = [roll.x, roll.y, roll.z, roll.w];
            let left_mount = roll * Vector::new(-56.0, 76.0, -20.0);
            let mount_world = [
                spec.position[0] + left_mount.x,
                spec.position[1] + left_mount.y,
                spec.position[2] + left_mount.z,
            ];
            let dir = -(roll * Vector::Z);
            let vid = VEHICLE_PHYS_ID_BASE + 144;
            w.add_vehicle(vid, spec).unwrap();
            let raw_hit = w.queries_no_hitvol().ray(
                mount_world,
                [dir.x, dir.y, dir.z],
                48.0,
                &Filter { exclude: vec![Key::Ref(vid)], ..Filter::default() },
            );
            assert!(
                raw_hit.is_some_and(|h| h.normal[2] < 0.1),
                "precondition: tilted wheel ray must strike the vertical wall face, got {raw_hit:?}"
            );
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(
                st.wheels.iter().all(|wh| !wh.grounded),
                "tilted wheel ray striking a vertical wall face must not ground"
            );
        }
    }
    #[test]
    fn buggy_drop_120_units_compresses_without_bottoming_out() {
        let mut w = flat_ground_world();
        let half_ext_z = 28.0_f32;
        let eq_comp_u = ((900.0_f32 * 9.81 / 4.0) / 24_000.0) * w.params.units_per_metre;
        let eq_z = 20.0 + 24.0 + 22.0 - eq_comp_u;
        let start_z = eq_z + 120.0;
        let vid = VEHICLE_PHYS_ID_BASE + 134;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Wheeled,
                mass: 900.0,
                half_extents: [52.0, 96.0, half_ext_z],
                com_offset: [0.0, 0.0, -8.0],
                wheels: buggy_wheels(),
                tuning: VehicleTuning::default(),
                position: [0.0, 0.0, start_z],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .unwrap();

        let mut min_clearance = f32::INFINITY;
        let mut max_z = start_z;
        let mut saw_airborne = false;
        let mut saw_grounded = false;
        let mut impacts = Vec::new();
        for _ in 0..240 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            if st.wheels.iter().all(|wh| !wh.grounded) {
                saw_airborne = true;
            }
            if st.wheels.iter().any(|wh| wh.grounded) {
                saw_grounded = true;
            }
            min_clearance = min_clearance.min(st.pos[2] - half_ext_z);
            max_z = max_z.max(st.pos[2]);
            impacts.extend(w.drain_vehicle_impacts());
        }
        let settled = w.vehicle_state(vid).unwrap();
        assert!(saw_airborne && saw_grounded, "buggy must transition from airborne to grounded");
        assert!(
            min_clearance > 2.0,
            "120-unit drop must compress on suspension without bottoming out chassis: min_clearance={min_clearance:.2}u"
        );
        assert!(
            impacts.is_empty(),
            "clean suspension landing must not fire chassis impact events, got {}",
            impacts.len()
        );
        assert!(
            max_z < start_z + 2.0,
            "landing must not bounce above drop height: max_z={max_z:.2}, start_z={start_z:.2}"
        );
        assert!(
            quat_up_z(settled.rot) > 0.98 && (settled.linear_vel[2] * w.k).abs() < 0.1,
            "buggy must settle upright: up_z={:.3}, vz={:.3} m/s",
            quat_up_z(settled.rot),
            settled.linear_vel[2] * w.k
        );
    }

    #[test]
    fn two_cars_side_by_side_do_not_lift_each_other() {
        let mut w = flat_ground_world();
        let (mut left_spec, eq_z) = calibrated_wheeled_spec(1200.0);
        let (mut right_spec, _) = calibrated_wheeled_spec(1200.0);
        // Side-by-side spacing puts each neighbor inside the outer sphere-sweep radius.
        left_spec.position = [-58.0, 0.0, eq_z];
        right_spec.position = [58.0, 0.0, eq_z];
        let v_left = VEHICLE_PHYS_ID_BASE + 131;
        let v_right = VEHICLE_PHYS_ID_BASE + 132;
        w.add_vehicle(v_left, left_spec).unwrap();
        w.add_vehicle(v_right, right_spec).unwrap();
        for _ in 0..120 {
            w.step();
            for vid in [v_left, v_right] {
                let st = w.vehicle_state(vid).unwrap();
                assert!(
                    st.pos[2] < eq_z + 10.0,
                    "vehicle {vid:x} lifted by neighbor: z={:.2}, eq_z={eq_z:.2}",
                    st.pos[2]
                );
            }
        }
    }

    #[test]
    fn p16_independent_four_wheel_suspension_on_uneven_bump() {
        let mut w = flat_ground_world();
        // Raised static collider step under the front-left wheel path only (z = 0..12 u).
        let bump = static_box([28.0, 100.0, 6.0], layers::GROUND);
        w.add_ref(
            &RefPose {
                form_id: 2,
                position: [-56.0, 195.0, 6.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[bump],
        );
        w.update_queries();

        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 116;
        w.add_vehicle(vid, spec).unwrap();

        // Settle on flat ground before driving FL onto the step.
        for _ in 0..90 {
            w.step();
        }
        let mut saw_spin_advance = false;
        let mut prev_travel = [0.0f32; 4];
        let mut prev_spin = [0.0f32; 4];
        let mut initialized = false;
        let mut saw_travel_change = false;
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.35, ..Default::default() });
        for _ in 0..240 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|v| v.is_finite()), "non-finite pos during climb");
            assert!(st.rot.iter().all(|v| v.is_finite()), "non-finite rot during climb");
            assert!(quat_up_z(st.rot) > 0.90, "chassis must not flip during bump climb");

            let fwd_mps = fwd_speed_mps(&st, w.params.units_per_metre);
            for (i, wh) in st.wheels.iter().enumerate().take(4) {
                assert!(wh.travel.is_finite() && wh.spin_rad.is_finite());
                if initialized {
                    if wh.grounded && fwd_mps > 0.25 {
                        assert!(
                            wh.spin_rad > prev_spin[i],
                            "wheel {i} spin must advance monotonically while driving: prev={}, curr={}",
                            prev_spin[i],
                            wh.spin_rad
                        );
                        saw_spin_advance = true;
                    }
                    if (wh.travel - prev_travel[i]).abs() > 1e-3 {
                        saw_travel_change = true;
                    }
                }
                prev_travel[i] = wh.travel;
                prev_spin[i] = wh.spin_rad;
            }
            initialized = true;
            if st.pos[1] >= 60.0 {
                break;
            }
        }
        assert!(saw_spin_advance, "expected monotonic spin progression while driving");
        assert!(saw_travel_change, "expected travel change during climb");
        w.set_vehicle_controls(vid, VehicleControls { brake: 1.0, handbrake: true, ..Default::default() });
        for _ in 0..120 {
            w.step();
        }

        let st = w.vehicle_state(vid).unwrap();
        assert!(st.pos.iter().all(|v| v.is_finite()));
        assert!(st.rot.iter().all(|v| v.is_finite()));
        assert!(st.linear_vel.iter().all(|v| v.is_finite()));
        assert!(st.angular_vel.iter().all(|v| v.is_finite()));
        assert!(quat_up_z(st.rot) > 0.95, "chassis must settle upright, up.z={}", quat_up_z(st.rot));

        let fl = &st.wheels[0];
        let fr = &st.wheels[1];
        assert!(fl.grounded && fr.grounded, "both front wheels must stay grounded: fl={fl:?}, fr={fr:?}");
        assert!(
            fl.contact_pos[2] > fr.contact_pos[2] + 8.0,
            "FL must rest on raised step ({:.2}) while FR stays on flat ground ({:.2})",
            fl.contact_pos[2],
            fr.contact_pos[2]
        );
        assert!(
            fl.travel > fr.travel + 0.08,
            "FL wheel must compress significantly more than FR: fl={:.3}, fr={:.3}",
            fl.travel,
            fr.travel
        );

        // Rear-corner companion check: raised static collider step under RL only (z = 0..12 u).
        let mut rw = flat_ground_world();
        let rear_bump = static_box([28.0, 32.0, 6.0], layers::GROUND);
        rw.add_ref(
            &RefPose {
                form_id: 3,
                position: [-56.0, -76.0, 6.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[rear_bump],
        );
        rw.update_queries();
        let (mut rspec, req_z) = calibrated_wheeled_spec(1200.0);
        rspec.position = [0.0, 0.0, req_z + 6.0];
        let rvid = VEHICLE_PHYS_ID_BASE + 117;
        rw.add_vehicle(rvid, rspec).unwrap();
        for _ in 0..180 {
            rw.step();
        }
        let rst = rw.vehicle_state(rvid).unwrap();
        assert!(rst.pos.iter().all(|v| v.is_finite()));
        assert!(rst.rot.iter().all(|v| v.is_finite()));
        assert!(rst.linear_vel.iter().all(|v| v.is_finite()));
        assert!(rst.angular_vel.iter().all(|v| v.is_finite()));
        assert!(quat_up_z(rst.rot) > 0.95, "rear-bump chassis must settle upright, up.z={}", quat_up_z(rst.rot));
        let rl = &rst.wheels[2];
        let rr = &rst.wheels[3];
        assert!(rl.grounded && rr.grounded, "both rear wheels must stay grounded: rl={rl:?}, rr={rr:?}");
        assert!(
            rl.contact_pos[2] > rr.contact_pos[2] + 8.0,
            "RL must rest on raised step ({:.2}) while RR stays on flat ground ({:.2})",
            rl.contact_pos[2],
            rr.contact_pos[2]
        );
        assert!(
            rl.travel > rr.travel + 0.08,
            "RL wheel must compress significantly more than RR: rl={:.3}, rr={:.3}",
            rl.travel,
            rr.travel
        );
    }

    #[test]
    fn p17_bike_leans_into_turn_without_propping_upright() {
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 118;
        w.add_vehicle(
            vid,
            VehicleSpawnSpec {
                drive_kind: DriveKind::Bike,
                mass: 300.0,
                half_extents: [18.0, 65.0, 24.0],
                com_offset: [0.0, 0.0, -8.0],
                wheels: vec![
                    WheelSpec {
                        mount: [0.0, 52.0, -14.0],
                        radius: 20.0,
                        travel: 18.0,
                        stiffness: 15_000.0,
                        damping: 2_200.0,
                        steerable: true,
                        driven: false,
                        max_steer_rad: 0.5,
                        grip: 1.8,
                    },
                    WheelSpec {
                        mount: [0.0, -52.0, -14.0],
                        radius: 20.0,
                        travel: 18.0,
                        stiffness: 15_000.0,
                        damping: 2_200.0,
                        steerable: false,
                        driven: true,
                        max_steer_rad: 0.0,
                        grip: 1.8,
                    },
                ],
                tuning: VehicleTuning {
                    engine_force: 7_500.0,
                    brake_force: 9_000.0,
                    bike_lean_max_rad: 0.50,
                    ..Default::default()
                },
                position: [0.0, 0.0, 48.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
        .expect("spawn bike");

        let mut max_right_roll = 0.0f32;
        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, steer: 1.0, ..Default::default() });
        for _ in 0..120 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|x| x.is_finite()) && st.rot.iter().all(|x| x.is_finite()));
            let roll = quat_roll_rad(st.rot);
            max_right_roll = max_right_roll.max(roll);
        }
        assert!(
            max_right_roll >= 0.22,
            "bike must visibly lean into right turn (>= 0.22 rad), got max_right_roll={max_right_roll:.3}"
        );

        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.6, steer: 0.0, ..Default::default() });
        for _ in 0..120 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|x| x.is_finite()) && st.rot.iter().all(|x| x.is_finite()));
        }
        let recovered_roll = quat_roll_rad(w.vehicle_state(vid).unwrap().rot);
        assert!(
            recovered_roll.abs() < 0.10,
            "bike must recover upright after centering steer, got roll={recovered_roll:.3}"
        );
    }

    #[test]
    fn p18_curb_bump_absorbed_without_launch_or_flip() {
        let mut w = flat_ground_world();
        // 10-unit-high full-lane curb step collider starting at y = 500 u.
        let curb = static_box([400.0, 200.0, 5.0], layers::GROUND);
        w.add_ref(
            &RefPose {
                form_id: 4,
                position: [0.0, 700.0, 5.0],
                rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
            },
            &[curb],
        );
        w.update_queries();

        let (spec, _) = calibrated_wheeled_spec(1200.0);
        let vid = VEHICLE_PHYS_ID_BASE + 119;
        w.add_vehicle(vid, spec).unwrap();

        for _ in 0..60 {
            w.step();
        }
        let k = w.k;
        let mut prev_travels = [0.0f32; 4];
        let mut max_travel_delta = 0.0f32;
        let mut max_vz_mps = f32::NEG_INFINITY;
        let mut min_up_z = 1.0f32;

        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, ..Default::default() });
        let mut initialized = false;
        for _ in 0..180 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|v| v.is_finite()), "non-finite pos crossing curb");
            assert!(st.rot.iter().all(|v| v.is_finite()), "non-finite rot crossing curb");
            let up_z = quat_up_z(st.rot);
            let vz_mps = st.linear_vel[2] * k;
            min_up_z = min_up_z.min(up_z);
            max_vz_mps = max_vz_mps.max(vz_mps);
            if initialized {
                for (i, wh) in st.wheels.iter().enumerate() {
                    max_travel_delta = max_travel_delta.max((wh.travel - prev_travels[i]).abs());
                    prev_travels[i] = wh.travel;
                }
            } else {
                for (i, wh) in st.wheels.iter().enumerate() {
                    prev_travels[i] = wh.travel;
                }
                initialized = true;
            }
            if st.pos[1] > 950.0 {
                break;
            }
        }
        let final_st = w.vehicle_state(vid).unwrap();
        assert!(
            final_st.pos[1] > 550.0,
            "vehicle must drive onto/over the 10-unit curb, got y={:.1}",
            final_st.pos[1]
        );
        assert!(
            min_up_z > 0.85,
            "chassis must stay upright crossing curb, min up.z={min_up_z:.3}"
        );
        assert!(
            max_vz_mps < 3.0,
            "curb must not launch chassis vertically, max vz={max_vz_mps:.3} m/s"
        );
        assert!(
            max_travel_delta > 0.5,
            "wheels must articulate over curb step, max_travel_delta={max_travel_delta:.3}"
        );
    }

    #[test]
    fn p19_bike_wheelie_uses_rear_mount_geometry_regardless_of_wheel_order() {
        let make_reversed_bike = || VehicleSpawnSpec {
            drive_kind: DriveKind::Bike,
            mass: 300.0,
            half_extents: [18.0, 65.0, 24.0],
            com_offset: [0.0, 0.0, -8.0],
            // Deliberately reversed declaration order: [rear, front].
            wheels: vec![
                WheelSpec {
                    mount: [0.0, -52.0, -14.0],
                    radius: 20.0,
                    travel: 18.0,
                    stiffness: 15_000.0,
                    damping: 2_200.0,
                    steerable: false,
                    driven: true,
                    max_steer_rad: 0.0,
                    grip: 1.8,
                },
                WheelSpec {
                    mount: [0.0, 52.0, -14.0],
                    radius: 20.0,
                    travel: 18.0,
                    stiffness: 15_000.0,
                    damping: 2_200.0,
                    steerable: true,
                    driven: false,
                    max_steer_rad: 0.5,
                    grip: 1.8,
                },
            ],
            tuning: VehicleTuning {
                engine_force: 7_500.0,
                brake_force: 9_000.0,
                bike_lean_max_rad: 0.50,
                ..Default::default()
            },
            position: [0.0, 0.0, 48.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };

        let quat_pitch_rad = |rot: [f32; 4]| {
            let q = Rotation::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
            (q * Vector::Y).z.clamp(-1.0, 1.0).asin()
        };

        // 1. Front-only contact must NOT trigger wheelie pitch-up torque even though the front
        // wheel is last in spec.wheels.
        let run_front_only = |lift: f32| {
            let mut w = PhysWorld::new(PhysParams::default());
            // Ledge solely beneath the front wheel (y in [20, 120]); rear wheel (y = -52) hangs free.
            let ledge = static_box([120.0, 50.0, 4.0], layers::GROUND);
            w.add_ref(
                &RefPose {
                    form_id: 1,
                    position: [0.0, 70.0, -4.0],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
                &[ledge],
            );
            w.update_queries();
            let vid = VEHICLE_PHYS_ID_BASE + 126;
            w.add_vehicle(vid, make_reversed_bike()).unwrap();
            w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, lift, ..Default::default() });
            for _ in 0..8 {
                w.step();
            }
            w.vehicle_state(vid).unwrap()
        };
        let st_no_lift = run_front_only(0.0);
        let st_with_lift = run_front_only(1.0);
        assert!(
            !st_with_lift.wheels[0].grounded && st_with_lift.wheels[1].grounded,
            "fixture must have rear airborne and front grounded: {:?}",
            st_with_lift.wheels
        );
        let dummy_spec = make_reversed_bike();
        assert!(!rear_wheel_grounded(&dummy_spec.wheels, &[None, None]));
        let pitch_no_lift = quat_pitch_rad(st_no_lift.rot);
        let pitch_with_lift = quat_pitch_rad(st_with_lift.rot);
        assert!(
            (pitch_with_lift - pitch_no_lift).abs() < 1e-4,
            "front-only contact must not trigger wheelie torque: with_lift={pitch_with_lift:.5}, no_lift={pitch_no_lift:.5}"
        );

        // 2. Rear-wheel contact with throttle > 0.75 and lift > 0.1 cleanly pitches the nose up
        // within safe bounded angle.
        let mut w = flat_ground_world();
        let vid = VEHICLE_PHYS_ID_BASE + 126;
        w.add_vehicle(vid, make_reversed_bike()).unwrap();
        for _ in 0..40 {
            w.step();
        }
        let mut max_pitch = 0.0f32;
        w.set_vehicle_controls(vid, VehicleControls { throttle: 1.0, lift: 1.0, ..Default::default() });
        for _ in 0..90 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|v| v.is_finite()) && st.rot.iter().all(|v| v.is_finite()));
            max_pitch = max_pitch.max(quat_pitch_rad(st.rot));
        }
        assert!(
            max_pitch >= 0.12,
            "reversed-order bike must pitch nose up on wheelie with rear grounded, max_pitch={max_pitch:.3}"
        );
        assert!(
            max_pitch <= WHEELIE_CEILING_RAD + 0.12,
            "wheelie pitch must stay bounded and never loop backwards, max_pitch={max_pitch:.3}"
        );

        // 3. Releasing lift returns the front wheel smoothly back to level.
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.3, lift: 0.0, ..Default::default() });
        for _ in 0..120 {
            w.step();
            let st = w.vehicle_state(vid).unwrap();
            assert!(st.pos.iter().all(|v| v.is_finite()) && st.rot.iter().all(|v| v.is_finite()));
        }
        let settled_st = w.vehicle_state(vid).unwrap();
        let settled_pitch = quat_pitch_rad(settled_st.rot);
        assert!(
            settled_pitch.abs() < 0.08,
            "releasing lift must return bike to level, settled_pitch={settled_pitch:.3}"
        );
        assert!(
            settled_st.wheels[0].grounded && settled_st.wheels[1].grounded,
            "both wheels must settle grounded after wheelie release: {:?}",
            settled_st.wheels
        );
    }

    #[test]
    fn p20_broken_road_seams_absorbed_smoothly_without_chassis_jolt() {
        let mut w = PhysWorld::new(PhysParams::default());
        let id_rot = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let mut form_id = 1u32;
        let mut add_slab = |x0: f32, x1: f32, y0: f32, y1: f32, top_z: f32, depth: f32| {
            let hx = (x1 - x0) * 0.5;
            let hy = (y1 - y0) * 0.5;
            let hz = depth * 0.5;
            let slab = static_box([hx, hy, hz], layers::GROUND);
            w.add_ref(
                &RefPose {
                    form_id,
                    position: [x0 + hx, y0 + hy, top_z - hz],
                    rotation: id_rot,
                    scale: 1.0,
                },
                &[slab],
            );
            form_id += 1;
        };

        // Sub-base floor 8 game units beneath z = 0 so every gap is a sharp 8-unit-deep crack.
        add_slab(-1000.0, 1000.0, -400.0, 2600.0, -8.0, 40.0);
        // Road slabs separated by 6-unit-wide sharp cracks and alternating 4-unit vertical lips.
        add_slab(-400.0, 400.0, -200.0, 400.0, 0.0, 20.0);
        add_slab(-400.0, 400.0, 406.0, 620.0, 4.0, 24.0);
        add_slab(-400.0, 400.0, 626.0, 840.0, 0.0, 20.0);
        add_slab(-400.0, 400.0, 846.0, 1060.0, 4.0, 24.0);
        // Split-lane seam with a 6-unit longitudinal gap and 4-unit height step between left/right wheels.
        add_slab(-400.0, -3.0, 1066.0, 1280.0, 0.0, 20.0);
        add_slab(3.0, 400.0, 1066.0, 1280.0, 4.0, 24.0);
        add_slab(-400.0, 400.0, 1286.0, 2400.0, 0.0, 20.0);
        w.update_queries();

        let (mut spec, eq_z) = calibrated_wheeled_spec(1200.0);
        spec.position = [0.0, 0.0, eq_z + 1.0];
        let vid = VEHICLE_PHYS_ID_BASE + 127;
        w.add_vehicle(vid, spec).expect("spawn car");

        // Settle onto flat slab 0 first.
        for _ in 0..60 {
            w.step();
        }

        // Cruise straight across the broken road at ~14 m/s.
        let bh = w.vehicles[&vid].body;
        w.w.bodies
            .get_mut(bh)
            .expect("vehicle body")
            .set_linvel(Vector::new(0.0, 14.0, 0.0), true);
        w.set_vehicle_controls(vid, VehicleControls { throttle: 0.28, ..Default::default() });

        let quat_pitch_rad = |rot: [f32; 4]| {
            let q = Rotation::from_xyzw(rot[0], rot[1], rot[2], rot[3]);
            (q * Vector::Y).z.clamp(-1.0, 1.0).asin()
        };

        let k = w.k;
        let mut max_vz_mps = 0.0f32;
        let mut max_abs_roll = 0.0f32;
        let mut max_abs_pitch = 0.0f32;
        let mut min_up_z = 1.0f32;
        let mut airborne_steps_on_seams = 0usize;

        for _ in 0..120 {
            w.step();
            let st = w.vehicle_state(vid).expect("vehicle state");
            assert!(
                st.pos.iter().all(|v| v.is_finite())
                    && st.rot.iter().all(|v| v.is_finite())
                    && st.linear_vel.iter().all(|v| v.is_finite())
                    && st.angular_vel.iter().all(|v| v.is_finite()),
                "non-finite state crossing broken road: pos={:?} rot={:?} lv={:?} av={:?}",
                st.pos,
                st.rot,
                st.linear_vel,
                st.angular_vel
            );

            let vz_mps = (st.linear_vel[2] * k).abs();
            let roll = quat_roll_rad(st.rot).abs();
            let pitch = quat_pitch_rad(st.rot).abs();
            let up_z = quat_up_z(st.rot);

            max_vz_mps = max_vz_mps.max(vz_mps);
            max_abs_roll = max_abs_roll.max(roll);
            max_abs_pitch = max_abs_pitch.max(pitch);
            min_up_z = min_up_z.min(up_z);

            if st.pos[1] >= 300.0
                && st.pos[1] <= 1450.0
                && !st.wheels.iter().all(|wh| wh.grounded)
            {
                airborne_steps_on_seams += 1;
            }
            if st.pos[1] > 1500.0 {
                break;
            }
        }

        let final_st = w.vehicle_state(vid).expect("final state");
        assert!(
            final_st.pos[1] > 1400.0,
            "car must cross the full broken road section at ~14 m/s, got y={:.1}",
            final_st.pos[1]
        );
        assert_eq!(
            airborne_steps_on_seams, 0,
            "all wheels must maintain smooth contact across 6u cracks and 4u lips"
        );
        assert!(
            max_vz_mps < 1.2,
            "chassis peak vertical velocity must stay < 1.2 m/s, got {max_vz_mps:.3}"
        );
        assert!(
            max_abs_roll < 0.18,
            "roll must stay < 0.18 rad across broken road seams, got {max_abs_roll:.3}"
        );
        assert!(
            max_abs_pitch < 0.18,
            "pitch must stay < 0.18 rad across broken road seams, got {max_abs_pitch:.3}"
        );
        assert!(
            min_up_z > 0.95,
            "chassis must remain upright with zero flips, min up.z={min_up_z:.3}"
        );
    }
}
