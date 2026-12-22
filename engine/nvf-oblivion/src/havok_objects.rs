//! Generic TES IV: Oblivion NIF/Havok constrained-object classifier and live bump helper.
//!
//! Replaces brittle EDID/path whitelists (`PrisonCellChains01`, `clutter\signs\sign*`)
//! with a clean record-type & Havok-motion classifier so hanging chains, tavern/shop
//! signs, lanterns, tapestries, Shivering Isles `RootHavok*` hanging roots, `UpperScales01`,
//! and constrained `CLOT`/`ARMO`/`MISC` props all simulate cleanly through the shared
//! Havok object-ragdoll pipeline.

/// Returns `true` for TES4 Oblivion base record signatures that author Havok-constrained
/// swinging/hanging world fixtures (`ACTI` signs/scales, `STAT` chains/roots/tapestries,
/// `LIGH` hanging lamps/chandeliers, `MISC`/`CLOT`/`ARMO` jointed props).
#[inline]
pub const fn is_oblivion_constrained_base(sig: &[u8; 4]) -> bool {
    matches!(sig, b"ACTI" | b"STAT" | b"LIGH" | b"MISC" | b"CLOT" | b"ARMO")
}

/// Returns `true` when an Oblivion NIF mixes at least one fixed/keyframed anchor body
/// with at least one dynamic body (e.g. a 1-bracket + 1-signboard hanging sign or a
/// ceiling-anchored hanging chain/lamp).
#[inline]
pub const fn is_anchored_dynamic_fixture(dynamic_count: usize, anchor_count: usize) -> bool {
    dynamic_count > 0 && anchor_count > 0
}

/// Returns `true` when an Oblivion jointed world rig should automatically release into
/// live Havok object-ragdoll simulation upon streaming in (unlike FNV swinging traps,
/// which wait for a script `trapUpdate` call).
#[inline]
pub const fn should_auto_release_oblivion_rig(
    dynamic_count: usize,
    anchor_count: usize,
    joint_count: usize,
) -> bool {
    joint_count > 0 && is_anchored_dynamic_fixture(dynamic_count, anchor_count)
}

/// Computes a realistic damped velocity bump (`dv`, game units/s) imparted to a dynamic
/// body of a hanging Oblivion chain/sign/lantern when the player's capsule overlaps or
/// brushes against it. Returns `None` when the player is out of contact or stationary.
pub fn player_fixture_bump_dv(
    body_center: [f32; 3],
    body_radius: f32,
    player_feet: [f32; 3],
    player_radius: f32,
    player_height: f32,
    player_vel: [f32; 3],
) -> Option<[f32; 3]> {
    if !body_radius.is_finite()
        || !player_radius.is_finite()
        || !player_height.is_finite()
        || !body_center.iter().chain(&player_feet).chain(&player_vel).all(|v| v.is_finite())
    {
        return None;
    }
    let lo = player_feet[2] + player_radius;
    let hi = (player_feet[2] + player_height - player_radius).max(lo);
    let cz = body_center[2].clamp(lo, hi);
    let dx = body_center[0] - player_feet[0];
    let dy = body_center[1] - player_feet[1];
    let dz = body_center[2] - cz;
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let contact_reach = player_radius + body_radius.max(4.0) + 6.0;
    if dist > contact_reach {
        return None;
    }
    let speed = (player_vel[0].powi(2) + player_vel[1].powi(2) + player_vel[2].powi(2)).sqrt();
    if speed < 12.0 {
        return None;
    }
    // Blend player travel direction with radial push-out away from player centerline so
    // brushing past a chain swings it naturally to the side rather than clipping straight through.
    let horiz = dx.hypot(dy);
    let (rx, ry) = if horiz > 1e-3 {
        (dx / horiz, dy / horiz)
    } else {
        (player_vel[0] / speed, player_vel[1] / speed)
    };
    let vx = player_vel[0] * 0.55 + rx * (speed * 0.45);
    let vy = player_vel[1] * 0.55 + ry * (speed * 0.45);
    let vz = (player_vel[2] * 0.25 + speed * 0.08).clamp(-45.0, 45.0);
    let mag = (vx * vx + vy * vy + vz * vz).sqrt();
    if mag < 1.0 {
        return None;
    }
    let cap = mag.min(135.0);
    let s = cap / mag;
    Some([vx * s, vy * s, vz * s])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constrained_base_covers_all_oblivion_fixture_record_types() {
        for sig in [b"ACTI", b"STAT", b"LIGH", b"MISC", b"CLOT", b"ARMO"] {
            assert!(is_oblivion_constrained_base(sig), "expected {sig:?} supported");
        }
        assert!(!is_oblivion_constrained_base(b"DOOR"));
        assert!(!is_oblivion_constrained_base(b"CONT"));
    }

    #[test]
    fn auto_release_requires_anchors_dynamic_bodies_and_joints() {
        assert!(should_auto_release_oblivion_rig(28, 4, 28));
        assert!(should_auto_release_oblivion_rig(1, 1, 1));
        assert!(!should_auto_release_oblivion_rig(0, 4, 4));
        assert!(!should_auto_release_oblivion_rig(4, 0, 4));
        assert!(!should_auto_release_oblivion_rig(4, 1, 0));
    }

    #[test]
    fn player_bump_imparts_bounded_swing_velocity_only_on_moving_contact() {
        // Stationary player does not jitter hanging chains.
        assert!(player_fixture_bump_dv([18.0, 0.0, 72.0], 8.0, [0.0; 3], 20.0, 128.0, [0.0; 3]).is_none());
        // Distant moving player does not affect chains.
        assert!(player_fixture_bump_dv([120.0, 0.0, 72.0], 8.0, [0.0; 3], 20.0, 128.0, [200.0, 0.0, 0.0]).is_none());
        // Moving player brushing a hanging chain link imparts a bounded outward swing.
        let dv = player_fixture_bump_dv([18.0, 4.0, 72.0], 8.0, [0.0; 3], 20.0, 128.0, [180.0, 0.0, 0.0])
            .expect("moving overlap must impart bump dv");
        let mag = (dv[0].powi(2) + dv[1].powi(2) + dv[2].powi(2)).sqrt();
        assert!(mag > 30.0 && mag <= 135.1, "unexpected bump magnitude {mag}");
        assert!(dv[0] > 0.0, "bump should push along travel/outward direction");
    }
}
