//! Pure-math geometry queries and model-space optic discovery for Code Mods 0.5.
//!
//! - Scene snapshot queries are implemented by fnv_codemod::phase5::Model.
//!   This module handles model-space discovery at load time.
//! - **Optic discovery** ([`discover_optic_in_shapes`], [`discover_optic_from_nif_bytes`],
//!   [`discover_optic_from_data`]): recovers an ocular eyepiece in weapon model space
//!   (root transform excluded, `+X` barrel, `+Y` up, `+Z` right) from named lens/scope
//!   shapes or coaxial circular tube fitting on merged meshes, rejecting barrels,
//!   revolver cylinders, helper geometry, and muzzle-tip sensors [design].

use bevy::math::{Affine3A, Mat3, Vec3};
use fnv_nif::scene::{scene_objects, Decoded, SceneObject, Transform as NifTransform};
use fnv_nif::{NifFile, Schema};
use std::collections::{HashMap, HashSet};

/// Safety caps on NIF geometry inspected by dynamic optic discovery [design].
const MAX_DISCOVERY_SHAPES: usize = 64;
const MAX_DISCOVERY_VERTICES_PER_SHAPE: usize = 65_536;

/// Algebraic 2D circle fit summary in the weapon cross-section `(y, z)` plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CircleFit {
    pub center_y: f32,
    pub center_z: f32,
    pub radius: f32,
    pub rel_rmse: f32,
    pub octants: u8,
    pub confidence: f32,
}

/// How dynamic geometry discovery identified an optic eyepiece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpticSource {
    NamedLens,
    NamedScope,
    CircularTube,
}

/// Dynamically discovered optic pose in weapon model space (`+X` barrel, `+Y` up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiscoveredOptic {
    pub centre: Vec3,
    pub radius: f32,
    pub forward: Vec3,
    pub up: Vec3,
    pub confidence: f32,
    pub source: OpticSource,
}

/// Model-space vertices for one shape (root transform excluded).
#[derive(Debug, Clone, Copy)]
pub struct ShapeVertices<'a> {
    pub name: Option<&'a str>,
    pub positions: &'a [[f32; 3]],
}

/// Algebraic Kåsa circle fit in 2D `(y, z)` with circularity & angular-coverage checks [design].
pub fn fit_circle_yz(
    pts: &[[f32; 2]],
    min_points: usize,
    min_radius: f32,
    max_radius: f32,
    max_rel_rmse: f32,
    min_octants: u8,
    max_gap_rad: f32,
) -> Option<CircleFit> {
    let n = pts.len();
    if n < min_points.max(6) {
        return None;
    }
    let (mut my, mut mz) = (0.0_f64, 0.0_f64);
    for &[y, z] in pts {
        if !(y.is_finite() && z.is_finite()) {
            return None;
        }
        my += y as f64;
        mz += z as f64;
    }
    my /= n as f64;
    mz /= n as f64;

    let (mut suu, mut suv, mut svv) = (0.0_f64, 0.0_f64, 0.0_f64);
    let (mut suuu, mut suvv, mut svvv, mut svuu) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    for &[y, z] in pts {
        let u = y as f64 - my;
        let v = z as f64 - mz;
        let u2 = u * u;
        let v2 = v * v;
        suu += u2;
        suv += u * v;
        svv += v2;
        suuu += u2 * u;
        svvv += v2 * v;
        suvv += u * v2;
        svuu += v * u2;
    }
    let det = suu * svv - suv * suv;
    if det.abs() < 1e-9 {
        return None;
    }
    let rhs1 = 0.5 * (suuu + suvv);
    let rhs2 = 0.5 * (svvv + svuu);
    let cy = (my + (rhs1 * svv - rhs2 * suv) / det) as f32;
    let cz = (mz + (suu * rhs2 - suv * rhs1) / det) as f32;
    if !(cy.is_finite() && cz.is_finite()) {
        return None;
    }

    let mut r_sum = 0.0_f64;
    let mut angles = Vec::with_capacity(n);
    for &[y, z] in pts {
        let dy = y - cy;
        let dz = z - cz;
        r_sum += (dy * dy + dz * dz).sqrt() as f64;
        angles.push(dz.atan2(dy));
    }
    let radius = (r_sum / n as f64) as f32;
    if !radius.is_finite() || radius < min_radius || radius > max_radius {
        return None;
    }

    let mut sq_err = 0.0_f64;
    for &[y, z] in pts {
        let ri = ((y - cy).powi(2) + (z - cz).powi(2)).sqrt() as f64;
        let d = ri - radius as f64;
        sq_err += d * d;
    }
    let rmse = (sq_err / n as f64).sqrt() as f32;
    let rel_rmse = rmse / radius;
    if !rel_rmse.is_finite() || rel_rmse > max_rel_rmse {
        return None;
    }

    angles.sort_by(f32::total_cmp);
    let mut oct_mask = 0u8;
    for &a in &angles {
        let idx =
            ((((a + std::f32::consts::PI) / std::f32::consts::TAU) * 8.0) as i32).rem_euclid(8);
        oct_mask |= 1u8 << idx;
    }
    let octants = oct_mask.count_ones() as u8;
    if octants < min_octants {
        return None;
    }

    let mut max_gap = (angles[0] + std::f32::consts::TAU) - angles[angles.len() - 1];
    for w in angles.windows(2) {
        max_gap = max_gap.max(w[1] - w[0]);
    }
    if max_gap > max_gap_rad {
        return None;
    }

    let err_score = (1.0 - (rel_rmse / max_rel_rmse) * 0.5).clamp(0.0, 1.0);
    let cov_score = (octants as f32 / 8.0).clamp(0.0, 1.0);
    let confidence = err_score * cov_score;
    Some(CircleFit {
        center_y: cy,
        center_z: cz,
        radius,
        rel_rmse,
        octants,
        confidence,
    })
}

