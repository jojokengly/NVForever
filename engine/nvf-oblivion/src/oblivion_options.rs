//! Authentic TES IV: Oblivion Options Menus — supporting BOTH:
//! - **Classic (2006) Parchment Layout** (`OblivionUiLayout::Classic`), matching the
//!   original 2006 Oblivion Video, Audio, Gameplay, Controls, and Keyboard/Mouse/Joystick
//!   Remapping screens plus our dedicated **TES4F Features & Tweaks** page; and
//! - **Remastered Tabbed Two-Column Layout** (`OblivionUiLayout::Remastered`), with the
//!   top horizontal tab bar (`[A] Gameplay | Audio | Graphics | TES4F Features & Tweaks |
//!   Keyboard / Mouse | Controller [D]`), left scrollable rows with warm ivory highlight,
//!   right live description panel, and bottom action bar (`Defaults` / `Return`).
//!
//! Accessible identically from **Main Menu -> Options** and **Pause Menu -> Options**,
//! returning cleanly to whichever screen opened it. Strictly gated on
//! [`nvf_assets::data::oblivion_game`] so Fallout: New Vegas and TTW stay 100% unchanged.
//! Also provides the thin-hook FNV setting filters called by `nvf_play::settings_view` so
//! `NVF Features`, Stewie's `Tweaks`, Pip-Boy, VATS, Hardcore, Radio, and other FNV-only
//! rows are never shown in Oblivion.

use nvf_play::bindings::{
    self, key_name, mouse_name, sensitivity_at_part, sensitivity_part, step_sensitivity, Bindings,
    Control, Input, InputDevice, KEY_NAMES, RESERVED_KEYS,
};
use nvf_play::main_menu::MainMenu;
use nvf_play::pad::PadInput;
use nvf_play::pause::{Page, PageRequest, Paused};
use crate::oblivion_menu::assets::{
    current_difficulty, current_ui_layout, paths, set_difficulty, set_ui_layout,
    spawn_bsa_button_inner, spawn_bsa_image, spawn_bsa_nine_slice, OblivionBsaAssets,
    OblivionUiLayout, OblivionUiSettings,
};
use crate::oblivion_menu::style::{body_text, SerifLabel};
use crate::oblivion_menu::submenus::spawn_scroll_part;
use nvf_play::settings::{self, Settings, StartStates};
use nvf_play::ui_pointer::{Button as UiButton, PointerState};
use nvf_play::ui_sounds::PlayOblivionUiSfx;
use nvf_play::{PlaySet, PlayState};
use bevy::image::CompressedImageFormatSupport;
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use fnv_voice::oblivion_sound_catalog::OblivionUiSfx;
use nvf_assets::GameData;

// =============================================================================
// Verified Gate-2 Oblivion BSA Textures (zero guessed paths, zero fake shapes)
// =============================================================================

const OPTIONS_BSA_PATHS: &[&str] = &[
    paths::GEN_CENTER,
    paths::GEN_TL,
    paths::GEN_TR,
    paths::GEN_BL,
    paths::GEN_BR,
    paths::GEN_EDGE_TOP,
    paths::GEN_EDGE_BOTTOM,
    paths::GEN_EDGE_LEFT,
    paths::GEN_EDGE_RIGHT,
    paths::MSG_FRAME_TOP,
    paths::MSG_FRAME_BOTTOM,
    paths::BUTTON_LONG_OFF,
    paths::BUTTON_LONG_ON,
    paths::BUTTON_XTRALONG_OFF,
    paths::BUTTON_XTRALONG_ON,
    paths::BUTTON_SHORT_OFF,
    paths::BUTTON_SHORT_ON,
    paths::HSCROLL_LEFT,
    paths::HSCROLL_RIGHT,
    paths::HSCROLL_LINE,
    paths::HSCROLL_MARKER,
    paths::SCROLL_UP,
    paths::SCROLL_DOWN,
    paths::SCROLL_VERT,
    paths::SCROLL_MARKER,
    paths::ARROW_LEFT,
    paths::ARROW_RIGHT,
    paths::DECOR_BLUE_LEFT,
    paths::DECOR_BLUE_RIGHT,
];

// Classic 2006 Parchment Palette
const INK_DARK: Color = Color::srgba(0.24, 0.12, 0.05, 0.98);
const INK_MUTED: Color = Color::srgba(0.38, 0.24, 0.12, 0.92);
const INK_ACTIVE: Color = Color::srgba(0.46, 0.12, 0.06, 0.98);
const BACKDROP_SCRIM: Color = Color::srgba(0.02, 0.015, 0.01, 0.58);
const CLASSIC_ROW_HL: Color = Color::srgba(0.56, 0.34, 0.14, 0.22);
const CLASSIC_RULE: Color = Color::srgba(0.42, 0.26, 0.13, 0.32);

// Remastered Dark-Gold Palette (Oblivion Remastered Options presentation)
const REM_BACKDROP: Color = Color::srgba(0.04, 0.028, 0.020, 0.88);
const REM_BAR_BG: Color = Color::srgba(0.03, 0.022, 0.016, 0.94);
const REM_ROW_BG: Color = Color::srgba(0.11, 0.085, 0.065, 0.72);
const REM_ROW_SELECTED: Color = Color::srgba(0.92, 0.88, 0.80, 0.94);
const REM_GOLD_RULE: Color = Color::srgba(0.76, 0.62, 0.36, 0.58);
const REM_GOLD_BRIGHT: Color = Color::srgb(0.88, 0.76, 0.48);
const REM_IVORY: Color = Color::srgb(0.95, 0.92, 0.85);
const REM_MUTED: Color = Color::srgb(0.70, 0.64, 0.55);
const REM_INK_ON_HL: Color = Color::srgb(0.14, 0.10, 0.06);
const REM_KEY_PILL_BG: Color = Color::srgba(0.18, 0.14, 0.10, 0.92);

const CLASSIC_VIDEO_VISIBLE_ROWS: usize = 13;
const CLASSIC_REMAP_VISIBLE_ROWS: usize = 14;
const CLASSIC_FEATURES_VISIBLE_ROWS: usize = 10;
const REMASTERED_VISIBLE_ROWS: usize = 11;

// Re-export thin FNV-hiding predicates owned by `nvf_play::oblivion_options_filter`.
pub use nvf_play::oblivion_options_filter::{
    hide_shared_control, hide_shared_control_row, hide_shared_setting, hide_shared_tab,
    is_fnv_only_control_enum, is_fnv_only_control_row, is_fnv_only_control_table_name,
    is_fnv_only_setting, is_fnv_only_tab,
};

// =============================================================================
// Authentic Oblivion Options Model (Shared by Classic 2006 + Remastered Views)
// =============================================================================

/// Where Options was opened from — governs Return/Esc routing and bottom prompt wording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptionsOrigin {
    #[default]
    PauseMenu,
    MainMenu,
}

impl OptionsOrigin {
    pub const fn return_label(self) -> &'static str {
        match self {
            Self::MainMenu => "Return to Main Menu",
            Self::PauseMenu => "Return to Pause Menu",
        }
    }
}

/// Active screen within the authentic Oblivion Options menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptionsPage {
    /// Classic 2006 parchment Options Hub (`Video`, `Audio`, `Gameplay`, `Controls`,
    /// `TES4F Features & Tweaks`, `Return`).
    #[default]
    Hub,
    Video,
    Audio,
    Gameplay,
    Controls,
    Remap,
    Features,
}

/// Top navigation tabs in the Remastered layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemasteredTab {
    #[default]
    Gameplay,
    Audio,
    Graphics,
    Features,
    KeyboardMouse,
    Controller,
}

impl RemasteredTab {
    pub const ALL: [Self; 6] = [
        Self::Gameplay,
        Self::Audio,
        Self::Graphics,
        Self::Features,
        Self::KeyboardMouse,
        Self::Controller,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Gameplay => "Gameplay",
            Self::Audio => "Audio",
            Self::Graphics => "Graphics",
            Self::Features => "TES4F Features & Tweaks",
            Self::KeyboardMouse => "Keyboard / Mouse",
            Self::Controller => "Controller",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Gameplay => "Gameplay",
            Self::Audio => "Audio",
            Self::Graphics => "Graphics",
            Self::Features => "TES4F",
            Self::KeyboardMouse => "KB / Mouse",
            Self::Controller => "Controller",
        }
    }

    pub const fn section_title(self) -> &'static str {
        match self {
            Self::Gameplay => "Gameplay Settings",
            Self::Audio => "Audio Mix",
            Self::Graphics => "General & Display",
            Self::Features => "Engine Enhancements",
            Self::KeyboardMouse => "Look & Key Bindings",
            Self::Controller => "Controller & Stick Layout",
        }
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as i32;
        Self::ALL[(idx + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    pub const fn from_page(page: OptionsPage, device: RemapDevice) -> Self {
        match page {
            OptionsPage::Hub | OptionsPage::Gameplay => Self::Gameplay,
            OptionsPage::Audio => Self::Audio,
            OptionsPage::Video => Self::Graphics,
            OptionsPage::Features => Self::Features,
            OptionsPage::Controls => Self::KeyboardMouse,
            OptionsPage::Remap => match device {
                RemapDevice::Joystick => Self::Controller,
                RemapDevice::Keyboard | RemapDevice::Mouse => Self::KeyboardMouse,
            },
        }
    }

    pub const fn to_page(self) -> OptionsPage {
        match self {
            Self::Gameplay => OptionsPage::Gameplay,
            Self::Audio => OptionsPage::Audio,
            Self::Graphics => OptionsPage::Video,
            Self::Features => OptionsPage::Features,
            Self::KeyboardMouse | Self::Controller => OptionsPage::Controls,
        }
    }
}

/// Device page on the authentic Oblivion Controls Remapping screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemapDevice {
    #[default]
    Keyboard,
    Mouse,
    Joystick,
}

impl RemapDevice {
    pub const ALL: [Self; 3] = [Self::Keyboard, Self::Mouse, Self::Joystick];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
            Self::Joystick => "Joystick",
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Keyboard => Self::Joystick,
            Self::Mouse => Self::Keyboard,
            Self::Joystick => Self::Mouse,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Keyboard => Self::Mouse,
            Self::Mouse => Self::Joystick,
            Self::Joystick => Self::Keyboard,
        }
    }
}

/// Classic Options Hub buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubAction {
    Video,
    Audio,
    Gameplay,
    Controls,
    Features,
    Return,
}

impl HubAction {
    pub const ALL: [Self; 6] = [
        Self::Video,
        Self::Audio,
        Self::Gameplay,
        Self::Controls,
        Self::Features,
        Self::Return,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Gameplay => "Gameplay",
            Self::Controls => "Controls",
            Self::Features => "TES4F Features & Tweaks",
            Self::Return => "Return",
        }
    }
}

/// All 20 authentic 2006 Oblivion remappable control actions in exact vanilla order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OblivionAction {
    Forward,
    Back,
    SlideLeft,
    SlideRight,
    Attack,
    Activate,
    Block,
    Cast,
    ReadyWeapon,
    Sneak,
    Run,
    AlwaysRun,
    AutoMove,
    Jump,
    ChangeView,
    Journal,
    Wait,
    QuickSave,
    QuickLoad,
    Grab,
}

impl OblivionAction {
    pub const ALL: [Self; 20] = [
        Self::Forward,
        Self::Back,
        Self::SlideLeft,
        Self::SlideRight,
        Self::Attack,
        Self::Activate,
        Self::Block,
        Self::Cast,
        Self::ReadyWeapon,
        Self::Sneak,
        Self::Run,
        Self::AlwaysRun,
        Self::AutoMove,
        Self::Jump,
        Self::ChangeView,
        Self::Journal,
        Self::Wait,
        Self::QuickSave,
        Self::QuickLoad,
        Self::Grab,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Forward => "Forward",
            Self::Back => "Back",
            Self::SlideLeft => "Slide Left",
            Self::SlideRight => "Slide Right",
            Self::Attack => "Attack",
            Self::Activate => "Activate",
            Self::Block => "Block",
            Self::Cast => "Cast",
            Self::ReadyWeapon => "Ready Weapon",
            Self::Sneak => "Sneak",
            Self::Run => "Run",
            Self::AlwaysRun => "Always Run",
            Self::AutoMove => "Auto Move",
            Self::Jump => "Jump",
            Self::ChangeView => "Change View",
            Self::Journal => "Journal",
            Self::Wait => "Wait",
            Self::QuickSave => "QuickSave",
            Self::QuickLoad => "QuickLoad",
            Self::Grab => "Grab",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Forward => "Move your character forward.",
            Self::Back => "Move your character backward.",
            Self::SlideLeft => "Strafe to the left.",
            Self::SlideRight => "Strafe to the right.",
            Self::Attack => "Swing your equipped weapon or draw a bow.",
            Self::Activate => "Interact with doors, NPCs, containers, and items.",
            Self::Block => "Raise your shield or weapon to block incoming blows.",
            Self::Cast => "Cast your currently active spell.",
            Self::ReadyWeapon => "Draw or sheathe your equipped weapon.",
            Self::Sneak => "Toggle stealth crouch to move silently and pickpocket.",
            Self::Run => "Hold to run (or walk while Always Run is enabled).",
            Self::AlwaysRun => "Toggle between running and walking by default.",
            Self::AutoMove => "Toggle continuous forward movement.",
            Self::Jump => "Leap upward into the air.",
            Self::ChangeView => "Toggle between first-person and third-person camera.",
            Self::Journal => "Open your character sheet, inventory, magic, and map.",
            Self::Wait => "Pass in-game hours while resting in place.",
            Self::QuickSave => "Immediately save your game to the QuickSave slot.",
            Self::QuickLoad => "Reload your most recent QuickSave.",
            Self::Grab => "Hold to pick up and move loose physics objects.",
        }
    }

    /// Corresponding shared `nvf_play::bindings::Control`, or `None` for Oblivion-specific `Cast`.
    pub const fn engine_control(self) -> Option<Control> {
        match self {
            Self::Forward => Some(Control::Forward),
            Self::Back => Some(Control::Back),
            Self::SlideLeft => Some(Control::SlideLeft),
            Self::SlideRight => Some(Control::SlideRight),
            Self::Attack => Some(Control::Use),
            Self::Activate => Some(Control::Activate),
            Self::Block => Some(Control::Block),
            Self::Cast => None,
            Self::ReadyWeapon => Some(Control::ReadyItem),
            Self::Sneak => Some(Control::CrouchSneak),
            Self::Run => Some(Control::Run),
            Self::AlwaysRun => Some(Control::AlwaysRun),
            Self::AutoMove => Some(Control::AutoMove),
            Self::Jump => Some(Control::Jump),
            Self::ChangeView => Some(Control::TogglePov),
            Self::Journal => Some(Control::MenuMode),
            Self::Wait => Some(Control::Rest),
            Self::QuickSave => Some(Control::QuickSave),
            Self::QuickLoad => Some(Control::QuickLoad),
            Self::Grab => Some(Control::Grab),
        }
    }
}

/// Unique identifier for every setting row across all 5 authentic Oblivion categories
/// plus `TES4F Features & Tweaks`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OptionId {
    // ---- Video / Display (27 authentic 2006 Oblivion rows) ----
    Resolution,
    Brightness,
    TextureSize,
    TreeFade,
    ActorFade,
    ItemFade,
    ObjectFade,
    GrassDistance,
    ViewDistance,
    DistantLand,
    DistantBuildings,
    DistantTrees,
    IntShadows,
    ExtShadows,
    SelfShadows,
    ShadowsOnGrass,
    TreeCanopyShadows,
    ShadowFiltering,
    SpecularDist,
    HdrLighting,
    BloomLighting,
    WaterDetail,
    WaterReflections,
    WaterRipples,
    WindowReflections,
    BloodDecals,
    AntiAliasing,

    // ---- Gameplay (7 authentic 2006 Oblivion rows) ----
    Difficulty,
    GeneralSubtitles,
    DialogueSubtitles,
    Crosshair,
    SaveOnRest,
    SaveOnWait,
    SaveOnTravel,

    // ---- Audio (5 authentic 2006 Oblivion sliders) ----
    MasterVolume,
    VoiceVolume,
    EffectVolume,
    FootstepVolume,
    MusicVolume,

    // ---- Controls (Mouse Sensitivity, Invert Y, Swap Stick Controls) ----
    MouseSensitivity,
    InvertY,
    SwapStickControls,
    StickHorizontal,
    StickVertical,
    ControllerRumble,

    // ---- TES4F Features & Tweaks (Oblivion-clean engine features — all 4 categories) ----
    UiLayout,
    OblivionNavigation,
    FieldOfView,
    VSync,
    FrameRateCap,
    DistantVwdTerrainLod,
    AnisotropicFiltering,
    AutoSprintAlwaysRun,
    QuickLoot,
    FastTravel,
    DebugOverlay,
    // Category 1 — Terrain & Distance
    FullDetail,
    TerrainAntiTiling,
    TerrainHeightBlend,
    TerrainParallax,
    MeshTerrainBlend,
    DistantObjects,
    DistantLights,
    // Category 2 — Lighting, RT & Atmosphere
    AmbientOcclusion,
    Ssgi,
    RtBounceLight,
    RtBounceLightOutdoors,
    RtLampShadows,
    PhysicalPbr,
    SubsurfaceScattering,
    VolumetricClouds,
    LightShafts,
    VolumetricLight,
    AerialPerspective,
    NightSkyDetail,
    TonemapPreset,
    EyeAdaptation,
    // Category 3 — Shadows & Water
    SunShadows,
    ShadowResolution,
    ShadowDistance,
    LightShadows,
    WaterMirror,
    // Category 4 — Upscaling, Frame Gen & Animation
    Upscaler,
    UpscalerQuality,
    FrameGeneration,
    LatencyReduction,
    HeadTracking,
    FootIk,
    NpcDiagonalMovement,
    SeamlessDoors,
    Sprint,
    MovementInertia,
    AnimationSmoothing,
    ThirdPersonMotion,
    ShowFirstPersonBody,
}

pub const VIDEO_OPTIONS: [OptionId; 27] = [
    OptionId::Resolution,
    OptionId::Brightness,
    OptionId::TextureSize,
    OptionId::TreeFade,
    OptionId::ActorFade,
    OptionId::ItemFade,
    OptionId::ObjectFade,
    OptionId::GrassDistance,
    OptionId::ViewDistance,
    OptionId::DistantLand,
    OptionId::DistantBuildings,
    OptionId::DistantTrees,
    OptionId::IntShadows,
    OptionId::ExtShadows,
    OptionId::SelfShadows,
    OptionId::ShadowsOnGrass,
    OptionId::TreeCanopyShadows,
    OptionId::ShadowFiltering,
    OptionId::SpecularDist,
    OptionId::HdrLighting,
    OptionId::BloomLighting,
    OptionId::WaterDetail,
    OptionId::WaterReflections,
    OptionId::WaterRipples,
    OptionId::WindowReflections,
    OptionId::BloodDecals,
    OptionId::AntiAliasing,
];

pub const GAMEPLAY_OPTIONS: [OptionId; 7] = [
    OptionId::Difficulty,
    OptionId::GeneralSubtitles,
    OptionId::DialogueSubtitles,
    OptionId::Crosshair,
    OptionId::SaveOnRest,
    OptionId::SaveOnWait,
    OptionId::SaveOnTravel,
];

pub const AUDIO_OPTIONS: [OptionId; 5] = [
    OptionId::MasterVolume,
    OptionId::VoiceVolume,
    OptionId::EffectVolume,
    OptionId::FootstepVolume,
    OptionId::MusicVolume,
];

pub const CONTROLS_OPTIONS: [OptionId; 3] = [
    OptionId::MouseSensitivity,
    OptionId::InvertY,
    OptionId::SwapStickControls,
];

