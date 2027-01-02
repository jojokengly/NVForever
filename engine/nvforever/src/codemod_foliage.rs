// SPDX-License-Identifier: MIT OR Apache-2.0
//! Generic engine renderer for Code Mods API 0.4 (`world.foliage` — Part 1:
//! global tree, distant tree LOD, grass, and flora replacement rules):
//! - 3-tier `LOD0 -> LOD1 -> LOD2` discrete mesh switching (`FoliageLodChain`)
//! - 4-mode distant impostors (`Billboard`, `Ring`, `OctahedralHemi`, `OctahedralSphere`)
//! - Stylized & PBR foliage GPU shader presets & live global tuning
//! - Per-species wind frequency, stiffness & traveling gust waves
//! - Per-instance deterministic variation (scale, tilt, yaw) on replaced trees
//! - Live Climate / Weather / real game Calendar publisher
//! - Coalesced, category- and cell-scoped invalidation on rule changes

use crate::codemod_gltf::{
    attach_prim_textures, decode_bounded_png_rgba, load_mod_gltf, CodeModAssetBudget,
    ParsedGltfNode, ParsedGltfPrimitive,
};
use crate::codemod_gltf_pbr::{GltfSamplerKey, ImageRoleKey};
use crate::tree::{
    BarkMaterial, BarkWind, BillboardMaterial, PartMaterial, TreeBillboards, TreeCache, TreePart,
    TreeVisual, WindParams,
};
use bevy::asset::{AssetId, RenderAssetUsages};
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::NoAutoAabb;
use bevy::image::Image;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use fnv_world::fields::winner;
use fnv_world::placed::{base_object, tree_billboard, tree_record, BaseObject};
use nvf_assets::model::ModelCtx;
use nvf_codemods::codemod_foliage::{FoliageBridge, FoliageDirtyBatch, FoliageDirtyMask};
use nvf_codemods::codemod_p2a::{fnv_codemod, Phase2aBridge};
use fnv_codemod::foliage::{
    FloraReplacementSpec, FoliageClimateState, FoliageKind, FoliageRecordInfo, FoliageTarget,
    FoliageTuningSpec, ImpostorSettingsSpec, ShaderEffectSpec, ShaderPreset, TreeReplacementSpec,
    VariationProfileSpec, WindProfileSpec,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

const DEFAULT_LOD1_DISTANCE: f32 = 3400.0;
const DEFAULT_LOD2_DISTANCE: f32 = 6800.0;

pub struct CodemodFoliagePlugin;

impl Plugin for CodemodFoliagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FloraOverrideCache>()
            .init_resource::<FoliageLiveMaterialRegistry>()
            .add_systems(PreUpdate, sync_foliage_dirty)
            .add_systems(
                Update,
                (
                    publish_foliage_climate,
                    update_foliage_lod_chains,
                    sync_foliage_live_fx,
                ),
            );
    }
}

