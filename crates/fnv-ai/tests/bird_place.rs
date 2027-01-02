//! Where a raven stands that the data places off the navmesh (`fnv_ai::arrive::bird_place`,
//! #11290). A navmesh built in memory, no game data.

use fnv_ai::arrive::bird_place;
use fnv_nav::record::{NavMeshRecord, Triangle};
use fnv_nav::{NavGraph, Place, Space};

const YARD: u32 = 0x860;

/// Two triangles side by side on the ground, their centres at (100, 100) and (400, 100), and
/// one 300 units up over the second.
fn nav() -> NavGraph {
    let at = |x: f32, z: f32| [[x - 100.0, 0.0, z], [x + 100.0, 0.0, z], [x, 300.0, z]];
    let vertices = [at(100.0, 0.0), at(400.0, 0.0), at(400.0, 300.0)].concat();
    let triangles = (0..3u16).map(|t| Triangle { v: [t * 3, t * 3 + 1, t * 3 + 2], edges: [-1; 3], flags: 0, cover: 0 }).collect();
    let mesh = NavMeshRecord { form_id: 1, vertices, triangles, ..Default::default() };
    NavGraph::assemble(&[(&mesh, Some(YARD), Some(Space::Interior(YARD)))])
}

fn put(pos: [f32; 3]) -> Option<[f32; 3]> {
    bird_place(&nav(), Place { space: Space::Interior(YARD), pos })
}

fn is(got: Option<[f32; 3]>, want: [f32; 3]) -> bool {
    got.is_some_and(|g| (0..3).all(|k| (g[k] - want[k]).abs() < 0.01))
}

#[test]
fn a_bird_off_the_navmesh_stands_on_the_nearest_triangle_centre() {
    // Beside the navmesh, and high over it.
    assert!(is(put([-60.0, 100.0, 40.0]), [100.0, 100.0, 0.0]));
    assert!(is(put([100.0, 50.0, 200.0]), [100.0, 100.0, 0.0]));
    // Nearest through space, not on the map: the triangle up there.
    assert!(is(put([330.0, 250.0, 420.0]), [400.0, 100.0, 300.0]));
    // On the navmesh, or just over it, it stays; with none about too.
    assert_eq!(put([100.0, 50.0, 0.0]), None);
    assert_eq!(put([100.0, 50.0, 36.0]), None);
    assert_eq!(put([9000.0, 100.0, 0.0]), None);
}