pub const FEATURES_OPTIONS: [OptionId; 50] = [
    OptionId::UiLayout,
    OptionId::OblivionNavigation,
    OptionId::FieldOfView,
    OptionId::VSync,
    OptionId::FrameRateCap,
    OptionId::DistantVwdTerrainLod,
    OptionId::AnisotropicFiltering,
    OptionId::AutoSprintAlwaysRun,
    OptionId::QuickLoot,
    OptionId::FastTravel,
    OptionId::DebugOverlay,
    // Category 1 — Terrain & Distance
    OptionId::FullDetail,
    OptionId::TerrainAntiTiling,
    OptionId::TerrainHeightBlend,
    OptionId::TerrainParallax,
    OptionId::MeshTerrainBlend,
    OptionId::DistantObjects,
    OptionId::DistantLights,
    // Category 2 — Lighting, RT & Atmosphere
    OptionId::AmbientOcclusion,
    OptionId::Ssgi,
    OptionId::RtBounceLight,
    OptionId::RtBounceLightOutdoors,
    OptionId::RtLampShadows,
    OptionId::PhysicalPbr,
    OptionId::SubsurfaceScattering,
    OptionId::VolumetricClouds,
    OptionId::LightShafts,
    OptionId::VolumetricLight,
    OptionId::AerialPerspective,
    OptionId::NightSkyDetail,
    OptionId::TonemapPreset,
    OptionId::EyeAdaptation,
    // Category 3 — Shadows & Water
    OptionId::SunShadows,
    OptionId::ShadowResolution,
    OptionId::ShadowDistance,
    OptionId::LightShadows,
    OptionId::WaterMirror,
    // Category 4 — Upscaling, Frame Gen & Animation
    OptionId::Upscaler,
    OptionId::UpscalerQuality,
    OptionId::FrameGeneration,
    OptionId::LatencyReduction,
    OptionId::HeadTracking,
    OptionId::FootIk,
    OptionId::NpcDiagonalMovement,
    OptionId::SeamlessDoors,
    OptionId::Sprint,
    OptionId::MovementInertia,
    OptionId::AnimationSmoothing,
    OptionId::ThirdPersonMotion,
    OptionId::ShowFirstPersonBody,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlWidget {
    Slider,
    Toggle,
    Choice,
}

impl OptionId {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Resolution => "Resolution",
            Self::Brightness => "Brightness",
            Self::TextureSize => "Texture Size",
            Self::TreeFade => "Tree Fade",
            Self::ActorFade => "Actor Fade",
            Self::ItemFade => "Item Fade",
            Self::ObjectFade => "Object Fade",
            Self::GrassDistance => "Grass Distance",
            Self::ViewDistance => "View Distance",
            Self::DistantLand => "Distant Land",
            Self::DistantBuildings => "Distant Buildings",
            Self::DistantTrees => "Distant Trees",
            Self::IntShadows => "Int. Shadows",
            Self::ExtShadows => "Ext. Shadows",
            Self::SelfShadows => "Self Shadows",
            Self::ShadowsOnGrass => "Shadows on Grass",
            Self::TreeCanopyShadows => "Tree Canopy Shadows",
            Self::ShadowFiltering => "Shadow Filtering",
            Self::SpecularDist => "Specular Dist",
            Self::HdrLighting => "HDR Lighting",
            Self::BloomLighting => "Bloom Lighting",
            Self::WaterDetail => "Water Detail",
            Self::WaterReflections => "Water Reflections",
            Self::WaterRipples => "Water Ripples",
            Self::WindowReflections => "Window Reflections",
            Self::BloodDecals => "Blood Decals",
            Self::AntiAliasing => "Anti-aliasing",
            Self::Difficulty => "Difficulty",
            Self::GeneralSubtitles => "General Subtitles",
            Self::DialogueSubtitles => "Dialogue Subtitles",
            Self::Crosshair => "Crosshair",
            Self::SaveOnRest => "Save on Rest",
            Self::SaveOnWait => "Save on Wait",
            Self::SaveOnTravel => "Save on Travel",
            Self::MasterVolume => "Master Volume",
            Self::VoiceVolume => "Voice Volume",
            Self::EffectVolume => "Effect Volume",
            Self::FootstepVolume => "Footstep Volume",
            Self::MusicVolume => "Music Volume",
            Self::MouseSensitivity => "Mouse Sensitivity",
            Self::InvertY => "Invert Y",
            Self::StickHorizontal => "Horizontal Sensitivity",
            Self::StickVertical => "Vertical Sensitivity",
            Self::ControllerRumble => "Rumble",
            Self::SwapStickControls => "Swap Stick Controls",
            Self::UiLayout => "UI Layout",
            Self::OblivionNavigation => "Oblivion Navigation",
            Self::FieldOfView => "Field of View",
            Self::VSync => "VSync",
            Self::FrameRateCap => "Frame Rate Cap",
            Self::DistantVwdTerrainLod => "Distant VWD & L4 Terrain LOD",
            Self::AnisotropicFiltering => "Anisotropic Filtering",
            Self::AutoSprintAlwaysRun => "Auto-Sprint / Always Run",
            Self::QuickLoot => "Quick Loot",
            Self::FastTravel => "Fast Travel",
            Self::DebugOverlay => "Debug Overlay",
            Self::FullDetail => "Full-Detail Scenery",
            Self::TerrainAntiTiling => "Terrain Anti-Tiling",
            Self::TerrainHeightBlend => "Terrain Height Blend",
            Self::TerrainParallax => "Terrain Parallax",
            Self::MeshTerrainBlend => "Mesh-Terrain Blend",
            Self::DistantObjects => "Distant Objects",
            Self::DistantLights => "Distant Lights",
            Self::AmbientOcclusion => "Ambient Occlusion",
            Self::Ssgi => "Screen-Space GI",
            Self::RtBounceLight => "RT Bounce Light",
            Self::RtBounceLightOutdoors => "RT Outdoor Bounce",
            Self::RtLampShadows => "RT Lamp Shadows",
            Self::PhysicalPbr => "Physical Lighting",
            Self::SubsurfaceScattering => "Subsurface Scattering",
            Self::VolumetricClouds => "Volumetric Clouds",
            Self::LightShafts => "Sun Light Shafts",
            Self::VolumetricLight => "Volumetric Light",
            Self::AerialPerspective => "Aerial Perspective",
            Self::NightSkyDetail => "Night Sky Detail",
            Self::TonemapPreset => "Tonemap Preset",
            Self::EyeAdaptation => "Eye Adaptation",
            Self::SunShadows => "Sun Shadows",
            Self::ShadowResolution => "Shadow Resolution",
            Self::ShadowDistance => "Shadow Distance",
            Self::LightShadows => "Point Light Shadows",
            Self::WaterMirror => "Mirror Water",
            Self::Upscaler => "Upscaler",
            Self::UpscalerQuality => "Upscaler Quality",
            Self::FrameGeneration => "Frame Generation",
            Self::LatencyReduction => "Low Latency Mode",
            Self::HeadTracking => "Actor Head Tracking",
            Self::FootIk => "Actor Foot IK",
            Self::NpcDiagonalMovement => "NPC Diagonal Movement",
            Self::SeamlessDoors => "Seamless Doors",
            Self::Sprint => "Sprint",
            Self::MovementInertia => "Movement Inertia",
            Self::AnimationSmoothing => "Animation Smoothing",
            Self::ThirdPersonMotion => "Third-Person Motion",
            Self::ShowFirstPersonBody => "Show first-person body",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Resolution => "Select the display resolution used to render Cyrodiil.",
            Self::Brightness => "Adjust overall screen brightness for dungeons and night travel.",
            Self::TextureSize => "Choose world texture resolution (Small, Medium, or Large).",
            Self::TreeFade => "Distance at which full-detail trees fade out.",
            Self::ActorFade => "Distance at which NPCs and creatures remain visible.",
            Self::ItemFade => "Distance at which loose items and clutter remain visible.",
            Self::ObjectFade => "Distance at which architecture, rocks, and props fade out.",
            Self::GrassDistance => "Distance at which Cyrodiil's ground cover grass is drawn.",
            Self::ViewDistance => "Overall exterior view distance across the worldspace.",
            Self::DistantLand => "Render distant mountain ranges and terrain LOD across Cyrodiil.",
            Self::DistantBuildings => "Render distant cities, ruins, and landmarks on the horizon.",
            Self::DistantTrees => "Render distant forest billboards beyond the loaded cells.",
            Self::IntShadows => "Maximum shadow budget for interior point lights and torches.",
            Self::ExtShadows => "Exterior sun shadow distance and cascade reach.",
            Self::SelfShadows => "Enable actors to cast fine shadows onto themselves.",
            Self::ShadowsOnGrass => "Allow terrain and sun shadows to darken ground grass.",
            Self::TreeCanopyShadows => "Cast overhead canopy and cloud shadows across the landscape.",
            Self::ShadowFiltering => "Smooth shadow edges (Off, Low, or High filtering).",
            Self::SpecularDist => "Distance at which metallic and wet surface highlights render.",
            Self::HdrLighting => "Enable high dynamic range lighting and tone mapping.",
            Self::BloomLighting => "Enable soft bloom glow around bright sunlight and spells.",
            Self::WaterDetail => "Select Normal or High shader detail for rivers and lakes.",
            Self::WaterReflections => "Reflect sky, terrain, and landmarks on water surfaces.",
            Self::WaterRipples => "Animate water surface ripples when wading or casting spells.",
            Self::WindowReflections => "Enable reflective sheen on glass windows and surfaces.",
            Self::BloodDecals => "Control combat blood decal density (Off, Low, or High).",
            Self::AntiAliasing => "Smooth jagged polygon edges (Off, 2x, 4x, or 8x MSAA).",
            Self::Difficulty => "Scale combat damage dealt and taken (0 = Novice, 50 = Default, 100 = Master).",
            Self::GeneralSubtitles => "Display subtitles for overheard ambient speech outside dialogue.",
            Self::DialogueSubtitles => "Display subtitles during conversations with NPCs.",
            Self::Crosshair => "Show or hide the center aiming reticle during exploration.",
            Self::SaveOnRest => "Automatically save when waking up after sleeping in a bed.",
            Self::SaveOnWait => "Automatically save after passing time with the Wait menu.",
            Self::SaveOnTravel => "Automatically save when transitioning through doors or fast travel.",
            Self::MasterVolume => "Master volume multiplier applied to all game audio.",
            Self::VoiceVolume => "Volume for spoken NPC dialogue and ambient voice lines.",
            Self::EffectVolume => "Volume for combat impacts, spells, UI clicks, and world SFX.",
            Self::FootstepVolume => "Volume for player and NPC footsteps across surfaces.",
            Self::MusicVolume => "Volume for Cyrodiil exploration, town, dungeon, and combat music.",
            Self::MouseSensitivity => "Adjust horizontal and vertical camera look speed.",
            Self::InvertY => "Invert vertical camera pitch when looking up and down.",
            Self::StickHorizontal => "Adjust the look stick speed.",
            Self::StickVertical => "Adjust vertical speed relative to horizontal stick movement.",
            Self::ControllerRumble => "Enable controller vibration.",
            Self::SwapStickControls => "Swap Left Stick (Move) and Right Stick (Look) on controllers.",
            Self::UiLayout => "Switch immediately between Classic (2006) parchment and Remastered tabbed UI.",
            Self::OblivionNavigation => "Choose Oblivion pathfinding for NPCs and Quest Pilot: Classic PGRD, Hybrid (PGRD + Physics), or Runtime NavMesh.",
            Self::FieldOfView => "Adjust horizontal field of view in degrees (75° is original default).",
            Self::VSync => "Synchronize frame presentation to your monitor refresh rate to prevent tearing.",
            Self::FrameRateCap => "Limit maximum frames per second to stabilize frametimes.",
            Self::DistantVwdTerrainLod => "Enable Oblivion Distant VWD meshes and Level-4 terrain LOD rings.",
            Self::AnisotropicFiltering => "Sharpen angled ground and road textures at distance.",
            Self::AutoSprintAlwaysRun => "Enable Always Run by default and modern sprint support.",
            Self::QuickLoot => "Show a live quick-loot container preview without opening the full screen.",
            Self::FastTravel => "Allow fast traveling to discovered map markers on the Cyrodiil map.",
            Self::DebugOverlay => "Display live performance metrics and engine debug overlay.",
            Self::FullDetail => "Extend full-detail static architecture and trees beyond loaded cells (7x7 or 9x9).",
            Self::TerrainAntiTiling => "Break up repeating ground texture grids across Cyrodiil hillsides.",
            Self::TerrainHeightBlend => "Blend landscape layers sharply along stones, roots, and clumped edges.",
            Self::TerrainParallax => "Add depth relief to ground and road materials that supply height maps.",
            Self::MeshTerrainBlend => "Softly blend rocks, ruins, and architecture into the surrounding ground.",
            Self::DistantObjects => "Draw unflagged distant buildings, ruins, and landmarks out to 8 or 12 cells.",
            Self::DistantLights => "Keep distant torch, campfire, and city street lights visible across valleys.",
            Self::AmbientOcclusion => "Add soft screen-space contact shading inside crevices, alcoves, and foliage.",
            Self::Ssgi => "Enable screen-space global illumination for subtle indirect light bounce.",
            Self::RtBounceLight => "Use hardware ray-traced diffuse bounce lighting inside interiors.",
            Self::RtBounceLightOutdoors => "Extend ray-traced diffuse bounce lighting to Cyrodiil exteriors.",
            Self::RtLampShadows => "Cast hardware ray-traced shadows from torches, braziers, and lamps.",
            Self::PhysicalPbr => "Enable physically calibrated sunlight, sky scattering, and PBR shading.",
            Self::SubsurfaceScattering => "Add soft translucent light scatter through skin, leaves, and cloth.",
            Self::VolumetricClouds => "Render multi-layered 3D volumetric cloudscapes across Cyrodiil.",
            Self::LightShafts => "Cast volumetric sunbeams through forest canopies and city arches.",
            Self::VolumetricLight => "Add atmospheric light scattering around bright sunbeams and torches.",
            Self::AerialPerspective => "Blend distant mountains and ruins with physically scaled atmospheric haze.",
            Self::NightSkyDetail => "Add star twinkle, lunar atmospheric halo, and moonlit cloud edges at night.",
            Self::TonemapPreset => "Choose the display tonemapping curve and visual colour grading preset.",
            Self::EyeAdaptation => "Automatically adjust exposure when stepping between bright exteriors and caves.",
            Self::SunShadows => "Control exterior sun shadow mode (Off, Performance, or Quality cascades).",
            Self::ShadowResolution => "Set shadow map resolution for exterior sun and local shadows.",
            Self::ShadowDistance => "Choose how far exterior sun shadows extend across the terrain.",
            Self::LightShadows => "Control shadow-casting budget for interior candles, torches, and spells.",
            Self::WaterMirror => "Render crisp planar mirror reflections across rivers and Lake Rumare.",
            Self::Upscaler => "Select GPU upscaling technology (FSR, DLSS, or XeSS where supported).",
            Self::UpscalerQuality => "Choose upscaler render resolution preset from Performance to Native.",
            Self::FrameGeneration => "Enable GPU frame interpolation for smoother frame delivery.",
            Self::LatencyReduction => "Minimize render queue latency for more responsive combat input.",
            Self::HeadTracking => "Allow NPCs to turn their heads naturally toward speakers and the player.",
            Self::FootIk => "Align character feet cleanly onto stairs, slopes, and uneven cobblestones.",
            Self::NpcDiagonalMovement => "Blend smooth diagonal locomotion cycles for walking and running NPCs.",
            Self::SeamlessDoors => "Stream interior and exterior portals seamlessly without loading fades.",
            Self::Sprint => "Enable modern sprint movement consuming fatigue while running.",
            Self::MovementInertia => "Add realistic momentum and weight when starting, stopping, or turning.",
            Self::AnimationSmoothing => "Smoothly crossfade locomotion and combat animation state transitions.",
            Self::ThirdPersonMotion => "Enable modern 360-degree third-person character turning and body lean.",
            Self::ShowFirstPersonBody => "Show your own torso and legs when looking down in first person (arms and weapons always stay visible).",
        }
    }

    pub const fn widget(self) -> ControlWidget {
        match self {
            Self::Brightness
            | Self::TreeFade
            | Self::ActorFade
            | Self::ItemFade
            | Self::ObjectFade
            | Self::GrassDistance
            | Self::ViewDistance
            | Self::IntShadows
            | Self::ExtShadows
            | Self::SpecularDist
            | Self::Difficulty
            | Self::MasterVolume
            | Self::VoiceVolume
            | Self::EffectVolume
            | Self::FootstepVolume
            | Self::MusicVolume
            | Self::StickHorizontal
            | Self::StickVertical
            | Self::MouseSensitivity
            | Self::FieldOfView => ControlWidget::Slider,

            Self::DistantLand
            | Self::DistantBuildings
            | Self::DistantTrees
            | Self::SelfShadows
            | Self::ShadowsOnGrass
            | Self::TreeCanopyShadows
            | Self::HdrLighting
            | Self::BloomLighting
            | Self::WaterReflections
            | Self::WaterRipples
            | Self::WindowReflections
            | Self::GeneralSubtitles
            | Self::DialogueSubtitles
            | Self::Crosshair
            | Self::SaveOnRest
            | Self::SaveOnWait
            | Self::SaveOnTravel
            | Self::InvertY
            | Self::ControllerRumble
            | Self::SwapStickControls
            | Self::DistantVwdTerrainLod
            | Self::AutoSprintAlwaysRun
            | Self::QuickLoot
            | Self::FastTravel
            | Self::DebugOverlay
            | Self::TerrainAntiTiling
            | Self::TerrainHeightBlend
            | Self::TerrainParallax
            | Self::MeshTerrainBlend
            | Self::DistantLights
            | Self::AmbientOcclusion
            | Self::Ssgi
            | Self::RtBounceLight
            | Self::RtBounceLightOutdoors
            | Self::RtLampShadows
            | Self::PhysicalPbr
            | Self::SubsurfaceScattering
            | Self::LightShafts
            | Self::VolumetricLight
            | Self::AerialPerspective
            | Self::NightSkyDetail
            | Self::EyeAdaptation
            | Self::WaterMirror
            | Self::LatencyReduction
            | Self::HeadTracking
            | Self::FootIk
            | Self::NpcDiagonalMovement
            | Self::SeamlessDoors
            | Self::Sprint
            | Self::MovementInertia
            | Self::AnimationSmoothing
            | Self::ThirdPersonMotion
            | Self::ShowFirstPersonBody => ControlWidget::Toggle,

            Self::Resolution
            | Self::TextureSize
            | Self::ShadowFiltering
            | Self::WaterDetail
            | Self::BloodDecals
            | Self::AntiAliasing
            | Self::UiLayout
            | Self::OblivionNavigation
            | Self::VSync
            | Self::FrameRateCap
            | Self::AnisotropicFiltering
            | Self::FullDetail
            | Self::DistantObjects
            | Self::VolumetricClouds
            | Self::TonemapPreset
            | Self::SunShadows
            | Self::ShadowResolution
            | Self::ShadowDistance
            | Self::LightShadows
            | Self::Upscaler
            | Self::UpscalerQuality
            | Self::FrameGeneration => ControlWidget::Choice,
        }
    }

    /// Primary live `nvf_play::settings::Settings` registry key (when one exists).
    pub const fn engine_key(self) -> Option<&'static str> {
        match self {
            Self::Resolution => Some("resolution"),
            Self::TextureSize => Some("texture-size"),
            Self::TreeFade => Some("tree-distance"),
            Self::ActorFade => Some("actor-distance"),
            Self::ItemFade => Some("item-distance"),
            Self::ObjectFade => Some("object-distance"),
            Self::GrassDistance => Some("grass-distance"),
            Self::DistantLand => Some("distant-lod"),
            Self::DistantBuildings => Some("distant-objects"),
            Self::IntShadows => Some("light-shadows"),
            Self::ExtShadows => Some("shadow-distance"),
            Self::SelfShadows => Some("fine-shadows"),
            Self::ShadowsOnGrass => Some("terrain-shadows"),
            Self::TreeCanopyShadows => Some("cloud-shadows"),
            Self::ShadowFiltering => Some("shadow-filter"),
            Self::HdrLighting => Some("hdr-output"),
            Self::BloomLighting => Some("bloom"),
            Self::WaterDetail => Some("water-effects"),
            Self::WaterReflections => Some("water-reflections"),
            Self::WaterRipples => Some("water-effects"),
            Self::WindowReflections => Some("screen-space-reflections"),
            Self::BloodDecals => Some("decal-limit"),
            Self::AntiAliasing => Some("anti-aliasing"),
            Self::GeneralSubtitles => Some("general-subtitles"),
            Self::DialogueSubtitles => Some("dialogue-subtitles"),
            Self::SaveOnRest => Some("autosave-sleep"),
            Self::SaveOnWait => Some("autosave-wait"),
            Self::SaveOnTravel => Some("autosave-travel"),
            Self::MasterVolume => Some("volume-master"),
            Self::VoiceVolume => Some("volume-voice"),
            Self::EffectVolume => Some("volume-effects"),
            Self::FootstepVolume => Some("volume-footstep"),
            Self::MusicVolume => Some("volume-music"),
            Self::FieldOfView => Some("field-of-view"),
            Self::VSync => Some("display-sync"),
            Self::FrameRateCap => Some("frame-cap"),
            Self::DistantVwdTerrainLod => Some("distant-lod"),
            Self::AnisotropicFiltering => Some("anisotropic"),
            Self::QuickLoot => Some("quick-loot"),
            Self::DebugOverlay => Some("overlay"),
            Self::FullDetail => Some("full-detail"),
            Self::TerrainAntiTiling => Some("terrain-anti-tiling"),
            Self::TerrainHeightBlend => Some("terrain-height-blend"),
            Self::TerrainParallax => Some("terrain-parallax"),
            Self::MeshTerrainBlend => Some("mesh-terrain-blend"),
            Self::DistantObjects => Some("distant-objects"),
            Self::DistantLights => Some("distant-lights"),
            Self::AmbientOcclusion => Some("ambient-occlusion"),
            Self::Ssgi => Some("ssgi"),
            Self::RtBounceLight => Some("rt-bounce-light"),
            Self::RtBounceLightOutdoors => Some("rt-bounce-light-outdoors"),
            Self::RtLampShadows => Some("rt-lamp-shadows"),
            Self::PhysicalPbr => Some("physical-pbr"),
            Self::SubsurfaceScattering => Some("subsurface-scattering"),
            Self::VolumetricClouds => Some("volumetric-clouds"),
            Self::LightShafts => Some("light-shafts"),
            Self::VolumetricLight => Some("volumetric-light"),
            Self::AerialPerspective => Some("aerial-perspective"),
            Self::NightSkyDetail => Some("night-sky-detail"),
            Self::TonemapPreset => Some("tonemap-preset"),
            Self::EyeAdaptation => Some("eye-adaptation"),
            Self::SunShadows => Some("sun-shadows"),
            Self::ShadowResolution => Some("shadow-resolution"),
            Self::ShadowDistance => Some("shadow-distance"),
            Self::LightShadows => Some("light-shadows"),
            Self::WaterMirror => Some("water-mirror"),
            Self::Upscaler => Some("upscaler"),
            Self::UpscalerQuality => Some("upscaler-quality"),
            Self::FrameGeneration => Some("frame-generation"),
            Self::LatencyReduction => Some("latency-reduction"),
            Self::HeadTracking => Some("head-tracking"),
            Self::FootIk => Some("foot-ik"),
            Self::NpcDiagonalMovement => Some("npc-diagonal-movement"),
            Self::SeamlessDoors => Some("seamless-doors"),
            Self::Sprint => Some("sprint"),
            Self::MovementInertia => Some("movement-inertia"),
            Self::AnimationSmoothing => Some("animation-smoothing"),
            Self::ThirdPersonMotion => Some("third-person-motion"),
            Self::ShowFirstPersonBody => Some("first-person-body"),
            _ => None,
        }
    }
}

/// Oblivion-specific settings not yet owned by a separate engine resource (plus fallback
/// storage for unit tests / minimal apps where renderer rows are not registered).
#[derive(Resource, Clone, Debug)]
pub struct OblivionExtraSettings {
    pub resolution_idx: usize,
    pub brightness: f32,
    pub texture_size_idx: usize,
    pub view_distance: f32,
    pub distant_buildings: bool,
    pub distant_trees: bool,
    pub int_shadows: f32,
    pub ext_shadows: f32,
    pub self_shadows: bool,
    pub shadows_on_grass: bool,
    pub tree_canopy_shadows: bool,
    pub shadow_filtering_idx: usize,
    pub specular_dist: f32,
    pub hdr_lighting: bool,
    pub bloom_lighting: bool,
    pub water_detail_idx: usize,
    pub water_reflections: bool,
    pub water_ripples: bool,
    pub window_reflections: bool,
    pub blood_decals_idx: usize,
    pub anti_aliasing_idx: usize,
    pub tree_fade: f32,
    pub actor_fade: f32,
    pub item_fade: f32,
    pub object_fade: f32,
    pub grass_distance: f32,
    pub distant_land: bool,
    pub general_subtitles: bool,
    pub dialogue_subtitles: bool,
    pub crosshair: bool,
    pub save_on_rest: bool,
    pub save_on_wait: bool,
    pub save_on_travel: bool,
    pub master_volume: f32,
    pub voice_volume: f32,
    pub effect_volume: f32,
    pub footstep_volume: f32,
    pub music_volume: f32,
    pub swap_sticks: bool,
    pub fov_part: f32,
    pub vsync_idx: usize,
    pub frame_cap_idx: usize,
    pub anisotropic_idx: usize,
    pub auto_sprint: bool,
    pub quick_loot: bool,
    pub fast_travel: bool,
    pub debug_overlay: bool,
    /// Oblivion's dedicated Cast Spell binding (`C` on keyboard, `--` on mouse, `LT`/Btn 7 on pad).
    pub cast_key: Option<KeyCode>,
    pub cast_mouse: Option<MouseButton>,
    pub cast_pad: Option<PadInput>,
    /// Fallback bool/choice storage for NVForever engine enhancement rows when running
    /// minimal headless test apps that don't register the full renderer `Settings` table.
    pub engine_bool_fallback: std::collections::BTreeMap<OptionId, bool>,
    pub engine_choice_fallback: std::collections::BTreeMap<OptionId, usize>,
}

impl Default for OblivionExtraSettings {
    fn default() -> Self {
        Self {
            resolution_idx: 3, // 1920 x 1080
            brightness: 0.5,
            texture_size_idx: 2, // Large
            view_distance: 0.85,
            distant_buildings: true,
            distant_trees: true,
            int_shadows: 0.45,
            ext_shadows: 0.35,
            self_shadows: false,
            shadows_on_grass: false,
            tree_canopy_shadows: true,
            shadow_filtering_idx: 0, // Off
            specular_dist: 0.50,
            hdr_lighting: true,
            bloom_lighting: false,
            water_detail_idx: 0, // Normal
            water_reflections: true,
            water_ripples: true,
            window_reflections: true,
            blood_decals_idx: 2, // High
            anti_aliasing_idx: 0, // Off
            tree_fade: 0.65,
            actor_fade: 0.40,
            item_fade: 0.30,
            object_fade: 0.45,
            grass_distance: 0.45,
            distant_land: true,
            general_subtitles: true,
            dialogue_subtitles: true,
            crosshair: true,
            save_on_rest: true,
            save_on_wait: true,
            save_on_travel: true,
            master_volume: 0.90,
            voice_volume: 0.75,
            effect_volume: 0.75,
            footstep_volume: 0.75,
            music_volume: 0.40,
            swap_sticks: false,
            fov_part: 0.375, // ~75 deg
            vsync_idx: 1,    // On
            frame_cap_idx: 0, // Uncapped
            anisotropic_idx: 3, // 8x
            auto_sprint: true,
            quick_loot: true,
            fast_travel: true,
            debug_overlay: false,
            cast_key: Some(KeyCode::KeyC),
            cast_mouse: None,
            cast_pad: Some(PadInput::Button(GamepadButton::LeftTrigger2)),
            engine_bool_fallback: std::collections::BTreeMap::new(),
            engine_choice_fallback: std::collections::BTreeMap::new(),
        }
    }
}

