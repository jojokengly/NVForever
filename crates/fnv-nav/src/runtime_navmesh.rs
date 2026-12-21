//! Cell-local 2.5D Runtime NavMesh builder, incremental region re-baker,
//! A* pathfinder, and line-of-sight string-pulling smoother.
//!
//! Designed primarily for Native Oblivion (`T204`) where authored `PGRD` graphs
//! can be sparse, disconnected, or missing in interiors/exteriors, while remaining
//! completely headless, deterministic, and independent of Bevy.

use crate::path::{Leg, Path, PathError};
use crate::Space;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// Selectable navigation backend for Native Oblivion NPCs and Quest Pilot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OblivionNavMode {
    /// Faithful 2006 Oblivion `PGRD` waypoint routing (safe default & comparison baseline).
    #[default]
    ClassicPgrd,
    /// `PGRD` macro-routing + live physics obstacle avoidance, LOS string-pulling,
    /// and off-grid physics bridging.
    Hybrid,
    /// Cell-local 2.5D walkable NavMesh baked directly from live collision geometry,
    /// bridged across load doors via portal connectivity.
    RuntimeNavMesh,
}

impl OblivionNavMode {
    pub const ALL: [Self; 3] = [Self::ClassicPgrd, Self::Hybrid, Self::RuntimeNavMesh];

    /// CLI / env / INI canonical token (`classic`, `hybrid`, `navmesh`).
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::ClassicPgrd => "classic",
            Self::Hybrid => "hybrid",
            Self::RuntimeNavMesh => "navmesh",
        }
    }

    /// Telemetry route-source tag emitted in navigation logs.
    pub const fn source_tag(self) -> &'static str {
        match self {
            Self::ClassicPgrd => "classic_pgrd",
            Self::Hybrid => "hybrid",
            Self::RuntimeNavMesh => "runtime_navmesh",
        }
    }

    /// Human-readable label shown in `TES4F Features & Tweaks`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::ClassicPgrd => "Classic PGRD",
            Self::Hybrid => "Hybrid (PGRD + Physics)",
            Self::RuntimeNavMesh => "Runtime NavMesh",
        }
    }

    /// Compact u8 encoding for lock-free atomic storage.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::ClassicPgrd => 0,
            Self::Hybrid => 1,
            Self::RuntimeNavMesh => 2,
        }
    }

    /// Decode from u8 encoding (unknown values default to [`Self::ClassicPgrd`]).
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Hybrid,
            2 => Self::RuntimeNavMesh,
            _ => Self::ClassicPgrd,
        }
    }

    /// Parse from CLI flag, environment variable, or INI string (case-insensitive).
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "classic" | "classic_pgrd" | "classic-pgrd" | "pgrd" | "0" => Some(Self::ClassicPgrd),
            "hybrid" | "hybrid_pgrd" | "hybrid-pgrd" | "1" => Some(Self::Hybrid),
            "navmesh" | "runtime_navmesh" | "runtime-navmesh" | "runtime" | "2" => {
                Some(Self::RuntimeNavMesh)
            }
            _ => None,
        }
    }

    /// Cycle through all three modes by `delta` (`+1` next, `-1` previous).
    pub fn step(self, delta: i32) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0) as i32;
        Self::ALL[(idx + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// One vertical surface hit returned by a column sampler (e.g. Rapier `ray_all`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceHit {
    /// World-space Z coordinate of the hit surface (game units).
    pub z: f32,
    /// Upward Z component of the hit normal (`>= min_walkable_normal_z` => walkable floor).
    pub normal_z: f32,
    /// Whether this surface acts as a solid headroom/ceiling blocker for spans beneath it.
    pub solid: bool,
}

impl SurfaceHit {
    pub const fn new(z: f32, normal_z: f32) -> Self {
        Self {
            z,
            normal_z,
            solid: true,
        }
    }
}

/// Parameters controlling 2.5D runtime NavMesh baking and path queries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeConfig {
    /// Horizontal sample spacing in game units (default `48.0`, ~0.68 m).
    pub cell_size: f32,
    /// Maximum upward step height between neighboring spans (game units, default `44.0`,
    /// climbing 42° Oblivion staircases over a 48u column step while blocking 54u+ tables).
    pub max_step_up: f32,
    /// Maximum downward drop height between neighboring spans (game units, default `64.0`).
    pub max_drop_down: f32,
    /// Minimum clear vertical headroom above a walkable surface (game units, default `96.0`).
    pub min_headroom: f32,
    /// Minimum upward normal Z for a surface to be walkable (default `0.62`, ~51.7°).
    pub min_walkable_normal_z: f32,
    /// Vertical tolerance within which coplanar walkable hits in one column are merged.
    pub merge_z_eps: f32,
    /// Vertical tolerance under which a non-walkable bevel/curb directly above a floor is
    /// ignored instead of treated as a low ceiling.
    pub floor_bevel_eps: f32,
    /// Hard cap on sampled columns per bake to keep interior/exterior bakes fast.
    pub max_columns: usize,
    /// Primary horizontal snap radius when locating start/goal spans.
    pub snap_radius_horiz: f32,
    /// Preferred vertical snap band so multi-story actors snap to their own floor.
    pub snap_radius_vert: f32,
    /// Extended horizontal snap fallback when a point sits slightly outside sampled bounds.
    pub fallback_snap_radius_horiz: f32,
    /// Mild traversal cost multiplier for spans touching a missing/wall neighbor so actors
    /// naturally center themselves in hallways and doorways.
    pub wall_hug_penalty: f32,
}