fn is_named_lens(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("k9000") || lower.contains("eyeball") || lower.contains("glasses") {
        return false;
    }
    let stem = lower.split(':').next().unwrap_or(&lower);
    matches!(
        stem,
        "##scopelens"
            | "scopelens"
            | "lens"
            | "lens2"
            | "eyepiece"
            | "ocular"
            | "opticlens"
            | "optic_lens"
            | "rg_eyeglass"
    ) || stem.ends_with("scopelens")
}

fn is_named_scope(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("door")
        || lower.contains("mount")
        || lower.contains("rail")
        || lower.contains("cap")
        || lower.contains("cover")
    {
        return false;
    }
    lower.contains("scope") || lower.contains("optic") || lower.contains("acog")
}

fn should_skip_shape(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if is_named_lens(&lower) || is_named_scope(&lower) {
        return false;
    }
    if lower.starts_with("##") {
        return true;
    }
    const SKIP_PARTS: &[&str] = &[
        "weapon",
        "alphaholes",
        "suppressor",
        "supressor",
        "barrel",
        "ecell",
        "backpack",
        "sticker",
        "trigger",
        "hammer",
        "cylinder",
        "shell",
        "bullet",
        "speedloader",
        "clip",
        "magazine",
        "stock",
        "grip",
        "light",
        "laser",
        "flash",
        "door",
    ];
    SKIP_PARTS.iter().any(|p| lower.contains(p))
}

#[derive(Clone, Copy)]
struct RingCandidate {
    x: f32,
    fit: CircleFit,
    named_scope: bool,
}

fn yz_clusters(pts: &[Vec3], max_dist: f32) -> Vec<Vec<Vec3>> {
    let n = pts.len();
    let max_d2 = max_dist * max_dist;
    let mut visited = vec![false; n];
    let mut clusters = Vec::new();
    let mut stack = Vec::new();
    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        stack.push(start);
        let mut cluster = Vec::new();
        while let Some(u) = stack.pop() {
            let pu = pts[u];
            cluster.push(pu);
            for v in 0..n {
                if !visited[v] {
                    let dy = pts[v].y - pu.y;
                    let dz = pts[v].z - pu.z;
                    if dy * dy + dz * dz <= max_d2 {
                        visited[v] = true;
                        stack.push(v);
                    }
                }
            }
        }
        clusters.push(cluster);
    }
    clusters
}

