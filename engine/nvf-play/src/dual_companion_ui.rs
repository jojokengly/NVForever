//! Native TTW Wave 2 UI state and pure helpers for cross-wasteland companions (`W2-B`) [design].
//!
//! Provides crisp, self-contained Bevy/pure-Rust entry points for the final integration merge:
//! - [`DismissPickerState`]: interactive **Dismissal Destination Picker**
//!   (`OriginalHome`, `Lucky38Suite`, `MegatonHouse`, `TenpennySuite`) with
//!   ownership/visited unlock checks and keyboard (`1–4` / arrows / `Enter` / `Esc`)
//!   + clickable selection.
//! - [`ForeignDialogueState`]: lightweight **Cross-Wasteland Foreign Companion Dialogue
//!   Menu** (`Trade`, `Tactics`, `WaitFollow`, `Dismiss -> Destination Picker`, `Close`).
//! - [`cross_game_voice_path`] / [`cross_game_voice_candidates`] /
//!   [`resolve_voice_with_fallback`]: pure cross-wasteland voice BSA fallback path
//!   resolver (`crossgame\sound\voice\...`).

use bevy::prelude::*;
use fnv_game::dual_companions::{companion_home_unlocked, DismissDestination};
use fnv_install::GameKind;
use fnv_sim::FormId;

/// One row in the Dismissal Destination Picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DismissPickerOption {
    pub destination: DismissDestination,
    pub label: &'static str,
    pub unlocked: bool,
    pub lock_reason: Option<&'static str>,
}

/// Outcome of handling a key press or click on [`DismissPickerState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DismissPickerAction {
    None,
    Selected(DismissDestination),
    Cancel,
}

/// Interactive Dismissal Destination Picker state (Original Home / Lucky 38 / Megaton
/// House / Tenpenny Suite).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DismissPickerState {
    pub companion: FormId,
    pub companion_name: String,
    pub options: Vec<DismissPickerOption>,
    pub selected: usize,
}

impl DismissPickerState {
    pub fn new(
        companion: FormId,
        companion_name: impl Into<String>,
        owns_megaton_house: bool,
        owns_tenpenny_suite: bool,
        visited_lucky38: bool,
    ) -> Self {
        let options = DismissDestination::ALL
            .into_iter()
            .map(|destination| {
                let unlocked = companion_home_unlocked(
                    destination,
                    owns_megaton_house,
                    owns_tenpenny_suite,
                    visited_lucky38,
                );
                let lock_reason = if unlocked {
                    None
                } else {
                    Some(match destination {
                        DismissDestination::OriginalHome => "Always available",
                        DismissDestination::Lucky38Suite => "Visit the Lucky 38 first",
                        DismissDestination::MegatonHouse => "Own the Megaton House first",
                        DismissDestination::TenpennySuite => "Own the Tenpenny Tower Suite first",
                    })
                };
                DismissPickerOption {
                    destination,
                    label: destination.label(),
                    unlocked,
                    lock_reason,
                }
            })
            .collect();
        Self {
            companion,
            companion_name: companion_name.into(),
            options,
            selected: 0,
        }
    }

    pub fn step(&mut self, delta: i32) {
        let n = self.options.len() as i32;
        if n == 0 {
            return;
        }
        let mut idx = self.selected as i32;
        for _ in 0..n {
            idx = (idx + delta).rem_euclid(n);
            if self.options[idx as usize].unlocked {
                self.selected = idx as usize;
                return;
            }
        }
    }

    pub fn handle_click(&mut self, index: usize) -> DismissPickerAction {
        let Some(opt) = self.options.get(index) else {
            return DismissPickerAction::None;
        };
        if !opt.unlocked {
            return DismissPickerAction::None;
        }
        self.selected = index;
        DismissPickerAction::Selected(opt.destination)
    }

    pub fn handle_key(&mut self, key: KeyCode) -> DismissPickerAction {
        match key {
            KeyCode::Escape => DismissPickerAction::Cancel,
            KeyCode::Digit1 => self.handle_click(0),
            KeyCode::Digit2 => self.handle_click(1),
            KeyCode::Digit3 => self.handle_click(2),
            KeyCode::Digit4 => self.handle_click(3),
            KeyCode::ArrowDown | KeyCode::KeyS => {
                self.step(1);
                DismissPickerAction::None
            }
            KeyCode::ArrowUp | KeyCode::KeyW => {
                self.step(-1);
                DismissPickerAction::None
            }
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => {
                self.handle_click(self.selected)
            }
            _ => DismissPickerAction::None,
        }
    }
}

