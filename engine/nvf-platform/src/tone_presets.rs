//! Visual and tonemapping presets (#4690; docs/design/tonemapping-presets.md): shareable,
//! ENB-style looks for the main view laid on the world camera's tonemapping pass
//! ([`ColorGrading`] and, under linear-light tonemapping, [`Tonemapping`]), bloom/halation
//! (`post.rs`), and post/lens effects (`imagespace.rs`). An optional improvement over the
//! original, not the original game's behaviour [design].
//!
//! - **Default** is built in and carries Bevy's default grading, the rendering mode's own
//!   curve, neutral bloom/sharpening multipliers (`1.0` / `0.0`), and zero post effects, so
//!   vanilla, Enhanced, Physical lighting, and HDR output are unchanged to the bit.
//! - Additional built-in opt-in presets (`AgX Neutral`, `Mojave Filmic`, `Mojave Clarity`,
//!   `Desert Noir`) sit beside Default as opt-in choices on the `tonemap-preset` row and
//!   are never active by default.
//! - User presets are shareable TOML files (`format = 1`; 0.9.0's flat tonemapping files
//!   still load, except one named like a newer built-in) in `<NVForever home>\Tonemapping\` (read at the start;
//!   [`TonePreset::from_toml`]). Editing the active file on disk reloads it live without a
//!   restart (`watch_active_preset`), and **Toggle Visual Preset** (Controls > Additional
//!   Features, unbound by default) compares the active preset against Default live.
//! - The eye adaptation still applies: Bevy's auto exposure adds its exposure to the grading's
//!   [documented: engine/vendor/bevy_post_process/src/auto_exposure/auto_exposure.wesl,
//!   `view.color_grading.exposure += exposure`].

use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;
use bevy::render::view::{ColorGrading, ColorGradingSection};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The built-in default preset's name; a file of this name is left out.
pub const DEFAULT_NAME: &str = "Default";
/// Built-in opt-in preset: Bevy's AgX curve with neutral grading [design].
pub const AGX_NEUTRAL_NAME: &str = "AgX Neutral";
/// Built-in opt-in preset: AgX curve with warm golden Mojave highlight roll-off, dusty
/// desert shadow warmth, and subtle solar halation [design].
pub const MOJAVE_FILMIC_NAME: &str = "Mojave Filmic";
/// Built-in opt-in preset: crisp, cooler, lower-haze AgX desert daylight look with light
/// sharpening and restrained bloom [design, #7524].
pub const MOJAVE_CLARITY_NAME: &str = "Mojave Clarity";
/// Built-in opt-in preset: moody desaturated Blender Filmic western look with subtle lens
/// vignette, fine film grain, and atmospheric depth [design, #7524].
pub const DESERT_NOIR_NAME: &str = "Desert Noir";
/// All built-in preset names in settings-list order.
pub const BUILTIN_NAMES: [&str; 5] = [DEFAULT_NAME, AGX_NEUTRAL_NAME, MOJAVE_FILMIC_NAME, MOJAVE_CLARITY_NAME, DESERT_NOIR_NAME];
/// The file format this build reads and writes.
pub const FORMAT: i64 = 1;
/// Soft character caps for optional metadata strings [design].
pub const AUTHOR_MAX_CHARS: usize = 120;
pub const DESCRIPTION_MAX_CHARS: usize = 400;
/// The ranges of the values (docs/design/tonemapping-presets.md) [design].
pub const EXPOSURE_RANGE: (f32, f32) = (-3.0, 3.0);
pub const CONTRAST_RANGE: (f32, f32) = (0.5, 1.5);
pub const HIGHLIGHTS_RANGE: (f32, f32) = (0.0, 1.0);
pub const TEMPERATURE_RANGE: (f32, f32) = (-0.5, 0.5);
pub const TINT_RANGE: (f32, f32) = (-0.5, 0.5);
pub const POST_SATURATION_RANGE: (f32, f32) = (0.0, 2.0);
pub const SECTION_SATURATION_RANGE: (f32, f32) = (0.0, 2.0);
pub const SECTION_GAMMA_RANGE: (f32, f32) = (0.5, 2.0);
pub const SECTION_GAIN_RANGE: (f32, f32) = (0.25, 2.0);
pub const SECTION_LIFT_RANGE: (f32, f32) = (-0.25, 0.25);
pub const BLOOM_INTENSITY_RANGE: (f32, f32) = (0.0, 3.0);
pub const BLOOM_THRESHOLD_RANGE: (f32, f32) = (-0.5, 1.0);
pub const BLOOM_HALATION_RANGE: (f32, f32) = (0.0, 0.7);
pub const SHARPENING_RANGE: (f32, f32) = (0.0, 2.0);
pub const WARMTH_RANGE: (f32, f32) = (-1.0, 1.0);
pub const VIGNETTE_RANGE: (f32, f32) = (0.0, 1.0);
pub const FILM_GRAIN_RANGE: (f32, f32) = (0.0, 1.0);
pub const IMAGESPACE_TINT_RANGE: (f32, f32) = (0.0, 1.0);
pub const SPLIT_TONE_STRENGTH_RANGE: (f32, f32) = (0.0, 1.0);
pub const SPLIT_TONE_BALANCE_RANGE: (f32, f32) = (-1.0, 1.0);
pub const LIGHTING_SCALE_RANGE: (f32, f32) = (0.0, 3.0);
pub const AO_SCALE_RANGE: (f32, f32) = (0.0, 2.0);
pub const ADAPT_EV_BIAS_RANGE: (f32, f32) = (-2.0, 2.0);
pub const ADAPT_SPEED_RANGE: (f32, f32) = (0.1, 4.0);
pub const FOG_DENSITY_RANGE: (f32, f32) = (0.0, 3.0);
pub const HAZE_SCALE_RANGE: (f32, f32) = (0.0, 3.0);
pub const SKY_SATURATION_RANGE: (f32, f32) = (0.0, 2.0);
pub const SHAFTS_SCALE_RANGE: (f32, f32) = (0.0, 3.0);
/// Sun elevation boundaries (degrees) for smooth ENB-style night / sunset / day lighting
/// blending: <= -6° is full night, -6°..+4° blends night into sunrise/sunset, +4°..+18°
/// blends sunrise/sunset into full day [design].
pub const NIGHT_TO_SUNSET_LO_DEG: f32 = -6.0;
pub const NIGHT_TO_SUNSET_HI_DEG: f32 = 4.0;
pub const SUNSET_TO_DAY_HI_DEG: f32 = 18.0;
/// How far the highlight roll-off lowers the highlights' gain at its most [design].
pub const HIGHLIGHTS_GAIN_DROP: f32 = 0.5;
/// Interval in real seconds between metadata checks for live reload of the active user
/// preset file (zero work when Default or a built-in preset is active) [design].
pub const HOT_RELOAD_POLL_SECS: f32 = 0.5;

/// Optional tonemapper curve override carried by a preset [design].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresetCurve {
    /// Keep the rendering mode's own curve (display clip in display-value mode, Tony McMapface
    /// under Physical lighting).
    #[default]
    Default,
    /// Bevy's Tony McMapface 3D LUT (active under Physical lighting or `NVF_TONEMAP=tony`).
    TonyMcMapface,
    /// Bevy's vendored AgX 3D LUT (`AgX-default_contrast.ktx2`) [documented:
    /// engine/vendor/bevy_core_pipeline/src/tonemapping/mod.rs, `TonemappingLuts`].
    AgX,
    /// Bevy's vendored Blender Filmic 3D LUT (`Blender_-11_12.ktx2`) [documented:
    /// engine/vendor/bevy_core_pipeline/src/tonemapping/mod.rs, `TonemappingLuts`].
    BlenderFilmic,
}

impl PresetCurve {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::TonyMcMapface => "tony_mc_mapface",
            Self::AgX => "agx",
            Self::BlenderFilmic => "blender_filmic",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "tony_mc_mapface" | "tonymcmapface" => Ok(Self::TonyMcMapface),
            "agx" => Ok(Self::AgX),
            "blender_filmic" | "blenderfilmic" => Ok(Self::BlenderFilmic),
            other => Err(format!("unknown curve {other:?} (expected default, tony_mc_mapface, agx, or blender_filmic)")),
        }
    }

    /// Bevy's [`Tonemapping`] component for the world camera.
    ///
    /// When `linear_tonemap` is false (display-value mode, where `lights.rs` patches
    /// `TONEMAP_METHOD_TONY_MC_MAPFACE` to `GAME_CLIP` in SDR or `GAME_HDR` in HDR), the
    /// camera stays on `Tonemapping::TonyMcMapface` so display-encoded frames are never
    /// double-curved by a linear-HDR 3D LUT and `GAME_HDR`'s >1.0 headroom stays intact.
    pub fn effective_bevy(self, linear_tonemap: bool) -> Tonemapping {
        if !linear_tonemap {
            return Tonemapping::TonyMcMapface;
        }
        match self {
            Self::Default | Self::TonyMcMapface => Tonemapping::TonyMcMapface,
            Self::AgX => Tonemapping::AgX,
            Self::BlenderFilmic => Tonemapping::BlenderFilmic,
        }
    }

    /// Whether this curve override is held on the mode's own display clip because
    /// linear-light tonemapping is not active.
    pub fn held_by_display_mode(self, linear_tonemap: bool) -> bool {
        !linear_tonemap && self != Self::Default
    }
}

/// Optional per-section grading controls (`[grade.shadows]`, `[grade.midtones]`,
/// `[grade.highlights]`) laid on Bevy's [`ColorGradingSection`] [design].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SectionGrading {
    pub saturation: f32,
    pub gamma: f32,
    pub gain: f32,
    pub lift: f32,
}

impl Default for SectionGrading {
    fn default() -> Self {
        Self { saturation: 1.0, gamma: 1.0, gain: 1.0, lift: 0.0 }
    }
}

impl SectionGrading {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    fn apply_to(self, section: &mut ColorGradingSection, contrast: f32, gain_scale: f32) {
        section.saturation = self.saturation;
        section.contrast = contrast;
        section.gamma = self.gamma;
        section.gain = self.gain * gain_scale;
        section.lift = self.lift;
    }

    fn from_toml_table(table: &toml::Table, prefix: &str) -> Result<Self, String> {
        let d = Self::default();
        let val = |key: &str, default: f32, (lo, hi): (f32, f32)| -> Result<f32, String> {
            parse_clamped_f32(table.get(key), &format!("{prefix}.{key}"), default, (lo, hi))
        };
        Ok(Self {
            saturation: val("saturation", d.saturation, SECTION_SATURATION_RANGE)?,
            gamma: val("gamma", d.gamma, SECTION_GAMMA_RANGE)?,
            gain: val("gain", d.gain, SECTION_GAIN_RANGE)?,
            lift: val("lift", d.lift, SECTION_LIFT_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String, header: &str) {
        if self.is_default() {
            return;
        }
        let d = Self::default();
        out.push_str(&format!("\n[{header}]\n"));
        if self.saturation != d.saturation {
            out.push_str(&format!("saturation = {:?}\n", self.saturation));
        }
        if self.gamma != d.gamma {
            out.push_str(&format!("gamma = {:?}\n", self.gamma));
        }
        if self.gain != d.gain {
            out.push_str(&format!("gain = {:?}\n", self.gain));
        }
        if self.lift != d.lift {
            out.push_str(&format!("lift = {:?}\n", self.lift));
        }
    }
}

/// Resolved bloom and halation controls for one period (day, sunset, night, or interior),
/// passed to `post.rs` [design, #7524]. All defaults (`intensity = 1.0, threshold = 0.0,
/// halation = 0.0`) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomSlot {
    /// Multiplier on active HDR light glow and enhanced bloom strength (0..=3; 1 = unchanged).
    pub intensity: f32,
    /// Additive offset on the enhanced bloom's threshold (-0.5..=1.0; 0 = unchanged).
    pub threshold: f32,
    /// Low-frequency boost added to HDR light glow for wider halation (0..=0.7; 0 = unchanged).
    pub halation: f32,
}

impl Default for BloomSlot {
    fn default() -> Self {
        Self { intensity: 1.0, threshold: 0.0, halation: 0.0 }
    }
}

impl BloomSlot {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }
}

/// Optional per-period overrides on `[bloom]` (`[bloom.exterior.*]`, `[bloom.interior]`)
/// [design, #7524]. Any `None` field inherits from the base `[bloom]` table.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BloomOverride {
    pub intensity: Option<f32>,
    pub threshold: Option<f32>,
    pub halation: Option<f32>,
}

impl BloomOverride {
    pub const NONE: Self = Self { intensity: None, threshold: None, halation: None };