fn try_named_lens_shape(positions: &[[f32; 3]], barrel_y: f32) -> Option<DiscoveredOptic> {
    let pts: Vec<Vec3> = positions
        .iter()
        .map(|&p| Vec3::from_array(p))
        .filter(|v| v.is_finite())
        .collect();
    if pts.len() < 8 {
        return None;
    }
    let min_x = pts.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    if min_x > 20.0 || min_x < -12.0 {
        return None;
    }
    let rear: Vec<Vec3> = pts.iter().copied().filter(|p| p.x <= min_x + 2.5).collect();
    if rear.len() < 8 {
        return None;
    }
    let mut by_slab: HashMap<i32, Vec<Vec3>> = HashMap::new();
    for &p in &rear {
        let key = (p.x / 0.05).round() as i32;
        by_slab.entry(key).or_default().push(p);
    }
    let mut best_ring: Option<(f32, CircleFit)> = None;
    for (slab, group) in by_slab {
        let yz: Vec<[f32; 2]> = group.iter().map(|p| [p.y, p.z]).collect();
        if let Some(fit) = fit_circle_yz(&yz, 8, 0.30, 3.5, 0.12, 6, 90.0_f32.to_radians()) {
            if fit.center_y < barrel_y - 1.0 || fit.center_z.abs() > 4.0 {
                continue;
            }
            let x = slab as f32 * 0.05;
            if best_ring.is_none_or(|(_, b)| {
                fit.radius > b.radius + 0.05
                    || ((fit.radius - b.radius).abs() <= 0.05 && fit.confidence > b.confidence)
            }) {
                best_ring = Some((x, fit));
            }
        }
    }
    let (rim_x, fit) = best_ring?;
    let has_rear_dome = rear.iter().any(|p| {
        p.x < rim_x - 0.02
            && ((p.y - fit.center_y).powi(2) + (p.z - fit.center_z).powi(2)).sqrt()
                < fit.radius * 0.45
    });
    let x = if has_rear_dome {
        min_x - 0.04
    } else {
        rim_x + 0.04
    };
    Some(DiscoveredOptic {
        centre: Vec3::new(x, fit.center_y, fit.center_z),
        radius: fit.radius,
        forward: Vec3::X,
        up: Vec3::Y,
        confidence: fit.confidence,
        source: OpticSource::NamedLens,
    })
}

