//! Opt-in Native MCM Extender (`Data/MCM/*.json` + `Data/MCM/Translations/*.ini`) host [design].
//!
//! No extender DLL or implementation source was consulted (`docs/spec-notes/mcm.md` §7.2):
//! - `$token` translation files under `MCM/Translations/<mod>.ini` are cited in
//!   `docs/spec-notes/mcm.md` §2.5 (line 138).
//! - External JSON schema fields (`modName`, `displayName`, `description`, `saveFile`,
//!   `requirements`, `submenus`, `options`, `scale`, `strings`, `vars`, `call`) and
//!   `Data/MCM/*.json` discovery are `[hypothesis]` pending a cited public schema spec.
//! - Scale validation, conservative `dll`/`nvse` capability checking, `IniCache`, and
//!   live `configINI`/`auxVar`/`global`/`uiTrait` binding are NVForever engineering choices
//!   [design: `docs/spec-notes/mcm.md` §7.2].

use crate::mcm_driver::McmOptionType;
use crate::Game;
use fnv_script::vm::XVal;
use fnv_sim::FormId;
use fnv_ui::Value as UiValue;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One requirement entry from `requirements[]` in a `Data/MCM/*.json` file [hypothesis].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McmJsonRequirement {
    Dll {
        file: String,
        min_version: Option<String>,
    },
    File(String),
    Plugin(String),
    Nvse(String),
}

/// Scale configuration for slider options (`type` 2 / 2.5 / 8) [hypothesis].
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonScale {
    pub min: f64,
    pub max: f64,
    pub increment: f64,
    pub decimals: u8,
}

impl McmJsonScale {
    /// Construct a validated scale requiring finite ordered bounds (`min <= max`) and a
    /// finite positive increment (`increment > 0.0`) [design].
    pub fn validated(min: f64, max: f64, increment: f64, decimals: u8) -> Option<Self> {
        if !min.is_finite() || !max.is_finite() || min > max {
            return None;
        }
        if !increment.is_finite() || increment <= 0.0 {
            return None;
        }
        Some(Self {
            min,
            max,
            increment,
            decimals: decimals.min(4),
        })
    }

    /// Whether this scale has finite ordered bounds and a finite positive increment [design].
    pub fn is_valid(&self) -> bool {
        self.min.is_finite()
            && self.max.is_finite()
            && self.min <= self.max
            && self.increment.is_finite()
            && self.increment > 0.0
    }
}

impl Default for McmJsonScale {
    fn default() -> Self {
        Self { min: 0.0, max: 100.0, increment: 1.0, decimals: 0 }
    }
}

/// A variable binding inside `options.<id>.vars[]`.
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonVar {
    /// Target form EditorID or hex FormID (used with `auxVar` / `numVar`).
    pub form: Option<String>,
    /// JIP Auxiliary Variable name (e.g. `*_EFOV_FOVP1`).
    pub aux_var: Option<String>,
    /// Optional numeric index inside the AuxVar array (default 0).
    pub key: usize,
    /// `Section:Key` pair inside `saveFile` (or `ini_path`).
    pub config_ini: Option<String>,
    /// Optional explicit INI path override (`iniPath`).
    pub ini_path: Option<String>,
    /// Global variable EditorID or hex FormID (`global`).
    pub global: Option<String>,
    /// UI tile trait path (`uiTrait`, e.g. `HUDMainMenu/.../alpha`).
    pub ui_trait: Option<String>,
    /// Quest/script variable name (`numVar`).
    pub num_var: Option<String>,
    /// Default numeric value.
    pub default: f64,
}

/// Optional change callback (`call`) invoked after a setting is modified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McmJsonCall {
    Udf(String),
    File(String),
}

/// One option inside a submenu of a `Data/MCM/*.json` file.
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonOption {
    pub id: u32,
    pub title: String,
    pub mouse: String,
    pub kind: McmOptionType,
    pub enabled: bool,
    pub indent: u8,
    pub suffix: String,
    pub scale: Option<McmJsonScale>,
    pub strings: Vec<String>,
    pub vars: Vec<McmJsonVar>,
    pub call: Option<McmJsonCall>,
}

/// One submenu (`submenus.<id>`) in a `Data/MCM/*.json` file.
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonSubmenu {
    pub id: u32,
    pub list_title: String,
    pub page_title: String,
    pub columns: u8,
    pub enabled: bool,
    pub options: Vec<McmJsonOption>,
}

/// Parsed `Data/MCM/<mod>.json` mod configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonMod {
    pub mod_name: String,
    pub display_name: String,
    pub description: String,
    pub save_file: Option<String>,
    pub requirements: Vec<McmJsonRequirement>,
    pub submenus: Vec<McmJsonSubmenu>,
}

/// Parse a `Data/MCM/Translations/<mod>.ini` file into `$token -> translated text`.
pub fn parse_translation_ini(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with([';', '#', '[']) {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                map.insert(key.to_owned(), v.trim().to_owned());
            }
        }
    }
    map
}

