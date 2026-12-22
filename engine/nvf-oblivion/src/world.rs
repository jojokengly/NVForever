//! Native Oblivion world simulation types, BSA asset catalogs, torch/water/lava/weather/horse
//! state & formulas, progression/stealth/interactables runtime resources, and unit tests.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use fnv_game::oblivion_living_world::{
    can_reverse_pickpocket_item, effective_sneak_or_power_attack_multiplier,
    evaluate_mastery_perks, sneak_attack_multiplier, AyleidTrapState, AyleidWellTracker,
    CellRespawnTracker, DoomstoneTracker, FloraNode, HorseState, LeveledListDef, LeveledListKind,
    MasteryPerkEffects, NirnrootTracker, PickpocketCooldownTracker, RunestoneTracker,
    SleepLevelUpSession, SneakAttackKind, StealthAlertTier, StealthStatus,
};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState};
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};

/// Actor rigs inherit the root rotation and cell offset. Keep their scale intact.
pub fn set_cell_actor_pose(
    local: &mut Transform,
    cell: &GlobalTransform,
    pos: [f32; 3],
    heading: f32,
) {
    let origin = nvf_play::space::to_game(cell.translation());
    local.translation = Vec3::from(pos) - Vec3::from(origin);
    local.rotation = Quat::from_rotation_z(-heading);
}

pub const TORCH02_FORM_ID: u32 = 0x0002_CF9F;
pub const TORCH02_MESH_LIT: &str = "meshes\\lights\\torch02.nif";
pub const TORCH02_MESH_UNLIT: &str = "meshes\\lights\\torch02noflame.nif";
/// Verified flame texture inside `Oblivion - Textures - Compressed.bsa` (also referenced by `torch02.nif`).
pub const TORCH02_FLAME_TEXTURE: &str = "textures\\fire\\fireflameparticle.dds";
/// Default burn duration for a fresh `Torch02` in seconds.
pub const DEFAULT_TORCH_BURN_SECS: f32 = 1000.0;
pub const TORCH02_SFX_LOOP: &str = "sound\\fx\\itm\\itm_torchheld_lp.wav";
pub const TORCH02_SFX_EQUIP: &str = "sound\\fx\\itm\\itm_torchheld_equip.wav";
pub const TORCH02_SFX_EXTINGUISH: &str = "sound\\fx\\itm\\itm_torchheld_ext.wav";
#[allow(dead_code)]
pub const TORCH02_SFX_UNEQUIP: &str = "sound\\fx\\itm\\itm_torchheld_unequip.wav";
/// Verified `Torch02` (`0x0002CF9F`) radius, color, and flags [observed: `Oblivion.esm` LIGH].
pub const TORCH02_RADIUS: f32 = 768.0;
pub const TORCH02_COLOR_RGB: [u8; 3] = [184, 123, 69]; // #B87B45
pub const TORCH02_FLAGS: u32 = 0x0000_003B; // dynamic | can_carry | flicker | off_by_default
/// Handheld torch flicker intensity envelope [design].
pub const TORCH_FLICKER_MIN_RATIO: f32 = 0.72;
pub const TORCH_FLICKER_MAX_RATIO: f32 = 1.18;

/// Static + live light specification for Oblivion's handheld `Torch02`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TorchPointLightSpec {
    pub form_id: u32,
    pub mesh_path: &'static str,
    pub radius: f32,
    pub color_rgb: [u8; 3],
    pub flags: u32,
    pub intensity: f32,
    pub loop_sfx: &'static str,
    pub equip_sfx: &'static str,
    pub extinguish_sfx: &'static str,
}

/// Builds the point-light specification for a lit or unlit `Torch02`.
pub fn torch_point_light_spec(lit: bool, intensity: f32) -> TorchPointLightSpec {
    let clamped = if lit && intensity.is_finite() { intensity.max(0.0) } else { 0.0 };
    TorchPointLightSpec {
        form_id: TORCH02_FORM_ID,
        mesh_path: if lit { TORCH02_MESH_LIT } else { TORCH02_MESH_UNLIT },
        radius: TORCH02_RADIUS,
        color_rgb: TORCH02_COLOR_RGB,
        flags: TORCH02_FLAGS,
        intensity: clamped,
        loop_sfx: TORCH02_SFX_LOOP,
        equip_sfx: TORCH02_SFX_EQUIP,
        extinguish_sfx: TORCH02_SFX_EXTINGUISH,
    }
}

/// Smooth deterministic torch flame flicker bounded strictly to
/// `[base_intensity * TORCH_FLICKER_MIN_RATIO, base_intensity * TORCH_FLICKER_MAX_RATIO]`.
pub fn torch_flicker_intensity(time_secs: f32, base_intensity: f32) -> f32 {
    if !base_intensity.is_finite() || base_intensity <= 0.0 {
        return 0.0;
    }
    let t = if time_secs.is_finite() { time_secs } else { 0.0 };
    let wave = 0.50 * (t * 6.3).sin() + 0.30 * (t * 13.7 + 1.1).sin() + 0.20 * (t * 23.1 + 2.4).sin();
    let ratio = (0.95 + wave * 0.23).clamp(TORCH_FLICKER_MIN_RATIO, TORCH_FLICKER_MAX_RATIO);
    base_intensity * ratio
}

/// Runtime state of the player's left-hand equipped torch, tracking burn time per
/// torch instance so re-equipping an exhausted torch never refills it.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionTorchState {
    pub equipped_left_hand: bool,
    pub submerged_extinguished: bool,
    pub base_intensity: f32,
    pub current_intensity: f32,
    pub remaining_burn_secs: f32,
    pub active_instance_id: u32,
    pub remaining_by_instance: BTreeMap<u32, f32>,
    pub active_spec: TorchPointLightSpec,
    pub pending_sfx: Option<&'static str>,
}

impl Default for OblivionTorchState {
    fn default() -> Self {
        Self {
            equipped_left_hand: false,
            submerged_extinguished: false,
            base_intensity: 1.0,
            current_intensity: 0.0,
            remaining_burn_secs: DEFAULT_TORCH_BURN_SECS,
            active_instance_id: 0,
            remaining_by_instance: BTreeMap::new(),
            active_spec: torch_point_light_spec(false, 0.0),
            pending_sfx: None,
        }
    }
}

/// Switches the active torch instance while preserving per-instance burn time.
/// An exhausted instance (`<= 0.0` seconds left) is never refilled on re-equip.
pub fn equip_torch_instance(torch: &mut OblivionTorchState, instance_id: u32, eye_submerged: bool) {
    torch
        .remaining_by_instance
        .insert(torch.active_instance_id, torch.remaining_burn_secs.max(0.0));
    torch.active_instance_id = instance_id;
    let remaining = *torch
        .remaining_by_instance
        .entry(instance_id)
        .or_insert(DEFAULT_TORCH_BURN_SECS);
    torch.remaining_burn_secs = if remaining.is_finite() && remaining >= 0.0 {
        remaining
    } else {
        0.0
    };
    if !eye_submerged && torch.remaining_burn_secs > 0.0 {
        torch.submerged_extinguished = false;
    }
}

/// Clears water-extinguish state on re-equip outside water without refilling an
/// exhausted torch instance.
pub fn reset_fresh_torch(torch: &mut OblivionTorchState, eye_submerged: bool) {
    if !eye_submerged && torch.remaining_burn_secs > 0.0 {
        torch.submerged_extinguished = false;
    }
}

// ============================================================================
// 2. Footstep Material SFX & Generic Physics Collision SFX (verified BSA paths)
// ============================================================================

/// Surface and action footstep material categories verified in `Oblivion - Sounds.bsa`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionSurfaceMaterial {
    Earth,
    Grass,
    Metal,
    Snow,
    Stone,
    Water,
    Wood,
    ArmorHeavy,
    ArmorLight,
    HorseRide,
    Dodge,
}

const FST_EARTH: [&str; 11] = [
    "sound\\fx\\fst\\earth\\fst_earth_01.wav",
    "sound\\fx\\fst\\earth\\fst_earth_02.wav",
    "sound\\fx\\fst\\earth\\fst_earth_03.wav",
    "sound\\fx\\fst\\earth\\fst_earth_04.wav",
    "sound\\fx\\fst\\earth\\fst_earth_05.wav",
    "sound\\fx\\fst\\earth\\fst_earth_06.wav",
    "sound\\fx\\fst\\earth\\fst_earth_07.wav",
    "sound\\fx\\fst\\earth\\fst_earth_08.wav",
    "sound\\fx\\fst\\earth\\fst_earth_09.wav",
    "sound\\fx\\fst\\earth\\fst_earth_10.wav",
    "sound\\fx\\fst\\earth\\fst_earth_11.wav",
];
const FST_EARTH_LAND: [&str; 2] = [
    "sound\\fx\\fst\\earthland\\fst_earthland_01.wav",
    "sound\\fx\\fst\\earthland\\fst_earthland_02.wav",
];
const FST_GRASS: [&str; 8] = [
    "sound\\fx\\fst\\grass\\fst_grass_01.wav",
    "sound\\fx\\fst\\grass\\fst_grass_02.wav",
    "sound\\fx\\fst\\grass\\fst_grass_03.wav",
    "sound\\fx\\fst\\grass\\fst_grass_04.wav",
    "sound\\fx\\fst\\grass\\fst_grass_05.wav",
    "sound\\fx\\fst\\grass\\fst_grass_06.wav",
    "sound\\fx\\fst\\grass\\fst_grass_07.wav",
    "sound\\fx\\fst\\grass\\fst_grass_08.wav",
];
const FST_GRASS_LAND: [&str; 2] = [
    "sound\\fx\\fst\\grassland\\fst_grassland_01.wav",
    "sound\\fx\\fst\\grassland\\fst_grassland_02.wav",
];
const FST_METAL: [&str; 8] = [
    "sound\\fx\\fst\\metal\\fst_metal_01.wav",
    "sound\\fx\\fst\\metal\\fst_metal_02.wav",
    "sound\\fx\\fst\\metal\\fst_metal_03.wav",
    "sound\\fx\\fst\\metal\\fst_metal_04.wav",
    "sound\\fx\\fst\\metal\\fst_metal_05.wav",
    "sound\\fx\\fst\\metal\\fst_metal_06.wav",
    "sound\\fx\\fst\\metal\\fst_metal_07.wav",
    "sound\\fx\\fst\\metal\\fst_metal_08.wav",
];
const FST_METAL_LAND: [&str; 2] = [
    "sound\\fx\\fst\\metalland\\fst_metalland_01.wav",
    "sound\\fx\\fst\\metalland\\fst_metalland_02.wav",
];
const FST_SNOW: [&str; 8] = [
    "sound\\fx\\fst\\snow\\fst_snow_01.wav",
    "sound\\fx\\fst\\snow\\fst_snow_02.wav",
    "sound\\fx\\fst\\snow\\fst_snow_03.wav",
    "sound\\fx\\fst\\snow\\fst_snow_04.wav",
    "sound\\fx\\fst\\snow\\fst_snow_05.wav",
    "sound\\fx\\fst\\snow\\fst_snow_06.wav",
    "sound\\fx\\fst\\snow\\fst_snow_07.wav",
    "sound\\fx\\fst\\snow\\fst_snow_08.wav",
];
const FST_SNOW_LAND: [&str; 2] = [
    "sound\\fx\\fst\\snowland\\fst_snowland_01.wav",
    "sound\\fx\\fst\\snowland\\fst_snowland_02.wav",
];
const FST_STONE: [&str; 8] = [
    "sound\\fx\\fst\\stone\\fst_stone_01.wav",
    "sound\\fx\\fst\\stone\\fst_stone_02.wav",
    "sound\\fx\\fst\\stone\\fst_stone_03.wav",
    "sound\\fx\\fst\\stone\\fst_stone_04.wav",
    "sound\\fx\\fst\\stone\\fst_stone_05.wav",
    "sound\\fx\\fst\\stone\\fst_stone_06.wav",
    "sound\\fx\\fst\\stone\\fst_stone_07.wav",
    "sound\\fx\\fst\\stone\\fst_stone_08.wav",
];
const FST_STONE_LAND: [&str; 2] = [
    "sound\\fx\\fst\\stoneland\\fst_stoneland_01.wav",
    "sound\\fx\\fst\\stoneland\\fst_stoneland_02.wav",
];
const FST_WATER: [&str; 8] = [
    "sound\\fx\\fst\\water\\fst_water_01.wav",
    "sound\\fx\\fst\\water\\fst_water_02.wav",
    "sound\\fx\\fst\\water\\fst_water_03.wav",
    "sound\\fx\\fst\\water\\fst_water_04.wav",
    "sound\\fx\\fst\\water\\fst_water_05.wav",
    "sound\\fx\\fst\\water\\fst_water_06.wav",
    "sound\\fx\\fst\\water\\fst_water_07.wav",
    "sound\\fx\\fst\\water\\fst_water_08.wav",
];
const FST_WATER_LAND: [&str; 2] = [
    "sound\\fx\\fst\\waterland\\fst_waterland_01.wav",
    "sound\\fx\\fst\\waterland\\fst_waterland_02.wav",
];
const FST_WOOD: [&str; 8] = [
    "sound\\fx\\fst\\wood\\fst_wood_01.wav",
    "sound\\fx\\fst\\wood\\fst_wood_02.wav",
    "sound\\fx\\fst\\wood\\fst_wood_03.wav",
    "sound\\fx\\fst\\wood\\fst_wood_04.wav",
    "sound\\fx\\fst\\wood\\fst_wood_05.wav",
    "sound\\fx\\fst\\wood\\fst_wood_06.wav",
    "sound\\fx\\fst\\wood\\fst_wood_07.wav",
    "sound\\fx\\fst\\wood\\fst_wood_08.wav",
];
const FST_WOOD_LAND: [&str; 2] = [
    "sound\\fx\\fst\\woodland\\fst_woodland_01.wav",
    "sound\\fx\\fst\\woodland\\fst_woodland_02.wav",
];
const FST_ARMOR_HEAVY: [&str; 8] = [
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_01.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_02.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_03.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_04.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_05.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_06.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_07.wav",
    "sound\\fx\\fst\\armorheavy\\fst_armorheavy_08.wav",
];
const FST_ARMOR_LIGHT: [&str; 8] = [
    "sound\\fx\\fst\\armorlight\\fst_armorlight_01.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_02.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_03.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_04.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_05.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_06.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_07.wav",
    "sound\\fx\\fst\\armorlight\\fst_armorlight_08.wav",
];
const FST_HORSERIDE: [&str; 8] = [
    "sound\\fx\\fst\\horseride\\fst_horseride_01.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_02.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_03.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_04.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_05.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_06.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_07.wav",
    "sound\\fx\\fst\\horseride\\fst_horseride_08.wav",
];
const FST_DODGE: [&str; 2] = [
    "sound\\fx\\fst\\dodge\\fst_dodge.wav",
    "sound\\fx\\fst\\dodge\\fst_dodgebackward.wav",
];

