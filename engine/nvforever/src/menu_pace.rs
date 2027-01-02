//! Menu pacing (#7873): while a still menu holds the game, frames come no faster than play's did
//! just before it opened, at least [`FLOOR_FPS`], and never faster than the screen refreshes.
//!
//! **Why** [observed 2026-12-13, #7873: `--log-frame-times` with the menus' test aids in
//! Goodsprings and the General Store, this pacing off (`NVF_MENU_PACE=0`) and on in one batch,
//! and `nvidia-smi` once a second]: a menu's frame costs the GPU about what a frame of play
//! does. The world is still drawn behind it; behind the Pip-Boy its blur adds 0.3 ms a frame at
//! 4x MSAA, 0.5-0.7 ms at 8x, and the arm hides part of the world (2.51 ms a frame in play,
//! 2.55 behind the Pip-Boy). With the game's logic held, though, the processor's part of a
//! frame shrinks and frames came faster than in play: 139 -> 194 fps behind barter, 123 -> 145
//! in a conversation, 111 -> 122 behind the Pip-Boy with its sharp screen, 32 -> 64 behind the
//! screen-menu Pip-Boy (vsync off, no cap). Under vsync the same happens wherever play runs
//! under the refresh rate. The GPU drew more frames of a world standing still: with the
//! owner's settings and vsync off it drew 108 W behind the Pip-Boy against 103 W in play;
//! held, 93 W against play's 150 W.
//!
//! **What it holds** [design]: the frame limiter (`frame_pace::wait_for_cap`) keeps the lower
//! of its own cap and this one while a menu is open: the frame rate of play over about the last
//! [`FOLLOW_SECS`] before the menu opened ([`PlayRate`]), rounded up, at least [`FLOOR_FPS`],
//! and at most the screen's refresh rate when it is known (a frame beyond it is never shown
//! whole). So the GPU draws no more frames than it did then (unless play ran under the floor).
//! With vertical sync a cap at or above the refresh rate is left to vsync, as the page's cap is
//! (`frame_pace::own_cap`): two limiters at about one rate only queue frames.
//!
//! **After a load** (#10478): the frames of the [`SETTLE_SECS`] after a loading screen are not
//! play's usual ones (the room's textures and pipelines still come in), so they are not
//! counted, and what was measured before the load was another place's. Until
//! [`MEASURED_SECS`] of play have been counted since, a menu is held to the refresh rate, or
//! to [`NO_PLAY_FPS`] when it is not known, as with no play at all.
//!
//! **Which menus**: every state but play, the loading screen and conversations (the Pip-Boy,
//! the screen menu, barter, containers and the other tile menus, those opened over a
//! conversation too), the pause menu, and the main menu (no play before it). The live Pip-Boy
//! (the glance) keeps the game going and is play.
//!
//! **Not conversations** (#10478): faces, gestures and the camera move in one, so a low rate
//! shows, and one that starts by itself just after a load was held to the load's slow frames
//! until it ended [hypothesis: the owner's report, low 30s at the REPCONN intercom and 100 fps
//! after it; no log of it]. The player's own limit and the display sync still hold them.
//!
//! Log, as each begins: `menu pace: at most <n> fps in the menu (play ran at <m> fps): <why>`,
//! `menu pace: no cap in the menu (…): <why>` (vsync holds it), or `menu pace: no cap in the
//! conversation (…)`; `(play not measured since the load)` stands for the rate when there is
//! none. As each ends: `menu pace: off after <s> s in the menu at <f> fps, <p>% of its cap`,
//! or `menu pace: <s> s in the conversation at <f> fps` (the frames counted from the frame
//! after it began). Test aid `NVF_MENU_PACE=0`: no menu pacing, for comparisons.

use crate::frame_pace::{FramePace, Refresh};
use bevy::prelude::*;
use nvf_play::PlayState;

/// The fewest frames a second a menu is held to, whatever play ran at [design: the lowest cap
/// the settings page offers, `frame_pace::CAPS`; a menu after a slow stretch of play is no
/// slower than that play was, and a higher floor would draw more frames than play did, which
/// is what #7873 is about].
pub const FLOOR_FPS: u32 = 30;

