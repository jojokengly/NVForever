//! Mods for the original game that do what one of NVForever's own features does (#8682, first
//! slice): a table of known overlaps and the check of a load order against it, shared by the
//! launcher (its Mods page and the Settings page's rows) and the game (one log line each at
//! start).
//!
//! Warning only [design, #8682]: nothing here turns a mod or a feature off. Whether the game or
//! the launcher should make the player pick one is the owner's call (docs/owner-review.md).
//!
//! An entry goes in [`OVERLAPS`] only when the overlap is written down in this repository, and
//! its [`Overlap::source`] names where. A mod's file name, what it does and what happens with
//! both on are what that source says, never a guess; a new report comes through the "Mod
//! overlaps a built-in feature" issue form (`.github/ISSUE_TEMPLATE/6-mod-conflict.yml`).

/// A mod for the original that overlaps one of NVForever's features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlap {
    /// A stable name for the entry (log lines and tests).
    pub id: &'static str,
    /// The mod, or its part that overlaps, as its source names it.
    pub mod_name: &'static str,
    /// The plugin files that carry it (compared without regard to case).
    pub files: &'static [&'static str],
    /// Data-relative non-plugin files (INIs or ScriptRunner `.txt` files, ASCII lowercase
    /// with `/` separators) that carry the overlap when the mod is ESPless or INI-driven.
    pub data_files: &'static [&'static str],
    /// The NVForever feature it overlaps, as the settings page heads it.
    pub feature: &'static str,
    /// The feature's settings rows ([`crate::SECTIONS`] keys). Callers passing `row_on` must
    /// treat boolean switches as "switched on" and sliders/choice lists (e.g.
    /// `better-flashlight-ini`) as "moved off their default value" so rows left at default do
    /// not trigger false overlap warnings.
    pub rows: &'static [&'static str],
    /// What the player meets with both on (our words, from the source).
    pub both_on: &'static str,
    /// What the game already does about it, if anything (our words, from the source).
    pub handled: Option<&'static str>,
    /// How to keep only one (our words).
    pub advice: &'static str,
    /// Where in this repository the overlap is written down.
    pub source: &'static str,
}

/// The known overlaps.
pub const OVERLAPS: &[Overlap] = &[
    // [documented: docs/design/quick-loot.md §2 and `engine/nvf-play/src/quick_loot.rs`
    // `mod_quick_loot_active`] Just Loot Menu is a module of Just Assorted Mods
    // (`JustAssortedMods.esp`, its HUD at `HUDMainMenu/JLM`); it can be turned off in the mod's MCM,
    // and while its list shows the game hides its own Quick Loot list.
    Overlap {
        id: "jlm-quick-loot",
        mod_name: "Just Loot Menu (a module of Just Assorted Mods)",
        files: &["JustAssortedMods.esp"],
        data_files: &[],
        feature: "Quick Loot",
        rows: &["quick-loot"],
        both_on: "both list the items of the container or body under the crosshair",
        handled: Some("while Just Loot Menu's list shows, the game hides its own"),
        advice: "to keep one, turn Quick Loot off (NVF Features > Quick Loot), or turn Just Loot Menu off in the mod's MCM",
        source: "docs/design/quick-loot.md §2",
    },
    // [documented: docs/spec-notes/better-flashlight-ini.md] Better Flashlight NVSE ships
    // `Data\Config\BetterFlashlightNVSE.ini`, which configures Pip-Boy spotlight properties
    // also configured by NVForever's Tweaks > Quality of Life > Flashlight rows; where both
    // set the same property, moved Tweaks rows take precedence over the INI.
    Overlap {
        id: "better-flashlight-ini",
        mod_name: "Better Flashlight NVSE",
        files: &[],
        data_files: &["config/betterflashlightnvse.ini"],
        feature: "Flashlight",
        rows: &[
            "flashlight-colour",
            "flashlight-range",
            "flashlight-brightness",
            "flashlight-beam-width",
            "flashlight-beam-softness",
        ],
        both_on: "both configure the Pip-Boy flashlight beam, colour, range and brightness",
        handled: Some("Tweaks Flashlight rows moved off their defaults take precedence over BetterFlashlightNVSE.ini"),
        advice: "to use only the INI values, leave the overlapping Tweaks > Quality of Life > Flashlight rows at default, or disable BetterFlashlightNVSE.ini",
        source: "docs/spec-notes/better-flashlight-ini.md",
    },
];

