//! Pure procedural sighting-anchor solver and `##SightingNode` extractor for Native TTW
//! True Iron Sights on Fallout 3 weapon NIFs (`docs/design/native-ttw.md` §W2-D.1) [design].
//!
//! Read-only scans of Fallout 3's `Fallout - Meshes.bsa` showed 0/64 FO3 weapon NIFs
//! contain `##SightingNode` (vanilla FO3 had no true iron sights), while 9 shared weapon
//! NIFs exist in FNV's secondary `crossgame\` VFS with authored `##SightingNode` blocks.
//!
//! - **Tier 1 (`find_sighting_node_transform` / `find_sighting_node_in_objects`):**
//!   extracts Bethesda's authored `##SightingNode` / `SightingNode` (case-insensitive,
//!   covering `SightingNOde`) local translation from an FNV NIF.
//! - **Tier 2 (`procedural_sight_anchor`):** derives a clean rear-sight eye point in NIF
//!   local space (`+X` barrel axis, `+Y` up, `Z` lateral) behind `ProjectileNode` at
//!   `top_of_receiver_y + class_sight_height` for ballistic/plasma pistols, rifles, and
//!   shotguns that lack `##SightingNode`.
//!
//! Verified live against `10mmpistol.nif` (`##SightingNode` at `(-25.76, 7.69, 0.18)`):
//! Bethesda weapon NIFs use `+X` forward along the barrel, `+Y` upward sight height,
//! and `Z` lateral.

use crate::file::NifFile;
use crate::scene::{scene_objects, Decoded, SceneObject};
use crate::schema::Schema;

/// Compact per-EditorID fine-tune offsets `[dx, dy, dz]` (`+X` barrel, `+Y` up, `Z` lateral)
/// applied to the procedural rear sight point for iconic Fallout 3 weapons [design].
const EDID_FINE_TUNE: &[(&str, [f32; 3])] = &[
    ("weapchineseassaultrifle", [-1.2, 0.55, 0.0]),
    ("weapassaultrifle", [-1.5, 0.65, 0.0]),
    ("weaplincolnsrepeater", [-0.8, 0.35, 0.0]),
    ("weaphuntingrifle", [-1.0, 0.30, 0.0]),
    ("weapcombatshotgun", [-1.4, 0.45, 0.0]),
    ("weaprailwayrifle", [-1.8, 0.70, 0.0]),
    ("weapchinesepistol", [-0.4, 0.25, 0.0]),
    ("weapinfiltrator", [-1.1, 0.50, 0.0]),
    ("weapplasmarifle", [-1.3, 0.60, 0.0]),
];

/// Returns `true` if `name` matches a Gamebryo sighting node name
/// (`##SightingNode`, `SightingNode`, `SightingNOde`).
pub fn is_sighting_node_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "##sightingnode" || lower == "sightingnode"
}

/// Extract the world-root-relative (or local) translation of a `##SightingNode` /
/// `SightingNode` from already-decoded [`SceneObject`]s.
///
/// Walks the parent chain up to the NIF root applying each parent's scale, rotation, and
/// translation so nested sighting nodes resolve accurately.
pub fn find_sighting_node_in_objects(objects: &[SceneObject]) -> Option<[f32; 3]> {
    let node = objects
        .iter()
        .find(|o| o.name.as_deref().is_some_and(is_sighting_node_name))?;
    let mut pos = node.transform.translation;
    let mut cur_parent = node.parent;
    let mut guard = 0usize;
    while let Some(parent_block) = cur_parent {
        if guard > objects.len() {
            break;
        }
        guard += 1;
        let Some(p) = objects.iter().find(|o| o.block == parent_block) else {
            break;
        };
        let t = &p.transform;
        let r = t.rotation;
        let s = t.scale;
        let sx = pos[0] * s;
        let sy = pos[1] * s;
        let sz = pos[2] * s;
        pos = [
            r[0] * sx + r[1] * sy + r[2] * sz + t.translation[0],
            r[3] * sx + r[4] * sy + r[5] * sz + t.translation[1],
            r[6] * sx + r[7] * sy + r[8] * sz + t.translation[2],
        ];
        cur_parent = p.parent;
    }
    Some(pos)
}

