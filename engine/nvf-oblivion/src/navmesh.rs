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

/// Maximum horizontal distance (game units) allowed for a direct single-leg
/// `RuntimeNavMesh` route in an exterior worldspace (`Space::World(_)`).
/// Routes longer than this delegate macro-routing to `PGRD` + portals so
/// `--pilot-fast-travel` and multi-cell road routing work normally and no
/// straight-line segment is ever emitted across unloaded Tamriel terrain.
pub const MAX_RUNTIME_EXTERIOR_RANGE: f32 = 2_400.0;
/// Side length (game units) of each cached exterior NavMesh chunk.
const EXTERIOR_CHUNK_SIZE: f32 = 2_048.0;
/// Overlap padding (game units) around each exterior chunk so routes crossing chunk
/// seams stay inside one cached chunk without rebaking.
const EXTERIOR_CHUNK_PAD: f32 = 512.0;
/// Maximum number of exterior chunks retained concurrently (LRU-evicted on overflow).
const MAX_EXTERIOR_CHUNKS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum NavCacheKey {
    Interior(u32),
    ExteriorChunk { world: u32, cx: i32, cy: i32 },
}

#[derive(Clone, Debug)]
struct CachedSpaceMesh {
    mesh: Option<RuntimeNavMesh>,
    refs_built: u64,
    travel_serial: u64,
    loaded_cells_sig: u64,
    baked_ms: f32,
    last_used: u64,
}

/// Bevy resource caching lazily-baked cell-local 2.5D Runtime NavMeshes.
#[derive(Resource, Default, Debug)]
pub struct OblivionRuntimeNavCache {
    entries: HashMap<NavCacheKey, CachedSpaceMesh>,
    last_travel_serial: u64,
    access_clock: u64,
    pub total_bakes: u64,
    pub total_rebakes: u64,
    pub total_queries: u64,
}

