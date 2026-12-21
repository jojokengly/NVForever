//! Extracted Native Oblivion capture script driver, desktop UI test aid, and functional probe wiring.
//!
//! Moved out of `nvf-play/src/test_aid.rs` into `nvf-oblivion`.

use bevy::prelude::*;
use bevy::render::view::screenshot::Screenshot;
use fnv_sim::FormId;
use nvf_play::phys::PhysState;
use nvf_play::player::Player;
use nvf_play::script::{Capture, OblivionCaptureSteps};
use nvf_play::sim::SimState;
use bevy::render::view::screenshot::save_to_disk;
use nvf_play::PlaySet;
use std::path::PathBuf;


#[derive(Resource, Default)]
pub(crate) struct ClassPreview(pub Option<String>);

fn loading_art(key: &str) -> Option<String> {
    let key = key.strip_prefix("loading:")?;
    let file = match key {
        "36" | "036" => "load_anvil_street",
        "37" | "037" => "load_bruma",
        "38" | "038" => "load_cave",
        "39" | "039" => "load_goblins",
        "40" | "040" => "load_zombie",
        "41" | "041" => "load_in_game_default",
        other => other.rsplit(['/', '\\']).next()?.trim_end_matches(".dds"),
    };
    (file.starts_with("load_") && file.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| format!(r"textures\menus\loading\{file}.dds"))
}

pub(crate) fn shared_selector(key: &str) -> bool {
    matches!(key, "close" | "local_map" | "map_local" | "class_custom" | "class_spec"
        | "class_attributes" | "class_skills" | "knights") || loading_art(key).is_some()
}

#[test]
fn capture_art_paths() {
    assert_eq!(loading_art("loading:036"), loading_art("loading:textures/menus/loading/load_anvil_street.dds"));
    assert!(loading_art("loading:../unknown").is_none());
    assert!(shared_selector("map_local"));
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<ClassPreview>();
    crate::oblivion_functional_probe::install(app);
    setup_obl_desktop_ui_aid(app);
    if let Some(pending) = app.world_mut().remove_resource::<OblivionCaptureSteps>() {
        install_captures(app, pending.0);
    }
}

pub(crate) fn install_captures(app: &mut App, steps: Vec<(f32, Capture)>) {
    let mut steps = std::collections::VecDeque::from(steps);
    let mut previous: Option<String> = None;
    let mut closing = false;
    let mut cancelling_chargen = false;
    // One step per frame even if streaming made several overdue. Let native
    // menu exit systems clean up before asking for the next overlay.
    let drive = move |time: nvf_play::pause::AidTime,
                      console: Res<nvf_play::console::ConsoleAid>,
                      state: Res<State<nvf_play::PlayState>>,
                      mut commands: Commands| {
        let Some(now) = time.world_secs() else { return };
        if console.capture_pending() || *state.get() == nvf_play::PlayState::Loading {
            return;
        }
        if closing {
            // The same Escape that cancels chargen can also reach the pause
            // handler in PlaySet::Ui. Resume after that frame's state transition.
            if std::mem::take(&mut cancelling_chargen) {
                commands.queue(nvf_play::pause::close_pause);
            }
            closing = false;
            return;
        }
        let Some((at, step)) = steps.front() else { return };
        if now < *at {
            return;
        }
        if matches!(step, Capture::Ui(_)) {
            if let Some(screen) = previous.take() {
                cancelling_chargen = matches!(screen.as_str(), "chargen_race" | "birthsign" | "class") || screen.starts_with("class_");
                commands.queue(move |world: &mut World| close_capture(world, screen));
                closing = true;
                return;
            }
        }
        let (_, step) = steps.pop_front().unwrap();
        info!("Oblivion capture at {now:.2}s: {step:?}");
        if let Capture::Ui(screen) = &step {
            if screen != "close" && !screen.starts_with("enable_ref:") {
                previous = Some(screen.clone());
            }
        }
        commands.queue(move |world: &mut World| dispatch_capture(world, step));
    };
    app.add_systems(
        Update,
        drive.in_set(PlaySet::Input).run_if(nvf_assets::data::oblivion_game),
    );
}

