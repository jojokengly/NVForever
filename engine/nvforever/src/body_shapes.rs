//! Body shapes (test aid `NVF_PLAY_TEST_BODY_SHAPES=1`, #9547): whether every shape of the
//! player's third-person body is drawn in every frame. A player's armour flickered while
//! walking in third person after a swim, and nothing in a log says that a shape was hidden or
//! culled for a frame. It only measures.
//!
//! Each frame with the body seen from outside, after the visibility checks, a shape counts as
//! drawn when the main camera's list of visible meshes has it. A shape that is left out and
//! comes back on the same body flickered: a line names it with the frames it was gone, why,
//! and what the player was doing. One that is hidden all along (a Pip-Boy light's glow, a
//! slot a script hides) did not. Counted beside it, as each can look the same on the screen:
//!
//! - the first-person rig drawn at the same time;
//! - the nearest cascade of the sun's shadow maps held (shadow_rate.rs): a body that moves is
//!   then shaded by its own shadow of the frame before, which made clothes flicker in every
//!   second frame under Performance until #9191;
//! - a shape the occlusion culling could leave out, on the GPU, where no list shows it (it has
//!   no `NoFrustumCulling`, gpu_occlusion.rs): a new body's first frame.
//!
//! Log: `body shapes: summary: …` at the exit, and a line for each change of the shapes
//! drawn, the first [`LINES`] of them.

use crate::fly::FlyCam;
use crate::player_body::PlayerBody;
use bevy::camera::visibility::{NoFrustumCulling, RenderLayers, VisibilitySystems, VisibleEntities};
use bevy::pbr::HoldDirectionalShadowMaps;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::occlusion_culling::OcclusionCulling;
use nvf_play::phys::PhysState;
use nvf_play::player::Player;
use std::any::TypeId;

/// Lines of single flickers in a run's log.
const LINES: u32 = 40;

/// Feet moving faster than this walk, units a second (a walk is 80 and more).
const WALKS: f32 = 30.0;

pub struct BodyShapesPlugin;

impl Plugin for BodyShapesPlugin {
    fn build(&self, app: &mut App) {
        if !std::env::var("NVF_PLAY_TEST_BODY_SHAPES").is_ok_and(|v| v.trim() == "1") {
            return;
        }
        app.init_resource::<BodyShapes>().add_systems(PostUpdate, watch.after(VisibilitySystems::CheckVisibility)).add_systems(Last, report);
    }
}

/// What the player was doing in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    Standing,
    Walking,
    Swimming,
}

/// A frame of the body seen from outside.
struct Frame<'a> {
    root: Entity,
    doing: Doing,
    /// Each shape, and why it is not drawn (`None`: it is).
    shapes: &'a [(Entity, Option<&'static str>)],
    /// The first-person rig is drawn too.
    first_too: bool,
    /// The nearest sun shadow map is held this frame.
    nearest_held: bool,
    /// Shapes the occlusion culling could leave out.
    cullable: usize,
}

/// The counts of the frames seen from outside.
#[derive(Resource, Debug, Default, PartialEq)]
struct BodyShapes {
    frames: u32,
    walking: u32,
    swims: u32,
    swam: bool,
    bodies: u32,
    root: Option<Entity>,
    /// Shapes left out and back, and those of them that came back while walking.
    flickers: u32,
    flickers_walking: u32,
    first_too: u32,
    nearest_held_walking: u32,
    cullable: u32,
    /// Shapes of the body as last seen: `Some` of the frame since which one is left out and why.
    out: HashMap<Entity, Option<(u32, &'static str)>>,
}

impl BodyShapes {
    /// Take a frame in; a line for each shape that is drawn again.
    fn frame(&mut self, f: &Frame) -> Vec<String> {
        self.frames += 1;
        self.walking += u32::from(f.doing == Doing::Walking);
        self.first_too += u32::from(f.first_too);
        self.nearest_held_walking += u32::from(f.nearest_held && f.doing == Doing::Walking);
        self.cullable += u32::from(f.cullable > 0);
        if self.root.replace(f.root) != Some(f.root) {
            self.bodies += 1;
            self.out.clear();
        }
        let mut lines = Vec::new();
        for (i, (e, why)) in f.shapes.iter().enumerate() {
            let was = self.out.get(e).copied();
            let now = match (was, why) {
                (Some(Some(since)), Some(_)) => Some(since),
                (Some(None), Some(why)) => Some((self.frames, *why)),
                // Not drawn since the body is there: hidden on purpose, for all this knows.
                (None, Some(_)) => Some((0, "")),
                (_, None) => None,
            };
            if let (Some(Some((since, why))), None) = (was, now) {
                if since > 0 {
                    self.flickers += 1;
                    self.flickers_walking += u32::from(f.doing == Doing::Walking);
                    lines.push(format!("body shapes: shape {i} of {} was {why} for {} frame(s), {:?}", f.shapes.len(), self.frames - since, f.doing).to_lowercase());
                }
            }
            self.out.insert(*e, now);
        }
        lines
    }

