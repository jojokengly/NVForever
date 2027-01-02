//! Pure geometric collision and contact solver for soft-body physics in Bevy world space.
//!
//! Coordinate convention matches Bevy world space (`1` game unit ≈ `1.4 cm`, `+Y` up,
//! right-handed). All functions are pure and decoupled from configuration/rig loading so
//! they can be unit-tested directly without ECS state.

use bevy::prelude::*;

/// World-space capsule collider (arms, forearms, hands, or held weapons).
#[derive(Debug, Clone, Copy)]
pub struct Capsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

/// Tuning parameters controlling soft-body collision response and compression caps.
///
/// Note on dent limits: `max_dent_alive` and `max_dent_fallen` specify the minimum
/// remaining thickness fraction (e.g. `0.55` allows compression up to `1.0 - 0.55 = 0.45`).
#[derive(Debug, Clone, Copy)]
pub struct ContactParams {
    pub arm_collision: bool,
    pub arm_force: f32,
    pub arm_give: f32,
    pub arm_lift: f32,
    pub arm_size: f32,
    pub weapon_size: f32,
    pub max_push: f32,
    pub recoil: f32,
    pub feel_walls: bool,
    pub touch_each_other: bool,
    #[allow(dead_code)]
    pub spread: f32,
    pub max_dent_alive: f32,
    pub max_dent_fallen: f32,
    pub max_squash: f32,
    pub corpse_collision: bool,
    pub squish: f32,
}

impl Default for ContactParams {
    fn default() -> Self {
        Self {
            arm_collision: true,
            arm_force: 1.0,
            arm_give: 0.25,
            arm_lift: 0.6,
            arm_size: 1.0,
            weapon_size: 1.0,
            max_push: 4.0,
            recoil: 1.0,
            feel_walls: true,
            touch_each_other: true,
            spread: 0.6,
            max_dent_alive: 0.55,
            max_dent_fallen: 0.35,
            max_squash: 6.0,
            corpse_collision: true,
            squish: 0.5,
        }
    }
}

/// Output of a single geometric contact solve against a soft-body sphere.
#[derive(Debug, Clone, Copy, Default)]
pub struct ContactResult {
    /// Displacement push out of the collider in world space, capped by `max_push`/`max_squash`.
    pub push_world: Vec3,
    /// Velocity impulse imparted by moving arms or weapons.
    pub knock_vel: Vec3,
    /// Upward lift generated when an arm approaches from below the chest.
    pub lift_amount: f32,
    /// Normalized flattening amount in `0.0..=1.0` along `compress_dir_world`.
    pub compression: f32,
    /// Unit world-space direction of compression, or `Vec3::ZERO` when uncompressed.
    pub compress_dir_world: Vec3,
    /// True when any collider pressed the sphere (used by shape debug overlay to draw red).
    pub compressed: bool,
}

/// Result of a short world-space surface probe used by [`solve_world_contact`].
#[derive(Debug, Clone, Copy)]
pub struct WallSample {
    #[allow(dead_code)]
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
}

/// The six world-space cardinal probe directions (includes `NEG_Y` for fallen ground contact).
const CARDINAL_DIRS: [Vec3; 6] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
];

/// Returns the maximum permitted compression fraction for alive or fallen actors.
#[inline]
fn max_compression(params: &ContactParams, is_fallen: bool) -> f32 {
    let min_thickness = if is_fallen {
        params.max_dent_fallen
    } else {
        params.max_dent_alive
    };
    if !min_thickness.is_finite() {
        return 0.0;
    }
    (1.0 - min_thickness).clamp(0.0, 0.95)
}

/// Clamps a vector's magnitude to `max_len`, returning `Vec3::ZERO` for invalid inputs.
#[inline]
fn clamp_vec_length(v: Vec3, max_len: f32) -> Vec3 {
    if !v.is_finite() || !max_len.is_finite() || max_len <= 0.0 {
        return Vec3::ZERO;
    }
    let len_sq = v.length_squared();
    let max_sq = max_len * max_len;
    if len_sq > max_sq {
        v * (max_len / len_sq.sqrt())
    } else {
        v
    }
}

