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

pub(crate) fn install(app: &mut App) {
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
                cancelling_chargen = matches!(screen.as_str(), "chargen_race" | "birthsign" | "class");
                commands.queue(move |world: &mut World| close_capture(world, screen));
                closing = true;
                return;
            }
        }
        let (_, step) = steps.pop_front().unwrap();
        info!("Oblivion capture at {now:.2}s: {step:?}");
        if let Capture::Ui(screen) = &step {
            if screen != "close" {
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

fn close_capture(world: &mut World, screen: String) {
    use crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay;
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
        "chargen_race" | "birthsign" | "class" => {
            // Chargen handles Escape as cancel, without applying the selection.
            let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
            keys.press(KeyCode::Escape);
            keys.release(KeyCode::Escape);
        }
        _ => {
            if let Some(mut overlay) = world.get_resource_mut::<OblivionSubmenuOverlay>() {
                overlay.parent = None;
                overlay.close();
            }
        }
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
        Capture::Goto(at, angles) => {
            let mut free = world.resource_mut::<nvf_play::free_cam::FreeCam>();
            if free.on {
                free.pos = nvf_play::space::to_bevy(at);
                if let Some((heading, pitch)) = angles {
                    free.yaw = -heading;
                    free.pitch = pitch;
                }
                return;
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
                "chargen_race" | "birthsign" | "class" => {
                    let kind = match screen.as_str() {
                        "class" => OblivionMenuKind::ClassMenu,
                        "birthsign" => OblivionMenuKind::BirthsignMenu,
                        _ => OblivionMenuKind::RaceMenu,
                    };
                    if let Some(rt) = world.resource_mut::<nvf_play::script::ScriptState>().rt.as_mut() {
                        enqueue_oblivion_menu(&mut rt.game, kind);
                    }
                    return;
                }
                "close" => return,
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
/// `training`, `levelup`, `race_only`, `main_menu`). Strictly gated on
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
                | "levelup"
                | "race_only" | "birthsign" | "class" | "sewer_review" | "long_toast"
                | "main_menu"
        );
        if handled {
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
) {
    if aid.pending.is_empty() {
        return;
    }
    let Some(now) = time.world_secs() else { return };
    let mut fired = 0usize;
    let fallback_actor = |sim: Option<&SimState>| -> (FormId, String) {
        let vid = FormId(0x0002_A7E2);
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
            "local_map" => {
                if let Some(ms) = menu_state.as_deref_mut() {
                    crate::oblivion_menu::journal_map::set_journal_sub_tab(
                        crate::oblivion_menu::journal_map::JournalSubTab::LocalMap,
                    );
                    ms.map_mode = crate::oblivion_menu::journal_map::MapMode::Local;
                    ms.pending_tab = Some(crate::oblivion_menu::OblivionTab::JournalMap);
                    ms.set_tab(crate::oblivion_menu::OblivionTab::JournalMap);
                    open_inv.write(nvf_play::menu::OpenInventory);
                }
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
                let (actor, name) = fallback_actor(sim.as_deref());
                open_sub.write(
                    crate::oblivion_menu::live_submenus::OpenOblivionSubmenu::SpellPurchase {
                        actor,
                        name,
                    },
                );
            }
            "training" => {
                let (actor, name) = fallback_actor(sim.as_deref());
                open_sub.write(
                    crate::oblivion_menu::live_submenus::OpenOblivionSubmenu::Training {
                        actor,
                        name,
                    },
                );
            }
            "levelup" => {
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    rt.game.menu = Some(fnv_game::game::menus::LEVEL_UP);
                }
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
