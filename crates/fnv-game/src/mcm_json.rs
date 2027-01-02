//! Opt-in Native MCM Extender (`Data/MCM/*.json` + `Data/MCM/Translations/*.ini`) host [design].
//!
//! No extender DLL or implementation source was consulted (`docs/spec-notes/mcm.md` §7.2):
//! - `$token` translation files under `MCM/Translations/<mod>.ini` are cited in
//!   `docs/spec-notes/mcm.md` §2.5.
//! - External JSON schema fields (`modName`, `displayName`, `description`, `saveFile`,
//!   `requirements`, `submenus`, `options`, `scale`, `strings`, `vars`, `call`) and
//!   `Data/MCM/*.json` discovery are `[hypothesis]` pending a cited public schema spec
//!   (observer check 8809-mcm-extender-json-schema).
//! - Scale validation, fail-closed relative-path confinement for `saveFile`, `iniPath`,
//!   and `requirements[].file` (via `mod_files::on_disk`), conservative `dll`/`nvse`
//!   capability checking, `IniCache`, and live `configINI`/`auxVar`/`global`/`uiTrait`
//!   binding are NVForever engineering choices [design: `docs/spec-notes/mcm.md` §7.2].

use crate::mcm_driver::{decode_mcm_rgb, encode_mcm_rgb, McmOptionType};
use crate::Game;
use fnv_script::unit::VarType;
use fnv_script::vm::{Value as ScriptValue, XVal};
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

    /// Normalize a finite numeric value to this scale's `[min, max]`, increment step, and
    /// decimal precision (shared between modal edits and submenu defaults) [design].
    pub fn normalize_value(&self, raw: f64) -> Option<f64> {
        if !self.is_valid() || !raw.is_finite() {
            return None;
        }
        let clamped = raw.clamp(self.min, self.max);
        let snapped = self.min + ((clamped - self.min) / self.increment).round() * self.increment;
        let dec = self.decimals.min(4);
        let factor = 10_f64.powi(i32::from(dec));
        let rounded = (snapped * factor).round() / factor;
        Some(rounded.clamp(self.min, self.max))
    }
}

impl Default for McmJsonScale {
    fn default() -> Self {
        Self { min: 0.0, max: 100.0, increment: 1.0, decimals: 0 }
    }
}

/// Maximum allowed `vars[].key` AuxVar array index accepted from untrusted JSON [design].
/// Rejecting larger or non-integer values prevents unbounded `Vec::resize` allocations and
/// `usize::MAX + 1` overflow panics when writing AuxVar arrays.
pub const MAX_VAR_KEY_INDEX: usize = 256;

/// A variable binding inside `options.<id>.vars[]` [hypothesis].
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonVar {
    /// Target form EditorID or hex FormID (used with `auxVar` / `numVar`).
    pub form: Option<String>,
    /// JIP Auxiliary Variable name (e.g. `*_DemoMenu_Val1`).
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
    /// True when the JSON entry explicitly provided a finite `"default"` value.
    pub has_default: bool,
}

/// Optional change callback (`call`) invoked after a setting is modified [hypothesis].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McmJsonCall {
    Udf(String),
    File(String),
}