    pub fn is_empty(self) -> bool {
        self.intensity.is_none() && self.threshold.is_none() && self.halation.is_none()
    }

    fn or(self, fallback: Self) -> Self {
        Self {
            intensity: self.intensity.or(fallback.intensity),
            threshold: self.threshold.or(fallback.threshold),
            halation: self.halation.or(fallback.halation),
        }
    }

    fn from_toml_table(table: &toml::Table, prefix: &str) -> Result<Self, String> {
        Ok(Self {
            intensity: parse_optional_clamped_f32(table.get("intensity"), &format!("{prefix}.intensity"), BLOOM_INTENSITY_RANGE)?,
            threshold: parse_optional_clamped_f32(table.get("threshold"), &format!("{prefix}.threshold"), BLOOM_THRESHOLD_RANGE)?,
            halation: parse_optional_clamped_f32(table.get("halation"), &format!("{prefix}.halation"), BLOOM_HALATION_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String, header: &str) {
        if self.is_empty() {
            return;
        }
        out.push_str(&format!("\n[{header}]\n"));
        if let Some(v) = self.intensity {
            out.push_str(&format!("intensity = {:?}\n", v));
        }
        if let Some(v) = self.threshold {
            out.push_str(&format!("threshold = {:?}\n", v));
        }
        if let Some(v) = self.halation {
            out.push_str(&format!("halation = {:?}\n", v));
        }
    }
}

/// Optional bloom and halation controls (`[bloom]`, plus optional `[bloom.exterior.{day,sunset,night}]`
/// and `[bloom.interior]` overrides) laid on `post.rs` [design, #7524].
/// All defaults (`intensity = 1.0, threshold = 0.0, halation = 0.0`, no overrides) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomPreset {
    /// Base multiplier on active HDR light glow and enhanced bloom strength (0..=3; 1 = unchanged).
    pub intensity: f32,
    /// Base additive offset on the enhanced bloom's threshold (-0.5..=1.0; 0 = unchanged).
    pub threshold: f32,
    /// Base low-frequency boost added to HDR light glow for wider halation (0..=0.7; 0 = unchanged).
    pub halation: f32,
    pub day: BloomOverride,
    pub sunset: BloomOverride,
    pub night: BloomOverride,
    pub interior: BloomOverride,
}

impl Default for BloomPreset {
    fn default() -> Self {
        Self {
            intensity: 1.0,
            threshold: 0.0,
            halation: 0.0,
            day: BloomOverride::NONE,
            sunset: BloomOverride::NONE,
            night: BloomOverride::NONE,
            interior: BloomOverride::NONE,
        }
    }
}

impl BloomPreset {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    pub fn has_period_overrides(self) -> bool {
        !self.day.is_empty() || !self.sunset.is_empty() || !self.night.is_empty() || !self.interior.is_empty()
    }

    fn base_slot(self) -> BloomSlot {
        BloomSlot { intensity: self.intensity, threshold: self.threshold, halation: self.halation }
    }

    fn apply_override(self, ov: BloomOverride) -> BloomSlot {
        BloomSlot {
            intensity: ov.intensity.unwrap_or(self.intensity),
            threshold: ov.threshold.unwrap_or(self.threshold),
            halation: ov.halation.unwrap_or(self.halation),
        }
    }

    /// Resolve active bloom controls for the current scene (`interior`, `sun_elevation_deg`).
    /// Returns exact `BloomSlot::default()` when neutral so `Default` is bit-identical.
    pub fn resolve(self, interior: bool, sun_elevation_deg: f32) -> BloomSlot {
        if self.is_default() {
            return BloomSlot::default();
        }
        if !self.has_period_overrides() {
            return self.base_slot();
        }
        if interior {
            return self.apply_override(self.interior);
        }
        let d = self.apply_override(self.day);
        let s = self.apply_override(self.sunset);
        let n = self.apply_override(self.night);
        if d == s && s == n {
            return d;
        }
        let (wd, ws, wn) = day_sunset_night_weights(sun_elevation_deg);
        BloomSlot {
            intensity: mix3(d.intensity, s.intensity, n.intensity, wd, ws, wn),
            threshold: mix3(d.threshold, s.threshold, n.threshold, wd, ws, wn),
            halation: mix3(d.halation, s.halation, n.halation, wd, ws, wn),
        }
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let d = Self::default();
        let intensity = parse_clamped_f32(table.get("intensity"), "bloom.intensity", d.intensity, BLOOM_INTENSITY_RANGE)?;
        let threshold = parse_clamped_f32(table.get("threshold"), "bloom.threshold", d.threshold, BLOOM_THRESHOLD_RANGE)?;
        let halation = parse_clamped_f32(table.get("halation"), "bloom.halation", d.halation, BLOOM_HALATION_RANGE)?;
        let (day, sunset, night, interior) =
            parse_period_overrides(table, "bloom", BloomOverride::from_toml_table, BloomOverride::or)?;
        Ok(Self { intensity, threshold, halation, day, sunset, night, interior })
    }

    fn append_toml(self, out: &mut String) {
        let d = Self::default();
        if self.intensity != d.intensity || self.threshold != d.threshold || self.halation != d.halation {
            out.push_str("\n[bloom]\n");
            if self.intensity != d.intensity {
                out.push_str(&format!("intensity = {:?}\n", self.intensity));
            }
            if self.threshold != d.threshold {
                out.push_str(&format!("threshold = {:?}\n", self.threshold));
            }
            if self.halation != d.halation {
                out.push_str(&format!("halation = {:?}\n", self.halation));
            }
        }
        self.day.append_toml(out, "bloom.exterior.day");
        self.sunset.append_toml(out, "bloom.exterior.sunset");
        self.night.append_toml(out, "bloom.exterior.night");
        self.interior.append_toml(out, "bloom.interior");
    }
}

/// Optional post / lens controls (`[post]`) laid on `post.rs` (sharpening) and
/// `imagespace.rs` (`imagespace.wesl::photo_look` and base `IMGS` tint) [design].
/// All defaults (`sharpening = 1.0, warmth = 0.0, vignette = 0.0, film_grain = 0.0,
/// imagespace_tint = 1.0`) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostPreset {
    /// Multiplier on active CAS sharpening strength (0..=2; 1 = unchanged; skipped under FSR RCAS).
    pub sharpening: f32,
    /// Post-grade warmth (-1 cool blue to +1 warm orange; 0 = unchanged).
    pub warmth: f32,
    /// Edge darkening towards the corners (0..=1; 0 = off).
    pub vignette: f32,
    /// Animated fine film grain (0..=1; 0 = off).
    pub film_grain: f32,
    /// Multiplier on the base `IMGS` image-space colour tint amount before gameplay `IMAD`
    /// modifiers compose on top (0..=1; 1 = unchanged, 0 = base tint removed) [design, #7524].
    pub imagespace_tint: f32,
}

impl Default for PostPreset {
    fn default() -> Self {
        Self { sharpening: 1.0, warmth: 0.0, vignette: 0.0, film_grain: 0.0, imagespace_tint: 1.0 }
    }
}

impl PostPreset {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    /// The `[warmth, vignette, film_grain]` triple layered into `ImageSpaceGrade.photo`.
    pub fn finish(self) -> [f32; 3] {
        [self.warmth, self.vignette, self.film_grain]
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let d = Self::default();
        Ok(Self {
            sharpening: parse_clamped_f32(table.get("sharpening"), "post.sharpening", d.sharpening, SHARPENING_RANGE)?,
            warmth: parse_clamped_f32(table.get("warmth"), "post.warmth", d.warmth, WARMTH_RANGE)?,
            vignette: parse_clamped_f32(table.get("vignette"), "post.vignette", d.vignette, VIGNETTE_RANGE)?,
            film_grain: parse_clamped_f32(table.get("film_grain"), "post.film_grain", d.film_grain, FILM_GRAIN_RANGE)?,
            imagespace_tint: parse_clamped_f32(table.get("imagespace_tint"), "post.imagespace_tint", d.imagespace_tint, IMAGESPACE_TINT_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String) {
        if self.is_default() {
            return;
        }
        let d = Self::default();
        out.push_str("\n[post]\n");
        if self.sharpening != d.sharpening {
            out.push_str(&format!("sharpening = {:?}\n", self.sharpening));
        }
        if self.warmth != d.warmth {
            out.push_str(&format!("warmth = {:?}\n", self.warmth));
        }
        if self.vignette != d.vignette {
            out.push_str(&format!("vignette = {:?}\n", self.vignette));
        }
        if self.film_grain != d.film_grain {
            out.push_str(&format!("film_grain = {:?}\n", self.film_grain));
        }
        if self.imagespace_tint != d.imagespace_tint {
            out.push_str(&format!("imagespace_tint = {:?}\n", self.imagespace_tint));
        }
    }
}

/// Optional split-toning controls (`[split_tone]`) laid on `imagespace.rs` /
/// `imagespace.wesl` [design, #7524]: luminance-preserving shadow and highlight RGB tints
/// applied after `IMGS` grading and before VATS / `IMAD` fades / letterbox, leaving Pip-Boy
/// screen pixels untouched. Defaults (`shadows_strength = 0.0, highlights_strength = 0.0`)
/// are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitTonePreset {
    /// Shadow tint RGB in `0..=1` (also accepts `"#RRGGBB"` hex on read; `[1, 1, 1]` neutral).
    pub shadows: [f32; 3],
    /// Shadow tint blend strength (`0..=1`; `0` off).
    pub shadows_strength: f32,
    /// Highlight tint RGB in `0..=1` (also accepts `"#RRGGBB"` hex on read; `[1, 1, 1]` neutral).
    pub highlights: [f32; 3],
    /// Highlight tint blend strength (`0..=1`; `0` off).
    pub highlights_strength: f32,
    /// Pivot balance between shadows and highlights (`-1..=1`; `0` pivots at mid-grey `0.5`,
    /// negative expands highlights deeper, positive expands shadows higher).
    pub balance: f32,
}

impl Default for SplitTonePreset {
    fn default() -> Self {
        Self { shadows: [1.0, 1.0, 1.0], shadows_strength: 0.0, highlights: [1.0, 1.0, 1.0], highlights_strength: 0.0, balance: 0.0 }
    }
}

impl SplitTonePreset {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    /// Whether either shadow or highlight tint has non-zero strength (drives shader skip).
    pub fn is_active(self) -> bool {
        self.shadows_strength > 0.0 || self.highlights_strength > 0.0
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let d = Self::default();
        Ok(Self {
            shadows: parse_rgb(table.get("shadows"), "split_tone.shadows", d.shadows)?,
            shadows_strength: parse_clamped_f32(table.get("shadows_strength"), "split_tone.shadows_strength", d.shadows_strength, SPLIT_TONE_STRENGTH_RANGE)?,
            highlights: parse_rgb(table.get("highlights"), "split_tone.highlights", d.highlights)?,
            highlights_strength: parse_clamped_f32(table.get("highlights_strength"), "split_tone.highlights_strength", d.highlights_strength, SPLIT_TONE_STRENGTH_RANGE)?,
            balance: parse_clamped_f32(table.get("balance"), "split_tone.balance", d.balance, SPLIT_TONE_BALANCE_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String) {
        if self.is_default() {
            return;
        }
        let d = Self::default();
        out.push_str("\n[split_tone]\n");
        if self.shadows != d.shadows {
            out.push_str(&format!("shadows = [{:?}, {:?}, {:?}]\n", self.shadows[0], self.shadows[1], self.shadows[2]));
        }
        if self.shadows_strength != d.shadows_strength {
            out.push_str(&format!("shadows_strength = {:?}\n", self.shadows_strength));
        }
        if self.highlights != d.highlights {
            out.push_str(&format!("highlights = [{:?}, {:?}, {:?}]\n", self.highlights[0], self.highlights[1], self.highlights[2]));
        }
        if self.highlights_strength != d.highlights_strength {
            out.push_str(&format!("highlights_strength = {:?}\n", self.highlights_strength));
        }
        if self.balance != d.balance {
            out.push_str(&format!("balance = {:?}\n", self.balance));
        }
    }
}

/// Parses an RGB colour from `[r, g, b]` (each clamped to `0..=1`) or a 6-digit hex string
/// (`"#RRGGBB"` or `"RRGGBB"`).
fn parse_rgb(value: Option<&toml::Value>, label: &str, default: [f32; 3]) -> Result<[f32; 3], String> {
    match value {
        None => Ok(default),
        Some(toml::Value::Array(arr)) if arr.len() == 3 => {
            let mut rgb = [0.0f32; 3];
            for (i, item) in arr.iter().enumerate() {
                rgb[i] = match item {
                    toml::Value::Float(f) if f.is_finite() => (*f as f32).clamp(0.0, 1.0),
                    toml::Value::Integer(n) => (*n as f32).clamp(0.0, 1.0),
                    _ => return Err(format!("{label}[{i}] is not a number")),
                };
            }
            Ok(rgb)
        }
        Some(toml::Value::Array(_)) => Err(format!("{label} must have 3 RGB values")),
        Some(toml::Value::String(s)) => {
            let hex = s.trim();
            let hex = hex.strip_prefix('#').unwrap_or(hex);
            if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("{label} hex colour must be 6 hex digits (#RRGGBB)"));
            }
            let ch = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).map(|v| f32::from(v) / 255.0);
            match (ch(0..2), ch(2..4), ch(4..6)) {
                (Ok(r), Ok(g), Ok(b)) => Ok([r, g, b]),
                _ => Err(format!("{label} is not a valid hex colour")),
            }
        }
        Some(_) => Err(format!("{label} must be [r, g, b] or \"#RRGGBB\"")),
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth partition-of-unity weights `(day, sunset, night)` for an exterior sun elevation
/// in degrees [design]. Non-finite inputs fall back to `(1.0, 0.0, 0.0)`.
pub fn day_sunset_night_weights(sun_elevation_deg: f32) -> (f32, f32, f32) {
    if !sun_elevation_deg.is_finite() {
        return (1.0, 0.0, 0.0);
    }
    let night = 1.0 - smoothstep(NIGHT_TO_SUNSET_LO_DEG, NIGHT_TO_SUNSET_HI_DEG, sun_elevation_deg);
    let day = smoothstep(NIGHT_TO_SUNSET_HI_DEG, SUNSET_TO_DAY_HI_DEG, sun_elevation_deg);
    let sunset = (1.0 - night - day).max(0.0);
    (day, sunset, night)
}

fn mix3(a: f32, b: f32, c: f32, w_day: f32, w_sunset: f32, w_night: f32) -> f32 {
    if a == b && b == c {
        a
    } else {
        a * w_day + b * w_sunset + c * w_night
    }
}

/// Optional per-period exposure overrides (`[tonemapping.exterior.{day,sunset,night}]` and
/// `[tonemapping.interior]` `exposure = ...`) [design, #7524]. Any `None` inherits the
/// preset's base `exposure`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExposurePeriods {
    pub day: Option<f32>,
    pub sunset: Option<f32>,
    pub night: Option<f32>,
    pub interior: Option<f32>,
}

impl ExposurePeriods {
    pub fn is_empty(self) -> bool {
        self.day.is_none() && self.sunset.is_none() && self.night.is_none() && self.interior.is_none()
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let parse_one = |t: &toml::Table, prefix: &str| {
            parse_optional_clamped_f32(t.get("exposure"), &format!("{prefix}.exposure"), EXPOSURE_RANGE)
        };
        let (day, sunset, night, interior) =
            parse_period_overrides(table, "tonemapping", parse_one, Option::or)?;
        Ok(Self { day, sunset, night, interior })
    }

    fn append_toml(self, out: &mut String) {
        for (header, val) in [
            ("tonemapping.exterior.day", self.day),
            ("tonemapping.exterior.sunset", self.sunset),
            ("tonemapping.exterior.night", self.night),
            ("tonemapping.interior", self.interior),
        ] {
            if let Some(v) = val {
                out.push_str(&format!("\n[{header}]\nexposure = {:?}\n", v));
            }
        }
    }
}

/// Direct, sky, ambient, ambient-occlusion, and placed point/spot-light multipliers for one
/// period (exterior day, sunrise/sunset, night, or interior) [design, #7524]. All defaults
/// (`1.0`) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightingSlot {
    /// Direct sun/moon (or interior directional) illuminance multiplier (0..=3; 1 = unchanged).
    pub sun: f32,
    /// Sky dome brightness & exterior physical IBL multiplier (0..=3; 1 = unchanged).
    pub sky: f32,
    /// Ambient light & physical IBL multiplier (0..=3; 1 = unchanged).
    pub ambient: f32,
    /// Ambient occlusion strength multiplier (0..=2; 1 = unchanged; respects AO off switch).
    pub ao: f32,
    /// Placed LIGH point/spot light intensity multiplier (0..=3; 1 = unchanged) [design, #7524].
    pub point_lights: f32,
}

impl Default for LightingSlot {
    fn default() -> Self {
        Self { sun: 1.0, sky: 1.0, ambient: 1.0, ao: 1.0, point_lights: 1.0 }
    }
}

impl LightingSlot {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    fn from_toml_table(table: &toml::Table, prefix: &str, base: Self) -> Result<Self, String> {
        Ok(Self {
            sun: parse_clamped_f32(table.get("sun"), &format!("{prefix}.sun"), base.sun, LIGHTING_SCALE_RANGE)?,
            sky: parse_clamped_f32(table.get("sky"), &format!("{prefix}.sky"), base.sky, LIGHTING_SCALE_RANGE)?,
            ambient: parse_clamped_f32(table.get("ambient"), &format!("{prefix}.ambient"), base.ambient, LIGHTING_SCALE_RANGE)?,
            ao: parse_clamped_f32(table.get("ao"), &format!("{prefix}.ao"), base.ao, AO_SCALE_RANGE)?,
            point_lights: parse_clamped_f32(
                table.get("point_lights"),
                &format!("{prefix}.point_lights"),
                base.point_lights,
                LIGHTING_SCALE_RANGE,
            )?,
        })
    }

    fn append_toml(self, out: &mut String, header: &str) {
        if self.is_default() {
            return;
        }
        let d = Self::default();
        out.push_str(&format!("\n[{header}]\n"));
        if self.sun != d.sun {
            out.push_str(&format!("sun = {:?}\n", self.sun));
        }
        if self.sky != d.sky {
            out.push_str(&format!("sky = {:?}\n", self.sky));
        }
        if self.ambient != d.ambient {
            out.push_str(&format!("ambient = {:?}\n", self.ambient));
        }
        if self.ao != d.ao {
            out.push_str(&format!("ao = {:?}\n", self.ao));
        }
        if self.point_lights != d.point_lights {
            out.push_str(&format!("point_lights = {:?}\n", self.point_lights));
        }
    }
}

/// Time-of-day and interior/exterior lighting multipliers (`[lighting]`,
/// `[lighting.exterior.day]`, `[lighting.exterior.sunset]`, `[lighting.exterior.night]`,
/// `[lighting.interior]`) [design].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LightingPreset {
    pub day: LightingSlot,
    pub sunset: LightingSlot,
    pub night: LightingSlot,
    pub interior: LightingSlot,
}

impl LightingPreset {
    pub fn is_default(self) -> bool {
        self.day.is_default() && self.sunset.is_default() && self.night.is_default() && self.interior.is_default()
    }