fn translate(text: &str, tr: &BTreeMap<String, String>) -> String {
    if text.starts_with('$') {
        if let Some(found) = tr.get(text) {
            return found.clone();
        }
    }
    text.to_owned()
}

fn json_f64_raw(v: Option<&Json>, default: f64) -> f64 {
    match v {
        Some(Json::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Json::Bool(b)) => if *b { 1.0 } else { 0.0 },
        Some(Json::String(s)) => s.trim().parse().unwrap_or(f64::NAN),
        Some(_) => f64::NAN,
        None => default,
    }
}

fn json_f64(v: Option<&Json>, default: f64) -> f64 {
    let raw = json_f64_raw(v, default);
    if raw.is_finite() { raw } else { default }
}

fn json_version_str(v: Option<&Json>) -> Option<String> {
    match v {
        Some(Json::String(s)) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        Some(Json::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn json_str(v: Option<&Json>) -> Option<String> {
    v.and_then(Json::as_str).map(str::to_owned)
}

/// Parse one `Data/MCM/<mod>.json` payload with optional translation table.
pub fn parse_mcm_json(json_text: &str, translations: &BTreeMap<String, String>) -> Result<McmJsonMod, String> {
    let root: Json = serde_json::from_str(json_text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("invalid MCM JSON: {e}"))?;
    let obj = root.as_object().ok_or("MCM JSON root is not an object")?;

    let mod_name = json_str(obj.get("modName")).unwrap_or_default();
    let display_name = json_str(obj.get("displayName"))
        .map(|s| translate(&s, translations))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| mod_name.clone());
    let description = json_str(obj.get("description"))
        .map(|s| translate(&s, translations))
        .unwrap_or_default();
    let save_file = json_str(obj.get("saveFile")).filter(|s| !s.trim().is_empty());

    let mut requirements = Vec::new();
    if let Some(arr) = obj.get("requirements").and_then(Json::as_array) {
        for r in arr {
            let kind = r.get("type").and_then(Json::as_str).unwrap_or("");
            match kind.to_ascii_lowercase().as_str() {
                "dll" => {
                    if let Some(f) = json_str(r.get("file")).or_else(|| json_str(r.get("name"))) {
                        let min_version = json_version_str(r.get("version"));
                        requirements.push(McmJsonRequirement::Dll { file: f, min_version });
                    }
                }
                "file" => {
                    if let Some(f) = json_str(r.get("file")) {
                        requirements.push(McmJsonRequirement::File(f));
                    }
                }
                "plugin" => {
                    if let Some(f) = json_str(r.get("file")).or_else(|| json_str(r.get("name"))) {
                        requirements.push(McmJsonRequirement::Plugin(f));
                    }
                }
                "nvse" => {
                    let v = json_version_str(r.get("version")).unwrap_or_default();
                    requirements.push(McmJsonRequirement::Nvse(v));
                }
                _ => {}
            }
        }
    }

    let mut submenus = Vec::new();
    if let Some(sm_map) = obj.get("submenus").and_then(Json::as_object) {
        let mut sm_entries: Vec<(u32, &Json)> = sm_map
            .iter()
            .filter_map(|(k, v)| k.parse::<u32>().ok().map(|id| (id, v)))
            .collect();
        sm_entries.sort_by_key(|(id, _)| *id);

        for (sm_id, sm_val) in sm_entries {
            let Some(sm_obj) = sm_val.as_object() else { continue };
            let list_title = json_str(sm_obj.get("listTitle"))
                .map(|s| translate(&s, translations))
                .unwrap_or_default();
            let page_title = json_str(sm_obj.get("pageTitle"))
                .map(|s| translate(&s, translations))
                .unwrap_or_else(|| display_name.clone());
            let columns = if json_f64(sm_obj.get("columns"), 1.0) >= 2.0 { 2 } else { 1 };
            let enabled = json_f64(sm_obj.get("enable"), 1.0) != 0.0;

            let mut options = Vec::new();
            if let Some(opt_map) = sm_obj.get("options").and_then(Json::as_object) {
                let mut opt_entries: Vec<(u32, &Json)> = opt_map
                    .iter()
                    .filter_map(|(k, v)| k.parse::<u32>().ok().map(|id| (id, v)))
                    .collect();
                opt_entries.sort_by_key(|(id, _)| *id);

                for (opt_id, opt_val) in opt_entries {
                    let Some(opt_obj) = opt_val.as_object() else { continue };
                    let title = json_str(opt_obj.get("title"))
                        .map(|s| translate(&s, translations))
                        .unwrap_or_default();
                    let mouse = json_str(opt_obj.get("mouse"))
                        .map(|s| translate(&s, translations))
                        .unwrap_or_default();
                    let kind = McmOptionType::from_mcm_float(json_f64(opt_obj.get("type"), 0.0));
                    let opt_enabled = json_f64(opt_obj.get("enable"), 1.0) != 0.0;
                    let indent = json_f64(opt_obj.get("indent"), 0.0).clamp(0.0, 10.0) as u8;
                    let suffix = json_str(opt_obj.get("suffix"))
                        .map(|s| translate(&s, translations))
                        .unwrap_or_default();

                    let scale = if let Some(sc_val) = opt_obj.get("scale") {
                        let Some(sc) = sc_val.as_object() else {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: non-object scale"
                            );
                            continue;
                        };
                        let raw_min = json_f64_raw(sc.get("valueMin"), 0.0);
                        let raw_max = json_f64_raw(sc.get("valueMax"), 100.0);
                        let raw_inc = json_f64_raw(sc.get("valueIncrement"), 1.0);
                        let raw_dec = json_f64_raw(sc.get("valueDecimal"), 0.0);
                        let dec = if raw_dec.is_finite() {
                            raw_dec.clamp(0.0, 4.0) as u8
                        } else {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: non-finite valueDecimal"
                            );
                            continue;
                        };
                        let Some(valid_scale) = McmJsonScale::validated(raw_min, raw_max, raw_inc, dec) else {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: invalid scale bounds ({raw_min}..={raw_max}, step {raw_inc})"
                            );
                            continue;
                        };
                        Some(valid_scale)
                    } else {
                        None
                    };

                    let mut strings = Vec::new();
                    if let Some(arr) = opt_obj.get("strings").and_then(Json::as_array) {
                        for s in arr {
                            if let Some(txt) = s.as_str() {
                                strings.push(translate(txt, translations));
                            }
                        }
                    }

                    let mut vars = Vec::new();
                    if let Some(arr) = opt_obj.get("vars").and_then(Json::as_array) {
                        for v in arr {
                            let Some(vo) = v.as_object() else { continue };
                            vars.push(McmJsonVar {
                                form: json_str(vo.get("form")),
                                aux_var: json_str(vo.get("auxVar")),
                                key: json_f64(vo.get("key"), 0.0).max(0.0) as usize,
                                config_ini: json_str(vo.get("configINI")),
                                ini_path: json_str(vo.get("iniPath")),
                                global: json_str(vo.get("global")),
                                ui_trait: json_str(vo.get("uiTrait")),
                                num_var: json_str(vo.get("numVar")),
                                default: json_f64(vo.get("default"), 0.0),
                            });
                        }
                    }

                    let call = opt_obj.get("call").and_then(Json::as_object).and_then(|c| {
                        let ctype = c.get("type").and_then(Json::as_str)?;
                        let cval = c.get("value").and_then(Json::as_str)?;
                        match ctype.to_ascii_lowercase().as_str() {
                            "udf" => Some(McmJsonCall::Udf(cval.to_owned())),
                            "file" => Some(McmJsonCall::File(cval.to_owned())),
                            _ => None,
                        }
                    });

                    options.push(McmJsonOption {
                        id: opt_id,
                        title,
                        mouse,
                        kind,
                        enabled: opt_enabled,
                        indent,
                        suffix,
                        scale,
                        strings,
                        vars,
                        call,
                    });
                }
            }

            submenus.push(McmJsonSubmenu {
                id: sm_id,
                list_title,
                page_title,
                columns,
                enabled,
                options,
            });
        }
    }

    Ok(McmJsonMod {
        mod_name,
        display_name,
        description,
        save_file,
        requirements,
        submenus,
    })
}

