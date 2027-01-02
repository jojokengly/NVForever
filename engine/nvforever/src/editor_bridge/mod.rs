//! Connect the platform editor to the live sky, tool panel and renderer.
pub use nvf_platform::preset_editor::*;
use bevy_egui::EguiContexts;
use panel::{PreviewHour, ui};
mod aid;

use crate::sky::SkyState;
use crate::tone_presets::{PresetCurve, TonePreset, TonePresets};
use crate::tool_panel::ToolPanel;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy_egui::input::EguiWantsInput;
use bevy_egui::EguiPrimaryContextPass;
use fnv_util::words::{tr, trf};
use nvf_play::bindings::{Control, ModeInput};
use nvf_play::live_tool::LiveTool;
use nvf_play::PlayState;

/// The editor's name on [`LiveTool`].
const WHO: &str = "visual preset editor";

pub struct PresetEditorPlugin;

impl Plugin for PresetEditorPlugin {
    fn build(&self, app: &mut App) {
        let dir = fnv_install::EngineHome::default_root().map(|h| crate::tone_presets::presets_dir(&h));
        app.insert_resource(PresetEditor { dir, ..default() })
            .add_systems(
                Update,
                (toggle, apply_intents.run_if(has_intents))
                    .chain()
                    .before(nvf_play::PlaySet::Input)
                    .before(crate::tool_panel::attach)
                    .before(crate::imagespace::update_grade)
                    .before(crate::sky_follows_game)
                    .before(crate::sky::update_sky),
            )
            .add_systems(First, note_typing)
            .add_systems(EguiPrimaryContextPass, draw.after(crate::tool_panel::draw).run_if(editor_open));
        aid::add(app);
    }
}

fn editor_open(editor: Res<PresetEditor>) -> bool {
    editor.open
}

fn has_intents(editor: Res<PresetEditor>) -> bool {
    !editor.intents.is_empty()
}

/// A text field of the panel has the keys (egui's last pass): the game's own text-field
/// hold (`KeyboardCapture`, set from it by `nvf_play::pause`) then keeps typed keys from the
/// console, the radio and the other raw-key readers. Runs in `First`, before that hold is
/// worked out.
fn note_typing(egui_input: Option<Res<EguiWantsInput>>, mut live: ResMut<LiveTool>) {
    let typing = live.who() == Some(WHO) && egui_input.is_some_and(|e| e.wants_keyboard_input());
    if live.typing() != typing {
        live.set_typing(typing);
    }
}

/// A draft equal to the saved preset is dropped, so it does not keep the file watcher
/// waiting.
fn drop_clean_draft(p: &mut impl std::ops::DerefMut<Target = TonePresets>) {
    if p.draft.is_some() && !p.is_dirty() {
        p.draft = None;
    }
}

// TEMPORARY (#6016): the editor's own frame, until the shared live-tool base replaces it:
// when it may open, what takes the screen from it, the open and the close. No world hold,
// no free camera; the HUD stays.
//
// Photo Mode's binding (read through its own `PhotoInput`) opens nothing while the editor holds
// the controls or a panel text field has the keys (`photo_mode::PhotoInput`). The editor may
// open over Photo Mode (keeping Photo Mode frozen and taking the cursor/controls while open,
// with Esc closing the editor first and returning to Photo Mode); if Photo Mode exits while the
// editor is open, the editor closes cleanly while keeping any dirty draft [design].

/// What holds the screen, as the editor's open test sees it.
#[derive(SystemParam)]
struct Screen<'w> {
    state: Option<Res<'w, State<PlayState>>>,
    console: Option<Res<'w, nvf_play::console::Console>>,
    paused: Option<Res<'w, nvf_play::pause::Paused>>,
    menu: Option<Res<'w, nvf_play::menu::ActiveMenu>>,
    loading: Option<Res<'w, nvf_play::loading::Loading>>,
    free_cam: Option<Res<'w, nvf_play::free_cam::FreeCam>>,
    kill_cam: Option<Res<'w, nvf_play_photo::kill_cam::KillCam>>,
    photo: Option<Res<'w, nvf_play_photo::photo_mode::PhotoMode>>,
    combat: Option<Res<'w, nvf_play::after_combat::AfterCombat>>,
    wheel: Option<Res<'w, nvf_play::weapon_wheel::WeaponWheel>>,
    glance: Option<Res<'w, nvf_play::pipboy::glance::Glance>>,
    emotes: Option<Res<'w, nvf_play::emotes::EmoteWheel>>,
    capture: Option<Res<'w, nvf_play::bindings::KeyboardCapture>>,
}

/// Why the editor may not have the screen now, and whether a refused press says so on
/// screen: only in the world (or over Photo Mode), not for what the player may not see at
/// once (a fight, a camera of its own, a menu), and not while a text field has the keys [our choice].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Taken {
    why: &'static str,
    tell: bool,
}

