//! The state `nvse_settings` keeps in `Game`: plain data, apart from the functions that
//! work on it (#9648).

use std::collections::HashMap;

/// The mouse's look speed, lower case, and its value in an INI without it
/// [observed: 0.0020 in the game's own INI, `nvf_play::bindings`].
pub const MOUSE_SENSITIVITY: &str = "fmousesensitivity:controls";
const MOUSE_SENSITIVITY_DEFAULT: &str = "0.0020";

/// The INI settings, by lower-case "name:category", read on first use.
#[derive(Debug, Default, Clone)]
pub struct IniState {
    pub values: Option<HashMap<String, String>>,
    /// The files' `fMouseSensitivity` while a script's value is in its place
    /// ([`IniState::mouse_scale`]).
    pub mouse_from: Option<f64>,
}

impl IniState {
    /// The files are read again on the next use, so the session's changes go
    /// (con_RefreshINI).
    pub fn reload(&mut self) {
        self.values = None;
        self.mouse_from = None;
    }

    /// What a script's `fMouseSensitivity:Controls` makes of the mouse's look: its value
    /// over the files' one, so 1 until a script sets it and after it puts the old value
    /// back. The player's own sensitivity is NVForever's setting, not the game's INI, so
    /// scripts scale it rather than replace it [design]. That a change counts at once is a
    /// [hypothesis]: mods that slow the look for a while read the setting, set a multiple
    /// of it and divide it again after.
    pub fn mouse_scale(&self) -> f32 {
        let now = self.values.as_ref().and_then(|v| v.get(MOUSE_SENSITIVITY)).and_then(|s| s.parse::<f64>().ok());
        match (self.mouse_from, now) {
            (Some(from), Some(now)) if from > 0.0 && now.is_finite() => (now / from).max(0.0) as f32,
            _ => 1.0,
        }
    }

    pub fn values(&mut self, texts: &[String]) -> &mut HashMap<String, String> {
        self.values.get_or_insert_with(|| {
            let mut m = HashMap::new();
            for t in texts {
                parse(t, &mut m);
            }
            m.entry(MOUSE_SENSITIVITY.to_string()).or_insert_with(|| MOUSE_SENSITIVITY_DEFAULT.to_string());
            m
        })
    }
}

/// Every `key=value` of INI text under its section, as lower-case "key:section".
pub fn parse(text: &str, into: &mut HashMap<String, String>) {
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            section = rest.trim_end_matches(']').trim().to_ascii_lowercase();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            into.insert(format!("{}:{section}", k.trim().to_ascii_lowercase()), v.trim().to_string());
        }
    }
}
