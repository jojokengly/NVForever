// SPDX-License-Identifier: MIT OR Apache-2.0
//! Non-destructive live terrain sculpting (`Shape the land`: all 8 brushes),
//! live ground texture/tint painting (`Paint the ground`), undo/reset history,
//! sparse height-delta sampling, and nearby static surface triangle extraction
//! (for climbing vines and hanging plants).
//!
//! Operates purely in-memory on loaded Bevy `LandMesh` vertex buffers and
//! read-only `WorldData` records — never mutates `.esm`/`.esp` plugin files
//! and contains zero game-specific or content-specific IDs/names.

use bevy::asset::{AssetId, RenderAssetUsages};
use bevy::camera::primitives::Aabb;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::transform::TransformSystems;
use std::collections::{HashMap, HashSet};

/// Conversion factor between game units and Three.js metres (`1m = 70` game units).
const GAME_UNITS_PER_METRE: f32 = 70.0;
/// Spatial hash cell spacing (game units) for [`TerrainEditState::height_delta_at`].
const DELTA_GRID_STEP: f32 = 64.0;
/// Bounded undo/replay stroke history length.
const MAX_HISTORY_STROKES: usize = 4096;
/// Height amplitude (game units) for `Raise` and `Lower` at `strength = 1.0`.
const RAISE_LOWER_SCALE: f32 = 45.0;
/// Height amplitude (game units) for `Bumps` at `strength = 1.0`.
const BUMPS_SCALE: f32 = 50.0;
/// Height amplitude (game units) for `Stamp` at `strength = 1.0`.
const STAMP_SCALE: f32 = 60.0;
/// Thermal erosion talus slope threshold (`dz / horiz`) for `Crumble`.
const TALUS_THRESHOLD: f32 = 0.55;
/// Halo margin (game units) around brush radius for seamless neighbor graphs across seams.
const SEAM_HALO_UNITS: f32 = 256.0;
/// Quantization multiplier for welding coinciding vertices across quadrant/cell seams (0.25 units).
const VERTEX_WELD_SCALE: f32 = 4.0;
/// Surface extraction minimum object side length in game units (~0.25 m).
const SURFACE_MIN_SIDE_GAME: f32 = 17.5;
/// Surface extraction maximum object side length in game units (~60 m).
const SURFACE_MAX_SIDE_GAME: f32 = 4200.0;
/// Extra cell search padding (game units) for large objects whose bounds overlap the query circle.
const SURFACE_SEARCH_PAD_GAME: f32 = 512.0;

/// Bevy plugin wiring live non-destructive terrain sculpting and ground painting.
///
/// Strictly gated on NVForever's standard `dev_mode` opt-in (`--codemod-dev` or
/// `NVF_CODEMOD_DEV=1`): when `enabled == false`, no `PostUpdate` systems are
/// registered and `LandMesh` assets keep their normal `RENDER_WORLD`-only lifecycle
/// with zero CPU mesh retention or per-frame traversal overhead.
pub struct CodemodTerrainPlugin {
    pub enabled: bool,
}

impl Plugin for CodemodTerrainPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TerrainEditQueue>()
            .init_resource::<TerrainEditState>();
        if self.enabled {
            app.add_systems(
                PostUpdate,
                (retain_and_sync_land_meshes, apply_terrain_edits)
                    .chain()
                    .after(TransformSystems::Propagate),
            );
        }
    }
}

/// Sculpting brush modes exposed by Scene Designer (`Shape the land`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerrainBrushKind {
    Raise,
    Lower,
    Smooth,
    Flatten,
    Bumps,
    Stamp,
    Crumble,
    RainWear,
}

/// One live terrain sculpting stroke in game-space coordinates.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TerrainSculptStroke {
    pub kind: TerrainBrushKind,
    pub center_xy: [f32; 2],   // game space (x, y)
    pub radius: f32,           // game units (e.g. 560.0 = 8m)
    pub strength: f32,         // 0.0..2.0
    pub soft_edge: f32,        // 0.0..1.0 falloff softness
    #[serde(default)]
    pub target_z: Option<f32>, // used by Flatten
    #[serde(default)]
    pub seed: u32,             // deterministic noise seed for Bumps/Stamp
}

/// One live ground vertex-tint / folded-layer-opacity painting stroke in game space.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TerrainPaintStroke {
    pub center_xy: [f32; 2],        // game space (x, y)
    pub radius: f32,                // game units
    pub strength: f32,              // 0.0..1.0
    pub soft_edge: f32,             // 0.0..1.0
    #[serde(default)]
    pub tint_rgb: Option<[f32; 3]>, // linear/sRGB ground tint [0..1]
    #[serde(default)]
    pub layer_slot: Option<u8>,     // 0..=3 folded terrain layer slot
    #[serde(default)]
    pub layer_weight: f32,          // target opacity 0.0..1.0 for layer_slot
}

/// Per-frame inbound command queue consumed by [`CodemodTerrainPlugin`].
#[derive(Resource, Default, Debug)]
pub struct TerrainEditQueue {
    pub sculpts: Vec<TerrainSculptStroke>,
    pub paints: Vec<TerrainPaintStroke>,
    pub undo_count: u32,
    pub reset_all: bool,
}

#[derive(Clone, Debug)]
struct OriginalMeshBackup {
    positions: Vec<[f32; 3]>,
    normals: Option<Vec<[f32; 3]>>,
    tangents: Option<Vec<[f32; 4]>>,
    colors: Option<Vec<[f32; 4]>>,
    uv1: Option<Vec<[f32; 2]>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RecordedTerrainStroke {
    Sculpt(TerrainSculptStroke),
    Paint(TerrainPaintStroke),
}

impl RecordedTerrainStroke {
    fn xy_bounds(&self) -> (Vec2, f32) {
        match self {
            Self::Sculpt(s) => (Vec2::from_array(s.center_xy), s.radius.max(0.0) + SEAM_HALO_UNITS),
            Self::Paint(p) => (Vec2::from_array(p.center_xy), p.radius.max(0.0) + 1.0),
        }
    }
}

/// Live in-memory terrain editing state, original mesh snapshots, undo history,
/// and sparse height-delta grid for placement/raycast synchronization.
#[derive(Resource, Default, Debug)]
pub struct TerrainEditState {
    originals: HashMap<AssetId<Mesh>, OriginalMeshBackup>,
    history: Vec<RecordedTerrainStroke>,
    sparse_deltas: HashMap<(i32, i32), f32>,
    synced_meshes: HashSet<AssetId<Mesh>>,
}

impl TerrainEditState {
    /// Total number of active (non-undone) strokes in the current edit history.
    pub fn stroke_count(&self) -> usize {
        self.history.len()
    }

    /// Bilinearly sampled sculpted height offset (game units) at world game-space `(x, y)`.
    pub fn height_delta_at(&self, x: f32, y: f32) -> f32 {
        if self.sparse_deltas.is_empty() || !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        let gx = x / DELTA_GRID_STEP;
        let gy = y / DELTA_GRID_STEP;
        let ix = gx.floor() as i32;
        let iy = gy.floor() as i32;
        let fx = (gx - ix as f32).clamp(0.0, 1.0);
        let fy = (gy - iy as f32).clamp(0.0, 1.0);
        let d00 = self.sparse_deltas.get(&(ix, iy)).copied().unwrap_or(0.0);
        let d10 = self.sparse_deltas.get(&(ix + 1, iy)).copied().unwrap_or(0.0);
        let d01 = self.sparse_deltas.get(&(ix, iy + 1)).copied().unwrap_or(0.0);
        let d11 = self.sparse_deltas.get(&(ix + 1, iy + 1)).copied().unwrap_or(0.0);
        let d0 = d00 + (d10 - d00) * fx;
        let d1 = d01 + (d11 - d01) * fx;
        d0 + (d1 - d0) * fy
    }

    /// Export the current non-destructive edit history and sparse height deltas as deterministic JSON.
    pub fn export_delta_json(&self) -> serde_json::Value {
        let mut deltas: Vec<((i32, i32), f32)> = self
            .sparse_deltas
            .iter()
            .filter(|(_, dz)| dz.is_finite() && dz.abs() >= 1e-4)
            .map(|(&k, &v)| (k, v))
            .collect();
        deltas.sort_by_key(|&(k, _)| k);
        let height_deltas: Vec<serde_json::Value> = deltas
            .into_iter()
            .map(|((gx, gy), dz)| {
                serde_json::json!({
                    "gx": gx,
                    "gy": gy,
                    "x": gx as f32 * DELTA_GRID_STEP,
                    "y": gy as f32 * DELTA_GRID_STEP,
                    "dz": dz,
                })
            })
            .collect();
        serde_json::json!({
            "version": 1,
            "stroke_count": self.history.len(),
            "modified_mesh_count": self.originals.len(),
            "grid_step": DELTA_GRID_STEP,
            "strokes": self.history,
            "height_deltas": height_deltas,
        })
    }
}

type LandMeshQuery<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static Mesh3d, &'static GlobalTransform, Option<&'static mut Aabb>),
    With<crate::terrain::LandMesh>,
>;

/// Retain CPU vertex buffers on newly spawned `LandMesh` assets before Bevy's
/// `ExtractSchedule` strips `RENDER_WORLD`-only meshes, and replay existing
/// strokes onto any newly streamed or LOD-rebuilt quadrant meshes.
fn retain_and_sync_land_meshes(
    mut state: ResMut<TerrainEditState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut land_meshes: LandMeshQuery,
) {
    if !state.originals.is_empty() {
        state.originals.retain(|id, _| meshes.contains(*id));
    }
    if !state.synced_meshes.is_empty() {
        state.synced_meshes.retain(|id| meshes.contains(*id));
    }

    let mut newly_seen: HashSet<AssetId<Mesh>> = HashSet::new();
    for (_, mesh3d, _, _) in land_meshes.iter() {
        let id = mesh3d.0.id();
        if state.synced_meshes.contains(&id) {
            continue;
        }
        if let Some(mesh) = meshes.get_mut_untracked(id) {
            let needs_retain = mesh.asset_usage == RenderAssetUsages::RENDER_WORLD
                && mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).is_ok();
            if needs_retain {
                mesh.asset_usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
            }
        }
        state.synced_meshes.insert(id);
        newly_seen.insert(id);
    }

    if newly_seen.is_empty() || state.history.is_empty() {
        return;
    }

    // Filter to newly spawned meshes whose world XY bounds overlap at least one recorded stroke.
    let mut replay_targets: HashSet<AssetId<Mesh>> = HashSet::new();
    for (_, mesh3d, gtf, aabb) in land_meshes.iter() {
        let id = mesh3d.0.id();
        if !newly_seen.contains(&id) {
            continue;
        }
        let Some(mesh) = meshes.get(id) else { continue };
        let Some((lo, hi)) = land_mesh_xy_bounds(gtf, aabb, mesh) else {
            continue;
        };
        let overlaps_any = state.history.iter().any(|rec| {
            let (center, r) = rec.xy_bounds();
            aabb_intersects_circle_xy(lo, hi, center, r)
        });
        if overlaps_any {
            replay_targets.insert(id);
        }
    }

    if replay_targets.is_empty() {
        return;
    }

    let history_snapshot = state.history.clone();
    for stroke in &history_snapshot {
        match stroke {
            RecordedTerrainStroke::Sculpt(s) => {
                apply_sculpt_stroke(
                    &mut state,
                    &mut meshes,
                    &mut land_meshes,
                    s,
                    Some(&replay_targets),
                    false,
                );
            }
            RecordedTerrainStroke::Paint(p) => {
                apply_paint_stroke(
                    &mut state,
                    &mut meshes,
                    &mut land_meshes,
                    p,
                    Some(&replay_targets),
                );
            }
        }
    }
}