/// Returns a verified lowercase BSA footstep or landing SFX path for `mat`.
#[allow(dead_code)]
pub fn footstep_sfx_path(mat: OblivionSurfaceMaterial, landing: bool, variant_idx: usize) -> &'static str {
    let table: &[&str] = match (mat, landing) {
        (OblivionSurfaceMaterial::Earth, false) => &FST_EARTH,
        (OblivionSurfaceMaterial::Earth, true) => &FST_EARTH_LAND,
        (OblivionSurfaceMaterial::Grass, false) => &FST_GRASS,
        (OblivionSurfaceMaterial::Grass, true) => &FST_GRASS_LAND,
        (OblivionSurfaceMaterial::Metal, false) => &FST_METAL,
        (OblivionSurfaceMaterial::Metal, true) => &FST_METAL_LAND,
        (OblivionSurfaceMaterial::Snow, false) => &FST_SNOW,
        (OblivionSurfaceMaterial::Snow, true) => &FST_SNOW_LAND,
        (OblivionSurfaceMaterial::Stone, false) => &FST_STONE,
        (OblivionSurfaceMaterial::Stone, true) => &FST_STONE_LAND,
        (OblivionSurfaceMaterial::Water, false) => &FST_WATER,
        (OblivionSurfaceMaterial::Water, true) => &FST_WATER_LAND,
        (OblivionSurfaceMaterial::Wood, false) => &FST_WOOD,
        (OblivionSurfaceMaterial::Wood, true) => &FST_WOOD_LAND,
        (OblivionSurfaceMaterial::ArmorHeavy, _) => &FST_ARMOR_HEAVY,
        (OblivionSurfaceMaterial::ArmorLight, _) => &FST_ARMOR_LIGHT,
        (OblivionSurfaceMaterial::HorseRide, _) => &FST_HORSERIDE,
        (OblivionSurfaceMaterial::Dodge, _) => &FST_DODGE,
    };
    table[variant_idx % table.len()]
}

/// Generic physics collision material groups under `sound\fx\phy\genericcollisions\`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionPhysicsMaterial {
    Chain,
    Cloth,
    Earth,
    Glass,
    Grass,
    Metal,
    Organic,
    Stone,
    Water,
    Wood,
}

/// Impact weight tier for physics item drop SFX.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionImpactWeight {
    Light,
    Medium,
    Heavy,
}

const PHY_CHAIN: [&str; 5] = [
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_01.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_02.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_03.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_04.wav",
    "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_05.wav",
];
const PHY_CLOTH_L: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\cloth\\light\\phy_cloth_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\cloth\\light\\phy_cloth_l_02.wav",
];
const PHY_CLOTH_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\cloth\\medium\\phy_cloth_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\cloth\\medium\\phy_cloth_m_02.wav",
];
const PHY_CLOTH_H: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\cloth\\heavy\\phy_cloth_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\cloth\\heavy\\phy_cloth_h_02.wav",
];
const PHY_EARTH_L: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\earth\\light\\phy_earth_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\earth\\light\\phy_earth_l_02.wav",
];
const PHY_EARTH_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\earth\\medium\\phy_earth_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\earth\\medium\\phy_earth_m_02.wav",
];
const PHY_EARTH_H: [&str; 1] = [
    "sound\\fx\\phy\\genericcollisions\\earth\\heavy\\phy_earth_h_01.wav",
];
const PHY_GLASS_L: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\glass\\light\\phy_glass_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\light\\phy_glass_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\light\\phy_glass_l_03.wav",
];
const PHY_GLASS_M: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\glass\\medium\\phy_glass_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\medium\\phy_glass_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\glass\\medium\\phy_glass_m_03.wav",
];
const PHY_GLASS_H: [&str; 1] = [
    "sound\\fx\\phy\\genericcollisions\\glass\\heavy\\phy_glass_h_01.wav",
];
const PHY_GRASS_L: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\grass\\light\\phy_grass_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\grass\\light\\phy_grass_l_02.wav",
];
const PHY_GRASS_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\grass\\medium\\phy_grass_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\grass\\medium\\phy_grass_m_02.wav",
];
const PHY_GRASS_H: [&str; 1] = [
    "sound\\fx\\phy\\genericcollisions\\grass\\heavy\\phy_grass_h_01.wav",
];
const PHY_METAL_L: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_03.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\light\\phy_metal_l_04.wav",
];
const PHY_METAL_M: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_03.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_04.wav",
];
const PHY_METAL_H: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_02.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_03.wav",
    "sound\\fx\\phy\\genericcollisions\\metal\\heavy\\phy_metal_h_04.wav",
];
const PHY_ORGANIC: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\organic\\phy_organic_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\organic\\phy_organic_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\organic\\phy_organic_m_03.wav",
];
const PHY_STONE_L: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\light\\phy_stone_l_03.wav",
];
const PHY_STONE_M: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\stone\\medium\\phy_stone_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\medium\\phy_stone_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\medium\\phy_stone_m_03.wav",
];
const PHY_STONE_H: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\stone\\heavy\\phy_stone_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\heavy\\phy_stone_h_02.wav",
    "sound\\fx\\phy\\genericcollisions\\stone\\heavy\\phy_stone_h_03.wav",
];
const PHY_WATER_L: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_03.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\light\\phy_water_l_04.wav",
];
const PHY_WATER_M: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\water\\medium\\phy_water_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\medium\\phy_water_m_02.wav",
];
const PHY_WATER_H: [&str; 2] = [
    "sound\\fx\\phy\\genericcollisions\\water\\heavy\\phy_water_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\water\\heavy\\phy_water_h_02.wav",
];
const PHY_WOOD_L: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\wood\\light\\phy_wood_l_01.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\light\\phy_wood_l_02.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\light\\phy_wood_l_03.wav",
];
const PHY_WOOD_M: [&str; 3] = [
    "sound\\fx\\phy\\genericcollisions\\wood\\medium\\phy_wood_m_01.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\medium\\phy_wood_m_02.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\medium\\phy_wood_m_03.wav",
];
const PHY_WOOD_H: [&str; 4] = [
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_01.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_02.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_03.wav",
    "sound\\fx\\phy\\genericcollisions\\wood\\heavy\\phy_wood_h_04.wav",
];

/// Returns a verified lowercase BSA physics item collision SFX path.
#[allow(dead_code)]
pub fn physics_collision_sfx_path(
    mat: OblivionPhysicsMaterial,
    weight: OblivionImpactWeight,
    variant_idx: usize,
) -> &'static str {
    let table: &[&str] = match (mat, weight) {
        (OblivionPhysicsMaterial::Chain, _) => &PHY_CHAIN,
        (OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Light) => &PHY_CLOTH_L,
        (OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Medium) => &PHY_CLOTH_M,
        (OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Heavy) => &PHY_CLOTH_H,
        (OblivionPhysicsMaterial::Earth, OblivionImpactWeight::Light) => &PHY_EARTH_L,
        (OblivionPhysicsMaterial::Earth, OblivionImpactWeight::Medium) => &PHY_EARTH_M,
        (OblivionPhysicsMaterial::Earth, OblivionImpactWeight::Heavy) => &PHY_EARTH_H,
        (OblivionPhysicsMaterial::Glass, OblivionImpactWeight::Light) => &PHY_GLASS_L,
        (OblivionPhysicsMaterial::Glass, OblivionImpactWeight::Medium) => &PHY_GLASS_M,
        (OblivionPhysicsMaterial::Glass, OblivionImpactWeight::Heavy) => &PHY_GLASS_H,
        (OblivionPhysicsMaterial::Grass, OblivionImpactWeight::Light) => &PHY_GRASS_L,
        (OblivionPhysicsMaterial::Grass, OblivionImpactWeight::Medium) => &PHY_GRASS_M,
        (OblivionPhysicsMaterial::Grass, OblivionImpactWeight::Heavy) => &PHY_GRASS_H,
        (OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Light) => &PHY_METAL_L,
        (OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Medium) => &PHY_METAL_M,
        (OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Heavy) => &PHY_METAL_H,
        (OblivionPhysicsMaterial::Organic, _) => &PHY_ORGANIC,
        (OblivionPhysicsMaterial::Stone, OblivionImpactWeight::Light) => &PHY_STONE_L,
        (OblivionPhysicsMaterial::Stone, OblivionImpactWeight::Medium) => &PHY_STONE_M,
        (OblivionPhysicsMaterial::Stone, OblivionImpactWeight::Heavy) => &PHY_STONE_H,
        (OblivionPhysicsMaterial::Water, OblivionImpactWeight::Light) => &PHY_WATER_L,
        (OblivionPhysicsMaterial::Water, OblivionImpactWeight::Medium) => &PHY_WATER_M,
        (OblivionPhysicsMaterial::Water, OblivionImpactWeight::Heavy) => &PHY_WATER_H,
        (OblivionPhysicsMaterial::Wood, OblivionImpactWeight::Light) => &PHY_WOOD_L,
        (OblivionPhysicsMaterial::Wood, OblivionImpactWeight::Medium) => &PHY_WOOD_M,
        (OblivionPhysicsMaterial::Wood, OblivionImpactWeight::Heavy) => &PHY_WOOD_H,
    };
    table[variant_idx % table.len()]
}