fn fallback_choices_for(id: OptionId) -> &'static [&'static str] {
    match id {
        OptionId::FullDetail => &["Off", "7 x 7", "9 x 9"],
        OptionId::DistantObjects => &["Off", "8 cells", "12 cells"],
        OptionId::VolumetricClouds => &["Off", "Low", "Medium", "High"],
        OptionId::TonemapPreset => &["Default", "Neutral", "Filmic", "Vibrant"],
        OptionId::SunShadows => &["Off", "Performance", "Quality"],
        OptionId::ShadowResolution => &["1024", "2048", "4096"],
        OptionId::ShadowDistance => &["Near", "Medium", "Far"],
        OptionId::LightShadows => &["Off", "Low", "Medium", "High"],
        OptionId::Upscaler => &["Off", "FSR", "DLSS", "XeSS"],
        OptionId::UpscalerQuality => &["Performance", "Balanced", "Quality", "Native"],
        OptionId::FrameGeneration => &["Off", "On"],
        _ => &["Off", "On"],
    }
}

const FALLBACK_RESOLUTIONS: [&str; 6] = [
    "640 x 480",
    "1280 x 720",
    "1600 x 900",
    "1920 x 1080",
    "2560 x 1440",
    "3840 x 2160",
];
const TEXTURE_SIZES: [&str; 3] = ["Small", "Medium", "Large"];
const SHADOW_FILTERING_CHOICES: [&str; 3] = ["Off", "Low", "High"];
const WATER_DETAIL_CHOICES: [&str; 2] = ["Normal", "High"];
const BLOOD_DECAL_CHOICES: [&str; 3] = ["Off", "Low", "High"];
const AA_CHOICES: [&str; 4] = ["Off", "2x", "4x", "8x"];
const VSYNC_CHOICES: [&str; 2] = ["Off", "On"];
const FRAME_CAP_CHOICES: [&str; 5] = ["Uncapped", "30", "60", "120", "144"];
const ANISO_CHOICES: [&str; 5] = ["Off", "2x", "4x", "8x", "16x"];

/// Live value snapshot read from the engine world for rendering.
#[derive(Clone, Debug)]
pub struct OptionSnapshot {
    pub id: OptionId,
    pub value_text: String,
    pub slider_frac: f32,
    pub bool_val: bool,
}

/// Live snapshot of a single remappable Oblivion control row.
#[derive(Clone, Debug)]
pub struct ActionBindSnapshot {
    pub action: OblivionAction,
    pub keyboard_text: String,
    pub mouse_text: String,
    pub joystick_text: String,
}

/// Queued mutation from UI clicks/keys/drags applied synchronously against `&mut World`.
#[derive(Clone, Debug)]
pub enum OptionCommand {
    Step(OptionId, i32),
    SetSlider(OptionId, f32),
    Toggle(OptionId),
    ResetPage(OptionsPage, Option<RemapDevice>),
    RebindKey(OblivionAction, KeyCode),
    RebindMouse(OblivionAction, MouseButton),
    RebindPad(OblivionAction, PadInput),
    ClearBinding(OblivionAction, RemapDevice),
}

/// Main state resource for the authentic Oblivion Options UI.
#[derive(Resource, Default)]
pub struct OblivionOptionsState {
    pub open: bool,
    pub origin: OptionsOrigin,
    pub page: OptionsPage,
    pub remastered_tab: RemasteredTab,
    pub remap_device: RemapDevice,
    pub selected: usize,
    pub scroll: usize,
    pub listening: Option<OblivionAction>,
    pub dragging: Option<OptionId>,
    pub snapshots: Vec<OptionSnapshot>,
    pub binds: Vec<ActionBindSnapshot>,
    pub pending: Vec<OptionCommand>,
    pub revision: u64,
    pub drawn_revision: Option<u64>,
    pub drawn_layout: Option<OblivionUiLayout>,
    pub bsa_logged: bool,
}

impl OblivionOptionsState {
    pub fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn open_from(&mut self, origin: OptionsOrigin, layout: OblivionUiLayout) {
        self.open = true;
        self.origin = origin;
        self.selected = 0;
        self.scroll = 0;
        self.listening = None;
        self.dragging = None;
        match layout {
            OblivionUiLayout::Classic => {
                self.page = OptionsPage::Hub;
                self.remastered_tab = RemasteredTab::Gameplay;
            }
            OblivionUiLayout::Remastered => {
                self.remastered_tab = RemasteredTab::Graphics;
                self.page = OptionsPage::Video;
            }
        }
        self.drawn_revision = None;
        self.bump();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.listening = None;
        self.dragging = None;
        self.drawn_revision = None;
        self.bump();
    }

    pub fn set_page(&mut self, page: OptionsPage) {
        self.page = page;
        self.selected = 0;
        self.scroll = 0;
        self.listening = None;
        self.dragging = None;
        self.remastered_tab = RemasteredTab::from_page(page, self.remap_device);
        self.bump();
    }

    pub fn set_remastered_tab(&mut self, tab: RemasteredTab) {
        self.remastered_tab = tab;
        self.page = tab.to_page();
        if tab == RemasteredTab::Controller {
            self.remap_device = RemapDevice::Joystick;
        } else if tab == RemasteredTab::KeyboardMouse && self.remap_device == RemapDevice::Joystick {
            self.remap_device = RemapDevice::Keyboard;
        }
        self.selected = 0;
        self.scroll = 0;
        self.listening = None;
        self.dragging = None;
        self.bump();
    }

    /// Step backward one level (Return / Esc). Returns `true` if Options itself closed
    /// (returning to Main Menu or Pause Menu).
    pub fn step_back(&mut self, layout: OblivionUiLayout) -> bool {
        if self.listening.is_some() {
            self.listening = None;
            self.bump();
            return false;
        }
        match layout {
            OblivionUiLayout::Classic => match self.page {
                OptionsPage::Hub => {
                    self.close();
                    true
                }
                OptionsPage::Remap => {
                    self.set_page(OptionsPage::Controls);
                    false
                }
                OptionsPage::Video
                | OptionsPage::Audio
                | OptionsPage::Gameplay
                | OptionsPage::Controls
                | OptionsPage::Features => {
                    self.set_page(OptionsPage::Hub);
                    false
                }
            },
            OblivionUiLayout::Remastered => {
                self.close();
                true
            }
        }
    }

    pub fn snapshot(&self, id: OptionId) -> Option<&OptionSnapshot> {
        self.snapshots.iter().find(|s| s.id == id)
    }

    pub fn bind_snapshot(&self, action: OblivionAction) -> Option<&ActionBindSnapshot> {
        self.binds.iter().find(|b| b.action == action)
    }

    pub fn visible_rows_for(&self, layout: OblivionUiLayout) -> usize {
        match layout {
            OblivionUiLayout::Remastered => REMASTERED_VISIBLE_ROWS,
            OblivionUiLayout::Classic => match self.page {
                OptionsPage::Video => CLASSIC_VIDEO_VISIBLE_ROWS,
                OptionsPage::Remap => CLASSIC_REMAP_VISIBLE_ROWS,
                OptionsPage::Features => CLASSIC_FEATURES_VISIBLE_ROWS,
                _ => 12,
            },
        }
    }

    /// Active list length for the current layout and page.
    pub fn active_list_len(&self, layout: OblivionUiLayout) -> usize {
        match layout {
            OblivionUiLayout::Classic => match self.page {
                OptionsPage::Hub => HubAction::ALL.len(),
                OptionsPage::Video => VIDEO_OPTIONS.len(),
                OptionsPage::Audio => AUDIO_OPTIONS.len(),
                OptionsPage::Gameplay => GAMEPLAY_OPTIONS.len(),
                OptionsPage::Controls => CONTROLS_OPTIONS.len(),
                OptionsPage::Remap => OblivionAction::ALL.len(),
                OptionsPage::Features => FEATURES_OPTIONS.len(),
            },
            OblivionUiLayout::Remastered => remastered_rows(self.remastered_tab).len(),
        }
    }

    pub fn clamp_scroll(&mut self, layout: OblivionUiLayout) {
        let len = self.active_list_len(layout);
        let vis = self.visible_rows_for(layout);
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        self.selected = self.selected.min(len - 1);
        let max_scroll = len.saturating_sub(vis);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + vis {
            self.scroll = self.selected + 1 - vis;
        }
        self.scroll = self.scroll.min(max_scroll);
    }

    pub fn scroll_by(&mut self, delta: i32, layout: OblivionUiLayout) {
        let len = self.active_list_len(layout);
        let vis = self.visible_rows_for(layout);
        let max_scroll = len.saturating_sub(vis) as i32;
        if max_scroll <= 0 {
            self.scroll = 0;
            return;
        }
        let next = (self.scroll as i32 + delta).clamp(0, max_scroll) as usize;
        if next != self.scroll {
            self.scroll = next;
            if self.selected < self.scroll {
                self.selected = self.scroll;
            } else if self.selected >= self.scroll + vis {
                self.selected = self.scroll + vis - 1;
            }
            self.bump();
        }
    }
}

/// Unified row entry used by the Remastered tabbed two-column view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemasteredRow {
    Setting(OptionId),
    Bind(OblivionAction),
}

/// Exact row list for each tab in the Remastered layout.
pub fn remastered_rows(tab: RemasteredTab) -> Vec<RemasteredRow> {
    match tab {
        RemasteredTab::Gameplay => GAMEPLAY_OPTIONS.into_iter().map(RemasteredRow::Setting).collect(),
        RemasteredTab::Audio => AUDIO_OPTIONS.into_iter().map(RemasteredRow::Setting).collect(),
        RemasteredTab::Graphics => VIDEO_OPTIONS.into_iter().map(RemasteredRow::Setting).collect(),
        RemasteredTab::Features => FEATURES_OPTIONS.into_iter().map(RemasteredRow::Setting).collect(),
        RemasteredTab::KeyboardMouse => {
            let mut v = vec![
                RemasteredRow::Setting(OptionId::MouseSensitivity),
                RemasteredRow::Setting(OptionId::InvertY),
            ];
            v.extend(OblivionAction::ALL.into_iter().map(RemasteredRow::Bind));
            v
        }
        RemasteredTab::Controller => {
            let mut v = vec![
                RemasteredRow::Setting(OptionId::SwapStickControls),
                RemasteredRow::Setting(OptionId::StickHorizontal),
                RemasteredRow::Setting(OptionId::StickVertical),
                RemasteredRow::Setting(OptionId::ControllerRumble),
                RemasteredRow::Setting(OptionId::InvertY),
            ];
            v.extend(OblivionAction::ALL.into_iter().map(RemasteredRow::Bind));
            v
        }
    }
}

// =============================================================================
// Bevy Components & Plugin Wiring
// =============================================================================

#[derive(Component)]
pub struct OblivionOptionsRoot;

#[derive(Component, Clone, Copy, Debug)]
enum OptBtn {
    Hub(HubAction),
    OpenRemap,
    RemapDeviceStep(i32),
    RemapRow(usize, OblivionAction),
    RowSelect(usize),
    RowToggle(usize, OptionId),
    RowStep(usize, OptionId, i32),
    SliderTrack(usize, OptionId),
    ScrollStep(i32),
    ScrollTrack,
    RemasteredTabPick(RemasteredTab),
    Defaults,
    Return,
}

#[derive(Component, Clone, Copy, Debug)]
struct LiveSliderKnob {
    id: OptionId,
    track_w: f32,
    knob_w: f32,
}

#[derive(Component, Clone, Copy, Debug)]
struct LiveSliderLabel(OptionId);

#[derive(Component, Clone, Copy, Debug)]
struct LiveSliderTrack(OptionId);

#[derive(Component, Clone, Copy, Debug)]
struct HoverRowIndex(usize);

/// Tags a Remastered options row container so hover/selection updates mutate its
/// highlight color and border in-place without despawning/flickering the UI tree.
#[derive(Component, Clone, Copy, Debug)]
struct RemasteredRowNode {
    idx: usize,
    waiting: bool,
}

/// Tags a `SerifLabel` inside a Remastered options row so its ink flips in-place
/// between `REM_IVORY` and `REM_INK_ON_HL` on hover/selection.
#[derive(Component, Clone, Copy, Debug)]
struct RemasteredRowInk(usize);

#[derive(Component, Clone, Copy, Debug)]
enum RemasteredDetailText {
    Title,
    Desc,
    Val,
    Hint,
}

/// Install Oblivion Options resources and systems (called by `oblivion_pause::install`).
pub(crate) fn install(app: &mut App) {
    app.init_resource::<OblivionOptionsState>()
        .init_resource::<OblivionExtraSettings>()
        .add_systems(
            Update,
            (
                open_on_request,
                sync_live_options_world,
                handle_options_input,
                sync_live_options_world,
                draw_options,
                sync_remastered_selection_in_place,
            )
                .chain()
                .after(crate::oblivion_pause::handle_keys)
                .after(nvf_play::main_menu::MenuChoice)
                .in_set(PlaySet::Ui)
                .run_if(in_state(PlayState::Menu))
                .run_if(crate::oblivion_pause::is_oblivion),
        )
        .add_systems(OnExit(PlayState::Menu), close_options);
}

fn preload_options_bsa(
    bsa: &mut OblivionBsaAssets,
    state: &mut OblivionOptionsState,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    if state.bsa_logged || data.is_none() {
        return;
    }
    let mut loaded = 0usize;
    let mut missing = 0usize;
    for p in OPTIONS_BSA_PATHS {
        if bsa.get(p, data, images, formats).is_some() {
            loaded += 1;
        } else {
            missing += 1;
        }
    }
    state.bsa_logged = true;
    info!("oblivion options: loaded {loaded} real BSA textures ({missing} missing)");
}

fn open_on_request(
    mut request: ResMut<PageRequest>,
    mut page: ResMut<Page>,
    mut state: ResMut<OblivionOptionsState>,
    main_menu: Option<Res<MainMenu>>,
) {
    let want_open = matches!(request.0, Some(Page::Settings { .. }));
    if want_open {
        request.0 = None;
        *page = Page::Settings { selected: None };
        let origin = if main_menu.as_deref().is_some_and(|m| m.open) {
            OptionsOrigin::MainMenu
        } else {
            OptionsOrigin::PauseMenu
        };
        state.open_from(origin, current_ui_layout());
        info!("oblivion options: opened from {origin:?} ({})", current_ui_layout().label());
    } else if matches!(*page, Page::Settings { .. }) && !state.open {
        let origin = if main_menu.as_deref().is_some_and(|m| m.open) {
            OptionsOrigin::MainMenu
        } else {
            OptionsOrigin::PauseMenu
        };
        state.open_from(origin, current_ui_layout());
    } else if !matches!(*page, Page::Settings { .. }) && state.open {
        state.close();
    }
}

fn close_options(
    mut commands: Commands,
    mut state: ResMut<OblivionOptionsState>,
    roots: Query<Entity, With<OblivionOptionsRoot>>,
) {
    state.close();
    for e in &roots {
        commands.entity(e).try_despawn();
    }
}

// =============================================================================
// Live Engine Read/Write Synchronization (`Settings`, `Bindings`, `OblivionUiSettings`)
// =============================================================================

fn format_oblivion_key(k: Option<KeyCode>) -> String {
    let Some(k) = k else { return "--".into() };
    match k {
        KeyCode::AltLeft => "L-Alt".into(),
        KeyCode::AltRight => "R-Alt".into(),
        KeyCode::ControlLeft => "L-Ctrl".into(),
        KeyCode::ControlRight => "R-Ctrl".into(),
        KeyCode::ShiftLeft => "L-Shift".into(),
        KeyCode::ShiftRight => "R-Shift".into(),
        KeyCode::CapsLock => "Caps".into(),
        other => key_name(other).unwrap_or("--").into(),
    }
}

fn format_oblivion_mouse(m: Option<MouseButton>) -> String {
    match m {
        None => "--".into(),
        Some(MouseButton::Left) => "L-Button".into(),
        Some(MouseButton::Right) => "R-Button".into(),
        Some(MouseButton::Middle) => "Wheel".into(),
        Some(other) => mouse_name(other),
    }
}

fn format_oblivion_pad(p: Option<PadInput>) -> String {
    match p {
        None => "--".into(),
        Some(PadInput::Button(b)) => match b {
            GamepadButton::South => "Button 1".into(),
            GamepadButton::East => "Button 2".into(),
            GamepadButton::West => "Button 3".into(),
            GamepadButton::North => "Button 4".into(),
            GamepadButton::LeftTrigger => "Button 5".into(),
            GamepadButton::RightTrigger => "Button 6".into(),
            GamepadButton::LeftTrigger2 => "Button 7".into(),
            GamepadButton::RightTrigger2 => "Button 8".into(),
            GamepadButton::LeftThumb => "Button 9".into(),
            GamepadButton::RightThumb => "Button 10".into(),
            GamepadButton::Select => "Button 11".into(),
            GamepadButton::Start => "Button 12".into(),
            other => nvf_play::pad::pad_shown(PadInput::Button(other)).to_string(),
        },
        Some(other) => nvf_play::pad::pad_shown(other).to_string(),
    }
}

fn read_engine_bool(world: &World, key: &str) -> Option<bool> {
    let reg = world.get_resource::<Settings>()?;
    let idx = reg.index(key)?;
    let s = reg.list().get(idx)?;
    (s.slider.is_none() && reg.choices(idx).is_none()).then(|| (s.get)(world))
}

fn read_engine_slider(world: &World, key: &str) -> Option<(f32, String)> {
    let reg = world.get_resource::<Settings>()?;
    let idx = reg.index(key)?;
    let s = reg.list().get(idx)?;
    let sl = s.slider?;
    let v = (sl.get)(world);
    let span = (1.0 - sl.min).max(1e-4);
    let frac = ((v - sl.min) / span).clamp(0.0, 1.0);
    Some((frac, sl.text(v)))
}

fn read_engine_choice(world: &World, key: &str) -> Option<(String, Vec<String>)> {
    let reg = world.get_resource::<Settings>()?;
    let idx = reg.index(key)?;
    let c = reg.choices(idx)?;
    let names = (c.names)(world);
    let chosen = (c.chosen)(world);
    Some((chosen, names))
}

fn write_engine_bool(world: &mut World, key: &str, want: bool) -> bool {
    let Some(idx) = world.get_resource::<Settings>().and_then(|s| s.index(key)) else {
        return false;
    };
    let cur = world
        .get_resource::<Settings>()
        .and_then(|s| s.list().get(idx).map(|r| (r.get)(world)));
    if cur == Some(want) {
        return true;
    }
    settings::flip(world, idx).is_some()
}

fn write_engine_slider_frac(world: &mut World, key: &str, frac: f32) -> bool {
    let info = world.get_resource::<Settings>().and_then(|s| {
        let idx = s.index(key)?;
        let sl = s.list().get(idx)?.slider?;
        Some((idx, sl.min))
    });
    let Some((idx, min)) = info else { return false };
    let val = min + frac.clamp(0.0, 1.0) * (1.0 - min);
    settings::set_slider(world, idx, val).is_some()
}

fn step_engine_slider(world: &mut World, key: &str, delta: i32) -> bool {
    let Some(idx) = world.get_resource::<Settings>().and_then(|s| s.index(key)) else {
        return false;
    };
    settings::step_slider(world, idx, delta).is_some()
}

fn step_engine_choice(world: &mut World, key: &str, delta: i32) -> bool {
    let info = world.get_resource::<Settings>().and_then(|s| {
        let idx = s.index(key)?;
        let c = s.choices(idx)?;
        let names = (c.names)(world);
        let chosen = (c.chosen)(world);
        Some((idx, names, chosen))
    });
    let Some((idx, names, chosen)) = info else { return false };
    if names.is_empty() {
        return false;
    }
    let cur = names.iter().position(|n| *n == chosen).unwrap_or(0) as i32;
    let next = (cur + delta).rem_euclid(names.len() as i32) as usize;
    settings::pick(world, idx, &names[next])
}

fn on_off(b: bool) -> String {
    if b { "On".into() } else { "Off".into() }
}

fn pct(frac: f32) -> String {
    format!("{:.0}%", frac.clamp(0.0, 1.0) * 100.0)
}

