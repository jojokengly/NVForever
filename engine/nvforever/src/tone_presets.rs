//! Apply platform tone presets to the live renderer.
pub use nvf_platform::tone_presets::*;
use crate::fly::FlyCam;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::view::ColorGrading;
use nvf_play::bindings::{Bindings, Control, ControlInput};
use nvf_play::settings::{add_choice_list, ChoiceList, Setting};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

pub struct TonePresetsPlugin;

impl Plugin for TonePresetsPlugin {
    fn build(&self, app: &mut App) {
        let mut state = TonePresets::default();
        if let Some(home) = fnv_install::EngineHome::default_root() {
            let dir = presets_dir(&home);
            seed_test_preset(&dir);
            let loaded = read_dir_with_sources(&dir);
            for (path, why) in &loaded.bad {
                warn!("tonemapping presets: {} left out: {why}", path.display());
            }
            if !loaded.presets.is_empty() {
                info!("tonemapping presets: {} in {}", loaded.presets.len(), dir.display());
            }
            state.presets = loaded.presets;
            state.sources = loaded.sources;
        }
        app.insert_resource(state)
            .add_systems(
                Update,
                (
                    toggle_visual_preset.run_if(resource_exists::<Bindings>),
                    watch_active_preset,
                )
                    .before(crate::imagespace::update_grade)
                    .before(crate::sky::update_sky),
            )
            .add_systems(PostUpdate, apply_preset);
        add_choice_list(
            app,
            Setting {
                key: "tonemap-preset",
                group: "Graphics",
                label: "Tonemapping preset",
                note: "Visual look preset: tonemapping, grading, bloom, post, lighting and atmosphere. Default is the shipped look. Presets live in the Tonemapping folder.",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: None,
            },
            ChoiceList {
                names: |w| w.get_resource::<TonePresets>().map_or_else(|| TonePreset::builtins().into_iter().map(|p| p.name).collect(), TonePresets::names),
                chosen: |w| w.get_resource::<TonePresets>().map_or_else(|| DEFAULT_NAME.to_string(), |s| s.active_preset().name),
                pick: |w, name| w.get_resource_mut::<TonePresets>().is_some_and(|mut s| s.pick(name)),
                save: |w| w.get_resource::<TonePresets>().map_or_else(|| DEFAULT_NAME.to_string(), |s| s.active_preset().name),
                load: |w, text| {
                    let Some(mut s) = w.get_resource_mut::<TonePresets>() else { return false };
                    if !s.pick(text.trim()) {
                        info!("tonemapping presets: {} is not in the folder; Default", text.trim());
                        s.active = DEFAULT_NAME.into();
                        s.bypassed = false;
                    }
                    true
                },
                ask_keep: false,
            },
        );
    }
}

/// The smoke tests' preset (test aid `NVF_PLAY_TEST_TONE_PRESET=1` writes `"Smoke Dusk"`,
/// `=2` writes `"Smoke Stage 2"` with `[lighting]`/`[adaptation]`/`[atmosphere]`, `=3` writes
/// `"Smoke Stage 3"` with a `[lut]` and its `smoke-warm.cube`, `=4` writes `"Smoke Stage 4"`
/// with `[post] imagespace_tint` and `[split_tone]`, `=5` writes `"Smoke Stage 4 Periods"`
/// with per-period overrides and `point_lights`, only under an explicit `NVFOREVER_HOME`, as
/// the ground pack's aid: never into a player's home).
pub const TEST_PRESET_NAME: &str = "Smoke Dusk";

/// The `.cube` the `=3` test aid writes beside its preset.
const TEST_LUT_FILE: &str = "smoke-warm.cube";

fn seed_test_preset(dir: &Path) {
    let mode = std::env::var("NVF_PLAY_TEST_TONE_PRESET").ok();
    let mode = mode.as_deref().map(str::trim);
    if !matches!(mode, Some("1" | "2" | "3" | "4" | "5")) {
        return;
    }
    if !explicit_home(std::env::var_os("NVFOREVER_HOME")) {
        warn!("NVF_PLAY_TEST_TONE_PRESET: needs an explicit, non-empty NVFOREVER_HOME; nothing written");
        return;
    }
    if mode == Some("3") {
        // The same file each run (overwritten, never a new name), so the home does not grow.
        let cube = "\
# Smoke Stage 3 warm 2x2x2 LUT
TITLE \"Smoke Warm\"
LUT_3D_SIZE 2
0.02 0.01 0.00
1.00 0.02 0.00
0.02 0.98 0.00
1.00 0.98 0.02
0.00 0.02 0.92
1.00 0.04 0.92
0.02 0.98 0.92
1.00 0.99 0.94
";
        let cube_path = dir.join(TEST_LUT_FILE);
        if let Err(e) = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&cube_path, cube)) {
            warn!("NVF_PLAY_TEST_TONE_PRESET: {}: {e}", cube_path.display());
            return;
        }
    }
    let (preset, filename) = if mode == Some("5") {
        (
            TonePreset {
                name: "Smoke Stage 4 Periods".into(),
                exposure: 0.0,
                exposure_periods: ExposurePeriods {
                    day: Some(0.05),
                    sunset: Some(-0.1),
                    night: Some(-0.25),
                    interior: Some(0.2),
                },
                bloom: BloomPreset {
                    intensity: 1.0,
                    threshold: 0.0,
                    halation: 0.0,
                    day: BloomOverride::NONE,
                    sunset: BloomOverride { intensity: Some(1.2), threshold: None, halation: Some(0.15) },
                    night: BloomOverride { intensity: Some(1.5), threshold: Some(-0.08), halation: Some(0.25) },
                    interior: BloomOverride { intensity: Some(1.35), threshold: None, halation: Some(0.2) },
                },
                lighting: LightingPreset {
                    day: LightingSlot { sun: 1.1, sky: 1.0, ambient: 0.95, ao: 1.05, point_lights: 1.0 },
                    sunset: LightingSlot { sun: 1.2, sky: 1.05, ambient: 0.9, ao: 1.0, point_lights: 1.25 },
                    night: LightingSlot { sun: 0.85, sky: 0.75, ambient: 0.7, ao: 1.1, point_lights: 1.85 },
                    interior: LightingSlot { sun: 0.9, sky: 1.0, ambient: 0.8, ao: 1.1, point_lights: 1.75 },
                },
                adaptation: AdaptationPreset {
                    ev_bias: 0.0,
                    speed: 1.0,
                    day: AdaptationOverride::NONE,
                    sunset: AdaptationOverride { ev_bias: Some(-0.1), speed: None },
                    night: AdaptationOverride { ev_bias: Some(-0.3), speed: Some(1.25) },
                    interior: AdaptationOverride { ev_bias: Some(0.25), speed: Some(1.4) },
                },
                atmosphere: AtmospherePreset {
                    fog_density: 1.0,
                    haze: 1.0,
                    sky_saturation: 1.0,
                    shafts: 1.0,
                    day: AtmosphereOverride { fog_density: Some(0.95), haze: Some(1.15), sky_saturation: Some(1.05), shafts: Some(1.1) },
                    sunset: AtmosphereOverride { fog_density: Some(1.15), haze: Some(1.35), sky_saturation: Some(1.15), shafts: Some(1.4) },
                    night: AtmosphereOverride { fog_density: Some(1.25), haze: Some(0.8), sky_saturation: Some(0.9), shafts: Some(0.85) },
                    interior: AtmosphereOverride { fog_density: Some(0.7), haze: None, sky_saturation: None, shafts: None },
                },
                ..TonePreset::default_preset()
            },
            "smoke-stage4-s2.toml",
        )
    } else if mode == Some("4") {
        (
            TonePreset {
                name: "Smoke Stage 4".into(),
                curve: PresetCurve::AgX,
                post: PostPreset { imagespace_tint: 0.2, ..PostPreset::default() },
                split_tone: SplitTonePreset { shadows: [0.15, 0.38, 0.85], shadows_strength: 0.45, highlights: [1.0, 0.80, 0.45], highlights_strength: 0.35, balance: 0.0 },
                ..TonePreset::default_preset()
            },
            "smoke-stage4.toml",
        )
    } else if mode == Some("3") {
        (
            TonePreset {
                name: "Smoke Stage 3".into(),
                curve: PresetCurve::AgX,
                exposure: 0.15,
                bloom: BloomPreset { intensity: 1.1, threshold: 0.0, halation: 0.15, ..BloomPreset::default() },
                lut: LutPreset { file: Some(TEST_LUT_FILE.into()), strength: 0.75 },
                ..TonePreset::default_preset()
            },
            "smoke-stage3.toml",
        )
    } else if mode == Some("2") {
        (
            TonePreset {
                name: "Smoke Stage 2".into(),
                curve: PresetCurve::AgX,
                bloom: BloomPreset { intensity: 1.15, threshold: 0.0, halation: 0.2, ..BloomPreset::default() },
                post: PostPreset { sharpening: 0.9, warmth: 0.08, vignette: 0.1, film_grain: 0.02, imagespace_tint: 1.0 },
                lighting: LightingPreset {
                    day: LightingSlot { sun: 1.15, sky: 1.1, ambient: 0.95, ao: 1.1, point_lights: 1.0 },
                    sunset: LightingSlot { sun: 1.25, sky: 1.05, ambient: 0.9, ao: 1.0, point_lights: 1.0 },
                    night: LightingSlot { sun: 0.85, sky: 0.75, ambient: 0.7, ao: 1.15, point_lights: 1.0 },
                    interior: LightingSlot { sun: 0.9, sky: 1.0, ambient: 0.85, ao: 1.1, point_lights: 1.0 },
                },
                adaptation: AdaptationPreset { ev_bias: -0.15, speed: 1.25, ..AdaptationPreset::default() },
                atmosphere: AtmospherePreset { fog_density: 1.1, haze: 1.25, sky_saturation: 1.1, shafts: 1.2, ..AtmospherePreset::default() },
                ..TonePreset::default_preset()
            },
            "smoke-stage2.toml",
        )
    } else {
        (
            TonePreset { name: TEST_PRESET_NAME.into(), exposure: 0.5, contrast: 1.1, highlights: 0.3, ..TonePreset::default_preset() },
            "smoke-dusk.toml",
        )
    };
    let path = dir.join(filename);
    match std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, preset.to_toml())) {
        Ok(()) => info!("NVF_PLAY_TEST_TONE_PRESET: wrote {}", path.display()),
        Err(e) => warn!("NVF_PLAY_TEST_TONE_PRESET: {}: {e}", path.display()),
    }
}