// ============================================================================
// 3. Underwater / Swimming / Breath / Audio Muffle / Lava / Nirnroot
// ============================================================================

#[allow(dead_code)]
pub const NIRNROOT_HUM_SFX: &str = "sound\\fx\\ambient\\amb_nirnroot_lp.wav";
#[allow(dead_code)]
pub const LAVA_CAUSTICS_TEXTURE: &str = "textures\\fire\\lava\\caustics_001.dds";
#[allow(dead_code)]
pub const LAVA_CAUSTICS_GLOW_TEXTURE: &str = "textures\\fire\\lava\\caustics_001_g.dds";

/// Default breath, drowning, lava, and underwater audio/fog tuning [design].
pub const DEFAULT_BASE_BREATH_SECS: f32 = 15.0;
pub const DROWNING_DPS: f32 = 10.0;
pub const LAVA_DPS: f32 = 30.0;
pub const WATER_LOWPASS_MUFFLE_FACTOR: f32 = 0.25;
pub const WATER_FOG_COLOR_RGB: [u8; 3] = [28, 72, 92];
pub const WATER_FOG_DENSITY: f32 = 0.045;
pub const LAVA_FOG_COLOR_RGB: [u8; 3] = [196, 62, 18];
pub const LAVA_FOG_DENSITY: f32 = 0.14;

/// Maximum underwater breath capacity in seconds scaled by Endurance.
pub fn max_breath_for_endurance(endurance: f32) -> f32 {
    let e = if endurance.is_finite() { endurance.clamp(0.0, 100.0) } else { 40.0 };
    DEFAULT_BASE_BREATH_SECS + e * 0.25
}

/// Output produced each tick by [`tick_water_environment`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterEnvStep {
    pub swimming: bool,
    pub drowning: bool,
    pub drowning_damage: f32,
    pub lava_damage: f32,
    pub audio_muffle_factor: f32,
    pub fog_color_rgb: Option<[u8; 3]>,
    pub fog_density: f32,
    pub breath_ratio: f32,
}

/// Runtime water/lava environment state for the active player camera/body.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionWaterEnvState {
    pub breath_remaining_secs: f32,
    pub max_breath_secs: f32,
    pub swimming: bool,
    pub eye_submerged: bool,
    pub body_submerged: bool,
    pub in_lava: bool,
    pub has_water_breathing: bool,
    pub endurance: f32,
    pub audio_muffle_factor: f32,
    pub fog_color_rgb: Option<[u8; 3]>,
    pub fog_density: f32,
    pub last_step: WaterEnvStep,
}

impl Default for OblivionWaterEnvState {
    fn default() -> Self {
        let max_breath = max_breath_for_endurance(40.0);
        Self {
            breath_remaining_secs: max_breath,
            max_breath_secs: max_breath,
            swimming: false,
            eye_submerged: false,
            body_submerged: false,
            in_lava: false,
            has_water_breathing: false,
            endurance: 40.0,
            audio_muffle_factor: 1.0,
            fog_color_rgb: None,
            fog_density: 0.0,
            last_step: WaterEnvStep {
                swimming: false,
                drowning: false,
                drowning_damage: 0.0,
                lava_damage: 0.0,
                audio_muffle_factor: 1.0,
                fog_color_rgb: None,
                fog_density: 0.0,
                breath_ratio: 1.0,
            },
        }
    }
}

/// Advances underwater breath, drowning damage, audio low-pass muffle, fog, and lava DPS.
pub fn tick_water_environment(
    state: &mut OblivionWaterEnvState,
    dt: f32,
    eye_submerged: bool,
    body_submerged: bool,
    in_lava: bool,
    has_water_breathing: bool,
    endurance: f32,
) -> WaterEnvStep {
    let step_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    state.max_breath_secs = max_breath_for_endurance(endurance);
    state.swimming = body_submerged || eye_submerged;
    state.eye_submerged = eye_submerged;
    state.body_submerged = body_submerged;
    state.in_lava = in_lava;
    state.has_water_breathing = has_water_breathing;
    state.endurance = endurance;

    let mut drowning = false;
    let mut drowning_damage = 0.0;
    if eye_submerged && !has_water_breathing {
        state.breath_remaining_secs = (state.breath_remaining_secs - step_dt).max(0.0);
        if state.breath_remaining_secs <= 0.0 {
            drowning = true;
            drowning_damage = DROWNING_DPS * step_dt;
        }
    } else {
        state.breath_remaining_secs = state.max_breath_secs;
    }

    let lava_damage = if in_lava { LAVA_DPS * step_dt } else { 0.0 };

    let (audio_muffle_factor, fog_color_rgb, fog_density) = if eye_submerged {
        if in_lava {
            (WATER_LOWPASS_MUFFLE_FACTOR, Some(LAVA_FOG_COLOR_RGB), LAVA_FOG_DENSITY)
        } else {
            (WATER_LOWPASS_MUFFLE_FACTOR, Some(WATER_FOG_COLOR_RGB), WATER_FOG_DENSITY)
        }
    } else if in_lava {
        (1.0, Some(LAVA_FOG_COLOR_RGB), LAVA_FOG_DENSITY * 0.5)
    } else {
        (1.0, None, 0.0)
    };

    state.audio_muffle_factor = audio_muffle_factor;
    state.fog_color_rgb = fog_color_rgb;
    state.fog_density = fog_density;

    let breath_ratio = if state.max_breath_secs > 0.0 {
        (state.breath_remaining_secs / state.max_breath_secs).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let out = WaterEnvStep {
        swimming: state.swimming,
        drowning,
        drowning_damage,
        lava_damage,
        audio_muffle_factor,
        fog_color_rgb,
        fog_density,
        breath_ratio,
    };
    state.last_step = out;
    out
}

// ============================================================================
// 4. Weather / Sky / Secunda Second Moon / Thunder / Interior Light Flicker
// ============================================================================

#[allow(dead_code)]
pub const SKY_CLOUDS_OBLIVION_NIF: &str = "meshes\\sky\\clouds_oblivion.nif";
#[allow(dead_code)]
pub const SKY_STARS_OBLIVION_NIF: &str = "meshes\\sky\\stars_oblivion.nif";
pub const SKY_RAIN_LIGHT_NIF: &str = "meshes\\sky\\rainlight.nif";
pub const SKY_RAIN_HEAVY_NIF: &str = "meshes\\sky\\rainheavy.nif";
pub const SKY_SNOW_NIF: &str = "meshes\\sky\\snow.nif";
#[allow(dead_code)]
pub const MASSER_FULL_TEXTURE: &str = "textures\\sky\\masser_full.dds";

const AMB_WIND_LIGHT: [&str; 1] = ["sound\\fx\\ambient\\amb_windlight_lp.wav"];
const AMB_WIND_MEDIUM: [&str; 1] = ["sound\\fx\\ambient\\amb_windmedium_lp.wav"];
const AMB_RAIN: [&str; 2] = [
    "sound\\fx\\ambient\\amb_rain_lp.wav",
    "sound\\fx\\ambient\\amb_windmedium_lp.wav",
];
const AMB_THUNDERSTORM: [&str; 2] = [
    "sound\\fx\\ambient\\amb_rainstorm_lp.wav",
    "sound\\fx\\ambient\\amb_windheavy_lp.wav",
];
const AMB_THUNDER_CLOSE: [&str; 4] = [
    "sound\\fx\\ambient\\thunder\\amb_thunder_01.wav",
    "sound\\fx\\ambient\\thunder\\amb_thunder_02.wav",
    "sound\\fx\\ambient\\thunder\\amb_thunder_03.wav",
    "sound\\fx\\ambient\\thunder\\amb_thunder_04.wav",
];
const AMB_THUNDER_DISTANT: [&str; 4] = [
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_01.wav",
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_02.wav",
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_03.wav",
    "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_04.wav",
];

/// Oblivion weather archetypes mapped to verified precipitation meshes and ambient audio.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionWeatherKind {
    Clear,
    Cloudy,
    Overcast,
    Fog,
    Rain,
    Thunderstorm,
    Snow,
}

/// The 8 lunar phases of Secunda (Oblivion's smaller moon), verified in `Oblivion - Textures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecundaPhase {
    New,
    OneWax,
    HalfWax,
    ThreeWax,
    Full,
    ThreeWan,
    HalfWan,
    OneWan,
}

impl SecundaPhase {
    /// Returns the verified lowercase BSA texture path for this Secunda lunar phase.
    #[allow(dead_code)]
    pub const fn texture_path(self) -> &'static str {
        match self {
            Self::New => "textures\\sky\\secunda_new.dds",
            Self::OneWax => "textures\\sky\\secunda_one_wax.dds",
            Self::HalfWax => "textures\\sky\\secunda_half_wax.dds",
            Self::ThreeWax => "textures\\sky\\secunda_three_wax.dds",
            Self::Full => "textures\\sky\\secunda_full.dds",
            Self::ThreeWan => "textures\\sky\\secunda_three_wan.dds",
            Self::HalfWan => "textures\\sky\\secunda_half_wan.dds",
            Self::OneWan => "textures\\sky\\secunda_one_wan.dds",
        }
    }

    /// Maps an in-game day counter onto Secunda's 8-phase lunar cycle.
    pub const fn from_day_index(day: u32) -> Self {
        match day % 8 {
            0 => Self::New,
            1 => Self::OneWax,
            2 => Self::HalfWax,
            3 => Self::ThreeWax,
            4 => Self::Full,
            5 => Self::ThreeWan,
            6 => Self::HalfWan,
            _ => Self::OneWan,
        }
    }
}

/// Returns the verified sky precipitation NIF for `kind`, or `None` when dry.
pub const fn weather_precip_mesh(kind: OblivionWeatherKind) -> Option<&'static str> {
    match kind {
        OblivionWeatherKind::Rain => Some(SKY_RAIN_LIGHT_NIF),
        OblivionWeatherKind::Thunderstorm => Some(SKY_RAIN_HEAVY_NIF),
        OblivionWeatherKind::Snow => Some(SKY_SNOW_NIF),
        OblivionWeatherKind::Clear
        | OblivionWeatherKind::Cloudy
        | OblivionWeatherKind::Overcast
        | OblivionWeatherKind::Fog => None,
    }
}

