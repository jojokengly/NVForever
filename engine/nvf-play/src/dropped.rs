//! Dropped items: references the simulation creates at run time (`World::drop_item`,
//! FormIDs from 0xFF000000). They are not in the plugins, so render streaming
//! (`engine/nvforever`) and the placed-reference paths know nothing of them; this module
//! draws them and `crate::phys` gives them collision.
//!
//! - Drawing: every frame the created references the simulation holds are compared with
//!   what is drawn ([`plan`]). A present one whose render cell is loaded gets its base
//!   form's model, at the simulation's pose, as children of that cell's entity (the
//!   [`RenderCell`] nvforever puts on each cell it streams in), so it goes when render
//!   streaming drops the cell or a door reloads everything, and comes back with the cell.
//!   Its mesh entities carry `RefVisual(id)`, so the crosshair's render-bounds fallback
//!   finds it like a placed item. A taken one (`RefState::deleted`) is despawned; one
//!   that moved (falling, settling, pushed) follows the simulation's pose; while its body
//!   moves it is drawn between the last two physics steps instead
//!   (`crate::phys::PhysState::drawn_ref_pose`), as smoothly as the frame rate allows. Markers and
//!   bases of a type placed references are not drawn for (PlaceAtMe of an explosion) draw
//!   nothing ([`draws_model`]).
//! - Physics (`crate::phys`): its model's collision objects, dynamic when the model says
//!   so, loaded and unloaded with its physics cell; while it moves the body's pose is
//!   written back to the simulation's reference ([`ref_pose_from_body`]), so a cell
//!   reload, a snapshot or a resume puts it where it came to rest.
//!
//! What the game does (docs/spec-notes/simulation.md §5 "Dropping and taking back"):
//! a drop makes one reference per group of identical extra data, 50 units ahead of and 30
//! above the holder [observed]. That the dropped item then falls under its model's Havok
//! collision is [hypothesis]: after a scripted `player.Drop` the game reported the same
//! position for 10 s [observed], while clutter moved by `SetPos` fell and rolled
//! [observed, physics.md §4.2]; a drop from the inventory menu is not captured
//! (capture for the owner: simulation.md §5). The player's own drop from the inventory
//! menu is placed by design instead (`World::player_drop_item_at`): at chest height, each
//! new reference in the next free place of a ring around the player.

use crate::phys::cells::{PhysCell, Space};
use crate::sim::SimState;
use crate::{PlaySet, PlayWorld, RefVisual, RenderCell};
use bevy::math::Affine3A;
use bevy::prelude::*;
use fnv_collide::Iso;
use fnv_phys::BodyState;
use fnv_sim::world::RefState;
use fnv_sim::FormId;
use fnv_world::transform::{mul, ref_rotation, transpose};
use fnv_world::{cell_of, WorldIndex};
use nvf_assets::model::ModelCtx;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The render cell a created reference belongs to: its interior cell, or the exterior
/// grid square containing its position in its cell's worldspace (the rule render
/// streaming assigns persistent references by). `None` when its cell is unknown.
pub fn render_cell(index: &WorldIndex, s: &RefState) -> Option<RenderCell> {
    use crate::codemod_hooks::consts::{CODEMOD_INTERIOR_CELL_FORM_BASE, CODEMOD_INTERIOR_CELL_FORM_END};

    let id = s.cell?.0;
    let Some(c) = index.cells.get(&id) else {
        // [design] Runtime interiors have no plugin record. The loaded render
        // and physics cells still decide whether this reference is resident.
        return (CODEMOD_INTERIOR_CELL_FORM_BASE..CODEMOD_INTERIOR_CELL_FORM_END)
            .contains(&id)
            .then_some(RenderCell::Interior(id));
    };
    Some(match c.world {
        None => RenderCell::Interior(c.form_id),
        Some(world) => {
            let (x, y) = cell_of(s.pos[0], s.pos[1]);
            RenderCell::Exterior { world, x, y }
        }
    })
}

/// The physics cell holding a created reference while the player is in `space` of
/// worldspace `world`; `None` when it is elsewhere.
pub fn phys_cell(index: &WorldIndex, world: u32, space: Space, s: &RefState) -> Option<PhysCell> {
    match (render_cell(index, s)?, space) {
        (RenderCell::Interior(id), Space::Interior(here)) if id == here => Some(PhysCell::Interior(id)),
        (RenderCell::Exterior { world: w, x, y }, Space::Exterior) if w == world => Some(PhysCell::Exterior(x, y)),
        _ => None,
    }
}

/// Whether a created reference stands in the world as a dropped item, drawn and collided:
/// not taken or deleted, enabled, and not a shot's reference for scripts (the shot's
/// flying model is `shot_fx`'s, `RefState::shot`, #2186).
pub fn present(s: &RefState) -> bool {
    !s.deleted() && s.enabled() && !s.shot
}

/// Whether a created reference of base `edid` is an ash or goo pile (`DefaultAshPile1`,
/// `DefaultAshPile2`, `fnv_game::ash_piles`; any `DefaultAshPile*` or `DefaultGooPile*`):
/// static once made, no physics and no collision, whatever its model says (owner
/// decision 2026-12-04, #5909; ash-piles.md §3). It lies where the body was, is drawn,
/// targeted by its bounds and searched.
pub fn is_static_pile(edid: Option<&str>) -> bool {
    edid.is_some_and(|e| {
        let e = e.to_ascii_lowercase();
        e.starts_with("defaultashpile") || e.starts_with("defaultgoopile")
    })
}

/// Where a created reference is drawn (or should be).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub cell: RenderCell,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
}

impl Placed {
    /// The created references the simulation wants drawn: present, with a known cell.
    pub fn wanted<'a>(index: &WorldIndex, created: impl Iterator<Item = (FormId, &'a RefState)>) -> BTreeMap<u32, Placed> {
        created
            .filter(|(_, s)| present(s))
            .filter_map(|(id, s)| Some((id.0, Placed { cell: render_cell(index, s)?, pos: s.pos, rot: s.rot })))
            .collect()
    }

    /// Placement in game space: `p' = pos + R(rot) p` (created references have scale 1).
    pub fn affine(&self) -> Affine3A {
        let m = Mat3::from_cols_array(&ref_rotation(self.rot)).transpose(); // row-major
        Affine3A::from_mat3_translation(m, Vec3::from_array(self.pos))
    }
}

/// What to change so that the drawn created references match the simulation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Drawn, but taken, gone from the simulation, moved to another cell, or in a cell
    /// that is no longer loaded.
    pub despawn: Vec<u32>,
    /// Wanted in a loaded cell and not drawn there (including those just despawned to
    /// move cells).
    pub spawn: Vec<u32>,
    /// Drawn in the right cell, at an old pose.
    pub moved: Vec<u32>,
}