pub(crate) fn snapshot_option(world: &World, id: OptionId) -> OptionSnapshot {
    let ex = world.resource::<OblivionExtraSettings>();
    match id {
        OptionId::Resolution => {
            let text = read_engine_choice(world, "resolution")
                .map(|(c, _)| c.replace('x', " x "))
                .unwrap_or_else(|| FALLBACK_RESOLUTIONS[ex.resolution_idx % FALLBACK_RESOLUTIONS.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::Brightness => OptionSnapshot { id, value_text: pct(ex.brightness), slider_frac: ex.brightness, bool_val: false },
        OptionId::TextureSize => {
            let text = read_engine_choice(world, "texture-size")
                .map(|(c, _)| c)
                .unwrap_or_else(|| TEXTURE_SIZES[ex.texture_size_idx % TEXTURE_SIZES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::TreeFade => {
            let (f, t) = read_engine_slider(world, "tree-distance").unwrap_or((ex.tree_fade, pct(ex.tree_fade)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::ActorFade => {
            let (f, t) = read_engine_slider(world, "actor-distance").unwrap_or((ex.actor_fade, pct(ex.actor_fade)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::ItemFade => {
            let (f, t) = read_engine_slider(world, "item-distance").unwrap_or((ex.item_fade, pct(ex.item_fade)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::ObjectFade => {
            let (f, t) = read_engine_slider(world, "object-distance").unwrap_or((ex.object_fade, pct(ex.object_fade)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::GrassDistance => {
            let (f, t) = read_engine_slider(world, "grass-distance").unwrap_or((ex.grass_distance, pct(ex.grass_distance)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::ViewDistance => OptionSnapshot { id, value_text: pct(ex.view_distance), slider_frac: ex.view_distance, bool_val: false },
        OptionId::DistantLand => {
            let b = read_engine_bool(world, "distant-lod").unwrap_or(ex.distant_land);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::DistantBuildings => {
            let b = read_engine_choice(world, "distant-objects")
                .map(|(c, _)| !c.eq_ignore_ascii_case("off"))
                .or_else(|| read_engine_bool(world, "distant-objects"))
                .unwrap_or(ex.distant_buildings);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::DistantTrees => OptionSnapshot { id, value_text: on_off(ex.distant_trees), slider_frac: 0.0, bool_val: ex.distant_trees },
        OptionId::IntShadows => {
            let f = match read_engine_bool(world, "light-shadows") {
                Some(false) => 0.0,
                _ => ex.int_shadows,
            };
            OptionSnapshot { id, value_text: pct(f), slider_frac: f, bool_val: f > 0.0 }
        }
        OptionId::ExtShadows => {
            let f = if let Some((chosen, names)) = read_engine_choice(world, "shadow-distance") {
                let idx = names.iter().position(|n| *n == chosen).unwrap_or(0);
                if names.len() > 1 { idx as f32 / (names.len() - 1) as f32 } else { ex.ext_shadows }
            } else {
                ex.ext_shadows
            };
            OptionSnapshot { id, value_text: pct(f), slider_frac: f, bool_val: f > 0.0 }
        }
        OptionId::SelfShadows => {
            let b = read_engine_bool(world, "fine-shadows").unwrap_or(ex.self_shadows);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::ShadowsOnGrass => {
            let b = read_engine_bool(world, "terrain-shadows").unwrap_or(ex.shadows_on_grass);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::TreeCanopyShadows => {
            let b = read_engine_bool(world, "cloud-shadows").unwrap_or(ex.tree_canopy_shadows);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::ShadowFiltering => {
            let text = read_engine_choice(world, "shadow-filter")
                .map(|(c, _)| c)
                .unwrap_or_else(|| SHADOW_FILTERING_CHOICES[ex.shadow_filtering_idx % SHADOW_FILTERING_CHOICES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::SpecularDist => OptionSnapshot { id, value_text: pct(ex.specular_dist), slider_frac: ex.specular_dist, bool_val: false },
        OptionId::HdrLighting => {
            let b = read_engine_bool(world, "hdr-output").unwrap_or(ex.hdr_lighting);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::BloomLighting => {
            let b = read_engine_bool(world, "bloom").unwrap_or(ex.bloom_lighting);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::WaterDetail => {
            let text = read_engine_bool(world, "water-effects")
                .map(|on| if on { "High".into() } else { "Normal".into() })
                .unwrap_or_else(|| WATER_DETAIL_CHOICES[ex.water_detail_idx % WATER_DETAIL_CHOICES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::WaterReflections => {
            let b = read_engine_bool(world, "water-reflections").unwrap_or(ex.water_reflections);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::WaterRipples => {
            let b = read_engine_bool(world, "water-effects").unwrap_or(ex.water_ripples);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::WindowReflections => {
            let b = read_engine_bool(world, "screen-space-reflections").unwrap_or(ex.window_reflections);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::BloodDecals => {
            let text = read_engine_choice(world, "decal-limit")
                .map(|(c, _)| c)
                .unwrap_or_else(|| BLOOD_DECAL_CHOICES[ex.blood_decals_idx % BLOOD_DECAL_CHOICES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::AntiAliasing => {
            let text = read_engine_choice(world, "anti-aliasing")
                .map(|(c, _)| c)
                .unwrap_or_else(|| AA_CHOICES[ex.anti_aliasing_idx % AA_CHOICES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::Difficulty => {
            let d = current_difficulty();
            OptionSnapshot { id, value_text: format!("{d}"), slider_frac: f32::from(d) / 100.0, bool_val: false }
        }
        OptionId::GeneralSubtitles => {
            let b = read_engine_bool(world, "general-subtitles").unwrap_or(ex.general_subtitles);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::DialogueSubtitles => {
            let b = read_engine_bool(world, "dialogue-subtitles").unwrap_or(ex.dialogue_subtitles);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::Crosshair => OptionSnapshot { id, value_text: on_off(ex.crosshair), slider_frac: 0.0, bool_val: ex.crosshair },
        OptionId::SaveOnRest => {
            let b = read_engine_bool(world, "autosave-sleep").unwrap_or(ex.save_on_rest);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::SaveOnWait => {
            let b = read_engine_bool(world, "autosave-wait").unwrap_or(ex.save_on_wait);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::SaveOnTravel => {
            let b = read_engine_bool(world, "autosave-travel").unwrap_or(ex.save_on_travel);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::MasterVolume => {
            let (f, t) = read_engine_slider(world, "volume-master").unwrap_or((ex.master_volume, pct(ex.master_volume)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::VoiceVolume => {
            let (f, t) = read_engine_slider(world, "volume-voice").unwrap_or((ex.voice_volume, pct(ex.voice_volume)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::EffectVolume => {
            let (f, t) = read_engine_slider(world, "volume-effects").unwrap_or((ex.effect_volume, pct(ex.effect_volume)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::FootstepVolume => {
            let (f, t) = read_engine_slider(world, "volume-footstep").unwrap_or((ex.footstep_volume, pct(ex.footstep_volume)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::MusicVolume => {
            let (f, t) = read_engine_slider(world, "volume-music").unwrap_or((ex.music_volume, pct(ex.music_volume)));
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::StickHorizontal | OptionId::StickVertical => {
            let sens = world.get_resource::<Bindings>().map_or(1.0, |b| {
                if id == OptionId::StickVertical { b.vertical[1] } else { b.stick_sensitivity }
            });
            OptionSnapshot { id, value_text: bindings::sensitivity_text(sens), slider_frac: sensitivity_part(sens), bool_val: false }
        }
        OptionId::ControllerRumble => {
            let b = world.get_resource::<Bindings>().is_some_and(|b| b.rumble);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::MouseSensitivity => {
            let sens = world
                .get_resource::<Bindings>()
                .map_or(1.0, |b| b.mouse_sensitivity / bindings::MOUSE_SENSITIVITY);
            let frac = sensitivity_part(sens);
            OptionSnapshot { id, value_text: bindings::sensitivity_text(sens), slider_frac: frac, bool_val: false }
        }
        OptionId::InvertY => {
            let b = world.get_resource::<Bindings>().is_some_and(|b| b.invert_y);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::SwapStickControls => {
            let text = if ex.swap_sticks {
                "Left: Look / Right: Move".into()
            } else {
                "Left: Move / Right: Look".into()
            };
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: ex.swap_sticks }
        }
        OptionId::UiLayout => OptionSnapshot {
            id,
            value_text: current_ui_layout().label().into(),
            slider_frac: 0.0,
            bool_val: current_ui_layout() == OblivionUiLayout::Remastered,
        },
        OptionId::OblivionNavigation => {
            let mode = crate::nav::current_oblivion_nav_mode();
            OptionSnapshot {
                id,
                value_text: mode.label().into(),
                slider_frac: 0.0,
                bool_val: mode != crate::nav::OblivionNavMode::ClassicPgrd,
            }
        }
        OptionId::FieldOfView => {
            let (f, t) = read_engine_slider(world, "field-of-view")
                .map(|(f, t)| (f, format!("{t}°")))
                .unwrap_or_else(|| {
                    let deg = 60.0 + ex.fov_part * 50.0;
                    (ex.fov_part, format!("{deg:.0}°"))
                });
            OptionSnapshot { id, value_text: t, slider_frac: f, bool_val: false }
        }
        OptionId::VSync => {
            let text = read_engine_choice(world, "display-sync")
                .map(|(c, _)| c)
                .or_else(|| read_engine_bool(world, "display-sync").map(on_off))
                .unwrap_or_else(|| VSYNC_CHOICES[ex.vsync_idx % VSYNC_CHOICES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::FrameRateCap => {
            let text = read_engine_choice(world, "frame-cap")
                .map(|(c, _)| c)
                .or_else(|| read_engine_slider(world, "frame-cap").map(|(_, t)| t))
                .unwrap_or_else(|| FRAME_CAP_CHOICES[ex.frame_cap_idx % FRAME_CAP_CHOICES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::DistantVwdTerrainLod => {
            let b = read_engine_bool(world, "distant-lod").unwrap_or(ex.distant_land);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::AnisotropicFiltering => {
            let text = read_engine_choice(world, "anisotropic")
                .map(|(c, _)| c)
                .or_else(|| read_engine_slider(world, "anisotropic").map(|(_, t)| t))
                .unwrap_or_else(|| ANISO_CHOICES[ex.anisotropic_idx % ANISO_CHOICES.len()].into());
            OptionSnapshot { id, value_text: text, slider_frac: 0.0, bool_val: false }
        }
        OptionId::AutoSprintAlwaysRun => {
            let b = world
                .get_resource::<Bindings>()
                .map_or(ex.auto_sprint, |b| b.always_run_by_default);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::QuickLoot => {
            let b = read_engine_bool(world, "quick-loot").unwrap_or(ex.quick_loot);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::FastTravel => {
            let b = read_engine_bool(world, "tweak-disable-fast-travel")
                .map(|disabled| !disabled)
                .unwrap_or(ex.fast_travel);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        OptionId::DebugOverlay => {
            let b = read_engine_bool(world, "overlay")
                .or_else(|| read_engine_bool(world, "fps-counter"))
                .unwrap_or(ex.debug_overlay);
            OptionSnapshot { id, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
        }
        other => {
            if let Some(key) = other.engine_key() {
                if let Some((chosen, _)) = read_engine_choice(world, key) {
                    let on = !chosen.eq_ignore_ascii_case("off");
                    return OptionSnapshot { id: other, value_text: chosen, slider_frac: 0.0, bool_val: on };
                }
                if let Some(b) = read_engine_bool(world, key) {
                    return OptionSnapshot { id: other, value_text: on_off(b), slider_frac: 0.0, bool_val: b };
                }
                if let Some((f, t)) = read_engine_slider(world, key) {
                    return OptionSnapshot { id: other, value_text: t, slider_frac: f, bool_val: f > 0.0 };
                }
            }
            if other.widget() == ControlWidget::Choice {
                let choices = fallback_choices_for(other);
                let idx = ex.engine_choice_fallback.get(&other).copied().unwrap_or(0) % choices.len();
                let label = choices[idx].to_string();
                let on = !label.eq_ignore_ascii_case("off");
                OptionSnapshot { id: other, value_text: label, slider_frac: 0.0, bool_val: on }
            } else {
                let b = ex.engine_bool_fallback.get(&other).copied().unwrap_or(false);
                OptionSnapshot { id: other, value_text: on_off(b), slider_frac: 0.0, bool_val: b }
            }
        }
    }
}

fn snapshot_all_options(world: &World) -> Vec<OptionSnapshot> {
    VIDEO_OPTIONS
        .into_iter()
        .chain(GAMEPLAY_OPTIONS)
        .chain(AUDIO_OPTIONS)
        .chain(CONTROLS_OPTIONS)
        .chain([OptionId::StickHorizontal, OptionId::StickVertical, OptionId::ControllerRumble])
        .chain(FEATURES_OPTIONS)
        .map(|id| snapshot_option(world, id))
        .collect()
}

fn snapshot_all_binds(world: &World) -> Vec<ActionBindSnapshot> {
    let bindings = world.get_resource::<Bindings>();
    let extra = world.resource::<OblivionExtraSettings>();
    OblivionAction::ALL
        .into_iter()
        .map(|action| match action.engine_control() {
            Some(c) => {
                let b = bindings.map(|res| res.get(c)).unwrap_or_default();
                let pad = bindings.and_then(|res| res.pad(c));
                ActionBindSnapshot {
                    action,
                    keyboard_text: format_oblivion_key(b.key),
                    mouse_text: format_oblivion_mouse(b.mouse),
                    joystick_text: format_oblivion_pad(pad),
                }
            }
            None => ActionBindSnapshot {
                action,
                keyboard_text: format_oblivion_key(extra.cast_key),
                mouse_text: format_oblivion_mouse(extra.cast_mouse),
                joystick_text: format_oblivion_pad(extra.cast_pad),
            },
        })
        .collect()
}

pub fn apply_option_command(world: &mut World, cmd: OptionCommand) {
    match cmd {
        OptionCommand::Toggle(id) => {
            apply_toggle(world, id);
            if id == OptionId::ShowFirstPersonBody {
                let on = read_engine_bool(world, "first-person-body").unwrap_or(false);
                crate::oblivion_telemetry::emit_options_state(on, "navmesh", on);
            }
        }
        OptionCommand::Step(id, delta) => apply_step(world, id, delta),
        OptionCommand::SetSlider(id, frac) => apply_slider(world, id, frac),
        OptionCommand::ResetPage(page, dev) => apply_reset_page(world, page, dev),
        OptionCommand::RebindKey(action, key) => {
            if RESERVED_KEYS.contains(&key) {
                return;
            }
            match action.engine_control() {
                Some(ctrl) => bindings::rebind(world, ctrl, Input::Key(key)),
                None => world.resource_mut::<OblivionExtraSettings>().cast_key = Some(key),
            }
        }
        OptionCommand::RebindMouse(action, btn) => match action.engine_control() {
            Some(ctrl) => bindings::rebind(world, ctrl, Input::Mouse(btn)),
            None => world.resource_mut::<OblivionExtraSettings>().cast_mouse = Some(btn),
        },
        OptionCommand::RebindPad(action, pad) => match action.engine_control() {
            Some(ctrl) => bindings::rebind_pad(world, ctrl, pad),
            None => world.resource_mut::<OblivionExtraSettings>().cast_pad = Some(pad),
        },
        OptionCommand::ClearBinding(action, dev) => match action.engine_control() {
            Some(ctrl) => match dev {
                RemapDevice::Keyboard => {
                    if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                        let mut cur = b.get(ctrl);
                        cur.key = None;
                        b.set(ctrl, cur);
                    }
                }
                RemapDevice::Mouse => {
                    if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                        let mut cur = b.get(ctrl);
                        cur.mouse = None;
                        b.set(ctrl, cur);
                    }
                }
                RemapDevice::Joystick => {
                    if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                        b.set_pad_binding(ctrl, None);
                    }
                }
            },
            None => {
                let mut ex = world.resource_mut::<OblivionExtraSettings>();
                match dev {
                    RemapDevice::Keyboard => ex.cast_key = None,
                    RemapDevice::Mouse => ex.cast_mouse = None,
                    RemapDevice::Joystick => ex.cast_pad = None,
                }
            }
        },
    }
}

fn apply_toggle(world: &mut World, id: OptionId) {
    match id {
        OptionId::DistantLand => {
            let cur = read_engine_bool(world, "distant-lod")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().distant_land);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().distant_land = next;
            write_engine_bool(world, "distant-lod", next);
        }
        OptionId::DistantBuildings => {
            let cur = read_engine_choice(world, "distant-objects")
                .map(|(c, _)| !c.eq_ignore_ascii_case("off"))
                .or_else(|| read_engine_bool(world, "distant-objects"))
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().distant_buildings);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().distant_buildings = next;
            if let Some((_, names)) = read_engine_choice(world, "distant-objects") {
                if let Some(idx) = world.get_resource::<Settings>().and_then(|s| s.index("distant-objects")) {
                    let target = if next {
                        names.iter().find(|n| !n.eq_ignore_ascii_case("off")).cloned()
                    } else {
                        names.iter().find(|n| n.eq_ignore_ascii_case("off")).cloned()
                    };
                    if let Some(choice) = target {
                        settings::pick(world, idx, &choice);
                    }
                }
            } else {
                write_engine_bool(world, "distant-objects", next);
            }
        }
        OptionId::DistantTrees => {
            let mut ex = world.resource_mut::<OblivionExtraSettings>();
            ex.distant_trees = !ex.distant_trees;
        }
        OptionId::SelfShadows => {
            let cur = read_engine_bool(world, "fine-shadows")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().self_shadows);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().self_shadows = next;
            write_engine_bool(world, "fine-shadows", next);
        }
        OptionId::ShadowsOnGrass => {
            let cur = read_engine_bool(world, "terrain-shadows")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().shadows_on_grass);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().shadows_on_grass = next;
            write_engine_bool(world, "terrain-shadows", next);
        }
        OptionId::TreeCanopyShadows => {
            let cur = read_engine_bool(world, "cloud-shadows")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().tree_canopy_shadows);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().tree_canopy_shadows = next;
            write_engine_bool(world, "cloud-shadows", next);
        }
        OptionId::HdrLighting => {
            let cur = read_engine_bool(world, "hdr-output")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().hdr_lighting);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().hdr_lighting = next;
            write_engine_bool(world, "hdr-output", next);
        }
        OptionId::BloomLighting => {
            let cur = read_engine_bool(world, "bloom")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().bloom_lighting);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().bloom_lighting = next;
            write_engine_bool(world, "bloom", next);
        }
        OptionId::WaterReflections => {
            let cur = read_engine_bool(world, "water-reflections")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().water_reflections);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().water_reflections = next;
            write_engine_bool(world, "water-reflections", next);
        }
        OptionId::WaterRipples => {
            let cur = read_engine_bool(world, "water-effects")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().water_ripples);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().water_ripples = next;
            write_engine_bool(world, "water-effects", next);
        }
        OptionId::WindowReflections => {
            let cur = read_engine_bool(world, "screen-space-reflections")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().window_reflections);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().window_reflections = next;
            write_engine_bool(world, "screen-space-reflections", next);
        }
        OptionId::GeneralSubtitles => {
            let cur = read_engine_bool(world, "general-subtitles")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().general_subtitles);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().general_subtitles = next;
            if !write_engine_bool(world, "general-subtitles", next) {
                nvf_play::voice::set_general_subtitles(next);
            }
        }
        OptionId::DialogueSubtitles => {
            let cur = read_engine_bool(world, "dialogue-subtitles")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().dialogue_subtitles);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().dialogue_subtitles = next;
            if !write_engine_bool(world, "dialogue-subtitles", next) {
                nvf_play::voice::set_dialogue_subtitles(next);
            }
        }
        OptionId::Crosshair => {
            let next = !world.resource::<OblivionExtraSettings>().crosshair;
            world.resource_mut::<OblivionExtraSettings>().crosshair = next;
            let choice = if next { "Arrows" } else { "Hidden" };
            for key in ["crosshair-first-person", "crosshair-no-gun"] {
                if let Some(idx) = world.get_resource::<Settings>().and_then(|s| s.index(key)) {
                    settings::pick(world, idx, choice);
                }
            }
        }
        OptionId::SaveOnRest => {
            let cur = read_engine_bool(world, "autosave-sleep")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().save_on_rest);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().save_on_rest = next;
            write_engine_bool(world, "autosave-sleep", next);
        }
        OptionId::SaveOnWait => {
            let cur = read_engine_bool(world, "autosave-wait")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().save_on_wait);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().save_on_wait = next;
            write_engine_bool(world, "autosave-wait", next);
        }
        OptionId::SaveOnTravel => {
            let cur = read_engine_bool(world, "autosave-travel")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().save_on_travel);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().save_on_travel = next;
            write_engine_bool(world, "autosave-travel", next);
            write_engine_bool(world, "autosave-fast-travel", next);
        }
        OptionId::ControllerRumble => {
            let next = !world.get_resource::<Bindings>().is_some_and(|b| b.rumble);
            bindings::set_rumble(world, next);
        }
        OptionId::InvertY => {
            let next = !world.get_resource::<Bindings>().is_some_and(|b| b.invert_y);
            bindings::set_invert_y(world, next);
        }
        OptionId::SwapStickControls => {
            let mut ex = world.resource_mut::<OblivionExtraSettings>();
            ex.swap_sticks = !ex.swap_sticks;
        }
        OptionId::DistantVwdTerrainLod => {
            let cur = read_engine_bool(world, "distant-lod")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().distant_land);
            let next = !cur;
            {
                let mut ex = world.resource_mut::<OblivionExtraSettings>();
                ex.distant_land = next;
                ex.distant_buildings = next;
                ex.distant_trees = next;
            }
            write_engine_bool(world, "distant-lod", next);
            write_engine_bool(world, "distant-objects", next);
        }
        OptionId::AutoSprintAlwaysRun => {
            let cur = world
                .get_resource::<Bindings>()
                .map_or_else(|| world.resource::<OblivionExtraSettings>().auto_sprint, |b| b.always_run_by_default);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().auto_sprint = next;
            if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                b.always_run_by_default = next;
            }
            if let Some(mut pc) = world.get_resource_mut::<nvf_play::control::PlayerControl>() {
                pc.always_run = next;
            }
            write_engine_bool(world, "sprint", next);
        }
        OptionId::QuickLoot => {
            let cur = read_engine_bool(world, "quick-loot")
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().quick_loot);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().quick_loot = next;
            write_engine_bool(world, "quick-loot", next);
        }
        OptionId::FastTravel => {
            let cur = read_engine_bool(world, "tweak-disable-fast-travel")
                .map(|d| !d)
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().fast_travel);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().fast_travel = next;
            write_engine_bool(world, "tweak-disable-fast-travel", !next);
        }
        OptionId::DebugOverlay => {
            let cur = read_engine_bool(world, "overlay")
                .or_else(|| read_engine_bool(world, "fps-counter"))
                .unwrap_or_else(|| world.resource::<OblivionExtraSettings>().debug_overlay);
            let next = !cur;
            world.resource_mut::<OblivionExtraSettings>().debug_overlay = next;
            let hit_overlay = write_engine_bool(world, "overlay", next);
            let hit_fps = write_engine_bool(world, "fps-counter", next);
            let _ = (hit_overlay, hit_fps);
        }
        other if other.widget() == ControlWidget::Toggle => {
            if let Some(key) = other.engine_key() {
                if let Some(cur) = read_engine_bool(world, key) {
                    let next = !cur;
                    world.resource_mut::<OblivionExtraSettings>().engine_bool_fallback.insert(other, next);
                    write_engine_bool(world, key, next);
                    return;
                }
                if step_engine_choice(world, key, 1) {
                    return;
                }
            }
            let mut ex = world.resource_mut::<OblivionExtraSettings>();
            let cur = ex.engine_bool_fallback.get(&other).copied().unwrap_or(false);
            ex.engine_bool_fallback.insert(other, !cur);
        }
        _ => apply_step(world, id, 1),
    }
}

fn cycle_idx(idx: &mut usize, len: usize, delta: i32) {
    if len > 0 {
        *idx = (*idx as i32 + delta).rem_euclid(len as i32) as usize;
    }
}

fn apply_step(world: &mut World, id: OptionId, delta: i32) {
    let dir = if delta >= 0 { 1 } else { -1 };
    match id {
        OptionId::Resolution => {
            if !step_engine_choice(world, "resolution", dir) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().resolution_idx, FALLBACK_RESOLUTIONS.len(), dir);
            }
        }
        OptionId::TextureSize => {
            if !step_engine_choice(world, "texture-size", dir) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().texture_size_idx, TEXTURE_SIZES.len(), dir);
            }
        }
        OptionId::ShadowFiltering => {
            if !step_engine_choice(world, "shadow-filter", dir) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().shadow_filtering_idx, SHADOW_FILTERING_CHOICES.len(), dir);
            }
        }
        OptionId::WaterDetail => {
            if !write_engine_bool(world, "water-effects", !read_engine_bool(world, "water-effects").unwrap_or(false)) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().water_detail_idx, WATER_DETAIL_CHOICES.len(), dir);
            }
        }
        OptionId::BloodDecals => {
            if !step_engine_choice(world, "decal-limit", dir) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().blood_decals_idx, BLOOD_DECAL_CHOICES.len(), dir);
            }
        }
        OptionId::AntiAliasing => {
            if !step_engine_choice(world, "anti-aliasing", dir) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().anti_aliasing_idx, AA_CHOICES.len(), dir);
            }
        }
        OptionId::UiLayout => {
            let next = current_ui_layout().toggle();
            set_ui_layout(next);
            if let Some(mut s) = world.get_resource_mut::<OblivionUiSettings>() {
                s.set_layout(next);
            }
        }
        OptionId::OblivionNavigation => {
            let next = crate::nav::current_oblivion_nav_mode().step(dir);
            let persist = world
                .get_resource::<nvf_play::settings::SettingsFile>()
                .and_then(|f| f.0.clone());
            if let Some(mut s) = world.get_resource_mut::<crate::nav::OblivionNavSettings>() {
                s.set_mode(next, persist.as_deref());
            } else {
                crate::nav::set_oblivion_nav_mode(next);
                if let Some(path) = persist.as_deref() {
                    crate::nav::save_persisted_nav_mode(path, next);
                }
            }
        }
        OptionId::VSync => {
            if !step_engine_choice(world, "display-sync", dir) {
                let cur = read_engine_bool(world, "display-sync");
                if let Some(b) = cur {
                    write_engine_bool(world, "display-sync", !b);
                } else {
                    cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().vsync_idx, VSYNC_CHOICES.len(), dir);
                }
            }
        }
        OptionId::FrameRateCap => {
            if !step_engine_choice(world, "frame-cap", dir) && !step_engine_slider(world, "frame-cap", dir) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().frame_cap_idx, FRAME_CAP_CHOICES.len(), dir);
            }
        }
        OptionId::AnisotropicFiltering => {
            if !step_engine_choice(world, "anisotropic", dir) && !step_engine_slider(world, "anisotropic", dir) {
                cycle_idx(&mut world.resource_mut::<OblivionExtraSettings>().anisotropic_idx, ANISO_CHOICES.len(), dir);
            }
        }
        OptionId::Difficulty => {
            let next = crate::oblivion_pause::step_difficulty(current_difficulty(), (dir * 5) as i8);
            set_difficulty(next);
            if let Some(mut s) = world.get_resource_mut::<OblivionUiSettings>() {
                s.set_difficulty(next);
            }
        }
        OptionId::MouseSensitivity => {
            let cur = world
                .get_resource::<Bindings>()
                .map_or(1.0, |b| b.mouse_sensitivity / bindings::MOUSE_SENSITIVITY);
            let next = step_sensitivity(cur, dir * 2);
            let prev_dev = world.get_resource::<Bindings>().map(|b| b.device);
            if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                b.device = InputDevice::KeyboardMouse;
            }
            bindings::set_sensitivity(world, next);
            if let (Some(prev), Some(mut b)) = (prev_dev, world.get_resource_mut::<Bindings>()) {
                b.device = prev;
            }
        }
        other if other.widget() == ControlWidget::Toggle => apply_toggle(world, other),
        other if other.widget() == ControlWidget::Choice => {
            if let Some(key) = other.engine_key() {
                if step_engine_choice(world, key, dir) {
                    return;
                }
                if let Some(b) = read_engine_bool(world, key) {
                    write_engine_bool(world, key, !b);
                    return;
                }
            }
            let len = fallback_choices_for(other).len();
            let mut ex = world.resource_mut::<OblivionExtraSettings>();
            let entry = ex.engine_choice_fallback.entry(other).or_insert(0);
            cycle_idx(entry, len, dir);
        }
        other => {
            let cur = snapshot_option(world, other).slider_frac;
            apply_slider(world, other, (cur + dir as f32 * 0.05).clamp(0.0, 1.0));
        }
    }
}

fn apply_slider(world: &mut World, id: OptionId, frac: f32) {
    let f = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.5 };
    match id {
        OptionId::Brightness => world.resource_mut::<OblivionExtraSettings>().brightness = f,
        OptionId::TreeFade => {
            world.resource_mut::<OblivionExtraSettings>().tree_fade = f;
            write_engine_slider_frac(world, "tree-distance", f);
        }
        OptionId::ActorFade => {
            world.resource_mut::<OblivionExtraSettings>().actor_fade = f;
            write_engine_slider_frac(world, "actor-distance", f);
        }
        OptionId::ItemFade => {
            world.resource_mut::<OblivionExtraSettings>().item_fade = f;
            write_engine_slider_frac(world, "item-distance", f);
        }
        OptionId::ObjectFade => {
            world.resource_mut::<OblivionExtraSettings>().object_fade = f;
            write_engine_slider_frac(world, "object-distance", f);
        }
        OptionId::GrassDistance => {
            world.resource_mut::<OblivionExtraSettings>().grass_distance = f;
            write_engine_slider_frac(world, "grass-distance", f);
        }
        OptionId::ViewDistance => world.resource_mut::<OblivionExtraSettings>().view_distance = f,
        OptionId::IntShadows => {
            world.resource_mut::<OblivionExtraSettings>().int_shadows = f;
            write_engine_bool(world, "light-shadows", f > 0.02);
        }
        OptionId::ExtShadows => {
            world.resource_mut::<OblivionExtraSettings>().ext_shadows = f;
            write_engine_bool(world, "sun-shadows", f > 0.02);
            if let Some((_, names)) = read_engine_choice(world, "shadow-distance") {
                if !names.is_empty() {
                    let pick_i = ((f * (names.len() - 1) as f32).round() as usize).min(names.len() - 1);
                    if let Some(idx) = world.get_resource::<Settings>().and_then(|s| s.index("shadow-distance")) {
                        settings::pick(world, idx, &names[pick_i]);
                    }
                }
            }
        }
        OptionId::SpecularDist => world.resource_mut::<OblivionExtraSettings>().specular_dist = f,
        OptionId::Difficulty => {
            let d = crate::oblivion_pause::difficulty_from_fraction(f);
            set_difficulty(d);
            if let Some(mut s) = world.get_resource_mut::<OblivionUiSettings>() {
                s.set_difficulty(d);
            }
        }
        OptionId::MasterVolume => {
            world.resource_mut::<OblivionExtraSettings>().master_volume = f;
            write_engine_slider_frac(world, "volume-master", f);
        }
        OptionId::VoiceVolume => {
            world.resource_mut::<OblivionExtraSettings>().voice_volume = f;
            write_engine_slider_frac(world, "volume-voice", f);
        }
        OptionId::EffectVolume => {
            world.resource_mut::<OblivionExtraSettings>().effect_volume = f;
            write_engine_slider_frac(world, "volume-effects", f);
        }
        OptionId::FootstepVolume => {
            world.resource_mut::<OblivionExtraSettings>().footstep_volume = f;
            write_engine_slider_frac(world, "volume-footstep", f);
        }
        OptionId::MusicVolume => {
            world.resource_mut::<OblivionExtraSettings>().music_volume = f;
            write_engine_slider_frac(world, "volume-music", f);
        }
        OptionId::StickHorizontal | OptionId::StickVertical => {
            let Some(previous) = world.get_resource::<Bindings>().map(|b| b.device) else { return };
            world.resource_mut::<Bindings>().device = InputDevice::Controller;
            if id == OptionId::StickVertical {
                bindings::set_vertical(world, sensitivity_at_part(f));
            } else {
                bindings::set_sensitivity(world, sensitivity_at_part(f));
            }
            world.resource_mut::<Bindings>().device = previous;
        }
        OptionId::MouseSensitivity => {
            let m = sensitivity_at_part(f);
            let prev_dev = world.get_resource::<Bindings>().map(|b| b.device);
            if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                b.device = InputDevice::KeyboardMouse;
            }
            bindings::set_sensitivity(world, m);
            if let (Some(prev), Some(mut b)) = (prev_dev, world.get_resource_mut::<Bindings>()) {
                b.device = prev;
            }
        }
        OptionId::FieldOfView => {
            world.resource_mut::<OblivionExtraSettings>().fov_part = f;
            write_engine_slider_frac(world, "field-of-view", f);
        }
        _ => {}
    }
}

fn restore_engine_keys(world: &mut World, keys: &[&str]) {
    let baseline = world
        .get_resource::<StartStates>()
        .map(|s| s.0.clone())
        .unwrap_or_default();
    for key in keys {
        let Some(idx) = world.get_resource::<Settings>().and_then(|s| s.index(key)) else {
            continue;
        };
        if let Some(&base_val) = baseline.get(idx) {
            settings::restore(world, idx, base_val);
        }
    }
}

fn apply_reset_page(world: &mut World, page: OptionsPage, device: Option<RemapDevice>) {
    let def = OblivionExtraSettings::default();
    match page {
        OptionsPage::Video => {
            {
                let mut ex = world.resource_mut::<OblivionExtraSettings>();
                ex.resolution_idx = def.resolution_idx;
                ex.brightness = def.brightness;
                ex.texture_size_idx = def.texture_size_idx;
                ex.tree_fade = def.tree_fade;
                ex.actor_fade = def.actor_fade;
                ex.item_fade = def.item_fade;
                ex.object_fade = def.object_fade;
                ex.grass_distance = def.grass_distance;
                ex.view_distance = def.view_distance;
                ex.distant_land = def.distant_land;
                ex.distant_buildings = def.distant_buildings;
                ex.distant_trees = def.distant_trees;
                ex.int_shadows = def.int_shadows;
                ex.ext_shadows = def.ext_shadows;
                ex.self_shadows = def.self_shadows;
                ex.shadows_on_grass = def.shadows_on_grass;
                ex.tree_canopy_shadows = def.tree_canopy_shadows;
                ex.shadow_filtering_idx = def.shadow_filtering_idx;
                ex.specular_dist = def.specular_dist;
                ex.hdr_lighting = def.hdr_lighting;
                ex.bloom_lighting = def.bloom_lighting;
                ex.water_detail_idx = def.water_detail_idx;
                ex.water_reflections = def.water_reflections;
                ex.water_ripples = def.water_ripples;
                ex.window_reflections = def.window_reflections;
                ex.blood_decals_idx = def.blood_decals_idx;
                ex.anti_aliasing_idx = def.anti_aliasing_idx;
            }
            let keys: Vec<&str> = VIDEO_OPTIONS.iter().filter_map(|o| o.engine_key()).collect();
            restore_engine_keys(world, &keys);
        }
        OptionsPage::Gameplay => {
            set_difficulty(50);
            if let Some(mut s) = world.get_resource_mut::<OblivionUiSettings>() {
                s.set_difficulty(50);
            }
            {
                let mut ex = world.resource_mut::<OblivionExtraSettings>();
                ex.general_subtitles = def.general_subtitles;
                ex.dialogue_subtitles = def.dialogue_subtitles;
                ex.crosshair = def.crosshair;
                ex.save_on_rest = def.save_on_rest;
                ex.save_on_wait = def.save_on_wait;
                ex.save_on_travel = def.save_on_travel;
            }
            write_engine_bool(world, "general-subtitles", true);
            write_engine_bool(world, "dialogue-subtitles", true);
            write_engine_bool(world, "autosave-sleep", true);
            write_engine_bool(world, "autosave-wait", true);
            write_engine_bool(world, "autosave-travel", true);
            write_engine_bool(world, "autosave-fast-travel", true);
        }
        OptionsPage::Audio => {
            {
                let mut ex = world.resource_mut::<OblivionExtraSettings>();
                ex.master_volume = def.master_volume;
                ex.voice_volume = def.voice_volume;
                ex.effect_volume = def.effect_volume;
                ex.footstep_volume = def.footstep_volume;
                ex.music_volume = def.music_volume;
            }
            write_engine_slider_frac(world, "volume-master", def.master_volume);
            write_engine_slider_frac(world, "volume-voice", def.voice_volume);
            write_engine_slider_frac(world, "volume-effects", def.effect_volume);
            write_engine_slider_frac(world, "volume-footstep", def.footstep_volume);
            write_engine_slider_frac(world, "volume-music", def.music_volume);
        }
        OptionsPage::Controls | OptionsPage::Remap => {
            bindings::set_invert_y(world, bindings::INVERT_Y);
            bindings::set_sensitivity(world, 1.0);
            {
                let mut ex = world.resource_mut::<OblivionExtraSettings>();
                ex.swap_sticks = false;
                match device {
                    Some(RemapDevice::Keyboard) => ex.cast_key = def.cast_key,
                    Some(RemapDevice::Mouse) => ex.cast_mouse = def.cast_mouse,
                    Some(RemapDevice::Joystick) => ex.cast_pad = def.cast_pad,
                    None => {
                        ex.cast_key = def.cast_key;
                        ex.cast_mouse = def.cast_mouse;
                        ex.cast_pad = def.cast_pad;
                    }
                }
            }
            let d = Bindings::game_defaults();
            if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                for action in OblivionAction::ALL {
                    let Some(ctrl) = action.engine_control() else { continue };
                    match device {
                        Some(RemapDevice::Keyboard) => {
                            let mut cur = b.get(ctrl);
                            cur.key = d.get(ctrl).key;
                            b.set(ctrl, cur);
                        }
                        Some(RemapDevice::Mouse) => {
                            let mut cur = b.get(ctrl);
                            cur.mouse = d.get(ctrl).mouse;
                            b.set(ctrl, cur);
                        }
                        Some(RemapDevice::Joystick) => {
                            b.set_pad_binding(ctrl, d.pad_binding(ctrl));
                        }
                        None => {
                            b.set(ctrl, d.get(ctrl));
                            b.set_pad_binding(ctrl, d.pad_binding(ctrl));
                        }
                    }
                }
            }
        }
        OptionsPage::Features => {
            set_ui_layout(OblivionUiLayout::Classic);
            if let Some(mut s) = world.get_resource_mut::<OblivionUiSettings>() {
                s.set_layout(OblivionUiLayout::Classic);
            }
            let persist = world
                .get_resource::<nvf_play::settings::SettingsFile>()
                .and_then(|f| f.0.clone());
            if let Some(mut s) = world.get_resource_mut::<crate::nav::OblivionNavSettings>() {
                s.set_mode(crate::nav::OblivionNavMode::ClassicPgrd, persist.as_deref());
            } else {
                crate::nav::set_oblivion_nav_mode(crate::nav::OblivionNavMode::ClassicPgrd);
                if let Some(path) = persist.as_deref() {
                    crate::nav::save_persisted_nav_mode(path, crate::nav::OblivionNavMode::ClassicPgrd);
                }
            }
            {
                let mut ex = world.resource_mut::<OblivionExtraSettings>();
                ex.fov_part = def.fov_part;
                ex.vsync_idx = def.vsync_idx;
                ex.frame_cap_idx = def.frame_cap_idx;
                ex.distant_land = def.distant_land;
                ex.anisotropic_idx = def.anisotropic_idx;
                ex.auto_sprint = def.auto_sprint;
                ex.quick_loot = def.quick_loot;
                ex.fast_travel = def.fast_travel;
                ex.debug_overlay = def.debug_overlay;
                ex.engine_bool_fallback.clear();
                ex.engine_choice_fallback.clear();
            }
            if let Some(mut b) = world.get_resource_mut::<Bindings>() {
                b.always_run_by_default = def.auto_sprint;
            }
            if let Some(mut pc) = world.get_resource_mut::<nvf_play::control::PlayerControl>() {
                pc.always_run = def.auto_sprint;
            }
            let keys: Vec<&str> = FEATURES_OPTIONS.iter().filter_map(|o| o.engine_key()).collect();
            restore_engine_keys(world, &keys);
            write_engine_bool(world, "tweak-disable-fast-travel", !def.fast_travel);
        }
        OptionsPage::Hub => {}
    }
    info!("oblivion options: restored defaults for {page:?}");
}

/// Exclusive World system that drains queued `OptionCommand`s into live engine state and
/// refreshes `OblivionOptionsState`'s live snapshots.
pub(crate) fn sync_live_options_world(world: &mut World) {
    if !world.resource::<OblivionOptionsState>().open {
        return;
    }
    let pending = std::mem::take(&mut world.resource_mut::<OblivionOptionsState>().pending);
    let had_pending = !pending.is_empty();
    for cmd in pending {
        apply_option_command(world, cmd);
    }
    let snapshots = snapshot_all_options(world);
    let binds = snapshot_all_binds(world);
    let mut state = world.resource_mut::<OblivionOptionsState>();
    state.snapshots = snapshots;
    state.binds = binds;
    if had_pending && state.dragging.is_none() {
        state.bump();
    }
}

// =============================================================================
// Input Handling (Keyboard, Mouse Wheel, Live Slider Drag, Hover, Remap Capture)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn handle_options_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    scroll: Res<AccumulatedMouseScroll>,
    gamepads: Query<&Gamepad>,
    mut page: ResMut<Page>,
    mut state: ResMut<OblivionOptionsState>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
    tracks: Query<(&LiveSliderTrack, &RelativeCursorPosition, &PointerState)>,
    mut knobs: Query<(&LiveSliderKnob, &mut Node)>,
    mut labels: Query<(&LiveSliderLabel, &mut SerifLabel)>,
    hover_rows: Query<(&HoverRowIndex, &PointerState), Changed<PointerState>>,
) {
    if !state.open {
        return;
    }
    let layout = current_ui_layout();

    // 1. Live Remapping Input Capture (Keyboard / Mouse / Joystick)
    if let Some(action) = state.listening {
        if keys.just_pressed(KeyCode::Escape) {
            state.listening = None;
            state.bump();
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
            return;
        }
        if keys.just_pressed(KeyCode::Delete) || keys.just_pressed(KeyCode::Backspace) {
            let dev = state.remap_device;
            state.pending.push(OptionCommand::ClearBinding(action, dev));
            state.listening = None;
            state.bump();
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            return;
        }
        match state.remap_device {
            RemapDevice::Keyboard => {
                for &(code, _) in KEY_NAMES {
                    if !RESERVED_KEYS.contains(&code) && keys.just_pressed(code) {
                        state.pending.push(OptionCommand::RebindKey(action, code));
                        state.listening = None;
                        state.bump();
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                        return;
                    }
                }
            }
            RemapDevice::Mouse => {
                for btn in [
                    MouseButton::Left,
                    MouseButton::Right,
                    MouseButton::Middle,
                    MouseButton::Back,
                    MouseButton::Forward,
                ] {
                    if mouse.just_pressed(btn) {
                        state.pending.push(OptionCommand::RebindMouse(action, btn));
                        state.listening = None;
                        state.bump();
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                        return;
                    }
                }
            }
            RemapDevice::Joystick => {
                for pad in &gamepads {
                    for btn in [
                        GamepadButton::South,
                        GamepadButton::East,
                        GamepadButton::West,
                        GamepadButton::North,
                        GamepadButton::LeftTrigger,
                        GamepadButton::RightTrigger,
                        GamepadButton::LeftTrigger2,
                        GamepadButton::RightTrigger2,
                        GamepadButton::LeftThumb,
                        GamepadButton::RightThumb,
                        GamepadButton::Select,
                        GamepadButton::DPadUp,
                        GamepadButton::DPadDown,
                        GamepadButton::DPadLeft,
                        GamepadButton::DPadRight,
                    ] {
                        if pad.just_pressed(btn) {
                            state.pending.push(OptionCommand::RebindPad(action, PadInput::Button(btn)));
                            state.listening = None;
                            state.bump();
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                            return;
                        }
                    }
                    if pad.just_pressed(GamepadButton::Start) {
                        state.listening = None;
                        state.bump();
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        return;
                    }
                }
            }
        }
        return;
    }

    // 2. Smooth Continuous Mouse Dragging on Horizontal Gold Sliders
    for (track, _, ptr) in &tracks {
        if *ptr == PointerState::Pressed && state.dragging.is_none() {
            state.dragging = Some(track.0);
        }
    }
    if let Some(drag_id) = state.dragging {
        if !mouse.pressed(MouseButton::Left) {
            state.dragging = None;
            state.bump();
        } else {
            for (track, rel, _) in &tracks {
                if track.0 != drag_id {
                    continue;
                }
                if let Some(norm) = rel.normalized {
                    let frac = (norm.x + 0.5).clamp(0.0, 1.0);
                    state.pending.push(OptionCommand::SetSlider(drag_id, frac));
                    // Update knob position & label in place for zero-flicker 60+ FPS dragging.
                    for (knob, mut node) in &mut knobs {
                        if knob.id == drag_id {
                            let max_x = (knob.track_w - knob.knob_w).max(0.0);
                            node.left = Val::Px((frac * max_x).clamp(0.0, max_x));
                        }
                    }
                    for (lbl, mut text) in &mut labels {
                        if lbl.0 == drag_id {
                            text.text = preview_slider_text(drag_id, frac);
                        }
                    }
                }
            }
            return;
        }
    }

    // 3. Hover updates selected row & live description panel.
    // In Remastered layout, mutate row highlight and right-hand detail panel in-place
    // (via `sync_remastered_selection_in_place`) WITHOUT bumping `state.revision` so
    // hovering never tears down or flickers the Options screen.
    for (row, ptr) in &hover_rows {
        if *ptr == PointerState::Hovered && state.selected != row.0 {
            state.selected = row.0;
            if layout != OblivionUiLayout::Remastered {
                state.bump();
            }
        }
    }

    // 4. Mouse wheel scrolling
    if scroll.delta.y.abs() > 0.01 {
        let dir = if scroll.delta.y > 0.0 { -1 } else { 1 };
        state.scroll_by(dir * 2, layout);
    }

    // 5. Escape -> step back cleanly (to Hub in Classic, or back to Main/Pause Menu)
    if keys.just_pressed(KeyCode::Escape) {
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
        if state.step_back(layout) {
            *page = Page::Main;
        }
        return;
    }

    // 6. Remastered Top-Tab Shortcuts ([A] / [D] or [Q] / [E] or [Tab] / [Shift+Tab], [R] Defaults)
    if layout == OblivionUiLayout::Remastered {
        let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        if keys.just_pressed(KeyCode::KeyA)
            || keys.just_pressed(KeyCode::KeyQ)
            || (keys.just_pressed(KeyCode::Tab) && shift)
        {
            let next = state.remastered_tab.step(-1);
            state.set_remastered_tab(next);
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            return;
        }
        if keys.just_pressed(KeyCode::KeyD)
            || keys.just_pressed(KeyCode::KeyE)
            || (keys.just_pressed(KeyCode::Tab) && !shift)
        {
            let next = state.remastered_tab.step(1);
            state.set_remastered_tab(next);
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            return;
        }
        if keys.just_pressed(KeyCode::KeyR) {
            let p = state.remastered_tab.to_page();
            let dev = matches!(state.remastered_tab, RemasteredTab::KeyboardMouse | RemasteredTab::Controller)
                .then_some(state.remap_device);
            state.pending.push(OptionCommand::ResetPage(p, dev));
            state.bump();
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            return;
        }
    }

    // 7. Standard Keyboard Navigation (Up/Down/PageUp/PageDown/Left/Right/Enter)
    let len = state.active_list_len(layout);
    let up = keys.just_pressed(KeyCode::ArrowUp)
        || (layout == OblivionUiLayout::Classic && keys.just_pressed(KeyCode::KeyW));
    let down = keys.just_pressed(KeyCode::ArrowDown)
        || (layout == OblivionUiLayout::Classic && keys.just_pressed(KeyCode::KeyS));
    let left = keys.just_pressed(KeyCode::ArrowLeft)
        || (layout == OblivionUiLayout::Classic && keys.just_pressed(KeyCode::KeyA));
    let right = keys.just_pressed(KeyCode::ArrowRight)
        || (layout == OblivionUiLayout::Classic && keys.just_pressed(KeyCode::KeyD));
    let pick = keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::NumpadEnter)
        || keys.just_pressed(KeyCode::Space);

    if up && len > 0 {
        let prev_scroll = state.scroll;
        state.selected = crate::oblivion_pause::wrap_selection(state.selected, -1, len);
        state.clamp_scroll(layout);
        if layout != OblivionUiLayout::Remastered || state.scroll != prev_scroll {
            state.bump();
        }
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
    } else if down && len > 0 {
        let prev_scroll = state.scroll;
        state.selected = crate::oblivion_pause::wrap_selection(state.selected, 1, len);
        state.clamp_scroll(layout);
        if layout != OblivionUiLayout::Remastered || state.scroll != prev_scroll {
            state.bump();
        }
        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
    } else if keys.just_pressed(KeyCode::PageUp) {
        state.scroll_by(-5, layout);
    } else if keys.just_pressed(KeyCode::PageDown) {
        state.scroll_by(5, layout);
    } else if left || right {
        let dir = if left { -1 } else { 1 };
        match layout {
            OblivionUiLayout::Classic => match state.page {
                OptionsPage::Remap => {
                    state.remap_device = if dir < 0 {
                        state.remap_device.prev()
                    } else {
                        state.remap_device.next()
                    };
                    state.bump();
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
                }
                _ => {
                    if let Some(id) = selected_option_id(&state, layout) {
                        state.pending.push(OptionCommand::Step(id, dir));
                        state.bump();
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
                    }
                }
            },
            OblivionUiLayout::Remastered => {
                if let Some(id) = selected_option_id(&state, layout) {
                    state.pending.push(OptionCommand::Step(id, dir));
                    state.bump();
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
                } else if state.remastered_tab == RemasteredTab::KeyboardMouse {
                    state.remap_device = if state.remap_device == RemapDevice::Keyboard {
                        RemapDevice::Mouse
                    } else {
                        RemapDevice::Keyboard
                    };
                    state.bump();
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
                }
            }
        }
    } else if pick {
        match layout {
            OblivionUiLayout::Classic => match state.page {
                OptionsPage::Hub => {
                    if let Some(&act) = HubAction::ALL.get(state.selected) {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                        if run_hub_action(act, &mut state) {
                            *page = Page::Main;
                        }
                    }
                }
                OptionsPage::Remap => {
                    if let Some(&act) = OblivionAction::ALL.get(state.selected) {
                        state.listening = Some(act);
                        state.bump();
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                    }
                }
                _ => {
                    if let Some(id) = selected_option_id(&state, layout) {
                        state.pending.push(OptionCommand::Toggle(id));
                        state.bump();
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                    }
                }
            },
            OblivionUiLayout::Remastered => {
                let rows = remastered_rows(state.remastered_tab);
                if let Some(&row) = rows.get(state.selected) {
                    match row {
                        RemasteredRow::Setting(id) => {
                            state.pending.push(OptionCommand::Toggle(id));
                            state.bump();
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                        }
                        RemasteredRow::Bind(act) => {
                            state.listening = Some(act);
                            state.bump();
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                        }
                    }
                }
            }
        }
    }
}

fn preview_slider_text(id: OptionId, frac: f32) -> String {
    match id {
        OptionId::Difficulty => format!("{}", crate::oblivion_pause::difficulty_from_fraction(frac)),
        OptionId::MouseSensitivity => bindings::sensitivity_text(sensitivity_at_part(frac)),
        OptionId::FieldOfView => format!("{:.0}°", 60.0 + frac.clamp(0.0, 1.0) * 50.0),
        _ => pct(frac),
    }
}

fn selected_option_id(state: &OblivionOptionsState, layout: OblivionUiLayout) -> Option<OptionId> {
    match layout {
        OblivionUiLayout::Classic => match state.page {
            OptionsPage::Video => VIDEO_OPTIONS.get(state.selected).copied(),
            OptionsPage::Audio => AUDIO_OPTIONS.get(state.selected).copied(),
            OptionsPage::Gameplay => GAMEPLAY_OPTIONS.get(state.selected).copied(),
            OptionsPage::Controls => CONTROLS_OPTIONS.get(state.selected).copied(),
            OptionsPage::Features => FEATURES_OPTIONS.get(state.selected).copied(),
            OptionsPage::Hub | OptionsPage::Remap => None,
        },
        OblivionUiLayout::Remastered => match remastered_rows(state.remastered_tab).get(state.selected) {
            Some(RemasteredRow::Setting(id)) => Some(*id),
            _ => None,
        },
    }
}

fn run_hub_action(action: HubAction, state: &mut OblivionOptionsState) -> bool {
    match action {
        HubAction::Video => {
            state.set_page(OptionsPage::Video);
            false
        }
        HubAction::Audio => {
            state.set_page(OptionsPage::Audio);
            false
        }
        HubAction::Gameplay => {
            state.set_page(OptionsPage::Gameplay);
            false
        }
        HubAction::Controls => {
            state.set_page(OptionsPage::Controls);
            false
        }
        HubAction::Features => {
            state.set_page(OptionsPage::Features);
            false
        }
        HubAction::Return => {
            state.close();
            true
        }
    }
}

// =============================================================================
// Pointer Click Observer
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn on_option_click(
    click: On<PointerClick>,
    btns: Query<(&OptBtn, Option<&RelativeCursorPosition>)>,
    mut state: ResMut<OblivionOptionsState>,
    mut page: ResMut<Page>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    let Ok((btn, rel)) = btns.get(click.entity) else {
        return;
    };
    let layout = current_ui_layout();
    match *btn {
        OptBtn::Hub(act) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            if run_hub_action(act, &mut state) {
                *page = Page::Main;
            }
        }
        OptBtn::OpenRemap => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            state.set_page(OptionsPage::Remap);
        }
        OptBtn::RemapDeviceStep(delta) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            state.listening = None;
            state.remap_device = if layout == OblivionUiLayout::Remastered
                && state.remastered_tab == RemasteredTab::KeyboardMouse
            {
                if state.remap_device == RemapDevice::Keyboard {
                    RemapDevice::Mouse
                } else {
                    RemapDevice::Keyboard
                }
            } else if delta < 0 {
                state.remap_device.prev()
            } else {
                state.remap_device.next()
            };
            state.bump();
        }
        OptBtn::RemapRow(idx, action) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            state.selected = idx;
            state.listening = Some(action);
            state.bump();
        }
        OptBtn::RowSelect(idx) => {
            if state.selected != idx {
                state.selected = idx;
                if layout != OblivionUiLayout::Remastered {
                    state.bump();
                }
            }
        }
        OptBtn::RowToggle(idx, id) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            state.selected = idx;
            state.pending.push(OptionCommand::Toggle(id));
            state.bump();
        }
        OptBtn::RowStep(idx, id, delta) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            state.selected = idx;
            state.pending.push(OptionCommand::Step(id, delta));
            state.bump();
        }
        OptBtn::SliderTrack(idx, id) => {
            if let Some(norm) = rel.and_then(|r| r.normalized) {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
                state.selected = idx;
                let frac = (norm.x + 0.5).clamp(0.0, 1.0);
                state.pending.push(OptionCommand::SetSlider(id, frac));
                state.bump();
            }
        }
        OptBtn::ScrollStep(delta) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            state.scroll_by(delta, layout);
        }
        OptBtn::ScrollTrack => {
            if let Some(norm) = rel.and_then(|r| r.normalized) {
                let frac = (norm.y + 0.5).clamp(0.0, 1.0);
                let len = state.active_list_len(layout);
                let vis = state.visible_rows_for(layout);
                let max_scroll = len.saturating_sub(vis);
                state.scroll = (frac * max_scroll as f32).round() as usize;
                state.scroll = state.scroll.min(max_scroll);
                state.bump();
            }
        }
        OptBtn::RemasteredTabPick(tab) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            state.set_remastered_tab(tab);
        }
        OptBtn::Defaults => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            let (p, dev) = match layout {
                OblivionUiLayout::Classic => (
                    state.page,
                    (state.page == OptionsPage::Remap).then_some(state.remap_device),
                ),
                OblivionUiLayout::Remastered => (
                    state.remastered_tab.to_page(),
                    matches!(
                        state.remastered_tab,
                        RemasteredTab::KeyboardMouse | RemasteredTab::Controller
                    )
                    .then_some(state.remap_device),
                ),
            };
            state.pending.push(OptionCommand::ResetPage(p, dev));
            state.bump();
        }
        OptBtn::Return => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
            if state.step_back(layout) {
                *page = Page::Main;
            }
        }
    }
}

// =============================================================================
// UI Drawing — Dispatches Cleanly to Classic (2006) or Remastered Layout
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn draw_options(
    mut commands: Commands,
    paused: Res<Paused>,
    page: Res<Page>,
    mut state: ResMut<OblivionOptionsState>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut bsa: ResMut<OblivionBsaAssets>,
    roots: Query<Entity, With<OblivionOptionsRoot>>,
) {
    if !paused.0 || !state.open || !matches!(*page, Page::Settings { .. }) {
        for e in &roots {
            commands.entity(e).try_despawn();
        }
        return;
    }

    preload_options_bsa(
        &mut bsa,
        &mut state,
        data.as_deref(),
        &mut images,
        formats.as_deref(),
    );

    let layout = current_ui_layout();
    if !roots.is_empty()
        && state.drawn_revision == Some(state.revision)
        && state.drawn_layout == Some(layout)
    {
        return;
    }

    // If layout just switched from Classic Hub -> Remastered, keep user cleanly on Features tab.
    if state.drawn_layout == Some(OblivionUiLayout::Classic)
        && layout == OblivionUiLayout::Remastered
        && state.page == OptionsPage::Features
    {
        state.remastered_tab = RemasteredTab::Features;
    } else if state.drawn_layout == Some(OblivionUiLayout::Remastered)
        && layout == OblivionUiLayout::Classic
    {
        state.page = state.remastered_tab.to_page();
    }

    state.clamp_scroll(layout);
    for e in &roots {
        commands.entity(e).try_despawn();
    }
    state.drawn_revision = Some(state.revision);
    state.drawn_layout = Some(layout);

    match layout {
        OblivionUiLayout::Classic => draw_classic_options(&mut commands, &bsa, &state),
        OblivionUiLayout::Remastered => draw_remastered_options(&mut commands, &bsa, &state),
    }
}

// =============================================================================
// Classic (2006) Authentic Parchment UI
// =============================================================================

fn draw_classic_options(
    commands: &mut Commands,
    bsa: &OblivionBsaAssets,
    state: &OblivionOptionsState,
) {
    let (panel_w, panel_h) = match state.page {
        OptionsPage::Hub => (520.0, 520.0),
        OptionsPage::Video => (700.0, 680.0),
        OptionsPage::Gameplay => (560.0, 440.0),
        OptionsPage::Audio => (640.0, 400.0),
        OptionsPage::Controls => (520.0, 430.0),
        OptionsPage::Remap => (540.0, 680.0),
        OptionsPage::Features => (720.0, 620.0),
    };

    commands
        .spawn((
            OblivionOptionsRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(115),
        ))
        .with_children(|root| {
            spawn_bsa_nine_slice(
                root,
                bsa,
                Val::Px(panel_w),
                Val::Px(panel_h),
                24.0,
                Color::WHITE,
                |panel| {
                    spawn_ornate_strips(panel, bsa);
                    panel
                        .spawn(Node {
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            padding: UiRect::axes(Val::Px(18.0), Val::Px(16.0)),
                            row_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|body| match state.page {
                            OptionsPage::Hub => draw_classic_hub(body, bsa, state),
                            OptionsPage::Video => {
                                draw_classic_setting_list(
                                    body,
                                    bsa,
                                    state,
                                    &VIDEO_OPTIONS,
                                    CLASSIC_VIDEO_VISIBLE_ROWS,
                                    true,
                                );
                            }
                            OptionsPage::Gameplay => {
                                draw_classic_setting_list(
                                    body,
                                    bsa,
                                    state,
                                    &GAMEPLAY_OPTIONS,
                                    GAMEPLAY_OPTIONS.len(),
                                    false,
                                );
                            }
                            OptionsPage::Audio => {
                                draw_classic_setting_list(
                                    body,
                                    bsa,
                                    state,
                                    &AUDIO_OPTIONS,
                                    AUDIO_OPTIONS.len(),
                                    false,
                                );
                            }
                            OptionsPage::Controls => draw_classic_controls(body, bsa, state),
                            OptionsPage::Remap => draw_classic_remap(body, bsa, state),
                            OptionsPage::Features => {
                                body.spawn(body_text("TES4F Features & Tweaks", 22.0, INK_DARK));
                                draw_classic_setting_list(
                                    body,
                                    bsa,
                                    state,
                                    &FEATURES_OPTIONS,
                                    CLASSIC_FEATURES_VISIBLE_ROWS,
                                    false,
                                );
                            }
                        });
                },
            );
        });
}

fn spawn_ornate_strips(panel: &mut ChildSpawnerCommands, bsa: &OblivionBsaAssets) {
    if let Some(top_f) = bsa.peek(paths::MSG_FRAME_TOP) {
        panel.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(14.0),
                right: Val::Px(14.0),
                top: Val::Px(8.0),
                height: Val::Px(16.0),
                ..default()
            },
            ImageNode {
                color: Color::WHITE,
                image_mode: NodeImageMode::Stretch,
                rect: Some(Rect::new(0.0, 0.0, 675.0, 114.0)),
                ..ImageNode::new(top_f)
            },
            Pickable::IGNORE,
        ));
    }
    if let Some(bot_f) = bsa.peek(paths::MSG_FRAME_BOTTOM) {
        panel.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(14.0),
                right: Val::Px(14.0),
                bottom: Val::Px(8.0),
                height: Val::Px(16.0),
                ..default()
            },
            ImageNode {
                color: Color::WHITE,
                image_mode: NodeImageMode::Stretch,
                rect: Some(Rect::new(0.0, 0.0, 673.0, 109.0)),
                ..ImageNode::new(bot_f)
            },
            Pickable::IGNORE,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_classic_button(
    parent: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    label: &str,
    active: bool,
    long: bool,
    width_px: f32,
    height_px: f32,
    action: OptBtn,
) {
    parent
        .spawn((
            Node {
                position_type: PositionType::Relative,
                width: Val::Px(width_px),
                height: Val::Px(height_px),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_shrink: 0.0,
                ..default()
            },
            action,
            UiButton,
            Pickable::default(),
        ))
        .with_children(|btn| {
            spawn_bsa_button_inner(
                btn,
                bsa,
                label,
                active,
                long,
                if active { INK_ACTIVE } else { INK_DARK },
            );
        })
        .observe(on_option_click);
}

fn draw_classic_hub(
    body: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    state: &OblivionOptionsState,
) {
    body.spawn(body_text("Options", 26.0, INK_DARK));
    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        row_gap: Val::Px(10.0),
        ..default()
    })
    .with_children(|col| {
        for (idx, act) in HubAction::ALL.into_iter().enumerate() {
            spawn_classic_button(
                col,
                bsa,
                act.label(),
                idx == state.selected,
                true,
                420.0,
                46.0,
                OptBtn::Hub(act),
            );
        }
    });
    body.spawn(body_text(state.origin.return_label(), 12.5, INK_MUTED));
}

fn draw_classic_setting_list(
    body: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    state: &OblivionOptionsState,
    options: &[OptionId],
    visible: usize,
    show_scrollbar: bool,
) {
    let total = options.len();
    let start = state.scroll.min(total.saturating_sub(visible));
    let end = (start + visible).min(total);
    let track_w = if show_scrollbar { 280.0 } else { 290.0 };

    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Row,
        column_gap: Val::Px(10.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|split| {
        split
            .spawn(Node {
                flex_grow: 1.0,
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                ..default()
            })
            .with_children(|list| {
                for (idx, &id) in options.iter().enumerate().take(end).skip(start) {
                    let snap = state.snapshot(id);
                    let val_text = snap.map(|s| s.value_text.as_str()).unwrap_or("--");
                    let frac = snap.map_or(0.5, |s| s.slider_frac);
                    let selected = idx == state.selected;

                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(34.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                            ..default()
                        },
                        BackgroundColor(if selected { CLASSIC_ROW_HL } else { Color::NONE }),
                        HoverRowIndex(idx),
                        UiButton,
                        OptBtn::RowSelect(idx),
                        Pickable::default(),
                    ))
                    .with_children(|row| {
                        row.spawn(body_text(
                            format!("{}:", id.label()),
                            16.5,
                            if selected { INK_ACTIVE } else { INK_DARK },
                        ));

                        match id.widget() {
                            ControlWidget::Slider => {
                                spawn_gold_slider(
                                    row,
                                    bsa,
                                    idx,
                                    id,
                                    frac,
                                    val_text,
                                    track_w,
                                    INK_DARK,
                                    false,
                                );
                            }
                            ControlWidget::Toggle => {
                                row.spawn((
                                    Node {
                                        width: Val::Px(track_w + 52.0),
                                        height: Val::Px(30.0),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    OptBtn::RowToggle(idx, id),
                                    UiButton,
                                    Pickable::default(),
                                ))
                                .with_children(|cell| {
                                    cell.spawn(body_text(
                                        val_text,
                                        16.5,
                                        if selected { INK_ACTIVE } else { INK_DARK },
                                    ));
                                })
                                .observe(on_option_click);
                            }
                            ControlWidget::Choice => {
                                spawn_choice_arrows(
                                    row,
                                    bsa,
                                    idx,
                                    id,
                                    val_text,
                                    track_w + 52.0,
                                    if selected { INK_ACTIVE } else { INK_DARK },
                                );
                            }
                        }
                    })
                    .observe(on_option_click);
                }
            });

        if show_scrollbar && total > visible {
            spawn_interactive_vscroll(split, bsa, start, total, visible);
        }
    });

    // Inline description of the hovered/selected setting (helps clarify every toggle/slider).
    if let Some(&sel_id) = options.get(state.selected) {
        body.spawn((
            Node {
                width: Val::Percent(100.0),
                padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                border: UiRect::top(Val::Px(1.0)),
                justify_content: JustifyContent::Center,
                ..default()
            },
            BorderColor::all(CLASSIC_RULE),
        ))
        .with_children(|desc| {
            desc.spawn(body_text(sel_id.description(), 13.0, INK_MUTED));
        });
    }

    // Bottom right Defaults & Return buttons.
    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        justify_content: JustifyContent::FlexEnd,
        column_gap: Val::Px(14.0),
        margin: UiRect::top(Val::Px(4.0)),
        ..default()
    })
    .with_children(|bar| {
        spawn_classic_button(bar, bsa, "Defaults", false, false, 136.0, 38.0, OptBtn::Defaults);
        spawn_classic_button(bar, bsa, "Return", false, false, 136.0, 38.0, OptBtn::Return);
    });
}

/// Authentic 2006 Oblivion Controls layout: centered Mouse Sensitivity slider,
/// Invert Y toggle, Swap Stick Controls (Left Stick: Move / Right Stick: Look), and
/// bottom-left `Controls` (Remapping) + bottom-right `Return` buttons.
fn draw_classic_controls(
    body: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    state: &OblivionOptionsState,
) {
    let sens = state.snapshot(OptionId::MouseSensitivity);
    let sens_frac = sens.map_or(0.5, |s| s.slider_frac);
    let sens_text = sens.map(|s| s.value_text.as_str()).unwrap_or("100%");
    let inv_text = state
        .snapshot(OptionId::InvertY)
        .map(|s| s.value_text.as_str())
        .unwrap_or("Off");
    let swapped = state
        .snapshot(OptionId::SwapStickControls)
        .is_some_and(|s| s.bool_val);

    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceEvenly,
        row_gap: Val::Px(12.0),
        ..default()
    })
    .with_children(|col| {
        // Mouse Sensitivity (centered title + wide gold slider)
        col.spawn((
            Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                padding: UiRect::all(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(if state.selected == 0 { CLASSIC_ROW_HL } else { Color::NONE }),
            HoverRowIndex(0),
            UiButton,
        ))
        .with_children(|sec| {
            sec.spawn(body_text(
                "Mouse Sensitivity:",
                20.0,
                if state.selected == 0 { INK_ACTIVE } else { INK_DARK },
            ));
            spawn_gold_slider(
                sec,
                bsa,
                0,
                OptionId::MouseSensitivity,
                sens_frac,
                sens_text,
                340.0,
                INK_DARK,
                false,
            );
        });

        // Invert Y
        col.spawn((
            Node {
                width: Val::Px(320.0),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::axes(Val::Px(16.0), Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(if state.selected == 1 { CLASSIC_ROW_HL } else { Color::NONE }),
            HoverRowIndex(1),
            OptBtn::RowToggle(1, OptionId::InvertY),
            UiButton,
            Pickable::default(),
        ))
        .with_children(|row| {
            row.spawn(body_text(
                "Invert Y:",
                20.0,
                if state.selected == 1 { INK_ACTIVE } else { INK_DARK },
            ));
            row.spawn(body_text(
                inv_text,
                20.0,
                if state.selected == 1 { INK_ACTIVE } else { INK_DARK },
            ));
        })
        .observe(on_option_click);

        // Swap Stick Controls
        col.spawn((
            Node {
                width: Val::Px(360.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(6.0),
                padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                ..default()
            },
            BackgroundColor(if state.selected == 2 { CLASSIC_ROW_HL } else { Color::NONE }),
            HoverRowIndex(2),
            OptBtn::RowToggle(2, OptionId::SwapStickControls),
            UiButton,
            Pickable::default(),
        ))
        .with_children(|box_node| {
            box_node.spawn(body_text(
                "Swap Stick Controls",
                20.0,
                if state.selected == 2 { INK_ACTIVE } else { INK_DARK },
            ));
            let (left_role, right_role) = if swapped {
                ("Look", "Move")
            } else {
                ("Move", "Look")
            };
            for (stick, role) in [("Left Stick:", left_role), ("Right Stick:", right_role)] {
                box_node
                    .spawn(Node {
                        width: Val::Px(260.0),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        ..default()
                    })
                    .with_children(|r| {
                        r.spawn(body_text(stick, 18.0, INK_DARK));
                        r.spawn(body_text(role, 18.0, INK_DARK));
                    });
            }
        })
        .observe(on_option_click);
    });

    // Bottom bar: left `Controls` (Remapping) button, right `Return` button.
    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        justify_content: JustifyContent::SpaceBetween,
        margin: UiRect::top(Val::Px(6.0)),
        ..default()
    })
    .with_children(|bar| {
        spawn_classic_button(bar, bsa, "Controls", false, false, 148.0, 40.0, OptBtn::OpenRemap);
        spawn_classic_button(bar, bsa, "Return", false, false, 148.0, 40.0, OptBtn::Return);
    });
}

/// Authentic 2006 Oblivion Controls Remapping table (`< Keyboard >` / `< Mouse >` /
/// `< Joystick >`, all 20 Oblivion actions, vertical gold scrollbar, `Defaults` / `Return`).
fn draw_classic_remap(
    body: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    state: &OblivionOptionsState,
) {
    // Top device switcher `< Keyboard >`
    body.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(32.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        column_gap: Val::Px(28.0),
        ..default()
    })
    .with_children(|hdr| {
        spawn_hscroll_arrow(hdr, bsa, paths::HSCROLL_LEFT, OptBtn::RemapDeviceStep(-1));
        hdr.spawn(Node {
            width: Val::Px(170.0),
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|lbl| {
            lbl.spawn(body_text(state.remap_device.label(), 20.0, INK_DARK));
        });
        spawn_hscroll_arrow(hdr, bsa, paths::HSCROLL_RIGHT, OptBtn::RemapDeviceStep(1));
    });

    let total = OblivionAction::ALL.len();
    let vis = CLASSIC_REMAP_VISIBLE_ROWS;
    let start = state.scroll.min(total.saturating_sub(vis));
    let end = (start + vis).min(total);

    body.spawn((
        Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(8.0),
            border: UiRect::all(Val::Px(1.0)),
            padding: UiRect::all(Val::Px(6.0)),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(CLASSIC_RULE),
    ))
    .with_children(|table| {
        table
            .spawn(Node {
                flex_grow: 1.0,
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                ..default()
            })
            .with_children(|rows| {
                for idx in start..end {
                    let action = OblivionAction::ALL[idx];
                    let selected = idx == state.selected;
                    let waiting = state.listening == Some(action);
                    let bind_text = if waiting {
                        match state.remap_device {
                            RemapDevice::Keyboard => "Press key...".to_string(),
                            RemapDevice::Mouse => "Click mouse...".to_string(),
                            RemapDevice::Joystick => "Press button...".to_string(),
                        }
                    } else {
                        state
                            .bind_snapshot(action)
                            .map(|b| match state.remap_device {
                                RemapDevice::Keyboard => b.keyboard_text.clone(),
                                RemapDevice::Mouse => b.mouse_text.clone(),
                                RemapDevice::Joystick => b.joystick_text.clone(),
                            })
                            .unwrap_or_else(|| "--".into())
                    };

                    rows.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(32.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(10.0), Val::Px(2.0)),
                            ..default()
                        },
                        BackgroundColor(if selected || waiting { CLASSIC_ROW_HL } else { Color::NONE }),
                        HoverRowIndex(idx),
                        OptBtn::RemapRow(idx, action),
                        UiButton,
                        Pickable::default(),
                    ))
                    .with_children(|r| {
                        r.spawn(body_text(
                            action.label(),
                            17.0,
                            if selected || waiting { INK_ACTIVE } else { INK_DARK },
                        ));
                        r.spawn((
                            Node {
                                width: Val::Px(165.0),
                                justify_content: JustifyContent::Center,
                                border: UiRect::left(Val::Px(1.0)),
                                ..default()
                            },
                            BorderColor::all(CLASSIC_RULE),
                        ))
                        .with_children(|col2| {
                            col2.spawn(body_text(
                                bind_text,
                                17.0,
                                if waiting { INK_ACTIVE } else { INK_DARK },
                            ));
                        });
                    })
                    .observe(on_option_click);
                }
            });

        if total > vis {
            spawn_interactive_vscroll(table, bsa, start, total, vis);
        }
    });

    // Bottom bar: left `Defaults`, right `Return`.
    body.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        justify_content: JustifyContent::SpaceBetween,
        margin: UiRect::top(Val::Px(4.0)),
        ..default()
    })
    .with_children(|bar| {
        spawn_classic_button(bar, bsa, "Defaults", false, false, 140.0, 38.0, OptBtn::Defaults);
        spawn_classic_button(bar, bsa, "Return", false, false, 140.0, 38.0, OptBtn::Return);
    });
}

// =============================================================================
// Remastered Tabbed Two-Column Layout
// =============================================================================

fn draw_remastered_options(
    commands: &mut Commands,
    bsa: &OblivionBsaAssets,
    state: &OblivionOptionsState,
) {
    let tab = state.remastered_tab;
    let rows = remastered_rows(tab);
    let total = rows.len();
    let vis = REMASTERED_VISIBLE_ROWS;
    let start = state.scroll.min(total.saturating_sub(vis));
    let end = (start + vis).min(total);

    let (detail_title, detail_desc, detail_val, detail_hint) = match rows.get(state.selected) {
        Some(&RemasteredRow::Setting(id)) => {
            let val = state
                .snapshot(id)
                .map(|s| s.value_text.clone())
                .unwrap_or_default();
            let hint = match id.widget() {
                ControlWidget::Slider => "Click or drag slider · Left / Right arrows to adjust",
                ControlWidget::Toggle => "Click or press Enter to toggle On / Off",
                ControlWidget::Choice => "Click arrows or press Left / Right to cycle options",
            };
            (id.label().to_string(), id.description().to_string(), val, hint)
        }
        Some(&RemasteredRow::Bind(act)) => {
            let val = state
                .bind_snapshot(act)
                .map(|b| match state.remap_device {
                    RemapDevice::Keyboard => b.keyboard_text.clone(),
                    RemapDevice::Mouse => b.mouse_text.clone(),
                    RemapDevice::Joystick => b.joystick_text.clone(),
                })
                .unwrap_or_else(|| "--".into());
            (
                act.label().to_string(),
                act.description().to_string(),
                val,
                "Click or press Enter to bind · Delete to clear · Esc to cancel",
            )
        }
        None => (
            tab.label().to_string(),
            "Configure your Elder Scrolls IV: Oblivion settings.".to_string(),
            String::new(),
            "",
        ),
    };

    commands
        .spawn((
            OblivionOptionsRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            },
            BackgroundColor(REM_BACKDROP),
            GlobalZIndex(115),
        ))
        .with_children(|root| {
            // ---- Top Header & Horizontal Tab Bar (`[A] Gameplay | Audio | Graphics | TES4F | KB/Mouse | Controller [D]`) ----
            root.spawn((
                Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    padding: UiRect::axes(Val::Px(32.0), Val::Px(14.0)),
                    row_gap: Val::Px(10.0),
                    border: UiRect::bottom(Val::Px(1.0)),
                    ..default()
                },
                BackgroundColor(REM_BAR_BG),
                BorderColor::all(REM_GOLD_RULE),
            ))
            .with_children(|hdr| {
                hdr.spawn(body_text("Options", 22.0, REM_IVORY));
                hdr.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    column_gap: Val::Px(14.0),
                    ..default()
                })
                .with_children(|tabs| {
                    spawn_key_pill(tabs, "A");
                    for t in RemasteredTab::ALL {
                        let active = t == tab;
                        tabs.spawn((
                            Node {
                                padding: UiRect::axes(Val::Px(12.0), Val::Px(6.0)),
                                border: UiRect::bottom(Val::Px(if active { 2.0 } else { 0.0 })),
                                align_items: AlignItems::Center,
                                ..default()
                            },
                            BorderColor::all(if active { REM_GOLD_BRIGHT } else { Color::NONE }),
                            OptBtn::RemasteredTabPick(t),
                            UiButton,
                            Pickable::default(),
                        ))
                        .with_children(|btn| {
                            btn.spawn(body_text(
                                t.short_label(),
                                16.0,
                                if active { REM_IVORY } else { REM_MUTED },
                            ));
                        })
                        .observe(on_option_click);
                    }
                    spawn_key_pill(tabs, "D");
                });
            });

            // ---- Main Two-Column Content Area ----
            root.spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                flex_basis: Val::Px(0.0),
                min_height: Val::Px(0.0),
                flex_direction: FlexDirection::Row,
                padding: UiRect::axes(Val::Px(48.0), Val::Px(22.0)),
                column_gap: Val::Px(28.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|main| {
                // ---- Left Column: Active Tab Title, Section Header, Scrollable Rows ----
                main.spawn(Node {
                    width: Val::Percent(58.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(10.0),
                    ..default()
                })
                .with_children(|left| {
                    left.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        ..default()
                    })
                    .with_children(|top_row| {
                        top_row.spawn(body_text(tab.label(), 26.0, REM_IVORY));
                        if tab == RemasteredTab::KeyboardMouse {
                            top_row
                                .spawn(Node {
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(10.0),
                                    ..default()
                                })
                                .with_children(|dev_sw| {
                                    spawn_hscroll_arrow(
                                        dev_sw,
                                        bsa,
                                        paths::HSCROLL_LEFT,
                                        OptBtn::RemapDeviceStep(-1),
                                    );
                                    dev_sw.spawn(body_text(
                                        state.remap_device.label(),
                                        15.5,
                                        REM_GOLD_BRIGHT,
                                    ));
                                    spawn_hscroll_arrow(
                                        dev_sw,
                                        bsa,
                                        paths::HSCROLL_RIGHT,
                                        OptBtn::RemapDeviceStep(1),
                                    );
                                });
                        }
                    });

                    // Section subheader with verified BSA filigree accents and gold rule
                    left.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            padding: UiRect::bottom(Val::Px(6.0)),
                            border: UiRect::bottom(Val::Px(1.0)),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            column_gap: Val::Px(10.0),
                            ..default()
                        },
                        BorderColor::all(REM_GOLD_RULE),
                    ))
                    .with_children(|sub| {
                        if let Some(dec_l) = bsa.peek(paths::DECOR_BLUE_LEFT) {
                            spawn_bsa_image(sub, dec_l, Val::Px(26.0), Val::Px(14.0), REM_GOLD_BRIGHT);
                        }
                        sub.spawn(body_text(tab.section_title(), 15.0, REM_GOLD_BRIGHT));
                        if let Some(dec_r) = bsa.peek(paths::DECOR_BLUE_RIGHT) {
                            spawn_bsa_image(sub, dec_r, Val::Px(26.0), Val::Px(14.0), REM_GOLD_BRIGHT);
                        }
                    });

                    // Scrollable row list + BSA scrollbar
                    left.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_grow: 1.0,
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(10.0),
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|list_wrap| {
                        list_wrap
                            .spawn(Node {
                                flex_grow: 1.0,
                                height: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(5.0),
                                ..default()
                            })
                            .with_children(|list| {
                                for (idx, &row) in rows.iter().enumerate().take(end).skip(start) {
                                    let selected = idx == state.selected;
                                    let bg = if selected { REM_ROW_SELECTED } else { REM_ROW_BG };
                                    let ink = if selected { REM_INK_ON_HL } else { REM_IVORY };
                                    match row {
                                        RemasteredRow::Setting(id) => {
                                            let snap = state.snapshot(id);
                                            let val_text =
                                                snap.map(|s| s.value_text.as_str()).unwrap_or("--");
                                            let frac = snap.map_or(0.5, |s| s.slider_frac);
                                            list.spawn((
                                                Node {
                                                    width: Val::Percent(100.0),
                                                    height: Val::Px(40.0),
                                                    flex_direction: FlexDirection::Row,
                                                    align_items: AlignItems::Center,
                                                    justify_content: JustifyContent::SpaceBetween,
                                                    padding: UiRect::axes(Val::Px(14.0), Val::Px(4.0)),
                                                    border: UiRect::all(Val::Px(1.0)),
                                                    ..default()
                                                },
                                                BackgroundColor(bg),
                                                BorderColor::all(if selected {
                                                    REM_GOLD_BRIGHT
                                                } else {
                                                    Color::srgba(0.64, 0.50, 0.28, 0.22)
                                                }),
                                                RemasteredRowNode { idx, waiting: false },
                                                HoverRowIndex(idx),
                                                OptBtn::RowSelect(idx),
                                                UiButton,
                                                Pickable::default(),
                                            ))
                                            .with_children(|r| {
                                                r.spawn((RemasteredRowInk(idx), body_text(id.label(), 16.0, ink)));
                                                match id.widget() {
                                                    ControlWidget::Slider => {
                                                        spawn_gold_slider(
                                                            r, bsa, idx, id, frac, val_text, 210.0,
                                                            ink, true,
                                                        );
                                                    }
                                                    ControlWidget::Toggle => {
                                                        r.spawn((
                                                            Node {
                                                                width: Val::Px(220.0),
                                                                height: Val::Px(32.0),
                                                                align_items: AlignItems::Center,
                                                                justify_content:
                                                                    JustifyContent::Center,
                                                                ..default()
                                                            },
                                                            OptBtn::RowToggle(idx, id),
                                                            UiButton,
                                                            Pickable::default(),
                                                        ))
                                                        .with_children(|c| {
                                                            c.spawn((RemasteredRowInk(idx), body_text(val_text, 16.0, ink)));
                                                        })
                                                        .observe(on_option_click);
                                                    }
                                                    ControlWidget::Choice => {
                                                        spawn_choice_arrows(
                                                            r, bsa, idx, id, val_text, 240.0, ink,
                                                        );
                                                    }
                                                }
                                            })
                                            .observe(on_option_click);
                                        }
                                        RemasteredRow::Bind(act) => {
                                            let waiting = state.listening == Some(act);
                                            let val_text = if waiting {
                                                match state.remap_device {
                                                    RemapDevice::Keyboard => {
                                                        "Press key...".to_string()
                                                    }
                                                    RemapDevice::Mouse => {
                                                        "Click mouse...".to_string()
                                                    }
                                                    RemapDevice::Joystick => {
                                                        "Press button...".to_string()
                                                    }
                                                }
                                            } else {
                                                state
                                                    .bind_snapshot(act)
                                                    .map(|b| match state.remap_device {
                                                        RemapDevice::Keyboard => {
                                                            b.keyboard_text.clone()
                                                        }
                                                        RemapDevice::Mouse => b.mouse_text.clone(),
                                                        RemapDevice::Joystick => {
                                                            b.joystick_text.clone()
                                                        }
                                                    })
                                                    .unwrap_or_else(|| "--".into())
                                            };
                                            list.spawn((
                                                Node {
                                                    width: Val::Percent(100.0),
                                                    height: Val::Px(40.0),
                                                    flex_direction: FlexDirection::Row,
                                                    align_items: AlignItems::Center,
                                                    justify_content: JustifyContent::SpaceBetween,
                                                    padding: UiRect::axes(Val::Px(14.0), Val::Px(4.0)),
                                                    border: UiRect::all(Val::Px(1.0)),
                                                    ..default()
                                                },
                                                BackgroundColor(bg),
                                                BorderColor::all(if selected || waiting {
                                                    REM_GOLD_BRIGHT
                                                } else {
                                                    Color::srgba(0.64, 0.50, 0.28, 0.22)
                                                }),
                                                RemasteredRowNode { idx, waiting },
                                                HoverRowIndex(idx),
                                                OptBtn::RemapRow(idx, act),
                                                UiButton,
                                                Pickable::default(),
                                            ))
                                            .with_children(|r| {
                                                r.spawn((RemasteredRowInk(idx), body_text(act.label(), 16.0, ink)));
                                                r.spawn((RemasteredRowInk(idx), body_text(val_text, 16.0, ink)));
                                            })
                                            .observe(on_option_click);
                                        }
                                    }
                                }
                            });

                        if total > vis {
                            spawn_interactive_vscroll(list_wrap, bsa, start, total, vis);
                        }
                    });
                });

                // ---- Center Vertical Gold Filigree Divider ----
                main.spawn((
                    Node {
                        width: Val::Px(2.0),
                        height: Val::Percent(92.0),
                        align_self: AlignSelf::Center,
                        ..default()
                    },
                    BackgroundColor(REM_GOLD_RULE),
                    Pickable::IGNORE,
                ));

                // ---- Right Column: Live Setting Title & Description Panel ----
                main.spawn(detail_panel())
                .with_children(|right| {
                    right.spawn((detail_line(), RemasteredDetailText::Title, body_text(detail_title, 22.0, REM_IVORY)));
                    right
                        .spawn(Node {
                            width: Val::Percent(82.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|div| {
                            if let Some(dec_l) = bsa.peek(paths::DECOR_BLUE_LEFT) {
                                spawn_bsa_image(div, dec_l, Val::Px(24.0), Val::Px(12.0), REM_GOLD_BRIGHT);
                            }
                            div.spawn((
                                Node {
                                    flex_grow: 1.0,
                                    height: Val::Px(2.0),
                                    ..default()
                                },
                                BackgroundColor(REM_GOLD_RULE),
                            ));
                            if let Some(dec_r) = bsa.peek(paths::DECOR_BLUE_RIGHT) {
                                spawn_bsa_image(div, dec_r, Val::Px(24.0), Val::Px(12.0), REM_GOLD_BRIGHT);
                            }
                        });
                    right.spawn((detail_line(), RemasteredDetailText::Desc, body_text(detail_desc, 15.0, REM_IVORY)));
                    right.spawn((
                        detail_line(),
                        RemasteredDetailText::Val,
                        body_text(
                            if detail_val.is_empty() {
                                String::new()
                            } else {
                                format!("Current: {detail_val}")
                            },
                            15.0,
                            REM_GOLD_BRIGHT,
                        ),
                    ));
                    right.spawn((detail_line(), RemasteredDetailText::Hint, body_text(detail_hint, 13.5, REM_MUTED)));
                });
            });

            // ---- Bottom Action Bar (`[R] Defaults   [Esc] Return to Main/Pause Menu`) ----
            root.spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(54.0),
                    flex_shrink: 0.0,
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    column_gap: Val::Px(28.0),
                    border: UiRect::top(Val::Px(1.0)),
                    ..default()
                },
                BackgroundColor(REM_BAR_BG),
                BorderColor::all(REM_GOLD_RULE),
            ))
            .with_children(|bar| {
                bar.spawn(body_text("Changes apply live", 13.5, REM_MUTED));
                spawn_remastered_action(bar, "R", "Defaults", OptBtn::Defaults);
                spawn_remastered_action(bar, "Esc", state.origin.return_label(), OptBtn::Return);
            });
        });
}