/// Returns the closest point on line segment `[a, b]` to point `p`.
pub fn closest_point_on_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    if !p.is_finite() || !a.is_finite() || !b.is_finite() {
        return if a.is_finite() { a } else { Vec3::ZERO };
    }
    let ab = b - a;
    let len_sq = ab.length_squared();
    if !len_sq.is_finite() || len_sq <= 1e-12 {
        return a;
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    a + ab * t
}

/// Solves contact between a soft-body sphere and an arm, hand, or weapon capsule.
///
/// When the capsule approaches from below (`dot(normal, chest_up) > 0.25`), the response
/// redirects inward push into upward lift (`arm_lift`) instead of pressing into the ribs.
/// `arm_give` allows the limb to sink deeper with less rigid push, while `squish` splits
/// the remaining response between rigid displacement (`1 - squish`) and flattening (`squish`).
#[allow(clippy::too_many_arguments)]
pub fn solve_capsule_contact(
    sphere_center: Vec3,
    sphere_radius: f32,
    chest_up: Vec3,
    chest_forward: Vec3,
    capsule: Capsule,
    capsule_vel: Vec3,
    is_weapon: bool,
    params: &ContactParams,
    is_fallen: bool,
) -> ContactResult {
    if !params.arm_collision
        || !sphere_center.is_finite()
        || !sphere_radius.is_finite()
        || sphere_radius <= 0.0
    {
        return ContactResult::default();
    }

    let size_scale = if is_weapon {
        params.weapon_size
    } else {
        params.arm_size
    }
    .max(0.0);
    let eff_radius = capsule.radius.max(0.0) * size_scale;
    if !eff_radius.is_finite() {
        return ContactResult::default();
    }

    let closest = closest_point_on_segment(sphere_center, capsule.a, capsule.b);
    let delta = sphere_center - closest;
    let dist = delta.length();
    let min_dist = sphere_radius + eff_radius;

    if !dist.is_finite() || dist >= min_dist {
        return ContactResult::default();
    }

    let penetration = min_dist - dist;
    let up = chest_up.normalize_or_zero();
    let fwd = chest_forward.normalize_or_zero();

    let normal = if dist > 1e-5 {
        delta / dist
    } else if fwd != Vec3::ZERO {
        fwd
    } else if up != Vec3::ZERO {
        up
    } else {
        Vec3::NEG_Z
    };

    // Redirect push upward when supported from underneath instead of driving into the ribs.
    let below_dot = if up != Vec3::ZERO {
        normal.dot(up)
    } else {
        0.0
    };
    let (push_dir, lift_amount) = if below_dot > 0.25 && params.arm_lift > 0.0 {
        let lift_factor = ((below_dot - 0.25) / 0.75).clamp(0.0, 1.0);
        let lift_gain = params.arm_lift.max(0.0);
        let lift_amt = penetration * lift_factor * lift_gain;
        let mut adjusted = normal + up * (lift_factor * lift_gain);
        if fwd != Vec3::ZERO {
            // Cancel inward press against the chest wall proportional to underside contact.
            let into_ribs = normal.dot(-fwd).max(0.0);
            adjusted += fwd * (into_ribs * lift_factor);
        }
        let dir = adjusted.normalize_or_zero();
        (if dir != Vec3::ZERO { dir } else { up }, lift_amt)
    } else {
        (normal, 0.0)
    };

    // Higher `arm_give` lets the collider sink deeper while producing less rigid push.
    let give = params.arm_give.max(0.0);
    let give_scale = 1.0 / (1.0 + give);
    let squish = params.squish.clamp(0.0, 1.0);

    let effective_pen = penetration * give_scale;
    let max_push = if is_fallen {
        params.max_squash.max(0.0)
    } else {
        params.max_push.max(0.0)
    };
    let raw_push = push_dir * (effective_pen * (1.0 - squish) + lift_amount * squish);
    let push_world = clamp_vec_length(raw_push, max_push);

    let max_comp = max_compression(params, is_fallen);
    let compression = ((penetration / sphere_radius) * squish).clamp(0.0, max_comp);
    let compress_dir_world = if compression > 1e-5 {
        -normal
    } else {
        Vec3::ZERO
    };

    // Only apply velocity knock along the approaching direction so retreating arms don't pull.
    let knock_vel = if params.arm_force > 0.0 && capsule_vel.is_finite() {
        let approaching = capsule_vel.dot(normal).max(0.0);
        if approaching > 0.0 {
            normal * (approaching * params.arm_force)
        } else {
            Vec3::ZERO
        }
    } else {
        Vec3::ZERO
    };

    ContactResult {
        push_world,
        knock_vel,
        lift_amount,
        compression,
        compress_dir_world,
        compressed: true,
    }
}