/// Optional image diagram/icon attached to a `Data/MCM/*.json` option (`image`) [hypothesis].
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonImage {
    pub filename: String,
    pub width: f32,
    pub height: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

/// One option inside a submenu of a `Data/MCM/*.json` file [hypothesis].
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonOption {
    pub id: u32,
    pub title: String,
    pub mouse: String,
    pub kind: McmOptionType,
    /// True when `enable == 1` (interactive). False for `enable == 0` or `enable == 2` (greyed).
    pub enabled: bool,
    /// True when `enable == 2` (shown greyed-out and non-interactive) [design].
    pub visible_disabled: bool,
    pub indent: u8,
    pub suffix: String,
    pub scale: Option<McmJsonScale>,
    /// Multi-channel scale definitions (`type == 8` / `scales` array or `scale1..3`) [hypothesis].
    pub scales: Vec<McmJsonScale>,
    pub strings: Vec<String>,
    /// Static display value (`"string": "..."`) used by info-only `type == 7` rows [hypothesis].
    pub static_string: Option<String>,
    /// Optional diagram/icon image attached to this option (`"image": { "filename", ... }`) [hypothesis].
    pub image: Option<McmJsonImage>,
    pub vars: Vec<McmJsonVar>,
    pub call: Option<McmJsonCall>,
}

impl McmJsonOption {
    /// Explicit finite numeric default declared on the option's primary variable binding, if any.
    pub fn explicit_default(&self) -> Option<f64> {
        self.vars
            .first()
            .filter(|v| v.has_default && v.default.is_finite())
            .map(|v| v.default)
    }

    /// Number of channels for multi-scale (`type == 8`, `1..=3`) or color (`type == 9`, `3`) options.
    pub fn channel_count(&self) -> usize {
        match self.kind {
            McmOptionType::Color => 3,
            McmOptionType::MultiScale => self.scales.len().max(self.vars.len()).clamp(1, 3),
            _ => 1,
        }
    }

    /// Validate and normalize a numeric value for channel `idx` according to this option's
    /// type and scale rules [design].
    pub fn normalize_channel_value(&self, idx: usize, raw: f64) -> Option<f64> {
        if !raw.is_finite() {
            return None;
        }
        match self.kind {
            McmOptionType::Color => Some(raw.clamp(0.0, 255.0).round()),
            McmOptionType::ScaleInt | McmOptionType::ScaleFloat | McmOptionType::MultiScale => {
                self.scale_for_channel(idx).normalize_value(raw)
            }
            McmOptionType::Toggle | McmOptionType::Checkbox => {
                Some(if raw != 0.0 { 1.0 } else { 0.0 })
            }
            McmOptionType::ChoiceList | McmOptionType::Text => {
                if self.strings.is_empty() {
                    Some(raw)
                } else {
                    Some(raw.clamp(0.0, (self.strings.len() - 1) as f64).round())
                }
            }
            McmOptionType::Keybind => Some(raw.clamp(0.0, 265.0).round()),
            McmOptionType::Action | McmOptionType::Header | McmOptionType::Spacer => Some(raw),
        }
    }

    /// Explicit normalized per-channel defaults for multi-channel options (`MultiScale` /
    /// `Color`), leaving channels without an explicit `"default"` as `None` so partial
    /// defaults never overwrite undeclared channels [design].
    pub fn explicit_channel_defaults(&self) -> Option<[Option<f64>; 3]> {
        match self.kind {
            McmOptionType::Color => {
                if self.vars.len() == 3 {
                    let mut out = [None; 3];
                    for (i, slot) in out.iter_mut().enumerate() {
                        let v = &self.vars[i];
                        if v.has_default && v.default.is_finite() {
                            *slot = Some(v.default.clamp(0.0, 255.0).round());
                        }
                    }
                    out.iter().any(Option::is_some).then_some(out)
                } else if self.vars.len() == 1 {
                    let raw = self.explicit_default()?;
                    if let Some((r, g, b)) = decode_mcm_rgb(raw) {
                        Some([Some(f64::from(r)), Some(f64::from(g)), Some(f64::from(b))])
                    } else if raw == 0.0 {
                        Some([Some(0.0), Some(0.0), Some(0.0)])
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            McmOptionType::MultiScale => {
                let count = self.channel_count();
                let mut out = [None; 3];
                for (i, slot) in out.iter_mut().enumerate().take(count) {
                    if let Some(v) = self.vars.get(i) {
                        if v.has_default && v.default.is_finite() {
                            *slot = self.normalize_channel_value(i, v.default);
                        }
                    }
                }
                out.iter().any(Option::is_some).then_some(out)
            }
            _ => self
                .explicit_default()
                .and_then(|d| self.normalize_channel_value(0, d))
                .map(|d| [Some(d), None, None]),
        }
    }

    /// Resolved scale metadata for channel `idx` (`0..3`) [design].
    pub fn scale_for_channel(&self, idx: usize) -> McmJsonScale {
        if self.kind == McmOptionType::Color {
            return McmJsonScale { min: 0.0, max: 255.0, increment: 1.0, decimals: 0 };
        }
        self.scales
            .get(idx)
            .or_else(|| self.scales.first())
            .or(self.scale.as_ref())
            .cloned()
            .unwrap_or_default()
    }
}

/// One submenu (`submenus.<id>`) in a `Data/MCM/*.json` file [hypothesis].
#[derive(Clone, Debug, PartialEq)]
pub struct McmJsonSubmenu {
    pub id: u32,
    pub list_title: String,
    pub page_title: String,
    pub columns: u8,
    pub enabled: bool,
    /// True when `"active"` is truthy (initial submenu hint) [hypothesis].
    pub active: bool,
    pub options: Vec<McmJsonOption>,
}

/// Parsed `Data/MCM/<mod>.json` mod configuration [hypothesis].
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

// Only an omitted version permits a presence-only requirement [design].
fn json_version_str(v: Option<&Json>) -> Result<Option<String>, String> {
    match v {
        None => Ok(None),
        Some(Json::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
        Some(Json::Number(n)) => Ok(Some(n.to_string())),
        _ => Err("invalid requirement version".into()),
    }
}

fn json_str(v: Option<&Json>) -> Option<String> {
    v.and_then(Json::as_str).map(str::to_owned)
}

fn parse_scale_object(sc_val: &Json, mod_name: &str, opt_id: u32, title: &str) -> Option<McmJsonScale> {
    let Some(sc) = sc_val.as_object() else {
        tracing::warn!(
            "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: non-object scale"
        );
        return None;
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
        return None;
    };
    let Some(valid_scale) = McmJsonScale::validated(raw_min, raw_max, raw_inc, dec) else {
        tracing::warn!(
            "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: invalid scale bounds ({raw_min}..={raw_max}, step {raw_inc})"
        );
        return None;
    };
    Some(valid_scale)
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
                    let file = json_str(r.get("file")).or_else(|| json_str(r.get("name")))
                        .ok_or("missing DLL requirement name")?;
                    let min_version = json_version_str(r.get("version"))?;
                    requirements.push(McmJsonRequirement::Dll { file, min_version });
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
                    let v = json_version_str(r.get("version"))?.unwrap_or_default();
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
            let active = json_f64(sm_obj.get("active"), 0.0) != 0.0;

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
                    let raw_enable = json_f64(opt_obj.get("enable"), 1.0).round() as i32;
                    let opt_enabled = raw_enable == 1;
                    let visible_disabled = raw_enable == 2;
                    let indent = json_f64(opt_obj.get("indent"), 0.0).clamp(0.0, 10.0) as u8;
                    let suffix = json_str(opt_obj.get("suffix"))
                        .map(|s| translate(&s, translations))
                        .unwrap_or_default();

                    let scale = if let Some(sc_val) = opt_obj.get("scale") {
                        let Some(valid_scale) = parse_scale_object(sc_val, &mod_name, opt_id, &title) else {
                            continue;
                        };
                        Some(valid_scale)
                    } else {
                        None
                    };

                    let mut scales = Vec::new();
                    let mut invalid_multi_scale = false;
                    let mut has_numbered_scale = false;
                    for key_name in opt_obj.keys() {
                        if let Some(rest) = key_name.strip_prefix("scale") {
                            if !rest.is_empty() && rest != "s" && rest.bytes().all(|b| b.is_ascii_digit()) {
                                has_numbered_scale = true;
                                if !matches!(rest, "1" | "2" | "3") {
                                    tracing::warn!(
                                        "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: unsupported scale slot {key_name}"
                                    );
                                    invalid_multi_scale = true;
                                    break;
                                }
                            }
                        }
                    }
                    if invalid_multi_scale {
                        continue;
                    }
                    if let Some(arr_val) = opt_obj.get("scales") {
                        if has_numbered_scale {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: ambiguous scales array mixed with numbered scale1..3"
                            );
                            continue;
                        }
                        let Some(arr) = arr_val.as_array() else {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: non-array scales"
                            );
                            continue;
                        };
                        if arr.is_empty() || arr.len() > 3 {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: unsupported scales length {} (expected 1..=3)",
                                arr.len()
                            );
                            continue;
                        }
                        for item in arr {
                            if let Some(sc) = parse_scale_object(item, &mod_name, opt_id, &title) {
                                scales.push(sc);
                            } else {
                                invalid_multi_scale = true;
                                break;
                            }
                        }
                    } else if has_numbered_scale {
                        let mut slots: [Option<McmJsonScale>; 3] = [None, None, None];
                        for (idx, key_name) in ["scale1", "scale2", "scale3"].into_iter().enumerate() {
                            if let Some(sc_val) = opt_obj.get(key_name) {
                                if let Some(sc) = parse_scale_object(sc_val, &mod_name, opt_id, &title) {
                                    slots[idx] = Some(sc);
                                } else {
                                    invalid_multi_scale = true;
                                    break;
                                }
                            }
                        }
                        if !invalid_multi_scale {
                            if (slots[2].is_some() && (slots[0].is_none() || slots[1].is_none()))
                                || (slots[1].is_some() && slots[0].is_none())
                            {
                                tracing::warn!(
                                    "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: sparse numbered scale1..3 slots"
                                );
                                invalid_multi_scale = true;
                            } else {
                                for s in slots.into_iter().flatten() {
                                    scales.push(s);
                                }
                            }
                        }
                    }
                    if invalid_multi_scale {
                        continue;
                    }
                    if scales.is_empty() && kind == McmOptionType::MultiScale {
                        if let Some(sc) = &scale {
                            scales.push(sc.clone());
                        }
                    }

                    let mut strings = Vec::new();
                    if let Some(arr) = opt_obj.get("strings").and_then(Json::as_array) {
                        for s in arr {
                            if let Some(txt) = s.as_str() {
                                strings.push(translate(txt, translations));
                            }
                        }
                    }
                    let static_string = json_str(opt_obj.get("string"))
                        .map(|s| translate(&s, translations))
                        .filter(|s| !s.is_empty());
                    let image = opt_obj.get("image").and_then(|img_val| {
                        if let Some(s) = img_val.as_str() {
                            let f = s.trim();
                            (!f.is_empty()).then(|| McmJsonImage {
                                filename: f.to_owned(),
                                width: 0.0,
                                height: 0.0,
                                offset_x: 0.0,
                                offset_y: 0.0,
                            })
                        } else if let Some(io) = img_val.as_object() {
                            let filename = json_str(io.get("filename"))
                                .or_else(|| json_str(io.get("path")))
                                .filter(|s| !s.trim().is_empty())?;
                            Some(McmJsonImage {
                                filename,
                                width: json_f64(io.get("width"), 0.0).max(0.0) as f32,
                                height: json_f64(io.get("height"), 0.0).max(0.0) as f32,
                                offset_x: json_f64(io.get("offsetX"), 0.0) as f32,
                                offset_y: json_f64(io.get("offsetY"), 0.0) as f32,
                            })
                        } else {
                            None
                        }
                    });

                    let mut vars = Vec::new();
                    let mut invalid_var_key = false;
                    if let Some(vars_val) = opt_obj.get("vars") {
                        let Some(arr) = vars_val.as_array() else {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: non-array vars"
                            );
                            continue;
                        };
                        for v in arr {
                            let Some(vo) = v.as_object() else {
                                tracing::warn!(
                                    "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: non-object entry in vars"
                                );
                                invalid_var_key = true;
                                break;
                            };
                            let raw_key = json_f64_raw(vo.get("key"), 0.0);
                            if !raw_key.is_finite()
                                || raw_key < 0.0
                                || raw_key.fract() != 0.0
                                || raw_key > MAX_VAR_KEY_INDEX as f64
                            {
                                tracing::warn!(
                                    "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: invalid vars[].key ({raw_key})"
                                );
                                invalid_var_key = true;
                                break;
                            }
                            let form = json_str(vo.get("form")).filter(|s| !s.trim().is_empty());
                            let aux_var = json_str(vo.get("auxVar")).filter(|s| !s.trim().is_empty());
                            let config_ini = json_str(vo.get("configINI")).filter(|s| !s.trim().is_empty());
                            let ini_path = json_str(vo.get("iniPath")).filter(|s| !s.trim().is_empty());
                            let global = json_str(vo.get("global")).filter(|s| !s.trim().is_empty());
                            let ui_trait = json_str(vo.get("uiTrait")).filter(|s| !s.trim().is_empty());
                            let num_var = json_str(vo.get("numVar")).filter(|s| !s.trim().is_empty());
                            if (aux_var.is_some() || num_var.is_some()) && form.is_none() {
                                tracing::warn!(
                                    "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: auxVar/numVar missing required form"
                                );
                                invalid_var_key = true;
                                break;
                            }
                            if aux_var.is_none()
                                && config_ini.is_none()
                                && global.is_none()
                                && ui_trait.is_none()
                                && num_var.is_none()
                            {
                                tracing::warn!(
                                    "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: empty vars[] entry with no binding destination"
                                );
                                invalid_var_key = true;
                                break;
                            }
                            vars.push(McmJsonVar {
                                form,
                                aux_var,
                                key: raw_key as usize,
                                config_ini,
                                ini_path,
                                global,
                                ui_trait,
                                num_var,
                                default: json_f64(vo.get("default"), 0.0),
                                has_default: vo
                                    .get("default")
                                    .is_some_and(|v| json_f64_raw(Some(v), f64::NAN).is_finite()),
                            });
                        }
                    }
                    if invalid_var_key {
                        continue;
                    }

                    // Validate multi-channel binding cardinalities so reads/writes stay 1-to-1 [design].
                    if kind == McmOptionType::MultiScale {
                        let bad_vars = vars.len() > 3
                            || (!vars.is_empty()
                                && !scales.is_empty()
                                && scales.len() != 1
                                && vars.len() != scales.len());
                        if bad_vars {
                            tracing::warn!(
                                "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: mismatched MultiScale cardinality ({} scales, {} vars)",
                                scales.len(),
                                vars.len()
                            );
                            continue;
                        }
                    } else if kind == McmOptionType::Color && !matches!(vars.len(), 0 | 1 | 3) {
                        tracing::warn!(
                            "native MCM JSON skipping option {opt_id} ({title}) in {mod_name}: unsupported Color vars count {} (expected 0, 1, or 3)",
                            vars.len()
                        );
                        continue;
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
                        visible_disabled,
                        indent,
                        suffix,
                        scale,
                        scales,
                        strings,
                        static_string,
                        image,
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
                active,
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

/// Decode INI/translation bytes as UTF-8 when valid, falling back to Windows-1252 for
/// invalid UTF-8 runs so legacy accented text is preserved instead of failing or inserting
/// replacement characters [design].
fn decode_ini_bytes(bytes: &[u8]) -> String {
    fnv_util::text::CodePage::Utf8.decode(bytes)
}

/// Discover and parse all `Data/MCM/*.json` configs under `data_dir`.
pub fn discover_mcm_json_mods(data_dir: &Path) -> Vec<McmJsonMod> {
    let mcm_dir = data_dir.join("MCM");
    let entries = match std::fs::read_dir(&mcm_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            tracing::warn!("native MCM JSON failed listing {}: {e}", mcm_dir.display());
            return Vec::new();
        }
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
        let json_text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("native MCM JSON skipped {}: {e}", path.display());
                continue;
            }
        };
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let trans_path = trans_dir.join(format!("{stem}.ini"));
        let translations = match std::fs::read(&trans_path) {
            Ok(bytes) => parse_translation_ini(&decode_ini_bytes(&bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => {
                tracing::warn!(
                    "native MCM JSON failed reading translations {}: {e}",
                    trans_path.display()
                );
                BTreeMap::new()
            }
        };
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
            tracing::warn!("native MCM JSON skipped {rel}: unreadable from VFS");
            continue;
        };
        let json_text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("native MCM JSON skipped {rel}: invalid UTF-8 ({e})");
                continue;
            }
        };
        let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let trans_rel = format!("MCM/Translations/{stem}.ini");
        let translations = crate::mod_files::read_data(&trans_rel)
            .map(|b| parse_translation_ini(&decode_ini_bytes(&b)))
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
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let trimmed = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return false;
    }
    let mut nums = [0u32; 3];
    for (i, part) in parts.iter().enumerate() {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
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

pub use fnv_script::vm::PluginSupport;

/// Native requirements accept registered names and DLL paths. Keep the game-dependent
/// MCM shim distinct from the registered MCM Extensions plugin [design].
pub fn supported_dll(g: &Game<'_>, raw_name: &str) -> Option<PluginSupport> {
    let raw = raw_name.trim();
    let file = raw.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let stem = file.strip_suffix(".dll").unwrap_or(&file);
    let canonical = fnv_script::vm::canonical_plugin_name(stem);
    if let Some(overridden) = g
        .plugin_version_override(raw)
        .or_else(|| g.plugin_version_override(stem))
        .or_else(|| canonical.and_then(|c| g.plugin_version_override(c)))
    {
        return overridden.map(PluginSupport::Versioned);
    }
    match stem {
        "mcm" => crate::mcm_shim::effective_mcm_mod_index(g)
            .map(|_| PluginSupport::Versioned(crate::mcm_shim::MCM_VERSION_VALUE)),
        "nvse_1_4" | "nvse_steam_loader" => Some(PluginSupport::Versioned(6.49)),
        _ => fnv_script::vm::plugin_support(stem)
            .or_else(|| g.dynamic_plugin_version(stem).map(PluginSupport::Versioned)),
    }
}

/// Accept a nonnegative integer or decimal with one optional version prefix [design].
fn dll_minimum(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let digits = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
    let valid = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !digits.split('.').all(valid) {
        return None;
    }
    digits.parse::<f64>().ok().filter(|v| v.is_finite())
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
                let Some(safe_rel) = safe_join(Path::new(""), rel) else {
                    return false;
                };
                let vfs_rel = safe_rel.to_string_lossy().replace('\\', "/");
                // Allow symlinks on read-only existence checks (Vortex/MO2/Linux symlinked
                // Data or deployed mod files), while still rejecting lexical traversal via
                // `safe_join`; symlink refusal is enforced strictly on write paths [design].
                let found = crate::mod_files::exists(&vfs_rel)
                    || data_dir.is_some_and(|dir| {
                        safe_join(dir, rel).is_some_and(|p| p.is_file())
                            || crate::mod_files::resolve_disk_any_case(dir, rel)
                                .is_some_and(|p| p.is_file())
                    });
                if !found {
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
                    let Some(need) = dll_minimum(req_ver) else {
                        return false;
                    };
                    if have < need {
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
    if let Some(id) = g.world.forms.by_edid(s).or_else(|| g.data.by_edid(s)) {
        return Some(id);
    }
    if let Some((plugin, hex)) = s.split_once(':') {
        let idx = g.data.load_order.iter().position(|p| p.eq_ignore_ascii_case(plugin.trim()))? as u32;
        let local = u32::from_str_radix(hex.trim().trim_start_matches("0x"), 16).ok()?;
        return Some(FormId((idx << 24) | (local & 0x00FF_FFFF)));
    }
    u32::from_str_radix(s.trim_start_matches("0x"), 16).ok().map(FormId)
}

/// Resolve a mod-supplied relative path strictly underneath `base`, refusing empty
/// strings, NUL bytes, `.`, `..`, absolute/UNC paths, drive prefixes, alternate data
/// streams (`:`), Windows device names, and trailing dots/spaces
/// ([`crate::mod_files::on_disk`]) [design].
fn safe_join(base: &Path, rel: &str) -> Option<PathBuf> {
    if rel.trim().is_empty() || rel.contains('\0') {
        return None;
    }
    let joined = crate::mod_files::on_disk(base, rel)?;
    (joined != base).then_some(joined)
}

/// Verify that `candidate` (already lexically joined under `root` by [`safe_join`]) stays
/// within the resolved filesystem boundary of `root`, rejecting symlinks at `root` or any
/// relative component and verifying canonical containment of the deepest existing ancestor [design].
pub(crate) fn confined_under_root(root: &Path, candidate: &Path) -> Option<PathBuf> {
    if std::fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let rel = candidate.strip_prefix(root).ok()?;
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        if std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return None;
        }
    }
    if root.exists() {
        let canon_root = std::fs::canonicalize(root).ok()?;
        let mut probe = candidate;
        while probe != root && !probe.exists() {
            probe = probe.parent()?;
        }
        let canon_probe = std::fs::canonicalize(probe).ok()?;
        if !canon_probe.starts_with(&canon_root) {
            return None;
        }
    }
    Some(candidate.to_path_buf())
}

/// Recognize the sibling plugin INI prefix `../NVSE/Plugins/<name>.ini` (or
/// `..\NVSE\Plugins\<name>.ini`) [hypothesis: external MCM Extender convention, pending
/// observer check 8809-mcm-extender-json-schema]. Strictly requires a single `.ini` filename
/// segment with a non-empty stem and rejects nested paths, non-INI extensions, and any other
/// `..` escape [design].
fn parse_nvse_plugins_sibling(raw: &str) -> Option<String> {
    if raw.trim().is_empty() || raw.contains(['\0', ':']) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.starts_with(['/', '\\']) {
        return None;
    }
    let mut parts = trimmed.split(['/', '\\']);
    let first = parts.next()?;
    let second = parts.next()?;
    let third = parts.next()?;
    if first != ".."
        || !second.eq_ignore_ascii_case("nvse")
        || !third.eq_ignore_ascii_case("plugins")
    {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.len() != 1 || rest[0].is_empty() {
        return None;
    }
    let file = rest[0];
    let lower = file.to_ascii_lowercase();
    let stem = lower.strip_suffix(".ini")?;
    if stem.is_empty() {
        return None;
    }
    // Verify the filename itself is lexically confined with no `.`, `..`, or illegal names.
    safe_join(Path::new("Plugins"), file)?;
    Some(file.to_string())
}

/// Resolve the sibling `NVSE/Plugins` root adjacent to `config_dir` (i.e. `<parent>/NVSE/Plugins`),
/// refusing symlinked parent/NVSE/Plugins directories when enforcing write confinement [design].
fn nvse_plugins_sibling_root(config_dir: &Path, check_symlinks: bool) -> Option<PathBuf> {
    let parent = config_dir.parent()?;
    if parent.as_os_str().is_empty() {
        return None;
    }
    if check_symlinks {
        if std::fs::symlink_metadata(config_dir).is_ok_and(|m| m.file_type().is_symlink())
            || std::fs::symlink_metadata(parent).is_ok_and(|m| m.file_type().is_symlink())
        {
            return None;
        }
        let nvse = parent.join("NVSE");
        if std::fs::symlink_metadata(&nvse).is_ok_and(|m| m.file_type().is_symlink()) {
            return None;
        }
        let plugins = nvse.join("Plugins");
        if std::fs::symlink_metadata(&plugins).is_ok_and(|m| m.file_type().is_symlink()) {
            return None;
        }
        return Some(plugins);
    }
    Some(parent.join("NVSE").join("Plugins"))
}

/// Check that `candidate` is confined under either `config_dir` or its sanctioned
/// `../NVSE/Plugins` sibling root [design].
fn confined_under_mcm_roots(config_dir: &Path, candidate: &Path) -> Option<PathBuf> {
    if let Some(ok) = confined_under_root(config_dir, candidate) {
        return Some(ok);
    }
    let plugins_root = nvse_plugins_sibling_root(config_dir, true)?;
    confined_under_root(&plugins_root, candidate)
}

fn resolve_ini_rel(dir: &Path, raw: &str) -> Option<PathBuf> {
    if let Some(plugins_rel) = parse_nvse_plugins_sibling(raw) {
        let plugins_root = nvse_plugins_sibling_root(dir, false)?;
        return safe_join(&plugins_root, &plugins_rel);
    }
    safe_join(dir, raw)
}

/// Resolve a read-only INI path underneath `dir` (or its sanctioned sibling `../NVSE/Plugins`
/// directory) using pure lexical validation (`safe_join`, zero filesystem syscalls). Allows
/// symlinks in `dir` or deployed mod files so symlinked Data/mod installs read normally;
/// write paths separately enforce [`confined_under_mcm_roots`] via
/// [`ini_write_target_path`] [design].
fn ini_read_target_path(dir: &Path, save_file: Option<&str>, var: &McmJsonVar) -> Option<PathBuf> {
    if let Some(p) = &var.ini_path {
        if !p.trim().is_empty() {
            let safe = resolve_ini_rel(dir, p);
            if safe.is_none() {
                tracing::warn!("native MCM JSON rejected unsafe iniPath {p:?}");
            }
            return safe;
        }
    }
    let sf = save_file?;
    if sf.trim().is_empty() {
        return None;
    }
    let safe = resolve_ini_rel(dir, sf);
    if safe.is_none() {
        tracing::warn!("native MCM JSON rejected unsafe saveFile {sf:?}");
    }
    safe
}

/// Resolve a lexically safe VFS `Config/<rel>` (or `NVSE/Plugins/<rel>` for `../NVSE/Plugins/`
/// sibling paths) for reading or first-save seeding from mounted mod folders
/// (`NVFOREVER_HOME/mods/<Mod>`, MO2 mod folders, `Data/`, or archives via
/// `mod_files::read_data`) [design].
fn ini_vfs_config_rel(save_file: Option<&str>, var: &McmJsonVar) -> Option<String> {
    let raw = var
        .ini_path
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .or_else(|| save_file.filter(|sf| !sf.trim().is_empty()))?;
    if let Some(plugins_rel) = parse_nvse_plugins_sibling(raw) {
        return Some(format!("NVSE/Plugins/{plugins_rel}"));
    }
    let safe = safe_join(Path::new("Config"), raw)?;
    Some(safe.to_string_lossy().replace('\\', "/"))
}

/// Resolve a writable INI path underneath `config_dir` (or its sanctioned sibling
/// `../NVSE/Plugins` root), refusing both lexical escapes and symlinks anywhere in the root
/// or target path via [`confined_under_mcm_roots`] [design].
fn ini_write_target_path(config_dir: &Path, save_file: Option<&str>, var: &McmJsonVar) -> Option<PathBuf> {
    let candidate = ini_read_target_path(config_dir, save_file, var)?;
    let confined = confined_under_mcm_roots(config_dir, &candidate);
    if confined.is_none() {
        tracing::warn!(
            "native MCM JSON refused writing INI through symlink or outside root: {}",
            candidate.display()
        );
    }
    confined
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

fn ini_cache_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().replace('/', "\\").to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// In-memory cache of parsed INI files and resolved read-only INI paths so active UI frames
/// perform zero disk opens, `symlink_metadata`, or `canonicalize` calls while a JSON page is
/// open; invalidated on session/runtime reset and updated on writes [design].
#[derive(Clone, Debug, Default)]
pub struct IniCache {
    files: BTreeMap<PathBuf, BTreeMap<(String, String), f64>>,
    vfs_files: BTreeMap<String, BTreeMap<(String, String), f64>>,
    read_paths: BTreeMap<(PathBuf, String), Option<PathBuf>>,
    warned_num_vars: std::collections::BTreeSet<(String, String)>,
    loads: usize,
}

impl IniCache {
    /// Drop all cached INI contents, resolved read paths, and per-visit warning latches
    /// (e.g. on closing the Mods page or replacing `Runtime`).
    pub fn clear(&mut self) {
        self.files.clear();
        self.vfs_files.clear();
        self.read_paths.clear();
        self.warned_num_vars.clear();
    }

    /// Number of distinct missing/unreadable `numVar` bindings warned during the current visit.
    pub fn warned_num_var_count(&self) -> usize {
        self.warned_num_vars.len()
    }

    /// Number of times this cache has read an INI file from disk (useful for regression tests).
    pub fn load_count(&self) -> usize {
        self.loads
    }

    /// Read a cached numeric `[Section]\nKey=Value` entry from the mounted VFS
    /// (`NVFOREVER_HOME/mods/<Mod>/Config/...`, MO2 mod folders, `Data/Config`, or archives),
    /// loading at most once per session [design].
    fn read_vfs_f64(&mut self, vfs_rel: &str, section_key: &str) -> Option<f64> {
        let (section, key) = section_key.split_once(':')?;
        let lookup = (section.trim().to_ascii_lowercase(), key.trim().to_ascii_lowercase());
        let cache_key = vfs_rel.to_ascii_lowercase();
        if !self.vfs_files.contains_key(&cache_key) {
            let parsed = crate::mod_files::read_data(vfs_rel)
                .map(|bytes| parse_ini_f64_map(&decode_ini_bytes(&bytes)))
                .unwrap_or_default();
            self.vfs_files.insert(cache_key.clone(), parsed);
        }
        self.vfs_files.get(&cache_key).and_then(|m| m.get(&lookup).copied())
    }

    /// Resolve a read-only INI path once per `(dir, relative_spec)` for this session without
    /// touching the filesystem [design].
    fn resolve_read_path(
        &mut self,
        dir: &Path,
        save_file: Option<&str>,
        var: &McmJsonVar,
    ) -> Option<PathBuf> {
        let raw_rel = var
            .ini_path
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            .or_else(|| save_file.filter(|sf| !sf.trim().is_empty()))?;
        let key = (ini_cache_key(dir), raw_rel.to_string());
        if let Some(cached) = self.read_paths.get(&key) {
            return cached.clone();
        }
        let resolved = ini_read_target_path(dir, save_file, var);
        self.read_paths.insert(key, resolved.clone());
        resolved
    }

    /// Read a cached numeric `[Section]\nKey=Value` entry, loading the file from disk at most once.
    pub fn read_f64(&mut self, path: &Path, section_key: &str) -> Option<f64> {
        let (section, key) = section_key.split_once(':')?;
        let lookup = (section.trim().to_ascii_lowercase(), key.trim().to_ascii_lowercase());
        let cache_key = ini_cache_key(path);
        if !self.files.contains_key(&cache_key) {
            self.loads += 1;
            let parsed = match std::fs::read(path) {
                Ok(bytes) => parse_ini_f64_map(&decode_ini_bytes(&bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
                Err(e) => {
                    tracing::warn!("native MCM JSON failed reading {}: {e}", path.display());
                    BTreeMap::new()
                }
            };
            self.files.insert(cache_key.clone(), parsed);
        }
        self.files.get(&cache_key).and_then(|m| m.get(&lookup).copied())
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
        let cache_key = ini_cache_key(path);
        if let Some(entries) = self.files.get_mut(&cache_key) {
            entries.insert(lookup, value);
        }
    }

    /// Replace an existing cached entry for `path` with parsed keys from full written INI
    /// bytes (used when a first home save seeds untouched keys from `Data/Config` so a prior
    /// empty cache entry does not mask the newly copied keys) [design].
    fn record_written_bytes(&mut self, path: &Path, bytes: &[u8]) {
        let cache_key = ini_cache_key(path);
        if self.files.contains_key(&cache_key) {
            self.files.insert(cache_key, parse_ini_f64_map(&decode_ini_bytes(bytes)));
        }
    }
}

/// Read a numeric setting from a standard `[Section]\nKey=Value` INI file.
pub fn read_ini_f64(path: &Path, section_key: &str) -> Option<f64> {
    let (section, key) = section_key.split_once(':')?;
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!("native MCM JSON failed reading {}: {e}", path.display());
            return None;
        }
    };
    let map = parse_ini_f64_map(&decode_ini_bytes(&bytes));
    map.get(&(section.trim().to_ascii_lowercase(), key.trim().to_ascii_lowercase()))
        .copied()
}

/// Write or update a numeric setting in a standard `[Section]\nKey=Value` INI file.
///
/// Edits raw bytes line-by-line so comments and untouched keys (whether valid UTF-8 or
/// legacy Windows-1252 bytes) and existing line endings are preserved verbatim. Only
/// [`std::io::ErrorKind::NotFound`] is treated as a new empty file; all other read errors
/// are returned without modifying `path` [design].
pub fn write_ini_f64(path: &Path, section_key: &str, value: f64, decimals: u8) -> std::io::Result<()> {
    let game_root = crate::mod_files::data_dir().and_then(|d| d.parent().map(Path::to_path_buf));
    write_ini_f64_checked(path, section_key, value, decimals, game_root.as_deref())
}

fn guard_ini_path(
    path: &Path,
    config_dir: Option<&Path>,
    game_root: Option<&Path>,
) -> std::io::Result<()> {
    if let Some(root) = config_dir {
        if confined_under_mcm_roots(root, path).is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("INI path {} escapes config root {}", path.display(), root.display()),
            ));
        }
    }
    let synthetic_game = game_root.map(|r| fnv_install::GameInstall {
        root: r.to_path_buf(),
        data: r.join("Data"),
    });
    fnv_install::guard_write(path, synthetic_game.as_ref()).map_err(std::io::Error::other)
}

