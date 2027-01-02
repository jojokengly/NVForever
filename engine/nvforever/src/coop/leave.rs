//! Ending a lobby [design].
//!
//! - **The host ends it** when it goes back to the main menu or quits the game, as well as
//!   with the lobby screen's Close ([`host_ends`]): it says goodbye to every guest
//!   (`nvf_coop::net`, the goodbye sent [`nvf_coop::net::BYE_COPIES`] times, as a hit is)
//!   and stops serving. The run that brings up the main menu does not host again, so the
//!   new-game world behind the menu never reaches a guest (the new run would take the
//!   lobby over and the guests would see a default Courier there).
//! - **A guest whose host ended the lobby** ([`guest_leaves`]), told so or after
//!   `nvf_coop::net::GRACE` without a word (the host's game stopped or the connection is
//!   gone): this game autosaves first. The save is the guest's own game with its
//!   character as it is now (`nvf_play::save::SoloBase`). Then it goes to the main menu,
//!   where a message box says [`ENDED_TEXT`] ([`tell_ended`]). Continue loads that save.
//!   The same words for a host that was lost [design: one line, to be worded
//!   separately later if wanted].
//! - **A guest that goes to the main menu itself** autosaves the same way before the
//!   hand-over to the menu's run ([`HoldLeave`], waited for by `crate::handoff`).
//! - **A guest that leaves the lobby from the lobby screen** (`LobbyRequest::Leave`) autosaves
//!   the same way and then loads that save: it is back in its own game, with the experience,
//!   level and perks it earned beside the host, and not in a copy of the host's world with
//!   no lobby [design].
//! - **A guest that quits the game, or loads another save**, autosaves the same way first
//!   ([`guest_exit_hold`] holds the quit, `guest_leaves` holds the load), then quits or loads
//!   that save [design]. A host's quit, and every game that is not a guest in the host's world,
//!   goes as before. A load is no leave for a guest the host let in by a lobby's code: the
//!   lobby goes on after its autosave, and the run the load starts goes straight back to the
//!   host (`hand_over_on_load`, [`ends_lobby`]) [design: #5974, a quickload returns to the
//!   host's session].
//!   A guest still on its main menu, as split screen's player 2 picking its character there,
//!   also keeps the join on a load (the new run joins again), with no game of its own to
//!   save yet [design].
//! - **The window's X and Alt+F4** quit the same way ([`guest_close_hold`]): the window stays
//!   until the autosave is written, so the game still has one to draw and to take the save's
//!   picture from. A guest already on another way out (a load, the main menu, a host that
//!   ended the lobby) quits after the autosave under way. Whatever happens, the quit comes
//!   after [`EXIT_WAIT`], a loading screen that does not end included [design: #11276].
//! - **A staked darts or pool match** the session's end breaks off gives this player's stake
//!   back first (`nvf_play::coop_tables::Tables::over`): the autosave waits for that, so it is
//!   not written without those caps [design: #5457].
//! - **The autosave is not held up** by a Pip-Boy or a message box left open, a conversation
//!   or a script that turned saving off ([`nvf_play::save::LeaveSave`]): those would hold a
//!   leaving guest's save for the whole of [`SAVE_WAIT`] and the experience it earned would
//!   be lost. A loading screen is waited out, and its time does not count towards
//!   [`SAVE_WAIT`] [design]. A dead player is still not saved (the original reloads).
//!
//! Log: `co-op: the host ends the lobby (<why>)`, `co-op: the host ended the lobby:
//! autosaving this player's own game`, `co-op: autosaved (<path>): to the main menu`,
//! `co-op: the main menu says "<text>"`.

use super::*;
use fnv_util::words::tr_str;