pub fn plan(wanted: &BTreeMap<u32, Placed>, drawn: &BTreeMap<u32, Placed>, loaded: impl Fn(RenderCell) -> bool) -> Plan {
    let mut p = Plan::default();
    for (&id, d) in drawn {
        match wanted.get(&id) {
            Some(w) if w.cell == d.cell && loaded(w.cell) => {
                if w.pos != d.pos || w.rot != d.rot {
                    p.moved.push(id);
                }
            }
            _ => p.despawn.push(id),
        }
    }
    for (&id, w) in wanted {
        if loaded(w.cell) && (!drawn.contains_key(&id) || p.despawn.contains(&id)) {
            p.spawn.push(id);
        }
    }
    p
}

/// The reference pose (position, row-major rotation) of a body placed at `ref ∘ local`
/// (`local` the collision object's node and body transforms, its translation scaled by
/// the reference's `scale`), as `fnv_phys::PhysWorld::add_ref` places it: `R = R_body
/// R_localᵀ`, `t = t_body − R (scale · t_local)`.
pub fn ref_pose_from_body(body: &BodyState, local: &Iso, scale: f32) -> ([f32; 3], [f32; 9]) {
    let r = mul(&body.rotation, &transpose(&local.rotation));
    let t = local.translation.map(|v| v * scale);
    let rt = [r[0] * t[0] + r[1] * t[1] + r[2] * t[2], r[3] * t[0] + r[4] * t[1] + r[5] * t[2], r[6] * t[0] + r[7] * t[1] + r[8] * t[2]];
    let b = body.translation;
    ([b[0] - rt[0], b[1] - rt[1], b[2] - rt[2]], r)
}

/// The body pose (translation, row-major rotation) of a reference placed at `pos`,
/// `rot`: [`ref_pose_from_body`] the other way, `R_body = R R_local`, `t_body = t + R
/// (scale · t_local)`.
pub fn body_pose_from_ref(pos: [f32; 3], rot: &[f32; 9], local: &Iso, scale: f32) -> ([f32; 3], [f32; 9]) {
    let r = mul(rot, &local.rotation);
    let t = local.translation.map(|v| v * scale);
    let rt = [rot[0] * t[0] + rot[1] * t[1] + rot[2] * t[2], rot[3] * t[0] + rot[4] * t[1] + rot[5] * t[2], rot[6] * t[0] + rot[7] * t[1] + rot[8] * t[2]];
    ([pos[0] + rt[0], pos[1] + rt[1], pos[2] + rt[2]], r)
}

/// The model a created reference draws and collides with: its base form's world model
/// (armour's MOD2 ground object, a weapon's MOD4, else MODL:
/// `BaseObject::world_model_path`), except SpeedTree models, which items never use. A
/// weapon with mods on (`mods`, the reference's `Extra::mods`) draws the third-person
/// model of its mods instead ([`modded_model`]; weapon-mods.md §3 "In the world").
pub fn model_path(d: &crate::PlayData, base: FormId, mods: u8) -> Option<String> {
    if mods != 0 {
        let w = fnv_actor::records::ActorForms::weapon_record(d.lo, d.schema, base);
        if let Some(path) = modded_model(w.as_ref(), mods) {
            return Some(path);
        }
    }
    let b = fnv_world::placed::base_object(d.lo, d.schema, base.0)?;
    b.world_model_path().filter(|m| !m.ends_with(".spt"))
}

/// The descriptor a created reference of `base` is drawn with: the reference's own, the
/// model it was placed with (a placed clone's SetModelPath changes only later placements,
/// #9132), else the alias's current one.
fn scene_descriptor(world: &fnv_sim::World<'_>, base: FormId, reference: Option<FormId>) -> Option<fnv_sim::world::TemporarySceneBase> {
    reference.and_then(|r| world.temporary_scene_placement(r)).or_else(|| world.temporary_scene_base(base).cloned())
}

/// The same resolved model for created drawing and collision. Session aliases keep
/// their identity, with immutable metadata from their known authored original; the
/// model is the one `reference` (when given) was placed with.
pub fn created_model_path(d: &crate::PlayData, world: &fnv_sim::World<'_>, base: FormId, reference: Option<FormId>, mods: u8) -> Option<String> {
    match scene_descriptor(world, base, reference) {
        Some(descriptor) => {
            let path = match &descriptor.model_override {
                Some(path) if path.trim().is_empty() => None,
                Some(path) => Some(fnv_actor::resolve::mesh_path(path)).filter(|p| !p.ends_with(".spt")),
                None => model_path(d, descriptor.original, mods),
            };
            // A magazine using a marker model is hidden by the draw gate. It should
            // not acquire collision through the same path.
            path.filter(|path| world.forms.sig(descriptor.original) != Some(*b"MISC") || !crate::script_draw::is_marker(path))
        }
        None => model_path(d, base, mods),
    }
}

fn created_draws_model(d: &crate::PlayData, world: &fnv_sim::World<'_>, base: FormId, reference: Option<FormId>, mods: u8) -> bool {
    let Some(descriptor) = scene_descriptor(world, base, reference) else { return draws_model(d, base, mods) };
    // A selected replacement NIF may differ from an authored SpeedTree model.
    // Type comes from the original; drawable model kind comes from the same
    // selected path physics consumes, rather than the original's stale path.
    fnv_world::placed::base_object(d.lo, d.schema, descriptor.original.0)
        .is_some_and(|b| fnv_sim::world::TemporarySceneBase::supports_kind(b.sig))
        && created_model_path(d, world, base, reference, mods).is_some_and(|path| !crate::script_draw::is_marker(&path))
}

/// Whether a created reference draws the model [`model_path`] gives: the rule placed
/// references are drawn by (`crate::script_draw`), so a marker made at run time is as
/// unseen as a placed one and an explosion's reference draws no effect model. The
/// reference itself stays for scripts, and [`model_path`] stays the collision's model.
pub fn draws_model(d: &crate::PlayData, base: FormId, mods: u8) -> bool {
    fnv_world::placed::base_object(d.lo, d.schema, base.0).is_none_or(|b| crate::script_draw::drawn_type(&b)) && !model_path(d, base, mods).is_some_and(|m| crate::script_draw::is_marker(&m))
}

/// The mod flags a weapon reference of `base` (an authored base, not a session alias) is
/// drawn with: `mods`, or none when the combination's own model is in no archive or
/// folder (`exists`, asked its `meshes\` path), so it draws its plain model instead of
/// nothing, as a held weapon does (`fnv_actor::records::Weapon::forget_missing_mod_models`,
/// #6087).
pub fn drawn_mods(d: &crate::PlayData, base: FormId, mods: u8, exists: impl Fn(&str) -> bool) -> u8 {
    if mods != 0 && modded_model(fnv_actor::records::ActorForms::weapon_record(d.lo, d.schema, base).as_ref(), mods).is_some_and(|p| !exists(&p)) {
        0
    } else {
        mods
    }
}