/// Action selected from the lightweight Cross-Wasteland Foreign Companion Dialogue Menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForeignDialogueAction {
    Trade,
    Tactics,
    WaitFollow,
    Dismiss,
    Close,
}

/// One menu row inside [`ForeignDialogueState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignDialogueOption {
    pub action: ForeignDialogueAction,
    pub label: String,
    pub hotkey: Option<u8>,
}

/// Lightweight Cross-Wasteland Foreign Companion Dialogue Menu state used when talking
/// to a companion abroad whose native dialogue topics live in the other wasteland's ESM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignDialogueState {
    pub companion: FormId,
    pub companion_name: String,
    pub waiting: bool,
    pub options: Vec<ForeignDialogueOption>,
    pub selected: usize,
}

impl ForeignDialogueState {
    pub fn new(companion: FormId, companion_name: impl Into<String>, waiting: bool) -> Self {
        let wait_label = if waiting {
            "Follow me."
        } else {
            "Wait here."
        };
        Self {
            companion,
            companion_name: companion_name.into(),
            waiting,
            options: vec![
                ForeignDialogueOption {
                    action: ForeignDialogueAction::Trade,
                    label: "Let's trade gear.".into(),
                    hotkey: Some(1),
                },
                ForeignDialogueOption {
                    action: ForeignDialogueAction::Tactics,
                    label: "Change tactics / stance.".into(),
                    hotkey: Some(2),
                },
                ForeignDialogueOption {
                    action: ForeignDialogueAction::WaitFollow,
                    label: wait_label.into(),
                    hotkey: Some(3),
                },
                ForeignDialogueOption {
                    action: ForeignDialogueAction::Dismiss,
                    label: "It's time we parted ways.".into(),
                    hotkey: Some(4),
                },
                ForeignDialogueOption {
                    action: ForeignDialogueAction::Close,
                    label: "Never mind.".into(),
                    hotkey: None,
                },
            ],
            selected: 0,
        }
    }

    pub fn step(&mut self, delta: i32) {
        let n = self.options.len() as i32;
        if n > 0 {
            self.selected = (self.selected as i32 + delta).rem_euclid(n) as usize;
        }
    }

    pub fn handle_click(&mut self, index: usize) -> Option<ForeignDialogueAction> {
        let opt = self.options.get(index)?;
        self.selected = index;
        Some(opt.action)
    }

    pub fn handle_key(&mut self, key: KeyCode) -> Option<ForeignDialogueAction> {
        match key {
            KeyCode::Escape => Some(ForeignDialogueAction::Close),
            KeyCode::Digit1 => self.handle_click(0),
            KeyCode::Digit2 => self.handle_click(1),
            KeyCode::Digit3 => self.handle_click(2),
            KeyCode::Digit4 => self.handle_click(3),
            KeyCode::ArrowDown | KeyCode::KeyS => {
                self.step(1);
                None
            }
            KeyCode::ArrowUp | KeyCode::KeyW => {
                self.step(-1);
                None
            }
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => {
                self.handle_click(self.selected)
            }
            _ => None,
        }
    }
}

/// Resource tracking active cross-wasteland companion dialogue / dismissal picker UI.
#[derive(Resource, Default, Debug, Clone)]
pub struct DualCompanionUiState {
    pub dialogue: Option<ForeignDialogueState>,
    pub picker: Option<DismissPickerState>,
    /// Populated when the player confirms a dismissal destination in the picker.
    pub pending_dismiss: Option<(FormId, DismissDestination)>,
    /// Ownership/visited flags read when opening the dismissal destination picker.
    pub owns_megaton_house: bool,
    pub owns_tenpenny_suite: bool,
    pub visited_lucky38: bool,
}

impl DualCompanionUiState {
    pub fn open_dialogue(&mut self, companion: FormId, name: impl Into<String>, waiting: bool) {
        self.picker = None;
        self.dialogue = Some(ForeignDialogueState::new(companion, name, waiting));
    }

    pub fn open_dismiss_picker(&mut self, companion: FormId, name: impl Into<String>) {
        self.dialogue = None;
        self.picker = Some(DismissPickerState::new(
            companion,
            name,
            self.owns_megaton_house,
            self.owns_tenpenny_suite,
            self.visited_lucky38,
        ));
    }

    pub fn close_all(&mut self) {
        self.dialogue = None;
        self.picker = None;
    }