/// Prevents the left and right primary spheres from passing through each other.
///
/// Separates both sides symmetrically and reports lateral compression so `sim.rs` can widen
/// the free outer sides according to `spread`.
pub fn solve_inter_primary_contact(
    center_l: Vec3,
    radius_l: f32,
    center_r: Vec3,
    radius_r: f32,
    params: &ContactParams,
    is_fallen: bool,
) -> (ContactResult, ContactResult) {
    if !params.touch_each_other
        || !center_l.is_finite()
        || !center_r.is_finite()
        || !radius_l.is_finite()
        || !radius_r.is_finite()
        || radius_l <= 0.0
        || radius_r <= 0.0
    {
        return (ContactResult::default(), ContactResult::default());
    }

    let delta = center_r - center_l;
    let dist = delta.length();
    let min_dist = radius_l + radius_r;
    if !dist.is_finite() || dist >= min_dist {
        return (ContactResult::default(), ContactResult::default());
    }

    // Axis points from left primary toward right primary.
    let axis = if dist > 1e-5 {
        delta / dist
    } else {
        Vec3::X
    };
    let half_pen = (min_dist - dist) * 0.5;
    let squish = params.squish.clamp(0.0, 1.0);
    let max_push = if is_fallen {
        params.max_squash.max(0.0)
    } else {
        params.max_push.max(0.0)
    };
    let push_mag = (half_pen * (1.0 - squish * 0.5)).min(max_push);

    let max_comp = max_compression(params, is_fallen);
    let comp_factor = 0.5 + 0.5 * squish;
    let comp_l = ((half_pen / radius_l) * comp_factor).clamp(0.0, max_comp);
    let comp_r = ((half_pen / radius_r) * comp_factor).clamp(0.0, max_comp);

    let res_l = ContactResult {
        push_world: -axis * push_mag,
        knock_vel: Vec3::ZERO,
        lift_amount: 0.0,
        compression: comp_l,
        compress_dir_world: if comp_l > 1e-5 { axis } else { Vec3::ZERO },
        compressed: true,
    };
    let res_r = ContactResult {
        push_world: axis * push_mag,
        knock_vel: Vec3::ZERO,
        lift_amount: 0.0,
        compression: comp_r,
        compress_dir_world: if comp_r > 1e-5 { -axis } else { Vec3::ZERO },
        compressed: true,
    };
    (res_l, res_r)
}

