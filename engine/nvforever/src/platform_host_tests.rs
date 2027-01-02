//! Checks against the binary's real renderer and registered settings rows.
use crate::graphics::{self, Graphics, Preset as Look};
use bevy::prelude::*;
use nvf_platform::quality::{*, Cap::{At, Free}};
use nvf_play::settings::Settings;

/// The switches `--graphics enhanced` turns on and `vanilla` leaves off, by settings key
/// (`graphics::KEYS` that are switches and differ between the two looks).
#[cfg(test)]
pub fn enhanced_keys() -> Vec<&'static str> {
    let (mut on, mut off) = (Graphics::preset(Look::Enhanced), Graphics::preset(Look::Vanilla));
    graphics::KEYS
        .into_iter()
        .filter(|k| match (on.switch(k).map(|b| *b), off.switch(k).map(|b| *b)) {
            (Some(a), Some(b)) => a != b,
            _ => false,
        })
        .collect()
}

#[test]
fn the_mapped_and_unused_keys_are_41_each_once_and_no_effect_is_a_quality_row() {
    let mut all: Vec<(String, String)> = MAPPED.iter().map(|m| (m.section.to_ascii_lowercase(), m.key.to_ascii_lowercase())).collect();
    all.extend(UNUSED.iter().map(|(s, k)| (s.to_ascii_lowercase(), k.to_ascii_lowercase())));
    let n = all.len();
    all.sort();
    all.dedup();
    assert_eq!((n, all.len()), (41, 41));
    let effects = enhanced_keys();
    assert_eq!(effects, ["ambient-occlusion", "fine-shadows", "bloom", "sharpen", "anisotropic", "light-shafts", "water-reflections", "water-effects"]);
    for m in MAPPED {
        assert!(!effects.contains(&m.row), "{} is an enhanced effect", m.row);
        let (mut a, mut b) = (Graphics::preset(Look::Enhanced), Graphics::preset(Look::Vanilla));
        assert_eq!(a.switch(m.row).map(|x| *x), b.switch(m.row).map(|x| *x), "{} is the same in both looks", m.row);
    }
}

/// The Graphics tab's rows (the page's table), the Quality row left out: what the Look by
/// Quality table answers for.
fn graphics_rows() -> Vec<&'static str> {
    nvf_play::settings_layout::SECTIONS.iter().filter(|s| s.placement.tab == "Graphics").flat_map(|s| s.keys.iter().copied()).filter(|k| *k != QUALITY_KEY).collect()
}

#[test]
fn every_graphics_row_is_in_the_table_or_left_out_with_its_reason() {
    let rows = graphics_rows();
    for key in &rows {
        let tabled = TABLE.iter().filter(|(k, _)| k == key).count();
        let left = LEFT_OUT.iter().filter(|(k, _)| k == key).count();
        assert_eq!(
            tabled + left,
            1,
            "{key}: a Graphics row has to be in quality::TABLE (what each tier does with it) or in quality::LEFT_OUT with its reason, once"
        );
    }
    for (key, _) in &TABLE {
        assert!(rows.contains(key), "{key} is in the table but not a Graphics row");
    }
    for (key, why) in &LEFT_OUT {
        assert!(rows.contains(key), "{key} is left out but not a Graphics row");
        assert!(!why.trim().is_empty(), "{key} is left out without a reason");
    }
}

#[test]
fn the_table_sets_the_files_rows_and_keeps_effects_off_in_vanilla() {
    // The files' rows are the mapped keys' rows and NVForever's own rows, nothing else.
    let mut files: Vec<&str> = TABLE.iter().filter(|(_, e)| *e == Entry::Files).map(|(k, _)| *k).collect();
    let mut want: Vec<&str> = MAPPED.iter().map(|m| m.row).chain(OWN.iter().map(|(_, k, _)| *k)).collect();
    files.sort_unstable();
    want.sort_unstable();
    want.dedup();
    assert_eq!(files, want);
    // Every enhanced effect on the Graphics tab is an effect of the table.
    let rows = graphics_rows();
    for key in enhanced_keys().into_iter().filter(|k| rows.contains(k)) {
        assert!(TABLE.iter().any(|(k, e)| *k == key && matches!(e, Entry::Effect { .. })), "{key} differs between the looks: an effect");
    }
    let high = TIERS.iter().position(|t| *t == "High").unwrap();
    let very_high = TIERS.iter().position(|t| *t == "Very High").unwrap();
    for (key, e) in &TABLE {
        let tiers = match e {
            Entry::Files => continue,
            Entry::AtMost(c) => vec![c],
            Entry::Effect { vanilla, enhanced } => {
                assert_eq!(*vanilla, nvf_platform::quality::VANILLA, "{key}: every effect is off in the Vanilla look at every tier");
                vec![vanilla, enhanced]
            }
        };
        if matches!(e, Entry::Effect { .. }) {
            assert_ne!(Graphics::preset(Look::Vanilla).switch(key).map(|b| *b), Some(true), "{key}: an effect is off in the Vanilla look");
        }
        // High and Very High limit nothing in the Enhanced look (they do what they did).
        assert_eq!((tiers.last().unwrap()[high], tiers.last().unwrap()[very_high]), (Free, Free), "{key}");
        // Slice 1 lowers no row (owner decision 2026-12-13, #7813): no tier sets a most
        // in the Enhanced look.
        assert_eq!(*tiers.last().unwrap(), &nvf_platform::quality::FREE, "{key}: slice 1 sets no most in the Enhanced look");
    }
    for tier in TIERS {
        assert_eq!(caps(tier, Look::Enhanced), [], "{tier}: slice 1 turns nothing down");
    }
    assert_eq!(caps("Ultra", Look::Enhanced), [], "not a tier");
}

