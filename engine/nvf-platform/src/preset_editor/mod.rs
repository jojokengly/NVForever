//! The visual preset editor (#5831, slice 1; the presets themselves:
//! docs/design/tonemapping-presets.md): a panel over the running game that edits the
//! active visual preset live, saves it to its file or as a new one, and reverts it. An
//! addition of NVForever's, not the original game's [design].
//!
//! - **One look, no second path** [design]: the edits are a draft in
//!   [`TonePresets::draft`], which every lookup returns in the active preset's place, so
//!   each consumer (grading, bloom, post) shows them as it shows a preset. Revert drops the
//!   draft and the look is the saved one again, to the bit. Picking a preset drops it too;
//!   the editor's presets row waits while there are unsaved edits.
//! - **Save** writes the active preset's own file in place (`draft::save`); built-in
//!   presets, a file with keys this build does not read and a file changed on disk since it
//!   was read are refused (Duplicate keeps them). Save is on whenever there are edits: on a
//!   built-in preset it opens a notice that says why and offers Duplicate (#7667). **Duplicate** writes a new file in the
//!   Tonemapping folder under a new name and makes it active through the Graphics row, so
//!   the pick is kept as the row keeps it.
//! - **The panel** (`panel`, drawn with `nvf_tool_kit` on the tool panel,
//!   `crate::tool_panel`) only asks: it pushes [`Intent`]s, which [`apply_intents`]
//!   carries out at the next frame's `Update`, so every consumer sees a change in the same
//!   frame. Its tabs come from one table ([`Tab`], [`rows`], `draft::field_mut` by the
//!   files' key paths).
//! - **Opening** (the Visual Preset Editor binding, unbound until the player binds it): only
//!   in the world with no menu, console, loading screen, camera of its own, photo mode or
//!   fight [our choice: not in combat]; a refused open is dropped, never kept. While open,
//!   the editor holds the play controls and frees the pointer (`nvf_play::live_tool`).
//!   The binding, Esc and Close close it; a close waits while a dialog is up or a text
//!   field has the keys, and with unsaved edits it asks first. When something else takes
//!   the screen (a conversation, a menu, the console, a fight) it closes at once and the
//!   draft is kept for the next open.
//! - **Not yet**: the panel's font is the HUD's Roboto Condensed only (`crate::tool_panel`),
//!   so Chinese labels show as boxes; the world goes on under the panel (#6016's shared
//!   tool base holds it).
//! - Test aid `NVF_PLAY_TEST_PRESET_EDITOR` (`aid`). Logs `visual preset editor: open
//!   (active <name>)`, `... closed`, `... <key> <value> (draft)`, `... saved <name> to
//!   <file>; read back: <summary>`, `... save refused (<why>)`, `... reverted <name>`.

pub mod draft;
pub mod panel;

use crate::tone_presets::TonePreset;
use bevy::prelude::*;
use fnv_util::words::tr;
use std::path::PathBuf;

/// A tab of the panel. Slice C adds Lighting, Adaptation, Atmosphere and LUT.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Tone,
    Grading,
    Bloom,
    Post,
}

/// The tabs in the panel's order.
pub const TABS: [Tab; 4] = [Tab::Tone, Tab::Grading, Tab::Bloom, Tab::Post];

impl Tab {
    pub fn label(self) -> &'static str {
        match self {
            Tab::Tone => tr("Tone"),
            Tab::Grading => tr("Grading"),
            Tab::Bloom => tr("Bloom"),
            Tab::Post => tr("Post"),
        }
    }

    /// The test aid's name for it.
    pub fn key(self) -> &'static str {
        match self {
            Tab::Tone => "tone",
            Tab::Grading => "grading",
            Tab::Bloom => "bloom",
            Tab::Post => "post",
        }
    }
}

/// A slider of a tab: the preset file's key path (`draft::field_mut`), its label, and the
/// heading shown above it, if it starts a group.
pub struct Row {
    pub key: &'static str,
    pub label: &'static str,
    pub heading: Option<&'static str>,
}

/// The sliders of `tab`, in order (the curve's choice sits above the Tone tab's).
pub fn rows(tab: Tab) -> Vec<Row> {
    let row = |key, label| Row { key, label, heading: None };
    match tab {
        Tab::Tone => vec![
            row("exposure", tr("Exposure")),
            row("contrast", tr("Contrast")),
            row("highlights", tr("Highlight Roll-off")),
            row("temperature", tr("Temperature")),
            row("tint", tr("Tint")),
            row("post_saturation", tr("Post Saturation")),
        ],
        Tab::Grading => {
            let labels = [tr("Saturation"), tr("Gamma"), tr("Gain"), tr("Lift")];
            let sections: [(&'static str, [&'static str; 4]); 3] = [
                (tr("Shadows"), ["grade.shadows.saturation", "grade.shadows.gamma", "grade.shadows.gain", "grade.shadows.lift"]),
                (tr("Midtones"), ["grade.midtones.saturation", "grade.midtones.gamma", "grade.midtones.gain", "grade.midtones.lift"]),
                (tr("Highlights"), ["grade.highlights.saturation", "grade.highlights.gamma", "grade.highlights.gain", "grade.highlights.lift"]),
            ];
            sections
                .into_iter()
                .flat_map(|(heading, keys)| keys.into_iter().zip(labels).enumerate().map(move |(i, (key, label))| Row { key, label, heading: (i == 0).then_some(heading) }))
                .collect()
        }
        Tab::Bloom => vec![row("bloom.intensity", tr("Intensity")), row("bloom.threshold", tr("Threshold")), row("bloom.halation", tr("Halation"))],
        Tab::Post => vec![row("post.sharpening", tr("Sharpening")), row("post.warmth", tr("Warmth")), row("post.vignette", tr("Vignette")), row("post.film_grain", tr("Film Grain"))],
    }
}

/// A dialog over the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Modal {
    #[default]
    None,
    /// Duplicate's name.
    Name,
    /// Closing with unsaved edits: Save, Discard or Back.
    CloseAsk,
    /// Save pressed on a built-in preset (#7667): it cannot be overwritten; Duplicate or
    /// Cancel.
    BuiltIn,
}

/// What the panel (or the test aid) asks of the editor.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// Judged by [`toggle`] in the frame it arrives.
    Open,
    Close,
    Tab(Tab),
    Pick(String),
    /// The active preset as the panel shows it after a slider moved.
    Edit(Box<TonePreset>),
    /// The test aid's `set=<key>=<value>` (`curve` takes a curve's name).
    Set(String, String),
    Save,
    SaveAndClose,
    Revert,
    /// Open Duplicate's name dialog.
    AskName,
    Duplicate(String),
    /// Drop the edits and close.
    Discard,
    /// Leave a dialog.
    Back,
    /// Temporarily preview another outdoor time of day (`log` logs every change from the
    /// test aid; interactive slider drags log once on activation) [design, #7524].
    PreviewHour { hour: f32, log: bool },
    /// Restore the saved game clock from an active time-of-day preview [design, #7524].
    ResetPreviewHour,
}

/// The editor's state.
#[derive(Resource, Default)]
pub struct PresetEditor {
    pub open: bool,
    pub tab: Tab,
    pub modal: Modal,
    /// Duplicate's name as typed.
    pub name: String,
    /// The panel's last line (saved, refused), in the player's language.
    pub status: Option<String>,
    pub intents: Vec<Intent>,
    /// The presets' folder in NVForever's home (`tone_presets::presets_dir`).
    pub dir: Option<PathBuf>,
}
