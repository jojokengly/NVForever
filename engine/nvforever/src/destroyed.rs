//! Destroyed objects' look (docs/spec-notes/destruction-stages.md §4):
//!
//! - **Replacement models**: a destructible reference whose destruction stage reached
//!   one with a replacement model (DSTD's DMDL: the motorcycle's hulk) is drawn with that
//!   model (`fnv_game::Game::destruction_model`). Its drawn entities are taken away and the
//!   model drawn in their place under its cell, and the streamer keeps the model for it
//!   (`Streamer::model_overrides`), so the cell drawn again later draws the hulk too, as
//!   does a loaded save. ClearDestruction brings the intact model back the same way.
//! - **Models scripts gave base forms** (SetModelPath): the streamers keep them
//!   ([`sync_base_models`], `Streamer::base_models`), so what is drawn from then on shows
//!   them, the place a load during play starts in included ([`carry_base_models`]); a
//!   reference drawn already is drawn again when a script asks for it (Update3D,
//!   Update3DAlt: `nvf_play::script_draw::ModelRefresh`, docs/spec-notes/update3d.md).
//! - **Shapes below a damage-stage node** (`BSDamageStage`, `nvf_assets::model::
//!   damage_stages_of`) are drawn only while the reference's model damage stage is in the
//!   node's range ([`StagedShape`]) [hypothesis: as the add-on nodes below it,
//!   `particles::StagedAddon`]; a model drawn as a rig of its own (an idle, a door) keeps
//!   them all.
//!
//! Log: `destroyed: <ref> drawn with <model> (destruction stage <n>)`, `… drawn intact
//! again`; `damage stage: <ref> shape <name> shown/hidden at model stage <n>`.

use fnv_extender::traits::*;
use crate::world::{base_object_with_model, ref_affine, spawn_model, CellEntity, SpawnMode, StagedStreamer, Streamer, WorldData};
use bevy::math::Affine3A;
use bevy::prelude::*;
use fnv_world::placed::base_object;
use nvf_assets::model::ModelCtx;
use nvf_play::script::ScriptState;
use nvf_play::script_draw::EditedModels;
use nvf_play::RefVisual;
use std::collections::{BTreeSet, HashMap};

/// How often the damaged references' models are looked at, seconds [design].
const LOOK_EVERY: f32 = 0.25;

/// A shape of placed reference `r` drawn only at model damage stages `stages`.
#[derive(Component)]
pub struct StagedShape {
    pub r: u32,
    pub stages: (i32, i32),
    /// Shown at the last look; `None` before the first.
    at: Option<bool>,
}

impl StagedShape {
    pub fn new(r: u32, stages: (i32, i32)) -> StagedShape {
        StagedShape { r, stages, at: None }
    }
}

pub struct DestroyedPlugin;

impl Plugin for DestroyedPlugin {
    fn build(&self, app: &mut App) {
        // Before the frame's travels and streaming.
        app.add_systems(PreUpdate, sync_base_models);
        // After the full-detail ring streams its cells and before fade_ring gives its
        // cells' new meshes their range (#5047). The swap comes after the intact model's
        // smoke is switched off: the look that finds the wreck can fall in the very frame
        // the stage changes, and the model would go with its smoke still on (#10204).
        app.add_systems(Update, (staged_shapes, swap_models.after(crate::particles::staged_addons)).after(crate::world::stream).after(crate::full_detail::stream).before(crate::full_detail::fade_ring));
    }
}

