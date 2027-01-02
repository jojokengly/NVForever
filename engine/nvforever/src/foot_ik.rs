//! Feet on the ground (docs/spec-notes/actors.md §13): on a slope, a step or uneven
//! ground each foot of a standing or walking biped is put on the ground under it. An
//! NVForever design feature after the owner's screenshots of the game (2026-10-17): the
//! original's method and numbers are not known, so the constants below are design
//! choices [design].
//!
//! - **Who.** Every drawn actor whose skeleton has the biped's leg bones (`Bip01 L/R
//!   Thigh`, `Calf`, `Foot`, each the child of the one before, and `Bip01 NonAccum` or
//!   `Bip01 Pelvis` above both thighs): NPCs, the player's third-person body, and the
//!   creatures built on such a skeleton. Not while dead, hidden, on furniture, in the air
//!   or swimming (their character in the physics world says so), nor further than
//!   [`ACTIVE_RADIUS`] from the camera: there the feet ease back to the animation.
//! - **The ground.** With `--play`, a ray down through each ankle in the collision world
//!   (terrain and static models; not characters, actor hit volumes nor the layers a
//!   character walks through), which gives the height and the slope, the height raised
//!   to a model's drawn floor where its collision lies under it
//!   (`PhysState::drawn_over`, floating-actors.md §7); without it the drawn landscape's
//!   heights.
//! - **How.** After the frame's animation has posed the skeleton and before transforms are
//!   propagated, on top of the animated pose: the clips stand on level ground at the
//!   actor's root, so each foot is moved up or down by the ground's height under it
//!   against the root. The body is lowered as far as the lower foot must go
//!   ([`MAX_DROP`] at most), since a straight leg cannot reach further; then each leg is
//!   bent by a two-bone solve (thigh and calf, the knee kept in the plane the animation
//!   bends it in) so its ankle reaches its own ground, the higher foot's knee bending the
//!   more. Each foot then turns to lie on the slope under it ([`MAX_TILT`] at most),
//!   fully while it is planted and not at all once the animation lifts it
//!   [`LIFTED`] above where it stands. Every change eases in and out ([`EASE_RATE`]).
//! - **Lying.** A body its animation lays down (the hips low, the trunk level:
//!   [`lies`]; a mod's prone stance, an idle on the floor) does not stand on its feet:
//!   placed by them it went into the hill by what its feet lay lower. It is turned onto the
//!   slope whole instead ([`lie_on`], the ground looked for under the chest, the shins and
//!   both sides), and its legs keep the animation.
//!
//! Log, starting `foot ik:`: one line per skeleton saying which bones are moved; at the
//! end of a run how many actors stood on uneven ground, and the largest drop and raise.

use crate::furniture::{OnFurniture, PlayerUse};
use crate::head_look::animated_rotation;
use crate::limbs::ActorRig;
use crate::locomotion::Dying;
use crate::player_body::PlayerBody;
use crate::ragdoll::Corpse;
use crate::world::WorldData;
use bevy::math::Affine3A;
use bevy::prelude::*;
use fnv_phys::{layers, Filter, Key};
use fnv_sim::FormId;
use nvf_play::combat::is_dead;
use nvf_play::phys::PhysState;
use nvf_play::script::ScriptState;
use nvf_play::space;
use std::collections::{HashMap, HashSet};

/// Feet are placed only on actors this near the camera, game units (about 36 m), the
/// head tracking's reach [design].
pub const ACTIVE_RADIUS: f32 = 2500.0;
/// The body is lowered at most this far for a foot below the root, skeleton units: about
/// half a shin, past which a bent stance looks wrong [design].
pub const MAX_DROP: f32 = 28.0;
/// A foot is raised at most this far above where the animation puts it [design].
pub const MAX_RAISE: f32 = 40.0;
/// A foot turns at most this far to lie on a slope, radians (about 35°) [design].
pub const MAX_TILT: f32 = 0.61;
/// A foot lies on the slope while the animation holds its ankle within `PLANTED` of its
/// height in the bind pose and no longer once it is [`LIFTED`] above it, units [design:
/// a walk lifts the ankle about 15 units, floating-actors.md].
pub const PLANTED: f32 = 3.0;
pub const LIFTED: f32 = 14.0;
/// A body lies when its hips are under this share of their height in the bind pose, and its
/// trunk rises less than `LYING_TRUNK` of its length from the hips to the chest [design: a
/// crouch keeps the hips at about half and the trunk upright; someone sitting on the floor
/// has low hips and an upright trunk].
pub const LYING_HIPS: f32 = 0.45;
pub const LYING_TRUNK: f32 = 0.5;
/// The steepest ground a body is laid along, rise over run: steeper from the chest to the
/// shins is a ledge or a wall, and the animation is kept [design].
pub const LYING_SLOPE: f32 = 1.0;
/// How far the plane a body is laid on may pass from its root, and the ground under its
/// middle from that plane, skeleton units. The body already stands on the ground at its root:
/// farther off, what the rays met is a table over it or a crate at its head or side, not the
/// ground it lies on [design].
pub const LYING_OFF: f32 = 10.0;
/// How far the mean of the ground at the two sides may lie from the ground under the middle
/// for the body to roll with them, skeleton units. On a slope one side is as far up as the
/// other is down; farther off, something stands at one side only [design].
pub const LYING_SIDES_OFF: f32 = 4.0;
/// Where the ground under a lying body is looked for, skeleton units: past the chest, past
/// the hips towards the feet, and to each side of its middle [design: about a body's own
/// reach].
const LYING_AHEAD: f32 = 10.0;
const LYING_BEHIND: f32 = 40.0;
const LYING_SIDE: f32 = 18.0;
/// How fast the changes follow the ground, per second (exponential ease) [design].
pub const EASE_RATE: f32 = 12.0;
/// The ground is looked for from this far above the actor's root to this far below it,
/// game units [design: just above `MAX_RAISE`, below `MAX_DROP`]. Ground found higher
/// than `MAX_RAISE` above the root is not stood on: the foot is inside something (a rock,
/// a crate), and the animation is kept for it.
const PROBE_UP: f32 = MAX_RAISE + 5.0;
const PROBE_DOWN: f32 = 60.0;
/// Below this the state counts as at rest and the bones are given back.
const REST: f32 = 0.05;