/// Returns the verified looping ambient audio stems for `kind`.
pub fn weather_ambient_sfx(kind: OblivionWeatherKind) -> &'static [&'static str] {
    match kind {
        OblivionWeatherKind::Clear | OblivionWeatherKind::Cloudy | OblivionWeatherKind::Snow => {
            &AMB_WIND_LIGHT
        }
        OblivionWeatherKind::Overcast | OblivionWeatherKind::Fog => &AMB_WIND_MEDIUM,
        OblivionWeatherKind::Rain => &AMB_RAIN,
        OblivionWeatherKind::Thunderstorm => &AMB_THUNDERSTORM,
    }
}

/// Returns a verified close or distant thunder SFX path.
pub fn thunder_sfx_path(distant: bool, variant_idx: usize) -> &'static str {
    let table = if distant { &AMB_THUNDER_DISTANT } else { &AMB_THUNDER_CLOSE };
    table[variant_idx % table.len()]
}

/// Smooth bounded flicker multiplier for interior Oblivion candles/braziers/torches.
#[allow(dead_code)]
pub fn interior_light_flicker_factor(time_secs: f32, phase: f32, speed: f32) -> f32 {
    let t = if time_secs.is_finite() { time_secs } else { 0.0 };
    let p = if phase.is_finite() { phase } else { 0.0 };
    let s = if speed.is_finite() { speed.max(0.0) } else { 1.0 };
    let raw = 0.90 + 0.10 * (t * s * 5.0 + p).sin() + 0.05 * (t * s * 11.3 + p * 1.7).cos();
    raw.clamp(0.75, 1.15)
}

/// Runtime Oblivion weather, thunder cadence, and Secunda lunar phase state.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionWeatherState {
    pub kind: OblivionWeatherKind,
    pub secunda_phase: SecundaPhase,
    pub day_index: u32,
    pub thunder_timer_secs: f32,
    pub thunder_interval_secs: f32,
    pub thunder_counter: usize,
    pub pending_thunder_sfx: Option<&'static str>,
    pub precip_mesh: Option<&'static str>,
    pub active_ambient_sfx: &'static [&'static str],
}

impl Default for OblivionWeatherState {
    fn default() -> Self {
        Self {
            kind: OblivionWeatherKind::Clear,
            secunda_phase: SecundaPhase::from_day_index(0),
            day_index: 0,
            thunder_timer_secs: 0.0,
            thunder_interval_secs: 14.0,
            thunder_counter: 0,
            pending_thunder_sfx: None,
            precip_mesh: weather_precip_mesh(OblivionWeatherKind::Clear),
            active_ambient_sfx: weather_ambient_sfx(OblivionWeatherKind::Clear),
        }
    }
}

// ============================================================================
// 5. Horse Rig & Mount Hook (NO "Rider" node in horse skeleton.nif!)
// ============================================================================

#[allow(dead_code)]
pub const HORSE_SKELETON_NIF: &str = "meshes\\creatures\\horse\\skeleton.nif";
pub const HORSE_ATTACH_BONE: &str = "Bip02 Spine1";
#[allow(dead_code)]
pub const HORSE_FALLBACK_ATTACH_BONE: &str = "Bip02 Pelvis";
#[allow(dead_code)]
pub const HORSE_MOUNT_KF: &str = "meshes\\creatures\\horse\\idleanims\\horsemount.kf";
#[allow(dead_code)]
pub const HORSE_DISMOUNT_KF: &str = "meshes\\creatures\\horse\\idleanims\\horsedismount.kf";
pub const HORSE_IDLE_KF: &str = "meshes\\creatures\\horse\\idle.kf";
pub const HORSE_FORWARD_KF: &str = "meshes\\creatures\\horse\\forward.kf";
pub const HORSE_FAST_FORWARD_KF: &str = "meshes\\creatures\\horse\\fastforward.kf";
pub const HORSE_BACKWARD_KF: &str = "meshes\\creatures\\horse\\backward.kf";
pub const HORSE_JUMP_START_KF: &str = "meshes\\creatures\\horse\\jumpstart.kf";
pub const HORSE_JUMP_LOOP_KF: &str = "meshes\\creatures\\horse\\jumploop.kf";
#[allow(dead_code)]
pub const HORSE_JUMP_LAND_KF: &str = "meshes\\creatures\\horse\\jumpland.kf";
pub const HORSE_SWIM_BACKWARD_KF: &str = "meshes\\creatures\\horse\\swimbackward.kf";
pub const HORSE_SWIM_FORWARD_KF: &str = "meshes\\creatures\\horse\\swimforward.kf";
pub const HORSE_SWIM_IDLE_KF: &str = "meshes\\creatures\\horse\\swimidle.kf";

/// Official `DLCHorseArmor.bsa` armor variants.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OblivionHorseArmorKind {
    None,
    Elven,
    Steel,
}

/// Verified body + bridle NIF paths for an armored horse.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HorseArmorNifs {
    pub body: &'static str,
    pub bridle: &'static str,
}

/// Returns the verified `DLCHorseArmor.bsa` NIF pair for `armor_kind`, or `None` when unarmored.
#[allow(dead_code)]
pub const fn horse_armor_nifs(armor_kind: OblivionHorseArmorKind) -> Option<HorseArmorNifs> {
    match armor_kind {
        OblivionHorseArmorKind::None => None,
        OblivionHorseArmorKind::Elven => Some(HorseArmorNifs {
            body: "meshes\\creatures\\horse\\armorelven.nif",
            bridle: "meshes\\creatures\\horse\\bridleelven.nif",
        }),
        OblivionHorseArmorKind::Steel => Some(HorseArmorNifs {
            body: "meshes\\creatures\\horse\\armorsteel.nif",
            bridle: "meshes\\creatures\\horse\\bridlesteel.nif",
        }),
    }
}

/// Selects the verified horse creature KF animation path for the current movement state.
pub fn horse_locomotion_kf(speed_ratio: f32, airborne: bool, swimming: bool) -> &'static str {
    let s = if speed_ratio.is_finite() { speed_ratio } else { 0.0 };
    if swimming {
        return if s < -0.05 {
            HORSE_SWIM_BACKWARD_KF
        } else if s > 0.05 {
            HORSE_SWIM_FORWARD_KF
        } else {
            HORSE_SWIM_IDLE_KF
        };
    }
    if airborne {
        return if s.abs() > 0.15 {
            HORSE_JUMP_LOOP_KF
        } else {
            HORSE_JUMP_START_KF
        };
    }
    if s < -0.05 {
        HORSE_BACKWARD_KF
    } else if s > 0.65 {
        HORSE_FAST_FORWARD_KF
    } else if s > 0.05 {
        HORSE_FORWARD_KF
    } else {
        HORSE_IDLE_KF
    }
}

/// Picks the real attach bone from the horse skeleton (`Bip02 Spine1`, fallback `Bip02 Pelvis`).
#[allow(dead_code)]
pub fn resolve_horse_attach_bone(available_bones: &[&str]) -> &'static str {
    if available_bones.contains(&HORSE_ATTACH_BONE) {
        HORSE_ATTACH_BONE
    } else {
        HORSE_FALLBACK_ATTACH_BONE
    }
}

/// Runtime player mount state tracking active horse animation, live entity binding,
/// verified `Bip02 Spine1` attachment, armor NIFs, and Shadowmere unconscious storage.
#[derive(Resource, Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct OblivionHorseMountState {
    pub mounted: bool,
    pub mount_form_id: Option<u32>,
    pub mounted_entity: Option<Entity>,
    pub attach_bone: &'static str,
    pub attach_bone_entity: Option<Entity>,
    pub armor_kind: OblivionHorseArmorKind,
    pub armor_attached_entity: Option<Entity>,
    pub horse_state: Option<HorseState>,
    pub shadowmere_storage: BTreeMap<FormId, u32>,
    pub shadowmere_storage_open: bool,
    pub speed_ratio: f32,
    pub airborne: bool,
    pub swimming: bool,
    pub active_kf: &'static str,
}

impl Default for OblivionHorseMountState {
    fn default() -> Self {
        Self {
            mounted: false,
            mount_form_id: None,
            mounted_entity: None,
            attach_bone: HORSE_ATTACH_BONE,
            attach_bone_entity: None,
            armor_kind: OblivionHorseArmorKind::None,
            armor_attached_entity: None,
            horse_state: None,
            shadowmere_storage: BTreeMap::new(),
            shadowmere_storage_open: false,
            speed_ratio: 0.0,
            airborne: false,
            swimming: false,
            active_kf: HORSE_IDLE_KF,
        }
    }
}

// ============================================================================
// 6. Live World Visual Markers, Leveled Cell Spawns, RPG/Stealth & Interactables
// ============================================================================

/// Marker on the spawned left-hand `Torch02` BSA NIF root entity.
#[derive(Component)]
pub struct OblivionTorchVisual {
    pub lit: bool,
}

/// Marker on the additive billboard flame quad at the lit `Torch02` tip.
#[derive(Component)]
pub struct OblivionTorchFlameVisual;

/// Marker on the live Bevy `PointLight` paired with `Torch02`.
#[derive(Component)]
pub struct OblivionTorchLight;

/// Marker on the Secunda lunar billboard quad displaying verified `textures\sky\secunda_*.dds`.
#[derive(Component)]
pub struct OblivionSecundaMoonDisc {
    pub shown_phase: Option<SecundaPhase>,
}

/// Marker on the active BSA weather precipitation NIF (`rainlight.nif`/`rainheavy.nif`/`snow.nif`).
#[derive(Component)]
pub struct OblivionPrecipVisual {
    pub mesh_path: &'static str,
}

/// Marker on a spawned `DLCHorseArmor.bsa` barding mesh attached to a mounted horse.
#[derive(Component)]
pub struct OblivionHorseArmorVisual;

/// Resolved leveled entry spawned for a cell (`LVLC`/`LVLI`/`LVSP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLeveledSpawn {
    pub list_form_id: FormId,
    pub kind: LeveledListKind,
    pub resolved: Vec<(FormId, u16)>,
}

/// Live `LVLC`/`LVLI`/`LVSP` registry and 73-hour cell respawn tracker.
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionLeveledWorldState {
    pub lists_loaded: bool,
    pub lists: BTreeMap<FormId, LeveledListDef>,
    pub respawn_tracker: CellRespawnTracker,
    pub active_cell_id: Option<u32>,
    pub cell_spawns: BTreeMap<u32, Vec<ResolvedLeveledSpawn>>,
}

/// Live Oblivion 17-GMST Stealth Detection & sneak-attack state computed each frame.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionStealthState {
    pub detection_level: f32,
    pub status: StealthStatus,
    pub alert_tier: StealthAlertTier,
    pub sneaking: bool,
    pub current_light_level: f32,
    pub nearest_detector: Option<FormId>,
    pub last_sneak_mult: f32,
    pub pickpocket_cooldowns: PickpocketCooldownTracker,
}

impl Default for OblivionStealthState {
    fn default() -> Self {
        Self {
            detection_level: -25.0,
            status: StealthStatus::Hidden,
            alert_tier: StealthAlertTier::Unseen,
            sneaking: false,
            current_light_level: 25.0,
            nearest_detector: None,
            last_sneak_mult: 1.0,
            pickpocket_cooldowns: PickpocketCooldownTracker::default(),
        }
    }
}

/// Live GAP-09 movement speed & active 84 Mastery Perk runtime snapshot.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct OblivionProgressionRuntime {
    pub effective_speed: f32,
    pub over_encumbered: bool,
    pub worn_weight: f32,
    pub race_height: f32,
    pub perks: MasteryPerkEffects,
    pub air_time_secs: f32,
    pub was_jumping: bool,
    pub last_fall_damage: f32,
    pub last_jump_fatigue_cost: f32,
}