/// Discover and parse all `Data/MCM/*.json` configs under `data_dir`.
pub fn discover_mcm_json_mods(data_dir: &Path) -> Vec<McmJsonMod> {
    let mcm_dir = data_dir.join("MCM");
    let Ok(entries) = std::fs::read_dir(&mcm_dir) else {
        return Vec::new();
    };
    let trans_dir = mcm_dir.join("Translations");
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let Ok(json_text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let trans_path = trans_dir.join(format!("{stem}.ini"));
        let translations = std::fs::read_to_string(&trans_path)
            .map(|t| parse_translation_ini(&t))
            .unwrap_or_default();
        match parse_mcm_json(&json_text, &translations) {
            Ok(m) => out.push(m),
            Err(e) => tracing::warn!("native MCM JSON skipped {}: {e}", path.display()),
        }
    }
    out
}

/// Discover and parse all `Data/MCM/*.json` configs across all active VFS/mod layers
/// (`mod_files::files_in("MCM")` + `mod_files::read_data`), supporting loose `Data/`,
/// Vortex, MO2 profiles, and `--mod-layer` automatically.
pub fn discover_mcm_json_mods_from_vfs() -> Vec<McmJsonMod> {
    let mut files: Vec<String> = crate::mod_files::files_in("MCM")
        .into_iter()
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort_by_key(|f| f.to_ascii_lowercase());
    files.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    let mut out = Vec::new();
    for name in files {
        let rel = format!("MCM/{name}");
        let Some(bytes) = crate::mod_files::read_data(&rel) else {
            continue;
        };
        let Ok(json_text) = String::from_utf8(bytes) else {
            continue;
        };
        let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let trans_rel = format!("MCM/Translations/{stem}.ini");
        let translations = crate::mod_files::read_data(&trans_rel)
            .and_then(|b| String::from_utf8(b).ok())
            .map(|t| parse_translation_ini(&t))
            .unwrap_or_default();
        match parse_mcm_json(&json_text, &translations) {
            Ok(m) => out.push(m),
            Err(e) => tracing::warn!("native MCM JSON skipped {rel}: {e}"),
        }
    }
    out
}