#[derive(Resource)]
struct LoanedLockpick;

#[derive(Resource)]
struct CaptureLight(Entity);

fn close_capture(world: &mut World, screen: String) {
    if let Some(mut preview) = world.get_resource_mut::<ClassPreview>() {
        preview.0 = None;
    }
    if screen == "close" {
        if let Some(mut menu) = world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>() {
            menu.pending_tab = None;
        }
        crate::oblivion_functional_probe::close_all_menus(world);
        return;
    }
    use crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay;
    if let Some(mut overlay) = world.get_resource_mut::<OblivionSubmenuOverlay>() {
        overlay.parent = None;
        overlay.close();
    }
    world.write_message(nvf_play::menu::MenuInput(nvf_play::menu::model::Command::Close));
    match screen.as_str() {
        "pause" => nvf_play::pause::close_pause(world),
        "wait" | "lockpick" => {
            if screen == "lockpick" && world.remove_resource::<LoanedLockpick>().is_some() {
                let _ = world.resource_mut::<SimState>().world.remove_item(
                    FormId::PLAYER_REF, fnv_game::lockpick::BOBBY_PIN, 1,
                );
            }
            world
                .resource_mut::<NextState<nvf_play::PlayState>>()
                .set(nvf_play::PlayState::Playing);
        }
        "chargen_race" | "birthsign" | "class" | "class_custom" | "class_spec" | "class_attributes" | "class_skills" => {
            // Chargen handles Escape as cancel, without applying the selection.
            let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
            keys.press(KeyCode::Escape);
            keys.release(KeyCode::Escape);
        }
        _ => {}
    }
}

