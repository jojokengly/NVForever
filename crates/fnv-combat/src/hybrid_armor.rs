//! Hybrid DT + DR armor conversion curves for Fallout 3 `ARMO` records under Native TTW
//! `ArmorFormulaMode::HybridDtDr` (`docs/design/native-ttw.md` §W2-D.2) [design].
//!
//! In `Fallout3.esm`, every `ARMO` has `DT = 0.0` and `DR` in `1..=50`. Under New Vegas's
//! combat tuning (`dt_floor = 0.2`), pure-DR armor becomes paper-thin unless balanced DT
//! and residual DR are derived at runtime overlay load. Single-game FO3 and
//! `ArmorFormulaMode::Native` leave `(dt, dr)` completely untouched.

use fnv_sim::forms::ArmorClass;

/// `BMDT` biped slot bit for `Upper Body` (bit 2, `schemas/fnv/objects.json`).
pub const SLOT_UPPER_BODY: u32 = 1 << 2;

/// `BMDT` biped slot mask covering headgear slots (`Head`, `Hair`, `Headband`, `Hat`,
/// `Eye Glasses`, `Nose Ring`, `Earrings`, `Mask`, `Mouth Object`).
pub const SLOT_HEADGEAR_MASK: u32 =
    (1 << 0) | (1 << 1) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 16);

/// Returns `true` when an armor occupies headgear slot(s) without `Upper Body`.
pub const fn is_headgear_only(slots: u32) -> bool {
    (slots & SLOT_UPPER_BODY) == 0 && (slots & SLOT_HEADGEAR_MASK) != 0
}

/// Derive balanced `(dt, residual_dr)` from a Fallout 3 armor's native `dr`, weight
/// `class`, `power_armor` flag, and `BMDT` biped `slots` [design].
///
/// Curves (exact W2-D.2 specification):
/// - **Headgear-only** (`Upper Body` unset, headgear bit set):
///   `dt = (dr * 0.50).round().clamp(0.0, 6.0)`, `residual_dr = 0.0`
///   (e.g., Power Helmet `DR 10 -> DT 5, DR 0`).
/// - **Power Armor body** (`power_armor == true`):
///   `dt = (dr * 0.56).round().clamp(16.0, 28.0)`,
///   `residual_dr = (dr * 0.25).round_ties_even()`
///   (e.g., T-45d `DR 40 -> DT 22, DR 10`; T-51b `DR 50 -> DT 28, DR 12`).
/// - **Heavy / Medium body** (`ArmorClass::Heavy | ArmorClass::Medium`):
///   `dt = (dr * 0.48).round().clamp(6.0, 20.0)`,
///   `residual_dr = (dr * 0.15).round()`
///   (e.g., Combat Armor `DR 32 -> DT 15, DR 5`).
/// - **Light body / Clothing** (`ArmorClass::Light`):
///   `dt = (dr * 0.40).round().clamp(0.0, 10.0)`, `residual_dr = 0.0`
///   (e.g., Leather `DR 16 -> DT 6, DR 0`; Vault 101 Jumpsuit `DR 2 -> DT 1, DR 0`).
pub fn fo3_hybrid_dt_dr(dr: f32, class: ArmorClass, power_armor: bool, slots: u32) -> (f32, f32) {
    let dr = if dr.is_finite() { dr.max(0.0) } else { 0.0 };
    if dr == 0.0 {
        return (0.0, 0.0);
    }
    if is_headgear_only(slots) {
        let dt = (dr * 0.50).round().clamp(0.0, 6.0);
        return (dt, 0.0);
    }
    if power_armor {
        let dt = (dr * 0.56).round().clamp(16.0, 28.0);
        let residual_dr = (dr * 0.25).round_ties_even().clamp(0.0, 85.0);
        return (dt, residual_dr);
    }
    match class {
        ArmorClass::Heavy | ArmorClass::Medium => {
            let dt = (dr * 0.48).round().clamp(6.0, 20.0);
            let residual_dr = (dr * 0.15).round().clamp(0.0, 85.0);
            (dt, residual_dr)
        }
        ArmorClass::Light => {
            let dt = (dr * 0.40).round().clamp(0.0, 10.0);
            (dt, 0.0)
        }
    }
}