    /// Resolve active multipliers for the current scene (`interior`, `sun_elevation_deg`).
    /// Returns exact `LightingSlot::default()` when neutral so `Default` is bit-identical.
    pub fn resolve(self, interior: bool, sun_elevation_deg: f32) -> LightingSlot {
        if self.is_default() {
            return LightingSlot::default();
        }
        if interior {
            return self.interior;
        }
        if self.day == self.sunset && self.sunset == self.night {
            return self.day;
        }
        let (w_day, w_sunset, w_night) = day_sunset_night_weights(sun_elevation_deg);
        LightingSlot {
            sun: mix3(self.day.sun, self.sunset.sun, self.night.sun, w_day, w_sunset, w_night),
            sky: mix3(self.day.sky, self.sunset.sky, self.night.sky, w_day, w_sunset, w_night),
            ambient: mix3(self.day.ambient, self.sunset.ambient, self.night.ambient, w_day, w_sunset, w_night),
            ao: mix3(self.day.ao, self.sunset.ao, self.night.ao, w_day, w_sunset, w_night),
            point_lights: mix3(self.day.point_lights, self.sunset.point_lights, self.night.point_lights, w_day, w_sunset, w_night),
        }
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let base = LightingSlot::from_toml_table(table, "lighting", LightingSlot::default())?;
        let ext_table = match table.get("exterior") {
            None => None,
            Some(toml::Value::Table(t)) => Some(t),
            Some(_) => return Err("lighting.exterior is not a table".into()),
        };
        let ext_base = match ext_table {
            Some(t) => LightingSlot::from_toml_table(t, "lighting.exterior", base)?,
            None => base,
        };
        let ext_slot = |key: &str| -> Result<LightingSlot, String> {
            let Some(et) = ext_table else { return Ok(ext_base) };
            match et.get(key) {
                None => Ok(ext_base),
                Some(toml::Value::Table(t)) => LightingSlot::from_toml_table(t, &format!("lighting.exterior.{key}"), ext_base),
                Some(_) => Err(format!("lighting.exterior.{key} is not a table")),
            }
        };
        let interior = match table.get("interior") {
            None => base,
            Some(toml::Value::Table(t)) => LightingSlot::from_toml_table(t, "lighting.interior", base)?,
            Some(_) => return Err("lighting.interior is not a table".into()),
        };
        Ok(Self { day: ext_slot("day")?, sunset: ext_slot("sunset")?, night: ext_slot("night")?, interior })
    }

    fn append_toml(self, out: &mut String) {
        self.day.append_toml(out, "lighting.exterior.day");
        self.sunset.append_toml(out, "lighting.exterior.sunset");
        self.night.append_toml(out, "lighting.exterior.night");
        self.interior.append_toml(out, "lighting.interior");
    }
}

/// Resolved eye-adaptation controls for one period, passed to `eye_adapt.rs` [design, #7524].
/// Defaults (`ev_bias = 0.0, speed = 1.0`) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptationSlot {
    /// EV bias added to the eye-adaptation target luminance (-2..=2 EV; 0 = unchanged).
    pub ev_bias: f32,
    /// Multiplier on eye-adaptation speed (0.1..=4; 1 = unchanged).
    pub speed: f32,
}

impl Default for AdaptationSlot {
    fn default() -> Self {
        Self { ev_bias: 0.0, speed: 1.0 }
    }
}

/// Optional per-period overrides on `[adaptation]` (`[adaptation.exterior.*]`,
/// `[adaptation.interior]`) [design, #7524].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AdaptationOverride {
    pub ev_bias: Option<f32>,
    pub speed: Option<f32>,
}

impl AdaptationOverride {
    pub const NONE: Self = Self { ev_bias: None, speed: None };

    pub fn is_empty(self) -> bool {
        self.ev_bias.is_none() && self.speed.is_none()
    }

    fn or(self, fallback: Self) -> Self {
        Self { ev_bias: self.ev_bias.or(fallback.ev_bias), speed: self.speed.or(fallback.speed) }
    }

