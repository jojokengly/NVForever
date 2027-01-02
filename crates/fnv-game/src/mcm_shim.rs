//! Opt-in Native MCM plugin shim (`The Mod Configuration Menu.esp`) and registration list [design].
//!
//! Legacy MCM mods check `IsModLoaded "The Mod Configuration Menu.esp"`, read
//! `GetModIndex "The Mod Configuration Menu.esp"`, and register their item on the `MCMMods`
//! FormList (`0x0AE6` / `2790` decimal) via `BuildRef` / `GetFormFromMod` + `ListAddForm`
//! [documented: `docs/spec-notes/mcm.md` §1, §2.2 (lines 12–24, 73)].
//!
//! - `0x0B0D` (`2829`): `MCMVersion` `GLOB` returning `1.5` [hypothesis: pending committed
//!   probe or cited public spec; see `docs/spec-notes/mcm.md` §7.1 and
//!   `observer check 8809-mcm-version-global-and-trait`].
//!
//! When opt-in `GameConfig::native_mcm` is enabled (off by default) [design]:
//! - If `The Mod Configuration Menu.esp` is **absent** and load-order index `0xFE` (`254`) is
//!   **unoccupied**, this shim answers those queries with synthetic mod index `0xFE` and
//!   synthetic `FLST`/`GLOB` forms. If a 255-plugin load order already occupies index `254`,
//!   synthetic activation is refused so real plugin FormIDs are never aliased.
//! - If `The Mod Configuration Menu.esp` is **present**, its real load-order index and forms
//!   are preserved (so existing saves and modlists keep real FormIDs), while its quests and
//!   external MCM Extender runner scripts (`gr_mcmextender.txt` [observed: `docs/spec-notes/mcm.md` §2.5];
//!   `gx_mcmextender.txt`, `ln_mcmextender.txt` [hypothesis: `observer check 8809-mcm-extender-secondary-runners`])
//!   are suppressed so external polling scripts do not race the native driver [design: `docs/spec-notes/mcm.md` §7.1].

use crate::Game;
use fnv_sim::FormId;

/// The canonical plugin filename checked by legacy MCM mods
/// [documented: `docs/spec-notes/mcm.md` §1 (line 24)].
pub const MCM_PLUGIN_NAME: &str = "The Mod Configuration Menu.esp";
/// Reserved mod index used when `native_mcm` is enabled, `The Mod Configuration Menu.esp`
/// is absent, and load-order index `254` is unoccupied (`255` is dynamic `0xFF` / "not loaded")
/// [design].
pub const SYNTHETIC_MCM_MOD_INDEX: u32 = 0xFE;
/// Local FormID of MCM's `MCMMods` FormList (`2790` decimal)
/// [documented: `docs/spec-notes/mcm.md` §1 (line 23), §2.2 (line 73)].
pub const MCM_MODS_LIST_LOCAL: u32 = 0x0000_0AE6;
/// Local FormID of `MCMVersion` Global (`2829` decimal)
/// [hypothesis: `docs/spec-notes/mcm.md` §7.1; `observer check 8809-mcm-version-global-and-trait`].
pub const MCM_VERSION_GLOBAL_LOCAL: u32 = 0x0000_0B0D;
/// Synthetic FormID for `MCMMods` when the synthetic `0xFE` shim is active [design].
pub const SYNTHETIC_MCM_MODS_LIST: FormId = FormId((SYNTHETIC_MCM_MOD_INDEX << 24) | MCM_MODS_LIST_LOCAL);
/// Synthetic FormID for `MCMVersion` when the synthetic `0xFE` shim is active [design].
pub const SYNTHETIC_MCM_VERSION_GLOBAL: FormId = FormId((SYNTHETIC_MCM_MOD_INDEX << 24) | MCM_VERSION_GLOBAL_LOCAL);
/// Version reported by `MCMVersion` and `StartMenu/MCM/_MCM`
/// [hypothesis: `docs/spec-notes/mcm.md` §7.1; `observer check 8809-mcm-version-global-and-trait`].
pub const MCM_VERSION_VALUE: f64 = 1.5;

/// A legacy ESP/ESM mod registered with MCM via `ListAddForm` on `MCMMods`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyMcmMod {
    /// Registration item form added to `MCMMods`.
    pub form: FormId,
    /// Display name shown in the mod list (from the registration item's name).
    pub name: String,
    /// Load-order index of the owning plugin (matched against `GetSelfModIndex` / `_ActiveMod`).
    pub mod_index: u32,
    /// Secondary value (`_modIndex2`), taken from the registration item's value if available.
    pub mod_index2: i32,
}

/// Whether `The Mod Configuration Menu.esp` is physically present in the load order.
pub fn real_mcm_mod_index(g: &Game<'_>) -> Option<u32> {
    g.data
        .load_order
        .iter()
        .position(|p| p.eq_ignore_ascii_case(MCM_PLUGIN_NAME))
        .map(|i| i as u32)
}