/// Mutates Remastered options row highlights, text inks, and the right-hand detail
/// panel **in-place** whenever `state.selected` changes on hover or keyboard arrows,
/// eliminating whole-tree despawn/respawn flicker.
fn sync_remastered_selection_in_place(
    state: Res<OblivionOptionsState>,
    mut last: Local<Option<(usize, RemasteredTab, u64)>>,
    mut row_bgs: Query<(&RemasteredRowNode, &mut BackgroundColor, &mut BorderColor)>,
    mut row_inks: Query<(&RemasteredRowInk, &mut SerifLabel), Without<RemasteredDetailText>>,
    mut details: Query<(&RemasteredDetailText, &mut SerifLabel), Without<RemasteredRowInk>>,
) {
    if !state.open || current_ui_layout() != OblivionUiLayout::Remastered {
        *last = None;
        return;
    }
    let key = (state.selected, state.remastered_tab, state.revision);
    if *last == Some(key) {
        return;
    }
    *last = Some(key);

    let sel = state.selected;
    for (row, mut bg, mut border) in &mut row_bgs {
        let is_sel = row.idx == sel;
        bg.set_if_neq(BackgroundColor(if is_sel {
            REM_ROW_SELECTED
        } else {
            REM_ROW_BG
        }));
        border.set_if_neq(BorderColor::all(if is_sel || row.waiting {
            REM_GOLD_BRIGHT
        } else {
            Color::srgba(0.64, 0.50, 0.28, 0.22)
        }));
    }
    for (ink_row, mut label) in &mut row_inks {
        let want = if ink_row.0 == sel {
            REM_INK_ON_HL
        } else {
            REM_IVORY
        };
        if label.color != want {
            label.color = want;
        }
    }

    let tab = state.remastered_tab;
    let rows = remastered_rows(tab);
    let (detail_title, detail_desc, detail_val, detail_hint) = match rows.get(sel) {
        Some(&RemasteredRow::Setting(id)) => {
            let val = state
                .snapshot(id)
                .map(|s| s.value_text.clone())
                .unwrap_or_default();
            let hint = match id.widget() {
                ControlWidget::Slider => "Click or drag slider · Left / Right arrows to adjust",
                ControlWidget::Toggle => "Click or press Enter to toggle On / Off",
                ControlWidget::Choice => "Click arrows or press Left / Right to cycle options",
            };
            (id.label().to_string(), id.description().to_string(), val, hint)
        }
        Some(&RemasteredRow::Bind(act)) => {
            let val = state
                .bind_snapshot(act)
                .map(|b| match state.remap_device {
                    RemapDevice::Keyboard => b.keyboard_text.clone(),
                    RemapDevice::Mouse => b.mouse_text.clone(),
                    RemapDevice::Joystick => b.joystick_text.clone(),
                })
                .unwrap_or_else(|| "--".into());
            (
                act.label().to_string(),
                act.description().to_string(),
                val,
                "Click or press Enter to bind · Delete to clear · Esc to cancel",
            )
        }
        None => (
            tab.label().to_string(),
            "Configure your Elder Scrolls IV: Oblivion settings.".to_string(),
            String::new(),
            "",
        ),
    };
    let val_line = if detail_val.is_empty() {
        String::new()
    } else {
        format!("Current: {detail_val}")
    };
    for (kind, mut label) in &mut details {
        let want = match kind {
            RemasteredDetailText::Title => detail_title.as_str(),
            RemasteredDetailText::Desc => detail_desc.as_str(),
            RemasteredDetailText::Val => val_line.as_str(),
            RemasteredDetailText::Hint => detail_hint,
        };
        if label.text != want {
            label.text = want.to_string();
        }
    }
}