/// The alternate textures of the model [`model_path`] gives: the base's world-model
/// list (`BaseObject::world_alt_textures`), none for a modded weapon's own model
/// (docs/spec-notes/texture-swaps.md §4).
pub fn model_swaps(d: &crate::PlayData, base: FormId, mods: u8) -> Vec<fnv_world::alt_textures::AltTexture> {
    if mods != 0 && modded_model(fnv_actor::records::ActorForms::weapon_record(d.lo, d.schema, base).as_ref(), mods).is_some() {
        return Vec::new();
    }
    fnv_world::placed::base_object(d.lo, d.schema, base.0).map(|b| b.world_alt_textures).unwrap_or_default()
}

/// The archive path of the third-person model of weapon `w` with the mod flags `mods` on
/// (`Weapon::model_for`: the combination's `MWD` model, else the plain MODL); `None` with
/// no mods or no weapon, for the plain world model.
pub fn modded_model(w: Option<&fnv_actor::records::Weapon>, mods: u8) -> Option<String> {
    (mods & 7 != 0).then_some(())?;
    w?.model_for(false, mods).map(fnv_actor::resolve::mesh_path)
}

/// Marks the root entity of a drawn created reference (child of its cell's entity).
#[derive(Component, Clone, Copy, Debug)]
pub struct DroppedRoot(pub u32);

/// On a [`DroppedRoot`]: the model drawn (under meshes), for JIP's NIF block functions
/// (nvforever nif_mirror.rs reads the tree of an item drawn as flat shapes from it, #2132).
#[derive(Component, Clone, Debug)]
pub struct DroppedModel(pub String);

/// A drawn created reference.
#[derive(Debug, Clone, Copy)]
pub struct DrawnRef {
    pub root: Entity,
    /// The cell entity it was spawned under.
    pub cell_entity: Entity,
    pub at: Placed,
    /// The base form it was drawn as.
    pub base: FormId,
}

/// Drawn created references by FormID.
#[derive(Resource, Default)]
pub struct Drawn(pub BTreeMap<u32, DrawnRef>);

pub struct DroppedPlugin;

impl Plugin for DroppedPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Drawn>().add_systems(Update, sync_drawn.in_set(PlaySet::Sync));
    }
}

type Cells<'w, 's> = Query<'w, 's, (Entity, &'static RenderCell, &'static Transform), Without<DroppedRoot>>;

/// An add-on node (`BSValueNode`) of a created reference's model, ADDN node `index`:
/// nvforever's particles (`particles.rs`) make it emit that add-on's particle effect, as
/// a placed reference's does. Without it a fire a script places (the vanilla
/// `FXFireSmall01`, whose flames are its add-on node's) showed no flames. In single player
/// too [hypothesis: the original's created references emit as its placed ones do;
/// observer check 4884-placeatme-light-sheds-light].
#[derive(Component, Debug, Clone, Copy)]
pub struct AddonNode {
    pub reference: u32,
    pub index: i32,
}

/// On the root of a created reference whose base is a light (LIGH): nvforever's lights
/// (`lights::dropped_lights`) give it the light a placed reference of that base sheds,
/// flicker included. Without it a light a script places (`PlaceAtMe FireBrightOrange`)
/// lit nothing. In single player too [hypothesis: the original's created lights shed
/// light as its placed ones do; observer check 4884-placeatme-light-sheds-light].
#[derive(Component, Debug, Clone, Copy)]
pub struct DroppedLight {
    pub reference: u32,
    pub base: u32,
}

/// Whether base form `base` is a light (LIGH).
pub fn is_light(d: &crate::PlayData, base: FormId) -> bool {
    fnv_world::placed::base_object(d.lo, d.schema, base.0).is_some_and(|b| &b.sig == b"LIGH")
}

/// Bring the drawn created references in line with the simulation ([`plan`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct DroppedSyncKey {
    epoch: u64,
    non_actor_gen: u64,
    cell_count: usize,
    cell_sig: u64,
    drawn_len: usize,
}

#[inline]
fn next_sync_key(pending_spawn: bool, key: DroppedSyncKey) -> Option<DroppedSyncKey> {
    (!pending_spawn).then_some(key)
}