impl Screen<'_> {
    fn photo_on(&self) -> bool {
        self.photo.as_deref().is_some_and(|p| p.on)
    }

    fn photo_holds_view(&self) -> bool {
        self.photo.as_deref().is_some_and(|p| p.holds_view())
    }

    /// What has the screen instead of the editor, or `None`: it may be open.
    fn taken_by(&self, live: &LiveTool) -> Option<Taken> {
        let quiet = |why| Some(Taken { why, tell: false });
        let told = |why| Some(Taken { why, tell: !self.capture.as_deref().is_some_and(|c| c.0) });
        let photo_on = self.photo_on();
        // Solo Photo Mode holds the world via `PlayState::Menu`; co-op Photo Mode stays in
        // `PlayState::Playing`. Menus/pause/console/loading are still rejected below.
        let in_world = self.state.as_deref().is_some_and(|s| *s.get() == PlayState::Playing || (photo_on && *s.get() == PlayState::Menu));
        if !in_world {
            quiet("not in the world: a conversation, a menu or a loading screen")
        } else if self.console.as_deref().is_some_and(|c| c.open) {
            quiet("the console")
        } else if self.paused.as_deref().is_some_and(|p| p.0) || self.menu.as_deref().is_some_and(|m| m.0.is_some()) {
            quiet("a menu")
        } else if self.loading.as_deref().is_some_and(|l| l.active()) {
            quiet("a loading screen")
        } else if self.wheel.as_deref().is_some_and(|w| w.holds_input()) || self.emotes.as_deref().is_some_and(|e| e.is_open()) {
            quiet("a wheel")
        } else if self.glance.as_deref().is_some_and(|g| g.open()) {
            quiet("the Pip-Boy glance")
        } else if self.free_cam.as_deref().is_some_and(|f| f.on) || self.kill_cam.as_deref().is_some_and(|k| k.active()) {
            told("a camera of its own")
        } else if self.photo.as_deref().is_some_and(|p| p.on && (p.choosing_folder() || p.is_capturing() || p.path_play.is_some())) {
            quiet("photo mode")
        } else if self.combat.as_deref().is_some_and(|c| c.fighting) {
            told("a fight")
        } else if live.who().is_some_and(|w| w != WHO) {
            quiet("another tool")
        } else {
            None
        }
    }
}

fn open_editor(editor: &mut PresetEditor, live: &mut LiveTool, panel: &mut ToolPanel) {
    editor.open = true;
    editor.modal = Modal::None;
    editor.status = None;
    live.open(WHO);
    panel.open = true;
}

fn clear_preview(sky: Option<&mut SkyState>) {
    if let Some(saved) = sky.and_then(SkyState::clear_preview_hour) {
        info!("visual preset editor: preview hour restored ({saved:.2})");
    }
}

/// Every close: the screen let go (held to the end of this frame), the panel off, any
/// dialog, pending ask and temporary time-of-day preview dropped. The draft stays as it is.
fn close_editor(editor: &mut PresetEditor, live: &mut LiveTool, panel: &mut ToolPanel, sky: Option<&mut SkyState>) {
    editor.open = false;
    editor.modal = Modal::None;
    editor.intents.clear();
    live.close();
    panel.open = false;
    clear_preview(sky);
}

/// Opens and closes the editor: its binding, Esc, the panel's Close and the test aid's
/// `open` / `close`, each judged in the frame it comes and then forgotten.
#[allow(clippy::too_many_arguments)]
fn toggle(
    input: ModeInput,
    screen: Screen,
    egui_input: Option<Res<EguiWantsInput>>,
    mut presets: Option<ResMut<TonePresets>>,
    mut sky: Option<ResMut<SkyState>>,
    mut editor: ResMut<PresetEditor>,
    mut live: ResMut<LiveTool>,
    mut panel: ResMut<ToolPanel>,
    mut notes: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    mut opened_in_photo: Local<bool>,
) {
    if (!editor.open || screen.photo_holds_view() || sky.as_deref().is_some_and(|s| s.interior.is_some())) && sky.as_deref().is_some_and(SkyState::is_previewing_hour) {
        clear_preview(sky.as_deref_mut());
    }
    let pressed = input.just_pressed(Control::VisualPresetEditor);
    let esc = editor.open && input.key_just_pressed(KeyCode::Escape);
    let (mut asked_open, mut asked_close) = (false, false);
    if editor.intents.iter().any(|i| matches!(i, Intent::Open | Intent::Close)) {
        editor.intents.retain(|i| match i {
            Intent::Open => {
                asked_open = true;
                false
            }
            Intent::Close => {
                asked_close = true;
                false
            }
            _ => true,
        });
    }
    let taken = screen.taken_by(&live);
    let active = presets.as_deref().map_or("", |p| p.active.as_str());
    if !editor.open {
        *opened_in_photo = false;
        if !(pressed || asked_open) {
            return;
        }
        if let Some(Taken { why, tell }) = taken {
            info!("visual preset editor: not now ({why})");
            editor.intents.clear();
            if let (true, true, Some(n)) = (pressed, tell, notes.as_mut()) {
                n.push(nvf_play::script_events::Note { text: tr("The Visual Preset Editor cannot open right now.").into(), seconds: Some(2.5), ..Default::default() });
            }
            return;
        }
        *opened_in_photo = screen.photo_on();
        open_editor(&mut editor, &mut live, &mut panel);
        info!("visual preset editor: open (active {active})");
        return;
    }
    if *opened_in_photo && !screen.photo_on() {
        if let Some(p) = presets.as_mut() {
            drop_clean_draft(p);
        }
        let kept = if presets.as_deref().is_some_and(|p| p.draft.is_some()) { "; the draft is kept" } else { "" };
        info!("visual preset editor: closed (photo mode closed){kept}");
        close_editor(&mut editor, &mut live, &mut panel, sky.as_deref_mut());
        *opened_in_photo = false;
        return;
    }
    if let Some(Taken { why, .. }) = taken {
        if let Some(p) = presets.as_mut() {
            drop_clean_draft(p);
        }
        let kept = if presets.as_deref().is_some_and(|p| p.draft.is_some()) { "; the draft is kept" } else { "" };
        info!("visual preset editor: closed ({why} took the screen){kept}");
        close_editor(&mut editor, &mut live, &mut panel, sky.as_deref_mut());
        *opened_in_photo = false;
        return;
    }
    if esc && editor.modal != Modal::None {
        editor.modal = Modal::None;
        return;
    }
    if !(pressed || esc || asked_close) || editor.modal != Modal::None || egui_input.is_some_and(|e| e.wants_keyboard_input()) {
        return;
    }
    if presets.as_deref().is_some_and(TonePresets::is_dirty) {
        editor.modal = Modal::CloseAsk;
        return;
    }
    if let Some(p) = presets.as_mut() {
        drop_clean_draft(p);
    }
    close_editor(&mut editor, &mut live, &mut panel, sky.as_deref_mut());
    *opened_in_photo = false;
    info!("visual preset editor: closed");
}