const SIDES: [&str; 2] = ["L", "R"];

#[derive(Resource)]
pub struct FootIkSettings {
    /// Feet follow the ground (`--no-foot-ik`; the settings page switches it).
    pub enabled: bool,
}

/// An actor's leg bones (skeleton node indices).
#[derive(Debug, Clone, Copy)]
struct Legs {
    /// The node lowered to lower the body.
    body: usize,
    /// Per side: thigh, calf, foot.
    legs: [[usize; 3]; 2],
    /// The ankles' height above the root in the bind pose.
    ankle_bind: [f32; 2],
    /// The chest (`Bip01 Spine2`, else `Bip01 Neck`), and the hips' height in the bind pose.
    chest: Option<usize>,
    hip_bind: f32,
}

/// The feet of one actor (on its root entity).
#[derive(Component, Default)]
pub struct FootIk {
    /// `None` when the skeleton has no legs to place.
    legs: Option<Legs>,
    /// As eased: how far the body is lowered (≤ 0; a lying one also goes up), each foot raised above that (≥ 0),
    /// and each foot's turn onto the slope (actor space).
    drop: f32,
    raise: [f32; 2],
    tilt: [Quat; 2],
    /// The whole body's turn onto the slope while it lies (actor space, about the root).
    lie: Quat,
    /// The animated translation of the body node and what was written over it, and its
    /// rotation while it lies on a slope.
    written_body: Option<(Vec3, Vec3)>,
    written_turn: Option<(Quat, Quat)>,
    /// Per side, per bone (thigh, calf, foot): animated rotation and what was written.
    written: [[Option<(Quat, Quat)>; 3]; 2],
}

impl FootIk {
    fn at_rest(&self) -> bool {
        self.drop.abs() < REST && self.raise.iter().all(|r| r.abs() < REST) && self.tilt.iter().chain([&self.lie]).all(|t| t.angle_between(Quat::IDENTITY) < 0.002)
    }
}

#[derive(Resource, Default)]
pub struct FootIkStats {
    pub rigged: usize,
    /// Actors (references) whose feet were moved noticeably (over a unit) at some time.
    pub placed: HashSet<u32>,
    pub largest_drop: f32,
    pub largest_raise: f32,
    /// Who had the largest raise.
    pub largest_raise_by: u32,
    pub largest_tilt: f32,
    /// Actors laid along a slope, and the largest turn that took (radians).
    pub lain: HashSet<u32>,
    pub largest_lie: f32,
    /// Feet looked for, and found ground under.
    pub probes: u64,
    /// Actor-frames worked on, and those left out: hidden or dead, on furniture, not on
    /// the ground (in the air or swimming), too far.
    pub active: u64,
    pub out: [u64; 4],
    pub found: u64,
    /// Of those, the ground too high above the root to stand on.
    pub inside: u64,
    pub total: std::time::Duration,
    pub frames: u32,
    described: HashSet<String>,
}

pub struct FootIkPlugin {
    pub enabled: bool,
}

impl Plugin for FootIkPlugin {
    fn build(&self, app: &mut App) {
        info!("foot ik: {} (--no-foot-ik)", if self.enabled { "on" } else { "off" });
        // After the frame's animation (and the player's body, in BodySet) posed the
        // skeletons, and after NPC diagonal movement turned the legs it bends
        // (npc_diagonal.rs); transforms are propagated in PostUpdate.
        app.insert_resource(FootIkSettings { enabled: self.enabled })
            .init_resource::<FootIkStats>()
            .add_systems(Update, (attach, place).chain().after(crate::locomotion::drive).after(nvf_play::player::BodySet).after(crate::npc_diagonal::turn))
            .add_systems(Last, report);
    }
}

// ---- the solve (pure) -------------------------------------------------------------------

/// A two-bone solve: with the hip at `h`, the knee at `k` and the ankle at `a`, the
/// rotations that bring the ankle to `t` (or as near as the leg reaches): first the calf
/// turned about the knee (`.1`), then the whole leg about the hip (`.0`), both in the
/// space the points are given in. The knee stays in the plane it bends in; a straight leg
/// bends its knee towards `forward`.
pub fn two_bone(h: Vec3, k: Vec3, a: Vec3, t: Vec3, forward: Vec3) -> (Quat, Quat) {
    let (u, v) = (k - h, a - k);
    let (l1, l2) = (u.length(), v.length());
    // A broken skeleton (NaN or huge bone lengths) or target leaves the leg as it is:
    // `clamp` panics on NaN or crossed bounds.
    let (lo, hi) = ((l1 - l2).abs() + 1e-3, l1 + l2 - 1e-3);
    let reach = (t - h).length();
    if !(l1 >= 1e-3 && l2 >= 1e-3 && lo <= hi && hi.is_finite() && reach.is_finite() && forward.is_finite()) {
        return (Quat::IDENTITY, Quat::IDENTITY);
    }
    let d = reach.clamp(lo, hi);
    // The knee's inner angle now and wanted (law of cosines).
    let now = (-u).angle_between(v);
    let want = ((l1 * l1 + l2 * l2 - d * d) / (2.0 * l1 * l2)).clamp(-1.0, 1.0).acos();
    let mut axis = u.cross(v);
    if axis.length_squared() < 1e-6 * l1 * l2 {
        // A straight leg: bending turns the calf back, the knee forward.
        axis = forward.cross(v);
    }
    let calf = if axis.length_squared() > 1e-12 { Quat::from_axis_angle(axis.normalize(), now - want) } else { Quat::IDENTITY };
    let a2 = k + calf * v;
    let (from, to) = ((a2 - h).normalize_or_zero(), (t - h).normalize_or_zero());
    let leg = if from == Vec3::ZERO || to == Vec3::ZERO { Quat::IDENTITY } else { Quat::from_rotation_arc(from, to) };
    (leg, calf)
}

