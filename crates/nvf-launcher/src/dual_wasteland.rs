//! Native TTW (Dual Wasteland) UI state, INI mapping, write-guard safety, and
//! isolated per-wasteland plugin tab helpers for `nvf-launcher` [design].

use fnv_install::{
    guard_write, ini_get, ini_set, plugins, write_whole, ArmorFormulaMode, BigGunsMode,
    BobbleheadMode, Config, DualRuleset, DualWastelandConfig, DualWastelandRules, EngineHome,
    GameInstall, GameKind, MojaveFirstArrival, PerkRateMode, SpeechCheckMode,
};
use std::path::{Path, PathBuf};

/// Preset selector shown on the Native TTW setup card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DualPreset {
    /// Authentic per-wasteland rules (`DualRuleset::Native`).
    #[default]
    Native,
    /// Classic TTW-style unified FNV mechanics (`DualRuleset::UnifiedFnv`).
    ClassicTtw,
    /// Any combination that differs from the two stock presets.
    Custom,
}

impl DualPreset {
    pub fn from_rules(rules: &DualWastelandRules) -> Self {
        if *rules == DualWastelandRules::for_ruleset(DualRuleset::Native) {
            Self::Native
        } else if *rules == DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv) {
            Self::ClassicTtw
        } else {
            Self::Custom
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Native Per-Wasteland",
            Self::ClassicTtw => "Classic TTW (Recommended)",
            Self::Custom => "Custom",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Native => "Authentic FO3 rules in the Capital Wasteland and FNV rules in the Mojave.",
            Self::ClassicTtw => "Enables Companion Wheel in DC, Hybrid DT+DR, TTW Bobblehead Perks, FNV Speech Thresholds, and Goat Traits.",
            Self::Custom => "Uses your customized per-feature Native TTW rules below.",
        }
    }
}

/// Active tab on the Mods/Plugins page when Native TTW is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DualPluginTab {
    #[default]
    Mojave,
    Capital,
}

impl DualPluginTab {
    pub fn game_kind(self) -> GameKind {
        match self {
            Self::Mojave => GameKind::FalloutNV,
            Self::Capital => GameKind::Fallout3,
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Mojave => "plugins-fnv.txt",
            Self::Capital => "plugins-fo3.txt",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mojave => "Mojave Wasteland (plugins-fnv.txt)",
            Self::Capital => "Capital Wasteland (plugins-fo3.txt)",
        }
    }
}

/// Read-only inspection result for one half of a Native TTW install pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DualInstallStatus {
    pub valid: bool,
    pub kind_mismatch: Option<GameKind>,
    pub missing_files: Vec<String>,
    pub dlc_count: usize,
    pub addons: Vec<&'static str>,
    pub error: Option<String>,
}

impl DualInstallStatus {
    pub fn inspect(path: &str, expected: GameKind) -> Self {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Self {
                valid: false,
                kind_mismatch: None,
                missing_files: Vec::new(),
                dlc_count: 0,
                addons: Vec::new(),
                error: Some("Not set".to_string()),
            };
        }
        match GameInstall::open(trimmed) {
            Ok(install) => {
                if install.kind != expected {
                    return Self {
                        valid: false,
                        kind_mismatch: Some(install.kind),
                        missing_files: Vec::new(),
                        dlc_count: 0,
                        addons: Vec::new(),
                        error: Some(format!(
                            "Expected {}, found {}.",
                            expected.display_name(),
                            install.kind.display_name()
                        )),
                    };
                }
                let missing_files = install.missing_files();
                let addons = install.addon_masters();
                let valid = missing_files.is_empty();
                Self {
                    valid,
                    kind_mismatch: None,
                    dlc_count: addons.len(),
                    addons,
                    error: if valid {
                        None
                    } else {
                        Some(format!("Missing from Data: {}", missing_files.join(", ")))
                    },
                    missing_files,
                }
            }
            Err(e) => Self {
                valid: false,
                kind_mismatch: None,
                missing_files: Vec::new(),
                dlc_count: 0,
                addons: Vec::new(),
                error: Some(e.to_string()),
            },
        }
    }
}