/// Drain [`TerrainEditQueue`] and apply resets, undos, sculpts, and paints live in-place.
fn apply_terrain_edits(
    mut queue: ResMut<TerrainEditQueue>,
    mut state: ResMut<TerrainEditState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut land_meshes: LandMeshQuery,
) {
    if !queue.reset_all
        && queue.undo_count == 0
        && queue.sculpts.is_empty()
        && queue.paints.is_empty()
    {
        return;
    }

    if queue.reset_all {
        queue.reset_all = false;
        queue.undo_count = 0;
        restore_all_meshes(&state.originals, &mut meshes, &mut land_meshes);
        state.history.clear();
        state.sparse_deltas.clear();
        state.originals.clear();
    } else if queue.undo_count > 0 {
        let undo = std::mem::take(&mut queue.undo_count) as usize;
        let keep = state.history.len().saturating_sub(undo);
        state.history.truncate(keep);
        restore_all_meshes(&state.originals, &mut meshes, &mut land_meshes);
        state.sparse_deltas.clear();
        if state.history.is_empty() {
            state.originals.clear();
        } else {
            let replay = state.history.clone();
            for stroke in &replay {
                match stroke {
                    RecordedTerrainStroke::Sculpt(s) => {
                        apply_sculpt_stroke(&mut state, &mut meshes, &mut land_meshes, s, None, true);
                    }
                    RecordedTerrainStroke::Paint(p) => {
                        apply_paint_stroke(&mut state, &mut meshes, &mut land_meshes, p, None);
                    }
                }
            }
        }
    }

    let sculpts: Vec<TerrainSculptStroke> = std::mem::take(&mut queue.sculpts);
    for stroke in sculpts {
        if !is_valid_sculpt(&stroke) {
            continue;
        }
        if state.history.len() >= MAX_HISTORY_STROKES {
            warn!(
                "codemod terrain: stroke history cap ({MAX_HISTORY_STROKES}) reached; refusing sculpt stroke to preserve exact replay/undo consistency"
            );
            break;
        }
        let resolved = apply_sculpt_stroke(&mut state, &mut meshes, &mut land_meshes, &stroke, None, true)
            .unwrap_or(stroke);
        state.history.push(RecordedTerrainStroke::Sculpt(resolved));
    }

    let paints: Vec<TerrainPaintStroke> = std::mem::take(&mut queue.paints);
    for stroke in paints {
        if !is_valid_paint(&stroke) {
            continue;
        }
        if state.history.len() >= MAX_HISTORY_STROKES {
            warn!(
                "codemod terrain: stroke history cap ({MAX_HISTORY_STROKES}) reached; refusing paint stroke to preserve exact replay/undo consistency"
            );
            break;
        }
        apply_paint_stroke(&mut state, &mut meshes, &mut land_meshes, &stroke, None);
        state.history.push(RecordedTerrainStroke::Paint(stroke));
    }
}

fn is_valid_sculpt(s: &TerrainSculptStroke) -> bool {
    s.center_xy[0].is_finite()
        && s.center_xy[1].is_finite()
        && s.radius.is_finite()
        && s.radius > 1e-3
        && s.strength.is_finite()
        && s.strength > 0.0
        && s.soft_edge.is_finite()
}

fn is_valid_paint(p: &TerrainPaintStroke) -> bool {
    p.center_xy[0].is_finite()
        && p.center_xy[1].is_finite()
        && p.radius.is_finite()
        && p.radius > 1e-3
        && p.strength.is_finite()
        && p.strength > 0.0
        && p.soft_edge.is_finite()
        && (p.tint_rgb.is_some() || p.layer_slot.is_some())
}

/// Smooth radial brush falloff: `1.0` inside inner plateau `(1.0 - soft_edge) * radius`,
/// cubic Hermite (`3t^2 - 2t^3`) taper to `0.0` at `radius`.
pub(crate) fn brush_weight(dist: f32, radius: f32, soft_edge: f32) -> f32 {
    if !dist.is_finite() || !radius.is_finite() || radius <= 1e-4 || dist < 0.0 || dist >= radius {
        return 0.0;
    }
    let soft = soft_edge.clamp(0.0, 1.0);
    let inner = (1.0 - soft) * radius;
    if dist <= inner {
        return 1.0;
    }
    let denom = (radius - inner).max(1e-6);
    let t = (1.0 - (dist - inner) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash2d(ix: i32, iy: i32, seed: u32) -> f32 {
    let mut h = (ix as u32)
        .wrapping_mul(0x9E37_79B1)
        ^ (iy as u32).wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h as f32) * (1.0 / u32::MAX as f32)
}

#[inline]
fn value_noise_2d(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let v00 = hash2d(ix, iy, seed);
    let v10 = hash2d(ix + 1, iy, seed);
    let v01 = hash2d(ix, iy + 1, seed);
    let v11 = hash2d(ix + 1, iy + 1, seed);
    let vx0 = v00 + (v10 - v00) * ux;
    let vx1 = v01 + (v11 - v01) * ux;
    vx0 + (vx1 - vx0) * uy
}

/// Deterministic signed 2D fractional Brownian motion in `[-1.0, 1.0]`.
fn fbm_2d(x: f32, y: f32, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.0f32;
    let mut amp = 1.0f32;
    let mut freq = 1.0f32;
    let mut norm = 0.0f32;
    for oct in 0..octaves.max(1) {
        let s = seed.wrapping_add(oct.wrapping_mul(0x9E37_79B9));
        let n = value_noise_2d(x * freq, y * freq, s) * 2.0 - 1.0;
        sum += n * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    if norm > 0.0 {
        (sum / norm).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn local_to_game(gtf: &GlobalTransform, local: [f32; 3]) -> Vec3 {
    crate::world::bevy_to_game(gtf.transform_point(Vec3::from_array(local)))
}

#[inline]
fn weld_key(wx: f32, wy: f32) -> (i64, i64) {
    (
        (wx * VERTEX_WELD_SCALE).round() as i64,
        (wy * VERTEX_WELD_SCALE).round() as i64,
    )
}

#[inline]
fn aabb_intersects_circle_xy(lo: Vec2, hi: Vec2, center: Vec2, radius: f32) -> bool {
    let closest = center.clamp(lo, hi);
    closest.distance_squared(center) <= radius * radius
}

fn land_mesh_xy_bounds(
    gtf: &GlobalTransform,
    aabb: Option<&Aabb>,
    mesh: &Mesh,
) -> Option<(Vec2, Vec2)> {
    if let Some(aabb) = aabb {
        let aff = gtf.affine();
        let center_b = Vec3::from(aff.transform_point3a(aabb.center));
        let half_local = Vec3::from(aabb.half_extents);
        let half_b = Vec3::from(aff.matrix3.x_axis).abs() * half_local.x
            + Vec3::from(aff.matrix3.y_axis).abs() * half_local.y
            + Vec3::from(aff.matrix3.z_axis).abs() * half_local.z;
        let min_b = center_b - half_b;
        let max_b = center_b + half_b;
        // bevy_to_game: gx = bx, gy = -bz
        return Some((Vec2::new(min_b.x, -max_b.z), Vec2::new(max_b.x, -min_b.z)));
    }
    let Ok(Some(VertexAttributeValues::Float32x3(pos))) =
        mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
    else {
        return None;
    };
    let mut iter = pos.iter();
    let first = local_to_game(gtf, *iter.next()?);
    let mut lo = Vec2::new(first.x, first.y);
    let mut hi = lo;
    for &p in iter {
        let g = local_to_game(gtf, p);
        let xy = Vec2::new(g.x, g.y);
        lo = lo.min(xy);
        hi = hi.max(xy);
    }
    Some((lo, hi))
}

fn mesh_aabb_from_positions(positions: &[[f32; 3]]) -> Option<Aabb> {
    let mut iter = positions.iter();
    let first = Vec3::from_array(*iter.next()?);
    let mut lo = first;
    let mut hi = first;
    for &p in iter {
        let v = Vec3::from_array(p);
        lo = lo.min(v);
        hi = hi.max(v);
    }
    Some(Aabb::from_min_max(lo, hi))
}

fn mesh_triangles(mesh: &Mesh, vert_count: usize) -> Vec<[usize; 3]> {
    match mesh.try_indices_option() {
        Ok(Some(Indices::U32(idx))) => idx
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|c| {
                let (a, b, d) = (c[0] as usize, c[1] as usize, c[2] as usize);
                (a < vert_count && b < vert_count && d < vert_count).then_some([a, b, d])
            })
            .collect(),
        Ok(Some(Indices::U16(idx))) => idx
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|c| {
                let (a, b, d) = (usize::from(c[0]), usize::from(c[1]), usize::from(c[2]));
                (a < vert_count && b < vert_count && d < vert_count).then_some([a, b, d])
            })
            .collect(),
        Ok(None) => (0..(vert_count / 3))
            .map(|t| [t * 3, t * 3 + 1, t * 3 + 2])
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn snapshot_original_if_missing(
    originals: &mut HashMap<AssetId<Mesh>, OriginalMeshBackup>,
    mesh_id: AssetId<Mesh>,
    mesh: &Mesh,
) -> bool {
    if originals.contains_key(&mesh_id) {
        return true;
    }
    let Ok(Some(VertexAttributeValues::Float32x3(pos))) =
        mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
    else {
        return false;
    };
    let normals = match mesh.try_attribute_option(Mesh::ATTRIBUTE_NORMAL) {
        Ok(Some(VertexAttributeValues::Float32x3(nor))) => Some(nor.clone()),
        Ok(_) => None,
        Err(_) => return false,
    };
    let tangents = match mesh.try_attribute_option(Mesh::ATTRIBUTE_TANGENT) {
        Ok(Some(VertexAttributeValues::Float32x4(tan))) => Some(tan.clone()),
        _ => None,
    };
    let colors = match mesh.try_attribute_option(Mesh::ATTRIBUTE_COLOR) {
        Ok(Some(VertexAttributeValues::Float32x4(col))) => Some(col.clone()),
        _ => None,
    };
    let uv1 = match mesh.try_attribute_option(Mesh::ATTRIBUTE_UV_1) {
        Ok(Some(VertexAttributeValues::Float32x2(uv))) => Some(uv.clone()),
        _ => None,
    };
    originals.insert(
        mesh_id,
        OriginalMeshBackup {
            positions: pos.clone(),
            normals,
            tangents,
            colors,
            uv1,
        },
    );
    true
}

fn restore_all_meshes(
    originals: &HashMap<AssetId<Mesh>, OriginalMeshBackup>,
    meshes: &mut Assets<Mesh>,
    land_meshes: &mut LandMeshQuery,
) {
    let mut restored_aabbs: HashMap<AssetId<Mesh>, Aabb> = HashMap::new();
    for (&mesh_id, backup) in originals {
        let Some(mut mesh) = meshes.get_mut(mesh_id) else {
            continue;
        };
        if !mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD)
            && mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).is_err()
        {
            continue;
        }
        let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_POSITION, backup.positions.clone());
        match &backup.normals {
            Some(nor) => {
                let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor.clone());
            }
            None => {
                let _ = mesh.try_remove_attribute(Mesh::ATTRIBUTE_NORMAL);
            }
        }
        match &backup.tangents {
            Some(tan) => {
                let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_TANGENT, tan.clone());
            }
            None => {
                let _ = mesh.try_remove_attribute(Mesh::ATTRIBUTE_TANGENT);
            }
        }
        match &backup.colors {
            Some(col) => {
                let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_COLOR, col.clone());
            }
            None => {
                let _ = mesh.try_remove_attribute(Mesh::ATTRIBUTE_COLOR);
            }
        }
        match &backup.uv1 {
            Some(uv1) => {
                let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_UV_1, uv1.clone());
            }
            None => {
                let _ = mesh.try_remove_attribute(Mesh::ATTRIBUTE_UV_1);
            }
        }
        if let Some(aabb) = mesh_aabb_from_positions(&backup.positions) {
            restored_aabbs.insert(mesh_id, aabb);
        }
    }
    for (_, mesh3d, _, aabb) in land_meshes.iter_mut() {
        if let (Some(mut aabb), Some(&new_aabb)) = (aabb, restored_aabbs.get(&mesh3d.0.id())) {
            *aabb = new_aabb;
        }
    }
}