    fn from_toml_table(table: &toml::Table, prefix: &str) -> Result<Self, String> {
        Ok(Self {
            ev_bias: parse_optional_clamped_f32(table.get("ev_bias"), &format!("{prefix}.ev_bias"), ADAPT_EV_BIAS_RANGE)?,
            speed: parse_optional_clamped_f32(table.get("speed"), &format!("{prefix}.speed"), ADAPT_SPEED_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String, header: &str) {
        if self.is_empty() {
            return;
        }
        out.push_str(&format!("\n[{header}]\n"));
        if let Some(v) = self.ev_bias {
            out.push_str(&format!("ev_bias = {:?}\n", v));
        }
        if let Some(v) = self.speed {
            out.push_str(&format!("speed = {:?}\n", v));
        }
    }
}

/// Optional eye-adaptation controls (`[adaptation]`, plus optional `[adaptation.exterior.*]`
/// and `[adaptation.interior]` overrides) laid on `eye_adapt.rs` [design, #7524].
/// Defaults (`ev_bias = 0.0, speed = 1.0`, no overrides) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptationPreset {
    /// Base EV bias added to the eye-adaptation target luminance (-2..=2 EV; 0 = unchanged).
    pub ev_bias: f32,
    /// Base multiplier on eye-adaptation speed (0.1..=4; 1 = unchanged).
    pub speed: f32,
    pub day: AdaptationOverride,
    pub sunset: AdaptationOverride,
    pub night: AdaptationOverride,
    pub interior: AdaptationOverride,
}

impl Default for AdaptationPreset {
    fn default() -> Self {
        Self {
            ev_bias: 0.0,
            speed: 1.0,
            day: AdaptationOverride::NONE,
            sunset: AdaptationOverride::NONE,
            night: AdaptationOverride::NONE,
            interior: AdaptationOverride::NONE,
        }
    }
}

impl AdaptationPreset {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    pub fn has_period_overrides(self) -> bool {
        !self.day.is_empty() || !self.sunset.is_empty() || !self.night.is_empty() || !self.interior.is_empty()
    }

    fn base_slot(self) -> AdaptationSlot {
        AdaptationSlot { ev_bias: self.ev_bias, speed: self.speed }
    }

    fn apply_override(self, ov: AdaptationOverride) -> AdaptationSlot {
        AdaptationSlot { ev_bias: ov.ev_bias.unwrap_or(self.ev_bias), speed: ov.speed.unwrap_or(self.speed) }
    }

    /// Resolve active adaptation controls for the current scene (`interior`, `sun_elevation_deg`).
    /// Returns exact `AdaptationSlot::default()` when neutral so `Default` is bit-identical.
    pub fn resolve(self, interior: bool, sun_elevation_deg: f32) -> AdaptationSlot {
        if self.is_default() {
            return AdaptationSlot::default();
        }
        if !self.has_period_overrides() {
            return self.base_slot();
        }
        if interior {
            return self.apply_override(self.interior);
        }
        let d = self.apply_override(self.day);
        let s = self.apply_override(self.sunset);
        let n = self.apply_override(self.night);
        if d == s && s == n {
            return d;
        }
        let (wd, ws, wn) = day_sunset_night_weights(sun_elevation_deg);
        AdaptationSlot {
            ev_bias: mix3(d.ev_bias, s.ev_bias, n.ev_bias, wd, ws, wn),
            speed: mix3(d.speed, s.speed, n.speed, wd, ws, wn),
        }
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let d = Self::default();
        let ev_bias = parse_clamped_f32(table.get("ev_bias"), "adaptation.ev_bias", d.ev_bias, ADAPT_EV_BIAS_RANGE)?;
        let speed = parse_clamped_f32(table.get("speed"), "adaptation.speed", d.speed, ADAPT_SPEED_RANGE)?;
        let (day, sunset, night, interior) =
            parse_period_overrides(table, "adaptation", AdaptationOverride::from_toml_table, AdaptationOverride::or)?;
        Ok(Self { ev_bias, speed, day, sunset, night, interior })
    }

    fn append_toml(self, out: &mut String) {
        let d = Self::default();
        if self.ev_bias != d.ev_bias || self.speed != d.speed {
            out.push_str("\n[adaptation]\n");
            if self.ev_bias != d.ev_bias {
                out.push_str(&format!("ev_bias = {:?}\n", self.ev_bias));
            }
            if self.speed != d.speed {
                out.push_str(&format!("speed = {:?}\n", self.speed));
            }
        }
        self.day.append_toml(out, "adaptation.exterior.day");
        self.sunset.append_toml(out, "adaptation.exterior.sunset");
        self.night.append_toml(out, "adaptation.exterior.night");
        self.interior.append_toml(out, "adaptation.interior");
    }
}

/// Resolved atmosphere multipliers for one period, passed to `sky.rs`, `haze.rs`, `shafts.rs`,
/// `medium_air_light.rs`, `aerial.rs`, `physical_aerial.rs`, `underwater.rs`, and
/// `volumetric_clouds.rs` [design, #7524]. All defaults (`1.0`) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtmosphereSlot {
    /// Fog density multiplier (0..=3; 0 clears fog, 1 unchanged, >1 brings fog closer).
    pub fog_density: f32,
    /// Desert haze density multiplier (0..=3; 1 unchanged; respects Desert haze switch).
    pub haze: f32,
    /// Sky dome saturation multiplier (0..=2; 1 unchanged; outdoors).
    pub sky_saturation: f32,
    /// Light shafts and volumetric light strength multiplier (0..=3; 1 unchanged; respects switches).
    pub shafts: f32,
}

impl Default for AtmosphereSlot {
    fn default() -> Self {
        Self { fog_density: 1.0, haze: 1.0, sky_saturation: 1.0, shafts: 1.0 }
    }
}

/// Optional per-period overrides on `[atmosphere]` (`[atmosphere.exterior.*]`,
/// `[atmosphere.interior]`) [design, #7524].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AtmosphereOverride {
    pub fog_density: Option<f32>,
    pub haze: Option<f32>,
    pub sky_saturation: Option<f32>,
    pub shafts: Option<f32>,
}

impl AtmosphereOverride {
    pub const NONE: Self = Self { fog_density: None, haze: None, sky_saturation: None, shafts: None };

    pub fn is_empty(self) -> bool {
        self.fog_density.is_none() && self.haze.is_none() && self.sky_saturation.is_none() && self.shafts.is_none()
    }

    fn or(self, fallback: Self) -> Self {
        Self {
            fog_density: self.fog_density.or(fallback.fog_density),
            haze: self.haze.or(fallback.haze),
            sky_saturation: self.sky_saturation.or(fallback.sky_saturation),
            shafts: self.shafts.or(fallback.shafts),
        }
    }

    fn from_toml_table(table: &toml::Table, prefix: &str) -> Result<Self, String> {
        Ok(Self {
            fog_density: parse_optional_clamped_f32(table.get("fog_density"), &format!("{prefix}.fog_density"), FOG_DENSITY_RANGE)?,
            haze: parse_optional_clamped_f32(table.get("haze"), &format!("{prefix}.haze"), HAZE_SCALE_RANGE)?,
            sky_saturation: parse_optional_clamped_f32(table.get("sky_saturation"), &format!("{prefix}.sky_saturation"), SKY_SATURATION_RANGE)?,
            shafts: parse_optional_clamped_f32(table.get("shafts"), &format!("{prefix}.shafts"), SHAFTS_SCALE_RANGE)?,
        })
    }

    fn append_toml(self, out: &mut String, header: &str) {
        if self.is_empty() {
            return;
        }
        out.push_str(&format!("\n[{header}]\n"));
        if let Some(v) = self.fog_density {
            out.push_str(&format!("fog_density = {:?}\n", v));
        }
        if let Some(v) = self.haze {
            out.push_str(&format!("haze = {:?}\n", v));
        }
        if let Some(v) = self.sky_saturation {
            out.push_str(&format!("sky_saturation = {:?}\n", v));
        }
        if let Some(v) = self.shafts {
            out.push_str(&format!("shafts = {:?}\n", v));
        }
    }
}

/// Optional atmosphere controls (`[atmosphere]`, plus optional `[atmosphere.exterior.*]` and
/// `[atmosphere.interior]` overrides) laid on `sky.rs`, `haze.rs`, `shafts.rs`, and
/// `medium_air_light.rs` [design, #7524]. All defaults (`1.0`, no overrides) are exact no-ops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtmospherePreset {
    /// Base fog density multiplier (0..=3; 0 clears fog, 1 unchanged, >1 brings fog closer).
    pub fog_density: f32,
    /// Base desert haze density multiplier (0..=3; 1 unchanged; respects Desert haze switch).
    pub haze: f32,
    /// Base sky dome saturation multiplier (0..=2; 1 unchanged; outdoors).
    pub sky_saturation: f32,
    /// Base light shafts and volumetric light strength multiplier (0..=3; 1 unchanged; respects switches).
    pub shafts: f32,
    pub day: AtmosphereOverride,
    pub sunset: AtmosphereOverride,
    pub night: AtmosphereOverride,
    pub interior: AtmosphereOverride,
}

impl Default for AtmospherePreset {
    fn default() -> Self {
        Self {
            fog_density: 1.0,
            haze: 1.0,
            sky_saturation: 1.0,
            shafts: 1.0,
            day: AtmosphereOverride::NONE,
            sunset: AtmosphereOverride::NONE,
            night: AtmosphereOverride::NONE,
            interior: AtmosphereOverride::NONE,
        }
    }
}

impl AtmospherePreset {
    pub fn is_default(self) -> bool {
        self == Self::default()
    }

    pub fn has_period_overrides(self) -> bool {
        !self.day.is_empty() || !self.sunset.is_empty() || !self.night.is_empty() || !self.interior.is_empty()
    }

    fn base_slot(self) -> AtmosphereSlot {
        AtmosphereSlot { fog_density: self.fog_density, haze: self.haze, sky_saturation: self.sky_saturation, shafts: self.shafts }
    }

    fn apply_override(self, ov: AtmosphereOverride) -> AtmosphereSlot {
        AtmosphereSlot {
            fog_density: ov.fog_density.unwrap_or(self.fog_density),
            haze: ov.haze.unwrap_or(self.haze),
            sky_saturation: ov.sky_saturation.unwrap_or(self.sky_saturation),
            shafts: ov.shafts.unwrap_or(self.shafts),
        }
    }

    /// Resolve active atmosphere multipliers for the current scene (`interior`, `sun_elevation_deg`).
    /// Returns exact `AtmosphereSlot::default()` when neutral so `Default` is bit-identical.
    pub fn resolve(self, interior: bool, sun_elevation_deg: f32) -> AtmosphereSlot {
        if self.is_default() {
            return AtmosphereSlot::default();
        }
        if !self.has_period_overrides() {
            return self.base_slot();
        }
        if interior {
            return self.apply_override(self.interior);
        }
        let d = self.apply_override(self.day);
        let s = self.apply_override(self.sunset);
        let n = self.apply_override(self.night);
        if d == s && s == n {
            return d;
        }
        let (wd, ws, wn) = day_sunset_night_weights(sun_elevation_deg);
        AtmosphereSlot {
            fog_density: mix3(d.fog_density, s.fog_density, n.fog_density, wd, ws, wn),
            haze: mix3(d.haze, s.haze, n.haze, wd, ws, wn),
            sky_saturation: mix3(d.sky_saturation, s.sky_saturation, n.sky_saturation, wd, ws, wn),
            shafts: mix3(d.shafts, s.shafts, n.shafts, wd, ws, wn),
        }
    }

    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let d = Self::default();
        let fog_density = parse_clamped_f32(table.get("fog_density"), "atmosphere.fog_density", d.fog_density, FOG_DENSITY_RANGE)?;
        let haze = parse_clamped_f32(table.get("haze"), "atmosphere.haze", d.haze, HAZE_SCALE_RANGE)?;
        let sky_saturation = parse_clamped_f32(table.get("sky_saturation"), "atmosphere.sky_saturation", d.sky_saturation, SKY_SATURATION_RANGE)?;
        let shafts = parse_clamped_f32(table.get("shafts"), "atmosphere.shafts", d.shafts, SHAFTS_SCALE_RANGE)?;
        let (day, sunset, night, interior) =
            parse_period_overrides(table, "atmosphere", AtmosphereOverride::from_toml_table, AtmosphereOverride::or)?;
        Ok(Self { fog_density, haze, sky_saturation, shafts, day, sunset, night, interior })
    }

    fn append_toml(self, out: &mut String) {
        let d = Self::default();
        if self.fog_density != d.fog_density || self.haze != d.haze || self.sky_saturation != d.sky_saturation || self.shafts != d.shafts {
            out.push_str("\n[atmosphere]\n");
            if self.fog_density != d.fog_density {
                out.push_str(&format!("fog_density = {:?}\n", self.fog_density));
            }
            if self.haze != d.haze {
                out.push_str(&format!("haze = {:?}\n", self.haze));
            }
            if self.sky_saturation != d.sky_saturation {
                out.push_str(&format!("sky_saturation = {:?}\n", self.sky_saturation));
            }
            if self.shafts != d.shafts {
                out.push_str(&format!("shafts = {:?}\n", self.shafts));
            }
        }
        self.day.append_toml(out, "atmosphere.exterior.day");
        self.sunset.append_toml(out, "atmosphere.exterior.sunset");
        self.night.append_toml(out, "atmosphere.exterior.night");
        self.interior.append_toml(out, "atmosphere.interior");
    }
}

/// Optional 3D LUT grading (`[lut]`) applied by `lut.rs` (`lut.wesl`) after tonemapping
/// and before `ImageSpaceGrade` [design]. `file: None` or `strength == 0.0` is an exact no-op.
#[derive(Clone, Debug, PartialEq)]
pub struct LutPreset {
    /// Relative `.cube` path inside `<NVForever home>\Tonemapping\`, `/`-separated (checked
    /// by `lut::validate_lut_rel_path`, the same on every platform).
    pub file: Option<String>,
    /// Blend strength in `0..=1` (`0` off, `1` full LUT; defaults to `1.0` when `file` is set).
    pub strength: f32,
}

impl Default for LutPreset {
    fn default() -> Self {
        Self { file: None, strength: 1.0 }
    }
}