/// Casts short probes in the 6 cardinal world directions (including downward for fallen
/// bodies) to detect walls, props, and ground surfaces pressing against the sphere.
///
/// Displacement is capped by `max_squash` for fallen bodies and `max_push` for living actors.
pub fn solve_world_contact(
    sphere_center: Vec3,
    sphere_radius: f32,
    params: &ContactParams,
    is_fallen: bool,
    mut query_surface: impl FnMut(Vec3, Vec3, f32) -> Option<WallSample>,
) -> ContactResult {
    if !params.feel_walls
        || !sphere_center.is_finite()
        || !sphere_radius.is_finite()
        || sphere_radius <= 0.0
    {
        return ContactResult::default();
    }

    let mut total_push = Vec3::ZERO;
    let mut deepest_pen = 0.0_f32;
    let mut compress_dir = Vec3::ZERO;
    let mut hit_any = false;

    for dir in CARDINAL_DIRS {
        let Some(sample) = query_surface(sphere_center, dir, sphere_radius) else {
            continue;
        };
        if !sample.distance.is_finite() || sample.distance < 0.0 {
            continue;
        }
        let penetration = sphere_radius - sample.distance;
        if penetration <= 0.0 {
            continue;
        }

        let normal = if sample.normal.is_finite() {
            let n = sample.normal.normalize_or_zero();
            if n != Vec3::ZERO {
                n
            } else {
                -dir
            }
        } else {
            -dir
        };

        hit_any = true;
        total_push += normal * penetration;
        if penetration > deepest_pen {
            deepest_pen = penetration;
            compress_dir = -normal;
        }
    }

    if !hit_any {
        return ContactResult::default();
    }

    let limit = if is_fallen {
        params.max_squash.max(0.0)
    } else {
        params.max_push.max(0.0)
    };
    let push_world = clamp_vec_length(total_push, limit);
    let max_comp = max_compression(params, is_fallen);
    let compression = (deepest_pen / sphere_radius).clamp(0.0, max_comp);

    ContactResult {
        push_world,
        knock_vel: Vec3::ZERO,
        lift_amount: 0.0,
        compression,
        compress_dir_world: if compression > 1e-5 {
            compress_dir
        } else {
            Vec3::ZERO
        },
        compressed: true,
    }
}

/// Solves symmetric contact between two soft-body spheres belonging to fallen ragdolls.
///
/// Gated by `corpse_collision` and uses fallen squash/dent limits.
pub fn solve_ragdoll_pair_contact(
    a_center: Vec3,
    a_radius: f32,
    b_center: Vec3,
    b_radius: f32,
    params: &ContactParams,
) -> (ContactResult, ContactResult) {
    if !params.corpse_collision
        || !a_center.is_finite()
        || !b_center.is_finite()
        || !a_radius.is_finite()
        || !b_radius.is_finite()
        || a_radius <= 0.0
        || b_radius <= 0.0
    {
        return (ContactResult::default(), ContactResult::default());
    }

    let delta = b_center - a_center;
    let dist = delta.length();
    let min_dist = a_radius + b_radius;
    if !dist.is_finite() || dist >= min_dist {
        return (ContactResult::default(), ContactResult::default());
    }

    let axis = if dist > 1e-5 {
        delta / dist
    } else {
        Vec3::X
    };
    let half_pen = (min_dist - dist) * 0.5;
    let squish = params.squish.clamp(0.0, 1.0);
    let max_push = params.max_squash.max(0.0);
    let push_mag = (half_pen * (1.0 - squish * 0.5)).min(max_push);

    let max_comp = max_compression(params, true);
    let comp_a = ((half_pen / a_radius) * (0.5 + 0.5 * squish)).clamp(0.0, max_comp);
    let comp_b = ((half_pen / b_radius) * (0.5 + 0.5 * squish)).clamp(0.0, max_comp);

    let res_a = ContactResult {
        push_world: -axis * push_mag,
        knock_vel: Vec3::ZERO,
        lift_amount: 0.0,
        compression: comp_a,
        compress_dir_world: if comp_a > 1e-5 { axis } else { Vec3::ZERO },
        compressed: true,
    };
    let res_b = ContactResult {
        push_world: axis * push_mag,
        knock_vel: Vec3::ZERO,
        lift_amount: 0.0,
        compression: comp_b,
        compress_dir_world: if comp_b > 1e-5 { -axis } else { Vec3::ZERO },
        compressed: true,
    };
    (res_a, res_b)
}

