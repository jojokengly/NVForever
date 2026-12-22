//! Native pilot policy. Keep world interactions on the same paths as play.
use bevy::prelude::*;
use fnv_game::Game;
use fnv_sim::FormId;

use fnv_nav::{Place, Space};
use nvf_play::pipboy::data::{
    travel::{Ask, FastTravelAsk, FastTravelConfirmed},
    DataState,
};

#[derive(Resource)]
pub struct Turbo;

const FT_MIN_AWAY_FROM_HERE: f32 = 4_000.0;
const FT_MIN_JUMP_DIST: f32 = 15_000.0;
const FT_MIN_SAVINGS: f32 = 15_000.0;


/// Inserted only on explicit opt-in. Re-evaluates per `move_player` step and
/// after exiting an interior onto Tamriel without looping to the same marker.
#[derive(Resource, Default)]
pub struct FastTravel {
    step: Option<(usize, usize)>,
    used_markers: Vec<u32>,
    best_remaining: Option<f32>,
    pending: Option<(u32, u8, f32)>,
    retry_after: f64,
    missed: Option<(Place, Place, usize)>,
    logged_no_marker: Option<(Space, [i32; 3])>,
    markers: Option<Vec<nvf_play::pipboy::data::read::Marker>>,
}

impl FastTravel {
    fn sync_step(&mut self, step: (usize, usize)) {
        if self.step != Some(step) {
            self.step = Some(step);
            self.used_markers.clear();
            self.best_remaining = None;
            self.pending = None;
            self.logged_no_marker = None;
            self.missed = None;
        }
    }

    fn should_log_no_marker(&mut self, dest: Place) -> bool {
        let key = (
            dest.space,
            dest.pos.map(|v| (v / 1024.0).floor() as i32),
        );
        if self.logged_no_marker == Some(key) {
            return false;
        }
        self.logged_no_marker = Some(key);
        true
    }

    // [design] Never delay the first scan or the return from an interior.
    // After a miss, avoid repeating all route searches on every walking frame.
    fn should_scan(&mut self, here: Place, goal: Place, world: u32, discoveries: usize) -> bool {
        if here.space != Space::World(world) {
            self.missed = None;
            return false;
        }
        !self.missed.is_some_and(|(start, end, count)| {
            start.space == here.space && end.space == goal.space && discoveries == count
                && distance(start.pos, here.pos) < 1024. && distance(end.pos, goal.pos) < 1024.
        })
    }

    fn may_request(&self, now: f64, grounded: bool) -> bool {
        grounded && now >= self.retry_after
    }

    fn note_used(&mut self, marker: u32) {
        if !self.used_markers.contains(&marker) {
            self.used_markers.push(marker);
        }
    }