/// Deterministic 64-bit spatial hash for per-instance variation (scale, tilt, yaw).
#[inline]
pub fn pos_hash(p: Vec3) -> u64 {
    let mut x = (p.x.round() as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (p.y.round() as i64 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ (p.z.round() as i64 as u64).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// 3-tier discrete LOD chain component (`LOD0 -> LOD1 -> LOD2`) driven by camera distance
/// and live `FoliageTuning::lod_distance_mult`.
#[derive(Component)]
pub struct FoliageLodChain {
    pub lod0: Handle<Mesh>,
    pub lod1: Option<(Handle<Mesh>, f32)>,
    pub lod2: Option<(Handle<Mesh>, f32)>,
    pub current_lod: u8,
}

fn update_foliage_lod_chains(
    time: Res<Time>,
    mut accum: Local<f32>,
    cam: Query<&GlobalTransform, crate::fly::WorldCamera>,
    foliage: Option<Res<FoliageBridge>>,
    mut items: Query<(&GlobalTransform, &mut FoliageLodChain, &mut Mesh3d)>,
) {
    *accum += time.delta_secs();
    if *accum < 0.20 {
        return;
    }
    *accum = 0.0;
    let Some(cam_tf) = cam.iter().next() else {
        return;
    };
    let eye = cam_tf.translation();
    let dist_mult = foliage
        .as_deref()
        .map(|f| f.tuning().lod_distance_mult.clamp(0.2, 5.0))
        .unwrap_or(1.0);
    let mult_sq = dist_mult * dist_mult;
    for (tf, mut chain, mut mesh) in &mut items {
        let d_sq = tf.translation().distance_squared(eye);
        let want = if let Some((_, d2)) = &chain.lod2 {
            if d_sq >= (*d2 * *d2) * mult_sq {
                2u8
            } else if let Some((_, d1)) = &chain.lod1 {
                if d_sq >= (*d1 * *d1) * mult_sq { 1 } else { 0 }
            } else {
                0
            }
        } else if let Some((_, d1)) = &chain.lod1 {
            if d_sq >= (*d1 * *d1) * mult_sq { 1 } else { 0 }
        } else {
            0
        };
        if want != chain.current_lod {
            chain.current_lod = want;
            mesh.0 = match want {
                2 => chain
                    .lod2
                    .as_ref()
                    .map(|(h, _)| h.clone())
                    .unwrap_or_else(|| chain.lod0.clone()),
                1 => chain
                    .lod1
                    .as_ref()
                    .map(|(h, _)| h.clone())
                    .unwrap_or_else(|| chain.lod0.clone()),
                _ => chain.lod0.clone(),
            };
        }
    }
}

#[derive(Clone)]
struct TrackedBarkMat {
    id: AssetId<BarkMaterial>,
    base_wind: WindProfileSpec,
    base_shader: ShaderEffectSpec,
    base_motion: Vec4,
}

#[derive(Clone)]
struct TrackedBillboardMat {
    id: AssetId<BillboardMaterial>,
    base_shader: ShaderEffectSpec,
    impostor: ImpostorSettingsSpec,
}

/// Tracks codemod-created `BarkMaterial` and `BillboardMaterial` asset IDs (weak
/// references) so live wind, weather, and owner-scoped shader/tuning updates reach
/// every surviving material across scoped reloads while despawned materials are
/// pruned automatically once Bevy drops them from `Assets<T>`.
#[derive(Resource, Default)]
pub struct FoliageLiveMaterialRegistry {
    bark: Vec<TrackedBarkMat>,
    billboards: Vec<TrackedBillboardMat>,
    last_tuning_epoch: u64,
    last_wind: Vec4,
    last_rain_fx: i32,
    last_mat_counts: (usize, usize),
}

impl FoliageLiveMaterialRegistry {
    pub fn register_bark(
        &mut self,
        id: AssetId<BarkMaterial>,
        base_wind: WindProfileSpec,
        base_shader: ShaderEffectSpec,
        base_motion: Vec4,
    ) {
        if let Some(existing) = self.bark.iter_mut().find(|t| t.id == id) {
            existing.base_wind = base_wind;
            existing.base_shader = base_shader;
            existing.base_motion = base_motion;
        } else {
            self.bark.push(TrackedBarkMat {
                id,
                base_wind,
                base_shader,
                base_motion,
            });
        }
        self.last_mat_counts.0 = usize::MAX;
    }

    pub fn register_billboard(
        &mut self,
        id: AssetId<BillboardMaterial>,
        base_shader: ShaderEffectSpec,
        impostor: ImpostorSettingsSpec,
    ) {
        if let Some(existing) = self.billboards.iter_mut().find(|t| t.id == id) {
            existing.base_shader = base_shader;
            existing.impostor = impostor;
        } else {
            self.billboards.push(TrackedBillboardMat {
                id,
                base_shader,
                impostor,
            });
        }
        self.last_mat_counts.1 = usize::MAX;
    }
}

/// Compute GPU `WindParams` FX vectors from a `ShaderEffectSpec`, global
/// `FoliageTuningSpec`, optional `ImpostorSettingsSpec`, wind gust strength,
/// and live rain wetness.
pub fn pack_foliage_fx(
    base_shader: ShaderEffectSpec,
    tuning: &FoliageTuningSpec,
    impostor: Option<ImpostorSettingsSpec>,
    gust_strength: f32,
    auto_rain_wetness: f32,
) -> (Vec4, Vec4, Vec4, Vec4, Vec4) {
    let s = tuning.shader_override.unwrap_or(base_shader);
    let wet = (s.wetness + tuning.wetness_override + auto_rain_wetness).clamp(0.0, 1.0);

    let (imp_grid, imp_mode, imp_sat, imp_bright, imp_back) = match impostor {
        Some(i) => (
            i.grid as f32,
            i.mode.as_shader_id(),
            i.saturation,
            i.brightness,
            i.backlight,
        ),
        None => (1.0, 0.0, 1.0, 1.0, 0.0),
    };

    let fx0 = Vec4::new(
        (s.saturation * imp_sat).max(0.01),
        s.contrast.max(0.2),
        (s.brightness * imp_bright).max(0.05),
        (s.subsurface_backlight + imp_back).clamp(0.0, 3.0),
    );
    let fx1 = Vec4::new(0.0, wet, s.bark_moss.clamp(0.0, 1.0), s.rim_light.clamp(0.0, 3.0));
    let fx2 = Vec4::new(
        s.cel_bands.clamp(0.0, 12.0),
        0.0,
        s.canopy_ao.clamp(0.0, 1.0),
        0.0,
    );
    let fx3 = Vec4::new(
        imp_grid,
        imp_mode,
        0.0,
        (gust_strength * tuning.gust_mult).clamp(0.0, 5.0),
    );
    let emissive = Vec4::new(
        s.emissive[0],
        s.emissive[1],
        s.emissive[2],
        if s.unlit { 1.0 } else { 0.0 },
    );
    (fx0, fx1, fx2, fx3, emissive)
}

#[allow(clippy::too_many_arguments)]
fn sync_foliage_live_fx(
    foliage: Option<Res<FoliageBridge>>,
    sky: Option<Res<crate::sky::SkyState>>,
    frame: Res<bevy::diagnostic::FrameCount>,
    mut registry: ResMut<FoliageLiveMaterialRegistry>,
    mut bark_mats: ResMut<Assets<BarkMaterial>>,
    mut bb_mats: ResMut<Assets<BillboardMaterial>>,
) {
    let Some(foliage) = foliage else {
        return;
    };
    if registry.bark.is_empty() && registry.billboards.is_empty() {
        return;
    }

    // Always prune dropped weak asset IDs before the unchanged-input early return so
    // despawned cell materials never accumulate in the registry during quiet frames.
    let before_counts = (registry.bark.len(), registry.billboards.len());
    registry.bark.retain(|t| bark_mats.get(t.id).is_some());
    registry.billboards.retain(|t| bb_mats.get(t.id).is_some());
    let mat_counts = (registry.bark.len(), registry.billboards.len());
    if mat_counts != before_counts && registry.last_mat_counts == before_counts {
        registry.last_mat_counts = mat_counts;
    }
    if registry.bark.is_empty() && registry.billboards.is_empty() {
        registry.last_mat_counts = (0, 0);
        return;
    }

    let tuning_epoch = foliage.tuning_epoch();
    let epochs_changed = tuning_epoch != registry.last_tuning_epoch;
    let tuning = foliage.tuning();

    let mut wind = sky
        .as_deref()
        .map(crate::tree::wind_vector)
        .unwrap_or(Vec4::new(1.0, 0.0, 0.0, 0.25));
    wind.w = (wind.w * tuning.wind_strength_mult).clamp(0.0, 3.0);

    let auto_rain = sky
        .as_deref()
        .map(|s| {
            let cls = s.weather.classification;
            if s.raining() || (cls & 0x04) != 0 {
                0.45f32
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);
    let rain_key = (auto_rain * 100.0) as i32;
    let mats_changed = mat_counts != registry.last_mat_counts;

    if !epochs_changed
        && !mats_changed
        && wind == registry.last_wind
        && rain_key == registry.last_rain_fx
    {
        return;
    }

    registry.last_tuning_epoch = tuning_epoch;
    registry.last_wind = wind;
    registry.last_rain_fx = rain_key;

    let speed_mult = tuning.wind_speed_mult.clamp(0.0, 5.0);

    for entry in &registry.bark {
        let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(
            entry.base_shader,
            &tuning,
            None,
            entry.base_wind.gust_strength,
            auto_rain,
        );
        if let Some(mut mat) = bark_mats.get_mut(entry.id) {
            let w = &mut mat.extension.wind;
            w.previous_wind = w.wind;
            w.change_frame.x = frame.0.wrapping_add(1);
            w.wind = wind;
            w.motion = Vec4::new(
                entry.base_motion.x,
                entry.base_motion.y * speed_mult,
                entry.base_motion.z * speed_mult,
                entry.base_motion.w,
            );
            w.foliage_fx_0 = fx0;
            w.foliage_fx_1 = fx1;
            w.foliage_fx_2 = fx2;
            w.foliage_fx_3 = fx3;
            w.foliage_emissive = em;
        }
    }

    for entry in &registry.billboards {
        let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(
            entry.base_shader,
            &tuning,
            Some(entry.impostor),
            0.0,
            auto_rain,
        );
        if let Some(mut mat) = bb_mats.get_mut(entry.id) {
            let w = &mut mat.extension.wind;
            w.foliage_fx_0 = fx0;
            w.foliage_fx_1 = fx1;
            w.foliage_fx_2 = fx2;
            w.foliage_fx_3 = fx3;
            w.foliage_emissive = em;
        }
    }
    registry.last_mat_counts = mat_counts;
}

/// Convert the simulation's real [`fnv_sim::clock::Calendar`] globals (`GameYear`,
/// 0-based `GameMonth`, 1-based `GameDay`, `GameHour`) into `(year, month_1_to_12,
/// day, hour, day_of_year)` using the engine's non-leap Gregorian month lengths
/// (`fnv_sim::clock::days_in_month`).
pub(crate) fn calendar_to_climate_date(cal: &fnv_sim::clock::Calendar) -> (u32, u32, u32, f32, f32) {
    let year = if cal.year.is_finite() && cal.year >= 0.0 {
        cal.year.floor() as u32
    } else {
        0
    };
    let month0 = if cal.month.is_finite() {
        (cal.month.floor() as i64).clamp(0, 11)
    } else {
        0
    };
    let max_day = fnv_sim::clock::days_in_month(i64::from(year), month0);
    let day = if cal.day.is_finite() {
        (cal.day.floor() as i64).clamp(1, max_day) as u32
    } else {
        1
    };
    let hour = if cal.hour.is_finite() {
        cal.hour.rem_euclid(24.0)
    } else {
        0.0
    };
    let mut prior_days: i64 = 0;
    for m in 0..month0 {
        prior_days += fnv_sim::clock::days_in_month(i64::from(year), m);
    }
    let day_of_year = (prior_days as f32) + ((day - 1) as f32) + (hour / 24.0);
    (year, (month0 + 1) as u32, day, hour, day_of_year)
}

/// Publish live worldspace, region, weather, wind, precipitation, position, and the
/// game's real calendar date into `FoliageBridge` so codemods calling
/// `get-climate-state` can react to storms and seasons dynamically.
fn publish_foliage_climate(
    time: Res<Time>,
    mut accum: Local<f32>,
    foliage: Option<Res<FoliageBridge>>,
    world: Option<Res<crate::world::WorldData>>,
    sky: Option<Res<crate::sky::SkyState>>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    cam: Query<&GlobalTransform, crate::fly::WorldCamera>,
) {
    *accum += time.delta_secs();
    if *accum < 0.25 {
        return;
    }
    *accum = 0.0;
    let Some(foliage) = foliage else {
        return;
    };
    let (ws_id, ws_name) = world
        .as_deref()
        .map(|w| {
            let name = w
                .index
                .worldspaces
                .get(&w.world)
                .and_then(|ws| ws.edid.clone())
                .unwrap_or_default();
            (w.world, name)
        })
        .unwrap_or((0, String::new()));

    let player_pos = cam
        .iter()
        .next()
        .map(|tf| {
            let p = tf.translation();
            // Bevy (x, y_up, -z) -> game (x, y, z_up)
            [p.x, -p.z, p.y]
        })
        .unwrap_or([0.0, 0.0, 0.0]);

    let mut state = FoliageClimateState {
        worldspace_id: ws_id,
        worldspace_name: ws_name,
        player_pos,
        ..Default::default()
    };

    if let Some(w) = world.as_deref() {
        if let Some(rg) =
            fnv_world::sky::region_at(w.weather_regions, w.world, player_pos[0], player_pos[1])
        {
            state.region_id = Some(rg.form_id);
            if let Some(edid) = rg.edid.as_deref() {
                state.region_name = edid.to_string();
            }
        }
    }

    if let Some(sky) = sky.as_deref() {
        let wv = crate::tree::wind_vector(sky);
        state.wind_direction = [wv.x, -wv.z];
        state.wind_speed = wv.w;
        state.weather_id = Some(sky.weather.form_id);
        state.weather_name = sky.weather.edid.clone().unwrap_or_default();
        if state.region_name.is_empty() {
            state.region_name = sky.region().unwrap_or("").to_string();
        }
        let cls = sky.weather.classification;
        state.is_raining = sky.raining() || (cls & 0x04) != 0;
        state.is_snowing = (cls & 0x08) != 0;
        state.precipitation = if state.is_raining || state.is_snowing {
            1.0
        } else {
            0.0
        };
        state.game_hour = sky.hour;
    }

    if let Some(cal) = sim.as_deref().and_then(|s| s.world.calendar().ok()) {
        let (year, month, day, hour, doy) = calendar_to_climate_date(&cal);
        state.game_year = year;
        state.game_month = month;
        state.game_day = day;
        state.game_hour = hour;
        state.day_of_year = doy;
    }

    foliage.set_climate_state(state);
}

/// Inspect a candidate exterior cell `g` and return `true` if any placed reference in
/// that cell (or its persistent refs) matches `tree_targets` (for `TREE` records).
fn cell_has_matching_tree(
    world: &crate::world::WorldData,
    g: (i32, i32),
    matching_ids: Option<&HashSet<u32>>,
    targets: &[FoliageTarget],
    speedtree_only: bool,
) -> bool {
    let cell_refs = world.grid_cell(g).map(|c| c.refs.as_slice()).unwrap_or(&[]);
    let persist = world
        .persistent_by_grid
        .get(&g)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut base_cache: HashMap<u32, bool> = HashMap::new();
    for &r in cell_refs.iter().chain(persist.iter()) {
        let Some(p) = world.index.placement(world.lo, world.schema, r) else {
            continue;
        };
        let Some(base_id) = p.base else {
            continue;
        };
        if let Some(ids) = matching_ids {
            if !ids.contains(&base_id) {
                continue;
            }
        }
        let matched = *base_cache.entry(base_id).or_insert_with(|| {
            let Some(b) = base_object(world.lo, world.schema, base_id) else {
                return false;
            };
            if &b.sig != b"TREE" {
                return false;
            }
            if speedtree_only && !b.is_speedtree() {
                return false;
            }
            if matching_ids.is_some() {
                return true;
            }
            let edid = b.edid.as_deref().unwrap_or("");
            let model_path = b.model.as_deref().unwrap_or("");
            targets
                .iter()
                .any(|t| t.matches(base_id, edid, model_path))
        });
        if matched {
            return true;
        }
    }
    false
}

/// Inspect a candidate exterior cell `g` and return `true` if any placed `FLOR` or
/// `STAT`/`ACTI`/`MSTT` reference in that cell matches `flora_targets`.
fn cell_has_matching_flora(
    world: &crate::world::WorldData,
    g: (i32, i32),
    targets: &[FoliageTarget],
) -> bool {
    let cell_refs = world.grid_cell(g).map(|c| c.refs.as_slice()).unwrap_or(&[]);
    let persist = world
        .persistent_by_grid
        .get(&g)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut base_cache: HashMap<u32, bool> = HashMap::new();
    for &r in cell_refs.iter().chain(persist.iter()) {
        let Some(p) = world.index.placement(world.lo, world.schema, r) else {
            continue;
        };
        let Some(base_id) = p.base else {
            continue;
        };
        let matched = *base_cache.entry(base_id).or_insert_with(|| {
            let Some(b) = base_object(world.lo, world.schema, base_id) else {
                return false;
            };
            let is_flor = &b.sig == b"FLOR";
            if !is_flor && !is_static_foliage_sig(&b.sig) {
                return false;
            }
            let edid = b.edid.as_deref().unwrap_or("");
            let model_path = b.model.as_deref().unwrap_or("");
            targets.iter().any(|t| {
                if !is_flor && matches!(t, FoliageTarget::All) {
                    return false;
                }
                t.matches(base_id, edid, model_path)
            })
        });
        if matched {
            return true;
        }
    }
    false
}

/// Inspect a candidate exterior cell `g` and return `true` if any landscape texture
/// (`LTEX` `GNAM`) painted on that cell's `LAND` record references a `GRAS` record
/// matching `targets` (reserving broad all-land-cell reloads for `FoliageTarget::All`).
fn cell_has_matching_grass(
    world: &crate::world::WorldData,
    g: (i32, i32),
    matching_ids: Option<&HashSet<u32>>,
    targets: &[FoliageTarget],
    ltex_grass_cache: &mut HashMap<u32, Vec<u32>>,
) -> bool {
    const LAND_LAYERS_ONLY: fnv_world::land::LandParts = fnv_world::land::LandParts {
        heights: false,
        normals: false,
        colors: false,
        layers: true,
    };
    let Some(cell) = world.grid_cell(g) else {
        return false;
    };
    let Some(land_id) = cell.land else {
        return false;
    };
    if targets.is_empty() || targets.iter().any(|t| matches!(t, FoliageTarget::All)) {
        return world.land_surface(g).is_some()
            || fnv_world::land::load_land(world.lo, world.schema, land_id, LAND_LAYERS_ONLY)
                .is_some();
    }
    let Some(land) = fnv_world::land::load_land(world.lo, world.schema, land_id, LAND_LAYERS_ONLY)
    else {
        return false;
    };
    for ltex in land.layers.iter().filter_map(|l| l.texture) {
        let grasses = ltex_grass_cache
            .entry(ltex)
            .or_insert_with(|| fnv_world::grass::texture_grasses(world.lo, world.schema, ltex));
        for &gras_id in grasses.iter() {
            if let Some(ids) = matching_ids {
                if ids.contains(&gras_id) {
                    return true;
                }
            } else if let Some(gras) = fnv_world::grass::load_grass(world.lo, world.schema, gras_id)
            {
                let edid = gras.edid.as_deref().unwrap_or("");
                let model_path = gras.model.as_deref().unwrap_or("");
                if targets.iter().any(|t| t.matches(gras_id, edid, model_path)) {
                    return true;
                }
            }
        }
    }
    false
}

/// Drains coalesced foliage rule mutations once per tick and limits cache/cell
/// invalidation strictly to affected categories and affected loaded/ring cells,
/// without clearing live tuning registrations for surviving materials.
#[allow(clippy::too_many_arguments)]
fn sync_foliage_dirty(
    mut commands: Commands,
    foliage: Option<Res<FoliageBridge>>,
    world: Option<Res<crate::world::WorldData>>,
    mut tree_cache: Option<ResMut<TreeCache>>,
    mut flora_cache: ResMut<FloraOverrideCache>,
    mut lod: Option<ResMut<crate::lod::LodState>>,
    mut grass_cache: Option<ResMut<crate::grass::GrassCache>>,
    mut streamer: Option<ResMut<crate::world::Streamer>>,
    mut full_detail: Option<ResMut<crate::full_detail::FullDetailRing>>,
) {
    let Some(foliage) = foliage else {
        return;
    };
    if !foliage.has_pending_dirty() {
        return;
    }
    let batch: FoliageDirtyBatch = foliage.take_dirty_batch();
    if batch.is_empty() {
        return;
    }
    let mask = batch.mask;

    let matching_tree_ids = if mask.contains(FoliageDirtyMask::TREES) {
        foliage.matching_tree_form_ids(&batch.tree_targets)
    } else {
        None
    };
    let matching_grass_ids = if mask.contains(FoliageDirtyMask::GRASS) {
        foliage.matching_grass_form_ids(&batch.grass_targets)
    } else {
        None
    };

    if mask.contains(FoliageDirtyMask::TREE_LOD) {
        if let Some(lod) = lod.as_deref_mut() {
            lod.trees.invalidate_overrides(&mut commands);
        }
    }
    if mask.contains(FoliageDirtyMask::TREES) {
        if let Some(tc) = tree_cache.as_deref_mut() {
            match matching_tree_ids.as_ref() {
                Some(ids) => tc.remove_ids(ids),
                None => tc.clear(),
            }
        }
    }
    if mask.contains(FoliageDirtyMask::FLORA) {
        flora_cache.remove_matching(world.as_deref(), &batch.flora_targets);
    }
    if mask.contains(FoliageDirtyMask::GRASS) {
        if let Some(gc) = grass_cache.as_deref_mut() {
            gc.clear_model_overrides();
        }
    }

    let need_loaded_cells = mask.contains(FoliageDirtyMask::TREES)
        || mask.contains(FoliageDirtyMask::FLORA)
        || mask.contains(FoliageDirtyMask::GRASS);
    let need_ring_cells = mask.contains(FoliageDirtyMask::TREES);

    if !need_loaded_cells && !need_ring_cells {
        return;
    }

    if need_loaded_cells {
        if let Some(st) = streamer.as_deref_mut() {
            if st.interior.is_none() {
                let candidate_grids: Vec<(i32, i32)> = st
                    .loaded
                    .keys()
                    .chain(st.spawning.keys())
                    .copied()
                    .collect();
                let mut ltex_grass_cache: HashMap<u32, Vec<u32>> = HashMap::new();
                let affected: HashSet<(i32, i32)> = match world.as_deref() {
                    Some(w) => candidate_grids
                        .into_iter()
                        .filter(|&g| {
                            if mask.contains(FoliageDirtyMask::GRASS)
                                && cell_has_matching_grass(
                                    w,
                                    g,
                                    matching_grass_ids.as_ref(),
                                    &batch.grass_targets,
                                    &mut ltex_grass_cache,
                                )
                            {
                                return true;
                            }
                            if mask.contains(FoliageDirtyMask::TREES)
                                && cell_has_matching_tree(
                                    w,
                                    g,
                                    matching_tree_ids.as_ref(),
                                    &batch.tree_targets,
                                    false,
                                )
                            {
                                return true;
                            }
                            if mask.contains(FoliageDirtyMask::FLORA)
                                && cell_has_matching_flora(w, g, &batch.flora_targets)
                            {
                                return true;
                            }
                            false
                        })
                        .collect(),
                    None => candidate_grids.into_iter().collect(),
                };
                st.reload_exterior_cells_subset(&mut commands, &affected);
            }
        }
    }

    if need_ring_cells {
        if let Some(ring) = full_detail.as_deref_mut() {
            let candidate_grids: Vec<(i32, i32)> = ring.active_grids();
            let affected: HashSet<(i32, i32)> = match world.as_deref() {
                Some(w) => candidate_grids
                    .into_iter()
                    .filter(|&g| {
                        cell_has_matching_tree(
                            w,
                            g,
                            matching_tree_ids.as_ref(),
                            &batch.tree_targets,
                            true,
                        )
                    })
                    .collect(),
                None => candidate_grids.into_iter().collect(),
            };
            ring.reload_cells_subset(&mut commands, &affected);
        }
    }
}

/// Populate `FoliageBridge`'s loaded ESM catalog once at startup from `LoadOrder` + `Schema`.
pub fn populate_catalog(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    bridge: &FoliageBridge,
) {
    let mut trees = Vec::new();
    let mut grass = Vec::new();
    let mut flora = Vec::new();

    for &fid in lo.index.keys() {
        let Some((_, rec)) = winner(lo, fid) else {
            continue;
        };
        match &rec.header.sig {
            b"TREE" => {
                let Some(b) = base_object(lo, schema, fid) else {
                    continue;
                };
                let (bw, bh) = tree_billboard(lo, schema, fid)
                    .map(|(sz, _)| (sz[0], sz[1]))
                    .unwrap_or((0.0, 0.0));
                trees.push(FoliageRecordInfo {
                    form_id: fid,
                    kind: FoliageKind::Tree,
                    editor_id: b.edid.clone().unwrap_or_default(),
                    model_path: b.model.clone().unwrap_or_default(),
                    is_speedtree: b.is_speedtree(),
                    billboard_width: bw,
                    billboard_height: bh,
                });
            }
            b"GRAS" => {
                let Some(g) = fnv_world::grass::load_grass(lo, schema, fid) else {
                    continue;
                };
                grass.push(FoliageRecordInfo {
                    form_id: fid,
                    kind: FoliageKind::Grass,
                    editor_id: g.edid.unwrap_or_default(),
                    model_path: g.model.unwrap_or_default(),
                    is_speedtree: false,
                    billboard_width: 0.0,
                    billboard_height: 0.0,
                });
            }
            b"FLOR" => {
                let Some(b) = base_object(lo, schema, fid) else {
                    continue;
                };
                flora.push(FoliageRecordInfo {
                    form_id: fid,
                    kind: FoliageKind::Flora,
                    editor_id: b.edid.clone().unwrap_or_default(),
                    model_path: b.model.clone().unwrap_or_default(),
                    is_speedtree: false,
                    billboard_width: 0.0,
                    billboard_height: 0.0,
                });
            }
            _ => {}
        }
    }

    trees.sort_by_key(|r| r.form_id);
    grass.sort_by_key(|r| r.form_id);
    flora.sort_by_key(|r| r.form_id);
    info!(
        "codemod foliage catalog: {} TREE, {} GRAS, {} FLOR records",
        trees.len(),
        grass.len(),
        flora.len()
    );
    bridge.set_catalog(trees, grass, flora);
}

/// Deterministic variant index from reference FormID so each placed instance picks a
/// consistent species variant across reloads and saves.
#[inline]
pub fn variant_index(ref_id: u32, count: usize) -> usize {
    if count <= 1 {
        return 0;
    }
    let mut x = ref_id.wrapping_mul(0x9E37_79B1);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    (x as usize) % count
}

/// Convert a glTF Y-up vector `(x, y, z)` to game Z-up `(x, -z, y)` (`+90°` around X, det +1).
#[inline]
fn gltf_to_game_vec3(v: [f32; 3]) -> Vec3 {
    Vec3::new(v[0], -v[2], v[1])
}

struct ExtractedPrim {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    tangents: Option<Vec<[f32; 4]>>,
    colors: Option<Vec<[f32; 4]>>,
    indices: Vec<u32>,
    material: StandardMaterial,
}

fn collect_node_prims(
    node: &ParsedGltfNode,
    parent_tf: Mat4,
    images: &BTreeMap<ImageRoleKey, Handle<Image>>,
    out: &mut Vec<ExtractedPrim>,
) {
    let local = Mat4::from_scale_rotation_translation(
        node.transform.scale,
        node.transform.rotation,
        node.transform.translation,
    );
    let world = parent_tf * local;
    let normal_mat = Mat3::from_mat4(world).inverse().transpose();
    for p in &node.primitives {
        extract_prim(p, world, normal_mat, images, out);
    }
    for child in &node.children {
        collect_node_prims(child, world, images, out);
    }
}

fn extract_prim(
    p: &ParsedGltfPrimitive,
    world: Mat4,
    normal_mat: Mat3,
    images: &BTreeMap<ImageRoleKey, Handle<Image>>,
    out: &mut Vec<ExtractedPrim>,
) {
    let Some(VertexAttributeValues::Float32x3(raw_pos)) = p.mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return;
    };
    if raw_pos.is_empty() {
        return;
    }
    let raw_norm = match p.mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        Some(VertexAttributeValues::Float32x3(v)) => Some(v.as_slice()),
        _ => None,
    };
    let raw_uv = match p.mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(v)) => Some(v.as_slice()),
        _ => None,
    };
    let raw_tan = match p.mesh.attribute(Mesh::ATTRIBUTE_TANGENT) {
        Some(VertexAttributeValues::Float32x4(v)) => Some(v.as_slice()),
        _ => None,
    };
    let raw_col = match p.mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(v)) => Some(v.as_slice()),
        _ => None,
    };
    let indices: Vec<u32> = match p.mesh.indices() {
        Some(Indices::U16(ix)) => ix.iter().map(|&i| u32::from(i)).collect(),
        Some(Indices::U32(ix)) => ix.clone(),
        None => (0..raw_pos.len() as u32).collect(),
    };
    if indices.is_empty() {
        return;
    }
    let mut positions = Vec::with_capacity(raw_pos.len());
    let mut normals = Vec::with_capacity(raw_pos.len());
    for (i, &pos) in raw_pos.iter().enumerate() {
        let gp = world.transform_point3(Vec3::from_array(pos));
        let game_p = gltf_to_game_vec3(gp.to_array());
        positions.push(game_p.to_array());

        let n_raw = raw_norm
            .and_then(|v| v.get(i).copied())
            .unwrap_or([0.0, 1.0, 0.0]);
        let gn = (normal_mat * Vec3::from_array(n_raw)).normalize_or_zero();
        let game_n = gltf_to_game_vec3(gn.to_array()).normalize_or_zero();
        normals.push(if game_n.length_squared() > 0.0 {
            game_n.to_array()
        } else {
            [0.0, 0.0, 1.0]
        });
    }
    let uvs = raw_uv
        .filter(|v| v.len() == positions.len())
        .map(|v| v.to_vec())
        .unwrap_or_else(|| vec![[0.0, 0.0]; positions.len()]);
    let tangents = raw_tan.filter(|t| t.len() == positions.len()).map(|ts| {
        ts.iter()
            .map(|t| {
                let gt = (normal_mat * Vec3::new(t[0], t[1], t[2])).normalize_or_zero();
                let game_t = gltf_to_game_vec3(gt.to_array()).normalize_or_zero();
                [game_t.x, game_t.y, game_t.z, t[3]]
            })
            .collect()
    });
    let colors = raw_col
        .filter(|c| c.len() == positions.len())
        .map(|c| c.to_vec());
    let mut p_clone = ParsedGltfPrimitive {
        mesh: Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD),
        morphs: None,
        material: p.material.clone(),
        pbr_ext: None,
        base_color_image_idx: p.base_color_image_idx,
        base_color_image: p.base_color_image,
        normal_image: p.normal_image,
        metallic_roughness_image: p.metallic_roughness_image,
        occlusion_image: p.occlusion_image,
        emissive_image: p.emissive_image,
    };
    attach_prim_textures(&mut p_clone, images);
    let mut mat = p_clone.material;
    mat.double_sided = true;
    mat.cull_mode = None;
    out.push(ExtractedPrim {
        positions,
        normals,
        uvs,
        tangents,
        colors,
        indices,
        material: mat,
    });
}