/// Whether load-order slot `0xFE` (`254`) is already occupied by a real plugin.
pub fn synthetic_slot_occupied(g: &Game<'_>) -> bool {
    g.data.load_order.get(SYNTHETIC_MCM_MOD_INDEX as usize).is_some()
}

/// Effective mod index of `The Mod Configuration Menu.esp`: real index if loaded, else
/// [`SYNTHETIC_MCM_MOD_INDEX`] when the synthetic shim is active and slot `254` is unoccupied.
pub fn effective_mcm_mod_index(g: &Game<'_>) -> Option<u32> {
    real_mcm_mod_index(g).or_else(|| synthetic_shim_active(g).then_some(SYNTHETIC_MCM_MOD_INDEX))
}

/// Whether `name` refers to `The Mod Configuration Menu.esp` (ASCII case-insensitive).
pub fn is_mcm_plugin_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(MCM_PLUGIN_NAME)
}

/// Whether the synthetic `0xFE` MCM shim is active: opt-in `native_mcm` is enabled, the real
/// ESP is absent, and load-order index `254` is unoccupied by any real plugin [design].
pub fn synthetic_shim_active(g: &Game<'_>) -> bool {
    g.cfg.native_mcm && real_mcm_mod_index(g).is_none() && !synthetic_slot_occupied(g)
}

/// Signature of a synthetic MCM form (`FLST` or `GLOB`) when the synthetic shim is active.
pub fn synthetic_form_sig(g: &Game<'_>, f: FormId) -> Option<[u8; 4]> {
    if !synthetic_shim_active(g) {
        return None;
    }
    if f == SYNTHETIC_MCM_MODS_LIST {
        Some(*b"FLST")
    } else if f == SYNTHETIC_MCM_VERSION_GLOBAL {
        Some(*b"GLOB")
    } else {
        None
    }
}

/// Value of the synthetic `MCMVersion` global (`1.5`) when the synthetic shim is active.
pub fn synthetic_global_value(g: &Game<'_>, f: FormId) -> Option<f64> {
    (synthetic_shim_active(g) && f == SYNTHETIC_MCM_VERSION_GLOBAL).then_some(MCM_VERSION_VALUE)
}

/// Effective `MCMMods` `FLST` FormID (real plugin's `0xXX000AE6` or synthetic `0xFE000AE6`).
pub fn mcm_mods_list_form(g: &Game<'_>) -> Option<FormId> {
    effective_mcm_mod_index(g).map(|idx| FormId((idx << 24) | MCM_MODS_LIST_LOCAL))
}

/// Lightweight check for whether at least one legacy mod is registered in `MCMMods`
/// without rebuilding tile snapshots or display-name vectors [design].
pub fn has_registered_legacy_mods(g: &Game<'_>) -> bool {
    let Some(list_form) = mcm_mods_list_form(g) else {
        return false;
    };
    crate::functions::list_members(g, list_form)
        .into_iter()
        .any(|f| f.0 != 0)
}

/// Suppress quests belonging to `The Mod Configuration Menu.esp` while opt-in `native_mcm` is
/// active so MCM's own polling quest does not fight the native driver
/// [design: `docs/spec-notes/mcm.md` §7.1].
pub fn should_suppress_quest(g: &Game<'_>, quest: FormId) -> bool {
    if !g.cfg.native_mcm {
        return false;
    }
    let Some(real_idx) = real_mcm_mod_index(g) else {
        return false;
    };
    (quest.0 >> 24) == real_idx
}

/// Suppress external MCM Extender scriptrunner files while opt-in `native_mcm` is active so
/// they do not inject conflicting XML/UIO state over the native host
/// (`gr_mcmextender.txt` [observed: `docs/spec-notes/mcm.md` §2.5]; `gx_mcmextender.txt` /
/// `ln_mcmextender.txt` [hypothesis: `observer check 8809-mcm-extender-secondary-runners`];
/// suppression scope [design: `docs/spec-notes/mcm.md` §7.1]).
pub fn should_suppress_scriptrunner_file(native_mcm: bool, path: &str) -> bool {
    if !native_mcm {
        return false;
    }
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(lower.as_str());
    matches!(file, "gr_mcmextender.txt" | "gx_mcmextender.txt" | "ln_mcmextender.txt")
}

/// Collect all legacy mods registered in `MCMMods` (unlimited — lifts MCM 1.5's 23-mod cap).
pub fn registered_legacy_mods(g: &Game<'_>) -> Vec<LegacyMcmMod> {
    let Some(list_form) = mcm_mods_list_form(g) else {
        return Vec::new();
    };
    let members = crate::functions::list_members(g, list_form);
    let mut out = Vec::with_capacity(members.len());
    let mut seen = std::collections::BTreeSet::new();
    for form in members {
        if form.0 == 0 || !seen.insert(form) {
            continue;
        }
        let name = crate::live_reads::shown_name(g, form);
        let display = if name.trim().is_empty() {
            let idx = (form.0 >> 24) as usize;
            g.data
                .load_order
                .get(idx)
                .cloned()
                .unwrap_or_else(|| fnv_util::words::trf("Mod {index}", &[("index", &format!("{idx:02X}"))]))
        } else {
            name
        };
        let mod_index = form.0 >> 24;
        let mod_index2 = match crate::live_reads::record_value(g, form, "DATA", "value") {
            Some(fnv_script::vm::XVal::Num(v)) => v as i32,
            _ => 0,
        };
        out.push(LegacyMcmMod {
            form,
            name: display,
            mod_index,
            mod_index2,
        });
    }
    out
}

