//! A guest that joined before its own Doc Mitchell had spoken gets what he gives
//! (`fnv_game::coop_opening`, #10680): once its game is kept as its own, its world is up and
//! the host's opening quest, or a full round of the host's story, was heard, so whether the
//! host is past his lines is known.
//!
//! Log: `co-op: Doc Mitchell's things given to this guest: …`.

use super::*;

/// Whether the guest's kit may be looked at now (pure, for the tests).
fn ready(guest: bool, host_lost: bool, loading: bool, host_placed: bool) -> bool {
    guest && !host_lost && !loading && host_placed
}

/// Each frame until it is settled (`CoopStory::opening_kit`).
pub(super) fn give(
    coop: Res<Coop>,
    solo: Option<Res<nvf_play::save::SoloBase>>,
    script: Option<ResMut<nvf_play::script::ScriptState>>,
    sim: Option<ResMut<nvf_play::sim::SimState>>,
    loading: Option<Res<Loading>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
) {
    let Some(own) = solo.as_deref().and_then(|s| s.0.as_deref()) else { return };
    let host_place = coop.host_place.map(|(p, _)| p);
    let busy = loading.is_some_and(|l| l.active()) || at_main_menu(main_menu.as_deref());
    if !ready(coop.is_guest(), coop.host_lost, busy, host_place.is_some()) {
        return;
    }
    let (Some(mut script), Some(mut sim)) = (script, sim) else { return };
    // Looked at without marking the scripts changed once it is settled.
    if script.rt.as_ref().is_none_or(|rt| {
        let g = &rt.game;
        g.coop_story.opening_kit || !g.coop_guest || !g.opening_kit_may_be_settled(coop.story.settled)
    }) {
        return;
    }
    let Some(rt) = script.rt.as_mut() else { return };
    let host_in = match host_place {
        Some(Place::Interior(c)) => Some(FormId(c)),
        _ => None,
    };
    let given = nvf_play::script::with_world(rt, &mut sim, |rt| rt.game.give_opening_kit(&own.game, host_in));
    if let Some(given) = given.filter(|g| !g.is_empty()) {
        let names: Vec<String> = given.iter().map(|(i, n)| format!("{} x{n}", rt.game.data.name(*i))).collect();
        info!("co-op: Doc Mitchell's things given to this guest: {}", names.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::ready;

    #[test]
    fn the_kit_waits_for_the_world_and_the_hosts_place() {
        assert!(ready(true, false, false, true));
        assert!(!ready(false, false, false, true), "no guest");
        assert!(!ready(true, true, false, true), "the host is lost");
        assert!(!ready(true, false, true, true), "loading, or at the main menu");
        assert!(!ready(true, false, false, false), "the host's place is not known");
    }
}