    /// The body is not seen from outside: what is left out until it is again is no flicker.
    fn away(&mut self) {
        self.root = None;
        self.out.clear();
    }

    fn swims(&mut self, now: bool) {
        self.swims += u32::from(now && !self.swam);
        self.swam = now;
    }

    fn line(&self) -> String {
        format!(
            "body shapes: summary: {} frames in third person, {} of them walking, {} swims, {} bodies; shapes left out and back {} times, {} of them walking; the arms of first person drawn too in {} frames; the nearest sun shadow map held in {} frames walking; shapes occlusion culling could leave out in {} frames",
            self.frames, self.walking, self.swims, self.bodies, self.flickers, self.flickers_walking, self.first_too, self.nearest_held_walking, self.cullable
        )
    }
}

type Shape<'a> = (Option<&'a InheritedVisibility>, Option<&'a RenderLayers>, Has<NoFrustumCulling>);
type View<'a> = (&'a VisibleEntities, &'a Camera, Option<&'a RenderLayers>, Has<OcclusionCulling>);

#[allow(clippy::too_many_arguments)]
fn watch(
    mut state: ResMut<BodyShapes>,
    body: Res<PlayerBody>,
    cams: Query<View, With<FlyCam>>,
    shapes: Query<Shape>,
    hold: Option<Res<HoldDirectionalShadowMaps>>,
    phys: Option<Res<PhysState>>,
    player: Option<Res<Player>>,
    time: Res<Time<Real>>,
    mut feet: Local<Option<Vec3>>,
    mut said: Local<u32>,
) {
    let swims = phys.as_deref().and_then(|p| p.player.as_ref()).is_some_and(|c| c.swimming);
    state.swims(swims);
    let now = player.as_deref().map(|p| Vec3::from_array(p.feet));
    let speed = now.zip(std::mem::replace(&mut *feet, now)).map_or(0.0, |(a, b)| a.distance(b) / time.delta_secs().max(1e-3));
    let cam = cams.iter().find(|(_, c, ..)| c.is_active);
    let (Some((visible, _, mask, occlusion)), Some((root, true, drawn))) = (cam, body.third_shapes()) else {
        state.away();
        return;
    };
    let visible = visible.get(TypeId::of::<Mesh3d>());
    let mask = mask.cloned().unwrap_or_default();
    let mut cullable = 0;
    let shapes: Vec<_> = drawn
        .filter_map(|e| {
            let (inherited, layers, unculled) = shapes.get(e).ok()?;
            cullable += usize::from(occlusion && !unculled);
            let why = if visible.contains(&e) {
                None
            } else if !inherited.is_some_and(|v| v.get()) {
                Some("hidden")
            } else if !layers.cloned().unwrap_or_default().intersects(&mask) {
                Some("on a layer the camera does not see")
            } else {
                Some("culled by its bounds")
            };
            Some((e, why))
        })
        .collect();
    let doing = if swims { Doing::Swimming } else if speed > WALKS { Doing::Walking } else { Doing::Standing };
    let frame = Frame { root, doing, shapes: &shapes, first_too: body.first_person_drawn(), nearest_held: hold.is_some_and(|h| h.0 & 1 != 0), cullable };
    for line in state.frame(&frame) {
        *said += 1;
        if *said <= LINES {
            info!("{line}");
        }
    }
}