/// Discover an ocular optic from weapon-space shapes (`+X` barrel, `+Y` up).
///
/// Rejects models without a `+X` barrel (`projectile_pos.x < 10.0`, e.g. cameras or
/// non-barrel items), flat plates, revolver cylinders, barrels, and muzzle sensors.
pub fn discover_optic_in_shapes(
    shapes: &[ShapeVertices<'_>],
    projectile_pos: Option<Vec3>,
) -> Option<DiscoveredOptic> {
    if let Some(proj) = projectile_pos {
        if !proj.is_finite() || proj.x < 10.0 {
            return None;
        }
    }
    let barrel_y = projectile_pos.map_or(5.0, |p| p.y);
    let min_center_y = barrel_y + 1.4;

    // Tier 1: explicit named lens shapes (except muzzle/off-axis sensors).
    let mut best_named_lens: Option<DiscoveredOptic> = None;
    for shape in shapes.iter().take(MAX_DISCOVERY_SHAPES) {
        let Some(name) = shape.name else { continue };
        if !is_named_lens(name) || shape.positions.len() > MAX_DISCOVERY_VERTICES_PER_SHAPE {
            continue;
        }
        if let Some(found) = try_named_lens_shape(shape.positions, barrel_y) {
            if best_named_lens.is_none_or(|b| found.confidence > b.confidence) {
                best_named_lens = Some(found);
            }
        }
    }
    if best_named_lens.is_some() {
        return best_named_lens;
    }

    // Tier 2: named scope tubes & merged-mesh coaxial circular tube fitting.
    let mut rings: Vec<RingCandidate> = Vec::new();
    for shape in shapes.iter().take(MAX_DISCOVERY_SHAPES) {
        if shape.positions.len() > MAX_DISCOVERY_VERTICES_PER_SHAPE {
            continue;
        }
        let name = shape.name.unwrap_or("");
        if should_skip_shape(name) {
            continue;
        }
        let named_scope = is_named_scope(name);
        let mut by_slab: HashMap<i32, Vec<Vec3>> = HashMap::new();
        for &raw in shape.positions {
            let p = Vec3::from_array(raw);
            if !p.is_finite() {
                continue;
            }
            if p.y >= barrel_y - 0.5 && (-8.0..=36.0).contains(&p.x) && p.z.abs() <= 3.0 {
                let key = (p.x / 0.04).round() as i32;
                by_slab.entry(key).or_default().push(p);
            }
        }
        for (slab, pts) in by_slab {
            if pts.len() < 10 || pts.len() > 512 {
                continue;
            }
            for cluster in yz_clusters(&pts, 1.0) {
                if cluster.len() < 10 {
                    continue;
                }
                let yz: Vec<[f32; 2]> = cluster.iter().map(|p| [p.y, p.z]).collect();
                if let Some(fit) = fit_circle_yz(&yz, 10, 0.55, 2.1, 0.08, 7, 75.0_f32.to_radians())
                {
                    if fit.center_y >= min_center_y {
                        rings.push(RingCandidate {
                            x: slab as f32 * 0.04,
                            fit,
                            named_scope,
                        });
                    }
                }
            }
        }
    }

    if rings.is_empty() {
        return None;
    }

    let mut best_tube: Option<(f32, f32, bool, DiscoveredOptic)> = None;
    for r0 in &rings {
        let coax: Vec<&RingCandidate> = rings
            .iter()
            .filter(|r1| {
                let dy = r1.fit.center_y - r0.fit.center_y;
                let dz = r1.fit.center_z - r0.fit.center_z;
                (dy * dy + dz * dz).sqrt() <= 0.30
            })
            .collect();
        if coax.len() < 2 {
            continue;
        }
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        for c in &coax {
            min_x = min_x.min(c.x);
            max_x = max_x.max(c.x);
        }
        let span = max_x - min_x;
        if span < 1.8 || min_x > 12.0 {
            continue;
        }
        let rear_rings: Vec<&&RingCandidate> =
            coax.iter().filter(|c| c.x <= min_x + 0.25).collect();
        if rear_rings.is_empty() {
            continue;
        }
        let avg_conf =
            rear_rings.iter().map(|c| c.fit.confidence).sum::<f32>() / rear_rings.len() as f32;
        if avg_conf < 0.55 {
            continue;
        }
        let (mut sum_y, mut sum_z) = (0.0_f32, 0.0_f32);
        let mut rear_radius = f32::INFINITY;
        for c in &rear_rings {
            sum_y += c.fit.center_y;
            sum_z += c.fit.center_z;
            rear_radius = rear_radius.min(c.fit.radius);
        }
        let cy = sum_y / rear_rings.len() as f32;
        let cz = sum_z / rear_rings.len() as f32;
        let is_named = coax.iter().any(|c| c.named_scope);
        let candidate = DiscoveredOptic {
            centre: Vec3::new(min_x, cy, cz),
            radius: rear_radius,
            forward: Vec3::X,
            up: Vec3::Y,
            confidence: avg_conf,
            source: if is_named {
                OpticSource::NamedScope
            } else {
                OpticSource::CircularTube
            },
        };
        let replace = match best_tube {
            None => true,
            Some((best_x, best_conf, best_named, _)) => {
                (is_named && !best_named)
                    || (is_named == best_named
                        && (min_x < best_x - 0.5
                            || ((min_x - best_x).abs() <= 0.5 && avg_conf > best_conf)))
            }
        };
        if replace {
            best_tube = Some((min_x, avg_conf, is_named, candidate));
        }
    }
    best_tube.map(|(_, _, _, optic)| optic)
}

fn nif_affine(t: &NifTransform) -> Affine3A {
    let m = Mat3::from_cols_array(&t.rotation).transpose();
    Affine3A::from_mat3_translation(m * t.scale, Vec3::from_array(t.translation))
}

fn object_transform_and_hidden<'a>(
    by_block: &HashMap<usize, &'a SceneObject>,
    dec: &Decoded,
    mut obj: &'a SceneObject,
) -> (Affine3A, bool) {
    let hidden_block = |b: usize| {
        dec.blocks
            .get(b)
            .and_then(|r| r.as_ref().ok())
            .and_then(|s| s.int("flags"))
            .is_some_and(|f| (f & 1) != 0)
    };
    let mut xf = if obj.parent.is_some() {
        nif_affine(&obj.transform)
    } else {
        Affine3A::IDENTITY
    };
    let mut hidden = hidden_block(obj.block);
    let mut cur = obj.parent;
    let mut depth = 0usize;
    while let Some(p) = cur {
        let Some(&parent_obj) = by_block.get(&p) else {
            break;
        };
        if parent_obj.parent.is_some() {
            xf = nif_affine(&parent_obj.transform) * xf;
        }
        hidden |= hidden_block(p);
        obj = parent_obj;
        cur = obj.parent;
        depth += 1;
        if depth > 512 {
            break;
        }
    }
    (xf, hidden)
}

