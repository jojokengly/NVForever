//! Scene evidence comes from mesh visibility and loaded references, never from
//! the requested destination. Visibility is a CPU observation, not pixel proof.
use super::*;
use nvf_play::{
    player::Player,
    script::{Capture, ScriptState},
    sim::SimState,
    RefVisual,
};
use std::collections::BTreeSet;

#[derive(Resource)]
struct Materials {
    scene: Box<SceneReader>,
    water: fn(&mut World) -> usize,
    trees: fn(&mut World) -> usize,
    grass: fn(&mut World) -> usize,
}

fn seen<M: Material>(world: &mut World) -> usize {
    world
        .query_filtered::<&ViewVisibility, (With<Mesh3d>, With<MeshMaterial3d<M>>)>()
        .iter(world)
        .filter(|v| v.get())
        .count()
}

type SceneReader = dyn Fn(&mut World, &mut Map<String, Value>) + Send + Sync;
pub fn install_materials<
    W: Material,
    T: Material,
    G: Material,
    I: Material,
    S: Component,
    M: Component,
    A: Material,
    L: Resource,
    P: Resource,
    F: Message,
>(
    app: &mut App,
    layers: fn(&A) -> u32,
    lod: fn(&L) -> (usize, usize),
    drops: fn(&P) -> usize,
) {
    if std::env::var_os("NVF_PLAY_TEST_FUNCTIONS").is_some() && nvf_assets::data::oblivion_game() {
        app.add_systems(Last, footfalls::<F>)
            .insert_resource(Materials {
                scene: Box::new(move |world, out| {
                    if let Some(l) = world.get_resource::<L>() {
                        let (chunks, pending) = lod(l);
                        out.insert("lod_chunks".into(), json!(chunks));
                        out.insert("pending".into(), json!(pending));
                    }
                    if let Some(p) = world.get_resource::<P>() {
                        let count = drops(p);
                        out.insert("precipitation".into(), json!(count));
                        out.insert("rain_draws".into(), json!(count));
                    }
                    let mut q = world.query_filtered::<&ViewVisibility, With<M>>();
                    out.insert("moons".into(), json!(q.iter(world).count()));
                    out.insert(
                        "visible".into(),
                        json!(q.iter(world).filter(|v| v.get()).count()),
                    );
                    out.insert(
                        "sky".into(),
                        json!(world
                            .query_filtered::<&ViewVisibility, With<S>>()
                            .iter(world)
                            .any(|v| v.get())),
                    );
                    let mut terrain = world.query::<(&ViewVisibility, &MeshMaterial3d<A>)>();
                    if let Some(mats) = world.get_resource::<Assets<A>>() {
                        let max = terrain
                            .iter(world)
                            .filter(|(v, _)| v.get())
                            .filter_map(|(_, m)| mats.get(&m.0))
                            .map(layers)
                            .max();
                        if let Some(n) = max {
                            out.insert("splat_layers".into(), json!(n));
                        }
                    }
                }),
                water: seen::<W>,
                trees: seen::<T>,
                grass: |w| seen::<G>(w) + seen::<I>(w),
            });
    }
}

pub(super) fn prepare(world: &mut World, id: &str) {
    use crate::oblivion_test_aid::dispatch_capture;
    let cell = match id {
        "population_ICMarketDistrict" | "theft" => Some("ICMarketDistrict03"),
        "plaza" => Some("ICMarketDistrict02"),
        "water" => Some("ICMarketDistrict04"),
        "population_WeynonPrioryHouse" => Some("WeynonPrioryHouse"),
        "population_WeynonPrioryExterior" | "population_Tamriel" | "terrain" => {
            Some("WeynonPrioryExterior")
        }
        "fire" | "audio" | "closed" | "door_collision" => Some("ImperialDungeon01"),
        "sewer" | "swim" => Some("ImperialSewerSystemTempleDistrict"),
        "aim_BOOK" => Some("ICMarketDistrictFirstEdition"),
        "aim_FLOR" => Some("ImperialDungeon04"),
        "walk" | "aim_MISC" | "aim_CONT" | "aim_DOOR" | "aim_NPC_" | "sack" | "grab" => {
            Some("ImperialDungeon01")
        }
        _ => None,
    };
    if let Some(cell) = cell {
        dispatch_capture(world, Capture::Console(format!("coc {cell}")));
    }
}