/// An overlap found in a load order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub overlap: &'static Overlap,
    /// The plugin or Data-relative file that carries it, as the load order or mod spells it.
    pub file: String,
    /// Those of its [`Overlap::rows`] that are on.
    pub rows_on: Vec<&'static str>,
}

impl Found {
    /// One line for the log or the launcher (our words).
    pub fn line(&self) -> String {
        let o = self.overlap;
        let handled = o.handled.map(|h| format!(" ({h})")).unwrap_or_default();
        format!("{} is enabled and so is NVForever's {}: {}{handled}; {}.", self.file, o.feature, o.both_on, o.advice)
    }

    /// A shorter line under the feature's row on the settings page (our words).
    pub fn row_hint(&self) -> String {
        format!("{} ({}) does this too; {}.", self.overlap.mod_name, self.file, self.overlap.advice)
    }
}

/// Normalizes a Data-relative path for ASCII case-insensitive comparison against
/// [`Overlap::data_files`].
pub fn normalize_data_path(path: &str) -> String {
    let mut s = path.trim().replace('\\', "/").to_ascii_lowercase();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    while let Some(rest) = s.strip_prefix('/') {
        s = rest.to_string();
    }
    if let Some(rest) = s.strip_prefix("data/") {
        s = rest.to_string();
    }
    s
}

/// The overlaps among the enabled plugins `plugins` (any order, any case), given whether a row
/// is on (`row_on`, by its key): one [`Found`] per entry whose file is enabled and with at least
/// one of its rows on, in [`OVERLAPS`]' order.
pub fn find<'a>(plugins: impl IntoIterator<Item = &'a str>, row_on: impl Fn(&str) -> bool) -> Vec<Found> {
    find_with_files(plugins, std::iter::empty::<&str>(), row_on)
}

