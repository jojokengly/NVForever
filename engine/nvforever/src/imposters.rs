//! Imposters: references drawn while the camera stands in a region whose imposter list
//! names them, at any distance. The rule and its sources: `fnv_world::imposter`,
//! docs/spec-notes/world.md §2.
//!
//! From afar the list draws a reference when it is persistent, whether or not it carries the
//! Imposter flag (XSRF) itself (#11287) [observed in the original, 2027-01-01: the two
//! nuclear clouds after Lonesome Road, listed, persistent and not flagged, are drawn 68,000
//! and 151,000 units away; five listed sheets of the Divide's sandstorm, not persistent,
//! three of them flagged, are not]. What the flag still decides: cells never draw a flagged
//! reference (`world::load_cell`), so a persistent one comes from the list alone, and one that
//! is not persistent is never drawn, not with its own cell either [observed, 2027-01-02:
//! 0x00171400, 0x001730C2 and a sheet of the sandstorm, loaded, close by]. One without the
//! flag is an ordinary reference of its cell as well, so the list draws it only while nothing
//! else does: not while its cell is loaded or drawn by the full-detail ring or the distant
//! objects, and not when it is visible when distant, which the distant land's own blocks hold.
//!
//! WastelandNV's are the Strip's walls, hotels and light glows and the South Vegas
//! buildings, as flat stand-ins seen from far vantage points (StripImposter,
//! StripImposterBlackMountain, StripImposterJacobstown); near Vegas
//! (StripImposterClose) only near versions of the glows are listed, and the full
//! buildings in the loaded cells show [observed].
//!
//! The camera's position stands for the player's [engineering choice: in play mode the
//! camera is the player's eye; the free-fly camera has no player].
//!
//! The drawn references' scripts run while they are drawn (`fnv_game::Game::imposter_refs`):
//! [hypothesis] Lucky 38 Exterior Remastered places a day and a night tower imposter at one spot and
//! each hides itself by its own GameMode block at the other time of day; with neither
//! running, both stood there and z-fought (white, red and dark tubes by view angle). Their
//! Disable and Enable reach the drawn entities through `RefVisual` sync (nvf-play).

use crate::emittance::EmittanceState;
use crate::world::{bevy_to_game, ref_affine, spawn_model, Streamer, WorldData, WorldRoot};
use bevy::prelude::*;
use fnv_sim::FormId;
use fnv_world::placed::{base_object, placement_visible_when_distant, ref_flags};
use nvf_assets::model::ModelCtx;
use nvf_play::script::ScriptState;
use std::collections::{BTreeSet, HashMap};

/// The imposters drawn now.
#[derive(Resource, Default)]
pub struct Imposters {
    /// The worldspace and the regions (indices into `WorldData::imposters`) the camera
    /// was in when the drawn set was chosen; `None` before the first choice.
    chosen: Option<(u32, Vec<usize>)>,
    /// What those regions list, and whether the list may draw each.
    listed: Vec<(fnv_world::Placement, Listed)>,
    /// Of the listed references whose drawing depends on their cells, those drawn from the
    /// list when the set was chosen.
    by_cell: Vec<u32>,
    /// Reference → the entity holding its model (a child of the world root).
    drawn: HashMap<u32, Entity>,
}

/// What a region's list means for a reference it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listed {
    /// Flagged and persistent: drawn from the list alone, at any distance.
    Always,
    /// Persistent without the flag: at any distance while its grid square's own drawing does
    /// not show it.
    Far((i32, i32)),
    /// Never drawn from the list: off at the start, not persistent, or held by the distant
    /// land's blocks.
    Never,
}

/// The kind of a listed reference; `distant`: it is visible when distant.
fn listed_kind(p: &fnv_world::Placement, enabled: bool, distant: bool) -> Listed {
    let cell = fnv_world::cell_of(p.position[0], p.position[1]);
    let persistent = p.flags & ref_flags::PERSISTENT != 0;
    match (p.imposter, persistent) {
        _ if !enabled => Listed::Never,
        (true, true) => Listed::Always,
        (false, true) if !distant && p.draws_base_model() => Listed::Far(cell),
        _ => Listed::Never,
    }
}

