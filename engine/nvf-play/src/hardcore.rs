//! Hardcore mode as a switch of the settings page's Gameplay group (kept in
//! `NVForever.ini` as every row is) [owner 2026-10-25]. The rules are `fnv_game::needs`'s
//! (`Game::set_hardcore`: turning it off clears the needs and their stages' effects);
//! this keeps the switch and the running game agreeing each frame:
//!
//! - A flip of the switch is handed to the game (SetHardcore).
//! - The game changing it itself (a script's or the console's SetHardcore, a loaded save
//!   that has it set) moves the switch, so the page shows what the game plays by. That is
//!   the state of the game played, not the player's choice on the page: the INI keeps what
//!   it had ([`follow`]) [design]. As in the original, the loaded game's Hardcore mode goes
//!   on into a new game begun before the program is closed, until the opening asks
//!   (`crate::console_carry`) [observed: docs/spec-notes/console-toggles.md].
//! - A new game that never set it plays by the switch.

use crate::script::{with_world, ScriptState};
use crate::settings::{add_setting, keep_saved, Setting};
use crate::sim::SimState;
use bevy::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// The row's key.
pub(crate) const KEY: &str = "hardcore";

/// The switch, for the process: the settings page (and the INI) set it.
static ON: AtomicBool = AtomicBool::new(false);

/// Whether the switch is on.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Turn the switch on or off; the game takes it on its next frame.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub struct HardcorePlugin;

impl Plugin for HardcorePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, sync.in_set(crate::PlaySet::Input));
        add_setting(
            app,
            Setting {
                key: KEY,
                group: crate::pause::GROUP_MENUS,
                label: "Hardcore mode",
                note: "On: you need water, food and sleep, stimpaks heal over time, ammo has weight, crippled limbs need a doctor's bag or a doctor. Off: none of that.",
                switches: "",
                get: |_| on(),
                set: |_, v| set_on(v),
                slider: None,
            },
        );
    }
}

/// What to do this frame: the game's own setting (`None`: never set), what it plays by,
/// the switch, and what the switch and the game last agreed on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// They agree.
    Keep,
    /// The game set it itself: the switch follows.
    Follow(bool),
    /// The switch was flipped (or a new game never set it): hand it to the game.
    Hand(bool),
}

fn step(set: Option<bool>, plays: bool, switch: bool, agreed: Option<bool>) -> Step {
    match set {
        Some(g) if Some(g) != agreed && g != switch => Step::Follow(g),
        _ if plays == switch => Step::Keep,
        _ => Step::Hand(switch),
    }
}

/// The switch follows the game, for this run only: until the player changes the row on the
/// page, a change of another row does not write the game's state to the INI
/// ([`keep_saved`]).
pub(crate) fn follow(world: &mut World, on_now: bool) {
    keep_saved(world, KEY, on());
    set_on(on_now);
    if let Some(mut s) = world.get_resource_mut::<crate::console_carry::Switched>() {
        s.hardcore(on_now);
    }
}

/// Keep the switch and the running game agreeing (module notes), and log a change.
fn sync(mut commands: Commands, mut script: Option<ResMut<ScriptState>>, mut sim: ResMut<SimState>, mut agreed: Local<Option<bool>>) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    let switch = on();
    let (set, plays) = with_world(rt, &mut sim, |rt| (rt.game.player.hardcore, rt.game.hardcore()));
    match step(set, plays, switch, *agreed) {
        Step::Keep => *agreed = Some(switch),
        Step::Follow(g) => {
            commands.queue(move |world: &mut World| follow(world, g));
            *agreed = Some(g);
            info!("hardcore: the game turned Hardcore mode {}; the setting follows", if g { "on" } else { "off" });
        }
        Step::Hand(v) => {
            with_world(rt, &mut sim, |rt| rt.game.set_hardcore(v));
            *agreed = Some(v);
            info!("hardcore: Hardcore mode {}{}", if v { "on" } else { "off" }, if v { "" } else { ": needs cleared" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_and_the_game_follow_each_other() {
        // A new game that never set it, the switch off: nothing to do (no SetHardcore 0,
        // which would mark it as not always Hardcore).
        assert_eq!(step(None, false, false, None), Step::Keep);
        // The switch on for a new game: handed to it.
        assert_eq!(step(None, false, true, None), Step::Hand(true));
        // The switch flipped off after they agreed on on.
        assert_eq!(step(Some(true), true, false, Some(true)), Step::Hand(false));
        // A script's SetHardcore 1 with the switch off: the switch follows.
        assert_eq!(step(Some(true), true, false, Some(false)), Step::Follow(true));
        // A loaded save with Hardcore on, first frame: the save wins.
        assert_eq!(step(Some(true), true, false, None), Step::Follow(true));
        // Agreed.
        assert_eq!(step(Some(true), true, true, Some(true)), Step::Keep);
        // A new game (never set) after one played with the switch on: handed again.
        assert_eq!(step(None, false, true, Some(true)), Step::Hand(true));
    }

    /// A loaded save's Hardcore mode, on or off, is not saved with another row, so the next
    /// new game plays by what the player chose on the page; that choice is saved.
    #[test]
    fn the_games_own_mode_is_not_saved_with_another_row() {
        use crate::settings::{flip, Settings, SettingsFile, SECTION};
        #[derive(Resource, Default)]
        struct Other(bool);
        let dir = std::env::temp_dir().join(format!("nvf-hardcore-follow-{}", std::process::id()));
        let path = dir.join("NVForever.ini");
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = App::new();
        app.init_resource::<Other>().insert_resource(SettingsFile(Some(path.clone()))).add_plugins(HardcorePlugin);
        add_setting(
            &mut app,
            Setting { key: "other", group: "Test", label: "Row", note: "On: a row.", switches: "", get: |w| w.resource::<Other>().0, set: |w, on| w.resource_mut::<Other>().0 = on, slider: None },
        );
        let world = app.world_mut();
        let row = |world: &World, key| world.resource::<Settings>().index(key).unwrap();
        let (hardcore, other) = (row(world, KEY), row(world, "other"));
        let saved = || fnv_install::ini_get(&std::fs::read_to_string(&path).unwrap(), SECTION, KEY);
        let was = on();
        set_on(false);
        // A Hardcore save with the switch off.
        follow(world, true);
        flip(world, other);
        assert!(on(), "the page shows what the game plays by");
        assert_eq!(saved().as_deref(), Some("0"));
        // The player's own change is saved: off, then on.
        assert_eq!(flip(world, hardcore), Some(false));
        assert_eq!(flip(world, hardcore), Some(true));
        assert_eq!(saved().as_deref(), Some("1"));
        // A save with it off, then: his choice for new games stays.
        follow(world, false);
        flip(world, other);
        assert!(!on());
        assert_eq!(saved().as_deref(), Some("1"));
        set_on(was);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
