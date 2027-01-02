//! The weapon figures scripts change through the extenders' record setters
//! (`SetAttackDamage`, `SetWeaponFireRate`, `SetWeaponSkill` and the rest of that table),
//! as the engine reads them to keep combat's weapon table in step
//! (docs/spec-notes/weapon-stat-bridge.md).
use std::collections::BTreeSet;

use fnv_script::vm::XVal;
use fnv_sim::FormId;

use crate::Game;

/// The `"SUB/path"` fields of a WEAP the engine takes from scripts. Not here: the fields
/// with a reader of their own (On Hit, sight FOV, models, sounds, mods) [design]. The
/// weapon type and the grip also go to the actor records' weapons, whose poses and clips
/// they choose (nvforever's `weapon_anims`).
const WEAPON_STAT_KEYS: &[&str] = &[
    "DATA/base_damage",
    "DATA/clip_size",
    "DATA/health",
    "NAM0/",
    "CRDT/critical_damage",
    "CRDT/crit_percent_mult",
    "CRDT/effect",
    "CRDT/flags",
    "DNAM/aim_arc",
    "DNAM/ammo_use",
    "DNAM/animation_attack_multiplier",
    "DNAM/animation_multiplier",
    "DNAM/animation_type",
    "DNAM/attack_animation",
    "DNAM/attack_shots_per_sec",
    "DNAM/base_vats_to_hit_chance",
    "DNAM/fire_rate",
    "DNAM/flags1",
    "DNAM/flags2",
    "DNAM/grip_animation",
    "DNAM/impulse_dist",
    "DNAM/jam_time",
    "DNAM/kill_impulse",
    "DNAM/limb_dmg_mult",
    "DNAM/max_range",
    "DNAM/min_range",
    "DNAM/min_spread",
    "DNAM/override_action_points",
    "DNAM/projectile",
    "DNAM/projectile_count",
    "DNAM/reach",
    "DNAM/regen_rate",
    "DNAM/reload_animation",
    "DNAM/reload_animation_mod",
    "DNAM/reload_time",
    "DNAM/resist_type",
    "DNAM/semi_automatic_fire_delay_max",
    "DNAM/semi_automatic_fire_delay_min",
    "DNAM/sight_usage",
    "DNAM/skill",
    "DNAM/skill_req",
    "DNAM/spread",
    "DNAM/strength_req",
];

pub(crate) fn is_weapon_stat_key(key: &str) -> bool {
    WEAPON_STAT_KEYS.contains(&key)
}

impl Game<'_> {
    /// Changes whenever a script gives a weapon stat another value (never the same in two
    /// games; 0 while none was set), so a reader can poll it every frame.
    pub fn weapon_stat_revision(&self) -> u64 {
        self.field_overrides.weapon_stat_rev()
    }

    /// The weapons (`TempCloneForm` copies by their own id) a script changed a stat of.
    pub fn weapon_stat_changes(&self) -> BTreeSet<FormId> {
        self.field_overrides.weapon_stat_keys().map(|(form, _)| *form).filter(|&f| self.data.sig(self.unclone(f)) == Some(*b"WEAP")).collect()
    }

    /// The value scripts gave `weapon`'s field `key` (`"SUB/path"`): its own, else that of
    /// the weapon it is a copy of, as the getters read it. `None`: the record's stands.
    pub fn weapon_stat_override(&self, weapon: FormId, key: &str) -> Option<&XVal> {
        self.combat_override(weapon, key)
    }

    /// The record's name for the value scripts gave `weapon`'s DNAM enum field `path`
    /// ("ReloadE", "Rifle - Ballistic (2 Hand)"). `None`: no script changed it, or its
    /// number names nothing, and the record's stands [design].
    pub fn weapon_enum_override(&self, weapon: FormId, path: &str) -> Option<&str> {
        match self.weapon_stat_override(weapon, &format!("DNAM/{path}"))? {
            XVal::Num(n) if n.is_finite() => self.data.record_fields.enum_name(b"WEAP", b"DNAM", path, *n as i64),
            _ => None,
        }
    }

    /// `weapon`'s number in field `sub`/`path` as the getters read it: a script's, else the
    /// record's.
    pub fn weapon_number(&self, weapon: FormId, sub: &str, path: &str) -> Option<f64> {
        match crate::live_reads::record_value(self, weapon, sub, path) {
            Some(XVal::Num(n)) if n.is_finite() => Some(n),
            _ => None,
        }
    }
}