/// Whether `NVFOREVER_HOME`'s value names a home of the run's own: set and not empty.
/// `fnv_install` takes an empty value for unset, the player's default home [design, #5135;
/// as nvf_assets `ground_pack_home`].
fn explicit_home(value: Option<std::ffi::OsString>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// Gates checked by [`toggle_visual_preset`] before firing an A/B toggle.
#[derive(SystemParam)]
struct ToggleGates<'w> {
    play_state: Option<Res<'w, State<nvf_play::PlayState>>>,
    console: Option<Res<'w, nvf_play::console::Console>>,
    paused: Option<Res<'w, nvf_play::pause::Paused>>,
    menu: Option<Res<'w, nvf_play::menu::ActiveMenu>>,
    loading: Option<Res<'w, nvf_play::loading::Loading>>,
    egui_input: Option<Res<'w, bevy_egui::input::EguiWantsInput>>,
    editor: Option<Res<'w, crate::preset_editor::PresetEditor>>,
}

/// Handle the optional rebindable **Toggle Visual Preset** binding (A/B comparison against
/// Default). Unbound by default; reads keyboard, mouse, and controller bindings through
/// [`ControlInput`] during active play (`PlayState::Playing`) or inside Photo Mode
/// (`photo.on`, including solo Photo Mode's `PlayState::Menu` and while the Visual Preset
/// Editor is open over Photo Mode, unless typing into a text field) [design].
fn toggle_visual_preset(
    input: ControlInput,
    gates: ToggleGates,
    photo: Option<ResMut<nvf_play_photo::photo_mode::PhotoMode>>,
    mut state: ResMut<TonePresets>,
    mut messages: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
) {
    let photo_on = photo.as_deref().is_some_and(|p| p.on);
    let state_ok = gates.play_state.as_deref().is_none_or(|s| {
        *s.get() == nvf_play::PlayState::Playing || (photo_on && *s.get() == nvf_play::PlayState::Menu)
    });
    if !state_ok {
        return;
    }
    if gates.console.as_deref().is_some_and(|c| c.open)
        || gates.paused.as_deref().is_some_and(|p| p.0)
        || gates.menu.as_deref().is_some_and(|m| m.0.is_some())
        || gates.loading.as_deref().is_some_and(|l| l.active())
        || gates.egui_input.as_deref().is_some_and(|e| e.wants_keyboard_input())
        || gates.editor.as_deref().is_some_and(|e| e.open && e.modal == crate::preset_editor::Modal::Name)
        || photo.as_deref().is_some_and(|p| p.on && (p.choosing_folder() || p.is_capturing()))
    {
        return;
    }
    // If egui owns the pointer (hovering or clicking the preset editor panel), ignore a
    // mouse-button trigger for ToggleVisualPreset while still allowing keyboard/controller.
    if gates.egui_input.as_deref().is_some_and(bevy_egui::input::EguiWantsInput::wants_any_pointer_input) {
        let b = input.bindings.get(Control::ToggleVisualPreset);
        if b.mouse.is_some_and(|m| input.mouse.just_pressed(m)) && !b.key.is_some_and(|k| input.keys.just_pressed(k)) {
            return;
        }
    }
    if !input.just_pressed(Control::ToggleVisualPreset) {
        return;
    }
    // Check via immutable ref first so pressing the key on Default never triggers change detection.
    if !state.as_ref().can_toggle_bypass() {
        return;
    }
    let Some((name, bypassed)) = state.toggle_bypass() else { return };
    let text = if bypassed {
        info!("tonemapping presets: {name} bypassed (showing Default)");
        format!("Visual preset bypassed (Default; was {name})")
    } else {
        info!("tonemapping presets: {name} restored");
        format!("Visual preset: {name}")
    };
    if photo_on {
        // CornerMessages are held while Photo Mode is open (pushing there would queue
        // hidden toasts that replay on exit). Show Photo Mode's own notice only when its
        // panel is visible and the preset editor is closed, keeping hidden-HUD before/after
        // screenshots completely clean [design].
        let show_notice = !gates.editor.as_deref().is_some_and(|e| e.open)
            && photo.as_deref().is_some_and(|p| !p.panel_hidden && !p.is_capturing());
        if let Some(mut photo) = photo.filter(|_| show_notice) {
            photo.notice = Some((text, 2.5));
        }
    } else if let Some(m) = messages.as_mut() {
        m.push(nvf_play::script_events::Note { text, seconds: Some(2.5), ..Default::default() });
    }
}

/// Poll the active user preset file every [`HOT_RELOAD_POLL_SECS`] seconds for live authoring
/// edits. Performs zero filesystem work when Default or a built-in preset is active, and
/// only marks [`TonePresets`] changed when a file actually reloads.
fn watch_active_preset(
    time: Res<Time<Real>>,
    mut elapsed: Local<f32>,
    mut state: ResMut<TonePresets>,
    mut messages: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
) {
    let cur = state.as_ref();
    if cur.bypassed || cur.draft.is_some() || cur.sources.is_empty() || TonePreset::is_builtin_name(&cur.active) {
        *elapsed = 0.0;
        return;
    }
    *elapsed += time.delta_secs();
    if *elapsed < HOT_RELOAD_POLL_SECS {
        return;
    }
    *elapsed = 0.0;
    // Bypass change detection while polling so unchanged or failed checks never trigger
    // `apply_preset` or `sync_post_effects_preset`; call `set_changed()` only on reload.
    match state.bypass_change_detection().reload_active_from_disk() {
        ReloadOutcome::Unchanged => {}
        ReloadOutcome::Reloaded { name, path } => {
            state.set_changed();
            info!("tonemapping presets: reloaded {name} from {}", path.display());
            if let Some(m) = messages.as_mut() {
                m.push(nvf_play::script_events::Note {
                    text: format!("Visual preset reloaded: {name}"),
                    seconds: Some(2.5),
                    ..Default::default()
                });
            }
        }
        ReloadOutcome::Failed { path, error } => {
            warn!("tonemapping presets: reload of {} failed (keeping previous): {error}", path.display());
        }
    }
}

/// Lay the effective preset's grading and (when linear-light tonemapping is active) curve on
/// the world camera when the preset, creator studio state, camera, or per-period exposure
/// changes; preset selection/reload is logged once a change.
pub(crate) fn apply_preset(
    state: Res<TonePresets>,
    creator: Option<Res<nvf_play::creator::CreatorMenu>>,
    sky: Option<Res<crate::sky::SkyState>>,
    mut was_studio: Local<bool>,
    mut last_exposure: Local<Option<f32>>,
    mut cams: Query<(Ref<FlyCam>, &mut ColorGrading, Option<&mut Tonemapping>)>,
) {
    let in_studio = creator.as_deref().is_some_and(nvf_play::creator::CreatorMenu::in_studio);
    let studio_changed = in_studio != *was_studio && state.can_toggle_bypass() && !state.bypassed;
    *was_studio = in_studio;
    let state_changed = state.is_changed() || studio_changed;
    let (interior, sun_elev) = sky.as_deref().map_or((false, 0.0), |s| (s.interior.is_some(), s.sun_elevation()));
    let preset = state.effective_for_scene_ref(in_studio);
    let want_exposure = preset.resolve_exposure(interior, sun_elev);
    let exposure_changed = !preset.exposure_periods.is_empty()
        && last_exposure.is_none_or(|prev| (prev - want_exposure).abs() > 1e-4 || (prev == 0.0) != (want_exposure == 0.0));
    let mut linear_tonemap = None;
    let mut shown = false;
    let mut updated_exposure = false;
    for (cam, mut grading, tonemapping) in &mut cams {
        if !state_changed && !cam.is_added() {
            if exposure_changed && grading.global.exposure != want_exposure {
                grading.global.exposure = want_exposure;
            }
            if exposure_changed {
                updated_exposure = true;
            }
            continue;
        }
        let linear = *linear_tonemap.get_or_insert_with(crate::lights::linear_tonemap_active);
        let (want_grading, want_tm) = camera_look_at(&state, in_studio, linear, interior, sun_elev);
        if *grading != want_grading {
            *grading = want_grading;
        }
        if let Some(mut tm) = tonemapping {
            if *tm != want_tm {
                *tm = want_tm;
            }
        }
        updated_exposure = true;
        // Not each change of the editor's draft (a dragged slider changes it every frame);
        // the editor logs its own lines.
        if !shown && state.draft.is_none() {
            info!("tonemapping presets: {}", preset.log_summary(linear));
        }
        shown = true;
    }
    if updated_exposure {
        *last_exposure = Some(want_exposure);
    }
}

/// What [`apply_preset`] lays on the world camera: the effective preset's grading and its
/// tonemapper (`linear`: [`crate::lights::linear_tonemap_active`], passed in so both sides
/// can be tested without a GPU or global state).
#[cfg_attr(not(test), allow(dead_code))]
fn camera_look(state: &TonePresets, in_studio: bool, linear: bool) -> (ColorGrading, Tonemapping) {
    let preset = state.effective_for_scene_ref(in_studio);
    (preset.grading(), preset.effective_tonemapping(linear))
}

