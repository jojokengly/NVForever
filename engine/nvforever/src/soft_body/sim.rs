//! Soft-body spring oscillators and camera/crowd budgeting.
//!
//! Operates in bone-local Bevy space (`+X` right, `+Y` up, `-Z` forward) with internal
//! substepping at `<= 1/120 s` and soft `tanh` saturation so sudden hits, turns, or death
//! transitions never snap, twist, or produce non-finite transforms.

use bevy::prelude::*;
use std::collections::HashMap;
use std::f32::consts::TAU;

/// Maximum input acceleration magnitudes before soft saturation (game units/s² and rad/s²).
const MAX_LINEAR_ACCEL: f32 = 2500.0;
const MAX_ANGULAR_ACCEL: f32 = 40.0;
/// Maximum substep duration in seconds (`120 Hz`).
const MAX_SUBSTEP: f32 = 1.0 / 120.0;
/// Gravity hang angle per `1.0` unit of `sag` (radians; `1.0` ≈ 20°).
const SAG_DEG_PER_UNIT: f32 = 20.0;
/// Maximum bounce-oscillator twist angle in radians.
const MAX_TWIST_RAD: f32 = 25.0 * (std::f32::consts::PI / 180.0);

/// Tuning parameters for the primary oscillator and its front-tip response.
#[derive(Debug, Clone, Copy)]
pub struct PrimarySimParams {
    pub frequency: f32,
    pub damping: f32,
    pub side_damping: f32,
    pub max_angle_deg: f32,
    pub motion: f32,
    pub turn: f32,
    pub sag: f32,
    pub swirl: f32,
    pub swirl_damping: f32,
    pub bounce: f32,
    pub bounce_frequency: f32,
    pub bounce_damping: f32,
    pub max_bounce: f32,
    pub front: f32,
    pub spread: f32,
    pub lock_scale: bool,
}

impl Default for PrimarySimParams {
    fn default() -> Self {
        Self {
            frequency: 2.2,
            damping: 0.35,
            side_damping: 0.45,
            max_angle_deg: 25.0,
            motion: 1.0,
            turn: 1.0,
            sag: 0.5,
            swirl: 0.35,
            swirl_damping: 0.6,
            bounce: 0.6,
            bounce_frequency: 3.0,
            bounce_damping: 0.4,
            max_bounce: 3.0,
            front: 0.5,
            spread: 0.6,
            lock_scale: false,
        }
    }
}

/// Tuning parameters for secondary and male primary bounce/twist oscillators.
#[derive(Debug, Clone, Copy)]
pub struct BounceSimParams {
    pub motion: f32,
    pub frequency: f32,
    pub damping: f32,
    pub max_shift: f32,
    pub swirl: f32,
    pub twist: f32,
}

impl Default for BounceSimParams {
    fn default() -> Self {
        Self {
            motion: 1.0,
            frequency: 3.2,
            damping: 0.45,
            max_shift: 2.0,
            swirl: 0.25,
            twist: 0.4,
        }
    }
}

/// Persistent oscillator state for a single primary (left or right).
#[derive(Debug, Clone, Default)]
pub struct PrimaryOscillator {
    /// Primary 2-axis swing angles (radians): pitch around local `+X`, yaw around local `+Y`.
    pub pitch: f32,
    pub yaw: f32,
    /// Primary angular velocities (rad/s).
    pub pitch_vel: f32,
    pub yaw_vel: f32,
    /// 3D translational bounce offset and velocity (game units, game units/s).
    pub bounce_pos: Vec3,
    pub bounce_vel: Vec3,
    /// Filtered oval swirl cross-coupling velocity `(pitch_coupling, yaw_coupling)`.
    pub swirl_vel: Vec2,
    /// Secondary front-tip lag angle `(pitch, yaw)` relative to the primary bone.
    pub front_angle: Vec2,
    pub front_vel: Vec2,
    /// Smoothed squish amount (`0..=1`) and local compression axis.
    pub squish_amount: f32,
    pub squish_axis_local: Vec3,
}

/// Persistent oscillator state for a single secondary or male primary channel.
#[derive(Debug, Clone, Default)]
pub struct BounceOscillator {
    pub pos: Vec3,
    pub vel: Vec3,
    pub twist: Vec3,
    pub twist_vel: Vec3,
}

/// Per-actor soft-body simulation state across frames.
#[derive(Debug, Clone, Default)]
pub struct ActorSoftBodyState {
    pub prev_spine2: Option<Transform>,
    pub prev_pelvis: Option<Transform>,
    pub prev_spine2_vel: Vec3,
    pub prev_pelvis_vel: Vec3,
    pub prev_was_dead: bool,
    pub primary_l: PrimaryOscillator,
    pub primary_r: PrimaryOscillator,
    pub secondary_l: BounceOscillator,
    pub secondary_r: BounceOscillator,
    pub male_primary_l: BounceOscillator,
    pub male_primary_r: BounceOscillator,
    pub initialized: bool,
}