/// A menu's cap with no play before it (the main menu at the start) and no refresh rate known
/// [design: the usual display rate].
pub const NO_PLAY_FPS: u32 = 60;

/// How quickly the play rate follows the frames, seconds [design: long enough that one slow
/// second does not set a menu's cap, #10478; short enough that it is the rate of where the
/// player stands].
const FOLLOW_SECS: f64 = 5.0;

/// Seconds after a loading screen whose frames are not counted in the play rate [design].
const SETTLE_SECS: f64 = 3.0;

/// Seconds of play counted before the play rate is believed [design].
const MEASURED_SECS: f64 = 1.0;

/// A frame longer than this is a hitch or a stall (a load, the window dragged) and is not
/// counted in the play rate.
const LONGEST_FRAME_SECS: f64 = 0.25;

/// The mean frame time of play since the last load, followed over about [`FOLLOW_SECS`].
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlayRate {
    mean: f64,
    /// Seconds of play counted in `mean`.
    counted: f64,
    /// Seconds since the loading screen, up to [`SETTLE_SECS`].
    settled: f64,
}

impl PlayRate {
    /// One frame `dt` seconds long passed out of the loading screen, `play`: of play, not of
    /// a menu or a conversation (the place settles behind those too).
    fn frame(&mut self, dt: f64, play: bool) {
        if self.settled < SETTLE_SECS {
            self.settled += dt.clamp(0.0, LONGEST_FRAME_SECS);
        } else if play && dt > 0.0 && dt <= LONGEST_FRAME_SECS {
            self.counted += dt;
            // The plain mean until there is enough of it to follow.
            let k = (1.0 - (-dt / FOLLOW_SECS).exp()).max(dt / self.counted);
            self.mean += (dt - self.mean) * k;
        }
    }

    /// Frames a second of play, once enough was counted.
    fn fps(&self) -> Option<f64> {
        (self.counted >= MEASURED_SECS).then_some(1.0 / self.mean)
    }
}

/// The menu's cap the limiter keeps now (0: none, in play).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MenuCap(pub u32);

/// What the frames now are, for the pacing (module notes).
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// Play, or the loading screen.
    #[default]
    Play,
    /// A conversation with no menu over it: never held.
    Talk,
    /// A menu that holds the game.
    Menu,
}

/// What was shown last, and the frames and real seconds since it began or its cap was set,
/// for the line as it ends.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
struct MenuFrames {
    shown: Shown,
    frames: u32,
    secs: f64,
}

/// The menu's frame rate as a share of its cap, in hundredths, rounded (for the log line).
fn share_of_cap(frames: u32, secs: f64, cap: u32) -> u32 {
    if secs <= 0.0 || cap == 0 {
        return 0;
    }
    (f64::from(frames) / secs / f64::from(cap) * 100.0).round() as u32
}

/// `NVF_MENU_PACE=0`: no menu pacing (a test aid for comparisons).
static OFF: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("NVF_MENU_PACE").is_ok_and(|v| v.trim() == "0"));

/// What the frames now are (module notes). `item_menu`: a barter menu or a companion's
/// inventory is open, which keeps the state `Dialogue` over a conversation.
fn shown(state: Option<PlayState>, paused: bool, main_menu: bool, item_menu: bool) -> Shown {
    match state {
        _ if paused || main_menu => Shown::Menu,
        Some(PlayState::Dialogue) if !item_menu => Shown::Talk,
        Some(PlayState::Menu | PlayState::Dialogue) => Shown::Menu,
        _ => Shown::Play,
    }
}