/// The turn that lays a foot on ground with normal `n` (actor space, z up), limited to
/// [`MAX_TILT`] and given `weight` (0–1) of it.
pub fn tilt_onto(n: Vec3, weight: f32) -> Quat {
    let n = n.normalize_or_zero();
    if n.z <= 0.0 || weight.is_nan() || weight <= 0.0 {
        return Quat::IDENTITY;
    }
    let full = Quat::from_rotation_arc(Vec3::Z, n);
    let angle = full.angle_between(Quat::IDENTITY);
    let limited = if angle > MAX_TILT { Quat::IDENTITY.slerp(full, MAX_TILT / angle) } else { full };
    Quat::IDENTITY.slerp(limited, weight.clamp(0.0, 1.0))
}

/// How fully a foot lies on the slope, from how high the animation holds its ankle above
/// its bind height.
pub fn planted(lift: f32) -> f32 {
    1.0 - ((lift - PLANTED) / (LIFTED - PLANTED)).clamp(0.0, 1.0)
}

/// How far the body is lowered and each foot raised for ground `h` under each foot (game
/// units against the root, positive up).
pub fn drop_and_raise(h: [f32; 2]) -> (f32, [f32; 2]) {
    let h = h.map(|h| h.clamp(-MAX_DROP, MAX_RAISE));
    let drop = h[0].min(h[1]).min(0.0);
    (drop, h.map(|h| (h - drop).clamp(0.0, MAX_RAISE)))
}

/// Whether a body lies: its hips at `hips` (actor space, `bind` high in the bind pose) and
/// its chest at `chest` ([`LYING_HIPS`], [`LYING_TRUNK`]).
pub fn lies(hips: Vec3, chest: Vec3, bind: f32) -> bool {
    let trunk = chest - hips;
    bind > 0.0 && hips.z < bind * LYING_HIPS && trunk.z.abs() < trunk.length() * LYING_TRUNK
}

/// Where the ground is looked for under a body lying from `hips` to `chest` (actor space):
/// ahead of the chest, behind the hips, left and right of its middle, and the middle.
fn lying_probes(hips: Vec3, chest: Vec3) -> [Vec2; 5] {
    let (h, c) = (hips.truncate(), chest.truncate());
    let along = (c - h).normalize_or(Vec2::Y);
    let left = along.perp();
    let mid = (h + c) * 0.5;
    [c + along * LYING_AHEAD, h - along * LYING_BEHIND, mid + left * LYING_SIDE, mid - left * LYING_SIDE, mid]
}

/// How a lying body goes onto the ground: the turn about the root and how far the root's
/// height moves, for the ground found at [`lying_probes`]' points (height over the root,
/// `None`: none there). Level where the ground ahead or behind is missing or steeper than
/// [`LYING_SLOPE`], or is not what the body lies on ([`LYING_OFF`]); the sides turn it only
/// when both are there, no steeper, and in line with the middle
/// ([`LYING_SIDES_OFF`]).
pub fn lie_on(at: [Vec2; 5], ground: [Option<f32>; 5]) -> (Quat, f32) {
    let [Some(ahead), Some(behind), ..] = ground else { return (Quat::IDENTITY, 0.0) };
    let (run, across) = (at[0] - at[1], at[2] - at[3]);
    let along = (ahead - behind) / run.length().max(1.0);
    if along.is_nan() || along.abs() > LYING_SLOPE {
        return (Quat::IDENTITY, 0.0);
    }
    let side = match (ground[2], ground[3]) {
        // Something at one side only stands off the middle: no slope to roll onto.
        (Some(l), Some(r)) if ground[4].is_none_or(|m| ((l + r) * 0.5 - m).abs() <= LYING_SIDES_OFF) => {
            Some((l - r) / across.length().max(1.0)).filter(|s| s.abs() <= LYING_SLOPE).unwrap_or(0.0)
        }
        _ => 0.0,
    };
    // The plane through the ground ahead and behind, leaning with the sides; on a crest it
    // rests on the middle.
    let grade = run.normalize_or_zero() * along + across.normalize_or_zero() * side;
    let plane = |p: Vec2| (ahead + behind) * 0.5 + grade.dot(p - (at[0] + at[1]) * 0.5);
    let middle = ground[4].map_or(0.0, |g| g - plane(at[4]));
    if plane(Vec2::ZERO).abs() > LYING_OFF || middle.abs() > LYING_OFF {
        return (Quat::IDENTITY, 0.0);
    }
    let crest = middle.max(0.0);
    let turn = Quat::from_rotation_arc(Vec3::Z, Vec3::new(-grade.x, -grade.y, 1.0).normalize());
    (turn, plane(Vec2::ZERO) + crest)
}

/// The local translation the animation gave a node that now has `now` (as
/// [`animated_rotation`]).
pub fn animated_translation(now: Vec3, written: Option<(Vec3, Vec3)>) -> Vec3 {
    match written {
        Some((base, w)) if now.abs_diff_eq(w, 1e-4) => base,
        _ => now,
    }
}

// ---- the actors -------------------------------------------------------------------------