/// What a guest is told at the main menu after its host ended the lobby [design]: the
/// English key, shown through `tr` when the box is made (`tell_ended`).
pub const ENDED_TEXT: &str = "Host has ended the lobby.";
/// Carries [`ENDED_TEXT`] into the main menu's run (`crate::handoff` keeps the variables).
pub const ENDED_ENV: &str = "NVF_COOP_ENDED";
/// Set when a lobby ends, so the main menu's run neither hosts nor joins.
pub const NO_LOBBY_ENV: &str = "NVF_COOP_NO_LOBBY";
/// The longest a leaving guest waits for its autosave (seconds, real time) [design].
pub(crate) const SAVE_WAIT: f64 = 10.0;
/// The longest a guest's quit is held in all, loading screens too (seconds, real time)
/// [design: a loading screen's length and the save's own wait].
pub(crate) const EXIT_WAIT: f64 = 60.0;

/// A guest's way out, while it saves.
#[derive(Default)]
pub(super) enum Leaving {
    #[default]
    No,
    /// The host ended the lobby: autosave, then the main menu with a message.
    Ended { since: f64, asked: bool },
    /// The player chose the main menu: autosave, then let the hand-over go on.
    Quit { since: f64, asked: bool },
    /// The player left the lobby from the lobby screen: autosave, then load that save.
    Left { since: f64, asked: bool },
    /// The player quit the game (at `quit`): autosave, then quit.
    Exit { since: f64, asked: bool, quit: f64 },
    /// The player loaded another save: autosave, then load that one.
    Load { since: f64, asked: bool, path: std::path::PathBuf },
}

/// Whether the hand-over to the main menu's run waits (`crate::handoff::leave`): while
/// this game is a guest in a host's world (`guest`), until its autosave is written or
/// given up (`saved`).
#[derive(Resource, Default)]
pub struct HoldLeave {
    pub guest: bool,
    pub saved: bool,
}

impl HoldLeave {
    pub fn holds(&self) -> bool {
        self.guest && !self.saved
    }
}

/// The host ends its lobby as it goes to the main menu or quits (module notes).
pub(super) fn host_ends(
    mut coop: ResMut<Coop>,
    (mut to_menu, mut exit): (MessageReader<nvf_play::pause::MainMenuRequest>, MessageReader<AppExit>),
) {
    let why = match (to_menu.read().last(), exit.read().last()) {
        (Some(_), _) => "back to the main menu",
        (_, Some(_)) => "the game quits",
        _ => return,
    };
    if coop.is_host() && coop.quiet_on_load {
        info!("co-op: this PC's lobby ends without a goodbye ({why}, for a load): player 2's game waits for the new run's");
        coop.stop_hosting();
    } else if coop.is_host() {
        info!("co-op: the host ends the lobby ({why}): the guests are told");
        coop.stop_hosting();
        std::env::set_var(NO_LOBBY_ENV, "1");
    }
}

/// The wait for a leaving guest's autosave (pure): where the wait began and whether it is
/// over. A loading screen starts it again, since a save is not made under one
/// ([`SAVE_WAIT`] counts from the screen's end) [design].
pub(super) fn wait(since: f64, now: f64, loading: bool) -> (f64, bool) {
    if loading {
        (now, false)
    } else {
        (since, now - since >= SAVE_WAIT)
    }
}

/// Whether a leaving guest goes on now: its autosave is written (`saved`), was waited for
/// long enough (`late`), or will never be (`dead`: a dead player's game is not saved, and
/// the autosave asked for is dropped).
fn goes_on(saved: bool, late: bool, dead: bool) -> bool {
    saved || late || dead
}

/// Whether a quit or a load of another save waits for the guest's autosave: only a guest
/// whose own game is kept (`SoloBase`) has one to save; a host, a game that is no guest and a
/// guest with nothing kept go as they always did. A guest on its main menu (`at_main_menu`)
/// is not in the host's world: split screen's player 2 picks its character there with a load
/// whose new run joins again (`crate::split`), so the load is no leave and goes as before.
pub(super) fn waits_for_autosave(is_guest: bool, own_game_kept: bool, at_main_menu: bool) -> bool {
    is_guest && own_game_kept && !at_main_menu
}