/// NVForever's reported xNVSE version `(6, 4, 9)` matching `GetNVSEVersion`/`Revision`/`Beta`
/// (`crates/fnv-script/src/vm.rs:4014-4018`).
const SUPPORTED_NVSE_VERSION: (u32, u32, u32) = (6, 4, 9);

/// Parse an NVSE version string (`"6"`, `"6.3"`, `"6.49"`, `"6.4.9"`) and verify that
/// NVForever's reported xNVSE `6.4.9` satisfies it [design].
pub fn nvse_version_satisfied(raw: &str) -> bool {
    let trimmed = raw.trim().trim_matches('"').trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return true;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return false;
    }
    let mut nums = [0u32; 3];
    for (i, part) in parts.iter().enumerate() {
        let Ok(n) = part.parse::<u32>() else {
            return false;
        };
        nums[i] = n;
    }
    let req = if parts.len() == 2 && nums[1] >= 10 {
        // Two-part decimal notation such as `6.49` or `6.35` encodes `6.4.9` / `6.3.5`.
        (nums[0], nums[1] / 10, nums[1] % 10)
    } else {
        (nums[0], nums[1], nums[2])
    };
    SUPPORTED_NVSE_VERSION >= req
}

/// Support status of an extender DLL in NVForever [design].
///
/// Separates plugins with an observed/known numeric version from plugins whose presence
/// NVForever implements (`fnv_script::vm::jip::PLUGINS`, `UNOBSERVED_VERSION`) without an
/// observed version number. Versioned requirements (`version: Some(_)`) are rejected for
/// `PresentUnversioned` plugins rather than spoofing an unbounded version.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PluginSupport {
    Versioned(f64),
    PresentUnversioned,
}

/// Resolve a DLL requirement filename (with or without path or `.dll` suffix) against
/// NVForever's actual implemented extender plugins (`nvse_plugins::DLLS` and
/// `fnv_script::vm::jip::PLUGINS`). Unknown or unsupported DLLs return `None` [design].
pub fn supported_dll(g: &Game<'_>, raw_name: &str) -> Option<PluginSupport> {
    let norm = raw_name.trim().replace('\\', "/");
    let file = norm.rsplit('/').next().unwrap_or(&norm);
    let stem = file
        .strip_suffix(".dll")
        .or_else(|| file.strip_suffix(".DLL"))
        .unwrap_or(file)
        .to_ascii_lowercase();
    match stem.as_str() {
        "jip_nvse" => Some(PluginSupport::Versioned(57.30)),
        "johnnyguitar" | "johnnyguitarnvse" => Some(PluginSupport::Versioned(528.0)),
        "showoffnvse" | "showoff_nvse" => Some(PluginSupport::Versioned(184.0)),
        "knvse" => Some(PluginSupport::Versioned(37.0)),
        "mcm" => crate::mcm_shim::effective_mcm_mod_index(g)
            .map(|_| PluginSupport::Versioned(crate::mcm_shim::MCM_VERSION_VALUE)),
        "nvse_1_4" | "nvse_steam_loader" => Some(PluginSupport::Versioned(6.49)),
        "nvse_stewie_tweaks" | "stewie_tweaks" => Some(PluginSupport::Versioned(975.0)),
        "ui_organizer" | "uio" => Some(PluginSupport::PresentUnversioned),
        "supnvse" | "sup_nvse" => Some(PluginSupport::PresentUnversioned),
        "climatecontrol" => Some(PluginSupport::PresentUnversioned),
        "anhnvse" => Some(PluginSupport::PresentUnversioned),
        "improvedconsole" => Some(PluginSupport::Versioned(3.0)),
        "nvse_engine_optimizations" => Some(PluginSupport::Versioned(100.0)),
        "highreslocalmaps" => Some(PluginSupport::Versioned(12.0)),
        "ttw_nvse" => Some(PluginSupport::Versioned(1.0)),
        _ => None,
    }
}