fn measure_z_bounds(prims: &[ExtractedPrim]) -> (f32, f32) {
    let mut min_z = f32::MAX;
    let mut max_z = f32::MIN;
    for p in prims {
        for v in &p.positions {
            if v[2] < min_z {
                min_z = v[2];
            }
            if v[2] > max_z {
                max_z = v[2];
            }
        }
    }
    if min_z > max_z {
        (0.0, 1.0)
    } else {
        (min_z, max_z)
    }
}

fn build_bark_mesh_from_prim(
    p: &ExtractedPrim,
    min_z: f32,
    uniform_scale: f32,
    z_offset: f32,
    total_height: f32,
    wind_sway: f32,
    bend_stiffness: f32,
) -> (Mesh, Aabb) {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    let mut positions = Vec::with_capacity(p.positions.len());
    let mut sway_uvs = Vec::with_capacity(p.positions.len());
    let h_denom = total_height.max(1.0);
    let exp = (1.5 * bend_stiffness).clamp(0.6, 4.0);
    for v in &p.positions {
        let x = v[0] * uniform_scale;
        let y = v[1] * uniform_scale;
        let z = (v[2] - min_z) * uniform_scale + z_offset;
        let pt = Vec3::new(x, y, z);
        lo = lo.min(pt);
        hi = hi.max(pt);
        positions.push([x, y, z]);
        let h = (z / h_denom).clamp(0.0, 1.5);
        // `UV_1.x` encodes stiffness-shaped primary bend weight (`0` at base, `1` at `total_height`),
        // independent of sway amplitude (which lives in `WindParams::motion.x`);
        // `UV_1.y` encodes canopy/tip mask (`0..1`) for `motion.z` rustle micro-flutter.
        let bend = h.powf(exp).clamp(0.0, 2.5);
        let tip = h.clamp(0.0, 1.0);
        sway_uvs.push([bend, tip]);
    }
    if lo.x > hi.x {
        lo = Vec3::ZERO;
        hi = Vec3::ZERO;
    }
    let sway_pad = if wind_sway <= 1e-6 {
        0.0
    } else {
        (total_height * 0.08 * wind_sway).max(8.0)
    };
    let aabb = Aabb::from_min_max(
        lo - Vec3::new(sway_pad, sway_pad, 2.0),
        hi + Vec3::new(sway_pad, sway_pad, 2.0),
    );
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, p.normals.clone());
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, p.uvs.clone());
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, sway_uvs);
    if let Some(t) = &p.tangents {
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, t.clone());
    }
    if let Some(c) = &p.colors {
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, c.clone());
    }
    mesh.insert_indices(Indices::U32(p.indices.clone()));
    (mesh, aabb)
}

#[allow(clippy::too_many_arguments)]
fn load_tree_variant_visual(
    bridge2a: &Phase2aBridge,
    mod_id: &str,
    asset_path: &str,
    lod1_path: Option<&str>,
    lod1_distance: f32,
    lod2_path: Option<&str>,
    lod2_distance: f32,
    vanilla_height: f32,
    fit_to_vanilla: bool,
    scale: f32,
    z_offset: f32,
    wind_profile: WindProfileSpec,
    shader_effect: ShaderEffectSpec,
    tuning: &FoliageTuningSpec,
    variation: Option<VariationProfileSpec>,
    alpha_cutoff: f32,
    rock_speed: f32,
    rustle_speed: f32,
    models: &mut ModelCtx,
    bark_materials: &mut Assets<BarkMaterial>,
    registry: Option<&mut FoliageLiveMaterialRegistry>,
) -> Option<TreeVisual> {
    let budget = CodeModAssetBudget::high();
    let parsed = match load_mod_gltf(budget, bridge2a, mod_id, asset_path, None) {
        Ok(p) => p,
        Err(err) => {
            warn!("codemod foliage[{mod_id}]: failed to load tree `{asset_path}`: {err}");
            return None;
        }
    };
    let mut uploaded = BTreeMap::new();
    for (key, img) in parsed.images {
        uploaded.insert(key, models.images.add(img));
    }
    let mut prims = Vec::new();
    for root in &parsed.roots {
        collect_node_prims(root, Mat4::IDENTITY, &uploaded, &mut prims);
    }
    if prims.is_empty() {
        return None;
    }
    let (min_z, max_z) = measure_z_bounds(&prims);
    let raw_h = (max_z - min_z).max(1e-3);
    let uniform_scale = if fit_to_vanilla {
        (vanilla_height / raw_h) * scale
    } else {
        scale
    };
    let final_height = (raw_h * uniform_scale).max(1.0);

    let mut load_lod_prims = |path_opt: Option<&str>| -> Vec<ExtractedPrim> {
        let mut out = Vec::new();
        if let Some(p_str) = path_opt {
            if let Ok(parsed_lod) = load_mod_gltf(budget, bridge2a, mod_id, p_str, None) {
                let mut u = BTreeMap::new();
                for (key, img) in parsed_lod.images {
                    u.insert(key, models.images.add(img));
                }
                for root in &parsed_lod.roots {
                    collect_node_prims(root, Mat4::IDENTITY, &u, &mut out);
                }
            }
        }
        out
    };

    let lod1_prims = load_lod_prims(lod1_path);
    let lod2_prims = load_lod_prims(lod2_path);
    let (l1_min_z, _) = if !lod1_prims.is_empty() {
        measure_z_bounds(&lod1_prims)
    } else {
        (min_z, max_z)
    };
    let (l2_min_z, _) = if !lod2_prims.is_empty() {
        measure_z_bounds(&lod2_prims)
    } else {
        (min_z, max_z)
    };

    let base_motion = Vec4::new(
        0.25 * wind_profile.sway.max(0.0),
        rock_speed * wind_profile.rock_speed.max(0.05),
        rustle_speed * wind_profile.rustle_speed.max(0.05),
        final_height,
    );
    let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(
        shader_effect,
        tuning,
        None,
        wind_profile.gust_strength,
        0.0,
    );
    let wind = WindParams {
        wind: Vec4::ZERO,
        motion: Vec4::new(
            base_motion.x,
            base_motion.y * tuning.wind_speed_mult.clamp(0.0, 5.0),
            base_motion.z * tuning.wind_speed_mult.clamp(0.0, 5.0),
            base_motion.w,
        ),
        foliage_fx_0: fx0,
        foliage_fx_1: fx1,
        foliage_fx_2: fx2,
        foliage_fx_3: fx3,
        foliage_emissive: em,
        ..default()
    };

    let mut reg_ref = registry;
    let mut parts = Vec::with_capacity(prims.len());
    for (idx, p) in prims.iter().enumerate() {
        let (mesh, aabb) = build_bark_mesh_from_prim(
            p,
            min_z,
            uniform_scale,
            z_offset,
            final_height,
            wind_profile.sway,
            wind_profile.bend_stiffness,
        );
        let bark_lod1 = lod1_prims.get(idx).map(|lp| {
            let (l1_mesh, _) = build_bark_mesh_from_prim(
                lp,
                l1_min_z,
                uniform_scale,
                z_offset,
                final_height,
                wind_profile.sway,
                wind_profile.bend_stiffness,
            );
            let dist = if lod1_distance > 0.0 {
                lod1_distance
            } else {
                DEFAULT_LOD1_DISTANCE
            };
            (models.meshes.add(l1_mesh), dist)
        });
        let bark_lod2 = lod2_prims.get(idx).map(|lp| {
            let (l2_mesh, _) = build_bark_mesh_from_prim(
                lp,
                l2_min_z,
                uniform_scale,
                z_offset,
                final_height,
                wind_profile.sway,
                wind_profile.bend_stiffness,
            );
            let dist = if lod2_distance > 0.0 {
                lod2_distance
            } else {
                DEFAULT_LOD2_DISTANCE
            };
            (models.meshes.add(l2_mesh), dist)
        });

        let mut std_mat = p.material.clone();
        if matches!(std_mat.alpha_mode, AlphaMode::Mask(_) | AlphaMode::Blend) {
            let cutoff = if alpha_cutoff > 0.0 {
                alpha_cutoff
            } else if let AlphaMode::Mask(c) = std_mat.alpha_mode {
                c
            } else {
                0.42
            };
            std_mat.alpha_mode = AlphaMode::Mask(cutoff);
            std_mat.cull_mode = None;
            std_mat.double_sided = true;
        }
        std_mat.perceptual_roughness =
            (std_mat.perceptual_roughness.max(0.65) + shader_effect.roughness_bias)
                .clamp(0.08, 1.0);
        let mat = bark_materials.add(BarkMaterial {
            base: std_mat,
            extension: BarkWind { wind },
        });
        if let Some(reg) = reg_ref.as_deref_mut() {
            reg.register_bark(mat.id(), wind_profile, shader_effect, base_motion);
        }
        parts.push(TreePart {
            mesh: models.meshes.add(mesh),
            material: PartMaterial::Bark(mat),
            aabb,
            leaf_orders: None,
            bark_lod1,
            bark_lod2,
        });
    }
    (!parts.is_empty()).then_some(TreeVisual {
        parts,
        scale: 1.0,
        variation,
        is_override: true,
        suppressed: false,
    })
}

