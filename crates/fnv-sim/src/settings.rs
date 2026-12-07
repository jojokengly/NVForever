//! Game settings (GMST): named engine constants authored in the plugins.
//!
//! GMST DATA is a union decided by the first letter of the Editor ID: `f` → f32,
//! `i` → i32, `s` → NUL-terminated string [documented: xEdit wbDefinitionsFNV.pas GMST;
//! observed: all 459 `f` and 61 `i` settings in the masters are 4 bytes]. The schema
//! keeps DATA as bytes (schema v1 has no unions) and this module interprets them.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Setting {
    Float(f32),
    Int(i32),
    Str(String),
    /// A prefix or size the rule above does not cover (reported by the loader).
    Raw(Vec<u8>),
}

/// Built-in engine-default GMSTs that may be absent from loaded ESM/ESP records while
/// still readable and mutable at run time (`SetGameSetting`/`setgs`, `con_SetGameSetting`,
/// `GetNumericGameSetting`, `SetNumericGameSetting`, `ModNumericGameSetting`,
/// `GetGameSetting`) [docs/spec-notes/builtin-gmst-defaults.md].
///
/// Precedence in [`crate::World`]: live session override (`setting_changes`) > load-order
/// `GMST` record (`FormStore::settings`) > this table [design].
pub const BUILTIN_DEFAULTS: &[(&str, Setting)] = &[
    // [documented: https://geckwiki.com/index.php?title=FCombatEnvironmentBloodChance,
    // "Default = 0.7500"; docs/spec-notes/impact-decals.md §4a].
    ("fCombatEnvironmentBloodChance", Setting::Float(0.75)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings,
    // "iDismemberBloodDecalCount, 10.000000"].
    ("iDismemberBloodDecalCount", Setting::Int(10)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings,
    // "fGunWobbleChaseDriftTime, 0.750000"].
    ("fGunWobbleChaseDriftTime", Setting::Float(0.75)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings,
    // "fIronSightsFOVTimeChange, 0.250000"].
    ("fIronSightsFOVTimeChange", Setting::Float(0.25)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings,
    // "fCharacterDefaultTurningSpeed, 90.000000"; setting name also on
    // https://geckwiki.com/index.php?title=Settings, docs/spec-notes/actors.md §8.9].
    ("FCharacterDefaultTurningSpeed", Setting::Float(90.0)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings,
    // "iAntiCheatDuration, 60.000000"].
    ("iAntiCheatDuration", Setting::Int(60)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings,
    // "fSeenDataUpdateRadius, 1024.000000"].
    ("fSeenDataUpdateRadius", Setting::Float(1024.0)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings,
    // "fPlayerPipBoyLightTimer, 0.800000"].
    ("fPlayerPipBoyLightTimer", Setting::Float(0.8)),
    // [documented: GECK Complete List of GameSettings / Unused Game Settings]
    // Sandbox defaults, including those that may be absent from a plugin.
    ("fSandboxDurationBase", Setting::Float(10.0)),
    ("fSandboxDurationRangeMult", Setting::Float(0.25)),
    ("fSandboxDurationMultEating", Setting::Float(0.75)),
    ("fSandboxDurationMultFurniture", Setting::Float(3.0)),
    ("fSandboxDurationMultIdleMarker", Setting::Float(1.5)),
    ("fSandboxDurationMultWandering", Setting::Float(0.5)),
    ("iMinSandboxRescanSeconds", Setting::Int(3)),
    ("iMaxSandboxRescanSeconds", Setting::Int(6)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings]
    // Activation, hacking, combat search, stealth, and weapon sound defaults absent
    // from FalloutNV.esm.
    ("iActivatePickLength", Setting::Int(150)),
    ("iHackingMaxWords", Setting::Int(20)),
    ("iHackingMinWords", Setting::Int(5)),
    ("fCombatSearchSightRadius", Setting::Float(1536.0)),
    ("fDetectionSneakLightMod", Setting::Float(0.0)),
    ("fSneakAlertMod", Setting::Float(0.2)),
    ("fSneakLightMoveMult", Setting::Float(0.01)),
    ("fSneakLightRunMult", Setting::Float(0.2)),
    ("fSneakLostMin", Setting::Float(-20.0)),
    ("fSneakSleepBonus", Setting::Float(-0.2)),
    ("fSneakSoundsMult", Setting::Float(1.6)),
    ("iSoundLevelLoud", Setting::Int(100)),
    ("iSoundLevelNormal", Setting::Int(50)),
    // [documented: https://geckwiki.com/index.php?title=Complete_List_of_GameSettings]
    // Weapon condition jam curve slots 5..10 omitted from FalloutNV.esm (slots 1..4 are
    // present in FalloutNV.esm; all default to 0.0 in the engine, docs/spec-notes/combat-rules.md).
    ("fWeaponConditionJam5", Setting::Float(0.0)),
    ("fWeaponConditionJam6", Setting::Float(0.0)),
    ("fWeaponConditionJam7", Setting::Float(0.0)),
    ("fWeaponConditionJam8", Setting::Float(0.0)),
    ("fWeaponConditionJam9", Setting::Float(0.0)),
    ("fWeaponConditionJam10", Setting::Float(0.0)),
    // [documented: https://geckwiki.com/index.php?title=FWeaponConditionReloadJamXX,
    // https://geckwiki.com/index.php?title=Complete_List_of_GameSettings]
    // Weapon condition reload-jam curve slots 1..10 omitted from FalloutNV.esm.
    ("fWeaponConditionReloadJam1", Setting::Float(1.0)),
    ("fWeaponConditionReloadJam2", Setting::Float(0.75)),
    ("fWeaponConditionReloadJam3", Setting::Float(0.5)),
    ("fWeaponConditionReloadJam4", Setting::Float(0.25)),
    ("fWeaponConditionReloadJam5", Setting::Float(0.1)),
    ("fWeaponConditionReloadJam6", Setting::Float(0.0)),
    ("fWeaponConditionReloadJam7", Setting::Float(0.0)),
    ("fWeaponConditionReloadJam8", Setting::Float(0.0)),
    ("fWeaponConditionReloadJam9", Setting::Float(0.0)),
    ("fWeaponConditionReloadJam10", Setting::Float(0.0)),
];

/// Look up a built-in engine-default GMST by Editor ID (ASCII case-insensitive).
pub fn builtin_default(edid: &str) -> Option<&'static Setting> {
    static STRING_DEFAULTS: std::sync::LazyLock<[(&'static str, Setting); 19]> =
        std::sync::LazyLock::new(|| [
            // Vanilla StartMenu Help button label omitted from FalloutNV.esm
            // [documented: GECK wiki Game Settings].
            ("sHelp", Setting::Str("Help".into())),
            // English Pip-Boy label used by MAPMO. The English masters omit its GMST
            // [observed: docs/spec-notes/pipboy.md].
            ("sLevelAbbrev", Setting::Str("Level".into())),
            // Vanilla fast-travel refusal messages omitted from FalloutNV.esm
            // [documented: GECK wiki Complete_List_of_GameSettings].
            ("sNoFastTravelAlarm", Setting::Str("You cannot fast travel while guards are pursuing you.".into())),
            ("sNoFastTravelCell", Setting::Str("You cannot fast travel from this location.".into())),
            ("sNoFastTravelCombat", Setting::Str("You cannot fast travel during combat!".into())),
            ("sNoFastTravelHostileActorsNear", Setting::Str("You cannot fast travel when enemies are nearby.".into())),
            ("sNoFastTravelInAir", Setting::Str("You can't fast travel while jumping or falling.".into())),
            ("sNoFastTravelOverencumbered", Setting::Str("You cannot fast travel while overencumbered.".into())),
            // Vanilla HUD sneak-state labels omitted from FalloutNV.esm
            // [documented: GECK wiki Game Settings].
            ("sSneakCaution", Setting::Str("CAUTION".into())),
            ("sSneakDanger", Setting::Str("DANGER".into())),
            ("sSneakDetected", Setting::Str("DETECTED".into())),
            ("sSneakHidden", Setting::Str("HIDDEN".into())),
            // Vanilla crosshair activation verbs omitted from English FalloutNV.esm
            // [documented: GECK wiki Complete_List_of_GameSettings;
            // observed: localized language plugins override these GMSTs, activate/outcome.rs].
            ("sTargetTypeActivate", Setting::Str("Activate".into())),
            ("sTargetTypeCrown", Setting::Str("Talk".into())),
            ("sTargetTypeDrink", Setting::Str("Drink".into())),
            ("sTargetTypeOpen", Setting::Str("Open".into())),
            ("sTargetTypeOpenDoor", Setting::Str("Open".into())),
            ("sTargetTypeTake", Setting::Str("Take".into())),
            ("sTargetTypeTalk", Setting::Str("Talk".into())),
        ]);

    BUILTIN_DEFAULTS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(edid))
        .map(|(_, value)| value)
        .or_else(|| {
            STRING_DEFAULTS
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(edid))
                .map(|(_, value)| value)
        })
}

impl Setting {
    /// Interpret DATA bytes for a setting with this Editor ID.
    pub fn from_bytes(edid: &str, data: &[u8]) -> Setting {
        match (edid.as_bytes().first().map(u8::to_ascii_lowercase), data.len()) {
            (Some(b'f'), 4) => Setting::Float(f32::from_le_bytes(data.try_into().expect("4 bytes"))),
            (Some(b'i'), 4) => Setting::Int(i32::from_le_bytes(data.try_into().expect("4 bytes"))),
            (Some(b's'), _) => Setting::Str(fnv_util::text::decode_z(data)),
            _ => Setting::Raw(data.to_vec()),
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match *self {
            Setting::Float(v) => Some(v),
            Setting::Int(v) => Some(v as f32),
            _ => None,
        }
    }
}

/// Parse the lower-case hex the schema decoder prints for `bytes` fields.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_by_prefix() {
        assert_eq!(Setting::from_bytes("fAVDCarryWeightsBase", &150f32.to_le_bytes()), Setting::Float(150.0));
        assert_eq!(Setting::from_bytes("FCharacterDefaultTurningSpeed", &90f32.to_le_bytes()), Setting::Float(90.0));
        assert_eq!(Setting::from_bytes("iLevelCap", &30i32.to_le_bytes()), Setting::Int(30));
        assert_eq!(Setting::from_bytes("IAntiCheatDuration", &60i32.to_le_bytes()), Setting::Int(60));
        assert_eq!(Setting::from_bytes("sOk", b"Ok\0"), Setting::Str("Ok".into()));
        assert_eq!(Setting::from_bytes("SOk", b"Ok\0"), Setting::Str("Ok".into()));
        assert_eq!(Setting::from_bytes("bX", &[1]), Setting::Raw(vec![1]));
        assert_eq!(Setting::from_bytes("fShort", &[0, 0]), Setting::Raw(vec![0, 0]));
        assert_eq!(unhex("00001643"), Some(vec![0, 0, 0x16, 0x43]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
        assert_eq!(Setting::Int(3).as_f32(), Some(3.0));
    }

    #[test]
    fn builtin_defaults_match_prefixes_and_ignore_case() {
        let mut seen = std::collections::HashSet::new();
        for (name, value) in BUILTIN_DEFAULTS {
            assert!(seen.insert(name.to_ascii_lowercase()), "duplicate builtin GMST {name}");
            match (name.as_bytes()[0].to_ascii_lowercase(), value) {
                (b'f', Setting::Float(_)) | (b'i', Setting::Int(_)) | (b's', Setting::Str(_)) => {}
                _ => panic!("prefix mismatch for {name}: {value:?}"),
            }
            assert_eq!(builtin_default(name), Some(value));
            assert_eq!(builtin_default(&name.to_ascii_lowercase()), Some(value));
            assert_eq!(builtin_default(&name.to_ascii_uppercase()), Some(value));
        }
        assert_eq!(builtin_default("fCombatEnvironmentBloodChance"), Some(&Setting::Float(0.75)));
        assert_eq!(builtin_default("iDismemberBloodDecalCount"), Some(&Setting::Int(10)));
        assert_eq!(builtin_default("fGunWobbleChaseDriftTime"), Some(&Setting::Float(0.75)));
        assert_eq!(builtin_default("fIronSightsFOVTimeChange"), Some(&Setting::Float(0.25)));
        assert_eq!(builtin_default("fKnockbackForceMax"), None);
        assert_eq!(builtin_default("FCharacterDefaultTurningSpeed"), Some(&Setting::Float(90.0)));
        assert_eq!(builtin_default("fCharacterDefaultTurningSpeed"), Some(&Setting::Float(90.0)));
        assert_eq!(builtin_default("iAntiCheatDuration"), Some(&Setting::Int(60)));
        assert_eq!(builtin_default("fSeenDataUpdateRadius"), Some(&Setting::Float(1024.0)));
        assert_eq!(builtin_default("sHelp"), Some(&Setting::Str("Help".into())));
        assert_eq!(builtin_default("shelp"), Some(&Setting::Str("Help".into())));
        assert_eq!(builtin_default("SHELP"), Some(&Setting::Str("Help".into())));
        assert_eq!(builtin_default("iActivatePickLength"), Some(&Setting::Int(150)));
        assert_eq!(builtin_default("iHackingMaxWords"), Some(&Setting::Int(20)));
        assert_eq!(builtin_default("IHACKINGMAXWORDS"), Some(&Setting::Int(20)));
        assert_eq!(builtin_default("ihackingminwords"), Some(&Setting::Int(5)));
        assert_eq!(builtin_default("fCombatSearchSightRadius"), Some(&Setting::Float(1536.0)));
        assert_eq!(builtin_default("fDetectionSneakLightMod"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fSneakAlertMod"), Some(&Setting::Float(0.2)));
        assert_eq!(builtin_default("fSneakLightMoveMult"), Some(&Setting::Float(0.01)));
        assert_eq!(builtin_default("fSneakLightRunMult"), Some(&Setting::Float(0.2)));
        assert_eq!(builtin_default("fSneakLostMin"), Some(&Setting::Float(-20.0)));
        assert_eq!(builtin_default("fSneakSleepBonus"), Some(&Setting::Float(-0.2)));
        assert_eq!(builtin_default("fSneakSoundsMult"), Some(&Setting::Float(1.6)));
        assert_eq!(builtin_default("iSoundLevelLoud"), Some(&Setting::Int(100)));
        assert_eq!(builtin_default("isoundlevelnormal"), Some(&Setting::Int(50)));
        assert_eq!(builtin_default("fWeaponConditionJam5"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fweaponconditionjam6"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("FWEAPONCONDITIONJAM7"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fWeaponConditionJam8"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fWeaponConditionJam9"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fWeaponConditionJam10"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fWeaponConditionReloadJam1"), Some(&Setting::Float(1.0)));
        assert_eq!(builtin_default("fweaponconditionreloadjam2"), Some(&Setting::Float(0.75)));
        assert_eq!(builtin_default("FWEAPONCONDITIONRELOADJAM3"), Some(&Setting::Float(0.5)));
        assert_eq!(builtin_default("fWeaponConditionReloadJam4"), Some(&Setting::Float(0.25)));
        assert_eq!(builtin_default("fWeaponConditionReloadJam5"), Some(&Setting::Float(0.1)));
        assert_eq!(builtin_default("fWeaponConditionReloadJam6"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fweaponconditionreloadjam7"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("FWEAPONCONDITIONRELOADJAM8"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fWeaponConditionReloadJam9"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("fWeaponConditionReloadJam10"), Some(&Setting::Float(0.0)));
        assert_eq!(builtin_default("sNoFastTravelAlarm"), Some(&Setting::Str("You cannot fast travel while guards are pursuing you.".into())));
        assert_eq!(builtin_default("snofasttravelcell"), Some(&Setting::Str("You cannot fast travel from this location.".into())));
        assert_eq!(builtin_default("SNOFASTTRAVELCOMBAT"), Some(&Setting::Str("You cannot fast travel during combat!".into())));
        assert_eq!(builtin_default("sNoFastTravelHostileActorsNear"), Some(&Setting::Str("You cannot fast travel when enemies are nearby.".into())));
        assert_eq!(builtin_default("sNoFastTravelInAir"), Some(&Setting::Str("You can't fast travel while jumping or falling.".into())));
        assert_eq!(builtin_default("sNoFastTravelOverencumbered"), Some(&Setting::Str("You cannot fast travel while overencumbered.".into())));
        assert_eq!(builtin_default("sLevelAbbrev"), Some(&Setting::Str("Level".into())));
        assert_eq!(builtin_default("sSneakCaution"), Some(&Setting::Str("CAUTION".into())));
        assert_eq!(builtin_default("ssneakdanger"), Some(&Setting::Str("DANGER".into())));
        assert_eq!(builtin_default("SSNEAKDETECTED"), Some(&Setting::Str("DETECTED".into())));
        assert_eq!(builtin_default("sSneakHidden"), Some(&Setting::Str("HIDDEN".into())));
        assert_eq!(builtin_default("uSyntheticUnknownSetting"), None);
        assert_eq!(builtin_default("fOwnedUnknownSetting"), None);
    }

    #[test]
    fn sneak_string_gmst_override_enforces_string_kind() {
        let mut forms = crate::FormStore::default();
        assert!(!forms.apply_setting_override("sSneakHidden", Setting::Int(1)));
        assert!(!forms.apply_setting_override("sSneakHidden", Setting::Float(1.0)));
        assert!(forms.apply_setting_override("sSneakHidden", Setting::Str("UNSEEN".into())));
        assert_eq!(forms.settings.get("ssneakhidden"), Some(&Setting::Str("UNSEEN".into())));
    }

    #[test]
    fn shelp_builtin_default_yields_to_plugin_override() {
        let mut forms = crate::FormStore::default();
        let refs = crate::RefTable::default();
        let world = crate::World::new(&forms, &refs, crate::SimConfig::default());
        assert_eq!(world.setting_value("sHelp"), Some(&Setting::Str("Help".into())));
        assert_eq!(world.setting_value("SHELP"), Some(&Setting::Str("Help".into())));

        forms.settings.insert("shelp".into(), Setting::Str("Guide".into()));
        let overridden = crate::World::new(&forms, &refs, crate::SimConfig::default());
        assert_eq!(overridden.setting_value("sHelp"), Some(&Setting::Str("Guide".into())));
        assert_eq!(overridden.setting_value("shelp"), Some(&Setting::Str("Guide".into())));
    }

    #[test]
    fn stealth_fast_travel_hacking_defaults_yield_to_plugin_overrides() {
        let mut forms = crate::FormStore::default();
        let refs = crate::RefTable::default();
        let world = crate::World::new(&forms, &refs, crate::SimConfig::default());
        assert_eq!(world.setting_value("iHackingMaxWords"), Some(&Setting::Int(20)));
        assert_eq!(world.setting_value("iHackingMinWords"), Some(&Setting::Int(5)));
        assert_eq!(world.setting_value("fSneakSoundsMult"), Some(&Setting::Float(1.6)));
        assert_eq!(world.setting_value("sNoFastTravelCombat"), Some(&Setting::Str("You cannot fast travel during combat!".into())));

        forms.settings.insert("ihackingmaxwords".into(), Setting::Int(12));
        forms.settings.insert("ihackingminwords".into(), Setting::Int(3));
        forms.settings.insert("fsneaksoundsmult".into(), Setting::Float(2.5));
        forms.settings.insert("snofasttravelcombat".into(), Setting::Str("Blocked!".into()));
        let overridden = crate::World::new(&forms, &refs, crate::SimConfig::default());
        assert_eq!(overridden.setting_value("iHackingMaxWords"), Some(&Setting::Int(12)));
        assert_eq!(overridden.setting_value("iHackingMinWords"), Some(&Setting::Int(3)));
        assert_eq!(overridden.setting_value("fSneakSoundsMult"), Some(&Setting::Float(2.5)));
        assert_eq!(overridden.setting_value("sNoFastTravelCombat"), Some(&Setting::Str("Blocked!".into())));
    }

    #[test]
    fn weapon_condition_jam_defaults_yield_to_plugin_overrides() {
        let mut forms = crate::FormStore::default();
        let refs = crate::RefTable::default();
        let world = crate::World::new(&forms, &refs, crate::SimConfig::default());
        for slot in 5..=10 {
            let name = format!("fWeaponConditionJam{slot}");
            assert_eq!(world.setting_value(&name), Some(&Setting::Float(0.0)));
            assert_eq!(world.setting_value(&name.to_ascii_lowercase()), Some(&Setting::Float(0.0)));
        }

        forms.settings.insert("fweaponconditionjam5".into(), Setting::Float(0.15));
        let overridden = crate::World::new(&forms, &refs, crate::SimConfig::default());
        assert_eq!(overridden.setting_value("fWeaponConditionJam5"), Some(&Setting::Float(0.15)));
        assert_eq!(overridden.setting_value("fWeaponConditionJam6"), Some(&Setting::Float(0.0)));
    }

    #[test]
    fn weapon_condition_reload_jam_defaults_yield_to_plugin_overrides() {
        let mut forms = crate::FormStore::default();
        let refs = crate::RefTable::default();
        let world = crate::World::new(&forms, &refs, crate::SimConfig::default());
        let expected = [
            (1, 1.0),
            (2, 0.75),
            (3, 0.5),
            (4, 0.25),
            (5, 0.1),
            (6, 0.0),
            (7, 0.0),
            (8, 0.0),
            (9, 0.0),
            (10, 0.0),
        ];
        for (slot, val) in expected {
            let name = format!("fWeaponConditionReloadJam{slot}");
            assert_eq!(world.setting_value(&name), Some(&Setting::Float(val)));
            assert_eq!(world.setting_value(&name.to_ascii_lowercase()), Some(&Setting::Float(val)));
            assert_eq!(world.setting_value(&name.to_ascii_uppercase()), Some(&Setting::Float(val)));
        }

        forms.settings.insert("fweaponconditionreloadjam6".into(), Setting::Float(0.05));
        forms.settings.insert("fweaponconditionreloadjam1".into(), Setting::Float(0.8));
        let overridden = crate::World::new(&forms, &refs, crate::SimConfig::default());
        assert_eq!(overridden.setting_value("fWeaponConditionReloadJam1"), Some(&Setting::Float(0.8)));
        assert_eq!(overridden.setting_value("fWeaponConditionReloadJam6"), Some(&Setting::Float(0.05)));
        assert_eq!(overridden.setting_value("fWeaponConditionReloadJam7"), Some(&Setting::Float(0.0)));
    }

    #[test]
    fn target_type_string_defaults_yield_to_plugin_and_session_overrides() {
        let mut forms = crate::FormStore::default();
        let refs = crate::RefTable::default();
        let mut world = crate::World::new(&forms, &refs, crate::SimConfig::default());
        for (name, expected) in [
            ("sTargetTypeActivate", "Activate"),
            ("sTargetTypeCrown", "Talk"),
            ("sTargetTypeDrink", "Drink"),
            ("sTargetTypeOpen", "Open"),
            ("sTargetTypeOpenDoor", "Open"),
            ("sTargetTypeTake", "Take"),
            ("sTargetTypeTalk", "Talk"),
        ] {
            assert_eq!(world.setting_value(name), Some(&Setting::Str(expected.into())));
            assert_eq!(world.setting_value(&name.to_ascii_lowercase()), Some(&Setting::Str(expected.into())));
        }

        // Session override wins over built-in default.
        world.change_setting("sTargetTypeTalk", Setting::Str("Trade".into())).unwrap();
        assert_eq!(world.setting_value("sTargetTypeTalk"), Some(&Setting::Str("Trade".into())));
        assert_eq!(world.setting_value("sTargetTypeCrown"), Some(&Setting::Str("Talk".into())));

        // Plugin GMST record wins over built-in default in a fresh session.
        forms.settings.insert("stargettypetalk".into(), Setting::Str("Speak".into()));
        let overridden = crate::World::new(&forms, &refs, crate::SimConfig::default());
        assert_eq!(overridden.setting_value("sTargetTypeTalk"), Some(&Setting::Str("Speak".into())));
        assert_eq!(overridden.setting_value("sTargetTypeCrown"), Some(&Setting::Str("Talk".into())));
    }
}