fn spawn_key_pill(parent: &mut ChildSpawnerCommands, key_text: &str) {
    parent
        .spawn((
            Node {
                padding: UiRect::axes(Val::Px(7.0), Val::Px(2.0)),
                border: UiRect::all(Val::Px(1.0)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(REM_KEY_PILL_BG),
            BorderColor::all(REM_GOLD_RULE),
            Pickable::IGNORE,
        ))
        .with_children(|p| {
            p.spawn(body_text(key_text, 13.0, REM_IVORY));
        });
}

fn spawn_remastered_action(
    parent: &mut ChildSpawnerCommands,
    key: &str,
    label: &str,
    action: OptBtn,
) {
    parent
        .spawn((
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(8.0),
                padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                ..default()
            },
            action,
            UiButton,
            Pickable::default(),
        ))
        .with_children(|btn| {
            spawn_key_pill(btn, key);
            btn.spawn(body_text(label, 15.5, REM_IVORY));
        })
        .observe(on_option_click);
}

// =============================================================================
// Shared Authentic Verified-BSA Controls (Gold Sliders, Arrows, Vertical Scrollbar)
// =============================================================================

fn spawn_hscroll_arrow(
    parent: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    path: &'static str,
    action: OptBtn,
) {
    parent
        .spawn((
            Node {
                width: Val::Px(24.0),
                height: Val::Px(22.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_shrink: 0.0,
                ..default()
            },
            action,
            UiButton,
            Pickable::default(),
        ))
        .with_children(|slot| {
            spawn_scroll_part(slot, Some(bsa), path);
        })
        .observe(on_option_click);
}

#[allow(clippy::too_many_arguments)]
fn spawn_gold_slider(
    parent: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    idx: usize,
    id: OptionId,
    frac: f32,
    val_text: &str,
    track_w: f32,
    label_color: Color,
    show_numeric_right: bool,
) {
    let clamped = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.5 };
    let knob_w = 20.0;
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: Val::Px(4.0),
            ..default()
        })
        .with_children(|row| {
            spawn_hscroll_arrow(row, bsa, paths::HSCROLL_LEFT, OptBtn::RowStep(idx, id, -1));

            row.spawn((
                Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(track_w),
                    height: Val::Px(24.0),
                    align_items: AlignItems::Center,
                    ..default()
                },
                RelativeCursorPosition::default(),
                LiveSliderTrack(id),
                OptBtn::SliderTrack(idx, id),
                UiButton,
                Pickable::default(),
            ))
            .with_children(|track| {
                if let Some(line_tex) = bsa.peek(paths::HSCROLL_LINE) {
                    track.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            top: Val::Px(8.0),
                            height: Val::Px(8.0),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 723.0, 16.0)),
                            ..ImageNode::new(line_tex)
                        },
                        Pickable::IGNORE,
                    ));
                }
                if let Some(marker_tex) = bsa.peek(paths::HSCROLL_MARKER) {
                    let max_x = (track_w - knob_w).max(0.0);
                    track.spawn((
                        LiveSliderKnob { id, track_w, knob_w },
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px((clamped * max_x).clamp(0.0, max_x)),
                            top: Val::Px(2.0),
                            width: Val::Px(knob_w),
                            height: Val::Px(20.0),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            rect: Some(Rect::new(0.0, 0.0, 40.0, 34.0)),
                            ..ImageNode::new(marker_tex)
                        },
                        Pickable::IGNORE,
                    ));
                }
            })
            .observe(on_option_click);

            spawn_hscroll_arrow(row, bsa, paths::HSCROLL_RIGHT, OptBtn::RowStep(idx, id, 1));

            if show_numeric_right {
                row.spawn(Node {
                    width: Val::Px(54.0),
                    justify_content: JustifyContent::FlexEnd,
                    ..default()
                })
                .with_children(|lbl| {
                    lbl.spawn((LiveSliderLabel(id), RemasteredRowInk(idx), body_text(val_text, 14.5, label_color)));
                });
            }
        });
}