/// Check whether a JSON mod's `requirements[]` are satisfied against the active `Game`
/// load order, VFS/disk files, and NVForever's actual supported DLL/xNVSE capabilities [design].
pub fn requirements_met(
    g: &Game<'_>,
    data_dir: Option<&Path>,
    reqs: &[McmJsonRequirement],
) -> bool {
    for req in reqs {
        match req {
            McmJsonRequirement::Plugin(p) => {
                if !g.data.load_order.iter().any(|l| l.eq_ignore_ascii_case(p)) {
                    return false;
                }
            }
            McmJsonRequirement::File(rel) => {
                let clean = rel.replace('\\', "/");
                let on_disk = data_dir.is_some_and(|dir| dir.join(&clean).exists());
                if !on_disk && !crate::mod_files::exists(&clean) {
                    return false;
                }
            }
            McmJsonRequirement::Dll { file, min_version } => {
                let Some(support) = supported_dll(g, file) else {
                    return false;
                };
                if let Some(req_ver) = min_version {
                    let PluginSupport::Versioned(have) = support else {
                        return false;
                    };
                    let Ok(need) = req_ver.trim().trim_start_matches(['v', 'V']).parse::<f64>() else {
                        return false;
                    };
                    if !need.is_finite() || have < need {
                        return false;
                    }
                }
            }
            McmJsonRequirement::Nvse(ver) => {
                if !nvse_version_satisfied(ver) {
                    return false;
                }
            }
        }
    }
    true
}

fn resolve_form(g: &Game<'_>, spec: &str) -> Option<FormId> {
    let s = spec.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(id) = g.world.forms.by_edid(s) {
        return Some(id);
    }
    if let Some((plugin, hex)) = s.split_once(':') {
        let idx = g.data.load_order.iter().position(|p| p.eq_ignore_ascii_case(plugin.trim()))? as u32;
        let local = u32::from_str_radix(hex.trim().trim_start_matches("0x"), 16).ok()?;
        return Some(FormId((idx << 24) | (local & 0x00FF_FFFF)));
    }
    u32::from_str_radix(s.trim_start_matches("0x"), 16).ok().map(FormId)
}

fn ini_target_path(config_dir: &Path, save_file: Option<&str>, var: &McmJsonVar) -> Option<PathBuf> {
    if let Some(p) = &var.ini_path {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return Some(config_dir.join(trimmed.replace('\\', "/")));
        }
    }
    let sf = save_file?.trim();
    if sf.is_empty() {
        return None;
    }
    Some(config_dir.join(sf.replace('\\', "/")))
}

/// Parse all numeric `[Section]\nKey=Value` entries from an INI string into a
/// lowercased `(section, key) -> f64` map [design].
pub fn parse_ini_f64_map(text: &str) -> BTreeMap<(String, String), f64> {
    let mut map = BTreeMap::new();
    let mut section = String::new();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
        } else if !section.is_empty() && !line.starts_with([';', '#']) {
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.split([';', '#']).next().unwrap_or("").trim();
                if !key.is_empty() {
                    if let Ok(n) = val.parse::<f64>() {
                        if n.is_finite() {
                            map.insert((section.clone(), key), n);
                        }
                    }
                }
            }
        }
    }
    map
}

/// In-memory cache of parsed INI files so active UI frames never reopen INI files from disk
/// on every draw pass; invalidated on session/runtime reset and updated on writes [design].
#[derive(Clone, Debug, Default)]
pub struct IniCache {
    files: BTreeMap<PathBuf, BTreeMap<(String, String), f64>>,
    loads: usize,
}

impl IniCache {
    /// Drop all cached INI contents (e.g. on closing the Mods page or replacing `Runtime`).
    pub fn clear(&mut self) {
        self.files.clear();
    }

    /// Number of times this cache has read an INI file from disk (useful for regression tests).
    pub fn load_count(&self) -> usize {
        self.loads
    }

    /// Read a cached numeric `[Section]\nKey=Value` entry, loading the file from disk at most once.
    pub fn read_f64(&mut self, path: &Path, section_key: &str) -> Option<f64> {
        let (section, key) = section_key.split_once(':')?;
        let lookup = (section.trim().to_ascii_lowercase(), key.trim().to_ascii_lowercase());
        if !self.files.contains_key(path) {
            self.loads += 1;
            let parsed = std::fs::read_to_string(path)
                .map(|t| parse_ini_f64_map(&t))
                .unwrap_or_default();
            self.files.insert(path.to_path_buf(), parsed);
        }
        self.files.get(path).and_then(|m| m.get(&lookup).copied())
    }

    /// Update the cached value in memory after a write to `path`, ONLY when `path` is already
    /// cached. Leaving an uncached file absent ensures its first [`Self::read_f64`] loads the
    /// complete INI file from disk rather than masking untouched sibling keys [design].
    pub fn record_write(&mut self, path: &Path, section_key: &str, value: f64) {
        let Some((section, key)) = section_key.split_once(':') else {
            return;
        };
        if !value.is_finite() {
            return;
        }
        let lookup = (section.trim().to_ascii_lowercase(), key.trim().to_ascii_lowercase());
        if let Some(entries) = self.files.get_mut(path) {
            entries.insert(lookup, value);
        }
    }
}