/// Apply the selected armor formula flag to `(native_dt, native_dr)`.
///
/// When `hybrid_mode` is `false` (`ArmorFormulaMode::Native`), returns
/// `(native_dt, native_dr)` verbatim with zero changes. When `hybrid_mode` is `true`
/// and `native_dt == 0.0`, computes [`fo3_hybrid_dt_dr`]. Already-authored DT armors
/// (e.g. native FNV armors carried into DC) retain their authored `(native_dt, native_dr)`.
pub fn resolve_armor_dt_dr(
    hybrid_mode: bool,
    native_dt: f32,
    native_dr: f32,
    class: ArmorClass,
    power_armor: bool,
    slots: u32,
) -> (f32, f32) {
    if !hybrid_mode || native_dt > 0.0 {
        (native_dt, native_dr)
    } else {
        fo3_hybrid_dt_dr(native_dr, class, power_armor, slots)
    }
}

/// Adjustments returned by the opt-in Fallout 3 weapon DT-balance pass
/// (`DualWastelandRules::fo3_weapon_dt_balance`) [design].
///
/// Under `ArmorFormulaMode::HybridDtDr` in Fallout 3, FO3 weapons were originally tuned
/// against pure DR (zero DT), causing multi-pellet shotguns, low-per-shot automatics,
/// and energy weapons to lose excessive damage against high-DT armor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fo3WeaponDtBalance {
    /// Multiplier applied to effective target DT (`1.0` = unchanged).
    pub dt_mult: f32,
    /// Minimum damage floor fraction of pre-ammo damage (`0.0` = keep tuning default).
    pub dt_floor_min: f32,
}

impl Fo3WeaponDtBalance {
    pub const UNCHANGED: Self = Self {
        dt_mult: 1.0,
        dt_floor_min: 0.0,
    };
}

/// Compute opt-in Fallout 3 weapon DT adjustments for a hit [design].
///
/// Returns [`Fo3WeaponDtBalance::UNCHANGED`] unless all three guards hold:
/// `enabled && hybrid_mode && is_fallout3`.
///
/// Curves:
/// - **Multi-pellet weapons / shotguns** (`projectiles > 1`):
///   `dt_mult = 1.0 / projectiles` (apply DT once per burst instead of per pellet),
///   `dt_floor_min = 0.35`.
/// - **Energy weapons** (`skill == "Energy Weapons"`):
///   `dt_mult = 0.70`, `dt_floor_min = 0.25`.
/// - **Automatic weapons** (`weapon.automatic`):
///   `dt_mult = 0.75`, `dt_floor_min = 0.25`.
/// - **Single-shot ballistic / melee / unarmed**: unchanged (`dt_mult = 1.0`).
pub fn fo3_weapon_dt_balance(
    enabled: bool,
    hybrid_mode: bool,
    is_fallout3: bool,
    automatic: bool,
    skill: Option<&str>,
    projectiles: u32,
) -> Fo3WeaponDtBalance {
    if !enabled || !hybrid_mode || !is_fallout3 {
        return Fo3WeaponDtBalance::UNCHANGED;
    }
    if projectiles > 1 {
        return Fo3WeaponDtBalance {
            dt_mult: 1.0 / projectiles as f32,
            dt_floor_min: 0.35,
        };
    }
    let is_energy = skill.is_some_and(|s| s.eq_ignore_ascii_case("Energy Weapons"));
    if is_energy {
        return Fo3WeaponDtBalance {
            dt_mult: 0.70,
            dt_floor_min: 0.25,
        };
    }
    if automatic {
        return Fo3WeaponDtBalance {
            dt_mult: 0.75,
            dt_floor_min: 0.25,
        };
    }
    Fo3WeaponDtBalance::UNCHANGED
}