    pub fn is_open(&self) -> bool {
        self.dialogue.is_some() || self.picker.is_some()
    }

    /// Process a key press against the open picker (if any), else the open dialogue menu.
    pub fn handle_key(&mut self, key: KeyCode) -> Option<ForeignDialogueAction> {
        if let Some(ref mut picker) = self.picker {
            match picker.handle_key(key) {
                DismissPickerAction::Selected(dest) => {
                    self.pending_dismiss = Some((picker.companion, dest));
                    self.picker = None;
                }
                DismissPickerAction::Cancel => {
                    self.picker = None;
                }
                DismissPickerAction::None => {}
            }
            return None;
        }
        let action = self.dialogue.as_mut()?.handle_key(key)?;
        match action {
            ForeignDialogueAction::Dismiss => {
                if let Some(d) = self.dialogue.take() {
                    self.open_dismiss_picker(d.companion, d.companion_name);
                }
                Some(ForeignDialogueAction::Dismiss)
            }
            ForeignDialogueAction::Close => {
                self.dialogue = None;
                Some(ForeignDialogueAction::Close)
            }
            other => {
                self.dialogue = None;
                Some(other)
            }
        }
    }
}

/// Bevy plugin registering [`DualCompanionUiState`] for cross-wasteland companion menus.
pub struct DualCompanionUiPlugin;

impl Plugin for DualCompanionUiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DualCompanionUiState>();
    }
}

// ---- Cross-Wasteland Voice BSA Fallback Path Resolver --------------------------------------

fn normalize_slashes(raw: &str) -> String {
    raw.trim()
        .replace('/', "\\")
        .split('\\')
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

/// Canonical base master ESM filename for voice archive folders.
pub fn origin_master_filename(origin: GameKind) -> &'static str {
    match origin {
        GameKind::Fallout3 => "fallout3.esm",
        GameKind::FalloutNV => "falloutnv.esm",
    }
}

/// Build the secondary VFS voice path (`crossgame\sound\voice\<plugin>\<voice_type>\<file>`)
/// used when resolving a foreign companion's voice line from the other game's BSAs.
pub fn cross_game_voice_path(origin_plugin: &str, voice_type: &str, filename: &str) -> String {
    let mut plugin = normalize_slashes(origin_plugin);
    if let Some(stripped) = plugin.strip_prefix("crossgame\\") {
        plugin = stripped.to_string();
    }
    if let Some(stripped) = plugin.strip_prefix("sound\\voice\\") {
        plugin = stripped.to_string();
    }
    let voice = normalize_slashes(voice_type);
    let file = normalize_slashes(filename);
    format!("crossgame\\sound\\voice\\{plugin}\\{voice}\\{file}")
}

/// Return ordered voice lookup candidates: native `sound\voice\...` first, then
/// secondary VFS fallback `crossgame\sound\voice\...`.
pub fn cross_game_voice_candidates(
    origin: GameKind,
    voice_type: &str,
    filename: &str,
) -> Vec<String> {
    let plugin = origin_master_filename(origin);
    let voice = normalize_slashes(voice_type);
    let file = normalize_slashes(filename);
    vec![
        format!("sound\\voice\\{plugin}\\{voice}\\{file}"),
        cross_game_voice_path(plugin, &voice, &file),
    ]
}

