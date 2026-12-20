//! Tests for the opt-in Fallout 3 weapon DT-balance pass (`fo3_weapon_dt_balance`) [design].

use fnv_combat::damage::{self, Attacker, HitInput, HitPart, NoPerks, Target};
use fnv_combat::data::WeaponStats;
use fnv_combat::hybrid_armor::{fo3_weapon_dt_balance, Fo3WeaponDtBalance};
use fnv_combat::tuning::{CombatTuning, Rules};

#[test]
fn weapon_dt_balance_is_strictly_gated() {
    assert_eq!(
        fo3_weapon_dt_balance(false, true, true, true, Some("Energy Weapons"), 7),
        Fo3WeaponDtBalance::UNCHANGED
    );
    assert_eq!(
        fo3_weapon_dt_balance(true, false, true, true, Some("Energy Weapons"), 7),
        Fo3WeaponDtBalance::UNCHANGED
    );
    assert_eq!(
        fo3_weapon_dt_balance(true, true, false, true, Some("Energy Weapons"), 7),
        Fo3WeaponDtBalance::UNCHANGED
    );
}

#[test]
fn weapon_dt_balance_adjusts_shotguns_energy_and_autos_only() {
    let sg = fo3_weapon_dt_balance(true, true, true, false, Some("Small Guns"), 7);
    assert!((sg.dt_mult - 1.0 / 7.0).abs() < 1e-5);
    assert_eq!(sg.dt_floor_min, 0.35);

    let energy = fo3_weapon_dt_balance(true, true, true, false, Some("Energy Weapons"), 1);
    assert_eq!(energy.dt_mult, 0.70);
    assert_eq!(energy.dt_floor_min, 0.25);

    let auto = fo3_weapon_dt_balance(true, true, true, true, Some("Small Guns"), 1);
    assert_eq!(auto.dt_mult, 0.75);
    assert_eq!(auto.dt_floor_min, 0.25);

    // Multi-pellet energy shotgun uses pellet split (not stacked multiplicatively).
    let tri_beam = fo3_weapon_dt_balance(true, true, true, false, Some("Energy Weapons"), 3);
    assert!((tri_beam.dt_mult - 1.0 / 3.0).abs() < 1e-5);
    assert_eq!(tri_beam.dt_floor_min, 0.35);

    // Single-shot ballistic rifle stays untouched.
    let hunting = fo3_weapon_dt_balance(true, true, true, false, Some("Small Guns"), 1);
    assert_eq!(hunting, Fo3WeaponDtBalance::UNCHANGED);
}

#[test]
fn shotgun_deals_meaningful_damage_through_power_armor_when_enabled() {
    let rules = Rules::defaults();
    let base_tuning = CombatTuning::default();
    let w = WeaponStats {
        base_damage: 55,
        skill: Some("Small Guns".into()),
        crit_mult: 0.0,
        ..WeaponStats::default()
    };
    let h = HitInput {
        weapon: &w,
        projectiles: 7,
        condition: 1.0,
        ammo_effects: &[],
        part: HitPart::default(),
        power: 1.0,
    };
    let a = Attacker {
        skill: 100.0,
        ..Attacker::default()
    };
    let target_off = Target { dt: 22.0, dr: 10.0, ..Target::default() };
    let off_dmg = damage::hit(&rules, &base_tuning, &h, &a, &target_off, &NoPerks, &NoPerks, 1.0).dealt;

    let bal = fo3_weapon_dt_balance(true, true, true, false, w.skill.as_deref(), 7);
    let mut on_tuning = base_tuning;
    on_tuning.dt_floor = on_tuning.dt_floor.max(bal.dt_floor_min);
    let target_on = Target { dt: 22.0 * bal.dt_mult, dr: 10.0, ..Target::default() };
    let on_dmg = damage::hit(&rules, &on_tuning, &h, &a, &target_on, &NoPerks, &NoPerks, 1.0).dealt;

    assert!(on_dmg > off_dmg * 2.0, "expected shotgun pellet damage boost: off={off_dmg}, on={on_dmg}");
}