#[allow(clippy::too_many_arguments)]
fn sync_drawn(
    mut commands: Commands,
    d: Res<PlayWorld>,
    sim: Res<SimState>,
    cells: Cells,
    roots: Query<(), With<DroppedRoot>>,
    mut transforms: Query<&mut Transform, With<DroppedRoot>>,
    mut drawn: ResMut<Drawn>,
    mut models: ModelCtx,
    mut not_drawn: Local<BTreeSet<(FormId, u8)>>,
    mut last_sync: Local<Option<DroppedSyncKey>>,
    mut refresh: Option<ResMut<crate::script_draw::ModelRefresh>>,
    phys: Option<Res<crate::phys::PhysState>>,
) {
    let redraw_empty = phys.as_deref().is_none_or(|p| p.between.redraw.is_empty());
    let mut cell_count = 0usize;
    let mut cell_sig = 0u64;
    for (e, _, t) in &cells {
        cell_count += 1;
        let bits = e.to_bits()
            ^ ((t.translation.x.to_bits() as u64) << 1)
            ^ ((t.translation.y.to_bits() as u64).rotate_left(21))
            ^ ((t.translation.z.to_bits() as u64).rotate_left(42));
        cell_sig = cell_sig.wrapping_add(bits.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    }
    let sync_key = DroppedSyncKey {
        epoch: sim.world.created_epoch(),
        non_actor_gen: sim.world.non_actor_created_gen(),
        cell_count,
        cell_sig,
        drawn_len: drawn.0.len(),
    };
    let refreshing = refresh.as_ref().is_some_and(|b| b.ids().any(|id| drawn.0.contains_key(&id)));
    if !refreshing && *last_sync == Some(sync_key) {
        if redraw_empty {
            return;
        }
        // Only physics-driven dropped items moved this frame: update their transforms
        // directly without scanning `sim.world.non_actor_created()` or rebuilding the spawn plan [design].
        if let Some(p) = phys.as_deref() {
            for &id in &p.between.redraw {
                let Some(r) = drawn.0.get(&id) else { continue };
                let Some(origin) = cells.get(r.cell_entity).ok().map(|(_, _, t)| t.translation) else { continue };
                let Ok(mut t) = transforms.get_mut(r.root) else { continue };
                let at = p.drawn_ref_pose(id).map_or_else(|| r.at.affine(), |(pos, rot)| crate::moved::ref_affine_matrix(pos, &rot, 1.0));
                *t = Transform::from_matrix(Mat4::from(Affine3A::from_translation(-origin) * at));
            }
        }
        return;
    }
    let loaded: HashMap<RenderCell, (Entity, Vec3)> = cells.iter().map(|(e, c, t)| (*c, (e, t.translation))).collect();
    // Drawn under a cell entity that is gone (render streaming, door travel: the root
    // went with it) or was replaced by a new load of the same cell in one frame.
    drawn.0.retain(|id, r| {
        let kept = roots.contains(r.root) && loaded.get(&r.at.cell).is_some_and(|(e, _)| *e == r.cell_entity);
        if !kept {
            commands.entity(r.root).try_despawn();
            info!("dropped reference 0x{id:08X} no longer drawn ({:?} was unloaded)", r.at.cell);
        }
        kept
    });
    // Another reference has the number now (a co-op host that loaded a save gives its
    // numbers again): drawn anew, not moved.
    drawn.0.retain(|id, r| {
        let kept = sim.world.peek(FormId(*id)).is_none_or(|s| s.base == r.base);
        if !kept {
            commands.entity(r.root).try_despawn();
            info!("dropped reference 0x{id:08X} no longer drawn (its number is another reference's)");
        }
        kept
    });
    // Created actors (PlaceAtMe of an actor base) are actors, drawn and moved by the
    // engine's residents (nvforever `residents.rs`), not dropped items.
    let forms = sim.world.forms;
    let wanted = Placed::wanted(d.index, sim.world.non_actor_created().filter(|(_, s)| !fnv_game::ai::is_actor_base(forms, s.base)));
    let was: BTreeMap<u32, Placed> = drawn.0.iter().map(|(&id, r)| (id, r.at)).collect();
    let p = plan(&wanted, &was, |c| loaded.contains_key(&c));
    for id in &p.despawn {
        if let Some(DrawnRef { root, at, .. }) = drawn.0.remove(id) {
            commands.entity(root).try_despawn();
            let why = if wanted.contains_key(id) { "left its cell" } else { "taken" };
            info!("dropped reference 0x{id:08X} no longer drawn ({why}; was in {:?})", at.cell);
        }
    }
    for id in p.moved {
        let w = wanted[&id];
        let Some(r) = drawn.0.get_mut(&id) else { continue };
        if let (Ok(mut t), Some((_, origin))) = (transforms.get_mut(r.root), loaded.get(&w.cell)) {
            *t = Transform::from_matrix(Mat4::from(Affine3A::from_translation(-*origin) * w.affine()));
        }
        r.at = w;
    }
    // Falling, rolling or carried: drawn between the last two physics steps every frame
    // while its body moves, and once more where it came to rest (`PhysState::between`);
    // the simulation keeps the stepped pose.
    for &id in phys.as_deref().map_or(&[][..], |p| &p.between.redraw) {
        let Some(r) = drawn.0.get(&id) else { continue };
        let (Ok(mut t), Some((_, origin))) = (transforms.get_mut(r.root), loaded.get(&r.at.cell)) else { continue };
        let at = phys.as_deref().and_then(|p| p.drawn_ref_pose(id)).map_or_else(|| r.at.affine(), |(pos, rot)| crate::moved::ref_affine_matrix(pos, &rot, 1.0));
        *t = Transform::from_matrix(Mat4::from(Affine3A::from_translation(-*origin) * at));
    }
    let mut pending_spawn = false;
    // Only surviving roots need a forced spawn. A normal cell move already scheduled one.
    let mut spawn = p.spawn;
    if let Some(batch) = refresh.as_ref() {
        spawn.extend(batch.ids().filter(|id| drawn.0.contains_key(id) && wanted.contains_key(id)));
    }
    for id in spawn {
        let w = wanted[&id];
        let (cell_e, origin) = loaded[&w.cell];
        let Some((base, mods)) = sim.world.peek(FormId(id)).map(|s| (s.base, s.extra.mods)) else { continue };
        let original = sim.world.temporary_scene_base(base).map_or(base, |descriptor| descriptor.original);
        let shown_mods = drawn_mods(&d, original, mods, |p| models.data.vfs.exists(p));
        if shown_mods != mods {
            warn_once!("dropped reference 0x{id:08X}: the model of its mods is in no archive or folder; it draws its plain model (#6087)");
        }
        let mods = shown_mods;
        let light = is_light(&d, base);
        let old = drawn.0.get(&id).map(|r| r.root);
        let t = old.and_then(|e| transforms.get(e).ok().copied())
            .unwrap_or_else(|| Transform::from_matrix(Mat4::from(Affine3A::from_translation(-origin) * w.affine())));
        let override_path = refresh.as_ref().and_then(|b| b.path(id)).map(str::to_owned);
        // A created light with no model (a script's `PlaceAtMe` of a LIGH): a root that
        // only holds its light ([`DroppedLight`]).
        if light && override_path.is_none() && created_model_path(&d, &sim.world, base, Some(FormId(id)), mods).is_none() {
            if old.is_some() {
                continue;
            }
            let root = commands.spawn((Name::new(format!("Dropped {id:08X}")), DroppedRoot(id), DroppedLight { reference: id, base: base.0 }, t, Visibility::default(), ChildOf(cell_e))).id();
            info!("dropped reference 0x{id:08X} drawn: light {base}, no model, in {:?} at ({:.1}, {:.1}, {:.1})", w.cell, w.pos[0], w.pos[1], w.pos[2]);
            drawn.0.insert(id, DrawnRef { root, cell_entity: cell_e, at: w, base });
            continue;
        }
        // Known from the records alone, so asked once: such a reference is in the plan every frame.
        if not_drawn.contains(&(base, mods)) {
            continue;
        }
        if !created_draws_model(&d, &sim.world, base, Some(FormId(id)), mods) {
            info!("dropped reference 0x{id:08X}: base {base} draws nothing (a marker, or a type with no model in the world)");
            // A temporary clone's model can change between its placements (#9132): not
            // known from the records alone, so not remembered by base.
            if sim.world.temporary_scene_base(base).is_none() {
                not_drawn.insert((base, mods));
            }
            continue;
        }
        let Some(path) = override_path.or_else(|| created_model_path(&d, &sim.world, base, Some(FormId(id)), mods)) else {
            warn_once!("dropped reference 0x{id:08X}: base {base} has no model to draw");
            pending_spawn = true;
            continue;
        };
        let swaps = model_swaps(&d, original, mods);
        let Some(model) = models.model_swapped(&path, false, &swaps) else {
            warn_once!("dropped reference 0x{id:08X}: model {path} could not be loaded");
            pending_spawn = true;
            continue;
        };
        // `ChildOf` on the new entity (not a command on the cell): if render streaming
        // despawns the cell this frame, the relationship is dropped with a warning and
        // the next frame despawns the root, instead of a command failing on the cell.
        let root = commands.spawn((Name::new(format!("Dropped {id:08X}")), DroppedRoot(id), DroppedModel(path.clone()), t, Visibility::default(), ChildOf(cell_e))).id();
        if light {
            commands.entity(root).insert(DroppedLight { reference: id, base: base.0 });
        }
        // Animated: its own node hierarchy, as render streaming does, for a door, an idle,
        // or (without one) script groups. Not for an idle of nothing but parts the
        // holder's clips move (a gun's slide), which an item on the ground keeps still
        // (nvforever world.rs), nor for a rig that only plays the model as an effect
        // (`Rig::effect`, a mine's light controller): the flat shapes keep a mine's light
        // parts (`crate::mines::MineLight`).
        let spawned = match &model.rig {
            Some(rig) if rig.door.is_some() || rig.idle.as_ref().map_or(!rig.groups.is_empty(), |c| !c.only_free_motion()) => {
                spawn_rigged_dropped_model(&mut commands, root, id, &path, &model.nodes, rig)
            }
            _ => spawn_static_dropped_model(&mut commands, root, id, &model),
        };
        if let (Some(old), Some(batch)) = (old, refresh.as_deref_mut()) {
            if !has_spawned_shapes(spawned) {
                commands.entity(root).try_despawn();
                continue;
            }
            batch.replace(&mut commands, id, old);
        }
        if spawned.hidden > 0 {
            info!(
                "dropped reference 0x{id:08X} drawn: {path}, {} shapes (+{} hidden), in {:?} at ({:.1}, {:.1}, {:.1})",
                spawned.visible, spawned.hidden, w.cell, w.pos[0], w.pos[1], w.pos[2]
            );
        } else {
            info!(
                "dropped reference 0x{id:08X} drawn: {path}, {} shapes, in {:?} at ({:.1}, {:.1}, {:.1})",
                spawned.visible, w.cell, w.pos[0], w.pos[1], w.pos[2]
            );
        }
        drawn.0.insert(id, DrawnRef { root, cell_entity: cell_e, at: w, base });
    }
    *last_sync = next_sync_key(
        pending_spawn,
        DroppedSyncKey {
            epoch: sim.world.created_epoch(),
            non_actor_gen: sim.world.non_actor_created_gen(),
            cell_count,
            cell_sig,
            drawn_len: drawn.0.len(),
        },
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpawnedShapes {
    visible: usize,
    hidden: usize,
}

fn has_spawned_shapes(spawned: SpawnedShapes) -> bool {
    spawned.visible + spawned.hidden > 0
}

fn spawn_static_dropped_model(
    commands: &mut Commands,
    root: Entity,
    id: u32,
    model: &nvf_assets::model::PreparedModel,
) -> SpawnedShapes {
    // Preserve the NIF `NiNode` hierarchy for ancestors of drawn and preserved hidden
    // shapes so sub-node pivots and originally-hidden lamp/layer groups remain
    // individually addressable via `RefNodes` and `Name` while keeping identical resting
    // transforms (`node_chain * s.own == s.transform`).
    let mut needed = vec![false; model.nodes.len()];
    for s in model
        .shapes_at_rest()
        .map(|(_, s)| s)
        .chain(model.hidden_shapes.iter())
    {
        let mut cur = s.node;
        while let Some(idx) = cur {
            if needed[idx] {
                break;
            }
            needed[idx] = true;
            cur = model.nodes[idx].parent;
        }
    }
    let mut node_entities: Vec<Option<Entity>> = vec![None; model.nodes.len()];
    let mut by_name: HashMap<String, Entity> = HashMap::new();
    // Repeated passes guarantee parents are spawned before children regardless
    // of block order inside the NIF.
    let mut remaining = needed.iter().filter(|&&b| b).count();
    while remaining > 0 {
        let mut progressed = false;
        for idx in 0..model.nodes.len() {
            if !needed[idx] || node_entities[idx].is_some() {
                continue;
            }
            let n = &model.nodes[idx];
            let parent_e = match n.parent {
                None => root,
                Some(p) => match node_entities[p] {
                    Some(pe) => pe,
                    None => continue,
                },
            };
            let node_vis = if model.is_node_hidden(idx) {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
            let node_e = commands
                .spawn((
                    Transform::from_matrix(Mat4::from(n.local)),
                    node_vis,
                    ChildOf(parent_e),
                ))
                .id();
            if let Some(name) = &n.name {
                commands.entity(node_e).insert(Name::new(name.clone()));
                by_name.entry(name.clone()).or_insert(node_e);
            }
            if let Some(mode) = n.billboard {
                let (_, bind, _) = n.local.to_scale_rotation_translation();
                commands
                    .entity(node_e)
                    .insert(nvf_assets::model::Billboard { mode, bind });
            }
            node_entities[idx] = Some(node_e);
            remaining -= 1;
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    let mut shapes = 0;
    for (_, s) in model.shapes_at_rest() {
        shapes += 1;
        let (parent_e, local_aff) = match s.node.and_then(|idx| node_entities[idx]) {
            Some(pe) => (pe, s.own),
            None => (root, s.transform),
        };
        let e = commands
            .spawn((
                Mesh3d(s.mesh.clone()),
                MeshMaterial3d(s.material.clone()),
                Transform::from_matrix(Mat4::from(local_aff)),
                RefVisual(id),
                ChildOf(parent_e),
            ))
            .id();
        if let Some(name) = &s.name {
            commands.entity(e).insert(Name::new(name.clone()));
            by_name.entry(name.clone()).or_insert(e);
        }
        if let Some(l) = crate::mines::MineLight::of(s.name.as_deref(), &s.ancestors) {
            commands.entity(e).insert(l);
        }
    }
    for (i, s) in model.hidden_shapes.iter().enumerate() {
        let (parent_e, local_aff) = match s.node.and_then(|idx| node_entities[idx]) {
            Some(pe) => (pe, s.own),
            None => (root, s.transform),
        };
        let mut ancestor_hides = false;
        let mut cur = s.node;
        while let Some(idx) = cur {
            if node_entities[idx].is_some() && model.is_node_hidden(idx) {
                ancestor_hides = true;
                break;
            }
            cur = model.nodes[idx].parent;
        }
        let self_hidden = model.hidden_shape_self.get(i).copied().unwrap_or(true);
        let vis = if self_hidden || !ancestor_hides {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        let e = commands
            .spawn((
                Mesh3d(s.mesh.clone()),
                MeshMaterial3d(s.material.clone()),
                Transform::from_matrix(Mat4::from(local_aff)),
                vis,
                RefVisual(id),
                ChildOf(parent_e),
            ))
            .id();
        if let Some(name) = &s.name {
            commands.entity(e).insert(Name::new(name.clone()));
            by_name.entry(name.clone()).or_insert(e);
        }
    }
    if !by_name.is_empty() {
        commands
            .entity(root)
            .insert(crate::RefNodes { reference: id, nodes: by_name });
    }
    // Its add-on nodes: an entity at each, where the model places it.
    for n in &model.nodes {
        let Some(index) = n.addon else { continue };
        let mut at = n.local;
        let mut up = n.parent;
        while let Some(p) = up {
            at = model.nodes[p].local * at;
            up = model.nodes[p].parent;
        }
        commands.spawn((
            Transform::from_matrix(Mat4::from(at)),
            Visibility::Inherited,
            AddonNode { reference: id, index },
            ChildOf(root),
        ));
    }
    SpawnedShapes { visible: shapes, hidden: model.hidden_shapes.len() }
}

fn spawn_rigged_dropped_model(
    commands: &mut Commands,
    root: Entity,
    id: u32,
    path: &str,
    model_nodes: &[nvf_assets::model::ModelNode],
    rig: &nvf_assets::model::Rig,
) -> SpawnedShapes {
    let (r, drawn_shapes, by_name, entities) =
        rig.spawn_indexed(commands, root, Transform::IDENTITY, path, 0.0, rig.idle.as_ref());
    let hidden_shapes = rig.spawn_hidden_shapes(commands, &entities);
    commands.entity(r).insert(RefVisual(id));
    // Named sequences: the groups scripts ask for play on it as on a reference a
    // script enabled (`crate::script_draw::ScriptDrawnRig`) [#8293: Mothership
    // Zeta's abduction places `DLC05FXBeamMeUp` with PlaceAtMe and plays its
    // `Forward` and `Backward`, which move its 78 rock shapes; the created
    // reference was drawn but had no rig the groups play on, so they waited,
    // "not drawn", and the rocks never rose].
    if !rig.groups.is_empty() {
        commands.entity(r).insert(crate::script_draw::ScriptDrawnRig {
            reference: id,
            path: path.to_owned(),
            nodes: by_name.clone(),
        });
    }
    // Expose named rig nodes on the DroppedRoot so external controllers (e.g. vehicle
    // part articulation and visibility toggling) can resolve sub-nodes uniformly on
    // animated/rigged NIFs just as on static hierarchical NIFs.
    if !by_name.is_empty() {
        commands.entity(root).insert(crate::RefNodes {
            reference: id,
            nodes: by_name.clone(),
        });
    }
    for e in drawn_shapes.iter().chain(&hidden_shapes) {
        commands.entity(*e).insert(RefVisual(id));
    }
    // Its add-on nodes emit from its own nodes, as a placed reference's do
    // (nvforever world.rs).
    for n in model_nodes {
        let Some(&e) = n.name.as_ref().and_then(|k| by_name.get(k)) else { continue };
        if let Some(index) = n.addon {
            commands.entity(e).insert(AddonNode { reference: id, index });
        }
    }
    SpawnedShapes { visible: drawn_shapes.len(), hidden: hidden_shapes.len() }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod dropped_nif_parts_tests {
    use super::*;

    #[test]
    fn rigged_dropped_root_exposes_ref_nodes_and_keeps_script_drawn_rig() {
        use nvf_assets::anim_play::Clip;
        use nvf_assets::model::{Rig, RigNode};

        let ref_id = 0xFF00_0123u32;
        let path = "meshes/test/rigged.nif";
        let clip = Clip::from_controllers(Vec::new(), Vec::new(), Vec::new());
        let rig = Rig {
            nodes: vec![
                RigNode {
                    name: Some("SceneRoot".into()),
                    parent: None,
                    local: Transform::IDENTITY,
                    hidden: false,
                    billboard: None,
                },
                RigNode {
                    name: Some("WheelPivot".into()),
                    parent: Some(0),
                    local: Transform::from_xyz(12.0, 24.0, 6.0),
                    hidden: false,
                    billboard: None,
                },
            ],
            shapes: Vec::new(),
            hidden_shapes: Vec::new(),
            idle: Some(clip.clone()),
            door: None,
            groups: vec![clip],
            effect: None,
        };

        let mut world = World::new();
        let root = world
            .spawn((DroppedRoot(ref_id), Transform::IDENTITY, Visibility::Inherited))
            .id();
        {
            let mut commands = world.commands();
            let spawned = spawn_rigged_dropped_model(&mut commands, root, ref_id, path, &[], &rig);
            assert_eq!(spawned, SpawnedShapes { visible: 0, hidden: 0 });
        }
        world.flush();

        let ref_nodes = world
            .get::<crate::RefNodes>(root)
            .expect("rigged DroppedRoot must carry RefNodes for named sub-nodes");
        assert_eq!(ref_nodes.reference, ref_id);
        assert!(ref_nodes.nodes.contains_key("SceneRoot"));
        assert!(ref_nodes.nodes.contains_key("WheelPivot"));

        let rig_root = ref_nodes.nodes["SceneRoot"];
        assert!(
            world.get::<crate::script_draw::ScriptDrawnRig>(rig_root).is_some(),
            "ScriptDrawnRig must remain intact on the spawned rig root"
        );
        assert_eq!(world.get::<RefVisual>(rig_root).map(|r| r.0), Some(ref_id));
    }

    #[test]
    fn static_dropped_root_spawns_hidden_shapes_and_registers_ref_nodes() {
        use nvf_assets::model::{ModelNode, PreparedModel, PreparedShape};

        let ref_id = 0xFF00_0124u32;
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<nvf_assets::nif_material::NifMaterial>::default();
        let mesh = meshes.add(Mesh::from(Cuboid::default()));
        let mat = materials.add(nvf_assets::nif_material::nif_material(StandardMaterial::default()));
        let shape = |name: &str, node: Option<usize>| PreparedShape {
            mesh: mesh.clone(),
            material: mat.clone(),
            transform: Affine3A::IDENTITY,
            name: Some(name.into()),
            ancestors: Vec::new(),
            node,
            own: Affine3A::IDENTITY,
            cpu: None,
            segments: Vec::new(),
            external_emittance: false,
            look: nvf_assets::material_anim::Look::stored([0.0; 3], 1.0, 1.0),
            missing_diffuse: None,
            block: 0,
            skin: None,
            hidden_at_rest: false,
        };
        let model = PreparedModel {
            nodes: vec![ModelNode {
                name: Some("LampGroup".into()),
                parent: None,
                local: Affine3A::from_translation(Vec3::new(0.0, 10.0, 5.0)),
                billboard: None,
                addon: None,
                damage_stages: None,
            }],
            hidden_nodes: vec![true],
            shapes: vec![shape("Body", None)],
            hidden_shapes: vec![shape("LampGlow", Some(0)), shape("ConeMesh", None)],
            hidden_shape_self: vec![false, true],
            ..Default::default()
        };

        let mut world = World::new();
        let root = world
            .spawn((DroppedRoot(ref_id), Transform::IDENTITY, Visibility::Inherited))
            .id();
        {
            let mut commands = world.commands();
            let spawned = spawn_static_dropped_model(&mut commands, root, ref_id, &model);
            assert_eq!(spawned, SpawnedShapes { visible: 1, hidden: 2 });
        }
        world.flush();

        let ref_nodes = world
            .get::<crate::RefNodes>(root)
            .expect("static DroppedRoot must carry RefNodes");
        let lamp_group = ref_nodes.nodes["LampGroup"];
        let lamp_glow = ref_nodes.nodes["LampGlow"];
        let cone_mesh = ref_nodes.nodes["ConeMesh"];
        assert!(ref_nodes.nodes.contains_key("Body"));
        assert_eq!(*world.get::<Visibility>(lamp_group).unwrap(), Visibility::Hidden);
        assert_eq!(*world.get::<Visibility>(lamp_glow).unwrap(), Visibility::Inherited);
        assert_eq!(world.get::<ChildOf>(lamp_glow).unwrap().parent(), lamp_group);
        assert_eq!(*world.get::<Visibility>(cone_mesh).unwrap(), Visibility::Hidden);
        assert_eq!(world.get::<ChildOf>(cone_mesh).unwrap().parent(), root);
        assert_eq!(world.get::<RefVisual>(lamp_glow).map(|r| r.0), Some(ref_id));
        assert_eq!(world.get::<RefVisual>(cone_mesh).map(|r| r.0), Some(ref_id));
    }

    #[test]
    fn hidden_only_static_dropped_model_is_retained_with_ref_nodes() {
        use nvf_assets::model::{PreparedModel, PreparedShape};

        let ref_id = 0xFF00_0125u32;
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<nvf_assets::nif_material::NifMaterial>::default();
        let mesh = meshes.add(Mesh::from(Cuboid::default()));
        let mat = materials.add(nvf_assets::nif_material::nif_material(StandardMaterial::default()));
        let model = PreparedModel {
            hidden_shapes: vec![PreparedShape {
                mesh,
                material: mat,
                transform: Affine3A::IDENTITY,
                name: Some("HiddenOnlyMesh".into()),
                ancestors: Vec::new(),
                node: None,
                own: Affine3A::IDENTITY,
                cpu: None,
                segments: Vec::new(),
                external_emittance: false,
                look: nvf_assets::material_anim::Look::stored([0.0; 3], 1.0, 1.0),
                missing_diffuse: None,
                block: 0,
                skin: None,
                hidden_at_rest: false,
            }],
            hidden_shape_self: vec![true],
            ..Default::default()
        };

        let mut world = World::new();
        let root = world
            .spawn((DroppedRoot(ref_id), Transform::IDENTITY, Visibility::Inherited))
            .id();
        let spawned = {
            let mut commands = world.commands();
            spawn_static_dropped_model(&mut commands, root, ref_id, &model)
        };
        world.flush();

        assert_eq!(spawned, SpawnedShapes { visible: 0, hidden: 1 });
        assert!(has_spawned_shapes(spawned));
        let ref_nodes = world
            .get::<crate::RefNodes>(root)
            .expect("hidden-only static DroppedRoot must retain RefNodes");
        let hidden_e = ref_nodes.nodes["HiddenOnlyMesh"];
        assert_eq!(*world.get::<Visibility>(hidden_e).unwrap(), Visibility::Hidden);
        assert_eq!(world.get::<RefVisual>(hidden_e).map(|r| r.0), Some(ref_id));
    }

    #[test]
    fn rigged_dropped_root_spawns_hidden_shapes_and_reveals_drawable_meshes() {
        use bevy::camera::visibility::VisibilityPlugin;
        use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
        use nvf_assets::anim_play::Clip;
        use nvf_assets::model::{Rig, RigHiddenShape, RigNode, RigShape};

        let ref_id = 0xFF00_0126u32;
        let path = "meshes/test/rigged_hidden.nif";
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::transform::TransformPlugin, VisibilityPlugin))
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<SkinnedMeshInverseBindposes>>()
            .init_resource::<Assets<nvf_assets::nif_material::NifMaterial>>();

        let body_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::default()));
        let lamp_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(0.5, 0.5, 0.5)));
        let cone_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(0.25, 0.25, 0.25)));
        let blink_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(0.75, 0.75, 0.75)));
        let skinned_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(0.4, 0.4, 0.4)));
        let sibling_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(0.6, 0.6, 0.6)));
        let binds = app
            .world_mut()
            .resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
            .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY]));
        let mat = app
            .world_mut()
            .resource_mut::<Assets<nvf_assets::nif_material::NifMaterial>>()
            .add(nvf_assets::nif_material::nif_material(StandardMaterial::default()));

        let rig_shape = |node: usize,
                         mesh: Handle<Mesh>,
                         name: &str,
                         block: u32,
                         skin: Option<(Handle<SkinnedMeshInverseBindposes>, Vec<usize>)>| RigShape {
            node,
            mesh,
            material: mat.clone(),
            skin,
            look: (name.into(), [0.0; 3], 1.0, 1.0),
            refraction: 0.0,
            external_emittance: false,
            animated: false,
            morph: None,
            block,
        };

        let sibling_node_pos = Vec3::new(10.0, 0.0, 0.0);
        let sibling_shape_pos = Vec3::new(0.0, 25.0, 0.0);
        let clip = Clip::from_controllers(Vec::new(), Vec::new(), Vec::new());
        let rig = Rig {
            nodes: vec![
                RigNode {
                    name: Some("SceneRoot".into()),
                    parent: None,
                    local: Transform::IDENTITY,
                    hidden: false,
                    billboard: None,
                },
                RigNode {
                    name: Some("Body".into()),
                    parent: Some(0),
                    local: Transform::IDENTITY,
                    hidden: false,
                    billboard: None,
                },
                RigNode {
                    name: Some("LampGroup".into()),
                    parent: Some(0),
                    local: Transform::from_xyz(0.0, 12.0, 4.0),
                    hidden: true,
                    billboard: None,
                },
                RigNode {
                    name: Some("LampGlow".into()),
                    parent: Some(2),
                    local: Transform::IDENTITY,
                    hidden: false,
                    billboard: None,
                },
                RigNode {
                    name: Some("ConeMesh".into()),
                    parent: Some(0),
                    local: Transform::from_xyz(0.0, 20.0, 4.0),
                    hidden: true,
                    billboard: None,
                },
                RigNode {
                    name: Some("BlinkGroup".into()),
                    parent: Some(0),
                    local: Transform::IDENTITY,
                    hidden: true,
                    billboard: None,
                },
                RigNode {
                    name: Some("Blink:0".into()),
                    parent: Some(5),
                    local: Transform::IDENTITY,
                    hidden: false,
                    billboard: None,
                },
                RigNode {
                    name: Some("MovingJoint".into()),
                    parent: Some(0),
                    local: Transform::from_xyz(5.0, 0.0, 0.0),
                    hidden: false,
                    billboard: None,
                },
                RigNode {
                    name: Some("HiddenSkinnedPart".into()),
                    parent: Some(0),
                    local: Transform::IDENTITY,
                    hidden: true,
                    billboard: None,
                },
                // Same-named sibling NiNode and hidden NiTriShape with distinct transforms.
                RigNode {
                    name: Some("SharedPart".into()),
                    parent: Some(0),
                    local: Transform::from_translation(sibling_node_pos),
                    hidden: false,
                    billboard: None,
                },
                RigNode {
                    name: Some("SharedPart".into()),
                    parent: Some(0),
                    local: Transform::from_translation(sibling_shape_pos),
                    hidden: true,
                    billboard: None,
                },
            ],
            shapes: vec![
                rig_shape(1, body_mesh.clone(), "Body", 1, None),
                rig_shape(6, blink_mesh.clone(), "Blink:0", 6, None),
            ],
            hidden_shapes: vec![
                RigHiddenShape {
                    shape: rig_shape(3, lamp_mesh.clone(), "LampGlow", 3, None),
                    self_hidden: false,
                },
                RigHiddenShape {
                    shape: rig_shape(4, cone_mesh.clone(), "ConeMesh", 4, None),
                    self_hidden: true,
                },
                RigHiddenShape {
                    shape: rig_shape(
                        8,
                        skinned_mesh.clone(),
                        "HiddenSkinnedPart",
                        8,
                        Some((binds.clone(), vec![7])),
                    ),
                    self_hidden: true,
                },
                RigHiddenShape {
                    shape: rig_shape(10, sibling_mesh.clone(), "SharedPart", 10, None),
                    self_hidden: true,
                },
            ],
            idle: Some(clip.clone()),
            door: None,
            groups: vec![clip],
            effect: None,
        };

        let root = app
            .world_mut()
            .spawn((DroppedRoot(ref_id), Transform::IDENTITY, Visibility::Visible))
            .id();
        let spawned = {
            let mut commands = app.world_mut().commands();
            spawn_rigged_dropped_model(&mut commands, root, ref_id, path, &[], &rig)
        };
        app.world_mut().flush();
        app.update();

        assert_eq!(spawned, SpawnedShapes { visible: 2, hidden: 4 });

        let ref_nodes = app
            .world()
            .get::<crate::RefNodes>(root)
            .expect("rigged DroppedRoot must carry RefNodes")
            .nodes
            .clone();
        let body_e = ref_nodes["Body"];
        let blink_e = ref_nodes["Blink:0"];
        let lamp_group_e = ref_nodes["LampGroup"];
        let lamp_glow_e = ref_nodes["LampGlow"];
        let cone_e = ref_nodes["ConeMesh"];
        let moving_joint_e = ref_nodes["MovingJoint"];
        let skinned_e = ref_nodes["HiddenSkinnedPart"];
        let sibling_node_e = ref_nodes["SharedPart"];

        assert!(app.world().get::<InheritedVisibility>(body_e).unwrap().get());
        assert_eq!(app.world().get::<Mesh3d>(body_e).unwrap().0.id(), body_mesh.id());
        assert_eq!(app.world().get::<Mesh3d>(blink_e).unwrap().0.id(), blink_mesh.id());

        // Initially hidden: LampGlow inherits from hidden LampGroup; ConeMesh is self-hidden.
        assert_eq!(*app.world().get::<Visibility>(lamp_group_e).unwrap(), Visibility::Hidden);
        assert_eq!(*app.world().get::<Visibility>(lamp_glow_e).unwrap(), Visibility::Inherited);
        assert_eq!(app.world().get::<ChildOf>(lamp_glow_e).unwrap().parent(), lamp_group_e);
        assert!(!app.world().get::<InheritedVisibility>(lamp_glow_e).unwrap().get());
        assert_eq!(app.world().get::<Mesh3d>(lamp_glow_e).unwrap().0.id(), lamp_mesh.id());
        assert_eq!(app.world().get::<RefVisual>(lamp_glow_e).map(|r| r.0), Some(ref_id));

        assert_eq!(*app.world().get::<Visibility>(cone_e).unwrap(), Visibility::Hidden);
        assert!(!app.world().get::<InheritedVisibility>(cone_e).unwrap().get());
        assert_eq!(app.world().get::<Mesh3d>(cone_e).unwrap().0.id(), cone_mesh.id());
        assert_eq!(app.world().get::<RefVisual>(cone_e).map(|r| r.0), Some(ref_id));

        // Skinned APP_CULLED shape retains SkinnedMesh bound to the live MovingJoint entity.
        assert_eq!(*app.world().get::<Visibility>(skinned_e).unwrap(), Visibility::Hidden);
        assert!(!app.world().get::<InheritedVisibility>(skinned_e).unwrap().get());
        assert_eq!(app.world().get::<Mesh3d>(skinned_e).unwrap().0.id(), skinned_mesh.id());
        let skin_comp = app
            .world()
            .get::<SkinnedMesh>(skinned_e)
            .expect("skinned APP_CULLED shape must keep SkinnedMesh");
        assert_eq!(skin_comp.inverse_bindposes.id(), binds.id());
        assert_eq!(skin_comp.joints, vec![moving_joint_e]);
        assert_eq!(app.world().get::<RefVisual>(skinned_e).map(|r| r.0), Some(ref_id));

        // Same-named sibling NiNode keeps its transform with no mesh; the hidden shape
        // attaches to its exact loader-derived RigNode entity and distinct transform.
        assert!(app.world().get::<Mesh3d>(sibling_node_e).is_none());
        assert_eq!(app.world().get::<Transform>(sibling_node_e).unwrap().translation, sibling_node_pos);
        let mut sibling_query = app.world_mut().query::<(Entity, &Mesh3d, &Transform)>();
        let (sibling_shape_e, _, sibling_tf) = sibling_query
            .iter(app.world())
            .find(|(_, m, _)| m.0.id() == sibling_mesh.id())
            .expect("hidden sibling shape must be spawned");
        assert_ne!(sibling_shape_e, sibling_node_e);
        assert_eq!(sibling_tf.translation, sibling_shape_pos);
        assert_eq!(*app.world().get::<Visibility>(sibling_shape_e).unwrap(), Visibility::Hidden);
        assert!(!app.world().get::<InheritedVisibility>(sibling_shape_e).unwrap().get());
        assert_eq!(app.world().get::<RefVisual>(sibling_shape_e).map(|r| r.0), Some(ref_id));

        // Revealing the named nodes and sibling shape makes all drawable meshes visible.
        *app.world_mut().get_mut::<Visibility>(lamp_group_e).unwrap() = Visibility::Visible;
        *app.world_mut().get_mut::<Visibility>(cone_e).unwrap() = Visibility::Visible;
        *app.world_mut().get_mut::<Visibility>(skinned_e).unwrap() = Visibility::Visible;
        *app.world_mut().get_mut::<Visibility>(sibling_shape_e).unwrap() = Visibility::Visible;
        app.update();

        assert!(app.world().get::<InheritedVisibility>(lamp_glow_e).unwrap().get());
        assert!(app.world().get::<InheritedVisibility>(cone_e).unwrap().get());
        assert!(app.world().get::<InheritedVisibility>(skinned_e).unwrap().get());
        assert!(app.world().get::<InheritedVisibility>(sibling_shape_e).unwrap().get());
    }
}