impl LutPreset {
    fn from_toml_table(table: &toml::Table) -> Result<Self, String> {
        let file = match table.get("file") {
            None => None,
            Some(toml::Value::String(s)) if s.trim().is_empty() => None,
            Some(toml::Value::String(s)) => Some(validate_lut_rel_path(s)?),
            Some(_) => return Err("lut.file is not text".into()),
        };
        let strength = parse_clamped_f32(table.get("strength"), "lut.strength", 1.0, (0.0, 1.0))?;
        Ok(Self { file, strength })
    }

    fn append_toml(&self, out: &mut String) {
        let Some(file) = &self.file else { return };
        let v = toml::Value::String(file.clone());
        out.push_str(&format!("\n[lut]\nfile = {v}\n"));
        if self.strength != 1.0 {
            out.push_str(&format!("strength = {:?}\n", self.strength));
        }
    }
}

fn parse_clamped_f32(value: Option<&toml::Value>, label: &str, default: f32, (lo, hi): (f32, f32)) -> Result<f32, String> {
    match value {
        None => Ok(default),
        Some(toml::Value::Float(f)) if f.is_finite() => Ok((*f as f32).clamp(lo, hi)),
        Some(toml::Value::Integer(i)) => Ok((*i as f32).clamp(lo, hi)),
        Some(_) => Err(format!("{label} is not a number")),
    }
}

fn parse_optional_clamped_f32(value: Option<&toml::Value>, label: &str, (lo, hi): (f32, f32)) -> Result<Option<f32>, String> {
    match value {
        None => Ok(None),
        Some(toml::Value::Float(f)) if f.is_finite() => Ok(Some((*f as f32).clamp(lo, hi))),
        Some(toml::Value::Integer(i)) => Ok(Some((*i as f32).clamp(lo, hi))),
        Some(_) => Err(format!("{label} is not a number")),
    }
}

/// Parse optional `[<section>.exterior]` (inherited by `day`, `sunset`, `night`),
/// `[<section>.exterior.{day,sunset,night}]`, and `[<section>.interior]` override tables.
fn parse_period_overrides<T: Copy + Default>(
    table: &toml::Table,
    section: &str,
    parse: impl Fn(&toml::Table, &str) -> Result<T, String>,
    merge: impl Fn(T, T) -> T,
) -> Result<(T, T, T, T), String> {
    let ext_table = match table.get("exterior") {
        None => None,
        Some(toml::Value::Table(t)) => Some(t),
        Some(_) => return Err(format!("{section}.exterior is not a table")),
    };
    let ext_base = match ext_table {
        Some(t) => parse(t, &format!("{section}.exterior"))?,
        None => T::default(),
    };
    let ext_slot = |key: &str| -> Result<T, String> {
        let Some(et) = ext_table else { return Ok(ext_base) };
        match et.get(key) {
            None => Ok(ext_base),
            Some(toml::Value::Table(t)) => Ok(merge(parse(t, &format!("{section}.exterior.{key}"))?, ext_base)),
            Some(_) => Err(format!("{section}.exterior.{key} is not a table")),
        }
    };
    let interior = match table.get("interior") {
        None => T::default(),
        Some(toml::Value::Table(t)) => parse(t, &format!("{section}.interior"))?,
        Some(_) => return Err(format!("{section}.interior is not a table")),
    };
    Ok((ext_slot("day")?, ext_slot("sunset")?, ext_slot("night")?, interior))
}

fn parse_optional_text(value: Option<&toml::Value>, label: &str, max_chars: usize) -> Result<Option<String>, String> {
    match value {
        None => Ok(None),
        Some(toml::Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.chars().take(max_chars).collect()))
            }
        }
        Some(_) => Err(format!("{label} is not text")),
    }
}

/// Built-in Mojave Filmic bloom defaults.
const MOJAVE_FILMIC_BLOOM: BloomPreset = BloomPreset {
    intensity: 1.08,
    threshold: 0.0,
    halation: 0.15,
    day: BloomOverride::NONE,
    sunset: BloomOverride::NONE,
    night: BloomOverride::NONE,
    interior: BloomOverride::NONE,
};

/// Copyable per-frame subset of a [`TonePreset`] read by rendering systems without heap
/// allocation or `String` cloning.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SceneVisualValues {
    pub bloom: BloomPreset,
    pub post: PostPreset,
    pub split_tone: SplitTonePreset,
    pub lighting: LightingPreset,
    pub adaptation: AdaptationPreset,
    pub atmosphere: AtmospherePreset,
}

/// The tonemapping values: in `[tonemapping]`, or at the top level (0.9.0's place).
const TONEMAPPING_KEYS: &[&str] = &["curve", "exposure", "contrast", "highlights", "temperature", "tint", "post_saturation"];
/// Keys allowed in `[tonemapping.exterior.*]` and `[tonemapping.interior]`.
const TONEMAPPING_PERIOD_KEYS: &[&str] = &["exposure"];
/// The metadata keys, top level only.
const METADATA_KEYS: &[&str] = &["format", "name", "author", "description"];
const SECTION_KEYS: &[&str] = &["saturation", "gamma", "gain", "lift"];
/// The keys of every `[bloom…]` table.
const BLOOM_KEYS: &[&str] = &["intensity", "threshold", "halation"];
/// The multipliers of every `[lighting…]` table.
const LIGHTING_KEYS: &[&str] = &["sun", "sky", "ambient", "ao", "point_lights"];
/// The keys of every `[adaptation…]` table.
const ADAPTATION_KEYS: &[&str] = &["ev_bias", "speed"];
/// The keys of every `[atmosphere…]` table.
const ATMOSPHERE_KEYS: &[&str] = &["fog_density", "haze", "sky_saturation", "shafts"];
/// The tables a preset file may hold, by dotted path, and the keys each takes. A table this
/// build reads is one line here; a path that is the start of another (`grade`) is a plain
/// holder of tables.
const KNOWN_TABLES: &[(&str, &[&str])] = &[
    ("tonemapping", TONEMAPPING_KEYS),
    ("tonemapping.exterior", TONEMAPPING_PERIOD_KEYS),
    ("tonemapping.exterior.day", TONEMAPPING_PERIOD_KEYS),
    ("tonemapping.exterior.sunset", TONEMAPPING_PERIOD_KEYS),
    ("tonemapping.exterior.night", TONEMAPPING_PERIOD_KEYS),
    ("tonemapping.interior", TONEMAPPING_PERIOD_KEYS),
    ("grade.shadows", SECTION_KEYS),
    ("grade.midtones", SECTION_KEYS),
    ("grade.highlights", SECTION_KEYS),
    ("bloom", BLOOM_KEYS),
    ("bloom.exterior", BLOOM_KEYS),
    ("bloom.exterior.day", BLOOM_KEYS),
    ("bloom.exterior.sunset", BLOOM_KEYS),
    ("bloom.exterior.night", BLOOM_KEYS),
    ("bloom.interior", BLOOM_KEYS),
    ("post", &["sharpening", "warmth", "vignette", "film_grain", "imagespace_tint"]),
    ("split_tone", &["shadows", "shadows_strength", "highlights", "highlights_strength", "balance"]),
    ("lighting", LIGHTING_KEYS),
    ("lighting.exterior", LIGHTING_KEYS),
    ("lighting.exterior.day", LIGHTING_KEYS),
    ("lighting.exterior.sunset", LIGHTING_KEYS),
    ("lighting.exterior.night", LIGHTING_KEYS),
    ("lighting.interior", LIGHTING_KEYS),
    ("adaptation", ADAPTATION_KEYS),
    ("adaptation.exterior", ADAPTATION_KEYS),
    ("adaptation.exterior.day", ADAPTATION_KEYS),
    ("adaptation.exterior.sunset", ADAPTATION_KEYS),
    ("adaptation.exterior.night", ADAPTATION_KEYS),
    ("adaptation.interior", ADAPTATION_KEYS),
    ("atmosphere", ATMOSPHERE_KEYS),
    ("atmosphere.exterior", ATMOSPHERE_KEYS),
    ("atmosphere.exterior.day", ATMOSPHERE_KEYS),
    ("atmosphere.exterior.sunset", ATMOSPHERE_KEYS),
    ("atmosphere.exterior.night", ATMOSPHERE_KEYS),
    ("atmosphere.interior", ATMOSPHERE_KEYS),
    ("lut", &["file", "strength"]),
];

/// The keys and tables of a preset file this build does not read, as dotted paths
/// (`grade.shadow`, `Bloom`, `bloom.intesity`), in the parsed table's order. An unknown
/// table is named once, not its contents, so a newer build's whole section costs one name.
pub fn unknown_keys(table: &toml::Table) -> Vec<String> {
    fn walk(table: &toml::Table, path: &str, out: &mut Vec<String>) {
        let own: &[&str] = KNOWN_TABLES.iter().find(|(p, _)| *p == path).map_or(&[] as &[&str], |(_, keys)| *keys);
        for (key, value) in table {
            let full = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
            let known_key = own.contains(&key.as_str()) || (path.is_empty() && (METADATA_KEYS.contains(&key.as_str()) || TONEMAPPING_KEYS.contains(&key.as_str())));
            if known_key {
                continue;
            }
            let holds_known = KNOWN_TABLES.iter().any(|(p, _)| *p == full || p.strip_prefix(full.as_str()).is_some_and(|rest| rest.starts_with('.')));
            match value {
                toml::Value::Table(t) if holds_known => walk(t, &full, out),
                // A known table's path holding a non-table is refused by the parser.
                _ if holds_known => {}
                _ => out.push(full),
            }
        }
    }
    let mut out = Vec::new();
    walk(table, "", &mut out);
    out
}

/// Log a preset file's unknown keys and tables, one line per file load (the file loads).
fn warn_unknown_keys(path: &Path, unknown: &[String]) {
    if !unknown.is_empty() {
        warn!(
            "tonemapping presets: {} has keys this build does not read, ignored (a typo, or made for a newer build): {}",
            path.display(),
            unknown.join(", ")
        );
    }
}

/// One shareable visual preset: metadata, tonemapping/grading, bloom/halation, and post
/// effects.
#[derive(Clone, Debug, PartialEq)]
pub struct TonePreset {
    pub name: String,
    /// Optional creator credit for shared presets.
    pub author: Option<String>,
    /// Optional short summary of the preset's look.
    pub description: Option<String>,
    /// Optional tonemapping curve (`default`, `tony_mc_mapface`, `agx`, `blender_filmic`).
    pub curve: PresetCurve,
    /// Exposure compensation in EV, before the curve.
    pub exposure: f32,
    /// Optional per-period exposure overrides (`[tonemapping.exterior.*]`,
    /// `[tonemapping.interior]`), inheriting [`Self::exposure`] when omitted [design, #7524].
    pub exposure_periods: ExposurePeriods,
    /// Contrast of shadows, midtones and highlights alike (1: none).
    pub contrast: f32,
    /// Highlight roll-off, 0 (none) to 1.
    pub highlights: f32,
    /// CIE x white-balance temperature offset (-0.5..=0.5; positive = warmer).
    pub temperature: f32,
    /// CIE y white-balance tint offset (-0.5..=0.5; positive = magenta, negative = green).
    pub tint: f32,
    /// Saturation applied after tonemapping (0..=2; 1: neutral).
    pub post_saturation: f32,
    /// Per-section grading overrides for shadows, midtones, and highlights.
    pub shadows: SectionGrading,
    pub midtones: SectionGrading,
    pub highlights_grade: SectionGrading,
    /// Optional bloom and halation scaling (`[bloom]`).
    pub bloom: BloomPreset,
    /// Optional sharpening, warmth, vignette, film grain, and base `IMGS` tint strength (`[post]`).
    pub post: PostPreset,
    /// Optional luminance-preserving shadow/highlight split-toning (`[split_tone]`).
    pub split_tone: SplitTonePreset,
    /// Optional time-of-day and interior/exterior lighting multipliers (`[lighting]`).
    pub lighting: LightingPreset,
    /// Optional eye-adaptation EV bias and speed multiplier (`[adaptation]`).
    pub adaptation: AdaptationPreset,
    /// Optional fog, haze, sky saturation, and light-shaft multipliers (`[atmosphere]`).
    pub atmosphere: AtmospherePreset,
    /// Optional `.cube` 3D LUT file and blend strength (`[lut]`).
    pub lut: LutPreset,
}