    fn note_confirmed(&mut self, marker: u32, remaining: f32) {
        self.note_used(marker);
        if remaining.is_finite() {
            self.best_remaining = Some(self.best_remaining.map_or(remaining, |b| b.min(remaining)));
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct TravelAid<'w> {
    policy: Option<ResMut<'w, FastTravel>>,
    play: Option<Res<'w, nvf_play::PlayWorld>>,
    map: Option<ResMut<'w, DataState>>,
    ask: Option<ResMut<'w, Messages<FastTravelAsk>>>,
    yes: Option<ResMut<'w, Messages<FastTravelConfirmed>>>,
}

fn long_leg(enabled: bool, here: Place, dest: Place, tamriel: u32) -> bool {
    enabled
        && here.space == Space::World(tamriel)
        && dest.space == here.space
        && distance(here.pos, dest.pos) > 61_440.0
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn in_world_or_child(refs: &fnv_sim::RefTable, marker_world: u32, world: u32) -> bool {
    marker_world == world || refs.world_parents.get(&FormId(marker_world)) == Some(&FormId(world))
}

fn marker_landing_pos(
    refs: &fnv_sim::RefTable,
    world: u32,
    marker: &nvf_play::pipboy::data::read::Marker,
) -> Option<[f32; 3]> {
    if !in_world_or_child(refs, marker.world, world) {
        return None;
    }
    if let Some(linked) = refs
        .get(FormId(marker.form))
        .and_then(|p| p.linked)
        .and_then(|l| refs.get(l))
    {
        if let Some(lw) = linked.cell.and_then(|c| refs.world_of(c)) {
            if in_world_or_child(refs, lw.0, world) {
                return Some(linked.pos);
            }
            return None;
        }
    }
    Some(marker.pos)
}

fn route_improves_by(current_len: f32, candidate_len: f32, min_savings: f32) -> bool {
    current_len.is_finite() && candidate_len.is_finite() && candidate_len + min_savings < current_len
}

// TES4 does not run Pip-Boy DATA preparation. Read authored XMRK flags
// as well as discoveries, just like the native map travel validator.
#[allow(clippy::too_many_arguments)]
fn candidate_markers(
    markers: &[nvf_play::pipboy::data::read::Marker],
    map: &DataState,
    refs: &fnv_sim::RefTable,
    world: u32,
    here: Place,
    dest: Place,
    excluded: &[u32],
    best_remaining: Option<f32>,
) -> Vec<(f32, u32, [f32; 3])> {
    let current_dist = distance(here.pos, dest.pos);
    let mut out: Vec<(f32, u32, [f32; 3])> = markers
        .iter()
        .filter_map(|m| {
            if excluded.contains(&m.form) {
                return None;
            }
            if !(m.flags & 3 == 3 || map.is_discovered(m.form))
            {
                return None;
            }
            let landing = marker_landing_pos(refs, world, m)?;
            let jump_dist = distance(here.pos, landing);
            if jump_dist <= FT_MIN_AWAY_FROM_HERE || jump_dist <= FT_MIN_JUMP_DIST {
                return None;
            }
            let remaining = distance(landing, dest.pos);
            if !route_improves_by(current_dist, remaining, FT_MIN_SAVINGS) {
                return None;
            }
            if best_remaining.is_some_and(|prev| remaining >= prev) {
                return None;
            }
            Some((remaining, m.form, landing))
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

#[cfg(test)]
fn nearest_marker(
    markers: &[nvf_play::pipboy::data::read::Marker],
    map: &DataState,
    refs: &fnv_sim::RefTable,
    world: u32,
    here: Place,
    dest: Place,
    excluded: &[u32],
) -> Option<(f32, u32)> {
    candidate_markers(markers, map, refs, world, here, dest, excluded, None)
        .into_iter()
        .next()
        .map(|(remaining, form, _)| (remaining, form))
}

impl TravelAid<'_> {
    pub fn ready(&self) -> bool {
        self.policy.is_some()
    }

    pub fn request(
        &mut self,
        (step, now, grounded): ((usize, usize), f64, bool),
        here: Place,
        dest: Place,
        script: &nvf_play::script::ScriptState,
        sim: &nvf_play::sim::SimState,
        nav: Option<(&fnv_nav::pathgrid::PathGrids, &fnv_nav::NavGraph)>,
    ) -> bool {
        let (Some(policy), Some(map), Some(ask), Some(yes), Some(rt)) = (
            self.policy.as_deref_mut(),
            self.map.as_deref_mut(),
            self.ask.as_deref_mut(),
            self.yes.as_deref_mut(),
            script.rt.as_ref(),
        ) else {
            return false;
        };
        policy.sync_step(step);
        if let Some((id, waited, rem)) = policy.pending {
            match map.popup.as_ref().map(|p| &p.ask) {
                Some(Ask::Travel(target)) if *target == id => {
                    map.popup = None;
                    policy.pending = None;
                    if !grounded {
                        return false;
                    }
                    policy.note_confirmed(id, rem);
                    yes.write(FastTravelConfirmed(id));
                    info!("pilot: confirmed fast travel to {:?}", FormId(id));
                    return true;
                }
                Some(Ask::Refused) => {
                    // [design] Walk or defend during the cooldown, including across steps.
                    policy.retry_after = now + 8.;
                    policy.pending = None;
                    policy.note_used(id);
                    warn!(
                        "pilot: native fast travel refused for {:?}: {:?}",
                        FormId(id),
                        map.popup.take()
                    );
                }
                _ if waited < 30 => {
                    policy.pending = Some((id, waited.saturating_add(1), rem));
                    return true;
                }
                _ => {
                    policy.pending = None;
                    policy.note_used(id);
                    warn!(
                        "pilot: fast travel popup timed out for {:?}",
                        FormId(id)
                    );
                }
            }
        }
        if !rt.game.is_oblivion() || map.has_popup() {
            return false;
        }
        let Some(&FormId(world)) = rt.game.data.edids.get("tamriel") else {
            return false;
        };
        let discoveries = map.discovered().len();
        if !policy.should_scan(here, dest, world, discoveries) {
            return false;
        }
        // For interiors or walled cities, measure the actual outdoor approach
        // to the first entrance, never the interior's local coordinates.
        // Evaluate on the first exterior frame, including the landing frame
        // before physics reports grounded. Only dispatch from safe footing.
        if dest.space == here.space && !long_leg(true, here, dest, world) {
            return false;
        }
        let mut route_params = fnv_nav::PathParams {
            open_locked: true,
            ..Default::default()
        };
        let original_goal = dest;
        let (dest, cur_route_len) = if dest.space == here.space {
            let cur_len = nav.and_then(|(grid, graph)| {
                route(grid, here, dest, &route_params, graph).ok().map(|p| p.length)
            });
            (dest, cur_len)
        } else {
            let Some((grid, graph)) = nav else {
                return false;
            };
            exclude_disabled(grid, graph, &sim.world, &[], &mut route_params);
            let Ok(path) = route(grid, here, dest, &route_params, graph) else {
                return false;
            };
            let Some(pos) = path.legs.first().and_then(|l| l.door?.door_at) else {
                return false;
            };
            let outdoor_len = path.legs.first().filter(|l| l.points.len() >= 2).map(|l| {
                l.points
                    .windows(2)
                    .map(|w| {
                        separation(
                            Place { space: l.space, pos: w[0] },
                            Place { space: l.space, pos: w[1] },
                        )
                    })
                    .sum::<f32>()
            });
            (
                Place {
                    space: here.space,
                    pos,
                },
                outdoor_len,
            )
        };
        if !long_leg(true, here, dest, world) {
            return false;
        }
        let Some(play) = self.play.as_deref() else {
            return false;
        };
        let markers = policy.markers.get_or_insert_with(|| {
            nvf_play::pipboy::data::read::markers(play.0.lo, play.0.schema, sim.refs)
        });
        let candidates = candidate_markers(
            markers,
            map,
            sim.refs,
            world,
            here,
            dest,
            &policy.used_markers,
            policy.best_remaining,
        );
        // Reject candidates whose Euclidean distance looks closer but whose actual
        // PGRD route around water, mountains, or walls is longer (MS23/SQ04 guard).
        let chosen = match (nav, cur_route_len) {
            (Some((grid, graph)), Some(cur_len)) => {
                candidates.into_iter().find_map(|(rem, id, landing)| {
                    let cand = Place {
                        space: here.space,
                        pos: landing,
                    };
                    let cand_len = route(grid, cand, dest, &route_params, graph).ok()?.length;
                    if route_improves_by(cur_len, cand_len, FT_MIN_SAVINGS) {
                        Some((rem, id))
                    } else {
                        info!(
                            "pilot: rejected fast travel to {:?}: route {cur_len:.0} -> {cand_len:.0} (needs >={FT_MIN_SAVINGS:.0}u savings)",
                            FormId(id)
                        );
                        None
                    }
                })
            }
            _ => None,
        };
        let Some((remaining, id)) = chosen else {
            policy.missed = Some((here, original_goal, discoveries));
            let marker_count = markers.len();
            if policy.used_markers.is_empty() && policy.should_log_no_marker(dest) {
                warn!(
                    "pilot: no eligible marker among {marker_count} markers for {:?}, walking",
                    dest
                );
            }
            return false;
        };
        if !policy.may_request(now, grounded) {
            return false;
        }
        info!(
            "pilot: requesting fast travel to {:?}, {remaining:.0} units left to walk",
            FormId(id)
        );
        policy.pending = Some((id, 0, remaining));
        ask.write(FastTravelAsk(id));
        true
    }
}

#[test]
fn marker_travel_requires_opt_in_and_long_tamriel_leg() {
    let here = Place {
        space: Space::World(7),
        pos: [0.0; 3],
    };
    let mut dest = Place {
        space: here.space,
        pos: [61_440.0, 0.0, 0.0],
    };
    assert!(!long_leg(true, here, dest, 7));
    dest.pos[0] += 1.0;
    assert!(!long_leg(
        App::new().world().contains_resource::<FastTravel>(),
        here,
        dest,
        7
    ));
    assert!(long_leg(true, here, dest, 7));
    assert!(!long_leg(true, here, dest, 8));
    dest.space = Space::Interior(7);
    assert!(!long_leg(true, here, dest, 7));
}

/// [observed: Remastered Oblivion.esm PGRP/PGRR/PGRI flood from
/// 000133BD and 00007A67] The nearest pair between the 42-point island
/// and mainland are submerged. Walk/swim normally between them [design].
pub fn link_niben_bay(grid: &mut fnv_nav::pathgrid::PathGrids, nav: &fnv_nav::NavGraph) -> bool {
    let p = fnv_nav::PathParams {
        opens_doors: true,
        open_locked: true,
        through_disabled: true,
        ..Default::default()
    };
    let space = Space::World(60);
    if !grid
        .portals(&p, nav)
        .any(|(a, b, id)| id == 0x133bd && a.space == space && b == Space::World(73595))
    {
        return false;
    }
    let shore = Place {
        space,
        pos: [84736., -45056., -184.],
    };
    let island = Place {
        space,
        pos: [86447.625, -34587.8, -18.],
    };
    let linked = grid.link_points(shore, island);
    info!("pilot: Niben Bay PGRD swim link installed={linked}");
    linked
}

/// Include untouched, initially disabled portals as well as script changes.
/// SE08OrderFringeDoorREF overlaps SE01Door1REF at exactly the same position.
pub fn exclude_disabled(
    grid: &fnv_nav::pathgrid::PathGrids,
    nav: &fnv_nav::NavGraph,
    world: &fnv_sim::World,
    pending: &[(u32, u32)],
    params: &mut fnv_nav::PathParams,
) {
    let all = fnv_nav::PathParams { open_locked: true, through_disabled: true, ..Default::default() };
    for (_, _, id) in grid.portals(&all, nav) {
        if world.is_enabled(FormId(id)) == Ok(false) && !pending.iter().any(|&(_, d)| d == id) {
            params.refused_doors.push(id);
        }
    }
}

/// [design] Plan XTELs first. Later legs are estimates until the player lands.
pub fn route(
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
) -> Result<fnv_nav::Path, fnv_nav::PathError> {
    let chain = crate::navmesh::find_portal_chain(grid, nav, from, goal, params)
        .ok_or(fnv_nav::PathError::Unreachable { expanded: 0 })?;
    let next = |i: usize| chain.get(i).and_then(|(_, d)| d.door_at).unwrap_or(goal.pos);
    let target = Place { space: from.space, pos: next(0) };
    let mut path = approach(grid, from, target, params, nav)?;
    for (i, &(space, door)) in chain.iter().enumerate() {
        path.legs[i].door = Some(door);
        let end = next(i + 1);
        path.length += separation(Place { space, pos: door.arrival }, Place { space, pos: end });
        path.legs.push(fnv_nav::Leg {
            space, points: vec![door.arrival, end], door: None,
            corridor: vec![], door_stops: vec![], hops: vec![],
        });
    }
    Ok(path)
}

fn approach(
    grid: &fnv_nav::pathgrid::PathGrids, from: Place, goal: Place,
    params: &fnv_nav::PathParams, nav: &fnv_nav::NavGraph,
) -> Result<fnv_nav::Path, fnv_nav::PathError> {
    let (mut start, mut end) = (from, goal);
    // [design] Retry only missing exterior endpoints. Preserve the selected doors,
    // exclusions and graph failures. The follower walks the extra segments normally.
    let mut path = loop {
        match grid.local_approach(start, end, params, nav) {
            Err(e @ fnv_nav::PathError::NoTriangle { which, .. }) => {
                let point = match which {
                    "start" if start == from => &mut start,
                    "goal" if end == goal => &mut end,
                    _ => return Err(e),
                };
                *point = exterior_snap(*point, grid.enabled_points()).ok_or(e)?;
            }
            result => break result?,
        }
    };
    if start != from {
        path.legs[0].points[0] = from.pos;
        path.start_snap = separation(start, from);
        path.length += path.start_snap;
    }
    if end != goal {
        *path.legs.last_mut().unwrap().points.last_mut().unwrap() = goal.pos;
        path.goal_snap = separation(end, goal);
        path.length += path.goal_snap;
    }
    Ok(path)
}

/// Collects regular openable (non-secret) `DOOR` reference FormIDs currently loaded in
/// `phys` so `Hybrid` LOS string-pulling and `RuntimeNavMesh` baking route cleanly up to
/// and through interior/exterior doorways while keeping secret walls solid until activated.
pub fn collect_openable_doors(game: &Game<'_>, phys: &nvf_play::phys::PhysState) -> Vec<u32> {
    collect_openable_doors_from_refs(game, phys.ref_cell.keys().copied())
}

/// Borrow-friendly variant of [`collect_openable_doors`] for callers holding `phys` separately.
pub fn collect_openable_doors_from_refs(
    game: &Game<'_>,
    loaded_refs: impl IntoIterator<Item = u32>,
) -> Vec<u32> {
    if !game.is_oblivion() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for ref_id in loaded_refs {
        if secret_door(game, ref_id) {
            continue;
        }
        let Some(r) = game.world.placed.get(FormId(ref_id)) else {
            continue;
        };
        if game.world.forms.sig(r.base) == Some(*b"DOOR") {
            out.push(ref_id);
        }
    }
    out.sort_unstable();
    out
}

/// Plans an Oblivion pilot route using the currently active [`crate::nav::OblivionNavMode`],
/// returning `(Path, route_source_tag)` and emitting telemetry on the active backend.
///
/// When `nav_cache` is `None`, automatically shares the process-wide
/// [`crate::navmesh::with_shared_nav_cache`] instance.
#[allow(clippy::too_many_arguments)]
pub fn route_with_mode(
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) -> Result<(fnv_nav::Path, &'static str), fnv_nav::PathError> {
    let mode = crate::nav::current_oblivion_nav_mode();
    let res = match nav_cache {
        Some(cache) => route_for_mode(mode, grid, from, goal, params, nav, phys, Some(cache), exclude_refs),
        None => crate::navmesh::with_shared_nav_cache(|cache| {
            route_for_mode(mode, grid, from, goal, params, nav, phys, Some(cache), exclude_refs)
        }),
    };
    if let Ok((ref path, src)) = res {
        let pts: usize = path.legs.iter().map(|l| l.points.len()).sum();
        info!(
            "oblivion nav: mode={} source={} space={:?} legs={} pts={} dist={:.0}",
            mode.cli_name(),
            src,
            from.space,
            path.legs.len(),
            pts,
            path.length
        );
    }
    res
}

/// Deterministic mode-explicit version of [`route_with_mode`] for head-to-head tests and trials.
#[allow(clippy::too_many_arguments)]
pub fn route_for_mode(
    mode: crate::nav::OblivionNavMode,
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) -> Result<(fnv_nav::Path, &'static str), fnv_nav::PathError> {
    use crate::nav::OblivionNavMode;
    match mode {
        OblivionNavMode::ClassicPgrd => route(grid, from, goal, params, nav).map(|p| (p, "classic_pgrd")),
        OblivionNavMode::Hybrid => {
            let has_phys = phys.world.fixed_bounds().is_some();
            match route(grid, from, goal, params, nav) {
                Ok(mut path) => {
                    if has_phys {
                        if let Some(leg0) = path.legs.first_mut() {
                            if leg0.space == from.space && leg0.points.len() > 2 {
                                leg0.points = crate::steering::shortcut_waypoints(
                                    phys,
                                    &leg0.points,
                                    exclude_refs,
                                );
                                path.length = path
                                    .legs
                                    .iter()
                                    .flat_map(|l| l.points.windows(2))
                                    .map(|w| separation(
                                        Place { space: from.space, pos: w[0] },
                                        Place { space: from.space, pos: w[1] },
                                    ))
                                    .sum();
                            }
                        }
                    }
                    Ok((path, "hybrid"))
                }
                Err(err @ (fnv_nav::PathError::NoTriangle { .. } | fnv_nav::PathError::Unreachable { .. })) => {
                    hybrid_off_grid_bridge(grid, from, goal, params, nav, phys, nav_cache, exclude_refs, err)
                }
                Err(err) => Err(err),
            }
        }
        OblivionNavMode::RuntimeNavMesh => {
            let has_phys = phys.world.fixed_bounds().is_some();
            if has_phys {
                if let Some(cache) = nav_cache {
                    if let Ok(res) = cache.route_multi_space(grid, nav, from, goal, params, phys, exclude_refs) {
                        return Ok(res);
                    }
                }
            }
            route(grid, from, goal, params, nav).map(|p| (p, "classic_pgrd"))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn hybrid_off_grid_bridge(
    grid: &fnv_nav::pathgrid::PathGrids,
    from: Place,
    goal: Place,
    params: &fnv_nav::PathParams,
    nav: &fnv_nav::NavGraph,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
    orig_err: fnv_nav::PathError,
) -> Result<(fnv_nav::Path, &'static str), fnv_nav::PathError> {
    let has_phys = phys.world.fixed_bounds().is_some();
    if from.space == goal.space {
        let horiz = distance(from.pos, goal.pos);
        let allow_local_phys =
            matches!(from.space, Space::Interior(_)) || horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
        // 1. Direct clear physics line-of-sight bridge (zero PGRD required, bounded in exteriors).
        if has_phys
            && allow_local_phys
            && crate::steering::los_walkable_clear(phys, from.pos, goal.pos, exclude_refs)
        {
            let len = separation(from, goal);
            return Ok((
                fnv_nav::Path {
                    legs: vec![fnv_nav::Leg {
                        space: from.space,
                        points: vec![from.pos, goal.pos],
                        corridor: Vec::new(),
                        door: None,
                        door_stops: Vec::new(),
                        hops: Vec::new(),
                    }],
                    length: len,
                    expanded: 0,
                    start_snap: 0.0,
                    goal_snap: 0.0,
                },
                "hybrid",
            ));
        }
        // 2. Local RuntimeNavMesh bridge around obstacles/pillars/stairs when PGRD is broken.
        if has_phys && allow_local_phys {
            if let Some(cache) = nav_cache {
                if let Ok(res) = cache.route_in_space(from.space, from.pos, goal.pos, phys, exclude_refs, 24_000) {
                    return Ok((
                        fnv_nav::Path {
                            legs: vec![fnv_nav::Leg {
                                space: from.space,
                                points: res.points,
                                corridor: Vec::new(),
                                door: None,
                                door_stops: Vec::new(),
                                hops: Vec::new(),
                            }],
                            length: res.length,
                            expanded: res.expanded,
                            start_snap: res.start_snap,
                            goal_snap: res.goal_snap,
                        },
                        "hybrid",
                    ));
                }
            }
        }
        // 3. Extended interior PGRD snap bridge (up to 1536u) when start/goal lies off-grid.
        if matches!(orig_err, fnv_nav::PathError::NoTriangle { .. }) {
            let s_snap = grid.nearest_point_in_space(from, 1536.0).unwrap_or(from);
            let g_snap = grid.nearest_point_in_space(goal, 1536.0).unwrap_or(goal);
            if s_snap != from || g_snap != goal {
                if let Ok(mut path) = route(grid, s_snap, g_snap, params, nav) {
                    if s_snap != from {
                        path.legs[0].points.insert(0, from.pos);
                        path.start_snap = separation(from, s_snap);
                    }
                    if g_snap != goal {
                        path.legs.last_mut().unwrap().points.push(goal.pos);
                        path.goal_snap = separation(g_snap, goal);
                    }
                    path.length += path.start_snap + path.goal_snap;
                    return Ok((path, "hybrid"));
                }
            }
        }
        return Err(orig_err);
    }

    // Cross-space off-grid bridge: find portal chain and bridge Leg 0 from off-grid `from.pos`
    // to the first load door using live physics LOS / RuntimeNavMesh.
    if let Some(cache) = nav_cache {
        if has_phys {
            if let Ok((path, _)) = cache.route_multi_space(grid, nav, from, goal, params, phys, exclude_refs) {
                return Ok((path, "hybrid"));
            }
        }
    }
    Err(orig_err)
}

/// Applies shared live physics obstacle avoidance to the Quest Pilot's walking heading and
/// jump intent under the active [`crate::nav::OblivionNavMode`].
///
/// No-op in `ClassicPgrd` mode so the 2006 PGRD baseline stays 100% untouched.
#[allow(clippy::too_many_arguments)]
pub fn steer_pilot_walk(
    feet: [f32; 3],
    dir: [f32; 2],
    target: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
    dodge: &Option<(f64, f32)>,
    now: f64,
    intent: &mut nvf_play::player::MoveIntent,
    want_heading: &mut f32,
) -> bool {
    steer_pilot_walk_for_mode(
        crate::nav::current_oblivion_nav_mode(),
        feet,
        dir,
        target,
        phys,
        nearby_actors,
        dodge,
        now,
        intent,
        want_heading,
    )
}

/// Mode-explicit version of [`steer_pilot_walk`] for deterministic 3-way unit testing.
#[allow(clippy::too_many_arguments)]
pub fn steer_pilot_walk_for_mode(
    mode: crate::nav::OblivionNavMode,
    feet: [f32; 3],
    dir: [f32; 2],
    target: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
    dodge: &Option<(f64, f32)>,
    now: f64,
    intent: &mut nvf_play::player::MoveIntent,
    want_heading: &mut f32,
) -> bool {
    use crate::nav::OblivionNavMode;
    if mode == OblivionNavMode::ClassicPgrd {
        return false;
    }
    if dodge.is_some_and(|(until, _)| now < until) {
        return false;
    }
    let goal_dist = distance(feet, target);
    if goal_dist <= 16.0 || phys.world.fixed_bounds().is_none() {
        return false;
    }
    let mut exclude = Vec::new();
    if let Some(c) = phys.player.as_ref() {
        exclude.push(c.key());
    }
    let params = crate::steering::WhiskerParams {
        reach: if mode == OblivionNavMode::Hybrid { 72.0 } else { 52.0 },
        crowd_radius: 54.0,
        goal_dist: Some(goal_dist),
        exclude,
        ..Default::default()
    };
    let preferred_side = dodge.map_or(1.0, |(_, s)| s);
    let decision = crate::steering::steer_around_obstacles(
        phys,
        feet,
        dir,
        preferred_side,
        nearby_actors,
        &params,
    );
    if decision.suggest_jump {
        intent.jump = true;
    }
    if decision.deflected {
        *want_heading = decision.dir[0].atan2(decision.dir[1]);
        return true;
    }
    false
}

fn separation(a: Place, b: Place) -> f32 {
    distance(a.pos, b.pos).hypot(a.pos[2] - b.pos[2])
}

fn exterior_snap(at: Place, points: impl Iterator<Item = Place>) -> Option<Place> {
    if !matches!(at.space, Space::World(_)) || !at.pos.iter().all(|v| v.is_finite()) {
        return None;
    }
    points.filter(|p| p.space == at.space).min_by(|a, b| {
        separation(at, *a)
            .total_cmp(&separation(at, *b))
            .then_with(|| {
                a.pos
                    .partial_cmp(&b.pos)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    })
}

// [design] One physical escape on the existing route before each replacement.
// Keep the side held by the regular follower, and re-arm only after a replan
// or sustained progress (the walk resets its counters after 300 units).
pub fn unstick(
    intent: &mut nvf_play::player::MoveIntent,
    dodge: &mut Option<(f64, f32)>,
    attempts: &mut u8,
    replans: u8,
    now: f64,
) -> bool {
    if *attempts > replans {
        return false;
    }
    let side = if replans & 1 == 0 { 1. } else { -1. };
    *attempts += 1;
    *dodge = Some((now + 1.2, side));
    intent.jump = true;
    intent.right = side;
    intent.forward = 1.;
    true
}

/// Marker resource inserted only by `PilotPlugin` on Oblivion runs so `--pilot`
/// auto-confirms chargen cards (`RaceMenu`, `ClassMenu`, `BirthsignMenu`) while
/// real players retain the `T174` combat/AI pause during chargen.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct PilotActive;

/// Auto-confirms `RaceMenu`, `ClassMenu`, and `BirthsignMenu` when `--pilot` is active
/// so `MQ01` unfreezes immediately instead of stalling inside `ImperialDungeon01` under
/// the `T174` chargen AI pause. Real players never insert [`PilotActive`].
pub(crate) fn auto_confirm_chargen_for_pilot(
    mut menus: Option<ResMut<nvf_play::chargen::ChargenMenus>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    creator: Option<Res<nvf_play::creator::CreatorData>>,
) {
    use fnv_game::oblivion_chargen::OblivionMenuKind;
    use nvf_play::chargen::OpenMenu;
    let (Some(menus), Some(script), Some(sim)) =
        (menus.as_deref_mut(), script.as_deref_mut(), sim.as_deref_mut())
    else {
        return;
    };
    if menus.answered {
        return;
    }
    let Some(OpenMenu::Oblivion(menu)) = menus.open.as_mut() else {
        return;
    };
    if !matches!(
        menu.kind,
        OblivionMenuKind::RaceMenu
            | OblivionMenuKind::ClassMenu
            | OblivionMenuKind::BirthsignMenu
    ) {
        return;
    }
    let Some(rt) = script.rt.as_mut() else {
        return;
    };
    let kind = menu.kind;
    let committed = nvf_play::script::with_world(rt, sim, |rt| {
        if kind == OblivionMenuKind::RaceMenu {
            menu.apply_live_appearance(&mut rt.game, creator.as_deref());
        }
        menu.commit(&mut rt.game)
    });
    match committed {
        Ok(true) => {
            menus.answered = true;
            menus.dirty = true;
            info!("oblivion pilot: auto-confirmed {kind:?} so MQ01 proceeds");
        }
        Ok(false) => {}
        Err(err) => warn!("oblivion pilot: auto-confirm {kind:?} refused: {err}"),
    }
}

/// [design] Count completed, unsuccessful activation windows, never frames.
/// A different edge or a successful crossing starts a fresh streak.
#[derive(Default)]
pub struct DoorFailures(Option<(u32, u8)>);

impl DoorFailures {
    pub fn rejected(&mut self, door: u32, tried: &mut Vec<(u32, String)>) -> bool {
        let count = match self.0 {
            Some((previous, n)) if previous == door => n.saturating_add(1),
            _ => 1,
        };
        self.0 = Some((door, count));
        if count < 3 {
            return false;
        }
        blacklist_disabled_door(tried, door, "three failed traversals");
        true
    }
}

/// [observed: Oblivion.esm REFR 00083434 and 00056130] Both the candle
/// and handle use XESP to refer to the same hidden door, not XAPR.
pub fn secret_switch(g: &Game, switch: FormId, door: u32) -> bool {
    if !g.is_oblivion() {
        return false;
    }
    let Some(control) = g.world.placed.get(switch) else {
        return false;
    };
    let Some(gate) = g.world.placed.get(FormId(door)) else { return false };
    let linked = |a: FormId, b: FormId| g.world.placed.get(a).is_some_and(|r| {
        r.linked == Some(b) || r.enable_parent.is_some_and(|p| p.reference == b)
            || r.activate_parents.iter().any(|p| p.reference == b)
    });
    control.cell == gate.cell && g.world.forms.sig(control.base) == Some(*b"ACTI")
        && (linked(switch, FormId(door)) || linked(FormId(door), switch))
        && g.data.edid_of.get(&control.base).is_some_and(|s| {
            let name = s.to_ascii_lowercase();
            ["lever", "switch", "handle", "chain", "button", "wheel", "pull", "crank"]
                .iter().any(|word| name.contains(word))
        })
}

pub(crate) fn animated_object(g: &Game, id: FormId) -> bool {
    g.is_oblivion() && g.world.placed.get(id).is_some_and(|r|
        matches!(g.world.forms.sig(r.base), Some(sig) if sig == *b"ACTI" || sig == *b"DOOR"))
}

/// [design] Leave unrelated menus and one-button notices to normal dismissal.
/// Cycle visible non-exit replies on repeated prompts from the same reference.
pub fn door_answer(g: &Game, state: &fnv_game::game::MessageBox, labels: &[String]) -> Option<i32> {
    let owner = state.owner.as_deref()?;
    let id = FormId(u32::from_str_radix(owner.strip_prefix("ref:0x")?, 16).ok()?);
    if state.buttons <= 1 || !animated_object(g, id) { return None; }
    let attempts = g.oblivion_scripts.messages.iter()
        .filter(|m| m.is_box && m.owner == owner && m.buttons == labels).count().saturating_sub(1);
    advancing_button(labels, &state.hidden, attempts)
}

fn advancing_button(labels: &[String], hidden: &[usize], attempts: usize) -> Option<i32> {
    let choices: Vec<_> = labels.iter().enumerate().filter_map(|(i, label)| {
        let text = label.trim().trim_end_matches(['.', '!', '?']).to_ascii_lowercase();
        (!hidden.contains(&i) && !matches!(text.as_str(),
            "" | "cancel" | "exit" | "leave" | "no" | "never mind" | "do nothing" | "back"))
            .then_some(i)
    }).collect();
    choices.get(attempts.checked_rem(choices.len())?).and_then(|&i| i32::try_from(i).ok())
}

#[test]
fn door_answers_skip_hidden_and_cancel() {
    let labels = ["Cancel", "Hidden", "First", "Second"].map(String::from);
    assert_eq!(advancing_button(&labels, &[1], 0), Some(2));
    assert_eq!(advancing_button(&labels, &[1], 1), Some(3));
    assert_eq!(advancing_button(&labels, &[1,2,3], 0), None);
}

pub fn secret_door(g: &Game, door: u32) -> bool {
    if !g.is_oblivion() {
        return false;
    }
    let Some(r) = g.world.placed.get(FormId(door)) else {
        return false;
    };
    r.teleport.is_none() && animated_object(g, FormId(door))
        && g.data
            .edid_of
            .get(&r.base)
            .is_some_and(|name| secret_base(name))
}

// [observed: Oblivion.esm ACTI 16885, 2D700, 16E44, 54963 and
// DLCFrostcrag.esp ACTI 003EF8] Match the base across load orders.
fn secret_base(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("portcullis") || name.contains("drawbridge") || name.contains("gate")
        || name.contains("secretdoor")
        || name.contains("secretwall")
        || name.contains("towerentrancewallanim")
}

pub(crate) fn passage_open(group: &str) -> Option<bool> {
    // [observed: Oblivion.esm SCPT 51AD2, 51AD4, BE432; DLCFrostcrag SCPT 003F08]
    if group.eq_ignore_ascii_case("unequip") || group.eq_ignore_ascii_case("forward") || group.eq_ignore_ascii_case("open") {
        Some(true)
    } else if group.eq_ignore_ascii_case("backward") || group.eq_ignore_ascii_case("close") {
        Some(false)
    } else {
        None
    }
}

pub fn ladder_base(g: &Game, id: FormId, feet: [f32; 3]) -> Option<[f32; 3]> {
    if !g.is_oblivion() {
        return None;
    }
    let r = g.world.placed.get(id)?;
    r.teleport?;
    if r.cell != g.cell_of(FormId::PLAYER_REF)
        || !g.present(id)
        || !g
            .data
            .edid_of
            .get(&r.base)?
            .to_ascii_lowercase()
            .contains("ladder")
    {
        return None;
    }
    ladder_reach(feet, r.pos)
}

// [design] Use the near rung of a vertical load door, not its elevated pivot.
fn ladder_reach(feet: [f32; 3], at: [f32; 3]) -> Option<[f32; 3]> {
    (distance(feet, at) <= 144. && (-96.0..=512.).contains(&(at[2] - feet[2]))).then_some([
        at[0],
        at[1],
        feet[2] + 64.,
    ])
}

pub fn ladder_clear(
    phys: &mut nvf_play::phys::PhysState,
    id: FormId,
    eye: [f32; 3],
    at: [f32; 3],
) -> bool {
    use fnv_phys::world::{Filter, Owner};
    let delta = Vec3::from(at) - Vec3::from(eye);
    let mut filter = Filter {
        no_actors: true,
        ..Default::default()
    };
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    delta.length() < 1.
        || phys
            .ray(eye, delta.normalize().to_array(), delta.length(), filter)
            .is_none_or(|hit| matches!(hit.owner,Owner::Ref{form_id,..} if form_id==id.0))
}

/// Horizontal stand-off cap for tall Oblivion activators / Daedric shrines
/// whose stone pedestal blocks the player well outside `NEAR_TARGET` (`100u`).
const TALL_ACTI_MAX_HDIST: f32 = 260.0;
/// Vertical delta cap for tall Oblivion activators / Daedric shrines
/// (e.g. Clavicus Vile `00026B31` and Molag Bal `00026F92` sit `273-376u` above ground).
const TALL_ACTI_MAX_DZ: f32 = 450.0;
/// Vertical delta cap for tall exterior city gates (e.g. Chorrol `0000092F` `221.4u`,
/// Shivering Isles `SEManiaCityGateInner` `00012CA8` `528.9u`).
const CITY_GATE_MAX_DZ: f32 = 560.0;
/// Horizontal stand-off cap for tall exterior city gates.
const CITY_GATE_MAX_HDIST: f32 = 260.0;
/// Vertical delta cap for elevated load doors (e.g. castle/tower doors).
const LOAD_DOOR_MAX_DZ: f32 = 280.0;

fn same_space_or_world(
    g: &Game,
    target_cell: Option<FormId>,
    player_cell: Option<FormId>,
) -> bool {
    let (Some(tc), Some(pc)) = (target_cell, player_cell) else {
        return false;
    };
    if tc == pc {
        return true;
    }
    match (g.world.placed.world_of(tc), g.world.placed.world_of(pc)) {
        (Some(tw), Some(pw)) => tw == pw,
        _ => false,
    }
}

fn is_city_gate_edid(edid: &str) -> bool {
    let lower = edid.to_ascii_lowercase();
    lower.contains("citydoor") || lower.contains("citygate")
}

fn is_shrine_edid(edid: &str) -> bool {
    edid.to_ascii_lowercase().contains("shrine")
}

fn tall_activator_reach_ok(
    feet: [f32; 3],
    target_pos: [f32; 3],
    is_shrine: bool,
    ray_hit_self: bool,
) -> bool {
    let hdist = distance(feet, target_pos);
    let dz = (target_pos[2] - feet[2]).abs();
    hdist < TALL_ACTI_MAX_HDIST && dz < TALL_ACTI_MAX_DZ && (is_shrine || ray_hit_self)
}

fn door_reach_ok(
    feet: [f32; 3],
    door_pos: [f32; 3],
    radius: f32,
    is_city_gate: bool,
    is_load_door: bool,
) -> bool {
    let hdist = distance(feet, door_pos);
    let dz = (door_pos[2] - feet[2]).abs();
    if is_city_gate {
        hdist <= radius.max(CITY_GATE_MAX_HDIST) && dz < CITY_GATE_MAX_DZ
    } else if is_load_door {
        hdist <= radius.max(128.0) && dz < LOAD_DOOR_MAX_DZ
    } else {
        hdist <= radius && dz < 160.0
    }
}

fn ray_hits_target_ref(
    phys: &mut nvf_play::phys::PhysState,
    id: FormId,
    feet: [f32; 3],
    eye: [f32; 3],
    target_pos: [f32; 3],
) -> bool {
    use fnv_phys::world::{Filter, Owner};
    let mut filter = Filter {
        no_actors: true,
        ..Default::default()
    };
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    // Chest-high horizontal ray toward the statue pedestal collider.
    let dx = target_pos[0] - feet[0];
    let dy = target_pos[1] - feet[1];
    let hlen = dx.hypot(dy);
    if hlen > 1e-3 {
        if let Some(hit) = phys.ray(
            [feet[0], feet[1], feet[2] + 64.0],
            [dx / hlen, dy / hlen, 0.0],
            TALL_ACTI_MAX_HDIST,
            filter.clone(),
        ) {
            if matches!(hit.owner, Owner::Ref { form_id, .. } if form_id == id.0) {
                return true;
            }
        }
    }
    // Direct 3D ray from the player's eye toward the elevated target origin.
    let delta = Vec3::from(target_pos) - Vec3::from(eye);
    let len = delta.length();
    if len > 1.0 {
        if let Some(hit) = phys.ray(
            eye,
            (delta / len).to_array(),
            len.min(TALL_ACTI_MAX_HDIST + TALL_ACTI_MAX_DZ),
            filter,
        ) {
            if matches!(hit.owner, Owner::Ref { form_id, .. } if form_id == id.0) {
                return true;
            }
        }
    }
    false
}

/// Result of inspecting an Oblivion walk/aim target before releasing the `Game` borrow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReachProbe {
    /// Target is not a special tall activator, elevated door/gate, or ladder.
    NotApplicable,
    /// Player is already within valid activation/arrival range.
    Arrived,
    /// Ladder target requires a clear eye-to-rung ray check.
    Ladder { at: [f32; 3] },
    /// Non-shrine tall `ACTI` requires confirming the forward ray hits the target itself.
    TallActivatorRay { target_pos: [f32; 3] },
}

impl ReachProbe {
    pub fn reached(
        self,
        phys: &mut nvf_play::phys::PhysState,
        id: FormId,
        feet: [f32; 3],
        eye: [f32; 3],
    ) -> bool {
        match self {
            ReachProbe::NotApplicable => false,
            ReachProbe::Arrived => true,
            ReachProbe::Ladder { at } => ladder_clear(phys, id, eye, at),
            ReachProbe::TallActivatorRay { target_pos } => {
                ray_hits_target_ref(phys, id, feet, eye, target_pos)
            }
        }
    }
}

/// Checks Oblivion ladders, tall Daedric shrines / `ACTI` pedestals, and elevated
/// city gates / load doors without bypassing disabled or locked door checks.
pub fn target_reach_probe(g: &Game, id: FormId, feet: [f32; 3], radius: f32) -> ReachProbe {
    if !g.is_oblivion() || !g.present(id) {
        return ReachProbe::NotApplicable;
    }
    if let Some(at) = ladder_base(g, id, feet) {
        return ReachProbe::Ladder { at };
    }
    let Some(r) = g.world.placed.get(id) else {
        return ReachProbe::NotApplicable;
    };
    if !same_space_or_world(g, r.cell, g.cell_of(FormId::PLAYER_REF)) {
        return ReachProbe::NotApplicable;
    }
    let sig = g.world.forms.sig(r.base);
    let edid = g.data.edid_of.get(&r.base).map(String::as_str).unwrap_or("");
    match sig {
        Some([b'A', b'C', b'T', b'I']) => {
            if secret_door(g, id.0) {
                return ReachProbe::NotApplicable;
            }
            if tall_activator_reach_ok(feet, r.pos, is_shrine_edid(edid), false) {
                return ReachProbe::Arrived;
            }
            if distance(feet, r.pos) < TALL_ACTI_MAX_HDIST
                && (r.pos[2] - feet[2]).abs() < TALL_ACTI_MAX_DZ
            {
                ReachProbe::TallActivatorRay { target_pos: r.pos }
            } else {
                ReachProbe::NotApplicable
            }
        }
        Some([b'D', b'O', b'O', b'R']) => {
            let is_city_gate = is_city_gate_edid(edid);
            let is_load_door = r.teleport.is_some();
            if (is_city_gate || is_load_door)
                && door_reach_ok(feet, r.pos, radius, is_city_gate, is_load_door)
            {
                ReachProbe::Arrived
            } else {
                ReachProbe::NotApplicable
            }
        }
        _ => ReachProbe::NotApplicable,
    }
}

#[test]
fn rejected_door_streak_is_per_edge_and_idempotent() {
    let mut failed = DoorFailures::default();
    let mut refused = Vec::new();
    for id in [0x1ce2f, 0x1ce2f, 0x1e550, 0x1e550] {
        assert!(!failed.rejected(id, &mut refused));
    }
    assert!(failed.rejected(0x1e550, &mut refused));
    assert!(failed.rejected(0x1e550, &mut refused));
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].0, 0x1e550);
}

/// Action to take when a closed non-teleport door blocks a `PGRD` path segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridDoorAction {
    PickLockThenActivate,
    Activate,
}

/// Decides whether a closed non-teleport `PGRD` door needs lockpicking first.
pub fn grid_door_action(locked: bool) -> GridDoorAction {
    if locked {
        GridDoorAction::PickLockThenActivate
    } else {
        GridDoorAction::Activate
    }
}

/// Fallback selector for closed non-teleport doors along a blocked `PGRD` segment
/// when a single chest-high ray slips between vertical bars (such as
/// `SkingradPCCellDoorRef` `0x000937E7`, `PrisonCellDoor.NIF`) or misses an offset
/// hinge pivot.
pub fn grid_door_ahead_candidate(
    feet: [f32; 3],
    dir: [f32; 2],
    doors: impl IntoIterator<Item = (u32, [f32; 3])>,
) -> Option<u32> {
    let norm = dir[0].hypot(dir[1]);
    let (fx, fy) = if norm > 1e-4 {
        (dir[0] / norm, dir[1] / norm)
    } else {
        (0.0, 1.0)
    };
    doors
        .into_iter()
        .filter_map(|(id, pos)| {
            let dx = pos[0] - feet[0];
            let dy = pos[1] - feet[1];
            let dz = (pos[2] - feet[2]).abs();
            let hdist = dx.hypot(dy);
            if hdist > 140.0 || dz > 128.0 {
                return None;
            }
            let dot = if hdist > 1e-4 {
                (dx * fx + dy * fy) / hdist
            } else {
                1.0
            };
            (dot > 0.15 || hdist <= 72.0).then_some((hdist, id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id)
}

/// Nav records describe one side. The simulation also resolves an XTEL
/// partner's lock, including changes made since the route was planned.
pub fn paired_lock(game: &Game<'_>, door: u32) -> Option<String> {
    let door = FormId(door);
    if !game.is_oblivion() || !game.world.locked_against(FormId::PLAYER_REF, door) {
        return None;
    }
    let source = game.world.lock_source(door);
    let lock = game.world.lock_of(door)?;
    Some(format!(
        "locked, level {}, source {source}, key {:?}",
        lock.level, lock.key
    ))
}

#[cfg(test)]
pub(crate) fn installed_portals(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    forms: &fnv_sim::FormStore,
    refs: &fnv_sim::RefTable,
) {
    let weapon = crate::oblivion_combat::decode_tes4_weapon(lo, FormId(0x2521f)).unwrap();
    assert_eq!(
        weapon.5,
        fnv_combat::oblivion::OblivionWeaponMaterial::Silver
    );
    let ix = fnv_world::WorldIndex::build(lo, schema);
    let mut nav = fnv_nav::NavGraph::default();
    let mut grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, &ix, &mut nav);
    let mut params = fnv_nav::PathParams {
        opens_doors: true,
        open_locked: true,
        ..Default::default()
    };
    assert!(link_niben_bay(&mut grid, &nav));
    // Force both endpoints beyond the native 1024-unit snap at the eastern
    // edge of the installed Tamriel grid. The same real node joins both legs.
    let edge = grid
        .enabled_points()
        .filter(|p| p.space == Space::World(60))
        .max_by(|a, b| a.pos[0].total_cmp(&b.pos[0]))
        .unwrap();
    let mut rural = edge;
    rural.pos[0] += 2048.;
    let mut finish = rural;
    finish.pos[0] += 512.;
    let walk = route(&grid, rural, finish, &params, &nav).unwrap();
    assert_eq!(walk.start_snap, 2048.);
    assert_eq!(walk.goal_snap, 2560.);
    assert_eq!(walk.legs[0].points.first(), Some(&rural.pos));
    assert!(walk.legs[0].points.contains(&edge.pos));
    assert_eq!(walk.legs[0].points.last(), Some(&finish.pos));
    let sim = fnv_sim::World::new(forms, refs, Default::default());
    exclude_disabled(&grid, &nav, &sim, &[], &mut params);
    assert!(params.refused_doors.contains(&0x8d310));
    assert!(!params.refused_doors.contains(&0x133bd));
    let at = |space, id| Place {
        space,
        pos: refs.get(FormId(id)).unwrap().pos,
    };
    // [observed: MQ01 pilot stop at the crumble wall; Oblivion.esm CGAssassin03Ref]
    let prison = Space::Interior(0x1fbb9);
    let wall = Place {
        space: prison,
        pos: [4., 3780., -711.],
    };
    let assassin = at(prison, 0x178c3);
    assert!(distance(wall.pos, assassin.pos) > 2500.);
    // The five holding-room points connect only through an XTEL to a
    // separate ledge. The player must intercept the ambush on the floor.
    let local = fnv_nav::PathParams {
        doors: false,
        ..params.clone()
    };
    assert!(grid.route(wall, assassin, &local, &nav).is_err());
    let marker = at(prison, 0x178c1);
    let hunt = route(&grid, wall, marker, &local, &nav).expect("intercept at CGAmbushAMarker3");
    assert_eq!(hunt.legs.len(), 1);
    assert_eq!(hunt.end(), Some(marker.pos));
    let markers = nvf_play::pipboy::data::read::markers(lo, schema, refs);
    let pose = |name: &str| {
        let m = markers
            .iter()
            .find(|m| m.name == name)
            .expect("Tamriel marker");
        Place {
            space: Space::World(m.world),
            pos: m.pos,
        }
    };
    let wey = pose("Weynon Priory");
    let mut gate = pose("Leyawiin - West Gate");
    assert_eq!(gate.space, Space::World(115483));
    // The Tamriel city approach uses the child world's map coordinates.
    gate.space = wey.space;
    assert!(long_leg(true, wey, gate, 60));
    let (left, id) =
        nearest_marker(&markers, &DataState::default(), refs, 60, wey, gate, &[]).unwrap();
    assert_eq!(left, 0.);
    assert_eq!(markers.iter().find(|m| m.form == id).unwrap().flags & 3, 3);
    let priory = markers.iter().find(|m| m.name == "Weynon Priory").unwrap();
    let mut state = World::new();
    DataState::restore_discovered(&mut state, [priory.form].into_iter().collect());
    assert_eq!(nearest_marker(&markers, state.resource::<DataState>(), refs, 60, gate, wey, &[])
        .map(|(_, id)| id), Some(priory.form));
    let start = at(Space::World(60), 0x7a67);
    for goal in [
        at(Space::World(74469), 0x1302b),
        at(Space::Interior(77653), 0x1307c),
    ] {
        let path = route(&grid, start, goal, &params, &nav).unwrap();
        let doors: Vec<_> = path
            .legs
            .iter()
            .filter_map(|l| l.door.map(|d| d.door))
            .collect();
        eprintln!(
            "installed route {:?}: {} expanded, {doors:x?}",
            goal.space, path.expanded
        );
        assert!(doors.contains(&0x133bd));
        assert_eq!(path.legs.last().unwrap().space, goal.space);
    }
    // A rejected palace door must not reappear during the forced-lock pass.
    let palace = at(Space::World(74469), 0x1302b);
    let inside = at(Space::Interior(77653), 0x1307c);
    params.refused_doors.push(0x1302b);
    let alternate = route(&grid, palace, inside, &params, &nav).unwrap();
    assert!(alternate
        .legs
        .iter()
        .all(|l| l.door.is_none_or(|d| d.door != 0x1302b)));
    params.refused_doors.push(0x133bd);
    assert!(matches!(
        route(
            &grid,
            start,
            at(Space::World(74469), 0x1302b),
            &params,
            &nav
        ),
        Err(fnv_nav::PathError::Unreachable { expanded: 0 })
    ));
    // Verify SETheFringe (73595) routes through unlocked/forced gates into
    // SEWorld (40728) and SENSPalace (74469), SENSBliss <-> SENSCrucible
    // connects (0x12CA8 at 513.8u), and Tamriel reaches MS12 PalePass03.
    let mut se_params = fnv_nav::PathParams {
        opens_doors: true,
        open_locked: true,
        ..Default::default()
    };
    exclude_disabled(&grid, &nav, &sim, &[], &mut se_params);
    let fringe_arrival = at(Space::World(73595), 0x78c6c);
    assert!(
        grid.portals(&se_params, &nav).any(|(_, _, d)| d == 0x12ca8),
        "SENSBliss<->SENSCrucible 513.8u door 0x12CA8 must connect via 1024u fallback"
    );
    assert!(
        grid.portals(&se_params, &nav).any(|(_, _, d)| d == 0x120b2),
        "SETheFringe->SEPasswallNanettesHouse 696.5u door 0x120B2 must connect via 1024u fallback"
    );
    // [observed: Oblivion.esm QSTA targets and Pale Pass Frozen Barrel REFR]
    let placed = |id| {
        let cell = refs.get(FormId(id)).unwrap().cell.unwrap();
        at(refs.world_of(cell).map_or(Space::Interior(cell.0), |w| Space::World(w.0)), id)
    };
    // Haskill starts in SEWaitingRoom, not the quest destination.
    assert!(route(&grid, fringe_arrival, placed(0x133d4), &se_params, &nav).is_err());
    for (label, from, goal) in [
        ("SE02", fringe_arrival, placed(0x13175)),
        ("SE03", fringe_arrival, placed(0x11eb3)),
        ("MS08", wey, placed(0x907a5)),
        ("SQ07", wey, placed(0x18d25c)),
        ("MS49", wey, placed(0x277e4)),
        ("A Ring of Keys", wey, placed(0x74a8c)),
        ("SETheFringe->SEWorld", fringe_arrival, at(Space::World(40728), 0x13176)),
        ("SETheFringe->SENSPalace", fringe_arrival, at(Space::World(74469), 0x1302b)),
        ("SENSBliss->SENSCrucible", at(Space::World(73597), 0x12ca8), at(Space::World(73598), 0x12ca7)),
        ("Tamriel->PalePass03", wey, at(Space::Interior(0x3887d), 0x3a927)),
    ] {
        let p = route(&grid, from, goal, &se_params, &nav)
            .unwrap_or_else(|err| panic!("{label} route failed: {err:?}"));
        assert!(p.expanded < 5000);
        for pair in p.legs.windows(2) {
            let d = pair[0].door.unwrap();
            assert!(grid.portals(&se_params, &nav).any(|(src, dst, id)|
                src.space == pair[0].space && dst == pair[1].space && id == d.door));
        }
        assert_eq!(p.legs.last().unwrap().space, goal.space, "{label} wrong goal space");
    }
}

#[cfg(test)]
pub(crate) fn installed_routes(
    data: &fnv_game::data::GameData,
    forms: &fnv_sim::FormStore,
    refs: &fnv_sim::RefTable,
) {
    let mut g = Game::new(
        data,
        fnv_sim::World::new(forms, refs, Default::default()),
        Default::default(),
    );
    assert_eq!(g.data.edids.get("tamriel"), Some(&FormId(60)));
    for door in [0x54965, 0x16e46, 0x9382d, 0x4cb19] {
        assert!(secret_door(&g, door), "{door:x}");
    }
    assert!(secret_switch(&g, FormId(0x67577), 0x67575));
    assert!(secret_door(&g, 0x28c55));
    assert!(secret_door(&g, 0x28c58));
    assert!(!secret_door(&g, 0x092f));
    let lever = FormId(0x277e4);
    let script = g.ref_script(lever).unwrap();
    let unit = data.unit(data.scripts[&script]);
    for door in [0x28c55, 0x28c58] {
        assert!(unit.unit.refs.iter().any(|slot|
            matches!(slot, fnv_script::unit::RefSlot::Form(f) if *f == door)));
    }
    // [observed: Oblivion.esm DarkSancWellScript 0004BCFD] Missing key
    // gives a notice, not a selectable password.
    {
        let mut well_game = Game::new(data, fnv_sim::World::new(forms, refs, Default::default()), Default::default());
        well_game.cfg.modal_message_boxes = true;
        well_game.cfg.answer_ok_boxes = false;
        let well = FormId(0x1e550);
        let cell = refs.get(well).unwrap().cell.unwrap();
        well_game.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
        well_game.set_loaded([cell].into_iter().collect());
        well_game.activate(FormId::PLAYER_REF, well, fnv_game::game::ActMode::Hand).unwrap();
        let notice = well_game.front_box_state().expect("well key notice");
        assert_eq!(notice.buttons, 1);
        assert_eq!(door_answer(&well_game, notice, &[]), None);
    }
    let ladder = FormId(0x2e550);
    let placed = refs.get(ladder).unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = placed.cell;
    g.set_loaded([placed.cell.unwrap()].into_iter().collect());
    assert!(ladder_base(&g, ladder, placed.pos).is_some());

    // Chorrol Town Gate 0000092F: elevated 221.4u above its XTEL landing ground.
    let chorrol_gate = FormId(0x0000_092F);
    let gate_ref = refs.get(chorrol_gate).expect("Chorrol gate 0000092F");
    let gate_partner = refs
        .get(gate_ref.teleport.expect("0000092F XTEL").door)
        .expect("Chorrol gate partner 00002D89");
    let ground_z = gate_partner.teleport.expect("partner XTEL").pos[2];
    assert!(
        gate_ref.pos[2] - ground_z > 200.0,
        "expected elevated Chorrol gate, got dz={}",
        gate_ref.pos[2] - ground_z
    );
    g.world.get(FormId::PLAYER_REF).unwrap().cell = gate_ref.cell;
    g.set_loaded([gate_ref.cell.unwrap()].into_iter().collect());
    let at_gate_ground = [gate_ref.pos[0], gate_ref.pos[1] - 120.0, ground_z];
    assert_eq!(
        target_reach_probe(&g, chorrol_gate, at_gate_ground, 100.0),
        ReachProbe::Arrived
    );
    let far_from_gate = [gate_ref.pos[0], gate_ref.pos[1] - 500.0, ground_z];
    assert_eq!(
        target_reach_probe(&g, chorrol_gate, far_from_gate, 100.0),
        ReachProbe::NotApplicable
    );

    // Daedric Shrines: Clavicus Vile (00026B31) and Molag Bal (00026F92) elevated statues.
    for shrine_id in [0x0002_6B31, 0x0002_6F92] {
        let shrine = FormId(shrine_id);
        let sref = refs.get(shrine).expect("Daedric shrine ref");
        g.world.get(FormId::PLAYER_REF).unwrap().cell = sref.cell;
        g.set_loaded([sref.cell.unwrap()].into_iter().collect());
        let below_plinth = [sref.pos[0] + 200.0, sref.pos[1], sref.pos[2] - 350.0];
        assert_eq!(
            target_reach_probe(&g, shrine, below_plinth, 100.0),
            ReachProbe::Arrived,
            "shrine {shrine_id:08X} should arrive at dz=350u, hdist=200u"
        );
        let too_far = [sref.pos[0] + 400.0, sref.pos[1], sref.pos[2] - 350.0];
        assert_eq!(
            target_reach_probe(&g, shrine, too_far, 100.0),
            ReachProbe::NotApplicable
        );
    }

    // MS13 paired Cheydinhal Castle tower doors: 00031D2A <-> 0001FBD5.
    let tower_a = FormId(0x0003_1D2A);
    let tower_b = FormId(0x0001_FBD5);
    let ref_a = refs.get(tower_a).expect("MS13 door 00031D2A");
    let ref_b = refs.get(tower_b).expect("MS13 door 0001FBD5");
    assert_eq!(ref_a.teleport.unwrap().door, tower_b);
    assert_eq!(ref_b.teleport.unwrap().door, tower_a);
    assert!(ref_a.lock.is_none());
    assert!(ref_b.lock.is_some());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = ref_a.cell;
    g.set_loaded([ref_a.cell.unwrap()].into_iter().collect());
    assert_eq!(g.world.lock_source(tower_a), tower_b);
    assert!(paired_lock(&g, tower_a.0).is_some());
    let lock = g.world.lock_of(tower_a).unwrap();
    assert_eq!(lock.key, Some(FormId(0x0000_34EC)));
    assert_eq!(
        target_reach_probe(&g, tower_a, ref_a.pos, 100.0),
        ReachProbe::Arrived
    );
    fnv_game::lockpick::opened(
        &mut g,
        tower_a,
        fnv_game::lockpick::Level::of(lock.level),
        true,
    );
    assert!(paired_lock(&g, tower_a.0).is_none());
    for switch in [0x83434, 0x56130] {
        assert!(secret_switch(&g, FormId(switch), 0x54965));
        assert!(!secret_switch(&g, FormId(switch), 0x1e550));
    }
    let secret = FormId(0x54965);
    let secret_cell = refs.get(secret).unwrap().cell.unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(secret_cell);
    g.set_loaded([secret_cell].into_iter().collect());
    g.activate(
        FormId::PLAYER_REF,
        FormId(0x83434),
        fnv_game::game::ActMode::Hand,
    )
    .unwrap();
    assert!(
        g.world.peek(secret).is_some_and(|s| s.open) || g.anims.asked(secret).is_some(),
        "Strange Candle did not activate its secret door"
    );
    let door = FormId(0x2c3dd);
    let inside = FormId(0x2c246);
    let outer = refs.get(door).unwrap();
    assert!(outer.lock.is_none());
    assert_eq!(outer.teleport.unwrap().door, inside);
    g.world.get(FormId::PLAYER_REF).unwrap().cell = outer.cell;
    g.set_loaded([outer.cell.unwrap()].into_iter().collect());
    assert_eq!(g.world.lock_source(door), inside);
    assert_eq!(refs.get(inside).unwrap().teleport.unwrap().door, door);
    assert!(paired_lock(&g, door.0).is_some());
    let lock = g.world.lock_of(door).unwrap();
    assert_eq!((lock.level, lock.key), (40, Some(FormId(0x1d155))));
    use fnv_sim::world::Outcome;
    assert!(matches!(
        g.default_activation_by_hand(door)
            .unwrap()
            .unwrap()
            .activation
            .outcome,
        Outcome::Locked { level: 40 }
    ));
    fnv_game::lockpick::opened(
        &mut g,
        door,
        fnv_game::lockpick::Level::of(lock.level),
        true,
    );
    assert!(paired_lock(&g, door.0).is_none());
    assert!(!g.world.lock_of(inside).unwrap().locked);
    let result = g.default_activation_by_hand(door).unwrap().unwrap();
    assert!(
        matches!(result.activation.outcome,Outcome::Teleported{to_door,cell:Some(FormId(0x2c16e)),..} if to_door==inside)
    );
    let mut g = Game::new(
        data,
        fnv_sim::World::new(forms, refs, Default::default()),
        Default::default(),
    );
    assert!(!crate::oblivion_combat::equip_silver(&mut g.world, false));
    assert!(crate::oblivion_combat::equip_silver(&mut g.world, true));
    crate::oblivion_combat::pilot_melee_reach(&mut g.world, true);
    assert!(g
        .world
        .equipment(FormId::PLAYER_REF)
        .unwrap()
        .contains(&FormId(0x2521f)));
    let rat = FormId(0x37e41);
    let wall = FormId(0x3e31c);
    let q = fnv_game::oblivion_chargen::QUEST_CHARACTERGEN;
    let cell = refs.get(wall).unwrap().cell.unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.start_chargen_quest(q);
    g.start_quest(fnv_game::oblivion_chargen::QUEST_MQ01);
    use crate::ai::*;
    let mut state = OblivionAiSystemState {
        player_cell_id: cell.0,
        player_pos: refs.get(wall).unwrap().pos,
        ..Default::default()
    };
    g.cfg.frame_seconds = 0.1;
    let baurus = FormId(0x32a17);
    g.world.get(FormId::PLAYER_REF).unwrap().pos = refs.get(baurus).unwrap().pos;
    assert!(g.set_stage(q, 22));
    sync_prison_packages(&mut g, &mut state);
    assert!(g.set_stage(q, 23));
    // Baurus starts beyond ordinary threat range from CGAssassin03Ref.
    let feet = g.world.get(FormId::PLAYER_REF).unwrap().pos;
    let others = [FormId(0x14a30), FormId(0x14a2c), FormId(0x178c4)];
    let (last, _, at) = escort_threat(&g, feet, &others).expect("escort ambush");
    assert_eq!(last, FormId(0x178c3));
    assert!(distance(at, feet) > 2500.);
    let marker = refs.get(FormId(0x178c1)).unwrap().pos;
    assert_eq!(pursuit_goal(&g, last, at), marker);
    assert_eq!(pursuit_goal(&g, last, marker), marker);
    assert_eq!(
        pursuit_goal(&g, last, [0., 3200., -832.]),
        [0., 3200., -832.]
    );
    let mut failed = others.repeat(3);
    failed.push(last);
    assert_eq!(
        escort_threat(&g, [4., 3780., -711.], &failed).unwrap().0,
        last
    );
    failed.extend([last, last]);
    assert!(escort_threat(&g, feet, &failed).is_none());
    for _ in 0..4 {
        let feet = g.world.get(FormId::PLAYER_REF).unwrap().pos;
        let (who, _, _) = escort_threat(&g, feet, &[]).expect("living ambush attacker");
        let hit = g.hit(
            who,
            10000.,
            fnv_game::combat::HitInfo {
                attacker: Some(FormId::PLAYER_REF),
                ..Default::default()
            },
        );
        assert!(hit.died, "{who} survived {hit:?}");
        g.tick();
    }
    // OnDeath follows the dying animation, not the lethal hit.
    for _ in 0..100 {
        if g.quest_state(q).stage() >= 26 {
            break;
        }
        g.tick();
    }
    assert_eq!(g.quest_state(q).stage(), 26);
    sync_prison_packages(&mut g, &mut state);
    assert_eq!(g.extra[&baurus].current_package, Some(FormId(0x4ea4c)));
    let approach = FormId(0x4ea4c);
    let emperor = FormId(0x32a18);
    let def = g.package_def(&approach).unwrap();
    assert_eq!(g.package_target(baurus, def), Some(emperor));
    let mut blade = OblivionNpcAiState {
        form_id: baurus,
        cell_id: cell.0,
        pos: refs.get(baurus).unwrap().pos,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut blade,
        Some(approach),
        map_package_type(def.ty),
        Some(emperor),
        Some(cell.0),
        Some(refs.get(emperor).unwrap().pos),
        None,
    );
    state.npcs.insert(baurus, blade);
    for _ in 0..300 {
        step_oblivion_ai_state(&mut state, 0.1);
        let out = consume_pending_ai_outputs(&mut state);
        assert!(!out.package_activations.contains(&(baurus, emperor)));
        if out.completed_packages.contains(&(baurus, approach)) {
            g.world.get(baurus).unwrap().pos = state.npcs[&baurus].pos;
            finish_tes4_package(&mut g, baurus, approach);
            break;
        }
    }
    assert_eq!(g.quest_state(q).stage(), 27);
    assert!(g
        .speech
        .iter()
        .any(|line| line.speaker == baurus && line.info == FormId(0x5144a)));
    for _ in 0..900 {
        g.tick();
        if g.quest_state(q).stage() >= 29 {
            break;
        }
    }
    assert_eq!(g.quest_state(q).stage(), 29);
    assert!(!g
        .quest_state(fnv_game::oblivion_chargen::QUEST_MQ01)
        .stages_done
        .contains(&24));
    sync_prison_packages(&mut g, &mut state);
    let package = g.extra[&rat].current_package.unwrap();
    assert_eq!(package, FormId(0x7303d));
    let def = g.package_def(&package).unwrap();
    assert_eq!(g.package_target(rat, def), Some(wall));
    let mut npc = OblivionNpcAiState {
        form_id: rat,
        cell_id: cell.0,
        pos: refs.get(rat).unwrap().pos,
        provoked: true,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(package),
        map_package_type(def.ty),
        Some(wall),
        Some(cell.0),
        Some(state.player_pos),
        None,
    );
    state.npcs.insert(rat, npc);
    g.activate(FormId::PLAYER_REF, wall, fnv_game::game::ActMode::Hand)
        .unwrap();
    assert!(!g.activation_refused(wall));
    assert!(g.anims.asked(wall).is_none());
    for _ in 0..300 {
        step_oblivion_ai_state(&mut state, 0.1);
        let out = consume_pending_ai_outputs(&mut state);
        if out.package_activations.contains(&(rat, wall)) {
            activate_package(&mut g, rat, wall).unwrap();
            break;
        }
    }
    assert!(g.activation_refused(wall));
    let mq01 = g.quest_state(fnv_game::oblivion_chargen::QUEST_MQ01);
    assert!(mq01.stages_done.contains(&24), "{mq01:?}");
    assert_eq!(g.anims.asked(wall), Some((18, "Unequip")));
    assert!(g
        .anims
        .requests
        .iter()
        .any(|r| r.on == wall && r.name.as_deref() == Some("Unequip")));
    check_crumble_collision(&g);
}

// [observed: Oblivion.esm ImperialDungeon01 PGRD points 268..280,
// CGAssassinsAmbushA1..4 PLDT and CGMythicDawnAmbushA3Script]
// The staging room and its exit ledge are disconnected from the floor.
// Intercept an incoming assassin at the authored destination until he
// reaches the floor. Only the walking goal changes, never the strike target.
pub fn pursuit_goal(game: &Game, actor: FormId, pos: [f32; 3]) -> [f32; 3] {
    let marker = match actor.0 {
        0x14a30 => 0x14a32,
        0x14a2c => 0x14a31,
        0x178c3 => 0x178c1,
        0x178c4 => 0x178c2,
        _ => return pos,
    };
    if !game.is_oblivion()
        || game.cell_of(actor) != Some(FormId(0x1fbb9))
        || !game
            .quests
            .get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
            .is_some_and(|q| q.running && (23..26).contains(&q.stage()))
    {
        return pos;
    }
    let Some(dest) = game.world.placed.get(FormId(marker)) else {
        return pos;
    };
    // [design] The ledge is 192 units above the floor. Track the actual
    // actor once he drops down or moves out of the staging corridor.
    if pos[0] < -300. && (pos[1] - dest.pos[1]).abs() < 600. && pos[2] > dest.pos[2] + 96. {
        dest.pos
    } else {
        pos
    }
}

/// The ambush scripts start combat against the escort. These attackers
/// need not appear in the player's own awareness table. Offer them to the
/// existing pilot defense loop; actual hits/deaths still drive the quest.
pub fn escort_threat(
    game: &Game<'_>,
    feet: [f32; 3],
    excluded: &[FormId],
) -> Option<(FormId, Option<FormId>, [f32; 3])> {
    if !game.is_oblivion()
        || !game
            .quests
            .get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
            .is_some_and(|q| q.running && (23..26).contains(&q.stage()))
    {
        return None;
    }
    let cell = game.world.peek(FormId::PLAYER_REF)?.cell?;
    if cell != FormId(0x1fbb9) {
        return None;
    }
    [0x14a30, 0x14a2c, 0x178c3, 0x178c4]
        .into_iter()
        .map(FormId)
        .filter_map(|id| {
            // [design] A failed approach used to blacklist a required kill
            // permanently. Give each ambusher two fresh approaches after the
            // others, even if the escort is still its only combat target.
            let attempts = excluded.iter().filter(|&&r| r == id).count();
            if attempts >= 3 || !game.present(id) || game.is_dead(id) || game.is_immune(id) {
                return None;
            }
            let (at, pos) = resolve_actor_pos(
                game.world.peek(id).map(|s| (s.cell, s.pos)),
                game.world.placed.get(id).map(|r| (r.cell, r.pos)),
                game.teleported.contains(&id),
            )?;
            let distance = (pos[0] - feet[0]).hypot(pos[1] - feet[1]);
            // [design] The four scripted ambushers attack the escort, not
            // necessarily the player. Prefer nearby enemies but keep pursuing
            // the last one across the prison room, never into another cell.
            (at == Some(cell)).then_some(((attempts, distance), (id, at, pos)))
        })
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, threat)| threat)
}

/// [design] Credit net ground gained per exterior leg and persist collision
/// retry budgets per obstacle ref across a walk step so moving laterally along
/// a wide wall/cliff never resets `1 of 3` indefinitely (e.g. MS12 `0007BE46`).
#[derive(Default)]
pub struct ExteriorProgress {
    origin: Option<(u32, [f32; 3])>,
    best: f32,
    previous: f32,
    obstacle_hits: Vec<(u32, u8)>,
    best_goal_dist: Option<f32>,
    total_replans: u8,
}
impl ExteriorProgress {
    pub fn limit(&mut self, base: f64, place: &nvf_play::Location, feet: [f32; 3]) -> f64 {
        if !nvf_assets::data::oblivion_game() {
            return base;
        }
        self.update(base, place.interior.is_none().then_some(place.world), feet)
    }

    /// Only allow resetting the walk's stuck counter on Oblivion after genuine
    /// net progress toward `goal`, never from lateral shuffling around the same
    /// obstacle.
    pub fn may_reset_stuck(&mut self, feet: [f32; 3], goal: [f32; 3], unstuck_units: f32) -> bool {
        if !nvf_assets::data::oblivion_game() {
            return true;
        }
        self.may_reset_stuck_inner(feet, goal, unstuck_units)
    }

    fn may_reset_stuck_inner(&mut self, feet: [f32; 3], goal: [f32; 3], unstuck_units: f32) -> bool {
        let cur_dist = distance(feet, goal);
        if !cur_dist.is_finite() {
            return false;
        }
        let Some(best) = self.best_goal_dist else {
            self.best_goal_dist = Some(cur_dist);
            return false;
        };
        if cur_dist + unstuck_units < best {
            self.best_goal_dist = Some(cur_dist);
            true
        } else {
            false
        }
    }

    /// Records a collision replan against an optional blocker ref, returning the
    /// persistent retry count so repeated hits on the same obstacle escalate
    /// cleanly instead of resetting to `1 of 3`.
    pub fn note_replan(
        &mut self,
        blocker: Option<u32>,
        feet: [f32; 3],
        goal: [f32; 3],
        current_replans: u8,
    ) -> u8 {
        let cur_dist = distance(feet, goal);
        if cur_dist.is_finite() {
            self.best_goal_dist = Some(self.best_goal_dist.map_or(cur_dist, |b| b.min(cur_dist)));
        }
        self.total_replans = self.total_replans.saturating_add(1);
        let obs_hits = if let Some(id) = blocker {
            if let Some((_, count)) = self.obstacle_hits.iter_mut().find(|(r, _)| *r == id) {
                *count = count.saturating_add(1);
                *count
            } else {
                self.obstacle_hits.push((id, 1));
                1
            }
        } else {
            0
        };
        let mut next = current_replans.saturating_add(1).max(obs_hits);
        if self.total_replans >= 9 {
            next = next.max(4);
        }
        next
    }

    fn update(&mut self, base: f64, world: Option<u32>, feet: [f32; 3]) -> f64 {
        if self.origin.map(|(id, _)| id) != world {
            self.previous += self.best;
            self.best = 0.;
            self.origin = world.map(|id| (id, feet));
        }
        if let Some((_, from)) = self.origin {
            let distance = (feet[0] - from[0]).hypot(feet[1] - from[1]);
            if distance.is_finite() {
                self.best = self.best.max(distance);
            }
        }
        // [design] Allow a conservative 80 game units/s beyond three
        // exterior cells of progress, capped at one simulated hour.
        base + f64::from((self.previous + self.best - 12288.).max(0.) / 80.).min(3600.)
    }
}
/// [design] Oblivion melee flank steering around a friendly actor blocking the
/// direct line to a hostile target. Instead of toggling left/right every second
/// (which yields zero net displacement behind allies during `MQ04` Weynon Priory),
/// commit to the open lateral side derived from the 2D cross product of
/// `(target - eye)` and `(blocker - eye)`, push forward to circle around the
/// ally, and flip sides only after staying blocked for a full flank cycle.
pub fn avoid_blocker(
    eye: [f32; 3],
    target: [f32; 3],
    blocker: [f32; 3],
    stuck_secs: f64,
    prev_side: Option<f32>,
    is_melee: bool,
) -> (f32, f32, f32) {
    const FLIP_AFTER_SECS: f64 = 2.5;
    let dx = target[0] - eye[0];
    let dy = target[1] - eye[1];
    let bx = blocker[0] - eye[0];
    let by = blocker[1] - eye[1];
    // Positive cross => blocker lies to the left of player->target line (in XY where
    // +heading turns clockwise: forward = (sin h, cos h), right = (cos h, -sin h)).
    // So blocker on left => strafe right (+1.0); blocker on right => strafe left (-1.0).
    let cross = dx * by - dy * bx;
    let preferred = if cross.abs() > 1e-2 {
        if cross > 0.0 { 1.0 } else { -1.0 }
    } else {
        1.0
    };
    let cycle = (stuck_secs.max(0.0) / FLIP_AFTER_SECS).floor() as i64;
    let base_side = prev_side.filter(|s| s.abs() > 0.5).unwrap_or(preferred);
    let side = if cycle % 2 == 0 { base_side } else { -base_side };
    let forward = if is_melee { 0.85 } else { 0.0 };
    (side, forward, base_side)
}

#[test]
fn ally_blocker_flanks_without_oscillating_and_advances_in_melee() {
    let eye = [0.0, 0.0, 112.0];
    let target = [0.0, 300.0, 112.0];
    // Blocker offset slightly left (-X) -> choose right flank (+1.0) and push forward.
    let (s0, f0, base) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 0.0, None, true);
    assert_eq!(s0, 1.0);
    assert_eq!(base, 1.0);
    assert!(f0 > 0.5);
    // Remains committed through 1.0s and 2.0s instead of oscillating back left!
    let (s1, _, _) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 1.1, Some(base), true);
    let (s2, _, _) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 2.2, Some(base), true);
    assert_eq!(s1, 1.0);
    assert_eq!(s2, 1.0);
    // After a full 2.5s flank cycle still blocked, flips cleanly to break corner traps.
    let (s3, _, _) = avoid_blocker(eye, target, [-25.0, 120.0, 112.0], 2.6, Some(base), true);
    assert_eq!(s3, -1.0);
    // Blocker on right (+X) -> choose left flank (-1.0).
    let (sr, _, _) = avoid_blocker(eye, target, [30.0, 120.0, 112.0], 0.0, None, true);
    assert_eq!(sr, -1.0);
    // Ranged keeps forward 0.0.
    let (_, fr, _) = avoid_blocker(eye, target, [-10.0, 120.0, 112.0], 0.0, None, false);
    assert_eq!(fr, 0.0);
}

#[test]
fn skingrad_jail_door_detected_and_unlocked_along_pgrd() {
    // Exact Oblivion.esm coordinates from `SkingradCastleDungeon` (`ShumgroYarugRef`
    // failure in `HouseSkingrad` / `HouseSkingradQuest`): player at `(1185, -310, -287)`
    // walking west toward `PGRD[12]` `(1060, -310, -288)` through locked bar door
    // `SkingradPCCellDoorRef` (`0x000937E7`) pivoted at `(1154, -362, -212)`.
    let feet = [1185.0, -310.0, -287.0];
    let dir = [-1.0, 0.0];
    let doors = [
        (0x0009_37E7, [1154.0, -362.0, -212.0]),
        (0x0002_0095, [893.0, -10.0, -209.0]),
    ];
    assert_eq!(grid_door_ahead_candidate(feet, dir, doors), Some(0x0009_37E7));
    assert_eq!(grid_door_action(true), GridDoorAction::PickLockThenActivate);
    assert_eq!(grid_door_action(false), GridDoorAction::Activate);
    // Out-of-range door is ignored.
    assert_eq!(
        grid_door_ahead_candidate(feet, dir, [(0x0002_0095, [893.0, -10.0, -209.0])]),
        None
    );
    // Far-behind door (>72u away) is ignored.
    assert_eq!(
        grid_door_ahead_candidate(feet, dir, [(0x0000_0001, [1290.0, -310.0, -287.0])]),
        None
    );
}

#[test]
fn pilot_auto_confirm_leaves_real_player_chargen_open() {
    use fnv_game::oblivion_chargen::OblivionMenuKind;
    use nvf_play::chargen::{ChargenMenus, OblivionChargenMenu, OpenMenu};
    let mut app = App::new();
    let mut menus = ChargenMenus::default();
    let card = OblivionChargenMenu {
        player_name: String::new(),
        female: false,
        kind: OblivionMenuKind::RaceMenu,
        races: Vec::new(),
        classes: Vec::new(),
        birthsigns: Vec::new(),
        selected_race: 0,
        selected_class: 0,
        selected_birthsign: 0,
        race_tab: 0,
        editing_name: false,
        hair_idx: 0,
        hair_color_idx: 0,
        eye_idx: 0,
        face_sliders: [0.0; 6],
        hair_options: Vec::new(),
        eye_options: Vec::new(),
        sewer_choice_idx: 0,
        draft: None,
        custom_class: None,
        last_error: None,
    };
    menus.open = Some(OpenMenu::Oblivion(card));
    app.insert_resource(menus);
    app.add_systems(
        Update,
        auto_confirm_chargen_for_pilot.run_if(resource_exists::<PilotActive>),
    );
    // Without PilotActive, real player's chargen stays paused (world_unheld == false).
    #[derive(Resource, Default)]
    struct Seen(Option<bool>);
    app.init_resource::<Seen>();
    app.add_systems(
        Update,
        |menus: Option<Res<ChargenMenus>>, mut seen: ResMut<Seen>| {
            seen.0 = Some(crate::world_unheld(menus));
        },
    );
    app.update();
    assert_eq!(app.world().resource::<Seen>().0, Some(false));
}

/// Idempotently blacklists a disabled load door in `tried` so route planning
/// excludes it instead of looping on `Outcome::Disabled` (e.g. `0x04000D40` in `MS05`/`MS13`).
/// Returns `true` when the door was newly added and callers should replan.
pub fn blacklist_disabled_door(tried: &mut Vec<(u32, String)>, door: u32, reason: &str) -> bool {
    if tried.iter().any(|(d, _)| *d == door) {
        return false;
    }
    tried.push((door, reason.to_string()));
    true
}

/// Returns `true` when `live` sits near world origin (`|pos| < 64u`) while the
/// authoritative ESM placement sits far away (`|placed| > 1024u`), indicating a
/// corrupted origin pose (such as `SavlianMatiusRef` `0x00028A7A` resolving to
/// `(-9, -1, 1)` instead of `(-144866.2, -20019.7, 11366.6)` in `MQ03`).
pub fn is_corrupted_origin_pose(live: [f32; 3], placed: [f32; 3]) -> bool {
    let live_mag = live[0].hypot(live[1]).hypot(live[2]);
    let placed_mag = placed[0].hypot(placed[1]).hypot(placed[2]);
    live_mag < 64.0 && placed_mag > 1024.0
}

/// Resolves an Oblivion actor's cell and position, rejecting corrupted near-origin
/// live poses unless the actor was explicitly moved there via script `teleported`.
pub fn resolve_actor_pos(
    live: Option<(Option<FormId>, [f32; 3])>,
    placed: Option<(Option<FormId>, [f32; 3])>,
    teleported: bool,
) -> Option<(Option<FormId>, [f32; 3])> {
    match (live, placed) {
        (Some(l), Some(p)) if !teleported && is_corrupted_origin_pose(l.1, p.1) => Some(p),
        (Some(l), _) => Some(l),
        (None, Some(p)) => Some(p),
        (None, None) => None,
    }
}

/// Pure classifier for whether an Oblivion actor should be treated as a hostile
/// pilot combat target. Rejects passive livestock (`WeynonPriorySheepRam`,
/// `AIDT.aggression <= 5`) and friendly non-hostile NPCs (`Eronor`, `aggr <= 5`,
/// `responsibility >= 50`) unless scripted into combat against the player via
/// `StartCombat` (`forced == true`).
pub fn classify_oblivion_threat(
    aggression: i64,
    responsibility: i64,
    base_edid: &str,
    forced_against_player: bool,
) -> bool {
    if forced_against_player {
        return true;
    }
    if aggression <= 5 {
        let lower = base_edid.to_ascii_lowercase();
        let passive_livestock = ["sheep", "ram", "deer", "doe", "stag", "buck", "cow", "pig", "goat", "horse"]
            .iter()
            .any(|k| lower.contains(k));
        if passive_livestock || responsibility >= 50 {
            return false;
        }
        return false;
    }
    true
}

/// Casts knee- and chest-high rays along `dir` to identify the static/dynamic
/// reference blocking the pilot so persistent retry budgets key on the actual
/// obstacle (e.g. MS12 `0007BE46`).
pub fn forward_blocker_ref(
    phys: &mut nvf_play::phys::PhysState,
    feet: [f32; 3],
    dir: [f32; 2],
) -> Option<u32> {
    use fnv_phys::world::{Filter, Owner};
    let norm = dir[0].hypot(dir[1]);
    if norm <= 1e-4 {
        return None;
    }
    let ray_dir = [dir[0] / norm, dir[1] / norm, 0.0];
    let mut filter = Filter {
        no_actors: true,
        ..Default::default()
    };
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    for up in [25.0, 90.0] {
        let hit = phys.ray([feet[0], feet[1], feet[2] + up], ray_dir, 100.0, filter.clone());
        if let Some(Owner::Ref { form_id, .. }) = hit.map(|h| h.owner) {
            return Some(form_id);
        }
    }
    None
}

/// Checks whether `actor` is a genuine hostile Oblivion threat for pilot combat
/// (excluding passive sheep `0x00027389` and friendly monk Eronor `0x00028C8E` in `MQ04`).
pub fn is_valid_oblivion_threat(game: &Game<'_>, actor: FormId) -> bool {
    if !game.is_oblivion() {
        return true;
    }
    // Let the CharacterGen crumble rats collapse `0003E31C` before treating them
    // as pilot combat targets so `--pilot` does not soft-lock `MQ01`.
    if (actor == FormId(0x37e41) || actor == FormId(0x37e42))
        && !crate::ai::collapsed(game, FormId(0x3e31c), None)
    {
        return false;
    }
    let forced = game.awareness.forced.contains(&(actor, FormId::PLAYER_REF));
    if forced {
        return true;
    }
    let base = game
        .world
        .peek(actor)
        .map(|s| s.base)
        .or_else(|| game.world.placed.get(actor).map(|p| p.base));
    let Some(base_id) = base else {
        return true;
    };
    let edid = game
        .world
        .forms
        .get(base_id)
        .and_then(|b| b.edid.clone())
        .unwrap_or_default();
    let (aggr, resp) = game
        .data
        .actors
        .get(&base_id)
        .map(|d| (d.aggression.unwrap_or(5), d.responsibility.unwrap_or(0)))
        .unwrap_or((5, 0));
    classify_oblivion_threat(aggr, resp, &edid, false)
}

#[test]
fn disabled_door_is_excluded_and_blacklisted_without_looping() {
    let mut tried = Vec::new();
    let door = 0x0400_0D40;
    assert!(blacklist_disabled_door(&mut tried, door, "activation returned disabled"));
    assert!(!blacklist_disabled_door(&mut tried, door, "activation returned disabled"));
    assert_eq!(tried.len(), 1);
    assert_eq!(tried[0].0, door);
}

#[test]
fn savlian_origin_pose_falls_back_to_esm_placement() {
    let esm = (Some(FormId(0x0003_C3D8)), [-144866.2, -20019.7, 11366.6]);
    let bad_live = (Some(FormId(0x0003_C3D8)), [-9.0, -1.0, 1.0]);
    assert_eq!(resolve_actor_pos(Some(bad_live), Some(esm), false), Some(esm));
    // Explicitly teleported actor keeps its live position.
    assert_eq!(resolve_actor_pos(Some(bad_live), Some(esm), true), Some(bad_live));
    // Normally moved actor (far from origin) keeps its live position.
    let moved = (Some(FormId(0x0003_C3D8)), [-144200.0, -19800.0, 11400.0]);
    assert_eq!(resolve_actor_pos(Some(moved), Some(esm), false), Some(moved));
    // Actor legitimately placed near world origin keeps its live position.
    let origin_esm = (Some(FormId(0x1000)), [10.0, 20.0, 0.0]);
    assert_eq!(resolve_actor_pos(Some(bad_live), Some(origin_esm), false), Some(bad_live));
}

#[test]
fn mq04_sheep_and_eronor_excluded_while_mythic_dawn_and_hostiles_kept() {
    // MQ04MythicDawnAgent03Ref: AIDT aggr=0, resp=0, scripted StartCombat -> valid threat.
    assert!(classify_oblivion_threat(0, 0, "MQ04MythicDawnAgent03", true));
    // EronorRef: AIDT aggr=0, conf=10, resp=80, not forced -> excluded.
    assert!(!classify_oblivion_threat(0, 80, "Eronor", false));
    // CreatureRamWeynonPrioryRef: AIDT aggr=5, conf=35, resp=0, sheep -> excluded.
    assert!(!classify_oblivion_threat(5, 0, "WeynonPriorySheepRam", false));
    // Genuine aggressive hostile (e.g. wolf/bandit aggr=80) -> valid threat.
    assert!(classify_oblivion_threat(80, 0, "CreatureWolf", false));
}

#[test]
fn long_walk_earns_bounded_time_without_credit_for_loops() {
    let mut p = ExteriorProgress::default();
    let mut at = |world, x| p.update(240., world, [x, 0., 0.]);
    assert_eq!(at(None, -100000.), 240.);
    assert_eq!(at(Some(60), 0.), 240.);
    assert_eq!(at(Some(60), 1000.), 240.);
    let long = at(Some(60), 65000.);
    assert!(long > 650.);
    assert_eq!(at(Some(60), 0.), long);
    assert_eq!(at(Some(60), 65000.), long);
    assert_eq!(at(None, -99999.), long);
    assert_eq!(at(Some(42), -99999.), long);
    assert_eq!(at(Some(42), 1e9), 3840.);
}

/// Decides whether a moving target has shifted far enough to discard the
/// current PGRD path and run a full replan. Prevents stop-and-replan churn
/// behind patrolling exterior NPCs (e.g. Hieronymus Lex in `TG03Elven`).
pub fn should_replan_moving_target(
    feet: [f32; 3],
    old_goal: [f32; 3],
    new_pos: [f32; 3],
    same_space: bool,
) -> bool {
    if !same_space {
        return true;
    }
    let drift = (new_pos[0] - old_goal[0]).hypot(new_pos[1] - old_goal[1]);
    let dist = (old_goal[0] - feet[0]).hypot(old_goal[1] - feet[1]);
    let threshold = if dist <= 512.0 {
        160.0
    } else {
        (dist * 0.25).clamp(256.0, 1024.0)
    };
    drift > threshold
}

#[test]
fn multi_leg_fast_travel_resets_per_step_and_skips_used_markers() {
    let mut ft = FastTravel::default();
    let refs = fnv_sim::RefTable::default();
    let map = DataState::default();
    let m1 = nvf_play::pipboy::data::read::Marker {
        form: 0x101,
        world: 60,
        pos: [100_000.0, 0.0, 0.0],
        kind: 3,
        flags: 3,
        name: "Anvil".into(),
        radius: 0.0,
        reputation: None,
    };
    let m2 = nvf_play::pipboy::data::read::Marker {
        form: 0x102,
        world: 60,
        pos: [200_000.0, 0.0, 0.0],
        kind: 3,
        flags: 3,
        name: "Cheydinhal".into(),
        radius: 0.0,
        reputation: None,
    };
    let here = Place {
        space: Space::World(60),
        pos: [0.0, 0.0, 0.0],
    };
    let dest = Place {
        space: Space::World(60),
        pos: [205_000.0, 0.0, 0.0],
    };
    ft.sync_step((0, 1));
    assert!(ft.should_scan(here, dest, 60, 0));
    assert!(ft.may_request(0., true));
    ft.missed = Some((here, dest, 0));
    assert!(!ft.should_scan(here, dest, 60, 0));
    assert!(ft.should_scan(here, dest, 60, 1));
    assert!(!ft.should_scan(Place { space: Space::Interior(42), ..here }, dest, 60, 0));
    assert!(ft.should_scan(here, dest, 60, 0));
    ft.missed = Some((here, dest, 0));
    ft.sync_step((0, 2));
    assert!(ft.should_scan(here, dest, 60, 0));
    let mut fort = m1.clone();
    fort.kind = 6;
    fort.name = "Fort".into();
    for flags in 0..=3 {
        fort.flags = flags;
        assert_eq!(nearest_marker(std::slice::from_ref(&fort), &map, &refs, 60, here, dest, &[])
            .is_some(), flags == 3);
    }
    let mut near = m1.clone();
    for x in [299., 317., 15_000., 395_000.] {
        near.pos[0] = x;
        assert!(nearest_marker(
            std::slice::from_ref(&near),
            &map,
            &refs,
            60,
            here,
            dest,
            &[]
        )
        .is_none());
    }
    near.pos[0] = 15_001.;
    assert!(nearest_marker(&[near], &map, &refs, 60, here, dest, &[]).is_some());
    // Step 1 selects the closest eligible marker (m2).
    ft.sync_step((0, 1));
    assert_eq!(
        nearest_marker(&[m1.clone(), m2.clone()], &map, &refs, 60, here, dest, &ft.used_markers)
            .map(|(_, id)| id),
        Some(0x102)
    );
    // Marking m2 used on step 1 prevents re-jumping to m2 on the same step.
    ft.note_used(0x102);
    assert_eq!(
        nearest_marker(&[m1.clone(), m2.clone()], &map, &refs, 60, here, dest, &ft.used_markers)
            .map(|(_, id)| id),
        Some(0x101)
    );
    // Advancing to step 2 clears used_markers so a subsequent long leg jumps again.
    ft.sync_step((0, 2));
    assert!(ft.used_markers.is_empty());
    assert_eq!(
        nearest_marker(&[m1, m2], &map, &refs, 60, here, dest, &ft.used_markers)
            .map(|(_, id)| id),
        Some(0x102)
    );
}

#[test]
fn moving_target_pursuit_avoids_churn_and_replans_on_space_or_large_drift() {
    let feet = [0.0, 0.0, 0.0];
    let old = [2000.0, 0.0, 0.0];
    // Small patrol step (120u) at 2000u distance must NOT trigger a PGRD replan.
    assert!(!should_replan_moving_target(feet, old, [2120.0, 0.0, 0.0], true));
    // Large shift (>500u at 2000u distance) MUST replan.
    assert!(should_replan_moving_target(feet, old, [2600.0, 0.0, 0.0], true));
    // Space change (entering/exiting a cell/city) ALWAYS replans.
    assert!(should_replan_moving_target(feet, old, [2010.0, 0.0, 0.0], false));
    // Close range (<=512u) skips minor 100u shifts so dialogue closes cleanly.
    assert!(!should_replan_moving_target(feet, [300.0, 0.0, 0.0], [400.0, 0.0, 0.0], true));
    assert!(should_replan_moving_target(feet, [300.0, 0.0, 0.0], [480.0, 0.0, 0.0], true));
}

#[test]
fn pilot_melee_reach_fits_within_live_oblivion_weapon_reach() {
    let mut world = fnv_sim::World::new(
        Box::leak(Box::new(fnv_sim::forms::FormStore::default())),
        Box::leak(Box::new(fnv_sim::refs::RefTable::default())),
        fnv_sim::SimConfig::default(),
    );
    let reach = crate::oblivion_combat::pilot_melee_reach(&mut world, false);
    assert!(
        reach >= 90.0 && reach.hypot(48.0) <= 110.0,
        "melee reach {reach} must land inside 110u 3D strike sphere (hypot={})",
        reach.hypot(48.0)
    );
}

#[test]
fn grounded_and_refusal_cooldown_both_gate_travel() {
    let mut ft = FastTravel {
        retry_after: 8.,
        ..Default::default()
    };
    ft.sync_step((1, 2));
    assert!(!ft.may_request(7.99, true));
    assert!(!ft.may_request(9., false));
    assert!(ft.may_request(8., true));
}

#[test]
fn snap_respects_world_and_height() {
    let p = |space, z| Place {
        space,
        pos: [0., 0., z],
    };
    let from = p(Space::World(60), 0.);
    let interior = p(Space::Interior(60), 0.);
    let near = p(from.space, 2000.);
    let points = [
        interior,
        p(Space::World(1), 0.),
        p(from.space, -3000.),
        near,
    ];
    assert_eq!(exterior_snap(from, points.into_iter()), Some(near));
    assert_eq!(exterior_snap(interior, points.into_iter()), None);
}

#[test]
fn fast_travel_rejects_ms23_sq04_route_regressions_and_enforces_monotonic_savings() {
    // Reproduce MS23 (160,951 -> 172,100, +11,149u) and SQ04 (68,235 -> 69,421, +1,186u)
    // route regressions where a jump fails to save >= 15,000u.
    assert!(!route_improves_by(160_951.0, 172_100.0, FT_MIN_SAVINGS));
    assert!(!route_improves_by(68_235.0, 69_421.0, FT_MIN_SAVINGS));
    assert!(!route_improves_by(160_951.0, 146_000.0, FT_MIN_SAVINGS));
    assert!(route_improves_by(160_951.0, 145_950.0, FT_MIN_SAVINGS));

    let refs = fnv_sim::RefTable::default();
    let map = DataState::default();
    let mk = |form, x, name: &str| nvf_play::pipboy::data::read::Marker {
        form,
        world: 60,
        pos: [x, 0.0, 0.0],
        kind: 3,
        flags: 3,
        name: name.into(),
        radius: 0.0,
        reputation: None,
    };
    let here = Place { space: Space::World(60), pos: [0.0, 0.0, 0.0] };
    let dest = Place { space: Space::World(60), pos: [100_000.0, 0.0, 0.0] };
    // Marker within 4,000u of player (e.g. 2,500u) is rejected.
    let close = mk(0x201, 2_500.0, "NearTown");
    assert!(candidate_markers(&[close], &map, &refs, 60, here, dest, &[], None).is_empty());
    // Marker that saves only 10,000u (< 15,000u) is rejected.
    let small_save = mk(0x202, 10_000.0, "SmallSave");
    assert!(candidate_markers(&[small_save], &map, &refs, 60, here, dest, &[], None).is_empty());
    // Marker saving 40,000u passes initially, then a worse marker after confirmation is rejected.
    let good = mk(0x203, 40_000.0, "GoodTown");
    let worse = mk(0x204, 25_000.0, "WorseTown");
    let mut ft = FastTravel::default();
    ft.sync_step((0, 7));
    let first = candidate_markers(&[good.clone(), worse.clone()], &map, &refs, 60, here, dest, &ft.used_markers, ft.best_remaining);
    assert_eq!(first.first().map(|c| (c.0, c.1)), Some((60_000.0, 0x203)));
    ft.note_confirmed(0x203, 60_000.0);
    // Even from a position farther back, neither used 0x203 nor worse 0x204 (75,000u remaining >= 60,000u) is allowed.
    assert!(candidate_markers(&[good, worse], &map, &refs, 60, here, dest, &ft.used_markers, ft.best_remaining).is_empty());
}

#[test]
fn ms12_collision_retry_budget_persists_per_obstacle_across_lateral_moves() {
    let mut progress = ExteriorProgress::default();
    let goal = [10_000.0, 0.0, 0.0];
    let obstacle = Some(0x0007_BE46);
    let mut replans = 0u8;
    // First collision at x=0 records best_goal_dist=10,000 and replan 1.
    replans = progress.note_replan(obstacle, [0.0, 0.0, 0.0], goal, replans);
    assert_eq!(replans, 1);
    // Moving 500u laterally (still ~10,012u from goal) must NOT reset the stuck counter.
    assert!(!progress.may_reset_stuck_inner([0.0, 500.0, 0.0], goal, 300.0));
    replans = progress.note_replan(obstacle, [0.0, 500.0, 0.0], goal, replans);
    assert_eq!(replans, 2);
    replans = progress.note_replan(obstacle, [0.0, 900.0, 0.0], goal, replans);
    assert_eq!(replans, 3);
    replans = progress.note_replan(obstacle, [0.0, 1200.0, 0.0], goal, replans);
    assert_eq!(replans, 4);
    // Even after genuine net progress (>300u closer to goal) resets spatial replans,
    // hitting `0007BE46` again resumes from its persistent count instead of `1 of 3`.
    assert!(progress.may_reset_stuck_inner([500.0, 0.0, 0.0], goal, 300.0));
    assert_eq!(progress.note_replan(obstacle, [500.0, 0.0, 0.0], goal, 0), 5);
}

#[test]
fn snag_jumps_and_strafes_before_spending_each_replan() {
    let mut intent = nvf_play::player::MoveIntent::default();
    let mut dodge = None;
    let mut attempts = 0;
    assert!(unstick(&mut intent, &mut dodge, &mut attempts, 0, 1.));
    assert!(intent.jump && intent.forward > 0. && intent.right > 0.);
    assert_eq!(dodge, Some((2.2, 1.)));
    assert!(!unstick(&mut intent, &mut dodge, &mut attempts, 0, 6.));
    assert!(unstick(&mut intent, &mut dodge, &mut attempts, 1, 10.));
    assert!(intent.right < 0.);
}

#[test]
fn wall_groups_are_reversible_and_ladder_reach_is_local() {
    assert!(secret_base("TowerEntranceWallAnim01"));
    assert!(secret_base("ARSecretWall01"));
    assert!(!secret_base("SecretLever"));
    assert_eq!(passage_open("Unequip"), Some(true));
    assert_eq!(passage_open("Forward"), Some(true));
    assert_eq!(passage_open("Backward"), Some(false));
    assert_eq!(passage_open("Idle"), None);
    assert!(ladder_reach([0.; 3], [100., 0., 380.]).is_some());
    assert!(ladder_reach([0.; 3], [200., 0., 380.]).is_none());
    assert!(ladder_reach([0.; 3], [10., 0., 800.]).is_none());
}

#[test]
fn tall_shrine_and_city_gate_reach_accept_plinth_and_reject_far_targets() {
    // Tall Daedric shrine statue: dz = 350u, hdist = 200u at stone plinth.
    assert!(tall_activator_reach_ok([0.0, 0.0, 0.0], [200.0, 0.0, 350.0], true, false));
    assert!(!tall_activator_reach_ok([0.0, 0.0, 0.0], [270.0, 0.0, 350.0], true, false));
    assert!(!tall_activator_reach_ok([0.0, 0.0, 0.0], [200.0, 0.0, 460.0], true, false));
    // Non-shrine tall ACTI requires the forward collision ray to hit the target itself.
    assert!(!tall_activator_reach_ok([0.0, 0.0, 0.0], [200.0, 0.0, 350.0], false, false));
    assert!(tall_activator_reach_ok([0.0, 0.0, 0.0], [200.0, 0.0, 350.0], false, true));
    // Tall exterior city gates (Chorrol 0000092F dz=221.4u, SEManiaCityGateInner dz=528.9u).
    assert!(door_reach_ok([0.0, 0.0, 0.0], [180.0, 0.0, 221.4], 100.0, true, true));
    assert!(door_reach_ok([0.0, 0.0, 0.0], [180.0, 0.0, 528.9], 100.0, true, true));
    assert!(!door_reach_ok([0.0, 0.0, 0.0], [320.0, 0.0, 221.4], 100.0, true, true));
    assert!(!door_reach_ok([0.0, 0.0, 0.0], [100.0, 0.0, 600.0], 100.0, true, true));
    // Regular load door allows moderate vertical offset without skipping across floors.
    assert!(door_reach_ok([0.0, 0.0, 0.0], [100.0, 0.0, 220.0], 100.0, false, true));
    assert!(!door_reach_ok([0.0, 0.0, 0.0], [100.0, 0.0, 350.0], 100.0, false, true));
    assert!(is_city_gate_edid("CastleChorrolCityDoor01"));
    assert!(is_shrine_edid("DAClavicusShrine"));
    assert!(is_shrine_edid("DAMolagBalShrine"));
}

#[test]
fn fast_travel_no_eligible_marker_logs_once_per_step_and_cell() {
    let mut ft = FastTravel::default();
    let dest = Place {
        space: Space::World(60),
        pos: [10_250.0, 20_500.0, 100.0],
    };
    ft.sync_step((0, 3));
    assert!(ft.should_log_no_marker(dest));
    // Same step and same 1024u bucket: deduplicated.
    for _ in 0..9 {
        assert!(!ft.should_log_no_marker(Place {
            pos: [10_300.0, 20_510.0, 105.0],
            ..dest
        }));
    }
    // New target cell on same step logs once.
    let other_cell = Place {
        pos: [14_000.0, 20_500.0, 100.0],
        ..dest
    };
    assert!(ft.should_log_no_marker(other_cell));
    assert!(!ft.should_log_no_marker(other_cell));
    // New quest step resets the dedupe flag even for the original destination.
    ft.sync_step((0, 4));
    assert!(ft.should_log_no_marker(dest));
}