/// True when a global tree rule explicitly suppresses `base` (`variants.is_empty()` and no
/// custom `billboard_texture`), so distant tree LOD (`treelod.rs`) omits billboards for it.
pub fn is_tree_globally_suppressed(
    world: &crate::world::WorldData,
    base: u32,
    foliage: &FoliageBridge,
) -> bool {
    if !foliage.has_tree_rules() {
        return false;
    }
    let rec = tree_record(world.lo, world.schema, base);
    let bobj = base_object(world.lo, world.schema, base);
    let edid = bobj.as_ref().and_then(|b| b.edid.as_deref()).unwrap_or("");
    let model_path = rec
        .as_ref()
        .map(|r| r.model.as_str())
        .or_else(|| bobj.as_ref().and_then(|b| b.model.as_deref()))
        .unwrap_or("");
    foliage
        .resolve_tree(base, edid, model_path)
        .is_some_and(|ov| ov.spec.variants.is_empty() && ov.spec.billboard_texture.is_none())
}

#[allow(clippy::too_many_arguments)]
fn build_tree_override_from_resolved(
    world: &crate::world::WorldData,
    base: u32,
    mod_id: &str,
    spec: &TreeReplacementSpec,
    foliage: &FoliageBridge,
    bridge2a: Option<&Phase2aBridge>,
    models: &mut ModelCtx,
    bark_materials: &mut Assets<BarkMaterial>,
    registry: Option<&mut FoliageLiveMaterialRegistry>,
) -> Option<Vec<Arc<TreeVisual>>> {
    if spec.variants.is_empty() {
        return Some(vec![Arc::new(TreeVisual {
            parts: Vec::new(),
            scale: 1.0,
            variation: None,
            is_override: true,
            suppressed: true,
        })]);
    }
    let bridge2a = bridge2a?;
    let rec = tree_record(world.lo, world.schema, base);
    let bobj = base_object(world.lo, world.schema, base);
    let vanilla_height = tree_billboard(world.lo, world.schema, base)
        .map(|(sz, _)| sz[1])
        .filter(|h| h.is_finite() && *h > 10.0)
        .or_else(|| {
            bobj.as_ref()
                .and_then(|b| resolve_vanilla_height(b, models))
                .filter(|h| *h > 10.0)
        })
        .unwrap_or(680.0);

    let tau = std::f32::consts::TAU;
    let rock_speed = rec
        .as_ref()
        .and_then(|r| r.rock_speed)
        .map(|s| s.max(0.0) * tau / 4.0)
        .unwrap_or(tau / 4.0);
    let rustle_speed = rec
        .as_ref()
        .and_then(|r| r.rustle_speed)
        .map(|s| s.max(0.0) * tau)
        .unwrap_or(tau);

    let wind_profile = spec.wind.unwrap_or(WindProfileSpec {
        sway: spec.wind_sway,
        ..Default::default()
    });
    let shader_effect = spec
        .shader
        .unwrap_or_else(|| ShaderPreset::Realism.defaults());
    let tuning = foliage.tuning();

    let mut reg_ref = registry;
    let mut visuals = Vec::with_capacity(spec.variants.len());
    for (i, vpath) in spec.variants.iter().enumerate() {
        let lod1 = spec
            .lod1_variants
            .get(i)
            .or_else(|| spec.lod1_variants.first())
            .map(|s| s.as_str());
        let lod2 = spec
            .lod2_variants
            .get(i)
            .or_else(|| spec.lod2_variants.first())
            .map(|s| s.as_str());
        if let Some(vis) = load_tree_variant_visual(
            bridge2a,
            mod_id,
            vpath,
            lod1,
            spec.lod1_distance,
            lod2,
            spec.lod2_distance,
            vanilla_height,
            spec.fit_to_vanilla_height,
            spec.scale,
            spec.z_offset,
            wind_profile,
            shader_effect,
            &tuning,
            spec.variation,
            spec.alpha_cutoff,
            rock_speed,
            rustle_speed,
            models,
            bark_materials,
            reg_ref.as_deref_mut(),
        ) {
            visuals.push(Arc::new(vis));
        }
    }
    (!visuals.is_empty()).then_some(visuals)
}

/// Attempt to build one or more codemod-overridden `TreeVisual` variants for a `TREE` FormID
/// using active global tree replacement rules.
pub fn build_tree_override(
    world: &crate::world::WorldData,
    base: u32,
    foliage: Option<&FoliageBridge>,
    bridge2a: Option<&Phase2aBridge>,
    models: &mut ModelCtx,
    bark_materials: &mut Assets<BarkMaterial>,
    registry: Option<&mut FoliageLiveMaterialRegistry>,
) -> Option<Vec<Arc<TreeVisual>>> {
    let foliage = foliage?;
    if !foliage.has_tree_rules() {
        return None;
    }
    let rec = tree_record(world.lo, world.schema, base);
    let bobj = base_object(world.lo, world.schema, base);
    let edid = bobj.as_ref().and_then(|b| b.edid.as_deref()).unwrap_or("");
    let model_path = rec
        .as_ref()
        .map(|r| r.model.as_str())
        .or_else(|| bobj.as_ref().and_then(|b| b.model.as_deref()))
        .unwrap_or("");

    let ov = foliage.resolve_tree(base, edid, model_path)?;
    build_tree_override_from_resolved(
        world,
        base,
        &ov.mod_id,
        &ov.spec,
        foliage,
        bridge2a,
        models,
        bark_materials,
        registry,
    )
}

/// Generate RGBA8 mip chain with alpha-coverage preservation so distant tree billboards
/// and impostor atlases stay full-bodied instead of vanishing at far mip levels.
fn build_billboard_mipmapped_image(width: u32, height: u32, mut rgba: Vec<u8>) -> Image {
    let mut data = Vec::with_capacity((width * height * 6) as usize);
    data.extend_from_slice(&rgba);
    let mut w = width;
    let mut h = height;
    let mut mips = 1u32;
    while w > 1 || h > 1 {
        let nw = (w / 2).max(1);
        let nh = (h / 2).max(1);
        let mut next = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let mut r = 0.0f32;
                let mut g = 0.0f32;
                let mut b = 0.0f32;
                let mut a_sum = 0.0f32;
                let mut a_max = 0.0f32;
                let mut w_sum = 0.0f32;
                for dy in 0..2 {
                    let sy = (y * 2 + dy).min(h - 1);
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(w - 1);
                        let i = ((sy * w + sx) * 4) as usize;
                        let a = rgba[i + 3] as f32 / 255.0;
                        a_sum += a;
                        if a > a_max {
                            a_max = a;
                        }
                        if a > 0.02 {
                            r += rgba[i] as f32 * a;
                            g += rgba[i + 1] as f32 * a;
                            b += rgba[i + 2] as f32 * a;
                            w_sum += a;
                        }
                    }
                }
                let o = ((y * nw + x) * 4) as usize;
                if w_sum > 1e-4 {
                    next[o] = (r / w_sum).clamp(0.0, 255.0) as u8;
                    next[o + 1] = (g / w_sum).clamp(0.0, 255.0) as u8;
                    next[o + 2] = (b / w_sum).clamp(0.0, 255.0) as u8;
                }
                let a_out = (a_sum * 0.25 * 0.65 + a_max * 0.35).clamp(0.0, 1.0);
                next[o + 3] = (a_out * 255.0) as u8;
            }
        }
        data.extend_from_slice(&next);
        rgba = next;
        w = nw;
        h = nh;
        mips += 1;
    }

    let mut img = Image::new_uninit(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.data = Some(data);
    img.texture_descriptor.mip_level_count = mips;
    img.sampler = GltfSamplerKey {
        wrap_u: 33071,
        wrap_v: 33071,
        ..GltfSamplerKey::default()
    }
    .to_image_sampler();
    img
}

/// Attempt to build a codemod-overridden distant tree LOD billboard / impostor atlas material.
#[allow(clippy::too_many_arguments)]
pub fn build_billboard_override(
    world: &crate::world::WorldData,
    base: u32,
    vanilla_size: [f32; 2],
    foliage: Option<&FoliageBridge>,
    bridge2a: Option<&Phase2aBridge>,
    images: &mut Assets<Image>,
    materials: &mut Assets<BillboardMaterial>,
    registry: Option<&mut FoliageLiveMaterialRegistry>,
) -> Option<(Handle<BillboardMaterial>, [f32; 2])> {
    let (foliage, bridge2a) = (foliage?, bridge2a?);
    if !foliage.has_tree_lod_rules() {
        return None;
    }
    let bobj = base_object(world.lo, world.schema, base);
    let rec = tree_record(world.lo, world.schema, base);
    let edid = bobj.as_ref().and_then(|b| b.edid.as_deref()).unwrap_or("");
    let model_path = rec
        .as_ref()
        .map(|r| r.model.as_str())
        .or_else(|| bobj.as_ref().and_then(|b| b.model.as_deref()))
        .unwrap_or("");

    let ov = foliage.resolve_tree_lod(base, edid, model_path)?;
    if ov.billboard_texture.is_empty() {
        return None;
    }
    let bytes = match bridge2a.read_mod_asset(
        &ov.mod_id,
        &ov.billboard_texture,
        &[".png"],
        16 * 1024 * 1024,
    ) {
        Ok(b) => b,
        Err(err) => {
            warn!(
                "codemod foliage[{}]: billboard `{}` read failed: {err}",
                ov.mod_id, ov.billboard_texture
            );
            return None;
        }
    };
    let decoded = match decode_bounded_png_rgba(&bytes, 2048) {
        Ok(decoded) => decoded,
        Err(err) => {
            warn!(
                "codemod foliage[{}]: billboard `{}` PNG decode failed: {err}",
                ov.mod_id, ov.billboard_texture
            );
            return None;
        }
    };
    let img_handle = images.add(build_billboard_mipmapped_image(
        decoded.width,
        decoded.height,
        decoded.rgba,
    ));
    let impostor = ov.impostor.unwrap_or_default();
    let shader = ov
        .shader
        .unwrap_or_else(|| ShaderPreset::Realism.defaults());
    let tuning = foliage.tuning();
    let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(shader, &tuning, Some(impostor), 0.0, 0.0);

    let size = ov
        .billboard_size
        .map(|(bw, bh)| [bw, bh])
        .unwrap_or(vanilla_size);
    let cutoff = if impostor.cutoff > 0.0 && ov.impostor.is_some() {
        impostor.cutoff
    } else if ov.alpha_cutoff > 0.0 {
        ov.alpha_cutoff
    } else {
        0.42
    };
    let mat = materials.add(BillboardMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(img_handle),
            alpha_mode: AlphaMode::Mask(cutoff),
            double_sided: true,
            cull_mode: None,
            perceptual_roughness: 0.92,
            reflectance: 0.12,
            ..default()
        },
        extension: TreeBillboards {
            wind: WindParams {
                foliage_fx_0: fx0,
                foliage_fx_1: fx1,
                foliage_fx_2: fx2,
                foliage_fx_3: fx3,
                foliage_emissive: em,
                ..default()
            },
        },
    });
    if let Some(reg) = registry {
        reg.register_billboard(mat.id(), shader, impostor);
    }
    Some((mat, size))
}

/// Decoded game-space shape ready for `grass.rs` to upload into its GPU-instanced or merged pool.
pub struct GrassOverrideShape {
    pub positions: Vec<Vec3>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub image: Option<Handle<Image>>,
    pub cutoff: Option<f32>,
}