/// A loaded plugin with an MCM registration in its scripts and no line in the Mods page's
/// list ([`missing_legacy_mods`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingLegacyMod {
    pub plugin: String,
    /// The script that registers it (its unit's key).
    pub script: String,
    /// Why it is not listed, as far as the game knows.
    pub why: String,
}

/// Whether a script's source registers with MCM: it calls `ListAddForm` and names
/// `MCMMods`, as the number 2790 (`BuildRef iMaster 2790`), as the text of its local FormID
/// (`GetFormFromMod "..." "0AE6"`) or by its editor id
/// [documented: `docs/spec-notes/mcm.md` §1, §2.2]. Comments do not count.
///
/// Known limits: a list form handed over in a variable another script filled is not
/// followed, and a script without source text is not known, as the extender's functions
/// have no opcodes here.
fn registers_with_mcm(source: &str) -> bool {
    use fnv_script::compile::lex::{lines, Kind};
    const ADD: &str = "listaddform";
    // Most scripts of a load order end here, without being split into words.
    if !source.as_bytes().windows(ADD.len()).any(|w| w.eq_ignore_ascii_case(ADD.as_bytes())) {
        return false;
    }
    let (mut adds, mut list) = (false, false);
    for t in lines(source, &mut Vec::new()).iter().flat_map(|l| &l.toks) {
        match t.kind {
            Kind::Word => {
                adds |= t.is_word(ADD);
                list |= t.is_word("MCMMods") || t.text.parse() == Ok(MCM_MODS_LIST_LOCAL);
            }
            Kind::Str => {
                let digits = t.text.trim();
                let digits = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")).unwrap_or(digits);
                list |= u32::from_str_radix(digits, 16) == Ok(MCM_MODS_LIST_LOCAL);
            }
            _ => {}
        }
    }
    adds && list
}

/// Why the registering script `unit` put nothing on the list, the first that is known: its
/// source did not compile, the last error it reported, it is switched off, or none of the
/// quests it is on runs.
fn why_unlisted(g: &Game<'_>, form: FormId, unit: &crate::data::Compiled) -> String {
    let key = unit.key();
    if let Some(e) = g.data.source_units.iter().find(|u| u.key == key).and_then(|u| u.error.as_ref()) {
        // Not the detail: it may quote the mod's script (`SourceError::detail`).
        return format!("its script did not compile (line {}: {})", e.line, e.kind);
    }
    if let Some(e) = g.mcm_script_errors.get(&key) {
        return format!("its script's last error: {e}");
    }
    if !unit.is_enabled() {
        return "its script is not enabled, so it never ran".into();
    }
    let quests: Vec<FormId> = g.data.quests.iter().filter(|(_, q)| q.script == Some(form)).map(|(&q, _)| q).collect();
    if !quests.is_empty() && !quests.iter().any(|&q| g.quest_state(q).running) {
        return "its quest is not running, so its script did not run".into();
    }
    "no error seen in its script".into()
}

/// The loaded plugins whose scripts register with MCM but which own no form on the list the
/// native Mods page shows, one entry a plugin, in load order, with why where that is known
/// (#10551) [design]. MCM's own plugin is left out.
///
/// A plugin counts as listed by the forms it owns, as MCM tells mods apart
/// ([`LegacyMcmMod::mod_index`]). A script another plugin overrides is its first owner's.
pub fn missing_legacy_mods(g: &Game<'_>) -> Vec<MissingLegacyMod> {
    let listed: std::collections::BTreeSet<u32> = registered_legacy_mods(g).iter().map(|m| m.mod_index).collect();
    let mcm = real_mcm_mod_index(g);
    let mut out = std::collections::BTreeMap::new();
    let mut scripts: Vec<_> = g.data.scripts.iter().map(|(&f, &u)| (f, u)).collect();
    scripts.sort_unstable_by_key(|&(f, _)| f);
    for (form, unit) in scripts {
        let index = form.0 >> 24;
        if listed.contains(&index) || Some(index) == mcm || out.contains_key(&index) {
            continue;
        }
        let unit = g.data.unit(unit);
        let Some(plugin) = g.data.load_order.get(index as usize) else { continue };
        if unit.unit.source.as_deref().is_some_and(registers_with_mcm) {
            out.insert(index, MissingLegacyMod { plugin: plugin.clone(), script: unit.key(), why: why_unlisted(g, form, unit) });
        }
    }
    out.into_values().collect()
}
