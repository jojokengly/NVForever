// SPDX-License-Identifier: MIT OR Apache-2.0
//! Generic engine renderer for Code Mods API 0.4 (`world.foliage`):
//! - 3-tier `LOD0 -> LOD1 -> LOD2` discrete mesh switching (`FoliageLodChain`)
//! - 4-mode distant impostors (`Billboard`, `Ring`, `OctahedralHemi`, `OctahedralSphere`)
//! - Stylized & PBR foliage GPU shader presets & live weather/season FX
//! - Per-species wind frequency, stiffness & traveling gust waves
//! - Per-instance deterministic variation (scale, tilt, yaw) & site root-sink / slope-align
//! - Procedural terrain-aware Scatter Zones (elevation, slope, spacing, clearings)
//! - Live Painted Foliage Instances (for Wasm codemods & Foliage Studio)
//! - Live Climate / Weather / Calendar publisher

use crate::codemod_gltf::{
    attach_prim_textures, decode_bounded_png_rgba, load_mod_gltf, CodeModAssetBudget,
    ParsedGltfNode, ParsedGltfPrimitive,
};
use crate::codemod_gltf_pbr::{
    build_mipmapped_gltf_image, DecodedRawRgba, GltfSamplerKey, ImageRoleKey, MipKind,
};
use crate::tree::{
    BarkMaterial, BarkWind, BillboardMaterial, LeafMaterial, PartMaterial, TreeBillboards,
    TreeCache, TreePart, TreeVisual, WindParams,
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
use nvf_codemods::codemod_foliage::{FoliageBridge, ResolvedTreeOverride, WindZoneEntry};
use nvf_codemods::codemod_p2a::{fnv_codemod, Phase2aBridge};
use fnv_codemod::foliage::{
    FloraReplacementSpec, FoliageClimateState, FoliageKind, FoliageRecordInfo, FoliageTuningSpec,
    ImpostorSettingsSpec, PaintedInstanceSpec, ScatterZoneSpec, ShaderEffectSpec, ShaderPreset,
    TreeReplacementSpec, WindProfileSpec, WindZoneKind,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

const DEFAULT_LOD1_DISTANCE: f32 = 3400.0;
const DEFAULT_LOD2_DISTANCE: f32 = 6800.0;

#[derive(Component, Clone, Debug)]
pub struct WorldFoliageRef {
    pub worldspace_id: u32,
    pub ref_id: u32,
    pub base_id: u32,
    pub editor_id: String,
    pub kind: FoliageKind,
    pub origin_pos: Vec3,     // game space (x, y, z_up)
    pub origin_rot: Vec3,     // [yaw_rad, pitch_rad, roll_rad]
    pub origin_scale: f32,
    pub approx_radius: f32,
    pub approx_height: f32,
}

#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct WorldFoliageOrigin {
    pub cell_origin: Vec3,
    pub vanilla_rot: Quat,
}

#[derive(Component, Clone, Debug)]
pub(crate) struct AppliedInstanceReplacement {
    pub mod_id: String,
    pub spec: TreeReplacementSpec,
}

#[derive(Component, Clone, Debug)]
pub struct PaintedFoliageRef {
    pub handle: u64,
    pub mod_id: String,
    pub asset_path: String,
    pub approx_radius: f32,
    pub approx_height: f32,
}

pub struct CodemodFoliagePlugin;

impl Plugin for CodemodFoliagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FloraOverrideCache>()
            .init_resource::<FoliageEpochSync>()
            .init_resource::<FoliageLiveMaterialRegistry>()
            .init_resource::<FoliageScatterRuntime>()
            .init_resource::<FoliagePaintedRuntime>()
            .init_resource::<InstanceSwapRuntime>()
            .init_resource::<LiveMeshQueue>()
            .init_resource::<LiveMeshRuntime>()
            .add_systems(PreUpdate, sync_foliage_epoch)
            .add_systems(
                Update,
                (
                    publish_foliage_climate,
                    update_foliage_lod_chains,
                    sync_foliage_live_fx,
                    sync_scatter_zones,
                    sync_painted_instances,
                    sync_instance_overrides.before(crate::full_detail::fade_ring),
                    sync_live_mesh_slots,
                ),
            );
    }
}

/// Compute approximate horizontal radius and vertical height (in game units, scaled by
/// `v.scale` before per-instance placement scale) from a `TreeVisual`'s part AABBs.
pub fn tree_visual_approx_bounds(v: &TreeVisual) -> (f32, f32) {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for p in &v.parts {
        lo = lo.min(Vec3::from(p.aabb.min()));
        hi = hi.max(Vec3::from(p.aabb.max()));
    }
    if lo.x > hi.x {
        return (120.0, 480.0);
    }
    let ext = (hi - lo) * v.scale.abs().max(1e-3);
    let radius = (0.5 * ext.x.max(ext.y)).clamp(24.0, 4096.0);
    let height = ext.z.clamp(24.0, 8192.0);
    (radius, height)
}

/// Lookup the winning ESM region EditorID containing game-space `pos`, or `""`.
pub(crate) fn region_name_at(world: &crate::world::WorldData, pos: [f32; 3]) -> &str {
    if let Some(rg) = fnv_world::sky::region_at(world.weather_regions, world.world, pos[0], pos[1]) {
        return rg.edid.as_deref().unwrap_or("");
    }
    world
        .weather_regions
        .iter()
        .filter(|r| r.world == Some(world.world) && r.contains(pos[0], pos[1]))
        .max_by_key(|r| r.priority)
        .and_then(|r| r.edid.as_deref())
        .unwrap_or("")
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
    handle: Handle<BarkMaterial>,
    base_wind: WindProfileSpec,
    base_shader: ShaderEffectSpec,
    base_motion: Vec4,
}

#[derive(Clone)]
struct TrackedBillboardMat {
    handle: Handle<BillboardMaterial>,
    base_shader: ShaderEffectSpec,
    impostor: ImpostorSettingsSpec,
}

/// Tracks all codemod-created `BarkMaterial` and `BillboardMaterial` handles so live
/// wind, weather, season, and shader-graph sliders update GPU uniforms instantaneously
/// without reloading exterior cells.
#[derive(Resource, Default)]
pub struct FoliageLiveMaterialRegistry {
    bark: Vec<TrackedBarkMat>,
    billboards: Vec<TrackedBillboardMat>,
    last_tuning_epoch: u64,
    last_wind_epoch: u64,
    last_base_wind: Vec4,
    last_wind: Vec4,
    last_wind_zone_gust_q: i32,
    last_weather_fx: (i32, i32),
    last_mat_counts: (usize, usize, usize, usize),
    had_vanilla_wind_override: bool,
}

impl FoliageLiveMaterialRegistry {
    pub fn clear(&mut self) {
        self.bark.clear();
        self.billboards.clear();
        self.had_vanilla_wind_override = false;
        self.last_wind_epoch = u64::MAX;
    }
}