fn report(mut exit: MessageReader<AppExit>, state: Res<BodyShapes>) {
    if exit.read().next().is_some() {
        info!("{}", state.line());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(n: u32) -> Entity {
        Entity::from_raw_u32(n).unwrap()
    }

    fn frame(s: &mut BodyShapes, root: u32, doing: Doing, shapes: [Option<&'static str>; 3]) -> Vec<String> {
        let shapes: Vec<_> = shapes.into_iter().enumerate().map(|(i, why)| (e(root * 10 + i as u32), why)).collect();
        s.frame(&Frame { root: e(root), doing, shapes: &shapes, first_too: false, nearest_held: false, cullable: 0 })
    }

    #[test]
    fn a_shape_left_out_and_back_is_told_and_one_hidden_all_along_is_not() {
        let mut s = BodyShapes::default();
        let hidden = Some("hidden");
        assert!(frame(&mut s, 1, Doing::Standing, [None, None, hidden]).is_empty());
        assert!(frame(&mut s, 1, Doing::Walking, [None, Some("culled by its bounds"), hidden]).is_empty());
        assert!(frame(&mut s, 1, Doing::Walking, [None, hidden, hidden]).is_empty());
        assert_eq!(frame(&mut s, 1, Doing::Walking, [None, None, hidden]), ["body shapes: shape 1 of 3 was culled by its bounds for 2 frame(s), walking"]);
        assert!(frame(&mut s, 1, Doing::Walking, [None, None, None]).is_empty(), "shown for the first time");
        assert_eq!((s.frames, s.walking, s.flickers, s.flickers_walking, s.bodies), (5, 4, 1, 1, 1));
        frame(&mut s, 1, Doing::Standing, [None, None, hidden]);
        assert_eq!(frame(&mut s, 1, Doing::Standing, [None, None, None]).len(), 1);
        assert_eq!((s.flickers, s.flickers_walking), (2, 1));
    }

    #[test]
    fn a_new_body_and_a_change_of_view_start_anew() {
        let mut s = BodyShapes::default();
        frame(&mut s, 1, Doing::Walking, [None; 3]);
        frame(&mut s, 1, Doing::Walking, [Some("hidden"), None, None]);
        assert!(frame(&mut s, 2, Doing::Walking, [None; 3]).is_empty(), "another body");
        frame(&mut s, 2, Doing::Walking, [Some("hidden"), None, None]);
        s.away();
        assert!(frame(&mut s, 2, Doing::Walking, [None; 3]).is_empty(), "seen again after first person");
        assert_eq!((s.flickers, s.bodies), (0, 3));
        for swims in [false, true, true, false, true] {
            s.swims(swims);
        }
        assert_eq!(s.swims, 2);
    }

    /// The aid's system on a made-up body: a shape on the camera's layer and in its list is
    /// drawn, and why the others are not.
    #[test]
    fn the_cameras_own_list_says_what_is_drawn() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let layer = || RenderLayers::layer(crate::sky::BODY_LAYER);
        let seen = world.spawn((InheritedVisibility::VISIBLE, layer(), NoFrustumCulling)).id();
        let shape = world.spawn((InheritedVisibility::VISIBLE, layer())).id();
        let (root, first) = (world.spawn_empty().id(), world.spawn_empty().id());
        let mut list = VisibleEntities::default();
        list.get_mut(TypeId::of::<Mesh3d>()).extend([seen, shape]);
        let cam = world.spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }, Camera::default(), layer(), list, OcclusionCulling)).id();
        world.insert_resource(PlayerBody::for_body_shapes_test(root, first, &[seen, shape]));
        world.insert_resource(HoldDirectionalShadowMaps(1));
        world.init_resource::<BodyShapes>();
        world.init_resource::<Time<Real>>();
        world.run_system_once(watch).unwrap();
        for (visible, layers, why) in [
            (InheritedVisibility::VISIBLE, layer(), "culled by its bounds"),
            (InheritedVisibility::HIDDEN, layer(), "hidden"),
            (InheritedVisibility::VISIBLE, RenderLayers::layer(crate::sky::SHADOW_LAYER), "on a layer the camera does not see"),
        ] {
            world.entity_mut(shape).insert((visible, layers));
            world.get_mut::<VisibleEntities>(cam).unwrap().get_mut(TypeId::of::<Mesh3d>()).retain(|e| *e != shape);
            world.run_system_once(watch).unwrap();
            let s = world.resource::<BodyShapes>();
            assert_eq!(s.out[&shape].unwrap().1, why);
            assert_eq!(s.out[&seen], None);
            world.get_mut::<VisibleEntities>(cam).unwrap().get_mut(TypeId::of::<Mesh3d>()).push(shape);
            world.run_system_once(watch).unwrap();
        }
        let s = world.resource::<BodyShapes>();
        assert_eq!((s.frames, s.walking, s.flickers, s.first_too), (7, 0, 3, 0));
        assert_eq!(s.cullable, 7, "one of them has no `NoFrustumCulling`");
        assert_eq!(s.nearest_held_walking, 0, "held, but nobody walks");
    }
}