/// Resolve the first existing voice asset path using `exists`, preferring the primary
/// wasteland archive before falling back to `crossgame\sound\voice\...`.
pub fn resolve_voice_with_fallback(
    exists: impl Fn(&str) -> bool,
    origin: GameKind,
    voice_type: &str,
    filename: &str,
) -> Option<String> {
    cross_game_voice_candidates(origin, voice_type, filename)
        .into_iter()
        .find(|p| exists(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismiss_picker_enforces_unlocks_and_keyboard_navigation() {
        let mut picker = DismissPickerState::new(FormId(0x0001), "Boone", true, false, false);
        assert!(picker.options[0].unlocked); // Original Home
        assert!(!picker.options[1].unlocked); // Lucky 38 locked
        assert!(picker.options[2].unlocked); // Megaton House unlocked
        assert!(!picker.options[3].unlocked); // Tenpenny Suite locked

        // Direct hotkey on locked option does nothing.
        assert_eq!(picker.handle_key(KeyCode::Digit2), DismissPickerAction::None);
        assert_eq!(picker.handle_key(KeyCode::Digit4), DismissPickerAction::None);

        // ArrowDown skips locked Lucky 38 and lands on Megaton House.
        assert_eq!(picker.handle_key(KeyCode::ArrowDown), DismissPickerAction::None);
        assert_eq!(picker.selected, 2);
        assert_eq!(
            picker.handle_key(KeyCode::Enter),
            DismissPickerAction::Selected(DismissDestination::MegatonHouse)
        );

        // Direct hotkey on unlocked option returns Selected immediately.
        assert_eq!(
            picker.handle_key(KeyCode::Digit1),
            DismissPickerAction::Selected(DismissDestination::OriginalHome)
        );
        // Click on locked option returns None; Escape cancels.
        assert_eq!(picker.handle_click(3), DismissPickerAction::None);
        assert_eq!(picker.handle_key(KeyCode::Escape), DismissPickerAction::Cancel);
    }

    #[test]
    fn foreign_dialogue_transitions_to_dismiss_picker_and_records_destination() {
        let mut ui = DualCompanionUiState {
            owns_megaton_house: true,
            visited_lucky38: true,
            ..Default::default()
        };
        let charon = FormId(0xFF7D_0001);
        ui.open_dialogue(charon, "Charon", false);
        assert!(ui.is_open());
        assert_eq!(ui.dialogue.as_ref().unwrap().options[2].label, "Wait here.");

        // Selecting Dismiss (hotkey 4) opens the destination picker.
        assert_eq!(
            ui.handle_key(KeyCode::Digit4),
            Some(ForeignDialogueAction::Dismiss)
        );
        assert!(ui.dialogue.is_none());
        assert!(ui.picker.is_some());

        // Choosing Lucky 38 (hotkey 2) records pending dismissal and closes UI.
        assert_eq!(ui.handle_key(KeyCode::Digit2), None);
        assert_eq!(
            ui.pending_dismiss,
            Some((charon, DismissDestination::Lucky38Suite))
        );
        assert!(!ui.is_open());
    }

    #[test]
    fn foreign_dialogue_wait_label_reflects_state() {
        let d = ForeignDialogueState::new(FormId(0xFF7D_0002), "Boone", true);
        assert_eq!(d.options[2].label, "Follow me.");
    }

    #[test]
    fn cross_game_voice_path_normalizes_and_falls_back_cleanly() {
        assert_eq!(
            cross_game_voice_path("Fallout3.esm", "MaleUniqueCharon", "MQ08_00012345_1.ogg"),
            "crossgame\\sound\\voice\\fallout3.esm\\maleuniquecharon\\mq08_00012345_1.ogg"
        );
        assert_eq!(
            cross_game_voice_path(
                "crossgame/sound/voice/FalloutNV.esm/",
                "/MaleUniqueBoone/",
                "VNPC_0001_1.ogg"
            ),
            "crossgame\\sound\\voice\\falloutnv.esm\\maleuniqueboone\\vnpc_0001_1.ogg"
        );

        let candidates = cross_game_voice_candidates(
            GameKind::Fallout3,
            "MaleUniqueCharon",
            "Greeting_0001_1.ogg",
        );
        assert_eq!(
            candidates,
            vec![
                "sound\\voice\\fallout3.esm\\maleuniquecharon\\greeting_0001_1.ogg",
                "crossgame\\sound\\voice\\fallout3.esm\\maleuniquecharon\\greeting_0001_1.ogg",
            ]
        );

        // Falls back to crossgame\ when primary archive lacks the voice line.
        let resolved = resolve_voice_with_fallback(
            |p| p == "crossgame\\sound\\voice\\fallout3.esm\\maleuniquecharon\\greeting_0001_1.ogg",
            GameKind::Fallout3,
            "MaleUniqueCharon",
            "Greeting_0001_1.ogg",
        );
        assert_eq!(
            resolved.as_deref(),
            Some("crossgame\\sound\\voice\\fallout3.esm\\maleuniquecharon\\greeting_0001_1.ogg")
        );

        // Prefers primary when both exist.
        let primary = resolve_voice_with_fallback(
            |_| true,
            GameKind::FalloutNV,
            "MaleUniqueBoone",
            "Hi_0001_1.ogg",
        );
        assert_eq!(
            primary.as_deref(),
            Some("sound\\voice\\falloutnv.esm\\maleuniqueboone\\hi_0001_1.ogg")
        );
        assert_eq!(
            resolve_voice_with_fallback(|_| false, GameKind::FalloutNV, "MaleUniqueBoone", "Hi.ogg"),
            None
        );
    }
}