/// The game's own Graphics rows (`settings::register_graphics`, the decal limit's) over
/// `look`'s fresh install.
fn real_rows(look: Look) -> App {
    let mut app = App::new();
    app.insert_resource(Graphics::preset(look)).insert_resource(graphics::MsaaSetting(Msaa::Off));
    crate::settings::register_graphics(&mut app);
    crate::decals::add_row(&mut app, "Graphics");
    app
}

#[test]
fn each_cap_is_a_choice_of_its_row_and_a_fresh_install_is_within_them() {
    let _offer_probe = crate::dlss_download::TestOfferProbe::new(Some(false));
    let app = real_rows(Look::Enhanced);
    let w = app.world();
    let settings = w.resource::<Settings>();
    let mut asked = 0;
    for (key, e) in &TABLE {
        let Some(i) = settings.index(key) else { continue };
        let caps: Vec<Cap> = match e {
            Entry::Files => continue,
            Entry::AtMost(c) => c.to_vec(),
            Entry::Effect { vanilla, enhanced } => vanilla.iter().chain(enhanced).copied().collect(),
        };
        let s = settings.list()[i];
        for cap in caps {
            let At(name) = cap else { continue };
            assert!(s.slider.is_none(), "{key}: a slider takes no cap (the table names choices)");
            assert!(places(w, settings, key, name).is_some(), "{key}: {name} is not one of its choices");
            asked += 1;
        }
        if let (Entry::Effect { .. }, Some(c)) = (e, settings.choices(i)) {
            assert_eq!((c.names)(w).first().map(String::as_str), Some("Off"), "{key}: an effect list starts at Off");
        }
    }
    assert!(asked > 20, "the game's rows were registered ({asked} caps asked)");
    // A fresh install is within every tier's caps: slice 1 lowers no row.
    for look in [Look::Vanilla, Look::Enhanced] {
        let _offer_probe = crate::dlss_download::TestOfferProbe::new(Some(false));
        let app = real_rows(look);
        let w = app.world();
        let settings = w.resource::<Settings>();
        assert_eq!(current_look(w), look, "a fresh install's look is read back");
        for tier in TIERS {
            let over: Vec<&str> = caps(tier, look).into_iter().filter(|(k, n)| places(w, settings, k, n).is_some_and(|(now, cap)| now > cap)).map(|(k, _)| k).collect();
            assert_eq!(over, Vec::<&str>::new(), "{look:?} {tier}");
        }
    }
}

/// The shadows lever keeps the player's Sun shadows row: the page reads the player's
/// choice while Performance is in force, a choice made meanwhile is kept, and letting go
/// gives back what the player chose.
#[test]
#[allow(clippy::field_reassign_with_default)] // SkyState's other fields are private to its module
fn governed_shadows_keep_the_players_choice() {
    use crate::shadow_rate::{govern_performance, set_sun_shadow_choice, sun_shadow_choice, GovernedShadows, PerformanceShadows};
    let mut world = World::new();
    world.init_resource::<PerformanceShadows>();
    let mut sky = crate::sky::SkyState::default();
    sky.shadows = true;
    world.insert_resource(sky);
    govern_performance(&mut world, true);
    assert!(world.resource::<PerformanceShadows>().0, "Performance in force");
    assert_eq!(sun_shadow_choice(&world), 2, "the row still reads Quality");
    govern_performance(&mut world, false);
    assert!(!world.resource::<PerformanceShadows>().0);
    assert_eq!(world.resource::<GovernedShadows>().0, None);
    // The player picks Performance while it is held: kept when it lets go.
    govern_performance(&mut world, true);
    set_sun_shadow_choice(&mut world, 1);
    assert_eq!(sun_shadow_choice(&world), 1);
    govern_performance(&mut world, false);
    assert!(world.resource::<PerformanceShadows>().0);
    assert_eq!(sun_shadow_choice(&world), 1);
    // Already Performance: holding and letting go change nothing.
    govern_performance(&mut world, true);
    govern_performance(&mut world, false);
    assert!(world.resource::<PerformanceShadows>().0);
}