/// Extract the `##SightingNode` / `SightingNode` transform from a decoded NIF file
/// (Tier 1: reuse Bethesda's authored sight node from FNV's `crossgame\` NIF).
pub fn find_sighting_node_transform(file: &NifFile, data: &[u8], schema: &Schema) -> Option<[f32; 3]> {
    let dec = Decoded::new(file, data, schema);
    let objects = scene_objects(file, &dec);
    find_sighting_node_in_objects(&objects)
}

/// Per-EDID fine-tune offset `[dx, dy, dz]` for iconic Fallout 3 weapons.
pub fn edid_sight_fine_tune(edid: Option<&str>) -> [f32; 3] {
    let Some(raw) = edid else {
        return [0.0, 0.0, 0.0];
    };
    let lower = raw.trim().to_ascii_lowercase();
    EDID_FINE_TUNE
        .iter()
        .find(|(k, _)| *k == lower)
        .map_or([0.0, 0.0, 0.0], |(_, v)| *v)
}

/// Whether `anim_type` / `edid` represents a weapon excluded from procedural true iron
/// sights (scoped weapons, heavy launchers/minigun/flamer, Rock-It Launcher, laser
/// pistol/rifle, hand-to-hand, and melee).
pub fn is_excluded_from_procedural_sights(anim_type: &str, edid: Option<&str>) -> bool {
    let anim = anim_type.trim().to_ascii_lowercase();
    if anim.contains("hand to hand")
        || anim.contains("handtohand")
        || anim.contains("h2h")
        || anim.contains("unarmed")
        || anim.contains("melee")
        || anim.contains("1hm")
        || anim.contains("2hm")
        || anim.contains("2hl")
        || anim.contains("grenade")
        || anim.contains("mine")
        || anim.contains("thrown")
        || anim.contains("2hh")
        || anim.contains("launcher")
        || anim.contains("minigun")
        || anim.contains("flamer")
    {
        return true;
    }

    let Some(raw) = edid else {
        return false;
    };
    let e = raw.trim().to_ascii_lowercase();
    e.contains("scoped")
        || e.contains("sniper")
        || e.contains("minigun")
        || e.contains("flamer")
        || e.contains("fatman")
        || e.contains("missilelauncher")
        || e.contains("rockitlauncher")
        || e.contains("laserpistol")
        || e.contains("laserrifle")
        || e.contains("gatlinglaser")
        || e.contains("incinerator")
        || e.contains("tesla")
        || e.contains("melee")
        || e.contains("unarmed")
}

/// Weapon class parameters `(rear_behind_bounds_min, sight_height_above_top, min_rear_x_from_proj)`.
fn class_sight_params(anim_type: &str, edid: Option<&str>) -> (f32, f32, f32) {
    let anim = anim_type.trim().to_ascii_lowercase();
    let e = edid.unwrap_or("").trim().to_ascii_lowercase();
    let is_pistol = anim.contains("pistol") || anim.contains("1hp") || anim.contains("1hg") || e.contains("pistol") || e.contains("revolver") || e.contains("smg") && e.contains("10mm");
    let is_shotgun = anim.contains("shotgun") || e.contains("shotgun");
    if is_pistol {
        // Rear eye point sits modestly behind the slide, slight height above top rail.
        (4.2, 0.35, 8.0)
    } else if is_shotgun {
        // Shotguns: bead sight slightly lower, cheek-weld eye relief behind receiver.
        (5.5, 0.40, 14.0)
    } else {
        // Rifles & automatic rifles (`2ha`, `2hr`, plasma rifle, etc.).
        (5.0, 0.50, 15.0)
    }
}