fn spawn_choice_arrows(
    parent: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    idx: usize,
    id: OptionId,
    val_text: &str,
    width_px: f32,
    ink: Color,
) {
    parent
        .spawn(Node {
            width: Val::Px(width_px),
            height: Val::Px(28.0),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            ..default()
        })
        .with_children(|row| {
            spawn_hscroll_arrow(row, bsa, paths::HSCROLL_LEFT, OptBtn::RowStep(idx, id, -1));
            row.spawn((
                Node {
                    flex_grow: 1.0,
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
                OptBtn::RowStep(idx, id, 1),
                UiButton,
                Pickable::default(),
            ))
            .with_children(|mid| {
                mid.spawn((RemasteredRowInk(idx), body_text(val_text, 16.0, ink)));
            })
            .observe(on_option_click);
            spawn_hscroll_arrow(row, bsa, paths::HSCROLL_RIGHT, OptBtn::RowStep(idx, id, 1));
        });
}

fn spawn_interactive_vscroll(
    parent: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    start: usize,
    total: usize,
    visible: usize,
) {
    let max_scroll = total.saturating_sub(visible).max(1);
    let scroll_frac = (start as f32 / max_scroll as f32).clamp(0.0, 1.0);
    let visible_frac = (visible as f32 / total.max(1) as f32).clamp(0.14, 1.0);
    let thumb_pct = (visible_frac * 100.0).min(100.0);
    let top_pct = scroll_frac * (100.0 - thumb_pct).max(0.0);

    parent
        .spawn(Node {
            width: Val::Px(20.0),
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|sb| {
            sb.spawn((
                Node {
                    width: Val::Px(18.0),
                    height: Val::Px(18.0),
                    ..default()
                },
                OptBtn::ScrollStep(-3),
                UiButton,
                Pickable::default(),
            ))
            .with_children(|up| {
                if let Some(tex) = bsa.peek(paths::SCROLL_UP) {
                    spawn_bsa_image(up, tex, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                }
            })
            .observe(on_option_click);

            sb.spawn((
                Node {
                    width: Val::Px(18.0),
                    flex_grow: 1.0,
                    min_height: Val::Px(32.0),
                    position_type: PositionType::Relative,
                    ..default()
                },
                RelativeCursorPosition::default(),
                OptBtn::ScrollTrack,
                UiButton,
                Pickable::default(),
            ))
            .with_children(|track| {
                if let Some(line) = bsa.peek(paths::SCROLL_VERT) {
                    track.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(1.0),
                            width: Val::Px(16.0),
                            top: Val::Px(0.0),
                            bottom: Val::Px(0.0),
                            ..default()
                        },
                        ImageNode {
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(line)
                        },
                        Pickable::IGNORE,
                    ));
                }
                if let Some(marker) = bsa.peek(paths::SCROLL_MARKER) {
                    track.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(1.0),
                            width: Val::Px(16.0),
                            top: Val::Percent(top_pct),
                            height: Val::Percent(thumb_pct.max(16.0)),
                            ..default()
                        },
                        ImageNode {
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(marker)
                        },
                        Pickable::IGNORE,
                    ));
                }
            })
            .observe(on_option_click);

            sb.spawn((
                Node {
                    width: Val::Px(18.0),
                    height: Val::Px(18.0),
                    ..default()
                },
                OptBtn::ScrollStep(3),
                UiButton,
                Pickable::default(),
            ))
            .with_children(|down| {
                if let Some(tex) = bsa.peek(paths::SCROLL_DOWN) {
                    spawn_bsa_image(down, tex, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                }
            })
            .observe(on_option_click);
        });
}