/// Local-space bone delta produced by [`step_primary_oscillator`].
#[derive(Debug, Clone, Copy)]
pub struct PrimaryBoneDelta {
    pub primary_rot: Quat,
    pub primary_offset: Vec3,
    pub primary_scale: Vec3,
    pub front_rot: Quat,
    pub front_offset: Vec3,
}

impl Default for PrimaryBoneDelta {
    fn default() -> Self {
        Self {
            primary_rot: Quat::IDENTITY,
            primary_offset: Vec3::ZERO,
            primary_scale: Vec3::ONE,
            front_rot: Quat::IDENTITY,
            front_offset: Vec3::ZERO,
        }
    }
}

/// Local-space bone delta produced by [`step_bounce_oscillator`].
#[derive(Debug, Clone, Copy)]
pub struct BounceBoneDelta {
    pub rot: Quat,
    pub offset: Vec3,
}

impl Default for BounceBoneDelta {
    fn default() -> Self {
        Self {
            rot: Quat::IDENTITY,
            offset: Vec3::ZERO,
        }
    }
}

/// Candidate actor evaluated for soft-body crowd budgeting.
#[derive(Debug, Clone, Copy)]
pub struct BudgetCandidate {
    pub entity: Entity,
    pub is_player: bool,
    pub is_female: bool,
    pub is_fallen: bool,
    pub is_moving_fallen: bool,
    pub distance_to_camera: f32,
    pub in_view: bool,
    pub has_primary: bool,
    pub has_secondary: bool,
    pub has_male_primary: bool,
    pub has_male_secondary: bool,
}

/// Per-category crowd simulation caps and cutoff distance.
#[derive(Debug, Clone, Copy)]
pub struct BudgetLimits {
    pub max_distance: f32,
    pub closest_primary: u32,
    pub closest_secondary: u32,
    pub closest_men: u32,
    pub closest_male_secondary: u32,
    pub closest_fallen_primary: u32,
    pub closest_fallen_secondary: u32,
    pub closest_fallen_men: u32,
    pub closest_fallen_male_secondary: u32,
}

impl Default for BudgetLimits {
    fn default() -> Self {
        Self {
            max_distance: 2000.0,
            closest_primary: 8,
            closest_secondary: 8,
            closest_men: 4,
            closest_male_secondary: 4,
            closest_fallen_primary: 4,
            closest_fallen_secondary: 4,
            closest_fallen_men: 2,
            closest_fallen_male_secondary: 2,
        }
    }
}

/// Which soft-body regions are active for a given actor this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActiveMasks {
    pub primary: bool,
    pub secondary: bool,
    pub male_primary: bool,
    pub male_secondary: bool,
}