struct SculptCandidate {
    entity: Entity,
    mesh_id: AssetId<Mesh>,
    gtf: GlobalTransform,
    editable: bool,
    tris: Vec<[usize; 3]>,
    vert_to_welded: Vec<usize>,
}

struct WeldedVertex {
    wx: f32,
    wy: f32,
    old_z: f32,
    weight: f32,
}

fn apply_sculpt_stroke(
    state: &mut TerrainEditState,
    meshes: &mut Assets<Mesh>,
    land_meshes: &mut LandMeshQuery,
    stroke: &TerrainSculptStroke,
    target_filter: Option<&HashSet<AssetId<Mesh>>>,
    update_sparse_deltas: bool,
) -> Option<TerrainSculptStroke> {
    let center = Vec2::from_array(stroke.center_xy);
    let radius = stroke.radius.max(1e-3);
    let strength = stroke.strength.clamp(0.0, 2.0);
    let soft_edge = stroke.soft_edge.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return None;
    }

    let needs_neighbors = matches!(
        stroke.kind,
        TerrainBrushKind::Smooth | TerrainBrushKind::Crumble | TerrainBrushKind::RainWear
    );
    let search_r = if needs_neighbors {
        radius + SEAM_HALO_UNITS
    } else {
        radius + 1.0
    };

    let mut seen_ids: HashSet<AssetId<Mesh>> = HashSet::new();
    let mut candidates: Vec<SculptCandidate> = Vec::new();
    let mut welded_index: HashMap<(i64, i64), usize> = HashMap::new();
    let mut welded: Vec<WeldedVertex> = Vec::new();
    let mut any_editable = false;
    let mut any_in_brush = false;

    for (entity, mesh3d, gtf, aabb) in land_meshes.iter() {
        let mesh_id = mesh3d.0.id();
        if !seen_ids.insert(mesh_id) {
            continue;
        }
        let editable = target_filter.is_none_or(|f| f.contains(&mesh_id));
        if !editable && target_filter.is_some() {
            // When replaying onto newly streamed/LOD meshes only, skip already-edited meshes
            // so we never mix post-history neighbor heights into intermediate replay steps.
            continue;
        }
        let Some(mesh) = meshes.get(mesh_id) else {
            continue;
        };
        let Some((lo, hi)) = land_mesh_xy_bounds(gtf, aabb, mesh) else {
            continue;
        };
        if !aabb_intersects_circle_xy(lo, hi, center, search_r) {
            continue;
        }
        let Ok(Some(VertexAttributeValues::Float32x3(pos))) =
            mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
        else {
            continue;
        };
        if pos.is_empty() {
            continue;
        }

        let tris = mesh_triangles(mesh, pos.len());
        let mut vert_to_welded = Vec::with_capacity(pos.len());
        for &p in pos {
            let wg = local_to_game(gtf, p);
            let key = weld_key(wg.x, wg.y);
            let wi = *welded_index.entry(key).or_insert_with(|| {
                let dist = (wg.x - center.x).hypot(wg.y - center.y);
                let w = brush_weight(dist, radius, soft_edge);
                if w > 0.0 {
                    any_in_brush = true;
                }
                let idx = welded.len();
                welded.push(WeldedVertex {
                    wx: wg.x,
                    wy: wg.y,
                    old_z: wg.z,
                    weight: w,
                });
                idx
            });
            vert_to_welded.push(wi);
        }

        if editable {
            any_editable = true;
        }
        candidates.push(SculptCandidate {
            entity,
            mesh_id,
            gtf: *gtf,
            editable,
            tris,
            vert_to_welded,
        });
    }

    if !any_editable || !any_in_brush {
        return None;
    }

    let mut adj: Vec<Vec<usize>> = if needs_neighbors {
        vec![Vec::new(); welded.len()]
    } else {
        Vec::new()
    };
    if needs_neighbors {
        let mut add_edge = |u: usize, v: usize| {
            if u == v {
                return;
            }
            if !adj[u].contains(&v) {
                adj[u].push(v);
            }
            if !adj[v].contains(&u) {
                adj[v].push(u);
            }
        };
        for cand in &candidates {
            for &[a, b, c] in &cand.tris {
                let (wa, wb, wc) = (
                    cand.vert_to_welded[a],
                    cand.vert_to_welded[b],
                    cand.vert_to_welded[c],
                );
                add_edge(wa, wb);
                add_edge(wb, wc);
                add_edge(wc, wa);
            }
        }
    }

    let mut resolved_stroke = stroke.clone();
    let mut new_z: Vec<f32> = welded.iter().map(|v| v.old_z).collect();

    match stroke.kind {
        TerrainBrushKind::Raise => {
            for (i, v) in welded.iter().enumerate() {
                if v.weight > 0.0 {
                    new_z[i] = v.old_z + v.weight * strength * RAISE_LOWER_SCALE;
                }
            }
        }
        TerrainBrushKind::Lower => {
            for (i, v) in welded.iter().enumerate() {
                if v.weight > 0.0 {
                    new_z[i] = v.old_z - v.weight * strength * RAISE_LOWER_SCALE;
                }
            }
        }
        TerrainBrushKind::Flatten => {
            let tz = stroke.target_z.filter(|z| z.is_finite()).unwrap_or_else(|| {
                let mut sum = 0.0f64;
                let mut count = 0usize;
                for v in &welded {
                    if v.weight > 0.0 {
                        sum += f64::from(v.old_z);
                        count += 1;
                    }
                }
                if count > 0 {
                    (sum / count as f64) as f32
                } else {
                    0.0
                }
            });
            resolved_stroke.target_z = Some(tz);
            for (i, v) in welded.iter().enumerate() {
                if v.weight > 0.0 {
                    let t = (v.weight * strength).clamp(0.0, 1.0);
                    new_z[i] = v.old_z + (tz - v.old_z) * t;
                }
            }
        }
        TerrainBrushKind::Smooth => {
            for (i, v) in welded.iter().enumerate() {
                if v.weight <= 0.0 || adj[i].is_empty() {
                    continue;
                }
                let avg_z: f32 =
                    adj[i].iter().map(|&nb| welded[nb].old_z).sum::<f32>() / adj[i].len() as f32;
                let t = (v.weight * strength * 0.7).clamp(0.0, 0.95);
                new_z[i] = v.old_z + (avg_z - v.old_z) * t;
            }
        }
        TerrainBrushKind::Bumps => {
            let freq = 1.0 / (radius * 0.35).max(96.0);
            for (i, v) in welded.iter().enumerate() {
                if v.weight > 0.0 {
                    let n = fbm_2d(v.wx * freq, v.wy * freq, stroke.seed, 4);
                    new_z[i] = v.old_z + v.weight * strength * BUMPS_SCALE * n;
                }
            }
        }
        TerrainBrushKind::Stamp => {
            let freq = 1.0 / (radius * 0.35).max(96.0);
            for (i, v) in welded.iter().enumerate() {
                if v.weight > 0.0 {
                    let n = fbm_2d(v.wx * freq, v.wy * freq, stroke.seed, 3);
                    new_z[i] = v.old_z + v.weight.powf(0.55) * strength * STAMP_SCALE * (0.75 + 0.25 * n);
                }
            }
        }
        TerrainBrushKind::Crumble => {
            let mut delta = vec![0.0f32; welded.len()];
            let mut steep_nbrs: Vec<(usize, f32)> = Vec::new();
            for (i, v) in welded.iter().enumerate() {
                if v.weight <= 0.0 || adj[i].is_empty() {
                    continue;
                }
                steep_nbrs.clear();
                let mut total_excess = 0.0f32;
                let mut max_excess = 0.0f32;
                for &nb in &adj[i] {
                    let horiz = (v.wx - welded[nb].wx).hypot(v.wy - welded[nb].wy).max(1.0);
                    let diff = v.old_z - welded[nb].old_z;
                    let slope = diff / horiz;
                    if slope > TALUS_THRESHOLD {
                        let excess = diff - TALUS_THRESHOLD * horiz;
                        steep_nbrs.push((nb, excess));
                        total_excess += excess;
                        if excess > max_excess {
                            max_excess = excess;
                        }
                    }
                }
                if total_excess > 1e-6 {
                    let slump = (max_excess * 0.5) * (v.weight * strength * 0.5).clamp(0.0, 0.85);
                    delta[i] -= slump;
                    for &(nb, excess) in &steep_nbrs {
                        delta[nb] += slump * (excess / total_excess);
                    }
                }
            }
            for ((z_out, v), &d) in new_z.iter_mut().zip(&welded).zip(&delta) {
                *z_out = v.old_z + d;
            }
        }
        TerrainBrushKind::RainWear => {
            let rill_freq = 1.0 / (radius * 0.18).max(48.0);
            let rill_seed = stroke.seed ^ 0x517C_C1B7;
            for (i, v) in welded.iter().enumerate() {
                if v.weight <= 0.0 {
                    continue;
                }
                let (mut gx_num, mut gy_num, mut xx_den, mut yy_den) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for &nb in &adj[i] {
                    let dx = welded[nb].wx - v.wx;
                    let dy = welded[nb].wy - v.wy;
                    let d2 = dx * dx + dy * dy;
                    if d2 > 1e-4 {
                        let dz = welded[nb].old_z - v.old_z;
                        gx_num += (dz * dx) / d2;
                        gy_num += (dz * dy) / d2;
                        xx_den += (dx * dx) / d2;
                        yy_den += (dy * dy) / d2;
                    }
                }
                let gx = if xx_den > 1e-4 { gx_num / xx_den } else { 0.0 };
                let gy = if yy_den > 1e-4 { gy_num / yy_den } else { 0.0 };
                let slope_mag = gx.hypot(gy);
                let down = if slope_mag > 1e-4 {
                    Vec2::new(-gx / slope_mag, -gy / slope_mag)
                } else {
                    Vec2::X
                };
                let perp = Vec2::new(-down.y, down.x);
                let u_across = (v.wx * perp.x + v.wy * perp.y) * rill_freq;
                let v_along = (v.wx * down.x + v.wy * down.y) * (rill_freq * 0.25);
                let raw = fbm_2d(u_across, v_along, rill_seed, 3);
                let ridge = (1.0 - raw.abs()).clamp(0.0, 1.0).powi(2);
                let slope_factor = (slope_mag * 2.5).clamp(0.15, 1.5);
                let carve = v.weight * strength * slope_factor * (26.0 * ridge + 4.0);
                new_z[i] = v.old_z - carve;
            }
        }
    }

    let vert_changed: Vec<bool> = new_z
        .iter()
        .zip(&welded)
        .map(|(&nz, v)| (nz - v.old_z).abs() > 1e-6)
        .collect();
    if !vert_changed.iter().any(|&c| c) {
        return Some(resolved_stroke);
    }

    // Recompute smooth area-weighted normals across the modified vertices and their 1-ring.
    let mut normal_dirty = vert_changed.clone();
    for cand in &candidates {
        for &[a, b, c] in &cand.tris {
            let (wa, wb, wc) = (
                cand.vert_to_welded[a],
                cand.vert_to_welded[b],
                cand.vert_to_welded[c],
            );
            if vert_changed[wa] || vert_changed[wb] || vert_changed[wc] {
                normal_dirty[wa] = true;
                normal_dirty[wb] = true;
                normal_dirty[wc] = true;
            }
        }
    }

    let mut normal_accum = vec![Vec3::ZERO; welded.len()];
    let mut seen_tris: HashSet<[usize; 3]> = HashSet::new();
    for cand in &candidates {
        for &[a, b, c] in &cand.tris {
            let (wa, wb, wc) = (
                cand.vert_to_welded[a],
                cand.vert_to_welded[b],
                cand.vert_to_welded[c],
            );
            if !(normal_dirty[wa] || normal_dirty[wb] || normal_dirty[wc]) {
                continue;
            }
            if !seen_tris.insert([wa, wb, wc]) {
                continue;
            }
            let pa = Vec3::new(welded[wa].wx, welded[wa].wy, new_z[wa]);
            let pb = Vec3::new(welded[wb].wx, welded[wb].wy, new_z[wb]);
            let pc = Vec3::new(welded[wc].wx, welded[wc].wy, new_z[wc]);
            let face_n = (pb - pa).cross(pc - pa);
            if normal_dirty[wa] {
                normal_accum[wa] += face_n;
            }
            if normal_dirty[wb] {
                normal_accum[wb] += face_n;
            }
            if normal_dirty[wc] {
                normal_accum[wc] += face_n;
            }
        }
    }

    let mut grid_accum: HashMap<(i32, i32), (f32, f32)> = HashMap::new();
    let mut updated_aabbs: Vec<(Entity, Aabb)> = Vec::new();

    for cand in &candidates {
        if !cand.editable {
            continue;
        }
        let touches_mesh = cand
            .vert_to_welded
            .iter()
            .any(|&wi| vert_changed[wi] || normal_dirty[wi]);
        if !touches_mesh {
            continue;
        }
        {
            let Some(mesh_ro) = meshes.get(cand.mesh_id) else {
                continue;
            };
            if !snapshot_original_if_missing(&mut state.originals, cand.mesh_id, mesh_ro) {
                continue;
            }
        }
        let Some(mut mesh) = meshes.get_mut(cand.mesh_id) else {
            continue;
        };

        let mut new_aabb = None;
        let mut cur_positions_for_grid: Option<Vec<[f32; 3]>> = None;

        if let Ok(Some(VertexAttributeValues::Float32x3(pos))) =
            mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_POSITION)
        {
            for (vi, p) in pos.iter_mut().enumerate() {
                let wi = cand.vert_to_welded[vi];
                if vert_changed[wi] {
                    p[2] += new_z[wi] - welded[wi].old_z;
                }
            }
            new_aabb = mesh_aabb_from_positions(pos);
            if update_sparse_deltas {
                cur_positions_for_grid = Some(pos.clone());
            }
        }

        if let Ok(Some(VertexAttributeValues::Float32x3(nor))) =
            mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_NORMAL)
        {
            for (vi, n_out) in nor.iter_mut().enumerate() {
                let wi = cand.vert_to_welded[vi];
                if normal_dirty[wi] {
                    *n_out = normal_accum[wi].normalize_or(Vec3::Z).to_array();
                }
            }
        }

        if let Ok(Some(VertexAttributeValues::Float32x4(tan))) =
            mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_TANGENT)
        {
            for (vi, t_out) in tan.iter_mut().enumerate() {
                let wi = cand.vert_to_welded[vi];
                if normal_dirty[wi] {
                    let n = normal_accum[wi].normalize_or(Vec3::Z);
                    let east = (Vec3::X - n * n.x).normalize_or(Vec3::X);
                    t_out[0] = east.x;
                    t_out[1] = east.y;
                    t_out[2] = east.z;
                    // Preserve t_out[3] (carries TANGENT_SIGN and folded layer 3 opacity).
                }
            }
        }

        if let Some(aabb) = new_aabb {
            updated_aabbs.push((cand.entity, aabb));
        }

        if let (Some(cur_pos), Some(backup)) =
            (cur_positions_for_grid.as_deref(), state.originals.get(&cand.mesh_id))
        {
            rasterize_mesh_deltas_to_grid(
                cand,
                &vert_changed,
                &backup.positions,
                cur_pos,
                &mut grid_accum,
            );
        }
    }

    for (entity, new_aabb) in updated_aabbs {
        if let Ok((_, _, _, Some(mut aabb))) = land_meshes.get_mut(entity) {
            *aabb = new_aabb;
        }
    }

    if update_sparse_deltas {
        for (cell, (sum, count)) in grid_accum {
            if count > 0.0 {
                let dz = sum / count;
                if dz.abs() < 1e-4 {
                    state.sparse_deltas.remove(&cell);
                } else {
                    state.sparse_deltas.insert(cell, dz);
                }
            }
        }
    }

    Some(resolved_stroke)
}