impl TonePreset {
    /// The built-in Default preset: no change to curve, grading, bloom, post, lighting,
    /// adaptation, atmosphere, or LUT.
    pub fn default_preset() -> Self {
        Self {
            name: DEFAULT_NAME.into(),
            author: None,
            description: None,
            curve: PresetCurve::Default,
            exposure: 0.0,
            exposure_periods: ExposurePeriods::default(),
            contrast: 1.0,
            highlights: 0.0,
            temperature: 0.0,
            tint: 0.0,
            post_saturation: 1.0,
            shadows: SectionGrading::default(),
            midtones: SectionGrading::default(),
            highlights_grade: SectionGrading::default(),
            bloom: BloomPreset::default(),
            post: PostPreset::default(),
            split_tone: SplitTonePreset::default(),
            lighting: LightingPreset::default(),
            adaptation: AdaptationPreset::default(),
            atmosphere: AtmospherePreset::default(),
            lut: LutPreset::default(),
        }
    }

    /// Built-in opt-in preset: Bevy's AgX curve with neutral grading, for AgX's highlight
    /// roll-off on the sun and bright light under Physical lighting [design]. Display-value
    /// sky layers use AgX's matching inverse curve (`lights.rs::active_tone_curve`,
    /// `tone_input.wesl`) so weather colours stay faithful [design, #7524].
    pub fn agx_neutral_preset() -> Self {
        Self {
            name: AGX_NEUTRAL_NAME.into(),
            description: Some("AgX curve with neutral grading: softer highlight roll-off.".into()),
            curve: PresetCurve::AgX,
            ..Self::default_preset()
        }
    }

    /// Built-in opt-in preset: AgX curve with subtle warm golden highlight roll-off, open
    /// desert shadow warmth, and gentle solar halation [design]. Keeps linear contrast at 1.0
    /// because Bevy's `ColorGradingSection::contrast` pivots around linear 0.5
    /// (`0.5 + (c - 0.5) * contrast`) [documented:
    /// engine/vendor/bevy_core_pipeline/src/tonemapping.wesl, `sectional_color_grading`],
    /// which crushes dark linear shadows above 1.0 [design].
    pub fn mojave_filmic_preset() -> Self {
        Self {
            name: MOJAVE_FILMIC_NAME.into(),
            description: Some("AgX curve with warm golden highlights, dusty desert shadow warmth, and gentle halation.".into()),
            curve: PresetCurve::AgX,
            exposure: 0.0,
            contrast: 1.0,
            highlights: 0.08,
            temperature: 0.018,
            tint: -0.006,
            post_saturation: 1.03,
            shadows: SectionGrading { saturation: 0.96, gamma: 1.02, gain: 1.0, lift: 0.002 },
            midtones: SectionGrading { saturation: 1.03, gamma: 1.0, gain: 1.0, lift: 0.0 },
            highlights_grade: SectionGrading { saturation: 0.95, gamma: 1.0, gain: 1.0, lift: 0.0 },
            bloom: MOJAVE_FILMIC_BLOOM,
            ..Self::default_preset()
        }
    }

    /// Built-in opt-in preset: crisp, cooler, lower-haze AgX desert daylight look with light
    /// sharpening and restrained bloom [design, #7524].
    pub fn mojave_clarity_preset() -> Self {
        Self {
            name: MOJAVE_CLARITY_NAME.into(),
            description: Some("Crisp, cooler AgX desert look with lighter haze, restrained bloom, and subtle sharpening.".into()),
            curve: PresetCurve::AgX,
            exposure: 0.0,
            contrast: 1.0,
            highlights: 0.04,
            temperature: -0.045,
            tint: 0.004,
            post_saturation: 1.04,
            shadows: SectionGrading { saturation: 0.98, gamma: 0.98, gain: 1.0, lift: 0.002 },
            midtones: SectionGrading { saturation: 1.04, gamma: 1.0, gain: 1.0, lift: 0.0 },
            highlights_grade: SectionGrading { saturation: 0.98, gamma: 1.0, gain: 1.0, lift: 0.0 },
            bloom: BloomPreset { intensity: 0.85, threshold: 0.05, halation: 0.0, ..BloomPreset::default() },
            post: PostPreset { sharpening: 1.25, warmth: -0.10, vignette: 0.0, film_grain: 0.0, imagespace_tint: 1.0 },
            atmosphere: AtmospherePreset { fog_density: 0.85, haze: 0.80, sky_saturation: 1.08, shafts: 1.0, ..AtmospherePreset::default() },
            ..Self::default_preset()
        }
    }

    /// Built-in opt-in preset: moody desaturated Blender Filmic western look with subtle lens
    /// vignette, fine film grain, richer night/interior contrast, and dramatic light shafts
    /// [design, #7524]. Keeps linear contrast at 1.0 so dark linear shadows are not crushed.
    pub fn desert_noir_preset() -> Self {
        Self {
            name: DESERT_NOIR_NAME.into(),
            description: Some("Moody desaturated Blender Filmic look with subtle vignette, fine film grain, and richer nights.".into()),
            curve: PresetCurve::BlenderFilmic,
            exposure: -0.06,
            contrast: 1.0,
            highlights: 0.12,
            temperature: -0.015,
            tint: 0.008,
            post_saturation: 0.82,
            shadows: SectionGrading { saturation: 0.85, gamma: 1.06, gain: 0.96, lift: -0.004 },
            midtones: SectionGrading { saturation: 0.92, gamma: 1.02, gain: 1.0, lift: 0.0 },
            highlights_grade: SectionGrading { saturation: 0.90, gamma: 1.0, gain: 1.04, lift: 0.0 },
            bloom: BloomPreset { intensity: 1.15, threshold: 0.05, halation: 0.22, ..BloomPreset::default() },
            post: PostPreset { sharpening: 1.0, warmth: -0.06, vignette: 0.18, film_grain: 0.08, imagespace_tint: 1.0 },
            lighting: LightingPreset {
                day: LightingSlot { sun: 1.05, sky: 0.95, ambient: 0.95, ao: 1.15, point_lights: 1.0 },
                sunset: LightingSlot { sun: 1.12, sky: 0.95, ambient: 0.90, ao: 1.15, point_lights: 1.0 },
                night: LightingSlot { sun: 0.95, sky: 0.85, ambient: 0.82, ao: 1.15, point_lights: 1.0 },
                interior: LightingSlot { sun: 1.0, sky: 1.0, ambient: 0.90, ao: 1.15, point_lights: 1.0 },
            },
            atmosphere: AtmospherePreset { fog_density: 1.05, haze: 1.10, sky_saturation: 0.90, shafts: 1.25, ..AtmospherePreset::default() },
            ..Self::default_preset()
        }
    }

    /// All built-in presets in settings-list order: `Default` first, then opt-in looks.
    pub fn builtins() -> [Self; 5] {
        [
            Self::default_preset(),
            Self::agx_neutral_preset(),
            Self::mojave_filmic_preset(),
            Self::mojave_clarity_preset(),
            Self::desert_noir_preset(),
        ]
    }