/// Computes a weapon-recoil velocity impulse pushing back against the chest with slight lift.
pub fn compute_recoil_impulse(chest_forward: Vec3, chest_up: Vec3, recoil_strength: f32) -> Vec3 {
    if !recoil_strength.is_finite() || recoil_strength == 0.0 {
        return Vec3::ZERO;
    }
    let fwd = chest_forward.normalize_or_zero();
    let up = chest_up.normalize_or_zero();
    let dir = (-fwd + up * 0.2).normalize_or_zero();
    dir * recoil_strength
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn closest_point_on_segment_clamps_endpoints_and_projects_interior() {
        let a = Vec3::new(0.0, 0.0, 0.0);
        let b = Vec3::new(10.0, 0.0, 0.0);
        assert_eq!(closest_point_on_segment(Vec3::new(-5.0, 3.0, 0.0), a, b), a);
        assert_eq!(closest_point_on_segment(Vec3::new(15.0, 3.0, 0.0), a, b), b);
        assert_eq!(
            closest_point_on_segment(Vec3::new(4.0, 7.0, 0.0), a, b),
            Vec3::new(4.0, 0.0, 0.0)
        );
        // Degenerate zero-length segment returns `a`.
        assert_eq!(closest_point_on_segment(Vec3::ONE, a, a), a);
    }

    #[test]
    fn capsule_contact_pushes_and_applies_velocity_knock() {
        let params = ContactParams {
            arm_force: 1.5,
            arm_give: 0.0,
            squish: 0.0,
            max_push: 10.0,
            ..Default::default()
        };
        let cap = Capsule {
            a: Vec3::new(-2.0, 0.0, -5.0),
            b: Vec3::new(2.0, 0.0, -5.0),
            radius: 2.0,
        };
        let res = solve_capsule_contact(
            Vec3::new(0.0, 0.0, -2.0),
            3.0,
            Vec3::Y,
            Vec3::NEG_Z,
            cap,
            Vec3::new(0.0, 0.0, 4.0),
            false,
            &params,
            false,
        );
        assert!(res.compressed);
        assert!(res.push_world.z > 1.9 && res.push_world.z < 2.1);
        assert!(approx_eq(res.knock_vel.z, 6.0, 1e-4));
        assert_eq!(res.compression, 0.0);
    }

    #[test]
    fn capsule_contact_lifts_when_approaching_from_below() {
        let params = ContactParams {
            arm_give: 0.0,
            arm_lift: 1.0,
            squish: 0.2,
            max_push: 10.0,
            ..Default::default()
        };
        let cap = Capsule {
            a: Vec3::new(-3.0, -3.5, 0.0),
            b: Vec3::new(3.0, -3.5, 0.0),
            radius: 1.5,
        };
        let res = solve_capsule_contact(
            Vec3::ZERO,
            3.0,
            Vec3::Y,
            Vec3::NEG_Z,
            cap,
            Vec3::ZERO,
            false,
            &params,
            false,
        );
        assert!(res.compressed);
        assert!(res.lift_amount > 0.5, "expected upward lift, got {}", res.lift_amount);
        assert!(res.push_world.y > 0.5, "expected upward push, got {:?}", res.push_world);
    }

    #[test]
    fn capsule_contact_squish_vs_rigid_push_and_dent_caps() {
        let rigid_params = ContactParams {
            arm_give: 0.0,
            squish: 0.0,
            max_push: 10.0,
            max_dent_alive: 0.6,
            max_dent_fallen: 0.2,
            ..Default::default()
        };
        let squishy_params = ContactParams {
            squish: 0.8,
            ..rigid_params
        };
        let cap = Capsule {
            a: Vec3::new(-1.0, 0.0, -3.0),
            b: Vec3::new(1.0, 0.0, -3.0),
            radius: 2.0,
        };
        let rigid = solve_capsule_contact(
            Vec3::ZERO,
            3.5,
            Vec3::Y,
            Vec3::NEG_Z,
            cap,
            Vec3::ZERO,
            false,
            &rigid_params,
            false,
        );
        let squishy_alive = solve_capsule_contact(
            Vec3::ZERO,
            3.5,
            Vec3::Y,
            Vec3::NEG_Z,
            cap,
            Vec3::ZERO,
            false,
            &squishy_params,
            false,
        );
        let squishy_fallen = solve_capsule_contact(
            Vec3::ZERO,
            3.5,
            Vec3::Y,
            Vec3::NEG_Z,
            cap,
            Vec3::ZERO,
            false,
            &squishy_params,
            true,
        );
        assert!(squishy_alive.push_world.length() < rigid.push_world.length());
        assert!(approx_eq(squishy_alive.compression, 0.4, 1e-4));
        assert!(squishy_fallen.compression > squishy_alive.compression);
        assert!(squishy_fallen.compression <= 0.8 + 1e-4);
    }

    #[test]
    fn inter_primary_contact_separates_symmetrically_and_compresses() {
        let params = ContactParams {
            touch_each_other: true,
            squish: 0.5,
            max_push: 5.0,
            max_dent_alive: 0.5,
            ..Default::default()
        };
        let (l, r) = solve_inter_primary_contact(
            Vec3::new(-2.0, 0.0, 0.0),
            3.0,
            Vec3::new(2.0, 0.0, 0.0),
            3.0,
            &params,
            false,
        );
        assert!(l.compressed && r.compressed);
        assert!(l.push_world.x < 0.0 && r.push_world.x > 0.0);
        assert!(approx_eq(l.push_world.x, -r.push_world.x, 1e-4));
        assert!(l.compression > 0.0 && r.compression > 0.0);
        assert!(l.compress_dir_world.x > 0.5);
        assert!(r.compress_dir_world.x < -0.5);
    }

    #[test]
    fn world_contact_caps_push_for_alive_and_squash_for_fallen() {
        let params = ContactParams {
            feel_walls: true,
            max_push: 1.5,
            max_squash: 4.0,
            max_dent_alive: 0.6,
            max_dent_fallen: 0.2,
            ..Default::default()
        };
        let ground_probe = |_origin: Vec3, dir: Vec3, _max_dist: f32| {
            if dir == Vec3::NEG_Y {
                Some(WallSample {
                    point: Vec3::new(0.0, -1.0, 0.0),
                    normal: Vec3::Y,
                    distance: 1.0,
                })
            } else {
                None
            }
        };
        let alive = solve_world_contact(Vec3::ZERO, 4.5, &params, false, ground_probe);
        let fallen = solve_world_contact(Vec3::ZERO, 4.5, &params, true, ground_probe);

        assert!(alive.compressed && fallen.compressed);
        assert!(approx_eq(alive.push_world.y, 1.5, 1e-4));
        assert!(approx_eq(fallen.push_world.y, 3.5, 1e-4));
        assert!(fallen.compression > alive.compression);
    }

    #[test]
    fn ragdoll_pair_contact_respects_flag_and_separates() {
        let disabled = ContactParams {
            corpse_collision: false,
            ..Default::default()
        };
        let (da, db) = solve_ragdoll_pair_contact(Vec3::ZERO, 4.0, Vec3::new(2.0, 0.0, 0.0), 4.0, &disabled);
        assert!(!da.compressed && !db.compressed);

        let enabled = ContactParams {
            corpse_collision: true,
            max_squash: 6.0,
            ..Default::default()
        };
        let (a, b) = solve_ragdoll_pair_contact(Vec3::ZERO, 4.0, Vec3::new(2.0, 0.0, 0.0), 4.0, &enabled);
        assert!(a.compressed && b.compressed);
        assert!(a.push_world.x < 0.0 && b.push_world.x > 0.0);
        assert!(approx_eq(a.push_world.length(), b.push_world.length(), 1e-4));
    }

    #[test]
    fn recoil_impulse_kicks_back_and_slightly_up() {
        let imp = compute_recoil_impulse(Vec3::NEG_Z, Vec3::Y, 10.0);
        assert!(imp.z > 0.0, "expected backward (+Z) recoil, got {:?}", imp);
        assert!(imp.y > 0.0, "expected slight upward (+Y) recoil, got {:?}", imp);
        assert!(approx_eq(imp.length(), 10.0, 1e-4));
        assert_eq!(compute_recoil_impulse(Vec3::NEG_Z, Vec3::Y, 0.0), Vec3::ZERO);
    }
}