/// Parse raw NIF bytes and run [`discover_optic_in_shapes`] in weapon model space.
pub fn discover_optic_from_nif_bytes(bytes: &[u8], schema: &Schema) -> Option<DiscoveredOptic> {
    let file = NifFile::parse(bytes, Some(schema)).ok()?;
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();

    let projectile_pos = objects
        .iter()
        .find(|o| {
            o.is_node
                && o.name.as_deref().is_some_and(|n| {
                    n.eq_ignore_ascii_case("ProjectileNode")
                        || n.eq_ignore_ascii_case("##ProjectileNode")
                })
        })
        .map(|o| {
            let (xf, _) = object_transform_and_hidden(&by_block, &dec, o);
            Vec3::from(xf.translation)
        });

    let mut owned_shapes: Vec<(Option<String>, Vec<[f32; 3]>)> = Vec::new();
    let mut seen_blocks = HashSet::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        if owned_shapes.len() >= MAX_DISCOVERY_SHAPES || !seen_blocks.insert(o.block) {
            continue;
        }
        let (xf, hidden) = object_transform_and_hidden(&by_block, &dec, o);
        if hidden {
            continue;
        }
        let Ok(shape) = &dec.blocks[o.block] else {
            continue;
        };
        let Some(data) = shape.block_ref("data").and_then(|r| dec.get(r)) else {
            continue;
        };
        let Some(raw_verts) = data.floats("vertices") else {
            continue;
        };
        let vert_count = raw_verts.len() / 3;
        if vert_count == 0 || vert_count > MAX_DISCOVERY_VERTICES_PER_SHAPE {
            continue;
        }
        let transformed: Vec<[f32; 3]> = raw_verts
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&v| xf.transform_point3(Vec3::from_array(v)).to_array())
            .collect();
        owned_shapes.push((o.name.clone(), transformed));
    }

    let borrowed: Vec<ShapeVertices<'_>> = owned_shapes
        .iter()
        .map(|(n, p)| ShapeVertices {
            name: n.as_deref(),
            positions: p.as_slice(),
        })
        .collect();
    discover_optic_in_shapes(&borrowed, projectile_pos)
}