impl Leaving {
    /// The host ended the lobby while this guest was waiting to autosave for a load.
    /// Keep the autosave already in flight and use the normal lobby-ended transition.
    fn lobby_ended(&mut self, now: f64) -> bool {
        let (since, asked) = match self {
            Self::No => (now, false),
            Self::Load { since, asked, .. } => (*since, *asked),
            _ => return false,
        };
        *self = Self::Ended { since, asked };
        true
    }

    /// The player quits the game: false when it was quitting already. An autosave under way
    /// for another way out is kept, and the quit takes that one's place.
    fn quits(&mut self, now: f64) -> bool {
        let (since, asked) = match self {
            Self::Exit { .. } => return false,
            Self::No => (now, false),
            Self::Ended { since, asked } | Self::Quit { since, asked } | Self::Left { since, asked } | Self::Load { since, asked, .. } => (*since, *asked),
        };
        *self = Self::Exit { since, asked, quit: now };
        true
    }

    /// Whether a quit was held for [`EXIT_WAIT`]: it goes now, saved or not.
    fn held_too_long(&self, now: f64) -> bool {
        matches!(self, Self::Exit { quit, .. } if now - quit >= EXIT_WAIT)
    }
}

/// Whether the autosave waits for a staked match to give this player's caps back
/// (`stake_held`): only when the session ended under it. A player that leaves by itself
/// leaves the match too, and its stake with it.
fn holds_for_stake(leaving: &Leaving, stake_held: bool) -> bool {
    stake_held && matches!(leaving, Leaving::Ended { .. })
}

/// Whether a leaving guest's lobby ends once its autosave is written (`leaving`, before it
/// is taken): every way out but a load by a guest that joined by a lobby's code (`joined`),
/// whose new run joins the same lobby again (`hand_over_on_load`), so the host does not see
/// it leave and it is not sent to a run with no lobby. A real leave still autosaves and
/// checks out [design: #5990].
pub(super) fn ends_lobby(leaving: &Leaving, joined: bool) -> bool {
    !(matches!(leaving, Leaving::Load { .. }) && joined)
}

/// What a quit does in a lobby. Skipped before one, the readers may see the last frame's
/// main menu or quit request on the frame it opens: the game is leaving then anyway.
pub(super) fn add_quit_systems(app: &mut App) {
    use bevy::window::{close_when_requested, exit_on_all_closed, ExitSystems};
    app.add_systems(Last, guest_close_hold.before(close_when_requested).run_if(coop_runs))
        // After Bevy's exit for a closed window. In `ExitSystems`, so that all that comes
        // after those (the exit scripts, the crash report) never sees a quit that is held.
        .add_systems(Last, (host_ends, guest_exit_hold).chain().after(exit_on_all_closed).in_set(ExitSystems).run_if(coop_runs));
}

/// Whether this game is a guest whose quit waits for its autosave ([`waits_for_autosave`]),
/// or is on its way out already.
fn holds_quit(coop: &Coop, solo: Option<&nvf_play::save::SoloBase>, menu: Option<&nvf_play::main_menu::MainMenu>) -> bool {
    !matches!(coop.leaving, Leaving::No) || waits_for_autosave(coop.is_guest(), solo.is_some_and(|s| s.0.is_some()), super::at_main_menu(menu))
}

fn quit_after_autosave(coop: &mut Coop, now: f64) {
    if coop.leaving.quits(now) {
        info!("co-op: quitting while a guest: autosaving this player's own game first");
    }
}

/// The window's X or Alt+F4 of a guest in the host's world: the window stays open and the
/// quit waits for the autosave, as [`guest_exit_hold`]'s does. It runs before Bevy's
/// `close_when_requested`, which takes the window away two frames before the game's end.
pub(super) fn guest_close_hold(
    real: Res<Time<Real>>,
    mut coop: ResMut<Coop>,
    close: Option<ResMut<Messages<bevy::window::WindowCloseRequested>>>,
    solo: Option<Res<nvf_play::save::SoloBase>>,
    menu: Option<Res<nvf_play::main_menu::MainMenu>>,
) {
    let Some(mut close) = close.filter(|c| !c.is_empty()) else { return };
    if holds_quit(&coop, solo.as_deref(), menu.as_deref()) {
        close.clear();
        quit_after_autosave(&mut coop, real.elapsed_secs_f64());
    }
}

