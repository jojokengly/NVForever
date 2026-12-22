//! Native Oblivion (TES4) Bevy state, UI/HUD/Options/Pause/Title, combat, magic,
//! pure render/AI/world helpers, standalone systems, and unit tests decoupled from
//! monolithic `nvf-play` and `nvforever`.
//!
//! Keeping Oblivion Bevy state, UI, gameplay systems, helpers, and unit tests here
//! keeps `nvf-play` and `nvforever` lean and upstream-mergeable while making Oblivion
//! `cargo nextest -p nvf-oblivion` iteration fast.

pub mod ai;
pub mod nav;
pub mod navmesh;
pub mod pilot;
pub mod steering;
pub mod ai_save_plugin;
pub mod combat_render;
pub mod havok_objects;
pub mod landscape;
pub mod magic_render;
pub mod oblivion_actor_fire;
pub mod oblivion_ai_save;
pub mod oblivion_combat;
pub mod oblivion_combat_hooks;
pub mod oblivion_death;
pub mod oblivion_draw_hooks;
mod oblivion_flip_anim;
pub mod oblivion_functional_probe;
pub mod oblivion_gmsts;
pub mod oblivion_hud;
pub mod oblivion_lip_sync;
pub mod oblivion_lockpick_input;
pub mod oblivion_magic;
pub mod oblivion_menu;
pub mod oblivion_options;
pub mod oblivion_pause;
pub mod oblivion_telemetry;
pub mod oblivion_test_aid;
pub mod oblivion_title;
pub mod oblivion_wait_controls;
#[cfg(test)]
pub(crate) mod test_fixtures;
#[cfg(test)]
mod playtest5_tests;
#[cfg(test)]
mod playtest6_tests;
#[cfg(test)]
mod w13_wiring_tests;
pub mod world;

pub use oblivion_flip_anim::OblivionFlipAnimPlugin;

use bevy::prelude::*;

/// Master Bevy plugin registering all Native Oblivion (TES4) play-mode gameplay,
/// UI, HUD, Options, Pause, Title, Combat, Magic, Lip-Sync, GMST, and test-aid
/// systems on top of `nvf_play::PlayPlugin`.
///
/// Every runtime system inside this plugin is strictly gated on
/// [`nvf_assets::data::oblivion_game`] so Fallout: New Vegas and TTW incur zero
/// behavior changes.
pub struct OblivionPlayPlugin;

impl Plugin for OblivionPlayPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            nav::OblivionNavPlugin,
            oblivion_gmsts::OblivionGmstsPlugin,
            oblivion_lip_sync::OblivionLipSyncPlugin,
            oblivion_combat::OblivionCombatPlugin,
            oblivion_magic::OblivionMagicPlugin,
        ));
        oblivion_combat_hooks::install(app);
        app.configure_sets(Update, nvf_play::combat::CombatSteps.run_if(world_unheld));
        app.add_systems(
            Update,
            (
                ai::sync_prison_wall,
                pilot::auto_confirm_chargen_for_pilot
                    .after(nvf_play::chargen::ChargenSet)
                    .run_if(resource_exists::<pilot::PilotActive>),
            ),
        );
        oblivion_hud::add_systems(app);
        oblivion_menu::install(app);
        oblivion_pause::install(app);
        oblivion_death::install(app);
        oblivion_title::install(app);
        oblivion_lockpick_input::install(app);
        oblivion_draw_hooks::install(app);
        oblivion_telemetry::install(app);
        oblivion_test_aid::install(app);
        nvf_play::save::add_reset_hook(app, oblivion_ai_save::reset_runtime);
    }
}


/// Amortize Main/Update over up to four 60 Hz ticks. The fixed schedules and
/// the player physics stepper still consume the full duration. Keep loading,
/// menu input, and other games on single ticks.
pub fn pilot_ticks(world: &World, ticks: u32) -> impl Iterator<Item = u32> {
    let batch = nvf_assets::data::oblivion_game()
        && world.get_resource::<State<nvf_play::PlayState>>().is_some_and(|s| *s.get() == nvf_play::PlayState::Playing)
        && !world.get_resource::<nvf_play::loading::Loading>().is_some_and(|s| s.active());
    tick_groups(ticks, batch)
}

fn tick_groups(ticks: u32, batch: bool) -> impl Iterator<Item = u32> {
    let stride = if batch && ticks >= 4 { 4 } else { 1 };
    (0..ticks).step_by(stride).map(move |i| (ticks - i).min(stride as u32))
}

#[cfg(test)]
#[test]
fn pilot_preserves_fixed_tick_budget() {
    for ticks in 1..=12 {
        assert_eq!(tick_groups(ticks, true).sum::<u32>(), ticks);
        assert_eq!(tick_groups(ticks, false).count(), ticks as usize);
    }
    assert_eq!(tick_groups(8, true).collect::<Vec<_>>(), [4, 4]);
}


#[derive(Resource)]
struct FastExteriorPilot;

/// Keep shadow visibility and its caster filter on every Main update.
/// Streaming can retire meshes between pilot ticks and Bevy uses the
/// light scan to mark shadow-only meshes visible before extraction.
pub fn install_pilot_exterior(app: &mut App, speed: f64) {
    if speed > 1.0 && nvf_assets::data::oblivion_game() {
        app.insert_resource(FastExteriorPilot);
    }
}

pub fn exterior_visuals(world: &World, mut cadence: Local<u8>) -> bool {
    if world.contains_resource::<pilot::Turbo>() { return false; }
    let active = world.contains_resource::<FastExteriorPilot>()
        && world.get_resource::<nvf_play::Location>().is_some_and(|l| l.interior.is_none())
        && world.get_resource::<State<nvf_play::PlayState>>().is_some_and(|s| *s.get() == nvf_play::PlayState::Playing)
        && !world.get_resource::<nvf_play::loading::Loading>().is_some_and(|l| l.active());
    let first = world.get_resource::<bevy::pbr::FirstRenderSubstep>().is_none_or(|s| s.0);
    visual_due(active, first, &mut cadence)
}

fn visual_due(active: bool, first: bool, cadence: &mut u8) -> bool {
    if !active {
        *cadence = 0;
        return true;
    }
    if !first { return false; }
    let due = *cadence == 0;
    *cadence = (*cadence + 1) % 3;
    due
}

#[test]
fn fast_exterior_cadence_ignores_substeps_and_resets_on_travel() {
    let mut phase = 0;
    for expected in [true, false, false, true] {
        assert_eq!(visual_due(true, true, &mut phase), expected);
        assert!(!visual_due(true, false, &mut phase));
    }
    assert!(visual_due(false, false, &mut phase));
    assert!(visual_due(true, true, &mut phase));
}

/// Native character cards are modal even though PlayState remains Playing.
/// Leave input, UI and streaming running so Done and load cleanup still work.
pub fn world_unheld(menus: Option<Res<nvf_play::chargen::ChargenMenus>>) -> bool {
    !matches!(menus.as_deref().and_then(|m| m.open.as_ref()),
        Some(nvf_play::chargen::OpenMenu::Oblivion(_)))
}
