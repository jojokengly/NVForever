use fnv_combat::hybrid_armor::{fo3_hybrid_dt_dr, is_headgear_only, resolve_armor_dt_dr, SLOT_UPPER_BODY};
use fnv_sim::forms::ArmorClass;

const SLOT_HEAD: u32 = 1 << 0;
const SLOT_HAIR: u32 = 1 << 1;

#[test]
fn canonical_fo3_armors_match_w2d_curve_points() {
    // Vault 101 Jumpsuit: Light, DR 2 -> DT 1, DR 0
    assert_eq!(fo3_hybrid_dt_dr(2.0, ArmorClass::Light, false, SLOT_UPPER_BODY), (1.0, 0.0));
    // Leather Armor: Light, DR 16 -> DT 6, DR 0
    assert_eq!(fo3_hybrid_dt_dr(16.0, ArmorClass::Light, false, SLOT_UPPER_BODY), (6.0, 0.0));
    // Combat Armor: Medium/Heavy, DR 32 -> DT 15, DR 5
    assert_eq!(fo3_hybrid_dt_dr(32.0, ArmorClass::Medium, false, SLOT_UPPER_BODY), (15.0, 5.0));
    assert_eq!(fo3_hybrid_dt_dr(32.0, ArmorClass::Heavy, false, SLOT_UPPER_BODY), (15.0, 5.0));
    // T-45d Power Armor: Power Armor, DR 40 -> DT 22, DR 10
    assert_eq!(fo3_hybrid_dt_dr(40.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY), (22.0, 10.0));
    // T-51b Power Armor: Power Armor, DR 50 -> DT 28, DR 12
    assert_eq!(fo3_hybrid_dt_dr(50.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY), (28.0, 12.0));
    // Power Helmet (headgear-only): DR 10 -> DT 5, DR 0
    assert!(is_headgear_only(SLOT_HEAD | SLOT_HAIR));
    assert!(!is_headgear_only(SLOT_HEAD | SLOT_UPPER_BODY));
    assert_eq!(fo3_hybrid_dt_dr(10.0, ArmorClass::Heavy, true, SLOT_HEAD | SLOT_HAIR), (5.0, 0.0));
    // Zero DR produces zero DT/DR.
    assert_eq!(fo3_hybrid_dt_dr(0.0, ArmorClass::Light, false, SLOT_UPPER_BODY), (0.0, 0.0));
    assert_eq!(fo3_hybrid_dt_dr(0.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY), (0.0, 0.0));
}

#[test]
fn curves_are_monotonic_across_dr_and_tier_hierarchy() {
    for (class, pa, slots) in [
        (ArmorClass::Light, false, SLOT_UPPER_BODY),
        (ArmorClass::Medium, false, SLOT_UPPER_BODY),
        (ArmorClass::Heavy, false, SLOT_UPPER_BODY),
        (ArmorClass::Heavy, true, SLOT_UPPER_BODY),
        (ArmorClass::Light, false, SLOT_HEAD),
    ] {
        let mut prev = fo3_hybrid_dt_dr(1.0, class, pa, slots);
        for dr in 2..=60 {
            let cur = fo3_hybrid_dt_dr(dr as f32, class, pa, slots);
            assert!(
                cur.0 >= prev.0 && cur.1 >= prev.1,
                "non-monotonic at DR {dr} for ({class:?}, pa={pa}, slots={slots:#x}): {prev:?} -> {cur:?}"
            );
            prev = cur;
        }
    }

    let leather = fo3_hybrid_dt_dr(16.0, ArmorClass::Light, false, SLOT_UPPER_BODY);
    let combat = fo3_hybrid_dt_dr(32.0, ArmorClass::Medium, false, SLOT_UPPER_BODY);
    let t45d = fo3_hybrid_dt_dr(40.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY);
    let t51b = fo3_hybrid_dt_dr(50.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY);
    let helmet = fo3_hybrid_dt_dr(10.0, ArmorClass::Heavy, true, SLOT_HEAD);
    assert!(helmet.0 < leather.0);
    assert!(leather.0 < combat.0 && leather.1 < combat.1);
    assert!(combat.0 < t45d.0 && combat.1 < t45d.1);
    assert!(t45d.0 < t51b.0 && t45d.1 < t51b.1);
}

#[test]
fn native_mode_leaves_dt_and_dr_completely_unchanged() {
    assert_eq!(resolve_armor_dt_dr(false, 0.0, 40.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY), (0.0, 40.0));
    assert_eq!(resolve_armor_dt_dr(false, 0.0, 16.0, ArmorClass::Light, false, SLOT_UPPER_BODY), (0.0, 16.0));
    assert_eq!(resolve_armor_dt_dr(false, 12.0, 5.0, ArmorClass::Medium, false, SLOT_UPPER_BODY), (12.0, 5.0));
    // Already-authored FNV DT armors pass through unmodified even in hybrid mode.
    assert_eq!(resolve_armor_dt_dr(true, 15.0, 0.0, ArmorClass::Medium, false, SLOT_UPPER_BODY), (15.0, 0.0));
    // FO3 DT=0 armor converts when hybrid mode is active.
    assert_eq!(resolve_armor_dt_dr(true, 0.0, 40.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY), (22.0, 10.0));
}

#[test]
fn negative_and_non_finite_dr_clamp_to_zero() {
    assert_eq!(fo3_hybrid_dt_dr(-10.0, ArmorClass::Heavy, true, SLOT_UPPER_BODY), (0.0, 0.0));
    assert_eq!(fo3_hybrid_dt_dr(f32::NAN, ArmorClass::Light, false, SLOT_UPPER_BODY), (0.0, 0.0));
    assert_eq!(fo3_hybrid_dt_dr(f32::INFINITY, ArmorClass::Light, false, SLOT_UPPER_BODY), (0.0, 0.0));
}