fn rasterize_mesh_deltas_to_grid(
    cand: &SculptCandidate,
    vert_changed: &[bool],
    orig_pos: &[[f32; 3]],
    cur_pos: &[[f32; 3]],
    grid_accum: &mut HashMap<(i32, i32), (f32, f32)>,
) {
    let gtf = &cand.gtf;
    let tris = &cand.tris;
    let vert_to_welded = &cand.vert_to_welded;
    let mut hit_any_grid_node = false;
    for &[a, b, c] in tris {
        if !(vert_changed[vert_to_welded[a]]
            || vert_changed[vert_to_welded[b]]
            || vert_changed[vert_to_welded[c]])
        {
            continue;
        }
        let pa = local_to_game(gtf, cur_pos[a]);
        let pb = local_to_game(gtf, cur_pos[b]);
        let pc = local_to_game(gtf, cur_pos[c]);
        let dza = cur_pos[a][2] - orig_pos[a][2];
        let dzb = cur_pos[b][2] - orig_pos[b][2];
        let dzc = cur_pos[c][2] - orig_pos[c][2];

        let min_gx = (pa.x.min(pb.x).min(pc.x) / DELTA_GRID_STEP).floor() as i32;
        let max_gx = (pa.x.max(pb.x).max(pc.x) / DELTA_GRID_STEP).ceil() as i32;
        let min_gy = (pa.y.min(pb.y).min(pc.y) / DELTA_GRID_STEP).floor() as i32;
        let max_gy = (pa.y.max(pb.y).max(pc.y) / DELTA_GRID_STEP).ceil() as i32;

        let v0x = pb.x - pa.x;
        let v0y = pb.y - pa.y;
        let v1x = pc.x - pa.x;
        let v1y = pc.y - pa.y;
        let denom = v0x * v1y - v1x * v0y;
        if denom.abs() < 1e-6 {
            continue;
        }
        let inv_denom = 1.0 / denom;

        for gy in min_gy..=max_gy {
            let py = gy as f32 * DELTA_GRID_STEP;
            for gx in min_gx..=max_gx {
                let px = gx as f32 * DELTA_GRID_STEP;
                let rx = px - pa.x;
                let ry = py - pa.y;
                let v = (rx * v1y - v1x * ry) * inv_denom;
                let w = (v0x * ry - rx * v0y) * inv_denom;
                let u = 1.0 - v - w;
                if u >= -1e-4 && v >= -1e-4 && w >= -1e-4 {
                    let dz = u * dza + v * dzb + w * dzc;
                    let entry = grid_accum.entry((gx, gy)).or_insert((0.0, 0.0));
                    entry.0 += dz;
                    entry.1 += 1.0;
                    hit_any_grid_node = true;
                }
            }
        }
    }

    // Fallback for tiny synthetic test meshes smaller than `DELTA_GRID_STEP`.
    if !hit_any_grid_node {
        for (vi, &p) in cur_pos.iter().enumerate() {
            if !vert_changed[vert_to_welded[vi]] {
                continue;
            }
            let wg = local_to_game(gtf, p);
            let gx = (wg.x / DELTA_GRID_STEP).round() as i32;
            let gy = (wg.y / DELTA_GRID_STEP).round() as i32;
            let dz = cur_pos[vi][2] - orig_pos[vi][2];
            let entry = grid_accum.entry((gx, gy)).or_insert((0.0, 0.0));
            entry.0 += dz;
            entry.1 += 1.0;
        }
    }
}