// End of the TEMPORARY (#6016) frame.

/// Carries out the panel's and the test aid's asks, in order.
fn apply_intents(world: &mut World) {
    let (open, intents) = {
        let mut e = world.resource_mut::<PresetEditor>();
        (e.open, std::mem::take(&mut e.intents))
    };
    if !open {
        info!("visual preset editor: {} ask(s) dropped (closed)", intents.len());
        return;
    }
    if !world.contains_resource::<TonePresets>() {
        return;
    }
    for intent in intents {
        if !world.resource::<PresetEditor>().open {
            break;
        }
        apply(world, intent);
    }
}

fn status(world: &mut World, line: Option<String>) {
    world.resource_mut::<PresetEditor>().status = line;
}

fn summary(p: &TonePreset) -> String {
    p.log_summary(crate::lights::linear_tonemap_active())
}

/// Makes `name` active as the Graphics row does (and keeps it in the INI); the presets'
/// own pick where no settings page is registered.
fn pick(world: &mut World, name: &str) {
    match world.get_resource::<nvf_play::settings::Settings>().and_then(|s| s.index("tonemap-preset")) {
        Some(i) => {
            nvf_play::settings::pick(world, i, name);
        }
        None => {
            world.resource_mut::<TonePresets>().pick(name);
        }
    }
}

fn close_in(world: &mut World) {
    world.resource_scope(|world, mut editor: Mut<PresetEditor>| {
        world.resource_scope(|world, mut live: Mut<LiveTool>| {
            world.resource_scope(|world, mut panel: Mut<ToolPanel>| {
                let mut sky = world.get_resource_mut::<SkyState>();
                close_editor(&mut editor, &mut live, &mut panel, sky.as_deref_mut());
            });
        });
    });
    if let Some(mut p) = world.get_resource_mut::<TonePresets>() {
        drop_clean_draft(&mut p);
    }
    info!("visual preset editor: closed");
}

/// Lays `p`, the active preset as edited, as the draft; none when it is the saved preset
/// again, so a clean draft never keeps the watcher waiting. An edit while the A/B
/// comparison shows Default turns the comparison off, so the edit shows [our choice].
fn lay_draft(world: &mut World, p: TonePreset) {
    let mut s = world.resource_mut::<TonePresets>();
    // A pick in between makes it stale.
    if p.name != s.active || *s.active_preset_ref() == p {
        return;
    }
    let was_bypassed = std::mem::take(&mut s.bypassed);
    let clean = p == *s.base_preset_ref();
    s.draft = (!clean).then_some(p);
    if was_bypassed {
        info!("visual preset editor: the comparison with Default is off, so the edit shows");
        status(world, Some(tr("Comparison with Default off: your edit shows.").into()));
    }
}