/// Compute GPU `WindParams` FX vectors from a `ShaderEffectSpec`, optional global
/// `FoliageTuningSpec`, optional `ImpostorSettingsSpec`, and wind gust strength.
pub fn pack_foliage_fx(
    base_shader: ShaderEffectSpec,
    tuning: &FoliageTuningSpec,
    impostor: Option<ImpostorSettingsSpec>,
    gust_strength: f32,
    auto_rain_wetness: f32,
    _auto_snow_cover: f32,
) -> (Vec4, Vec4, Vec4, Vec4, Vec4) {
    let s = tuning.shader_override.unwrap_or(base_shader);
    // Physically grounded wetness darkening/sheen; seasonal snow/autumn palette shifts
    // come from botanical species swaps and the engine's real surface-weather field (#8632/#8633)
    // rather than flat chalk-white or green-hue shader overrides.
    let wet = (s.wetness + tuning.wetness_override + auto_rain_wetness).clamp(0.0, 1.0);

    let (imp_grid, imp_mode, imp_parallax, imp_sat, imp_bright, imp_back) = match impostor {
        Some(i) => (
            i.grid as f32,
            i.mode.as_shader_id(),
            i.parallax,
            i.saturation,
            i.brightness,
            i.backlight,
        ),
        None => (1.0, 0.0, 0.0, 1.0, 1.0, 0.0),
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
        imp_parallax,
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

/// Blend active local wind zones (`Directional` and `Spherical`) around game-space
/// `cam_game` into the base wind vector (`Vec4(bevy_dir_x, 0, bevy_dir_z, strength)`).
/// Returns `(effective_wind, extra_gust, any_zone_in_range)`.
fn blend_wind_zones(
    base_wind: Vec4,
    cam_game: Vec3,
    zones: &[WindZoneEntry],
) -> (Vec4, f32, bool) {
    let mut zone_vec_game = Vec2::ZERO;
    let mut extra_gust = 0.0f32;
    let mut any_in_range = false;

    for entry in zones {
        let spec = &entry.spec;
        if !spec.enabled || !spec.radius.is_finite() || spec.radius <= 0.0 {
            continue;
        }
        let zone_pos = Vec3::from_array(spec.position);
        let delta = cam_game - zone_pos;
        let dist = delta.length();
        if dist >= spec.radius {
            continue;
        }
        let falloff = 1.0 - (dist / spec.radius).clamp(0.0, 1.0);
        if falloff <= 0.0 {
            continue;
        }
        any_in_range = true;

        let dir_xy = match spec.kind {
            WindZoneKind::Directional => {
                let rad = spec.direction_deg.to_radians();
                Vec2::new(rad.cos(), rad.sin())
            }
            WindZoneKind::Spherical => {
                let horiz = Vec2::new(delta.x, delta.y);
                if horiz.length_squared() > 1e-4 {
                    horiz.normalize()
                } else {
                    let rad = spec.direction_deg.to_radians();
                    Vec2::new(rad.cos(), rad.sin())
                }
            }
        };
        let local_strength = if spec.strength.is_finite() {
            spec.strength.max(0.0) * falloff
        } else {
            0.0
        };
        zone_vec_game += dir_xy * local_strength;
        if spec.turbulence.is_finite() {
            extra_gust += spec.turbulence.max(0.0) * falloff;
        }
    }

    if !any_in_range {
        return (base_wind, 0.0, false);
    }

    // Base wind is Bevy (dir_x, 0, -dir_y, strength) -> game XY (wind.x, -wind.z) * wind.w.
    let base_xy = Vec2::new(base_wind.x, -base_wind.z) * base_wind.w.max(0.0);
    let total_xy = base_xy + zone_vec_game;
    let mag = total_xy.length();
    let (bx, bz) = if mag > 1e-4 {
        let d = total_xy / mag;
        (d.x, -d.y)
    } else {
        (base_wind.x, base_wind.z)
    };
    let q = |v: f32| (v * 1000.0).round() / 1000.0;
    let eff_wind = Vec4::new(q(bx), 0.0, q(bz), q(mag.clamp(0.0, 3.0)));
    (eff_wind, extra_gust.clamp(0.0, 4.0), true)
}

#[allow(clippy::too_many_arguments)]
fn sync_foliage_live_fx(
    time: Res<Time>,
    mut zone_accum: Local<f32>,
    cam: Query<&GlobalTransform, crate::fly::WorldCamera>,
    foliage: Option<Res<FoliageBridge>>,
    sky: Option<Res<crate::sky::SkyState>>,
    frame: Res<bevy::diagnostic::FrameCount>,
    mut registry: ResMut<FoliageLiveMaterialRegistry>,
    mut bark_mats: ResMut<Assets<BarkMaterial>>,
    mut bb_mats: ResMut<Assets<BillboardMaterial>>,
    mut leaf_mats: Option<ResMut<Assets<LeafMaterial>>>,
) {
    let Some(foliage) = foliage else {
        return;
    };
    let has_wind_zones = foliage.has_wind_zones();
    let need_vanilla_restore = !has_wind_zones && registry.had_vanilla_wind_override;
    if registry.bark.is_empty()
        && registry.billboards.is_empty()
        && !has_wind_zones
        && !need_vanilla_restore
    {
        return;
    }

    let tuning_epoch = foliage.tuning_epoch();
    let wind_epoch = foliage.wind_epoch();
    let epochs_changed =
        tuning_epoch != registry.last_tuning_epoch || wind_epoch != registry.last_wind_epoch;

    *zone_accum += time.delta_secs();
    let zone_tick = has_wind_zones && (epochs_changed || *zone_accum >= 0.20);
    if zone_tick {
        *zone_accum = 0.0;
    }

    let tuning = foliage.tuning();

    let mut base_wind = sky
        .as_deref()
        .map(crate::tree::wind_vector)
        .unwrap_or(Vec4::new(1.0, 0.0, 0.0, 0.25));
    let vanilla_base_wind = base_wind;
    base_wind.w = (base_wind.w * tuning.wind_strength_mult).clamp(0.0, 3.0);

    let (auto_rain, auto_snow) = sky
        .as_deref()
        .map(|s| {
            let cls = s.weather.classification;
            let rainy = s.raining() || (cls & 0x04) != 0;
            let snowy = (cls & 0x08) != 0;
            (if rainy { 0.45f32 } else { 0.0 }, if snowy { 0.65f32 } else { 0.0 })
        })
        .unwrap_or((0.0, 0.0));
    let weather_key = ((auto_rain * 100.0) as i32, (auto_snow * 100.0) as i32);
    let mat_counts = (
        registry.bark.len(),
        registry.billboards.len(),
        bark_mats.len(),
        leaf_mats.as_deref().map_or(0, |l| l.len()),
    );
    let mats_changed = mat_counts != registry.last_mat_counts;

    if !epochs_changed
        && !zone_tick
        && !need_vanilla_restore
        && !mats_changed
        && base_wind == registry.last_base_wind
        && weather_key == registry.last_weather_fx
    {
        return;
    }

    let (wind, zone_gust, any_zone_in_range) = if has_wind_zones {
        let zones = foliage.wind_zones();
        let cam_game = cam
            .iter()
            .next()
            .map(|tf| crate::world::bevy_to_game(tf.translation()))
            .unwrap_or(Vec3::ZERO);
        blend_wind_zones(base_wind, cam_game, &zones)
    } else {
        (base_wind, 0.0, false)
    };
    let zone_gust_q = (zone_gust * 1000.0).round() as i32;

    if !epochs_changed
        && !need_vanilla_restore
        && !mats_changed
        && wind == registry.last_wind
        && zone_gust_q == registry.last_wind_zone_gust_q
        && weather_key == registry.last_weather_fx
    {
        registry.last_base_wind = base_wind;
        return;
    }

    registry.last_tuning_epoch = tuning_epoch;
    registry.last_wind_epoch = wind_epoch;
    registry.last_base_wind = base_wind;
    registry.last_wind = wind;
    registry.last_wind_zone_gust_q = zone_gust_q;
    registry.last_weather_fx = weather_key;

    let mut effective_tuning = tuning.clone();
    effective_tuning.gust_mult = (effective_tuning.gust_mult + zone_gust).clamp(0.0, 5.0);
    let eff_speed_mult = (tuning.wind_speed_mult * (1.0 + zone_gust * 0.35)).clamp(0.0, 5.0);

    registry.bark.retain(|t| bark_mats.get(&t.handle).is_some());
    let tracked_bark_ids: HashSet<AssetId<BarkMaterial>> =
        if any_zone_in_range || registry.had_vanilla_wind_override {
            registry.bark.iter().map(|t| t.handle.id()).collect()
        } else {
            HashSet::new()
        };

    for entry in &registry.bark {
        let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(
            entry.base_shader,
            &effective_tuning,
            None,
            entry.base_wind.gust_strength + zone_gust * 0.5,
            auto_rain,
            auto_snow,
        );
        if let Some(mut mat) = bark_mats.get_mut(&entry.handle) {
            let w = &mut mat.extension.wind;
            w.previous_wind = w.wind;
            w.change_frame.x = frame.0.wrapping_add(1);
            w.wind = wind;
            w.motion = Vec4::new(
                entry.base_motion.x * tuning.wind_strength_mult.clamp(0.0, 5.0),
                entry.base_motion.y * eff_speed_mult,
                entry.base_motion.z * eff_speed_mult,
                entry.base_motion.w,
            );
            w.foliage_fx_0 = fx0;
            w.foliage_fx_1 = fx1;
            w.foliage_fx_2 = fx2;
            w.foliage_fx_3 = fx3;
            w.foliage_emissive = em;
        }
    }

    // Drive vanilla SpeedTree bark & leaf materials while local wind zones are active,
    // and cleanly restore sky wind once all zones are inactive or removed.
    if any_zone_in_range || registry.had_vanilla_wind_override {
        let (vanilla_wind, vanilla_gust) = if any_zone_in_range {
            (wind, (zone_gust * 0.65).clamp(0.0, 5.0))
        } else {
            (vanilla_base_wind, 0.0)
        };
        let bark_ids: Vec<AssetId<BarkMaterial>> = bark_mats.ids().collect();
        for id in bark_ids {
            if tracked_bark_ids.contains(&id) {
                continue;
            }
            let stale = bark_mats.get(id).is_some_and(|m| {
                m.extension.wind.wind != vanilla_wind
                    || (m.extension.wind.foliage_fx_3.w - vanilla_gust).abs() > 1e-4
            });
            if stale {
                if let Some(mut mat) = bark_mats.get_mut(id) {
                    let w = &mut mat.extension.wind;
                    w.previous_wind = w.wind;
                    w.change_frame.x = frame.0.wrapping_add(1);
                    w.wind = vanilla_wind;
                    w.foliage_fx_3.w = vanilla_gust;
                }
            }
        }
        if let Some(leaves) = leaf_mats.as_deref_mut() {
            let leaf_ids: Vec<AssetId<LeafMaterial>> = leaves.ids().collect();
            for id in leaf_ids {
                let stale = leaves.get(id).is_some_and(|m| {
                    m.extension.wind.wind != vanilla_wind
                        || (m.extension.wind.foliage_fx_3.w - vanilla_gust).abs() > 1e-4
                });
                if stale {
                    if let Some(mut mat) = leaves.get_mut(id) {
                        let w = &mut mat.extension.wind;
                        w.previous_wind = w.wind;
                        w.change_frame.x = frame.0.wrapping_add(1);
                        w.wind = vanilla_wind;
                        w.foliage_fx_3.w = vanilla_gust;
                    }
                }
            }
        }
        registry.had_vanilla_wind_override = any_zone_in_range;
    }

    registry
        .billboards
        .retain(|t| bb_mats.get(&t.handle).is_some());
    for entry in &registry.billboards {
        let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(
            entry.base_shader,
            &effective_tuning,
            Some(entry.impostor),
            0.0,
            auto_rain,
            auto_snow,
        );
        if let Some(mut mat) = bb_mats.get_mut(&entry.handle) {
            let w = &mut mat.extension.wind;
            w.foliage_fx_0 = fx0;
            w.foliage_fx_1 = fx1;
            w.foliage_fx_2 = fx2;
            w.foliage_fx_3 = fx3;
            w.foliage_emissive = em;
        }
    }
    registry.last_mat_counts = (
        registry.bark.len(),
        registry.billboards.len(),
        bark_mats.len(),
        leaf_mats.as_deref().map_or(0, |l| l.len()),
    );
}

/// Publish live worldspace, region, weather, wind, precipitation, altitude, and
/// calendar date into `FoliageBridge` so codemods calling `get_climate_state()` can
/// react to storms, snowlines, and seasons dynamically.
fn publish_foliage_climate(
    time: Res<Time>,
    mut accum: Local<f32>,
    foliage: Option<Res<FoliageBridge>>,
    world: Option<Res<crate::world::WorldData>>,
    sky: Option<Res<crate::sky::SkyState>>,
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
        game_hour: 12.0,
        game_day: 27,
        game_month: 8,
        game_year: 433,
        day_of_year: 239.0,
        ..Default::default()
    };

    if let Some(sky) = sky.as_deref() {
        let wv = crate::tree::wind_vector(sky);
        state.wind_direction = [wv.x, -wv.z];
        state.wind_speed = wv.w;
        state.weather_id = Some(sky.weather.form_id);
        state.weather_name = sky.weather.edid.clone().unwrap_or_default();
        state.region_name = sky.region().unwrap_or("").to_string();
        let cls = sky.weather.classification;
        state.is_raining = sky.raining() || (cls & 0x04) != 0;
        state.is_snowing = (cls & 0x08) != 0;
        state.precipitation = if state.is_raining || state.is_snowing {
            1.0
        } else {
            0.0
        };
        state.game_hour = sky.hour;
        let days = sky.days_passed.max(0.0);
        let doy = (239.0 + days).rem_euclid(365.0);
        state.day_of_year = doy;
        state.game_month = ((doy / 30.416) as u32).clamp(0, 11) + 1;
        state.game_day = ((doy % 30.416) as u32).clamp(0, 30) + 1;
        state.game_year = 433 + ((239.0 + days) / 365.0) as u32;
    }

    foliage.set_climate_state(state);
}

#[derive(Resource, Default)]
struct FoliageEpochSync {
    last_epoch: u64,
}

/// Invalidates tree, distant-billboard, grass, and flora caches whenever a mod adds,
/// releases, or clears foliage replacement rules.
#[allow(clippy::too_many_arguments)]
fn sync_foliage_epoch(
    mut commands: Commands,
    foliage: Option<Res<FoliageBridge>>,
    mut sync: ResMut<FoliageEpochSync>,
    mut registry: ResMut<FoliageLiveMaterialRegistry>,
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
    let epoch = foliage.epoch();
    if epoch == sync.last_epoch {
        return;
    }
    sync.last_epoch = epoch;
    registry.clear();
    if let Some(tc) = tree_cache.as_deref_mut() {
        tc.clear();
    }
    flora_cache.clear();
    if let Some(lod) = lod.as_deref_mut() {
        lod.trees.invalidate_overrides(&mut commands);
    }
    if let Some(gc) = grass_cache.as_deref_mut() {
        gc.clear_model_overrides();
    }
    if let Some(st) = streamer.as_deref_mut() {
        st.reload_exterior_cells(&mut commands);
    }
    if let Some(ring) = full_detail.as_deref_mut() {
        ring.reload_cells(&mut commands);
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
                    editor_id: b.edid.unwrap_or_default(),
                    model_path: b.model.unwrap_or_default(),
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

        let n_raw = raw_norm.and_then(|v| v.get(i).copied()).unwrap_or([0.0, 1.0, 0.0]);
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
    let colors = raw_col.filter(|c| c.len() == positions.len()).map(|c| c.to_vec());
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
        let w = (h.powf(exp) * wind_sway * 0.28).clamp(0.0, 2.5);
        sway_uvs.push([w, 1.0]);
    }
    if lo.x > hi.x {
        lo = Vec3::ZERO;
        hi = Vec3::ZERO;
    }
    let sway_pad = (total_height * 0.08 * wind_sway).max(8.0);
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
    variation: Option<fnv_codemod::foliage::VariationProfileSpec>,
    site: Option<fnv_codemod::foliage::SiteProfileSpec>,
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
            warn!(
                "codemod foliage[{mod_id}]: failed to load tree `{asset_path}`: {err}"
            );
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
        0.0,
    );
    let wind = WindParams {
        wind: Vec4::ZERO,
        motion: Vec4::new(
            base_motion.x * tuning.wind_strength_mult.clamp(0.0, 5.0),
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
            (std_mat.perceptual_roughness.max(0.65) + shader_effect.roughness_bias).clamp(0.08, 1.0);
        let mat = bark_materials.add(BarkMaterial {
            base: std_mat,
            extension: BarkWind { wind },
        });
        if let Some(reg) = reg_ref.as_deref_mut() {
            reg.bark.push(TrackedBarkMat {
                handle: mat.clone(),
                base_wind: wind_profile,
                base_shader: shader_effect,
                base_motion,
            });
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
        site,
        suppressed: false,
    })
}

/// Resolve a spatial-area or global tree override for `base` at `world_pos`.
pub fn resolve_tree_override_at(
    world: &crate::world::WorldData,
    base: u32,
    world_pos: [f32; 3],
    foliage: &FoliageBridge,
) -> Option<(u64, ResolvedTreeOverride)> {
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
    let region = region_name_at(world, world_pos);
    foliage.resolve_tree_at_with_handle(base, edid, model_path, world_pos, region)
}

/// True when a single-instance `hidden` override or a position-matched tree rule
/// (spatial area or global) explicitly suppresses this tree (`variants.is_empty()` and
/// no custom `billboard_texture`), so distant tree LOD (`treelod.rs`) omits its card.
pub fn is_tree_suppressed_at(
    world: &crate::world::WorldData,
    ref_id: u32,
    base: u32,
    world_pos: [f32; 3],
    foliage: &FoliageBridge,
) -> bool {
    if foliage.has_instance_overrides()
        && foliage
            .instance_override(world.world, ref_id)
            .is_some_and(|o| o.hidden)
    {
        return true;
    }
    if !foliage.has_tree_rules() {
        return false;
    }
    resolve_tree_override_at(world, base, world_pos, foliage)
        .is_some_and(|(_, ov)| ov.spec.variants.is_empty() && ov.spec.billboard_texture.is_none())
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

/// Build one or more `TreeVisual` variants from an already-resolved `TreeReplacementSpec`.
#[allow(clippy::too_many_arguments)]
pub fn build_tree_override_from_resolved(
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
            site: None,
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
            spec.site,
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
/// using global rules.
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
                ov.mod_id,
                ov.billboard_texture
            );
            return None;
        }
    };
    let decoded = match decode_bounded_png_rgba(&bytes, 2048) {
        Ok(decoded) => decoded,
        Err(err) => {
            warn!(
                "codemod foliage[{}]: billboard `{}` PNG decode failed: {err}",
                ov.mod_id,
                ov.billboard_texture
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
    let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(shader, &tuning, Some(impostor), 0.0, 0.0, 0.0);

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
        reg.billboards.push(TrackedBillboardMat {
            handle: mat.clone(),
            base_shader: shader,
            impostor,
        });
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
                ov.mod_id,
                ov.spec.mesh_asset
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

/// Cached decoded flora/shrub `.glb` overrides keyed by base `FLOR`/`STAT` FormID
/// (global) and `(base FormID, rule handle)` (spatial-area rules).
#[derive(Resource, Default)]
pub struct FloraOverrideCache {
    pub global: HashMap<u32, Option<Arc<FloraVisualSet>>>,
    pub area: HashMap<(u32, u64), Option<Arc<FloraVisualSet>>>,
}

impl FloraOverrideCache {
    pub fn clear(&mut self) {
        self.global.clear();
        self.area.clear();
    }
}

/// Whether a placed base record signature is eligible for generic
/// `FoliageKind::StaticFoliage` codemod replacement and live overrides
/// (covers static/movable trees, shrubs, cacti, and harvestable activators
/// across supported games and custom plugins).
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

/// Whether candidate ground height `wz` clears an optional cell water surface `water_z`.
#[inline]
fn is_above_water_plane(wz: f32, water_z: Option<f32>) -> bool {
    water_z.is_none_or(|w| wz > w + 4.0)
}

/// Attempt to spawn a codemod-overridden `FLOR`, `STAT`, `ACTI`, or `MSTT`
/// foliage replacement at `rt` (global rules only).
#[allow(clippy::too_many_arguments)]
fn try_spawn_flora_override_global(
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

/// Attempt to spawn a codemod-overridden `FLOR`, `STAT`, `ACTI`, or `MSTT`
/// foliage replacement at `rt`, honoring spatial-area and region rules at `world_pos`.
#[allow(clippy::too_many_arguments)]
pub fn try_spawn_flora_override_at(
    commands: &mut Commands,
    world: &crate::world::WorldData,
    parent: Entity,
    ref_id: u32,
    base: &BaseObject,
    world_pos: [f32; 3],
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
    if !foliage.has_area_rules() {
        return try_spawn_flora_override_global(
            commands,
            parent,
            ref_id,
            base,
            rt,
            extra,
            Some(foliage),
            bridge2a,
            cache,
            models,
            bark_materials,
            registry,
        );
    }
    let edid = base.edid.as_deref().unwrap_or("");
    let model_path = base.model.as_deref().unwrap_or("");
    let allow_wildcard = &base.sig == b"FLOR";
    let region = region_name_at(world, world_pos);
    let Some((rule_handle, ov)) = foliage.resolve_flora_at_with_handle(
        base.form_id,
        edid,
        model_path,
        world_pos,
        region,
        allow_wildcard,
    ) else {
        return false;
    };
    let key = (base.form_id, rule_handle);
    let set = if let Some(cached) = cache.area.get(&key) {
        cached.clone()
    } else {
        let built = build_flora_override_from_spec(
            base,
            &ov.mod_id,
            &ov.spec,
            foliage,
            bridge2a,
            models,
            bark_materials,
            registry,
        )
        .map(Arc::new);
        cache.area.insert(key, built.clone());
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
            pack_foliage_fx(shader, &tuning, None, wind_profile.gust_strength, 0.0, 0.0);
        let wind = WindParams {
            wind: Vec4::ZERO,
            motion: base_motion,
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
            if std_mat.perceptual_roughness < 0.55 {
                std_mat.perceptual_roughness = 0.85;
            }
            let mat = bark_materials.add(BarkMaterial {
                base: std_mat,
                extension: BarkWind { wind },
            });
            if let Some(reg) = reg_ref.as_deref_mut() {
                reg.bark.push(TrackedBarkMat {
                    handle: mat.clone(),
                    base_wind: wind_profile,
                    base_shader: shader,
                    base_motion,
                });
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

// ===========================================================================
// Procedural Terrain-Aware Scatter Zones
// ===========================================================================

#[derive(Resource, Default)]
struct FoliageScatterRuntime {
    last_epoch: u64,
    spawned_cells: HashMap<(i32, i32), Vec<Entity>>,
    visual_cache: HashMap<(u64, usize), Arc<TreeVisual>>,
}

/// Deterministic xorshift64 PRNG for procedural scatter placement.
#[inline]
fn next_u64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

#[inline]
fn next_f32(state: &mut u64) -> f32 {
    ((next_u64(state) >> 40) as f32) / ((1u32 << 24) as f32)
}

#[allow(clippy::too_many_arguments)]
fn sync_scatter_zones(
    mut commands: Commands,
    foliage: Option<Res<FoliageBridge>>,
    bridge2a: Option<Res<Phase2aBridge>>,
    world: Option<Res<crate::world::WorldData>>,
    streamer: Option<Res<crate::world::Streamer>>,
    mut rt: ResMut<FoliageScatterRuntime>,
    mut models: ModelCtx,
    mut bark_mats: ResMut<Assets<BarkMaterial>>,
    mut registry: ResMut<FoliageLiveMaterialRegistry>,
) {
    let (Some(foliage), Some(bridge2a), Some(world), Some(streamer)) =
        (foliage, bridge2a, world, streamer)
    else {
        return;
    };
    let epoch = foliage.scatter_epoch();
    if epoch != rt.last_epoch {
        rt.last_epoch = epoch;
        for (_, ents) in rt.spawned_cells.drain() {
            for e in ents {
                commands.entity(e).try_despawn();
            }
        }
        rt.visual_cache.clear();
    }
    if !foliage.has_scatter_zones() {
        return;
    }

    // Despawn scatter for cells that streamed out.
    let loaded_keys: HashSet<(i32, i32)> = streamer.loaded.keys().copied().collect();
    let stale: Vec<(i32, i32)> = rt
        .spawned_cells
        .keys()
        .copied()
        .filter(|k| !loaded_keys.contains(k))
        .collect();
    for k in stale {
        if let Some(ents) = rt.spawned_cells.remove(&k) {
            for e in ents {
                commands.entity(e).try_despawn();
            }
        }
    }

    let zones = foliage.scatter_zones();
    if zones.is_empty() {
        return;
    }
    let cur_ws_name = world
        .index
        .worldspaces
        .get(&world.world)
        .and_then(|w| w.edid.as_deref())
        .unwrap_or("");
    let excludes: Vec<&ScatterZoneSpec> = zones
        .iter()
        .filter(|z| z.spec.exclude)
        .map(|z| &z.spec)
        .collect();
    let cell_size = fnv_world::CELL_SIZE;
    let tuning = foliage.tuning();

    for (&grid, &cell_entity) in &streamer.loaded {
        if rt.spawned_cells.contains_key(&grid) {
            continue;
        }
        let mut ents = Vec::new();
        let matching: Vec<_> = zones
            .iter()
            .filter(|z| {
                !z.spec.exclude
                    && z.spec.density_per_cell > 0
                    && !z.spec.variants.is_empty()
                    && z.spec
                        .worldspace
                        .as_deref()
                        .is_none_or(|ws| ws.eq_ignore_ascii_case(cur_ws_name))
                    && z.spec.shape.intersects_cell(grid.0, grid.1, cell_size)
            })
            .collect();
        if matching.is_empty() {
            rt.spawned_cells.insert(grid, ents);
            continue;
        }
        let Some(surface) = world.land_surface(grid) else {
            rt.spawned_cells.insert(grid, ents);
            continue;
        };
        let cell_min_x = grid.0 as f32 * cell_size;
        let cell_min_y = grid.1 as f32 * cell_size;
        let ws_water = world
            .index
            .worldspaces
            .get(&world.world)
            .and_then(|w| w.default_water_height);
        let cell_water_z = world
            .grid_cell(grid)
            .filter(|c| c.has_water())
            .and_then(|c| c.water_surface(ws_water));

        for zone in matching {
            let spec = &zone.spec;
            let mut rng = ((grid.0 as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ (grid.1 as i64 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
                ^ (spec.seed as u64).wrapping_mul(0x94D0_49BB_1331_11EB)
                ^ zone.handle)
                | 1;

            let min_sp2 = spec.min_spacing * spec.min_spacing;
            let mut placed_xy: Vec<(f32, f32)> = Vec::new();
            let attempts = (spec.density_per_cell as usize) * 3;

            for _ in 0..attempts {
                if placed_xy.len() >= spec.density_per_cell as usize {
                    break;
                }
                let lx = next_f32(&mut rng) * cell_size;
                let ly = next_f32(&mut rng) * cell_size;
                let wx = cell_min_x + lx;
                let wy = cell_min_y + ly;
                if !spec.shape.contains_xy(wx, wy) {
                    continue;
                }
                if excludes.iter().any(|ex| {
                    (!matches!(ex.kind, FoliageKind::Grass)
                        || matches!(spec.kind, FoliageKind::Grass))
                        && ex.shape.contains_xy(wx, wy)
                }) {
                    continue;
                }
                if placed_xy
                    .iter()
                    .any(|&(px, py)| (px - wx).powi(2) + (py - wy).powi(2) < min_sp2)
                {
                    continue;
                }
                let Some(wz) = surface.height_at(lx, ly) else {
                    continue;
                };
                if !is_above_water_plane(wz, cell_water_z) {
                    continue;
                }
                if wz < spec.elevation_min || wz > spec.elevation_max {
                    continue;
                }
                let normal = surface
                    .normal_at(lx, ly)
                    .map(Vec3::from_array)
                    .unwrap_or(Vec3::Z)
                    .normalize_or_zero();
                let slope_deg = normal.z.clamp(-1.0, 1.0).acos().to_degrees();
                if slope_deg < spec.slope_min_deg || slope_deg > spec.slope_max_deg {
                    continue;
                }

                let vi = (next_u64(&mut rng) as usize) % spec.variants.len();
                let visual = if let Some(v) = rt.visual_cache.get(&(zone.handle, vi)) {
                    v.clone()
                } else {
                    let lod1 = spec
                        .lod1_variants
                        .get(vi)
                        .or_else(|| spec.lod1_variants.first())
                        .map(|s| s.as_str());
                    let lod2 = spec
                        .lod2_variants
                        .get(vi)
                        .or_else(|| spec.lod2_variants.first())
                        .map(|s| s.as_str());
                    let built = load_tree_variant_visual(
                        &bridge2a,
                        &zone.mod_id,
                        &spec.variants[vi],
                        lod1,
                        spec.lod1_distance,
                        lod2,
                        spec.lod2_distance,
                        spec.base_height,
                        true,
                        spec.scale,
                        spec.z_offset,
                        spec.wind.unwrap_or_default(),
                        spec.shader
                            .unwrap_or_else(|| ShaderPreset::Realism.defaults()),
                        &tuning,
                        spec.variation,
                        spec.site,
                        spec.alpha_cutoff,
                        std::f32::consts::TAU / 4.0,
                        std::f32::consts::TAU,
                        &mut models,
                        &mut bark_mats,
                        Some(&mut registry),
                    );
                    let Some(vis) = built.map(Arc::new) else {
                        continue;
                    };
                    rt.visual_cache.insert((zone.handle, vi), vis.clone());
                    vis
                };

                placed_xy.push((wx, wy));
                let yaw = next_f32(&mut rng) * std::f32::consts::TAU;
                let mut rot = Quat::from_rotation_z(yaw);
                if let Some(site) = spec.site {
                    if site.slope_align > 0.01 {
                        let align = Quat::from_rotation_arc(Vec3::Z, normal);
                        rot = Quat::IDENTITY.slerp(align, site.slope_align) * rot;
                    }
                }
                let mat = Mat4::from_rotation_translation(rot, Vec3::new(wx, wy, wz));
                let root = commands
                    .spawn((Transform::IDENTITY, GlobalTransform::IDENTITY, Visibility::Inherited))
                    .id();
                commands.entity(cell_entity).add_child(root);
                crate::tree::spawn(&mut commands, root, &visual, mat, ());
                ents.push(root);
            }
        }
        rt.spawned_cells.insert(grid, ents);
    }
}

// ===========================================================================
// Live Painted Foliage Instances (Codemod API + In-Game Foliage Studio)
// ===========================================================================

struct SpawnedPainted {
    root: Entity,
    mover: Entity,
    asset_key: (String, String, u32),
    base_bounds: (f32, f32),
}

#[derive(Resource, Default)]
struct FoliagePaintedRuntime {
    last_epoch: u64,
    spawned: HashMap<u64, SpawnedPainted>,
    visual_cache: HashMap<(String, String, u32), Arc<TreeVisual>>,
}

#[allow(clippy::too_many_arguments)]
fn sync_painted_instances(
    mut commands: Commands,
    foliage: Option<Res<FoliageBridge>>,
    bridge2a: Option<Res<Phase2aBridge>>,
    mut rt: ResMut<FoliagePaintedRuntime>,
    mut models: ModelCtx,
    mut bark_mats: ResMut<Assets<BarkMaterial>>,
    mut registry: ResMut<FoliageLiveMaterialRegistry>,
    mut movers: Query<(&mut Transform, &mut Visibility, Option<&mut PaintedFoliageRef>)>,
) {
    let (Some(foliage), Some(bridge2a)) = (foliage, bridge2a) else {
        return;
    };
    let epoch = foliage.paint_epoch();
    if epoch == rt.last_epoch {
        return;
    }
    rt.last_epoch = epoch;

    let instances = foliage.painted_instances();
    let active_handles: HashSet<u64> = instances.iter().map(|i| i.handle).collect();
    let stale: Vec<u64> = rt
        .spawned
        .keys()
        .copied()
        .filter(|h| !active_handles.contains(h))
        .collect();
    for h in stale {
        if let Some(sp) = rt.spawned.remove(&h) {
            commands.entity(sp.root).try_despawn();
        }
    }

    let tuning = foliage.tuning();
    for inst in instances {
        let spec: &PaintedInstanceSpec = &inst.spec;
        let cache_key = (
            inst.mod_id.clone(),
            spec.asset_path.clone(),
            (spec.base_height.round() as u32),
        );
        let rot = Quat::from_euler(EulerRot::ZXY, spec.yaw_rad, spec.pitch_rad, spec.roll_rad);
        let desired_tf = Transform {
            translation: Vec3::from_array(spec.position),
            rotation: rot,
            scale: Vec3::splat(spec.scale),
        };
        let desired_vis = if spec.visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };

        if let Some(existing) = rt.spawned.get(&inst.handle) {
            if existing.asset_key == cache_key {
                // Live in-place move / rotate / scale / visibility with zero respawn flicker!
                if let Ok((mut tf, mut vis, mut pref)) = movers.get_mut(existing.mover) {
                    if *tf != desired_tf {
                        *tf = desired_tf;
                    }
                    vis.set_if_neq(desired_vis);
                    if let Some(ref mut p) = pref {
                        let s = spec.scale.abs().max(0.1);
                        p.approx_radius = existing.base_bounds.0 * s;
                        p.approx_height = existing.base_bounds.1 * s;
                    }
                }
                continue;
            }
            let old_root = existing.root;
            rt.spawned.remove(&inst.handle);
            commands.entity(old_root).try_despawn();
        }

        let visual = if let Some(v) = rt.visual_cache.get(&cache_key) {
            v.clone()
        } else {
            let built = load_tree_variant_visual(
                &bridge2a,
                &inst.mod_id,
                &spec.asset_path,
                spec.lod1_asset.as_deref(),
                DEFAULT_LOD1_DISTANCE,
                spec.lod2_asset.as_deref(),
                DEFAULT_LOD2_DISTANCE,
                spec.base_height,
                true,
                1.0,
                -4.0,
                spec.wind.unwrap_or_default(),
                spec.shader
                    .unwrap_or_else(|| ShaderPreset::Realism.defaults()),
                &tuning,
                None,
                None,
                spec.alpha_cutoff,
                std::f32::consts::TAU / 4.0,
                std::f32::consts::TAU,
                &mut models,
                &mut bark_mats,
                Some(&mut registry),
            );
            let Some(vis) = built.map(Arc::new) else {
                continue;
            };
            rt.visual_cache.insert(cache_key.clone(), vis.clone());
            vis
        };

        let base_bounds = tree_visual_approx_bounds(&visual);
        let scale_abs = spec.scale.abs().max(0.1);
        let bevy_root = crate::world::game_to_bevy();
        let mover = commands
            .spawn((
                desired_tf,
                GlobalTransform::IDENTITY,
                desired_vis,
                PaintedFoliageRef {
                    handle: inst.handle,
                    mod_id: inst.mod_id.clone(),
                    asset_path: spec.asset_path.clone(),
                    approx_radius: base_bounds.0 * scale_abs,
                    approx_height: base_bounds.1 * scale_abs,
                },
            ))
            .id();
        let root = commands
            .spawn((bevy_root, GlobalTransform::IDENTITY, Visibility::Inherited))
            .add_child(mover)
            .id();
        crate::tree::spawn(&mut commands, mover, &visual, Mat4::IDENTITY, ());
        rt.spawned.insert(
            inst.handle,
            SpawnedPainted {
                root,
                mover,
                asset_key: cache_key,
                base_bounds,
            },
        );
    }
}

// ===========================================================================
// Single-Tree Instance Overrides (In-Place 60 Hz Transform / Hide / Swap)
// ===========================================================================

#[derive(Resource, Default)]
pub struct InstanceSwapRuntime {
    last_epoch: u64,
    applied: HashMap<Entity, (String, TreeReplacementSpec)>,
    last_hidden: BTreeSet<(u32, u32)>,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn sync_instance_overrides(
    mut commands: Commands,
    world: Option<Res<crate::world::WorldData>>,
    mut trees: crate::tree::TreeCtx,
    mut models: ModelCtx,
    mut swap_rt: ResMut<InstanceSwapRuntime>,
    mut emittance: Option<ResMut<crate::emittance::EmittanceState>>,
    streamer: Option<Res<crate::world::Streamer>>,
    mut ring: Option<ResMut<crate::full_detail::FullDetailRing>>,
    mut lod: Option<ResMut<crate::lod::LodState>>,
    mut refs: Query<(
        Entity,
        &WorldFoliageRef,
        Option<&WorldFoliageOrigin>,
        Has<nvf_play::DrawOnly>,
        &mut Transform,
        &mut Visibility,
        Option<&Children>,
        Option<&AppliedInstanceReplacement>,
    )>,
) {
    let Some(epoch) = trees.foliage_bridge().map(|f| f.instance_epoch()) else {
        return;
    };
    if epoch == swap_rt.last_epoch {
        return;
    }
    swap_rt.last_epoch = epoch;

    if let Some(foliage) = trees.foliage_bridge() {
        let cur_hidden: BTreeSet<(u32, u32)> = foliage
            .instance_overrides()
            .into_iter()
            .filter(|ov| ov.hidden)
            .map(|ov| (ov.worldspace_id, ov.ref_id))
            .collect();
        if cur_hidden != swap_rt.last_hidden {
            swap_rt.last_hidden = cur_hidden;
            if let Some(lod) = lod.as_deref_mut() {
                lod.trees.invalidate_overrides(&mut commands);
            }
        }
    }

    let mut alive = HashSet::new();
    let mut ring_meshes_changed = false;
    for (entity, wref, origin_comp, is_ring, mut tf, mut vis, children, applied_comp) in &mut refs {
        alive.insert(entity);
        let ov = trees
            .foliage_bridge()
            .and_then(|f| f.instance_override(wref.worldspace_id, wref.ref_id));

        if let Some(a) = applied_comp {
            swap_rt
                .applied
                .entry(entity)
                .or_insert_with(|| (a.mod_id.clone(), a.spec.clone()));
        }

        let cell_origin = origin_comp.map_or(Vec3::ZERO, |o| o.cell_origin);
        let default_rot = origin_comp.map_or_else(
            || Quat::from_euler(EulerRot::ZXY, wref.origin_rot.x, wref.origin_rot.y, wref.origin_rot.z),
            |o| o.vanilla_rot,
        );

        let desired_pos = ov
            .as_ref()
            .and_then(|o| o.position_override)
            .map(Vec3::from_array)
            .unwrap_or(wref.origin_pos);
        let desired_rot = ov
            .as_ref()
            .and_then(|o| o.rotation_override)
            .map(|e| Quat::from_euler(EulerRot::ZXY, e[0], e[1], e[2]))
            .unwrap_or(default_rot);
        let desired_scale = ov
            .as_ref()
            .and_then(|o| o.scale_override)
            .unwrap_or(wref.origin_scale);
        let desired_vis = if ov.as_ref().is_some_and(|o| o.hidden) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };

        let desired_tf = Transform {
            translation: desired_pos - cell_origin,
            rotation: desired_rot,
            scale: Vec3::splat(desired_scale),
        };
        if *tf != desired_tf {
            *tf = desired_tf;
        }
        vis.set_if_neq(desired_vis);

        let desired_repl: Option<(String, TreeReplacementSpec)> = ov.as_ref().and_then(|o| {
            let spec = o.replacement.as_ref()?;
            let mod_id = o
                .replacement_mod_id
                .clone()
                .unwrap_or_else(|| crate::foliage_live_link::LIVE_LINK_MOD_ID.to_string());
            Some((mod_id, spec.clone()))
        });
        let current_repl = swap_rt.applied.get(&entity).cloned();
        if desired_repl == current_repl {
            continue;
        }

        match desired_repl {
            Some((mod_id, spec)) => {
                let built = world.as_deref().and_then(|w| {
                    trees.build_instance_replacement(
                        w,
                        wref.base_id,
                        wref.ref_id,
                        &mod_id,
                        &spec,
                        &mut models,
                    )
                });
                let Some(vis_tree) = built else {
                    warn!(
                        "codemod foliage[{mod_id}]: instance replacement failed for ref {:08X}",
                        wref.ref_id
                    );
                    continue;
                };
                if let Some(ch) = children {
                    for child in ch.iter() {
                        commands.entity(child).try_despawn();
                    }
                }
                if is_ring {
                    crate::tree::spawn_with_seed(
                        &mut commands,
                        entity,
                        &vis_tree,
                        Mat4::IDENTITY,
                        wref.origin_pos,
                        (nvf_play::RefVisual(wref.ref_id), nvf_play::DrawOnly),
                    );
                    ring_meshes_changed = true;
                } else {
                    crate::tree::spawn_with_seed(
                        &mut commands,
                        entity,
                        &vis_tree,
                        Mat4::IDENTITY,
                        wref.origin_pos,
                        nvf_play::RefVisual(wref.ref_id),
                    );
                }
                commands.entity(entity).insert(AppliedInstanceReplacement {
                    mod_id: mod_id.clone(),
                    spec: spec.clone(),
                });
                swap_rt.applied.insert(entity, (mod_id, spec));
            }
            None => {
                if let Some(ch) = children {
                    for child in ch.iter() {
                        commands.entity(child).try_despawn();
                    }
                }
                if is_ring {
                    ring_meshes_changed = true;
                }
                swap_rt.applied.remove(&entity);
                commands
                    .entity(entity)
                    .remove::<AppliedInstanceReplacement>();
                if let Some(w) = world.as_deref() {
                    match wref.kind {
                        FoliageKind::Tree => {
                            let base_opt = base_object(w.lo, w.schema, wref.base_id);
                            let is_spt = base_opt.as_ref().is_some_and(BaseObject::is_speedtree);
                            let has_rules = trees.foliage_bridge().is_some_and(|f| f.has_tree_rules());
                            let mut spawned = false;
                            if is_spt || has_rules {
                                if let Some(v) = trees.visual_for_ref_at(
                                    w,
                                    wref.base_id,
                                    wref.ref_id,
                                    wref.origin_pos.to_array(),
                                    &mut models,
                                ) {
                                    if is_ring {
                                        crate::tree::spawn_with_seed(
                                            &mut commands,
                                            entity,
                                            &v,
                                            Mat4::IDENTITY,
                                            wref.origin_pos,
                                            (nvf_play::RefVisual(wref.ref_id), nvf_play::DrawOnly),
                                        );
                                    } else {
                                        crate::tree::spawn_with_seed(
                                            &mut commands,
                                            entity,
                                            &v,
                                            Mat4::IDENTITY,
                                            wref.origin_pos,
                                            nvf_play::RefVisual(wref.ref_id),
                                        );
                                    }
                                    spawned = true;
                                }
                            }
                            if !spawned && is_spt {
                                if let Some((mesh, mat)) =
                                    crate::world::billboard(w, wref.base_id, &mut models)
                                {
                                    if is_ring {
                                        commands.entity(entity).with_child((
                                            Mesh3d(mesh),
                                            MeshMaterial3d(mat),
                                            Transform::IDENTITY,
                                            crate::world::TreeBillboard,
                                            nvf_play::RefVisual(wref.ref_id),
                                            nvf_play::DrawOnly,
                                        ));
                                    } else {
                                        commands.entity(entity).with_child((
                                            Mesh3d(mesh),
                                            MeshMaterial3d(mat),
                                            Transform::IDENTITY,
                                            crate::world::TreeBillboard,
                                            nvf_play::RefVisual(wref.ref_id),
                                        ));
                                    }
                                    spawned = true;
                                }
                            }
                            if !spawned {
                                if let (Some(base), Some(p), Some(emit)) = (
                                    base_opt,
                                    w.index.placement(w.lo, w.schema, wref.ref_id),
                                    emittance.as_deref_mut(),
                                ) {
                                    // Non-SpeedTree (.nif) TREE fallback (used heavily in FNV/FO3).
                                    let empty_hide: &[String] = &[];
                                    let hide = streamer
                                        .as_deref()
                                        .map_or(empty_hide, |s| s.hide.as_slice());
                                    let mut scratch = crate::world::StreamStats::default();
                                    let spawn_mode = if is_ring {
                                        crate::world::SpawnMode::Scenery
                                    } else {
                                        crate::world::SpawnMode::Full
                                    };
                                    crate::world::spawn_model(
                                        &mut commands,
                                        entity,
                                        w,
                                        &p,
                                        wref.ref_id,
                                        &base,
                                        bevy::math::Affine3A::IDENTITY,
                                        &mut models,
                                        emit,
                                        hide,
                                        &mut scratch,
                                        spawn_mode,
                                        false,
                                    );
                                }
                            }
                        }
                        FoliageKind::Flora | FoliageKind::StaticFoliage => {
                            if let Some(base) = base_object(w.lo, w.schema, wref.base_id) {
                                let spawned_ov = trees.try_spawn_flora_override_at(
                                    &mut commands,
                                    w,
                                    entity,
                                    wref.ref_id,
                                    &base,
                                    wref.origin_pos.to_array(),
                                    Mat4::IDENTITY,
                                    nvf_play::RefVisual(wref.ref_id),
                                    &mut models,
                                );
                                if !spawned_ov {
                                    if let (Some(p), Some(emit)) = (
                                        w.index.placement(w.lo, w.schema, wref.ref_id),
                                        emittance.as_deref_mut(),
                                    ) {
                                        let empty_hide: &[String] = &[];
                                        let hide = streamer
                                            .as_deref()
                                            .map_or(empty_hide, |s| s.hide.as_slice());
                                        let mut scratch = crate::world::StreamStats::default();
                                        crate::world::spawn_model(
                                            &mut commands,
                                            entity,
                                            w,
                                            &p,
                                            wref.ref_id,
                                            &base,
                                            bevy::math::Affine3A::IDENTITY,
                                            &mut models,
                                            emit,
                                            hide,
                                            &mut scratch,
                                            crate::world::SpawnMode::Full,
                                            false,
                                        );
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    swap_rt.applied.retain(|e, _| alive.contains(e));
    if ring_meshes_changed {
        if let Some(ring) = ring.as_deref_mut() {
            ring.reapply_fades();
        }
    }
}

// ===========================================================================
// True In-Engine Binary Live Mesh Hot-Swap (Zero Despawn / Zero Flicker)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct LiveMeshPartInput {
    pub name: String,
    pub is_leaf: bool,
    pub positions: Vec<[f32; 3]>,     // glTF/Three.js metres (+Y up)
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub wind: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub albedo_hash: u64,            // 0 = keep existing texture
    pub albedo_rgba: Option<(u32, u32, Vec<u8>)>,
    pub normal_hash: u64,
    pub normal_rgba: Option<(u32, u32, Vec<u8>)>,
    pub roughness: f32,
    pub alpha_cutoff: f32,
}

#[derive(Clone, Debug)]
pub struct LiveMeshUpdate {
    pub slot_id: String,
    pub position: [f32; 3],          // game space (x, y, z_up)
    pub yaw_rad: f32,
    pub pitch_rad: f32,
    pub roll_rad: f32,
    pub scale: f32,
    pub target_height_game: f32,     // <= 0 uses natural height_m * 70.0
    pub visible: bool,
    pub parts: Vec<LiveMeshPartInput>,
}

pub type LiveMeshTransformUpdate = (String, [f32; 3], f32, f32, f32, f32, bool);

#[derive(Resource, Default)]
pub struct LiveMeshQueue {
    pub pending: Vec<LiveMeshUpdate>,
    pub remove_slots: Vec<String>,
    pub transform_only: Vec<LiveMeshTransformUpdate>,
}

#[derive(Component)]
struct LiveMeshMover;

#[derive(Component)]
struct LiveMeshPart;

struct LiveMeshSlotPart {
    entity: Entity,
    mesh: Handle<Mesh>,
    material: Handle<BarkMaterial>,
    albedo_hash: u64,
    normal_hash: u64,
    roughness: f32,
    alpha_cutoff: f32,
    is_leaf: bool,
    height_game: f32,
}

struct LiveMeshSlot {
    root: Entity,
    mover: Entity,
    parts: Vec<LiveMeshSlotPart>,
}

#[derive(Resource, Default)]
pub struct LiveMeshRuntime {
    slots: HashMap<String, LiveMeshSlot>,
    albedo_cache: HashMap<u64, Handle<Image>>,
    normal_cache: HashMap<u64, Handle<Image>>,
}

fn empty_live_mesh() -> (Mesh, Aabb, bool) {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; 3]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32; 2]; 3]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.0f32, 1.0]; 3]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[1.0f32; 4]; 3]);
    mesh.insert_indices(Indices::U32(vec![0, 1, 2]));
    (mesh, Aabb::from_min_max(Vec3::ZERO, Vec3::ZERO), true)
}

fn build_live_part_mesh(
    part: &LiveMeshPartInput,
    min_z_m: f32,
    unit_scale: f32,
    total_height_game: f32,
) -> (Mesh, Aabb, bool) {
    let n = part.positions.len();
    if n == 0 || part.indices.is_empty() {
        return empty_live_mesh();
    }

    let max_idx = n as u32;
    let indices: Vec<u32> = if part.indices.iter().all(|&ix| ix < max_idx) {
        part.indices.clone()
    } else {
        part.indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|tri| tri[0] < max_idx && tri[1] < max_idx && tri[2] < max_idx)
            .flatten()
            .copied()
            .collect()
    };
    if indices.is_empty() {
        return empty_live_mesh();
    }

    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    let mut positions = Vec::with_capacity(n);
    let mut normals = Vec::with_capacity(n);
    let mut sway_uvs = Vec::with_capacity(n);
    let has_normals = part.normals.len() == n;
    let has_wind = part.wind.len() == n;
    let h_denom = total_height_game.max(1.0);

    for (i, &raw_pos) in part.positions.iter().enumerate() {
        let gp = gltf_to_game_vec3(raw_pos);
        let x = gp.x * unit_scale;
        let y = gp.y * unit_scale;
        let z = (gp.z - min_z_m) * unit_scale;
        let pt = Vec3::new(x, y, z);
        lo = lo.min(pt);
        hi = hi.max(pt);
        positions.push([x, y, z]);

        let nrm = if has_normals {
            let gn = gltf_to_game_vec3(part.normals[i]).normalize_or_zero();
            if gn.length_squared() > 0.0 {
                gn.to_array()
            } else {
                [0.0, 0.0, 1.0]
            }
        } else {
            [0.0, 0.0, 1.0]
        };
        normals.push(nrm);

        let sway = if has_wind {
            let w = part.wind[i];
            let primary = (w[0] as f32 / 255.0) * 0.35;
            let secondary = if part.is_leaf {
                (w[1] as f32 / 255.0) * 0.14
            } else {
                (w[1] as f32 / 255.0) * 0.06
            };
            (primary + secondary).clamp(0.0, 2.5)
        } else {
            let h = (z / h_denom).clamp(0.0, 1.5);
            (h.powf(1.5) * 0.28).clamp(0.0, 2.5)
        };
        sway_uvs.push([sway, 1.0]);
    }

    if lo.x > hi.x {
        lo = Vec3::ZERO;
        hi = Vec3::ZERO;
    }
    let sway_pad = (total_height_game * 0.08).max(8.0);
    let aabb = Aabb::from_min_max(
        lo - Vec3::new(sway_pad, sway_pad, 2.0),
        hi + Vec3::new(sway_pad, sway_pad, 2.0),
    );

    let uvs = if part.uvs.len() == n {
        part.uvs.clone()
    } else {
        vec![[0.0, 0.0]; n]
    };
    let colors = if part.colors.len() == n {
        part.colors.clone()
    } else {
        vec![[1.0, 1.0, 1.0, 1.0]; n]
    };

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, sway_uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    (mesh, aabb, false)
}

#[allow(clippy::too_many_arguments)]
fn upload_live_texture(
    cache: &mut HashMap<u64, Handle<Image>>,
    images: &mut Assets<Image>,
    hash: u64,
    rgba: Option<&(u32, u32, Vec<u8>)>,
    is_srgb: bool,
    is_leaf: bool,
    is_normal: bool,
    alpha_cutoff: f32,
) -> Option<Handle<Image>> {
    if let Some(existing) = (hash != 0).then(|| cache.get(&hash)).flatten() {
        return Some(existing.clone());
    }
    let (w, h, bytes) = rgba?;
    if *w == 0 || *h == 0 || *w > 4096 || *h > 4096 {
        return None;
    }
    let expected = (*w as usize).checked_mul(*h as usize)?.checked_mul(4)?;
    if bytes.len() != expected {
        return None;
    }
    let mip_kind = if is_normal {
        MipKind::NormalMap
    } else if is_leaf || alpha_cutoff > 0.0 {
        let cutoff_u8 = (alpha_cutoff.clamp(0.05, 0.95) * 255.0).round() as u8;
        MipKind::AlphaMask { cutoff_u8 }
    } else {
        MipKind::ColorSrgb
    };
    let raw = DecodedRawRgba {
        width: *w,
        height: *h,
        rgba: bytes.clone(),
    };
    let img =
        build_mipmapped_gltf_image(&raw, is_srgb, mip_kind, GltfSamplerKey::default()).ok()?;
    let handle = images.add(img);
    if hash != 0 {
        cache.insert(hash, handle.clone());
    }
    Some(handle)
}

fn live_alpha_mode(is_leaf: bool, alpha_cutoff: f32) -> AlphaMode {
    if is_leaf || alpha_cutoff > 0.0 {
        let c = if alpha_cutoff > 0.0 {
            alpha_cutoff.clamp(0.01, 0.99)
        } else {
            0.42
        };
        AlphaMode::Mask(c)
    } else {
        AlphaMode::Opaque
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_live_mesh_slots(
    mut commands: Commands,
    mut queue: ResMut<LiveMeshQueue>,
    mut rt: ResMut<LiveMeshRuntime>,
    foliage: Option<Res<FoliageBridge>>,
    sky: Option<Res<crate::sky::SkyState>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut bark_mats: ResMut<Assets<BarkMaterial>>,
    mut registry: ResMut<FoliageLiveMaterialRegistry>,
    mut movers: Query<(&mut Transform, &mut Visibility), (With<LiveMeshMover>, Without<LiveMeshPart>)>,
    mut part_q: Query<(&mut Aabb, &mut Visibility), (With<LiveMeshPart>, Without<LiveMeshMover>)>,
) {
    if queue.remove_slots.is_empty()
        && queue.pending.is_empty()
        && queue.transform_only.is_empty()
    {
        return;
    }

    // 1. Remove requested slots cleanly.
    for slot_id in queue.remove_slots.drain(..) {
        if let Some(slot) = rt.slots.remove(&slot_id) {
            commands.entity(slot.root).try_despawn();
        }
    }

    // 2. Process pending binary live mesh updates.
    if !queue.pending.is_empty() {
        let pending: Vec<LiveMeshUpdate> = std::mem::take(&mut queue.pending);

        // Pre-cache any hashed texture payloads across all queued updates so coalescing
        // multiple frames for the same slot never drops an earlier frame's texture upload.
        for upd in &pending {
            for part in &upd.parts {
                if part.albedo_hash != 0 && part.albedo_rgba.is_some() {
                    let _ = upload_live_texture(
                        &mut rt.albedo_cache,
                        &mut images,
                        part.albedo_hash,
                        part.albedo_rgba.as_ref(),
                        true,
                        part.is_leaf,
                        false,
                        part.alpha_cutoff,
                    );
                }
                if part.normal_hash != 0 && part.normal_rgba.is_some() {
                    let _ = upload_live_texture(
                        &mut rt.normal_cache,
                        &mut images,
                        part.normal_hash,
                        part.normal_rgba.as_ref(),
                        false,
                        false,
                        true,
                        0.0,
                    );
                }
            }
        }

        // Keep only the newest update per slot_id in this frame.
        let mut last_idx_by_slot: HashMap<String, usize> = HashMap::new();
        for (i, upd) in pending.iter().enumerate() {
            last_idx_by_slot.insert(upd.slot_id.clone(), i);
        }

        let tuning = foliage
            .as_deref()
            .map(|f| f.tuning())
            .unwrap_or_default();
        let mut live_wind = sky
            .as_deref()
            .map(crate::tree::wind_vector)
            .unwrap_or(Vec4::new(1.0, 0.0, 0.0, 0.25));
        live_wind.w = (live_wind.w * tuning.wind_strength_mult).clamp(0.0, 3.0);

        for (i, upd) in pending.into_iter().enumerate() {
            if last_idx_by_slot.get(&upd.slot_id) != Some(&i) {
                continue;
            }

            // Compute height bounds in glTF/Three.js metres (+Y up => game +Z).
            let mut min_z_m = f32::MAX;
            let mut max_z_m = f32::MIN;
            for p in &upd.parts {
                for pos in &p.positions {
                    let gz = pos[1];
                    if gz < min_z_m {
                        min_z_m = gz;
                    }
                    if gz > max_z_m {
                        max_z_m = gz;
                    }
                }
            }
            if min_z_m > max_z_m {
                min_z_m = 0.0;
                max_z_m = 1.0;
            }
            let raw_height_m = (max_z_m - min_z_m).max(1e-3);
            let unit_scale = if upd.target_height_game > 0.0 {
                upd.target_height_game / raw_height_m
            } else {
                70.0
            };
            let total_height_game = (raw_height_m * unit_scale).max(1.0);

            let desired_tf = Transform {
                translation: Vec3::from_array(upd.position),
                rotation: Quat::from_euler(EulerRot::ZXY, upd.yaw_rad, upd.pitch_rad, upd.roll_rad),
                scale: Vec3::splat(upd.scale.max(0.01)),
            };
            let desired_vis = if upd.visible {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };

            let can_hotswap = rt
                .slots
                .get(&upd.slot_id)
                .is_some_and(|s| s.parts.len() == upd.parts.len());

            if can_hotswap {
                // IN-PLACE GPU HOT-SWAP: mutate existing Mesh handles & Aabbs with ZERO despawn!
                let LiveMeshRuntime {
                    slots,
                    albedo_cache,
                    normal_cache,
                } = &mut *rt;
                let slot = slots.get_mut(&upd.slot_id).expect("checked above");
                if let Ok((mut tf, mut vis)) = movers.get_mut(slot.mover) {
                    if *tf != desired_tf {
                        *tf = desired_tf;
                    }
                    vis.set_if_neq(desired_vis);
                } else {
                    commands.entity(slot.mover).insert((desired_tf, desired_vis));
                }

                for (slot_part, part_in) in slot.parts.iter_mut().zip(upd.parts.iter()) {
                    let (new_mesh, new_aabb, is_empty) =
                        build_live_part_mesh(part_in, min_z_m, unit_scale, total_height_game);
                    let mut pending_mesh = Some(new_mesh);
                    if let Some(mut existing) = meshes.get_mut(&slot_part.mesh) {
                        if let Some(m) = pending_mesh.take() {
                            *existing = m;
                        }
                    }
                    if let Some(m) = pending_mesh {
                        let new_h = meshes.add(m);
                        slot_part.mesh = new_h.clone();
                        commands.entity(slot_part.entity).insert(Mesh3d(new_h));
                    }

                    let part_vis = if is_empty {
                        Visibility::Hidden
                    } else {
                        Visibility::Inherited
                    };
                    if let Ok((mut aabb, mut vis)) = part_q.get_mut(slot_part.entity) {
                        *aabb = new_aabb;
                        vis.set_if_neq(part_vis);
                    } else {
                        commands.entity(slot_part.entity).insert((new_aabb, part_vis));
                    }

                    let eff_rough = if part_in.roughness > 0.0 && part_in.roughness.is_finite() {
                        part_in.roughness.clamp(0.08, 1.0)
                    } else {
                        0.85
                    };
                    let eff_cutoff = if part_in.alpha_cutoff > 0.0 && part_in.alpha_cutoff.is_finite() {
                        part_in.alpha_cutoff.clamp(0.01, 0.99)
                    } else {
                        0.0
                    };

                    let new_albedo = if part_in.albedo_hash != 0
                        && part_in.albedo_hash != slot_part.albedo_hash
                    {
                        upload_live_texture(
                            albedo_cache,
                            &mut images,
                            part_in.albedo_hash,
                            part_in.albedo_rgba.as_ref(),
                            true,
                            part_in.is_leaf,
                            false,
                            eff_cutoff,
                        )
                    } else if part_in.albedo_hash == 0 && part_in.albedo_rgba.is_some() {
                        upload_live_texture(
                            albedo_cache,
                            &mut images,
                            0,
                            part_in.albedo_rgba.as_ref(),
                            true,
                            part_in.is_leaf,
                            false,
                            eff_cutoff,
                        )
                    } else {
                        None
                    };

                    let new_normal = if part_in.normal_hash != 0
                        && part_in.normal_hash != slot_part.normal_hash
                    {
                        upload_live_texture(
                            normal_cache,
                            &mut images,
                            part_in.normal_hash,
                            part_in.normal_rgba.as_ref(),
                            false,
                            false,
                            true,
                            0.0,
                        )
                    } else if part_in.normal_hash == 0 && part_in.normal_rgba.is_some() {
                        upload_live_texture(
                            normal_cache,
                            &mut images,
                            0,
                            part_in.normal_rgba.as_ref(),
                            false,
                            false,
                            true,
                            0.0,
                        )
                    } else {
                        None
                    };

                    let mat_props_changed = (slot_part.roughness - eff_rough).abs() > 1e-3
                        || (slot_part.alpha_cutoff - eff_cutoff).abs() > 1e-3
                        || slot_part.is_leaf != part_in.is_leaf
                        || (slot_part.height_game - total_height_game).abs() > 0.5;

                    if new_albedo.is_some() || new_normal.is_some() || mat_props_changed {
                        if let Some(mut mat) = bark_mats.get_mut(&slot_part.material) {
                            if let Some(h) = new_albedo {
                                mat.base.base_color_texture = Some(h);
                                if part_in.albedo_hash != 0 {
                                    slot_part.albedo_hash = part_in.albedo_hash;
                                }
                            }
                            if let Some(h) = new_normal {
                                mat.base.normal_map_texture = Some(h);
                                if part_in.normal_hash != 0 {
                                    slot_part.normal_hash = part_in.normal_hash;
                                }
                            }
                            if mat_props_changed {
                                mat.base.perceptual_roughness = eff_rough;
                                mat.base.alpha_mode = live_alpha_mode(part_in.is_leaf, eff_cutoff);
                                mat.extension.wind.motion.w = total_height_game;
                                slot_part.roughness = eff_rough;
                                slot_part.alpha_cutoff = eff_cutoff;
                                slot_part.is_leaf = part_in.is_leaf;
                                slot_part.height_game = total_height_game;
                            }
                        }
                    }
                }
            } else {
                // Brand-new slot or part count changed: spawn fresh slot entities.
                if let Some(old) = rt.slots.remove(&upd.slot_id) {
                    commands.entity(old.root).try_despawn();
                }
                let bevy_root = crate::world::game_to_bevy();
                let mover = commands
                    .spawn((
                        desired_tf,
                        GlobalTransform::IDENTITY,
                        desired_vis,
                        LiveMeshMover,
                    ))
                    .id();
                let root = commands
                    .spawn((bevy_root, GlobalTransform::IDENTITY, Visibility::Inherited))
                    .add_child(mover)
                    .id();

                let wind_profile = WindProfileSpec::default();
                let shader_effect = ShaderPreset::Realism.defaults();
                let tau = std::f32::consts::TAU;
                let base_motion = Vec4::new(
                    0.25 * wind_profile.sway,
                    (tau / 4.0) * wind_profile.rock_speed,
                    tau * wind_profile.rustle_speed,
                    total_height_game,
                );
                let (fx0, fx1, fx2, fx3, em) = pack_foliage_fx(
                    shader_effect,
                    &tuning,
                    None,
                    wind_profile.gust_strength,
                    0.0,
                    0.0,
                );
                let wind_params = WindParams {
                    wind: live_wind,
                    motion: Vec4::new(
                        base_motion.x * tuning.wind_strength_mult.clamp(0.0, 5.0),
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

                let mut slot_parts = Vec::with_capacity(upd.parts.len());
                for part_in in &upd.parts {
                    let (mesh, aabb, is_empty) =
                        build_live_part_mesh(part_in, min_z_m, unit_scale, total_height_game);
                    let mesh_handle = meshes.add(mesh);

                    let eff_rough = if part_in.roughness > 0.0 && part_in.roughness.is_finite() {
                        part_in.roughness.clamp(0.08, 1.0)
                    } else {
                        0.85
                    };
                    let eff_cutoff = if part_in.alpha_cutoff > 0.0 && part_in.alpha_cutoff.is_finite() {
                        part_in.alpha_cutoff.clamp(0.01, 0.99)
                    } else {
                        0.0
                    };

                    let albedo_tex = upload_live_texture(
                        &mut rt.albedo_cache,
                        &mut images,
                        part_in.albedo_hash,
                        part_in.albedo_rgba.as_ref(),
                        true,
                        part_in.is_leaf,
                        false,
                        eff_cutoff,
                    );
                    let normal_tex = upload_live_texture(
                        &mut rt.normal_cache,
                        &mut images,
                        part_in.normal_hash,
                        part_in.normal_rgba.as_ref(),
                        false,
                        false,
                        true,
                        0.0,
                    );

                    let std_mat = StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: albedo_tex,
                        normal_map_texture: normal_tex,
                        perceptual_roughness: eff_rough,
                        reflectance: 0.25,
                        alpha_mode: live_alpha_mode(part_in.is_leaf, eff_cutoff),
                        double_sided: true,
                        cull_mode: None,
                        ..default()
                    };
                    let mat_handle = bark_mats.add(BarkMaterial {
                        base: std_mat,
                        extension: BarkWind { wind: wind_params },
                    });
                    registry.bark.push(TrackedBarkMat {
                        handle: mat_handle.clone(),
                        base_wind: wind_profile,
                        base_shader: shader_effect,
                        base_motion,
                    });

                    let part_vis = if is_empty {
                        Visibility::Hidden
                    } else {
                        Visibility::Inherited
                    };
                    let part_name = if part_in.name.is_empty() {
                        format!("live:{}", upd.slot_id)
                    } else {
                        format!("live:{}:{}", upd.slot_id, part_in.name)
                    };
                    let entity = commands
                        .spawn((
                            Name::new(part_name),
                            Mesh3d(mesh_handle.clone()),
                            MeshMaterial3d(mat_handle.clone()),
                            Transform::IDENTITY,
                            GlobalTransform::IDENTITY,
                            part_vis,
                            aabb,
                            NoAutoAabb,
                            crate::shadow_rate::TreePart,
                            LiveMeshPart,
                            ChildOf(mover),
                        ))
                        .id();

                    slot_parts.push(LiveMeshSlotPart {
                        entity,
                        mesh: mesh_handle,
                        material: mat_handle,
                        albedo_hash: part_in.albedo_hash,
                        normal_hash: part_in.normal_hash,
                        roughness: eff_rough,
                        alpha_cutoff: eff_cutoff,
                        is_leaf: part_in.is_leaf,
                        height_game: total_height_game,
                    });
                }

                rt.slots.insert(
                    upd.slot_id,
                    LiveMeshSlot {
                        root,
                        mover,
                        parts: slot_parts,
                    },
                );
            }
        }

        // Bound texture cache memory on very long studio sessions.
        if rt.albedo_cache.len() > 256 {
            let used: HashSet<u64> = rt
                .slots
                .values()
                .flat_map(|s| s.parts.iter().map(|p| p.albedo_hash))
                .filter(|&h| h != 0)
                .collect();
            rt.albedo_cache.retain(|h, _| used.contains(h));
        }
        if rt.normal_cache.len() > 256 {
            let used: HashSet<u64> = rt
                .slots
                .values()
                .flat_map(|s| s.parts.iter().map(|p| p.normal_hash))
                .filter(|&h| h != 0)
                .collect();
            rt.normal_cache.retain(|h, _| used.contains(h));
        }
    }

    // 3. Apply transform-only live slot updates in 1 frame (anchor move / stamp preview cursor slide).
    for (slot_id, pos, yaw_rad, pitch_rad, roll_rad, scale, visible) in
        queue.transform_only.drain(..)
    {
        let Some(slot) = rt.slots.get(&slot_id) else {
            continue;
        };
        let next_tf = Transform {
            translation: Vec3::from_array(pos),
            rotation: Quat::from_euler(EulerRot::ZXY, yaw_rad, pitch_rad, roll_rad),
            scale: Vec3::splat(scale.max(0.01)),
        };
        let next_vis = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if let Ok((mut tf, mut vis)) = movers.get_mut(slot.mover) {
            if *tf != next_tf {
                *tf = next_tf;
            }
            vis.set_if_neq(next_vis);
        } else {
            commands.entity(slot.mover).insert((next_tf, next_vis));
        }
    }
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
    fn blend_wind_zones_directional_spherical_falloff_and_disabled() {
        use fnv_codemod::foliage::WindZoneSpec;

        let base = Vec4::new(1.0, 0.0, 0.0, 0.2);

        // Outside radius or disabled leaves base wind untouched.
        let disabled = WindZoneEntry {
            handle: 1,
            spec: WindZoneSpec {
                name: "Off".into(),
                kind: WindZoneKind::Directional,
                position: [0.0, 0.0, 0.0],
                radius: 500.0,
                direction_deg: 90.0,
                strength: 2.0,
                turbulence: 1.0,
                enabled: false,
            },
        };
        let (w, gust, active) = blend_wind_zones(base, Vec3::ZERO, &[disabled]);
        assert!(!active);
        assert_eq!(w, base);
        assert_eq!(gust, 0.0);

        // Directional zone at 90 deg (+Y game -> -Z Bevy) smoothly decays with distance.
        let dir_zone = WindZoneEntry {
            handle: 2,
            spec: WindZoneSpec {
                name: "North Gale".into(),
                kind: WindZoneKind::Directional,
                position: [0.0, 0.0, 0.0],
                radius: 1000.0,
                direction_deg: 90.0,
                strength: 2.0,
                turbulence: 0.8,
                enabled: true,
            },
        };
        let (w_center, g_center, a_center) =
            blend_wind_zones(base, Vec3::ZERO, std::slice::from_ref(&dir_zone));
        assert!(a_center);
        assert!(w_center.z < -0.9, "game +Y maps to Bevy -Z: {w_center:?}");
        assert!(w_center.w > 1.9);
        assert!((g_center - 0.8).abs() < 1e-4);

        let (w_half, g_half, a_half) =
            blend_wind_zones(base, Vec3::new(500.0, 0.0, 0.0), std::slice::from_ref(&dir_zone));
        assert!(a_half);
        assert!(w_half.w < w_center.w && w_half.w > base.w);
        assert!((g_half - 0.4).abs() < 1e-4);

        let (w_out, g_out, a_out) =
            blend_wind_zones(base, Vec3::new(1000.0, 0.0, 0.0), &[dir_zone]);
        assert!(!a_out);
        assert_eq!(w_out, base);
        assert_eq!(g_out, 0.0);

        // Spherical zone pushes radially outward from center toward camera.
        let sph_zone = WindZoneEntry {
            handle: 3,
            spec: WindZoneSpec {
                name: "Burst".into(),
                kind: WindZoneKind::Spherical,
                position: [100.0, 200.0, 0.0],
                radius: 1000.0,
                direction_deg: 0.0,
                strength: 2.0,
                turbulence: 0.6,
                enabled: true,
            },
        };
        // Camera due north (+Y game) of zone center -> wind blows north (+Y game -> -Z Bevy).
        let (w_n, g_n, a_n) =
            blend_wind_zones(Vec4::new(1.0, 0.0, 0.0, 0.0), Vec3::new(100.0, 700.0, 0.0), &[sph_zone]);
        assert!(a_n);
        assert!(w_n.x.abs() < 1e-3 && (w_n.z + 1.0).abs() < 1e-3, "radially north: {w_n:?}");
        assert!((w_n.w - 1.0).abs() < 1e-3);
        assert!((g_n - 0.3).abs() < 1e-4);
    }

    #[test]
    fn compute_flora_scale_preserves_natural_height_when_obnd_missing() {
        // Explicit valid vanilla height fits exactly.
        let fitted = compute_flora_scale(8.0, Some(560.0), true, 1.0);
        assert!((fitted - 70.0).abs() < 1e-4);

        // Missing/zero OBND on a metre-scale 8m glTF tree keeps 70 units/m (560u tall)
        // instead of shrinking to a 68u stub.
        let natural_m = compute_flora_scale(8.0, None, true, 1.0);
        assert!((natural_m - 70.0).abs() < 1e-4);
        assert!((natural_m * 8.0 - 560.0).abs() < 1e-3);

        // Zero-height OBND is ignored identically to None.
        let zero_obnd = compute_flora_scale(8.0, Some(0.0), true, 1.2);
        assert!((zero_obnd - 84.0).abs() < 1e-4);

        // Game-unit authored asset (>40u raw height) scales directly by `scale`.
        let game_units = compute_flora_scale(400.0, None, true, 1.5);
        assert!((game_units - 1.5).abs() < 1e-4);

        // fit_to_vanilla_height = false applies `scale` directly.
        assert!((compute_flora_scale(8.0, Some(560.0), false, 2.0) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn scatter_water_plane_filter_rejects_submerged_points() {
        assert!(is_above_water_plane(-500.0, None));
        assert!(!is_above_water_plane(100.0, Some(100.0)));
        assert!(!is_above_water_plane(103.5, Some(100.0)));
        assert!(is_above_water_plane(104.5, Some(100.0)));
    }

    #[test]
    fn pack_foliage_fx_keeps_snow_frost_and_hue_channels_clean() {
        let tuning = FoliageTuningSpec {
            snow_override: 1.0,
            frost_override: 1.0,
            autumn_shift: 1.0,
            wetness_override: 0.6,
            ..Default::default()
        };
        let base = ShaderPreset::Realism.defaults();
        let (fx0, fx1, fx2, _fx3, _emissive) = pack_foliage_fx(base, &tuning, None, 0.5, 0.2, 0.8);
        assert_eq!(fx1.x, 0.0, "no flat chalk-white snow override");
        assert_eq!(fx2.y, 0.0, "no flat chalk-white frost override");
        assert_eq!(fx2.w, 0.0, "no muddy autumn hue override");
        assert!((fx1.y - 0.8).abs() < 1e-4, "wetness still combines cleanly");
        assert!((fx0.x - base.saturation).abs() < 1e-4, "saturation unchanged by autumn_shift");
    }

    #[test]
    fn wind_params_default_is_exact_shader_noop_and_gust_channel_is_independent() {
        let mut def = WindParams::default();
        assert_eq!(def.foliage_fx_0, Vec4::ZERO);
        assert_eq!(def.foliage_fx_1, Vec4::ZERO);
        assert_eq!(def.foliage_fx_2, Vec4::ZERO);
        assert_eq!(def.foliage_fx_3, Vec4::ZERO);
        assert_eq!(def.foliage_emissive, Vec4::ZERO);

        // Vanilla SpeedTree materials can receive independent vertex gusts via `foliage_fx_3.w`
        // while `foliage_fx_0.z == 0.0` keeps fragment grading disabled (exact vanilla shading).
        def.foliage_fx_3.w = 0.75;
        assert_eq!(def.foliage_fx_0.z, 0.0, "fragment FX sentinel remains off for vanilla trees");
        assert!((def.foliage_fx_3.w - 0.75).abs() < 1e-4, "vertex gust channel operates independently");

        // Codemod shader specs packed via `pack_foliage_fx` always clamp brightness >= 0.05 so
        // `foliage_fx_0.z > 0.001` activates fragment FX cleanly.
        let sh = ShaderEffectSpec {
            brightness: 0.0,
            ..Default::default()
        };
        let tuning = FoliageTuningSpec::default();
        let (fx0, _fx1, _fx2, fx3, _em) = pack_foliage_fx(sh, &tuning, None, 0.75, 0.0, 0.0);
        assert!((fx0.z - 0.05).abs() < 1e-4, "codemod shader brightness clamps safely above sentinel");
        assert!((fx3.w - 0.75).abs() < 1e-4, "gust strength packs cleanly into fx3.w");
    }
}