fn apply_paint_stroke(
    state: &mut TerrainEditState,
    meshes: &mut Assets<Mesh>,
    land_meshes: &mut LandMeshQuery,
    stroke: &TerrainPaintStroke,
    target_filter: Option<&HashSet<AssetId<Mesh>>>,
) {
    let center = Vec2::from_array(stroke.center_xy);
    let radius = stroke.radius.max(1e-3);
    let strength = stroke.strength.clamp(0.0, 1.0);
    let soft_edge = stroke.soft_edge.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return;
    }

    let tint_rgb = stroke.tint_rgb.and_then(|rgb| {
        (rgb[0].is_finite() && rgb[1].is_finite() && rgb[2].is_finite())
            .then_some([rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0)])
    });
    let layer_slot = stroke.layer_slot.filter(|&slot| slot <= 3);
    let layer_weight = if stroke.layer_weight.is_finite() {
        stroke.layer_weight.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if tint_rgb.is_none() && layer_slot.is_none() {
        return;
    }

    let mut seen_ids: HashSet<AssetId<Mesh>> = HashSet::new();
    let mut paint_targets: Vec<(AssetId<Mesh>, Vec<f32>)> = Vec::new();

    for (_, mesh3d, gtf, aabb) in land_meshes.iter() {
        let mesh_id = mesh3d.0.id();
        if !seen_ids.insert(mesh_id) {
            continue;
        }
        if target_filter.is_some_and(|f| !f.contains(&mesh_id)) {
            continue;
        }
        let Some(mesh) = meshes.get(mesh_id) else {
            continue;
        };
        let Some((lo, hi)) = land_mesh_xy_bounds(gtf, aabb, mesh) else {
            continue;
        };
        if !aabb_intersects_circle_xy(lo, hi, center, radius + 1.0) {
            continue;
        }
        let Ok(Some(VertexAttributeValues::Float32x3(pos))) =
            mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
        else {
            continue;
        };
        let mut weights = Vec::with_capacity(pos.len());
        let mut any = false;
        for &p in pos {
            let wg = local_to_game(gtf, p);
            let dist = (wg.x - center.x).hypot(wg.y - center.y);
            let w = brush_weight(dist, radius, soft_edge);
            if w > 0.0 {
                any = true;
            }
            weights.push(w);
        }
        if any {
            paint_targets.push((mesh_id, weights));
        }
    }

    for (mesh_id, weights) in paint_targets {
        {
            let Some(mesh_ro) = meshes.get(mesh_id) else {
                continue;
            };
            if !snapshot_original_if_missing(&mut state.originals, mesh_id, mesh_ro) {
                continue;
            }
        }
        let Some(mut mesh) = meshes.get_mut(mesh_id) else {
            continue;
        };

        if tint_rgb.is_some() || layer_slot == Some(0) {
            let needs_color = matches!(
                mesh.try_attribute_option(Mesh::ATTRIBUTE_COLOR),
                Ok(None)
            );
            if needs_color {
                let _ = mesh.try_insert_attribute(
                    Mesh::ATTRIBUTE_COLOR,
                    vec![[1.0f32, 1.0, 1.0, 0.0]; weights.len()],
                );
            }
            if let Ok(Some(VertexAttributeValues::Float32x4(cols))) =
                mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_COLOR)
            {
                for (c, &w) in cols.iter_mut().zip(&weights) {
                    if w <= 0.0 {
                        continue;
                    }
                    let alpha = (w * strength).clamp(0.0, 1.0);
                    if let Some(rgb) = tint_rgb {
                        c[0] += (rgb[0] - c[0]) * alpha;
                        c[1] += (rgb[1] - c[1]) * alpha;
                        c[2] += (rgb[2] - c[2]) * alpha;
                    }
                    if layer_slot == Some(0) {
                        c[3] = (c[3] + (layer_weight - c[3]) * alpha).clamp(0.0, 1.0);
                    }
                }
            }
        }

        if let Some(slot @ (1 | 2)) = layer_slot {
            let uv1_opt = mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_UV_1);
            if let Ok(Some(VertexAttributeValues::Float32x2(uv1))) = uv1_opt {
                let ch = usize::from(slot - 1);
                for (u, &w) in uv1.iter_mut().zip(&weights) {
                    if w <= 0.0 {
                        continue;
                    }
                    let alpha = (w * strength).clamp(0.0, 1.0);
                    u[ch] = (u[ch] + (layer_weight - u[ch]) * alpha).clamp(0.0, 1.0);
                }
            }
        }

        if layer_slot == Some(3) {
            let tan_opt = mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_TANGENT);
            if let Ok(Some(VertexAttributeValues::Float32x4(tans))) = tan_opt {
                for (t, &w) in tans.iter_mut().zip(&weights) {
                    if w <= 0.0 {
                        continue;
                    }
                    let alpha = (w * strength).clamp(0.0, 1.0);
                    let sign = if t[3] < 0.0 { -1.0 } else { 1.0 };
                    let cur = (t[3].abs() - 1.0).clamp(0.0, 1.0);
                    let next = (cur + (layer_weight - cur) * alpha).clamp(0.0, 1.0);
                    t[3] = sign * (1.0 + next);
                }
            }
        }
    }
}

/// Convert a game-space position `(gx, gy, gz)` into Three.js metres (`+Y` up, `+Z` south)
/// relative to `center_game` (`1m = 70` game units). Right-handed (`det = +1`), preserving CCW winding.
#[inline]
fn game_to_threejs_metres(p_game: Vec3, center_game: Vec3) -> Vec3 {
    let d = (p_game - center_game) / GAME_UNITS_PER_METRE;
    Vec3::new(d.x, d.z, -d.y)
}

/// Purely geometric classification of a static bounding box into `"wall"`, `"rock"`, or `"structure"`.
fn classify_surface_kind(sig: &[u8; 4], ax_x: Vec3, ax_y: Vec3, ax_z: Vec3) -> &'static str {
    let sx = 2.0 * ax_x.length();
    let sy = 2.0 * ax_y.length();
    let sz = 2.0 * ax_z.length();
    let world_height = 2.0 * (ax_x.z.abs() + ax_y.z.abs() + ax_z.z.abs());
    let horiz_min = sx.min(sy);
    let horiz_max = sx.max(sy);
    let min_side = sx.min(sy).min(sz).max(1.0);
    let max_side = sx.max(sy).max(sz);

    if horiz_min < horiz_max * 0.45 && world_height >= 105.0 && world_height >= horiz_min * 0.9 {
        "wall"
    } else if sig == b"STAT" && max_side / min_side <= 2.4 && max_side <= 560.0 && world_height < 490.0 {
        "rock"
    } else {
        "structure"
    }
}

type ObbTriangleThreeJs = ([f32; 3], [f32; 3], [f32; 3], [f32; 3]);

/// Emit 12 outward-wound oriented box-face triangles in Three.js metres relative to `center_game`.
fn obb_triangles_threejs(
    center_box_game: Vec3,
    ax_x: Vec3,
    ax_y: Vec3,
    mut ax_z: Vec3,
    center_game: Vec3,
) -> Vec<ObbTriangleThreeJs> {
    if ax_x.cross(ax_y).dot(ax_z) < 0.0 {
        ax_z = -ax_z;
    }
    let corner = |sx: f32, sy: f32, sz: f32| -> Vec3 {
        game_to_threejs_metres(center_box_game + ax_x * sx + ax_y * sy + ax_z * sz, center_game)
    };
    let faces: [[(f32, f32, f32); 4]; 6] = [
        // +X
        [(1.0, -1.0, -1.0), (1.0, 1.0, -1.0), (1.0, 1.0, 1.0), (1.0, -1.0, 1.0)],
        // -X
        [(-1.0, 1.0, -1.0), (-1.0, -1.0, -1.0), (-1.0, -1.0, 1.0), (-1.0, 1.0, 1.0)],
        // +Y
        [(1.0, 1.0, -1.0), (-1.0, 1.0, -1.0), (-1.0, 1.0, 1.0), (1.0, 1.0, 1.0)],
        // -Y
        [(-1.0, -1.0, -1.0), (1.0, -1.0, -1.0), (1.0, -1.0, 1.0), (-1.0, -1.0, 1.0)],
        // +Z
        [(-1.0, -1.0, 1.0), (1.0, -1.0, 1.0), (1.0, 1.0, 1.0), (-1.0, 1.0, 1.0)],
        // -Z
        [(-1.0, 1.0, -1.0), (1.0, 1.0, -1.0), (1.0, -1.0, -1.0), (-1.0, -1.0, -1.0)],
    ];

    let mut out = Vec::with_capacity(12);
    for q in faces {
        let v0 = corner(q[0].0, q[0].1, q[0].2);
        let v1 = corner(q[1].0, q[1].1, q[1].2);
        let v2 = corner(q[2].0, q[2].1, q[2].2);
        let v3 = corner(q[3].0, q[3].1, q[3].2);
        for (a, b, c) in [(v0, v1, v2), (v0, v2, v3)] {
            let n_raw = (b - a).cross(c - a);
            let len2 = n_raw.length_squared();
            if len2 > 1e-10 {
                let n = n_raw / len2.sqrt();
                out.push((a.to_array(), b.to_array(), c.to_array(), n.to_array()));
            }
        }
    }
    out
}

fn sample_world_ground_z(
    world: &crate::world::WorldData,
    cache: &mut HashMap<(i32, i32), Option<fnv_world::land_surface::Surface>>,
    x: f32,
    y: f32,
    fallback_z: f32,
) -> f32 {
    let cell_size = fnv_world::CELL_SIZE;
    let gx = (x / cell_size).floor() as i32;
    let gy = (y / cell_size).floor() as i32;
    let lx = x - gx as f32 * cell_size;
    let ly = y - gy as f32 * cell_size;
    let surface = cache
        .entry((gx, gy))
        .or_insert_with(|| world.land_surface((gx, gy)));
    surface
        .as_ref()
        .and_then(|s| s.height_at(lx, ly))
        .unwrap_or(fallback_z)
}