fn hash_loaded_cells_in_rect(phys: &PhysState, lo_xy: [f32; 2], hi_xy: [f32; 2]) -> u64 {
    use nvf_play::phys::cells::PhysCell;
    let gx0 = (lo_xy[0] / 4096.0).floor() as i32;
    let gx1 = (hi_xy[0] / 4096.0).floor() as i32;
    let gy0 = (lo_xy[1] / 4096.0).floor() as i32;
    let gy1 = (hi_xy[1] / 4096.0).floor() as i32;
    let mut keys: Vec<(i32, i32)> = phys
        .cells
        .keys()
        .filter_map(|c| match *c {
            PhysCell::Exterior(x, y) if x >= gx0 && x <= gx1 && y >= gy0 && y <= gy1 => {
                Some((x, y))
            }
            _ => None,
        })
        .collect();
    keys.sort_unstable();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (x, y) in keys {
        h ^= (x as i64 as u64) ^ ((y as i64 as u64).rotate_left(32));
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn navmesh_bake_filter(exclude_refs: &[u32]) -> Filter {
    Filter {
        no_actors: true,
        no_dynamic: true,
        exclude: exclude_refs.iter().copied().map(Key::Ref).collect(),
        exclude_layers: fnv_phys::layers::character_ignores()
            .union(fnv_phys::layers::actor_volumes()),
        ..Default::default()
    }
}

/// Multi-layer downward ray peel sampling every walkable floor/roof/stair surface in a
/// column — including interior floors sitting underneath roofs/ceilings inside a single
/// Oblivion NIF MOPP `TriMesh` collider (where a single `ray_all` stops at the topmost hit).
fn sample_column_all_layers(
    queries: &fnv_phys::Queries<'_>,
    filter: &Filter,
    wx: f32,
    wy: f32,
    z_min: f32,
    z_max: f32,
) -> Vec<SurfaceHit> {
    const STEP_EPS: f32 = 2.0;
    const SOLID_SKIP: f32 = 16.0;
    const MAX_LAYERS: usize = 24;

    let mut out = Vec::new();
    let mut cur_z = z_max;
    for _ in 0..MAX_LAYERS {
        let rem = cur_z - z_min;
        if rem <= 1.0 {
            break;
        }
        let Some(hit) = queries.ray([wx, wy, cur_z], [0.0, 0.0, -1.0], rem, filter) else {
            break;
        };
        if hit.distance <= 0.05 {
            // Ray started inside a thick solid convex/box slab — step cleanly out of it.
            cur_z -= SOLID_SKIP;
            continue;
        }
        let hit_z = hit.point[2];
        // Ignore pure coplanar grazing hits on vertical walls/risers.
        if hit.normal[2].abs() >= 0.05 {
            out.push(SurfaceHit::new(hit_z, hit.normal[2]));
        }
        let next_z = hit_z - STEP_EPS;
        cur_z = if next_z < cur_z - 0.5 {
            next_z
        } else {
            cur_z - STEP_EPS
        };
    }
    out
}

/// Sloped chest-height (and flat knee-height) clearance check between neighboring navmesh
/// spans so thin walls, iron cell bars, railings, and closed secret doors narrower than
/// `cell_size` never create pass-through edges, while stairs and sloped doorways stay clear.
fn span_edge_clear(queries: &fnv_phys::Queries<'_>, filter: &Filter, u: [f32; 3], v: [f32; 3]) -> bool {
    let dx = v[0] - u[0];
    let dy = v[1] - u[1];
    let dz = v[2] - u[2];
    let seg_len = dx.hypot(dy).hypot(dz);
    if !seg_len.is_finite() || seg_len < 1.0 {
        return true;
    }
    let dir = [dx / seg_len, dy / seg_len, dz / seg_len];
    let reach = (seg_len - 2.0).max(1.0);
    if queries
        .ray([u[0], u[1], u[2] + 52.0], dir, reach, filter)
        .is_some()
    {
        return false;
    }
    // On flat transitions, also check knee height (+28u) to block low railings and counters.
    if dz.abs() <= 12.0
        && queries
            .ray([u[0], u[1], u[2] + 28.0], dir, reach, filter)
            .is_some()
    {
        return false;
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
        |wx, wy, z_min, z_max| sample_column_all_layers(&queries, &filter, wx, wy, z_min, z_max),
        |u, v| span_edge_clear(&queries, &filter, u, v),
    );
    let elapsed_ms = started.elapsed().as_secs_f32() * 1000.0;
    (mesh, elapsed_ms)
}

fn exterior_chunk_key(world: u32, anchor: [f32; 3]) -> NavCacheKey {
    NavCacheKey::ExteriorChunk {
        world,
        cx: (anchor[0] / EXTERIOR_CHUNK_SIZE).floor() as i32,
        cy: (anchor[1] / EXTERIOR_CHUNK_SIZE).floor() as i32,
    }
}

fn compute_bake_bounds(
    key: NavCacheKey,
    phys: &PhysState,
    from: [f32; 3],
    to: [f32; 3],
) -> Option<([f32; 3], [f32; 3])> {
    let fixed = phys.world.fixed_bounds()?;
    match key {
        NavCacheKey::Interior(_) => {
            // Reject queries whose start lies completely outside the loaded interior physics
            // (e.g. an NPC in a different unloaded interior cell).
            const MARGIN: f32 = 512.0;
            if from[0] < fixed.0[0] - MARGIN
                || from[0] > fixed.1[0] + MARGIN
                || from[1] < fixed.0[1] - MARGIN
                || from[1] > fixed.1[1] + MARGIN
            {
                return None;
            }
            let lo = [
                fixed.0[0] - 64.0,
                fixed.0[1] - 64.0,
                fixed.0[2].min(from[2]).min(to[2]) - 64.0,
            ];
            let hi = [
                fixed.1[0] + 64.0,
                fixed.1[1] + 64.0,
                fixed.1[2].max(from[2]).max(to[2]) + 192.0,
            ];
            Some((lo, hi))
        }
        NavCacheKey::ExteriorChunk { cx, cy, .. } => {
            // Reject queries completely outside loaded exterior collision bounds so we never
            // bake empty inverted boxes in unloaded Tamriel cells.
            const MARGIN: f32 = 256.0;
            if from[0] < fixed.0[0] - MARGIN
                || from[0] > fixed.1[0] + MARGIN
                || from[1] < fixed.0[1] - MARGIN
                || from[1] > fixed.1[1] + MARGIN
            {
                return None;
            }
            let chunk_lo_x = cx as f32 * EXTERIOR_CHUNK_SIZE - EXTERIOR_CHUNK_PAD;
            let chunk_hi_x = (cx + 1) as f32 * EXTERIOR_CHUNK_SIZE + EXTERIOR_CHUNK_PAD;
            let chunk_lo_y = cy as f32 * EXTERIOR_CHUNK_SIZE - EXTERIOR_CHUNK_PAD;
            let chunk_hi_y = (cy + 1) as f32 * EXTERIOR_CHUNK_SIZE + EXTERIOR_CHUNK_PAD;
            let lo_x = chunk_lo_x.max(fixed.0[0] - 64.0);
            let hi_x = chunk_hi_x.min(fixed.1[0] + 64.0);
            let lo_y = chunk_lo_y.max(fixed.0[1] - 64.0);
            let hi_y = chunk_hi_y.min(fixed.1[1] + 64.0);
            if hi_x <= lo_x + 32.0 || hi_y <= lo_y + 32.0 {
                return None;
            }
            let lo = [lo_x, lo_y, fixed.0[2].min(from[2]).min(to[2]) - 128.0];
            let hi = [hi_x, hi_y, fixed.1[2].max(from[2]).max(to[2]) + 256.0];
            Some((lo, hi))
        }
    }
}

impl OblivionRuntimeNavCache {
    /// Drop all cached spaces (e.g. on save load or world reset).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Invalidate all cached meshes in `space` so the next navigation query re-bakes them
    /// from live collision (e.g. when a dynamic secret wall or crumble wall opens).
    pub fn invalidate_space(&mut self, space: Space) -> bool {
        let before = self.entries.len();
        self.entries.retain(|k, _| match (k, space) {
            (NavCacheKey::Interior(id), Space::Interior(sid)) => *id != sid,
            (NavCacheKey::ExteriorChunk { world, .. }, Space::World(sw)) => *world != sw,
            _ => true,
        });
        self.entries.len() != before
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
        let filter = navmesh_bake_filter(exclude_refs);
        let queries = phys.world.queries_no_hitvol();
        let lo = [center[0] - half_extent, center[1] - half_extent];
        let hi = [center[0] + half_extent, center[1] + half_extent];
        let mut total_rebaked = 0usize;
        for (key, entry) in &mut self.entries {
            let matches_space = match (*key, space) {
                (NavCacheKey::Interior(id), Space::Interior(sid)) => id == sid,
                (NavCacheKey::ExteriorChunk { world, .. }, Space::World(sw)) => world == sw,
                _ => false,
            };
            if !matches_space {
                continue;
            }
            let Some(mesh) = entry.mesh.as_mut() else {
                continue;
            };
            if !mesh.covers_xy(center, half_extent) {
                continue;
            }
            let rebaked = mesh.rebake_region_with_edges(
                lo,
                hi,
                |wx, wy, z_min, z_max| {
                    sample_column_all_layers(&queries, &filter, wx, wy, z_min, z_max)
                },
                |u, v| span_edge_clear(&queries, &filter, u, v),
            );
            if rebaked > 0 {
                entry.refs_built = phys.refs_built;
                entry.travel_serial = phys.travel_serial;
                total_rebaked += rebaked;
            }
        }
        if total_rebaked > 0 {
            self.total_rebakes = self.total_rebakes.saturating_add(1);
            info!(
                "navmesh: rebaked {total_rebaked} cols around ({:.0}, {:.0}, {:.0}) in {space:?}",
                center[0], center[1], center[2],
            );
        }
        total_rebaked
    }

    /// Inspect a cached mesh for `space` if present (most recently used chunk for exteriors).
    pub fn get(&self, space: Space) -> Option<&RuntimeNavMesh> {
        match space {
            Space::Interior(id) => self
                .entries
                .get(&NavCacheKey::Interior(id))
                .and_then(|c| c.mesh.as_ref()),
            Space::World(w) => self
                .entries
                .iter()
                .filter_map(|(k, c)| match (*k, c.mesh.as_ref()) {
                    (NavCacheKey::ExteriorChunk { world, .. }, Some(m)) if world == w => {
                        Some((c.last_used, m))
                    }
                    _ => None,
                })
                .max_by_key(|(used, _)| *used)
                .map(|(_, m)| m),
        }
    }

    fn evict_exterior_overflow(&mut self) {
        let ext_count = self
            .entries
            .keys()
            .filter(|k| matches!(k, NavCacheKey::ExteriorChunk { .. }))
            .count();
        if ext_count <= MAX_EXTERIOR_CHUNKS {
            return;
        }
        if let Some(oldest_key) = self
            .entries
            .iter()
            .filter(|(k, _)| matches!(k, NavCacheKey::ExteriorChunk { .. }))
            .min_by_key(|(_, v)| v.last_used)
            .map(|(k, _)| *k)
        {
            self.entries.remove(&oldest_key);
        }
    }

    /// Ensure a fresh cached [`RuntimeNavMesh`] exists covering `(from, to)` in `space`.
    ///
    /// Interior cells are cached ONCE per `(cell_id, travel_serial)` until explicitly
    /// invalidated (e.g. a secret wall opens); exterior worldspaces are cached per fixed
    /// `2048u × 2048u` overlapping chunk so multiple NPCs and the Pilot share baked chunks
    /// without evicting each other or rebaking when dynamic clutter / distant cells stream.
    pub fn ensure_baked(
        &mut self,
        space: Space,
        from: [f32; 3],
        to: [f32; 3],
        phys: &mut PhysState,
        exclude_refs: &[u32],
    ) -> Option<&RuntimeNavMesh> {
        if self.last_travel_serial != phys.travel_serial {
            self.entries.clear();
            self.last_travel_serial = phys.travel_serial;
        }
        self.access_clock = self.access_clock.wrapping_add(1);
        let now_tick = self.access_clock;

        let key = match space {
            Space::Interior(id) => NavCacheKey::Interior(id),
            Space::World(w) => {
                // First check if an already-cached exterior chunk for this worldspace covers
                // BOTH `from` and `to` cleanly (zero rebake across chunk boundaries!).
                let existing = self.entries.iter().find_map(|(&k, c)| {
                    if let NavCacheKey::ExteriorChunk { world, .. } = k {
                        if world == w && c.travel_serial == phys.travel_serial {
                            if let Some(m) = c.mesh.as_ref() {
                                if m.covers_xy(from, 0.0) && m.covers_xy(to, 0.0) {
                                    return Some(k);
                                }
                            }
                        }
                    }
                    None
                });
                if let Some(k) = existing {
                    k
                } else {
                    let horiz = (to[0] - from[0]).hypot(to[1] - from[1]);
                    let anchor = if horiz <= EXTERIOR_CHUNK_SIZE {
                        [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5, from[2]]
                    } else {
                        from
                    };
                    exterior_chunk_key(w, anchor)
                }
            }
        };

        let chunk_cells_sig = match key {
            NavCacheKey::Interior(_) => phys.cells.len() as u64,
            NavCacheKey::ExteriorChunk { cx, cy, .. } => {
                let lo = [
                    cx as f32 * EXTERIOR_CHUNK_SIZE - EXTERIOR_CHUNK_PAD,
                    cy as f32 * EXTERIOR_CHUNK_SIZE - EXTERIOR_CHUNK_PAD,
                ];
                let hi = [
                    (cx + 1) as f32 * EXTERIOR_CHUNK_SIZE + EXTERIOR_CHUNK_PAD,
                    (cy + 1) as f32 * EXTERIOR_CHUNK_SIZE + EXTERIOR_CHUNK_PAD,
                ];
                hash_loaded_cells_in_rect(phys, lo, hi)
            }
        };

        let need_bake = match self.entries.get(&key) {
            None => true,
            Some(c) => {
                if c.travel_serial != phys.travel_serial {
                    true
                } else if c.mesh.is_none() {
                    // Empty bake cached: only retry if new collision refs or cells actually loaded.
                    c.refs_built != phys.refs_built || c.loaded_cells_sig != chunk_cells_sig
                } else {
                    // Valid non-empty mesh: only upgrade if the loaded cell set covering this
                    // interior/chunk changed (e.g. an adjacent exterior cell finished streaming).
                    // Dynamic clutter/arrows bumping `refs_built` or distant cells never rebake it!
                    c.loaded_cells_sig != chunk_cells_sig
                }
            }
        };

        if need_bake {
            let (lo, hi) = compute_bake_bounds(key, phys, from, to)?;
            let config = match space {
                Space::Interior(_) => BakeConfig {
                    // 36u columns cleanly traverse 48° Oblivion house staircases within
                    // `max_step_up = 44u` and center cleanly inside narrow 72u doorways.
                    cell_size: 36.0,
                    min_headroom: 80.0,
                    max_columns: 12_288,
                    ..BakeConfig::default()
                },
                Space::World(_) => BakeConfig {
                    cell_size: 64.0,
                    min_headroom: 80.0,
                    max_columns: 3_072,
                    ..BakeConfig::default()
                },
            };
            let (mesh, baked_ms) = bake_from_phys(space, phys, lo, hi, config, exclude_refs);
            let spans = mesh.span_count();
            let edges = mesh.edge_count();
            let cols = mesh.column_count();
            let cs = mesh.config().cell_size;
            self.total_bakes = self.total_bakes.saturating_add(1);
            info!(
                "navmesh: baked {:?} ({} walkable spans, {} edges, {} cols, cs={:.0}, {:.1} ms)",
                key, spans, edges, cols, cs, baked_ms
            );
            let cached_mesh = (spans > 0 && edges > 0).then_some(mesh);
            self.entries.insert(
                key,
                CachedSpaceMesh {
                    mesh: cached_mesh,
                    refs_built: phys.refs_built,
                    travel_serial: phys.travel_serial,
                    loaded_cells_sig: chunk_cells_sig,
                    baked_ms,
                    last_used: now_tick,
                },
            );
            if matches!(key, NavCacheKey::ExteriorChunk { .. }) {
                self.evict_exterior_overflow();
            }
        } else if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = now_tick;
        }
        self.entries.get(&key).and_then(|c| c.mesh.as_ref())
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
    ///
    /// Long exterior routes (`> MAX_RUNTIME_EXTERIOR_RANGE`, `2400u`) strictly delegate
    /// macro-routing to `PGRD` + portals (preserving `--pilot-fast-travel` and multi-cell
    /// roads) and NEVER emit direct 2-point straight-line segments across unloaded terrain.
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
        // Case 1: Same space and within local bake range (all interiors + local exteriors <= 2400u).
        if from.space == goal.space
            && (matches!(from.space, Space::Interior(_)) || horiz <= MAX_RUNTIME_EXTERIOR_RANGE)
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

        // Case 2: Same space (long exterior > 2400u, or local fallback when RuntimeNavMesh failed):
        // Delegate macro-routing to PGRD. NEVER synthesize a direct 2-point straight line across
        // unloaded exterior terrain (`> MAX_RUNTIME_EXTERIOR_RANGE`).
        if from.space == goal.space {
            let mut macro_path = crate::pilot::route(grid, from, goal, params, nav)?;
            if let Some(leg0) = macro_path.legs.first_mut() {
                if let Some((idx, local_target)) = leg0
                    .points
                    .iter()
                    .enumerate()
                    .skip(1)
                    .take_while(|(_, p)| {
                        (p[0] - from.pos[0]).hypot(p[1] - from.pos[1]) <= 1_200.0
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

        // Case 3: Cross-space route (`from.space != goal.space`).
        // Prefer macro PGRD route to choose the optimal multi-space door sequence, then replace
        // Leg 0 (the currently loaded space with live collision) with our RuntimeNavMesh path
        // when Leg 0 is an interior or within local exterior range (`<= 2400u`).
        if let Ok(mut macro_path) = crate::pilot::route(grid, from, goal, params, nav) {
            if let Some(leg0) = macro_path.legs.first_mut() {
                if let Some(door_pos) = leg0.door.and_then(|d| d.door_at) {
                    let door_hd = (door_pos[0] - from.pos[0]).hypot(door_pos[1] - from.pos[1]);
                    if matches!(from.space, Space::Interior(_))
                        || door_hd <= MAX_RUNTIME_EXTERIOR_RANGE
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
        // so plan the portal door sequence directly over `grid.portal_edges`.
        // CRITICAL: Never emit a 2-point straight line across unloaded exterior terrain (> 2400u)!
        let door_chain = find_portal_chain(grid, nav, from, goal, params)
            .ok_or(PathError::Unreachable { expanded: 0 })?;
        let first_door = door_chain[0].1;
        let first_door_pos = first_door.door_at.ok_or(PathError::Unreachable { expanded: 0 })?;
        let leg0_hd = (first_door_pos[0] - from.pos[0]).hypot(first_door_pos[1] - from.pos[1]);
        let leg0_points = if matches!(from.space, Space::World(_))
            && leg0_hd > MAX_RUNTIME_EXTERIOR_RANGE
        {
            // Long exterior Leg 0 must have a real PGRD road route — never a straight line!
            let pgrd_leg = crate::pilot::route(
                grid,
                from,
                Place { space: from.space, pos: first_door_pos },
                params,
                nav,
            )?;
            pgrd_leg
                .legs
                .into_iter()
                .next()
                .map(|l| l.points)
                .ok_or(PathError::Unreachable { expanded: 0 })?
        } else {
            match self.route_in_space(
                from.space,
                from.pos,
                first_door_pos,
                phys,
                exclude_refs,
                30_000,
            ) {
                Ok(res) => res.points,
                Err(_) => {
                    if let Ok(pgrd_leg) = crate::pilot::route(
                        grid,
                        from,
                        Place { space: from.space, pos: first_door_pos },
                        params,
                        nav,
                    ) {
                        pgrd_leg
                            .legs
                            .into_iter()
                            .next()
                            .map(|l| l.points)
                            .unwrap_or_else(|| vec![from.pos, first_door_pos])
                    } else if leg0_hd <= 128.0 {
                        vec![from.pos, first_door_pos]
                    } else {
                        return Err(PathError::Unreachable { expanded: 0 });
                    }
                }
            }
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
            let (leg_end, next_door_opt) = if i + 1 < door_chain.len() {
                let next_door = door_chain[i + 1].1;
                let end_pos = next_door.door_at.unwrap_or(prev_door.arrival);
                (end_pos, Some(next_door))
            } else {
                (goal.pos, None)
            };
            let seg_hd = (leg_end[0] - prev_door.arrival[0]).hypot(leg_end[1] - prev_door.arrival[1]);
            // Route subsequent legs through PGRD whenever available; reject long exterior legs
            // (> 2400u) that lack a valid PGRD route instead of emitting a 2-point straight line!
            let pts = match crate::pilot::route(
                grid,
                Place { space: next_space, pos: prev_door.arrival },
                Place { space: next_space, pos: leg_end },
                params,
                nav,
            ) {
                Ok(p) if p.legs.len() == 1 => p.legs.into_iter().next().unwrap().points,
                _ if matches!(next_space, Space::World(_)) && seg_hd > MAX_RUNTIME_EXTERIOR_RANGE => {
                    return Err(PathError::Unreachable { expanded: 0 });
                }
                _ => {
                    if seg_hd > 1.0 {
                        vec![prev_door.arrival, leg_end]
                    } else {
                        vec![prev_door.arrival]
                    }
                }
            };
            legs.push(Leg {
                space: next_space,
                points: pts,
                corridor: Vec::new(),
                door: next_door_opt,
                door_stops: Vec::new(),
                hops: Vec::new(),
            });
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
        match space {
            Space::Interior(id) => self
                .entries
                .get(&NavCacheKey::Interior(id))
                .map(|c| c.baked_ms),
            Space::World(w) => self
                .entries
                .iter()
                .filter_map(|(k, c)| match *k {
                    NavCacheKey::ExteriorChunk { world, .. } if world == w => {
                        Some((c.last_used, c.baked_ms))
                    }
                    _ => None,
                })
                .max_by_key(|(used, _)| *used)
                .map(|(_, ms)| ms),
        }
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