/// The menu's cap (module notes), and why it is that, for the log: play's rate rounded up, at
/// least [`FLOOR_FPS`], at most the refresh rate (`refresh_hz`) when known; without a play
/// rate, the refresh rate or [`NO_PLAY_FPS`].
/// Under vertical sync (`vsync`) a cap at or above the refresh rate is vsync's, and 0 here.
fn menu_cap(play_fps: Option<f64>, refresh_hz: Option<u32>, vsync: bool) -> (u32, &'static str) {
    let refresh = refresh_hz.filter(|&hz| hz >= 30);
    let floor = refresh.map_or(FLOOR_FPS, |hz| FLOOR_FPS.min(hz));
    let (cap, why) = match play_fps.filter(|f| f.is_finite() && *f > 0.0) {
        // A hair under, so a rate a float's error over a whole number is not raised by one.
        Some(fps) => match (fps - 1e-6).ceil() as u32 {
            cap if cap < floor => (floor, "the least a menu is held to"),
            cap => (cap, "play's rate"),
        },
        None => (refresh.unwrap_or(NO_PLAY_FPS), if refresh.is_some() { "the refresh rate" } else { "no refresh rate known" }),
    };
    match refresh {
        Some(hz) if vsync && cap >= hz => (0, "vertical sync holds it"),
        Some(hz) if cap > hz => (hz, "the refresh rate"),
        _ => (cap, why),
    }
}

/// Follow play's frame rate, and set the menu's cap while a menu is open.
#[allow(clippy::too_many_arguments)]
fn follow(
    time: Res<Time<Real>>,
    state: Option<Res<State<PlayState>>>,
    paused: Option<Res<nvf_play::pause::Paused>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    pace: Res<FramePace>,
    refresh: Res<Refresh>,
    dlssg: Option<Res<crate::frame_gen::DlssgRequest>>,
    item_menu: Option<Res<nvf_play::menu::ActiveMenu>>,
    mut rate: ResMut<PlayRate>,
    mut cap: ResMut<MenuCap>,
    mut counted: ResMut<MenuFrames>,
) {
    let state = state.map(|s| *s.get());
    let dt = time.delta_secs_f64();
    let now = shown(state, paused.is_some_and(|p| p.0), main_menu.is_some_and(|m| m.open), item_menu.is_some_and(|m| m.0.is_some()));
    if state == Some(PlayState::Loading) {
        *rate = PlayRate::default();
    } else {
        rate.frame(dt, now == Shown::Play && state == Some(PlayState::Playing));
    }
    let now = if *OFF { Shown::Play } else { now };
    let (new_cap, why) = if now == Shown::Menu {
        let vsync = pace.presents_vsync(dlssg.is_some_and(|r| r.on));
        menu_cap(rate.fps(), refresh.millihertz.map(|m| (m + 500) / 1000), vsync)
    } else {
        (0, "")
    };
    if counted.shown == now && cap.0 == new_cap {
        counted.frames += 1;
        counted.secs += dt;
        return;
    }
    let c = *counted;
    let fps = if c.secs > 0.0 { f64::from(c.frames) / c.secs } else { 0.0 };
    match c.shown {
        Shown::Menu if cap.0 > 0 => info!("menu pace: off after {:.1} s in the menu at {fps:.0} fps, {}% of its cap", c.secs, share_of_cap(c.frames, c.secs, cap.0)),
        Shown::Talk => info!("menu pace: {:.1} s in the conversation at {fps:.0} fps", c.secs),
        _ => {}
    }
    let play = rate.fps().map_or("play not measured since the load".to_string(), |f| format!("play ran at {f:.0} fps"));
    match now {
        Shown::Menu if new_cap > 0 => info!("menu pace: at most {new_cap} fps in the menu ({play}): {why}"),
        Shown::Menu => info!("menu pace: no cap in the menu ({play}): {why}"),
        Shown::Talk => info!("menu pace: no cap in the conversation ({play})"),
        Shown::Play => {}
    }
    *counted = MenuFrames { shown: now, ..MenuFrames::default() };
    cap.0 = new_cap;
}

pub struct MenuPacePlugin;

