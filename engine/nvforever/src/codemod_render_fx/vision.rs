//! [design] Depth-tested thermal proxies for opt-in camera feeds.
//! No persistent target pool. Dropping the extracted pass drops its mask.
use super::*;
use bevy::camera::Exposure;
use nvf_play::{grass_fire::GrassFires, hitvol::ActorParts, script::ScriptState};

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct Vision {
    pub heat: bool,
    pub stops: f32,
}

impl Vision {
    pub fn exposure(self) -> Exposure {
        Exposure {
            ev100: Exposure::default().ev100 - self.stops,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Heat {
    Cold,
    Warm,
    Hot,
}

fn classify(actor: bool, dead: bool, synthetic: bool, emitter: bool) -> Heat {
    if actor && dead {
        Heat::Cold
    } else if synthetic || emitter {
        Heat::Warm
    } else if actor {
        Heat::Hot
    } else {
        Heat::Cold
    }
}

pub(super) struct Mask {
    size: UVec2,
    pixels: Vec<u32>,
    remaining: usize,
}

impl Mask {
    fn new(size: UVec2) -> Self {
        Self {
            size,
            pixels: vec![0; (size.x * size.y) as usize],
            remaining: 1 << 20,
        }
    }

    // Truncated positive float bits sort by distance. Round the far end up
    // before reserving its low bit for the class. A blank texel is always cold.
    fn sphere(&mut self, p: Vec3, radius: f32, focal: f32, heat: Heat) {
        if self.remaining == 0
            || heat == Heat::Cold
            || !p.is_finite()
            || !radius.is_finite()
            || p.z <= 0.0
            || radius <= 0.0
            || !focal.is_finite()
        {
            return;
        }
        let center = self.size.as_vec2() * 0.5 + p.truncate() * (focal / p.z);
        let radius_px = (radius * focal / p.z).max(0.5);
        let start = (center - radius_px)
            .max(Vec2::ZERO)
            .as_uvec2()
            .min(self.size);
        let end = (center + radius_px)
            .ceil()
            .max(Vec2::ZERO)
            .as_uvec2()
            .min(self.size);
        let front = (p.z - radius).max(0.0).to_bits() & 0xffff0000;
        let back = (((p.z + radius).to_bits() >> 16) + 2) & 0xfffe;
        let word = front | back | u32::from(heat == Heat::Warm);
        for y in start.y..end.y {
            for x in start.x..end.x {
                if self.remaining == 0 {
                    return;
                }
                self.remaining -= 1;
                if (Vec2::new(x as f32, y as f32) + 0.5).distance_squared(center)
                    > radius_px * radius_px
                {
                    continue;
                }
                let cell = &mut self.pixels[(y * self.size.x + x) as usize];
                if *cell == 0 || front < (*cell & 0xffff0000) {
                    *cell = word;
                }
            }
        }
    }

    pub fn upload(&self, device: &RenderDevice, queue: &RenderQueue) -> TextureView {
        let bytes: Vec<u8> = self.pixels.iter().flat_map(|v| v.to_le_bytes()).collect();
        device
            .create_texture_with_data(
                queue,
                &TextureDescriptor {
                    label: Some("owned RTT heat"),
                    size: Extent3d {
                        width: self.size.x,
                        height: self.size.y,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::R32Uint,
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                bevy::render::render_resource::TextureDataOrder::LayerMajor,
                &bytes,
            )
            .create_view(&TextureViewDescriptor::default())
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Sources<'w, 's> {
    sim: Option<Res<'w, nvf_play::sim::SimState>>,
    parts: Option<Res<'w, ActorParts>>,
    script: Option<Res<'w, ScriptState>>,
    fires: Option<Res<'w, GrassFires>>,
    particles: Option<Res<'w, crate::particles::Particles>>,
    emitters: Query<
        'w,
        's,
        (
            bevy::prelude::Entity,
            &'static GlobalTransform,
            &'static crate::particles::ModelEmitter,
            &'static InheritedVisibility,
        ),
    >,
    points: Query<
        'w,
        's,
        (
            &'static GlobalTransform,
            &'static PointLight,
            &'static InheritedVisibility,
        ),
    >,
    spots: Query<
        'w,
        's,
        (
            &'static GlobalTransform,
            &'static SpotLight,
            &'static InheritedVisibility,
        ),
    >,
}

// Between script turns only SimState owns the live inventory and spawned refs.
// Keep the script game's extra state, pick seed and runtime list overrides.
fn actor_heat(
    sim: Option<&nvf_play::sim::SimState>,
    game: Option<&fnv_game::Game<'_>>,
    actor: fnv_sim::FormId,
) -> Heat {
    let dead = game.is_some_and(|g| g.is_dead(actor));
    let insulated = sim.is_some_and(|sim| {
        if fnv_game::tweaks::world_wears_power_armor(&sim.world, actor) {
            return true;
        }
        let (Some(game), Some(base)) = (game, sim.base_of(actor.0)) else {
            return false;
        };
        let (seed, at) = sim.pick(game, actor);
        // [documented: crates/fnv-game/src/companion_wheel.rs, ROBOT]
        // Only the resolved creature-type trait counts, never names or EditorIDs.
        game.runtime_template_source(base, seed, at, |d| d.template_traits)
            .is_some_and(|(_, def)| def.creature_type == Some(6))
    });
    classify(true, dead, insulated, false)
}

const SOURCE_LIMIT: usize = 256;

fn nearest_bodies(
    parts: &ActorParts,
    eye: Vec3,
) -> impl Iterator<Item = (u32, &nvf_play::hitvol::PosedParts)> {
    let eye = crate::world::bevy_to_game(eye);
    let mut bodies: Vec<_> = parts
        .by_ref
        .iter()
        .filter_map(|(&id, body)| {
            let distance = eye.distance_squared(Vec3::from_array(body.segments.first()?.a));
            Some((distance, id, body))
        })
        .collect();
    bodies.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    bodies
        .into_iter()
        .take(SOURCE_LIMIT)
        .map(|(_, id, body)| (id, body))
}

/// Live emission only: a visible model emitter is a heat source while the particle pass
/// reports that some system of it is actually giving birth (on, rate above zero, under
/// its emitter limit). Asset paths, names and the emitter's kind never take part.
fn emits(
    particles: Option<&crate::particles::Particles>,
    emitter: bevy::prelude::Entity,
    visible: bool,
) -> bool {
    visible && particles.is_some_and(|p| p.is_emitting(emitter))
}

fn emitter_positions<'a>(
    emitters: impl Iterator<Item = (Vec3, bool)> + 'a,
) -> impl Iterator<Item = Vec3> + 'a {
    emitters
        .filter(|(_, active)| *active)
        .take(SOURCE_LIMIT)
        .map(|(pos, _)| pos)
}

fn active_lights(
    lights: impl Iterator<Item = (Vec3, f32, f32, bool)>,
) -> impl Iterator<Item = (Vec3, f32)> {
    lights
        .filter(|(_, intensity, range, visible)| *visible && *intensity > 0. && *range > 0.)
        .take(SOURCE_LIMIT)
        .map(|(pos, _, range, _)| (pos, range))
}

impl Sources<'_, '_> {
    pub fn build(&self, pose: &Transform, projection: &Projection, size: UVec2) -> Option<Mask> {
        let Projection::Perspective(lens) = projection else {
            return None;
        };
        if size.min_element() == 0 || size.max_element() > fnv_codemod::phase3c::MAX_RTT_DIM_V05 {
            return None;
        }
        let focal = 0.5 * size.y as f32 / (0.5 * lens.fov).tan();
        let mut mask = Mask::new(size);
        let view =
            |v: Vec3| (pose.rotation.inverse() * (v - pose.translation)) * Vec3::new(1., -1., -1.);
        let game = |v: [f32; 3]| view(Vec3::new(v[0], v[2], -v[1]));
        if let Some(parts) = self.parts.as_deref() {
            let runtime = self.script.as_deref().and_then(|s| s.rt.as_ref());
            for (id, body) in nearest_bodies(parts, pose.translation) {
                if mask.remaining == 0 {
                    break;
                }
                let heat = actor_heat(
                    self.sim.as_deref(),
                    runtime.map(|rt| &rt.game),
                    fnv_sim::FormId(id),
                );
                if heat == Heat::Cold {
                    continue;
                }
                for seg in body.segments.iter().take(32) {
                    if seg.part == nvf_play::hitvol::WEAPON_PART {
                        continue;
                    }
                    let a = game(seg.a);
                    let b = game(seg.b);
                    let radius = seg
                        .radius
                        .unwrap_or_else(|| nvf_play::hitvol::limb_radius(seg.limb, 128.))
                        .clamp(2., 96.);
                    let steps = (a.distance(b) / radius).ceil().clamp(1., 8.) as u32;
                    for i in 0..=steps {
                        mask.sphere(a.lerp(b, i as f32 / steps as f32), radius, focal, heat);
                    }
                }
            }
        }
        if let Some(fires) = self.fires.as_deref() {
            for fire in fires
                .fires
                .fires()
                .iter()
                .filter(|f| f.burning > 0)
                .take(64)
            {
                mask.sphere(game(fire.origin), 32., focal, Heat::Warm);
            }
        }
        // [design] A visible, actually emitting model emitter is a warm source.
        let particles = self.particles.as_deref();
        let models = self
            .emitters
            .iter()
            .map(|(entity, t, _, v)| (t.translation(), emits(particles, entity, v.get())));
        for pos in emitter_positions(models) {
            mask.sphere(view(pos), 32., focal, Heat::Warm);
        }
        let points = self
            .points
            .iter()
            .map(|(t, l, v)| (t.translation(), l.intensity, l.range, v.get()));
        let spots = self
            .spots
            .iter()
            .map(|(t, l, v)| (t.translation(), l.intensity, l.range, v.get()));
        for (pos, range) in active_lights(points.chain(spots)) {
            mask.sphere(view(pos), (range * 0.05).clamp(2., 24.), focal, Heat::Warm);
        }
        Some(mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawned_robot_and_equipment_use_the_live_world_between_ticks() {
        use fnv_sim::forms::{ActorBase, BaseData, BaseForm, Item, ItemKind};
        use fnv_sim::{FormId, FormStore, RefTable, World as SimWorld};
        let mut forms = FormStore::default();
        let robot = FormId(0x801);
        let suit = FormId(0x802);
        let plain = FormId(0x803);
        let mut armor = Item::minimal(ItemKind::Armor, None, None);
        armor.power_armor = true;
        armor.slots = Some(fnv_game::detection::UPPER_BODY);
        let actor = || {
            BaseData::Actor(ActorBase {
                entries: vec![],
                attributes: None,
            })
        };
        for (id, sig, data) in [
            (FormId::PLAYER_BASE, *b"NPC_", actor()),
            (robot, *b"CREA", actor()),
            (plain, *b"CREA", actor()),
            (suit, *b"ARMO", BaseData::Item(armor)),
        ] {
            forms.sigs.insert(id, sig);
            forms.bases.insert(
                id,
                BaseForm {
                    id,
                    sig,
                    edid: None,
                    name: None,
                    script: None,
                    prompt: None,
                    voice_filter: false,
                    data,
                },
            );
        }
        let forms = Box::leak(Box::new(forms));
        let refs = Box::leak(Box::new(RefTable::default()));
        let mut sim = nvf_play::sim::SimState {
            forms,
            refs,
            world: SimWorld::new(forms, refs, default()),
        };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let functions = root.join("script/functions.json");
        let mut data = fnv_game::GameData::build(
            &fnv_esm::LoadOrder::new(&[]).unwrap(),
            &fnv_esm::Schema::load_dir(root.join("fnv")).unwrap(),
            fnv_script::FunctionTable::load(&functions).unwrap(),
            &serde_json::from_slice(&std::fs::read(&functions).unwrap()).unwrap(),
            refs,
        );
        data.actors.insert(
            robot,
            fnv_game::data::ActorDef {
                sig: *b"CREA",
                creature_type: Some(6),
                ..default()
            },
        );
        data.actors.insert(
            plain,
            fnv_game::data::ActorDef {
                sig: *b"CREA",
                creature_type: Some(1),
                ..default()
            },
        );
        // Renaming controls: a robot with an ordinary EditorID stays insulated, and a
        // non-robot with a robot-sounding EditorID stays hot.
        data.edid_of.insert(robot, "OrdinaryName".into());
        data.edid_of.insert(plain, "SynthRobotAndroid".into());
        let mut game = fnv_game::Game::new(&data, SimWorld::new(forms, refs, default()), default());
        let spawned = sim.world.place(robot, None, [0.; 3], [0.; 3], 1).unwrap();
        assert_eq!(spawned.0 >> 24, 0xff);
        assert!(game.world.peek(spawned).is_none());
        assert_eq!(actor_heat(Some(&sim), Some(&game), spawned), Heat::Warm);
        let decoy = sim.world.place(plain, None, [0.; 3], [0.; 3], 1).unwrap();
        assert_eq!(actor_heat(Some(&sim), Some(&game), decoy), Heat::Hot);
        let player = FormId::PLAYER_REF;
        sim.world.set_power_armor_training(true);
        sim.world.add_item(player, suit, 1).unwrap();
        sim.world.equip(player, suit).unwrap();
        assert!(!game.wears_power_armor(player));
        assert_eq!(actor_heat(Some(&sim), Some(&game), player), Heat::Warm);
        // Reverse the mismatch: only the stand-in still reports a worn suit.
        game.world.set_power_armor_training(true);
        game.world.add_item(player, suit, 1).unwrap();
        game.world.equip(player, suit).unwrap();
        assert!(game.wears_power_armor(player));
        assert!(sim.world.unequip(player, suit).unwrap());
        assert_eq!(actor_heat(Some(&sim), Some(&game), player), Heat::Hot);
    }

    #[test]
    fn emitter_heat_follows_production_emission_state_not_asset_names() {
        use crate::particles::{system_emits, ModelEmitter, Particles};
        // Production predicate: on for part of the frame, rate above zero, under limit.
        assert!(system_emits(0.5, 10., 0, 0));
        assert!(system_emits(0.5, 10., 2, 1));
        // Inactive placed emitter: outside its active interval (nothing on this frame).
        assert!(!system_emits(0., 10., 0, 0));
        // Disabled sequence: a sequence that is not playing keys no time on.
        assert!(!system_emits(-1., 10., 0, 0));
        // Zero-rate (or invalid-rate) system.
        assert!(!system_emits(0.5, 0., 0, 0));
        assert!(!system_emits(0.5, f32::NAN, 0, 0));
        // Exhausted emitter limit.
        assert!(!system_emits(0.5, 10., 2, 2));
        assert!(!system_emits(0.5, 10., 2, 3));

        // Vision reads the recorded emission state of each emitter entity.
        let mut world = bevy::ecs::world::World::new();
        let active = world.spawn_empty().id();
        let inactive = world.spawn_empty().id();
        let mut particles = Particles::default();
        particles.emitting.insert(active);
        // Renamed/neutral asset paths do not change the result: the state is the entity's.
        for path in ["a.nif", "Campfire01.nif", "CampfireUnlit.nif", "zzz/qq.nif"] {
            let _ = ModelEmitter::placed(path, 1);
            assert!(emits(Some(&particles), active, true));
            assert!(!emits(Some(&particles), inactive, true));
        }
        // Invisible, or no particle state at all: never warm.
        assert!(!emits(Some(&particles), active, false));
        assert!(!emits(None, active, true));
        let states = [(Vec3::X, true), (Vec3::Y, false)];
        assert_eq!(
            emitter_positions(states.into_iter()).collect::<Vec<_>>(),
            vec![Vec3::X]
        );
    }

    #[test]
    fn nearest_actors_win_before_the_cutoff_and_ties_use_reference_id() {
        use nvf_play::hitvol::{PartSegment, PosedParts};
        let mut parts = ActorParts::default();
        for id in (1..=513).rev() {
            let a = [if id == 513 { 0. } else { 10. }, 0., 0.];
            parts.by_ref.insert(
                id,
                PosedParts {
                    data: fnv_sim::FormId(0),
                    weapon: None,
                    segments: vec![PartSegment {
                        part: 0,
                        limb: fnv_combat::data::Limb::Torso,
                        a,
                        b: a,
                        radius: None,
                        fitted: false,
                    }],
                },
            );
        }
        let ids: Vec<_> = nearest_bodies(&parts, Vec3::ZERO)
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, std::iter::once(513).chain(1..=255).collect::<Vec<_>>());
    }

    #[test]
    fn inactive_sources_do_not_spend_the_fire_or_light_budget() {
        let models = [(Vec3::ZERO, false), (Vec3::ZERO, false)]
            .into_iter()
            .cycle()
            .take(512)
            .chain(std::iter::repeat_n((Vec3::X, true), 257));
        assert_eq!(
            emitter_positions(models).collect::<Vec<_>>(),
            vec![Vec3::X; 256]
        );
        let lights = [
            (Vec3::ZERO, 1., 1., false),
            (Vec3::ZERO, 0., 1., true),
            (Vec3::ZERO, 1., 0., true),
        ]
        .into_iter()
        .cycle()
        .take(768)
        .chain(std::iter::repeat_n((Vec3::Y, 1., 5., true), 257));
        assert_eq!(
            active_lights(lights).collect::<Vec<_>>(),
            vec![(Vec3::Y, 5.); 256]
        );
    }

    #[test]
    fn heat_classes_and_cold_background() {
        assert_eq!(classify(true, false, false, false), Heat::Hot);
        assert_eq!(classify(true, true, true, false), Heat::Cold);
        assert_eq!(classify(true, false, true, false), Heat::Warm);
        assert_eq!(classify(false, false, false, true), Heat::Warm);
        assert_eq!(classify(false, false, false, false), Heat::Cold);
        let mut mask = Mask::new(UVec2::splat(64));
        mask.sphere(Vec3::Z * 100., 10., 32., Heat::Hot);
        mask.sphere(Vec3::Z * 200., 10., 32., Heat::Warm);
        assert_eq!(mask.pixels[0], 0);
        let word = mask.pixels[32 * 64 + 32];
        assert_eq!(word & 1, 0);
        assert_eq!(f32::from_bits(word & 0xffff0000), 90.);
        assert!(f32::from_bits((word & 0xfffe) << 16) >= 110.);
        let mut hi_res = Mask::new(UVec2::splat(1024));
        hi_res.sphere(Vec3::Z * 100., 10., 512., Heat::Hot);
        assert_eq!(hi_res.pixels[512 * 1024 + 512] & 1, 0);
        assert_ne!(hi_res.pixels[512 * 1024 + 512], 0);
    }

    #[test]
    fn owned_mask_is_opt_in_unbound_and_destroyed_with_its_camera() {
        use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
        use fnv_codemod::phase3c::{
            Phase3cAction, Phase3cCommand as Cmd, Phase3cHost, RenderCameraSpec,
        };
        let mut app = App::new();
        let bridge = Phase3cBridge::new();
        app.init_resource::<Time>()
            .init_resource::<Assets<Shader>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<CodemodRenderFxState>()
            .insert_resource(bridge.clone())
            // Run the same two stages as the game. The mask is built when
            // the scheduler grants a render, after camera updates are applied.
            .add_systems(Update, (sync_render_fx, schedule_camera_passes).chain());
        let owner = OwnerScope::new(
            SessionEpoch::FIRST,
            "vision",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let camera = HandleToken::new(1).unwrap();
        let shader = HandleToken::new(2).unwrap();
        let send = |command| {
            bridge.apply_actions(&[Phase3cAction::Command {
                owner: owner.clone(),
                command,
            }])
        };
        send(Cmd::CreateRenderCamera {
            token: camera,
            spec: RenderCameraSpec {
                camera_key: "view".into(),
                pos: [0.; 3],
                rot: [0., 0., 0., 1.],
                fov_deg: 60.,
                width: 128,
                height: 64,
                update_hz: 30.,
            },
        });
        app.update();
        let mut state = app.world_mut().resource_mut::<CodemodRenderFxState>();
        let entity = state.rtt_cameras[&(owner.clone(), camera)].camera_entity;
        state.post_shaders.insert(
            (owner.clone(), shader),
            LivePostShader {
                heat: true,
                target: Some(camera),
                shader_key: "heat".into(),
                priority: 0,
                shader_handle: default(),
                shader_handle_msaa: default(),
                params: [0.; 32],
                enabled: true,
            },
        );
        app.update();
        assert!(app.world().get::<CodemodPostShaders>(entity).is_none());
        send(Cmd::CameraVision {
            camera,
            heat: true,
            exposure_ev: 2.,
        });
        app.world_mut()
            .resource_mut::<CodemodRenderFxState>()
            .rtt_cameras
            .values_mut()
            .next()
            .unwrap()
            .rendered_once = false;
        app.update();
        let mask = app
            .world()
            .get::<CodemodPostShaders>(entity)
            .unwrap()
            .mask
            .as_ref()
            .unwrap();
        assert_eq!(mask.size, UVec2::new(128, 64));
        let weak = std::sync::Arc::downgrade(mask);
        assert_eq!(
            app.world().get::<Exposure>(entity).unwrap().ev100,
            Exposure::default().ev100 - 2.
        );
        send(Cmd::RemovePostShader { token: shader });
        send(Cmd::CameraVision {
            camera,
            heat: false,
            exposure_ev: 0.,
        });
        app.update();
        assert!(weak.upgrade().is_none());
        assert!(app.world().get::<CodemodPostShaders>(entity).is_none());
        assert_eq!(
            app.world().get::<Exposure>(entity).unwrap().ev100,
            Exposure::default().ev100
        );
        send(Cmd::DestroyRenderCamera { token: camera });
        app.update();
        assert!(app.world().get_entity(entity).is_err());
    }

    #[test]
    fn default_vision_is_neutral() {
        assert!(!Vision::default().heat);
        assert_eq!(
            Vision::default().exposure().ev100,
            Exposure::default().ev100
        );
        assert_eq!(
            Vision {
                heat: false,
                stops: 3.
            }
            .exposure()
            .ev100,
            Exposure::default().ev100 - 3.
        );
    }
}