pub(crate) fn dispatch_capture(world: &mut World, step: Capture) {
    use crate::oblivion_menu::live_submenus::OpenOblivionSubmenu as Open;
    use fnv_game::oblivion_chargen::{enqueue_oblivion_menu, OblivionMenuKind};
    match step {
        Capture::Proof(id) => {
            if let Some(mut q) =
                world.get_resource_mut::<crate::oblivion_functional_probe::OblivionFunctionalProbeQueue>()
            {
                q.pending_ids.push(id);
            }
        }
        Capture::Console(line) => world.resource_mut::<nvf_play::console::ConsoleAid>().capture_line(line),
        Capture::Shot(path) => {
            let path = PathBuf::from(path);
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                let _ = std::fs::create_dir_all(dir);
            }
            world.spawn(Screenshot::primary_window()).observe(save_to_disk(path));
        }
        Capture::Goto(mut at, angles) => {
            let mut free = world.resource_mut::<nvf_play::free_cam::FreeCam>();
            if free.on {
                free.pos = nvf_play::space::to_bevy(at);
                if let Some((heading, pitch)) = angles {
                    free.yaw = -heading;
                    free.pitch = pitch;
                }
                return;
            }
            // Manifest poses are optical centers, while scripted goto normally takes feet.
            if std::env::var_os("NVF_PLAY_TEST_GOTO_EYE").is_some() {
                if let Some(light) = world.remove_resource::<CaptureLight>() {
                    let _ = world.despawn(light.0);
                }
                if std::env::var("NVF_PLAY_TEST_FILL_POSES").is_ok_and(|poses| {
                    poses.split(';').any(|pose| pose == format!("{:.0}:{:.0}:{:.0}", at[0], at[1], at[2]))
                }) {
                    let entity = world.spawn((PointLight {
                        intensity: 18000.0 / bevy::camera::Exposure::default().exposure(),
                        range: 480.0, ..default()
                    }, Transform::from_translation(nvf_play::space::to_bevy(at)))).id();
                    world.insert_resource(CaptureLight(entity));
                }
                at[2] -= world.resource::<Player>().eye_height;
            }
            let phys = &mut *world.resource_mut::<PhysState>();
            if let Some(body) = phys.player.as_mut() {
                phys.world.place_character(body, at);
                phys.prev_feet = at;
            }
            let mut player = world.resource_mut::<Player>();
            player.feet = at;
            if let Some((heading, pitch)) = angles {
                (player.heading, player.pitch) = (heading, pitch);
            }
        }
        Capture::Ui(screen) if screen.starts_with("enable_ref:") => {
            if let Ok(id) = u32::from_str_radix(&screen[11..], 16) {
                if let Err(err) = world.resource_mut::<SimState>().world.set_enabled(FormId(id), true) {
                    warn!("Capture enable {id:08X} failed: {err:?}");
                } else {
                    world.write_message(nvf_play::RefChanged::new(id));
                }
            }
        }
        Capture::Ui(screen) => {
            let menu = match screen.as_str() {
                "enchanting" => Open::Enchanting { sigil_stone: None },
                "spellmaking" => Open::Spellmaking,
                "alchemy" => Open::Alchemy {
                    mortar_tier: "Apprentice".into(),
                },
                "repair" => Open::Repair {
                    actor: None,
                    name: "Repair".into(),
                },
                "loading" => Open::Loading(default()),
                "wait" => {
                    world.write_message(nvf_play::wait::OpenWait {
                        sleep: Some(false),
                        unchecked: true,
                        hours: None,
                    });
                    return;
                }
                "lockpick" => {
                    // A fresh game has no picks. Lend one for this practice session only.
                    let pin = fnv_game::lockpick::BOBBY_PIN;
                    let sim = &mut world.resource_mut::<SimState>().world;
                    if sim.item_count(FormId::PLAYER_REF, pin).unwrap_or(0) == 0
                        && sim.add_item(FormId::PLAYER_REF, pin, 1).is_ok()
                    {
                        world.insert_resource(LoanedLockpick);
                    }
                    world.resource_mut::<nvf_play::lockpick::PracticeLock>().0 = Some(fnv_game::lockpick::Level::Average);
                    return;
                }
                "pause" => {
                    world.resource_mut::<nvf_play::pause::Paused>().0 = true;
                    world
                        .resource_mut::<NextState<nvf_play::PlayState>>()
                        .set(nvf_play::PlayState::Menu);
                    return;
                }
                "chargen_race" | "birthsign" | "class" | "class_custom" | "class_spec" | "class_attributes" | "class_skills" => {
                    world.resource_mut::<ClassPreview>().0 = screen.starts_with("class_").then(|| screen.clone());
                    let kind = match screen.as_str() {
                        "class_custom" | "class_spec" | "class_attributes" | "class_skills" | "class" => OblivionMenuKind::ClassMenu,
                        "birthsign" => OblivionMenuKind::BirthsignMenu,
                        _ => OblivionMenuKind::RaceMenu,
                    };
                    if let Some(rt) = world.resource_mut::<nvf_play::script::ScriptState>().rt.as_mut() {
                        enqueue_oblivion_menu(&mut rt.game, kind);
                    }
                    return;
                }
                "close" => return close_capture(world, screen),
                "local_map" | "map_local" => {
                    use crate::oblivion_menu::{journal_map, OblivionMenuState, OblivionTab};
                    let mut ms = world.resource_mut::<OblivionMenuState>();
                    journal_map::set_journal_sub_tab(journal_map::JournalSubTab::LocalMap);
                    ms.map_mode = journal_map::MapMode::Local;
                    ms.pending_tab = Some(OblivionTab::JournalMap);
                    ms.set_tab(OblivionTab::JournalMap);
                    ms.bump();
                    world.write_message(nvf_play::menu::OpenInventory);
                    return;
                }
                "knights" => Open::QuestUpdated(crate::oblivion_menu::submenus::QuestUpdatedPopupView {
                    quest_title: "Pilgrimage".into(),
                    body: "Knights of the Nine".into(),
                    date_label: String::new(),
                    icon_path: Some(r"textures\menus\icons\ndquest\iconndivines.dds".into()),
                }),
                key if loading_art(key).is_some() => Open::Loading(crate::oblivion_menu::submenus::LoadingScreenView {
                    art_path: loading_art(key), progress: 0.62, ..default()
                }),
                _ => {
                    warn!("unknown OBL_UI screen {screen}");
                    return;
                }
            };
            world.write_message(menu);
        }
    }
}