impl Default for OblivionProgressionRuntime {
    fn default() -> Self {
        let defaults = OblivionCharacterState::default();
        Self {
            effective_speed: 106.0,
            over_encumbered: false,
            worn_weight: 0.0,
            race_height: 1.0,
            perks: evaluate_mastery_perks(&defaults),
            air_time_secs: 0.0,
            was_jumping: false,
            last_fall_damage: 0.0,
            last_jump_fatigue_cost: 30.0,
        }
    }
}

/// Live world interactable states: Flora/Nirnroot, Beds -> Sleep-to-Level-Up, 35 Ayleid Wells,
/// 20 Doomstones, 3 Runestones, and timed Dungeon Traps.
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionInteractablesState {
    pub flora_nodes: BTreeMap<FormId, FloraNode>,
    pub nirnroot: NirnrootTracker,
    pub ayleid_wells: AyleidWellTracker,
    pub doomstones: DoomstoneTracker,
    pub runestones: RunestoneTracker,
    pub traps: BTreeMap<FormId, AyleidTrapState>,
    pub pending_sleep_level_up: Option<SleepLevelUpSession>,
    pub active_nirnroot_hum_sfx: Option<&'static str>,
    pub last_activated_summary: Option<String>,
    pub well_rng_counter: u64,
    pub harvested_refs: BTreeSet<u32>,
}

/// Entity-free snapshot of live Oblivion world caches persisted via
/// `nvforever::oblivion_world::SAVE_HOOK` (never captures Bevy `Entity` IDs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OblivionWorldCacheSnapshot {
    pub mounted_horse_ref: Option<u32>,
    pub horse_state: Option<HorseState>,
    pub shadowmere_storage: BTreeMap<FormId, u32>,
    pub respawn_tracker: CellRespawnTracker,
    pub active_cell_id: Option<u32>,
    pub flora_nodes: BTreeMap<FormId, FloraNode>,
    pub harvested_refs: BTreeSet<u32>,
    pub nirnroot: NirnrootTracker,
    pub ayleid_wells: AyleidWellTracker,
    pub doomstones: DoomstoneTracker,
    pub runestones: RunestoneTracker,
    pub traps: BTreeMap<FormId, AyleidTrapState>,
    pub well_rng_counter: u64,
    pub sneaking: bool,
    pub detection_level: f32,
    pub pickpocket_cooldowns: PickpocketCooldownTracker,
    pub torch_remaining_burn_secs: f32,
    pub torch_submerged_extinguished: bool,
    pub torch_active_instance_id: u32,
    pub torch_remaining_by_instance: BTreeMap<u32, f32>,
}

/// Captures `OblivionTorchState` burn/extinguish state into an existing snapshot.
pub fn snapshot_torch_into(snap: &mut OblivionWorldCacheSnapshot, torch: &OblivionTorchState) {
    snap.torch_remaining_burn_secs = torch.remaining_burn_secs;
    snap.torch_submerged_extinguished = torch.submerged_extinguished;
    snap.torch_active_instance_id = torch.active_instance_id;
    snap.torch_remaining_by_instance = torch.remaining_by_instance.clone();
    snap.torch_remaining_by_instance
        .insert(torch.active_instance_id, torch.remaining_burn_secs.max(0.0));
}

/// Restores `OblivionTorchState` burn/extinguish state from a loaded snapshot.
pub fn hydrate_torch_from(snap: &OblivionWorldCacheSnapshot, torch: &mut OblivionTorchState) {
    torch.active_instance_id = snap.torch_active_instance_id;
    torch.remaining_by_instance = snap
        .torch_remaining_by_instance
        .iter()
        .filter(|(_, v)| v.is_finite() && **v >= 0.0)
        .map(|(&k, &v)| (k, v))
        .collect();
    torch.remaining_burn_secs = if snap.torch_remaining_burn_secs.is_finite()
        && snap.torch_remaining_burn_secs >= 0.0
    {
        snap.torch_remaining_burn_secs
    } else {
        DEFAULT_TORCH_BURN_SECS
    };
    torch
        .remaining_by_instance
        .entry(torch.active_instance_id)
        .or_insert(torch.remaining_burn_secs);
    torch.submerged_extinguished = snap.torch_submerged_extinguished;
}

/// Classifies an Oblivion dungeon trap kind from record EDID and model NIF path
/// rather than hardcoding `SwingingBlade`.
pub fn classify_ayleid_trap_kind(
    edid: Option<&str>,
    model_path: Option<&str>,
) -> fnv_game::oblivion_living_world::AyleidTrapKind {
    use fnv_game::oblivion_living_world::AyleidTrapKind;
    let combined = format!(
        "{} {}",
        edid.unwrap_or(""),
        model_path.unwrap_or("")
    )
    .to_ascii_lowercase();
    if combined.contains("spike") || combined.contains("ironmaiden") || combined.contains("spear") {
        AyleidTrapKind::Spike
    } else if combined.contains("dart") || combined.contains("arrow") {
        AyleidTrapKind::Dart
    } else if combined.contains("gas") || combined.contains("poison") || combined.contains("vent") {
        AyleidTrapKind::Gas
    } else if combined.contains("collapse")
        || combined.contains("boulder")
        || combined.contains("rock")
        || combined.contains("log")
        || combined.contains("floor")
        || combined.contains("fall")
    {
        AyleidTrapKind::CollapseFloor
    } else {
        AyleidTrapKind::SwingingBlade
    }
}

/// Captures a pure, entity-free snapshot of Oblivion world caches.
pub fn snapshot_oblivion_world_caches(
    horse: &OblivionHorseMountState,
    leveled: &OblivionLeveledWorldState,
    interactables: &OblivionInteractablesState,
    stealth: &OblivionStealthState,
) -> OblivionWorldCacheSnapshot {
    OblivionWorldCacheSnapshot {
        mounted_horse_ref: horse.mount_form_id,
        horse_state: horse.horse_state.clone(),
        shadowmere_storage: horse.shadowmere_storage.clone(),
        respawn_tracker: leveled.respawn_tracker.clone(),
        active_cell_id: leveled.active_cell_id,
        flora_nodes: interactables.flora_nodes.clone(),
        harvested_refs: interactables.harvested_refs.clone(),
        nirnroot: interactables.nirnroot.clone(),
        ayleid_wells: interactables.ayleid_wells.clone(),
        doomstones: interactables.doomstones.clone(),
        runestones: interactables.runestones.clone(),
        traps: interactables.traps.clone(),
        well_rng_counter: interactables.well_rng_counter,
        sneaking: stealth.sneaking,
        detection_level: stealth.detection_level,
        pickpocket_cooldowns: stealth.pickpocket_cooldowns.clone(),
        torch_remaining_burn_secs: DEFAULT_TORCH_BURN_SECS,
        torch_submerged_extinguished: false,
        torch_active_instance_id: 0,
        torch_remaining_by_instance: BTreeMap::new(),
    }
}

/// Hydrates Oblivion world caches from a persisted snapshot, always clearing
/// disposable Bevy `Entity` handles so no stale entity IDs survive load.
pub fn hydrate_oblivion_world_caches(
    snap: &OblivionWorldCacheSnapshot,
    horse: &mut OblivionHorseMountState,
    leveled: &mut OblivionLeveledWorldState,
    interactables: &mut OblivionInteractablesState,
    stealth: &mut OblivionStealthState,
) {
    horse.mount_form_id = snap.mounted_horse_ref;
    horse.mounted = snap.mounted_horse_ref.is_some();
    horse.horse_state = snap.horse_state.clone();
    horse.shadowmere_storage = snap.shadowmere_storage.clone();
    horse.mounted_entity = None;
    horse.attach_bone_entity = None;
    horse.armor_attached_entity = None;
    horse.shadowmere_storage_open = false;

    leveled.respawn_tracker = snap.respawn_tracker.clone();
    leveled.active_cell_id = snap.active_cell_id;
    leveled.cell_spawns.clear();

    interactables.flora_nodes = snap.flora_nodes.clone();
    interactables.harvested_refs = snap.harvested_refs.clone();
    interactables.nirnroot = snap.nirnroot.clone();
    interactables.ayleid_wells = snap.ayleid_wells.clone();
    interactables.doomstones = snap.doomstones.clone();
    interactables.runestones = snap.runestones.clone();
    interactables.traps = snap.traps.clone();
    interactables.well_rng_counter = snap.well_rng_counter;
    interactables.pending_sleep_level_up = None;

    stealth.sneaking = snap.sneaking;
    stealth.detection_level = snap.detection_level;
    stealth.pickpocket_cooldowns = snap.pickpocket_cooldowns.clone();
    stealth.nearest_detector = None;
}

/// Clears all stale Oblivion world caches on New Game, Load, or profile switch.
pub fn reset_oblivion_world_caches(
    horse: &mut OblivionHorseMountState,
    leveled: &mut OblivionLeveledWorldState,
    interactables: &mut OblivionInteractablesState,
    stealth: &mut OblivionStealthState,
) {
    *horse = OblivionHorseMountState::default();
    leveled.respawn_tracker = CellRespawnTracker::default();
    leveled.active_cell_id = None;
    leveled.cell_spawns.clear();
    *interactables = OblivionInteractablesState::default();
    *stealth = OblivionStealthState::default();
}

/// Builds a 4-vertex textured billboard quad mesh (no synthetic 3D Bevy primitives).
pub fn build_billboard_quad_mesh(size: f32) -> Mesh {
    let half = size * 0.5;
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [-half, -half, 0.0],
            [half, -half, 0.0],
            [half, half, 0.0],
            [-half, half, 0.0],
        ],
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_NORMAL,
        vec![[0.0, 0.0, 1.0]; 4],
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_UV_0,
        vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
    );
    mesh.insert_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3]));
    mesh
}

/// Maps live `SkyState::weather` fields onto `OblivionWeatherKind`.
pub fn weather_kind_from_sky(weather: &fnv_world::sky::Weather) -> OblivionWeatherKind {
    if let Some(ref model) = weather.precipitation_model {
        let low = model.to_ascii_lowercase();
        if low.contains("snow") {
            return OblivionWeatherKind::Snow;
        }
        if low.contains("rainheavy") || weather.lightning_frequency > 0 {
            return OblivionWeatherKind::Thunderstorm;
        }
        if low.contains("rain") {
            return OblivionWeatherKind::Rain;
        }
    }
    if (weather.classification & 0x08) != 0 {
        return OblivionWeatherKind::Snow;
    }
    if (weather.classification & 0x04) != 0 || weather.rainy {
        return if weather.lightning_frequency > 0 {
            OblivionWeatherKind::Thunderstorm
        } else {
            OblivionWeatherKind::Rain
        };
    }
    if let Some(ref edid) = weather.edid {
        let low = edid.to_ascii_lowercase();
        if low.contains("fog") {
            return OblivionWeatherKind::Fog;
        }
        if low.contains("overcast") {
            return OblivionWeatherKind::Overcast;
        }
        if low.contains("cloud") {
            return OblivionWeatherKind::Cloudy;
        }
    }
    if (weather.classification & 0x02) != 0 {
        OblivionWeatherKind::Cloudy
    } else {
        OblivionWeatherKind::Clear
    }
}

