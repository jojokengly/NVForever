//! nvf-minigames — Casino and parlor minigame subsystems sitting above `nvf-play`.
//!
//! `nvf-play` has zero dependency on `nvf-minigames`, and `nvf-minigames` has zero
//! dependency on `nvforever`. [`MinigamesPlugin`] registers every casino, parlor and
//! co-op table minigame plugin and publishes lightweight read-only screen state back into
//! `nvf_play::minigame_hooks::MinigameState`.

/// A line to stderr that never panics when stderr is a closed pipe (#8657).
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

pub mod armwrestle;
pub mod armwrestle_coop;
pub mod blackjack;
pub mod caravan;
pub mod casino_hud;
pub mod coop_tables;
pub mod darts_foes;
pub mod drink_contest;
pub mod drink_coop;
pub mod drink_world;
pub mod flourish;
pub mod match_lobby;
pub mod minigames;
pub mod poker;
pub mod poker_tables;
pub mod pool;
pub mod roulette;
pub mod slots;
pub mod stake;
pub mod table_spots;

use bevy::prelude::*;
use nvf_play::minigame_hooks::{
    register_match_table_claims_hook, register_poker_table_hook, MinigameState,
};
use nvf_play::{PlaySet, ScriptStep};

/// Registers all casino, parlor and co-op table minigame plugins on top of `nvf-play`.
pub struct MinigamesPlugin;

impl Plugin for MinigamesPlugin {
    fn build(&self, app: &mut App) {
        register_poker_table_hook(|sim, id| {
            poker_tables::is_poker_table(sim, id).then(|| (poker_tables::name(), poker_tables::prompt()))
        });
        register_match_table_claims_hook(minigames::claims);

        app.init_resource::<MinigameState>()
            .add_plugins((
                roulette::RoulettePlugin,
                slots::SlotsPlugin,
                blackjack::BlackjackPlugin,
                caravan::CaravanPlugin,
                poker::PokerPlugin,
            ))
            .add_plugins((
                armwrestle::ArmWrestlePlugin,
                armwrestle_coop::ArmCoopPlugin,
                drink_contest::DrinkContestPlugin,
                drink_coop::DrinkCoopPlugin,
                drink_world::DrinkWorldPlugin,
            ))
            .add_plugins((
                coop_tables::matches::MatchViewsPlugin,
                minigames::MinigamesPlugin,
                pool::PoolPlugin,
                match_lobby::MatchLobbyPlugin,
                table_spots::TableSpotsPlugin,
            ))
            .add_plugins((
                casino_hud::CasinoHudPlugin,
                flourish::FlourishPlugin,
                poker_tables::PokerTablesPlugin,
            ))
            .add_systems(PreUpdate, sync_minigame_state)
            .add_systems(
                Update,
                sync_minigame_state
                    .after(PlaySet::Activation)
                    .before(ScriptStep::After),
            )
            .add_systems(Update, sync_minigame_state.after(PlaySet::Ui));
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct ScreenSnapshot<'w> {
    blackjack: Option<Res<'w, blackjack::BlackjackScreen>>,
    roulette: Option<Res<'w, roulette::RouletteScreen>>,
    slots: Option<Res<'w, slots::SlotsScreen>>,
    poker: Option<Res<'w, poker::PokerScreen>>,
    caravan: Option<Res<'w, caravan::CaravanScreen>>,
    darts: Option<Res<'w, minigames::DartsScreen>>,
    fillet: Option<Res<'w, minigames::FilletScreen>>,
    pool: Option<Res<'w, pool::PoolScreen>>,
    arm: Option<Res<'w, armwrestle::ArmScreen>>,
    arm_seat: Option<Res<'w, armwrestle_coop::ArmSeat>>,
    drink: Option<Res<'w, drink_contest::DrinkScreen>>,
    drink_world: Option<Res<'w, drink_world::DrinkWorld>>,
}

fn sync_minigame_state(screens: ScreenSnapshot, mut out: ResMut<MinigameState>) {
    let blackjack_open = screens.blackjack.as_deref().is_some_and(|b| b.0.is_some());
    let roulette_open = screens.roulette.as_deref().is_some_and(|r| r.0.is_some());
    let slots_open = screens.slots.as_deref().is_some_and(|s| s.0.is_some());
    let poker_open = screens.poker.as_deref().is_some_and(|p| p.0.is_some());
    let caravan_open = screens.caravan.as_deref().is_some_and(|c| c.0.is_some());
    let darts_open = screens.darts.as_deref().is_some_and(|d| d.0.is_some());
    let fillet_open = screens.fillet.as_deref().is_some_and(|f| f.0.is_some());
    let pool_open = screens.pool.as_deref().is_some_and(|p| p.0.is_some());

    let next = MinigameState {
        table_open: blackjack_open
            || roulette_open
            || slots_open
            || poker_open
            || caravan_open
            || darts_open
            || fillet_open
            || pool_open,
        poker_open,
        poker_hint: screens
            .poker
            .as_deref()
            .and_then(|p| p.0.as_ref())
            .map(poker::Session::hint_at),
        caravan_hint: screens
            .caravan
            .as_deref()
            .and_then(|c| c.0.as_ref())
            .map(caravan::Session::hint_at),
        armwrestle_open: screens.arm.as_deref().is_some_and(|a| a.0.is_some()),
        armwrestle_hud: screens.arm_seat.as_deref().is_some_and(|a| a.hud),
        drink_contest_active: screens.drink.as_deref().is_some_and(|d| d.0.is_some())
            || screens
                .drink_world
                .as_deref()
                .is_some_and(|w| w.stage.is_some()),
    };
    out.set_if_neq(next);
}