/// Desktop-owned `NVF_PLAY_TEST_OBL_UI` trigger queue for deterministic Wave 17
/// reference captures (`alchemy`, `local_map`, `active_effects`, `spell_buy`,
/// `training`, `race_only`, `main_menu`). Strictly gated on
/// `nvf_assets::data::oblivion_game()` so FNV/TTW runs are unaffected.
#[derive(Resource, Default)]
struct OblDesktopUiAid {
    pending: Vec<(f32, String)>,
}

fn setup_obl_desktop_ui_aid(app: &mut App) {
    let Ok(raw) = std::env::var("NVF_PLAY_TEST_OBL_UI") else {
        return;
    };
    let mut pending = Vec::new();
    for part in raw.split(',') {
        let Some((t_str, screen)) = part.trim().split_once(':') else {
            continue;
        };
        let key = screen.trim().to_ascii_lowercase();
        let handled = matches!(
            key.as_str(),
            "alchemy"
                | "local_map"
                | "active_effects"
                | "spell_buy"
                | "training"
                | "race_only" | "birthsign" | "class" | "sewer_review" | "long_toast"
                | "main_menu"
        );
        if handled || shared_selector(&key) {
            if let Ok(secs) = t_str.trim().parse::<f32>() {
                if secs.is_finite() && secs >= 0.0 {
                    pending.push((secs, key));
                }
            }
        }
    }
    if pending.is_empty() {
        return;
    }
    pending.sort_by(|a, b| a.0.total_cmp(&b.0));
    app.insert_resource(OblDesktopUiAid { pending })
    .add_systems(
        Update,
        run_obl_desktop_ui_aid
            .run_if(nvf_assets::data::oblivion_game)
            .in_set(PlaySet::Ui),
    );
}