fn emit_ground_patch_triangles(
    center_game: Vec3,
    radius_game: f32,
    steps: usize,
    mut height_fn: impl FnMut(f32, f32) -> f32,
) -> Vec<serde_json::Value> {
    if steps == 0 {
        return Vec::new();
    }
    let side = steps + 1;
    let span = 2.0 * radius_game;
    let step_u = span / steps as f32;
    let mut grid = Vec::with_capacity(side * side);
    for iy in 0..side {
        let wy = center_game.y - radius_game + iy as f32 * step_u;
        for ix in 0..side {
            let wx = center_game.x - radius_game + ix as f32 * step_u;
            let wz = height_fn(wx, wy);
            grid.push(game_to_threejs_metres(Vec3::new(wx, wy, wz), center_game));
        }
    }
    let mut out = Vec::with_capacity(steps * steps * 2);
    for iy in 0..steps {
        for ix in 0..steps {
            let sw = grid[iy * side + ix];
            let se = grid[iy * side + ix + 1];
            let nw = grid[(iy + 1) * side + ix];
            let ne = grid[(iy + 1) * side + ix + 1];
            for (a, b, c) in [(sw, se, ne), (sw, ne, nw)] {
                let n = (b - a).cross(c - a).normalize_or(Vec3::Y);
                out.push(serde_json::json!({
                    "a": [a.x, a.y, a.z],
                    "b": [b.x, b.y, b.z],
                    "c": [c.x, c.y, c.z],
                    "n": [n.x, n.y, n.z],
                    "kind": "ground",
                    "edid": "",
                }));
            }
        }
    }
    out
}