#[derive(Default)]
pub(super) struct Survey {
    visible: BTreeSet<FormId>,
    heading: Option<f32>,
    steps: usize,
    surfaces: BTreeSet<u32>,
    door: Option<Passage>,
    closed: Option<bool>,
    opened: Option<bool>,
    flame: BTreeMap<Entity, f32>,
    changes: usize,
    movement: BTreeMap<FormId, (Vec3, usize)>,
    actors: BTreeMap<FormId, (Vec3, Option<FormId>)>,
}
impl Survey {
    pub(super) fn tick(&mut self, world: &mut World, id: &str, tick: u16) {
        if id == "fire" {
            let mut q = world.query::<(Entity, &PointLight, &GlobalTransform)>();
            if let Some(torch) = world
                .get_resource::<SimState>()
                .and_then(|s| s.refs.get(FormId(0x387d3)))
            {
                let at = nvf_play::space::to_bevy(torch.pos);
                let changed = q
                    .iter(world)
                    .filter(|(_, _, t)| t.translation().distance(at) < 150.)
                    .any(|(e, l, _)| {
                        self.flame
                            .insert(e, l.intensity)
                            .is_some_and(|v| v != l.intensity)
                    });
                self.changes += usize::from(changed);
            }
        }
        if matches!(id, "closed" | "opened" | "door_collision") {
            if tick == 1 {
                self.door = passage(world, id);
                if let Some(d) = &self.door {
                    if id != "closed" && !d.open(world) {
                        world.resource_mut::<nvf_play::activate::ActivateNext>().0 = Some(d.id);
                    }
                }
            }
            if let Some(d) = &self.door {
                if tick == 1 {
                    self.closed = Some(!d.open(world) && d.blocked(world));
                }
                if tick == 70 {
                    self.opened = Some(d.open(world) && !d.blocked(world));
                }
                if id == "door_collision" && tick == 110 && d.open(world) {
                    world.resource_mut::<nvf_play::activate::ActivateNext>().0 = Some(d.id);
                }
            }
        }
        if id == "plaza" && tick == 10 {
            // `ICMarketStreet01` center in `ICMarketDistrict02` (verified in Oblivion.esm:
            // [32960, 70784, 3584]), framed north along the paved central street.
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Goto(
                    [32960., 70350., 3680.],
                    Some((0f32.to_radians(), -18f32.to_radians())),
                ),
            );
        }
        if id == "water" && tick == 10 {
            // Unobstructed promenade edge in `ICMarketDistrict04` overlooking the 77-lilypad
            // pool (`water_height = 3450.0`, lily centroid around [30100, 68300, 3450]).
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Goto(
                    [30700., 68300., 3600.],
                    Some((-90f32.to_radians(), -14f32.to_radians())),
                ),
            );
        }
        if id == "schedule" && tick == 1 {
            if let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() {
                for (&key, npc) in &ai.npcs {
                    if npc.cell_id == ai.player_cell_id && !npc.is_dead {
                        self.actors
                            .insert(key, (npc.pos.into(), npc.authoritative_package_id));
                    }
                }
            }
        }
        if id == "schedule" {
            if let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() {
                for &key in self.actors.keys() {
                    if let Some(n) = ai.npcs.get(&key) {
                        let pos = Vec3::from(n.pos);
                        let (last, count) = self.movement.entry(key).or_insert((pos, 0));
                        if *last != pos && n.authoritative_package_id.is_some() {
                            *count += 1;
                        }
                        *last = pos;
                    }
                }
            }
        }
        if !id.starts_with("population_") || tick < 8 {
            return;
        }
        if let Some(mut player) = world.get_resource_mut::<Player>() {
            let start = *self.heading.get_or_insert(player.heading);
            player.heading = start + std::f32::consts::TAU * f32::from((tick - 8) % 40) / 40.;
        }
        let mut query = world.query_filtered::<(&RefVisual, &ViewVisibility), With<Mesh3d>>();
        for (r, v) in query.iter(world) {
            if v.get() {
                self.visible.insert(FormId(r.0));
            }
        }
    }

    pub(super) fn report(&self, world: &mut World, id: &str, out: &mut Map<String, Value>) {
        macro_rules! put {
            ($k:expr,$v:expr) => {{
                out.insert($k.into(), json!($v));
            }};
        }
        if id == "audio" {
            put!("footsteps", self.steps);
            put!("materials", self.surfaces.len());
        }
        if let Some(d) = &self.door {
            put!("open", d.open(world));
            put!("leaves", d.leaves);
            put!("blocked", d.blocked(world));
            if let Some(v) = self.closed {
                put!("closed_block", v);
            }
            if let Some(v) = self.opened {
                put!("opened_clear", v);
            }
            put!(
                "closed_again",
                self.opened == Some(true) && !d.open(world) && d.blocked(world)
            );
            if let Some(p) = world.get_resource::<Player>() {
                put!(
                    "traversed",
                    (Vec3::from(p.feet) - d.center).dot(d.direction) > 0.
                );
            }
        }
        if id == "fire" {
            put!("frames_changed", self.changes);
            put!(
                "lights",
                world
                    .query_filtered::<&ViewVisibility, With<PointLight>>()
                    .iter(world)
                    .filter(|v| v.get())
                    .count()
            );
        }
        if id == "sewer" {
            if let Some(z) = world
                .get_resource::<nvf_play::Location>()
                .and_then(|l| l.interior)
                .and_then(|k| {
                    world
                        .get_resource::<nvf_play::PlayWorld>()?
                        .0
                        .index
                        .cells
                        .get(&k)?
                        .water_height
                })
            {
                put!("water_level", z);
            }
        }
        if matches!(id, "water" | "terrain" | "sewer" | "rain" | "night") {
            if world.contains_resource::<Materials>() {
                world.resource_scope(|world, m: Mut<Materials>| (m.scene)(world, out));
            }
            if let Some(m) = world.get_resource::<Materials>() {
                let (water, trees, grass) = (m.water, m.trees, m.grass);
                let count = water(world);
                put!("drawn_water", count);
                put!("surface_visible", count > 0);
                put!("trees", trees(world));
                put!("grass", grass(world));
            }
        }
        if id == "plaza" {
            // Mesh leaves can inherit their reference from a model holder.
            // STATs are render data and need not have a simulation form.
            let mut meshes = world.query_filtered::<(Entity, &ViewVisibility), With<Mesh3d>>();
            let mut visible = BTreeSet::new();
            for (entity, visibility) in meshes.iter(world) {
                if !visibility.get() {
                    continue;
                }
                let mut current = entity;
                loop {
                    if let Some(r) = world.get::<RefVisual>(current) {
                        visible.insert(r.0);
                        break;
                    }
                    let Some(parent) = world.get::<ChildOf>(current) else {
                        break;
                    };
                    current = parent.parent();
                }
            }
            if let Some(play) = world.get_resource::<nvf_play::PlayWorld>() {
                let (cobbles, slabs) = masonry(play.0.lo, play.0.schema, visible);
                put!("cobbles", cobbles);
                put!("slabs", slabs);
                put!("drawn", cobbles + slabs > 0);
            }
        }
        if id == "schedule" {
            if let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() {
                if let Some((key, distance, changed)) = self
                    .actors
                    .iter()
                    .filter_map(|(key, (pos, pkg))| {
                        let npc = ai.npcs.get(key)?;
                        Some((
                            key,
                            pos.distance(npc.pos.into()),
                            *pkg != npc.authoritative_package_id,
                        ))
                    })
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                {
                    put!("actor", key.0);
                    if let Some((_, steps)) = self.movement.get(key) {
                        put!("nav_steps", steps);
                    }
                    put!("distance", distance);
                    put!("package_changed", changed);
                }
            }
        }
        if !id.starts_with("population_") {
            return;
        }
        let Some(sim) = world.get_resource::<SimState>() else {
            return;
        };
        let Some(rt) = world
            .get_resource::<ScriptState>()
            .and_then(|s| s.rt.as_ref())
        else {
            return;
        };
        let mut eligible = BTreeSet::new();
        let mut achr = 0;
        let mut acre = 0;
        for cell in &rt.game.loaded_cells {
            for &key in sim.refs.by_cell.get(cell).into_iter().flatten() {
                let Some(r) = sim.refs.get(key) else { continue };
                if key == FormId::PLAYER_REF
                    || !matches!(&r.sig, b"ACHR" | b"ACRE")
                    || rt.game.is_dead(key)
                    || !nvf_play::activate::drawn(sim, world.get_resource(), key.0)
                    || !eligible.insert(key)
                {
                    continue;
                }
                if self.visible.contains(&key) {
                    if r.sig == *b"ACHR" {
                        achr += 1
                    } else {
                        acre += 1
                    }
                }
            }
        }
        put!("eligible", eligible.len());
        put!("achr", achr);
        put!("acre", acre);
        put!("missing", eligible.difference(&self.visible).count());
        if let (Some(l), Some(pw)) = (
            world.get_resource::<nvf_play::Location>(),
            world.get_resource::<nvf_play::PlayWorld>(),
        ) {
            if let Some(ws) =
                pw.0.index
                    .worldspaces
                    .get(&l.world)
                    .filter(|_| l.interior.is_none())
            {
                if let Some(edid) = &ws.edid {
                    put!("world", edid);
                    if id != "population_WeynonPrioryExterior" {
                        put!("place", edid);
                    }
                }
            }
        }
    }
}