fn apply(world: &mut World, intent: Intent) {
    match intent {
        // Taken by `toggle` earlier in the frame.
        Intent::Open | Intent::Close => {}
        Intent::Tab(t) => world.resource_mut::<PresetEditor>().tab = t,
        Intent::Back => world.resource_mut::<PresetEditor>().modal = Modal::None,
        Intent::Pick(name) => {
            if world.resource::<TonePresets>().is_dirty() {
                info!("visual preset editor: pick of {name} refused (unsaved edits)");
                return status(world, Some(tr("Save or revert first.").into()));
            }
            pick(world, &name);
            let s = world.resource::<TonePresets>();
            if s.active.eq_ignore_ascii_case(&name) {
                info!("visual preset editor: active {}", s.active);
            } else {
                info!("visual preset editor: no preset {name}");
            }
            status(world, None);
        }
        Intent::Edit(p) => lay_draft(world, *p),
        Intent::Set(key, value) => {
            let mut p = world.resource::<TonePresets>().active_preset_ref().clone();
            let shown = if key == "curve" {
                match PresetCurve::parse(&value) {
                    Ok(c) => {
                        p.curve = c;
                        c.as_str().to_string()
                    }
                    Err(e) => {
                        warn!("visual preset editor: set {key}: {e}");
                        return;
                    }
                }
            } else {
                let (Some((v, (lo, hi))), Ok(n)) = (draft::field_mut(&mut p, &key), value.trim().parse::<f32>()) else {
                    warn!("visual preset editor: set {key}={value}: not a value of the editor");
                    return;
                };
                *v = n.clamp(lo, hi);
                v.to_string()
            };
            lay_draft(world, p);
            info!("visual preset editor: {key} {shown} (draft)");
        }
        Intent::Save | Intent::SaveAndClose => {
            let close = intent == Intent::SaveAndClose;
            let done = draft::save(&mut world.resource_mut::<TonePresets>());
            match done {
                Ok(w) => {
                    info!("visual preset editor: saved {} to {}; read back: {}", w.read_back.name, w.path.display(), summary(&w.read_back));
                    status(world, Some(trf("Saved {name}.", &[("name", &w.read_back.name)])));
                    if close {
                        close_in(world);
                    }
                }
                Err(draft::Refused::BuiltIn) => {
                    // Save stays pressable on a built-in preset, so the refusal says why and
                    // offers Duplicate in a dialog rather than a greyed button (#7667).
                    info!("visual preset editor: save refused ({}); offering Duplicate", draft::Refused::BuiltIn.why());
                    let mut e = world.resource_mut::<PresetEditor>();
                    (e.modal, e.status) = (Modal::BuiltIn, None);
                }
                Err(r) => {
                    info!("visual preset editor: save refused ({})", r.why());
                    let line = match r {
                        draft::Refused::UnknownKeys(_) => tr("This file has settings this build does not read: use Duplicate.").into(),
                        draft::Refused::Changed => tr("The file changed on disk: revert, or use Duplicate.").into(),
                        other => trf("Could not save: {why}", &[("why", &other.why())]),
                    };
                    world.resource_mut::<PresetEditor>().modal = Modal::None;
                    status(world, Some(line));
                }
            }
        }
        Intent::Revert | Intent::Discard => {
            let mut s = world.resource_mut::<TonePresets>();
            if s.draft.take().is_some() {
                info!("visual preset editor: reverted {}", s.active);
            }
            status(world, None);
            if intent == Intent::Discard {
                close_in(world);
            }
        }
        Intent::AskName => {
            let name = format!("{} 2", world.resource::<TonePresets>().active);
            let mut e = world.resource_mut::<PresetEditor>();
            (e.name, e.modal, e.status) = (name, Modal::Name, None);
        }
        Intent::Duplicate(name) => {
            let Some(dir) = world.resource::<PresetEditor>().dir.clone() else {
                return status(world, Some(trf("Could not save: {why}", &[("why", &"no NVForever home")])));
            };
            let done = draft::duplicate(&mut world.resource_mut::<TonePresets>(), &dir, &name);
            match done {
                Ok(w) => {
                    info!("visual preset editor: duplicated as {} to {}; read back: {}", w.read_back.name, w.path.display(), summary(&w.read_back));
                    pick(world, &w.read_back.name);
                    let mut s = world.resource_mut::<TonePresets>();
                    if !s.active.eq_ignore_ascii_case(&w.read_back.name) {
                        // The Graphics row did not take it (greyed, or out of reach now): the
                        // presets' own pick, so the new file is what the panel shows.
                        info!("visual preset editor: the Graphics row did not take {}; picked directly (the Graphics row saves it as the choice)", w.read_back.name);
                        s.pick(&w.read_back.name);
                    }
                    world.resource_mut::<PresetEditor>().modal = Modal::None;
                    status(world, Some(trf("Saved {name}.", &[("name", &w.read_back.name)])));
                }
                Err(r) => {
                    info!("visual preset editor: duplicate refused ({})", r.why());
                    let line = match r {
                        draft::Refused::Taken => tr("That name is taken.").into(),
                        draft::Refused::BadName => tr("Enter a name of up to 80 characters.").into(),
                        other => trf("Could not save: {why}", &[("why", &other.why())]),
                    };
                    status(world, Some(line));
                }
            }
        }
        Intent::PreviewHour { hour, log } => {
            if world.get_resource::<nvf_play_photo::photo_mode::PhotoMode>().is_some_and(|p| p.holds_view()) {
                if log {
                    info!("visual preset editor: preview hour ignored (co-op photo mode holds the view)");
                }
                return;
            }
            let Some(mut sky) = world.get_resource_mut::<SkyState>() else { return };
            if sky.interior.is_some() {
                if log {
                    info!("visual preset editor: preview hour ignored (indoors)");
                }
                return;
            }
            let was_active = sky.is_previewing_hour();
            if sky.set_preview_hour(hour) {
                let shown = sky.hour;
                let saved = sky.preview_saved_hour().unwrap_or(shown);
                if log || !was_active {
                    info!("visual preset editor: preview hour {shown:.2} (saved {saved:.2})");
                }
            }
        }
        Intent::ResetPreviewHour => {
            if let Some(mut sky) = world.get_resource_mut::<SkyState>() {
                clear_preview(Some(&mut sky));
            }
        }
    }
}