/// The overlaps among enabled `plugins` and enabled Data-relative `data_files` (any order, any
/// case, `/` or `\` separators), given whether a row is active (`row_on`, by its key).
/// Callers must pass a `row_on` predicate that checks "switched on" for boolean switches and
/// "moved off its default value" for sliders and choice lists (such as `better-flashlight-ini`).
pub fn find_with_files<'a, 'b>(
    plugins: impl IntoIterator<Item = &'a str>,
    data_files: impl IntoIterator<Item = &'b str>,
    row_on: impl Fn(&str) -> bool,
) -> Vec<Found> {
    let plugins: Vec<&str> = plugins.into_iter().collect();
    let files: Vec<(&str, String)> = data_files.into_iter().map(|p| (p.trim(), normalize_data_path(p))).collect();
    OVERLAPS
        .iter()
        .filter_map(|o| {
            let matched = plugins
                .iter()
                .find(|p| o.files.iter().any(|f| f.eq_ignore_ascii_case(p.trim())))
                .map(|p| p.trim().to_string())
                .or_else(|| {
                    files
                        .iter()
                        .find(|(_, norm)| o.data_files.iter().any(|df| df.eq_ignore_ascii_case(norm)))
                        .map(|(raw, _)| (*raw).to_string())
                })?;
            let rows_on: Vec<&'static str> = o.rows.iter().copied().filter(|r| row_on(r)).collect();
            (!rows_on.is_empty()).then_some(Found { overlap: o, file: matched, rows_on })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up load orders: only the entry's own file name comes from its source.
    const BASE: [&str; 3] = ["FalloutNV.esm", "DeadMoney.esm", "MadeUpMod.esp"];

    #[test]
    fn an_enabled_mod_with_its_feature_on_is_found() {
        let mut list = BASE.to_vec();
        list.push("justassortedmods.ESP");
        let found = find(list, |k| k == "quick-loot");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].overlap.id, "jlm-quick-loot");
        assert_eq!(found[0].file, "justassortedmods.ESP", "the load order's spelling is kept");
        assert_eq!(found[0].rows_on, ["quick-loot"]);
    }

    #[test]
    fn data_file_overlap_is_found_with_backslash_and_data_prefix() {
        let found = find_with_files(
            BASE,
            [r"Data\Config\BetterFlashlightNVSE.ini"],
            |k| k == "flashlight-range",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].overlap.id, "better-flashlight-ini");
        assert_eq!(found[0].rows_on, ["flashlight-range"]);
        assert_eq!(normalize_data_path(r"./\DATA\Config\BetterFlashlightNVSE.INI"), "config/betterflashlightnvse.ini");
        // Default-off rows do not warn.
        assert!(find_with_files(BASE, [r"Data\Config\BetterFlashlightNVSE.ini"], |_| false).is_empty());
    }

    #[test]
    fn nothing_without_the_mod_or_with_the_feature_off() {
        assert!(find(BASE, |_| true).is_empty());
        let mut list = BASE.to_vec();
        list.push("JustAssortedMods.esp");
        assert!(find(list.clone(), |_| false).is_empty(), "the player has already picked the mod");
        // A name that only contains the file's is another file.
        assert!(find(["NotJustAssortedMods.esp", "JustAssortedMods.esp.bak"], |_| true).is_empty());
        assert!(find_with_files(BASE, ["config/OtherFlashlight.ini"], |_| true).is_empty());
    }

    #[test]
    fn the_line_names_the_file_the_feature_and_what_to_do() {
        let found = find(["FalloutNV.esm", "JustAssortedMods.esp"], |_| true);
        let line = found[0].line();
        assert!(line.starts_with("JustAssortedMods.esp is enabled and so is NVForever's Quick Loot: "), "{line}");
        assert!(line.contains("turn Quick Loot off") && line.ends_with('.'), "{line}");
        assert!(found[0].row_hint().contains("Just Loot Menu"));
    }

    /// Every entry is complete, says where it is written down, and names rows the page has
    /// (the launcher and the game read them from the same table).
    #[test]
    fn every_entry_is_whole_and_its_rows_are_on_the_page() {
        let mut ids = std::collections::HashSet::new();
        for o in OVERLAPS {
            assert!(ids.insert(o.id), "{} twice", o.id);
            assert!((!o.files.is_empty() || !o.data_files.is_empty()) && !o.rows.is_empty(), "{}", o.id);
            assert!(o.files.iter().all(|f| f.ends_with(".esp") || f.ends_with(".esm") || f.ends_with(".esl")), "{}: a plugin file", o.id);
            assert!(
                o.data_files.iter().all(|f| !f.is_empty() && !f.starts_with('/') && !f.contains('\\') && *f == f.to_ascii_lowercase()),
                "{}: data_files must be normalized lowercase forward-slash paths",
                o.id
            );
            assert!(o.source.starts_with("docs/") || o.source.starts_with("crates/") || o.source.starts_with("engine/"), "{}: a source in this repo", o.id);
            for key in o.rows {
                assert!(crate::SECTIONS.iter().any(|s| s.keys.contains(key)), "{}: {key} is not in SECTIONS", o.id);
            }
            for text in [o.both_on, o.advice].into_iter().chain(o.handled) {
                assert!(!text.is_empty() && !text.ends_with('.'), "{}: a clause the line ends itself", o.id);
            }
        }
    }

    /// The source each entry cites exists (paths from this crate's folder).
    #[test]
    fn every_source_exists() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for o in OVERLAPS {
            let path = o.source.split_whitespace().next().unwrap();
            assert!(root.join(path).is_file(), "{}: {path} not found", o.id);
        }
    }
}