/// Compute a procedural sighting-anchor point `[x, y, z]` in NIF local space for a
/// Fallout 3 weapon lacking an authored `##SightingNode` [design].
///
/// Follows the observed Gamebryo weapon NIF convention (`+X` barrel axis pointing toward
/// the muzzle, `+Y` up, `Z` lateral):
/// - Returns `None` for excluded weapons (scoped, Minigun, Flamer, FatMan,
///   MissileLauncher, RockItLauncher, LaserPistol/LaserRifle, Hand to Hand, Melee), or if
///   bounds are degenerate / non-finite.
/// - Centers laterally on the receiver/barrel (`projectile_node.z` when present, else
///   midpoint of `bounds_min[2]..bounds_max[2]`).
/// - Places `x` behind the receiver/muzzle along `-X`, derived from `projectile_node.x`
///   and `bounds_min[0]`.
/// - Places `y` at `top_of_receiver_y + class_sight_height`.
/// - Adds any compact fine-tune offset for iconic Fallout 3 weapons.
pub fn procedural_sight_anchor(
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    projectile_node: Option<[f32; 3]>,
    anim_type: &str,
    edid: Option<&str>,
) -> Option<[f32; 3]> {
    if is_excluded_from_procedural_sights(anim_type, edid) {
        return None;
    }
    if !(0..3).all(|i| bounds_min[i].is_finite() && bounds_max[i].is_finite() && bounds_max[i] >= bounds_min[i]) {
        return None;
    }
    if bounds_max[0] - bounds_min[0] < 0.5 || bounds_max[1] - bounds_min[1] < 0.5 {
        return None;
    }

    let (rear_pad, sight_height, min_behind_proj) = class_sight_params(anim_type, edid);
    let fine = edid_sight_fine_tune(edid);

    // Z is lateral across the weapon receiver/barrel.
    let z = match projectile_node {
        Some(p) if p[2].is_finite() => p[2],
        _ => 0.5 * (bounds_min[2] + bounds_max[2]),
    } + fine[2];

    // X points forward along the barrel toward the muzzle.
    let x_from_bounds = bounds_min[0] - rear_pad;
    let x = match projectile_node {
        Some(p) if p[0].is_finite() => (p[0] - min_behind_proj).min(x_from_bounds),
        _ => x_from_bounds,
    } + fine[0];

    // Y points upward in Bethesda weapon NIFs (verified live against 10mmpistol.nif).
    let top_of_receiver_y = match projectile_node {
        Some(p) if p[1].is_finite() => bounds_max[1].max(p[1] + 0.5),
        _ => bounds_max[1],
    };
    let y = top_of_receiver_y + sight_height + fine[1];

    if x.is_finite() && y.is_finite() && z.is_finite() {
        Some([x, y, z])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Transform;

    #[test]
    fn rifle_pistol_shotgun_produce_valid_eye_points_behind_barrel() {
        // Real Bethesda weapon NIF axes: +X barrel, +Y up, Z lateral.
        let car = procedural_sight_anchor(
            [-10.0, -2.0, -1.5],
            [32.0, 6.8, 1.5],
            Some([31.5, 4.9, 0.0]),
            "2HandAutomatic",
            Some("WeapChineseAssaultRifle"),
        )
        .expect("Chinese Assault Rifle should get a procedural sight anchor");
        assert!(car[0] < -10.0, "eye point sits behind receiver (-X): {car:?}");
        assert!(car[1] > 6.8, "eye point sits above receiver top (+Y): {car:?}");
        assert!(car[2].abs() < 1e-4, "eye point is centered on barrel lateral Z: {car:?}");

        let pistol = procedural_sight_anchor(
            [-2.0, -1.5, -0.8],
            [11.0, 5.2, 0.8],
            Some([10.8, 4.1, 0.0]),
            "1HandPistol",
            Some("WeapChinesePistol"),
        )
        .expect("Chinese Pistol should get a procedural sight anchor");
        assert!(pistol[0] < -2.0 && pistol[1] > 5.2);
        assert!(pistol[2].abs() < 1e-4);
        assert!(pistol[0] > car[0], "pistol sight sits closer to receiver than rifle");

        let shotty = procedural_sight_anchor(
            [-9.0, -2.5, -1.8],
            [28.0, 6.0, 1.8],
            Some([27.5, 4.5, 0.0]),
            "2HandRifle",
            Some("WeapCombatShotgun"),
        )
        .expect("Combat Shotgun should get a procedural sight anchor");
        assert!(shotty[0] < -9.0 && shotty[1] > 6.0);
        assert!(shotty[2].abs() < 1e-4);
    }

    #[test]
    fn excluded_weapons_return_none() {
        let bmin = [-5.0, -2.0, -2.0];
        let bmax = [30.0, 2.0, 8.0];
        let proj = Some([29.0, 0.0, 5.0]);
        for (anim, edid) in [
            ("2HandHandle", Some("WeapMinigun")),
            ("2HandAutomatic", Some("WeapMinigun")),
            ("2HandAutomatic", Some("WeapFlamer")),
            ("2HandLauncher", Some("WeapFatMan")),
            ("2HandLauncher", Some("WeapMissileLauncher")),
            ("2HandRifle", Some("WeapRockItLauncher")),
            ("1HandPistol", Some("WeapLaserPistol")),
            ("2HandRifle", Some("WeapLaserRifle")),
            ("2HandRifle", Some("WeapSniperRifleScoped")),
            ("2HandRifle", Some("Weap44MagnumScoped")),
            ("Hand to Hand", Some("WeapPowerFist")),
            ("1HandMelee", Some("WeapCombatKnife")),
            ("2HandMelee", Some("WeapSuperSledge")),
        ] {
            assert_eq!(
                procedural_sight_anchor(bmin, bmax, proj, anim, edid),
                None,
                "expected exclusion for anim={anim:?} edid={edid:?}"
            );
        }
    }

    #[test]
    fn all_nine_iconic_fo3_weapons_have_fine_tune_entries() {
        for edid in [
            "WeapChineseAssaultRifle",
            "WeapAssaultRifle",
            "WeapLincolnsRepeater",
            "WeapHuntingRifle",
            "WeapCombatShotgun",
            "WeapRailwayRifle",
            "WeapChinesePistol",
            "WeapInfiltrator",
            "WeapPlasmaRifle",
        ] {
            let tune = edid_sight_fine_tune(Some(edid));
            assert!(tune[0] < 0.0 && tune[1] > 0.0, "missing fine-tune (+Y up) for {edid}");
        }
    }

    #[test]
    fn find_sighting_node_walks_parent_transforms_and_matches_case_insensitively() {
        let objects = vec![
            SceneObject {
                block: 0,
                type_name: "NiNode".into(),
                name: Some("WeaponRoot".into()),
                parent: None,
                transform: Transform {
                    translation: [1.0, 2.0, 3.0],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 2.0,
                },
                is_node: true,
                children: vec![1],
            },
            SceneObject {
                block: 1,
                type_name: "NiNode".into(),
                name: Some("SightingNOde".into()),
                parent: Some(0),
                transform: Transform {
                    translation: [-4.0, 0.0, 2.5],
                    rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                },
                is_node: true,
                children: Vec::new(),
            },
        ];
        assert_eq!(find_sighting_node_in_objects(&objects), Some([-7.0, 2.0, 8.0]));
        assert!(is_sighting_node_name("##SightingNode"));
        assert!(is_sighting_node_name("SightingNode"));
        assert!(is_sighting_node_name("SightingNOde"));
        assert!(!is_sighting_node_name("ProjectileNode"));
    }

    #[test]
    fn degenerate_bounds_return_none() {
        assert_eq!(procedural_sight_anchor([0.0; 3], [0.0; 3], None, "2HandRifle", None), None);
        assert_eq!(
            procedural_sight_anchor([5.0, 0.0, 0.0], [1.0, 2.0, 3.0], None, "2HandRifle", None),
            None
        );
        assert_eq!(
            procedural_sight_anchor([f32::NAN, 0.0, 0.0], [10.0, 2.0, 3.0], None, "2HandRifle", None),
            None
        );
    }
}