/// Read a numeric setting from a standard `[Section]\nKey=Value` INI file.
pub fn read_ini_f64(path: &Path, section_key: &str) -> Option<f64> {
    let (section, key) = section_key.split_once(':')?;
    let text = std::fs::read_to_string(path).ok()?;
    let map = parse_ini_f64_map(&text);
    map.get(&(section.trim().to_ascii_lowercase(), key.trim().to_ascii_lowercase()))
        .copied()
}

/// Write or update a numeric setting in a standard `[Section]\nKey=Value` INI file.
pub fn write_ini_f64(path: &Path, section_key: &str, value: f64, decimals: u8) -> std::io::Result<()> {
    let Some((section, key)) = section_key.split_once(':') else {
        return Ok(());
    };
    let section = section.trim();
    let key = key.trim();
    let formatted = if decimals == 0 && (value - value.round()).abs() < 1e-6 {
        format!("{}", value.round() as i64)
    } else {
        format!("{:.*}", decimals as usize, value)
    };
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = existing.lines().map(str::to_owned).collect();
    let mut in_section = false;
    let mut found_section = false;
    let mut section_end = lines.len();
    let mut replaced = false;

    for (i, raw) in lines.iter_mut().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_section {
                section_end = i;
                in_section = false;
            }
            let name = &trimmed[1..trimmed.len() - 1];
            if name.eq_ignore_ascii_case(section) {
                in_section = true;
                found_section = true;
                section_end = i + 1;
            }
        } else if in_section && !trimmed.is_empty() && !trimmed.starts_with([';', '#']) {
            section_end = i + 1;
            if let Some((k, _)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    *raw = format!("{key}={formatted}");
                    replaced = true;
                    break;
                }
            }
        }
    }

    if !replaced {
        if found_section {
            lines.insert(section_end, format!("{key}={formatted}"));
        } else {
            if !lines.is_empty() && !lines.last().is_some_and(String::is_empty) {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.push(format!("{key}={formatted}"));
        }
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(path, out)
}

/// Read the current value of an MCM Extender JSON option from its primary variable binding.
pub fn read_option_value(
    g: &Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    config_dir: Option<&Path>,
) -> f64 {
    let mut one_shot = IniCache::default();
    read_option_value_cached(g, save_file, opt, config_dir, &mut one_shot)
}

/// Read the current value of an MCM Extender JSON option using a persistent [`IniCache`]
/// so repeated UI queries do not reopen INI files from disk [design].
pub fn read_option_value_cached(
    g: &Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> f64 {
    let Some(var) = opt.vars.first() else {
        return 0.0;
    };
    if let (Some(form_s), Some(aux_name)) = (&var.form, &var.aux_var) {
        if let Some(fid) = resolve_form(g, form_s) {
            let key = aux_name.to_ascii_lowercase();
            if let Some(elems) = g.ext.jip.aux.get(&fid.0).and_then(|m| m.get(&key)) {
                if let Some(XVal::Num(n)) = elems.get(var.key) {
                    return *n;
                }
            }
        }
    }
    if let Some(glob_s) = &var.global {
        if let Some(fid) = resolve_form(g, glob_s) {
            if let Ok(v) = g.world.global(fid) {
                return f64::from(v);
            }
        }
    }
    if let (Some(dir), Some(ini_key)) = (config_dir, &var.config_ini) {
        if let Some(path) = ini_target_path(dir, save_file, var) {
            if let Some(v) = cache.read_f64(&path, ini_key) {
                return v;
            }
        }
    }
    if var.aux_var.is_none() && var.config_ini.is_none() {
        if let Some(trait_path) = &var.ui_trait {
            if let Some(v) = g.ui_tree.get_float(trait_path) {
                return v;
            }
        }
    }
    var.default
}

/// Invoke an MCM Extender JSON option's post-change `call` callback (`udf` or `file`)
/// so mods live-apply changes without reloading [design].
/// Returns `true` if the callback resolved and executed without error.
pub fn invoke_option_call(g: &mut Game<'_>, call: &McmJsonCall) -> bool {
    let target_id = match call {
        McmJsonCall::File(rel) => g.compile_file(rel, false),
        McmJsonCall::Udf(spec) => resolve_form(g, spec)
            .or_else(|| g.data.by_edid(spec.trim()))
            .map(|f| f.0),
    };
    let Some(id) = target_id else {
        tracing::warn!("native MCM JSON call unresolved: {call:?}");
        return false;
    };
    match g.run_function(
        &XVal::Ref(id),
        None,
        Vec::new(),
        None,
        crate::game::RunCtx::default(),
    ) {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!("native MCM JSON call {call:?} failed: {e}");
            false
        }
    }
}

/// Write a new value to every binding in `opt.vars` (INI, AuxVar, Global, uiTrait),
/// then invoke `opt.call` if configured.
pub fn write_option_value(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    value: f64,
    config_dir: Option<&Path>,
) {
    let mut scratch = IniCache::default();
    write_option_value_cached(g, save_file, opt, value, config_dir, &mut scratch);
}

/// Write a new value to every binding in `opt.vars` and keep `cache` synchronized [design].
pub fn write_option_value_cached(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    value: f64,
    config_dir: Option<&Path>,
    cache: &mut IniCache,
) {
    let decimals = opt.scale.as_ref().map_or(0, |s| s.decimals);
    for var in &opt.vars {
        if let (Some(form_s), Some(aux_name)) = (&var.form, &var.aux_var) {
            if let Some(fid) = resolve_form(g, form_s) {
                let key = aux_name.to_ascii_lowercase();
                let elems = g.ext.jip.aux.entry(fid.0).or_default().entry(key).or_default();
                if elems.len() <= var.key {
                    elems.resize(var.key + 1, XVal::Num(0.0));
                }
                elems[var.key] = XVal::Num(value);
            }
        }
        if let Some(glob_s) = &var.global {
            if let Some(fid) = resolve_form(g, glob_s) {
                let _ = g.world.set_global(fid, value as f32);
            }
        }
        if let Some(trait_path) = &var.ui_trait {
            g.ui_tree.set(trait_path, UiValue::Num(value));
        }
        if let (Some(dir), Some(ini_key)) = (config_dir, &var.config_ini) {
            if let Some(path) = ini_target_path(dir, save_file, var) {
                if let Err(e) = write_ini_f64(&path, ini_key, value, decimals) {
                    tracing::warn!("native MCM JSON failed writing {}: {e}", path.display());
                } else {
                    cache.record_write(&path, ini_key, value);
                }
            }
        }
    }
    g.ui_tree.update_values();
    if let Some(call) = &opt.call {
        invoke_option_call(g, call);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_JSON: &str = r#"{
        "modName": "EFOV",
        "displayName": "$modDisplayName",
        "description": "$modDescription",
        "saveFile": "EFOV_Config.ini",
        "requirements": [
            { "type": "dll", "file": "jip_nvse" },
            { "type": "file", "file": "NVSE/plugins/scripts/ln_EFOV.txt" }
        ],
        "submenus": {
            "1": {
                "listTitle": "$FOV",
                "pageTitle": "$modDisplayName",
                "columns": 1,
                "enable": 1,
                "options": {
                    "1": { "title": "$FOV", "type": 0, "enable": 1 },
                    "2": {
                        "title": "$1stPersonFOV",
                        "type": 2,
                        "enable": 1,
                        "mouse": "$1stPersonFOVMouse",
                        "vars": [ { "form": "00000014", "auxVar": "*_EFOV_FOVP1", "key": 0, "configINI": "FOV:1stPerson", "default": 75 } ],
                        "scale": { "valueDecimal": 0, "valueIncrement": 1, "valueMin": 10, "valueMax": 160 },
                        "call": { "type": "file", "value": "EFOV/EFOV_Update.txt" }
                    }
                }
            }
        }
    }"#;

    const SAMPLE_INI: &str = "[Translations]\n$modDisplayName=Enhanced FOV\n$modDescription=AIO FOV mod.\n$FOV=FOV\n$1stPersonFOV=1st Person\n$1stPersonFOVMouse=FOV in 1st person.\n";

    #[test]
    fn parses_mcm_extender_json_with_translations_and_ini_roundtrip() {
        let tr = parse_translation_ini(SAMPLE_INI);
        let parsed = parse_mcm_json(SAMPLE_JSON, &tr).expect("parse ok");
        assert_eq!(parsed.mod_name, "EFOV");
        assert_eq!(parsed.display_name, "Enhanced FOV");
        assert_eq!(parsed.save_file.as_deref(), Some("EFOV_Config.ini"));
        assert_eq!(parsed.requirements.len(), 2);
        assert_eq!(parsed.submenus.len(), 1);
        let opt = &parsed.submenus[0].options[1];
        assert_eq!(opt.title, "1st Person");
        assert_eq!(opt.mouse, "FOV in 1st person.");
        assert_eq!(opt.kind, McmOptionType::ScaleInt);
        assert_eq!(opt.scale.as_ref().unwrap().max, 160.0);
        assert_eq!(opt.call, Some(McmJsonCall::File("EFOV/EFOV_Update.txt".into())));

        let tmp = std::env::temp_dir().join(format!("nvf-mcm-json-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let ini_path = tmp.join("EFOV_Config.ini");
        write_ini_f64(&ini_path, "FOV:1stPerson", 90.0, 0).unwrap();
        assert_eq!(read_ini_f64(&ini_path, "FOV:1stPerson"), Some(90.0));
        write_ini_f64(&ini_path, "FOV:1stPerson", 105.0, 0).unwrap();
        assert_eq!(read_ini_f64(&ini_path, "FOV:1stPerson"), Some(105.0));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_invalid_scale_bounds_and_non_positive_steps() {
        let bad_json = r#"{
            "modName": "BadScales",
            "displayName": "Bad Scales",
            "submenus": {
                "1": {
                    "listTitle": "Test",
                    "options": {
                        "1": { "title": "Reversed", "type": 2, "scale": { "valueMin": 100, "valueMax": 10, "valueIncrement": 1 } },
                        "2": { "title": "NaNMin", "type": 2, "scale": { "valueMin": "NaN", "valueMax": 10, "valueIncrement": 1 } },
                        "3": { "title": "InfMax", "type": 2, "scale": { "valueMin": 0, "valueMax": "Infinity", "valueIncrement": 1 } },
                        "4": { "title": "ZeroStep", "type": 2, "scale": { "valueMin": 0, "valueMax": 10, "valueIncrement": 0 } },
                        "5": { "title": "NegStep", "type": 2, "scale": { "valueMin": 0, "valueMax": 10, "valueIncrement": -2 } },
                        "6": { "title": "Valid", "type": 2, "scale": { "valueMin": 5, "valueMax": 50, "valueIncrement": 2.5, "valueDecimal": 1 } }
                    }
                }
            }
        }"#;
        let parsed = parse_mcm_json(bad_json, &BTreeMap::new()).expect("mod parses while skipping bad options");
        let opts = &parsed.submenus[0].options;
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].title, "Valid");
        let sc = opts[0].scale.as_ref().unwrap();
        assert!(sc.is_valid());
        assert_eq!((sc.min, sc.max, sc.increment, sc.decimals), (5.0, 50.0, 2.5, 1));
        assert!(McmJsonScale::validated(10.0, 5.0, 1.0, 0).is_none());
        assert!(McmJsonScale::validated(f64::NAN, 10.0, 1.0, 0).is_none());
        assert!(McmJsonScale::validated(0.0, f64::INFINITY, 1.0, 0).is_none());
        assert!(McmJsonScale::validated(0.0, 10.0, 0.0, 0).is_none());
        assert!(McmJsonScale::validated(0.0, 10.0, -1.0, 0).is_none());
    }

    #[test]
    fn nvse_version_check_enforces_reported_6_4_9_ceiling() {
        assert!(nvse_version_satisfied(""));
        assert!(nvse_version_satisfied("6"));
        assert!(nvse_version_satisfied("6.3"));
        assert!(nvse_version_satisfied("6.3.5"));
        assert!(nvse_version_satisfied("6.49"));
        assert!(nvse_version_satisfied("6.4.9"));
        assert!(!nvse_version_satisfied("6.4.10"));
        assert!(!nvse_version_satisfied("6.5"));
        assert!(!nvse_version_satisfied("6.5.0"));
        assert!(!nvse_version_satisfied("7.0"));
        assert!(!nvse_version_satisfied("not-a-version"));
    }

    #[test]
    fn ini_cache_loads_once_and_updates_on_write() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-ini-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let ini_path = tmp.join("Cached.ini");
        write_ini_f64(&ini_path, "Main:Rate", 12.5, 1).unwrap();

        let mut cache = IniCache::default();
        assert_eq!(cache.read_f64(&ini_path, "Main:Rate"), Some(12.5));
        assert_eq!(cache.read_f64(&ini_path, "Main:Rate"), Some(12.5));
        assert_eq!(cache.load_count(), 1);

        cache.record_write(&ini_path, "Main:Rate", 42.0);
        assert_eq!(cache.read_f64(&ini_path, "Main:Rate"), Some(42.0));
        assert_eq!(cache.load_count(), 1);

        cache.clear();
        assert_eq!(cache.read_f64(&ini_path, "Main:Rate"), Some(12.5));
        assert_eq!(cache.load_count(), 2);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ini_cache_write_before_read_preserves_untouched_sibling_keys() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-ini-sibling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let ini_path = tmp.join("Sibling.ini");
        std::fs::write(&ini_path, "[Main]\nFirst=10\nSecond=25\n").unwrap();

        let mut cache = IniCache::default();
        // Write First before any cached read: cache must NOT fabricate a partial map for Sibling.ini.
        write_ini_f64(&ini_path, "Main:First", 99.0, 0).unwrap();
        cache.record_write(&ini_path, "Main:First", 99.0);
        assert_eq!(cache.load_count(), 0);

        // First read loads the complete file from disk: both untouched Second and updated First read cleanly.
        assert_eq!(cache.read_f64(&ini_path, "Main:Second"), Some(25.0));
        assert_eq!(cache.read_f64(&ini_path, "Main:First"), Some(99.0));
        assert_eq!(cache.load_count(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