/// Attempt to decode a codemod `.glb`/`.gltf` grass replacement for a `GRAS` record.
pub fn build_grass_override(
    g: &fnv_world::grass::Grass,
    foliage: Option<&FoliageBridge>,
    bridge2a: Option<&Phase2aBridge>,
    models: &mut ModelCtx,
) -> Option<Vec<GrassOverrideShape>> {
    let (foliage, bridge2a) = (foliage?, bridge2a?);
    if !foliage.has_grass_rules() {
        return None;
    }
    let edid = g.edid.as_deref().unwrap_or("");
    let model_path = g.model.as_deref().unwrap_or("");
    let ov = foliage.resolve_grass(g.form_id, edid, model_path)?;

    let budget = CodeModAssetBudget::high();
    let parsed = match load_mod_gltf(budget, bridge2a, &ov.mod_id, &ov.spec.mesh_asset, None) {
        Ok(p) => p,
        Err(err) => {
            warn!(
                "codemod foliage[{}]: grass `{}` load failed: {err}",
                ov.mod_id, ov.spec.mesh_asset
            );
            return None;
        }
    };
    let mut uploaded = BTreeMap::new();
    for (key, mut img) in parsed.images {
        img.sampler = GltfSamplerKey {
            wrap_u: 33071,
            wrap_v: 33071,
            ..GltfSamplerKey::default()
        }
        .to_image_sampler();
        uploaded.insert(key, models.images.add(img));
    }
    let mut prims = Vec::new();
    for root in &parsed.roots {
        collect_node_prims(root, Mat4::IDENTITY, &uploaded, &mut prims);
    }
    if prims.is_empty() {
        return None;
    }
    let (min_z, max_z) = measure_z_bounds(&prims);
    let raw_h = (max_z - min_z).max(1e-3);
    let height_mult = foliage.tuning().grass_height_mult.clamp(0.1, 4.0);
    let target_h = 38.0 * height_mult;
    let uniform_scale = if ov.spec.fit_to_vanilla_height {
        (target_h / raw_h) * ov.spec.scale
    } else {
        ov.spec.scale * height_mult
    };
    let final_h = (raw_h * uniform_scale).max(6.0);

    let mut out = Vec::with_capacity(prims.len());
    for p in prims {
        let positions: Vec<Vec3> = p
            .positions
            .iter()
            .map(|v| {
                Vec3::new(
                    v[0] * uniform_scale,
                    v[1] * uniform_scale,
                    (v[2] - min_z) * uniform_scale + ov.spec.z_offset,
                )
            })
            .collect();
        let colors: Vec<[f32; 4]> = positions
            .iter()
            .enumerate()
            .map(|(i, pt)| {
                let rgb = p
                    .colors
                    .as_ref()
                    .and_then(|c| c.get(i))
                    .map(|c| [c[0], c[1], c[2]])
                    .unwrap_or([1.0, 1.0, 1.0]);
                let frac = (pt.z / final_h).clamp(0.0, 1.0);
                let sway = (frac.powf(1.25) * ov.spec.sway_scale).clamp(0.0, 1.0);
                [rgb[0], rgb[1], rgb[2], sway]
            })
            .collect();
        let cutoff = if ov.spec.alpha_cutoff > 0.0 {
            Some(ov.spec.alpha_cutoff)
        } else if let AlphaMode::Mask(c) = p.material.alpha_mode {
            Some(c)
        } else {
            Some(0.45)
        };
        out.push(GrassOverrideShape {
            positions,
            uvs: p.uvs,
            colors,
            indices: p.indices,
            image: p.material.base_color_texture,
            cutoff,
        });
    }
    (!out.is_empty()).then_some(out)
}

#[derive(Clone)]
struct FloraPart {
    mesh: Handle<Mesh>,
    lod1: Option<(Handle<Mesh>, f32)>,
    lod2: Option<(Handle<Mesh>, f32)>,
    material: Handle<BarkMaterial>,
    aabb: Aabb,
}

pub struct FloraVisualSet {
    variants: Vec<Vec<FloraPart>>,
    /// True when a codemod explicitly suppressed this flora/static-foliage record
    /// (registered replacement with empty `variants`), skipping vanilla geometry.
    suppressed: bool,
}

/// Cached decoded flora/shrub `.glb` overrides keyed by base `FLOR`/`STAT` FormID.
#[derive(Resource, Default)]
pub struct FloraOverrideCache {
    pub global: HashMap<u32, Option<Arc<FloraVisualSet>>>,
}

impl FloraOverrideCache {
    pub fn clear(&mut self) {
        self.global.clear();
    }

    pub fn remove_matching(
        &mut self,
        world: Option<&crate::world::WorldData>,
        targets: &[FoliageTarget],
    ) {
        if targets.is_empty() || targets.iter().any(|t| matches!(t, FoliageTarget::All)) {
            self.clear();
            return;
        }
        let Some(world) = world else {
            self.clear();
            return;
        };
        self.global.retain(|&form_id, _| {
            let Some(b) = base_object(world.lo, world.schema, form_id) else {
                return false;
            };
            let edid = b.edid.as_deref().unwrap_or("");
            let model_path = b.model.as_deref().unwrap_or("");
            !targets
                .iter()
                .any(|t| t.matches(form_id, edid, model_path))
        });
    }
}

/// Whether a placed base record signature is eligible for generic
/// `FoliageKind::StaticFoliage` codemod replacement (covers static/movable trees,
/// shrubs, cacti, and harvestable activators across supported games and custom plugins).
#[inline]
pub fn is_static_foliage_sig(sig: &[u8; 4]) -> bool {
    matches!(sig, b"STAT" | b"ACTI" | b"MSTT")
}

/// Resolve a placed foliage record's vanilla height in game units from its ESM `OBND`
/// bounds first, falling back to the loaded NIF model's actual Z bounds when `OBND` is
/// absent or zeroed (`(0,0,0,0,0,0)`).
fn resolve_vanilla_height(base: &BaseObject, models: &mut ModelCtx) -> Option<f32> {
    if let Some(h) = base
        .bounds
        .map(|(lo, hi)| (hi[2] - lo[2]).abs())
        .filter(|h| h.is_finite() && *h > 6.0)
    {
        return Some(h);
    }
    let path = base.world_model_path()?;
    let model = models.model(&path)?;
    model
        .bounds
        .map(|(lo, hi)| (hi.z - lo.z).abs())
        .filter(|h| h.is_finite() && *h > 6.0)
}

/// Compute the uniform scale for a flora/static-foliage replacement mesh of height `raw_h`.
/// When `fit_to_vanilla_height` is requested and vanilla height is unknown (both `OBND` and
/// NIF bounds missing/zero), preserves the asset's natural metre-to-game-unit scale (`70.0`
/// game units/m for metre-authored glTF assets) instead of collapsing to a stub height.
fn compute_flora_scale(
    raw_h: f32,
    vanilla_h: Option<f32>,
    fit_to_vanilla_height: bool,
    scale: f32,
) -> f32 {
    let raw_h = raw_h.max(1e-3);
    if fit_to_vanilla_height {
        if let Some(vh) = vanilla_h.filter(|h| h.is_finite() && *h > 6.0) {
            (vh / raw_h) * scale
        } else {
            let unit_scale = if raw_h < 40.0 { 70.0 } else { 1.0 };
            unit_scale * scale
        }
    } else {
        scale
    }
}

/// Attempt to spawn a codemod-overridden `FLOR`, `STAT`, `ACTI`, or `MSTT`
/// foliage replacement at `rt` using active global rules.
#[allow(clippy::too_many_arguments)]
pub fn try_spawn_flora_override(
    commands: &mut Commands,
    parent: Entity,
    ref_id: u32,
    base: &BaseObject,
    rt: Mat4,
    extra: impl Bundle + Clone,
    foliage: Option<&FoliageBridge>,
    bridge2a: Option<&Phase2aBridge>,
    cache: &mut FloraOverrideCache,
    models: &mut ModelCtx,
    bark_materials: &mut Assets<BarkMaterial>,
    registry: Option<&mut FoliageLiveMaterialRegistry>,
) -> bool {
    let Some(foliage) = foliage else {
        return false;
    };
    if !foliage.has_flora_rules() {
        return false;
    }
    if !(&base.sig == b"FLOR" || is_static_foliage_sig(&base.sig)) {
        return false;
    }
    let set = if let Some(cached) = cache.global.get(&base.form_id) {
        cached.clone()
    } else {
        let built =
            build_flora_override(base, foliage, bridge2a, models, bark_materials, registry)
                .map(Arc::new);
        cache.global.insert(base.form_id, built.clone());
        built
    };
    spawn_flora_visual_set(commands, parent, ref_id, set.as_deref(), rt, extra)
}

fn spawn_flora_visual_set(
    commands: &mut Commands,
    parent: Entity,
    ref_id: u32,
    set: Option<&FloraVisualSet>,
    rt: Mat4,
    extra: impl Bundle + Clone,
) -> bool {
    let Some(set) = set else {
        return false;
    };
    if set.suppressed {
        return true;
    }
    if set.variants.is_empty() {
        return false;
    }
    let variant = &set.variants[variant_index(ref_id, set.variants.len())];
    let transform = Transform::from_matrix(rt);
    for part in variant {
        let mut child = commands.entity(parent);
        if part.lod1.is_some() || part.lod2.is_some() {
            child.with_child((
                Mesh3d(part.mesh.clone()),
                MeshMaterial3d(part.material.clone()),
                transform,
                part.aabb,
                NoAutoAabb,
                FoliageLodChain {
                    lod0: part.mesh.clone(),
                    lod1: part.lod1.clone(),
                    lod2: part.lod2.clone(),
                    current_lod: 0,
                },
                extra.clone(),
            ));
        } else {
            child.with_child((
                Mesh3d(part.mesh.clone()),
                MeshMaterial3d(part.material.clone()),
                transform,
                part.aabb,
                NoAutoAabb,
                extra.clone(),
            ));
        }
    }
    true
}