use nvf_play::phys::PhysState;
fn footfalls<F: Message>(
    mut events: MessageReader<F>,
    runner: Option<ResMut<ProbeRunner>>,
    player: Option<Res<Player>>,
    phys: Option<ResMut<PhysState>>,
) {
    let count = events.read().count();
    let Some(mut r) = runner.filter(|r| {
        count > 0 && r.stage == StepStage::Drive && r.request.steps[r.cursor].id == "audio"
    }) else {
        return;
    };
    r.survey.steps += count;
    if let (Some(p), Some(mut phys)) = (player, phys) {
        if let Some(material) = phys
            .ground_below(p.feet, 20., 100.)
            .and_then(|h| h.material)
        {
            r.survey.surfaces.insert(material);
        }
    }
}

struct Passage {
    id: u32,
    center: Vec3,
    direction: Vec3,
    leaves: usize,
}
impl Passage {
    fn open(&self, world: &World) -> bool {
        world
            .get_resource::<SimState>()
            .and_then(|s| s.world.peek(FormId(self.id)))
            .is_some_and(|r| r.open)
    }
    fn blocked(&self, world: &mut World) -> bool {
        let Some(mut phys) = world.get_resource_mut::<PhysState>() else {
            return false;
        };
        let start = self.center + Vec3::Z * 48. - self.direction * 96.;
        phys.ray_all(
            start.into(),
            self.direction.into(),
            192.,
            fnv_phys::Filter {
                no_actors: true,
                ..default()
            },
        )
        .iter()
        .any(|h| matches!(h.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==self.id))
    }
}