/// Give the streamers the model paths scripts set on base forms when they changed, and have
/// the cells read ahead wait for the new models too. Two numbers compared while nothing
/// changed.
fn sync_base_models(script: Option<Res<ScriptState>>, world: Res<WorldData>, mut streamer: ResMut<Streamer>, staged: Option<ResMut<StagedStreamer>>, ring: Option<ResMut<crate::full_detail::FullDetailRing>>) {
    let Some(game) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) else { return };
    if !streamer.base_models.stale(game) {
        return;
    }
    let streamer = &mut *streamer;
    let Some(before) = streamer.base_models.sync(game) else { return };
    let now = streamer.base_models.clone();
    let changed = now.changed(&before);
    debug!("models: scripts changed the model of {} base form(s)", changed.len());
    let mut instead: HashMap<String, BTreeSet<String>> = HashMap::new();
    for &b in &changed {
        let Some(own) = base_object(world.lo, world.schema, b) else { continue };
        let Some(to) = now.apply(own.clone()).world_model_path() else { continue };
        for from in [own.world_model_path(), before.apply(own).world_model_path()].into_iter().flatten() {
            if from != to {
                instead.entry(fnv_vfs::normalize(&from)).or_default().insert(to.clone());
            }
        }
    }
    streamer.ahead.remodel(&instead);
    if let Some(mut ring) = ring {
        ring.remodel(&instead);
    }
    if let Some(mut staged) = staged {
        staged.0.ahead.remodel(&instead);
        staged.0.base_models = now;
    }
}

/// Give the streamer and the collision the model paths scripts set before the load
/// (`nvf_play::session_edits`) at the start: the place the save is in can be drawn before the
/// scripts' data is in, and nothing draws it again once [`sync_base_models`] has the same
/// paths.
pub fn carry_base_models(world: &mut World, models: EditedModels) {
    if models.is_empty() {
        return;
    }
    if let Some(mut phys) = world.get_resource_mut::<nvf_play::phys::PhysState>() {
        phys.base_models = models.clone();
    }
    if let Some(mut streamer) = world.get_resource_mut::<Streamer>() {
        streamer.base_models = models;
    }
}

/// The entities `drawn` lists (entity, reference, parent) of each reference in `ids` whose
/// parent `keep` takes, in one pass and in the order listed. Duplicate `(entity, parent)`
/// pairs (e.g. multiple child shapes sharing a `FoliageWrapper` resolved to the wrapper)
/// are deduplicated while preserving insertion order.
fn drawn_by_reference(ids: &BTreeSet<u32>, drawn: impl Iterator<Item = (Entity, u32, Entity)>, keep: impl Fn(Entity) -> bool) -> HashMap<u32, Vec<(Entity, Entity)>> {
    let mut out: HashMap<u32, Vec<(Entity, Entity)>> = HashMap::new();
    if ids.is_empty() {
        return out;
    }
    for (e, r, parent) in drawn.filter(|(_, r, _)| ids.contains(r)) {
        if keep(parent) {
            let list = out.entry(r).or_default();
            if !list.contains(&(e, parent)) {
                list.push((e, parent));
            }
        }
    }
    out
}

/// If `parent` is a `FoliageWrapper`, walk through it to its owning cell and mark the
/// wrapper itself as the entity to retire on model replacement; otherwise keep `(e, parent)`.
fn unwrap_foliage_parent(
    e: Entity,
    parent: Entity,
    wrappers: &Query<&ChildOf, With<nvf_play::FoliageWrapper>>,
) -> (Entity, Entity) {
    match wrappers.get(parent) {
        Ok(wrap_parent) => (parent, wrap_parent.parent()),
        Err(_) => (e, parent),
    }
}

/// Show and hide staged shapes as their references' model damage stages change.
fn staged_shapes(script: Option<Res<ScriptState>>, mut shapes: Query<(&mut StagedShape, &mut Visibility)>) {
    let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    for (mut s, mut v) in &mut shapes {
        let stage = game.map_or(0, |g| g.model_damage_stage(fnv_sim::FormId(s.r)) as i32);
        let shown = (s.stages.0..=s.stages.1).contains(&stage);
        if s.at == Some(shown) {
            continue;
        }
        if s.at.is_some() {
            info!("damage stage: {:08X} shapes of model stages {}-{} {} at model stage {stage}", s.r, s.stages.0, s.stages.1, if shown { "shown" } else { "hidden" });
        }
        *v = if shown { Visibility::Inherited } else { Visibility::Hidden };
        s.at = Some(shown);
    }
}