    /// The built-in presets, built once, for lookups that run every frame
    /// ([`TonePresets::effective_for_scene_ref`]) [design].
    fn builtins_static() -> &'static [Self; 5] {
        static BUILTINS: std::sync::LazyLock<[TonePreset; 5]> = std::sync::LazyLock::new(TonePreset::builtins);
        &BUILTINS
    }

    /// The built-in Default preset, built once.
    pub fn default_static() -> &'static Self {
        &Self::builtins_static()[0]
    }

    /// Whether `name` belongs to a built-in preset (case-insensitive).
    pub fn is_builtin_name(name: &str) -> bool {
        BUILTIN_NAMES.iter().any(|b| b.eq_ignore_ascii_case(name))
    }

    /// Resolve exposure compensation in EV for the current scene (`interior`,
    /// `sun_elevation_deg`), falling back to [`Self::exposure`] when no period override applies.
    pub fn resolve_exposure(&self, interior: bool, sun_elevation_deg: f32) -> f32 {
        if self.exposure_periods.is_empty() {
            return self.exposure;
        }
        if interior {
            return self.exposure_periods.interior.unwrap_or(self.exposure);
        }
        let d = self.exposure_periods.day.unwrap_or(self.exposure);
        let s = self.exposure_periods.sunset.unwrap_or(self.exposure);
        let n = self.exposure_periods.night.unwrap_or(self.exposure);
        let (wd, ws, wn) = day_sunset_night_weights(sun_elevation_deg);
        mix3(d, s, n, wd, ws, wn)
    }

    /// The grading the preset lays on the world camera. Default's is Bevy's default.
    pub fn grading(&self) -> ColorGrading {
        self.grading_with_exposure(self.exposure)
    }

    /// [`Self::grading`] with exposure resolved for `interior` and `sun_elevation_deg`.
    pub fn grading_at(&self, interior: bool, sun_elevation_deg: f32) -> ColorGrading {
        self.grading_with_exposure(self.resolve_exposure(interior, sun_elevation_deg))
    }

    fn grading_with_exposure(&self, exposure: f32) -> ColorGrading {
        let mut g = ColorGrading::default();
        g.global.exposure = exposure;
        g.global.temperature = self.temperature;
        g.global.tint = self.tint;
        g.global.post_saturation = self.post_saturation;
        self.shadows.apply_to(&mut g.shadows, self.contrast, 1.0);
        self.midtones.apply_to(&mut g.midtones, self.contrast, 1.0);
        let highlight_rolloff = 1.0 - HIGHLIGHTS_GAIN_DROP * self.highlights;
        self.highlights_grade.apply_to(&mut g.highlights, self.contrast, highlight_rolloff);
        g
    }

    /// The tonemapper component for the world camera (`linear_tonemap`: Physical lighting or
    /// `NVF_TONEMAP=tony`).
    pub fn effective_tonemapping(&self, linear_tonemap: bool) -> Tonemapping {
        self.curve.effective_bevy(linear_tonemap)
    }

    /// A preset file's text: `format`, `name`, optional metadata, the tonemapping values
    /// (top level, as 0.9.0 wrote and reads them, or in `[tonemapping]`), `[grade.*]`,
    /// `[bloom]`, and `[post]`. A value out of its range is held to it, a missing one takes
    /// Default's; the file's stem is the fallback name. Unknown keys and tables are ignored
    /// ([`Self::from_toml_checked`] names them).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_toml(text: &str, file_stem: &str) -> Result<Self, String> {
        Self::from_toml_checked(text, file_stem).map(|(p, _)| p)
    }

    /// [`Self::from_toml`], with the keys and tables the file has that this build does not
    /// know (dotted paths, [`unknown_keys`]): typos, or a newer build's sections.
    pub fn from_toml_checked(text: &str, file_stem: &str) -> Result<(Self, Vec<String>), String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        let preset = Self::from_table(&table, file_stem)?;
        Ok((preset, unknown_keys(&table)))
    }

    fn from_table(table: &toml::Table, file_stem: &str) -> Result<Self, String> {
        match table.get("format") {
            Some(toml::Value::Integer(FORMAT)) => {}
            Some(toml::Value::Integer(n)) => return Err(format!("format {n}, this build reads format {FORMAT}")),
            Some(_) => return Err("format is not a whole number".into()),
            None => return Err("no format line".into()),
        }
        let name = match table.get("name") {
            Some(toml::Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(toml::Value::String(_)) | None => file_stem.trim().to_string(),
            Some(_) => return Err("name is not text".into()),
        };
        if name.is_empty() {
            return Err("name is empty".into());
        }
        if name.eq_ignore_ascii_case(DEFAULT_NAME) {
            return Err(format!("the name {DEFAULT_NAME} is the built-in preset's"));
        }
        if let Some(builtin) = BUILTIN_NAMES[1..].iter().copied().find(|b| b.eq_ignore_ascii_case(&name)) {
            // Opt-in built-ins added after 0.9.0, which took files of these names: a file
            // that was the saved pick now resolves to the built-in, so the line says so.
            return Err(format!("the name {name} is now a built-in preset's; the built-in {builtin} is used for that name, not this file"));
        }
        let author = parse_optional_text(table.get("author"), "author", AUTHOR_MAX_CHARS)?;
        let description = parse_optional_text(table.get("description"), "description", DESCRIPTION_MAX_CHARS)?;

        let tone_table = match table.get("tonemapping") {
            None => None,
            Some(toml::Value::Table(t)) => Some(t),
            Some(_) => return Err("tonemapping is not a table".into()),
        };
        let grade_table = match table.get("grade") {
            None => None,
            Some(toml::Value::Table(t)) => Some(t),
            Some(_) => return Err("grade is not a table".into()),
        };
        let tone_get = |key: &str| -> Option<&toml::Value> {
            tone_table.and_then(|t| t.get(key)).or_else(|| table.get(key))
        };
        let curve = match tone_get("curve") {
            None => PresetCurve::Default,
            Some(toml::Value::String(s)) => PresetCurve::parse(s)?,
            Some(_) => return Err("curve is not text".into()),
        };
        let d = Self::default_preset();
        let value = |key: &str, default: f32, range: (f32, f32)| -> Result<f32, String> {
            parse_clamped_f32(tone_get(key), key, default, range)
        };
        let section = |key: &str| -> Result<SectionGrading, String> {
            let Some(gt) = grade_table else { return Ok(SectionGrading::default()) };
            match gt.get(key) {
                None => Ok(SectionGrading::default()),
                Some(toml::Value::Table(t)) => SectionGrading::from_toml_table(t, &format!("grade.{key}")),
                Some(_) => Err(format!("grade.{key} is not a table")),
            }
        };
        let bloom = match table.get("bloom") {
            None => BloomPreset::default(),
            Some(toml::Value::Table(t)) => BloomPreset::from_toml_table(t)?,
            Some(_) => return Err("bloom is not a table".into()),
        };
        let post = match table.get("post") {
            None => PostPreset::default(),
            Some(toml::Value::Table(t)) => PostPreset::from_toml_table(t)?,
            Some(_) => return Err("post is not a table".into()),
        };
        let split_tone = match table.get("split_tone") {
            None => SplitTonePreset::default(),
            Some(toml::Value::Table(t)) => SplitTonePreset::from_toml_table(t)?,
            Some(_) => return Err("split_tone is not a table".into()),
        };
        let lighting = match table.get("lighting") {
            None => LightingPreset::default(),
            Some(toml::Value::Table(t)) => LightingPreset::from_toml_table(t)?,
            Some(_) => return Err("lighting is not a table".into()),
        };
        let adaptation = match table.get("adaptation") {
            None => AdaptationPreset::default(),
            Some(toml::Value::Table(t)) => AdaptationPreset::from_toml_table(t)?,
            Some(_) => return Err("adaptation is not a table".into()),
        };
        let atmosphere = match table.get("atmosphere") {
            None => AtmospherePreset::default(),
            Some(toml::Value::Table(t)) => AtmospherePreset::from_toml_table(t)?,
            Some(_) => return Err("atmosphere is not a table".into()),
        };
        let exposure_periods = match tone_table {
            Some(t) => ExposurePeriods::from_toml_table(t)?,
            None => ExposurePeriods::default(),
        };
        let lut = match table.get("lut") {
            None => LutPreset::default(),
            Some(toml::Value::Table(t)) => LutPreset::from_toml_table(t)?,
            Some(_) => return Err("lut is not a table".into()),
        };
        Ok(Self {
            name,
            author,
            description,
            curve,
            exposure: value("exposure", d.exposure, EXPOSURE_RANGE)?,
            exposure_periods,
            contrast: value("contrast", d.contrast, CONTRAST_RANGE)?,
            highlights: value("highlights", d.highlights, HIGHLIGHTS_RANGE)?,
            temperature: value("temperature", d.temperature, TEMPERATURE_RANGE)?,
            tint: value("tint", d.tint, TINT_RANGE)?,
            post_saturation: value("post_saturation", d.post_saturation, POST_SATURATION_RANGE)?,
            shadows: section("shadows")?,
            midtones: section("midtones")?,
            highlights_grade: section("highlights")?,
            bloom,
            post,
            split_tone,
            lighting,
            adaptation,
            atmosphere,
            lut,
        })
    }

    /// The preset as a shareable TOML file's text (the format [`Self::from_toml`] reads).
    pub fn to_toml(&self) -> String {
        let name = toml::Value::String(self.name.clone());
        let d = Self::default_preset();
        let mut out = format!(
            "# NVForever visual preset (docs/design/tonemapping-presets.md)\nformat = {FORMAT}\nname = {name}\n"
        );
        if let Some(author) = &self.author {
            let v = toml::Value::String(author.clone());
            out.push_str(&format!("author = {v}\n"));
        }
        if let Some(description) = &self.description {
            let v = toml::Value::String(description.clone());
            out.push_str(&format!("description = {v}\n"));
        }
        // Exposure, contrast and highlights stay at the top level, where 0.9.0's reader takes
        // them (it reads nothing else and skips the tables), so a file shared from this build
        // still gives those three on 0.9.0 [design].
        out.push_str(&format!(
            "exposure = {:?}\ncontrast = {:?}\nhighlights = {:?}\n",
            self.exposure, self.contrast, self.highlights
        ));
        let mut tone = String::new();
        if self.curve != PresetCurve::Default {
            tone.push_str(&format!("curve = {:?}\n", self.curve.as_str()));
        }
        if self.temperature != d.temperature {
            tone.push_str(&format!("temperature = {:?}\n", self.temperature));
        }
        if self.tint != d.tint {
            tone.push_str(&format!("tint = {:?}\n", self.tint));
        }
        if self.post_saturation != d.post_saturation {
            tone.push_str(&format!("post_saturation = {:?}\n", self.post_saturation));
        }
        if !tone.is_empty() {
            out.push_str("\n[tonemapping]\n");
            out.push_str(&tone);
        }
        self.exposure_periods.append_toml(&mut out);
        self.shadows.append_toml(&mut out, "grade.shadows");
        self.midtones.append_toml(&mut out, "grade.midtones");
        self.highlights_grade.append_toml(&mut out, "grade.highlights");
        self.bloom.append_toml(&mut out);
        self.post.append_toml(&mut out);
        self.split_tone.append_toml(&mut out);
        self.lighting.append_toml(&mut out);
        self.adaptation.append_toml(&mut out);
        self.atmosphere.append_toml(&mut out);
        self.lut.append_toml(&mut out);
        out
    }

    /// Human-readable one-line summary for `info!` logs. Preserves the exact stage-1 format
    /// when only exposure/contrast/highlights are set.
    pub fn log_summary(&self, linear_tonemap: bool) -> String {
        let mut parts = Vec::new();
        if self.curve != PresetCurve::Default {
            if self.curve.held_by_display_mode(linear_tonemap) {
                parts.push(format!("curve {} (display clip kept)", self.curve.as_str()));
            } else {
                parts.push(format!("curve {}", self.curve.as_str()));
            }
        }
        parts.push(format!("exposure {:+.2} EV", self.exposure));
        if !self.exposure_periods.is_empty() {
            parts.push("exposure overrides".into());
        }
        parts.push(format!("contrast {:.2}", self.contrast));
        parts.push(format!("highlights {:.2}", self.highlights));
        if !self.bloom.is_default() {
            if self.bloom.has_period_overrides() {
                parts.push(format!("bloom x{:.2} halation {:.2} (per-period)", self.bloom.intensity, self.bloom.halation));
            } else {
                parts.push(format!("bloom x{:.2} halation {:.2}", self.bloom.intensity, self.bloom.halation));
            }
        }
        if !self.post.is_default() {
            let mut s = format!(
                "post sharp x{:.2} warmth {:+.2} vig {:.2} grain {:.2}",
                self.post.sharpening, self.post.warmth, self.post.vignette, self.post.film_grain
            );
            if self.post.imagespace_tint != 1.0 {
                s.push_str(&format!(" imgs-tint {:.2}", self.post.imagespace_tint));
            }
            parts.push(s);
        }
        if self.split_tone.is_active() {
            parts.push(format!(
                "split-tone sh {:.0}% hi {:.0}% bal {:+.2}",
                self.split_tone.shadows_strength * 100.0,
                self.split_tone.highlights_strength * 100.0,
                self.split_tone.balance
            ));
        }
        if !self.lighting.is_default() {
            parts.push("lighting overrides".into());
        }
        if !self.adaptation.is_default() {
            if self.adaptation.has_period_overrides() {
                parts.push(format!("adapt {:+.2} EV x{:.2} (per-period)", self.adaptation.ev_bias, self.adaptation.speed));
            } else {
                parts.push(format!("adapt {:+.2} EV x{:.2}", self.adaptation.ev_bias, self.adaptation.speed));
            }
        }
        if !self.atmosphere.is_default() {
            if self.atmosphere.has_period_overrides() {
                parts.push(format!(
                    "atmo fog x{:.2} haze x{:.2} sky-sat x{:.2} shafts x{:.2} (per-period)",
                    self.atmosphere.fog_density, self.atmosphere.haze, self.atmosphere.sky_saturation, self.atmosphere.shafts
                ));
            } else {
                parts.push(format!(
                    "atmo fog x{:.2} haze x{:.2} sky-sat x{:.2} shafts x{:.2}",
                    self.atmosphere.fog_density, self.atmosphere.haze, self.atmosphere.sky_saturation, self.atmosphere.shafts
                ));
            }
        }
        if let Some(file) = &self.lut.file {
            parts.push(format!("lut {file} {:.0}%", self.lut.strength * 100.0));
        }
        format!("{} ({})", self.name, parts.join(", "))
    }
}

/// Disk provenance for a loaded user preset file, used for live hot-reload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetSource {
    pub path: PathBuf,
    /// The stamp of the text last read (loaded, or refused as unparseable).
    pub stamp: Option<(SystemTime, u64)>,
    /// A newer stamp whose read failed and was already reported (retried each poll).
    pub unread_stamp: Option<(SystemTime, u64)>,
}

pub fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some((modified, meta.len()))
}

/// The presets' folder in a home.
pub fn presets_dir(home: &Path) -> PathBuf {
    home.join("Tonemapping")
}

/// Result of scanning `<NVForever home>\Tonemapping\` for user preset files.
pub struct LoadedPresets {
    pub presets: Vec<TonePreset>,
    pub sources: HashMap<String, PresetSource>,
    pub bad: Vec<(PathBuf, String)>,
}

/// The presets in `dir` with their disk provenance for live reload, sorted by name without
/// regard to case, plus the unreadable ones with why.
pub fn read_dir_with_sources(dir: &Path) -> LoadedPresets {
    let mut found = Vec::new();
    let mut sources = HashMap::new();
    let mut bad = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return LoadedPresets { presets: found, sources, bad };
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("toml")))
        .collect();
    paths.sort();
    for path in paths {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        let stamp = file_stamp(&path);
        let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| TonePreset::from_toml_checked(&t, &stem));
        match parsed {
            Ok((p, _)) if found.iter().any(|q: &TonePreset| q.name.eq_ignore_ascii_case(&p.name)) => {
                bad.push((path, format!("the name {} is taken by an earlier file", p.name)));
            }
            Ok((p, unknown)) => {
                warn_unknown_keys(&path, &unknown);
                sources.insert(p.name.to_ascii_lowercase(), PresetSource { path, stamp, unread_stamp: None });
                found.push(p);
            }
            Err(e) => bad.push((path, e)),
        }
    }
    found.sort_by_key(|p| p.name.to_ascii_lowercase());
    LoadedPresets { presets: found, sources, bad }
}

/// The presets in `dir`, by name (case kept, sorted without regard to case), the unreadable
/// ones with why. Two files of one name: the first in file-name order is kept.
#[cfg(any(test, feature = "test-support"))]
pub fn read_dir(dir: &Path) -> (Vec<TonePreset>, Vec<(PathBuf, String)>) {
    let loaded = read_dir_with_sources(dir);
    (loaded.presets, loaded.bad)
}

/// Outcome of polling the active user preset file for live reload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadOutcome {
    /// Active preset is built-in, bypassed, missing provenance, or unchanged on disk.
    Unchanged,
    /// Active file preset was re-read and applied live.
    Reloaded { name: String, path: PathBuf },
    /// Active file changed on disk but failed to load; previous preset stays active.
    Failed { path: PathBuf, error: String },
}

/// The presets this run knows, the active one, and session-only A/B bypass state.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct TonePresets {
    /// The file presets (built-in presets are not among them).
    pub presets: Vec<TonePreset>,
    /// The active preset's name.
    pub active: String,
    /// Session-only A/B comparison bypass: when true, [`Self::effective_preset`] returns
    /// `Default` while keeping [`Self::active`] intact for toggling back and INI saving.
    pub bypassed: bool,
    /// Disk paths and file stamps keyed by lowercased preset name for live reload.
    pub sources: HashMap<String, PresetSource>,
    /// The visual preset editor's unsaved edits of the active preset (`crate::preset_editor`):
    /// while set, every lookup sees it in the active preset's place, the file watcher waits
    /// and [`apply_preset`] does not log each change. Always of the active preset; picking
    /// a preset drops it [design].
    pub draft: Option<TonePreset>,
}

impl Default for TonePresets {
    fn default() -> Self {
        Self { presets: Vec::new(), active: DEFAULT_NAME.into(), bypassed: false, sources: HashMap::new(), draft: None }
    }
}