/// Evaluates Oblivion's effective sneak or power-attack multiplier (`GAP-02`: 6x 1H/H2H,
/// 3x bow, 1x 2H/spells, `max(sneak, power_attack)` never stacks).
pub fn evaluate_oblivion_attack_multiplier(
    kind: SneakAttackKind,
    sneak_skill: u8,
    undetected: bool,
    power_attack_mult: f32,
) -> f32 {
    let sneak_mult = if undetected {
        sneak_attack_multiplier(kind, sneak_skill)
    } else {
        1.0
    };
    effective_sneak_or_power_attack_multiplier(sneak_mult, power_attack_mult)
}

/// Validates a reverse-pickpocket item placement (`GAP-24`: strictly 0-weight items only).
pub fn validate_oblivion_reverse_pickpocket(item_weight: f32) -> bool {
    can_reverse_pickpocket_item(item_weight)
}

/// Commits a pending Bed Sleep-to-Level-Up session on `game.player.oblivion`.
#[allow(dead_code)]
pub fn commit_pending_sleep_level_up(
    interactables: &mut OblivionInteractablesState,
    state: &mut OblivionCharacterState,
    chosen: [OblivionAttribute; 3],
) -> Option<u32> {
    let session = interactables.pending_sleep_level_up.as_ref()?;
    match session.commit(state, chosen) {
        Ok(new_level) => {
            interactables.pending_sleep_level_up = None;
            Some(new_level)
        }
        Err(_) => None,
    }
}

// ============================================================================
// Bevy Plugin & Gated Update Systems
// ============================================================================



pub fn step_torch_state(torch: &mut OblivionTorchState, elapsed_secs: f32, dt: f32, eye_submerged: bool) {
    torch.pending_sfx = None;
    let step_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    if torch.equipped_left_hand && eye_submerged && !torch.submerged_extinguished {
        torch.submerged_extinguished = true;
        torch.pending_sfx = Some(TORCH02_SFX_EXTINGUISH);
    }
    let lit = torch.equipped_left_hand && !torch.submerged_extinguished && torch.remaining_burn_secs > 0.0;
    if lit {
        torch.remaining_burn_secs = (torch.remaining_burn_secs - step_dt).max(0.0);
        if torch.remaining_burn_secs <= 0.0 {
            torch.pending_sfx = Some(TORCH02_SFX_EXTINGUISH);
        }
    }
    if torch.equipped_left_hand {
        torch
            .remaining_by_instance
            .insert(torch.active_instance_id, torch.remaining_burn_secs.max(0.0));
    }
    let now_lit = torch.equipped_left_hand && !torch.submerged_extinguished && torch.remaining_burn_secs > 0.0;
    torch.current_intensity = if now_lit {
        torch_flicker_intensity(elapsed_secs, torch.base_intensity)
    } else {
        0.0
    };
    torch.active_spec = torch_point_light_spec(now_lit, torch.current_intensity);
}

pub fn step_weather_state(weather: &mut OblivionWeatherState, dt: f32) {
    weather.secunda_phase = SecundaPhase::from_day_index(weather.day_index);
    weather.precip_mesh = weather_precip_mesh(weather.kind);
    weather.active_ambient_sfx = weather_ambient_sfx(weather.kind);
    weather.pending_thunder_sfx = None;

    if weather.kind != OblivionWeatherKind::Thunderstorm {
        weather.thunder_timer_secs = 0.0;
        return;
    }
    let step_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    if !weather.thunder_timer_secs.is_finite() || weather.thunder_timer_secs < 0.0 {
        weather.thunder_timer_secs = 0.0;
    }
    weather.thunder_timer_secs += step_dt;
    let interval = if weather.thunder_interval_secs.is_finite() {
        weather.thunder_interval_secs.max(1.0)
    } else {
        1.0
    };
    if weather.thunder_timer_secs >= interval {
        weather.thunder_timer_secs -= interval;
        let distant = weather.thunder_counter % 2 == 1;
        weather.pending_thunder_sfx = Some(thunder_sfx_path(distant, weather.thunder_counter));
        weather.thunder_counter = weather.thunder_counter.wrapping_add(1);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn check_actor_pose(origin: Vec3, pos: [f32; 3]) {
        let root = GlobalTransform::from(Transform::from_rotation(Quat::from_rotation_x(
            -std::f32::consts::FRAC_PI_2,
        )));
        let cell = root * Transform::from_translation(origin);
        let mut local = Transform::from_scale(Vec3::splat(1.2));
        let heading = 0.73_f32;
        set_cell_actor_pose(&mut local, &cell, pos, heading);
        assert_eq!(local.scale, Vec3::splat(1.2));
        assert!((local.rotation * Vec3::Z).abs_diff_eq(Vec3::Z, 1e-6));
        let forward = Vec3::new(heading.sin(), heading.cos(), 0.0);
        assert!((local.rotation * Vec3::Y).abs_diff_eq(forward, 1e-6));
        let world = nvf_play::space::to_game((cell * local).translation());
        assert!(Vec3::from(world).abs_diff_eq(Vec3::from(pos), 0.002));
    }

    #[test]
    fn imperial_dungeon_actor_placements_survive_ai_registration() {
        // [observed: Oblivion.esm CELL 0001FBB9 ACHR DATA, rounded to game units]
        // Valen Dreth, Uriel Septim, Baurus, Glenroy and Renote respectively.
        // Single-owner actor spawning: residents::drive owns TES4 actors when
        // resident AI is active (`all == true`) so the cell streamer never spawns twins.
        assert!(nvf_play::oblivion_session::resident_owns_actors(true, true));
        for pos in [
            [-250., -69., -100.],
            [-535., 1157., 489.],
            [-513., 1195., 514.],
            [-504., 1093., 458.],
            [-477., 1144., 487.],
        ] {
            check_actor_pose(Vec3::ZERO, pos);
        }
    }

    #[test]
    fn interior_actor_pose_round_trip() {
        check_actor_pose(Vec3::ZERO, [119.1, -438.4, -189.5]);
    }

    #[test]
    fn exterior_actor_pose_round_trip() {
        check_actor_pose(Vec3::new(-4096.0, 8192.0, 0.0), [-3500.0, 8448.0, 123.5]);
    }

    #[test]
    fn torch02_spec_and_flicker_bounds() {
        let lit = torch_point_light_spec(true, 1.5);
        assert_eq!(lit.form_id, 0x0002_CF9F);
        assert_eq!(lit.mesh_path, "meshes\\lights\\torch02.nif");
        assert_eq!(lit.radius, 768.0);
        assert_eq!(lit.color_rgb, [184, 123, 69]);
        assert_eq!(lit.flags, 0x3B);
        assert_eq!(lit.loop_sfx, "sound\\fx\\itm\\itm_torchheld_lp.wav");
        assert_eq!(lit.equip_sfx, "sound\\fx\\itm\\itm_torchheld_equip.wav");
        assert_eq!(lit.extinguish_sfx, "sound\\fx\\itm\\itm_torchheld_ext.wav");

        let unlit = torch_point_light_spec(false, 1.5);
        assert_eq!(unlit.mesh_path, "meshes\\lights\\torch02noflame.nif");
        assert_eq!(unlit.intensity, 0.0);

        for i in 0..200 {
            let t = i as f32 * 0.13;
            let f = torch_flicker_intensity(t, 2.0);
            assert!(f >= 2.0 * TORCH_FLICKER_MIN_RATIO - 1e-4);
            assert!(f <= 2.0 * TORCH_FLICKER_MAX_RATIO + 1e-4);
        }
        assert_eq!(torch_flicker_intensity(1.0, 0.0), 0.0);
    }

    #[test]
    fn footstep_and_physics_collision_sfx_paths() {
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Earth, false, 10), "sound\\fx\\fst\\earth\\fst_earth_11.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Earth, true, 1), "sound\\fx\\fst\\earthland\\fst_earthland_02.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Stone, false, 0), "sound\\fx\\fst\\stone\\fst_stone_01.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::HorseRide, false, 7), "sound\\fx\\fst\\horseride\\fst_horseride_08.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Dodge, false, 0), "sound\\fx\\fst\\dodge\\fst_dodge.wav");
        assert_eq!(footstep_sfx_path(OblivionSurfaceMaterial::Dodge, false, 1), "sound\\fx\\fst\\dodge\\fst_dodgebackward.wav");

        assert_eq!(
            physics_collision_sfx_path(OblivionPhysicsMaterial::Chain, OblivionImpactWeight::Light, 0),
            "sound\\fx\\phy\\genericcollisions\\chain\\phy_chain_01.wav"
        );
        assert_eq!(
            physics_collision_sfx_path(OblivionPhysicsMaterial::Cloth, OblivionImpactWeight::Heavy, 1),
            "sound\\fx\\phy\\genericcollisions\\cloth\\heavy\\phy_cloth_h_02.wav"
        );
        assert_eq!(
            physics_collision_sfx_path(OblivionPhysicsMaterial::Metal, OblivionImpactWeight::Medium, 3),
            "sound\\fx\\phy\\genericcollisions\\metal\\medium\\phy_metal_m_04.wav"
        );
    }

    #[test]
    fn water_breath_muffle_and_lava() {
        let mut water = OblivionWaterEnvState::default();
        let step1 = tick_water_environment(&mut water, 2.0, true, true, false, false, 40.0);
        assert!(step1.swimming);
        assert!(!step1.drowning);
        assert_eq!(step1.audio_muffle_factor, WATER_LOWPASS_MUFFLE_FACTOR);
        assert_eq!(step1.fog_color_rgb, Some(WATER_FOG_COLOR_RGB));

        let step2 = tick_water_environment(&mut water, 30.0, true, true, false, false, 40.0);
        assert!(step2.drowning);
        assert!(step2.drowning_damage > 0.0);

        let lava = tick_water_environment(&mut water, 1.0, false, true, true, true, 40.0);
        assert!(!lava.drowning);
        assert_eq!(lava.lava_damage, LAVA_DPS);
        assert_eq!(lava.fog_color_rgb, Some(LAVA_FOG_COLOR_RGB));
    }

    #[test]
    fn weather_secunda_thunder_and_flicker() {
        let phases = [
            SecundaPhase::New,
            SecundaPhase::OneWax,
            SecundaPhase::HalfWax,
            SecundaPhase::ThreeWax,
            SecundaPhase::Full,
            SecundaPhase::ThreeWan,
            SecundaPhase::HalfWan,
            SecundaPhase::OneWan,
        ];
        for (i, phase) in phases.iter().enumerate() {
            assert_eq!(SecundaPhase::from_day_index(i as u32), *phase);
            assert!(phase.texture_path().starts_with("textures\\sky\\secunda_"));
            assert!(phase.texture_path().ends_with(".dds"));
        }
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Rain), Some("meshes\\sky\\rainlight.nif"));
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Thunderstorm), Some("meshes\\sky\\rainheavy.nif"));
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Snow), Some("meshes\\sky\\snow.nif"));
        assert_eq!(weather_precip_mesh(OblivionWeatherKind::Clear), None);
        assert_eq!(thunder_sfx_path(false, 0), "sound\\fx\\ambient\\thunder\\amb_thunder_01.wav");
        assert_eq!(thunder_sfx_path(true, 3), "sound\\fx\\ambient\\thunderdistant\\amb_thunderdistant_04.wav");

        let f = interior_light_flicker_factor(3.7, 0.5, 1.2);
        assert!((0.75..=1.15).contains(&f));
    }

    #[test]
    fn horse_rig_uses_real_bip02_bones_and_kfs() {
        assert!(!HORSE_ATTACH_BONE.to_ascii_lowercase().contains("rider"));
        assert_eq!(HORSE_ATTACH_BONE, "Bip02 Spine1");
        assert_eq!(HORSE_FALLBACK_ATTACH_BONE, "Bip02 Pelvis");
        assert_eq!(resolve_horse_attach_bone(&["Bip02 Pelvis", "Bip02 Spine1"]), "Bip02 Spine1");
        assert_eq!(resolve_horse_attach_bone(&["Bip02 Pelvis"]), "Bip02 Pelvis");

        assert_eq!(horse_locomotion_kf(0.0, false, false), "meshes\\creatures\\horse\\idle.kf");
        assert_eq!(horse_locomotion_kf(0.4, false, false), "meshes\\creatures\\horse\\forward.kf");
        assert_eq!(horse_locomotion_kf(0.9, false, false), "meshes\\creatures\\horse\\fastforward.kf");
        assert_eq!(horse_locomotion_kf(-0.3, false, false), "meshes\\creatures\\horse\\backward.kf");
        assert_eq!(horse_locomotion_kf(0.0, true, false), "meshes\\creatures\\horse\\jumpstart.kf");
        assert_eq!(horse_locomotion_kf(0.5, true, false), "meshes\\creatures\\horse\\jumploop.kf");
        assert_eq!(horse_locomotion_kf(-0.2, false, true), "meshes\\creatures\\horse\\swimbackward.kf");

        let elven = horse_armor_nifs(OblivionHorseArmorKind::Elven);
        assert_eq!(
            elven.map(|a| (a.body, a.bridle)),
            Some(("meshes\\creatures\\horse\\armorelven.nif", "meshes\\creatures\\horse\\bridleelven.nif"))
        );
        let steel = horse_armor_nifs(OblivionHorseArmorKind::Steel);
        assert_eq!(
            steel.map(|a| (a.body, a.bridle)),
            Some(("meshes\\creatures\\horse\\armorsteel.nif", "meshes\\creatures\\horse\\bridlesteel.nif"))
        );
        assert_eq!(horse_armor_nifs(OblivionHorseArmorKind::None), None);
    }

    #[test]
    fn fnv_gate_default_is_false() {
        assert!(!nvf_assets::data::oblivion_game());
    }

    #[test]
    fn world_helpers_attack_mult_weather_and_quad_mesh() {
        // GAP-02: 6x 1H, 3x bow, 1x 2H/spells, max(sneak, power) never stacks.
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::OneHandedMelee, 25, true, 3.0), 6.0);
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::Bow, 25, true, 1.0), 3.0);
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::TwoHandedMelee, 100, true, 2.5), 2.5);
        assert_eq!(evaluate_oblivion_attack_multiplier(SneakAttackKind::Spell, 100, true, 1.0), 1.0);
        assert!(validate_oblivion_reverse_pickpocket(0.0));
        assert!(!validate_oblivion_reverse_pickpocket(0.5));

        // Weather mapping from live SkyState::weather.
        let rain_w = fnv_world::sky::Weather {
            precipitation_model: Some("Sky\\RainLight.NIF".to_string()),
            classification: 4,
            ..Default::default()
        };
        assert_eq!(weather_kind_from_sky(&rain_w), OblivionWeatherKind::Rain);
        let storm_w = fnv_world::sky::Weather {
            precipitation_model: Some("Sky\\RainHeavy.NIF".to_string()),
            lightning_frequency: 120,
            classification: 4,
            ..Default::default()
        };
        assert_eq!(weather_kind_from_sky(&storm_w), OblivionWeatherKind::Thunderstorm);
        let snow_w = fnv_world::sky::Weather {
            precipitation_model: Some("Sky\\Snow.NIF".to_string()),
            classification: 8,
            ..Default::default()
        };
        assert_eq!(weather_kind_from_sky(&snow_w), OblivionWeatherKind::Snow);

        // Explicit 4-vertex billboard quad mesh (zero synthetic 3D Bevy primitives).
        let quad = build_billboard_quad_mesh(100.0);
        assert_eq!(quad.count_vertices(), 4);
    }

    #[test]
    fn p0_5_world_cache_snapshot_hydrate_and_reset_drops_entities() {
        let mut horse = OblivionHorseMountState {
            mounted: true,
            mount_form_id: Some(0x0003_2BF5),
            mounted_entity: Some(Entity::from_bits(42)),
            attach_bone_entity: Some(Entity::from_bits(43)),
            armor_attached_entity: Some(Entity::from_bits(44)),
            shadowmere_storage_open: true,
            ..Default::default()
        };
        horse.shadowmere_storage.insert(FormId(0x0000_000F), 250);

        let leveled = OblivionLeveledWorldState {
            active_cell_id: Some(0x1234),
            ..Default::default()
        };
        let mut interactables = OblivionInteractablesState {
            well_rng_counter: 9,
            ..Default::default()
        };
        interactables.harvested_refs.insert(0x0005_5555);
        let stealth = OblivionStealthState {
            sneaking: true,
            detection_level: 37.5,
            nearest_detector: Some(FormId(0x0002_0001)),
            ..Default::default()
        };

        let snap = snapshot_oblivion_world_caches(&horse, &leveled, &interactables, &stealth);
        let mut h2 = OblivionHorseMountState::default();
        let mut l2 = OblivionLeveledWorldState::default();
        let mut i2 = OblivionInteractablesState::default();
        let mut s2 = OblivionStealthState::default();
        hydrate_oblivion_world_caches(&snap, &mut h2, &mut l2, &mut i2, &mut s2);

        assert!(h2.mounted);
        assert_eq!(h2.mount_form_id, Some(0x0003_2BF5));
        assert_eq!(h2.mounted_entity, None);
        assert_eq!(h2.attach_bone_entity, None);
        assert_eq!(h2.armor_attached_entity, None);
        assert!(!h2.shadowmere_storage_open);
        assert_eq!(h2.shadowmere_storage.get(&FormId(0x0000_000F)), Some(&250));
        assert_eq!(l2.active_cell_id, Some(0x1234));
        assert!(i2.harvested_refs.contains(&0x0005_5555));
        assert_eq!(i2.well_rng_counter, 9);
        assert!(s2.sneaking);
        assert!((s2.detection_level - 37.5).abs() < 1e-4);
        assert_eq!(s2.nearest_detector, None);

        reset_oblivion_world_caches(&mut h2, &mut l2, &mut i2, &mut s2);
        assert!(!h2.mounted);
        assert!(h2.shadowmere_storage.is_empty());
        assert_eq!(l2.active_cell_id, None);
        assert!(i2.harvested_refs.is_empty());
        assert!(!s2.sneaking);
    }

    #[test]
    fn torch_burn_is_tracked_per_instance_and_never_refills_exhausted() {
        let mut torch = OblivionTorchState::default();
        torch.equipped_left_hand = true;
        equip_torch_instance(&mut torch, 1, false);
        assert_eq!(torch.remaining_burn_secs, DEFAULT_TORCH_BURN_SECS);

        // Burn instance 1 down to exhaustion.
        step_torch_state(&mut torch, 1.0, DEFAULT_TORCH_BURN_SECS + 5.0, false);
        assert_eq!(torch.remaining_burn_secs, 0.0);
        assert_eq!(torch.active_spec.intensity, 0.0);
        assert_eq!(torch.pending_sfx, Some(TORCH02_SFX_EXTINGUISH));

        // Unequip and re-equip instance 1: must stay exhausted (no free refill).
        torch.equipped_left_hand = false;
        reset_fresh_torch(&mut torch, false);
        equip_torch_instance(&mut torch, 1, false);
        assert_eq!(torch.remaining_burn_secs, 0.0);

        // Switching to a brand-new instance 2 starts fresh while instance 1 remains exhausted.
        equip_torch_instance(&mut torch, 2, false);
        assert_eq!(torch.remaining_burn_secs, DEFAULT_TORCH_BURN_SECS);
        torch.equipped_left_hand = true;
        step_torch_state(&mut torch, 2.0, 12.5, false);
        assert!((torch.remaining_burn_secs - (DEFAULT_TORCH_BURN_SECS - 12.5)).abs() < 1e-3);

        // Round-trip snapshot preserves both instances.
        let mut snap = snapshot_oblivion_world_caches(
            &OblivionHorseMountState::default(),
            &OblivionLeveledWorldState::default(),
            &OblivionInteractablesState::default(),
            &OblivionStealthState::default(),
        );
        snapshot_torch_into(&mut snap, &torch);
        let mut restored = OblivionTorchState::default();
        hydrate_torch_from(&snap, &mut restored);
        assert_eq!(restored.active_instance_id, 2);
        assert_eq!(restored.remaining_by_instance.get(&1), Some(&0.0));
        assert!(
            (restored.remaining_by_instance[&2] - (DEFAULT_TORCH_BURN_SECS - 12.5)).abs() < 1e-3
        );
        equip_torch_instance(&mut restored, 1, false);
        assert_eq!(restored.remaining_burn_secs, 0.0);
    }
}