fn build_flora_override(
    base: &BaseObject,
    foliage: &FoliageBridge,
    bridge2a: Option<&Phase2aBridge>,
    models: &mut ModelCtx,
    bark_materials: &mut Assets<BarkMaterial>,
    registry: Option<&mut FoliageLiveMaterialRegistry>,
) -> Option<FloraVisualSet> {
    let edid = base.edid.as_deref().unwrap_or("");
    let model_path = base.model.as_deref().unwrap_or("");
    let allow_wildcard = &base.sig == b"FLOR";
    let ov = foliage.resolve_flora_with_wildcard(base.form_id, edid, model_path, allow_wildcard)?;
    build_flora_override_from_spec(
        base,
        &ov.mod_id,
        &ov.spec,
        foliage,
        bridge2a,
        models,
        bark_materials,
        registry,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_flora_override_from_spec(
    base: &BaseObject,
    mod_id: &str,
    spec: &FloraReplacementSpec,
    foliage: &FoliageBridge,
    bridge2a: Option<&Phase2aBridge>,
    models: &mut ModelCtx,
    bark_materials: &mut Assets<BarkMaterial>,
    registry: Option<&mut FoliageLiveMaterialRegistry>,
) -> Option<FloraVisualSet> {
    if spec.variants.is_empty() {
        return Some(FloraVisualSet {
            variants: Vec::new(),
            suppressed: true,
        });
    }
    let bridge2a = bridge2a?;
    let vanilla_h = resolve_vanilla_height(base, models);
    let budget = CodeModAssetBudget::high();
    let wind_profile = spec.wind.unwrap_or(WindProfileSpec {
        sway: spec.wind_sway,
        ..Default::default()
    });
    let shader = spec
        .shader
        .unwrap_or_else(|| ShaderPreset::Realism.defaults());
    let tuning = foliage.tuning();

    let pkg_root = bridge2a
        .package_roots()
        .into_iter()
        .find(|(id, _)| id == mod_id)
        .map(|(_, p)| p);
    let mut reg_ref = registry;
    let mut variants = Vec::with_capacity(spec.variants.len());
    for vpath in &spec.variants {
        let Ok(parsed) = load_mod_gltf(budget, bridge2a, mod_id, vpath, None) else {
            continue;
        };
        let mut uploaded = BTreeMap::new();
        for (key, img) in parsed.images {
            uploaded.insert(key, models.images.add(img));
        }
        let mut prims = Vec::new();
        for root in &parsed.roots {
            collect_node_prims(root, Mat4::IDENTITY, &uploaded, &mut prims);
        }
        if prims.is_empty() {
            continue;
        }
        let (min_z, max_z) = measure_z_bounds(&prims);
        let raw_h = (max_z - min_z).max(1e-3);
        let uniform_scale =
            compute_flora_scale(raw_h, vanilla_h, spec.fit_to_vanilla_height, spec.scale);
        let final_h = (raw_h * uniform_scale).max(4.0);

        // Auto-pair sibling `<stem>_lod1.glb` / `<stem>_lod2.glb` meshes when present
        // in the codemod package so StaticFoliage (`STAT`/`ACTI`) trees get smooth 3-tier
        // `FoliageLodChain` switching driven by camera distance and `lod_distance_mult`.
        let stem = vpath
            .strip_suffix(".glb")
            .or_else(|| vpath.strip_suffix(".GLB"));
        let load_sibling_lod = |suffix: &str| -> Vec<ExtractedPrim> {
            let Some(st) = stem else {
                return Vec::new();
            };
            let cand = format!("{st}{suffix}");
            let exists = pkg_root
                .as_ref()
                .is_some_and(|root| root.join(&cand).is_file());
            if !exists {
                return Vec::new();
            }
            let Ok(parsed_lod) = load_mod_gltf(budget, bridge2a, mod_id, &cand, None) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            let empty_imgs = BTreeMap::new();
            for root in &parsed_lod.roots {
                collect_node_prims(root, Mat4::IDENTITY, &empty_imgs, &mut out);
            }
            out
        };
        let lod1_prims = load_sibling_lod("_lod1.glb");
        let lod2_prims = load_sibling_lod("_lod2.glb");
        let (l1_min_z, _) = if !lod1_prims.is_empty() {
            measure_z_bounds(&lod1_prims)
        } else {
            (min_z, max_z)
        };
        let (l2_min_z, _) = if !lod2_prims.is_empty() {
            measure_z_bounds(&lod2_prims)
        } else {
            (min_z, max_z)
        };
        let lod1_dist = if final_h >= 240.0 { 4400.0 } else { 2400.0 };
        let lod2_dist = if final_h >= 240.0 { 9200.0 } else { 5400.0 };

        let tau = std::f32::consts::TAU;
        let base_motion = Vec4::new(
            0.18 * wind_profile.sway.max(0.0),
            tau * 0.45 * wind_profile.rock_speed.max(0.05),
            tau * 0.8 * wind_profile.rustle_speed.max(0.05),
            final_h,
        );
        let (fx0, fx1, fx2, fx3, em) =
            pack_foliage_fx(shader, &tuning, None, wind_profile.gust_strength, 0.0);
        let wind = WindParams {
            wind: Vec4::ZERO,
            motion: Vec4::new(
                base_motion.x,
                base_motion.y * tuning.wind_speed_mult.clamp(0.0, 5.0),
                base_motion.z * tuning.wind_speed_mult.clamp(0.0, 5.0),
                base_motion.w,
            ),
            foliage_fx_0: fx0,
            foliage_fx_1: fx1,
            foliage_fx_2: fx2,
            foliage_fx_3: fx3,
            foliage_emissive: em,
            ..default()
        };
        let mut parts = Vec::with_capacity(prims.len());
        for (idx, p) in prims.iter().enumerate() {
            let (mesh, aabb) = build_bark_mesh_from_prim(
                p,
                min_z,
                uniform_scale,
                spec.z_offset,
                final_h,
                wind_profile.sway,
                wind_profile.bend_stiffness,
            );
            let lod1 = lod1_prims.get(idx).map(|lp| {
                let (m1, _) = build_bark_mesh_from_prim(
                    lp,
                    l1_min_z,
                    uniform_scale,
                    spec.z_offset,
                    final_h,
                    wind_profile.sway,
                    wind_profile.bend_stiffness,
                );
                (models.meshes.add(m1), lod1_dist)
            });
            let lod2 = lod2_prims.get(idx).map(|lp| {
                let (m2, _) = build_bark_mesh_from_prim(
                    lp,
                    l2_min_z,
                    uniform_scale,
                    spec.z_offset,
                    final_h,
                    wind_profile.sway,
                    wind_profile.bend_stiffness,
                );
                (models.meshes.add(m2), lod2_dist)
            });
            let mut std_mat = p.material.clone();
            if matches!(std_mat.alpha_mode, AlphaMode::Mask(_) | AlphaMode::Blend) {
                let cutoff = if spec.alpha_cutoff > 0.0 {
                    spec.alpha_cutoff
                } else if let AlphaMode::Mask(c) = std_mat.alpha_mode {
                    c
                } else {
                    0.42
                };
                std_mat.alpha_mode = AlphaMode::Mask(cutoff);
                std_mat.cull_mode = None;
                std_mat.double_sided = true;
            }
            std_mat.perceptual_roughness =
                (std_mat.perceptual_roughness.max(0.55) + shader.roughness_bias).clamp(0.08, 1.0);
            let mat = bark_materials.add(BarkMaterial {
                base: std_mat,
                extension: BarkWind { wind },
            });
            if let Some(reg) = reg_ref.as_deref_mut() {
                reg.register_bark(mat.id(), wind_profile, shader, base_motion);
            }
            parts.push(FloraPart {
                mesh: models.meshes.add(mesh),
                lod1,
                lod2,
                material: mat,
                aabb,
            });
        }
        if !parts.is_empty() {
            variants.push(parts);
        }
    }
    (!variants.is_empty()).then_some(FloraVisualSet {
        variants,
        suppressed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gltf_to_game_conversion_preserves_right_handedness_and_up() {
        let up = gltf_to_game_vec3([0.0, 1.0, 0.0]);
        assert_eq!(up, Vec3::Z);
        let right = gltf_to_game_vec3([1.0, 0.0, 0.0]);
        let fwd = gltf_to_game_vec3([0.0, 0.0, 1.0]);
        // Pure +90 deg X rotation (det = +1): right x up == +fwd.
        assert!((right.cross(up).dot(fwd) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn variant_index_is_deterministic_and_in_bounds() {
        for count in [1, 2, 3, 7] {
            for rid in [0, 1, 42, 0x0002_ABCD, u32::MAX] {
                let idx = variant_index(rid, count);
                assert!(idx < count);
                assert_eq!(idx, variant_index(rid, count));
            }
        }
    }

    #[test]
    fn compute_flora_scale_preserves_natural_height_when_obnd_missing() {
        let fitted = compute_flora_scale(8.0, Some(560.0), true, 1.0);
        assert!((fitted - 70.0).abs() < 1e-4);

        let natural_m = compute_flora_scale(8.0, None, true, 1.0);
        assert!((natural_m - 70.0).abs() < 1e-4);
        assert!((natural_m * 8.0 - 560.0).abs() < 1e-3);

        let zero_obnd = compute_flora_scale(8.0, Some(0.0), true, 1.2);
        assert!((zero_obnd - 84.0).abs() < 1e-4);

        let game_units = compute_flora_scale(400.0, None, true, 1.5);
        assert!((game_units - 1.5).abs() < 1e-4);

        assert!((compute_flora_scale(8.0, Some(560.0), false, 2.0) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn calendar_to_climate_date_reads_real_game_calendar() {
        use fnv_sim::clock::Calendar;

        // Fallout: New Vegas start date: October 18, 2281 at 12:00 (month 9 = October).
        let fnv_start = Calendar {
            year: 2281.0,
            month: 9.0,
            day: 18.0,
            hour: 12.0,
            days_passed: 5.0,
        };
        let (y, m, d, h, doy) = calendar_to_climate_date(&fnv_start);
        assert_eq!((y, m, d), (2281, 10, 18));
        assert!((h - 12.0).abs() < 1e-4);
        // Jan(31)+Feb(28)+Mar(31)+Apr(30)+May(31)+Jun(30)+Jul(31)+Aug(31)+Sep(30) = 273; +17 +0.5 = 290.5
        assert!((doy - 290.5).abs() < 1e-4, "doy={doy}");

        // Jan 1 00:00 -> day_of_year 0.0; Dec 31 12:00 -> day_of_year 364.5.
        let jan1 = Calendar {
            year: 2282.0,
            month: 0.0,
            day: 1.0,
            hour: 0.0,
            days_passed: 80.0,
        };
        assert_eq!(calendar_to_climate_date(&jan1), (2282, 1, 1, 0.0, 0.0));

        let dec31 = Calendar {
            year: 2282.0,
            month: 11.0,
            day: 31.0,
            hour: 12.0,
            days_passed: 444.5,
        };
        let (y2, m2, d2, h2, doy2) = calendar_to_climate_date(&dec31);
        assert_eq!((y2, m2, d2), (2282, 12, 31));
        assert!((h2 - 12.0).abs() < 1e-4);
        assert!((doy2 - 364.5).abs() < 1e-4, "doy2={doy2}");
    }

    #[test]
    fn publish_foliage_climate_propagates_sim_calendar_globals() {
        use fnv_sim::{FormStore, RefTable, SimConfig};
        use nvf_play::script_draw::tests::{play_over, record, sub, top};
        use nvf_play::sim::SimState;

        let glob = |id: u32, edid: &[u8], val: f32| {
            record(
                b"GLOB",
                0,
                id,
                &[
                    sub(b"EDID", [edid, b"\0"].concat()),
                    sub(b"FNAM", b"f".to_vec()),
                    sub(b"FLTV", val.to_le_bytes().to_vec()),
                ],
            )
        };
        let play = play_over(&[top(
            b"GLOB",
            &[
                glob(0x35, b"GameYear", 2281.0),
                glob(0x36, b"GameMonth", 9.0),
                glob(0x37, b"GameDay", 19.0),
                glob(0x38, b"GameHour", 15.5),
                glob(0x39, b"GameDaysPassed", 6.0),
            ]
            .concat(),
        )]);
        let (lo, schema) = (play.0.lo, play.0.schema);
        let forms: &'static FormStore = Box::leak(Box::new(FormStore::build(lo, schema)));
        let refs: &'static RefTable = Box::leak(Box::new(RefTable::build(lo, schema)));
        let sim = SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, SimConfig::default()),
        };

        let bridge = FoliageBridge::new();
        let mut app = App::new();
        let mut time = Time::<()>::default();
        time.advance_by(std::time::Duration::from_millis(500));
        app.insert_resource(time)
            .insert_resource(bridge.clone())
            .insert_resource(sim)
            .add_systems(Update, publish_foliage_climate);
        app.update();

        let climate = bridge.climate_state();
        assert_eq!(climate.game_year, 2281);
        assert_eq!(climate.game_month, 10);
        assert_eq!(climate.game_day, 19);
        assert!((climate.game_hour - 15.5).abs() < 1e-4);
        assert!((climate.day_of_year - (273.0 + 18.0 + 15.5 / 24.0)).abs() < 1e-3);
    }

    #[test]
    fn sync_foliage_dirty_coalesces_and_reloads_only_affected_categories_and_cells() {
        use crate::outfits::tests::empty_world_data;
        use fnv_codemod::foliage::{
            FoliageCommand, FoliageHost, GrassReplacementSpec, TreeLodReplacementSpec,
            TreeReplacementSpec,
        };
        use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
        use fnv_codemod::owned_handles::HandleToken;
        use nvf_play::script_draw::tests::{play_over, record, sub, top};

        const TREE_A: u32 = 0x101;
        const TREE_B: u32 = 0x102;
        const CELL_A: u32 = 0x201;
        const CELL_B: u32 = 0x202;
        const REF_A: u32 = 0x301;
        const REF_B: u32 = 0x302;
        const WS: u32 = 0x400;

        let group = |label: [u8; 4], kind: i32, body: &[u8]| {
            [
                &b"GRUP"[..],
                &((24 + body.len()) as u32).to_le_bytes(),
                &label,
                &kind.to_le_bytes(),
                &[0; 8],
                body,
            ]
            .concat()
        };
        let tree_rec = |id: u32, edid: &[u8]| {
            record(
                b"TREE",
                0,
                id,
                &[
                    sub(b"EDID", [edid, b"\0"].concat()),
                    sub(b"MODL", b"trees\\sample.nif\0".to_vec()),
                ],
            )
        };
        let ext_cell = |cid: u32, gx: i32, gy: i32, rid: u32, base: u32| {
            let xclc = [gx.to_le_bytes(), gy.to_le_bytes(), 0u32.to_le_bytes()].concat();
            let cell = record(
                b"CELL",
                0,
                cid,
                &[
                    sub(b"EDID", format!("TestCell_{gx}_{gy}\0").into_bytes()),
                    sub(b"XCLC", xclc),
                ],
            );
            let refr = record(
                b"REFR",
                0,
                rid,
                &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])],
            );
            let label = cid.to_le_bytes();
            let refs = group(label, 6, &group(label, 9, &refr));
            [cell, refs].concat()
        };
        let ws_rec = record(b"WRLD", 0, WS, &[sub(b"EDID", b"TestWorld\0".to_vec())]);
        let cells = [
            ext_cell(CELL_A, 0, 0, REF_A, TREE_A),
            ext_cell(CELL_B, 1, 0, REF_B, TREE_B),
        ]
        .concat();
        let ws_children = group(WS.to_le_bytes(), 1, &group([0; 4], 4, &group([0; 4], 5, &cells)));
        let play = play_over(&[
            top(b"TREE", &[tree_rec(TREE_A, b"PineA"), tree_rec(TREE_B, b"OakB")].concat()),
            top(b"WRLD", &[ws_rec, ws_children].concat()),
        ]);
        let (lo, schema) = (play.0.lo, play.0.schema);
        let index: &'static fnv_world::WorldIndex =
            Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));

        let bridge = FoliageBridge::new();
        populate_catalog(lo, schema, &bridge);
        let owner = OwnerScope::new(
            SessionEpoch::FIRST,
            "mod-scoped",
            InstanceGeneration(0),
            TierKind::Gameplay,
        );

        let mut app = App::new();
        let mut streamer = crate::distant_objects::tests::test_streamer();
        let e_cell_a = app.world_mut().spawn_empty().id();
        let e_cell_b = app.world_mut().spawn_empty().id();
        streamer.loaded.insert((0, 0), e_cell_a);
        streamer.loaded.insert((1, 0), e_cell_b);

        let mut tree_cache = TreeCache::default();
        tree_cache.insert_test_missing(TREE_A);
        let mut flora_cache = FloraOverrideCache::default();
        flora_cache.global.insert(0x999, None);

        app.insert_resource(crate::world::WorldData {
            lo,
            schema,
            index,
            world: WS,
            ..empty_world_data()
        })
        .insert_resource(bridge.clone())
        .insert_resource(streamer)
        .insert_resource(tree_cache)
        .insert_resource(flora_cache)
        .init_resource::<FoliageLiveMaterialRegistry>()
        .add_systems(PreUpdate, sync_foliage_dirty);

        // 1. Tree-LOD-only rule must reload ZERO loaded cells and keep tree/flora caches intact.
        bridge
            .execute(FoliageCommand::ReplaceTreeLod {
                owner: owner.clone(),
                token: HandleToken::new(1).unwrap(),
                target: FoliageTarget::FormId(TREE_A),
                spec: TreeLodReplacementSpec {
                    billboard_texture: "assets/trees/a.png".into(),
                    billboard_size: None,
                    impostor: None,
                    shader: None,
                    alpha_cutoff: 0.42,
                    priority: 0,
                },
            })
            .unwrap();
        app.update();
        assert!(app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(0, 0)));
        assert!(app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(1, 0)));
        assert!(app.world().resource::<TreeCache>().built(TREE_A));
        assert!(app.world().resource::<FloraOverrideCache>().global.contains_key(&0x999));

        // 2. Two back-to-back TREE_A rules coalesce into one tick and reload ONLY cell (0, 0),
        // leaving untouched cell (1, 0) (which holds TREE_B) and flora_cache intact.
        let mk_tree = |path: &str| TreeReplacementSpec {
            variants: vec![path.into()],
            lod1_variants: vec![],
            lod1_distance: 3000.0,
            lod2_variants: vec![],
            lod2_distance: 6000.0,
            scale: 1.0,
            z_offset: 0.0,
            fit_to_vanilla_height: true,
            wind_sway: 1.0,
            wind: None,
            variation: None,
            shader: None,
            alpha_cutoff: 0.42,
            billboard_texture: None,
            billboard_size: None,
            impostor: None,
            priority: 0,
        };
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(2).unwrap(),
                target: FoliageTarget::FormId(TREE_A),
                spec: mk_tree("assets/trees/a1.glb"),
            })
            .unwrap();
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(3).unwrap(),
                target: FoliageTarget::EditorId("PineA".into()),
                spec: mk_tree("assets/trees/a2.glb"),
            })
            .unwrap();
        app.update();
        assert!(!bridge.has_pending_dirty());
        assert!(
            !app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(0, 0)),
            "cell (0, 0) containing TREE_A is reloaded"
        );
        assert!(
            app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(1, 0)),
            "untouched cell (1, 0) containing only TREE_B must NOT be blanked/reloaded"
        );
        assert!(
            app.world().resource::<FloraOverrideCache>().global.contains_key(&0x999),
            "tree rule change must not clear unrelated flora cache"
        );

        // 3. Grass-only rule does NOT clear tree_cache or flora_cache.
        app.world_mut()
            .resource_mut::<TreeCache>()
            .insert_test_missing(TREE_B);
        bridge
            .execute(FoliageCommand::ReplaceGrass {
                owner,
                token: HandleToken::new(4).unwrap(),
                target: FoliageTarget::All,
                spec: GrassReplacementSpec {
                    mesh_asset: "assets/grass/tuft.glb".into(),
                    scale: 1.0,
                    z_offset: 0.0,
                    fit_to_vanilla_height: true,
                    sway_scale: 1.0,
                    alpha_cutoff: 0.45,
                    priority: 0,
                },
            })
            .unwrap();
        app.update();
        assert!(app.world().resource::<TreeCache>().built(TREE_B));
        assert!(app.world().resource::<FloraOverrideCache>().global.contains_key(&0x999));
    }

    #[test]
    fn pack_foliage_fx_and_wind_params_default_is_exact_shader_noop() {
        let mut def = WindParams::default();
        assert_eq!(def.foliage_fx_0, Vec4::ZERO);
        assert_eq!(def.foliage_fx_1, Vec4::ZERO);
        assert_eq!(def.foliage_fx_2, Vec4::ZERO);
        assert_eq!(def.foliage_fx_3, Vec4::ZERO);
        assert_eq!(def.foliage_emissive, Vec4::ZERO);

        def.foliage_fx_3.w = 0.75;
        assert_eq!(def.foliage_fx_0.z, 0.0);
        assert!((def.foliage_fx_3.w - 0.75).abs() < 1e-4);

        let sh = ShaderEffectSpec {
            brightness: 0.0,
            ..Default::default()
        };
        let tuning = FoliageTuningSpec {
            wetness_override: 0.6,
            ..Default::default()
        };
        let (fx0, fx1, _fx2, fx3, _em) = pack_foliage_fx(sh, &tuning, None, 0.75, 0.2);
        assert!((fx0.z - 0.05).abs() < 1e-4);
        assert!((fx1.y - 0.8).abs() < 1e-4);
        assert!((fx3.w - 0.75).abs() < 1e-4);
    }

    /// CPU mirror of `tree.wesl::rock_replacement` so unit tests can assert exact
    /// displacement invariants (zero sway = zero motion, stiffness bend, rustle flutter).
    #[allow(clippy::too_many_arguments)]
    fn eval_replacement_rock(
        origin: Vec3,
        scale: f32,
        local: Vec3,
        sway_uv: [f32; 2],
        wind: Vec4,
        motion: Vec4,
        gust_amp: f32,
        time: f32,
    ) -> Vec3 {
        let sway_amp = motion.x.max(0.0);
        if sway_amp <= 1e-6 || wind.w <= 1e-6 {
            return Vec3::ZERO;
        }
        let height = motion.w.max(1e-4);
        let bend = sway_uv[0].max(0.0);
        let phase = origin.x * 0.0131 + origin.z * 0.0173;
        let t = time * motion.y;
        let mut swing = 0.5 + 0.35 * (t + phase).sin() + 0.15 * (2.31 * t + 1.7 * phase).sin();
        if gust_amp > 0.001 {
            let wave = (origin.x * wind.x + origin.z * wind.z) * 0.0045 - time * (0.45 + 0.35 * wind.w);
            let gust = 0.5 + 0.5 * (wave + 0.4 * (wave * 0.37).sin()).sin();
            swing += gust * gust * gust_amp * 0.65;
        }
        let wind_dir = wind.truncate();
        let primary = wind_dir * (wind.w * sway_amp * bend * height * scale * swing);
        let tip = sway_uv[1].clamp(0.0, 1.0);
        let v_phase = local.dot(Vec3::new(0.173, 0.237, 0.311)) + phase;
        let rustle = (time * motion.z + v_phase).sin();
        let cross_dir = Vec3::new(-wind.z, 0.0, wind.x);
        let flutter = (wind_dir * 0.65 + cross_dir * 0.35 + Vec3::new(0.0, 0.25, 0.0))
            * (wind.w * sway_amp * 0.12 * tip * bend * height * scale * rustle);
        primary + flutter
    }

    #[test]
    fn replacement_wind_zero_sway_is_stationary_and_stiffness_and_rustle_reach_displacement() {
        let prim = ExtractedPrim {
            positions: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 50.0], [0.0, 0.0, 100.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0]; 3],
            tangents: None,
            colors: None,
            indices: vec![0, 1, 2],
            material: StandardMaterial::default(),
        };

        let (flex_mesh, _) = build_bark_mesh_from_prim(&prim, 0.0, 1.0, 0.0, 100.0, 1.0, 0.5);
        let (stiff_mesh, _) = build_bark_mesh_from_prim(&prim, 0.0, 1.0, 0.0, 100.0, 1.0, 2.5);
        let (_, zero_sway_aabb) = build_bark_mesh_from_prim(&prim, 0.0, 1.0, 0.0, 100.0, 0.0, 1.0);

        let uv1 = |m: &Mesh| match m.attribute(Mesh::ATTRIBUTE_UV_1).unwrap() {
            VertexAttributeValues::Float32x2(v) => v.clone(),
            _ => panic!("expected Float32x2 UV_1"),
        };
        let flex_uv = uv1(&flex_mesh);
        let stiff_uv = uv1(&stiff_mesh);

        // Root stays anchored; top reaches full bend & tip weight; stiffness reduces mid-height bend.
        assert_eq!(flex_uv[0], [0.0, 0.0]);
        assert_eq!(stiff_uv[0], [0.0, 0.0]);
        assert!((flex_uv[2][0] - 1.0).abs() < 1e-5 && (flex_uv[2][1] - 1.0).abs() < 1e-5);
        assert!(
            stiff_uv[1][0] < flex_uv[1][0],
            "higher bend_stiffness must lower mid-height bend weight: stiff={} flex={}",
            stiff_uv[1][0],
            flex_uv[1][0]
        );
        assert!((zero_sway_aabb.half_extents.x - 0.0).abs() < 1e-4, "zero-sway AABB needs no sway pad");

        let wind = Vec4::new(1.0, 0.0, 0.0, 1.0);
        // Zero sway (`motion.x == 0.0`) produces strictly zero displacement even under strong gusts.
        let zero_motion = Vec4::new(0.0, 1.5, 6.0, 100.0);
        assert_eq!(
            eval_replacement_rock(Vec3::ZERO, 1.0, Vec3::new(0.0, 0.0, 100.0), flex_uv[2], wind, zero_motion, 2.0, 1.25),
            Vec3::ZERO
        );

        // Positive sway moves mid-height more on flexible trunks than stiff trunks.
        let active_motion = Vec4::new(0.25, 1.5, 6.0, 100.0);
        let d_flex = eval_replacement_rock(Vec3::ZERO, 1.0, Vec3::new(0.0, 0.0, 50.0), flex_uv[1], wind, active_motion, 0.35, 1.0);
        let d_stiff = eval_replacement_rock(Vec3::ZERO, 1.0, Vec3::new(0.0, 0.0, 50.0), stiff_uv[1], wind, active_motion, 0.35, 1.0);
        assert!(d_flex.length() > d_stiff.length() && d_stiff.length() > 0.0);

        // Changing rustle_speed (`motion.z`) changes tip flutter while keeping the root anchored.
        let slow_rustle = Vec4::new(0.25, 1.5, 1.0, 100.0);
        let fast_rustle = Vec4::new(0.25, 1.5, 9.0, 100.0);
        let tip_slow = eval_replacement_rock(Vec3::ZERO, 1.0, Vec3::new(0.0, 0.0, 100.0), flex_uv[2], wind, slow_rustle, 0.0, 0.7);
        let tip_fast = eval_replacement_rock(Vec3::ZERO, 1.0, Vec3::new(0.0, 0.0, 100.0), flex_uv[2], wind, fast_rustle, 0.0, 0.7);
        assert!((tip_slow - tip_fast).length() > 1e-3, "rustle_speed must visibly affect tip flutter");
        assert_eq!(
            eval_replacement_rock(Vec3::ZERO, 1.0, Vec3::ZERO, flex_uv[0], wind, fast_rustle, 0.5, 0.7),
            Vec3::ZERO
        );
    }

    #[test]
    fn scoped_reload_preserves_live_tuning_and_clear_restore_for_unaffected_species_and_flora() {
        use crate::outfits::tests::empty_world_data;
        use fnv_codemod::foliage::{
            FoliageCommand, FoliageHost, FoliageTuningPatch, TreeReplacementSpec,
        };
        use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
        use fnv_codemod::owned_handles::HandleToken;
        use nvf_play::script_draw::tests::{play_over, record, sub, top};

        const TREE_A: u32 = 0x101;
        const TREE_B: u32 = 0x102;
        const FLOR_C: u32 = 0x103;
        const CELL_A: u32 = 0x201;
        const CELL_B: u32 = 0x202;
        const CELL_C: u32 = 0x203;
        const REF_A: u32 = 0x301;
        const REF_B: u32 = 0x302;
        const REF_C: u32 = 0x303;
        const WS: u32 = 0x400;

        let group = |label: [u8; 4], kind: i32, body: &[u8]| {
            [
                &b"GRUP"[..],
                &((24 + body.len()) as u32).to_le_bytes(),
                &label,
                &kind.to_le_bytes(),
                &[0; 8],
                body,
            ]
            .concat()
        };
        let ext_cell = |cid: u32, gx: i32, gy: i32, rid: u32, base: u32| {
            let xclc = [gx.to_le_bytes(), gy.to_le_bytes(), 0u32.to_le_bytes()].concat();
            let cell = record(
                b"CELL",
                0,
                cid,
                &[
                    sub(b"EDID", format!("TuneCell_{gx}_{gy}\0").into_bytes()),
                    sub(b"XCLC", xclc),
                ],
            );
            let refr = record(
                b"REFR",
                0,
                rid,
                &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])],
            );
            let label = cid.to_le_bytes();
            let refs = group(label, 6, &group(label, 9, &refr));
            [cell, refs].concat()
        };
        let ws_rec = record(b"WRLD", 0, WS, &[sub(b"EDID", b"TuneWorld\0".to_vec())]);
        let cells = [
            ext_cell(CELL_A, 0, 0, REF_A, TREE_A),
            ext_cell(CELL_B, 1, 0, REF_B, TREE_B),
            ext_cell(CELL_C, 2, 0, REF_C, FLOR_C),
        ]
        .concat();
        let ws_children = group(WS.to_le_bytes(), 1, &group([0; 4], 4, &group([0; 4], 5, &cells)));
        let play = play_over(&[
            top(
                b"TREE",
                &[
                    record(b"TREE", 0, TREE_A, &[sub(b"EDID", b"PineA\0".to_vec()), sub(b"MODL", b"trees\\a.nif\0".to_vec())]),
                    record(b"TREE", 0, TREE_B, &[sub(b"EDID", b"OakB\0".to_vec()), sub(b"MODL", b"trees\\b.nif\0".to_vec())]),
                ]
                .concat(),
            ),
            top(
                b"FLOR",
                &record(b"FLOR", 0, FLOR_C, &[sub(b"EDID", b"FernC\0".to_vec()), sub(b"MODL", b"flora\\c.nif\0".to_vec())]),
            ),
            top(b"WRLD", &[ws_rec, ws_children].concat()),
        ]);
        let (lo, schema) = (play.0.lo, play.0.schema);
        let index: &'static fnv_world::WorldIndex =
            Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));

        let bridge = FoliageBridge::new();
        populate_catalog(lo, schema, &bridge);
        let owner = OwnerScope::new(
            SessionEpoch::FIRST,
            "mod-tune",
            InstanceGeneration(0),
            TierKind::Gameplay,
        );

        let mut app = App::new();
        let mut bark_mats = Assets::<BarkMaterial>::default();
        let mat_a = bark_mats.add(BarkMaterial::default());
        let mat_b = bark_mats.add(BarkMaterial::default());
        let mat_c = bark_mats.add(BarkMaterial::default());
        let id_a = mat_a.id();
        let id_b = mat_b.id();
        let id_c = mat_c.id();

        let mut reg = FoliageLiveMaterialRegistry::default();
        let base_wind = WindProfileSpec { sway: 1.0, gust_strength: 0.4, ..Default::default() };
        let base_shader = ShaderPreset::Standard.defaults();
        reg.register_bark(id_a, base_wind, base_shader, Vec4::new(0.25, 1.0, 2.0, 400.0));
        reg.register_bark(id_b, base_wind, base_shader, Vec4::new(0.25, 1.2, 2.4, 500.0));
        reg.register_bark(id_c, base_wind, base_shader, Vec4::new(0.18, 0.8, 1.6, 120.0));

        let mut streamer = crate::distant_objects::tests::test_streamer();
        let e_a = app.world_mut().spawn_empty().id();
        let e_b = app.world_mut().spawn_empty().id();
        let e_c = app.world_mut().spawn_empty().id();
        streamer.loaded.insert((0, 0), e_a);
        streamer.loaded.insert((1, 0), e_b);
        streamer.loaded.insert((2, 0), e_c);

        let mut tree_cache = TreeCache::default();
        tree_cache.insert_test_missing(TREE_A);
        tree_cache.insert_test_missing(TREE_B);
        let mut flora_cache = FloraOverrideCache::default();
        flora_cache.global.insert(FLOR_C, None);

        app.insert_resource(crate::world::WorldData {
            lo,
            schema,
            index,
            world: WS,
            ..empty_world_data()
        })
        .insert_resource(bridge.clone())
        .insert_resource(streamer)
        .insert_resource(tree_cache)
        .insert_resource(flora_cache)
        .insert_resource(reg)
        .insert_resource(bark_mats)
        .init_resource::<Assets<BillboardMaterial>>()
        .init_resource::<bevy::diagnostic::FrameCount>()
        .add_systems(PreUpdate, sync_foliage_dirty)
        .add_systems(Update, sync_foliage_live_fx);

        // Replace ONLY species A -> cell (0,0) reloads and drops mat_a; species B and flora C survive.
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(1).unwrap(),
                target: FoliageTarget::FormId(TREE_A),
                spec: TreeReplacementSpec {
                    variants: vec!["assets/trees/a.glb".into()],
                    lod1_variants: vec![],
                    lod1_distance: 3400.0,
                    lod2_variants: vec![],
                    lod2_distance: 6800.0,
                    scale: 1.0,
                    z_offset: 0.0,
                    fit_to_vanilla_height: true,
                    wind_sway: 1.0,
                    wind: None,
                    variation: None,
                    shader: None,
                    alpha_cutoff: 0.42,
                    billboard_texture: None,
                    billboard_size: None,
                    impostor: None,
                    priority: 0,
                },
            })
            .unwrap();
        app.update();
        assert!(!app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(0, 0)));
        assert!(app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(1, 0)));
        assert!(app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(2, 0)));
        assert!(!app.world().resource::<TreeCache>().built(TREE_A));
        assert!(app.world().resource::<TreeCache>().built(TREE_B));
        assert!(app.world().resource::<FloraOverrideCache>().global.contains_key(&FLOR_C));

        // Simulate Bevy releasing mat_a after cell (0,0) despawned while keeping mat_b & mat_c live.
        drop(mat_a);
        app.world_mut().resource_mut::<Assets<BarkMaterial>>().remove(id_a);

        // Apply live owner-scoped tuning: BOTH species B and flora C must receive the update.
        bridge
            .execute(FoliageCommand::SetGlobalTuning {
                owner: owner.clone(),
                tuning: FoliageTuningPatch {
                    wind_strength_mult: Some(2.0),
                    wind_speed_mult: Some(1.5),
                    gust_mult: Some(2.0),
                    wetness_override: Some(0.5),
                    ..Default::default()
                },
            })
            .unwrap();
        app.update();
        assert_eq!(app.world().resource::<FoliageLiveMaterialRegistry>().bark.len(), 2);
        {
            let mats = app.world().resource::<Assets<BarkMaterial>>();
            let wb = &mats.get(id_b).unwrap().extension.wind;
            let wc = &mats.get(id_c).unwrap().extension.wind;
            assert!((wb.wind.w - 0.5).abs() < 1e-4 && (wc.wind.w - 0.5).abs() < 1e-4);
            assert!((wb.motion.y - 1.8).abs() < 1e-4 && (wc.motion.y - 1.2).abs() < 1e-4);
            assert!((wb.foliage_fx_1.y - 0.5).abs() < 1e-4 && (wc.foliage_fx_1.y - 0.5).abs() < 1e-4);
            assert!((wb.foliage_fx_3.w - 0.8).abs() < 1e-4 && (wc.foliage_fx_3.w - 0.8).abs() < 1e-4);
        }

        // Clearing owner undoes global tuning and restores BOTH species B and flora C to defaults.
        bridge
            .execute(FoliageCommand::ClearOwner { owner })
            .unwrap();
        app.update();
        {
            let mats = app.world().resource::<Assets<BarkMaterial>>();
            let wb = &mats.get(id_b).unwrap().extension.wind;
            let wc = &mats.get(id_c).unwrap().extension.wind;
            assert!((wb.wind.w - 0.25).abs() < 1e-4 && (wc.wind.w - 0.25).abs() < 1e-4);
            assert!((wb.motion.y - 1.2).abs() < 1e-4 && (wc.motion.y - 0.8).abs() < 1e-4);
            assert!((wb.foliage_fx_1.y - 0.0).abs() < 1e-4 && (wc.foliage_fx_1.y - 0.0).abs() < 1e-4);
            assert!((wb.foliage_fx_3.w - 0.4).abs() < 1e-4 && (wc.foliage_fx_3.w - 0.4).abs() < 1e-4);
        }
        // Keep strong handles alive until end of test.
        let _keep = (mat_b, mat_c);
    }

    #[test]
    fn targeted_grass_rule_invalidates_only_cells_referencing_that_grass() {
        use crate::outfits::tests::empty_world_data;
        use fnv_codemod::foliage::{FoliageCommand, FoliageHost, GrassReplacementSpec};
        use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
        use fnv_codemod::owned_handles::HandleToken;
        use nvf_play::script_draw::tests::{play_over, record, sub, top};

        const GRAS_A: u32 = 0x501;
        const GRAS_B: u32 = 0x502;
        const LTEX_A: u32 = 0x601;
        const LTEX_B: u32 = 0x602;
        const CELL_A: u32 = 0x201;
        const CELL_B: u32 = 0x202;
        const LAND_A: u32 = 0x701;
        const LAND_B: u32 = 0x702;
        const WS: u32 = 0x400;

        let group = |label: [u8; 4], kind: i32, body: &[u8]| {
            [
                &b"GRUP"[..],
                &((24 + body.len()) as u32).to_le_bytes(),
                &label,
                &kind.to_le_bytes(),
                &[0; 8],
                body,
            ]
            .concat()
        };
        let gras_rec = |id: u32, edid: &[u8]| {
            record(
                b"GRAS",
                0,
                id,
                &[
                    sub(b"EDID", [edid, b"\0"].concat()),
                    sub(b"MODL", b"grass\\tuft.nif\0".to_vec()),
                    sub(b"DATA", vec![0u8; 32]),
                ],
            )
        };
        let ltex_rec = |id: u32, edid: &[u8], gras_id: u32| {
            record(
                b"LTEX",
                0,
                id,
                &[
                    sub(b"EDID", [edid, b"\0"].concat()),
                    sub(b"GNAM", gras_id.to_le_bytes().to_vec()),
                ],
            )
        };
        let ext_land_cell = |cid: u32, gx: i32, gy: i32, land_id: u32, ltex_id: u32| {
            let xclc = [gx.to_le_bytes(), gy.to_le_bytes(), 0u32.to_le_bytes()].concat();
            let cell = record(
                b"CELL",
                0,
                cid,
                &[
                    sub(b"EDID", format!("GrassCell_{gx}_{gy}\0").into_bytes()),
                    sub(b"XCLC", xclc),
                ],
            );
            let btxt = [ltex_id.to_le_bytes().as_slice(), &[0u8, 0u8], &0i16.to_le_bytes()].concat();
            let land = record(
                b"LAND",
                0,
                land_id,
                &[sub(b"DATA", 4u32.to_le_bytes().to_vec()), sub(b"BTXT", btxt)],
            );
            let label = cid.to_le_bytes();
            let children = group(label, 6, &group(label, 9, &land));
            [cell, children].concat()
        };

        let ws_rec = record(b"WRLD", 0, WS, &[sub(b"EDID", b"GrassWorld\0".to_vec())]);
        let cells = [
            ext_land_cell(CELL_A, 0, 0, LAND_A, LTEX_A),
            ext_land_cell(CELL_B, 1, 0, LAND_B, LTEX_B),
        ]
        .concat();
        let ws_children = group(WS.to_le_bytes(), 1, &group([0; 4], 4, &group([0; 4], 5, &cells)));
        let play = play_over(&[
            top(b"GRAS", &[gras_rec(GRAS_A, b"GrassA"), gras_rec(GRAS_B, b"GrassB")].concat()),
            top(b"LTEX", &[ltex_rec(LTEX_A, b"LtexA", GRAS_A), ltex_rec(LTEX_B, b"LtexB", GRAS_B)].concat()),
            top(b"WRLD", &[ws_rec, ws_children].concat()),
        ]);
        let (lo, schema) = (play.0.lo, play.0.schema);
        let index: &'static fnv_world::WorldIndex =
            Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));

        let bridge = FoliageBridge::new();
        populate_catalog(lo, schema, &bridge);
        let owner = OwnerScope::new(
            SessionEpoch::FIRST,
            "mod-grass-scoped",
            InstanceGeneration(0),
            TierKind::Gameplay,
        );

        let mut app = App::new();
        let mut streamer = crate::distant_objects::tests::test_streamer();
        let e_a = app.world_mut().spawn_empty().id();
        let e_b = app.world_mut().spawn_empty().id();
        streamer.loaded.insert((0, 0), e_a);
        streamer.loaded.insert((1, 0), e_b);

        app.insert_resource(crate::world::WorldData {
            lo,
            schema,
            index,
            world: WS,
            ..empty_world_data()
        })
        .insert_resource(bridge.clone())
        .insert_resource(streamer)
        .init_resource::<FloraOverrideCache>()
        .add_systems(PreUpdate, sync_foliage_dirty);

        // 1. Targeted single-species grass rule invalidates ONLY cell (0,0), keeping cell (1,0) untouched.
        let mk_grass = |path: &str| GrassReplacementSpec {
            mesh_asset: path.into(),
            scale: 1.0,
            z_offset: 0.0,
            fit_to_vanilla_height: true,
            sway_scale: 1.0,
            alpha_cutoff: 0.45,
            priority: 0,
        };
        bridge
            .execute(FoliageCommand::ReplaceGrass {
                owner: owner.clone(),
                token: HandleToken::new(1).unwrap(),
                target: FoliageTarget::FormId(GRAS_A),
                spec: mk_grass("assets/grass/a.glb"),
            })
            .unwrap();
        app.update();
        assert!(
            !app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(0, 0)),
            "cell (0,0) referencing GRAS_A via LTEX_A must reload"
        );
        assert!(
            app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(1, 0)),
            "unrelated land cell (1,0) referencing only GRAS_B must NOT reload"
        );

        // 2. Global `All` grass rule invalidates the remaining loaded land cell (1,0).
        bridge
            .execute(FoliageCommand::ReplaceGrass {
                owner,
                token: HandleToken::new(2).unwrap(),
                target: FoliageTarget::All,
                spec: mk_grass("assets/grass/all.glb"),
            })
            .unwrap();
        app.update();
        assert!(
            !app.world().resource::<crate::world::Streamer>().loaded.contains_key(&(1, 0)),
            "global All grass rule invalidates remaining land cell (1,0)"
        );
    }

    #[test]
    fn tree_wind_does_not_overwrite_replacement_tuning_across_cache_size_change() {
        use fnv_codemod::foliage::{FoliageCommand, FoliageHost, FoliageTuningPatch};
        use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};

        let bridge = FoliageBridge::new();
        let owner = OwnerScope::new(
            SessionEpoch::FIRST,
            "mod-wind-owner",
            InstanceGeneration(0),
            TierKind::Gameplay,
        );
        bridge
            .execute(FoliageCommand::SetGlobalTuning {
                owner,
                tuning: FoliageTuningPatch {
                    wind_strength_mult: Some(2.5),
                    wind_speed_mult: Some(1.6),
                    gust_mult: Some(2.0),
                    ..Default::default()
                },
            })
            .unwrap();

        let mut sky = crate::sky::SkyState::default();
        sky.weather.wind_speed = 102; // 102 / 255 = 0.4 exact vanilla wind strength
        let vanilla_wind_w = crate::tree::wind_vector(&sky).w;
        assert!((vanilla_wind_w - 0.4).abs() < 1e-3);

        let mut bark_mats = Assets::<BarkMaterial>::default();
        let vanilla_mat = bark_mats.add(BarkMaterial::default());
        let override_mat = bark_mats.add(BarkMaterial::default());
        let dropped_mat = bark_mats.add(BarkMaterial::default());
        let vanilla_id = vanilla_mat.id();
        let override_id = override_mat.id();
        let dropped_id = dropped_mat.id();

        let mut cache = TreeCache::default();
        let mk_visual = |mat: Handle<BarkMaterial>, is_override: bool| {
            Arc::new(TreeVisual {
                parts: vec![TreePart {
                    mesh: Handle::default(),
                    material: PartMaterial::Bark(mat),
                    aabb: Aabb::default(),
                    leaf_orders: None,
                    bark_lod1: None,
                    bark_lod2: None,
                }],
                scale: 1.0,
                variation: None,
                is_override,
                suppressed: false,
            })
        };
        cache.insert_test_visual(0x101, mk_visual(vanilla_mat.clone(), false));
        cache.insert_test_visual(0x102, mk_visual(override_mat.clone(), true));

        let mut reg = FoliageLiveMaterialRegistry::default();
        let base_wind = WindProfileSpec { sway: 1.0, gust_strength: 0.4, ..Default::default() };
        let base_shader = ShaderPreset::Standard.defaults();
        reg.register_bark(override_id, base_wind, base_shader, Vec4::new(0.25, 1.0, 2.0, 400.0));
        reg.register_bark(dropped_id, base_wind, base_shader, Vec4::new(0.25, 1.0, 2.0, 400.0));

        let mut app = App::new();
        app.insert_resource(sky)
            .insert_resource(cache)
            .insert_resource(bridge)
            .insert_resource(reg)
            .insert_resource(bark_mats)
            .init_resource::<Assets<crate::tree::LeafMaterial>>()
            .init_resource::<Assets<BillboardMaterial>>()
            .init_resource::<bevy::diagnostic::FrameCount>()
            .add_systems(Update, (crate::tree::wind, sync_foliage_live_fx));

        // First tick: vanilla gets unscaled 0.4, override gets tuned 0.4 * 2.5 = 1.0.
        app.update();
        {
            let mats = app.world().resource::<Assets<BarkMaterial>>();
            assert!(
                (mats.get(vanilla_id).unwrap().extension.wind.wind.w - vanilla_wind_w).abs() < 1e-4,
                "vanilla tree gets unscaled weather wind"
            );
            assert!(
                (mats.get(override_id).unwrap().extension.wind.wind.w - 1.0).abs() < 1e-4,
                "replacement tree gets tuned wind strength"
            );
        }

        // Mutate TreeCache size (forcing crate::tree::wind to re-run) while tuning/weather
        // inputs stay unchanged (so sync_foliage_live_fx takes its early-return path), AND
        // drop a dead weak AssetId to prove it is still pruned on the early-return path.
        app.world_mut().resource_mut::<TreeCache>().insert_test_missing(0x9999);
        drop(dropped_mat);
        app.world_mut().resource_mut::<Assets<BarkMaterial>>().remove(dropped_id);

        app.update();
        {
            let mats = app.world().resource::<Assets<BarkMaterial>>();
            assert!(
                (mats.get(vanilla_id).unwrap().extension.wind.wind.w - vanilla_wind_w).abs() < 1e-4
            );
            assert!(
                (mats.get(override_id).unwrap().extension.wind.wind.w - 1.0).abs() < 1e-4,
                "crate::tree::wind must NEVER overwrite surviving replacement wind tuning on TreeCache resize"
            );
            assert_eq!(
                app.world().resource::<FoliageLiveMaterialRegistry>().bark.len(),
                1,
                "dropped weak AssetId must be pruned even when inputs are unchanged"
            );
        }
        let _keep = (vanilla_mat, override_mat);
    }
}