impl Default for BakeConfig {
    fn default() -> Self {
        Self {
            cell_size: 48.0,
            max_step_up: 44.0,
            max_drop_down: 64.0,
            min_headroom: 96.0,
            min_walkable_normal_z: 0.62,
            merge_z_eps: 16.0,
            floor_bevel_eps: 8.0,
            max_columns: 4096,
            snap_radius_horiz: 384.0,
            snap_radius_vert: 112.0,
            fallback_snap_radius_horiz: 768.0,
            wall_hug_penalty: 1.18,
        }
    }
}

/// One walkable 2.5D span node in a [`RuntimeNavMesh`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavSpanNode {
    pub gx: i32,
    pub gy: i32,
    pub pos: [f32; 3],
    /// `0` = adjacent to a wall/void; `1` = all 4 cardinal neighbors walkable.
    pub clearance: u8,
    pub enabled: bool,
}

/// Result of a single-space [`RuntimeNavMesh::find_path`] query.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeNavPath {
    pub points: Vec<[f32; 3]>,
    pub length: f32,
    pub expanded: usize,
    pub start_snap: f32,
    pub goal_snap: f32,
    pub raw_node_count: usize,
}

/// Cached, deterministic 2.5D multi-level walkable navigation mesh for a single [`Space`].
#[derive(Clone, Debug)]
pub struct RuntimeNavMesh {
    space: Space,
    config: BakeConfig,
    origin_x: f32,
    origin_y: f32,
    width: i32,
    height: i32,
    z_min: f32,
    z_max: f32,
    columns: Vec<Vec<usize>>,
    nodes: Vec<NavSpanNode>,
    edges: Vec<Vec<(usize, f32)>>,
}