impl Plugin for MenuPacePlugin {
    fn build(&self, app: &mut App) {
        // In `Last`, before the limiter there (`frame_pace::cap_rate`) and the hand-off it waits
        // after, so this frame's menu state holds this frame.
        app.init_resource::<PlayRate>().init_resource::<MenuCap>().init_resource::<MenuFrames>().add_systems(Last, follow.before(crate::frame_pace::cap_rate));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_pace::DisplaySync;

    fn cap_of(play: Option<f64>, refresh: Option<u32>, vsync: bool) -> u32 {
        menu_cap(play, refresh, vsync).0
    }

    /// Play at `fps` for `secs`.
    fn play(r: &mut PlayRate, fps: f64, secs: f64) {
        for _ in 0..(fps * secs).round() as u32 {
            r.frame(1.0 / fps, true);
        }
    }

    #[test]
    fn a_menu_is_held_to_plays_rate_rounded_up() {
        assert_eq!(cap_of(Some(96.2), None, false), 97);
        assert_eq!(cap_of(Some(96.2), Some(144), false), 97);
    }

    #[test]
    fn never_under_the_floor_nor_over_the_refresh_rate() {
        assert_eq!(cap_of(Some(35.0), Some(144), false), 35);
        assert_eq!(cap_of(Some(20.0), Some(144), false), FLOOR_FPS);
        assert_eq!(cap_of(Some(700.0), Some(144), false), 144);
        assert_eq!(cap_of(Some(700.0), None, false), 700);
        assert_eq!(cap_of(Some(30.0), Some(50), false), 30);
    }

    #[test]
    fn without_play_the_refresh_rate_or_the_floor() {
        assert_eq!(cap_of(None, Some(144), false), 144);
        assert_eq!(cap_of(None, None, false), NO_PLAY_FPS);
    }

    #[test]
    fn vsync_keeps_what_is_at_the_refresh_rate() {
        assert_eq!(cap_of(Some(700.0), Some(144), true), 0);
        assert_eq!(cap_of(Some(144.0), Some(144), true), 0);
        assert_eq!(cap_of(Some(90.4), Some(144), true), 91);
    }

    #[test]
    fn the_share_of_the_cap() {
        assert_eq!(share_of_cap(600, 10.0, 60), 100);
        assert_eq!(share_of_cap(300, 10.0, 60), 50);
        assert_eq!(share_of_cap(10, 0.0, 60), 0);
        assert_eq!(share_of_cap(10, 1.0, 0), 0);
    }

    #[test]
    fn the_log_says_what_set_the_cap() {
        assert_eq!(menu_cap(Some(96.2), Some(144), false).1, "play's rate");
        assert_eq!(menu_cap(Some(20.0), Some(144), false).1, "the least a menu is held to");
        assert_eq!(menu_cap(Some(700.0), Some(144), false).1, "the refresh rate");
        assert_eq!(menu_cap(None, Some(144), false).1, "the refresh rate");
        assert_eq!(menu_cap(None, None, false).1, "no refresh rate known");
        assert_eq!(menu_cap(Some(700.0), Some(144), true).1, "vertical sync holds it");
    }

    #[test]
    fn a_conversation_is_no_menu_until_one_opens_over_it() {
        let of = |state| shown(Some(state), false, false, false);
        assert_eq!(of(PlayState::Playing), Shown::Play);
        assert_eq!(of(PlayState::Loading), Shown::Play);
        assert_eq!(of(PlayState::Menu), Shown::Menu);
        assert_eq!(of(PlayState::Dialogue), Shown::Talk);
        assert_eq!(shown(Some(PlayState::Dialogue), false, false, true), Shown::Menu, "barter over it");
        assert_eq!(shown(Some(PlayState::Dialogue), true, false, false), Shown::Menu, "the pause menu over it");
        assert_eq!(shown(Some(PlayState::Playing), false, false, true), Shown::Play, "the live Pip-Boy");
        assert_eq!(shown(Some(PlayState::Playing), true, false, false), Shown::Menu);
        assert_eq!(shown(Some(PlayState::Playing), false, true, false), Shown::Menu);
        assert_eq!(shown(None, false, true, false), Shown::Menu);
    }

    #[test]
    fn the_play_rate_leaves_out_stalls_and_no_slow_second_sets_it() {
        let mut r = PlayRate::default();
        assert_eq!(r.fps(), None);
        play(&mut r, 100.0, 20.0);
        assert!((r.fps().unwrap() - 100.0).abs() < 0.01);
        r.frame(2.0, true);
        assert!((r.fps().unwrap() - 100.0).abs() < 0.01, "a stall is not counted");
        // A second at 30 fps moves it some of the way, half a minute of it all the way.
        play(&mut r, 30.0, 1.0);
        let fps = r.fps().unwrap();
        assert!(fps > 60.0 && fps < 90.0, "{fps}");
        play(&mut r, 30.0, 30.0);
        assert!((r.fps().unwrap() - 30.0).abs() < 1.0);
    }

    #[test]
    fn the_first_seconds_after_a_load_are_not_plays() {
        let mut r = PlayRate::default();
        play(&mut r, 32.0, SETTLE_SECS + 0.1);
        assert_eq!(r.fps(), None, "the slow frames after the load");
        play(&mut r, 100.0, MEASURED_SECS + 0.1);
        let fps = r.fps().unwrap();
        assert!(fps > 85.0, "{fps}");
        // The place settles behind a conversation too, and its frames are not play's.
        let mut r = PlayRate::default();
        for _ in 0..400 {
            r.frame(0.02, false);
        }
        assert_eq!(r.fps(), None);
        play(&mut r, 100.0, MEASURED_SECS + 0.1);
        assert!((r.fps().unwrap() - 100.0).abs() < 0.01);
    }

    /// An app with the pacing on a 144 Hz screen without vsync, in play since a load.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(bevy::state::app::StatesPlugin)
            .insert_resource(Time::<Real>::default())
            .insert_resource(FramePace { sync: DisplaySync::Off, cap: 0 })
            .insert_resource(Refresh { millihertz: Some(144_000), vrr_cap: 0 })
            .init_state::<PlayState>()
            .add_plugins(MenuPacePlugin);
        app
    }

