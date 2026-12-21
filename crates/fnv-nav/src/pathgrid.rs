//! TES4 point navigation. Keep point indices separate from NAVM triangle IDs.
use crate::{
    graph::{door_lock, DoorEdge},
    Leg, NavGraph, Path, PathError, PathParams, Place, Space,
};
use fnv_esm::{LoadOrder, Schema};
use fnv_world::{
    fields::{winner, Fields},
    pathgrid::PathGrid,
    WorldIndex,
};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

type Pos = [f32; 3];
fn distance(a: Pos, b: Pos) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}
fn bucket(p: Place) -> (Space, i32, i32) {
    (
        p.space,
        (p.pos[0] / 512.).floor() as i32,
        (p.pos[1] / 512.).floor() as i32,
    )
}

#[derive(Default)]
pub struct PathGrids {
    nodes: Vec<Place>,
    edges: Vec<Vec<usize>>,
    buckets: HashMap<(Space, i32, i32), Vec<usize>>,
    doors: HashMap<usize, Vec<DoorEdge>>,
    transitions: HashMap<Space, Vec<(Place, Space, DoorEdge)>>,
    seams: usize,
}

impl PathGrids {
    pub fn enabled_points(&self) -> impl Iterator<Item = Place> + '_ {
        self.buckets.values().flatten().map(|&i| self.nodes[i])
    }
    fn assemble(grids: BTreeMap<u32, PathGrid>, space: impl Fn(u32) -> Option<Space>) -> Self {
        let mut g = Self::default();
        let mut links = Vec::new();
        for (cell, grid) in grids {
            let Some(space) = space(cell) else { continue };
            let base = g.nodes.len();
            for (i, pt) in grid.points.iter().enumerate() {
                let p = Place { space, pos: pt.pos };
                g.nodes.push(p);
                g.edges.push(Vec::new());
                if !pt.enabled || !pt.pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD) {
                    continue;
                }
                g.buckets.entry(bucket(p)).or_default().push(base + i);
                for &j in &grid.adjacency[i] {
                    if grid.points[j as usize].enabled {
                        g.edges[base + i].push(base + j as usize);
                    }
                }
            }
            if matches!(space, Space::World(_)) {
                for link in grid.inter_cell {
                    links.push((
                        base + link.point_index as usize,
                        Place {
                            space,
                            pos: link.target_pos,
                        },
                        base..g.nodes.len(),
                    ));
                }
            }
        }
        for (i, p, own) in links {
            if let Some(j) = g.nearest(p, 16., |j| !own.contains(&j)) {
                g.edges[i].push(j);
                g.seams += 1;
            }
        }
        g
    }
    fn nearest(&self, p: Place, r: f32, accept: impl Fn(usize) -> bool) -> Option<usize> {
        if !p.pos.iter().all(|v| v.abs() < crate::graph::MAX_COORD) {
            return None;
        }
        let (s, x, y) = bucket(p);
        let span = (r / 512.).ceil().max(1.) as i32;
        let mut best = None;
        let mut d = r;
        for a in x - span..=x + span {
            for b in y - span..=y + span {
                for &i in self.buckets.get(&(s, a, b)).into_iter().flatten() {
                    let next = distance(self.nodes[i].pos, p.pos);
                    if next <= d && accept(i) {
                        best = Some(i);
                        d = next
                    }
                }
            }
        }
        best
    }
    /// Join two existing path points for an authored off-grid traversal.
    /// Refuse stale coordinates instead of attaching to arbitrary nearby nodes.
    pub fn link_points(&mut self, a: Place, b: Place) -> bool {
        if a.space != b.space {
            return false;
        }
        let (Some(i), Some(j)) = (self.nearest(a, 1., |_| true), self.nearest(b, 1., |_| true))
        else {
            return false;
        };
        if i == j {
            return false;
        }
        for (from, to) in [(i, j), (j, i)] {
            if !self.edges[from].contains(&to) {
                self.edges[from].push(to);
            }
        }
        true
    }

    fn connect(&mut self, source: Place, dest: Place, mut door: DoorEdge) {
        self.transitions
            .entry(source.space)
            .or_default()
            .push((source, dest.space, door));
        let Some(a) = self
            .nearest(source, 512., |_| true)
            .or_else(|| self.nearest(source, 1024., |_| true))
        else {
            return;
        };
        let Some(b) = self
            .nearest(dest, 512., |_| true)
            .or_else(|| self.nearest(dest, 1024., |_| true))
        else {
            return;
        };
        door.to = b as u32;
        self.doors.entry(a).or_default().push(door);
    }
    pub fn load(lo: &LoadOrder, schema: &Schema, ix: &WorldIndex, nav: &mut NavGraph) -> Self {
        let space = |id| {
            let c = ix.cells.get(&id)?;
            Some(c.world.map_or(Space::Interior(id), Space::World))
        };
        let mut g = Self::assemble(PathGrid::from_load_order(lo), space);
        for (&id, e) in &ix.refs {
            if &e.sig != b"REFR" {
                continue;
            }
            let Some((pi, rec)) = winner(lo, id) else {
                continue;
            };
            let Ok(f) = Fields::new(rec, pi, schema) else {
                continue;
            };
            // TES4 XTEL lacks the later games' trailing flags.
            let Some(x) = f.raw(b"XTEL").map(|s| &s.data).filter(|x| x.len() >= 28) else {
                continue;
            };
            let Some(to) = lo.to_global(pi, u32::from_le_bytes(x[..4].try_into().unwrap())) else {
                continue;
            };
            let Some(target) = ix.refs.get(&to).and_then(|r| space(r.cell)) else {
                continue;
            };
            let Some(source) = space(e.cell) else {
                continue;
            };
            let Some(pl) = fnv_world::placed::placement(lo, schema, id).filter(|p| !p.deleted())
            else {
                continue;
            };
            let val = |i: usize| f32::from_le_bytes(x[i..i + 4].try_into().unwrap());
            let arrival = [val(4), val(8), val(12)];
            g.connect(
                Place {
                    space: source,
                    pos: pl.position,
                },
                Place {
                    space: target,
                    pos: arrival,
                },
                DoorEdge {
                    door: id,
                    to_door: to,
                    arrival,
                    arrival_heading: val(24),
                    to: 0,
                    door_at: Some(pl.position),
                },
            );
            if let Some(lock) = door_lock(lo, schema, id) {
                nav.door_locks.insert(id, lock);
            }
        }
        g
    }
    pub fn summary(&self) -> String {
        format!(
            "nav: TES4 PGRD {} points, {} inter-cell links, {} load doors",
            self.nodes.len(),
            self.seams,
            self.doors.values().map(Vec::len).sum::<usize>()
        )
    }

    fn allowed(d: &DoorEdge, p: &PathParams, nav: &NavGraph) -> bool {
        if !p.doors
            || !p.opens_doors
            || p.refused_doors.contains(&d.door)
            || (!p.through_disabled && nav.disabled_doors.contains(&d.door))
        {
            return false;
        }
        if !p.open_locked
            && !p.owned_doors.contains(&d.door)
            && nav
                .door_locks
                .get(&d.door)
                .is_some_and(|l| !l.key.is_some_and(|k| p.keys.contains(&k)))
        {
            return false;
        }
        true
    }

    /// Directed, usable load transitions at authored positions, even without snapped endpoints.
    pub fn portals<'a>(
        &'a self,
        p: &'a PathParams,
        nav: &'a NavGraph,
    ) -> impl Iterator<Item = (Place, Space, u32)> + 'a {
        self.transitions
            .values()
            .flatten()
            .filter(move |(_, _, d)| Self::allowed(d, p, nav))
            .map(|&(src, dst, d)| (src, dst, d.door))
    }

    /// Directed, usable load door edges `(from_space, to_space, DoorEdge)` for cross-space
    /// portal planning in `Hybrid` and `RuntimeNavMesh` modes.
    pub fn portal_edges<'a>(
        &'a self,
        p: &'a PathParams,
        nav: &'a NavGraph,
    ) -> impl Iterator<Item = (Space, Space, DoorEdge)> + 'a {
        self.transitions
            .values()
            .flatten()
            .filter(move |(_, _, d)| Self::allowed(d, p, nav))
            .map(|&(src, dst, d)| (src.space, dst, d))
    }

    /// Only inspect XTELs leaving the space currently being expanded.
    pub fn outgoing<'a>(
        &'a self,
        space: Space,
        p: &'a PathParams,
        nav: &'a NavGraph,
    ) -> impl Iterator<Item = (Space, DoorEdge)> + 'a {
        self.transitions
            .get(&space)
            .into_iter()
            .flatten()
            .filter(move |(_, _, d)| Self::allowed(d, p, nav))
            .map(|&(_, dst, d)| (dst, d))
    }

    /// Nearest enabled `PGRD` point in `q.space` within `max_radius` game units.
    pub fn nearest_point_in_space(&self, q: Place, max_radius: f32) -> Option<Place> {
        self.nearest(q, max_radius, |_| true).map(|i| self.nodes[i])
    }

    /// Dijkstra with no geometric heuristic across load doors. Legs begin at the
    /// actual feet / XTEL landing so the follower walks the approach to node zero.
    pub fn route(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
    ) -> Result<Path, PathError> {
        self.route_guided(from, to, p, nav, |_| (0, 0))
    }

    /// Order the frontier by caller-defined region rank, then estimated total cost
    /// in sixteenths of a unit. A non-admissible guide trades optimality for speed.
    pub fn route_guided(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
        guide: impl Fn(Place) -> (usize, u64),
    ) -> Result<Path, PathError> {
        self.search(from, to, p, nav, guide, false)
    }

    /// [design] Walk only this space. On a disconnected island retain the best
    /// reachable approach and let collision-aware steering cover the last gap.
    pub fn local_approach(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
    ) -> Result<Path, PathError> {
        if from.space != to.space {
            return Err(PathError::Unreachable { expanded: 0 });
        }
        self.search(
            from,
            to,
            p,
            nav,
            |q| (0, (distance(q.pos, to.pos) * 24.) as u64),
            true,
        )
    }

    fn search(
        &self,
        from: Place,
        to: Place,
        p: &PathParams,
        nav: &NavGraph,
        guide: impl Fn(Place) -> (usize, u64),
        local: bool,
    ) -> Result<Path, PathError> {
        let snap = |q: Place, which| {
            self.nearest(q, 512., |_| true)
                .or_else(|| self.nearest(q, 1024., |_| true))
                .ok_or(PathError::NoTriangle { which, at: q.pos })
        };
        let start = snap(from, "start")?;
        let mut end = snap(to, "goal")?;
        let mut closest = start;
        let mut queue = BinaryHeap::from([Reverse((0usize, 0u64, 0u64, start))]);
        let mut prev = HashMap::from([(start, (0u64, start, None))]);
        let mut expanded = 0;
        let mut closed = std::collections::HashSet::new();
        while let Some(Reverse((_, _, cost, i))) = queue.pop() {
            if cost != prev[&i].0 || !closed.insert(i) {
                continue;
            }
            if i == end {
                break;
            }
            if local {
                if distance(self.nodes[i].pos, to.pos) < distance(self.nodes[closest].pos, to.pos) {
                    closest = i;
                }
                if expanded >= p.max_expanded.min(4999) {
                    break;
                }
            }
            expanded += 1;
            if expanded > p.max_expanded {
                return Err(PathError::TooFar { expanded });
            }
            let mut relax = |j, weight: f32, door: Option<DoorEdge>| {
                let next = cost + (weight * 16.).max(1.) as u64;
                if !closed.contains(&j) && prev.get(&j).is_none_or(|v| next < v.0) {
                    prev.insert(j, (next, i, door));
                    let (rank, estimate) = guide(self.nodes[j]);
                    queue.push(Reverse((rank, next.saturating_add(estimate), next, j)));
                }
            };
            for &j in &self.edges[i] {
                relax(j, distance(self.nodes[i].pos, self.nodes[j].pos), None)
            }
            if local {
                continue;
            }
            for &d in self.doors.get(&i).into_iter().flatten() {
                if !Self::allowed(&d, p, nav) {
                    continue;
                }
                let j = d.to as usize;
                relax(
                    j,
                    p.door_cost
                        + distance(self.nodes[i].pos, d.door_at.unwrap())
                        + distance(d.arrival, self.nodes[j].pos),
                    Some(d),
                );
            }
        }
        if local && !closed.contains(&end) {
            end = closest;
        }
        let mut route = Vec::new();
        let mut i = end;
        loop {
            let &(_, parent, door) = prev.get(&i).ok_or(PathError::Unreachable { expanded })?;
            route.push((self.nodes[i], door));
            if i == start {
                break;
            }
            i = parent;
        }
        let leg = |space, pos| Leg {
            space,
            points: vec![pos],
            corridor: vec![],
            door: None,
            door_stops: vec![],
            hops: vec![],
        };
        let mut current = leg(from.space, from.pos);
        let mut legs = Vec::new();
        for (node, door) in route.into_iter().rev() {
            if let Some(d) = door {
                current.points.push(d.door_at.unwrap());
                current.door = Some(d);
                legs.push(current);
                current = leg(node.space, d.arrival);
            }
            current.points.push(node.pos);
        }
        current.points.push(to.pos);
        legs.push(current);
        let length = legs
            .iter()
            .flat_map(|l| l.points.windows(2))
            .map(|w| distance(w[0], w[1]))
            .sum();
        Ok(Path {
            legs,
            length,
            expanded,
            start_snap: 0.,
            goal_snap: 0.,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Follower, Steer};
    use fnv_world::pathgrid::{InterCellConnection, PathGridPoint};
    fn grid(cell: u32, x: f32) -> PathGrid {
        PathGrid {
            cell,
            form_id: cell + 100,
            points: [x, x + 100., x + 200.]
                .map(|x| PathGridPoint {
                    pos: [x, 0., 0.],
                    connection_count: 1,
                    auto_generated: false,
                    enabled: true,
                })
                .to_vec(),
            adjacency: vec![vec![1], vec![2], vec![]],
            inter_cell: vec![],
            ref_links: vec![],
        }
    }
    fn at(space: Space, x: f32) -> Place {
        Place {
            space,
            pos: [x, 0., 0.],
        }
    }
    #[test]
    fn off_grid_crossing_requires_exact_existing_endpoints() {
        let space = Space::World(1);
        let mut g = PathGrids::assemble(
            BTreeMap::from([(1, grid(1, 0.)), (2, grid(2, 5000.))]),
            |_| Some(space),
        );
        let a = at(space, 200.);
        let b = at(space, 5000.);
        let nav = NavGraph::default();
        let params = PathParams::default();
        assert!(!g.link_points(a, at(space, 5005.)));
        assert!(!g.link_points(a, at(Space::World(2), 5000.)));
        assert!(g.route(a, b, &params, &nav).is_err());
        assert!(g.link_points(a, b));
        for (start, end) in [(a, b), (b, a)] {
            let path = g.route(start, end, &params, &nav).unwrap();
            assert_eq!(path.length, 4800.);
            assert!(path.legs[0].door.is_none());
        }
    }

    #[test]
    fn walks_directed_points_from_actual_feet() {
        let s = Space::Interior(1);
        let g = PathGrids::assemble(BTreeMap::from([(1, grid(1, 0.))]), |_| Some(s));
        let plan = |a, b| {
            g.route(
                at(s, a),
                at(s, b),
                &PathParams::default(),
                &NavGraph::default(),
            )
        };
        let path = plan(-50., 230.).unwrap();
        assert_eq!(
            path.legs[0].points,
            [-50., 0., 100., 200., 230.].map(|x| at(s, x).pos)
        );
        assert!(matches!(
            plan(230., -50.),
            Err(PathError::Unreachable { .. })
        ));
    }
    #[test]
    fn door_connect_and_snap_fall_back_past_512_up_to_1024() {
        let a = Space::World(1);
        let b = Space::Interior(2);
        let mut g =
            PathGrids::assemble(BTreeMap::from([(1, grid(1, 0.)), (2, grid(2, 0.))]), |c| {
                Some(if c == 1 { a } else { b })
            });
        // 696u away from point (200, 0, 0) in World(1) exceeds 512u (single bucket ring)
        // but succeeds via the 1024u fallback without shifting closer doors.
        let src = Place {
            space: a,
            pos: [896., 0., 0.],
        };
        let dst = Place {
            space: b,
            pos: [10., 0., 0.],
        };
        g.connect(
            src,
            dst,
            DoorEdge {
                door: 0x120B2,
                to_door: 0x59692,
                arrival: dst.pos,
                arrival_heading: 0.,
                to: 0,
                door_at: Some(src.pos),
            },
        );
        let nav = NavGraph::default();
        let params = PathParams::default();
        let path = g.route(src, at(b, 200.), &params, &nav).unwrap();
        assert!(g.local_approach(src, dst, &params, &nav).is_err());
        let mut limited = params.clone();
        limited.max_expanded = 0;
        assert_eq!(
            g.local_approach(at(a, 0.), src, &limited, &nav)
                .unwrap()
                .expanded,
            0
        );
        assert_eq!(path.legs[0].door.unwrap().door, 0x120B2);
        assert_eq!(path.legs.last().unwrap().space, b);
    }
    #[test]
    fn pgri_stays_in_world_and_crosses_cell() {
        let mut a = grid(1, 0.);
        a.inter_cell.push(InterCellConnection {
            point_index: 2,
            target_pos: [401., 0., 0.],
        });
        let g = PathGrids::assemble(
            BTreeMap::from([(1, a), (2, grid(2, 400.)), (3, grid(3, 401.))]),
            |id| Some(Space::World(if id == 3 { 9 } else { 8 })),
        );
        let plan = |world| {
            g.route(
                at(Space::World(8), 0.),
                at(Space::World(world), 600.),
                &PathParams::default(),
                &NavGraph::default(),
            )
        };
        assert_eq!(plan(8).unwrap().legs[0].points[4][0], 400.);
        assert!(plan(9).is_err());
    }
    #[test]
    fn follower_requires_activation_before_next_space() {
        let mut g =
            PathGrids::assemble(BTreeMap::from([(1, grid(1, 0.)), (2, grid(2, 0.))]), |id| {
                Some(Space::Interior(id))
            });
        let a = at(Space::Interior(1), 220.);
        let b = at(Space::Interior(2), -20.);
        g.connect(
            a,
            b,
            DoorEdge {
                door: 10,
                to_door: 11,
                arrival: b.pos,
                arrival_heading: 0.,
                door_at: Some(a.pos),
                to: 0,
            },
        );
        let plan =
            |p: &PathParams| g.route(at(a.space, 0.), at(b.space, 200.), p, &NavGraph::default());
        let mut p = PathParams {
            opens_doors: true,
            ..Default::default()
        };
        let mut f = Follower::new(plan(&p).unwrap());
        for x in [0., 100., 200.] {
            let _ = f.steer(at(a.space, x).pos);
        }
        assert_eq!(f.space(), Some(a.space));
        assert!(matches!(f.steer(a.pos), Steer::Door(_)));
        f.door_used();
        assert_eq!(f.space(), Some(b.space));
        assert_eq!(f.path.legs[1].points[0], b.pos);
        p.refused_doors.push(10);
        assert!(plan(&p).is_err());
    }
}