/// With the sun's shadows off the governor's hold changes nothing in force; turned on
/// while it holds, they come on in Performance, and letting go gives back Quality.
#[test]
fn governed_shadows_wait_while_the_sun_casts_none() {
    use crate::shadow_rate::{govern_performance, set_sun_shadow_choice, sun_shadow_choice, GovernedShadows, PerformanceShadows};
    let mut world = World::new();
    world.init_resource::<PerformanceShadows>();
    world.insert_resource(crate::sky::SkyState::default());
    assert!(!world.resource::<crate::sky::SkyState>().shadows);
    govern_performance(&mut world, true);
    assert!(!world.resource::<PerformanceShadows>().0, "nothing in force without shadows");
    assert_eq!(world.resource::<GovernedShadows>().0, Some(false), "the hold is recorded");
    set_sun_shadow_choice(&mut world, 2);
    assert!(world.resource::<crate::sky::SkyState>().shadows);
    assert!(world.resource::<PerformanceShadows>().0, "Performance in force as they come on");
    assert_eq!(sun_shadow_choice(&world), 2, "the row reads Quality");
    govern_performance(&mut world, false);
    assert!(!world.resource::<PerformanceShadows>().0);
}

mod controller_touch {
    use bevy::prelude::*;
    fn add_touch(app: &mut App) {
        app.add_plugins(crate::touch::TouchControlsPlugin);
    }
    fn stick_visibility(app: &mut App) -> Visibility {
        let world = app.world_mut();
        let mut q = world.query::<(&crate::touch::TouchVisual, &Visibility)>();
        *q.iter(world)
            .find(|(visual, _)| matches!(visual, crate::touch::TouchVisual::Stick))
            .unwrap()
            .1
    }
    #[test]
    fn controller_use_hides_overlay_and_first_touch_only_restores_it() {
        nvf_platform::android_controller::tests::controller_use_hides_overlay_and_first_touch_only_restores_it(add_touch, stick_visibility);
    }
    #[test]
    fn active_disconnect_cancels_holds_returns_touch_and_rejects_stale_native_events() {
        nvf_platform::android_controller::tests::active_disconnect_cancels_holds_returns_touch_and_rejects_stale_native_events(add_touch);
    }
    #[test]
    fn opt_out_stays_controller_until_touch_has_no_available_pad() {
        nvf_platform::android_controller::tests::opt_out_stays_controller_until_touch_has_no_available_pad(add_touch);
    }
}

mod shader_budget {
    use nvf_platform::settings::shader_budget::register;
    use nvf_codemods::codemod_p2a::fnv_codemod::phase3c::{ShaderBudget, ShaderLimit};
    use nvf_codemods::codemod_p3c::Phase3cBridge;
    use bevy::prelude::*;
    use nvf_codemods::codemod_p2a::fnv_codemod::phase3c::Phase3cHost;
    use nvf_play::settings::{apply_stored, pick, Settings, SettingsFile};
    #[test]
    fn shader_controls_round_trip_without_granting_or_changing_asset_presets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("NVForever.ini");
        let start = || {
            let mut app = App::new();
            app.init_resource::<Phase3cBridge>()
                .insert_resource(SettingsFile(Some(path.clone())));
            crate::codemod_gltf::budget::register(&mut app);
            register(&mut app);
            apply_stored(app.world_mut());
            app
        };
        let mut app = start();
        let w = app.world_mut();
        let bridge = w.resource::<Phase3cBridge>().clone();
        let values = |b: ShaderBudget| {
            [
                ShaderLimit::Trips,
                ShaderLimit::Textures,
                ShaderLimit::Statements,
                ShaderLimit::Expressions,
            ]
            .map(|l| b.value(l))
        };
        assert_eq!(values(bridge.shader_budget()), [64, 64, 1024, 2048]);
        let mut set = |key: &str, value: &str| {
            let row = w
                .resource::<Settings>()
                .list()
                .iter()
                .position(|s| s.key == key)
                .unwrap();
            pick(w, row, value)
        };
        assert!(!set("codemod-shader-max-loops", "257"));
        assert!(set("codemod-shader-max-loops", "16"));
        assert!(set("codemod-shader-max-textures", "256"));
        assert!(set("codemod-shader-max-statements", "512"));
        assert!(set("codemod-shader-max-expressions", "8192"));
        assert!(set("codemod-asset-budget", "Total Conversion"));
        let expected = [16, 256, 512, 8192];
        assert_eq!(values(bridge.shader_budget()), expected);
        let restarted = start();
        assert_eq!(
            values(
                restarted
                    .world()
                    .resource::<Phase3cBridge>()
                    .shader_budget()
            ),
            expected
        );
    }
}