/// Editable UI state for Native TTW on the Game and Mods pages.
#[derive(Debug, Clone, PartialEq)]
pub struct DualWastelandUiState {
    pub enabled: bool,
    pub fallout_nv_path: String,
    pub fallout3_path: String,
    pub preset: DualPreset,
    pub rules: DualWastelandRules,
    pub active_plugin_tab: DualPluginTab,
    pub rules_drawer_open: bool,
}

impl Default for DualWastelandUiState {
    fn default() -> Self {
        let rules = DualWastelandRules::for_ruleset(DualRuleset::Native);
        Self {
            enabled: false,
            fallout_nv_path: String::new(),
            fallout3_path: String::new(),
            preset: DualPreset::from_rules(&rules),
            rules,
            active_plugin_tab: DualPluginTab::Mojave,
            rules_drawer_open: false,
        }
    }
}

impl DualWastelandUiState {
    /// Load Native TTW UI state from `NVForever.ini` text.
    pub fn from_ini(text: &str) -> Self {
        let cfg = Config::from_ini(text);
        let primary = cfg
            .game_dir
            .as_ref()
            .and_then(|p| GameInstall::open(p).ok());
        let fnv_dir = cfg
            .dual_wasteland
            .fallout_nv_dir
            .clone()
            .or_else(|| {
                primary
                    .as_ref()
                    .filter(|g| g.kind == GameKind::FalloutNV)
                    .map(|g| g.root.clone())
            });
        let fo3_dir = cfg
            .dual_wasteland
            .fallout3_dir
            .clone()
            .or_else(|| {
                primary
                    .as_ref()
                    .filter(|g| g.kind == GameKind::Fallout3)
                    .map(|g| g.root.clone())
            });
        let auto_enabled = cfg
            .resolve_dual_wasteland(primary.as_ref())
            .is_ok_and(|opt| opt.is_some());
        let enabled = match cfg.dual_wasteland.enabled {
            Some(v) => v,
            None => auto_enabled,
        };
        let rules = cfg.dual_wasteland.effective_rules();
        Self {
            enabled,
            fallout_nv_path: fnv_dir.map(|p| p.display().to_string()).unwrap_or_default(),
            fallout3_path: fo3_dir.map(|p| p.display().to_string()).unwrap_or_default(),
            preset: DualPreset::from_rules(&rules),
            rules,
            active_plugin_tab: DualPluginTab::Mojave,
            rules_drawer_open: false,
        }
    }

    /// Apply a preset baseline to `self.rules`. Selecting [`DualPreset::Custom`] leaves
    /// individual rule values untouched.
    pub fn apply_preset(&mut self, preset: DualPreset) {
        self.preset = preset;
        match preset {
            DualPreset::Native => {
                self.rules = DualWastelandRules::for_ruleset(DualRuleset::Native);
            }
            DualPreset::ClassicTtw => {
                self.rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
            }
            DualPreset::Custom => {}
        }
    }

    /// Recompute [`Self::preset`] after any individual toggle is edited.
    pub fn sync_preset(&mut self) {
        let base_native = DualWastelandRules::for_ruleset(DualRuleset::Native);
        let base_unified = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
        let mut as_native = self.rules;
        as_native.ruleset = DualRuleset::Native;
        let mut as_unified = self.rules;
        as_unified.ruleset = DualRuleset::UnifiedFnv;
        if as_native == base_native {
            self.rules.ruleset = DualRuleset::Native;
            self.preset = DualPreset::Native;
        } else if as_unified == base_unified {
            self.rules.ruleset = DualRuleset::UnifiedFnv;
            self.preset = DualPreset::ClassicTtw;
        } else {
            self.preset = DualPreset::Custom;
        }
    }