/// A changed override supersedes even a simultaneous Update3D. An empty stage
/// removes the old model, whereas a failed Update3D must leave it in place.
fn replace_model(
    commands: &mut Commands,
    changed: bool,
    old: impl IntoIterator<Item = Entity>,
    spawn: impl FnOnce(&mut Commands, SpawnMode) -> bool,
) -> bool {
    let retire = |commands: &mut Commands| {
        for e in old {
            commands.entity(e).try_despawn();
        }
    };
    if changed {
        retire(commands);
        return spawn(commands, SpawnMode::Full);
    }
    let drew = spawn(commands, SpawnMode::Refresh);
    if drew {
        retire(commands);
    }
    drew
}

#[allow(clippy::too_many_arguments)]
fn swap_models(
    mut commands: Commands,
    time: Res<Time>,
    mut wait: Local<f32>,
    script: Option<Res<ScriptState>>,
    world: Res<WorldData>,
    mut streamer: ResMut<Streamer>,
    mut models: ModelCtx,
    mut emittance: ResMut<crate::emittance::EmittanceState>,
    drawn: Query<(Entity, &RefVisual, &ChildOf), crate::lights::NotLightSource>,
    wrappers: Query<&ChildOf, With<nvf_play::FoliageWrapper>>,
    cells: Query<&Transform, With<CellEntity>>,
    (ring_cells, mut ring): (Query<(&Transform, &crate::full_detail::RingCell)>, Option<ResMut<crate::full_detail::FullDetailRing>>),
    seamless: Option<Res<nvf_play::seamless::SeamlessSettings>>,
    mut refresh: Option<ResMut<nvf_play::script_draw::ModelRefresh>>,
) {
    *wait -= time.delta_secs();
    let requests = refresh.as_ref().into_iter().flat_map(|b| b.ids()).collect::<BTreeSet<_>>();
    if *wait > 0.0 && requests.is_empty() {
        return;
    }
    *wait = LOOK_EVERY;
    let Some(game) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) else { return };
    let mut want: HashMap<u32, String> = game.damaged_refs().filter_map(|r| game.destruction_model(r).map(|m| (r.0, m.to_string()))).collect();
    // SetRefrModelPath's models (`fnv_extender::nvse_jip14`), before a destruction stage's.
    for (r, m) in game.ref_models() {
        if let Some(m) = m {
            want.insert(r.0, m.clone());
        }
    }
    let changed: BTreeSet<u32> = want
        .keys()
        .chain(streamer.model_overrides.keys())
        .copied()
        .filter(|r| want.get(r) != streamer.model_overrides.get(r))
        .collect();
    if !changed.is_empty() {
        streamer.model_overrides = want.clone();
    }
    let ajar_doors = crate::doors::ajar_drawn(seamless.as_deref());
    let due: BTreeSet<u32> = changed.union(&requests).copied().collect();
    // Their entities directly under a cell (or under a FoliageWrapper directly under a cell).
    let mut in_cells = drawn_by_reference(
        &due,
        drawn.iter().map(|(e, v, c)| {
            let (retire, cell_p) = unwrap_foliage_parent(e, c.parent(), &wrappers);
            (retire, v.0, cell_p)
        }),
        |p| cells.contains(p),
    );
    for &r in &due {
        // The full-detail ring's copies are redrawn below, once their model is prepared.
        if let Some(ring) = ring.as_deref_mut().filter(|ring| ring.radius > 0 || !ring.cells.is_empty()) {
            ring.pending_swaps.insert(r);
        }
        let mine = in_cells.remove(&r).unwrap_or_default();
        let Some(&(_, cell_e)) = mine.first() else { continue };
        let (Ok(cell), Some(mut p)) = (cells.get(cell_e), world.index.placement(world.lo, world.schema, r)) else { continue };
        let Some(base) = p.base.and_then(|b| base_object(world.lo, world.schema, b)).map(|b| streamer.base_models.apply(b)) else { continue };
        if matches!(&base.sig, b"NPC_" | b"CREA") {
            continue;
        }
        if let Some(state) = game.world.peek(fnv_sim::FormId(r)) {
            p.position = state.pos;
            p.rotation = state.rot;
        }
        let base = match want.get(&r).map(String::as_str).or_else(|| refresh.as_ref()?.path(r)) {
            Some(m) => {
                info!("destroyed: {r:08X} drawn with {m} (model damage stage {})", game.model_damage_stage(fnv_sim::FormId(r)));
                base_object_with_model(base, m)
            }
            None => {
                info!("destroyed: {r:08X} drawn intact again");
                base
            }
        };
        let rt = Affine3A::from_translation(-cell.translation) * ref_affine(&p);
        let Streamer { hide, stats, .. } = &mut *streamer;
        let old = mine.into_iter().filter_map(|(e, parent)| (parent == cell_e).then_some(e));
        let drew = replace_model(&mut commands, changed.contains(&r), old, |commands, mode| {
            spawn_model(commands, cell_e, &world, &p, r, &base, rt, &mut models, &mut emittance, hide, stats, mode, ajar_doors)
        });
        if let Some(batch) = refresh.as_deref_mut().filter(|b| drew && b.requested(r)) {
            batch.replaced.insert(r);
        }
    }
    // The ring's copies (full_detail.rs, #2701): drawn only, never preparing a model on this
    // thread. A reference whose new model is not prepared stays pending (asked of the worker
    // threads, tried again at the next look); a new model that draws nothing (missing,
    // empty) leaves the old copy in place (`full_detail::swap_outcome`).
    let Some(ring) = ring.as_deref_mut().filter(|r| !r.pending_swaps.is_empty()) else { return };
    let started = std::time::Instant::now();
    let swaps = std::mem::take(&mut ring.pending_swaps);
    let mut in_ring = drawn_by_reference(
        &swaps,
        drawn.iter().map(|(e, v, c)| {
            let (retire, cell_p) = unwrap_foliage_parent(e, c.parent(), &wrappers);
            (retire, v.0, cell_p)
        }),
        |p| ring_cells.contains(p) && ring.owns(p),
    );
    for r in swaps {
        let Some(p) = world.index.placement(world.lo, world.schema, r) else { continue };
        // A ring swap may span frames: the base's model is the one scripts set by now.
        let Some(base) = p.base.and_then(|b| base_object(world.lo, world.schema, b)).map(|b| streamer.base_models.apply(b)) else { continue };
        let base = match streamer.model_overrides.get(&r) {
            Some(m) => base_object_with_model(base, m),
            None => base,
        };
        // Its copies by ring cell (drawn or still spawning, never a retiring one), and the
        // ring cells where its model spawned no shape before. A reference of a type the
        // ring never draws (an actor) has neither: a swap never draws it there.
        let mut targets: HashMap<Entity, Vec<Entity>> = HashMap::new();
        for (e, parent) in in_ring.remove(&r).unwrap_or_default() {
            targets.entry(parent).or_default().push(e);
        }
        for e in ring.retry_holders(r) {
            targets.entry(e).or_default();
        }
        if targets.is_empty() {
            // No ring copy now: a ring cell drawn later takes the model as it is then.
            continue;
        }
        let ready = base.world_model_path().is_none_or(|path| models.models_ready([(path.as_str(), base.world_alt_textures.as_slice())]));
        if !ready {
            ring.pending_swaps.insert(r);
            continue;
        }
        let flagged = crate::full_detail::flagged(world.lo, &p);
        for (cell_e, old) in targets {
            let Ok((cell, _)) = ring_cells.get(cell_e) else { continue };
            let rt = Affine3A::from_translation(-cell.translation) * ref_affine(&p);
            let drew = spawn_model(&mut commands, cell_e, &world, &p, r, &base, rt, &mut models, &mut emittance, &streamer.hide, ring.redraw_stats(), SpawnMode::Scenery, false);
            if crate::full_detail::swap_outcome(true, Some(drew)) == crate::full_detail::SwapOutcome::Replaced {
                for e in &old {
                    commands.entity(*e).try_despawn();
                }
            }
            // The cell's record for it changes only when it now draws, or had nothing drawn.
            if drew || old.is_empty() {
                ring.drew(cell_e, r, flagged, drew);
            }
            ring.redrawn(cell_e);
        }
    }
    ring.stats.ms += started.elapsed().as_secs_f64() * 1000.0;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::outfits::tests::{asset_fixture, empty_world_data, TestFiles};
    use crate::water::{WaterCache, WaterCtx, WaterMaterial};
    use bevy::ecs::system::RunSystemOnce;
    use bevy::render::storage::ShaderBuffer;
    use fnv_sim::{FormId, FormStore, RefTable, SimConfig};
    use nvf_play::script::with_world;
    use nvf_play::script_draw::{collect_refreshes, tests::{play_over, record, sub, top}, ModelRefresh};
    use nvf_play::sim::SimState;

    pub(crate) const LAMP: u32 = 0x100;
    /// Two references of the lamp.
    pub(crate) const LAMP_REF: u32 = 0x301;
    pub(crate) const OTHER_REF: u32 = 0x302;

    /// One static ("TestLamp", drawn from `bare.nif`) with two references, the assets to
    /// draw it and `pack.nif`, the game over the same plugin, and the systems that follow
    /// what its scripts do to models.
    pub(crate) fn lamp_app() -> (App, TestFiles) {
        const CELL: u32 = 0x200;
        let group = |label: [u8; 4], kind: i32, body: &[u8]| [&b"GRUP"[..], &((24 + body.len()) as u32).to_le_bytes(), &label, &kind.to_le_bytes(), &[0; 8], body].concat();
        let refr = |id: u32| record(b"REFR", 0, id, &[sub(b"NAME", LAMP.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])]);
        let label = CELL.to_le_bytes();
        let refs = group(label, 6, &group(label, 9, &[refr(LAMP_REF), refr(OTHER_REF)].concat()));
        let cells = [record(b"CELL", 0, CELL, &[sub(b"EDID", b"TestCell\0".to_vec())]), refs].concat();
        let play = play_over(&[
            top(b"STAT", &record(b"STAT", 0, LAMP, &[sub(b"EDID", b"TestLamp\0".to_vec()), sub(b"MODL", b"bare.nif\0".to_vec())])),
            top(b"CELL", &group([0; 4], 2, &group([0; 4], 3, &cells))),
        ]);
        let (lo, schema) = (play.0.lo, play.0.schema);
        let forms: &'static FormStore = Box::leak(Box::new(FormStore::build(lo, schema)));
        let refs: &'static RefTable = Box::leak(Box::new(RefTable::build(lo, schema)));
        let (mut app, files) = asset_fixture();
        app.insert_resource(WorldData { lo, schema, ..empty_world_data() })
            .insert_resource(SimState { forms, refs, world: fnv_sim::World::new(forms, refs, SimConfig::default()) })
            .insert_resource(ScriptState::over_plugins(lo.plugins))
            .insert_resource(crate::distant_objects::tests::test_streamer())
            .insert_resource(StagedStreamer(crate::distant_objects::tests::test_streamer()))
            // As Bevy's VisibilityPlugin, not in this app, has it.
            .register_required_components::<Mesh3d, Visibility>()
            .init_resource::<Time>()
            .init_resource::<ModelRefresh>()
            .init_resource::<crate::emittance::EmittanceState>()
            .init_resource::<crate::tree::TreeCache>()
            .init_resource::<Assets<crate::tree::LeafMaterial>>()
            .init_resource::<Assets<crate::tree::BarkMaterial>>()
            .init_resource::<WaterCache>()
            .init_resource::<Assets<WaterMaterial>>()
            .init_resource::<Assets<ShaderBuffer>>()
            .add_systems(PreUpdate, (collect_refreshes, sync_base_models))
            .add_systems(Update, swap_models);
        (app, files)
    }

    /// Run a script's lines on reference `on`.
    pub(crate) fn run(app: &mut App, on: u32, lines: &str) {
        app.world_mut().resource_scope(|world, mut scripts: Mut<ScriptState>| {
            let mut sim = world.resource_mut::<SimState>();
            let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId(on)), ..Default::default() };
            with_world(scripts.rt.as_mut().unwrap(), &mut sim, |rt| rt.game.run_query(&format!("Begin Function {{}}\n{lines}\nEnd"), ctx).unwrap());
        });
    }

    /// The fixture's models reference `r` is drawn with under `cell`, one per shape.
    pub(crate) fn models_drawn(app: &mut App, cell: Entity, r: u32) -> Vec<&'static str> {
        app.world_mut()
            .run_system_once(move |mut models: ModelCtx, drawn: Query<(&RefVisual, &ChildOf, &Mesh3d)>| -> Vec<&'static str> {
                let known = ["bare", "pack"].map(|name| (models.model(&format!("meshes\\{name}.nif")).unwrap().shapes[0].mesh.id(), name));
                let of = |mesh: &Mesh3d| known.iter().find(|(id, _)| *id == mesh.0.id()).map_or("another", |(_, name)| *name);
                drawn.iter().filter(|(v, parent, _)| v.0 == r && parent.parent() == cell).map(|(_, _, mesh)| of(mesh)).collect()
            })
            .unwrap()
    }

    /// A cell drawn now with reference `r` in it.
    fn draw_cell(app: &mut App, r: u32) -> Entity {
        let cell = app.world_mut().spawn((CellEntity, Transform::IDENTITY, Visibility::Inherited)).id();
        app.world_mut()
            .run_system_once(move |mut commands: Commands, world: Res<WorldData>, mut streamer: ResMut<Streamer>, mut models: ModelCtx, mut water: WaterCtx, mut trees: crate::tree::TreeCtx, mut emittance: ResMut<crate::emittance::EmittanceState>| {
                crate::world::draw_in_cell(&mut commands, &world, cell, r, &mut models, &mut water, &mut trees, &mut emittance, &mut streamer);
            })
            .unwrap();
        cell
    }

    /// The models scripts gave before a load are drawn from the first place on, before this
    /// run's scripts are ready, and stay once those have them too.
    #[test]
    fn a_place_drawn_before_the_scripts_are_ready_has_the_carried_models() {
        use nvf_play::phys::PhysState;
        let (mut app, _files) = lamp_app();
        app.init_resource::<PhysState>();
        let rt = app.world_mut().resource_mut::<ScriptState>().rt.take();
        carry_base_models(app.world_mut(), EditedModels::new(HashMap::from([(LAMP, "pack.nif".to_string())])));
        let cell = draw_cell(&mut app, LAMP_REF);
        app.update();
        assert_eq!(models_drawn(&mut app, cell, LAMP_REF), ["pack"]);
        assert_eq!(app.world().resource::<PhysState>().base_models.get(LAMP), Some("pack.nif"), "the collision too");

        let first = app.world().resource::<Streamer>().base_models.clone();
        app.world_mut().resource_mut::<ScriptState>().rt = rt;
        run(&mut app, LAMP_REF, r#"SetModelPath "pack.nif" TestLamp"#);
        app.update();
        assert!(app.world().resource::<Streamer>().base_models.same(&first), "nothing changed");
        assert_eq!(models_drawn(&mut app, cell, LAMP_REF), ["pack"]);
    }

    /// A script gives a static another model: what is drawn keeps its model until the script
    /// asks for it again, a cell drawn afterwards shows the new one, and the record's model
    /// comes back the same way.
    #[test]
    fn a_static_follows_the_model_path_a_script_sets() {
        let (mut app, _files) = lamp_app();
        let first = draw_cell(&mut app, LAMP_REF);
        app.update();
        assert_eq!(models_drawn(&mut app, first, LAMP_REF), ["bare"]);

        run(&mut app, LAMP_REF, r#"SetModelPath "pack.nif" TestLamp"#);
        app.update();
        assert_eq!(models_drawn(&mut app, first, LAMP_REF), ["bare"], "not asked for again yet");
        let later = draw_cell(&mut app, OTHER_REF);
        app.update();
        assert_eq!(models_drawn(&mut app, later, OTHER_REF), ["pack"], "drawn after the script");
        assert!(app.world().resource::<StagedStreamer>().0.base_models.same(&app.world().resource::<Streamer>().base_models), "the place behind a door too");

        run(&mut app, LAMP_REF, "Update3DAlt 1");
        app.update();
        assert_eq!(models_drawn(&mut app, first, LAMP_REF), ["pack"], "drawn again, once");

        run(&mut app, LAMP_REF, "SetModelPath \"bare.nif\" TestLamp\nUpdate3DAlt 1");
        app.update();
        assert_eq!(models_drawn(&mut app, first, LAMP_REF), ["bare"], "switched back");
        let last = draw_cell(&mut app, OTHER_REF);
        app.update();
        assert_eq!(models_drawn(&mut app, last, OTHER_REF), ["bare"]);
        assert_eq!(models_drawn(&mut app, later, OTHER_REF), ["pack"], "another reference, not asked for");
    }

    /// The one pass over the drawn entities finds what a search per reference finds, in the
    /// same order.
    #[test]
    fn drawn_by_reference_is_the_search_of_each() {
        let entity = |n: u32| Entity::from_raw_u32(n).unwrap();
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |below: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 33) as u32 % below
        };
        for round in 0..200 {
            let drawn: Vec<(Entity, u32, Entity)> = (0..next(60)).map(|i| (entity(100 + i), next(12), entity(1 + next(6)))).collect();
            let ids: BTreeSet<u32> = (0..next(8)).map(|_| next(14)).collect();
            let keep = |parent: Entity| parent != entity(3) && parent != entity(6);
            let found = drawn_by_reference(&ids, drawn.iter().copied(), keep);
            for r in 0..14 {
                let each: Vec<(Entity, Entity)> = drawn.iter().filter(|d| ids.contains(&r) && d.1 == r && keep(d.2)).map(|d| (d.0, d.2)).collect();
                assert_eq!(found.get(&r).cloned().unwrap_or_default(), each, "round {round}, reference {r}");
            }
        }
    }

    #[test]
    fn empty_stage_retires_the_intact_model_but_failed_refresh_keeps_it() {
        for (changed, particles) in [(false, false), (true, false), (true, true)] {
            let mut world = World::new();
            let cell = world.spawn_empty().id();
            let intact = world.spawn((RefVisual(7), ChildOf(cell))).id();
            let stage = nvf_assets::model::PreparedModel { particles, ..default() };
            let drew = replace_model(&mut world.commands(), changed, [intact], |commands, mode| {
                assert_eq!(mode, if changed { SpawnMode::Full } else { SpawnMode::Refresh });
                crate::world::spawn_emitters(commands, cell, 7, &stage, "stage.nif", Affine3A::IDENTITY);
                !stage.shapes.is_empty()
            });
            world.flush();
            assert!(!drew);
            assert_eq!(world.get_entity(intact).is_err(), changed);
            assert_eq!(world.query::<&RefVisual>().iter(&world).count(), usize::from(!changed || particles));
            assert_eq!(world.query::<&crate::particles::ModelEmitter>().iter(&world).count(), usize::from(particles));
        }
    }

    /// A model swap (`SetModelPath` + `Update3DAlt` or destruction replacement) on a
    /// `FLOR` reference traverses a `FoliageWrapper` between the cell and the `RefVisual`
    /// shapes, despawning the wrapper and spawning the replacement model under the owning
    /// cell.
    #[test]
    fn swap_models_finds_and_replaces_foliage_wrapped_flor_visual() {
        const FLOR_BASE: u32 = 0x110;
        const FLOR_REF: u32 = 0x310;
        const CELL: u32 = 0x200;
        let group = |label: [u8; 4], kind: i32, body: &[u8]| {
            [&b"GRUP"[..], &((24 + body.len()) as u32).to_le_bytes(), &label, &kind.to_le_bytes(), &[0; 8], body].concat()
        };
        let refr = record(
            b"REFR",
            0,
            FLOR_REF,
            &[sub(b"NAME", FLOR_BASE.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])],
        );
        let label = CELL.to_le_bytes();
        let refs = group(label, 6, &group(label, 9, &refr));
        let cells = [record(b"CELL", 0, CELL, &[sub(b"EDID", b"TestFlorCell\0".to_vec())]), refs].concat();
        let play = play_over(&[
            top(
                b"FLOR",
                &record(
                    b"FLOR",
                    0,
                    FLOR_BASE,
                    &[sub(b"EDID", b"TestFlora\0".to_vec()), sub(b"MODL", b"bare.nif\0".to_vec())],
                ),
            ),
            top(b"CELL", &group([0; 4], 2, &group([0; 4], 3, &cells))),
        ]);
        let (lo, schema) = (play.0.lo, play.0.schema);
        let forms: &'static FormStore = Box::leak(Box::new(FormStore::build(lo, schema)));
        let refs_tbl: &'static RefTable = Box::leak(Box::new(RefTable::build(lo, schema)));
        let (mut app, _files) = asset_fixture();
        app.insert_resource(WorldData { lo, schema, ..empty_world_data() })
            .insert_resource(SimState { forms, refs: refs_tbl, world: fnv_sim::World::new(forms, refs_tbl, SimConfig::default()) })
            .insert_resource(ScriptState::over_plugins(lo.plugins))
            .insert_resource(crate::distant_objects::tests::test_streamer())
            .insert_resource(StagedStreamer(crate::distant_objects::tests::test_streamer()))
            .register_required_components::<Mesh3d, Visibility>()
            .init_resource::<Time>()
            .init_resource::<ModelRefresh>()
            .init_resource::<crate::emittance::EmittanceState>()
            .init_resource::<crate::tree::TreeCache>()
            .init_resource::<Assets<crate::tree::LeafMaterial>>()
            .init_resource::<Assets<crate::tree::BarkMaterial>>()
            .init_resource::<WaterCache>()
            .init_resource::<Assets<WaterMaterial>>()
            .init_resource::<Assets<ShaderBuffer>>()
            .add_systems(PreUpdate, (collect_refreshes, sync_base_models))
            .add_systems(Update, swap_models);

        let cell = app
            .world_mut()
            .spawn((CellEntity, Transform::IDENTITY, Visibility::Inherited))
            .id();
        let wrapper = app
            .world_mut()
            .spawn((nvf_play::FoliageWrapper, Transform::IDENTITY, Visibility::Inherited, ChildOf(cell)))
            .id();
        // Two wrapped child parts of the FLOR reference sharing one FoliageWrapper.
        app.world_mut().spawn((RefVisual(FLOR_REF), ChildOf(wrapper)));
        app.world_mut().spawn((RefVisual(FLOR_REF), ChildOf(wrapper)));
        app.update();

        run(&mut app, FLOR_REF, "SetModelPath \"pack.nif\" TestFlora\nUpdate3DAlt 1");
        app.update();

        assert!(
            app.world().get_entity(wrapper).is_err(),
            "FoliageWrapper and its old wrapped FLOR children must be despawned on model swap"
        );
        assert_eq!(
            models_drawn(&mut app, cell, FLOR_REF),
            ["pack"],
            "replacement FLOR model must be spawned directly under the owning cell"
        );
    }
}