/// A guest in the host's world that quits the game saves its own game first (module
/// notes): the quit is held back here and given again by [`guest_leaves`] once the autosave
/// is written. Every other quit, a host's included, goes as it did.
pub(super) fn guest_exit_hold(
    real: Res<Time<Real>>,
    mut coop: ResMut<Coop>,
    mut exit: ResMut<Messages<AppExit>>,
    solo: Option<Res<nvf_play::save::SoloBase>>,
    menu: Option<Res<nvf_play::main_menu::MainMenu>>,
) {
    if exit.is_empty() || !holds_quit(&coop, solo.as_deref(), menu.as_deref()) {
        return;
    }
    let all: Vec<AppExit> = exit.drain().collect();
    // An exit for an error is not held.
    if all.iter().any(AppExit::is_error) {
        for e in all {
            exit.write(e);
        }
        return;
    }
    quit_after_autosave(&mut coop, real.elapsed_secs_f64());
}

/// A guest leaves (module notes): autosave, then the main menu.
#[allow(clippy::too_many_arguments)]
pub(super) fn guest_leaves(
    mut commands: Commands,
    real: Res<Time<Real>>,
    mut coop: ResMut<Coop>,
    (mut to_menu, mut hold): (MessageReader<nvf_play::pause::MainMenuRequest>, ResMut<HoldLeave>),
    (mut saves, mut done): (MessageWriter<nvf_play::save::SaveRequest>, MessageReader<nvf_play::save::SaveDone>),
    solo: Option<Res<nvf_play::save::SoloBase>>,
    (loading, mut loads, mut exit): (Option<Res<nvf_play::loading::Loading>>, ResMut<Messages<nvf_play::save::LoadRequest>>, MessageWriter<AppExit>),
    (menu, script): (Option<Res<nvf_play::main_menu::MainMenu>>, Option<Res<nvf_play::script::ScriptState>>),
    tables: Option<Res<nvf_play::coop_tables::Tables>>,
    blackjack: Option<Res<nvf_minigames::blackjack::BlackjackScreen>>,
) {
    let now = real.elapsed_secs_f64();
    let quit = to_menu.read().last().is_some();
    let saved = done.read().find(|d| d.result.is_ok()).map(|d| d.path.clone());
    // Only a guest that was in a host's world has a game of its own to keep.
    let in_world = solo.as_deref().is_some_and(|s| s.0.is_some());
    // A load of another save asked while a guest in the host's world: its own game is saved
    // first, then that save loads (module notes). Taken out of the queue until then.
    if waits_for_autosave(coop.is_guest(), in_world, super::at_main_menu(menu.as_deref())) {
        if let Some(r) = loads.drain().last() {
            if matches!(coop.leaving, Leaving::No) {
                info!("co-op: loading {} while a guest: autosaving this player's own game first", r.path.display());
                coop.leaving = Leaving::Load { since: now, asked: false, path: r.path };
            }
        }
    }
    if matches!(coop.leaving, Leaving::No) {
        hold.guest = coop.is_guest() && in_world;
        hold.saved = false;
        if !coop.ended && quit && coop.is_guest() && in_world {
            info!("co-op: leaving the host's lobby for the main menu: autosaving this player's own game first");
            coop.leaving = Leaving::Quit { since: now, asked: false };
        }
    }
    if coop.ended {
        if in_world && coop.leaving.lobby_ended(now) {
            coop.ended = false;
            info!("co-op: the host ended the lobby: autosaving this player's own game");
        } else if matches!(coop.leaving, Leaving::No) {
            coop.ended = false;
        }
    }
    let busy = loading.as_deref().is_some_and(|l| l.active());
    // The host can be gone before the menu has seen Tables::over. Blackjack
    // starts its fade only after settling received hands and returning any stake.
    let at_table = blackjack.as_deref().and_then(|b| b.0.as_ref()).is_some_and(|s| s.coop.is_some() && s.leaving.is_none());
    let staked = holds_for_stake(&coop.leaving, at_table || tables.is_some_and(|t| t.stake_held));
    let over = coop.leaving.held_too_long(now);
    let (since, asked) = match &mut coop.leaving {
        Leaving::No => return,
        Leaving::Ended { since, asked } | Leaving::Quit { since, asked } | Leaving::Left { since, asked } | Leaving::Exit { since, asked, .. } | Leaving::Load { since, asked, .. } => (since, asked),
    };
    // A loading screen is waited out: the wait for the save starts when it is over.
    let (kept, late) = wait(*since, now, busy);
    *since = kept;
    if busy && !over {
        return;
    }
    if !*asked && !over {
        if staked && !late {
            return;
        }
        // The save's own wait starts now.
        *since = now;
        *asked = true;
        // The save is not held up by a menu, a conversation or a script (module notes).
        commands.insert_resource(nvf_play::save::LeaveSave);
        saves.write(nvf_play::save::SaveRequest { name: String::new(), kind: fnv_save::SaveKind::Auto });
        return;
    }
    let dead = script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_dead(fnv_sim::FormId::PLAYER_REF));
    if !goes_on(saved.is_some(), late || over, dead) {
        return;
    }
    match &saved {
        Some(p) => info!("co-op: autosaved ({}): to the main menu", p.display()),
        None if dead => info!("co-op: no autosave, the player is dead: going on without it"),
        None if over => warn!("co-op: no autosave {EXIT_WAIT} s after the quit: quitting without it"),
        None => warn!("co-op: no autosave after {SAVE_WAIT} s: to the main menu without it"),
    }
    commands.remove_resource::<nvf_play::save::LeaveSave>();
    let ends = ends_lobby(&coop.leaving, coop.joined_code.is_some());
    // Still in the host's world until the main menu is up (`follow_npcs`).
    coop.parting = ends;
    match std::mem::take(&mut coop.leaving) {
        Leaving::Left { .. } => {
            std::env::set_var(NO_LOBBY_ENV, "1");
            coop.stop_joining();
            match saved {
                // Its own game, where it left it, with what it earned (`SoloBase`).
                Some(path) => {
                    info!("co-op: left the lobby: loading the autosave ({})", path.display());
                    loads.write(nvf_play::save::LoadRequest { path });
                }
                None => {
                    coop.parting = false;
                    warn!("co-op: left the lobby without an autosave: staying in this game");
                }
            }
        }
        Leaving::Exit { .. } => {
            coop.stop_joining();
            info!("co-op: quitting after the guest's autosave");
            exit.write(AppExit::Success);
        }
        Leaving::Load { path, .. } => {
            if ends {
                std::env::set_var(NO_LOBBY_ENV, "1");
                coop.stop_joining();
            } else {
                info!("co-op: loading {} keeps the lobby: the new run goes back to the host", path.display());
            }
            loads.write(nvf_play::save::LoadRequest { path });
        }
        Leaving::Ended { .. } => {
            std::env::set_var(ENDED_ENV, ENDED_TEXT);
            std::env::set_var(NO_LOBBY_ENV, "1");
            coop.stop_joining();
            // Through the commands: this system reads the same messages (one borrow).
            commands.write_message(nvf_play::pause::MainMenuRequest);
        }
        Leaving::Quit { .. } => {
            std::env::set_var(NO_LOBBY_ENV, "1");
            coop.stop_joining();
            hold.saved = true;
        }
        Leaving::No => {}
    }
}