impl TonePresets {
    /// Built-in presets (`Default` first, then opt-in looks), followed by the files' presets.
    pub fn names(&self) -> Vec<String> {
        TonePreset::builtins()
            .into_iter()
            .map(|p| p.name)
            .chain(self.presets.iter().map(|p| p.name.clone()))
            .collect()
    }

    /// The preset of this name (any case), built-in presets among them, borrowed: no
    /// allocation (the built-ins are built once).
    pub fn find_ref(&self, name: &str) -> Option<&TonePreset> {
        TonePreset::builtins_static()
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .or_else(|| self.presets.iter().find(|p| p.name.eq_ignore_ascii_case(name)))
    }

    /// The preset of this name (any case), built-in presets among them. The per-frame and
    /// pick paths use [`Self::find_ref`]; this owned form stays for callers that keep a copy.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn find(&self, name: &str) -> Option<TonePreset> {
        self.find_ref(name).cloned()
    }

    /// [`Self::active_preset`], borrowed: the editor's draft while one exists, so every
    /// consumer sees the edits with no second path.
    pub fn active_preset_ref(&self) -> &TonePreset {
        match &self.draft {
            Some(d) => d,
            None => self.base_preset_ref(),
        }
    }

    /// The active preset as built in or read from its file, without the editor's draft.
    pub fn base_preset_ref(&self) -> &TonePreset {
        match self.find_ref(&self.active) {
            Some(p) => p,
            None => TonePreset::default_static(),
        }
    }

    /// The editor's draft differs from the preset it was taken from.
    pub fn is_dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d != self.base_preset_ref())
    }

    /// The selected preset (Default when its name is gone). Ignores [`Self::bypassed`].
    pub fn active_preset(&self) -> TonePreset {
        self.active_preset_ref().clone()
    }

    /// [`Self::effective_preset`], borrowed.
    pub fn effective_preset_ref(&self) -> &TonePreset {
        if self.bypassed {
            TonePreset::default_static()
        } else {
            self.active_preset_ref()
        }
    }

    /// The preset applied to rendering this frame: `Default` while [`Self::bypassed`] is true,
    /// otherwise [`Self::active_preset`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn effective_preset(&self) -> TonePreset {
        self.effective_preset_ref().clone()
    }

    /// [`Self::effective_for_scene`], borrowed: the per-frame systems (`post.rs`,
    /// `imagespace.rs`) use this one, which allocates nothing.
    pub fn effective_for_scene_ref(&self, in_studio: bool) -> &TonePreset {
        if in_studio {
            TonePreset::default_static()
        } else {
            self.effective_preset_ref()
        }
    }

    /// The preset applied to the main world camera: `Default` while inside the character
    /// creator studio (`in_studio`) or bypassed, otherwise [`Self::active_preset`]. An owned
    /// copy; the per-frame systems use [`Self::effective_for_scene_ref`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn effective_for_scene(&self, in_studio: bool) -> TonePreset {
        self.effective_for_scene_ref(in_studio).clone()
    }

    /// Zero-allocation per-frame rendering multipliers for the main world view, copied from
    /// [`Self::effective_for_scene_ref`]: exact defaults when `in_studio`, bypassed, or on a
    /// preset that leaves them alone (`Default`, `AgX Neutral`).
    pub fn effective_values(&self, in_studio: bool) -> SceneVisualValues {
        let p = self.effective_for_scene_ref(in_studio);
        SceneVisualValues { bloom: p.bloom, post: p.post, split_tone: p.split_tone, lighting: p.lighting, adaptation: p.adaptation, atmosphere: p.atmosphere }
    }

    /// The active file preset's `[lut]` when it names a `.cube` at a strength above 0, ignoring
    /// A/B bypass and the creator studio (`lut.rs` keeps that LUT loaded while the pass is off).
    /// `None` on built-in presets.
    pub fn selected_lut(&self) -> Option<&LutPreset> {
        if TonePreset::is_builtin_name(&self.active) {
            return None;
        }
        let p = self.presets.iter().find(|p| p.name.eq_ignore_ascii_case(&self.active))?;
        Some(&p.lut).filter(|l| l.file.is_some() && l.strength > 0.0)
    }

    /// The `[lut]` applied to the main world view: [`Self::selected_lut`], or `None` inside the
    /// creator studio or while bypassed.
    pub fn effective_lut(&self, in_studio: bool) -> Option<&LutPreset> {
        if in_studio || self.bypassed {
            None
        } else {
            self.selected_lut()
        }
    }

    /// Resolve time-of-day / interior lighting multipliers for the active preset (returns exact
    /// defaults on `Default`, when bypassed, or inside the character creator studio).
    pub fn effective_lighting(&self, in_studio: bool, interior: bool, sun_elevation_deg: f32) -> LightingSlot {
        self.effective_values(in_studio).lighting.resolve(interior, sun_elevation_deg)
    }

    /// Resolve time-of-day / interior bloom controls for the active preset (exact defaults on
    /// `Default`, when bypassed, or inside the character creator studio).
    pub fn effective_bloom(&self, in_studio: bool, interior: bool, sun_elevation_deg: f32) -> BloomSlot {
        self.effective_values(in_studio).bloom.resolve(interior, sun_elevation_deg)
    }

    /// Resolve time-of-day / interior eye-adaptation controls for the active preset (exact
    /// defaults on `Default`, when bypassed, or inside the character creator studio).
    pub fn effective_adaptation(&self, in_studio: bool, interior: bool, sun_elevation_deg: f32) -> AdaptationSlot {
        self.effective_values(in_studio).adaptation.resolve(interior, sun_elevation_deg)
    }

    /// Resolve time-of-day / interior atmosphere multipliers for the active preset (exact
    /// defaults on `Default`, when bypassed, or inside the character creator studio).
    pub fn effective_atmosphere(&self, in_studio: bool, interior: bool, sun_elevation_deg: f32) -> AtmosphereSlot {
        self.effective_values(in_studio).atmosphere.resolve(interior, sun_elevation_deg)
    }

    /// Whether a non-Default preset is active and can be toggled for A/B comparison.
    pub fn can_toggle_bypass(&self) -> bool {
        !self.active_preset_ref().name.eq_ignore_ascii_case(DEFAULT_NAME)
    }

    /// Make the preset of this name active and clear any A/B bypass and the editor's draft;
    /// false: no such preset.
    pub fn pick(&mut self, name: &str) -> bool {
        let Some(found) = self.find_ref(name).map(|p| p.name.clone()) else { return false };
        if self.is_dirty() {
            info!("tonemapping presets: unsaved edits of {} dropped", self.active);
        }
        self.draft = None;
        self.active = found;
        self.bypassed = false;
        true
    }

    /// Flip A/B bypass for the active preset. Returns `None` when `Default` is active (nothing
    /// to compare against); otherwise returns `Some((active_name, now_bypassed))`.
    pub fn toggle_bypass(&mut self) -> Option<(&str, bool)> {
        if !self.can_toggle_bypass() {
            return None;
        }
        self.bypassed = !self.bypassed;
        Some((&self.active, self.bypassed))
    }

    /// Check the active file preset's metadata and reload it live if it changed on disk.
    /// Keeps the previous working preset active if a save fails to parse or collides with
    /// another preset's name (reported once, until the next save). A save that cannot be
    /// read (the file held by an editor or a virus scanner) is tried again at every poll
    /// and reported once.
    pub fn reload_active_from_disk(&mut self) -> ReloadOutcome {
        self.reload_active_with(|path| std::fs::read_to_string(path))
    }

    /// [`Self::reload_active_from_disk`] with the file read by `read` (tests stand in a
    /// failing read).
    pub fn reload_active_with(&mut self, read: impl FnOnce(&Path) -> std::io::Result<String>) -> ReloadOutcome {
        // The editor's draft waits on nothing outside: the file is read again after it goes.
        if self.bypassed || self.draft.is_some() {
            return ReloadOutcome::Unchanged;
        }
        let key = self.active.to_ascii_lowercase();
        let Some(source) = self.sources.get(&key) else {
            return ReloadOutcome::Unchanged;
        };
        let path = source.path.clone();
        let new_stamp = file_stamp(&path);
        if new_stamp.is_none() || new_stamp == source.stamp {
            return ReloadOutcome::Unchanged;
        }
        let text = match read(&path) {
            Ok(text) => text,
            Err(e) => {
                // The stamp stays the old one, so the next poll reads the file again.
                let Some(s) = self.sources.get_mut(&key) else { return ReloadOutcome::Unchanged };
                if s.unread_stamp == new_stamp {
                    return ReloadOutcome::Unchanged;
                }
                s.unread_stamp = new_stamp;
                return ReloadOutcome::Failed { path, error: format!("could not read it ({e}); trying again") };
            }
        };
        if let Some(s) = self.sources.get_mut(&key) {
            s.stamp = new_stamp;
            s.unread_stamp = None;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        let updated = match TonePreset::from_toml_checked(&text, &stem) {
            Ok((p, unknown)) => {
                warn_unknown_keys(&path, &unknown);
                p
            }
            Err(error) => return ReloadOutcome::Failed { path, error },
        };
        let new_key = updated.name.to_ascii_lowercase();
        let current_idx = self.presets.iter().position(|p| p.name.eq_ignore_ascii_case(&self.active));
        let collision = self
            .presets
            .iter()
            .enumerate()
            .any(|(i, p)| Some(i) != current_idx && p.name.eq_ignore_ascii_case(&updated.name));
        if collision {
            return ReloadOutcome::Failed { path, error: format!("the name {} is already taken by another preset", updated.name) };
        }
        let Some(idx) = current_idx else {
            return ReloadOutcome::Unchanged;
        };
        let new_name = updated.name.clone();
        self.presets[idx] = updated;
        self.active = new_name.clone();
        if new_key != key {
            if let Some(src) = self.sources.remove(&key) {
                self.sources.insert(new_key, src);
            }
            self.presets.sort_by_key(|p| p.name.to_ascii_lowercase());
        }
        ReloadOutcome::Reloaded { name: new_name, path }
    }
}



/// Validate a relative `.cube` path referenced from `[lut] file` in a preset file and return
/// it with `/` separators. Only the string is looked at, the same way on every platform
/// (no `Path` parsing, which differs between Windows and Unix), so a shared preset can only
/// name a file inside `<home>\Tonemapping\` [design]. Refused: an empty path, a leading
/// separator (root or UNC), any `:` (drive letters, NTFS alternate data streams), the
/// characters Windows refuses in names (`< > " | ? *`), control characters, empty, `.` and
/// `..` segments (with both `/` and `\` as separators), a segment ending in a dot or a space,
/// a segment whose stem is a Windows device name, and a name not ending in `.cube`.
pub fn validate_lut_rel_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("lut.file is empty".into());
    }
    if let Some(c) = raw.chars().find(|c| c.is_control()) {
        return Err(format!("lut.file holds a control character (U+{:04X})", u32::from(c)));
    }
    if raw.contains(':') {
        return Err("lut.file must not contain ':' (no drive letters or alternate data streams)".into());
    }
    if let Some(c) = raw.chars().find(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*')) {
        return Err(format!("lut.file must not contain '{c}'"));
    }
    if raw.starts_with(['/', '\\']) {
        return Err("lut.file must be a relative path inside the Tonemapping folder (no leading separator)".into());
    }
    let segments: Vec<&str> = raw.split(['/', '\\']).collect();
    for seg in &segments {
        if seg.is_empty() {
            return Err("lut.file has an empty path segment".into());
        }
        if *seg == "." || *seg == ".." {
            return Err("lut.file must stay inside the Tonemapping folder (no '.' or '..' segments)".into());
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(format!("lut.file segment '{seg}' ends in a dot or a space"));
        }
        if is_windows_device_name(seg) {
            return Err(format!("lut.file segment '{seg}' is a reserved device name"));
        }
    }
    let name = segments.last().copied().unwrap_or_default();
    let ext_ok = name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("cube"));
    if !ext_ok {
        return Err("lut.file must name a .cube file".into());
    }
    Ok(segments.join("/"))
}

/// Whether a path segment's stem (the part before its first dot, trailing spaces dropped) is
/// a Windows device name: CON, PRN, AUX, NUL, COM1-9, LPT1-9 in any case [documented:
/// Microsoft Learn, "Naming Files, Paths, and Namespaces"]. COM0/LPT0 and the superscript
/// digit forms are refused as well [design: stricter than needed costs nothing].
fn is_windows_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment).trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL"].iter().any(|d| stem.eq_ignore_ascii_case(d)) {
        return true;
    }
    let (Some(prefix), Some(digit)) = (stem.get(..3), stem.get(3..)) else { return false };
    let mut digit = digit.chars();
    (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        && matches!((digit.next(), digit.next()), (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None))
}