/// Extract nearby static rock/architecture surface triangles in Three.js metres (`+Y` up)
/// relative to `center_game` (`1m = 70` game units) for Climbing Vines / Hanging Plants!
pub fn extract_surface_triangles_json(
    world: &crate::world::WorldData,
    center_game: Vec3,
    radius_game: f32,
    max_tris: usize,
) -> Vec<serde_json::Value> {
    if max_tris == 0
        || !center_game.is_finite()
        || !radius_game.is_finite()
        || radius_game <= 0.0
    {
        return Vec::new();
    }
    let radius = radius_game.clamp(1.0, 8192.0);
    let ground_steps = if max_tris >= 200 {
        8
    } else if max_tris >= 64 {
        4
    } else if max_tris >= 16 {
        2
    } else if max_tris >= 2 {
        1
    } else {
        0
    };
    let ground_tri_budget = ground_steps * ground_steps * 2;
    let object_tri_budget = max_tris.saturating_sub(ground_tri_budget);

    let cell_size = fnv_world::CELL_SIZE;
    let search_span = radius + SURFACE_SEARCH_PAD_GAME;
    let min_gx = ((center_game.x - search_span) / cell_size).floor() as i32;
    let max_gx = ((center_game.x + search_span) / cell_size).floor() as i32;
    let min_gy = ((center_game.y - search_span) / cell_size).floor() as i32;
    let max_gy = ((center_game.y + search_span) / cell_size).floor() as i32;

    let mut visited_refs: HashSet<u32> = HashSet::new();
    struct CandidateSurface {
        surface_dist: f32,
        center_box: Vec3,
        ax_x: Vec3,
        ax_y: Vec3,
        ax_z: Vec3,
        kind: &'static str,
        edid: String,
    }
    let mut surfaces: Vec<CandidateSurface> = Vec::new();

    for gy in min_gy..=max_gy {
        for gx in min_gx..=max_gx {
            let cell_refs = world.grid_cell((gx, gy)).map(|c| c.refs.as_slice());
            let persist_refs = world.persistent_by_grid.get(&(gx, gy)).map(Vec::as_slice);
            for &ref_id in cell_refs
                .into_iter()
                .flatten()
                .chain(persist_refs.into_iter().flatten())
            {
                if !visited_refs.insert(ref_id) {
                    continue;
                }
                let Some(place) = world.index.placement(world.lo, world.schema, ref_id) else {
                    continue;
                };
                if !place.draws_base_model() || place.imposter || !world.enabled(&place, 0) {
                    continue;
                }
                if !place.scale.is_finite() || place.scale <= 0.01 {
                    continue;
                }
                let Some(base_id) = place.base else {
                    continue;
                };
                let Some(base) = fnv_world::placed::base_object(world.lo, world.schema, base_id)
                else {
                    continue;
                };
                if !matches!(&base.sig, b"STAT" | b"SCOL" | b"MSTT" | b"ACTI") {
                    continue;
                }
                let Some((lo_arr, hi_arr)) = base.bounds else {
                    continue;
                };
                let lo = Vec3::from_array(lo_arr);
                let hi = Vec3::from_array(hi_arr);
                if !lo.is_finite() || !hi.is_finite() {
                    continue;
                }
                let ext = (hi - lo).abs();
                let max_side = ext.max_element() * place.scale;
                if max_side < SURFACE_MIN_SIDE_GAME || max_side > SURFACE_MAX_SIDE_GAME {
                    continue;
                }
                let half = (hi - lo) * 0.5;
                if half.x.abs() < 1e-3 && half.y.abs() < 1e-3 && half.z.abs() < 1e-3 {
                    continue;
                }

                let aff = crate::world::ref_affine(&place);
                let local_center = (lo + hi) * 0.5;
                let center_box = aff.transform_point3(local_center);
                let ax_x = aff.transform_vector3(Vec3::X * half.x);
                let ax_y = aff.transform_vector3(Vec3::Y * half.y);
                let ax_z = aff.transform_vector3(Vec3::Z * half.z);
                let obb_r = ax_x.length() + ax_y.length() + ax_z.length();

                let delta = center_box - center_game;
                let horiz_dist = delta.x.hypot(delta.y);
                if horiz_dist - obb_r > radius || delta.z.abs() - obb_r > radius + 1400.0 {
                    continue;
                }
                let surface_dist = (delta.length() - obb_r).max(0.0);
                let kind = classify_surface_kind(&base.sig, ax_x, ax_y, ax_z);
                surfaces.push(CandidateSurface {
                    surface_dist,
                    center_box,
                    ax_x,
                    ax_y,
                    ax_z,
                    kind,
                    edid: base.edid.unwrap_or_default(),
                });
            }
        }
    }

    surfaces.sort_by(|a, b| a.surface_dist.total_cmp(&b.surface_dist));

    let mut out: Vec<serde_json::Value> = Vec::with_capacity(max_tris.min(512));
    for surf in surfaces {
        if out.len() + 12 > object_tri_budget {
            break;
        }
        let tris = obb_triangles_threejs(
            surf.center_box,
            surf.ax_x,
            surf.ax_y,
            surf.ax_z,
            center_game,
        );
        for (a, b, c, n) in tris {
            if out.len() >= object_tri_budget {
                break;
            }
            out.push(serde_json::json!({
                "a": a,
                "b": b,
                "c": c,
                "n": n,
                "kind": surf.kind,
                "edid": surf.edid,
            }));
        }
    }

    if ground_steps > 0 && out.len() < max_tris {
        let mut surf_cache: HashMap<(i32, i32), Option<fnv_world::land_surface::Surface>> =
            HashMap::new();
        let ground_tris = emit_ground_patch_triangles(center_game, radius, ground_steps, |x, y| {
            sample_world_ground_z(world, &mut surf_cache, x, y, center_game.z)
        });
        let remaining = max_tris - out.len();
        out.extend(ground_tris.into_iter().take(remaining));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::PrimitiveTopology;

    fn make_land_grid_mesh(
        side: usize,
        origin_local: Vec2,
        step: f32,
        height_fn: impl Fn(f32, f32) -> f32,
    ) -> Mesh {
        let n = side * side;
        let mut pos = Vec::with_capacity(n);
        let mut nor = Vec::with_capacity(n);
        let mut tan = Vec::with_capacity(n);
        let mut col = Vec::with_capacity(n);
        let mut uv1 = Vec::with_capacity(n);
        for r in 0..side {
            for c in 0..side {
                let x = origin_local.x + c as f32 * step;
                let y = origin_local.y + r as f32 * step;
                let z = height_fn(x, y);
                pos.push([x, y, z]);
                nor.push([0.0, 0.0, 1.0]);
                tan.push([1.0, 0.0, 0.0, -1.0]);
                col.push([1.0, 1.0, 1.0, 0.2]);
                uv1.push([0.1, 0.3]);
            }
        }
        let mut idx = Vec::with_capacity((side - 1) * (side - 1) * 6);
        for r in 0..side - 1 {
            for c in 0..side - 1 {
                let i = (r * side + c) as u32;
                let (e, nn, ne) = (i + 1, i + side as u32, i + side as u32 + 1);
                idx.extend_from_slice(&[i, e, ne, i, ne, nn]);
            }
        }
        // Start as RENDER_WORLD (matching terrain.rs) to verify retain_and_sync_land_meshes upgrades it.
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tan);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, uv1);
        mesh.insert_indices(Indices::U32(idx));
        mesh
    }

    fn setup_test_app(
        cell_origin: Vec3,
        mesh: Mesh,
    ) -> (App, Entity, Handle<Mesh>) {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>();
        app.add_plugins(CodemodTerrainPlugin { enabled: true });
        let aabb = mesh_aabb_from_positions(
            match mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
                VertexAttributeValues::Float32x3(v) => v,
                _ => unreachable!(),
            },
        )
        .unwrap();
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let gtf = GlobalTransform::from(
            crate::world::game_to_bevy() * Transform::from_translation(cell_origin),
        );
        let entity = app
            .world_mut()
            .spawn((Mesh3d(handle.clone()), gtf, aabb, crate::terrain::LandMesh))
            .id();
        (app, entity, handle)
    }

    fn mesh_positions(app: &App, handle: &Handle<Mesh>) -> Vec<[f32; 3]> {
        let meshes = app.world().resource::<Assets<Mesh>>();
        match meshes.get(handle).unwrap().attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
            VertexAttributeValues::Float32x3(v) => v.clone(),
            _ => unreachable!(),
        }
    }

    fn mesh_normals(app: &App, handle: &Handle<Mesh>) -> Vec<[f32; 3]> {
        let meshes = app.world().resource::<Assets<Mesh>>();
        match meshes.get(handle).unwrap().attribute(Mesh::ATTRIBUTE_NORMAL).unwrap() {
            VertexAttributeValues::Float32x3(v) => v.clone(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn radial_brush_falloff_plateau_and_hermite_taper() {
        // Hard edge: 1.0 strictly inside radius, 0.0 at/beyond radius.
        assert_eq!(brush_weight(0.0, 100.0, 0.0), 1.0);
        assert_eq!(brush_weight(99.9, 100.0, 0.0), 1.0);
        assert_eq!(brush_weight(100.0, 100.0, 0.0), 0.0);

        // Soft edge = 0.5 => inner plateau [0..50], taper [50..100].
        assert_eq!(brush_weight(0.0, 100.0, 0.5), 1.0);
        assert_eq!(brush_weight(50.0, 100.0, 0.5), 1.0);
        assert!((brush_weight(75.0, 100.0, 0.5) - 0.5).abs() < 1e-5);
        assert!(brush_weight(62.5, 100.0, 0.5) > 0.5);
        assert!(brush_weight(87.5, 100.0, 0.5) < 0.5);
        assert_eq!(brush_weight(100.0, 100.0, 0.5), 0.0);
        assert_eq!(brush_weight(120.0, 100.0, 0.5), 0.0);

        // Full soft edge = 1.0 => smooth peak at 0, 0.5 at mid-radius.
        assert_eq!(brush_weight(0.0, 200.0, 1.0), 1.0);
        assert!((brush_weight(100.0, 200.0, 1.0) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn raise_lower_flatten_and_height_delta_at() {
        let cell_origin = Vec3::new(4096.0, -4096.0, 0.0);
        let mesh = make_land_grid_mesh(17, Vec2::ZERO, 64.0, |_, _| 100.0);
        let (mut app, entity, handle) = setup_test_app(cell_origin, mesh);

        // Center vertex (c=8, r=8) is at local (512, 512) => world (4608, -3584).
        let center_world = [4096.0 + 512.0, -4096.0 + 512.0];
        let center_idx = 8 * 17 + 8;

        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .sculpts
            .push(TerrainSculptStroke {
                kind: TerrainBrushKind::Raise,
                center_xy: center_world,
                radius: 256.0,
                strength: 1.0,
                soft_edge: 0.5,
                target_z: None,
                seed: 1,
            });
        app.update();

        // Mesh usage upgraded to retain CPU data.
        let usage = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap().asset_usage;
        assert!(usage.contains(RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD));

        let pos = mesh_positions(&app, &handle);
        assert!((pos[center_idx][2] - 145.0).abs() < 1e-3);
        // Far corner untouched.
        assert!((pos[0][2] - 100.0).abs() < 1e-4);

        // Normals on sloped ring around peak must tilt away from pure +Z.
        let nors = mesh_normals(&app, &handle);
        let slope_v = 8 * 17 + 10;
        assert!(nors[slope_v][0].abs() > 1e-3 || nors[slope_v][1].abs() > 1e-3);
        assert!(nors[slope_v][2] > 0.0);

        // Aabb updated to include raised peak.
        let aabb = app.world().get::<Aabb>(entity).unwrap();
        assert!((aabb.max().z - 145.0).abs() < 1e-2);

        // Sparse delta grid matches raised center and stays 0 outside.
        let state = app.world().resource::<TerrainEditState>();
        assert_eq!(state.stroke_count(), 1);
        assert!((state.height_delta_at(center_world[0], center_world[1]) - 45.0).abs() < 1e-2);
        assert!(state.height_delta_at(4096.0, -4096.0).abs() < 1e-4);

        // Lower back by half.
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .sculpts
            .push(TerrainSculptStroke {
                kind: TerrainBrushKind::Lower,
                center_xy: center_world,
                radius: 256.0,
                strength: 0.5,
                soft_edge: 0.5,
                target_z: None,
                seed: 2,
            });
        app.update();
        let pos2 = mesh_positions(&app, &handle);
        assert!((pos2[center_idx][2] - 122.5).abs() < 1e-3);
        assert!(
            (app.world()
                .resource::<TerrainEditState>()
                .height_delta_at(center_world[0], center_world[1])
                - 22.5)
                .abs()
                < 1e-2
        );

        // Flatten to target_z = 110.0.
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .sculpts
            .push(TerrainSculptStroke {
                kind: TerrainBrushKind::Flatten,
                center_xy: center_world,
                radius: 256.0,
                strength: 1.0,
                soft_edge: 0.0,
                target_z: Some(110.0),
                seed: 3,
            });
        app.update();
        let pos3 = mesh_positions(&app, &handle);
        assert!((pos3[center_idx][2] - 110.0).abs() < 1e-3);
    }

    #[test]
    fn smooth_crumble_and_rain_wear_erode_steep_terrain() {
        let steep_cone = |x: f32, y: f32| {
            let d = (x - 512.0).hypot(y - 512.0);
            (300.0 - d * 1.2).max(0.0)
        };
        let center_idx = 8 * 17 + 8;

        // Smooth reduces the sharp spike height.
        {
            let mesh = make_land_grid_mesh(17, Vec2::ZERO, 64.0, steep_cone);
            let (mut app, _, handle) = setup_test_app(Vec3::ZERO, mesh);
            let before_peak = mesh_positions(&app, &handle)[center_idx][2];
            assert!((before_peak - 300.0).abs() < 1e-3);

            app.world_mut()
                .resource_mut::<TerrainEditQueue>()
                .sculpts
                .push(TerrainSculptStroke {
                    kind: TerrainBrushKind::Smooth,
                    center_xy: [512.0, 512.0],
                    radius: 320.0,
                    strength: 1.0,
                    soft_edge: 0.25,
                    target_z: None,
                    seed: 10,
                });
            app.update();
            let after_smooth = mesh_positions(&app, &handle)[center_idx][2];
            assert!(after_smooth < before_peak - 10.0);
        }

        // Crumble (thermal erosion) slumps steep slope (> 0.55) downward and deposits on lower neighbors.
        {
            let mesh = make_land_grid_mesh(17, Vec2::ZERO, 64.0, steep_cone);
            let (mut app, _, handle) = setup_test_app(Vec3::ZERO, mesh);
            let before_crumble = mesh_positions(&app, &handle);
            app.world_mut()
                .resource_mut::<TerrainEditQueue>()
                .sculpts
                .push(TerrainSculptStroke {
                    kind: TerrainBrushKind::Crumble,
                    center_xy: [512.0, 512.0],
                    radius: 384.0,
                    strength: 1.5,
                    soft_edge: 0.2,
                    target_z: None,
                    seed: 11,
                });
            app.update();
            let after_crumble = mesh_positions(&app, &handle);
            assert!(after_crumble[center_idx][2] < before_crumble[center_idx][2]);
            let foot_deposited = before_crumble
                .iter()
                .zip(&after_crumble)
                .any(|(b, a)| a[2] > b[2] + 0.1);
            assert!(foot_deposited);

            // RainWear carves downhill rills (net lowering on sloped ground).
            let before_rain = after_crumble;
            app.world_mut()
                .resource_mut::<TerrainEditQueue>()
                .sculpts
                .push(TerrainSculptStroke {
                    kind: TerrainBrushKind::RainWear,
                    center_xy: [512.0, 512.0],
                    radius: 384.0,
                    strength: 1.0,
                    soft_edge: 0.25,
                    target_z: None,
                    seed: 42,
                });
            app.update();
            let after_rain = mesh_positions(&app, &handle);
            let carved_any = before_rain
                .iter()
                .zip(&after_rain)
                .any(|(b, a)| a[2] < b[2] - 1.0);
            assert!(carved_any);
        }
    }

    #[test]
    fn seam_welding_and_late_lod_mesh_replay_stay_crack_free() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>();
        app.add_plugins(CodemodTerrainPlugin { enabled: true });

        let gtf = GlobalTransform::from(crate::world::game_to_bevy());
        let west_mesh = make_land_grid_mesh(17, Vec2::new(0.0, 0.0), 64.0, |_, _| 20.0);
        let east_mesh = make_land_grid_mesh(17, Vec2::new(1024.0, 0.0), 64.0, |_, _| 20.0);
        let h_west = app.world_mut().resource_mut::<Assets<Mesh>>().add(west_mesh);
        let h_east = app.world_mut().resource_mut::<Assets<Mesh>>().add(east_mesh);
        app.world_mut()
            .spawn((Mesh3d(h_west.clone()), gtf, crate::terrain::LandMesh));
        app.world_mut()
            .spawn((Mesh3d(h_east.clone()), gtf, crate::terrain::LandMesh));

        // Sculpt directly across the shared x = 1024 seam.
        {
            let mut q = app.world_mut().resource_mut::<TerrainEditQueue>();
            q.sculpts.push(TerrainSculptStroke {
                kind: TerrainBrushKind::Raise,
                center_xy: [1024.0, 512.0],
                radius: 256.0,
                strength: 1.0,
                soft_edge: 0.5,
                target_z: None,
                seed: 1,
            });
            q.sculpts.push(TerrainSculptStroke {
                kind: TerrainBrushKind::Smooth,
                center_xy: [1024.0, 512.0],
                radius: 256.0,
                strength: 0.8,
                soft_edge: 0.4,
                target_z: None,
                seed: 2,
            });
        }
        app.update();

        let p_west = mesh_positions(&app, &h_west);
        let p_east = mesh_positions(&app, &h_east);
        let n_west = mesh_normals(&app, &h_west);
        let n_east = mesh_normals(&app, &h_east);
        for r in 0..17 {
            let iw = r * 17 + 16; // east edge of west quadrant (x = 1024)
            let ie = r * 17;      // west edge of east quadrant (x = 1024)
            assert!((p_west[iw][2] - p_east[ie][2]).abs() < 1e-4);
            assert!(
                (Vec3::from_array(n_west[iw]) - Vec3::from_array(n_east[ie])).length() < 1e-4
            );
        }

        // Simulate a newly streamed / LOD-rebuilt quadrant mesh appearing later:
        // retain_and_sync_land_meshes must upgrade its usage and replay existing history.
        let rebuilt_east = make_land_grid_mesh(17, Vec2::new(1024.0, 0.0), 64.0, |_, _| 20.0);
        let h_rebuilt = app.world_mut().resource_mut::<Assets<Mesh>>().add(rebuilt_east);
        app.world_mut()
            .spawn((Mesh3d(h_rebuilt.clone()), gtf, crate::terrain::LandMesh));
        app.update();
        let p_rebuilt = mesh_positions(&app, &h_rebuilt);
        assert!(p_rebuilt[8 * 17][2] > 40.0);
    }

    #[test]
    fn bumps_stamp_paint_undo_and_reset_exact_restoration() {
        let mesh = make_land_grid_mesh(17, Vec2::ZERO, 64.0, |_, _| 50.0);
        let orig_pos = match mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
            VertexAttributeValues::Float32x3(v) => v.clone(),
            _ => unreachable!(),
        };
        let orig_col = match mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap() {
            VertexAttributeValues::Float32x4(v) => v.clone(),
            _ => unreachable!(),
        };
        let orig_uv1 = match mesh.attribute(Mesh::ATTRIBUTE_UV_1).unwrap() {
            VertexAttributeValues::Float32x2(v) => v.clone(),
            _ => unreachable!(),
        };

        let (mut app, _, handle) = setup_test_app(Vec3::ZERO, mesh);
        let center_idx = 8 * 17 + 8;

        // Stroke 1: Stamp mound.
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .sculpts
            .push(TerrainSculptStroke {
                kind: TerrainBrushKind::Stamp,
                center_xy: [512.0, 512.0],
                radius: 256.0,
                strength: 1.0,
                soft_edge: 0.5,
                target_z: None,
                seed: 7,
            });
        app.update();
        let after_stroke1 = mesh_positions(&app, &handle);
        assert!(after_stroke1[center_idx][2] > 70.0);

        // Stroke 2: Bumps.
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .sculpts
            .push(TerrainSculptStroke {
                kind: TerrainBrushKind::Bumps,
                center_xy: [512.0, 512.0],
                radius: 256.0,
                strength: 1.0,
                soft_edge: 0.5,
                target_z: None,
                seed: 99,
            });
        app.update();

        // Stroke 3: Paint tint + layer 1 opacity (preserving layer 0 alpha c[3]).
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .paints
            .push(TerrainPaintStroke {
                center_xy: [512.0, 512.0],
                radius: 256.0,
                strength: 1.0,
                soft_edge: 0.0,
                tint_rgb: Some([0.2, 0.5, 0.1]),
                layer_slot: Some(1),
                layer_weight: 0.9,
            });
        app.update();

        {
            let meshes = app.world().resource::<Assets<Mesh>>();
            let m = meshes.get(&handle).unwrap();
            let cols = match m.attribute(Mesh::ATTRIBUTE_COLOR).unwrap() {
                VertexAttributeValues::Float32x4(v) => v,
                _ => unreachable!(),
            };
            assert!((cols[center_idx][0] - 0.2).abs() < 1e-4);
            assert!((cols[center_idx][1] - 0.5).abs() < 1e-4);
            assert!((cols[center_idx][2] - 0.1).abs() < 1e-4);
            // Layer 0 alpha preserved!
            assert!((cols[center_idx][3] - 0.2).abs() < 1e-4);

            let uv1 = match m.attribute(Mesh::ATTRIBUTE_UV_1).unwrap() {
                VertexAttributeValues::Float32x2(v) => v,
                _ => unreachable!(),
            };
            assert!((uv1[center_idx][0] - 0.9).abs() < 1e-4);
            assert!((uv1[center_idx][1] - 0.3).abs() < 1e-4);
        }
        assert_eq!(app.world().resource::<TerrainEditState>().stroke_count(), 3);

        // Undo 2 strokes (Paint + Bumps) => exact match to after_stroke1 and original colors/uv1!
        app.world_mut().resource_mut::<TerrainEditQueue>().undo_count = 2;
        app.update();
        assert_eq!(app.world().resource::<TerrainEditState>().stroke_count(), 1);
        let after_undo = mesh_positions(&app, &handle);
        for (a, b) in after_undo.iter().zip(&after_stroke1) {
            assert!((a[2] - b[2]).abs() < 1e-4);
        }
        {
            let meshes = app.world().resource::<Assets<Mesh>>();
            let m = meshes.get(&handle).unwrap();
            let cols = match m.attribute(Mesh::ATTRIBUTE_COLOR).unwrap() {
                VertexAttributeValues::Float32x4(v) => v,
                _ => unreachable!(),
            };
            assert_eq!(cols, &orig_col);
            let uv1 = match m.attribute(Mesh::ATTRIBUTE_UV_1).unwrap() {
                VertexAttributeValues::Float32x2(v) => v,
                _ => unreachable!(),
            };
            assert_eq!(uv1, &orig_uv1);
        }

        // Export delta JSON contains remaining stroke and non-empty height deltas.
        let exported = app.world().resource::<TerrainEditState>().export_delta_json();
        assert_eq!(exported["stroke_count"], 1);
        assert!(!exported["height_deltas"].as_array().unwrap().is_empty());

        // Reset all restores exact original vertices and clears deltas/history.
        app.world_mut().resource_mut::<TerrainEditQueue>().reset_all = true;
        app.update();
        assert_eq!(app.world().resource::<TerrainEditState>().stroke_count(), 0);
        assert_eq!(mesh_positions(&app, &handle), orig_pos);
        assert_eq!(
            app.world()
                .resource::<TerrainEditState>()
                .height_delta_at(512.0, 512.0),
            0.0
        );
    }

    #[test]
    fn obb_and_ground_patch_produce_valid_threejs_triangles() {
        let center_game = Vec3::new(140.0, 210.0, 70.0);
        let tris = obb_triangles_threejs(
            Vec3::new(210.0, 210.0, 140.0),
            Vec3::new(35.0, 0.0, 0.0),
            Vec3::new(0.0, 70.0, 0.0),
            Vec3::new(0.0, 0.0, 105.0),
            center_game,
        );
        assert_eq!(tris.len(), 12);
        for (_, _, _, n) in &tris {
            let len = Vec3::from_array(*n).length();
            assert!((len - 1.0).abs() < 1e-4);
        }
        // Center of box relative to center_game is (+70, 0, +70) game => (+1, +1, 0) metres.
        let avg_center = tris.iter().fold(Vec3::ZERO, |acc, (a, b, c, _)| {
            acc + (Vec3::from_array(*a) + Vec3::from_array(*b) + Vec3::from_array(*c)) / 3.0
        }) / 12.0;
        assert!((avg_center - Vec3::new(1.0, 1.0, 0.0)).length() < 1e-4);

        let ground = emit_ground_patch_triangles(center_game, 140.0, 2, |_, _| 70.0);
        assert_eq!(ground.len(), 8);
        for t in &ground {
            assert_eq!(t["kind"], "ground");
            let n = t["n"].as_array().unwrap();
            assert!((n[1].as_f64().unwrap() - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn disabled_plugin_preserves_render_world_usage_and_ignores_edits() {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>();
        app.add_plugins(CodemodTerrainPlugin { enabled: false });
        let mesh = make_land_grid_mesh(5, Vec2::ZERO, 128.0, |_, _| 0.0);
        let aabb = mesh_aabb_from_positions(
            match mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
                VertexAttributeValues::Float32x3(v) => v,
                _ => unreachable!(),
            },
        )
        .unwrap();
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
        let gtf = GlobalTransform::from(crate::world::game_to_bevy());
        app.world_mut()
            .spawn((Mesh3d(handle.clone()), gtf, aabb, crate::terrain::LandMesh));
        app.update();

        // With enabled == false, LandMesh remains strictly RENDER_WORLD with zero CPU retention.
        let m = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
        assert_eq!(m.asset_usage, RenderAssetUsages::RENDER_WORLD);
        assert_eq!(app.world().resource::<TerrainEditState>().stroke_count(), 0);
    }

    #[test]
    fn history_cap_refuses_overflow_stroke_before_mutation_for_exact_replay_and_undo() {
        let mesh = make_land_grid_mesh(5, Vec2::ZERO, 128.0, |_, _| 0.0);
        let (mut app, _, handle) = setup_test_app(Vec3::ZERO, mesh);
        app.update();

        // Fill history right up to MAX_HISTORY_STROKES with a real first sculpt + dummy records.
        app.world_mut().resource_mut::<TerrainEditQueue>().sculpts.push(TerrainSculptStroke {
            kind: TerrainBrushKind::Raise,
            center_xy: [256.0, 256.0],
            radius: 200.0,
            strength: 1.0,
            soft_edge: 0.5,
            target_z: None,
            seed: 1,
        });
        app.update();
        let pos_at_cap = mesh_positions(&app, &handle);

        {
            let mut st = app.world_mut().resource_mut::<TerrainEditState>();
            let filler = RecordedTerrainStroke::Paint(TerrainPaintStroke {
                center_xy: [99999.0, 99999.0],
                radius: 10.0,
                strength: 0.1,
                soft_edge: 0.5,
                tint_rgb: Some([1.0, 1.0, 1.0]),
                layer_slot: None,
                layer_weight: 0.0,
            });
            while st.history.len() < MAX_HISTORY_STROKES {
                st.history.push(filler.clone());
            }
        }

        // Stroke 4,097 must be refused before mutating any vertex.
        app.world_mut().resource_mut::<TerrainEditQueue>().sculpts.push(TerrainSculptStroke {
            kind: TerrainBrushKind::Raise,
            center_xy: [256.0, 256.0],
            radius: 200.0,
            strength: 2.0,
            soft_edge: 0.5,
            target_z: None,
            seed: 2,
        });
        app.update();

        assert_eq!(app.world().resource::<TerrainEditState>().stroke_count(), MAX_HISTORY_STROKES);
        assert_eq!(mesh_positions(&app, &handle), pos_at_cap);
    }

    #[test]
    fn restore_removes_attributes_introduced_by_painting_or_sculpting() {
        // Build a minimal LandMesh with ONLY positions & indices (no COLOR, no NORMAL, no UV1).
        let mut pos = Vec::new();
        for r in 0..5 {
            for c in 0..5 {
                pos.push([c as f32 * 128.0, r as f32 * 128.0, 0.0]);
            }
        }
        let mut idx = Vec::new();
        for r in 0..4 {
            for c in 0..4 {
                let i = (r * 5 + c) as u32;
                idx.extend_from_slice(&[i, i + 1, i + 6, i, i + 6, i + 5]);
            }
        }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos.clone());
        mesh.insert_indices(Indices::U32(idx));

        let (mut app, _, handle) = setup_test_app(Vec3::ZERO, mesh);
        app.update();

        // Sculpt (creates ATTRIBUTE_NORMAL) and paint (creates ATTRIBUTE_COLOR).
        {
            let mut q = app.world_mut().resource_mut::<TerrainEditQueue>();
            q.sculpts.push(TerrainSculptStroke {
                kind: TerrainBrushKind::Raise,
                center_xy: [256.0, 256.0],
                radius: 200.0,
                strength: 1.0,
                soft_edge: 0.5,
                target_z: None,
                seed: 3,
            });
            q.paints.push(TerrainPaintStroke {
                center_xy: [256.0, 256.0],
                radius: 200.0,
                strength: 1.0,
                soft_edge: 0.5,
                tint_rgb: Some([0.4, 0.6, 0.2]),
                layer_slot: None,
                layer_weight: 0.0,
            });
        }
        app.update();
        {
            let m = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
            // Sculpting preserves original absence of ATTRIBUTE_NORMAL (does not synthesize it),
            // while painting introduces ATTRIBUTE_COLOR on a color-less mesh.
            assert!(m.attribute(Mesh::ATTRIBUTE_NORMAL).is_none());
            assert!(m.attribute(Mesh::ATTRIBUTE_COLOR).is_some());
        }
        assert_ne!(mesh_positions(&app, &handle), pos);

        // Reset must restore exact attribute absence as well as positions.
        app.world_mut().resource_mut::<TerrainEditQueue>().reset_all = true;
        app.update();
        {
            let m = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
            assert!(m.attribute(Mesh::ATTRIBUTE_NORMAL).is_none());
            assert!(m.attribute(Mesh::ATTRIBUTE_COLOR).is_none());
            assert!(m.attribute(Mesh::ATTRIBUTE_UV_1).is_none());
            assert!(m.attribute(Mesh::ATTRIBUTE_TANGENT).is_none());
        }
        assert_eq!(mesh_positions(&app, &handle), pos);
    }
}
