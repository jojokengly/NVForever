//! Code Mods 0.6 player loadout resolution and combat effect helpers.

use crate::codemod_hooks::{CodemodFxHooks, EquipmentLoadoutView};
use fnv_sim::FormId;

/// Default Sight FOV (degrees) when a custom optic is mounted on a weapon whose ESM
/// record leaves Sight FOV at 0 and the loadout specifies no Sight FOV override [design].
pub(crate) const DEFAULT_CUSTOM_OPTIC_SIGHT_FOV: f32 = 55.0;

/// Normalized combat and ADS loadout values resolved lazily from `Scene::loadout`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EffectiveLoadout {
    pub damage: f32,
    pub recoil: f32,
    pub spread: f32,
    pub custom_optic: bool,
    pub open_sight: bool,
    pub sight_fov: f32,
}

impl Default for EffectiveLoadout {
    fn default() -> Self {
        Self {
            damage: 1.0,
            recoil: 1.0,
            spread: 1.0,
            custom_optic: false,
            open_sight: false,
            sight_fov: 0.0,
        }
    }
}

impl EffectiveLoadout {
    pub(crate) fn from_view(loadout: EquipmentLoadoutView) -> Self {
        Self {
            damage: safe_mult(loadout.damage),
            recoil: safe_mult(loadout.recoil),
            spread: safe_mult(loadout.spread),
            custom_optic: loadout.custom_optic,
            open_sight: loadout.open_sight,
            sight_fov: if loadout.sight_fov.is_finite() && loadout.sight_fov > 0.0 {
                loadout.sight_fov
            } else {
                0.0
            },
        }
    }
}

/// Clamp multiplier to finite non-negative values; non-finite values fall back to identity (1.0).
pub(crate) fn safe_mult(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 1.0 }
}

/// Query `CodemodFxHooks::equipment_loadout` lazily for the player's currently equipped `(weapon, mods)` pair.
pub(crate) fn query_player_loadout(
    fx: Option<&CodemodFxHooks>,
    equipped: Option<Option<FormId>>,
    weapon: Option<FormId>,
    mods: u8,
    query_weapon: FormId,
) -> Option<EffectiveLoadout> {
    if equipped.flatten() != Some(query_weapon) || weapon != Some(query_weapon) {
        return None;
    }
    fx?.equipment_loadout(query_weapon.0, mods).map(EffectiveLoadout::from_view)
}

/// Effective Sight FOV (degrees) combining base WEAP stats, runtime `SetSightFOV` overrides,
/// and any active Code Mods 0.6 `Loadout`.
pub(crate) fn resolve_sight_fov(
    base_fov: f32,
    game_override: Option<f32>,
    loadout: Option<EffectiveLoadout>,
) -> Option<f32> {
    if let Some(l) = loadout.filter(|l| l.custom_optic) {
        if l.sight_fov > 0.0 {
            return Some(l.sight_fov);
        }
    }
    let fov = game_override.unwrap_or(base_fov);
    if fov.is_finite() && fov > 0.0 {
        return Some(fov);
    }
    if game_override != Some(0.0) && loadout.is_some_and(|l| l.custom_optic) {
        return Some(DEFAULT_CUSTOM_OPTIC_SIGHT_FOV);
    }
    None
}