// =============================================================================
// Unit Tests (All 5 Authentic Screens + TES4F Features + Dual Layout + FNV Hiding)
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::settings_layout::{NVF_FEATURES_TAB, TWEAKS_TAB};
    use nvf_play::settings::{add_choice_list, add_setting, ChoiceList, Setting, Slider};
    use nvf_play::settings_layout::resolve_layout;
    use nvf_play::settings_view::{project, rail, search, Folding, Found, SettingsScope, Visibility};

    #[test]
    fn authentic_categories_match_2006_oblivion_screens_and_tes4f_features() {
        // Video: all 27 authentic 2006 Oblivion settings in exact order.
        assert_eq!(VIDEO_OPTIONS.len(), 27);
        assert_eq!(VIDEO_OPTIONS[0], OptionId::Resolution);
        assert_eq!(VIDEO_OPTIONS[26], OptionId::AntiAliasing);

        // Gameplay: all 7 authentic 2006 Oblivion settings.
        assert_eq!(GAMEPLAY_OPTIONS.len(), 7);
        assert_eq!(GAMEPLAY_OPTIONS[0], OptionId::Difficulty);
        assert_eq!(GAMEPLAY_OPTIONS[6], OptionId::SaveOnTravel);

        // Audio: all 5 authentic 2006 Oblivion sliders.
        assert_eq!(AUDIO_OPTIONS.len(), 5);
        assert_eq!(AUDIO_OPTIONS[0], OptionId::MasterVolume);
        assert_eq!(AUDIO_OPTIONS[4], OptionId::MusicVolume);

        // Controls + all 20 remappable actions.
        assert_eq!(CONTROLS_OPTIONS.len(), 3);
        assert_eq!(OblivionAction::ALL.len(), 20);
        assert_eq!(OblivionAction::ALL[0], OblivionAction::Forward);
        assert_eq!(OblivionAction::ALL[7], OblivionAction::Cast);
        assert_eq!(OblivionAction::ALL[19], OblivionAction::Grab);

        // TES4F Features & Tweaks: all 4 NVForever enhancement categories, Oblivion-clean.
        assert_eq!(FEATURES_OPTIONS.len(), 50);
        for opt in FEATURES_OPTIONS {
            let text = format!("{} {}", opt.label(), opt.description()).to_ascii_lowercase();
            for banned in ["pip-boy", "v.a.t.s", "vats", "hardcore", "stewie", "nvf features", "radio"] {
                assert!(!text.contains(banned), "TES4F option {:?} leaked FNV term {banned}", opt);
            }
        }
        // Verify all 4 categories of NVForever engine keys are wired across Video + Features.
        let exposed_keys: std::collections::BTreeSet<&str> = VIDEO_OPTIONS
            .into_iter()
            .chain(FEATURES_OPTIONS)
            .filter_map(OptionId::engine_key)
            .collect();
        for required in [
            "full-detail", "terrain-anti-tiling", "terrain-height-blend", "terrain-parallax",
            "mesh-terrain-blend", "distant-lod", "distant-objects", "actor-distance",
            "object-distance", "item-distance", "grass-distance", "tree-distance", "distant-lights",
            "ambient-occlusion", "ssgi", "rt-bounce-light", "rt-bounce-light-outdoors",
            "rt-lamp-shadows", "physical-pbr", "subsurface-scattering", "volumetric-clouds",
            "light-shafts", "volumetric-light", "aerial-perspective", "night-sky-detail",
            "tonemap-preset", "bloom", "eye-adaptation", "hdr-output",
            "sun-shadows", "shadow-filter", "shadow-resolution", "shadow-distance",
            "fine-shadows", "cloud-shadows", "terrain-shadows", "light-shadows",
            "screen-space-reflections", "water-reflections", "water-mirror", "water-effects",
            "upscaler", "upscaler-quality", "frame-generation", "latency-reduction",
            "head-tracking", "foot-ik", "npc-diagonal-movement", "seamless-doors", "quick-loot",
            "sprint", "movement-inertia", "animation-smoothing", "third-person-motion",
        ] {
            assert!(exposed_keys.contains(required), "Oblivion Options missing required NVF key {required}");
        }
        for hidden in [
            "desert-haze", "heat-haze", "neon-glow", "pipboy-native-res",
            "PipBoyGlance", "poker-tables", "advanced-recoil", "caravan-tips",
        ] {
            assert!(is_fnv_only_setting(hidden), "FNV-only key {hidden} must stay hidden in Oblivion");
        }
    }

    #[test]
    fn fnv_only_tabs_settings_and_controls_are_hidden_in_oblivion_and_preserved_in_fnv() {
        // Pure predicates catch NVF Features, Tweaks, Pip-Boy, VATS, Hardcore, Radio, Weapon Mods.
        assert!(is_fnv_only_tab("NVF Features"));
        assert!(is_fnv_only_tab("Tweaks"));
        assert!(!is_fnv_only_tab("Gameplay"));
        assert!(!is_fnv_only_tab("Display"));
        assert!(!is_fnv_only_tab("Audio"));
        assert!(!is_fnv_only_tab("Controls"));

        for key in [
            "tweak-disable-fast-travel",
            "UsePipBoy",
            "PipBoyGlance",
            "pipboy-colour",
            "vats-style",
            "vats-slowdown",
            "hardcore",
            "volume-radio",
            "npc-weapon-mods",
            "localized-dt-dr",
            "flashlight-range",
            "caravan-tips",
            "poker-tables",
        ] {
            assert!(is_fnv_only_setting(key), "expected {key} to be classified FNV-only");
        }
        for key in [
            "resolution",
            "volume-master",
            "general-subtitles",
            "dialogue-subtitles",
            "autosave-travel",
            "field-of-view",
            "anisotropic",
        ] {
            assert!(!is_fnv_only_setting(key), "shared key {key} must NOT be hidden");
        }

        assert!(is_fnv_only_control_enum(Control::Vats));
        assert!(is_fnv_only_control_enum(Control::AmmoSwap));
        assert!(is_fnv_only_control_enum(Control::PipBoyGlance));
        assert!(!is_fnv_only_control_enum(Control::Jump));
        assert!(!is_fnv_only_control_enum(Control::Forward));

        // Verify FNV default (`oblivion_game() == false`) keeps NVF Features & Tweaks visible!
        if !nvf_assets::data::oblivion_game() {
            let mut s = Settings::default();
            for (k, g) in [
                ("difficulty", "Gameplay"),
                ("hardcore", "Gameplay"),
                ("UsePipBoy", "Gameplay"),
                ("vats-style", "Gameplay"),
                ("volume-radio", "Sound"),
                ("tweak-no-xp-messages", "Tweaks"),
            ] {
                s.add(Setting {
                    key: k,
                    group: g,
                    label: k,
                    note: "",
                    switches: "",
                    get: |_| false,
                    set: |_, _| {},
                    slider: None,
                });
            }
            let list = s.list().to_vec();
            let layout = resolve_layout(&list);
            let items = rail(&layout);
            assert!(items.contains(&nvf_play::settings_view::RailItem::Tab(NVF_FEATURES_TAB)));
            assert!(items.contains(&nvf_play::settings_view::RailItem::Tab(TWEAKS_TAB)));
            let vis = Visibility::default();
            let gp = project(&layout, &list, SettingsScope::Tab("Gameplay"), &vis, &Found::default(), &Folding::default());
            assert!(!gp.is_empty());
            let found = search(&layout, &list, "hardcore", |c| c.name());
            assert!(!found.is_empty(), "FNV search keeps hardcore");
        }
    }

    #[test]
    fn classic_and_remastered_navigation_return_routing_and_main_vs_pause_origin() {
        let mut st = OblivionOptionsState::default();

        // Opened from Main Menu in Classic layout -> Hub -> Video -> Return -> Hub -> Return closes.
        st.open_from(OptionsOrigin::MainMenu, OblivionUiLayout::Classic);
        assert!(st.open);
        assert_eq!(st.origin, OptionsOrigin::MainMenu);
        assert_eq!(st.origin.return_label(), "Return to Main Menu");
        assert_eq!(st.page, OptionsPage::Hub);

        assert!(!run_hub_action(HubAction::Video, &mut st));
        assert_eq!(st.page, OptionsPage::Video);
        assert!(!st.step_back(OblivionUiLayout::Classic));
        assert_eq!(st.page, OptionsPage::Hub);
        assert!(st.step_back(OblivionUiLayout::Classic));
        assert!(!st.open);

        // Opened from Pause Menu -> Controls -> Remap -> listening -> Esc cancels listen -> Esc to Controls -> Hub -> close.
        st.open_from(OptionsOrigin::PauseMenu, OblivionUiLayout::Classic);
        assert_eq!(st.origin, OptionsOrigin::PauseMenu);
        assert_eq!(st.origin.return_label(), "Return to Pause Menu");
        st.set_page(OptionsPage::Controls);
        st.set_page(OptionsPage::Remap);
        st.listening = Some(OblivionAction::Cast);
        assert!(!st.step_back(OblivionUiLayout::Classic));
        assert_eq!(st.listening, None);
        assert_eq!(st.page, OptionsPage::Remap);
        assert!(!st.step_back(OblivionUiLayout::Classic));
        assert_eq!(st.page, OptionsPage::Controls);
        assert!(!st.step_back(OblivionUiLayout::Classic));
        assert_eq!(st.page, OptionsPage::Hub);
        assert!(st.step_back(OblivionUiLayout::Classic));
        assert!(!st.open);

        // Remastered layout tabs cycle cleanly and Return closes immediately back to origin.
        st.open_from(OptionsOrigin::MainMenu, OblivionUiLayout::Remastered);
        assert_eq!(st.remastered_tab, RemasteredTab::Graphics);
        let next = st.remastered_tab.step(1);
        assert_eq!(next, RemasteredTab::Features);
        st.set_remastered_tab(RemasteredTab::Controller);
        assert_eq!(st.remap_device, RemapDevice::Joystick);
        assert!(st.step_back(OblivionUiLayout::Remastered));
        assert!(!st.open);
    }

    #[test]
    fn live_settings_sliders_toggles_remapping_and_defaults_round_trip() {
        #[derive(Resource)]
        struct TestVol(f32);
        #[derive(Resource)]
        struct TestSub(bool);
        #[derive(Resource)]
        struct TestRes(String);

        let mut app = App::new();
        app.insert_resource(TestVol(0.8))
            .insert_resource(TestSub(true))
            .insert_resource(TestRes("1920x1080".into()))
            .init_resource::<Bindings>()
            .init_resource::<OblivionUiSettings>()
            .init_resource::<OblivionExtraSettings>()
            .init_resource::<OblivionOptionsState>();
        add_setting(
            &mut app,
            Setting::slider(
                "volume-master",
                "Sound",
                "Master",
                "",
                Slider {
                    get: |w| w.resource::<TestVol>().0,
                    set: |w, v| w.resource_mut::<TestVol>().0 = v,
                    min: 0.0,
                    step: 0.05,
                    shown: None,
                },
            ),
        );
        add_setting(
            &mut app,
            Setting {
                key: "general-subtitles",
                group: "Gameplay",
                label: "General Subtitles",
                note: "",
                switches: "",
                get: |w| w.resource::<TestSub>().0,
                set: |w, on| w.resource_mut::<TestSub>().0 = on,
                slider: None,
            },
        );
        add_choice_list(
            &mut app,
            Setting {
                key: "resolution",
                group: "Display",
                label: "Resolution",
                note: "",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: None,
            },
            ChoiceList {
                names: |_| vec!["1280x720".into(), "1920x1080".into(), "2560x1440".into()],
                chosen: |w| w.resource::<TestRes>().0.clone(),
                pick: |w, n| {
                    w.resource_mut::<TestRes>().0 = n.into();
                    true
                },
                save: |w| w.resource::<TestRes>().0.clone(),
                load: |w, n| {
                    w.resource_mut::<TestRes>().0 = n.into();
                    true
                },
                ask_keep: false,
            },
        );

        let world = app.world_mut();
        // Slider writes live to engine Settings.
        apply_option_command(world, OptionCommand::SetSlider(OptionId::MasterVolume, 0.35));
        assert!((world.resource::<TestVol>().0 - 0.35).abs() < 0.01);

        // Toggle writes live to engine Settings.
        apply_option_command(world, OptionCommand::Toggle(OptionId::GeneralSubtitles));
        assert!(!world.resource::<TestSub>().0);

        // Choice step writes live to engine ChoiceList.
        apply_option_command(world, OptionCommand::Step(OptionId::Resolution, 1));
        assert_eq!(world.resource::<TestRes>().0, "2560x1440");

        // Difficulty slider syncs OblivionUiSettings + global difficulty.
        apply_option_command(world, OptionCommand::SetSlider(OptionId::Difficulty, 0.8));
        assert_eq!(current_difficulty(), 80);
        assert_eq!(world.resource::<OblivionUiSettings>().difficulty, 80);

        // Controls sensitivity, Invert Y, Swap Sticks, and Keyboard/Mouse/Joystick remapping.
        apply_option_command(world, OptionCommand::Toggle(OptionId::InvertY));
        assert!(world.resource::<Bindings>().invert_y);
        apply_option_command(world, OptionCommand::Toggle(OptionId::SwapStickControls));
        assert!(world.resource::<OblivionExtraSettings>().swap_sticks);
        apply_option_command(world, OptionCommand::RebindKey(OblivionAction::Jump, KeyCode::KeyE));
        assert_eq!(world.resource::<Bindings>().get(Control::Jump).key, Some(KeyCode::KeyE));
        apply_option_command(world, OptionCommand::RebindMouse(OblivionAction::Attack, MouseButton::Right));
        assert_eq!(world.resource::<Bindings>().get(Control::Use).mouse, Some(MouseButton::Right));
        apply_option_command(world, OptionCommand::RebindKey(OblivionAction::Cast, KeyCode::KeyV));
        assert_eq!(world.resource::<OblivionExtraSettings>().cast_key, Some(KeyCode::KeyV));

        // Defaults restores Gameplay, Audio, and Controls cleanly.
        apply_option_command(world, OptionCommand::ResetPage(OptionsPage::Gameplay, None));
        assert_eq!(current_difficulty(), 50);
        assert!(world.resource::<TestSub>().0);

        apply_option_command(world, OptionCommand::ResetPage(OptionsPage::Audio, None));
        assert!((world.resource::<TestVol>().0 - 0.90).abs() < 0.01);

        apply_option_command(world, OptionCommand::ResetPage(OptionsPage::Remap, Some(RemapDevice::Keyboard)));
        assert_eq!(world.resource::<OblivionExtraSettings>().cast_key, Some(KeyCode::KeyC));
        assert!(!world.resource::<Bindings>().invert_y);
    }

    #[test]
    fn open_from_main_menu_and_pause_menu_routes_return_back_to_origin_in_bevy_app() {
        for from_main in [true, false] {
            let mut mm = MainMenu::default();
            mm.open = from_main;
            let mut app = App::new();
            app.insert_resource(PageRequest(Some(Page::Settings { selected: None })))
                .init_resource::<Page>()
                .insert_resource(mm)
                .init_resource::<OblivionOptionsState>()
                .add_systems(Update, open_on_request);
            app.update();
            let st = app.world().resource::<OblivionOptionsState>();
            assert!(st.open);
            assert_eq!(
                st.origin,
                if from_main { OptionsOrigin::MainMenu } else { OptionsOrigin::PauseMenu }
            );
            assert!(matches!(*app.world().resource::<Page>(), Page::Settings { .. }));
            assert!(app.world().resource::<PageRequest>().0.is_none());
        }
    }

    #[test]
    fn bsa_paths_are_non_empty_and_verified() {
        assert!(OPTIONS_BSA_PATHS.len() >= 20);
        for p in OPTIONS_BSA_PATHS {
            assert!(p.starts_with("textures\\menus\\") && p.ends_with(".dds"), "unexpected path {p}");
        }
        assert_eq!(RemapDevice::Keyboard.next(), RemapDevice::Mouse);
        assert_eq!(RemapDevice::Mouse.next(), RemapDevice::Joystick);
        assert_eq!(RemapDevice::Joystick.next(), RemapDevice::Keyboard);
        assert_eq!(RemapDevice::Keyboard.prev(), RemapDevice::Joystick);
    }

    #[test]
    fn shared_settings_view_hides_fnv_tabs_and_rows_when_oblivion_active() {
        struct OblivionGuard(bool);
        impl Drop for OblivionGuard {
            fn drop(&mut self) {
                nvf_assets::data::set_oblivion_game(self.0);
            }
        }
        let prev = nvf_assets::data::oblivion_game();
        let _guard = OblivionGuard(prev);
        nvf_assets::data::set_oblivion_game(true);

        let mut s = Settings::default();
        for (k, g) in [
            ("difficulty", "Gameplay"),
            ("general-subtitles", "Gameplay"),
            ("hardcore", "Gameplay"),
            ("UsePipBoy", "Gameplay"),
            ("vats-style", "Gameplay"),
            ("volume-master", "Sound"),
            ("volume-radio", "Sound"),
            ("tweak-no-xp-messages", "Tweaks"),
            ("resolution", "Display"),
        ] {
            s.add(Setting {
                key: k,
                group: g,
                label: k,
                note: "",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: None,
            });
        }
        let list = s.list().to_vec();
        let layout = resolve_layout(&list);
        let items = rail(&layout);
        assert!(!items.contains(&nvf_play::settings_view::RailItem::Tab(NVF_FEATURES_TAB)));
        assert!(!items.contains(&nvf_play::settings_view::RailItem::Tab(TWEAKS_TAB)));
        assert!(items.contains(&nvf_play::settings_view::RailItem::Tab("Gameplay")));
        assert!(items.contains(&nvf_play::settings_view::RailItem::Tab("Audio")));

        let vis = Visibility::default();
        assert!(project(&layout, &list, SettingsScope::Tab(NVF_FEATURES_TAB), &vis, &Found::default(), &Folding::default()).is_empty());
        assert!(project(&layout, &list, SettingsScope::Tab(TWEAKS_TAB), &vis, &Found::default(), &Folding::default()).is_empty());
        assert!(search(&layout, &list, "hardcore", |c| c.name()).is_empty());
        assert!(search(&layout, &list, "UsePipBoy", |c| c.name()).is_empty());
        assert!(search(&layout, &list, "vats-style", |c| c.name()).is_empty());
        assert!(search(&layout, &list, "volume-radio", |c| c.name()).is_empty());
        assert!(search(&layout, &list, "tweak-no-xp-messages", |c| c.name()).is_empty());
        assert!(search(&layout, &list, "bind:Vats", |c| c.name()).is_empty());
        assert!(!search(&layout, &list, "general-subtitles", |c| c.name()).is_empty());
        assert!(!search(&layout, &list, "volume-master", |c| c.name()).is_empty());
        assert!(!search(&layout, &list, "resolution", |c| c.name()).is_empty());
        assert!(!search(&layout, &list, "bind:Jump", |c| c.name()).is_empty());

        assert!(crate::oblivion_pause::owns_page(Page::Main));
        assert!(crate::oblivion_pause::owns_page(Page::Settings { selected: None }));
        assert!(!crate::oblivion_pause::owns_page(Page::Load { selected: 0 }));
    }

    #[test]
    fn remastered_hover_updates_selection_in_place_without_respawning_tree() {
        let prev = current_ui_layout();
        set_ui_layout(OblivionUiLayout::Remastered);
        let mut app = App::new();
        app.init_resource::<Paused>()
            .insert_resource(Page::Settings { selected: None })
            .init_resource::<OblivionOptionsState>()
            .init_resource::<OblivionBsaAssets>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, (draw_options, sync_remastered_selection_in_place).chain());

        app.world_mut().resource_mut::<Paused>().0 = true;
        {
            let mut st = app.world_mut().resource_mut::<OblivionOptionsState>();
            st.open = true;
            st.remastered_tab = RemasteredTab::Gameplay;
            st.selected = 0;
            st.bump();
        }
        app.update();

        let root_before = app
            .world_mut()
            .query_filtered::<Entity, With<OblivionOptionsRoot>>()
            .single(app.world())
            .expect("remastered options root spawned");
        let rev_before = app.world().resource::<OblivionOptionsState>().revision;

        // Simulate hover changing `selected` from row 0 (Difficulty) to row 2 (Dialogue Subtitles)
        // WITHOUT bumping `revision`.
        app.world_mut().resource_mut::<OblivionOptionsState>().selected = 2;
        app.update();

        let root_after = app
            .world_mut()
            .query_filtered::<Entity, With<OblivionOptionsRoot>>()
            .single(app.world())
            .expect("remastered options root preserved");
        assert_eq!(root_before, root_after, "hover must not despawn/respawn Options UI");
        assert_eq!(app.world().resource::<OblivionOptionsState>().revision, rev_before);

        let title = app
            .world_mut()
            .query::<(&RemasteredDetailText, &SerifLabel)>()
            .iter(app.world())
            .find(|(k, _)| matches!(k, RemasteredDetailText::Title))
            .map(|(_, l)| l.text.clone())
            .expect("detail title");
        assert_eq!(title, OptionId::DialogueSubtitles.label());

        set_ui_layout(prev);
    }
}


fn detail_panel() -> Node {
    Node {
        flex_grow: 1.0,
        flex_basis: Val::Px(0.0),
        min_width: Val::Px(0.0),
        height: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Center,
        padding: UiRect::axes(Val::Px(12.0), Val::Px(16.0)),
        row_gap: Val::Px(10.0),
        overflow: Overflow::clip(),
        ..default()
    }
}

fn detail_line() -> Node {
    Node {
        width: Val::Percent(100.0),
        min_width: Val::Px(0.0),
        flex_shrink: 0.0,
        justify_content: JustifyContent::Center,
        ..default()
    }
}

#[cfg(test)]
#[test]
fn remastered_help_wraps_inside_its_own_column() {
    let pane = detail_panel();
    assert_eq!(pane.flex_direction, FlexDirection::Column);
    assert_eq!(pane.flex_basis, Val::Px(0.0));
    assert_eq!(pane.min_width, Val::Px(0.0));
    assert_eq!(detail_line().width, Val::Percent(100.0));
    assert_eq!(detail_line().flex_shrink, 0.0);
}