    /// Validate that both paths are valid distinct installs of their expected game kinds.
    pub fn ready_pair(&self) -> Result<(GameInstall, GameInstall), String> {
        let fnv_status = DualInstallStatus::inspect(&self.fallout_nv_path, GameKind::FalloutNV);
        if !fnv_status.valid {
            return Err(format!(
                "Fallout: New Vegas folder: {}",
                fnv_status.error.unwrap_or_else(|| "invalid".to_string())
            ));
        }
        let fo3_status = DualInstallStatus::inspect(&self.fallout3_path, GameKind::Fallout3);
        if !fo3_status.valid {
            return Err(format!(
                "Fallout 3 folder: {}",
                fo3_status.error.unwrap_or_else(|| "invalid".to_string())
            ));
        }
        let fnv = GameInstall::open(self.fallout_nv_path.trim()).map_err(|e| e.to_string())?;
        let fo3 = GameInstall::open(self.fallout3_path.trim()).map_err(|e| e.to_string())?;
        if fnv.contains(&fo3.root) || fo3.contains(&fnv.root) {
            return Err("Fallout: New Vegas and Fallout 3 must be two separate install folders.".to_string());
        }
        Ok((fnv, fo3))
    }

    /// Return all currently valid game installs referenced by this UI state (for write guards).
    pub fn configured_installs(&self) -> Vec<GameInstall> {
        let mut out = Vec::new();
        for raw in [self.fallout_nv_path.trim(), self.fallout3_path.trim()] {
            if raw.is_empty() {
                continue;
            }
            if let Ok(install) = GameInstall::open(raw) {
                if !out.iter().any(|g: &GameInstall| g.contains(&install.root) && install.contains(&g.root)) {
                    out.push(install);
                }
            }
        }
        out
    }

    /// Return the install corresponding to `tab`, if valid and matching its expected kind.
    pub fn tab_install(&self, tab: DualPluginTab) -> Option<GameInstall> {
        let (path, expected) = match tab {
            DualPluginTab::Mojave => (self.fallout_nv_path.trim(), GameKind::FalloutNV),
            DualPluginTab::Capital => (self.fallout3_path.trim(), GameKind::Fallout3),
        };
        if path.is_empty() {
            return None;
        }
        GameInstall::open(path).ok().filter(|g| g.kind == expected)
    }

    /// Serialize this state's `[DualWasteland]` section onto `existing_ini`, preserving
    /// unrelated sections and `[Game] Path`.
    pub fn apply_to_ini(&self, existing_ini: &str) -> String {
        let mut cfg = Config::from_ini(existing_ini);
        if cfg.game_dir.is_none() {
            if !self.fallout_nv_path.trim().is_empty() {
                cfg.game_dir = Some(PathBuf::from(self.fallout_nv_path.trim()));
            } else if !self.fallout3_path.trim().is_empty() {
                cfg.game_dir = Some(PathBuf::from(self.fallout3_path.trim()));
            }
        }
        let fnv_trimmed = self.fallout_nv_path.trim();
        let fo3_trimmed = self.fallout3_path.trim();
        let ruleset = match self.preset {
            DualPreset::Native => DualRuleset::Native,
            DualPreset::ClassicTtw => DualRuleset::UnifiedFnv,
            DualPreset::Custom => self.rules.ruleset,
        };
        let mut rules = self.rules;
        rules.ruleset = ruleset;
        let preset = DualWastelandRules::for_ruleset(ruleset);
        cfg.dual_wasteland = DualWastelandConfig {
            enabled: Some(self.enabled),
            fallout3_dir: (!fo3_trimmed.is_empty()).then(|| PathBuf::from(fo3_trimmed)),
            fallout_nv_dir: (!fnv_trimmed.is_empty()).then(|| PathBuf::from(fnv_trimmed)),
            ruleset,
            max_level: (rules.max_level != preset.max_level
                || ini_get(existing_ini, "DualWasteland", "MaxLevel").is_some())
            .then_some(rules.max_level)
            .flatten(),
            train_travel_days: ((rules.repeat_trip_travel_days - preset.repeat_trip_travel_days).abs()
                > f32::EPSILON
                || ini_get(existing_ini, "DualWasteland", "TrainTravelDays").is_some())
            .then_some(rules.repeat_trip_travel_days),
            rules,
        };
        let mut out = cfg.to_ini(existing_ini);
        if fnv_trimmed.is_empty() && ini_get(&out, "DualWasteland", "FalloutNVPath").is_some() {
            out = ini_set(&out, "DualWasteland", "FalloutNVPath", "");
        }
        if fo3_trimmed.is_empty() && ini_get(&out, "DualWasteland", "Fallout3Path").is_some() {
            out = ini_set(&out, "DualWasteland", "Fallout3Path", "");
        }
        out
    }

