//! The state `nvse_vheyes` keeps in `Game`: plain data, apart from the functions that
//! work on it (#9648).

use crate::game::Game;
use fnv_sim::FormId;
use std::collections::{BTreeMap, HashMap};

/// vheyes-nvse's session state.
#[derive(Debug, Default)]
pub struct VheyesState {
    pub moon: MoonLook,
    /// The moon's angle as the engine's sky last told ([`Game::set_moon_angle`]).
    pub moon_angle: f64,
    /// QueueRefClone's stamps: reference -> its base's model path (lower case) when last
    /// acknowledged.
    pub stamps: HashMap<FormId, String>,
    /// DeferRefUpdate3D's waiting references, with their stamp flags.
    pub deferred: Vec<(FormId, bool)>,
    /// References whose 3D the engine should build again from their base's model.
    pub rebuild: Vec<FormId>,
    /// References currently queued specifically by VHeyes `QueueRef3D` (separate from
    /// ordinary `Update3D` refreshes) until `Game::take_rebuild_3d` drains them.
    pub clone_queue: Vec<FormId>,
    /// ArmQueuedConsoleCommand: the frame the queued lines run at.
    pub armed: Option<u64>,
    /// Whether Stewie's Tweaks `bRememberWeaponAmmos` (`TweakSettings::keep_chosen_ammo`)
    /// is active, as published by `nvf-play`'s `tweaks::sync`.
    pub remember_weapon_ammos: bool,
    /// Whether Stewie's Tweaks `[Remember Weapon Ammos] bIncludeCount`
    /// (`TweakSettings::keep_chosen_ammo_include_count`) is active, as published by
    /// `nvf-play`'s `tweaks::sync`.
    pub remember_weapon_ammo_count: bool,
    /// Player's remembered ammo form per weapon base form, mirrored from `nvf-play`'s
    /// `Combat::chosen_ammo` (persisted across save/load in `EngineSnapshot::chosen_ammo`).
    pub stored_ammo_type: BTreeMap<FormId, FormId>,
    /// Player's remembered clip round count per weapon base form, if published by the
    /// engine (currently unpopulated until `bIncludeCount` clip-count persistence exists
    /// in `Combat`, so `GetStoredAmmoRounds` / `GetStoredClip` return `-1` / "no data").
    pub stored_ammo_rounds: BTreeMap<FormId, i32>,
}

impl Game<'_> {
    /// Whether Stewie's Tweaks `bRememberWeaponAmmos` (`TweakSettings::keep_chosen_ammo`)
    /// is active, as published by the engine.
    pub fn remember_weapon_ammos_enabled(&self) -> bool {
        self.vheyes.remember_weapon_ammos
    }

    /// Publish `TweakSettings::keep_chosen_ammo` (`bRememberWeaponAmmos`) into `Game`.
    pub fn set_remember_weapon_ammos(&mut self, enabled: bool) {
        self.vheyes.remember_weapon_ammos = enabled;
    }

    /// Whether Stewie's Tweaks `[Remember Weapon Ammos] bIncludeCount` is active, as
    /// published by the engine.
    pub fn remember_weapon_ammo_count_enabled(&self) -> bool {
        self.vheyes.remember_weapon_ammo_count
    }

    /// Publish `TweakSettings::keep_chosen_ammo_include_count` (`bIncludeCount`) into `Game`.
    pub fn set_remember_weapon_ammo_count(&mut self, enabled: bool) {
        self.vheyes.remember_weapon_ammo_count = enabled;
    }

    /// Mirror the engine's per-weapon remembered ammo types (`Combat::chosen_ammo`) into
    /// `Game` for VHeyes `GetStoredAmmoType` / `GetStoredAmmoForm` / `GetStoredAmmo`.
    pub fn sync_stored_ammo_types(&mut self, chosen: &BTreeMap<FormId, FormId>) {
        if self.vheyes.stored_ammo_type != *chosen {
            self.vheyes.stored_ammo_type.clone_from(chosen);
        }
    }

    /// Read the engine-published stored ammo form for a player weapon base form, if any.
    pub fn stored_ammo_type_of(&self, weapon: FormId) -> Option<FormId> {
        self.vheyes.stored_ammo_type.get(&weapon).copied()
    }

    /// Record an engine-published stored clip round count for a player weapon base form.
    pub fn set_stored_ammo_rounds(&mut self, weapon: FormId, rounds: i32) {
        self.vheyes.stored_ammo_rounds.insert(weapon, rounds);
    }

    /// Read the engine-published stored clip round count for a player weapon base form,
    /// if any.
    pub fn stored_ammo_rounds_of(&self, weapon: FormId) -> Option<i32> {
        self.vheyes.stored_ammo_rounds.get(&weapon).copied()
    }
}

/// The moon as scripts set it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MoonLook {
    /// SetMoonFull: full every night.
    pub full: bool,
    /// SetMoonDoom: the doom texture while full.
    pub doom: bool,
    /// SetMoonDoomSet: the per-phase doom textures.
    pub doom_set: bool,
    /// SetMoonScale's multiplier; `None`: the engine's size.
    pub scale: Option<f64>,
    /// SetMoonGrowth: base, per day, maximum, anchor day.
    pub growth: Option<(f64, f64, f64, f64)>,
    /// SetMoonShadowMult: the backing's multiplier and whether it applies with no scale.
    pub shadow: (f64, bool),
    pub fade: Option<MoonFade>,
}

/// A moon cross-fade (SetMoonFade).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoonFade {
    pub start: f64,
    pub duration: f64,
    /// The looks applied at the invisible midpoint: doom set, doom texture, full.
    pub to: (bool, bool, bool),
    pub applied: bool,
}
