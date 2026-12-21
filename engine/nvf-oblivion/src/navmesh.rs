//! Cell-local Runtime NavMesh cache, live Rapier collision baker, dynamic door/wall
//! invalidation, and multi-space portal router for Native Oblivion (`T204`).

use bevy::prelude::*;
use fnv_nav::graph::DoorEdge;
use fnv_nav::pathgrid::PathGrids;
use fnv_nav::{
    BakeConfig, Leg, NavGraph, Path, PathError, PathParams, Place, RuntimeNavMesh, RuntimeNavPath,
    Space, SurfaceHit,
};
use fnv_phys::{Filter, Key};
use nvf_play::phys::PhysState;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Process-wide shared Runtime NavMesh cache accessed by both `OblivionAiPlugin` and
/// `PilotPlugin` (and invalidated by `sync_prison_wall` / `reset_runtime`), while unit
/// tests pass an isolated `OblivionRuntimeNavCache::default()` for thread safety.
static SHARED_NAV_CACHE: OnceLock<Mutex<OblivionRuntimeNavCache>> = OnceLock::new();

pub fn with_shared_nav_cache<R>(f: impl FnOnce(&mut OblivionRuntimeNavCache) -> R) -> R {
    let lock = SHARED_NAV_CACHE.get_or_init(|| Mutex::new(OblivionRuntimeNavCache::default()));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

pub fn invalidate_shared_space(space: Space) {
    with_shared_nav_cache(|c| {
        c.invalidate_space(space);
    });
}

pub fn clear_shared_nav_cache() {
    with_shared_nav_cache(|c| c.clear());
}

/// Maximum horizontal distance (game units) baked in a single exterior local window.
const EXTERIOR_LOCAL_HALF_EXTENT: f32 = 1536.0;
/// Padding around start/goal points when baking a cell or local window.
const BAKE_PAD_XY: f32 = 384.0;

#[derive(Clone, Debug)]
struct CachedSpaceMesh {
    mesh: RuntimeNavMesh,
    refs_built: u64,
    travel_serial: u64,
    exclude_sig: u64,
    baked_ms: f32,
}

/// Bevy resource caching lazily-baked cell-local 2.5D Runtime NavMeshes.
#[derive(Resource, Default, Debug)]
pub struct OblivionRuntimeNavCache {
    spaces: HashMap<Space, CachedSpaceMesh>,
    pub total_bakes: u64,
    pub total_rebakes: u64,
    pub total_queries: u64,
}

fn hash_exclude_refs(exclude_refs: &[u32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &id in exclude_refs {
        h ^= u64::from(id);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn navmesh_bake_filter(exclude_refs: &[u32]) -> Filter {
    let mut filter = Filter {
        no_actors: true,
        no_dynamic: true,
        exclude: exclude_refs.iter().copied().map(Key::Ref).collect(),
        ..Default::default()
    };
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    filter.exclude_layers.insert(fnv_phys::layers::WATER);
    filter
}

/// Horizontal chest-height clearance check between neighboring navmesh spans so thin
/// walls, iron cell bars, railings, and closed secret doors narrower than `cell_size`
/// never create pass-through edges.
fn span_edge_clear(queries: &fnv_phys::Queries<'_>, filter: &Filter, u: [f32; 3], v: [f32; 3]) -> bool {
    let dx = v[0] - u[0];
    let dy = v[1] - u[1];
    let hd = dx.hypot(dy);
    if !hd.is_finite() || hd < 1.0 {
        return true;
    }
    let dir = [dx / hd, dy / hd, 0.0];
    let chest_z = u[2].max(v[2]) + 56.0;
    if queries.ray([u[0], u[1], chest_z], dir, hd, filter).is_some() {
        return false;
    }
    // On flat transitions, also check knee height (+28u) to block low railings and counters.
    if (u[2] - v[2]).abs() <= 12.0 {
        let knee_z = u[2].max(v[2]) + 28.0;
        if queries.ray([u[0], u[1], knee_z], dir, hd, filter).is_some() {
            return false;
        }
    }
    true
}

/// Bake a [`RuntimeNavMesh`] directly from live Rapier static/terrain colliders in `phys`.
pub fn bake_from_phys(
    space: Space,
    phys: &mut PhysState,
    min_bounds: [f32; 3],
    max_bounds: [f32; 3],
    config: BakeConfig,
    exclude_refs: &[u32],
) -> (RuntimeNavMesh, f32) {
    let started = Instant::now();
    let filter = navmesh_bake_filter(exclude_refs);
    let queries = phys.world.queries_no_hitvol();

    let mesh = RuntimeNavMesh::bake_with_edges(
        space,
        min_bounds,
        max_bounds,
        config,
        |wx, wy, z_min, z_max| {
            let span = (z_max - z_min).max(1.0);
            let hits = queries.ray_all([wx, wy, z_max], [0.0, 0.0, -1.0], span, &filter);
            hits.into_iter()
                // Ignore pure coplanar grazing hits on vertical box/stair-riser seams.
                .filter(|h| h.normal[2].abs() >= 0.05)
                .map(|h| SurfaceHit::new(h.point[2], h.normal[2]))
                .collect()
        },
        |u, v| span_edge_clear(&queries, &filter, u, v),
    );
    let elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
    (mesh, elapsed_ms)
}

fn compute_bake_bounds(
    space: Space,
    phys: &PhysState,
    from: [f32; 3],
    to: [f32; 3],
) -> Option<([f32; 3], [f32; 3])> {
    let fixed = phys.world.fixed_bounds()?;
    match space {
        Space::Interior(_) => {
            // Cover the entire loaded interior cell (and both endpoints), capped cleanly by
            // `BakeConfig::max_columns` inside `RuntimeNavMesh::bake`.
            let lo = [
                fixed.0[0].min(from[0]).min(to[0]) - 64.0,
                fixed.0[1].min(from[1]).min(to[1]) - 64.0,
                fixed.0[2].min(from[2]).min(to[2]) - 64.0,
            ];
            let hi = [
                fixed.1[0].max(from[0]).max(to[0]) + 64.0,
                fixed.1[1].max(from[1]).max(to[1]) + 64.0,
                fixed.1[2].max(from[2]).max(to[2]) + 192.0,
            ];
            Some((lo, hi))
        }
        Space::World(_) => {
            // Exterior worldspace: bake a fast local neighborhood around the route endpoints,
            // clamped to `EXTERIOR_LOCAL_HALF_EXTENT` around `from` so frame budget stays < 25ms.
            let min_x = from[0].min(to[0]) - BAKE_PAD_XY;
            let max_x = from[0].max(to[0]) + BAKE_PAD_XY;
            let min_y = from[1].min(to[1]) - BAKE_PAD_XY;
            let max_y = from[1].max(to[1]) + BAKE_PAD_XY;
            let lo = [
                min_x.max(from[0] - EXTERIOR_LOCAL_HALF_EXTENT).max(fixed.0[0] - 64.0),
                min_y.max(from[1] - EXTERIOR_LOCAL_HALF_EXTENT).max(fixed.0[1] - 64.0),
                fixed.0[2].min(from[2]).min(to[2]) - 128.0,
            ];
            let hi = [
                max_x.min(from[0] + EXTERIOR_LOCAL_HALF_EXTENT).min(fixed.1[0] + 64.0),
                max_y.min(from[1] + EXTERIOR_LOCAL_HALF_EXTENT).min(fixed.1[1] + 64.0),
                fixed.1[2].max(from[2]).max(to[2]) + 256.0,
            ];
            Some((lo, hi))
        }
    }
}

impl OblivionRuntimeNavCache {
    /// Drop all cached spaces (e.g. on save load or world reset).
    pub fn clear(&mut self) {
        self.spaces.clear();
    }

    /// Invalidate one space so the next navigation query re-bakes it from live collision.
    pub fn invalidate_space(&mut self, space: Space) -> bool {
        self.spaces.remove(&space).is_some()
    }

    /// Incrementally re-bake only the local columns around `center` (for dynamic doors or
    /// secret walls whose collision just toggled). Returns the number of columns re-baked.
    pub fn rebake_local_box(
        &mut self,
        space: Space,
        phys: &mut PhysState,
        center: [f32; 3],
        half_extent: f32,
        exclude_refs: &[u32],
    ) -> usize {
        let Some(entry) = self.spaces.get_mut(&space) else {
            return 0;
        };
        let filter = navmesh_bake_filter(exclude_refs);
        let queries = phys.world.queries_no_hitvol();
        let lo = [center[0] - half_extent, center[1] - half_extent];
        let hi = [center[0] + half_extent, center[1] + half_extent];
        let rebaked = entry.mesh.rebake_region_with_edges(
            lo,
            hi,
            |wx, wy, z_min, z_max| {
                let span = (z_max - z_min).max(1.0);
                queries
                    .ray_all([wx, wy, z_max], [0.0, 0.0, -1.0], span, &filter)
                    .into_iter()
                    .filter(|h| h.normal[2].abs() >= 0.05)
                    .map(|h| SurfaceHit::new(h.point[2], h.normal[2]))
                    .collect()
            },
            |u, v| span_edge_clear(&queries, &filter, u, v),
        );
        entry.refs_built = phys.refs_built;
        entry.travel_serial = phys.travel_serial;
        entry.exclude_sig = hash_exclude_refs(exclude_refs);
        if rebaked > 0 {
            self.total_rebakes = self.total_rebakes.saturating_add(1);
            info!(
                "navmesh: rebaked {rebaked} cols around ({:.0}, {:.0}, {:.0}) in {space:?} ({} spans)",
                center[0],
                center[1],
                center[2],
                entry.mesh.span_count()
            );
        }
        rebaked
    }

    /// Inspect a cached mesh if present.
    pub fn get(&self, space: Space) -> Option<&RuntimeNavMesh> {
        self.spaces.get(&space).map(|c| &c.mesh)
    }

    /// Ensure a fresh cached [`RuntimeNavMesh`] exists covering `(from, to)` in `space`.
    pub fn ensure_baked(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
    ) -> Option<&RuntimeNavMesh> {
        let exclude_sig = hash_exclude_refs(exclude_refs);
        let need_bake = match self.spaces.get(&space) {
            None => true,
            Some(c) => {
                c.travel_serial != phys.travel_serial
                    || c.refs_built != phys.refs_built
                    || c.exclude_sig != exclude_sig
                    || !c.mesh.covers_xy(from, 96.0)
                    || (matches!(space, Space::World(_)) && !c.mesh.covers_xy(to, 96.0))
            }
        };

        if need_bake {
            let (lo, hi) = compute_bake_bounds(space, phys, from, to)?;
            let config = match space {
                Space::Interior(_) => BakeConfig::default(),
                Space::World(_) => BakeConfig {
                    cell_size: 64.0,
                    max_columns: 3072,
                    ..BakeConfig::default()
                },
            };
            let (mesh, baked_ms) = bake_from_phys(space, phys, lo, hi, config, exclude_refs);
            if mesh.span_count() == 0 {
                return None;
            }
            self.total_bakes = self.total_bakes.saturating_add(1);
            info!(
                "navmesh: baked {:?} ({} walkable spans, {} edges, {} cols, {:.1} ms)",
                space,
                mesh.span_count(),
                mesh.edge_count(),
                mesh.column_count(),
                baked_ms
            );
            self.spaces.insert(
                space,
                CachedSpaceMesh {
                    mesh,
                    refs_built: phys.refs_built,
                    travel_serial: phys.travel_serial,
                    exclude_sig,
                    baked_ms,
                },
            );
        }
        self.spaces.get(&space).map(|c| &c.mesh)
    }

    /// Plan a single-space path over the cached Runtime NavMesh with live physics LOS smoothing.
    pub fn route_in_space(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
        max_expanded: usize,
    ) -> Result<RuntimeNavPath, PathError> {
        self.total_queries = self.total_queries.saturating_add(1);
        let mesh = self
            .ensure_baked(space, from, to, phys, exclude_refs)
            .cloned()
            .ok_or(PathError::NoTriangle {
                which: "start",
                at: from,
            })?;

        let filter = navmesh_bake_filter(exclude_refs);
        let q = phys.world.queries_no_hitvol();
        mesh.find_path(from, to, max_expanded, |a, b| {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let dz = b[2] - a[2];
            let len = dx.hypot(dy).hypot(dz);
            if !len.is_finite() || len < 4.0 {
                return true;
            }
            let dir = [dx / len, dy / len, dz / len];
            let reach = (len - 6.0).max(1.0);
            q.ray([a[0], a[1], a[2] + 32.0], dir, reach, &filter).is_none()
                && q.ray([a[0], a[1], a[2] + 76.0], dir, reach, &filter).is_none()
        })
    }

    /// Plan an end-to-end single- or multi-space route in `RuntimeNavMesh` mode, bridging
    /// across Oblivion load doors (`XTEL` portals) via `PathGrids` / `NavGraph` connectivity.
    #[allow(clippy::too_many_arguments)]
    pub fn route_multi_space(
        &mut self,
        grid: &PathGrids,
        nav: &NavGraph,
        from: Place,
        goal: Place,
        params: &PathParams,
        phys: &mut PhysState,
        exclude_refs: &[u32],
    ) -> Result<(Path, &'static str), PathError> {
        let horiz = (goal.pos[0] - from.pos[0]).hypot(goal.pos[1] - from.pos[1]);
        // Case 1: Same space and within local bake range (all interiors + local exteriors).
        if from.space == goal.space
            && (matches!(from.space, Space::Interior(_)) || horiz <= EXTERIOR_LOCAL_HALF_EXTENT * 1.6)
        {
            if let Ok(res) = self.route_in_space(
                from.space,
                from.pos,
                goal.pos,
                phys,
                exclude_refs,
                params.max_expanded.min(60_000),
            ) {
                let mesh_space = from.space;
                let path = Path {
                    legs: vec![Leg {
                        space: mesh_space,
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
                };
                return Ok((path, "runtime_navmesh"));
            }
        }

        // Case 2: Long exterior walk in the same space (> local bake window) -> macro PGRD route
        // with local RuntimeNavMesh refinement on the immediate near segment.
        if from.space == goal.space {
            if let Ok(mut macro_path) = crate::pilot::route(grid, from, goal, params, nav) {
                if let Some(leg0) = macro_path.legs.first_mut() {
                    if let Some((idx, local_target)) = leg0
                        .points
                        .iter()
                        .enumerate()
                        .skip(1)
                        .take_while(|(_, p)| {
                            (p[0] - from.pos[0]).hypot(p[1] - from.pos[1]) <= EXTERIOR_LOCAL_HALF_EXTENT * 0.9
                        })
                        .last()
                    {
                        if let Ok(local) = self.route_in_space(
                            from.space,
                            from.pos,
                            *local_target,
                            phys,
                            exclude_refs,
                            20_000,
                        ) {
                            let mut combined = local.points;
                            combined.extend_from_slice(&leg0.points[idx + 1..]);
                            leg0.points = combined;
                            macro_path.length = path_length(&macro_path.legs);
                            return Ok((macro_path, "runtime_navmesh"));
                        }
                    }
                }
                return Ok((macro_path, "classic_pgrd"));
            }
            // Fallback: try local RuntimeNavMesh directly even if macro PGRD had a gap.
            let res = self.route_in_space(
                from.space,
                from.pos,
                goal.pos,
                phys,
                exclude_refs,
                params.max_expanded.min(60_000),
            )?;
            return Ok((
                Path {
                    legs: vec![Leg {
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
                "runtime_navmesh",
            ));
        }

        // Case 3: Cross-space route (`from.space != goal.space`).
        // Prefer macro PGRD route to choose the optimal multi-space door sequence, then replace
        // Leg 0 (the currently loaded space with live collision) with our RuntimeNavMesh path!
        if let Ok(mut macro_path) = crate::pilot::route(grid, from, goal, params, nav) {
            if let Some(leg0) = macro_path.legs.first_mut() {
                if let Some(door_pos) = leg0.door.and_then(|d| d.door_at) {
                    let door_hd = (door_pos[0] - from.pos[0]).hypot(door_pos[1] - from.pos[1]);
                    if matches!(from.space, Space::Interior(_))
                        || door_hd <= EXTERIOR_LOCAL_HALF_EXTENT * 1.4
                    {
                        if let Ok(res) = self.route_in_space(
                            from.space,
                            from.pos,
                            door_pos,
                            phys,
                            exclude_refs,
                            30_000,
                        ) {
                            leg0.points = res.points;
                            macro_path.length = path_length(&macro_path.legs);
                            return Ok((macro_path, "runtime_navmesh"));
                        }
                    }
                }
            }
            return Ok((macro_path, "classic_pgrd"));
        }

        // Case 4: Macro PGRD failed (e.g. `NoTriangle` or disconnected interior PGRD in `from.space`),
        // so plan the portal door sequence directly over `grid.portal_edges` and route Leg 0 via
        // `RuntimeNavMesh` from `from.pos` straight to the first load door!
        let door_chain = find_portal_chain(grid, nav, from, goal, params)
            .ok_or(PathError::Unreachable { expanded: 0 })?;
        let first_door = door_chain[0].1;
        let first_door_pos = first_door.door_at.ok_or(PathError::Unreachable { expanded: 0 })?;
        let leg0_points = match self.route_in_space(
            from.space,
            from.pos,
            first_door_pos,
            phys,
            exclude_refs,
            30_000,
        ) {
            Ok(res) => res.points,
            Err(_) => vec![from.pos, first_door_pos],
        };

        let mut legs = Vec::with_capacity(door_chain.len() + 1);
        legs.push(Leg {
            space: from.space,
            points: leg0_points,
            corridor: Vec::new(),
            door: Some(first_door),
            door_stops: Vec::new(),
            hops: Vec::new(),
        });
        for i in 0..door_chain.len() {
            let (next_space, prev_door) = door_chain[i];
            if i + 1 < door_chain.len() {
                let next_door = door_chain[i + 1].1;
                let mut pts = vec![prev_door.arrival];
                if let Some(dpos) = next_door.door_at {
                    pts.push(dpos);
                }
                legs.push(Leg {
                    space: next_space,
                    points: pts,
                    corridor: Vec::new(),
                    door: Some(next_door),
                    door_stops: Vec::new(),
                    hops: Vec::new(),
                });
            } else {
                legs.push(Leg {
                    space: next_space,
                    points: vec![prev_door.arrival, goal.pos],
                    corridor: Vec::new(),
                    door: None,
                    door_stops: Vec::new(),
                    hops: Vec::new(),
                });
            }
        }
        let length = path_length(&legs);
        Ok((
            Path {
                legs,
                length,
                expanded: 0,
                start_snap: 0.0,
                goal_snap: 0.0,
            },
            "runtime_navmesh",
        ))
    }

    pub fn last_bake_ms(&self, space: Space) -> Option<f32> {
        self.spaces.get(&space).map(|c| c.baked_ms)
    }
}

fn path_length(legs: &[Leg]) -> f32 {
    legs.iter()
        .flat_map(|l| l.points.windows(2))
        .map(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]).hypot(w[0][2] - w[1][2]))
        .sum()
}

/// Shortest-hop BFS over usable load door portals (`Space -> Space`), choosing the door
/// closest to `from.pos` among equal-hop candidates from `from.space`.
pub fn find_portal_chain(
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Option<Vec<(Space, DoorEdge)>> {
    if from.space == goal.space {
        return Some(Vec::new());
    }
    let mut adj: HashMap<Space, Vec<(Space, DoorEdge)>> = HashMap::new();
    for (src, dst, edge) in grid.portal_edges(params, nav) {
        adj.entry(src).or_default().push((dst, edge));
    }
    // Sort outgoing edges from `from.space` by proximity to `from.pos` so BFS picks the nearest door.
    if let Some(first_edges) = adj.get_mut(&from.space) {
        first_edges.sort_by(|a, b| {
            let da = a.1.door_at.map_or(f32::INFINITY, |p| {
                (p[0] - from.pos[0]).hypot(p[1] - from.pos[1])
            });
            let db = b.1.door_at.map_or(f32::INFINITY, |p| {
                (p[0] - from.pos[0]).hypot(p[1] - from.pos[1])
            });
            da.total_cmp(&db)
        });
    }

    let mut queue = VecDeque::from([from.space]);
    let mut parent: HashMap<Space, (Space, DoorEdge)> = HashMap::new();
    let mut visited = std::collections::HashSet::from([from.space]);
    while let Some(cur) = queue.pop_front() {
        if cur == goal.space {
            let mut chain = Vec::new();
            let mut s = goal.space;
            while s != from.space {
                let (prev, edge) = parent[&s];
                chain.push((s, edge));
                s = prev;
            }
            chain.reverse();
            return Some(chain);
        }
        for &(next, edge) in adj.get(&cur).into_iter().flatten() {
            if visited.insert(next) {
                parent.insert(next, (cur, edge));
                queue.push_back(next);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_phys::{PhysParams, PhysWorld};

    #[test]
    fn live_rapier_bake_routes_multi_level_stairs_pillar_and_door_rebake() {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        let space = Space::Interior(0x4004);

        // Ground floor: x in [0, 560], y in [0, 420], top at z=0
        assert!(phys.world.add_static_box(10, [280.0, 210.0, -8.0], [280.0, 210.0, 8.0]));
        // Upper balcony: x in [336, 560], y in [0, 420], top at z=144 (bottom at z=132 => 132u headroom!)
        assert!(phys.world.add_static_box(11, [448.0, 210.0, 138.0], [112.0, 210.0, 6.0]));
        // Five climbable stair steps along y in [310, 420] rising 28.8u each, centered on columns 120..312
        for step in 0..5 {
            let top_z = (step + 1) as f32 * 28.8;
            let cx = 120.0 + step as f32 * 48.0;
            assert!(phys.world.add_static_box(
                20 + step as u32,
                [cx, 365.0, top_z * 0.5],
                [24.0, 55.0, top_z * 0.5],
            ));
        }
        // Central pillar on ground floor at (220, 140)
        assert!(phys.world.add_static_box(30, [220.0, 140.0, 90.0], [32.0, 40.0, 90.0]));
        // Secret wall blocking the stairwell entrance at x=84, y in [300, 420]
        assert!(phys.world.add_static_box(40, [84.0, 365.0, 90.0], [16.0, 65.0, 90.0]));
        // Guard wall separating stairwell from south floor (except at x < 84)
        assert!(phys.world.add_static_box(41, [220.0, 295.0, 90.0], [136.0, 12.0, 90.0]));
        phys.world.update_queries();

        let mut cache = OblivionRuntimeNavCache::default();
        let start = [440.0, 140.0, 0.0]; // under the balcony on ground floor
        let goal = [440.0, 140.0, 144.0]; // directly above on upper balcony!

        // While secret wall 40 blocks stairwell entry, upper balcony is unreachable.
        let blocked = cache.route_in_space(space, start, goal, &mut phys, &[], 50_000);
        assert!(
            matches!(blocked, Err(PathError::Unreachable { .. })),
            "expected Unreachable while secret wall blocks stairs, got {blocked:?}"
        );
        assert!(cache.last_bake_ms(space).is_some_and(|ms| ms < 500.0));

        // Remove secret wall 40 and rebake only the local box around it!
        assert!(phys.world.remove_ref(40));
        phys.world.update_queries();
        let rebaked = cache.rebake_local_box(space, &mut phys, [100.0, 365.0, 0.0], 96.0, &[]);
        assert!(rebaked > 0);

        // Now routing from ground floor under balcony -> around pillar -> up stairs -> upper balcony succeeds!
        let path = cache
            .route_in_space(space, start, goal, &mut phys, &[], 50_000)
            .expect("multi-level balcony route must succeed after opening secret wall");
        assert!(path.points.len() >= 4, "expected stair waypoints: {:?}", path.points);
        assert!((path.points.first().unwrap()[2] - 0.0).abs() < 1.0);
        assert!((path.points.last().unwrap()[2] - 144.0).abs() < 1.0);
        assert!(
            path.points.iter().any(|p| p[1] >= 320.0),
            "route must climb the north stairs: {:?}",
            path.points
        );
    }
}