    /// Whether saved INI `text` has an active dual-wasteland configuration.
    pub fn is_dual_active_in_ini(text: &str) -> bool {
        let cfg = Config::from_ini(text);
        let primary = cfg.game_dir.as_ref().and_then(|p| GameInstall::open(p).ok());
        cfg.resolve_dual_wasteland(primary.as_ref())
            .is_ok_and(|opt| opt.is_some())
    }
}

/// Refuse writes to `target` if it lies inside any configured game install (or fails the
/// baseline `fnv_install::guard_write` checks).
pub fn guard_dual_write(target: &Path, installs: &[GameInstall]) -> Result<(), String> {
    if installs.is_empty() {
        guard_write(target, None).map_err(|e| e.to_string())?;
        return Ok(());
    }
    for install in installs {
        guard_write(target, Some(install)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Sync the plugin list file for `install` (`plugins-fnv.txt` / `plugins-fo3.txt` when
/// `dual_active` is `true`, otherwise `plugins.txt`), enforcing write-guards against
/// every install in `guarded_installs`.
pub fn sync_plugin_tab(
    home: &EngineHome,
    install: &GameInstall,
    dual_active: bool,
    guarded_installs: &[GameInstall],
) -> Result<plugins::PluginSync, String> {
    let target = home.plugins_file_for(install.kind, dual_active);
    guard_dual_write(&target, guarded_installs)?;
    plugins::sync_for(home, install, dual_active).map_err(|e| e.to_string())
}

/// Save `list` to the active plugin tab's file without touching `<home>/plugins.txt` when
/// `dual_active` is `true`.
pub fn save_plugin_tab(
    home: &EngineHome,
    kind: GameKind,
    dual_active: bool,
    list: &plugins::PluginList,
    guarded_installs: &[GameInstall],
) -> Result<PathBuf, String> {
    let path = home.plugins_file_for(kind, dual_active);
    guard_dual_write(&path, guarded_installs)?;
    write_whole(&path, list.to_text().as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Human-readable labels for Wave 2 rule dropdowns.
pub fn mojave_first_arrival_label(mode: MojaveFirstArrival) -> &'static str {
    match mode {
        MojaveFirstArrival::AskOnArrival => "Ask on Arrival",
        MojaveFirstArrival::DocMitchellOpening => "Doc Mitchell Opening",
        MojaveFirstArrival::DirectTrain => "Direct Train (Freeside)",
    }
}

pub fn armor_formula_label(mode: ArmorFormulaMode) -> &'static str {
    match mode {
        ArmorFormulaMode::Native => "Native (DR in DC)",
        ArmorFormulaMode::HybridDtDr => "Hybrid DT+DR",
    }
}

pub fn bobblehead_mode_label(mode: BobbleheadMode) -> &'static str {
    match mode {
        BobbleheadMode::Fallout3 => "FO3 (+10 Skill / +1 SPECIAL)",
        BobbleheadMode::TtwPerks => "TTW Perks",
    }
}

pub fn speech_check_label(mode: SpeechCheckMode) -> &'static str {
    match mode {
        SpeechCheckMode::Native => "FO3 % Chance",
        SpeechCheckMode::FnvThreshold => "FNV Threshold",
    }
}

pub fn perk_rate_label(mode: PerkRateMode) -> &'static str {
    match mode {
        PerkRateMode::Native => "Native (1/lvl DC, 1/2 Mojave)",
        PerkRateMode::EveryLevel => "Every Level",
        PerkRateMode::EveryTwoLevels => "Every 2 Levels",
        PerkRateMode::TtwHardcoreSplit => "TTW Split (1/lvl, 1/2 HC)",
    }
}

pub fn big_guns_mode_label(mode: BigGunsMode) -> &'static str {
    match mode {
        BigGunsMode::Keep => "Keep All 14 Skills",
        BigGunsMode::MergeTtw => "Merge (Classic TTW)",
    }
}