/// Swept feet against a local trigger box, ignoring continued occupancy.
pub fn enters_trap(
    previous: Option<[f32; 3]>,
    feet: [f32; 3],
    center: [f32; 3],
    radius: f32,
) -> bool {
    let start = previous.unwrap_or(feet);
    let extent = [radius, radius, 72.0];
    let (mut near, mut far) = (0.0_f32, 1.0_f32);
    let mut inside = true;
    for axis in 0..3 {
        let offset = center[axis] - start[axis];
        let delta = feet[axis] - start[axis];
        let half = extent[axis];
        if !offset.is_finite() || !delta.is_finite() {
            return false;
        }
        inside &= offset.abs() <= half;
        if delta.abs() < f32::EPSILON {
            if offset.abs() > half {
                return false;
            }
        } else {
            let a = (offset - half) / delta;
            let b = (offset + half) / delta;
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
    }
    near <= far && (!inside || previous.is_none())
}

#[cfg(test)]
#[test]
fn trap_contact_crossing_and_reset() {
    let origin = [0.0; 3];
    assert!(enters_trap(None, origin, origin, 48.0));
    assert!(enters_trap(
        Some([-100., 0., 0.]),
        [100., 0., 0.],
        origin,
        48.0
    ));
    assert!(!enters_trap(Some(origin), origin, origin, 48.0));
    assert!(!enters_trap(None, [0., 0., 100.], origin, 48.0));
    let mut trap = AyleidTrapState::new(
        classify_ayleid_trap_kind(Some("ARTrapSpikePit01"), None),
        35.,
        5.,
    );
    assert_eq!(trap.trigger(), Some(35.));
    assert_eq!(trap.trigger(), None);
    trap.tick_reset(5.);
    assert_eq!(trap.trigger(), Some(35.));
}

/// Interior floor fall-through guard for corpses when `terrain_z` is `None`.
/// Returns `true` when a ragdoll's lowest bone has dropped far below its actor root
/// (or turned non-finite), preventing corpses from falling into the void and stretching.
pub fn interior_corpse_fell_through(lowest_z: f32, root_z: f32) -> bool {
    !lowest_z.is_finite() || !root_z.is_finite() || lowest_z < root_z - 220.0
}

/// Clamps a ragdoll bone's local translation relative to its parent's bind offset so a
/// glitched physics body can never stretch skinned corpse vertices infinitely downward.
pub fn clamp_ragdoll_bone_translation(translation: Vec3, bind_offset: Vec3) -> Vec3 {
    if !translation.is_finite() {
        return bind_offset;
    }
    let delta = translation - bind_offset;
    let max_stretch = bind_offset.length().max(24.0) * 2.5 + 36.0;
    let len = delta.length();
    if len > max_stretch {
        bind_offset + delta * (max_stretch / len)
    } else {
        translation
    }
}

#[cfg(test)]
#[test]
fn ragdoll_interior_fall_and_stretch_guards_clamp_explosions() {
    assert!(!interior_corpse_fell_through(100.0, 120.0));
    assert!(!interior_corpse_fell_through(-80.0, 120.0));
    assert!(interior_corpse_fell_through(-150.0, 120.0));
    assert!(interior_corpse_fell_through(f32::NAN, 120.0));

    let bind = Vec3::new(0.0, 0.0, 18.0);
    let normal = Vec3::new(4.0, -3.0, 16.0);
    assert_eq!(clamp_ragdoll_bone_translation(normal, bind), normal);

    let exploded = Vec3::new(0.0, 0.0, -5000.0);
    let clamped = clamp_ragdoll_bone_translation(exploded, bind);
    assert!((clamped - bind).length() <= 24.0 * 2.5 + 36.0 + 1e-3);
    assert_eq!(clamp_ragdoll_bone_translation(Vec3::NAN, bind), bind);
}

/// Verified Oblivion Natural Caverns tripwire & log/mace trap base FormIDs (`Oblivion.esm`).
pub const FORM_CG_TRIG_TRIPWIRE_01: FormId = FormId(0x000C_D4CC);
pub const FORM_CTRAP_SWING_MACE_LONG_01: FormId = FormId(0x0005_1ABF);
pub const FORM_CTRAP_LOGS_01: FormId = FormId(0x0005_1AC1);
/// Verified Imperial Prison hanging cell chains `STAT` base (`PrisonCellChains01`, `Oblivion.esm`).
pub const FORM_PRISON_CELL_CHAINS_01: FormId = FormId(0x0008_5A44);

/// Classification of live Oblivion dungeon triggers and linked mechanical traps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OblivionCaveTrapKind {
    Tripwire,
    PressurePlate,
    SwingingMace,
    RollingLogs,
    FallingBoulders,
}