#[inline]
fn sanitize_f32(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

#[inline]
fn sanitize_vec3(v: Vec3) -> Vec3 {
    if v.is_finite() {
        v
    } else {
        Vec3::ZERO
    }
}

#[inline]
fn soft_clamp(x: f32, limit: f32) -> f32 {
    let x = sanitize_f32(x);
    if !limit.is_finite() || limit <= 1e-6 {
        return 0.0;
    }
    limit * (x / limit).tanh()
}

#[inline]
fn soft_clamp_vec3(v: Vec3, limit: f32) -> Vec3 {
    let v = sanitize_vec3(v);
    if !limit.is_finite() || limit <= 1e-6 {
        return Vec3::ZERO;
    }
    let len = v.length();
    if len <= 1e-6 {
        return Vec3::ZERO;
    }
    v * (soft_clamp(len, limit) / len)
}

fn sanitize_primary_state(osc: &mut PrimaryOscillator) {
    osc.pitch = sanitize_f32(osc.pitch);
    osc.yaw = sanitize_f32(osc.yaw);
    osc.pitch_vel = sanitize_f32(osc.pitch_vel);
    osc.yaw_vel = sanitize_f32(osc.yaw_vel);
    osc.bounce_pos = sanitize_vec3(osc.bounce_pos);
    osc.bounce_vel = sanitize_vec3(osc.bounce_vel);
    if !osc.swirl_vel.is_finite() {
        osc.swirl_vel = Vec2::ZERO;
    }
    if !osc.front_angle.is_finite() {
        osc.front_angle = Vec2::ZERO;
    }
    if !osc.front_vel.is_finite() {
        osc.front_vel = Vec2::ZERO;
    }
    osc.squish_amount = sanitize_f32(osc.squish_amount).clamp(0.0, 0.9);
    osc.squish_axis_local = sanitize_vec3(osc.squish_axis_local);
}

fn sanitize_bounce_state(osc: &mut BounceOscillator) {
    osc.pos = sanitize_vec3(osc.pos);
    osc.vel = sanitize_vec3(osc.vel);
    osc.twist = sanitize_vec3(osc.twist);
    osc.twist_vel = sanitize_vec3(osc.twist_vel);
}

fn compute_primary_delta(osc: &PrimaryOscillator, params: &PrimarySimParams, contact_push: Vec3) -> PrimaryBoneDelta {
    let max_angle_rad = params.max_angle_deg.clamp(0.0, 85.0).to_radians();
    let disp_pitch = soft_clamp(osc.pitch, max_angle_rad);
    let disp_yaw = soft_clamp(osc.yaw, max_angle_rad);
    let primary_rot = Quat::from_rotation_x(disp_pitch) * Quat::from_rotation_y(disp_yaw);

    let max_bounce = params.max_bounce.max(0.0);
    let primary_offset = soft_clamp_vec3(osc.bounce_pos + sanitize_vec3(contact_push), max_bounce);

    let primary_scale = if params.lock_scale
        || osc.squish_amount <= 1e-5
        || osc.squish_axis_local.length_squared() <= 1e-6
    {
        Vec3::ONE
    } else {
        let axis = osc.squish_axis_local.normalize_or_zero();
        let c = osc.squish_amount.clamp(0.0, 0.85);
        let compress_factor = (1.0 - c).max(0.15);
        let widen_raw = (1.0 / compress_factor).sqrt();
        let widen_factor = 1.0 + (widen_raw - 1.0) * params.spread.max(0.0);
        let wx = axis.x * axis.x;
        let wy = axis.y * axis.y;
        let wz = axis.z * axis.z;
        Vec3::new(
            1.0 + wx * (compress_factor - 1.0) + (1.0 - wx) * (widen_factor - 1.0),
            1.0 + wy * (compress_factor - 1.0) + (1.0 - wy) * (widen_factor - 1.0),
            1.0 + wz * (compress_factor - 1.0) + (1.0 - wz) * (widen_factor - 1.0),
        )
    };

    let front_limit = max_angle_rad * 0.65;
    let front_p = soft_clamp(osc.front_angle.x, front_limit);
    let front_y = soft_clamp(osc.front_angle.y, front_limit);
    let front_rot = Quat::from_rotation_x(front_p) * Quat::from_rotation_y(front_y);
    let front_offset = osc.bounce_pos * (params.front.clamp(0.0, 2.0) * 0.12);

    PrimaryBoneDelta {
        primary_rot: if primary_rot.is_finite() {
            primary_rot.normalize()
        } else {
            Quat::IDENTITY
        },
        primary_offset: sanitize_vec3(primary_offset),
        primary_scale: if primary_scale.is_finite() {
            primary_scale
        } else {
            Vec3::ONE
        },
        front_rot: if front_rot.is_finite() {
            front_rot.normalize()
        } else {
            Quat::IDENTITY
        },
        front_offset: sanitize_vec3(front_offset),
    }
}

/// Advances one primary oscillator by `dt` seconds using internal substepping (`<= 1/120 s`).
///
/// `side_sign` should be `-1.0` for the left primary and `+1.0` for the right primary so oval
/// swirl has opposite mirror handedness on each side.
#[allow(clippy::too_many_arguments)]
pub fn step_primary_oscillator(
    osc: &mut PrimaryOscillator,
    dt: f32,
    side_sign: f32,
    local_linear_accel: Vec3,
    local_angular_accel: Vec3,
    local_gravity_dir: Vec3,
    contact_local_push: Vec3,
    contact_local_knock: Vec3,
    contact_compression: f32,
    contact_compress_dir_local: Vec3,
    params: &PrimarySimParams,
) -> PrimaryBoneDelta {
    sanitize_primary_state(osc);

    if !dt.is_finite() || dt <= 0.0 {
        return compute_primary_delta(osc, params, contact_local_push);
    }

    let clamped_dt = dt.min(0.05);
    let substeps = ((clamped_dt / MAX_SUBSTEP).ceil() as usize).clamp(1, 8);
    let h = clamped_dt / substeps as f32;

    let lin_acc = soft_clamp_vec3(local_linear_accel, MAX_LINEAR_ACCEL);
    let ang_acc = soft_clamp_vec3(local_angular_accel, MAX_ANGULAR_ACCEL);
    let grav_dir = {
        let g = sanitize_vec3(local_gravity_dir);
        if g.length_squared() > 1e-6 {
            g.normalize()
        } else {
            Vec3::NEG_Y
        }
    };
    let push = soft_clamp_vec3(contact_local_push, params.max_bounce.max(0.0) * 2.0);
    let knock = soft_clamp_vec3(contact_local_knock, 400.0);
    let target_comp = sanitize_f32(contact_compression).clamp(0.0, 0.85);
    let target_comp_dir = sanitize_vec3(contact_compress_dir_local).normalize_or_zero();

    let s_sign = if side_sign >= 0.0 { 1.0 } else { -1.0 };

    let omega_p = TAU * params.frequency.clamp(0.1, 20.0);
    let k_p = omega_p * omega_p;
    let c_vert = 2.0 * params.damping.clamp(0.0, 10.0) * omega_p;
    let c_side = 2.0 * params.side_damping.clamp(0.0, 10.0) * omega_p;

    let swirl_gain = params.swirl.clamp(0.0, 4.0);
    let swirl_c = 2.0 * params.swirl_damping.clamp(0.0, 10.0) * omega_p;

    let omega_b = TAU * params.bounce_frequency.clamp(0.1, 25.0);
    let k_b = omega_b * omega_b;
    let c_b = 2.0 * params.bounce_damping.clamp(0.0, 10.0) * omega_b;

    let omega_f = omega_p * 1.35;
    let k_f = omega_f * omega_f;
    let c_f = 2.0 * (params.damping.clamp(0.0, 10.0) * 0.7).max(0.08) * omega_f;

    let max_angle_rad = params.max_angle_deg.clamp(0.0, 85.0).to_radians();
    let windup_limit = (max_angle_rad * 2.0).max(0.1);

    // Gravity hang target (1.0 sag ≈ 20° lean along gravity projection).
    let sag_rad = params.sag.max(0.0) * SAG_DEG_PER_UNIT.to_radians();
    let target_pitch = grav_dir.y * sag_rad;
    let target_yaw = -grav_dir.x * sag_rad;

    // Convert linear/angular chest accelerations into inertial swing drive.
    let motion_scale = params.motion.max(0.0) * 0.012;
    let turn_scale = params.turn.max(0.0) * 0.6;
    let drive_pitch = -lin_acc.y * motion_scale - ang_acc.x * turn_scale;
    let drive_yaw = lin_acc.x * motion_scale - ang_acc.y * turn_scale;

    // Contact knock adds a brief angular & translational kick.
    let knock_pitch = knock.y * 0.04;
    let knock_yaw = -knock.x * 0.04;

    let bounce_gain = params.bounce.max(0.0);
    let bounce_drive = -lin_acc * (bounce_gain * 0.85) + knock * bounce_gain;
    let bounce_sag_target = grav_dir * (params.sag.max(0.0) * params.max_bounce.max(0.0) * 0.25);

    let front_gain = params.front.max(0.0);

    for _ in 0..substeps {
        // 1. Primary 2-axis swing spring with separate vertical and lateral damping.
        let acc_p = -k_p * (osc.pitch - target_pitch) - c_vert * osc.pitch_vel + drive_pitch + knock_pitch;
        let acc_y = -k_p * (osc.yaw - target_yaw) - c_side * osc.yaw_vel + drive_yaw + knock_yaw;

        osc.pitch_vel += acc_p * h;
        osc.yaw_vel += acc_y * h;

        // 2. Oval swirl cross-coupling with opposite handedness per side.
        if swirl_gain > 0.0 {
            let target_sx = -s_sign * osc.yaw_vel * swirl_gain;
            let target_sy = s_sign * osc.pitch_vel * swirl_gain;
            let blend = 1.0 - (-swirl_c * h).exp();
            osc.swirl_vel.x += (target_sx - osc.swirl_vel.x) * blend;
            osc.swirl_vel.y += (target_sy - osc.swirl_vel.y) * blend;
            let couple = (omega_p * 0.45).min(6.0);
            osc.pitch_vel += soft_clamp(osc.swirl_vel.x, 12.0) * couple * h;
            osc.yaw_vel += soft_clamp(osc.swirl_vel.y, 12.0) * couple * h;
        } else {
            let decay = (-swirl_c * h).exp();
            osc.swirl_vel *= decay;
        }

        // Prevent runaway angular velocity under extreme settings.
        osc.pitch_vel = soft_clamp(osc.pitch_vel, 25.0);
        osc.yaw_vel = soft_clamp(osc.yaw_vel, 25.0);

        osc.pitch = (osc.pitch + osc.pitch_vel * h).clamp(-windup_limit, windup_limit);
        osc.yaw = (osc.yaw + osc.yaw_vel * h).clamp(-windup_limit, windup_limit);

        // 3. 3D translational bounce spring.
        let bounce_target = bounce_sag_target + push * 0.5;
        let acc_b = -k_b * (osc.bounce_pos - bounce_target) - c_b * osc.bounce_vel + bounce_drive;
        osc.bounce_vel += acc_b * h;
        osc.bounce_vel = soft_clamp_vec3(osc.bounce_vel, 400.0);
        osc.bounce_pos += osc.bounce_vel * h;

        // 4. Secondary front-tip lag spring trailing behind primary swing velocity.
        let tip_drive = Vec2::new(-osc.pitch_vel, -osc.yaw_vel) * (front_gain * 4.0);
        let acc_f = -k_f * osc.front_angle - c_f * osc.front_vel + tip_drive;
        osc.front_vel += acc_f * h;
        osc.front_vel.x = soft_clamp(osc.front_vel.x, 25.0);
        osc.front_vel.y = soft_clamp(osc.front_vel.y, 25.0);
        osc.front_angle += osc.front_vel * h;

        // 5. Smooth squish compression amount and axis.
        let squish_blend = 1.0 - (-18.0 * h).exp();
        osc.squish_amount += (target_comp - osc.squish_amount) * squish_blend;
        if target_comp > 1e-4 && target_comp_dir != Vec3::ZERO {
            if osc.squish_axis_local.length_squared() <= 1e-6 {
                osc.squish_axis_local = target_comp_dir;
            } else {
                let blended = osc.squish_axis_local.lerp(target_comp_dir, squish_blend);
                let n = blended.normalize_or_zero();
                if n != Vec3::ZERO {
                    osc.squish_axis_local = n;
                }
            }
        }
    }

    sanitize_primary_state(osc);
    compute_primary_delta(osc, params, push)
}

/// Advances a 3D bounce-and-twist oscillator (used for secondary and male primary) by `dt`.
pub fn step_bounce_oscillator(
    osc: &mut BounceOscillator,
    dt: f32,
    side_sign: f32,
    local_linear_accel: Vec3,
    local_angular_accel: Vec3,
    contact_local_push: Vec3,
    params: &BounceSimParams,
) -> BounceBoneDelta {
    sanitize_bounce_state(osc);

    if !dt.is_finite() || dt <= 0.0 {
        let offset = soft_clamp_vec3(osc.pos + sanitize_vec3(contact_local_push), params.max_shift.max(0.0));
        let rot = Quat::from_euler(
            EulerRot::XYZ,
            soft_clamp(osc.twist.x, MAX_TWIST_RAD),
            soft_clamp(osc.twist.y, MAX_TWIST_RAD),
            soft_clamp(osc.twist.z, MAX_TWIST_RAD),
        );
        return BounceBoneDelta {
            rot: if rot.is_finite() { rot.normalize() } else { Quat::IDENTITY },
            offset,
        };
    }

    let clamped_dt = dt.min(0.05);
    let substeps = ((clamped_dt / MAX_SUBSTEP).ceil() as usize).clamp(1, 8);
    let h = clamped_dt / substeps as f32;

    let lin_acc = soft_clamp_vec3(local_linear_accel, MAX_LINEAR_ACCEL);
    let ang_acc = soft_clamp_vec3(local_angular_accel, MAX_ANGULAR_ACCEL);
    let push = soft_clamp_vec3(contact_local_push, params.max_shift.max(0.0) * 2.0);
    let s_sign = if side_sign >= 0.0 { 1.0 } else { -1.0 };

    let omega = TAU * params.frequency.clamp(0.1, 25.0);
    let k = omega * omega;
    let c = 2.0 * params.damping.clamp(0.0, 10.0) * omega;

    // Twist runs on a quicker spring (~1.6x base frequency).
    let omega_t = omega * 1.6;
    let k_t = omega_t * omega_t;
    let c_t = 2.0 * (params.damping.clamp(0.0, 10.0) * 0.8).max(0.1) * omega_t;

    let motion_drive = -lin_acc * (params.motion.max(0.0) * 0.85);
    let swirl_gain = params.swirl.clamp(0.0, 4.0);
    let twist_gain = params.twist.max(0.0);
    let twist_drive = -ang_acc * (twist_gain * 4.0);

    for _ in 0..substeps {
        let mut acc = -k * (osc.pos - push * 0.5) - c * osc.vel + motion_drive;
        if swirl_gain > 0.0 {
            // Gyroscopic cross-couple gives opposite-handed oval swirl on left vs right.
            let swirl_omega = (swirl_gain * omega * 0.35).min(omega * 0.9);
            acc.x += -s_sign * osc.vel.y * swirl_omega;
            acc.y += s_sign * osc.vel.x * swirl_omega;
        }
        osc.vel += acc * h;
        osc.vel = soft_clamp_vec3(osc.vel, 350.0);
        osc.pos += osc.vel * h;

        let t_drive = twist_drive + Vec3::new(-osc.vel.y, osc.vel.x, osc.vel.x * s_sign) * (twist_gain * 0.25);
        let acc_t = -k_t * osc.twist - c_t * osc.twist_vel + t_drive;
        osc.twist_vel += acc_t * h;
        osc.twist_vel = soft_clamp_vec3(osc.twist_vel, 25.0);
        osc.twist += osc.twist_vel * h;
    }

    sanitize_bounce_state(osc);

    let offset = soft_clamp_vec3(osc.pos + push, params.max_shift.max(0.0));
    let rot = Quat::from_euler(
        EulerRot::XYZ,
        soft_clamp(osc.twist.x, MAX_TWIST_RAD),
        soft_clamp(osc.twist.y, MAX_TWIST_RAD),
        soft_clamp(osc.twist.z, MAX_TWIST_RAD),
    );
    BounceBoneDelta {
        rot: if rot.is_finite() { rot.normalize() } else { Quat::IDENTITY },
        offset: sanitize_vec3(offset),
    }
}

/// Selects which actors and soft-body regions run this frame under distance, frustum, and
/// per-category crowd caps.
///
/// - Skips out-of-view actors (except the player) and actors beyond `max_distance`.
/// - Player always activates on top of NPC caps.
/// - Living women primary, living women secondary, and living men are capped separately.
/// - Moving fallen actors consume the fallen caps; resting corpses (`!is_moving_fallen`)
///   do not consume fallen cap slots.
pub fn select_active_actors(
    candidates: &[BudgetCandidate],
    limits: &BudgetLimits,
) -> HashMap<Entity, ActiveMasks> {
    let mut active: HashMap<Entity, ActiveMasks> = HashMap::new();
    let mut npcs: Vec<&BudgetCandidate> = Vec::with_capacity(candidates.len());

    for c in candidates {
        if (!c.is_player && !c.in_view) || c.distance_to_camera > limits.max_distance {
            continue;
        }
        if c.is_player {
            let mask = ActiveMasks {
                primary: c.has_primary,
                secondary: c.has_secondary,
                male_primary: c.has_male_primary,
                male_secondary: c.has_male_secondary,
            };
            if mask != ActiveMasks::default() {
                active.insert(c.entity, mask);
            }
        } else if !c.is_fallen || c.is_moving_fallen {
            npcs.push(c);
        }
    }

    npcs.sort_by(|a, b| {
        let da = if a.distance_to_camera.is_finite() {
            a.distance_to_camera
        } else {
            f32::INFINITY
        };
        let db = if b.distance_to_camera.is_finite() {
            b.distance_to_camera
        } else {
            f32::INFINITY
        };
        da.total_cmp(&db)
    });

    let mut used_primary = 0_u32;
    let mut used_secondary = 0_u32;
    let mut used_men = 0_u32;
    let mut used_male_secondary = 0_u32;
    let mut used_fallen_primary = 0_u32;
    let mut used_fallen_secondary = 0_u32;
    let mut used_fallen_men = 0_u32;
    let mut used_fallen_male_secondary = 0_u32;

    for c in npcs {
        let mut mask = ActiveMasks::default();
        if c.is_fallen {
            if c.is_female {
                if c.has_primary && used_fallen_primary < limits.closest_fallen_primary {
                    mask.primary = true;
                    used_fallen_primary += 1;
                }
                if c.has_secondary && used_fallen_secondary < limits.closest_fallen_secondary {
                    mask.secondary = true;
                    used_fallen_secondary += 1;
                }
            } else {
                if c.has_male_primary && used_fallen_men < limits.closest_fallen_men {
                    mask.male_primary = true;
                    used_fallen_men += 1;
                }
                if c.has_male_secondary && used_fallen_male_secondary < limits.closest_fallen_male_secondary {
                    mask.male_secondary = true;
                    used_fallen_male_secondary += 1;
                }
            }
        } else if c.is_female {
            if c.has_primary && used_primary < limits.closest_primary {
                mask.primary = true;
                used_primary += 1;
            }
            if c.has_secondary && used_secondary < limits.closest_secondary {
                mask.secondary = true;
                used_secondary += 1;
            }
        } else {
            if c.has_male_primary && used_men < limits.closest_men {
                mask.male_primary = true;
                used_men += 1;
            }
            if c.has_male_secondary && used_male_secondary < limits.closest_male_secondary {
                mask.male_secondary = true;
                used_male_secondary += 1;
            }
        }

        if mask != ActiveMasks::default() {
            active.insert(c.entity, mask);
        }
    }

    active
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn primary_oscillator_damps_to_rest_after_impulse() {
        let params = PrimarySimParams {
            sag: 0.0,
            swirl: 0.0,
            damping: 0.5,
            side_damping: 0.5,
            ..Default::default()
        };
        let mut osc = PrimaryOscillator {
            pitch: 0.25,
            ..Default::default()
        };
        for _ in 0..180 {
            let _ = step_primary_oscillator(
                &mut osc,
                1.0 / 60.0,
                1.0,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::NEG_Y,
                Vec3::ZERO,
                Vec3::ZERO,
                0.0,
                Vec3::ZERO,
                &params,
            );
        }
        assert!(osc.pitch.abs() < 0.01, "expected damped pitch, got {}", osc.pitch);
        assert!(osc.pitch_vel.abs() < 0.05);
    }

    #[test]
    fn primary_oscillator_gravity_sag_leans_along_gravity() {
        let params = PrimarySimParams {
            sag: 1.0,
            swirl: 0.0,
            damping: 0.9,
            side_damping: 0.9,
            max_angle_deg: 60.0,
            ..Default::default()
        };
        let mut osc_down = PrimaryOscillator::default();
        let mut osc_side = PrimaryOscillator::default();
        for _ in 0..120 {
            let _ = step_primary_oscillator(
                &mut osc_down,
                1.0 / 60.0,
                1.0,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::NEG_Y,
                Vec3::ZERO,
                Vec3::ZERO,
                0.0,
                Vec3::ZERO,
                &params,
            );
            let _ = step_primary_oscillator(
                &mut osc_side,
                1.0 / 60.0,
                1.0,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::X,
                Vec3::ZERO,
                Vec3::ZERO,
                0.0,
                Vec3::ZERO,
                &params,
            );
        }
        let target_rad = 20.0_f32.to_radians();
        assert!(approx_eq(osc_down.pitch, -target_rad, 0.04));
        assert!(approx_eq(osc_side.yaw, -target_rad, 0.04));
    }

    #[test]
    fn primary_oscillator_soft_clamps_extreme_acceleration() {
        let params = PrimarySimParams {
            max_angle_deg: 20.0,
            max_bounce: 2.5,
            ..Default::default()
        };
        let mut osc = PrimaryOscillator::default();
        let delta = step_primary_oscillator(
            &mut osc,
            0.05,
            1.0,
            Vec3::new(1.0e8, -1.0e8, 1.0e8),
            Vec3::new(1.0e6, 1.0e6, 0.0),
            Vec3::NEG_Y,
            Vec3::ZERO,
            Vec3::ZERO,
            0.0,
            Vec3::ZERO,
            &params,
        );
        assert!(delta.primary_rot.is_finite());
        assert!(delta.primary_offset.length() <= 2.5 + 1e-4);
        let (_, angle) = delta.primary_rot.to_axis_angle();
        // Two perpendicular rotations up to 20° combine safely under ~30°.
        assert!(angle.to_degrees() < 32.0, "angle too large: {}", angle.to_degrees());
    }

    #[test]
    fn primary_oscillator_swirl_has_opposite_handedness_for_left_and_right() {
        let params = PrimarySimParams {
            sag: 0.0,
            swirl: 1.0,
            swirl_damping: 0.4,
            ..Default::default()
        };
        let mut left = PrimaryOscillator {
            pitch_vel: 5.0,
            ..Default::default()
        };
        let mut right = PrimaryOscillator {
            pitch_vel: 5.0,
            ..Default::default()
        };
        for _ in 0..10 {
            let _ = step_primary_oscillator(
                &mut left,
                1.0 / 60.0,
                -1.0,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::NEG_Y,
                Vec3::ZERO,
                Vec3::ZERO,
                0.0,
                Vec3::ZERO,
                &params,
            );
            let _ = step_primary_oscillator(
                &mut right,
                1.0 / 60.0,
                1.0,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::NEG_Y,
                Vec3::ZERO,
                Vec3::ZERO,
                0.0,
                Vec3::ZERO,
                &params,
            );
        }
        assert!(
            left.yaw_vel * right.yaw_vel < 0.0,
            "expected opposite swirl handedness: L={} R={}",
            left.yaw_vel,
            right.yaw_vel
        );
    }

    #[test]
    fn primary_oscillator_front_tip_lags_primary_motion() {
        let params = PrimarySimParams {
            front: 1.0,
            sag: 0.0,
            ..Default::default()
        };
        let mut osc = PrimaryOscillator {
            pitch_vel: 4.0,
            ..Default::default()
        };
        let delta = step_primary_oscillator(
            &mut osc,
            1.0 / 60.0,
            1.0,
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::NEG_Y,
            Vec3::ZERO,
            Vec3::ZERO,
            0.0,
            Vec3::ZERO,
            &params,
        );
        assert!(delta.front_rot != Quat::IDENTITY);
        assert!(osc.front_angle.x < 0.0, "tip should lag opposite positive pitch_vel");
    }

    #[test]
    fn primary_oscillator_squish_preserves_volume_and_lock_scale_disables() {
        let params = PrimarySimParams {
            spread: 1.0,
            lock_scale: false,
            ..Default::default()
        };
        let mut osc = PrimaryOscillator::default();
        let mut delta = PrimaryBoneDelta::default();
        for _ in 0..60 {
            delta = step_primary_oscillator(
                &mut osc,
                1.0 / 60.0,
                1.0,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::NEG_Y,
                Vec3::ZERO,
                Vec3::ZERO,
                0.4,
                Vec3::Z,
                &params,
            );
        }
        let s = delta.primary_scale;
        assert!(s.z < 0.7 && s.x > 1.1 && s.y > 1.1, "unexpected scale {:?}", s);
        let volume = s.x * s.y * s.z;
        assert!(approx_eq(volume, 1.0, 0.01), "expected volume ~1.0, got {volume}");

        let locked = PrimarySimParams {
            lock_scale: true,
            ..params
        };
        let locked_delta = step_primary_oscillator(
            &mut osc,
            1.0 / 60.0,
            1.0,
            Vec3::ZERO,
            Vec3::ZERO,
            Vec3::NEG_Y,
            Vec3::ZERO,
            Vec3::ZERO,
            0.4,
            Vec3::Z,
            &locked,
        );
        assert_eq!(locked_delta.primary_scale, Vec3::ONE);
    }

    #[test]
    fn oscillators_recover_from_nan_inputs() {
        let mut b = PrimaryOscillator {
            pitch: f32::NAN,
            yaw: f32::INFINITY,
            bounce_pos: Vec3::splat(f32::NAN),
            ..Default::default()
        };
        let bd = step_primary_oscillator(
            &mut b,
            1.0 / 60.0,
            1.0,
            Vec3::splat(f32::NAN),
            Vec3::splat(f32::INFINITY),
            Vec3::splat(f32::NAN),
            Vec3::splat(f32::NAN),
            Vec3::splat(f32::NAN),
            f32::NAN,
            Vec3::splat(f32::NAN),
            &PrimarySimParams::default(),
        );
        assert!(bd.primary_rot.is_finite() && bd.primary_offset.is_finite() && bd.primary_scale.is_finite());

        let mut c = BounceOscillator {
            pos: Vec3::splat(f32::NAN),
            twist: Vec3::splat(f32::INFINITY),
            ..Default::default()
        };
        let cd = step_bounce_oscillator(
            &mut c,
            1.0 / 60.0,
            -1.0,
            Vec3::splat(f32::NAN),
            Vec3::splat(f32::INFINITY),
            Vec3::splat(f32::NAN),
            &BounceSimParams::default(),
        );
        assert!(cd.rot.is_finite() && cd.offset.is_finite());
    }

    #[test]
    fn budget_selection_respects_view_player_men_and_fallen_rules() {
        let e = |bits: u32| Entity::from_raw_u32(bits).unwrap();
        let limits = BudgetLimits {
            max_distance: 500.0,
            closest_primary: 1,
            closest_secondary: 1,
            closest_men: 1,
            closest_male_secondary: 1,
            closest_fallen_primary: 1,
            closest_fallen_secondary: 1,
            closest_fallen_men: 1,
            closest_fallen_male_secondary: 1,
        };
        let candidates = vec![
            BudgetCandidate {
                entity: e(1),
                is_player: true,
                is_female: true,
                is_fallen: false,
                is_moving_fallen: false,
                distance_to_camera: 20.0,
                in_view: false, // player stays active even when not in view
                has_primary: true,
                has_secondary: true,
                has_male_primary: false,
                has_male_secondary: false,
            },
            BudgetCandidate {
                entity: e(2),
                is_player: false,
                is_female: true,
                is_fallen: false,
                is_moving_fallen: false,
                distance_to_camera: 50.0,
                in_view: true,
                has_primary: true,
                has_secondary: true,
                has_male_primary: false,
                has_male_secondary: false,
            },
            BudgetCandidate {
                entity: e(3),
                is_player: false,
                is_female: true,
                is_fallen: false,
                is_moving_fallen: false,
                distance_to_camera: 80.0,
                in_view: true, // capped out for living women
                has_primary: true,
                has_secondary: true,
                has_male_primary: false,
                has_male_secondary: false,
            },
            BudgetCandidate {
                entity: e(4),
                is_player: false,
                is_female: false,
                is_fallen: false,
                is_moving_fallen: false,
                distance_to_camera: 100.0,
                in_view: true, // men counted separately from women
                has_primary: false,
                has_secondary: false,
                has_male_primary: true,
                has_male_secondary: true,
            },
            BudgetCandidate {
                entity: e(5),
                is_player: false,
                is_female: true,
                is_fallen: true,
                is_moving_fallen: false, // resting corpse must not consume fallen cap
                distance_to_camera: 30.0,
                in_view: true,
                has_primary: true,
                has_secondary: true,
                has_male_primary: false,
                has_male_secondary: false,
            },
            BudgetCandidate {
                entity: e(6),
                is_player: false,
                is_female: true,
                is_fallen: true,
                is_moving_fallen: true, // gets the fallen slot!
                distance_to_camera: 90.0,
                in_view: true,
                has_primary: true,
                has_secondary: true,
                has_male_primary: false,
                has_male_secondary: false,
            },
            BudgetCandidate {
                entity: e(7),
                is_player: false,
                is_female: true,
                is_fallen: false,
                is_moving_fallen: false,
                distance_to_camera: 600.0, // beyond max_distance
                in_view: true,
                has_primary: true,
                has_secondary: true,
                has_male_primary: false,
                has_male_secondary: false,
            },
        ];

        let selected = select_active_actors(&candidates, &limits);
        assert!(selected.contains_key(&e(1)), "player must stay active on top of caps");
        assert!(selected.contains_key(&e(2)), "closest living woman must be active");
        assert!(!selected.contains_key(&e(3)), "second living woman exceeds cap");
        assert!(selected.contains_key(&e(4)), "living man counted apart from women");
        assert!(!selected.contains_key(&e(5)), "resting corpse skipped");
        assert!(selected.contains_key(&e(6)), "moving fallen woman gets fallen cap");
        assert!(!selected.contains_key(&e(7)), "beyond max_distance skipped");
    }
}