pub fn xp_scale_label(scale: f32) -> String {
    let s = fnv_install::clamp_xp_scale(scale);
    if (s - 1.0).abs() < 0.005 {
        "1.0x (Default)".to_string()
    } else if (s - 0.75).abs() < 0.005 {
        "0.75x (2-Game Pace)".to_string()
    } else if (s - 0.50).abs() < 0.005 {
        "0.50x (Slow)".to_string()
    } else {
        format!("{s:.2}x")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(name: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("nvf-dual-launcher-{name}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_fake_fnv(root: &Path, dlcs: &[&str]) -> GameInstall {
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("FalloutNV.esm"), b"TES4").unwrap();
        for name in ["Fallout - Textures.bsa", "Fallout - Meshes.bsa", "Fallout - Sound.bsa"] {
            std::fs::write(data.join(name), b"BSA\0").unwrap();
        }
        for dlc in dlcs {
            std::fs::write(data.join(dlc), b"TES4").unwrap();
        }
        GameInstall::open(root).unwrap()
    }

    fn make_fake_fo3(root: &Path, dlcs: &[&str]) -> GameInstall {
        let data = root.join("Data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("Fallout3.esm"), b"TES4").unwrap();
        for name in ["Fallout - Textures.bsa", "Fallout - Meshes.bsa", "Fallout - Sound.bsa"] {
            std::fs::write(data.join(name), b"BSA\0").unwrap();
        }
        for dlc in dlcs {
            std::fs::write(data.join(dlc), b"TES4").unwrap();
        }
        GameInstall::open(root).unwrap()
    }

    #[test]
    fn dual_config_roundtrips_all_wave2_rules_in_ini() {
        let root = temp_root("roundtrip");
        let fnv_dir = root.join("FNV");
        let fo3_dir = root.join("FO3");
        make_fake_fnv(&fnv_dir, &["DeadMoney.esm"]);
        make_fake_fo3(&fo3_dir, &["BrokenSteel.esm"]);

        let mut state = DualWastelandUiState {
            enabled: true,
            fallout_nv_path: fnv_dir.display().to_string(),
            fallout3_path: fo3_dir.display().to_string(),
            preset: DualPreset::Custom,
            rules: DualWastelandRules {
                ruleset: DualRuleset::UnifiedFnv,
                max_level: Some(60),
                train_fare_caps: 750,
                train_science_bypass: 65,
                first_trip_time_skip_years: 4.5,
                repeat_trip_travel_days: 7.0,
                mojave_first_arrival: MojaveFirstArrival::DirectTrain,
                companion_wheel_in_dc: false,
                companion_perks_both_wastes: false,
                companion_slot_limit: false,
                unified_crafting: false,
                true_iron_sights_fo3: false,
                armor_formula: ArmorFormulaMode::Native,
                hardcore_in_dc: false,
                bobblehead_mode: BobbleheadMode::Fallout3,
                speech_check_mode: SpeechCheckMode::Native,
                perk_rate: PerkRateMode::EveryTwoLevels,
                unified_challenges: false,
                dc_goat_traits: false,
                shared_dropboxes: false,
                big_guns_mode: BigGunsMode::MergeTtw,
                broken_steel_balance: true,
                xp_scale: 0.50,
                fo3_weapon_dt_balance: true,
            },
            active_plugin_tab: DualPluginTab::Mojave,
            rules_drawer_open: true,
        };
        state.sync_preset();
        assert_eq!(state.preset, DualPreset::Custom);

        let base_ini = "[Settings]\nlanguage=en\n";
        let ini = state.apply_to_ini(base_ini);
        assert!(ini.contains("[Settings]"));
        assert!(ini.contains("language=en"));

        let loaded = DualWastelandUiState::from_ini(&ini);
        assert!(loaded.enabled);
        assert_eq!(loaded.fallout_nv_path, state.fallout_nv_path);
        assert_eq!(loaded.fallout3_path, state.fallout3_path);
        assert_eq!(loaded.preset, DualPreset::Custom);
        assert_eq!(loaded.rules, state.rules);

        let mut classic = loaded.clone();
        classic.apply_preset(DualPreset::ClassicTtw);
        let classic_ini = classic.apply_to_ini(&ini);
        let classic_loaded = DualWastelandUiState::from_ini(&classic_ini);
        assert_eq!(classic_loaded.preset, DualPreset::ClassicTtw);
        assert_eq!(
            classic_loaded.rules,
            DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv)
        );

        let mut native = classic_loaded.clone();
        native.apply_preset(DualPreset::Native);
        let native_ini = native.apply_to_ini(&classic_ini);
        let native_loaded = DualWastelandUiState::from_ini(&native_ini);
        assert_eq!(native_loaded.preset, DualPreset::Native);
        assert_eq!(
            native_loaded.rules,
            DualWastelandRules::for_ruleset(DualRuleset::Native)
        );
        assert_eq!(xp_scale_label(1.0), "1.0x (Default)");
        assert_eq!(xp_scale_label(0.75), "0.75x (2-Game Pace)");
        assert_eq!(xp_scale_label(0.50), "0.50x (Slow)");
        assert_eq!(xp_scale_label(1.25), "1.25x");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn auto_detect_finds_both_fnv_and_fo3_independently() {
        let root = temp_root("autodetect");
        let steam_common = root.join("steamapps").join("common");
        let fnv_dir = steam_common.join("Fallout New Vegas");
        let fo3_dir = steam_common.join("Fallout 3 goty");
        let unrelated = steam_common.join("SomeOtherGame");
        std::fs::create_dir_all(&unrelated).unwrap();
        make_fake_fnv(&fnv_dir, &[]);
        make_fake_fo3(&fo3_dir, &[]);

        let candidates = vec![unrelated.clone(), fo3_dir.clone(), fnv_dir.clone()];
        let (found_fnv, found_fo3) = launch::detect_dual_wasteland_pair_from(&candidates, |p| {
            GameInstall::open(p).ok().map(|g| g.kind)
        });
        assert_eq!(found_fnv, Some(fnv_dir.clone()));
        assert_eq!(found_fo3, Some(fo3_dir.clone()));

        let (only_fnv, none_fo3) =
            launch::detect_dual_wasteland_pair_from(&[unrelated.clone(), fnv_dir.clone()], |p| {
                GameInstall::open(p).ok().map(|g| g.kind)
            });
        assert_eq!(only_fnv, Some(fnv_dir));
        assert_eq!(none_fo3, None);

        let (none_fnv, only_fo3) =
            launch::detect_dual_wasteland_pair_from(&[unrelated, fo3_dir.clone()], |p| {
                GameInstall::open(p).ok().map(|g| g.kind)
            });
        assert_eq!(none_fnv, None);
        assert_eq!(only_fo3, Some(fo3_dir));

        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/mnt/lib1\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/mnt/lib2\"\n\t}\n}\n";
        let libs = launch::parse_steam_library_folders(vdf);
        assert_eq!(libs, vec![PathBuf::from("/mnt/lib1"), PathBuf::from("/mnt/lib2")]);

        let linux_fo3 = launch::usual_fo3_folders(Some(Path::new("/home/vault")), false);
        assert!(linux_fo3
            .iter()
            .any(|p| p.ends_with("Fallout 3 goty")));
        let win_fo3 = launch::usual_fo3_folders(None, true);
        assert!(win_fo3.iter().any(|p| p.to_string_lossy().contains("Fallout 3 goty")));
        assert!(win_fo3.iter().any(|p| p.to_string_lossy().contains("GOG Games")));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn launcher_plugin_tabs_write_isolated_plugins_fnv_and_plugins_fo3_without_touching_plugins_txt() {
        let root = temp_root("plugin-tabs");
        let home = EngineHome::new(root.join("home"));
        std::fs::create_dir_all(&home.root).unwrap();
        let fnv = make_fake_fnv(&root.join("FNV"), &["DeadMoney.esm"]);
        let fo3 = make_fake_fo3(&root.join("FO3"), &["BrokenSteel.esm"]);
        let guarded = vec![fnv.clone(), fo3.clone()];

        let sentinel = "*FalloutNV.esm\n*SingleGameMod.esp\n";
        std::fs::write(home.plugins_file(), sentinel).unwrap();

        let fnv_sync = sync_plugin_tab(&home, &fnv, true, &guarded).unwrap();
        let fo3_sync = sync_plugin_tab(&home, &fo3, true, &guarded).unwrap();
        assert!(fnv_sync.load.iter().any(|p| p.eq_ignore_ascii_case("DeadMoney.esm")));
        assert!(fo3_sync.load.iter().any(|p| p.eq_ignore_ascii_case("BrokenSteel.esm")));

        let fnv_list = plugins::PluginList {
            entries: vec![
                plugins::PluginEntry { name: "FalloutNV.esm".into(), active: true },
                plugins::PluginEntry { name: "MojaveOnly.esp".into(), active: true },
            ],
        };
        let fo3_list = plugins::PluginList {
            entries: vec![
                plugins::PluginEntry { name: "Fallout3.esm".into(), active: true },
                plugins::PluginEntry { name: "CapitalOnly.esp".into(), active: true },
            ],
        };
        let fnv_path = save_plugin_tab(&home, GameKind::FalloutNV, true, &fnv_list, &guarded).unwrap();
        let fo3_path = save_plugin_tab(&home, GameKind::Fallout3, true, &fo3_list, &guarded).unwrap();
        assert_eq!(fnv_path.file_name().and_then(|s| s.to_str()), Some("plugins-fnv.txt"));
        assert_eq!(fo3_path.file_name().and_then(|s| s.to_str()), Some("plugins-fo3.txt"));

        let fnv_text = std::fs::read_to_string(&fnv_path).unwrap();
        let fo3_text = std::fs::read_to_string(&fo3_path).unwrap();
        assert!(fnv_text.contains("MojaveOnly.esp"));
        assert!(!fnv_text.contains("CapitalOnly.esp"));
        assert!(fo3_text.contains("CapitalOnly.esp"));
        assert!(!fo3_text.contains("MojaveOnly.esp"));

        assert_eq!(std::fs::read_to_string(home.plugins_file()).unwrap(), sentinel);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_guard_blocks_ini_and_plugin_writes_inside_either_game_folder() {
        let root = temp_root("write-guard");
        let fnv = make_fake_fnv(&root.join("FNV"), &[]);
        let fo3 = make_fake_fo3(&root.join("FO3"), &[]);
        let installs = vec![fnv.clone(), fo3.clone()];

        for bad in [
            fnv.root.join("NVForever.ini"),
            fnv.data.join("plugins-fnv.txt"),
            fo3.root.join("NVForever.ini"),
            fo3.data.join("plugins-fo3.txt"),
        ] {
            assert!(
                guard_dual_write(&bad, &installs).is_err(),
                "expected write guard to refuse {}",
                bad.display()
            );
        }

        let safe_home = EngineHome::new(root.join("NVForeverHome"));
        std::fs::create_dir_all(&safe_home.root).unwrap();
        assert!(guard_dual_write(&safe_home.config_file(), &installs).is_ok());
        assert!(guard_dual_write(&safe_home.plugins_file_for(GameKind::FalloutNV, true), &installs).is_ok());
        assert!(guard_dual_write(&safe_home.plugins_file_for(GameKind::Fallout3, true), &installs).is_ok());

        let fnv_home = EngineHome::new(fnv.root.clone());
        let fo3_home = EngineHome::new(fo3.root.clone());
        assert!(sync_plugin_tab(&fnv_home, &fnv, true, &installs).is_err());
        assert!(sync_plugin_tab(&fo3_home, &fo3, true, &installs).is_err());

        let list = plugins::PluginList::default();
        assert!(save_plugin_tab(&fnv_home, GameKind::FalloutNV, true, &list, &installs).is_err());
        assert!(save_plugin_tab(&fo3_home, GameKind::Fallout3, true, &list, &installs).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