fn camera_look_at(state: &TonePresets, in_studio: bool, linear: bool, interior: bool, sun_elevation_deg: f32) -> (ColorGrading, Tonemapping) {
    let preset = state.effective_for_scene_ref(in_studio);
    (preset.grading_at(interior, sun_elevation_deg), preset.effective_tonemapping(linear))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #5135: the test preset is written only under a non-empty `NVFOREVER_HOME`; an empty one
    /// is the player's home.
    #[test]
    fn the_test_preset_wants_a_non_empty_home() {
        assert!(!explicit_home(None) && !explicit_home(Some("".into())));
        assert!(explicit_home(Some("smoke-home".into())));
    }

    #[test]
    fn default_is_bevys_default_grading_curve_bloom_and_post() {
        let d = TonePreset::default_preset();
        assert_eq!(d.grading(), ColorGrading::default());
        assert_eq!(d.curve, PresetCurve::Default);
        assert_eq!(d.effective_tonemapping(true), Tonemapping::TonyMcMapface);
        assert_eq!(d.effective_tonemapping(false), Tonemapping::TonyMcMapface);
        assert!(d.bloom.is_default());
        assert!(d.post.is_default());
        assert!(d.split_tone.is_default());
        assert_eq!(TonePresets::default().active, DEFAULT_NAME);
        assert!(!TonePresets::default().bypassed);
    }

    #[test]
    fn curve_override_is_guarded_in_display_value_mode() {
        assert_eq!(PresetCurve::AgX.effective_bevy(true), Tonemapping::AgX);
        assert_eq!(PresetCurve::BlenderFilmic.effective_bevy(true), Tonemapping::BlenderFilmic);
        assert_eq!(PresetCurve::TonyMcMapface.effective_bevy(true), Tonemapping::TonyMcMapface);
        assert!(!PresetCurve::AgX.held_by_display_mode(true));

        // Display-value mode (SDR GAME_CLIP or HDR GAME_HDR): keep TonyMcMapface slot so
        // display-encoded scenes are never double-curved and >1.0 HDR headroom stays intact.
        assert_eq!(PresetCurve::AgX.effective_bevy(false), Tonemapping::TonyMcMapface);
        assert_eq!(PresetCurve::BlenderFilmic.effective_bevy(false), Tonemapping::TonyMcMapface);
        assert_eq!(PresetCurve::TonyMcMapface.effective_bevy(false), Tonemapping::TonyMcMapface);
        assert!(PresetCurve::AgX.held_by_display_mode(false));
        assert!(!PresetCurve::Default.held_by_display_mode(false));
    }

    #[test]
    fn a_preset_sets_exposure_contrast_and_highlight_gain() {
        let p = TonePreset { name: "Dusk".into(), exposure: 0.5, contrast: 1.2, highlights: 0.4, ..TonePreset::default_preset() };
        let g = p.grading();
        assert_eq!(g.global.exposure, 0.5);
        assert_eq!((g.shadows.contrast, g.midtones.contrast, g.highlights.contrast), (1.2, 1.2, 1.2));
        assert!((g.highlights.gain - 0.8).abs() < 1e-6);
        assert_eq!((g.shadows.gain, g.midtones.gain), (1.0, 1.0));
        assert_eq!(p.log_summary(false), "Dusk (exposure +0.50 EV, contrast 1.20, highlights 0.40)");
    }

    #[test]
    fn extended_grading_bloom_and_post_round_trip_and_clamp() {
        // A file as 0.9.0 wrote it: three flat keys, nothing else.
        let released = TonePreset::from_toml(
            "# NVForever tonemapping preset (docs/design/tonemapping-presets.md)\nformat = 1\nname = \"Legacy Dusk\"\nexposure = 0.5\ncontrast = 1.1\nhighlights = 0.3\n",
            "legacy",
        )
        .unwrap();
        assert_eq!(
            released,
            TonePreset { name: "Legacy Dusk".into(), exposure: 0.5, contrast: 1.1, highlights: 0.3, ..TonePreset::default_preset() }
        );

        let rich = TonePreset {
            name: "Custom \"Desert\"".into(),
            author: Some("Courier".into()),
            description: Some("Warm sunset look with gentle halation.".into()),
            curve: PresetCurve::BlenderFilmic,
            exposure: -0.2,
            exposure_periods: ExposurePeriods::default(),
            contrast: 1.08,
            highlights: 0.15,
            temperature: 0.06,
            tint: 0.01,
            post_saturation: 1.05,
            shadows: SectionGrading { saturation: 0.95, gamma: 0.97, gain: 1.02, lift: 0.005 },
            midtones: SectionGrading::default(),
            highlights_grade: SectionGrading { saturation: 0.9, gamma: 1.05, gain: 0.95, lift: 0.0 },
            bloom: BloomPreset { intensity: 1.35, threshold: -0.1, halation: 0.25, ..BloomPreset::default() },
            post: PostPreset { sharpening: 0.8, warmth: 0.15, vignette: 0.12, film_grain: 0.04, imagespace_tint: 0.5 },
            split_tone: SplitTonePreset { shadows: [0.15, 0.35, 0.75], shadows_strength: 0.3, highlights: [1.0, 0.82, 0.55], highlights_strength: 0.25, balance: -0.15 },
            lighting: LightingPreset {
                day: LightingSlot { sun: 1.15, sky: 1.05, ambient: 0.95, ao: 1.1, point_lights: 1.0 },
                sunset: LightingSlot { sun: 1.25, sky: 1.1, ambient: 0.9, ao: 1.0, point_lights: 1.15 },
                night: LightingSlot { sun: 0.8, sky: 0.7, ambient: 0.65, ao: 1.2, point_lights: 1.6 },
                interior: LightingSlot { sun: 0.9, sky: 1.0, ambient: 0.8, ao: 1.15, point_lights: 1.4 },
            },
            adaptation: AdaptationPreset { ev_bias: -0.25, speed: 1.5, ..AdaptationPreset::default() },
            atmosphere: AtmospherePreset { fog_density: 1.2, haze: 1.4, sky_saturation: 1.1, shafts: 1.3, ..AtmospherePreset::default() },
            lut: LutPreset::default(),
        };
        assert_eq!(TonePreset::from_toml(&rich.to_toml(), "x").unwrap(), rich);
        // 0.9.0's reader takes exposure, contrast and highlights from the top level only: the
        // written file keeps them there and the newer keys in their tables.
        let written: toml::Table = rich.to_toml().parse().unwrap();
        let top = |key: &str| written.get(key).and_then(toml::Value::as_float).map(|f| f as f32);
        assert_eq!((top("exposure"), top("contrast"), top("highlights")), (Some(-0.2), Some(1.08), Some(0.15)));
        let tone = written.get("tonemapping").and_then(toml::Value::as_table).unwrap();
        assert!(tone.contains_key("curve") && tone.contains_key("temperature"));
        assert!(!tone.contains_key("exposure") && !tone.contains_key("contrast") && !tone.contains_key("highlights"));
        assert!(unknown_keys(&written).is_empty());
        // The [tonemapping] place is read too, and a file with nothing for it writes no table.
        let sectioned = TonePreset::from_toml("format = 1\n[tonemapping]\nexposure = 0.4\ncontrast = 0.9\nhighlights = 0.2\n", "S").unwrap();
        assert_eq!((sectioned.exposure, sectioned.contrast, sectioned.highlights), (0.4, 0.9, 0.2));
        assert!(!sectioned.to_toml().contains("[tonemapping]"));
        assert_eq!(TonePreset::from_toml(&sectioned.to_toml(), "S").unwrap(), sectioned);

        let wild = TonePreset::from_toml(
            "format = 1\n[tonemapping]\ncurve = \"AGX\"\nexposure = 9\ncontrast = 0\nhighlights = -1\ntemperature = 3\ntint = -3\npost_saturation = 9\n[grade.shadows]\nsaturation = -1\ngamma = 9\ngain = 0\nlift = 5\n[bloom]\nintensity = 9\nthreshold = -9\nhalation = 5\n[post]\nsharpening = 9\nwarmth = -5\nvignette = 5\nfilm_grain = -1\n",
            "Wild",
        )
        .unwrap();
        assert_eq!(
            (wild.name.as_str(), wild.curve, wild.exposure, wild.contrast, wild.highlights, wild.temperature, wild.tint, wild.post_saturation),
            ("Wild", PresetCurve::AgX, 3.0, 0.5, 0.0, 0.5, -0.5, 2.0)
        );
        assert_eq!((wild.shadows.saturation, wild.shadows.gamma, wild.shadows.gain, wild.shadows.lift), (0.0, 2.0, 0.25, 0.25));
        assert_eq!(wild.bloom, BloomPreset { intensity: 3.0, threshold: -0.5, halation: 0.7, ..BloomPreset::default() });
        assert_eq!(wild.post, PostPreset { sharpening: 2.0, warmth: -1.0, vignette: 1.0, film_grain: 0.0, imagespace_tint: 1.0 });
    }

    #[test]
    fn broken_or_foreign_files_are_refused_with_a_reason() {
        assert!(TonePreset::from_toml("exposure = 1\n", "a").unwrap_err().contains("format"));
        assert!(TonePreset::from_toml("format = 2\n", "a").unwrap_err().contains("format 2"));
        assert!(TonePreset::from_toml("format = 1\nexposure = \"bright\"\n", "a").unwrap_err().contains("exposure"));
        assert!(TonePreset::from_toml("format = 1\nname = \"default\"\n", "a").unwrap_err().contains("built-in"));
        assert!(TonePreset::from_toml("format = 1\nname = \"AgX Neutral\"\n", "a").unwrap_err().contains("built-in"));
        assert!(TonePreset::from_toml("format = 1\nname = \"mojave filmic\"\n", "a").unwrap_err().contains("built-in"));
        assert!(TonePreset::from_toml("format = 1\nname = \"Mojave Clarity\"\n", "a").unwrap_err().contains("built-in"));
        assert!(TonePreset::from_toml("format = 1\nname = \"desert noir\"\n", "a").unwrap_err().contains("built-in"));
        // A file named like a built-in added after 0.9.0: the line says the built-in is used.
        let why = TonePreset::from_toml("format = 1\n", "agx neutral").unwrap_err();
        assert!(why.contains("now a built-in") && why.contains("the built-in AgX Neutral is used"), "{why}");
        assert!(TonePreset::from_toml("format = 1\n", "   ").unwrap_err().contains("empty"));
        assert!(TonePreset::from_toml("format = 1\nauthor = 42\n", "a").unwrap_err().contains("author"));
        assert!(TonePreset::from_toml("format = 1\ndescription = 42\n", "a").unwrap_err().contains("description"));
        assert!(TonePreset::from_toml("format = 1\ncurve = \"aces\"\n", "a").unwrap_err().contains("curve"));
        assert!(TonePreset::from_toml("format = 1\ntonemapping = 1\n", "a").unwrap_err().contains("tonemapping"));
        assert!(TonePreset::from_toml("format = 1\nbloom = 1\n", "a").unwrap_err().contains("bloom"));
        assert!(TonePreset::from_toml("format = 1\npost = 1\n", "a").unwrap_err().contains("post"));
        assert!(TonePreset::from_toml("format = 1\n[bloom]\nintensity = \"high\"\n", "a").unwrap_err().contains("bloom.intensity"));
        assert!(TonePreset::from_toml("format = 1\n[post]\nvignette = \"soft\"\n", "a").unwrap_err().contains("post.vignette"));
        assert!(TonePreset::from_toml("format = [", "a").is_err());
    }

    #[test]
    fn the_folder_lists_good_files_by_name_and_names_the_bad_ones() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.toml"), "format = 1\nname = \"bright\"\nexposure = 1\n").unwrap();
        std::fs::write(dir.join("a.toml"), "format = 1\nname = \"Amber\"\n").unwrap();
        std::fs::write(dir.join("c.toml"), "format = 1\nname = \"BRIGHT\"\n").unwrap();
        std::fs::write(dir.join("d.toml"), "not toml [").unwrap();
        std::fs::write(dir.join("e.txt"), "format = 1\n").unwrap();
        let (found, bad) = read_dir(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Amber", "bright"]);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad.iter().any(|(p, why)| p.ends_with("c.toml") && why.contains("taken")));
    }

    #[test]
    fn picking_and_bypass_toggle_behave_cleanly() {
        let mut s = TonePresets {
            presets: vec![TonePreset { name: "Dusk".into(), exposure: 1.0, ..TonePreset::default_preset() }],
            ..Default::default()
        };
        assert_eq!(s.names(), [DEFAULT_NAME, AGX_NEUTRAL_NAME, MOJAVE_FILMIC_NAME, MOJAVE_CLARITY_NAME, DESERT_NOIR_NAME, "Dusk"]);
        assert_eq!(s.toggle_bypass(), None, "Default has nothing to bypass");
        assert!(s.pick("mojave filmic"));
        assert_eq!(s.active, MOJAVE_FILMIC_NAME);
        assert_eq!(s.effective_preset().name, MOJAVE_FILMIC_NAME);

        // Toggle bypass on: effective becomes Default, active stays Mojave Filmic.
        assert_eq!(s.toggle_bypass(), Some((MOJAVE_FILMIC_NAME, true)));
        assert_eq!(s.active_preset().name, MOJAVE_FILMIC_NAME);
        assert_eq!(s.effective_preset(), TonePreset::default_preset());

        // Toggle bypass off: Mojave Filmic returns.
        assert_eq!(s.toggle_bypass(), Some((MOJAVE_FILMIC_NAME, false)));
        assert_eq!(s.effective_preset().name, MOJAVE_FILMIC_NAME);

        // Picking another preset clears bypass.
        assert_eq!(s.toggle_bypass(), Some((MOJAVE_FILMIC_NAME, true)));
        assert!(s.pick("dusk"));
        assert!(!s.bypassed);
        assert_eq!(s.effective_preset().name, "Dusk");

        assert!(!s.pick("Noon"));
        assert_eq!(s.active, "Dusk");
        s.active = "Gone".into();
        assert_eq!(s.active_preset(), TonePreset::default_preset());
    }

    #[test]
    fn sectional_color_grading_blends_shadows_into_midtones() {
        // Guards the vendored Bevy tonemapping.wesl fix: the shadow-to-midtone transition must
        // crossfade into `levels.x` (shadows), not `levels.z` (highlights), or any preset with
        // distinct shadow/highlight grading shows a hard contour band at level = midtone_range.x - 0.1.
        let src = include_str!("../../vendor/bevy_core_pipeline/src/tonemapping.wesl");
        let start = src.find("fn sectional_color_grading").expect("sectional_color_grading present");
        let body = &src[start..start + 1200];
        assert!(
            body.contains("levels.x = 1.0 - levels.y;"),
            "shadow-midtone blend must assign levels.x (shadows), not levels.z (highlights)"
        );
        assert!(!body.contains("levels.z = 1.0 - levels.y;"));
    }

    #[test]
    fn live_reload_updates_on_save_and_keeps_previous_on_syntax_error() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("live.toml");
        std::fs::write(&file, "format = 1\nname = \"Live Look\"\n[tonemapping]\nexposure = 0.2\n").unwrap();
        let loaded = read_dir_with_sources(&dir);
        assert!(loaded.bad.is_empty());
        let mut state = TonePresets { presets: loaded.presets, sources: loaded.sources, ..Default::default() };
        assert!(state.pick("Live Look"));
        assert_eq!(state.reload_active_from_disk(), ReloadOutcome::Unchanged);

        // Edit with different length so file_stamp changes immediately even on coarse FS timestamps.
        std::fs::write(
            &file,
            "format = 1\nname = \"Live Look\"\n[tonemapping]\nexposure = 0.75\n[post]\nvignette = 0.2\n",
        )
        .unwrap();
        match state.reload_active_from_disk() {
            ReloadOutcome::Reloaded { name, .. } => assert_eq!(name, "Live Look"),
            other => panic!("expected Reloaded, got {other:?}"),
        }
        assert_eq!(state.effective_preset().exposure, 0.75);
        assert_eq!(state.effective_preset().post.vignette, 0.2);

        // Case-only rename keeps active casing in sync.
        std::fs::write(&file, "format = 1\nname = \"live look\"\n[tonemapping]\nexposure = 0.5\n").unwrap();
        match state.reload_active_from_disk() {
            ReloadOutcome::Reloaded { name, .. } => assert_eq!(name, "live look"),
            other => panic!("expected Reloaded, got {other:?}"),
        }
        assert_eq!(state.active, "live look");

        // Mid-edit broken syntax: returns Failed once and preserves the last working preset.
        std::fs::write(&file, "format = [broken").unwrap();
        assert!(matches!(state.reload_active_from_disk(), ReloadOutcome::Failed { .. }));
        assert_eq!(state.effective_preset().exposure, 0.5, "previous working preset preserved");
        assert_eq!(state.reload_active_from_disk(), ReloadOutcome::Unchanged, "same broken stamp does not spam");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A save that cannot be read (the file held by an editor or a virus scanner) is not
    /// lost: the stamp stays, the next poll reads it again, and the failure is told once.
    #[test]
    fn live_reload_retries_a_save_it_could_not_read() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-reload-io-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("held.toml");
        std::fs::write(&file, "format = 1\nname = \"Held\"\nexposure = 0.2\n").unwrap();
        let loaded = read_dir_with_sources(&dir);
        let mut state = TonePresets { presets: loaded.presets, sources: loaded.sources, ..Default::default() };
        assert!(state.pick("Held"));

        std::fs::write(&file, "format = 1\nname = \"Held\"\nexposure = 0.75\n# longer\n").unwrap();
        let held = |_: &Path| -> std::io::Result<String> { Err(std::io::Error::other("sharing violation")) };
        match state.reload_active_with(held) {
            ReloadOutcome::Failed { error, .. } => assert!(error.contains("trying again"), "{error}"),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(state.reload_active_with(held), ReloadOutcome::Unchanged, "told once, not every poll");
        assert_eq!(state.effective_preset().exposure, 0.2, "previous look stays while the file is held");

        // The file is free again, unchanged since: the save is applied now.
        assert!(matches!(state.reload_active_from_disk(), ReloadOutcome::Reloaded { .. }));
        assert_eq!(state.effective_preset().exposure, 0.75);
        assert_eq!(state.reload_active_from_disk(), ReloadOutcome::Unchanged);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_keys_and_tables_are_named_once_per_file() {
        let known = "format = 1\nname = \"A\"\nauthor = \"x\"\ndescription = \"y\"\nexposure = 0.1\ncurve = \"agx\"\n[tonemapping]\ntint = 0.1\n[grade.shadows]\nlift = 0.01\n[grade.midtones]\ngain = 1.1\n[grade.highlights]\ngamma = 1.1\n[bloom]\nhalation = 0.1\n[post]\nvignette = 0.1\n";
        assert_eq!(TonePreset::from_toml_checked(known, "a").unwrap().1, Vec::<String>::new());

        let typos = "format = 1\nexpsoure = 0.3\n[grade.shadow]\nlift = 0.01\n[Bloom]\nintensity = 2\n[bloom]\nintesity = 2\n[tonemapping]\nwarmth = 0.1\n";
        let (preset, mut unknown) = TonePreset::from_toml_checked(typos, "typos").unwrap();
        unknown.sort();
        assert_eq!(unknown, ["Bloom", "bloom.intesity", "expsoure", "grade.shadow", "tonemapping.warmth"]);
        assert_eq!(preset.bloom, BloomPreset::default(), "the file still loads; the typos do nothing");

        // A newer build's sections cost one name each, not their contents.
        let newer = "format = 1\n[lighting.exterior.day]\nsun = 1.2\n[lighting.interior]\nambient = 0.9\n[lut]\nfile = \"a.cube\"\n";
        assert_eq!(TonePreset::from_toml_checked(newer, "n").unwrap().1, Vec::<String>::new());
        let typo = "format = 1\n[lighting.exterior.dusk]\nsun = 1.2\n[atmosphere]\nfog = 2.0\n[adaptation]\nspeed = 2.0\n[lut]\nstrenght = 0.5\n";
        assert_eq!(TonePreset::from_toml_checked(typo, "t").unwrap().1, ["atmosphere.fog", "lighting.exterior.dusk", "lut.strenght"]);
    }

    /// The world camera's grading and tonemapper, both sides of linear-light tonemapping:
    /// the curve override swaps `Tonemapping` only under it.
    #[test]
    fn camera_look_swaps_the_curve_only_under_linear_tonemapping() {
        let mut s = TonePresets::default();
        assert_eq!(camera_look(&s, false, true), (ColorGrading::default(), Tonemapping::TonyMcMapface));
        assert_eq!(camera_look(&s, false, false), (ColorGrading::default(), Tonemapping::TonyMcMapface));

        assert!(s.pick(MOJAVE_FILMIC_NAME));
        let mojave = TonePreset::mojave_filmic_preset().grading();
        assert_eq!(camera_look(&s, false, true), (mojave.clone(), Tonemapping::AgX));
        assert_eq!(camera_look(&s, false, false), (mojave, Tonemapping::TonyMcMapface), "display-value mode keeps its slot");
        assert_eq!(camera_look(&s, true, true), (ColorGrading::default(), Tonemapping::TonyMcMapface), "creator studio");

        s.presets.push(TonePreset { name: "Film".into(), curve: PresetCurve::BlenderFilmic, ..TonePreset::default_preset() });
        assert!(s.pick("film"));
        assert_eq!(camera_look(&s, false, true).1, Tonemapping::BlenderFilmic);
        assert!(s.toggle_bypass().is_some());
        assert_eq!(camera_look(&s, false, true), (ColorGrading::default(), Tonemapping::TonyMcMapface), "bypassed");
    }

    /// The per-frame lookup borrows: the built-ins are built once, a file preset is not cloned.
    #[test]
    fn the_per_frame_lookup_borrows() {
        let mut s = TonePresets {
            presets: vec![TonePreset { name: "Dusk".into(), exposure: 1.0, ..TonePreset::default_preset() }],
            ..Default::default()
        };
        assert!(std::ptr::eq(s.effective_for_scene_ref(false), TonePresets::default().effective_for_scene_ref(true)));
        assert!(s.pick("dusk"));
        assert!(std::ptr::eq(s.effective_for_scene_ref(false), &s.presets[0]));
        assert_eq!(s.effective_for_scene(false), s.presets[0]);
        assert!(s.pick(AGX_NEUTRAL_NAME));
        assert_eq!(*s.effective_for_scene_ref(false), TonePreset::agx_neutral_preset());
        assert_eq!(s.find_ref("AGX NEUTRAL").map(|p| p.name.as_str()), Some(AGX_NEUTRAL_NAME));
        assert_eq!(s.find("dusk").as_ref(), Some(&s.presets[0]));
        assert_eq!(s.find("nothing"), None);
    }

    #[test]
    fn watch_active_preset_only_marks_changed_on_actual_reload() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("smoke-dusk.toml");
        let seed = TonePreset { name: TEST_PRESET_NAME.into(), exposure: 0.5, contrast: 1.1, highlights: 0.3, ..TonePreset::default_preset() };
        std::fs::write(&file, seed.to_toml()).unwrap();
        let loaded = read_dir_with_sources(&dir);
        assert!(loaded.bad.is_empty(), "{:?}", loaded.bad);
        let mut state = TonePresets { presets: loaded.presets, sources: loaded.sources, ..Default::default() };
        assert!(state.pick(TEST_PRESET_NAME));

        #[derive(Resource, Default)]
        struct ChangeCount(u32);
        let mut app = App::new();
        app.insert_resource(Time::<Real>::default());
        app.insert_resource(state);
        app.insert_resource(ChangeCount::default());
        app.add_systems(
            Update,
            (
                watch_active_preset,
                |s: Res<TonePresets>, mut c: ResMut<ChangeCount>| {
                    if s.is_changed() {
                        c.0 += 1;
                    }
                },
            )
                .chain(),
        );
        // Frame 1: initial insert marks changed once.
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 1);

        // Advance time past HOT_RELOAD_POLL_SECS with unchanged file: must NOT mark changed.
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 1, "unchanged poll must not trigger change detection");

        // Write a broken file and advance time: must NOT mark changed.
        std::fs::write(&file, "format = [broken").unwrap();
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 1, "failed poll must not trigger change detection");

        // Write a valid update and advance time: MUST mark changed once.
        std::fs::write(&file, "format = 1\nname = \"Smoke Dusk\"\n[tonemapping]\nexposure = 0.9\n").unwrap();
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert_eq!(app.world().resource::<ChangeCount>().0, 2, "successful reload marks changed once");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_for_scene_bypasses_in_creator_studio() {
        let mut s = TonePresets::default();
        assert!(s.pick(MOJAVE_FILMIC_NAME));
        assert_eq!(s.effective_for_scene(false).name, MOJAVE_FILMIC_NAME);
        assert_eq!(s.effective_for_scene(true), TonePreset::default_preset());

        // Zero-allocation `effective_values` must stay bit-identical with `effective_for_scene`
        // across all built-ins, user presets, bypass, and creator studio.
        let custom = TonePreset::from_toml(
            "format = 1\nname = \"Custom Stage 2\"\n[bloom]\nintensity = 1.2\n[post]\nvignette = 0.15\n[lighting]\nsun = 1.1\n[adaptation]\nev_bias = -0.2\n[atmosphere]\nhaze = 1.4\n",
            "custom",
        )
        .unwrap();
        s.presets.push(custom);
        for name in [DEFAULT_NAME, AGX_NEUTRAL_NAME, MOJAVE_FILMIC_NAME, MOJAVE_CLARITY_NAME, DESERT_NOIR_NAME, "Custom Stage 2"] {
            assert!(s.pick(name));
            for in_studio in [false, true] {
                let full = s.effective_for_scene(in_studio);
                let fast = s.effective_values(in_studio);
                assert_eq!(fast.bloom, full.bloom, "{name} studio={in_studio}");
                assert_eq!(fast.post, full.post, "{name} studio={in_studio}");
                assert_eq!(fast.split_tone, full.split_tone, "{name} studio={in_studio}");
                assert_eq!(fast.lighting, full.lighting, "{name} studio={in_studio}");
                assert_eq!(fast.adaptation, full.adaptation, "{name} studio={in_studio}");
                assert_eq!(fast.atmosphere, full.atmosphere, "{name} studio={in_studio}");
            }
        }
        assert!(s.toggle_bypass().is_some());
        assert_eq!(s.effective_values(false), SceneVisualValues::default());
    }

    #[test]
    fn time_of_day_weights_blend_smoothly_and_sum_to_one() {
        assert_eq!(day_sunset_night_weights(-20.0), (0.0, 0.0, 1.0));
        assert_eq!(day_sunset_night_weights(-6.0), (0.0, 0.0, 1.0));
        assert_eq!(day_sunset_night_weights(4.0), (0.0, 1.0, 0.0));
        assert_eq!(day_sunset_night_weights(18.0), (1.0, 0.0, 0.0));
        assert_eq!(day_sunset_night_weights(60.0), (1.0, 0.0, 0.0));
        assert_eq!(day_sunset_night_weights(f32::NAN), (1.0, 0.0, 0.0));
        for deg in (-15..=45).step_by(3) {
            let (d, s, n) = day_sunset_night_weights(deg as f32);
            assert!(d >= 0.0 && s >= 0.0 && n >= 0.0, "non-negative at {deg}°");
            assert!((d + s + n - 1.0).abs() < 1e-6, "sum 1 at {deg}°: {d}+{s}+{n}");
        }
    }

    #[test]
    fn lighting_inheritance_resolution_and_stage2_clamping() {
        // Default resolves bit-identically everywhere.
        assert_eq!(LightingPreset::default().resolve(false, 7.5), LightingSlot::default());
        assert_eq!(LightingPreset::default().resolve(true, -10.0), LightingSlot::default());

        // Inheritance: [lighting] -> [lighting.exterior] -> day/sunset/night, and [lighting] -> [lighting.interior].
        let p = TonePreset::from_toml(
            "format = 1\nname = \"ENB Desert\"\n\
             [lighting]\nsun = 1.2\nao = 1.1\n\
             [lighting.exterior]\nsky = 1.3\n\
             [lighting.exterior.night]\nambient = 0.5\nsun = 0.7\n\
             [lighting.interior]\nambient = 0.8\n\
             [adaptation]\nev_bias = 9.0\nspeed = 0.01\n\
             [atmosphere]\nfog_density = -1.0\nhaze = 9.0\nsky_saturation = 5.0\nshafts = 4.0\n",
            "enb",
        )
        .unwrap();
        assert_eq!(p.lighting.day, LightingSlot { sun: 1.2, sky: 1.3, ambient: 1.0, ao: 1.1, point_lights: 1.0 });
        assert_eq!(p.lighting.sunset, LightingSlot { sun: 1.2, sky: 1.3, ambient: 1.0, ao: 1.1, point_lights: 1.0 });
        assert_eq!(p.lighting.night, LightingSlot { sun: 0.7, sky: 1.3, ambient: 0.5, ao: 1.1, point_lights: 1.0 });
        assert_eq!(p.lighting.interior, LightingSlot { sun: 1.2, sky: 1.0, ambient: 0.8, ao: 1.1, point_lights: 1.0 });
        assert_eq!(p.adaptation, AdaptationPreset { ev_bias: 2.0, speed: 0.1, ..AdaptationPreset::default() });
        assert_eq!(p.atmosphere, AtmospherePreset { fog_density: 0.0, haze: 3.0, sky_saturation: 2.0, shafts: 3.0, ..AtmospherePreset::default() });

        // Resolution blends night -> sunset cleanly and selects interior directly indoors.
        let mid_dusk = p.lighting.resolve(false, -1.0);
        assert!((mid_dusk.ambient - 0.75).abs() < 1e-5, "{mid_dusk:?}");
        assert_eq!(p.lighting.resolve(true, 45.0), p.lighting.interior);

        // Reject malformed stage-2 sections.
        assert!(TonePreset::from_toml("format = 1\nlighting = 1\n", "a").unwrap_err().contains("lighting"));
        assert!(TonePreset::from_toml("format = 1\n[lighting]\nexterior = 1\n", "a").unwrap_err().contains("lighting.exterior"));
        assert!(TonePreset::from_toml("format = 1\n[lighting]\ninterior = 1\n", "a").unwrap_err().contains("lighting.interior"));
        assert!(TonePreset::from_toml("format = 1\nadaptation = 1\n", "a").unwrap_err().contains("adaptation"));
        assert!(TonePreset::from_toml("format = 1\natmosphere = 1\n", "a").unwrap_err().contains("atmosphere"));
    }

    #[test]
    fn apply_preset_updates_grading_and_restores_default_on_bypass() {
        let mut app = App::new();
        app.insert_resource(TonePresets::default());
        app.add_systems(Update, apply_preset);
        let cam = app
            .world_mut()
            .spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }, ColorGrading::default(), Tonemapping::TonyMcMapface))
            .id();
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), ColorGrading::default());

        assert!(app.world_mut().resource_mut::<TonePresets>().pick(MOJAVE_FILMIC_NAME));
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), TonePreset::mojave_filmic_preset().grading());

        assert!(app.world_mut().resource_mut::<TonePresets>().toggle_bypass().is_some());
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), ColorGrading::default());
        assert_eq!(*app.world().get::<Tonemapping>(cam).unwrap(), Tonemapping::TonyMcMapface);
    }

    /// A state with the smoke preset as a file in `dir` and active.
    fn with_smoke_file(dir: &Path) -> (TonePresets, PathBuf) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join("smoke-dusk.toml");
        let seed = TonePreset { name: TEST_PRESET_NAME.into(), exposure: 0.5, contrast: 1.1, highlights: 0.3, ..TonePreset::default_preset() };
        std::fs::write(&file, seed.to_toml()).unwrap();
        let loaded = read_dir_with_sources(dir);
        let mut s = TonePresets { presets: loaded.presets, sources: loaded.sources, ..Default::default() };
        assert!(s.pick(TEST_PRESET_NAME));
        (s, file)
    }

    #[test]
    fn a_draft_is_what_every_lookup_sees() {
        let mut s = TonePresets::default();
        assert!(s.pick(MOJAVE_FILMIC_NAME));
        let mut d = s.active_preset();
        d.exposure = 1.25;
        d.post.vignette = 0.4;
        s.draft = Some(d.clone());
        assert!(s.is_dirty());
        assert_eq!(s.active_preset_ref(), &d);
        assert_eq!(s.effective_preset_ref(), &d);
        assert_eq!(s.effective_values(false).post.vignette, 0.4);
        assert_eq!(s.base_preset_ref(), &TonePreset::mojave_filmic_preset());
        // The creator's studio and the A/B bypass still show Default.
        assert_eq!(s.effective_for_scene_ref(true), TonePreset::default_static());
        assert!(s.toggle_bypass().is_some());
        assert_eq!(s.effective_preset_ref(), TonePreset::default_static());
        // A draft equal to its base is not dirty.
        s.draft = Some(TonePreset::mojave_filmic_preset());
        assert!(!s.is_dirty());
    }

    #[test]
    fn revert_restores_the_look_bit_for_bit() {
        let mut s = TonePresets::default();
        assert!(s.pick(MOJAVE_FILMIC_NAME));
        let before = (camera_look(&s, false, true), s.effective_values(false));
        let mut d = s.active_preset();
        (d.contrast, d.bloom.halation, d.shadows.lift) = (1.3, 0.5, -0.1);
        s.draft = Some(d);
        assert_ne!(camera_look(&s, false, true), before.0);
        s.draft = None;
        assert_eq!((camera_look(&s, false, true), s.effective_values(false)), before);
    }

    #[test]
    fn picking_drops_the_draft() {
        let mut s = TonePresets::default();
        assert!(s.pick(AGX_NEUTRAL_NAME));
        s.draft = Some(TonePreset { exposure: 0.7, ..s.active_preset() });
        assert!(!s.pick("No Such Look"), "a missing name keeps the draft");
        assert!(s.draft.is_some());
        assert!(s.pick(MOJAVE_FILMIC_NAME));
        assert!(s.draft.is_none());
        assert_eq!(s.active_preset_ref(), &TonePreset::mojave_filmic_preset());
    }

    #[test]
    fn the_watcher_waits_while_a_draft_exists() {
        let dir = std::env::temp_dir().join(format!("nvf-tone-draft-watch-{}", std::process::id()));
        let (mut s, file) = with_smoke_file(&dir);
        let draft = TonePreset { exposure: -1.0, ..s.active_preset() };
        s.draft = Some(draft.clone());
        std::fs::write(&file, "format = 1\nname = \"Smoke Dusk\"\n[tonemapping]\nexposure = 0.9\n").unwrap();
        assert_eq!(s.reload_active_from_disk(), ReloadOutcome::Unchanged);
        assert_eq!(s.draft.as_ref(), Some(&draft), "the draft is kept");
        s.draft = None;
        assert!(matches!(s.reload_active_from_disk(), ReloadOutcome::Reloaded { .. }), "read once the draft goes");
        assert_eq!(s.active_preset_ref().exposure, 0.9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_preset_lays_the_draft_on_the_camera() {
        let mut app = App::new();
        app.insert_resource(TonePresets::default());
        app.add_systems(Update, apply_preset);
        let cam = app
            .world_mut()
            .spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }, ColorGrading::default(), Tonemapping::TonyMcMapface))
            .id();
        app.update();
        let draft = TonePreset { exposure: 0.8, temperature: 0.1, ..TonePreset::default_preset() };
        app.world_mut().resource_mut::<TonePresets>().draft = Some(draft.clone());
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), draft.grading());
        app.world_mut().resource_mut::<TonePresets>().draft = None;
        app.update();
        assert_eq!(*app.world().get::<ColorGrading>(cam).unwrap(), ColorGrading::default());
    }

    #[test]
    fn lut_section_round_trips_and_rejects_traversal() {
        let p = TonePreset::from_toml(
            "format = 1\nname = \"Film LUT\"\n[lut]\nfile = \"luts/mojave.cube\"\nstrength = 0.65\n",
            "film",
        )
        .unwrap();
        assert_eq!(p.lut.file.as_deref(), Some("luts/mojave.cube"));
        assert!((p.lut.strength - 0.65).abs() < 1e-6);
        let round = TonePreset::from_toml(&p.to_toml(), "film").unwrap();
        assert_eq!(round, p);
        assert!(p.log_summary(true).contains("lut luts/mojave.cube 65%"));

        // Default strength when omitted with a file is 1.0; out-of-range strength clamps.
        let full = TonePreset::from_toml("format = 1\nname = \"Full\"\n[lut]\nfile = \"a.cube\"\n", "f").unwrap();
        assert_eq!(full.lut.strength, 1.0);
        let clamped = TonePreset::from_toml("format = 1\nname = \"Hi\"\n[lut]\nfile = \"a.cube\"\nstrength = 9.0\n", "f").unwrap();
        assert_eq!(clamped.lut.strength, 1.0);

        // Path traversal, absolute paths, non-.cube, and malformed tables are rejected.
        assert!(TonePreset::from_toml("format = 1\nname = \"Bad\"\n[lut]\nfile = \"../escape.cube\"\n", "b").is_err());
        assert!(TonePreset::from_toml("format = 1\nname = \"Bad\"\n[lut]\nfile = \"C:\\\\a.cube\"\n", "b").is_err());
        assert!(TonePreset::from_toml("format = 1\nname = \"Bad\"\n[lut]\nfile = \"not.png\"\n", "b").is_err());
        assert!(TonePreset::from_toml("format = 1\nname = \"Bad\"\nlut = 1\n", "b").is_err());

        // The effective LUT is off in the studio and while bypassed; the selected one stays (so
        // lut.rs keeps it loaded), and a strength of 0 or a built-in preset selects none.
        let mut s = TonePresets::default();
        s.presets.push(p);
        s.presets.push(TonePreset::from_toml("format = 1\nname = \"Zero\"\n[lut]\nfile = \"a.cube\"\nstrength = 0\n", "z").unwrap());
        assert!(s.pick("Film LUT"));
        assert_eq!(s.effective_lut(false).and_then(|l| l.file.as_deref()), Some("luts/mojave.cube"));
        assert!(s.effective_lut(true).is_none());
        assert!(s.toggle_bypass().is_some());
        assert!(s.effective_lut(false).is_none());
        assert_eq!(s.selected_lut().and_then(|l| l.file.as_deref()), Some("luts/mojave.cube"));
        assert!(s.pick("Zero"));
        assert!(s.selected_lut().is_none() && s.effective_lut(false).is_none());
        assert!(s.pick(DEFAULT_NAME));
        assert!(s.selected_lut().is_none());
    }

    #[test]
    fn per_period_overrides_and_point_lights_inherit_blend_and_round_trip() {
        // Default resolves bit-identically across all periods and scenes.
        let def = TonePreset::default_preset();
        for (interior, elev) in [(false, 45.0), (false, 4.0), (false, -12.0), (true, 45.0)] {
            assert_eq!(def.resolve_exposure(interior, elev), 0.0);
            assert_eq!(def.bloom.resolve(interior, elev), BloomSlot::default());
            assert_eq!(def.adaptation.resolve(interior, elev), AdaptationSlot::default());
            assert_eq!(def.atmosphere.resolve(interior, elev), AtmosphereSlot::default());
            assert_eq!(def.lighting.resolve(interior, elev), LightingSlot::default());
        }

        let toml = "\
format = 1
name = \"Stage 4 Periods\"
exposure = 0.1

[tonemapping.exterior]
exposure = -0.1

[tonemapping.exterior.night]
exposure = -0.5

[tonemapping.interior]
exposure = 0.4

[bloom]
intensity = 1.1
halation = 0.1

[bloom.exterior]
threshold = -0.05

[bloom.exterior.night]
intensity = 1.7

[bloom.interior]
intensity = 0.8
halation = 0.25

[lighting]
point_lights = 1.2

[lighting.exterior.night]
point_lights = 2.0

[lighting.interior]
point_lights = 1.6

[adaptation]
ev_bias = -0.1
speed = 1.2

[adaptation.exterior.night]
ev_bias = -0.5

[adaptation.interior]
ev_bias = 0.3
speed = 1.5

[atmosphere]
fog_density = 1.1
haze = 1.2

[atmosphere.exterior]
shafts = 1.3

[atmosphere.exterior.sunset]
haze = 1.8
shafts = 2.0

[atmosphere.interior]
fog_density = 0.6
";
        let (p, unknown) = TonePreset::from_toml_checked(toml, "s4").unwrap();
        assert!(unknown.is_empty(), "known tables should warn nothing: {unknown:?}");

        // Round-trip preserves all per-period overrides cleanly.
        let written = p.to_toml();
        let (back, back_unknown) = TonePreset::from_toml_checked(&written, "s4").unwrap();
        assert!(back_unknown.is_empty(), "{back_unknown:?}");
        assert_eq!(back, p);

        // Exterior day inherits `.exterior` (and base for unset keys).
        assert!((p.resolve_exposure(false, 35.0) - (-0.1)).abs() < 1e-6);
        assert_eq!(p.bloom.resolve(false, 35.0), BloomSlot { intensity: 1.1, threshold: -0.05, halation: 0.1 });
        assert_eq!(p.lighting.resolve(false, 35.0).point_lights, 1.2);
        assert_eq!(p.adaptation.resolve(false, 35.0), AdaptationSlot { ev_bias: -0.1, speed: 1.2 });
        assert_eq!(p.atmosphere.resolve(false, 35.0), AtmosphereSlot { fog_density: 1.1, haze: 1.2, sky_saturation: 1.0, shafts: 1.3 });

        // Exterior night takes night overrides and inherits unset keys.
        assert!((p.resolve_exposure(false, -15.0) - (-0.5)).abs() < 1e-6);
        assert_eq!(p.bloom.resolve(false, -15.0), BloomSlot { intensity: 1.7, threshold: -0.05, halation: 0.1 });
        assert_eq!(p.lighting.resolve(false, -15.0).point_lights, 2.0);
        assert_eq!(p.adaptation.resolve(false, -15.0), AdaptationSlot { ev_bias: -0.5, speed: 1.2 });

        // Exterior sunset takes sunset overrides and blends smoothly toward night at -1 deg (50/50).
        assert_eq!(p.atmosphere.resolve(false, 4.0).haze, 1.8);
        assert_eq!(p.atmosphere.resolve(false, 4.0).shafts, 2.0);
        let mid_dusk_exp = p.resolve_exposure(false, -1.0);
        assert!((mid_dusk_exp - (-0.3)).abs() < 1e-5, "{mid_dusk_exp}");
        let mid_dusk_bloom = p.bloom.resolve(false, -1.0);
        assert!((mid_dusk_bloom.intensity - 1.4).abs() < 1e-5, "{mid_dusk_bloom:?}");
        let mid_dusk_pl = p.lighting.resolve(false, -1.0).point_lights;
        assert!((mid_dusk_pl - 1.6).abs() < 1e-5, "{mid_dusk_pl}");

        // Interior ignores `.exterior` overrides and uses base + `.interior`.
        assert!((p.resolve_exposure(true, -15.0) - 0.4).abs() < 1e-6);
        assert_eq!(p.bloom.resolve(true, -15.0), BloomSlot { intensity: 0.8, threshold: 0.0, halation: 0.25 });
        assert_eq!(p.lighting.resolve(true, -15.0).point_lights, 1.6);
        assert_eq!(p.adaptation.resolve(true, -15.0), AdaptationSlot { ev_bias: 0.3, speed: 1.5 });
        assert_eq!(p.atmosphere.resolve(true, -15.0), AtmosphereSlot { fog_density: 0.6, haze: 1.2, sky_saturation: 1.0, shafts: 1.0 });

        // In studio and while bypassed, every resolver returns exact defaults.
        let mut s = TonePresets::default();
        s.presets.push(p);
        assert!(s.pick("Stage 4 Periods"));
        assert_eq!(s.effective_bloom(true, true, -10.0), BloomSlot::default());
        assert_eq!(s.effective_adaptation(true, true, -10.0), AdaptationSlot::default());
        assert_eq!(s.effective_atmosphere(true, true, -10.0), AtmosphereSlot::default());
        assert_eq!(s.effective_lighting(true, true, -10.0), LightingSlot::default());
        assert!(s.toggle_bypass().is_some());
        assert_eq!(s.effective_bloom(false, true, -10.0), BloomSlot::default());
        assert_eq!(s.effective_adaptation(false, true, -10.0), AdaptationSlot::default());
        assert_eq!(s.effective_atmosphere(false, true, -10.0), AtmosphereSlot::default());
        assert_eq!(s.effective_lighting(false, true, -10.0), LightingSlot::default());

        // Malformed period sub-tables are rejected and typos in sub-tables are flagged.
        assert!(TonePreset::from_toml("format = 1\n[bloom]\nexterior = 1\n", "b").unwrap_err().contains("bloom.exterior"));
        assert!(TonePreset::from_toml("format = 1\n[adaptation]\ninterior = 1\n", "b").unwrap_err().contains("adaptation.interior"));
        assert!(TonePreset::from_toml("format = 1\n[atmosphere.exterior]\nnight = 1\n", "b").unwrap_err().contains("atmosphere.exterior.night"));
        assert!(TonePreset::from_toml("format = 1\n[tonemapping]\ninterior = 1\n", "b").unwrap_err().contains("tonemapping.interior"));
        let (_, bad) = TonePreset::from_toml_checked("format = 1\n[tonemapping.interior]\ncontrast = 1.2\n[bloom.exterior.dusk]\nintensity = 2\n", "t").unwrap();
        assert_eq!(bad, vec!["bloom.exterior.dusk", "tonemapping.interior.contrast"]);
    }

    #[test]
    fn apply_preset_updates_per_period_exposure_when_sky_changes() {
        let mut app = App::new();
        let p = TonePreset::from_toml(
            "format = 1\nname = \"Period Exp\"\nexposure = 0.0\n[tonemapping.exterior.day]\nexposure = -0.2\n[tonemapping.interior]\nexposure = 0.45\n",
            "pe",
        )
        .unwrap();
        let mut state = TonePresets::default();
        state.presets.push(p);
        assert!(state.pick("Period Exp"));
        app.insert_resource(state);
        let mut sky = crate::sky::authored_session_sky();
        sky.climate.sunrise = (5.0, 7.0);
        sky.climate.sunset = (18.0, 20.0);
        sky.hour = 12.0; // midday exterior
        app.insert_resource(sky);
        app.add_systems(Update, apply_preset);
        let cam = app
            .world_mut()
            .spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }, ColorGrading::default(), Tonemapping::TonyMcMapface))
            .id();
        app.update();
        assert!((app.world().get::<ColorGrading>(cam).unwrap().global.exposure - (-0.2)).abs() < 1e-5);

        // Moving indoors updates exposure without needing TonePresets to change.
        app.world_mut().resource_mut::<crate::sky::SkyState>().interior = Some(fnv_world::lighting::CellLighting::default());
        app.update();
        assert!((app.world().get::<ColorGrading>(cam).unwrap().global.exposure - 0.45).abs() < 1e-5);
    }

    #[test]
    fn split_tone_and_imagespace_tint_round_trip_and_validate() {
        let p = TonePreset::from_toml(
            "format = 1\nname = \"Mojave Split\"\n[post]\nimagespace_tint = 0.25\n[split_tone]\nshadows = \"#3366cc\"\nshadows_strength = 0.4\nhighlights = [1.0, 0.8, 0.4]\nhighlights_strength = 0.35\nbalance = -0.2\n",
            "split",
        )
        .unwrap();
        assert!((p.post.imagespace_tint - 0.25).abs() < 1e-6);
        assert!(p.split_tone.is_active());
        assert!((p.split_tone.shadows[0] - 0x33 as f32 / 255.0).abs() < 1e-6);
        assert!((p.split_tone.shadows[1] - 0x66 as f32 / 255.0).abs() < 1e-6);
        assert!((p.split_tone.shadows[2] - 0xcc as f32 / 255.0).abs() < 1e-6);
        assert_eq!(p.split_tone.highlights, [1.0, 0.8, 0.4]);
        assert_eq!((p.split_tone.shadows_strength, p.split_tone.highlights_strength, p.split_tone.balance), (0.4, 0.35, -0.2));
        let written = p.to_toml();
        let (round, unknown) = TonePreset::from_toml_checked(&written, "split").unwrap();
        assert!(unknown.is_empty(), "{unknown:?}");
        assert_eq!(round, p);
        assert!(p.log_summary(true).contains("imgs-tint 0.25"));
        assert!(p.log_summary(true).contains("split-tone sh 40% hi 35% bal -0.20"));

        // Colour set with zero strength stays inactive on the GPU but still round-trips cleanly.
        let dormant = TonePreset::from_toml("format = 1\nname = \"Dormant\"\n[split_tone]\nshadows = [0.2, 0.4, 0.8]\n", "d").unwrap();
        assert!(!dormant.split_tone.is_active());
        assert!(!dormant.split_tone.is_default());
        assert_eq!(TonePreset::from_toml(&dormant.to_toml(), "d").unwrap(), dormant);

        // Out-of-range values clamp cleanly.
        let clamped = TonePreset::from_toml(
            "format = 1\nname = \"Clamp\"\n[post]\nimagespace_tint = -2\n[split_tone]\nshadows = [-1, 0.5, 5]\nshadows_strength = 4\nhighlights_strength = -1\nbalance = 9\n",
            "c",
        )
        .unwrap();
        assert_eq!(clamped.post.imagespace_tint, 0.0);
        assert_eq!(clamped.split_tone.shadows, [0.0, 0.5, 1.0]);
        assert_eq!((clamped.split_tone.shadows_strength, clamped.split_tone.highlights_strength, clamped.split_tone.balance), (1.0, 0.0, 1.0));

        // Malformed split_tone values are rejected with clear errors.
        assert!(TonePreset::from_toml("format = 1\nsplit_tone = 1\n", "b").unwrap_err().contains("split_tone"));
        assert!(TonePreset::from_toml("format = 1\n[split_tone]\nshadows = [0.1, 0.2]\n", "b").unwrap_err().contains("3 RGB"));
        assert!(TonePreset::from_toml("format = 1\n[split_tone]\nshadows = \"#123\"\n", "b").unwrap_err().contains("hex"));
        assert!(TonePreset::from_toml("format = 1\n[split_tone]\nhighlights = \"#zzzzzz\"\n", "b").unwrap_err().contains("hex"));
        assert!(TonePreset::from_toml("format = 1\n[split_tone]\nshadows = [0.1, \"x\", 0.2]\n", "b").unwrap_err().contains("shadows[1]"));
        assert!(TonePreset::from_toml("format = 1\n[post]\nimagespace_tint = \"off\"\n", "b").unwrap_err().contains("imagespace_tint"));

        // Effective values return neutral defaults in the character creator studio and on bypass.
        let mut s = TonePresets::default();
        s.presets.push(p);
        assert!(s.pick("Mojave Split"));
        assert!((s.effective_values(false).post.imagespace_tint - 0.25).abs() < 1e-6);
        assert!(s.effective_values(false).split_tone.is_active());
        assert_eq!(s.effective_values(true).post.imagespace_tint, 1.0);
        assert!(!s.effective_values(true).split_tone.is_active());
        assert!(s.toggle_bypass().is_some());
        assert_eq!(s.effective_values(false).post.imagespace_tint, 1.0);
        assert!(!s.effective_values(false).split_tone.is_active());
    }

    #[test]
    fn curated_builtins_are_opt_in_distinct_and_round_trip_when_duplicated() {
        let builtins = TonePreset::builtins();
        assert_eq!(builtins.len(), BUILTIN_NAMES.len());
        assert_eq!(builtins[0], TonePreset::default_preset());
        assert_eq!(TonePresets::default().active, DEFAULT_NAME);

        // Every built-in is recognized case-insensitively, keeps linear contrast at 1.0 so
        // linear shadows are not crushed, and round-trips losslessly when duplicated under a
        // user name.
        for (i, preset) in builtins.iter().enumerate() {
            assert_eq!(preset.name, BUILTIN_NAMES[i]);
            assert!(TonePreset::is_builtin_name(&preset.name));
            assert!(TonePreset::is_builtin_name(&preset.name.to_ascii_uppercase()));
            assert_eq!(preset.contrast, 1.0, "{} keeps linear contrast at 1.0", preset.name);

            let mut dup = preset.clone();
            dup.name = format!("{} Copy", preset.name);
            let toml = dup.to_toml();
            let (parsed, unknown) = TonePreset::from_toml_checked(&toml, "copy").unwrap();
            assert!(unknown.is_empty(), "{} had unknown keys {unknown:?}", preset.name);
            assert_eq!(parsed, dup, "{} round-trips through TOML", preset.name);
        }

        // Mojave Clarity and Desert Noir provide distinct curves and looks.
        let clarity = TonePreset::mojave_clarity_preset();
        let noir = TonePreset::desert_noir_preset();
        assert_eq!(clarity.curve, PresetCurve::AgX);
        assert_eq!(noir.curve, PresetCurve::BlenderFilmic);
        assert!(clarity.post.sharpening > 1.0 && clarity.atmosphere.haze < 1.0);
        assert!(noir.post_saturation < 1.0 && noir.post.vignette > 0.0 && noir.post.film_grain > 0.0);
        assert_ne!(clarity.grading(), noir.grading());
    }

    #[test]
    fn toggle_visual_preset_works_in_photo_mode_and_respects_hud_hide_and_text_input() {
        use bevy::ecs::system::RunSystemOnce;
        use bevy_egui::input::{write_egui_wants_input_system, EguiWantsInput};
        use nvf_play::bindings::{Binding, KeyboardCapture};

        let mut app = App::new();
        let mut b = Bindings::game_defaults();
        b.set(Control::ToggleVisualPreset, Binding { key: Some(KeyCode::F11), mouse: None });
        let mut presets = TonePresets::default();
        assert!(presets.pick(MOJAVE_FILMIC_NAME));
        let mut photo = nvf_play_photo::photo_mode::PhotoMode::default();
        photo.on = true;
        photo.active = true;
        app.insert_resource(b)
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<KeyboardCapture>()
            .init_resource::<nvf_play::live_tool::LiveTool>()
            .init_resource::<nvf_play::console::Console>()
            .init_resource::<nvf_play::pause::Paused>()
            .init_resource::<nvf_play::menu::ActiveMenu>()
            .init_resource::<nvf_play::loading::Loading>()
            .init_resource::<nvf_play::corner_messages::CornerMessages>()
            .init_resource::<crate::preset_editor::PresetEditor>()
            .init_resource::<EguiWantsInput>()
            .insert_resource(presets)
            .insert_resource(State::new(nvf_play::PlayState::Menu))
            .insert_resource(photo)
            .insert_resource(nvf_play::camera_hooks::PhotoModeState { on: true, active: true, coop: false })
            .add_systems(Update, toggle_visual_preset);

        let press_f11 = |app: &mut App| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release_all();
            keys.clear();
            keys.press(KeyCode::F11);
            app.update();
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
        };

        // Solo Photo Mode (PlayState::Menu) with panel visible: toggles bypass, shows Photo
        // Mode's own notice, and does NOT queue stale CornerMessages.
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed);
        assert_eq!(app.world().resource::<nvf_play::corner_messages::CornerMessages>().total(), 0);
        assert!(app.world().resource::<nvf_play_photo::photo_mode::PhotoMode>().notice.is_some());

        // Hidden Photo Mode HUD (`panel_hidden = true`): toggles bypass cleanly for spotless
        // before/after shots without setting a notice or corner toast.
        {
            let mut photo = app.world_mut().resource_mut::<nvf_play_photo::photo_mode::PhotoMode>();
            photo.panel_hidden = true;
            photo.notice = None;
        }
        press_f11(&mut app);
        assert!(!app.world().resource::<TonePresets>().bypassed);
        assert!(app.world().resource::<nvf_play_photo::photo_mode::PhotoMode>().notice.is_none());
        assert_eq!(app.world().resource::<nvf_play::corner_messages::CornerMessages>().total(), 0);

        // Visual Preset Editor open over Photo Mode (not typing): toggles bypass without
        // showing Photo Mode's notice (the editor panel shows "Showing Default").
        app.world_mut().resource_mut::<nvf_play_photo::photo_mode::PhotoMode>().panel_hidden = false;
        app.world_mut().resource_mut::<crate::preset_editor::PresetEditor>().open = true;
        app.world_mut().resource_mut::<nvf_play::live_tool::LiveTool>().open("visual preset editor");
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed);
        assert!(app.world().resource::<nvf_play_photo::photo_mode::PhotoMode>().notice.is_none());

        // Duplicate Name modal or egui keyboard focus blocks the toggle while typing.
        app.world_mut().resource_mut::<crate::preset_editor::PresetEditor>().modal = crate::preset_editor::Modal::Name;
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed, "blocked in Name modal");
        app.world_mut().resource_mut::<crate::preset_editor::PresetEditor>().modal = crate::preset_editor::Modal::None;

        let mut context = bevy_egui::EguiContext::default();
        let ctx = context.get_mut().clone();
        let mut text = String::new();
        for _ in 0..2 {
            ctx.run_ui(Default::default(), |ui| {
                ui.text_edit_singleline(&mut text).request_focus();
            })
            .drop_without_applying_deltas();
        }
        let egui_ent = app.world_mut().spawn(context).id();
        app.world_mut().run_system_once(write_egui_wants_input_system).unwrap();
        assert!(app.world().resource::<EguiWantsInput>().wants_keyboard_input());
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed, "blocked while egui wants keyboard input");
        app.world_mut().despawn(egui_ent);
        app.world_mut().run_system_once(write_egui_wants_input_system).unwrap();

        // Pause menu or console over Photo Mode blocks toggle.
        app.world_mut().resource_mut::<crate::preset_editor::PresetEditor>().open = false;
        app.insert_resource(nvf_play::live_tool::LiveTool::default());
        app.world_mut().resource_mut::<nvf_play::pause::Paused>().0 = true;
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed, "blocked by pause menu");
        app.world_mut().resource_mut::<nvf_play::pause::Paused>().0 = false;

        // Mid-screenshot capture (`Shot::Hiding` / `Shot::Capturing`) blocks the toggle so
        // the rendered preset cannot flip between hiding the UI and capturing the frame.
        for waiting_for_picture in [false, true] {
            {
                let mut photo = app.world_mut().resource_mut::<nvf_play_photo::photo_mode::PhotoMode>();
                photo.set_shot_for_test(Some(waiting_for_picture));
                assert!(photo.is_capturing());
            }
            press_f11(&mut app);
            assert!(
                app.world().resource::<TonePresets>().bypassed,
                "blocked while PhotoMode::is_capturing() (waiting_for_picture={waiting_for_picture})"
            );
        }
        // Returning to idle restores toggling inside Photo Mode.
        app.world_mut().resource_mut::<nvf_play_photo::photo_mode::PhotoMode>().set_shot_for_test(None);
        press_f11(&mut app);
        assert!(!app.world().resource::<TonePresets>().bypassed, "allowed again once capture finishes");
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed);

        // Outside Photo Mode: PlayState::Menu is blocked; LiveTool open in PlayState::Playing
        // stays blocked; normal PlayState::Playing toggles and queues a CornerMessage.
        app.world_mut().resource_mut::<nvf_play_photo::photo_mode::PhotoMode>().on = false;
        app.world_mut().resource_mut::<nvf_play::camera_hooks::PhotoModeState>().on = false;
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed, "blocked in PlayState::Menu outside Photo Mode");

        app.insert_resource(State::new(nvf_play::PlayState::Playing));
        app.world_mut().resource_mut::<nvf_play::live_tool::LiveTool>().open("visual preset editor");
        press_f11(&mut app);
        assert!(app.world().resource::<TonePresets>().bypassed, "blocked while LiveTool holds outside Photo Mode");

        app.insert_resource(nvf_play::live_tool::LiveTool::default());
        press_f11(&mut app);
        assert!(!app.world().resource::<TonePresets>().bypassed, "restores in normal play");
        assert_eq!(app.world().resource::<nvf_play::corner_messages::CornerMessages>().total(), 1);
    }
}