/// The main menu's run after a host ended the lobby: the game's message box says so, once
/// the menu is up and the game's scripts run behind it (module notes).
pub(super) fn tell_ended(
    mut text: Local<Option<Option<String>>>,
    menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
) {
    let t = text.get_or_insert_with(|| {
        let t = std::env::var(ENDED_ENV).ok().filter(|t| !t.trim().is_empty());
        std::env::remove_var(ENDED_ENV);
        t
    });
    let Some(words) = t.clone() else { return };
    if !menu.is_some_and(|m| m.open) {
        return;
    }
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    // The game's own box, as a script's MessageBoxEx shows it: its look and its OK.
    // In the language chosen now, not the one the text was made in.
    let shown = tr_str(&words).to_string();
    let line = format!("MessageBoxEx \"{}|{}\"", shown.replace('"', "'"), tr("OK").replace(['"', '|'], "'"));
    match rt.game.run_source(&line, Default::default()) {
        Ok(_) => info!("co-op: the main menu says \"{words}\""),
        Err(e) => warn!("co-op: the main menu cannot say \"{words}\": {e}"),
    }
    *t = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_guest_with_its_own_game_kept_saves_before_a_quit_or_a_load() {
        assert!(waits_for_autosave(true, true, false));
        assert!(!waits_for_autosave(true, false, false), "nothing of its own to save");
        assert!(!waits_for_autosave(false, true, false), "a host, or a game that is no guest, quits as before");
        assert!(!waits_for_autosave(false, false, false));
    }

    #[test]
    fn the_autosave_waits_for_a_stake_only_when_the_session_ended_under_it() {
        let ended = Leaving::Ended { since: 0.0, asked: false };
        assert!(holds_for_stake(&ended, true), "the caps come back first, then the save");
        assert!(!holds_for_stake(&ended, false));
        assert!(!holds_for_stake(&Leaving::Exit { since: 0.0, asked: false, quit: 0.0 }, true), "a player that quits left the match");
        assert!(!holds_for_stake(&Leaving::No, true));
    }

    #[test]
    fn a_guest_waits_for_shared_blackjack_before_requesting_the_end_of_lobby_save() {
        use nvf_minigames::blackjack::{self, BlackjackScreen};
        use nvf_play::save::{LoadRequest, SaveDone, SaveRequest};

        let mut coop = Coop::new(String::new());
        coop.leaving = Leaving::Ended { since: 0.0, asked: false };
        let mut screen = blackjack::report_progress_fixture(2);
        screen.0.as_mut().unwrap().coop = Some(blackjack::Coop::new(7, 1));
        let mut app = App::new();
        app.insert_resource(coop)
            .insert_resource(screen)
            .init_resource::<Time<Real>>()
            .init_resource::<HoldLeave>()
            .add_message::<nvf_play::pause::MainMenuRequest>()
            .add_message::<SaveRequest>()
            .add_message::<SaveDone>()
            .add_message::<LoadRequest>()
            .add_message::<AppExit>()
            .add_systems(Update, guest_leaves);
        app.update();
        assert!(app.world().resource::<Messages<SaveRequest>>().is_empty());
        app.world_mut().resource_mut::<BlackjackScreen>().0.as_mut().unwrap().leaving = Some((0.0, "the co-op session ended"));
        app.update();
        assert_eq!(app.world().resource::<Messages<SaveRequest>>().len(), 1);
    }

    #[test]
    fn a_guest_in_the_hosts_world_loading_another_save_still_autosaves_first() {
        // #6688: a guest playing in the host's world (not on its main menu) that loads
        // another save is held for its own game's autosave, then loads it.
        assert!(waits_for_autosave(true, true, false));
    }

    #[test]
    fn split_screen_player_2_picking_its_character_on_the_main_menu_keeps_its_join() {
        // Player 2 joins from its main menu and picks a premade there (`crate::split`): the
        // load is not held as a leave (no autosave, no lobby ended), so the new run joins again.
        assert!(!waits_for_autosave(true, true, true));
    }

    #[test]
    fn a_dead_guests_leave_does_not_wait_for_an_autosave() {
        assert!(!goes_on(false, false, false), "the save is still coming");
        assert!(goes_on(true, false, false));
        assert!(goes_on(false, true, false));
        assert!(goes_on(false, false, true), "it is never written");
    }

    #[test]
    fn a_guests_load_keeps_the_lobby_and_a_real_leave_ends_it() {
        let load = Leaving::Load { since: 0.0, asked: true, path: "quicksave.fos".into() };
        assert!(!ends_lobby(&load, true), "a guest let in by a code goes back to its host after a load (#5974)");
        assert!(ends_lobby(&load, false), "with no code to join again the load leaves the lobby");
        for real in [
            Leaving::Left { since: 0.0, asked: true },
            Leaving::Quit { since: 0.0, asked: true },
            Leaving::Exit { since: 0.0, asked: true, quit: 0.0 },
            Leaving::Ended { since: 0.0, asked: true },
        ] {
            assert!(ends_lobby(&real, true), "a real leave autosaves and checks out (#5990)");
        }
    }

    #[test]
    fn a_kick_during_the_load_autosave_ends_the_lobby() {
        let mut leaving = Leaving::Load { since: 1.0, asked: true, path: "menu-save.fos".into() };
        assert!(leaving.lobby_ended(2.0));
        let Leaving::Ended { since, asked } = leaving else { panic!("the pending load should be replaced") };
        assert_eq!(since, 1.0);
        assert!(asked, "the autosave already in flight still counts");
    }

    #[test]
    fn a_loading_screen_does_not_use_up_the_wait_for_the_autosave() {
        // Without a loading screen the wait ends SAVE_WAIT seconds after it began.
        assert_eq!(wait(100.0, 100.0 + SAVE_WAIT - 0.1, false), (100.0, false));
        assert_eq!(wait(100.0, 100.0 + SAVE_WAIT, false), (100.0, true));
        // Under one it begins again at every frame, so a long fast-travel loading screen
        // does not send the guest to the menu without its experience.
        let mut since = 100.0;
        for now in [105.0, 130.0, 175.0] {
            let (s, late) = wait(since, now, true);
            assert!(!late);
            since = s;
        }
        assert_eq!(wait(since, 175.0 + SAVE_WAIT - 0.1, false), (175.0, false), "the 10 s count from the screen's end");
        assert!(wait(since, 175.0 + SAVE_WAIT, false).1);
    }

    use bevy::window::{ExitSystems, PrimaryWindow, WindowCloseRequested};
    use nvf_play::save::{LoadRequest, SaveDone, SaveRequest};

    /// The quits that the systems after `ExitSystems` were told of (the exit scripts, the
    /// crash report).
    #[derive(Resource, Default)]
    struct Told(usize);

    /// A game with a window, and with the systems of a quit as the game has them: a guest in
    /// a host's world, its own game kept, or a game alone.
    fn quitting(guest: bool) -> App {
        use nvf_coop::{net::Session, seam::SharedSecret};
        let mut coop = Coop::new(String::new());
        let mut app = App::new();
        app.add_plugins(bevy::window::WindowPlugin::default());
        if guest {
            let at = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 7777));
            let session = Session::join_on(Box::new(crate::coop::tests::NoTransport), Box::new(SharedSecret::new(7).unwrap()), &[at], 0, "", 9);
            coop.link = Some(Link::new(session).unwrap());
            let game = nvf_play::script::ScriptState::over_no_plugins().rt.as_ref().unwrap().game.snapshot();
            let solo = nvf_play::save::Solo { game, engine: default(), header: fnv_save::SaveHeader::new(fnv_save::SaveKind::Auto) };
            app.insert_resource(nvf_play::save::SoloBase(Some(Box::new(solo))));
        }
        app.insert_resource(coop)
            .init_resource::<Time<Real>>()
            .init_resource::<HoldLeave>()
            .init_resource::<Told>()
            .add_message::<nvf_play::pause::MainMenuRequest>()
            .add_message::<SaveRequest>()
            .add_message::<SaveDone>()
            .add_message::<LoadRequest>()
            .add_systems(Update, guest_leaves.run_if(coop_runs))
            .add_systems(Last, (|mut exit: MessageReader<AppExit>, mut told: ResMut<Told>| told.0 += exit.read().count()).after(ExitSystems));
        add_quit_systems(&mut app);
        app.update();
        app
    }

    fn click_x(app: &mut App) {
        let window = app.world_mut().query_filtered::<Entity, With<PrimaryWindow>>().single(app.world()).unwrap();
        app.world_mut().write_message(WindowCloseRequested { window });
    }

    /// Runs `frames` frames of `step` seconds and counts the autosaves asked for. The game
    /// ends at the first frame that leaves an exit, as the runner has it.
    fn play(app: &mut App, frames: usize, step: f64) -> (usize, bool) {
        let mut saves = 0;
        for _ in 0..frames {
            app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs_f64(step));
            app.update();
            saves += app.world_mut().resource_mut::<Messages<SaveRequest>>().drain().count();
            if app.should_exit().is_some() {
                return (saves, true);
            }
        }
        (saves, false)
    }

    fn windows(app: &mut App) -> usize {
        app.world_mut().query::<&Window>().iter(app.world()).count()
    }

    fn saved(app: &mut App) {
        app.world_mut().write_message(SaveDone { path: "autosave.nvfsave".into(), result: Ok(()) });
    }

    /// #11276: Bevy takes the window away and ends the game in the frames after the click.
    #[test]
    fn a_guests_window_stays_until_its_autosave_is_written() {
        let mut app = quitting(true);
        click_x(&mut app);
        assert_eq!(play(&mut app, 5, 0.1), (1, false), "one autosave, and the game goes on");
        // A second click changes nothing.
        click_x(&mut app);
        assert_eq!(play(&mut app, 5, 0.1), (0, false));
        assert_eq!(windows(&mut app), 1);
        assert_eq!(app.world().resource::<Told>().0, 0, "nobody is told of a quit that is held");
        saved(&mut app);
        assert_eq!(play(&mut app, 1, 0.1), (0, true));
        assert_eq!(app.world().resource::<Told>().0, 1);
    }

    /// The menu's and the console's quit, and a window that is gone all the same (taken away
    /// by something else): the exit itself is held.
    #[test]
    fn a_guests_exit_is_held_until_its_autosave_is_written() {
        for window_gone in [false, true] {
            let mut app = quitting(true);
            if window_gone {
                let window = app.world_mut().query_filtered::<Entity, With<PrimaryWindow>>().single(app.world()).unwrap();
                app.world_mut().despawn(window);
            } else {
                app.world_mut().write_message(AppExit::Success);
            }
            assert_eq!(play(&mut app, 5, 0.1), (1, false), "window gone: {window_gone}");
            assert_eq!(app.world().resource::<Told>().0, 0);
            saved(&mut app);
            assert_eq!(play(&mut app, 1, 0.1), (0, true), "window gone: {window_gone}");
        }
    }

    #[test]
    fn a_guests_quit_ends_without_an_answer_and_under_a_loading_screen() {
        let mut app = quitting(true);
        click_x(&mut app);
        assert_eq!(play(&mut app, 8, 1.0), (1, false));
        assert_eq!(play(&mut app, 6, 1.0), (0, true), "no autosave within SAVE_WAIT");

        let mut app = quitting(true);
        app.insert_resource(nvf_play::loading::Loading::starting_for_test(false));
        click_x(&mut app);
        assert_eq!(play(&mut app, 58, 1.0), (0, false), "a loading screen is waited out");
        assert_eq!(play(&mut app, 5, 1.0), (0, true), "one that does not end is not");
    }

    /// A quit while the autosave for another way out is under way: it used to be dropped.
    #[test]
    fn a_quit_during_another_way_out_quits_after_that_autosave() {
        let mut app = quitting(true);
        app.world_mut().write_message(LoadRequest { path: "other.nvfsave".into() });
        assert_eq!(play(&mut app, 2, 0.1), (1, false));
        click_x(&mut app);
        assert_eq!(play(&mut app, 3, 0.1), (0, false), "the autosave asked for is the one waited for");
        saved(&mut app);
        assert_eq!(play(&mut app, 1, 0.1), (0, true));
        assert!(app.world().resource::<Messages<LoadRequest>>().is_empty(), "the other save is not loaded");
    }

    #[test]
    fn a_game_alone_closes_at_once() {
        let mut app = quitting(false);
        click_x(&mut app);
        assert_eq!(play(&mut app, 3, 0.1), (0, true));
        assert_eq!(windows(&mut app), 0);
    }
}