fn patch_ini_bytes(
    existing: &[u8],
    section_key: &str,
    value: f64,
    decimals: u8,
) -> std::io::Result<Vec<u8>> {
    let Some((section, key)) = section_key.split_once(':') else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid configINI section:key {section_key:?}"),
        ));
    };
    let section = section.trim();
    let key = key.trim();
    if section.is_empty() || key.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("empty configINI section or key in {section_key:?}"),
        ));
    }
    let formatted = if decimals == 0 && (value - value.round()).abs() < 1e-6 {
        format!("{}", value.round() as i64)
    } else {
        format!("{:.*}", decimals as usize, value)
    };
    let newline: &[u8] = if existing.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut lines: Vec<Vec<u8>> = existing
        .split_inclusive(|&b| b == b'\n')
        .map(<[u8]>::to_vec)
        .collect();
    let mut in_section = false;
    let mut found_section = false;
    let mut section_end = lines.len();
    let mut replaced = false;

    let section_bytes = section.as_bytes();
    let key_bytes = key.as_bytes();

    for (i, raw) in lines.iter_mut().enumerate() {
        let ending_len = if raw.ends_with(b"\r\n") {
            2
        } else if raw.ends_with(b"\n") {
            1
        } else {
            0
        };
        let content = &raw[..raw.len() - ending_len];
        let match_content = if i == 0 {
            content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content)
        } else {
            content
        };
        let trimmed = match_content.trim_ascii();
        if let Some(name) = trimmed.strip_prefix(b"[").and_then(|s| s.strip_suffix(b"]")) {
            if in_section {
                section_end = i;
                in_section = false;
            }
            if name.trim_ascii().eq_ignore_ascii_case(section_bytes) {
                in_section = true;
                found_section = true;
                section_end = i + 1;
            }
        } else if in_section && !trimmed.is_empty() && !matches!(trimmed.first(), Some(b';' | b'#')) {
            section_end = i + 1;
            if let Some(eq_pos) = trimmed.iter().position(|&b| b == b'=') {
                if trimmed[..eq_pos].trim_ascii().eq_ignore_ascii_case(key_bytes) {
                    let ending = &raw[raw.len() - ending_len..];
                    let mut updated =
                        Vec::with_capacity(key_bytes.len() + 1 + formatted.len() + ending.len().max(newline.len()));
                    updated.extend_from_slice(key_bytes);
                    updated.push(b'=');
                    updated.extend_from_slice(formatted.as_bytes());
                    if ending.is_empty() {
                        updated.extend_from_slice(newline);
                    } else {
                        updated.extend_from_slice(ending);
                    }
                    *raw = updated;
                    replaced = true;
                    break;
                }
            }
        }
    }

    if !replaced {
        let mut entry = Vec::with_capacity(key_bytes.len() + 1 + formatted.len() + newline.len());
        entry.extend_from_slice(key_bytes);
        entry.push(b'=');
        entry.extend_from_slice(formatted.as_bytes());
        entry.extend_from_slice(newline);

        if found_section {
            if section_end > 0 && !lines[section_end - 1].ends_with(b"\n") {
                lines[section_end - 1].extend_from_slice(newline);
            }
            lines.insert(section_end, entry);
        } else {
            if let Some(last) = lines.last_mut() {
                if !last.ends_with(b"\n") {
                    last.extend_from_slice(newline);
                }
                if !last.trim_ascii().is_empty() {
                    lines.push(newline.to_vec());
                }
            }
            let mut header = Vec::with_capacity(section_bytes.len() + 2 + newline.len());
            header.push(b'[');
            header.extend_from_slice(section_bytes);
            header.push(b']');
            header.extend_from_slice(newline);
            lines.push(header);
            lines.push(entry);
        }
    }

    let total_len: usize = lines.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(total_len);
    for line in lines {
        out.extend_from_slice(&line);
    }
    Ok(out)
}

#[derive(Clone, Copy)]
enum ExpectedDiskState<'a> {
    /// Destination must not exist yet (exclusive creation; aborts on external file).
    Absent,
    /// Destination must exist with these exact bytes (aborts on external edit/deletion).
    Exact(&'a [u8]),
}

fn check_destination_state(path: &Path, expected: ExpectedDiskState<'_>) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("refusing to publish INI through symlink {}", path.display()),
                ));
            }
            if meta.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::IsADirectory,
                    format!("INI destination {} is a directory", path.display()),
                ));
            }
            if meta.permissions().readonly() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("INI destination {} is read-only", path.display()),
                ));
            }
            match expected {
                ExpectedDiskState::Absent => Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("INI destination {} was created externally before publication", path.display()),
                )),
                ExpectedDiskState::Exact(orig) => {
                    let current = std::fs::read(path)?;
                    if current != orig {
                        return Err(std::io::Error::other(format!(
                            "INI destination {} changed externally before publication",
                            path.display()
                        )));
                    }
                    Ok(())
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match expected {
            ExpectedDiskState::Absent => Ok(()),
            ExpectedDiskState::Exact(_) => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("INI destination {} was removed externally before publication", path.display()),
            )),
        },
        Err(e) => Err(e),
    }
}

fn create_unique_temp_file(
    dest: &Path,
    config_dir: Option<&Path>,
    game_root: Option<&Path>,
) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if dest.file_name().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("INI destination {} has no file name", dest.display()),
        ));
    }
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".nvf-mcm-{pid}-{seq}.tmp"));
        guard_ini_path(&tmp, config_dir, game_root)?;
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!("could not allocate unique temp file beside {}", dest.display()),
    ))
}

/// Safely publish `bytes` to `path` via an exclusively created temporary file in the
/// destination directory, syncing before guarded replacement so a partial write never
/// truncates `path` [design].
fn publish_ini_bytes_with_hooks<F, L>(
    path: &Path,
    bytes: &[u8],
    expected: ExpectedDiskState<'_>,
    config_dir: Option<&Path>,
    game_root: Option<&Path>,
    mut write_fn: F,
    mut link_fn: L,
) -> std::io::Result<()>
where
    F: FnMut(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
    L: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    guard_ini_path(path, config_dir, game_root)?;
    check_destination_state(path, expected)?;
    let (tmp, mut file) = create_unique_temp_file(path, config_dir, game_root)?;
    let res = (|| {
        write_fn(&mut file, bytes)?;
        drop(file);
        guard_ini_path(path, config_dir, game_root)?;
        check_destination_state(path, expected)?;
        match expected {
            ExpectedDiskState::Absent => match link_fn(&tmp, path) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&tmp);
                    Ok(())
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
                Err(_) => {
                    // Non-POSIX filesystems (Linux FAT/exFAT EPERM, Windows FAT/exFAT
                    // ERROR_INVALID_FUNCTION which Rust maps to ErrorKind::Other, or
                    // Unsupported) reject hard links. Remove the staged temp file and fall
                    // back to kernel-atomic `O_CREAT | O_EXCL` (`create_new`) so concurrent
                    // external creation can never be clobbered. On a subsequent write error
                    // we conservatively retain the created file rather than unlinking by
                    // pathname, avoiding any TOCTOU risk of deleting an unrelated concurrent
                    // replacement [design].
                    let _ = std::fs::remove_file(&tmp);
                    guard_ini_path(path, config_dir, game_root)?;
                    let mut created = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(path)?;
                    write_fn(&mut created, bytes)?;
                    Ok(())
                }
            },
            ExpectedDiskState::Exact(_) => std::fs::rename(&tmp, path),
        }
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

fn publish_ini_bytes_with<F>(
    path: &Path,
    bytes: &[u8],
    expected: ExpectedDiskState<'_>,
    config_dir: Option<&Path>,
    game_root: Option<&Path>,
    write_fn: F,
) -> std::io::Result<()>
where
    F: FnMut(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
{
    publish_ini_bytes_with_hooks(
        path,
        bytes,
        expected,
        config_dir,
        game_root,
        write_fn,
        |src, dst| std::fs::hard_link(src, dst),
    )
}

fn publish_ini_bytes(
    path: &Path,
    bytes: &[u8],
    expected: ExpectedDiskState<'_>,
    config_dir: Option<&Path>,
    game_root: Option<&Path>,
) -> std::io::Result<()> {
    use std::io::Write as _;
    publish_ini_bytes_with(path, bytes, expected, config_dir, game_root, |file, data| {
        file.write_all(data)?;
        file.sync_all()
    })
}

/// Resolve a sanctioned MCM INI path relative to `config_dir` (including single-file
/// `../NVSE/Plugins/<name>.ini`), enforce full root/symlink confinement + `guard_write`,
/// and atomically publish `bytes` via the existing MCM safe-replacement writer [design].
pub fn write_confined_ini_bytes(
    config_dir: &Path,
    save_file: &str,
    bytes: &[u8],
    game_root: Option<&Path>,
) -> std::io::Result<PathBuf> {
    let candidate = resolve_ini_rel(config_dir, save_file).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("INI path {save_file:?} is not permitted under {}", config_dir.display()),
        )
    })?;
    let path = confined_under_mcm_roots(config_dir, &candidate).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "INI path {} escapes sanctioned config roots for {}",
                candidate.display(),
                config_dir.display()
            ),
        )
    })?;
    guard_ini_path(&path, Some(config_dir), game_root)?;
    let existing = match std::fs::read(&path) {
        Ok(data) => Some(data),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if existing.is_none() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let expected = match existing.as_deref() {
        Some(orig) => ExpectedDiskState::Exact(orig),
        None => ExpectedDiskState::Absent,
    };
    publish_ini_bytes(&path, bytes, expected, Some(config_dir), game_root)?;
    Ok(path)
}

#[derive(Clone, Copy, Default)]
struct IniFallbackSeed<'a> {
    disk_path: Option<&'a Path>,
    vfs_rel: Option<&'a str>,
}