fn draw(
    mut contexts: EguiContexts,
    tool: Res<ToolPanel>,
    mut editor: ResMut<PresetEditor>,
    presets: Option<Res<TonePresets>>,
    sky: Option<Res<SkyState>>,
    photo: Option<Res<nvf_play_photo::photo_mode::PhotoMode>>,
) -> Result {
    let Some(presets) = presets else { return Ok(()) };
    if !tool.ready() {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let preview = if photo.as_deref().is_some_and(|p| p.holds_view()) {
        None
    } else {
        sky.as_deref().map(|s| PreviewHour {
            hour: s.hour,
            outdoors: s.interior.is_none(),
            active: s.is_previewing_hour(),
        })
    };
    ui(ctx, &mut editor, &presets, crate::lights::linear_tonemap_active(), preview);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::bindings::{Binding, Bindings};

    fn app() -> App {
        let mut app = App::new();
        let mut b = Bindings::game_defaults();
        b.set(Control::VisualPresetEditor, Binding { key: Some(KeyCode::F10), mouse: None });
        app.insert_resource(b)
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<PresetEditor>()
            .init_resource::<LiveTool>()
            .init_resource::<ToolPanel>()
            .insert_resource(TonePresets::default())
            .insert_resource(State::new(PlayState::Playing))
            .add_systems(PreUpdate, nvf_play::live_tool::settle)
            .add_systems(Update, (toggle, apply_intents.run_if(has_intents)).chain());
        assert!(app.world_mut().resource_mut::<TonePresets>().pick(crate::tone_presets::MOJAVE_FILMIC_NAME));
        app
    }

    fn press(app: &mut App, k: KeyCode) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release_all();
        keys.clear();
        keys.press(k);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
    }

    fn ask(app: &mut App, i: Intent) {
        app.world_mut().resource_mut::<PresetEditor>().intents.push(i);
        app.update();
    }

    fn open(app: &App) -> bool {
        app.world().resource::<PresetEditor>().open
    }

    fn edit_exposure(app: &mut App, v: f32) {
        let p = app.world().resource::<TonePresets>().active_preset();
        ask(app, Intent::Edit(Box::new(TonePreset { exposure: v, ..p })));
    }

    #[test]
    fn a_refused_open_leaves_nothing_behind() {
        let mut app = app();
        app.insert_resource(nvf_play::after_combat::AfterCombat { fighting: true, quiet: 0.0 });
        app.world_mut().resource_mut::<PresetEditor>().intents.extend([Intent::Pick("AgX Neutral".into())]);
        press(&mut app, KeyCode::F10);
        assert!(!open(&app) && app.world().resource::<PresetEditor>().intents.is_empty());
        assert!(!app.world().resource::<LiveTool>().holds() && !app.world().resource::<ToolPanel>().open);
        // The aid's open, refused in the fight, is not kept for later either.
        app.world_mut().resource_mut::<PresetEditor>().intents.push(Intent::Open);
        app.update();
        assert!(!open(&app) && app.world().resource::<PresetEditor>().intents.is_empty());
        // The fight ends: neither earlier ask opens it now.
        app.insert_resource(nvf_play::after_combat::AfterCombat::default());
        app.update();
        app.update();
        assert!(!open(&app));
        press(&mut app, KeyCode::F10);
        assert!(open(&app) && app.world().resource::<LiveTool>().is_open() && app.world().resource::<ToolPanel>().open);
    }

    #[test]
    fn a_close_waits_for_an_open_dialog() {
        let mut app = app();
        press(&mut app, KeyCode::F10);
        ask(&mut app, Intent::AskName);
        assert_eq!(app.world().resource::<PresetEditor>().modal, Modal::Name);
        assert_eq!(app.world().resource::<PresetEditor>().name, "Mojave Filmic 2");
        press(&mut app, KeyCode::F10);
        ask(&mut app, Intent::Close);
        assert!(open(&app), "neither the binding nor Close closes it behind the dialog");
    }

    #[test]
    fn esc_closes_the_dialog_first() {
        let mut app = app();
        press(&mut app, KeyCode::F10);
        ask(&mut app, Intent::AskName);
        press(&mut app, KeyCode::Escape);
        assert!(open(&app) && app.world().resource::<PresetEditor>().modal == Modal::None);
        press(&mut app, KeyCode::Escape);
        assert!(!open(&app));
        assert!(app.world().resource::<LiveTool>().holds(), "held to the end of the closing frame");
        app.update();
        assert!(!app.world().resource::<LiveTool>().holds());
    }

    #[test]
    fn closing_dirty_asks_and_discard_restores() {
        let mut app = app();
        let base = app.world().resource::<TonePresets>().active_preset();
        press(&mut app, KeyCode::F10);
        edit_exposure(&mut app, 1.5);
        assert!(app.world().resource::<TonePresets>().is_dirty());
        press(&mut app, KeyCode::Escape);
        assert!(open(&app) && app.world().resource::<PresetEditor>().modal == Modal::CloseAsk);
        ask(&mut app, Intent::Back);
        assert!(open(&app) && app.world().resource::<PresetEditor>().modal == Modal::None);
        ask(&mut app, Intent::Close);
        ask(&mut app, Intent::SaveAndClose);
        assert!(open(&app), "a built-in preset is not saved, so it stays open");
        assert_eq!(app.world().resource::<PresetEditor>().modal, Modal::BuiltIn, "and the notice says why");
        ask(&mut app, Intent::Discard);
        assert!(!open(&app));
        assert_eq!(app.world().resource::<TonePresets>().active_preset_ref(), &base);
    }

    #[test]
    fn a_forced_close_keeps_the_draft_and_reopening_resumes_it() {
        let mut app = app();
        press(&mut app, KeyCode::F10);
        edit_exposure(&mut app, -0.5);
        app.insert_resource(State::new(PlayState::Dialogue));
        app.update();
        assert!(!open(&app));
        assert_eq!(app.world().resource::<TonePresets>().active_preset_ref().exposure, -0.5);
        app.insert_resource(State::new(PlayState::Playing));
        press(&mut app, KeyCode::F10);
        assert!(open(&app) && app.world().resource::<TonePresets>().is_dirty());
        // The list waits while there are unsaved edits.
        ask(&mut app, Intent::Pick("Default".into()));
        assert_eq!(app.world().resource::<TonePresets>().active, crate::tone_presets::MOJAVE_FILMIC_NAME);
        ask(&mut app, Intent::Revert);
        ask(&mut app, Intent::Pick("Default".into()));
        assert_eq!(app.world().resource::<TonePresets>().active, "Default");
    }

    #[test]
    fn same_value_edits_and_tab_changes_never_mark_presets_changed() {
        #[derive(Resource, Default)]
        struct Changes(u32);
        let mut app = app();
        app.init_resource::<Changes>().add_systems(Last, |s: Res<TonePresets>, mut c: ResMut<Changes>| c.0 += u32::from(s.is_changed()));
        app.update();
        press(&mut app, KeyCode::F10);
        let before = app.world().resource::<Changes>().0;
        // The panel sends nothing while nothing moves; an edit to the same value changes nothing.
        let p = app.world().resource::<TonePresets>().active_preset();
        for _ in 0..3 {
            ask(&mut app, Intent::Tab(Tab::Bloom));
        }
        ask(&mut app, Intent::Edit(Box::new(p)));
        ask(&mut app, Intent::Set("bloom.halation".into(), "0.15".into()));
        assert_eq!(app.world().resource::<Changes>().0, before);
        assert!(app.world().resource::<TonePresets>().draft.is_none());
    }

    #[test]
    fn an_edit_while_comparing_turns_the_comparison_off() {
        let mut app = app();
        press(&mut app, KeyCode::F10);
        assert!(app.world_mut().resource_mut::<TonePresets>().toggle_bypass().is_some());
        edit_exposure(&mut app, 0.75);
        let s = app.world().resource::<TonePresets>();
        assert!(!s.bypassed && s.effective_preset_ref().exposure == 0.75, "the edit shows");
        assert!(app.world().resource::<PresetEditor>().status.is_some());
        // The aid's set does the same.
        assert!(app.world_mut().resource_mut::<TonePresets>().toggle_bypass().is_some());
        ask(&mut app, Intent::Set("contrast".into(), "1.2".into()));
        let s = app.world().resource::<TonePresets>();
        assert!(!s.bypassed && s.effective_preset_ref().contrast == 1.2);
    }

    #[test]
    fn a_draft_back_at_the_saved_look_is_dropped_and_the_watcher_reads_again() {
        let dir = std::env::temp_dir().join(format!("nvf-preset-editor-clean-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("look.toml");
        std::fs::write(&file, "format = 1\nname = \"Look\"\nexposure = 0.5\n").unwrap();
        let loaded = crate::tone_presets::read_dir_with_sources(&dir);
        let mut app = app();
        app.insert_resource(TonePresets { presets: loaded.presets, sources: loaded.sources, ..Default::default() });
        assert!(app.world_mut().resource_mut::<TonePresets>().pick("Look"));
        press(&mut app, KeyCode::F10);
        // Dragged away and back: no draft.
        edit_exposure(&mut app, 1.0);
        assert!(app.world().resource::<TonePresets>().draft.is_some());
        edit_exposure(&mut app, 0.5);
        assert!(app.world().resource::<TonePresets>().draft.is_none());
        // A clean draft left some other way goes at the close.
        let base = app.world().resource::<TonePresets>().active_preset();
        app.world_mut().resource_mut::<TonePresets>().draft = Some(base);
        press(&mut app, KeyCode::Escape);
        assert!(!open(&app) && app.world().resource::<TonePresets>().draft.is_none());
        std::fs::write(&file, "format = 1\nname = \"Look\"\nexposure = 1.25\ncontrast = 1.1\n").unwrap();
        let reloaded = app.world_mut().resource_mut::<TonePresets>().reload_active_from_disk();
        assert!(matches!(reloaded, crate::tone_presets::ReloadOutcome::Reloaded { .. }), "{reloaded:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_makes_the_new_preset_active() {
        let dir = std::env::temp_dir().join(format!("nvf-preset-editor-mod-dup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = app();
        app.world_mut().resource_mut::<PresetEditor>().dir = Some(dir.clone());
        press(&mut app, KeyCode::F10);
        edit_exposure(&mut app, 0.4);
        ask(&mut app, Intent::AskName);
        ask(&mut app, Intent::Duplicate("My Mojave".into()));
        let s = app.world().resource::<TonePresets>();
        assert_eq!(s.active, "My Mojave");
        assert!(s.draft.is_none() && s.active_preset_ref().exposure == 0.4);
        assert_eq!(app.world().resource::<PresetEditor>().modal, Modal::None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_on_a_built_in_preset_offers_duplicate() {
        // #7667: Save on a built-in preset writes nothing and opens the notice; its
        // Duplicate goes on to the name dialog, which keeps the edits as a new preset.
        let dir = std::env::temp_dir().join(format!("nvf-preset-editor-mod-builtin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = app();
        app.world_mut().resource_mut::<PresetEditor>().dir = Some(dir.clone());
        press(&mut app, KeyCode::F10);
        edit_exposure(&mut app, 0.7);
        ask(&mut app, Intent::Save);
        let e = app.world().resource::<PresetEditor>();
        assert_eq!(e.modal, Modal::BuiltIn);
        assert!(e.status.is_none(), "the notice says it, not the status line");
        assert!(app.world().resource::<TonePresets>().draft.is_some(), "the edits are kept");
        ask(&mut app, Intent::Back);
        assert_eq!(app.world().resource::<PresetEditor>().modal, Modal::None, "Cancel leaves the draft as it was");
        assert!(app.world().resource::<TonePresets>().draft.is_some());
        ask(&mut app, Intent::Save);
        ask(&mut app, Intent::AskName);
        assert_eq!(app.world().resource::<PresetEditor>().modal, Modal::Name);
        ask(&mut app, Intent::Duplicate("Kept Look".into()));
        let s = app.world().resource::<TonePresets>();
        assert_eq!(s.active, "Kept Look");
        assert!(s.draft.is_none() && s.active_preset_ref().exposure == 0.7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_some_refusals_say_so_on_screen() {
        use bevy::ecs::system::SystemState;
        let mut world = World::new();
        world.insert_resource(State::new(PlayState::Playing));
        world.insert_resource(nvf_play::after_combat::AfterCombat { fighting: true, quiet: 0.0 });
        let mut sys = SystemState::<Screen>::new(&mut world);
        let live = LiveTool::default();
        assert_eq!(sys.get(&world).unwrap().taken_by(&live), Some(Taken { why: "a fight", tell: true }));
        world.insert_resource(nvf_play::bindings::KeyboardCapture(true));
        assert!(sys.get(&world).unwrap().taken_by(&live).is_some_and(|t| !t.tell), "a text field has the keys");
        world.insert_resource(nvf_play::bindings::KeyboardCapture(false));
        world.insert_resource(State::new(PlayState::Dialogue));
        assert!(sys.get(&world).unwrap().taken_by(&live).is_some_and(|t| !t.tell), "a conversation");
        world.insert_resource(State::new(PlayState::Playing));
        world.insert_resource(nvf_play::after_combat::AfterCombat::default());
        assert_eq!(sys.get(&world).unwrap().taken_by(&live), None);
    }

    #[test]
    fn the_tabs_are_one_table() {
        let mut keys: Vec<&str> = TABS.iter().flat_map(|&t| rows(t)).map(|r| r.key).collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n, "every key on one tab only");
        assert_eq!(n, 6 + 12 + 3 + 4);
        assert_eq!(rows(Tab::Grading).iter().filter(|r| r.heading.is_some()).count(), 3);
        assert_eq!(TABS.map(Tab::key), ["tone", "grading", "bloom", "post"]);
    }

    #[test]
    fn preview_hour_scrubs_outdoors_and_always_restores_on_close_or_interrupt() {
        let mut app = app();
        let mut sky = SkyState::default();
        sky.hour = 12.5;
        sky.clock_running = true;
        sky.days_passed = 4.0;
        app.insert_resource(sky);

        // Open editor and scrub preview hour to sunset, then night.
        press(&mut app, KeyCode::F10);
        ask(&mut app, Intent::PreviewHour { hour: 18.5, log: true });
        {
            let sky = app.world().resource::<SkyState>();
            assert!(sky.is_previewing_hour());
            assert_eq!(sky.hour, 18.5);
            assert_eq!(sky.preview_saved_hour(), Some(12.5));
            assert!(!sky.clock_running);
        }
        ask(&mut app, Intent::PreviewHour { hour: 23.0, log: false });
        assert_eq!(app.world().resource::<SkyState>().hour, 23.0);

        // Explicit reset restores clock while keeping the editor open.
        ask(&mut app, Intent::ResetPreviewHour);
        assert!(open(&app));
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 12.5);
        assert!(app.world().resource::<SkyState>().clock_running);

        // Plain close (Esc) restores clock.
        ask(&mut app, Intent::PreviewHour { hour: 19.25, log: false });
        assert_eq!(app.world().resource::<SkyState>().hour, 19.25);
        press(&mut app, KeyCode::Escape);
        assert!(!open(&app));
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 12.5);

        // Forced close (dialogue taking the screen) restores clock even while draft is kept.
        press(&mut app, KeyCode::F10);
        edit_exposure(&mut app, 0.5);
        ask(&mut app, Intent::PreviewHour { hour: 6.25, log: false });
        app.insert_resource(State::new(PlayState::Dialogue));
        app.update();
        assert!(!open(&app));
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 12.5);
        assert!(app.world().resource::<TonePresets>().is_dirty(), "draft is kept while clock restores");

        // Discard-and-close restores both draft and clock.
        app.insert_resource(State::new(PlayState::Playing));
        press(&mut app, KeyCode::F10);
        ask(&mut app, Intent::PreviewHour { hour: 21.0, log: false });
        ask(&mut app, Intent::Discard);
        assert!(!open(&app));
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 12.5);
        assert!(!app.world().resource::<TonePresets>().is_dirty());

        // Indoors ignores preview hour requests and leaves hour untouched.
        press(&mut app, KeyCode::F10);
        app.world_mut().resource_mut::<SkyState>().set_interior(Some(fnv_world::lighting::CellLighting::default()));
        ask(&mut app, Intent::PreviewHour { hour: 18.0, log: true });
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 12.5);
    }

    #[test]
    fn editor_opens_and_closes_over_photo_mode_without_losing_photo_mode() {
        let mut app = app();
        let mut sky = SkyState::default();
        sky.hour = 14.0;
        sky.clock_running = true;
        app.insert_resource(sky);
        // Solo Photo Mode holds the world via PlayState::Menu.
        app.insert_resource(State::new(PlayState::Menu));
        let mut photo = nvf_play_photo::photo_mode::PhotoMode::default();
        photo.on = true;
        photo.active = true;
        app.insert_resource(photo);

        press(&mut app, KeyCode::F10);
        assert!(open(&app), "editor opens over solo Photo Mode");
        assert!(app.world().resource::<LiveTool>().is_open());
        assert!(app.world().resource::<ToolPanel>().open);
        assert!(app.world().resource::<nvf_play_photo::photo_mode::PhotoMode>().on);

        // Live edits and outdoor Preview Hour work inside solo Photo Mode.
        edit_exposure(&mut app, 0.85);
        ask(&mut app, Intent::PreviewHour { hour: 19.5, log: false });
        assert_eq!(app.world().resource::<TonePresets>().active_preset_ref().exposure, 0.85);
        assert_eq!(app.world().resource::<SkyState>().hour, 19.5);

        // Esc with dirty edits asks before closing; Discard closes only the editor, restores
        // Preview Hour, holds LiveTool through the closing frame (so Photo Mode does not close
        // on the same Esc), and leaves Photo Mode open.
        press(&mut app, KeyCode::Escape);
        assert!(open(&app) && app.world().resource::<PresetEditor>().modal == Modal::CloseAsk);
        ask(&mut app, Intent::Discard);
        assert!(!open(&app));
        assert!(!app.world().resource::<ToolPanel>().open);
        assert!(app.world().resource::<LiveTool>().holds(), "closing frame keeps hold for Photo Mode Esc precedence");
        assert!(app.world().resource::<nvf_play_photo::photo_mode::PhotoMode>().on);
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 14.0);

        // Next frame releases the hold; clean Esc closes only the editor and holds LiveTool for that frame.
        app.update();
        assert!(!app.world().resource::<LiveTool>().holds());
        press(&mut app, KeyCode::F10);
        assert!(open(&app));
        press(&mut app, KeyCode::Escape);
        assert!(!open(&app));
        assert!(app.world().resource::<LiveTool>().holds());
        assert!(app.world().resource::<nvf_play_photo::photo_mode::PhotoMode>().on);

        // If Photo Mode closes while the editor is open, the editor closes cleanly, restores
        // Preview Hour, and preserves any dirty draft.
        app.update();
        press(&mut app, KeyCode::F10);
        edit_exposure(&mut app, -0.4);
        ask(&mut app, Intent::PreviewHour { hour: 6.5, log: false });
        app.world_mut().resource_mut::<nvf_play_photo::photo_mode::PhotoMode>().on = false;
        app.insert_resource(State::new(PlayState::Playing));
        app.update();
        assert!(!open(&app), "exiting Photo Mode closes an editor opened inside it");
        assert!(!app.world().resource::<ToolPanel>().open);
        assert!(!app.world().resource::<LiveTool>().is_open());
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 14.0);
        assert!(app.world().resource::<TonePresets>().is_dirty(), "dirty draft is preserved");
    }

    #[test]
    fn photo_mode_still_respects_blocked_states_and_coop_view_hold() {
        let mut app = app();
        let mut sky = SkyState::default();
        sky.hour = 11.0;
        app.insert_resource(sky);

        // PlayState::Menu without Photo Mode stays blocked.
        app.insert_resource(State::new(PlayState::Menu));
        press(&mut app, KeyCode::F10);
        assert!(!open(&app));

        // Photo Mode + pause menu, console, or combat stays blocked.
        let mut photo = nvf_play_photo::photo_mode::PhotoMode::default();
        photo.on = true;
        photo.active = true;
        app.insert_resource(photo);
        app.insert_resource(nvf_play::pause::Paused(true));
        press(&mut app, KeyCode::F10);
        assert!(!open(&app), "pause menu still blocks over Photo Mode");
        app.insert_resource(nvf_play::pause::Paused(false));
        app.insert_resource(nvf_play::after_combat::AfterCombat { fighting: true, quiet: 0.0 });
        press(&mut app, KeyCode::F10);
        assert!(!open(&app), "combat still blocks over Photo Mode");
        app.insert_resource(nvf_play::after_combat::AfterCombat::default());

        // Co-op Photo Mode allows opening the editor and editing presets, while ignoring
        // Preview Hour because co-op Photo Mode freezes the sky view.
        app.insert_resource(State::new(PlayState::Playing));
        let mut photo = nvf_play_photo::photo_mode::PhotoMode::default();
        photo.on = true;
        photo.active = true;
        photo.coop = true;
        app.insert_resource(photo);
        press(&mut app, KeyCode::F10);
        assert!(open(&app), "editor opens over co-op Photo Mode");
        ask(&mut app, Intent::PreviewHour { hour: 20.0, log: true });
        assert!(!app.world().resource::<SkyState>().is_previewing_hour());
        assert_eq!(app.world().resource::<SkyState>().hour, 11.0);
    }
}