#[inline]
fn dist3(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

#[inline]
fn hdist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl RuntimeNavMesh {
    /// Bake a deterministic 2.5D walkable NavMesh over `[min_bounds, max_bounds]` by
    /// querying `sample_column(wx, wy, z_min, z_max)` for each grid column.
    pub fn bake(
        space: Space,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        config: BakeConfig,
        sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
    ) -> Self {
        Self::bake_with_edges(space, min_bounds, max_bounds, config, sample_column, |_, _| true)
    }

    /// Like [`Self::bake`], also consulting `edge_clear(u_pos, v_pos)` when linking
    /// neighboring spans so thin walls, closed secret doors, and railings narrower than
    /// `cell_size` are never stepped through.
    pub fn bake_with_edges(
        space: Space,
        min_bounds: [f32; 3],
        max_bounds: [f32; 3],
        mut config: BakeConfig,
        mut sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        mut edge_clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
    ) -> Self {
        config.cell_size = config.cell_size.max(8.0);
        config.max_columns = config.max_columns.max(16);

        let min_x = min_bounds[0].min(max_bounds[0]);
        let max_x = min_bounds[0].max(max_bounds[0]);
        let min_y = min_bounds[1].min(max_bounds[1]);
        let max_y = min_bounds[1].max(max_bounds[1]);
        let z_min = min_bounds[2].min(max_bounds[2]) - 64.0;
        let z_max = min_bounds[2].max(max_bounds[2]) + 256.0;

        let orig_cell_size = config.cell_size;
        let span_x = (max_x - min_x).max(config.cell_size);
        let span_y = (max_y - min_y).max(config.cell_size);
        let est_cols = ((span_x / config.cell_size).ceil() as usize + 1)
            .saturating_mul((span_y / config.cell_size).ceil() as usize + 1);
        if est_cols > config.max_columns {
            // Scale cell size gently so large cells remain bounded within `max_columns`.
            let scale = (est_cols as f32 / config.max_columns as f32).sqrt();
            config.cell_size = (config.cell_size * scale).ceil().max(config.cell_size);
        }
        // Keep 42° Oblivion staircases climbable if `cell_size` expanded past 48u.
        if config.cell_size > orig_cell_size && orig_cell_size > 0.0 {
            let ratio = config.cell_size / orig_cell_size;
            config.max_step_up = (config.max_step_up * ratio).min(72.0);
            config.max_drop_down = (config.max_drop_down * ratio).min(96.0);
        }

        let origin_x = (min_x / config.cell_size).floor() * config.cell_size;
        let origin_y = (min_y / config.cell_size).floor() * config.cell_size;
        let width = (((max_x - origin_x) / config.cell_size).ceil() as i32 + 1).max(1);
        let height = (((max_y - origin_y) / config.cell_size).ceil() as i32 + 1).max(1);
        let total_cols = (width as usize).saturating_mul(height as usize);

        let mut mesh = Self {
            space,
            config,
            origin_x,
            origin_y,
            width,
            height,
            z_min,
            z_max,
            columns: vec![Vec::new(); total_cols],
            nodes: Vec::with_capacity(total_cols),
            edges: Vec::with_capacity(total_cols),
        };

        for gy in 0..height {
            let wy = mesh.col_center_y(gy);
            for gx in 0..width {
                let wx = mesh.col_center_x(gx);
                let hits = sample_column(wx, wy, z_min, z_max);
                mesh.populate_column(gx, gy, wx, wy, hits);
            }
        }

        mesh.rebuild_edges_in_rect(0, 0, width - 1, height - 1, &mut edge_clear);
        mesh
    }

    pub fn space(&self) -> Space {
        self.space
    }

    pub fn config(&self) -> BakeConfig {
        self.config
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn span_count(&self) -> usize {
        self.nodes.iter().filter(|n| n.enabled).count()
    }

    pub fn edge_count(&self) -> usize {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.enabled)
            .map(|(i, _)| self.edges[i].len())
            .sum()
    }

    pub fn bounds_xy(&self) -> ([f32; 2], [f32; 2]) {
        (
            [self.origin_x, self.origin_y],
            [
                self.origin_x + self.width as f32 * self.config.cell_size,
                self.origin_y + self.height as f32 * self.config.cell_size,
            ],
        )
    }

    /// Returns `true` when world-space `(x, y)` lies within the baked grid rectangle
    /// (with `margin` tolerance).
    pub fn covers_xy(&self, pos: [f32; 3], margin: f32) -> bool {
        let (lo, hi) = self.bounds_xy();
        pos[0] >= lo[0] - margin
            && pos[0] <= hi[0] + margin
            && pos[1] >= lo[1] - margin
            && pos[1] <= hi[1] + margin
    }

    pub fn nodes(&self) -> &[NavSpanNode] {
        &self.nodes
    }

    #[inline]
    fn col_center_x(&self, gx: i32) -> f32 {
        self.origin_x + (gx as f32 + 0.5) * self.config.cell_size
    }

    #[inline]
    fn col_center_y(&self, gy: i32) -> f32 {
        self.origin_y + (gy as f32 + 0.5) * self.config.cell_size
    }

    #[inline]
    fn world_to_col(&self, x: f32, y: f32) -> (i32, i32) {
        (
            ((x - self.origin_x) / self.config.cell_size).floor() as i32,
            ((y - self.origin_y) / self.config.cell_size).floor() as i32,
        )
    }

    #[inline]
    fn col_index(&self, gx: i32, gy: i32) -> Option<usize> {
        if gx < 0 || gy < 0 || gx >= self.width || gy >= self.height {
            return None;
        }
        Some((gy as usize) * (self.width as usize) + (gx as usize))
    }

    /// Incrementally re-sample and re-link only the columns intersecting `[min_xy, max_xy]`
    /// (for example after a dynamic door or secret wall toggles collision).
    /// Returns the number of columns re-baked.
    pub fn rebake_region(
        &mut self,
        min_xy: [f32; 2],
        max_xy: [f32; 2],
        sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
    ) -> usize {
        self.rebake_region_with_edges(min_xy, max_xy, sample_column, |_, _| true)
    }

    /// Like [`Self::rebake_region`], also consulting `edge_clear(u_pos, v_pos)` for thin walls.
    pub fn rebake_region_with_edges(
        &mut self,
        min_xy: [f32; 2],
        max_xy: [f32; 2],
        mut sample_column: impl FnMut(f32, f32, f32, f32) -> Vec<SurfaceHit>,
        mut edge_clear: impl FnMut([f32; 3], [f32; 3]) -> bool,
    ) -> usize {
        let lo_x = min_xy[0].min(max_xy[0]);
        let hi_x = min_xy[0].max(max_xy[0]);
        let lo_y = min_xy[1].min(max_xy[1]);
        let hi_y = min_xy[1].max(max_xy[1]);

        let (gx0, gy0) = self.world_to_col(lo_x, lo_y);
        let (gx1, gy1) = self.world_to_col(hi_x, hi_y);
        let gx_min = gx0.clamp(0, self.width - 1);
        let gx_max = gx1.clamp(0, self.width - 1);
        let gy_min = gy0.clamp(0, self.height - 1);
        let gy_max = gy1.clamp(0, self.height - 1);
        if gx0 > self.width - 1 || gx1 < 0 || gy0 > self.height - 1 || gy1 < 0 {
            return 0;
        }

        let mut rebaked = 0usize;
        for gy in gy_min..=gy_max {
            let wy = self.col_center_y(gy);
            for gx in gx_min..=gx_max {
                let Some(ci) = self.col_index(gx, gy) else {
                    continue;
                };
                for old in self.columns[ci].drain(..) {
                    self.nodes[old].enabled = false;
                    self.edges[old].clear();
                }
                let wx = self.col_center_x(gx);
                let hits = sample_column(wx, wy, self.z_min, self.z_max);
                self.populate_column(gx, gy, wx, wy, hits);
                rebaked += 1;
            }
        }

        // Re-link the modified box plus a 1-column halo so neighbor edges stay symmetric/accurate.
        let r_x0 = (gx_min - 1).max(0);
        let r_y0 = (gy_min - 1).max(0);
        let r_x1 = (gx_max + 1).min(self.width - 1);
        let r_y1 = (gy_max + 1).min(self.height - 1);
        self.rebuild_edges_in_rect(r_x0, r_y0, r_x1, r_y1, &mut edge_clear);
        rebaked
    }

    fn populate_column(
        &mut self,
        gx: i32,
        gy: i32,
        wx: f32,
        wy: f32,
        mut hits: Vec<SurfaceHit>,
    ) {
        hits.retain(|h| h.z.is_finite() && h.normal_z.is_finite());
        // Sort descending in Z (highest hit first) for exact top-down headroom tracking.
        hits.sort_by(|a, b| {
            b.z.total_cmp(&a.z)
                .then_with(|| b.normal_z.total_cmp(&a.normal_z))
        });

        let mut accepted_zs: Vec<f32> = Vec::new();
        let mut ceiling_z: Option<f32> = None;

        for hit in hits {
            let walkable = hit.normal_z >= self.config.min_walkable_normal_z;
            if walkable {
                // Ignore near-coplanar duplicate hits on the same floor tile.
                if accepted_zs
                    .last()
                    .is_some_and(|&prev| (prev - hit.z).abs() <= self.config.merge_z_eps)
                {
                    continue;
                }
                let blocked_headroom = ceiling_z.is_some_and(|cz| {
                    let gap = cz - hit.z;
                    gap >= self.config.floor_bevel_eps && gap < self.config.min_headroom
                });
                if !blocked_headroom {
                    accepted_zs.push(hit.z);
                }
                if hit.solid {
                    ceiling_z = Some(hit.z);
                }
            } else if hit.solid {
                ceiling_z = Some(hit.z);
            }
        }

        // Store spans ascending by Z for predictable inspection and lookup.
        accepted_zs.reverse();
        let Some(ci) = self.col_index(gx, gy) else {
            return;
        };
        let mut col_ids = Vec::with_capacity(accepted_zs.len());
        for z in accepted_zs {
            let id = self.nodes.len();
            self.nodes.push(NavSpanNode {
                gx,
                gy,
                pos: [wx, wy, z],
                clearance: 0,
                enabled: true,
            });
            self.edges.push(Vec::new());
            col_ids.push(id);
        }
        self.columns[ci] = col_ids;
    }

    fn compatible_step(&self, z_from: f32, z_to: f32) -> bool {
        let dz = z_to - z_from;
        dz <= self.config.max_step_up && -dz <= self.config.max_drop_down
    }

    fn column_has_compatible(&self, gx: i32, gy: i32, z_ref: f32) -> bool {
        let Some(ci) = self.col_index(gx, gy) else {
            return false;
        };
        self.columns[ci].iter().any(|&nid| {
            let n = self.nodes[nid];
            n.enabled && self.compatible_step(z_ref, n.pos[2]) && self.compatible_step(n.pos[2], z_ref)
        })
    }

    fn rebuild_edges_in_rect(
        &mut self,
        gx0: i32,
        gy0: i32,
        gx1: i32,
        gy1: i32,
        edge_clear: &mut impl FnMut([f32; 3], [f32; 3]) -> bool,
    ) {
        const CARDINALS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        const DIAGONALS: [(i32, i32); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];

        // First pass: build directed connectivity and compute cardinal clearance per node.
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                let Some(ci) = self.col_index(gx, gy) else {
                    continue;
                };
                let span_ids = self.columns[ci].clone();
                for u in span_ids {
                    if !self.nodes[u].enabled {
                        continue;
                    }
                    let u_pos = self.nodes[u].pos;
                    let mut adj: Vec<(usize, f32)> = Vec::new();
                    let mut cardinal_links = 0u8;

                    for (dx, dy) in CARDINALS {
                        let nx = gx + dx;
                        let ny = gy + dy;
                        let Some(nci) = self.col_index(nx, ny) else {
                            continue;
                        };
                        let mut best_v: Option<(usize, f32)> = None;
                        for &v in &self.columns[nci] {
                            let vn = self.nodes[v];
                            if !vn.enabled || !self.compatible_step(u_pos[2], vn.pos[2]) {
                                continue;
                            }
                            let dz = (vn.pos[2] - u_pos[2]).abs();
                            if best_v.is_none_or(|(_, bdz)| dz < bdz) {
                                best_v = Some((v, dz));
                            }
                        }
                        if let Some((v, _)) = best_v {
                            let v_pos = self.nodes[v].pos;
                            if edge_clear(u_pos, v_pos) {
                                adj.push((v, dist3(u_pos, v_pos)));
                                cardinal_links += 1;
                            }
                        }
                    }

                    for (dx, dy) in DIAGONALS {
                        let nx = gx + dx;
                        let ny = gy + dy;
                        let Some(nci) = self.col_index(nx, ny) else {
                            continue;
                        };
                        // Prevent diagonal corner-cutting around solid walls/pillars:
                        // both orthogonal intermediate cells must also have compatible walkable spans.
                        if !self.column_has_compatible(gx + dx, gy, u_pos[2])
                            || !self.column_has_compatible(gx, gy + dy, u_pos[2])
                        {
                            continue;
                        }
                        let mut best_v: Option<(usize, f32)> = None;
                        for &v in &self.columns[nci] {
                            let vn = self.nodes[v];
                            if !vn.enabled || !self.compatible_step(u_pos[2], vn.pos[2]) {
                                continue;
                            }
                            let dz = (vn.pos[2] - u_pos[2]).abs();
                            if best_v.is_none_or(|(_, bdz)| dz < bdz) {
                                best_v = Some((v, dz));
                            }
                        }
                        if let Some((v, _)) = best_v {
                            let v_pos = self.nodes[v].pos;
                            if self.column_has_compatible(gx + dx, gy, v_pos[2])
                                && self.column_has_compatible(gx, gy + dy, v_pos[2])
                                && edge_clear(u_pos, v_pos)
                            {
                                adj.push((v, dist3(u_pos, v_pos)));
                            }
                        }
                    }

                    self.nodes[u].clearance = u8::from(cardinal_links == 4);
                    self.edges[u] = adj;
                }
            }
        }
    }

    /// Snap a world-space point to the nearest walkable span node, preferring connected
    /// spans on the same vertical level (`|dz| <= snap_radius_vert`) so isolated clutter
    /// or alcove spans never strand a start/goal query.
    pub fn snap_node(&self, pos: [f32; 3]) -> Option<usize> {
        if !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        self.snap_within(pos, self.config.snap_radius_horiz, self.config.snap_radius_vert, true)
            .or_else(|| {
                self.snap_within(
                    pos,
                    self.config.snap_radius_horiz,
                    self.config.snap_radius_vert,
                    false,
                )
            })
            .or_else(|| self.snap_within(pos, self.config.snap_radius_horiz, f32::INFINITY, true))
            .or_else(|| {
                self.snap_within(
                    pos,
                    self.config.fallback_snap_radius_horiz,
                    self.config.snap_radius_vert * 2.0,
                    true,
                )
            })
            .or_else(|| {
                self.snap_within(pos, self.config.fallback_snap_radius_horiz, f32::INFINITY, true)
            })
            .or_else(|| {
                self.snap_within(pos, self.config.fallback_snap_radius_horiz, f32::INFINITY, false)
            })
    }

    fn snap_within(
        &self,
        pos: [f32; 3],
        max_horiz: f32,
        max_vert: f32,
        require_connected: bool,
    ) -> Option<usize> {
        let (cx, cy) = self.world_to_col(pos[0], pos[1]);
        let r_cols = (max_horiz / self.config.cell_size).ceil() as i32 + 1;
        let x0 = (cx - r_cols).max(0);
        let x1 = (cx + r_cols).min(self.width - 1);
        let y0 = (cy - r_cols).max(0);
        let y1 = (cy + r_cols).min(self.height - 1);
        if x0 > x1 || y0 > y1 {
            return None;
        }

        let mut best: Option<(usize, f32)> = None;
        for gy in y0..=y1 {
            for gx in x0..=x1 {
                let Some(ci) = self.col_index(gx, gy) else {
                    continue;
                };
                for &nid in &self.columns[ci] {
                    let n = self.nodes[nid];
                    if !n.enabled {
                        continue;
                    }
                    if require_connected && self.edges[nid].is_empty() {
                        continue;
                    }
                    let hd = hdist(pos, n.pos);
                    let dz = (n.pos[2] - pos[2]).abs();
                    if hd > max_horiz || dz > max_vert {
                        continue;
                    }
                    // Strongly weight vertical separation so multi-story interiors snap to
                    // the actor's own floor rather than the balcony above or cellar below.
                    let score = hd + dz * 2.5;
                    if best.is_none_or(|(_, bs)| score < bs) {
                        best = Some((nid, score));
                    }
                }
            }
        }
        best.map(|(id, _)| id)
    }

    /// Find a smoothed 3D path from `from` to `to` over this baked NavMesh.
    ///
    /// `segment_clear(a, b)` is consulted during funnel/string-pulling smoothing so chords
    /// never cut through obstacles, pillars, or doorways. Pass `|_, _| true` when only
    /// grid-walkability continuity is needed.
    pub fn find_path(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        max_expanded: usize,
        segment_clear: impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> Result<RuntimeNavPath, PathError> {
        let start = self.snap_node(from).ok_or(PathError::NoTriangle {
            which: "start",
            at: from,
        })?;
        let goal = self.snap_node(to).ok_or(PathError::NoTriangle {
            which: "goal",
            at: to,
        })?;
        let start_snap = dist3(from, self.nodes[start].pos);
        let goal_snap = dist3(to, self.nodes[goal].pos);

        if start == goal {
            let mut pts = vec![from];
            if dist3(from, to) > 1.0 {
                pts.push(to);
            }
            let length = pts.windows(2).map(|w| dist3(w[0], w[1])).sum();
            return Ok(RuntimeNavPath {
                points: pts,
                length,
                expanded: 0,
                start_snap,
                goal_snap,
                raw_node_count: 1,
            });
        }

        let goal_pos = self.nodes[goal].pos;
        let to_fixed = |v: f32| (v * 16.0).max(0.0) as u64;

        let mut heap: BinaryHeap<Reverse<(u64, u64, usize)>> = BinaryHeap::new();
        let mut best_g: HashMap<usize, u64> = HashMap::new();
        let mut parent: HashMap<usize, usize> = HashMap::new();
        let mut closed: HashMap<usize, bool> = HashMap::new();

        best_g.insert(start, 0);
        heap.push(Reverse((to_fixed(dist3(self.nodes[start].pos, goal_pos)), 0, start)));

        let mut expanded = 0usize;
        let mut reached = false;
        while let Some(Reverse((_, g, u))) = heap.pop() {
            if closed.insert(u, true).is_some() {
                continue;
            }
            if u == goal {
                reached = true;
                break;
            }
            expanded += 1;
            if expanded > max_expanded {
                return Err(PathError::TooFar { expanded });
            }
            for &(v, base_cost) in &self.edges[u] {
                if closed.contains_key(&v) || !self.nodes[v].enabled {
                    continue;
                }
                let mult = if self.nodes[v].clearance == 0 {
                    self.config.wall_hug_penalty
                } else {
                    1.0
                };
                let step_cost = to_fixed(base_cost * mult).max(1);
                let ng = g.saturating_add(step_cost);
                if best_g.get(&v).is_none_or(|&old| ng < old) {
                    best_g.insert(v, ng);
                    parent.insert(v, u);
                    let h = to_fixed(dist3(self.nodes[v].pos, goal_pos));
                    heap.push(Reverse((ng.saturating_add(h), ng, v)));
                }
            }
        }

        if !reached {
            return Err(PathError::Unreachable { expanded });
        }

        let mut chain = Vec::new();
        let mut cur = goal;
        chain.push(cur);
        while cur != start {
            cur = *parent.get(&cur).ok_or(PathError::Unreachable { expanded })?;
            chain.push(cur);
        }
        chain.reverse();
        let raw_node_count = chain.len();

        let smoothed_nodes = self.smooth_span_chain(&chain, &segment_clear);
        let mut points = Vec::with_capacity(smoothed_nodes.len() + 2);
        points.push(from);
        for &nid in &smoothed_nodes {
            let p = self.nodes[nid].pos;
            if points.last().is_none_or(|&last| dist3(last, p) > 6.0) {
                points.push(p);
            }
        }
        if points.last().is_none_or(|&last| dist3(last, to) > 6.0) {
            points.push(to);
        }
        // Final endpoint shortcut if `from` -> `points[2]` is completely walkable & clear.
        if points.len() >= 3
            && self.grid_line_walkable(points[0], points[2])
            && segment_clear(points[0], points[2])
        {
            points.remove(1);
        }
        if points.len() >= 3 {
            let n = points.len();
            if self.grid_line_walkable(points[n - 3], points[n - 1])
                && segment_clear(points[n - 3], points[n - 1])
            {
                points.remove(n - 2);
            }
        }

        let length = points.windows(2).map(|w| dist3(w[0], w[1])).sum();
        Ok(RuntimeNavPath {
            points,
            length,
            expanded,
            start_snap,
            goal_snap,
            raw_node_count,
        })
    }

    /// Convert a [`RuntimeNavPath`] into a standard single-leg [`Path`] usable by [`crate::Follower`].
    pub fn to_nav_path(&self, res: RuntimeNavPath) -> Path {
        Path {
            legs: vec![Leg {
                space: self.space,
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
        }
    }

    /// Greedy string-pulling smoother over the A* node chain: skips redundant grid steps
    /// whenever the chord stays strictly on continuous walkable spans AND `segment_clear` holds.
    fn smooth_span_chain(
        &self,
        chain: &[usize],
        segment_clear: &impl Fn([f32; 3], [f32; 3]) -> bool,
    ) -> Vec<usize> {
        if chain.len() <= 2 {
            return chain.to_vec();
        }
        let mut out = Vec::with_capacity(chain.len());
        let mut anchor = 0usize;
        out.push(chain[anchor]);
        while anchor + 1 < chain.len() {
            let a_pos = self.nodes[chain[anchor]].pos;
            let mut farthest = anchor + 1;
            // Limit lookahead window so smoothing stays O(N) even on long paths.
            let max_j = (anchor + 24).min(chain.len() - 1);
            for j in (anchor + 2..=max_j).rev() {
                let b_pos = self.nodes[chain[j]].pos;
                if self.grid_line_walkable(a_pos, b_pos) && segment_clear(a_pos, b_pos) {
                    farthest = j;
                    break;
                }
            }
            out.push(chain[farthest]);
            anchor = farthest;
        }
        out
    }

    /// Supercover-style grid walk verifying that every sampled point along the chord `[a, b]`
    /// stays over a continuous, step-compatible walkable span with wall clearance.
    pub fn grid_line_walkable(&self, a: [f32; 3], b: [f32; 3]) -> bool {
        let hd = hdist(a, b);
        if !hd.is_finite() {
            return false;
        }
        if hd <= self.config.cell_size * 0.5 {
            return (b[2] - a[2]) <= self.config.max_step_up
                && (a[2] - b[2]) <= self.config.max_drop_down;
        }
        let step_dist = (self.config.cell_size * 0.45).max(12.0);
        let steps = (hd / step_dist).ceil() as usize;
        let mut prev_z = a[2];
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let px = a[0] + (b[0] - a[0]) * t;
            let py = a[1] + (b[1] - a[1]) * t;
            let (gx, gy) = self.world_to_col(px, py);
            let Some(ci) = self.col_index(gx, gy) else {
                return false;
            };
            // Find a span in `(gx, gy)` compatible with `prev_z`.
            let found_z = self.columns[ci]
                .iter()
                .filter_map(|&nid| {
                    let n = self.nodes[nid];
                    if n.enabled && self.compatible_step(prev_z, n.pos[2]) {
                        Some(n.pos[2])
                    } else {
                        None
                    }
                })
                .min_by(|za, zb| (za - prev_z).abs().total_cmp(&(zb - prev_z).abs()));
            let Some(next_z) = found_z else {
                return false;
            };
            prev_z = next_z;
        }
        (prev_z - b[2]).abs() <= self.config.max_drop_down
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oblivion_nav_mode_parsing_and_cycling() {
        assert_eq!(OblivionNavMode::default(), OblivionNavMode::ClassicPgrd);
        assert_eq!(OblivionNavMode::from_u8(99), OblivionNavMode::ClassicPgrd);
        assert_eq!(OblivionNavMode::parse_str("classic"), Some(OblivionNavMode::ClassicPgrd));
        assert_eq!(OblivionNavMode::parse_str("HYBRID"), Some(OblivionNavMode::Hybrid));
        assert_eq!(OblivionNavMode::parse_str("navmesh"), Some(OblivionNavMode::RuntimeNavMesh));
        assert_eq!(OblivionNavMode::parse_str("runtime-navmesh"), Some(OblivionNavMode::RuntimeNavMesh));
        assert_eq!(OblivionNavMode::parse_str("bogus"), None);

        let m = OblivionNavMode::ClassicPgrd;
        assert_eq!(m.step(1), OblivionNavMode::Hybrid);
        assert_eq!(m.step(2), OblivionNavMode::RuntimeNavMesh);
        assert_eq!(m.step(3), OblivionNavMode::ClassicPgrd);
        assert_eq!(m.step(-1), OblivionNavMode::RuntimeNavMesh);
        for mode in OblivionNavMode::ALL {
            assert_eq!(OblivionNavMode::from_u8(mode.to_u8()), mode);
            assert_eq!(OblivionNavMode::parse_str(mode.cli_name()), Some(mode));
        }
    }

    #[test]
    fn multi_level_stairs_and_balcony_route_without_flattening() {
        // Synthetic 2-story interior:
        // - Ground floor at z=0 over x in [0, 480], y in [0, 384]
        // - Upper balcony at z=160 over x in [240, 480], y in [0, 384] (overlaps ground floor!)
        // - Staircase along y in [288, 384], x in [48, 288] rising smoothly from z=0 to z=160
        let space = Space::Interior(0x1001);
        let cfg = BakeConfig {
            cell_size: 48.0,
            ..Default::default()
        };
        let mesh = RuntimeNavMesh::bake(space, [0.0, 0.0, 0.0], [480.0, 384.0, 200.0], cfg, |x, y, _, _| {
            let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
            // Upper balcony (160u above ground floor => headroom 160 >= 96, so BOTH floors stay walkable!)
            if x >= 240.0 && y <= 384.0 {
                hits.push(SurfaceHit::new(160.0, 1.0));
                hits.push(SurfaceHit::new(156.0, -1.0)); // underside of balcony
            }
            // Stair ramp along y >= 288 from x=48 (z=0) to x=240 (z=160)
            if y >= 288.0 && (48.0..=240.0).contains(&x) {
                let t = ((x - 48.0) / (240.0 - 48.0)).clamp(0.0, 1.0);
                let z = t * 160.0;
                hits.push(SurfaceHit::new(z, 0.8));
            }
            hits
        });

        // Must have multiple spans stacked vertically in the balcony overlap zone!
        let stacked_cols = (0..mesh.width)
            .flat_map(|gx| (0..mesh.height).map(move |gy| (gx, gy)))
            .filter(|&(gx, gy)| {
                mesh.col_index(gx, gy)
                    .is_some_and(|ci| mesh.columns[ci].len() >= 2)
            })
            .count();
        assert!(stacked_cols > 0, "expected 2.5D stacked multi-level spans under balcony");

        // Route from ground floor directly under the balcony (x=384, y=96, z=0)
        // UP the stairs to the upper balcony directly above it (x=384, y=96, z=160)!
        let start = [384.0, 96.0, 0.0];
        let goal = [384.0, 96.0, 160.0];
        let path = mesh
            .find_path(start, goal, 50_000, |_, _| true)
            .expect("2.5D runtime navmesh must route up stairs to overlapping upper floor");
        assert!(path.points.len() >= 3, "must travel via stairs, not teleport straight up: {:?}", path.points);
        assert!(
            path.points.iter().any(|p| p[1] >= 260.0),
            "path must visit the northern staircase (y >= 260): {:?}",
            path.points
        );
        assert!((path.points.first().unwrap()[2] - 0.0).abs() < 1.0);
        assert!((path.points.last().unwrap()[2] - 160.0).abs() < 1.0);
    }

    #[test]
    fn pillar_narrow_doorway_and_dynamic_secret_wall_rebake() {
        // Synthetic hall x in [0, 480], y in [0, 288], split at x in [216, 264] by a wall
        // with a narrow doorway at y in [120, 168] (48u wide) initially BLOCKED by a secret wall.
        let space = Space::Interior(0x2002);
        let cfg = BakeConfig {
            cell_size: 48.0,
            ..Default::default()
        };
        let sampler = |wall_closed: bool| {
            move |x: f32, y: f32, _: f32, _: f32| -> Vec<SurfaceHit> {
                let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
                // Solid center pillar at x in [96, 144], y in [96, 192]
                if (96.0..=144.0).contains(&x) && (96.0..=192.0).contains(&y) {
                    hits.push(SurfaceHit::new(180.0, 0.0)); // tall vertical pillar blocker
                    hits.push(SurfaceHit::new(60.0, 0.0)); // low headroom blocker
                }
                // Dividing wall at x in [216, 264]
                if (216.0..=264.0).contains(&x) {
                    let in_doorway = (120.0..=168.0).contains(&y);
                    if !in_doorway || wall_closed {
                        hits.push(SurfaceHit::new(180.0, 0.0));
                        hits.push(SurfaceHit::new(60.0, 0.0));
                    }
                }
                hits
            }
        };

        let mut mesh = RuntimeNavMesh::bake(
            space,
            [0.0, 0.0, 0.0],
            [480.0, 288.0, 200.0],
            cfg,
            sampler(true),
        );

        let start = [48.0, 144.0, 0.0];
        let goal = [420.0, 144.0, 0.0];
        // While the secret wall is closed, crossing the dividing wall must be Unreachable.
        assert!(matches!(
            mesh.find_path(start, goal, 10_000, |_, _| true),
            Err(PathError::Unreachable { .. })
        ));

        // Incrementally rebake ONLY the doorway region when the secret wall opens!
        let rebaked = mesh.rebake_region([192.0, 96.0], [288.0, 192.0], sampler(false));
        assert!(rebaked > 0 && rebaked < mesh.column_count());

        // Now routing must succeed, detouring around the pillar AND passing cleanly through the doorway!
        let path = mesh
            .find_path(start, goal, 10_000, |a, b| {
                // Reject chords that cross through the pillar box [96..144, 96..192].
                let steps = 8;
                for i in 1..steps {
                    let t = i as f32 / steps as f32;
                    let px = a[0] + (b[0] - a[0]) * t;
                    let py = a[1] + (b[1] - a[1]) * t;
                    if (96.0..=144.0).contains(&px) && (96.0..=192.0).contains(&py) {
                        return false;
                    }
                }
                true
            })
            .expect("opened secret doorway must become immediately pathable after rebake");
        assert!(path.points.len() >= 3, "path must go around pillar and through doorway");
        assert!(
            path.points.iter().all(|p| !((96.0..=144.0).contains(&p[0]) && (96.0..=192.0).contains(&p[1]))),
            "no waypoint may sit inside the solid pillar: {:?}",
            path.points
        );
    }

    #[test]
    fn low_table_headroom_excluded_and_string_pulling_removes_zigzag() {
        let space = Space::Interior(0x3003);
        let cfg = BakeConfig {
            cell_size: 48.0,
            ..Default::default()
        };
        // Open room with a table (z=54 top, z=50 underside -> only 50u headroom under it < 96u)
        // Top of table at z=54 is > max_step_up (44u) from floor z=0, so actor walks AROUND it!
        let mesh = RuntimeNavMesh::bake(space, [0.0, 0.0, 0.0], [480.0, 288.0, 128.0], cfg, |x, y, _, _| {
            let mut hits = vec![SurfaceHit::new(0.0, 1.0)];
            if (192.0..=288.0).contains(&x) && (96.0..=192.0).contains(&y) {
                hits.push(SurfaceHit::new(54.0, 1.0));
                hits.push(SurfaceHit::new(50.0, -1.0));
            }
            hits
        });

        // Straight open path along y=24 should string-pull to just 2 points (start -> goal)!
        let straight = mesh
            .find_path([24.0, 24.0, 0.0], [456.0, 24.0, 0.0], 10_000, |_, _| true)
            .expect("open hall path");
        assert_eq!(
            straight.points.len(),
            2,
            "string-pulling should collapse collinear open hall into 2 points, got {:?}",
            straight.points
        );

        // Path directly across the table must route cleanly around it (never climbing 48u > max_step_up).
        let around = mesh
            .find_path([48.0, 144.0, 0.0], [432.0, 144.0, 0.0], 10_000, |_, _| true)
            .expect("path around table");
        assert!(
            around.points.iter().all(|p| p[2] < 10.0),
            "must walk around table on floor z=0, not climb onto z=48 table: {:?}",
            around.points
        );
    }
}