fn find(rig: &ActorRig, name: &str) -> Option<usize> {
    rig.skel.names.iter().position(|n| n.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

fn legs_of(rig: &ActorRig) -> Result<Legs, String> {
    let skel = &rig.skel;
    let mut legs = [[0; 3]; 2];
    for (s, side) in SIDES.iter().enumerate() {
        for (b, bone) in ["Thigh", "Calf", "Foot"].iter().enumerate() {
            let name = format!("Bip01 {side} {bone}");
            legs[s][b] = find(rig, &name).ok_or_else(|| format!("no {name}"))?;
            if b > 0 && skel.parents[legs[s][b]] != Some(legs[s][b - 1]) {
                return Err(format!("{name} does not hang from the {}", ["thigh", "calf"][b - 1]));
            }
        }
    }
    let above = |n: usize, mut i: usize| {
        while let Some(p) = skel.parents[i] {
            if p == n {
                return true;
            }
            i = p;
        }
        false
    };
    let body = ["Bip01 NonAccum", "Bip01 Pelvis"]
        .iter()
        .filter_map(|n| find(rig, n))
        .find(|&b| b != 0 && legs.iter().all(|l| above(b, l[0])))
        .ok_or("no Bip01 NonAccum or Bip01 Pelvis above both thighs")?;
    let ankle_bind = legs.map(|l| skel.bind_world[l[2]].translation.z);
    // A four-legged skeleton names its hind legs as a biped's (the dog's, the brahmin's)
    // and stands on its "hands": placing the hind feet alone would tilt it.
    let hip = skel.bind_world[legs[0][0]].translation.z;
    if let Some(hand) = find(rig, "Bip01 L Hand").map(|h| skel.bind_world[h].translation.z) {
        if hand < hip * 0.5 {
            return Err(format!("four-legged: the hands stand {hand:.0} units up, the hips {hip:.0}"));
        }
    }
    let chest = ["Bip01 Spine2", "Bip01 Neck"].iter().find_map(|n| find(rig, n)).filter(|&c| above(body, c));
    Ok(Legs { body, legs, ankle_bind, chest, hip_bind: hip })
}

/// Give every actor root a state, matching its skeleton once.
fn attach(mut commands: Commands, mut stats: ResMut<FootIkStats>, new: Query<(Entity, &ActorRig), Without<FootIk>>, placed: Query<(), With<FootIk>>, body: Option<Res<PlayerBody>>) {
    // The player's body root carries no `ActorRig`: given its state once, like the rest
    // (a fresh state every frame left its feet one ease step from the animation, the
    // step changing with the frame time: the legs twitched on a slope).
    let player = body.as_deref().and_then(PlayerBody::third_rig);
    let all = new.iter().map(|(e, r)| (e, r.clone())).chain(player.filter(|(e, _)| !new.contains(*e) && !placed.contains(*e)));
    for (e, rig) in all {
        let Ok(mut ec) = commands.get_entity(e) else { continue };
        let legs = match legs_of(&rig) {
            Ok(l) => {
                stats.rigged += 1;
                if stats.described.insert(rig.skeleton.clone()) {
                    info!("foot ik: {}: lowers {} and bends both legs", rig.skeleton, rig.skel.names[l.body].as_deref().unwrap_or("?"));
                }
                Some(l)
            }
            Err(why) => {
                if stats.described.insert(rig.skeleton.clone()) {
                    debug!("foot ik: {}: no feet placed ({why})", rig.skeleton);
                }
                None
            }
        };
        ec.try_insert(FootIk { legs, tilt: [Quat::IDENTITY; 2], lie: Quat::IDENTITY, ..default() });
    }
}

/// The ground under game point `p`: height and normal (game space).
type Ground = Option<(f32, Vec3)>;

/// The drawn landscape surface of exterior cells (smoothed or stored), without `--play`.
#[derive(Default)]
pub(crate) struct LandCache(HashMap<(i32, i32), Option<fnv_world::land_surface::Surface>>);

impl LandCache {
    fn height(&mut self, world: &WorldData, x: f32, y: f32) -> Option<f32> {
        let g = fnv_world::cell_of(x, y);
        let surface = self.0.entry(g).or_insert_with(|| world.land_surface(g)).as_ref()?;
        let (ox, oy) = (g.0 as f32 * fnv_world::CELL_SIZE, g.1 as f32 * fnv_world::CELL_SIZE);
        Some(surface.height_at_clamped(x - ox, y - oy))
    }

    fn ground(&mut self, world: &WorldData, p: Vec3) -> Ground {
        const D: f32 = 8.0;
        let z = self.height(world, p.x, p.y)?;
        let dx = self.height(world, p.x + D, p.y)? - self.height(world, p.x - D, p.y)?;
        let dy = self.height(world, p.x, p.y + D)? - self.height(world, p.x, p.y - D)?;
        Some((z, Vec3::new(-dx / (2.0 * D), -dy / (2.0 * D), 1.0).normalize()))
    }
}

/// Who an actor is, for the checks before its feet are placed.
type Actor = (Entity, &'static ActorRig, &'static ChildOf, &'static InheritedVisibility, Has<Dying>, Has<Corpse>, Has<OnFurniture>);

/// One body whose feet [`place`] sees to this frame: (root, rig, may stand, the
/// character's key).
type Todo = (Entity, ActorRig, bool, Option<Key>);

#[allow(clippy::too_many_arguments)]
pub(crate) fn place(
    time: Res<Time>,
    settings: Res<FootIkSettings>,
    script: Option<Res<ScriptState>>,
    body: Option<Res<PlayerBody>>,
    player_use: Option<Res<PlayerUse>>,
    mut phys: Option<ResMut<PhysState>>,
    world: Option<Res<WorldData>>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    actors: Query<Actor>,
    parents: Query<&ChildOf>,
    globals: Query<&GlobalTransform>,
    mut states: Query<&mut FootIk>,
    mut transforms: Query<&mut Transform>,
    mut stats: ResMut<FootIkStats>,
    (mut land, mut todo): (Local<LandCache>, Local<Vec<Todo>>),
    (bridge, control): (Option<Res<nvf_codemods::codemod_p4a::Phase4aBridge>>, Option<Res<nvf_play::control::PlayerControl>>),
) {
    let t0 = std::time::Instant::now();
    let ease = 1.0 - (-EASE_RATE * time.delta_secs()).exp();
    let cam = camera.iter().next().map(|g| g.translation());
    // Feet a code mod poses are the mod's to place (codemod_motion.rs).
    let modded = crate::codemod_motion::mod_posed(bridge.as_deref(), "Bip01 L Thigh");
    if let Some(p) = phys.as_deref_mut() {
        p.world.update_queries();
    }

    // In first person the player's body is hung from the view (`player_body.rs`).
    let player_lies = control.as_deref().is_none_or(|c| c.third_person_view());
    // The player's body first, then the NPCs: (root, rig, may stand, the character's key).
    // Kept across frames; drained below, so it starts empty.
    todo.clear();
    if let Some((root, rig)) = body.as_deref().and_then(PlayerBody::third_rig) {
        let ch = phys.as_deref().and_then(|p| p.player.as_ref());
        let alive = !is_dead(script.as_deref(), FormId::PLAYER_REF.0);
        let stands = alive && ch.is_none_or(|c| c.grounded && !c.swimming) && !player_use.as_deref().is_some_and(PlayerUse::in_use);
        todo.push((root, rig, stands, ch.map(|c| c.key())));
    }
    for (e, rig, _, vis, dying, corpse, seated) in &actors {
        let ch = phys.as_deref().and_then(|p| p.npcs.get(&rig.reference)).map(|b| &b.ch);
        let alive = vis.get() && !dying && !corpse && !is_dead(script.as_deref(), rig.reference);
        let grounded = ch.is_none_or(|c| c.grounded && !c.swimming);
        // In a vehicle's seat no foot looks for the ground below (#11266).
        let rides = script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.vehicle_rider(FormId(rig.reference)).is_some());
        let stands = alive && !seated && grounded && !rides;
        if let Some(k) = [!alive, seated, !grounded].iter().position(|&b| b) {
            stats.out[k] += 1;
        }
        todo.push((e, rig.clone(), stands, ch.map(|c| c.key())));
    }

    for (root, rig, stands, key) in todo.drain(..) {
        let Ok(mut st) = states.get_mut(root) else { continue };
        let st = &mut *st;
        let Some(legs) = st.legs else { continue };
        let Ok(root_t) = transforms.get(root).copied() else { continue };
        let parent = parents.get(root).ok().and_then(|p| globals.get(p.parent()).ok()).map_or(Affine3A::IDENTITY, |g| g.affine());
        // Actor space (the root's own frame, z up, skeleton units) to Bevy world.
        let to_world = parent * root_t.compute_affine();
        let near = cam.is_none_or(|c| c.distance(to_world.translation.into()) <= ACTIVE_RADIUS);
        let active = settings.enabled && stands && near && !modded.contains(&rig.reference);
        if stands && !near {
            stats.out[3] += 1;
        }
        if active {
            stats.active += 1;
        }
        if !active && st.at_rest() && st.written_body.is_none() && st.written.iter().flatten().all(Option::is_none) {
            continue;
        }

        // The animated pose: local transforms with what was written last frame taken out.
        let local = |i: usize, st: &FootIk| -> Option<Transform> {
            let mut t = *transforms.get(rig.nodes[i]).ok()?;
            if i == legs.body {
                t.translation = animated_translation(t.translation, st.written_body);
                t.rotation = animated_rotation(t.rotation, st.written_turn);
            }
            for (s, leg) in legs.legs.iter().enumerate() {
                if let Some(b) = leg.iter().position(|&n| n == i) {
                    t.rotation = animated_rotation(t.rotation, st.written[s][b]);
                }
            }
            Some(t)
        };
        let actor_space = |i: usize, st: &FootIk| -> Option<Affine3A> {
            let mut m = Affine3A::IDENTITY;
            let mut n = i;
            while n != 0 {
                m = local(n, st)?.compute_affine() * m;
                n = rig.skel.parents[n]?;
            }
            Some(m)
        };
        let Some(body_parent) = rig.skel.parents[legs.body].and_then(|p| actor_space(p, st)) else { continue };
        let Some(body_local) = local(legs.body, st) else { continue };
        // Per side and bone: the actor-space transform and the local rotation, animated.
        let mut joints = [[Affine3A::IDENTITY; 3]; 2];
        let mut animated = [[Quat::IDENTITY; 3]; 2];
        let mut ok = true;
        for s in 0..2 {
            for b in 0..3 {
                match (actor_space(legs.legs[s][b], st), local(legs.legs[s][b], st)) {
                    (Some(m), Some(l)) => (joints[s][b], animated[s][b]) = (m, l.rotation),
                    _ => ok = false,
                }
            }
        }
        if !ok {
            continue;
        }

        let may_lie = rig.reference != FormId::PLAYER_REF.0 || player_lies;
        // A body the animation lays down goes onto the slope whole, its legs as animated.
        let hips = Vec3::from(joints[0][0].translation + joints[1][0].translation) * 0.5;
        let chest = legs.chest.and_then(|c| actor_space(c, st)).map(|m| Vec3::from(m.translation));
        let lying = chest.filter(|&c| active && may_lie && lies(hips, c, legs.hip_bind));
        let (mut want_lie, mut lie_height) = (Quat::IDENTITY, 0.0);
        if let Some(chest) = lying {
            let at = lying_probes(hips, chest);
            let from_world = to_world.inverse();
            let root_game = space::to_game(to_world.translation.into());
            let filter = Filter { exclude: key.into_iter().collect(), exclude_layers: layers::object_ignores().union(layers::actor_volumes()), ..Default::default() };
            let ground = at.map(|p| {
                let g = space::to_game(to_world.transform_point3(p.extend(0.0)));
                let z = if let Some(p) = phys.as_deref_mut() {
                    let hit = p.world.queries().ray([g[0], g[1], root_game[2] + PROBE_DOWN], [0.0, 0.0, -1.0], 2.0 * PROBE_DOWN, &filter);
                    hit.map(|hit| p.drawn_over(&hit))
                } else {
                    world.as_deref().and_then(|w| land.ground(w, Vec3::from(g))).map(|(z, _)| z)
                }?;
                Some(from_world.transform_point3(space::to_bevy([g[0], g[1], z])).z)
            });
            (want_lie, lie_height) = lie_on(at, ground);
        }

        // The ground under each ankle, against the root.
        let mut want_h = [0.0; 2];
        let mut want_tilt = [Quat::IDENTITY; 2];
        if active && lying.is_none() {
            let from_world = to_world.inverse();
            let root_game = space::to_game(to_world.translation.into());
            for s in 0..2 {
                let ankle = Vec3::from(joints[s][2].translation);
                let g = space::to_game(to_world.transform_point3(ankle));
                let ground: Ground = if let Some(p) = phys.as_deref_mut() {
                    let filter = Filter { exclude: key.into_iter().collect(), exclude_layers: layers::object_ignores().union(layers::actor_volumes()), ..Default::default() };
                    // On a model's drawn floor, not its collision when that lies lower
                    // (`PhysState::drawn_over`, floating-actors.md §7).
                    let hit = p.world.queries().ray([g[0], g[1], root_game[2] + PROBE_UP], [0.0, 0.0, -1.0], PROBE_UP + PROBE_DOWN, &filter);
                    hit.map(|hit| (p.drawn_over(&hit), Vec3::from(hit.normal)))
                } else {
                    world.as_deref().and_then(|w| land.ground(w, Vec3::from(g)))
                };
                stats.probes += 1;
                let Some((z, n)) = ground else { continue };
                stats.found += 1;
                let at = from_world.transform_point3(space::to_bevy([g[0], g[1], z]));
                if at.z > MAX_RAISE {
                    stats.inside += 1;
                    continue;
                }
                want_h[s] = at.z;
                let n_actor = from_world.transform_vector3(space::to_bevy(n.to_array())).normalize_or_zero();
                want_tilt[s] = tilt_onto(n_actor, planted(ankle.z - legs.ankle_bind[s]));
            }
        }
        let (want_drop, want_raise) = if lying.is_some() { (lie_height, [0.0; 2]) } else { drop_and_raise(want_h) };
        st.lie = st.lie.slerp(want_lie, ease).normalize();
        st.drop += (want_drop - st.drop) * ease;
        for s in 0..2 {
            st.raise[s] += (want_raise[s] - st.raise[s]) * ease;
            st.tilt[s] = st.tilt[s].slerp(want_tilt[s], ease).normalize();
        }

        if !active && st.at_rest() {
            // Back on the animation: give back what no clip poses.
            if let (Some(_), Ok(mut t)) = (st.written_body, transforms.get_mut(rig.nodes[legs.body])) {
                if t.translation != body_local.translation {
                    t.translation = body_local.translation;
                }
                if st.written_turn.is_some() && t.rotation != body_local.rotation {
                    t.rotation = body_local.rotation;
                }
            }
            for s in 0..2 {
                for b in 0..3 {
                    if let (Some(_), Ok(mut t)) = (st.written[s][b], transforms.get_mut(rig.nodes[legs.legs[s][b]])) {
                        if t.rotation != animated[s][b] {
                            t.rotation = animated[s][b];
                        }
                    }
                }
            }
            *st = FootIk { legs: Some(legs), tilt: [Quat::IDENTITY; 2], lie: Quat::IDENTITY, ..default() };
            continue;
        }

        // Lower or raise the body, and turn it onto the slope it lies on.
        let lower = Vec3::Z * st.drop;
        let turned = st.lie.angle_between(Quat::IDENTITY) >= 0.002;
        let placed = |p: Vec3| if turned { st.lie * p + lower } else { p + lower };
        let (body_t, body_r) = if turned {
            let parent_r = body_parent.to_scale_rotation_translation().1;
            let at = placed(body_parent.transform_point3(body_local.translation));
            (body_parent.inverse().transform_point3(at), (parent_r.inverse() * st.lie * parent_r * body_local.rotation).normalize())
        } else {
            (body_local.translation + body_parent.matrix3.inverse() * lower, body_local.rotation)
        };
        if let Ok(mut t) = transforms.get_mut(rig.nodes[legs.body]) {
            if t.translation != body_t {
                t.translation = body_t;
            }
            st.written_body = Some((body_local.translation, body_t));
            if turned || st.written_turn.is_some() {
                if t.rotation != body_r {
                    t.rotation = body_r;
                }
                st.written_turn = turned.then_some((body_local.rotation, body_r));
            }
        }
        let lie = if turned { st.lie } else { Quat::IDENTITY };
        // Bend each leg and lay its foot on the slope.
        for s in 0..2 {
            let [thigh, calf, foot] = joints[s];
            let rot = |m: &Affine3A| lie * m.to_scale_rotation_translation().1;
            let (h, k, a) = (placed(thigh.translation.into()), placed(calf.translation.into()), placed(foot.translation.into()));
            let target = a + Vec3::Z * st.raise[s];
            let (leg_turn, calf_turn) = two_bone(h, k, a, target, Vec3::Y);
            let thigh_r = (leg_turn * rot(&thigh)).normalize();
            let calf_r = (leg_turn * calf_turn * rot(&calf)).normalize();
            let foot_r = (st.tilt[s] * rot(&foot)).normalize();
            // The thigh's parent as animated, turned with a lying body.
            let thigh_parent = rot(&thigh) * animated[s][0].inverse();
            let new = [(thigh_parent.inverse() * thigh_r).normalize(), (thigh_r.inverse() * calf_r).normalize(), (calf_r.inverse() * foot_r).normalize()];
            for b in 0..3 {
                if let Ok(mut t) = transforms.get_mut(rig.nodes[legs.legs[s][b]]) {
                    if t.rotation != new[b] {
                        t.rotation = new[b];
                    }
                    st.written[s][b] = Some((animated[s][b], new[b]));
                }
            }
        }

        let raise = st.raise[0].max(st.raise[1]);
        let tilt = st.tilt.iter().map(|t| t.angle_between(Quat::IDENTITY)).fold(0.0, f32::max);
        if st.drop.abs() > 1.0 || raise > 1.0 {
            stats.placed.insert(rig.reference);
        }
        stats.largest_drop = stats.largest_drop.max(-st.drop);
        if raise > stats.largest_raise {
            (stats.largest_raise, stats.largest_raise_by) = (raise, rig.reference);
        }
        stats.largest_tilt = stats.largest_tilt.max(tilt);
        if turned {
            stats.lain.insert(rig.reference);
            stats.largest_lie = stats.largest_lie.max(lie.angle_between(Quat::IDENTITY));
        }
    }
    stats.total += t0.elapsed();
    stats.frames += 1;
}

/// The run's foot placement when the app exits (smoke tests read it).
fn report(mut exit: MessageReader<AppExit>, stats: Res<FootIkStats>) {
    if exit.read().next().is_none() {
        return;
    }
    let player = stats.placed.contains(&FormId::PLAYER_REF.0);
    info!(
        "foot ik: {} actors with legs, {} actors stood on uneven ground ({}the player), largest body drop {:.1} units, foot raise {:.1} units ({:08X}), foot tilt {:.0}°; {} actors laid along a slope, {:.0}° at most; ground found under {} of {} feet looked at ({} too high to stand on); {} actor-frames placed, left out {} hidden or dead, {} seated, {} off the ground, {} far; {:.3} ms a frame",
        stats.rigged,
        stats.placed.len(),
        if player { "" } else { "not " },
        stats.largest_drop,
        stats.largest_raise,
        stats.largest_raise_by,
        stats.largest_tilt.to_degrees(),
        stats.lain.len(),
        stats.largest_lie.to_degrees(),
        stats.found,
        stats.probes,
        stats.inside,
        stats.active,
        stats.out[0],
        stats.out[1],
        stats.out[2],
        stats.out[3],
        if stats.frames > 0 { stats.total.as_secs_f64() * 1000.0 / stats.frames as f64 } else { 0.0 }
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 1e-3
    }

    /// A leg standing straight down from a hip 60 up: knee at 32, ankle at 6.
    fn leg() -> (Vec3, Vec3, Vec3) {
        (Vec3::new(0.0, 0.0, 60.0), Vec3::new(0.0, 0.5, 32.0), Vec3::new(0.0, 0.0, 6.0))
    }

    fn solve(t: Vec3) -> (Vec3, Vec3) {
        let (h, k, a) = leg();
        let (legq, calfq) = two_bone(h, k, a, t, Vec3::Y);
        let k2 = h + legq * (k - h);
        let a2 = k2 + legq * calfq * (a - k);
        (k2, a2)
    }

    #[test]
    fn broken_legs_and_targets_are_left_alone() {
        let (h, k, a) = leg();
        let id = (Quat::IDENTITY, Quat::IDENTITY);
        assert_eq!(two_bone(h, Vec3::NAN, a, a, Vec3::Y), id);
        assert_eq!(two_bone(h, k, a, Vec3::new(0.0, f32::INFINITY, 0.0), Vec3::Y), id);
        // Bones so unequal that rounding crosses the clamp bounds.
        assert_eq!(two_bone(Vec3::ZERO, Vec3::new(0.0, 0.0, 1e9), Vec3::new(0.0, 0.0, 1e9 + 1e-3), Vec3::ONE, Vec3::Y), id);
        assert_eq!(tilt_onto(Vec3::new(0.1, 0.0, 1.0), f32::NAN), Quat::IDENTITY);
    }

    #[test]
    fn the_ankle_reaches_a_raised_target() {
        let (h, k, a) = leg();
        let t = a + Vec3::Z * 15.0;
        let (k2, a2) = solve(t);
        assert!(close(a2, t), "{a2} vs {t}");
        // Bone lengths kept, the knee forward of the hip-ankle line.
        assert!(((k2 - h).length() - (k - h).length()).abs() < 1e-3);
        assert!(((a2 - k2).length() - (a - k).length()).abs() < 1e-3);
        assert!(k2.y > k.y, "the knee bends forward");
    }

    #[test]
    fn a_target_out_of_reach_gives_a_straight_leg_towards_it() {
        let (h, _, a) = leg();
        let (_, a2) = solve(a - Vec3::Z * 50.0);
        assert!(a2.z < a.z && a2.z > a.z - 5.0);
        assert!(a2.x.abs() < 1e-3);
        let _ = h;
    }

    #[test]
    fn a_straight_leg_bends_its_knee_forward() {
        let h = Vec3::new(0.0, 0.0, 60.0);
        let k = Vec3::new(0.0, 0.0, 33.0);
        let a = Vec3::new(0.0, 0.0, 6.0);
        let t = a + Vec3::Z * 10.0;
        let (legq, calfq) = two_bone(h, k, a, t, Vec3::Y);
        let k2 = h + legq * (k - h);
        let a2 = k2 + legq * calfq * (a - k);
        assert!(close(a2, t), "{a2}");
        assert!(k2.y > 0.5, "{k2}");
    }

    #[test]
    fn the_lower_foot_lowers_the_body() {
        let (drop, raise) = drop_and_raise([8.0, -6.0]);
        assert_eq!(drop, -6.0);
        assert_eq!(raise, [14.0, 0.0]);
        let (drop, raise) = drop_and_raise([3.0, 2.0]);
        assert_eq!(drop, 0.0);
        assert_eq!(raise, [3.0, 2.0]);
        let (drop, _) = drop_and_raise([-100.0, 0.0]);
        assert_eq!(drop, -MAX_DROP);
    }

    #[test]
    fn a_body_lies_with_its_hips_low_and_its_trunk_level() {
        let bind = 67.0;
        // Prone, and prone on the elbows to aim.
        assert!(lies(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, 40.0, 12.0), bind));
        assert!(lies(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, 36.0, 26.0), bind));
        // Standing, crouched, sitting on the floor.
        assert!(!lies(Vec3::new(0.0, 0.0, 67.0), Vec3::new(0.0, 5.0, 105.0), bind));
        assert!(!lies(Vec3::new(0.0, 0.0, 38.0), Vec3::new(0.0, 22.0, 68.0), bind));
        assert!(!lies(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, -8.0, 48.0), bind));
    }

    /// The ground of a plane rising `x` and `y` per unit, `z` high at the root, under a body
    /// lying towards +y.
    fn on_plane(x: f32, y: f32, z: f32) -> ([Vec2; 5], [Option<f32>; 5]) {
        let at = lying_probes(Vec3::new(0.0, -5.0, 10.0), Vec3::new(0.0, 35.0, 12.0));
        (at, at.map(|p| Some(z + x * p.x + y * p.y)))
    }

    #[test]
    fn a_lying_body_goes_along_the_slope() {
        for (x, y, z) in [(0.0, 0.5, 0.0), (0.0, -0.7, 4.0), (0.3, 0.0, 0.0), (0.2, 0.4, -6.0)] {
            let (at, ground) = on_plane(x, y, z);
            let (turn, height) = lie_on(at, ground);
            // Every point of the body's floor comes to lie on the plane.
            for p in [Vec3::ZERO, Vec3::new(0.0, 50.0, 0.0), Vec3::new(15.0, -45.0, 0.0)] {
                let q = turn * p + Vec3::Z * height;
                assert!((q.z - (z + x * q.x + y * q.y)).abs() < 1e-2, "{p} comes to {q} on ({x}, {y}, {z})");
            }
        }
        let (at, ground) = on_plane(0.0, 0.0, 0.0);
        let (turn, height) = lie_on(at, ground);
        assert!(turn.angle_between(Quat::IDENTITY) < 1e-3 && height.abs() < 1e-3);
    }

    #[test]
    fn ledges_and_missing_ground_leave_a_lying_body_level() {
        let (at, mut ground) = on_plane(0.0, 1.4, 0.0);
        assert_eq!(lie_on(at, ground), (Quat::IDENTITY, 0.0));
        (_, ground) = on_plane(0.0, 0.3, 0.0);
        ground[1] = None;
        assert_eq!(lie_on(at, ground), (Quat::IDENTITY, 0.0));
        // A wall at one side only: along the slope, not rolled.
        (_, ground) = on_plane(0.0, 0.3, 0.0);
        let along = lie_on(at, ground).0;
        ground[2] = Some(60.0);
        assert!(lie_on(at, ground).0.angle_between(along) < 1e-3);
        // Over a crest it rests on the middle.
        let (_, mut ground) = on_plane(0.0, 0.0, 0.0);
        ground[4] = Some(6.0);
        assert!((lie_on(at, ground).1 - 6.0).abs() < 1e-3);
    }

    #[test]
    fn a_body_under_a_table_stays_on_the_floor() {
        // All the rays meet the top, or those of the half that is under it.
        for over in [vec![0, 1, 2, 3, 4], vec![0, 2, 3, 4], vec![0], vec![1]] {
            for top in [35.0, 50.0] {
                let (at, mut ground) = on_plane(0.0, 0.0, 0.0);
                for &i in &over {
                    ground[i] = Some(top);
                }
                assert_eq!(lie_on(at, ground), (Quat::IDENTITY, 0.0), "{over:?} under {top}");
            }
        }
    }

    #[test]
    fn a_crate_at_the_head_or_the_side_does_not_tilt_a_lying_body() {
        let (at, mut ground) = on_plane(0.0, 0.0, 0.0);
        ground[0] = Some(30.0);
        assert_eq!(lie_on(at, ground), (Quat::IDENTITY, 0.0));
        for (side, top) in [(2, 30.0), (3, 30.0), (2, 18.0), (3, 18.0), (2, 10.0), (3, 10.0)] {
            let (at, mut ground) = on_plane(0.0, 0.0, 0.0);
            ground[side] = Some(top);
            let (turn, height) = lie_on(at, ground);
            assert!(turn.angle_between(Quat::IDENTITY) < 1e-3 && height.abs() < 1e-3, "{top} high at side {side}");
        }
    }

    #[test]
    fn a_foot_tilts_onto_the_slope_within_its_limit() {
        let slope = |deg: f32| Vec3::new(0.0, -deg.to_radians().sin(), deg.to_radians().cos());
        let t = tilt_onto(slope(20.0), 1.0);
        assert!(close(t * Vec3::Z, slope(20.0)));
        let t = tilt_onto(slope(60.0), 1.0);
        assert!((t.angle_between(Quat::IDENTITY) - MAX_TILT).abs() < 1e-3);
        assert_eq!(tilt_onto(slope(20.0), 0.0), Quat::IDENTITY);
        assert_eq!(planted(0.0), 1.0);
        assert_eq!(planted(LIFTED + 1.0), 0.0);
    }

    #[test]
    fn a_written_translation_is_not_taken_for_the_animation() {
        let (base, w) = (Vec3::new(0.0, 0.0, 65.0), Vec3::new(0.0, 0.0, 60.0));
        assert_eq!(animated_translation(w, Some((base, w))), base);
        assert_eq!(animated_translation(Vec3::Z * 66.0, Some((base, w))), Vec3::Z * 66.0);
    }
}