/// Read the initial bytes to patch when creating a brand-new home INI override: check the
/// explicit `disk_path` (`Data/Config`) first, then fall back to the mounted VFS
/// (`mod_files::read_data("Config/...")`, covering `NVFOREVER_HOME/mods/<Mod>/Config`,
/// MO2 mod folders, and archives) so the mod's scripts retain every untouched key [design].
fn read_fallback_seed_bytes(seed: IniFallbackSeed<'_>) -> std::io::Result<Vec<u8>> {
    if let Some(fb) = seed.disk_path {
        match std::fs::read(fb) {
            Ok(bytes) => return Ok(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    if let Some(rel) = seed.vfs_rel {
        if let Some(bytes) = crate::mod_files::read_data(rel) {
            return Ok(bytes);
        }
    }
    Ok(Vec::new())
}

/// Write or update a numeric INI setting, refusing writes inside `game_root` (in addition to
/// any remembered game install or original user folder) via [`fnv_install::guard_write`] so
/// `..` segments and Windows case differences are checked consistently [design].
pub(crate) fn write_ini_f64_checked(
    path: &Path,
    section_key: &str,
    value: f64,
    decimals: u8,
    game_root: Option<&Path>,
) -> std::io::Result<()> {
    write_ini_f64_checked_with_fallback(
        path,
        IniFallbackSeed::default(),
        section_key,
        value,
        decimals,
        game_root,
    )?;
    Ok(())
}

/// Like [`write_ini_f64_checked`], seeding a brand-new home INI from `seed` (`Data/Config`
/// or VFS `Config/<rel>`) when `path` does not exist yet so untouched mod settings are
/// preserved for scripts, and returning the full written bytes for cache synchronization
/// [design].
fn write_ini_f64_checked_with_fallback(
    path: &Path,
    seed: IniFallbackSeed<'_>,
    section_key: &str,
    value: f64,
    decimals: u8,
    game_root: Option<&Path>,
) -> std::io::Result<Vec<u8>> {
    guard_ini_path(path, None, game_root)?;
    let (orig_bytes, existing) = match std::fs::read(path) {
        Ok(bytes) => (Some(bytes.clone()), bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, read_fallback_seed_bytes(seed)?),
        Err(e) => return Err(e),
    };
    let out = patch_ini_bytes(&existing, section_key, value, decimals)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let expected = match orig_bytes.as_deref() {
        Some(orig) => ExpectedDiskState::Exact(orig),
        None => ExpectedDiskState::Absent,
    };
    publish_ini_bytes(path, &out, expected, None, game_root)?;
    crate::mod_files::files_changed();
    Ok(out)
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
    read_option_value_cached_with_fallback(g, save_file, opt, config_dir, None, cache)
}

fn resolve_numeric_var(
    g: &Game<'_>,
    form_s: &str,
    var_name: &str,
) -> Result<(crate::game::InstKey, FormId, u16), String> {
    let fid = resolve_form(g, form_s).ok_or_else(|| format!("unresolved form {form_s:?}"))?;
    let (key, script) = g
        .instance_of(fid)
        .ok_or_else(|| format!("no script instance for form {form_s:?} (0x{:08X})", fid.0))?;
    let compiled = g
        .data
        .enabled_script(script)
        .or_else(|| g.data.script(script))
        .ok_or_else(|| format!("missing script 0x{:08X}", script.0))?;
    let trimmed = var_name.trim();
    let idx = compiled
        .var_index(trimmed)
        .ok_or_else(|| format!("unresolved script variable {trimmed:?} on {form_s:?}"))?;
    match compiled.var_type(idx) {
        Some(VarType::Int) => Ok((key, script, idx)),
        Some(VarType::FloatOrRef) => {
            if matches!(g.var(key, idx), ScriptValue::Ref(r) if r != 0) {
                Err(format!(
                    "script variable {trimmed:?} on {form_s:?} currently holds a form reference"
                ))
            } else {
                Ok((key, script, idx))
            }
        }
        Some(VarType::Other(other)) => Err(format!(
            "script variable {trimmed:?} on {form_s:?} has non-numeric type {other:?}"
        )),
        None => Err(format!("undeclared script variable {trimmed:?} on {form_s:?}")),
    }
}

fn read_num_var(g: &Game<'_>, form_s: &str, var_name: &str, cache: &mut IniCache) -> Option<f64> {
    match resolve_numeric_var(g, form_s, var_name) {
        Ok((key, _, idx)) => {
            let val = g.var(key, idx).num();
            val.is_finite().then_some(val)
        }
        Err(reason) => {
            if cache
                .warned_num_vars
                .insert((form_s.to_ascii_lowercase(), var_name.to_ascii_lowercase()))
            {
                tracing::warn!("native MCM JSON numVar read skipped: {reason}");
            }
            None
        }
    }
}

fn write_num_var(g: &mut Game<'_>, form_s: &str, var_name: &str, value: f64) -> bool {
    match resolve_numeric_var(g, form_s, var_name) {
        Ok((key, script, idx)) => {
            g.store(key, Some(script), idx, ScriptValue::Num(value), "mcm_json", false);
            true
        }
        Err(reason) => {
            tracing::warn!("native MCM JSON numVar write skipped: {reason}");
            false
        }
    }
}

fn read_single_var_cached_with_fallback(
    g: &Game<'_>,
    save_file: Option<&str>,
    var: &McmJsonVar,
    prefer_exact_int: bool,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> f64 {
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
    if !prefer_exact_int {
        if let Some(glob_s) = &var.global {
            if let Some(fid) = resolve_form(g, glob_s) {
                if let Ok(v) = g.world.global(fid) {
                    return f64::from(v);
                }
            }
        }
    }
    if let (Some(form_s), Some(num_var_name)) = (&var.form, &var.num_var) {
        if let Some(v) = read_num_var(g, form_s, num_var_name, cache) {
            return v;
        }
    }
    if let Some(ini_key) = &var.config_ini {
        for dir in [config_dir, fallback_config_dir].into_iter().flatten() {
            if let Some(path) = cache.resolve_read_path(dir, save_file, var) {
                if let Some(v) = cache.read_f64(&path, ini_key) {
                    return v;
                }
            }
        }
        if let Some(vfs_rel) = ini_vfs_config_rel(save_file, var) {
            if let Some(v) = cache.read_vfs_f64(&vfs_rel, ini_key) {
                return v;
            }
        }
    }
    if prefer_exact_int {
        if let Some(glob_s) = &var.global {
            if let Some(fid) = resolve_form(g, glob_s) {
                if let Ok(v) = g.world.global(fid) {
                    return f64::from(v);
                }
            }
        }
    }
    if var.aux_var.is_none() && var.config_ini.is_none() && var.num_var.is_none() {
        if let Some(trait_path) = &var.ui_trait {
            if let Some(v) = g.ui_tree.get_float(trait_path) {
                return v;
            }
        }
    }
    var.default
}

fn prefer_exact_int_for_option(opt: &McmJsonOption) -> bool {
    opt.kind == McmOptionType::Color && opt.vars.len() == 1
}

/// Read the current value of an MCM Extender JSON option, checking NVForever's writable
/// `config_dir` first and falling back read-only to `fallback_config_dir` (e.g. the game's
/// `Data/Config`) when no override exists yet [design: `docs/design/install-layout.md`].
pub fn read_option_value_cached_with_fallback(
    g: &Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> f64 {
    let Some(var) = opt.vars.first() else {
        return 0.0;
    };
    let prefer_exact_int = prefer_exact_int_for_option(opt);
    read_single_var_cached_with_fallback(
        g,
        save_file,
        var,
        prefer_exact_int,
        config_dir,
        fallback_config_dir,
        cache,
    )
}

/// Read multi-channel values for `MultiScale` (`1..=3`) or `Color` (`[r, g, b]`) JSON options
/// [design]. For single-channel options returns `[read_option_value_cached_with_fallback, 0, 0]`.
pub fn read_option_values_cached_with_fallback(
    g: &Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> [f64; 3] {
    match opt.kind {
        McmOptionType::Color => {
            if opt.vars.len() == 3 {
                let r = read_single_var_cached_with_fallback(g, save_file, &opt.vars[0], false, config_dir, fallback_config_dir, cache);
                let gr = read_single_var_cached_with_fallback(g, save_file, &opt.vars[1], false, config_dir, fallback_config_dir, cache);
                let b = read_single_var_cached_with_fallback(g, save_file, &opt.vars[2], false, config_dir, fallback_config_dir, cache);
                [r.clamp(0.0, 255.0), gr.clamp(0.0, 255.0), b.clamp(0.0, 255.0)]
            } else if opt.vars.len() == 1 {
                let raw = read_option_value_cached_with_fallback(g, save_file, opt, config_dir, fallback_config_dir, cache);
                if let Some((r, gr, b)) = decode_mcm_rgb(raw) {
                    [f64::from(r), f64::from(gr), f64::from(b)]
                } else {
                    [0.0, 0.0, 0.0]
                }
            } else {
                [0.0, 0.0, 0.0]
            }
        }
        McmOptionType::MultiScale => {
            let count = opt.channel_count();
            let mut out = [0.0; 3];
            for (i, slot) in out.iter_mut().enumerate().take(count) {
                if let Some(var) = opt.vars.get(i) {
                    *slot = read_single_var_cached_with_fallback(g, save_file, var, false, config_dir, fallback_config_dir, cache);
                }
            }
            out
        }
        _ => [read_option_value_cached_with_fallback(g, save_file, opt, config_dir, fallback_config_dir, cache), 0.0, 0.0],
    }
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

#[derive(Clone, Copy)]
struct VarWriteCtx<'a> {
    save_file: Option<&'a str>,
    config_dir: Option<&'a Path>,
    fallback_config_dir: Option<&'a Path>,
    decimals: u8,
    require_exact_int: bool,
}

/// Whether `var` has at least one deterministic in-memory destination (`auxVar`, `global`,
/// `numVar`, or `uiTrait`) capable of accepting `value` infallibly [design].
fn has_writable_memory_dest(g: &Game<'_>, var: &McmJsonVar, value: f64, ctx: VarWriteCtx<'_>) -> bool {
    if let (Some(form_s), Some(_)) = (&var.form, &var.aux_var) {
        if resolve_form(g, form_s).is_some() && var.key <= MAX_VAR_KEY_INDEX {
            return true;
        }
    }
    if let Some(glob_s) = &var.global {
        if let Some(fid) = resolve_form(g, glob_s) {
            let exact_ok = !(ctx.require_exact_int && (f64::from(value as f32) - value).abs() > 0.5);
            if exact_ok && g.world.global(fid).is_ok() {
                return true;
            }
        }
    }
    if let (Some(form_s), Some(num_var_name)) = (&var.form, &var.num_var) {
        if resolve_numeric_var(g, form_s, num_var_name).is_ok() {
            return true;
        }
    }
    if let Some(trait_path) = &var.ui_trait {
        if g.ui_tree.get(trait_path).is_some() {
            return true;
        }
    }
    false
}

/// Apply all in-memory destinations (`auxVar`, `global`, `numVar`, `uiTrait`) of `var`.
/// Returns how many in-memory destinations accepted the write.
fn write_single_var_memory_only(
    g: &mut Game<'_>,
    var: &McmJsonVar,
    value: f64,
    ctx: VarWriteCtx<'_>,
) -> usize {
    let mut succeeded = 0usize;

    if let Some(aux_name) = &var.aux_var {
        if let Some(form_s) = &var.form {
            if let Some(fid) = resolve_form(g, form_s) {
                let Some(needed_len) = var
                    .key
                    .checked_add(1)
                    .filter(|_| var.key <= MAX_VAR_KEY_INDEX)
                else {
                    tracing::warn!(
                        "native MCM JSON skipped out-of-range AuxVar key {} (max {MAX_VAR_KEY_INDEX})",
                        var.key
                    );
                    return 0;
                };
                let key = aux_name.to_ascii_lowercase();
                let elems = g.ext.jip.aux.entry(fid.0).or_default().entry(key).or_default();
                if elems.len() < needed_len {
                    elems.resize(needed_len, XVal::Num(0.0));
                }
                elems[var.key] = XVal::Num(value);
                succeeded += 1;
            }
        } else {
            tracing::warn!("native MCM JSON skipped auxVar {aux_name:?}: missing required form");
        }
    }
    if let Some(glob_s) = &var.global {
        if let Some(fid) = resolve_form(g, glob_s) {
            if ctx.require_exact_int && (f64::from(value as f32) - value).abs() > 0.5 {
                tracing::warn!(
                    "native MCM JSON skipped lossy packed integer {value:.0} write to f32 global {glob_s:?} (use 3 separate channel globals or AuxVar/INI)"
                );
            } else if g.world.set_global(fid, value as f32).is_ok() {
                succeeded += 1;
            }
        }
    }
    if let Some(num_var_name) = &var.num_var {
        if let Some(form_s) = &var.form {
            if write_num_var(g, form_s, num_var_name, value) {
                succeeded += 1;
            }
        } else {
            tracing::warn!("native MCM JSON skipped numVar {num_var_name:?}: missing required form");
        }
    }
    if let Some(trait_path) = &var.ui_trait {
        if g.ui_tree.set(trait_path, UiValue::Num(value)) {
            succeeded += 1;
        } else {
            tracing::warn!("native MCM JSON uiTrait write skipped: missing trait {trait_path:?}");
        }
    }
    succeeded
}

/// Write `value` into every configured binding of `var`.
/// Returns `true` ONLY when at least one binding destination accepted the write (an empty
/// `McmJsonVar` with no destination returns `false`; intentionally binding-free callback
/// actions are handled by callers via `opt.vars.is_empty()`) [design].
fn write_single_var_cached(
    g: &mut Game<'_>,
    var: &McmJsonVar,
    value: f64,
    ctx: VarWriteCtx<'_>,
    cache: &mut IniCache,
) -> bool {
    if var.aux_var.is_some()
        && var.form.as_deref().and_then(|f| resolve_form(g, f)).is_some()
        && var.key > MAX_VAR_KEY_INDEX
    {
        tracing::warn!(
            "native MCM JSON skipped out-of-range AuxVar key {} (max {MAX_VAR_KEY_INDEX})",
            var.key
        );
        return false;
    }
    let mut succeeded = write_single_var_memory_only(g, var, value, ctx);
    if let Some(ini_key) = &var.config_ini {
        if let Some(dir) = ctx.config_dir {
            if let Some(path) = ini_write_target_path(dir, ctx.save_file, var) {
                let fallback_path = ctx
                    .fallback_config_dir
                    .and_then(|fb| ini_read_target_path(fb, ctx.save_file, var));
                let vfs_rel = ini_vfs_config_rel(ctx.save_file, var);
                let game_root =
                    crate::mod_files::data_dir().and_then(|d| d.parent().map(Path::to_path_buf));
                match write_ini_f64_checked_with_fallback(
                    &path,
                    IniFallbackSeed {
                        disk_path: fallback_path.as_deref(),
                        vfs_rel: vfs_rel.as_deref(),
                    },
                    ini_key,
                    value,
                    ctx.decimals,
                    game_root.as_deref(),
                ) {
                    Err(e) => {
                        tracing::warn!("native MCM JSON failed writing {}: {e}", path.display());
                    }
                    Ok(written_bytes) => {
                        if let Some(rel) = vfs_rel.as_deref() {
                            g.mod_files.sync_external_ini_write(rel, &written_bytes);
                        }
                        cache.record_written_bytes(&path, &written_bytes);
                        cache.record_write(&path, ini_key, value);
                        succeeded += 1;
                    }
                }
            }
        } else {
            tracing::warn!("native MCM JSON skipped configINI {ini_key:?}: no writable config_dir");
        }
    }
    succeeded > 0
}

/// Write a new value to every binding in `opt.vars` and keep `cache` synchronized [design].
/// Returns `true` when `opt.vars` is empty or at least one variable binding accepted the write.
pub fn write_option_value_cached(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    value: f64,
    config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    write_option_value_cached_with_fallback(g, save_file, opt, value, config_dir, None, cache)
}

/// Like [`write_option_value_cached`], accepting `fallback_config_dir` (e.g. `Data/Config`)
/// so a first home save starts from the installed INI file and preserves all untouched keys
/// for mod scripts [design].
pub fn write_option_value_cached_with_fallback(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    value: f64,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    write_option_value_with_siblings(
        g,
        save_file,
        opt,
        &[],
        value,
        config_dir,
        fallback_config_dir,
        cache,
    )
}

/// Like [`write_option_value_cached_with_fallback`], preserving lower-index sibling slots of
/// any shared `auxVar` vector across all options in `jm` before resizing it [design].
pub fn write_mod_option_value_cached_with_fallback(
    g: &mut Game<'_>,
    jm: &McmJsonMod,
    opt: &McmJsonOption,
    value: f64,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    write_option_value_with_siblings(
        g,
        jm.save_file.as_deref(),
        opt,
        &jm.submenus,
        value,
        config_dir,
        fallback_config_dir,
        cache,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_option_value_with_siblings(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    sibling_submenus: &[McmJsonSubmenu],
    value: f64,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    let ctx = VarWriteCtx {
        save_file,
        config_dir,
        fallback_config_dir,
        decimals: opt.scale.as_ref().map_or(0, |s| s.decimals),
        require_exact_int: false,
    };
    if !sibling_submenus.is_empty() && !opt.vars.is_empty() {
        let written_vars: Vec<&McmJsonVar> = opt.vars.iter().collect();
        let aux_seeds = plan_missing_mod_aux_siblings(
            g,
            save_file,
            &written_vars,
            sibling_submenus,
            config_dir,
            fallback_config_dir,
            cache,
        );
        apply_shared_aux_sibling_plan(g, aux_seeds);
    }
    let mut any_ok = opt.vars.is_empty();
    for var in &opt.vars {
        any_ok |= write_single_var_cached(g, var, value, ctx, cache);
    }
    if !any_ok {
        return false;
    }
    g.ui_tree.update_values();
    if let Some(call) = &opt.call {
        invoke_option_call(g, call);
    }
    true
}

struct AuxSiblingSeedPlan {
    fid: u32,
    aux_key: String,
    needed_len: usize,
    sibling_slots: Vec<(usize, f64)>,
}

/// Compute absent shared AuxVar sibling slots across `sibling_submenus` strictly below the
/// new length required by `written_vars`, without mutating `g` or `cache`. Existing AuxVar
/// slots are preserved verbatim [design].
fn plan_missing_mod_aux_siblings(
    g: &Game<'_>,
    save_file: Option<&str>,
    written_vars: &[&McmJsonVar],
    sibling_submenus: &[McmJsonSubmenu],
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &IniCache,
) -> Vec<AuxSiblingSeedPlan> {
    let mut target_max: Vec<(u32, String, usize)> = Vec::new();
    for var in written_vars {
        if var.key > MAX_VAR_KEY_INDEX {
            continue;
        }
        if let (Some(form_s), Some(aux_name)) = (&var.form, &var.aux_var) {
            if let Some(fid) = resolve_form(g, form_s) {
                let key = aux_name.to_ascii_lowercase();
                if let Some(entry) = target_max.iter_mut().find(|(f, k, _)| *f == fid.0 && k == &key) {
                    entry.2 = entry.2.max(var.key);
                } else {
                    target_max.push((fid.0, key, var.key));
                }
            }
        }
    }
    if target_max.is_empty() {
        return Vec::new();
    }
    let mut scratch_cache = cache.clone();
    let mut plans = Vec::new();
    for (fid, aux_key, max_written_key) in target_max {
        let existing_len = g
            .ext
            .jip
            .aux
            .get(&fid)
            .and_then(|m| m.get(&aux_key))
            .map_or(0, Vec::len);
        let needed_len = max_written_key + 1;
        if existing_len >= needed_len {
            continue;
        }
        let mut sibling_slots: Vec<(usize, f64)> = Vec::new();
        for sm in sibling_submenus {
            for other_opt in &sm.options {
                for other_var in &other_opt.vars {
                    if other_var.key < existing_len
                        || other_var.key >= needed_len
                        || other_var.key > MAX_VAR_KEY_INDEX
                    {
                        continue;
                    }
                    let Some(form_s) = &other_var.form else { continue };
                    let Some(aux_name) = &other_var.aux_var else { continue };
                    if resolve_form(g, form_s).is_some_and(|f| f.0 == fid)
                        && aux_name.eq_ignore_ascii_case(&aux_key)
                        && !sibling_slots.iter().any(|(idx, _)| *idx == other_var.key)
                    {
                        let eff = read_single_var_cached_with_fallback(
                            g,
                            save_file,
                            other_var,
                            prefer_exact_int_for_option(other_opt),
                            config_dir,
                            fallback_config_dir,
                            &mut scratch_cache,
                        );
                        sibling_slots.push((other_var.key, eff));
                    }
                }
            }
        }
        if !sibling_slots.is_empty() {
            plans.push(AuxSiblingSeedPlan {
                fid,
                aux_key,
                needed_len,
                sibling_slots,
            });
        }
    }
    plans
}

/// Compute absent shared AuxVar sibling slots to seed before growing a shared AuxVar vector
/// for a masked channel write, without mutating `g` or `cache` [design].
/// Existing AuxVar slots are preserved verbatim.
fn plan_missing_shared_aux_siblings(
    g: &Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    mask: [bool; 3],
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &IniCache,
) -> Vec<AuxSiblingSeedPlan> {
    let count = opt.channel_count().min(opt.vars.len());
    // Identify `(fid, aux_key)` groups touched by at least one masked channel.
    let mut touched_groups: Vec<(u32, String)> = Vec::new();
    for (i, var) in opt.vars.iter().take(count).enumerate() {
        if !mask[i] {
            continue;
        }
        if let (Some(form_s), Some(aux_name)) = (&var.form, &var.aux_var) {
            if let Some(fid) = resolve_form(g, form_s) {
                let key = aux_name.to_ascii_lowercase();
                if !touched_groups.iter().any(|(f, k)| *f == fid.0 && k == &key) {
                    touched_groups.push((fid.0, key));
                }
            }
        }
    }
    if touched_groups.is_empty() {
        return Vec::new();
    }
    let mut scratch_cache = cache.clone();
    let mut plans = Vec::new();
    for (fid, aux_key) in touched_groups {
        let mut sibling_slots: Vec<(usize, f64)> = Vec::new();
        let mut max_key = 0usize;
        for var in opt.vars.iter().take(count) {
            let Some(form_s) = &var.form else { continue };
            let Some(aux_name) = &var.aux_var else { continue };
            if resolve_form(g, form_s).is_some_and(|f| f.0 == fid)
                && aux_name.eq_ignore_ascii_case(&aux_key)
                && var.key <= MAX_VAR_KEY_INDEX
            {
                max_key = max_key.max(var.key);
                let exists = g
                    .ext
                    .jip
                    .aux
                    .get(&fid)
                    .and_then(|m| m.get(&aux_key))
                    .is_some_and(|elems| var.key < elems.len());
                if !exists {
                    let eff = read_single_var_cached_with_fallback(
                        g,
                        save_file,
                        var,
                        false,
                        config_dir,
                        fallback_config_dir,
                        &mut scratch_cache,
                    );
                    sibling_slots.push((var.key, eff));
                }
            }
        }
        if !sibling_slots.is_empty() {
            plans.push(AuxSiblingSeedPlan {
                fid,
                aux_key,
                needed_len: max_key + 1,
                sibling_slots,
            });
        }
    }
    plans
}

fn apply_shared_aux_sibling_plan(g: &mut Game<'_>, plans: Vec<AuxSiblingSeedPlan>) {
    for plan in plans {
        let elems = g.ext.jip.aux.entry(plan.fid).or_default().entry(plan.aux_key).or_default();
        if elems.len() < plan.needed_len {
            elems.resize(plan.needed_len, XVal::Num(0.0));
        }
        for (slot_idx, eff_val) in plan.sibling_slots {
            elems[slot_idx] = XVal::Num(eff_val);
        }
    }
}

/// Write multi-channel values for `MultiScale` (`1..=3`) or `Color` (`[r, g, b]`) JSON options,
/// syncing all bindings and invoking `opt.call` once [design].
/// Returns `true` when `opt.vars` is empty or every channel accepted the write.
pub fn write_option_values_cached(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    values: [f64; 3],
    config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    write_option_channels_cached(g, save_file, opt, values, [true; 3], config_dir, cache)
}

/// Write selected channels of a multi-channel option [design]:
/// - `MultiScale`: writes only channels with `mask[i] == true` (initializing absent shared
///   AuxVar sibling slots from their current effective values without normalizing or writing
///   untouched INI/global bindings).
/// - 3-variable `Color`: writes only RGB channels with `mask[i] == true` (same sibling AuxVar
///   preservation).
/// - 1-variable packed `Color`: writes the complete packed `RRRGGGBBB` value (ignoring `mask`).
/// - Single-channel options: delegates to [`write_option_value_cached`].
///
/// Requires EVERY requested channel (`mask[i] == true`) to have at least one successful
/// binding before returning `true` and invoking `opt.call` [design].
pub fn write_option_channels_cached(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    values: [f64; 3],
    mask: [bool; 3],
    config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    write_option_channels_cached_with_fallback(g, save_file, opt, values, mask, config_dir, None, cache)
}

/// Like [`write_option_channels_cached`], accepting `fallback_config_dir` (e.g. the game's
/// read-only `Data/Config`) so seeding absent shared AuxVar sibling slots preserves installed
/// fallback values instead of reverting them to JSON defaults [design].
///
/// Uses two-phase staging for multi-channel writes: fallible INI reads and disk flushes
/// complete first (with transaction-owned, confinement- and `guard_write`-validated rollback
/// and external-modification detection) before any in-memory state (`auxVar`, `global`,
/// `numVar`, `uiTrait`, `IniCache`) is mutated, so failed saves never materialize persistent
/// overrides or disturb unattempted files [design].
#[allow(clippy::too_many_arguments)]
pub fn write_option_channels_cached_with_fallback(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    values: [f64; 3],
    mask: [bool; 3],
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    write_option_channels_with_siblings(
        g,
        save_file,
        opt,
        &[],
        values,
        mask,
        config_dir,
        fallback_config_dir,
        cache,
    )
}

/// Like [`write_option_channels_cached_with_fallback`], preserving lower-index sibling slots
/// of any shared `auxVar` vector across all options in `jm` inside the two-phase commit
/// boundary [design].
#[allow(clippy::too_many_arguments)]
pub fn write_mod_option_channels_cached_with_fallback(
    g: &mut Game<'_>,
    jm: &McmJsonMod,
    opt: &McmJsonOption,
    values: [f64; 3],
    mask: [bool; 3],
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    write_option_channels_with_siblings(
        g,
        jm.save_file.as_deref(),
        opt,
        &jm.submenus,
        values,
        mask,
        config_dir,
        fallback_config_dir,
        cache,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_option_channels_with_siblings(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    sibling_submenus: &[McmJsonSubmenu],
    values: [f64; 3],
    mask: [bool; 3],
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    let mut any_ok = opt.vars.is_empty();
    match opt.kind {
        McmOptionType::Color => {
            let rgb = [
                values[0].clamp(0.0, 255.0).round() as u8,
                values[1].clamp(0.0, 255.0).round() as u8,
                values[2].clamp(0.0, 255.0).round() as u8,
            ];
            if opt.vars.len() == 3 {
                let ctx = VarWriteCtx {
                    save_file,
                    config_dir,
                    fallback_config_dir,
                    decimals: 0,
                    require_exact_int: false,
                };
                let channels: Vec<ChannelWrite<'_>> = opt
                    .vars
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask[*i])
                    .map(|(i, var)| ChannelWrite { var, value: f64::from(rgb[i]), ctx })
                    .collect();
                if channels.is_empty() {
                    return true;
                }
                if !commit_multichannel_writes(
                    g,
                    save_file,
                    opt,
                    sibling_submenus,
                    mask,
                    &channels,
                    config_dir,
                    fallback_config_dir,
                    cache,
                ) {
                    return false;
                }
                any_ok = true;
            } else if opt.vars.len() == 1 {
                let packed = encode_mcm_rgb(rgb[0], rgb[1], rgb[2]);
                let ctx = VarWriteCtx {
                    save_file,
                    config_dir,
                    fallback_config_dir,
                    decimals: 0,
                    require_exact_int: true,
                };
                let channels = [ChannelWrite { var: &opt.vars[0], value: packed, ctx }];
                if !commit_multichannel_writes(
                    g,
                    save_file,
                    opt,
                    sibling_submenus,
                    [true, false, false],
                    &channels,
                    config_dir,
                    fallback_config_dir,
                    cache,
                ) {
                    return false;
                }
                any_ok = true;
            }
        }
        McmOptionType::MultiScale => {
            let count = opt.channel_count();
            let channels: Vec<ChannelWrite<'_>> = opt
                .vars
                .iter()
                .take(count)
                .enumerate()
                .filter(|(i, _)| mask[*i])
                .map(|(i, var)| {
                    let dec = opt.scale_for_channel(i).decimals;
                    let normalized = opt.normalize_channel_value(i, values[i]).unwrap_or(values[i]);
                    let ctx = VarWriteCtx {
                        save_file,
                        config_dir,
                        fallback_config_dir,
                        decimals: dec,
                        require_exact_int: false,
                    };
                    ChannelWrite { var, value: normalized, ctx }
                })
                .collect();
            if channels.is_empty() {
                return true;
            }
            if !commit_multichannel_writes(
                g,
                save_file,
                opt,
                sibling_submenus,
                mask,
                &channels,
                config_dir,
                fallback_config_dir,
                cache,
            ) {
                return false;
            }
            any_ok = true;
        }
        _ => {
            return write_option_value_with_siblings(
                g,
                save_file,
                opt,
                sibling_submenus,
                values[0],
                config_dir,
                fallback_config_dir,
                cache,
            );
        }
    }
    if any_ok {
        g.ui_tree.update_values();
    } else {
        return false;
    }
    if let Some(call) = &opt.call {
        invoke_option_call(g, call);
    }
    true
}

struct ChannelWrite<'a> {
    var: &'a McmJsonVar,
    value: f64,
    ctx: VarWriteCtx<'a>,
}

struct StagedIniFile {
    path: PathBuf,
    vfs_rel: Option<String>,
    orig_bytes: Option<Vec<u8>>,
    staged_bytes: Vec<u8>,
    required_by_channel: bool,
}

struct WrittenIniRecord {
    path: PathBuf,
    orig_bytes: Option<Vec<u8>>,
    written_bytes: Vec<u8>,
}

fn same_ini_path(a: &Path, b: &Path) -> bool {
    ini_cache_key(a) == ini_cache_key(b)
}

struct CommittedIniFile {
    path: PathBuf,
    vfs_rel: Option<String>,
    bytes: Vec<u8>,
}

struct CommittedIniBatch {
    files: Vec<CommittedIniFile>,
    cache_updates: Vec<(PathBuf, String, f64)>,
}

struct StagedIniBatch<'a> {
    config_dir: Option<&'a Path>,
    game_root: Option<&'a Path>,
    files: Vec<StagedIniFile>,
    cache_updates: Vec<(PathBuf, String, f64)>,
}

impl<'a> StagedIniBatch<'a> {
    fn new(config_dir: Option<&'a Path>, game_root: Option<&'a Path>) -> Self {
        Self {
            config_dir,
            game_root,
            files: Vec::new(),
            cache_updates: Vec::new(),
        }
    }

    fn stage_write(
        &mut self,
        path: &Path,
        seed: IniFallbackSeed<'_>,
        section_key: &str,
        value: f64,
        decimals: u8,
        required: bool,
    ) -> std::io::Result<()> {
        guard_ini_path(path, self.config_dir, self.game_root)?;
        if let Some(entry) = self.files.iter_mut().find(|f| same_ini_path(&f.path, path)) {
            entry.staged_bytes = patch_ini_bytes(&entry.staged_bytes, section_key, value, decimals)?;
            entry.required_by_channel |= required;
            if entry.vfs_rel.is_none() {
                entry.vfs_rel = seed.vfs_rel.map(str::to_string);
            }
            self.cache_updates.push((entry.path.clone(), section_key.to_string(), value));
            return Ok(());
        }
        let (orig_bytes, base_bytes) = match std::fs::read(path) {
            Ok(bytes) => (Some(bytes.clone()), bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, read_fallback_seed_bytes(seed)?),
            Err(e) => return Err(e),
        };
        let staged_bytes = patch_ini_bytes(&base_bytes, section_key, value, decimals)?;
        self.files.push(StagedIniFile {
            path: path.to_path_buf(),
            vfs_rel: seed.vfs_rel.map(str::to_string),
            orig_bytes,
            staged_bytes,
            required_by_channel: required,
        });
        self.cache_updates.push((path.to_path_buf(), section_key.to_string(), value));
        Ok(())
    }

    fn commit(mut self) -> Result<CommittedIniBatch, ()> {
        // Flush required files before optional mirror files so a required I/O failure aborts
        // before touching optional destinations.
        self.files.sort_by_key(|f| !f.required_by_channel);

        let mut tx_written: Vec<WrittenIniRecord> = Vec::new();
        let mut tx_created_dirs: Vec<PathBuf> = Vec::new();
        let mut committed_files: Vec<CommittedIniFile> = Vec::new();

        for file in self.files {
            if let Err(e) = guard_ini_path(&file.path, self.config_dir, self.game_root) {
                tracing::warn!("native MCM JSON refused writing {}: {e}", file.path.display());
                if file.required_by_channel {
                    rollback_ini_tx(self.config_dir, self.game_root, &tx_written, &tx_created_dirs);
                    return Err(());
                }
                continue;
            }
            let mut missing_before: Vec<PathBuf> = Vec::new();
            if let (Some(root), Some(parent)) = (self.config_dir, file.path.parent()) {
                let mut cur = Some(parent);
                while let Some(d) = cur {
                    if d == root || !d.starts_with(root) || d.exists() {
                        break;
                    }
                    missing_before.push(d.to_path_buf());
                    cur = d.parent();
                }
            }
            if let Some(parent) = file.path.parent() {
                if !parent.as_os_str().is_empty() && !parent.exists() {
                    let dir_res = std::fs::create_dir_all(parent);
                    for d in &missing_before {
                        if d.is_dir() && !tx_created_dirs.iter().any(|p| same_ini_path(p, d)) {
                            tx_created_dirs.push(d.clone());
                        }
                    }
                    if let Err(e) = dir_res {
                        tracing::warn!("native MCM JSON failed creating directory {}: {e}", parent.display());
                        if file.required_by_channel {
                            rollback_ini_tx(self.config_dir, self.game_root, &tx_written, &tx_created_dirs);
                            return Err(());
                        }
                        continue;
                    }
                }
            }
            let expected = match file.orig_bytes.as_deref() {
                Some(orig) => ExpectedDiskState::Exact(orig),
                None => ExpectedDiskState::Absent,
            };
            match publish_ini_bytes(
                &file.path,
                &file.staged_bytes,
                expected,
                self.config_dir,
                self.game_root,
            ) {
                Ok(()) => {
                    committed_files.push(CommittedIniFile {
                        path: file.path.clone(),
                        vfs_rel: file.vfs_rel,
                        bytes: file.staged_bytes.clone(),
                    });
                    tx_written.push(WrittenIniRecord {
                        path: file.path,
                        orig_bytes: file.orig_bytes,
                        written_bytes: file.staged_bytes,
                    });
                }
                Err(e) => {
                    tracing::warn!("native MCM JSON failed writing {}: {e}", file.path.display());
                    if file.required_by_channel {
                        rollback_ini_tx(self.config_dir, self.game_root, &tx_written, &tx_created_dirs);
                        return Err(());
                    }
                }
            }
        }

        if !tx_written.is_empty() {
            crate::mod_files::files_changed();
        }
        let updates = self
            .cache_updates
            .into_iter()
            .filter(|(p, _, _)| committed_files.iter().any(|c| same_ini_path(&c.path, p)))
            .collect();
        Ok(CommittedIniBatch {
            files: committed_files,
            cache_updates: updates,
        })
    }
}

/// Roll back ONLY files and directories actually written or created by a failed INI transaction.
/// Re-validates confinement and `guard_write` before every rollback mutation, publishes
/// restored bytes through an atomic temp file, and refuses to overwrite or remove a file whose
/// current bytes no longer match what this transaction wrote (preventing clobbering of
/// concurrent external modifications) [design].
fn rollback_ini_tx(
    config_dir: Option<&Path>,
    game_root: Option<&Path>,
    written: &[WrittenIniRecord],
    created_dirs: &[PathBuf],
) {
    let mut touched = false;
    for rec in written.iter().rev() {
        if let Err(e) = guard_ini_path(&rec.path, config_dir, game_root) {
            tracing::warn!("native MCM JSON rollback refused touching {}: {e}", rec.path.display());
            continue;
        }
        match &rec.orig_bytes {
            Some(orig) => {
                match publish_ini_bytes(
                    &rec.path,
                    orig,
                    ExpectedDiskState::Exact(&rec.written_bytes),
                    config_dir,
                    game_root,
                ) {
                    Ok(()) => touched = true,
                    Err(e) => {
                        tracing::warn!("native MCM JSON rollback failed restoring {}: {e}", rec.path.display());
                    }
                }
            }
            None => match check_destination_state(&rec.path, ExpectedDiskState::Exact(&rec.written_bytes)) {
                Ok(()) => {
                    if let Err(e) = std::fs::remove_file(&rec.path) {
                        tracing::warn!("native MCM JSON rollback failed removing {}: {e}", rec.path.display());
                    } else {
                        touched = true;
                    }
                }
                Err(e) => {
                    tracing::warn!("native MCM JSON rollback skipped {}: {e}", rec.path.display());
                }
            },
        }
    }

    let mut dirs = created_dirs.to_vec();
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in dirs {
        if let Err(e) = guard_ini_path(&dir, config_dir, game_root) {
            tracing::warn!("native MCM JSON rollback refused removing dir {}: {e}", dir.display());
            continue;
        }
        if dir.is_dir() && std::fs::remove_dir(&dir).is_ok() {
            touched = true;
        }
    }
    if touched {
        crate::mod_files::files_changed();
    }
}

#[allow(clippy::too_many_arguments)]
fn commit_multichannel_writes(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    opt: &McmJsonOption,
    sibling_submenus: &[McmJsonSubmenu],
    mask: [bool; 3],
    channels: &[ChannelWrite<'_>],
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> bool {
    let game_root = crate::mod_files::data_dir().and_then(|d| d.parent().map(Path::to_path_buf));
    let mut staged = StagedIniBatch::new(config_dir, game_root.as_deref());

    // Phase 1a: preflight every channel and stage INI edits in memory (zero mutations).
    for ch in channels {
        let mem_ok = has_writable_memory_dest(g, ch.var, ch.value, ch.ctx);
        let mut ini_ok = false;
        if let Some(ini_key) = &ch.var.config_ini {
            if let Some(dir) = ch.ctx.config_dir {
                if let Some(path) = ini_write_target_path(dir, ch.ctx.save_file, ch.var) {
                    let fallback_path = ch
                        .ctx
                        .fallback_config_dir
                        .and_then(|fb| ini_read_target_path(fb, ch.ctx.save_file, ch.var));
                    let vfs_rel = ini_vfs_config_rel(ch.ctx.save_file, ch.var);
                    match staged.stage_write(
                        &path,
                        IniFallbackSeed {
                            disk_path: fallback_path.as_deref(),
                            vfs_rel: vfs_rel.as_deref(),
                        },
                        ini_key,
                        ch.value,
                        ch.ctx.decimals,
                        !mem_ok,
                    ) {
                        Ok(()) => ini_ok = true,
                        Err(e) => {
                            tracing::warn!("native MCM JSON failed staging {}: {e}", path.display());
                        }
                    }
                }
            } else {
                tracing::warn!("native MCM JSON skipped configINI {ini_key:?}: no writable config_dir");
            }
        }
        if !mem_ok && !ini_ok {
            return false;
        }
    }

    // Read-only sibling AuxVar seed plan (zero mutations to `g` or `cache`), covering both
    // intra-option multi-channel siblings and mod-wide cross-option siblings up to the maximum
    // extent of BOTH dirty channels and intra-option planned slots.
    let intra_seeds = if !opt.vars.is_empty() {
        plan_missing_shared_aux_siblings(g, save_file, opt, mask, config_dir, fallback_config_dir, cache)
    } else {
        Vec::new()
    };
    let mut aux_seeds = if !sibling_submenus.is_empty() {
        let mut extent_vars: Vec<&McmJsonVar> = channels.iter().map(|c| c.var).collect();
        if !intra_seeds.is_empty() {
            let count = opt.channel_count().min(opt.vars.len());
            for v in opt.vars.iter().take(count) {
                if let (Some(form_s), Some(aux_name)) = (&v.form, &v.aux_var) {
                    if let Some(fid) = resolve_form(g, form_s) {
                        if intra_seeds
                            .iter()
                            .any(|p| p.fid == fid.0 && p.aux_key.eq_ignore_ascii_case(aux_name))
                        {
                            extent_vars.push(v);
                        }
                    }
                }
            }
        }
        plan_missing_mod_aux_siblings(
            g,
            save_file,
            &extent_vars,
            sibling_submenus,
            config_dir,
            fallback_config_dir,
            cache,
        )
    } else {
        Vec::new()
    };
    aux_seeds.extend(intra_seeds);

    // Phase 1b: flush all staged INI files before mutating any in-memory game/UI/cache state.
    let Ok(committed) = staged.commit() else {
        return false;
    };

    // Phase 2: apply infallible in-memory mutations and cache updates.
    apply_shared_aux_sibling_plan(g, aux_seeds);
    for ch in channels {
        write_single_var_memory_only(g, ch.var, ch.value, ch.ctx);
    }
    for f in committed.files {
        if let Some(rel) = f.vfs_rel.as_deref() {
            g.mod_files.sync_external_ini_write(rel, &f.bytes);
        }
        cache.record_written_bytes(&f.path, &f.bytes);
    }
    for (path, ini_key, value) in committed.cache_updates {
        cache.record_write(&path, &ini_key, value);
    }
    true
}

/// Reset all enabled editable options with explicit defaults in `submenu` back to their
/// declared normalized defaults, preserving undeclared multi-channel slots without touching
/// their bindings, syncing bindings, and invoking each option's `call` [design].
/// Returns the number of options reset.
pub fn reset_submenu_defaults(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    submenu: &McmJsonSubmenu,
    config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> usize {
    reset_submenu_defaults_with_fallback(g, save_file, submenu, config_dir, None, cache)
}

/// Like [`reset_submenu_defaults`], accepting an optional read-only fallback directory.
/// For `MultiScale` and 3-variable `Color` options, ONLY channels with declared defaults are
/// written (initializing absent shared AuxVar sibling slots from effective values) so
/// untouched bindings are never normalized, clamped, or persisted as overrides [design].
pub fn reset_submenu_defaults_with_fallback(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    submenu: &McmJsonSubmenu,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> usize {
    reset_submenu_defaults_with_siblings(
        g,
        save_file,
        submenu,
        std::slice::from_ref(submenu),
        config_dir,
        fallback_config_dir,
        cache,
    )
}

/// Like [`reset_submenu_defaults_with_fallback`], preserving lower-index shared `auxVar`
/// sibling slots across every submenu in `jm` when resetting `jm.submenus[submenu_index]`
/// [design].
pub fn reset_mod_submenu_defaults_with_fallback(
    g: &mut Game<'_>,
    jm: &McmJsonMod,
    submenu_index: usize,
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> usize {
    let Some(submenu) = jm.submenus.get(submenu_index) else {
        return 0;
    };
    reset_submenu_defaults_with_siblings(
        g,
        jm.save_file.as_deref(),
        submenu,
        &jm.submenus,
        config_dir,
        fallback_config_dir,
        cache,
    )
}

fn reset_submenu_defaults_with_siblings(
    g: &mut Game<'_>,
    save_file: Option<&str>,
    submenu: &McmJsonSubmenu,
    sibling_submenus: &[McmJsonSubmenu],
    config_dir: Option<&Path>,
    fallback_config_dir: Option<&Path>,
    cache: &mut IniCache,
) -> usize {
    let mut reset_count = 0;
    for opt in &submenu.options {
        if !opt.enabled {
            continue;
        }
        match opt.kind {
            McmOptionType::Header | McmOptionType::Spacer | McmOptionType::Action => continue,
            McmOptionType::Color | McmOptionType::MultiScale => {
                if let Some(defaults) = opt.explicit_channel_defaults() {
                    let values = [
                        defaults[0].unwrap_or(0.0),
                        defaults[1].unwrap_or(0.0),
                        defaults[2].unwrap_or(0.0),
                    ];
                    let mask = [defaults[0].is_some(), defaults[1].is_some(), defaults[2].is_some()];
                    if write_option_channels_with_siblings(
                        g,
                        save_file,
                        opt,
                        sibling_submenus,
                        values,
                        mask,
                        config_dir,
                        fallback_config_dir,
                        cache,
                    ) {
                        reset_count += 1;
                    }
                }
            }
            _ => {
                if let Some(default) = opt
                    .explicit_default()
                    .and_then(|d| opt.normalize_channel_value(0, d))
                {
                    if write_option_value_with_siblings(
                        g,
                        save_file,
                        opt,
                        sibling_submenus,
                        default,
                        config_dir,
                        fallback_config_dir,
                        cache,
                    ) {
                        reset_count += 1;
                    }
                }
            }
        }
    }
    reset_count
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_JSON: &str = r#"{
        "modName": "DemoMenu",
        "displayName": "$modDisplayName",
        "description": "$modDescription",
        "saveFile": "DemoMenu_Config.ini",
        "requirements": [
            { "type": "dll", "file": "jip_nvse" },
            { "type": "file", "file": "NVSE/plugins/scripts/ln_DemoMenu.txt" }
        ],
        "submenus": {
            "1": {
                "listTitle": "$Section",
                "pageTitle": "$modDisplayName",
                "columns": 1,
                "enable": 1,
                "options": {
                    "1": { "title": "$Section", "type": 0, "enable": 1 },
                    "2": {
                        "title": "$PrimaryAngle",
                        "type": 2,
                        "enable": 1,
                        "mouse": "$PrimaryAngleMouse",
                        "vars": [ { "form": "00000014", "auxVar": "*_DemoMenu_Val1", "key": 0, "configINI": "View:Primary", "default": 75 } ],
                        "scale": { "valueDecimal": 0, "valueIncrement": 1, "valueMin": 10, "valueMax": 160 },
                        "call": { "type": "file", "value": "DemoMenu/DemoMenu_Update.txt" }
                    }
                }
            }
        }
    }"#;

    const SAMPLE_INI: &str = "[Translations]\n$modDisplayName=Demo View Menu\n$modDescription=Synthetic test menu config.\n$Section=View\n$PrimaryAngle=Primary Angle\n$PrimaryAngleMouse=Synthetic primary view angle.\n";

    #[test]
    fn parses_mcm_extender_json_with_translations_and_ini_roundtrip() {
        let tr = parse_translation_ini(SAMPLE_INI);
        let parsed = parse_mcm_json(SAMPLE_JSON, &tr).expect("parse ok");
        assert_eq!(parsed.mod_name, "DemoMenu");
        assert_eq!(parsed.display_name, "Demo View Menu");
        assert_eq!(parsed.save_file.as_deref(), Some("DemoMenu_Config.ini"));
        assert_eq!(parsed.requirements.len(), 2);
        assert_eq!(parsed.submenus.len(), 1);
        let opt = &parsed.submenus[0].options[1];
        assert_eq!(opt.title, "Primary Angle");
        assert_eq!(opt.mouse, "Synthetic primary view angle.");
        assert_eq!(opt.kind, McmOptionType::ScaleInt);
        assert_eq!(opt.scale.as_ref().unwrap().max, 160.0);
        assert_eq!(opt.call, Some(McmJsonCall::File("DemoMenu/DemoMenu_Update.txt".into())));

        let tmp = std::env::temp_dir().join(format!("nvf-mcm-json-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let ini_path = tmp.join("DemoMenu_Config.ini");
        write_ini_f64(&ini_path, "View:Primary", 90.0, 0).unwrap();
        assert_eq!(read_ini_f64(&ini_path, "View:Primary"), Some(90.0));
        write_ini_f64(&ini_path, "View:Primary", 105.0, 0).unwrap();
        assert_eq!(read_ini_f64(&ini_path, "View:Primary"), Some(105.0));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_out_of_range_or_invalid_var_keys() {
        let json = format!(
            r#"{{
                "modName": "BadKeys",
                "displayName": "Bad Keys",
                "submenus": {{
                    "1": {{
                        "listTitle": "Test",
                        "options": {{
                            "1": {{ "title": "Huge1e12", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": 1e12 }} ] }},
                            "2": {{ "title": "Saturating1e30", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": 1e30 }} ] }},
                            "3": {{ "title": "Negative", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": -1 }} ] }},
                            "4": {{ "title": "Fractional", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": 1.5 }} ] }},
                            "5": {{ "title": "NaN", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": "NaN" }} ] }},
                            "6": {{ "title": "Inf", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": "Infinity" }} ] }},
                            "7": {{ "title": "AboveMax", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": {} }} ] }},
                            "8": {{ "title": "AtMax", "type": 2, "vars": [ {{ "form": "00000014", "auxVar": "*_Sample_K", "key": {} }} ] }}
                        }}
                    }}
                }}
            }}"#,
            MAX_VAR_KEY_INDEX + 1,
            MAX_VAR_KEY_INDEX
        );
        let parsed = parse_mcm_json(&json, &BTreeMap::new()).expect("mod parses while skipping bad options");
        let opts = &parsed.submenus[0].options;
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].title, "AtMax");
        assert_eq!(opts[0].vars[0].key, MAX_VAR_KEY_INDEX);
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
        assert!(!nvse_version_satisfied("vv6"));
        assert!(!nvse_version_satisfied("+6"));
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

    #[test]
    fn rejects_unsafe_save_file_and_ini_path_escapes() {
        let base = Path::new("mcm-config-root");
        let empty_var = McmJsonVar {
            form: None,
            aux_var: None,
            key: 0,
            config_ini: Some("Main:Val".into()),
            ini_path: None,
            global: None,
            ui_trait: None,
            num_var: None,
            default: 0.0,
            has_default: false,
        };

        // Safe relative names (including subfolders with `/` or `\`) are accepted on both read
        // and write path resolvers.
        assert_eq!(
            ini_read_target_path(base, Some("DemoMenu_Config.ini"), &empty_var),
            Some(base.join("DemoMenu_Config.ini"))
        );
        assert_eq!(
            ini_write_target_path(base, Some("DemoMenu_Config.ini"), &empty_var),
            Some(base.join("DemoMenu_Config.ini"))
        );
        assert_eq!(
            ini_read_target_path(base, Some(r"sub\DemoMenu_Config.ini"), &empty_var),
            Some(base.join("sub").join("DemoMenu_Config.ini"))
        );
        assert_eq!(
            ini_write_target_path(base, Some(r"sub\DemoMenu_Config.ini"), &empty_var),
            Some(base.join("sub").join("DemoMenu_Config.ini"))
        );

        let unsafe_paths = [
            "../../../escape.ini",
            r"..\..\escape.ini",
            "sub/../../escape.ini",
            "..",
            ".",
            "./DemoMenu_Config.ini",
            "/etc/passwd",
            r"\Windows\win.ini",
            r"\\server\share\x.ini",
            r"\\?\C:\x.ini",
            "C:/Windows/win.ini",
            r"C:\Windows\win.ini",
            "C:relative.ini",
            "x.ini:stream",
            "x\0.ini",
            "NUL.ini",
            "COM1.ini",
            "trailing.",
            "trailing ",
            "",
            "///",
        ];

        for bad in unsafe_paths {
            assert_eq!(
                ini_read_target_path(base, Some(bad), &empty_var),
                None,
                "saveFile {bad:?} should be rejected on read"
            );
            assert_eq!(
                ini_write_target_path(base, Some(bad), &empty_var),
                None,
                "saveFile {bad:?} should be rejected on write"
            );
            let mut bad_override = empty_var.clone();
            bad_override.ini_path = Some(bad.into());
            // Non-empty unsafe iniPath must fail closed instead of falling back to saveFile.
            if !bad.trim().is_empty() {
                assert_eq!(
                    ini_read_target_path(base, Some("DemoMenu_Config.ini"), &bad_override),
                    None,
                    "iniPath {bad:?} should fail closed on read without falling back to saveFile"
                );
                assert_eq!(
                    ini_write_target_path(base, Some("DemoMenu_Config.ini"), &bad_override),
                    None,
                    "iniPath {bad:?} should fail closed on write without falling back to saveFile"
                );
            }
        }
    }

    #[test]
    fn write_ini_f64_preserves_non_utf8_and_utf8_bytes_and_line_endings() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-ini-bytes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let ini_crlf = tmp.join("Mixed.ini");
        let original = b"; caf\xe9 comment\r\n; utf8 \xe2\x98\x85 note\r\n[Main]\r\nfKeep=1.5\r\nfTarget=2.0\r\n";
        std::fs::write(&ini_crlf, original).unwrap();

        write_ini_f64(&ini_crlf, "Main:fTarget", 3.25, 2).unwrap();
        let after_update = std::fs::read(&ini_crlf).unwrap();
        assert_eq!(
            after_update,
            b"; caf\xe9 comment\r\n; utf8 \xe2\x98\x85 note\r\n[Main]\r\nfKeep=1.5\r\nfTarget=3.25\r\n"
        );

        write_ini_f64(&ini_crlf, "Main:fAdded", 7.0, 0).unwrap();
        let after_insert = std::fs::read(&ini_crlf).unwrap();
        assert_eq!(
            after_insert,
            b"; caf\xe9 comment\r\n; utf8 \xe2\x98\x85 note\r\n[Main]\r\nfKeep=1.5\r\nfTarget=3.25\r\nfAdded=7\r\n"
        );

        // LF file with BOM and no trailing newline keeps raw bytes and adds a separator cleanly.
        let ini_lf = tmp.join("NoEofNewline.ini");
        std::fs::write(&ini_lf, b"\xef\xbb\xbf; caf\xe9 comment\n[Main]\nfKeep=1.5\nfTarget=2.0").unwrap();
        write_ini_f64(&ini_lf, "Main:fTarget", 4.5, 1).unwrap();
        assert_eq!(
            std::fs::read(&ini_lf).unwrap(),
            b"\xef\xbb\xbf; caf\xe9 comment\n[Main]\nfKeep=1.5\nfTarget=4.5\n"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn write_ini_f64_propagates_non_not_found_read_errors() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-ini-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let err = write_ini_f64(&tmp, "Main:fTarget", 3.0, 0).expect_err("directory path must fail");
        assert_ne!(err.kind(), std::io::ErrorKind::NotFound);
        assert!(tmp.is_dir());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn read_ini_f64_and_cache_read_non_utf8_ini() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-ini-read-latin1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let ini_path = tmp.join("Win1252.ini");
        std::fs::write(&ini_path, b"; caf\xe9 header\n[Main]\nLabel=Ren\xe9\nfTarget=12.75\n").unwrap();

        assert_eq!(read_ini_f64(&ini_path, "Main:fTarget"), Some(12.75));
        assert_eq!(read_ini_f64(&ini_path, "Main:Missing"), None);

        let mut cache = IniCache::default();
        assert_eq!(cache.read_f64(&ini_path, "Main:fTarget"), Some(12.75));
        assert_eq!(cache.load_count(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn write_ini_f64_refuses_game_folder() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let data = tmp.join("Data");
        let cfg = data.join("Config");
        std::fs::create_dir_all(&cfg).unwrap();
        let target = cfg.join("DemoMenu.ini");
        std::fs::write(&target, "[General]\nValue=1\n").unwrap();

        let res = write_ini_f64_checked(&target, "General:Value", 9.0, 0, Some(&tmp));
        assert!(res.is_err(), "write_ini_f64_checked must refuse paths inside the game folder");

        let traversal = cfg.join("..").join("Config").join("DemoMenu.ini");
        let res_dotdot = write_ini_f64_checked(&traversal, "General:Value", 9.0, 0, Some(&tmp));
        assert!(res_dotdot.is_err(), "write_ini_f64_checked must refuse unnormalized .. paths inside the game folder");

        #[cfg(windows)]
        {
            let diff_case = tmp.join("data").join("config").join("demomenu.ini");
            let res_case = write_ini_f64_checked(&diff_case, "General:Value", 9.0, 0, Some(&tmp));
            assert!(res_case.is_err(), "write_ini_f64_checked must refuse case-variant paths inside the game folder");
        }

        assert_eq!(std::fs::read_to_string(&target).unwrap(), "[General]\nValue=1\n");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discover_mcm_json_mods_loads_non_utf8_translation_ini() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-discover-latin1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mcm_dir = tmp.join("MCM");
        let trans_dir = mcm_dir.join("Translations");
        std::fs::create_dir_all(&trans_dir).unwrap();

        std::fs::write(
            mcm_dir.join("DemoMenu.json"),
            r#"{"modName":"DemoMenu","displayName":"$modDisplayName","description":"$desc","submenus":{}}"#,
        )
        .unwrap();
        std::fs::write(
            trans_dir.join("DemoMenu.ini"),
            b"[Translations]\n$modDisplayName=Caf\xe9 Menu\n$desc=Pr\xe9f\xe9rence \x80\n",
        )
        .unwrap();
        // Invalid UTF-8 JSON file must be skipped cleanly instead of panicking or dropping DemoMenu.
        std::fs::write(mcm_dir.join("BadUtf8.json"), b"{\xff}").unwrap();

        let mods = discover_mcm_json_mods(&tmp);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].mod_name, "DemoMenu");
        assert_eq!(mods[0].display_name, "Café Menu");
        assert_eq!(mods[0].description, "Préférence €");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn confined_under_root_allows_contained_paths_and_rejects_outside_or_symlink_escapes() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-confine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("Config");
        let outside = tmp.join("Outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let inside = root.join("sub").join("Mod.ini");
        assert_eq!(confined_under_root(&root, &inside), Some(inside));
        assert_eq!(confined_under_root(&root, &outside.join("Escape.ini")), None);

        // If the OS/environment permits creating symlinks, verify:
        // - Writing through a symlink (`ini_write_target_path` / `confined_under_root`) is REFUSED.
        // - Reading through a symlink (`ini_read_target_path` / `IniCache`) is ALLOWED (Vortex/MO2/Linux).
        let link = root.join("escape_link");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&outside, &link).is_ok();
        if linked {
            std::fs::write(outside.join("LinkedRead.ini"), b"[Main]\nV=77\n").unwrap();
            let var = McmJsonVar {
                form: None,
                aux_var: None,
                key: 0,
                config_ini: Some("Main:V".into()),
                ini_path: Some("escape_link/LinkedRead.ini".into()),
                global: None,
                ui_trait: None,
                num_var: None,
                default: 0.0,
                has_default: false,
            };
            assert_eq!(
                ini_write_target_path(&root, None, &var),
                None,
                "writing through a symlink must remain refused"
            );
            let read_path = ini_read_target_path(&root, None, &var)
                .expect("reading through a symlinked mod folder must be allowed");
            let mut cache = IniCache::default();
            assert_eq!(cache.read_f64(&read_path, "Main:V"), Some(77.0));
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rollback_ini_tx_respects_guard_and_preserves_external_changes() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-tx-rb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("Config");
        let protected_game = tmp.join("GameInstall");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(protected_game.join("Data")).unwrap();

        // 1. Transaction-owned existing file whose bytes still match `written_bytes` rolls back.
        let owned_existing = root.join("OwnedExisting.ini");
        std::fs::write(&owned_existing, b"[Main]\nX=99\n").unwrap();
        // 2. Transaction-owned newly created file inside a created subdir rolls back + prunes dir.
        let created_dir = root.join("CreatedSub");
        std::fs::create_dir_all(&created_dir).unwrap();
        let owned_new = created_dir.join("OwnedNew.ini");
        std::fs::write(&owned_new, b"[Main]\nY=50\n").unwrap();
        // 3. Externally modified file must NOT be overwritten or removed by rollback!
        let external_mod = root.join("ExternalChanged.ini");
        std::fs::write(&external_mod, b"[Main]\nZ=external\n").unwrap();
        // 4. File inside protected game install must be refused by guard_ini_path on rollback!
        let guarded_file = protected_game.join("Data").join("Guarded.ini");
        std::fs::write(&guarded_file, b"[Main]\nG=1\n").unwrap();

        let written = vec![
            WrittenIniRecord {
                path: owned_existing.clone(),
                orig_bytes: Some(b"[Main]\nX=11\n".to_vec()),
                written_bytes: b"[Main]\nX=99\n".to_vec(),
            },
            WrittenIniRecord {
                path: owned_new.clone(),
                orig_bytes: None,
                written_bytes: b"[Main]\nY=50\n".to_vec(),
            },
            WrittenIniRecord {
                path: external_mod.clone(),
                orig_bytes: None,
                written_bytes: b"[Main]\nZ=tx_bytes\n".to_vec(),
            },
            WrittenIniRecord {
                path: guarded_file.clone(),
                orig_bytes: None,
                written_bytes: b"[Main]\nG=1\n".to_vec(),
            },
        ];

        rollback_ini_tx(
            Some(&root),
            Some(&protected_game),
            &written,
            std::slice::from_ref(&created_dir),
        );

        assert_eq!(std::fs::read(&owned_existing).unwrap(), b"[Main]\nX=11\n");
        assert!(!owned_new.exists(), "owned newly created file must be removed");
        assert!(!created_dir.exists(), "owned created empty dir must be removed");
        assert_eq!(
            std::fs::read(&external_mod).unwrap(),
            b"[Main]\nZ=external\n",
            "externally modified file must never be deleted or overwritten by rollback"
        );
        assert_eq!(
            std::fs::read(&guarded_file).unwrap(),
            b"[Main]\nG=1\n",
            "rollback must reject files outside config root"
        );

        // 5. Independently exercise `fnv_install::guard_write` when confinement PASSES
        //    (config root lies inside the synthetic protected game directory).
        let protected_data = protected_game.join("Data");
        assert_eq!(confined_under_root(&protected_data, &guarded_file), Some(guarded_file.clone()));
        rollback_ini_tx(
            Some(&protected_data),
            Some(&protected_game),
            std::slice::from_ref(&written[3]),
            &[],
        );
        assert_eq!(
            std::fs::read(&guarded_file).unwrap(),
            b"[Main]\nG=1\n",
            "guard_write alone must reject rollback inside protected game install"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn publish_ini_bytes_preserves_destination_and_cleans_temp_on_partial_write_fault() {
        use std::io::Write as _;

        let tmp = std::env::temp_dir().join(format!("nvf-mcm-partial-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("Config");
        std::fs::create_dir_all(&root).unwrap();

        let dest = root.join("Live.ini");
        let orig = b"; original untouched\n[Main]\nX=10\n";
        let updated = b"; original untouched\n[Main]\nX=99\n";
        std::fs::write(&dest, orig).unwrap();

        // Fault injection: write half the staged bytes into the temp file, then fail with StorageFull.
        let err = publish_ini_bytes_with(
            &dest,
            updated,
            ExpectedDiskState::Exact(orig),
            Some(&root),
            None,
            |file, data| {
                file.write_all(&data[..data.len() / 2])?;
                Err(std::io::Error::new(std::io::ErrorKind::StorageFull, "injected partial write"))
            },
        )
        .expect_err("injected partial write must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::StorageFull);
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            orig,
            "destination must NEVER be truncated when temp-file write fails partway through"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "failed publish must clean up its temp file");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn staged_ini_batch_aborts_on_external_conflict_between_stage_and_commit() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-stage-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("Config");
        std::fs::create_dir_all(&root).unwrap();

        // Case 1: existing file modified externally between staging and commit.
        let first = root.join("First.ini");
        let second = root.join("Second.ini");
        std::fs::write(&first, b"[Main]\nA=1\n").unwrap();
        std::fs::write(&second, b"[Main]\nB=2\n").unwrap();

        let mut batch = StagedIniBatch::new(Some(&root), None);
        batch.stage_write(&first, IniFallbackSeed::default(), "Main:A", 10.0, 0, true).unwrap();
        batch.stage_write(&second, IniFallbackSeed::default(), "Main:B", 20.0, 0, true).unwrap();

        // External edit arrives after staging but before commit.
        std::fs::write(&second, b"[Main]\nB=999\n").unwrap();
        assert!(batch.commit().is_err(), "commit must fail on external modification");
        assert_eq!(
            std::fs::read(&second).unwrap(),
            b"[Main]\nB=999\n",
            "external modification must not be overwritten"
        );
        assert_eq!(
            std::fs::read(&first).unwrap(),
            b"[Main]\nA=1\n",
            "earlier file in failed batch must roll back cleanly"
        );

        // Case 2: originally absent file created externally between staging and commit.
        let fresh = root.join("Fresh.ini");
        let mut batch2 = StagedIniBatch::new(Some(&root), None);
        batch2.stage_write(&first, IniFallbackSeed::default(), "Main:A", 11.0, 0, true).unwrap();
        batch2.stage_write(&fresh, IniFallbackSeed::default(), "Main:C", 30.0, 0, true).unwrap();

        std::fs::write(&fresh, b"[Main]\nC=external\n").unwrap();
        assert!(batch2.commit().is_err(), "commit must fail when absent file appears externally");
        assert_eq!(
            std::fs::read(&fresh).unwrap(),
            b"[Main]\nC=external\n",
            "externally created file must not be overwritten or deleted by rollback"
        );
        assert_eq!(std::fs::read(&first).unwrap(), b"[Main]\nA=1\n");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ini_cache_normalizes_windows_case_and_separators() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-win-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let upper = tmp.join("Settings.ini");
        std::fs::write(&upper, b"[Main]\nX=1\nY=2\n").unwrap();

        let mut cache = IniCache::default();
        assert_eq!(cache.read_f64(&upper, "Main:X"), Some(1.0));
        #[cfg(windows)]
        {
            let lower = tmp.join("settings.ini");
            let slash = PathBuf::from(lower.to_string_lossy().replace('\\', "/"));
            assert_eq!(cache.read_f64(&lower, "Main:Y"), Some(2.0));
            assert_eq!(cache.read_f64(&slash, "Main:X"), Some(1.0));
            assert_eq!(cache.load_count(), 1, "Windows case/separator spellings must share one cache entry");

            let mut batch = StagedIniBatch::new(Some(&tmp), None);
            batch.stage_write(&upper, IniFallbackSeed::default(), "Main:X", 42.0, 0, true).unwrap();
            batch.stage_write(&lower, IniFallbackSeed::default(), "Main:Y", 77.0, 0, true).unwrap();
            let committed = batch.commit().expect("deduped staged commit succeeds");
            for (p, k, v) in committed.cache_updates {
                cache.record_write(&p, &k, v);
            }
            assert_eq!(cache.read_f64(&upper, "Main:X"), Some(42.0));
            assert_eq!(cache.read_f64(&lower, "Main:X"), Some(42.0));
            assert_eq!(cache.read_f64(&lower, "Main:Y"), Some(77.0));
            assert_eq!(cache.read_f64(&slash, "Main:Y"), Some(77.0));
            assert_eq!(cache.load_count(), 1);
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn first_save_seeds_home_ini_from_fallback_data_config_preserving_untouched_keys() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-cow-seed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let fb_dir = tmp.join("DataConfig");
        let home_dir = tmp.join("HomeConfig");
        std::fs::create_dir_all(&fb_dir).unwrap();
        std::fs::create_dir_all(&home_dir).unwrap();

        let fb_ini = fb_dir.join("BigMod.ini");
        let home_ini = home_dir.join("BigMod.ini");
        let installed = b"; preserve comment\n[Main]\nKey01=1\nKey02=2\nKey03=3\n[Other]\nUntouched=99\n";
        std::fs::write(&fb_ini, installed).unwrap();

        // 1. Single-value write_ini_f64_checked_with_fallback copies installed fallback first.
        let written = write_ini_f64_checked_with_fallback(
            &home_ini,
            IniFallbackSeed {
                disk_path: Some(&fb_ini),
                vfs_rel: None,
            },
            "Main:Key02",
            25.0,
            0,
            None,
        )
        .expect("seeded first write succeeds");
        let text = String::from_utf8(written).unwrap();
        assert!(text.contains("; preserve comment"));
        assert!(text.contains("Key01=1"));
        assert!(text.contains("Key02=25"));
        assert!(text.contains("Key03=3"));
        assert!(text.contains("Untouched=99"));
        assert_eq!(std::fs::read(&fb_ini).unwrap(), installed, "Data/Config must stay untouched");

        // 2. StagedIniBatch first write also copies installed fallback and removes home copy on rollback.
        let home_ini2 = home_dir.join("MultiMod.ini");
        let fb_ini2 = fb_dir.join("MultiMod.ini");
        std::fs::write(&fb_ini2, installed).unwrap();
        let mut batch = StagedIniBatch::new(Some(&home_dir), None);
        batch
            .stage_write(
                &home_ini2,
                IniFallbackSeed {
                    disk_path: Some(&fb_ini2),
                    vfs_rel: None,
                },
                "Main:Key01",
                11.0,
                0,
                true,
            )
            .unwrap();
        let _committed = batch.commit().expect("seeded staged commit succeeds");
        let text2 = std::fs::read_to_string(&home_ini2).unwrap();
        assert!(text2.contains("Key01=11") && text2.contains("Key03=3") && text2.contains("Untouched=99"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn publish_ini_bytes_falls_back_to_create_new_when_hard_link_returns_permission_denied() {
        use std::io::Write as _;

        let tmp = std::env::temp_dir().join(format!("nvf-mcm-fat-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("Config");
        std::fs::create_dir_all(&root).unwrap();

        // Simulate Linux vfat/exfat returning EPERM (PermissionDenied) from hard_link.
        let dest = root.join("FatNew.ini");
        publish_ini_bytes_with_hooks(
            &dest,
            b"[Main]\nX=5\n",
            ExpectedDiskState::Absent,
            Some(&root),
            None,
            |f, b| {
                f.write_all(b)?;
                f.sync_all()
            },
            |_src, _dst| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated FAT EPERM on hard_link",
                ))
            },
        )
        .expect("PermissionDenied on hard_link must fall back to O_CREAT|O_EXCL when dest is absent");
        assert_eq!(std::fs::read(&dest).unwrap(), b"[Main]\nX=5\n");

        // If an external file appeared before the fallback, create_new atomically returns AlreadyExists!
        let conflict = root.join("FatConflict.ini");
        let err = publish_ini_bytes_with_hooks(
            &conflict,
            b"[Main]\nX=9\n",
            ExpectedDiskState::Absent,
            Some(&root),
            None,
            |f, b| {
                f.write_all(b)?;
                f.sync_all()
            },
            |_src, dst| {
                std::fs::write(dst, b"[Main]\nX=external\n").unwrap();
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated FAT EPERM after external creation",
                ))
            },
        )
        .expect_err("external creation before fallback create_new must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&conflict).unwrap(), b"[Main]\nX=external\n");

        // Simulate Windows FAT/exFAT ERROR_INVALID_FUNCTION (mapped to ErrorKind::Other).
        let win_fat = root.join("WinFatNew.ini");
        publish_ini_bytes_with_hooks(
            &win_fat,
            b"[Main]\nY=7\n",
            ExpectedDiskState::Absent,
            Some(&root),
            None,
            |f, b| {
                f.write_all(b)?;
                f.sync_all()
            },
            |_src, _dst| {
                Err(std::io::Error::other(
                    "simulated Windows FAT ERROR_INVALID_FUNCTION on hard_link",
                ))
            },
        )
        .expect("ErrorKind::Other on hard_link must fall back to O_CREAT|O_EXCL when dest is absent");
        assert_eq!(std::fs::read(&win_fat).unwrap(), b"[Main]\nY=7\n");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn nvse_plugins_sibling_savefile_and_option_image_string_parse() {
        let tmp = std::env::temp_dir().join(format!("nvf-mcm-nvse-sibling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let config_dir = tmp.join("Config");
        std::fs::create_dir_all(&config_dir).unwrap();

        let empty_var = McmJsonVar {
            form: None,
            aux_var: None,
            key: 0,
            config_ini: Some("Main:iExample".into()),
            ini_path: None,
            global: None,
            ui_trait: None,
            num_var: None,
            default: 2.0,
            has_default: true,
        };
        let target = ini_write_target_path(&config_dir, Some("../NVSE/Plugins/Example.ini"), &empty_var)
            .expect("sanctioned ../NVSE/Plugins sibling path must be allowed");
        assert_eq!(target, tmp.join("NVSE").join("Plugins").join("Example.ini"));
        assert_eq!(
            ini_vfs_config_rel(Some("../NVSE/Plugins/Example.ini"), &empty_var).as_deref(),
            Some("NVSE/Plugins/Example.ini")
        );
        // Arbitrary escapes, nested subdirectories, non-INI files, and empty stems are blocked.
        for bad in [
            "../escaped.ini",
            "../../NVSE/Plugins/Example.ini",
            "../NVSE/Plugins/../escaped.ini",
            "../NVSE/Other/Example.ini",
            "../NVSE/Plugins/sub/a.ini",
            "../NVSE/Plugins/foo.dll",
            "../NVSE/Plugins/foo.txt",
            "../NVSE/Plugins/.ini",
            "../NVSE/Plugins//Example.ini",
            "..//NVSE/Plugins/Example.ini",
            "../NVSE/Plugins/Example.ini/",
            "../NVSE/Plugins/Example.ini\\",
        ] {
            assert!(
                ini_write_target_path(&config_dir, Some(bad), &empty_var).is_none(),
                "must reject {bad}"
            );
            assert!(ini_vfs_config_rel(Some(bad), &empty_var).is_none(), "VFS must reject {bad}");
        }

        // Shared confined writer creates and updates sanctioned sibling INI, rejects escapes/game Data.
        let created = write_confined_ini_bytes(
            &config_dir,
            "../NVSE/Plugins/Example.ini",
            b"[Main]\niExample=2\n",
            None,
        )
        .expect("new sibling INI write must succeed");
        assert_eq!(created, tmp.join("NVSE").join("Plugins").join("Example.ini"));
        assert_eq!(std::fs::read(&created).unwrap(), b"[Main]\niExample=2\n");

        let updated = write_confined_ini_bytes(
            &config_dir,
            "../NVSE/Plugins/Example.ini",
            b"[Main]\niExample=4\n",
            None,
        )
        .expect("updating existing sibling INI must succeed");
        assert_eq!(updated, created);
        assert_eq!(std::fs::read(&updated).unwrap(), b"[Main]\niExample=4\n");

        for bad in [
            "../escaped.ini",
            "../NVSE/Plugins/sub/a.ini",
            "../NVSE/Plugins/bad.dll",
        ] {
            let err = write_confined_ini_bytes(&config_dir, bad, b"[Main]\nX=1\n", None)
                .expect_err("must reject unsafe sibling path");
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "bad={bad}");
        }

        let game_root = tmp.join("Game");
        let game_data_cfg = game_root.join("Data").join("Config");
        std::fs::create_dir_all(&game_data_cfg).unwrap();
        let err = write_confined_ini_bytes(
            &game_data_cfg,
            "../NVSE/Plugins/Example.ini",
            b"[Main]\nX=1\n",
            Some(&game_root),
        )
        .expect_err("must refuse writing inside game_root/Data");
        assert!(
            matches!(
                err.kind(),
                std::io::ErrorKind::Other | std::io::ErrorKind::PermissionDenied
            ),
            "unexpected error kind: {err:?}"
        );
        assert!(!game_root.join("Data").join("NVSE").join("Plugins").join("Example.ini").exists());

        let json = r#"{
            "modName": "SoftBodyDemo",
            "displayName": "SoftBody Demo",
            "saveFile": "../NVSE/Plugins/SoftBodyDemo.ini",
            "submenus": {
                "1": {
                    "listTitle": "Guide",
                    "active": 1,
                    "options": {
                        "1": {
                            "type": 0,
                            "enable": 1,
                            "title": "",
                            "image": { "filename": "Interface/Demo/Start.dds", "width": 720, "height": 504, "offsetX": 0, "offsetY": 0 }
                        },
                        "2": {
                            "type": 7,
                            "enable": 1,
                            "title": "Out of view",
                            "string": "Skipped"
                        }
                    }
                }
            }
        }"#;
        let parsed = parse_mcm_json(json, &BTreeMap::new()).expect("parse ok");
        assert_eq!(parsed.submenus.len(), 1);
        assert!(parsed.submenus[0].active);
        let img = parsed.submenus[0].options[0].image.as_ref().expect("image parsed");
        assert_eq!(img.filename, "Interface/Demo/Start.dds");
        assert_eq!((img.width, img.height), (720.0, 504.0));
        assert_eq!(parsed.submenus[0].options[1].static_string.as_deref(), Some("Skipped"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