/// Load a NIF from `GameData` (VFS + schema) and run dynamic optic discovery.
pub fn discover_optic_from_data(
    path: &str,
    data: &nvf_assets::data::GameData,
) -> Option<DiscoveredOptic> {
    let bytes = data.read(path)?;
    nvf_assets::guard::guarded(|| Ok(discover_optic_from_nif_bytes(&bytes, &data.schema)))
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_points(x: f32, cy: f32, cz: f32, r: f32, count: usize) -> Vec<[f32; 3]> {
        (0..count)
            .map(|i| {
                let a = (i as f32 / count as f32) * std::f32::consts::TAU;
                [x, cy + r * a.cos(), cz + r * a.sin()]
            })
            .collect()
    }

    #[test]
    fn circle_fit_accepts_rings_and_rejects_partial_arcs_or_squares() {
        let full: Vec<[f32; 2]> = (0..24)
            .map(|i| {
                let a = (i as f32 / 24.0) * std::f32::consts::TAU;
                [10.0 + 1.1 * a.cos(), -0.5 + 1.1 * a.sin()]
            })
            .collect();
        let fit = fit_circle_yz(&full, 10, 0.5, 2.0, 0.08, 7, 75.0_f32.to_radians()).unwrap();
        assert!((fit.center_y - 10.0).abs() < 1e-4);
        assert!((fit.center_z + 0.5).abs() < 1e-4);
        assert!((fit.radius - 1.1).abs() < 1e-4);
        assert!(fit.confidence > 0.9);

        // Partial 180-degree arc must fail octant coverage.
        let half: Vec<[f32; 2]> = (0..16)
            .map(|i| {
                let a = (i as f32 / 15.0) * std::f32::consts::PI;
                [10.0 + 1.1 * a.cos(), 1.1 * a.sin()]
            })
            .collect();
        assert!(fit_circle_yz(&half, 10, 0.5, 2.0, 0.08, 7, 75.0_f32.to_radians()).is_none());

        // Square rail perimeter must fail relative RMSE.
        let mut square = Vec::new();
        for k in 0..4 {
            let t = -1.0 + 0.5 * k as f32;
            square.push([10.0 + t, 1.0]);
            square.push([10.0 + 1.0, t]);
            square.push([10.0 - t, -1.0]);
            square.push([10.0 - 1.0, -t]);
        }
        assert!(fit_circle_yz(&square, 10, 0.5, 2.0, 0.08, 7, 75.0_f32.to_radians()).is_none());
    }

    #[test]
    fn dynamic_discovery_finds_named_and_merged_optics_and_rejects_false_positives() {
        // 1. Named lens shape with convex rear dome.
        let mut lens_pts = ring_points(2.0, 11.2, 0.0, 0.95, 16);
        lens_pts.push([1.85, 11.2, 0.0]);
        lens_pts.extend(ring_points(14.0, 11.2, 0.0, 1.15, 16));
        let named = discover_optic_in_shapes(
            &[ShapeVertices {
                name: Some("##ScopeLens:0"),
                positions: &lens_pts,
            }],
            Some(Vec3::new(40.0, 6.0, 0.0)),
        )
        .unwrap();
        assert_eq!(named.source, OpticSource::NamedLens);
        assert!(named.centre.x < 1.85);
        assert!((named.centre.y - 11.2).abs() < 1e-3);
        assert!((named.radius - 0.95).abs() < 1e-3);

        // 2. Merged body mesh with a side-mounted scope tube + unrelated barrel below.
        let mut merged = Vec::new();
        merged.extend(ring_points(1.5, 9.8, -1.2, 0.92, 16));
        merged.extend(ring_points(4.5, 9.8, -1.2, 0.92, 16));
        merged.extend(ring_points(10.0, 9.8, -1.2, 1.05, 16));
        merged.extend(ring_points(30.0, 6.0, 0.0, 0.65, 16)); // barrel at barrel_y
        let tube = discover_optic_in_shapes(
            &[ShapeVertices {
                name: Some("CustomRifle:0"),
                positions: &merged,
            }],
            Some(Vec3::new(36.0, 6.0, 0.0)),
        )
        .unwrap();
        assert_eq!(tube.source, OpticSource::CircularTube);
        assert!((tube.centre.x - 1.5).abs() < 0.05);
        assert!((tube.centre.y - 9.8).abs() < 1e-2);
        assert!((tube.centre.z + 1.2).abs() < 1e-2);
        assert!((tube.radius - 0.92).abs() < 1e-2);

        // 3. Reject false positives: tiny peep sight + cylinder + muzzle K9000 sensor + camera.
        let mut fp = Vec::new();
        fp.extend(ring_points(2.0, 8.5, 0.0, 0.28, 16)); // peep sight (too small)
        fp.extend(ring_points(5.0, 8.5, 0.0, 0.28, 16));
        fp.extend(ring_points(6.0, 5.5, 0.0, 1.4, 16)); // revolver cylinder (at barrel height)
        fp.extend(ring_points(9.0, 5.5, 0.0, 1.4, 16));
        let k9000_sensor = ring_points(68.0, -8.0, -6.8, 0.75, 16);
        assert!(discover_optic_in_shapes(
            &[
                ShapeVertices {
                    name: Some("IronPistol:0"),
                    positions: &fp,
                },
                ShapeVertices {
                    name: Some("##K9000Lens:0"),
                    positions: &k9000_sensor,
                },
            ],
            Some(Vec3::new(22.0, 5.8, 0.0)),
        )
        .is_none());

        // Camera (non-+X barrel) rejected even with circular lens ring.
        let cam_lens = ring_points(4.0, 12.0, 0.0, 1.2, 16);
        assert!(discover_optic_in_shapes(
            &[ShapeVertices {
                name: Some("Lens"),
                positions: &cam_lens,
            }],
            Some(Vec3::new(4.7, 12.5, 0.0)),
        )
        .is_none());
    }
}