/// Whether the list draws a reference whose drawing depends on its cell: `drawn`, its own
/// drawing (a loaded cell or an option's) shows the reference.
fn by_cell(kind: Listed, drawn: impl FnOnce((i32, i32)) -> bool) -> bool {
    match kind {
        Listed::Far(cell) => !drawn(cell),
        Listed::Always | Listed::Never => false,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn update(
    mut commands: Commands,
    world: Res<WorldData>,
    mut streamer: ResMut<Streamer>,
    mut state: ResMut<Imposters>,
    root: Query<Entity, With<WorldRoot>>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    mut models: ModelCtx,
    mut emittance: ResMut<EmittanceState>,
    mut script: Option<ResMut<ScriptState>>,
    seamless: Option<Res<nvf_play::seamless::SeamlessSettings>>,
    ring: Res<crate::full_detail::FullDetailRing>,
    far: Res<crate::distant_objects::DistantState>,
) {
    // The scripts' data loads on a thread and may arrive after the first choice, so the
    // drawn set is handed over in any frame it differs, not only when it changes.
    hand_to_scripts(&mut script, &state.drawn);
    let (Ok(root), Ok(cam)) = (root.single(), camera.single()) else { return };
    let g = bevy_to_game(cam.translation());
    let regions: Vec<usize> = if streamer.interior.is_some() {
        Vec::new()
    } else {
        let rs = &world.imposters.regions;
        (0..rs.len()).filter(|&i| rs[i].world == Some(world.world) && rs[i].contains(g.x, g.y)).collect()
    };
    let key = (world.world, regions);
    let rs = &world.imposters.regions;
    let moved = state.chosen.as_ref() != Some(&key);
    if moved {
        let listed: BTreeSet<u32> = key.1.iter().flat_map(|&i| rs[i].refs.iter().copied()).collect();
        // Enabled at the start; a script's Enable or Disable later is `RefVisual` sync's
        // (nvf-play).
        state.listed = listed
            .iter()
            .filter_map(|&r| world.index.placement(world.lo, world.schema, r))
            .map(|p| {
                let kind = listed_kind(&p, world.enabled(&p, 0), placement_visible_when_distant(world.lo, &p));
                (p, kind)
            })
            .collect();
    }
    let loaded = |c: (i32, i32)| streamer.loaded.contains_key(&c);
    let now: Vec<u32> = state
        .listed
        .iter()
        .filter(|(p, kind)| by_cell(*kind, |c| loaded(c) || ring.draws(c, p.form_id) || far.draws(c, p.form_id)))
        .map(|(p, _)| p.form_id)
        .collect();
    if !moved && state.by_cell == now {
        return;
    }
    let want: Vec<fnv_world::Placement> =
        state.listed.iter().filter(|(p, kind)| *kind == Listed::Always || now.contains(&p.form_id)).map(|(p, _)| p.clone()).collect();
    let gone: Vec<u32> = state.drawn.keys().filter(|r| !want.iter().any(|p| p.form_id == **r)).copied().collect();
    for r in &gone {
        if let Some(e) = state.drawn.remove(r) {
            commands.entity(e).despawn();
        }
    }
    let s = &mut *streamer;
    let ajar_doors = crate::doors::ajar_drawn(seamless.as_deref());
    let mut added = 0;
    for p in &want {
        let r = &p.form_id;
        if state.drawn.contains_key(r) {
            continue;
        }
        let Some(base) = p.base.and_then(|b| base_object(world.lo, world.schema, b)) else { continue };
        let holder = commands.spawn((Name::new(format!("Imposter {r:08X}")), Transform::IDENTITY, Visibility::default())).id();
        commands.entity(root).add_child(holder);
        spawn_model(&mut commands, holder, &world, p, *r, &base, ref_affine(p), &mut models, &mut emittance, &s.hide, &mut s.stats, crate::world::SpawnMode::Full, ajar_doors);
        state.drawn.insert(*r, holder);
        added += 1;
    }
    let names: Vec<&str> = key.1.iter().map(|&i| rs[i].edid.as_deref().unwrap_or("?")).collect();
    info!(
        "imposters: {} drawn ({} added, {} removed) for regions [{}]",
        state.drawn.len(),
        added,
        gone.len(),
        names.join(", ")
    );
    state.chosen = Some(key);
    state.by_cell = now;
    hand_to_scripts(&mut script, &state.drawn);
}

/// Make the scripts' imposter set (`fnv_game::Game::imposter_refs`) the drawn references
/// when it differs; read first, so `ScriptState` is not marked changed in other frames.
fn hand_to_scripts(script: &mut Option<ResMut<ScriptState>>, drawn: &HashMap<u32, Entity>) {
    let Some(have) = script.as_ref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game.imposter_refs) else { return };
    if have.len() == drawn.len() && drawn.keys().all(|r| have.contains(&FormId(*r))) {
        return;
    }
    let Some(rt) = script.as_mut().and_then(|s| s.rt.as_mut()) else { return };
    rt.game.imposter_refs = drawn.keys().map(|&r| FormId(r)).collect();
    info!("imposters: {} drawn references' scripts run (fnv_game imposter_refs)", rt.game.imposter_refs.len());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::tests::flagged_placement;

    /// #11287: from afar the list draws persistent references, with or without their own
    /// Imposter flag, and no others; none is drawn by the list and its cell at once.
    #[test]
    fn a_listed_reference_is_far_drawn_when_persistent() {
        let cell = (-23, -28);
        let at = |imposter: bool, persistent: bool| fnv_world::Placement {
            position: [-93_165.0, -113_259.0, 13_170.0],
            flags: if persistent { ref_flags::PERSISTENT } else { 0 },
            ..flagged_placement(imposter, false)
        };
        let kind = |imposter, persistent| listed_kind(&at(imposter, persistent), true, false);
        assert_eq!(kind(true, true), Listed::Always);
        assert_eq!(kind(false, false), Listed::Never, "only with its cell");

        let far = kind(false, true);
        assert_eq!(far, Listed::Far(cell));
        assert!(by_cell(far, |_| false), "its cell is not drawn: the list shows it");
        assert!(!by_cell(far, |c| c == cell), "drawn with its cell: not twice");

        assert_eq!(kind(true, false), Listed::Never, "flagged, not persistent: nowhere");

        assert_eq!(listed_kind(&at(false, true), true, true), Listed::Never, "the distant land's blocks hold it");
        assert_eq!(listed_kind(&at(true, true), true, true), Listed::Always);
        assert_eq!(listed_kind(&at(true, true), false, false), Listed::Never, "off at the start");
        let volume = fnv_world::Placement { primitive: true, ..at(false, true) };
        assert_eq!(listed_kind(&volume, true, false), Listed::Never, "an editor volume");
    }
}