#[allow(clippy::too_many_arguments)]
fn run_obl_desktop_ui_aid(
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    mut commands: Commands,
    time: nvf_play::pause::AidTime,
    mut aid: ResMut<OblDesktopUiAid>,
    mut menu_state: Option<ResMut<crate::oblivion_menu::OblivionMenuState>>,
    mut open_inv: MessageWriter<nvf_play::menu::OpenInventory>,
    mut open_sub: MessageWriter<crate::oblivion_menu::live_submenus::OpenOblivionSubmenu>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    sim: Option<Res<SimState>>,
    mut cache: ResMut<crate::oblivion_menu::OblivionMenuCache>,
    play: Option<Res<nvf_play::PlayWorld>>,
) {
    if aid.pending.is_empty() {
        return;
    }
    let Some(now) = time.world_secs() else { return };
    let mut fired = 0usize;
    if aid.pending.iter().any(|(at, key)| *at <= now && matches!(key.as_str(), "spell_buy" | "alchemy")) {
        cache.ensure_loaded(play.as_deref());
    }
    let fallback_actor = |script: Option<&nvf_play::script::ScriptState>, training: bool, sim: Option<&SimState>| -> (FormId, String) {
        let selected = script.and_then(|s| s.rt.as_ref()).and_then(|rt| {
            let g = &rt.game;
            g.data.actors.iter().filter_map(|(&base, def)| {
                let actor = g.world.placed.first_of_base(base)?;
                if def.sig != *b"NPC_" || !g.world.is_enabled(actor).unwrap_or(false) {
                    return None;
                }
                let score = if training {
                    usize::from(g.services(actor) & fnv_game::services::TRAINING != 0)
                } else {
                    def.spells.iter().filter(|sid| cache.magic.spells.contains_key(sid)).count()
                };
                if score == 0 {
                    return None;
                }
                // [design] Prefer placed spell merchants from the installed TES4 index.
                let vendor = matches!(actor.0, 0x1fbac | 0x1d214 | 0x234dc | 0x293e8 | 0x2cb2e | 0x314e5);
                let name = sim?.ref_name(Some(g), actor.0)?.into_owned();
                (!name.is_empty()).then_some((vendor, score, actor.0, name))
            }).max()
        });
        if let Some((_, _, id, name)) = selected {
            return (FormId(id), name);
        }
        let vid = FormId(0x0001_D15B);
        let name = sim
            .and_then(|s| s.name(vid).map(|n| n.into_owned()))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "Velus Hosidius".to_string());
        (vid, name)
    };
    for (secs, screen) in aid.pending.clone() {
        if now < secs {
            break;
        }
        fired += 1;
        info!(
            "test aid NVF_PLAY_TEST_OBL_UI (desktop): opening '{screen}' at {:.2}s",
            now
        );
        match screen.as_str() {
            "alchemy" => {
                open_sub.write(
                    crate::oblivion_menu::live_submenus::OpenOblivionSubmenu::Alchemy {
                        mortar_tier: "Apprentice".to_string(),
                    },
                );
            }
            key if shared_selector(key) => {
                commands.queue(move |world: &mut World| dispatch_capture(world, Capture::Ui(screen)));
            }
            "active_effects" => {
                if let Some(ms) = menu_state.as_deref_mut() {
                    ms.magic_filter =
                        crate::oblivion_menu::magic::MagicFilter::ActiveEffects;
                    ms.magic_selected = 0;
                    ms.pending_tab = Some(crate::oblivion_menu::OblivionTab::Magic);
                    ms.set_tab(crate::oblivion_menu::OblivionTab::Magic);
                    open_inv.write(nvf_play::menu::OpenInventory);
                }
            }
            "spell_buy" => {
                let (actor, name) = fallback_actor(script.as_deref(), screen == "training", sim.as_deref());
                open_sub.write(
                    crate::oblivion_menu::live_submenus::OpenOblivionSubmenu::SpellPurchase {
                        actor,
                        name,
                    },
                );
            }
            "training" => {
                let (actor, name) = fallback_actor(script.as_deref(), screen == "training", sim.as_deref());
                open_sub.write(
                    crate::oblivion_menu::live_submenus::OpenOblivionSubmenu::Training {
                        actor,
                        name,
                    },
                );
            }
            "long_toast" => {
                if let Some(queue) = corner.as_deref_mut() {
                    queue.show_now(nvf_play::script_events::Note {
                        text: "Quest Updated: Deliver the Amulet of Kings to Jauffre at Weynon Priory and tell him what happened in the Imperial Prison.".into(),
                        seconds: Some(6.0),
                        ..default()
                    });
                }
            }
            "race_only" | "birthsign" | "class" | "sewer_review" => {
                use fnv_game::oblivion_chargen::OblivionMenuKind;
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let kind = match screen.as_str() {
                        "birthsign" => OblivionMenuKind::BirthsignMenu,
                        "class" => OblivionMenuKind::ClassMenu,
                        "sewer_review" => OblivionMenuKind::SewerExitReview,
                        _ => OblivionMenuKind::RaceMenu,
                    };
                    let _ = fnv_game::oblivion_chargen::enqueue_oblivion_menu(&mut rt.game, kind);
                }
            }
            "main_menu" => {
                commands.insert_resource(nvf_play::main_menu::MainMenuStart);
            }
            _ => {}
        }
    }
    if fired > 0 {
        aid.pending.drain(0..fired);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scripted_local_map_and_close() {
        use super::*;
        use crate::oblivion_menu::{journal_map::MapMode, OblivionMenuState};
        let mut world = World::new();
        world.init_resource::<OblivionMenuState>();
        world.init_resource::<Messages<nvf_play::menu::OpenInventory>>();
        world.init_resource::<Messages<nvf_play::menu::MenuInput>>();
        world.insert_resource(NextState::Pending(nvf_play::PlayState::Menu));
        dispatch_capture(&mut world, Capture::Ui("map_local".into()));
        assert_eq!(world.resource::<OblivionMenuState>().map_mode, MapMode::Local);
        assert_eq!(crate::oblivion_menu::journal_map::current_journal_sub_tab(),
            crate::oblivion_menu::journal_map::JournalSubTab::LocalMap);
        dispatch_capture(&mut world, Capture::Ui("close".into()));
        assert!(matches!(world.resource::<NextState<nvf_play::PlayState>>(), NextState::Pending(nvf_play::PlayState::Playing)));
    }

    #[test]
    fn oblivion_capture_dispatches_ui_console_and_shot() {
        use super::*;
        use crate::oblivion_menu::live_submenus::OpenOblivionSubmenu;
        use nvf_play::script::parse_capture;
        let mut world = World::new();
        world.init_resource::<Messages<OpenOblivionSubmenu>>();
        world.init_resource::<nvf_play::console::ConsoleAid>();
        for item in ["1:OBL_UI enchanting", "2:TCL", "3:tfc", "4:SHOT View.png"] {
            let (_, step) = parse_capture(item).unwrap();
            dispatch_capture(&mut world, step);
        }
        assert!(matches!(
            world.resource_mut::<Messages<OpenOblivionSubmenu>>().drain().next(),
            Some(OpenOblivionSubmenu::Enchanting { sigil_stone: None })
        ));
        assert!(world.resource::<nvf_play::console::ConsoleAid>().capture_pending());
        assert_eq!(world.query::<&Screenshot>().iter(&world).count(), 1);
    }

    #[test]
    fn oblivion_capture_pose_and_command_order() {
        use super::*;
        use nvf_play::script::parse_capture;
        for (item, line) in [
            ("1:TCL", "tcl"),
            ("2:tfc", "tfc"),
            ("3:COC BrindleHome", "coc BrindleHome"),
        ] {
            assert_eq!(parse_capture(item).unwrap().1, Capture::Console(line.into()));
        }
        assert_eq!(
            parse_capture("4:shot:C:/a b.png").unwrap().1,
            Capture::Shot("C:/a b.png".into())
        );
        assert!(parse_capture("NaN:tcl").is_none());
        assert!(parse_capture("4:goto 1 2 NaN").is_none());
        assert!(parse_capture("5:close").is_none());
        let mut world = World::new();
        world.init_resource::<nvf_play::free_cam::FreeCam>();
        world.resource_mut::<nvf_play::free_cam::FreeCam>().on = true;
        dispatch_capture(&mut world, parse_capture("6:GOTO:1:2:350:90:-20").unwrap().1);
        let cam = world.resource::<nvf_play::free_cam::FreeCam>();
        assert_eq!(cam.pos, nvf_play::space::to_bevy([1., 2., 350.]));
        assert_eq!((cam.yaw, cam.pitch), (-90f32.to_radians(), -20f32.to_radians()));
    }

    #[test]
    fn obl_ui_aid_waits_for_aid_time_world_secs_before_firing() {
        use super::*;
        use crate::oblivion_menu::live_submenus::OpenOblivionSubmenu;
        use nvf_play::pause::{PlayClock, WorldAidClock};
        use std::time::Duration;

        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<PlayClock>()
            .init_resource::<crate::oblivion_menu::OblivionMenuCache>()
            .insert_resource(WorldAidClock::waiting_ready())
            .init_resource::<Messages<OpenOblivionSubmenu>>()
            .init_resource::<Messages<nvf_play::menu::OpenInventory>>()
            .insert_resource(OblDesktopUiAid {
                pending: vec![(2.0, "alchemy".to_string())],
            })
            .add_systems(Update, run_obl_desktop_ui_aid);

        // Advance virtual time well past 2.0s while WAIT_READY has not started AidTime.
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(10.0));
        app.update();
        assert_eq!(
            app.world().resource::<OblDesktopUiAid>().pending.len(),
            1,
            "NVF_PLAY_TEST_OBL_UI must not fire before AidTime::world_secs() starts"
        );
        assert!(app
            .world_mut()
            .resource_mut::<Messages<OpenOblivionSubmenu>>()
            .drain()
            .next()
            .is_none());

        // Mark world ready at 10.0s -> world_secs() starts from 0.0s. At +1.0s it still waits.
        app.world_mut().resource_mut::<WorldAidClock>().ready(10.0);
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(1.0));
        app.update();
        assert_eq!(app.world().resource::<OblDesktopUiAid>().pending.len(), 1);

        // At +2.5s post-ready, alchemy fires cleanly on the shared AidTime clock.
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(1.5));
        app.update();
        assert!(app.world().resource::<OblDesktopUiAid>().pending.is_empty());
        assert!(matches!(
            app.world_mut()
                .resource_mut::<Messages<OpenOblivionSubmenu>>()
                .drain()
                .next(),
            Some(OpenOblivionSubmenu::Alchemy { .. })
        ));
    }
}