/// Classifies an Oblivion cave/ruin trigger or mechanical boulder/log/mace trap by
/// verified base FormID or EditorID, returning `(kind, trap_category_name, sfx_form_id, trigger_radius_units)`.
pub fn classify_oblivion_tripwire_or_trap(
    base: FormId,
    edid: Option<&str>,
) -> Option<(OblivionCaveTrapKind, &'static str, u32, f32)> {
    match base {
        FORM_CG_TRIG_TRIPWIRE_01 => {
            return Some((OblivionCaveTrapKind::Tripwire, "Tripwire", 0x0008_4A96, 56.0));
        }
        FORM_CTRAP_SWING_MACE_LONG_01 => {
            return Some((OblivionCaveTrapKind::SwingingMace, "SwingBlade", 0x0008_4A96, 112.0));
        }
        FORM_CTRAP_LOGS_01 => {
            return Some((OblivionCaveTrapKind::RollingLogs, "SpikePit", 0x0008_4A96, 128.0));
        }
        _ => {}
    }
    let low = edid?.to_ascii_lowercase();
    if low.contains("tripwire") {
        Some((OblivionCaveTrapKind::Tripwire, "Tripwire", 0x0008_4A96, 56.0))
    } else if low.contains("pressureplate") {
        Some((OblivionCaveTrapKind::PressurePlate, "PressurePlate", 0x0000_0F25, 56.0))
    } else if low.contains("trapswingmace")
        || low.contains("swingmace")
        || low.contains("trapswinglog")
        || low.contains("swinglog")
    {
        Some((OblivionCaveTrapKind::SwingingMace, "SwingBlade", 0x0008_4A96, 112.0))
    } else if low.contains("trapcavein")
        || low.contains("caveintrap")
        || low.contains("fallingboulder")
        || (low.contains("cavein") && low.contains("trap"))
    {
        Some((OblivionCaveTrapKind::FallingBoulders, "SpikePit", 0x0008_4A96, 128.0))
    } else if low.contains("traplogs") || low.contains("logtrap") {
        Some((OblivionCaveTrapKind::RollingLogs, "SpikePit", 0x0008_4A96, 128.0))
    } else {
        None
    }
}

/// Returns `true` when `base` / `edid` represents hanging prison/dungeon chains that should
/// gently sway when bumped by the player without destabilizing Havok/Rapier physics.
pub fn is_hanging_chain_base(base: FormId, edid: Option<&str>) -> bool {
    if base == FORM_PRISON_CELL_CHAINS_01 {
        return true;
    }
    edid.is_some_and(|e| {
        let low = e.to_ascii_lowercase();
        low.contains("cellchains") || low.contains("hangingchain")
    })
}

/// Returns `true` when `edid` / `model` represents a hanging Oblivion inn or shop sign
/// (e.g. `SignAleswellInn`, `Clutter\Signs\Sign*.nif`, `SignInnOakCrosier`) that should
/// collide solidly with the player and swing smoothly when brushed.
pub fn is_hanging_sign_base(edid: Option<&str>, model: Option<&str>) -> bool {
    if let Some(m) = model {
        let low = m.replace('/', "\\").to_ascii_lowercase();
        if low.contains("clutter\\signs\\sign") || low.contains("signinnoak") {
            return true;
        }
    }
    edid.is_some_and(|e| {
        let low = e.to_ascii_lowercase();
        low.starts_with("sign")
            && (low.contains("inn")
                || low.contains("tavern")
                || low.contains("shop")
                || low.contains("aleswell")
                || low.contains("guild")
                || low.contains("blacksmith")
                || low.contains("arms")
                || low.contains("books")
                || low.contains("alchem"))
    })
}

/// Smooth underdamped pendulum integrator for hanging prison chains and hanging inn/shop signs.
/// Bounded to `±max_angle` with non-finite guards so chains/signs swing smoothly on bump and
/// damp gradually back to rest without snapping.
pub fn step_pendulum_sway(
    angle_rad: f32,
    ang_vel: f32,
    impulse: f32,
    dt: f32,
    max_angle: f32,
) -> (f32, f32) {
    if !angle_rad.is_finite() || !ang_vel.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return (0.0, 0.0);
    }
    let step = dt.min(0.05);
    let limit = if max_angle.is_finite() && max_angle > 0.0 {
        max_angle.min(0.65)
    } else {
        0.42
    };
    let imp = if impulse.is_finite() { impulse.clamp(-3.0, 3.0) } else { 0.0 };
    // Natural pendulum frequency omega^2 = 8.5 (~0.46 Hz) with smooth underdamped drag (1.25,
    // zeta ≈ 0.21) so chains and hanging signs oscillate naturally 3–4 times before settling cleanly.
    let accel = -8.5 * angle_rad - 1.25 * ang_vel;
    let mut next_vel = (ang_vel + imp + accel * step).clamp(-3.6, 3.6);
    let mut next_angle = angle_rad + next_vel * step;
    if next_angle.abs() > limit {
        next_angle = next_angle.clamp(-limit, limit);
        next_vel *= -0.35;
    }
    if next_angle.abs() < 5e-4 && next_vel.abs() < 5e-4 {
        (0.0, 0.0)
    } else {
        (next_angle, next_vel)
    }
}

/// Damped pendulum integrator for hanging prison chains. Bounded to `±0.42 rad` (~24°)
/// with non-finite guards so chains sway smoothly on bump and settle cleanly to rest.
pub fn step_chain_sway(angle_rad: f32, ang_vel: f32, impulse: f32, dt: f32) -> (f32, f32) {
    step_pendulum_sway(angle_rad, ang_vel, impulse, dt, 0.42)
}

#[cfg(test)]
#[test]
fn oblivion_tripwire_trap_and_hanging_chain_sway_work_cleanly() {
    assert_eq!(
        classify_oblivion_tripwire_or_trap(FORM_CG_TRIG_TRIPWIRE_01, None).map(|t| t.0),
        Some(OblivionCaveTrapKind::Tripwire)
    );
    assert_eq!(
        classify_oblivion_tripwire_or_trap(FORM_CTRAP_SWING_MACE_LONG_01, None).map(|t| t.0),
        Some(OblivionCaveTrapKind::SwingingMace)
    );
    assert_eq!(
        classify_oblivion_tripwire_or_trap(FORM_CTRAP_LOGS_01, None).map(|t| t.0),
        Some(OblivionCaveTrapKind::RollingLogs)
    );
    assert_eq!(
        classify_oblivion_tripwire_or_trap(FormId(0x9999), Some("CTrigTripwire02")).map(|t| t.0),
        Some(OblivionCaveTrapKind::Tripwire)
    );
    assert!(is_hanging_chain_base(FORM_PRISON_CELL_CHAINS_01, None));
    assert!(is_hanging_chain_base(FormId(0x1), Some("PrisonCellChains02")));
    assert!(!is_hanging_chain_base(FormId(0x1), Some("ImperialWall01")));

    // Bump imparts sway, stays bounded, and decays cleanly over time.
    let (mut ang, mut vel) = step_chain_sway(0.0, 0.0, 2.2, 0.016);
    assert!(ang.abs() > 0.01 && ang.abs() <= 0.42);
    let peak = ang.abs();
    for _ in 0..400 {
        let (a, v) = step_chain_sway(ang, vel, 0.0, 0.016);
        assert!(a.abs() <= 0.42);
        ang = a;
        vel = v;
    }
    assert!(ang.abs() < peak * 0.25);
    assert_eq!(step_chain_sway(f32::NAN, 0.0, 1.0, 0.016), (0.0, 0.0));
}

/// Defaults are edge-triggered so manual door toggles survive subsequent frames.
/// Mass is stored on the same simulation reference for actors and movable objects.
pub fn apply_script_objects(
    ops: &fnv_game::oblivion_scripts::OblivionScriptState,
    applied: &mut BTreeMap<FormId, bool>,
    world: &mut fnv_sim::World<'_>,
    mut animate: impl FnMut(FormId, bool),
) {
    applied.retain(|id, _| ops.door_default_open.contains_key(id));
    for (&id, &open) in &ops.door_default_open {
        if applied.get(&id) == Some(&open) {
            continue;
        }
        if let Ok(st) = world.get(id) {
            st.open = open;
            animate(id, open);
            applied.insert(id, open);
        }
    }
    for &id in ops.rigid_body_mass_bits.keys() {
        let Some(mass) = ops.rigid_body_mass(id).filter(|m| m.is_finite() && *m >= 0.) else {
            continue;
        };
        if let Ok(st) = world.get(id) {
            if st.actor_values.get("mass") != Some(&mass) {
                st.actor_values.insert("mass".into(), mass);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn scripted_objects_apply_once_and_reject_nonfinite_mass() {
    let forms = fnv_sim::FormStore::default();
    let refs = fnv_sim::RefTable::default();
    let mut world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut ops = fnv_game::oblivion_scripts::OblivionScriptState::default();
    let id = FormId::PLAYER_REF;
    ops.door_default_open.insert(id, true);
    ops.rigid_body_mass_bits.insert(id, 25_f32.to_bits());
    let mut applied = BTreeMap::new();
    let mut changes = Vec::new();
    apply_script_objects(&ops, &mut applied, &mut world, |_, open| changes.push(open));
    ops.rigid_body_mass_bits.insert(id, f32::NAN.to_bits());
    apply_script_objects(&ops, &mut applied, &mut world, |_, open| changes.push(open));
    ops.door_default_open.insert(id, false);
    apply_script_objects(&ops, &mut applied, &mut world, |_, open| changes.push(open));
    assert_eq!(changes, [true, false]);
    assert_eq!(world.peek(id).and_then(|s| s.actor_values.get("mass")), Some(&25.));
}