    /// Go to `state`, then `frames` frames of `ms` milliseconds.
    fn run(app: &mut App, state: PlayState, frames: u32, ms: u64) -> u32 {
        app.world_mut().resource_mut::<NextState<PlayState>>().set(state);
        for _ in 0..frames {
            app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_millis(ms));
            app.update();
        }
        app.world().resource::<MenuCap>().0
    }

    #[test]
    fn the_cap_follows_the_menus_in_an_app() {
        let mut app = app();
        // 10 s at 100 fps, of which the last 7 count.
        assert_eq!(run(&mut app, PlayState::Playing, 1000, 10), 0);
        assert_eq!(run(&mut app, PlayState::Menu, 3, 10), 100);
        assert_eq!(run(&mut app, PlayState::Playing, 3, 10), 0);
    }

    /// #10478: a talk that starts by itself after a second of slow frames behind a load.
    #[test]
    fn a_conversation_after_a_load_is_not_held() {
        let mut app = app();
        run(&mut app, PlayState::Playing, 300, 31);
        run(&mut app, PlayState::Loading, 5, 100);
        assert_eq!(run(&mut app, PlayState::Playing, 32, 31), 0);
        assert_eq!(run(&mut app, PlayState::Dialogue, 100, 10), 0);
        // Its barter menu is held, but not to the frames after the load or before it.
        assert_eq!(run(&mut app, PlayState::Menu, 3, 10), 144);
        assert_eq!(run(&mut app, PlayState::Dialogue, 3, 10), 0);
    }

    #[test]
    fn a_menu_opened_just_after_a_load_is_held_to_the_refresh_rate() {
        let mut app = app();
        run(&mut app, PlayState::Loading, 5, 100);
        run(&mut app, PlayState::Playing, 32, 31);
        assert_eq!(run(&mut app, PlayState::Menu, 3, 10), 144);
        // Slow play is a slow menu again once it is really play's rate.
        run(&mut app, PlayState::Playing, 300, 20);
        assert_eq!(run(&mut app, PlayState::Menu, 3, 10), 50);
    }
}