fn passage(world: &mut World, id: &str) -> Option<Passage> {
    let sim = world.get_resource::<SimState>()?;
    let phys = world.get_resource::<PhysState>()?;
    let feet = Vec3::from(world.get_resource::<Player>()?.feet);
    let (&key, door) = phys
        .doors
        .iter()
        .filter(|(k, _)| sim.refs.get(FormId(**k)).is_some())
        .min_by_key(|(k, d)| {
            (
                d.bodies.objects.len() != 2,
                feet.distance_squared(sim.refs.get(FormId(**k)).unwrap().pos.into()) as u32,
            )
        })?;
    let placed = sim.refs.get(FormId(key))?;
    let center = Vec3::from(placed.pos);
    let (sin, cos) = placed.rot[2].sin_cos();
    let direction = Vec3::new(sin, cos, 0.);
    let door = Passage {
        id: key,
        center,
        direction,
        leaves: door.bodies.objects.len(),
    };
    if id != "opened" {
        crate::oblivion_test_aid::dispatch_capture(
            world,
            Capture::Goto((center - direction * 75.).into(), Some((placed.rot[2], 0.))),
        );
    }
    Some(door)
}

/// Count each visible reference once even when the NIF has multiple shapes.
pub(super) fn masonry(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    visible: BTreeSet<u32>,
) -> (usize, usize) {
    let mut cobbles = 0;
    let mut slabs = 0;
    for r in visible {
        let Some(base) = fnv_world::placed::placement(lo, schema, r)
            .and_then(|p| p.base)
            .and_then(|b| fnv_world::placed::base_object(lo, schema, b))
        else {
            continue;
        };
        // [observed: Oblivion.esm STAT records by the market street]
        let name = base.edid.unwrap_or_default().to_ascii_lowercase();
        cobbles += usize::from(name.starts_with("icmarketstreet") || name.contains("cobble"));
        slabs += usize::from(
            [
                "icdoorsteps",
                "icstatuebase",
                "ichstonewallwell",
                "iccolarc",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix)),
        );
    }
    (cobbles, slabs)
}
