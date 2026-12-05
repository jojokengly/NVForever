//! Per-view demand for the opaque frame copy and diagnostics for visible refraction.

use std::any::TypeId;

use bevy::asset::{AssetEventSystems, AssetId};
use bevy::camera::visibility::{RenderLayers, ViewVisibility, VisibilityClass, VisibilitySystems, VisibleEntities};
use bevy::ecs::system::SystemParam;
use bevy::pbr::ScreenSpaceTransmission;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use nvf_assets::nif_material::{
    needs_add_display_transmission, needs_refract_transmission, TransmissionAnchor, TransmissionAnchorAssets,
};
use nvf_assets::NifMaterial;

use crate::distant_lights::GlowMaterial;
use crate::scope_view::PictureCamera;
use crate::water::WaterMaterial;

/// Seconds between counts.
const EVERY: f32 = 0.1;

#[derive(Resource, Default)]
struct Counts {
    since: f32,
    in_view: usize,
    times: u32,
    most: usize,
}

#[derive(Clone, Copy, Default)]
struct Demand {
    native: bool,
    anchor: bool,
}

impl Demand {
    fn any(self) -> bool {
        self.native || self.anchor
    }
}

#[derive(Resource, Default)]
struct TransmissionReaders {
    materials: HashMap<AssetId<NifMaterial>, Demand>,
    nif_entities: HashSet<Entity>,
}

pub struct RefractionPlugin;

impl Plugin for RefractionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Counts>()
            .init_resource::<TransmissionReaders>()
            .add_systems(
                PostUpdate,
                (track_readers.after(AssetEventSystems), update_views.after(VisibilitySystems::MarkNewlyHiddenEntitiesInvisible)).chain(),
            )
            .add_systems(PostUpdate, count.after(VisibilitySystems::CheckVisibility))
            .add_systems(Last, report);
    }
}

type NifReaders<'w, 's> = Query<'w, 's, (Entity, &'static MeshMaterial3d<NifMaterial>), Without<TransmissionAnchor>>;
type ChangedNifReaders<'w, 's> = Query<'w, 's, (Entity, &'static MeshMaterial3d<NifMaterial>), (Changed<MeshMaterial3d<NifMaterial>>, Without<TransmissionAnchor>)>;

fn track_readers(
    mut events: MessageReader<AssetEvent<NifMaterial>>,
    materials: Res<Assets<NifMaterial>>,
    mut readers: ResMut<TransmissionReaders>,
    meshes: NifReaders,
    changed: ChangedNifReaders,
    mut removed: RemovedComponents<MeshMaterial3d<NifMaterial>>,
    mut initialized: Local<bool>,
) {
    let mut membership_changed = !*initialized;
    let readers = readers.bypass_change_detection();
    let mut update_material = |id, material: Option<&NifMaterial>| {
        let demand = material.map_or(Demand::default(), |material| {
            let refracts = needs_refract_transmission(material);
            let native = refracts && material.base.specular_transmission > 0.0;
            Demand { native, anchor: (refracts && !native) || needs_add_display_transmission(material) }
        });
        if demand.any() {
            membership_changed |= readers.materials.insert(id, demand).is_none();
        } else {
            membership_changed |= readers.materials.remove(&id).is_some();
        }
    };
    if !*initialized {
        for (id, material) in materials.iter() {
            update_material(id, Some(material));
        }
        *initialized = true;
    }
    for event in events.read() {
        let id = match *event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id }
            | AssetEvent::LoadedWithDependencies { id } => id,
            AssetEvent::Unused { .. } => continue,
        };
        update_material(id, materials.get(id));
    }

    for entity in removed.read() {
        readers.nif_entities.remove(&entity);
    }
    if membership_changed {
        readers.nif_entities.clear();
        if !readers.materials.is_empty() {
            readers.nif_entities.extend(meshes.iter().filter_map(|(entity, material)| {
                readers.materials.contains_key(&material.id()).then_some(entity)
            }));
        }
    } else if !readers.materials.is_empty() {
        for (entity, material) in &changed {
            if readers.materials.contains_key(&material.id()) {
                readers.nif_entities.insert(entity);
            } else {
                readers.nif_entities.remove(&entity);
            }
        }
    }
}

type WaterOrGlow = Or<(With<MeshMaterial3d<WaterMaterial>>, With<MeshMaterial3d<GlowMaterial>>)>;

type VisibleWaterOrGlow<'w, 's> = Query<'w, 's, (
    Entity,
    Has<MeshMaterial3d<WaterMaterial>>,
    Has<MeshMaterial3d<GlowMaterial>>,
    &'static ViewVisibility,
), (WaterOrGlow, Without<TransmissionAnchor>)>;

#[derive(SystemParam)]
struct TransmissionConsumers<'w, 's> {
    readers: Res<'w, TransmissionReaders>,
    water_or_glow: VisibleWaterOrGlow<'w, 's>,
    nif_meshes: Query<'w, 's, (&'static MeshMaterial3d<NifMaterial>, &'static ViewVisibility), Without<TransmissionAnchor>>,
}

impl TransmissionConsumers<'_, '_> {
    fn collect_visible(&self, visible: &mut HashMap<Entity, Demand>) {
        visible.clear();
        for (entity, native, anchor, seen) in &self.water_or_glow {
            if seen.get() {
                visible.insert(entity, Demand { native, anchor });
            }
        }
        for &entity in &self.readers.nif_entities {
            let Ok((material, seen)) = self.nif_meshes.get(entity) else { continue };
            if !seen.get() {
                continue;
            }
            let Some(demand) = self.readers.materials.get(&material.id()) else { continue };
            let entry = visible.entry(entity).or_default();
            entry.native |= demand.native;
            entry.anchor |= demand.anchor;
        }
    }
}

// [design] Use the visibility list of every 3D view that can request transmission.
// This covers the live scope lens,
// JohnnyGuitar PreUI, the minimap, the dialogue capture app and menu/preview cameras.
// Their layers and the materials they actually see determine demand.
type TransmissionViews<'w, 's> = Query<'w, 's, (
    Entity,
    &'static Camera,
    Option<&'static RenderLayers>,
    &'static mut VisibleEntities,
    &'static mut ScreenSpaceTransmission,
), (With<Camera3d>, Without<PictureCamera>)>;

type TransmissionAnchors<'w, 's> = Query<'w, 's, (
    Entity,
    &'static mut Visibility,
    &'static mut ViewVisibility,
    &'static mut RenderLayers,
), (With<TransmissionAnchor>, Without<Camera3d>)>;

fn update_views(
    mut commands: Commands,
    mut views: TransmissionViews,
    consumers: TransmissionConsumers,
    assets: Res<TransmissionAnchorAssets>,
    mut anchors: TransmissionAnchors,
    mut visible_readers: Local<HashMap<Entity, Demand>>,
    mut had_demand: Local<bool>,
) {
    consumers.collect_visible(&mut visible_readers);
    // Views start at zero. Revisit them once when the last reader leaves so
    // their steps and the shared anchor are reset before skipping dry frames.
    if visible_readers.is_empty() && !*had_demand {
        return;
    }
    *had_demand = false;
    let existing = anchors.single_mut().ok();
    let mut anchor = existing.as_ref().map(|anchor| anchor.0);
    let mut anchor_layers = RenderLayers::none();
    let mesh_class = TypeId::of::<Mesh3d>();

    for (entity, camera, layers, mut visible, mut transmission) in &mut views {
        let mut demand = Demand::default();
        if camera.is_active {
            // Bevy sorts each visibility list before this system. Probe it with
            // the sparse set of readers instead of inspecting every opaque mesh.
            let meshes = visible.get(mesh_class);
            for (&reader, current) in visible_readers.iter() {
                if meshes.binary_search(&reader).is_ok() {
                    demand.native |= current.native;
                    demand.anchor |= current.anchor;
                    if demand.native && demand.anchor {
                        break;
                    }
                }
            }
        }
        let Demand { native, anchor: needs_copy } = demand;
        *had_demand |= demand.any();
        let steps = usize::from(demand.any());
        if transmission.is_added() || transmission.steps != steps {
            debug!("screen-space transmission: view {entity}, steps={steps}, native={native}, needs_copy={needs_copy}");
        }
        if transmission.steps != steps {
            transmission.steps = steps;
        }
        if needs_copy {
            anchor_layers = anchor_layers.union(layers.unwrap_or_default());
            let anchor = *anchor.get_or_insert_with(|| {
                let entity = assets.spawn(&mut commands);
                // [design] Bevy's stock visibility uses layer intersection. Insert
                // the anchor after that check so only requesting views receive it,
                // even when a view without readers shares some of the same layers.
                commands.entity(entity).remove::<VisibilityClass>()
                    .insert((Visibility::Visible, ViewVisibility::VISIBLE));
                entity
            });
            let meshes = visible.get_mut(mesh_class);
            if let Err(index) = meshes.binary_search(&anchor) {
                meshes.insert(index, anchor);
            }
        }
    }

    if let Some((_, mut visibility, mut view_visibility, mut layers)) = existing {
        let show_anchor = anchor_layers != RenderLayers::none();
        visibility.set_if_neq(if show_anchor { Visibility::Visible } else { Visibility::Hidden });
        view_visibility.set_if_neq(if show_anchor { ViewVisibility::VISIBLE } else { ViewVisibility::HIDDEN });
        layers.set_if_neq(anchor_layers);
    } else if let Some(anchor) = anchor {
        commands.entity(anchor).insert(anchor_layers);
    }
}

fn count(time: Res<Time>, mut c: ResMut<Counts>, materials: Res<Assets<NifMaterial>>, meshes: Query<(&MeshMaterial3d<NifMaterial>, &ViewVisibility), Without<nvf_assets::nif_material::TransmissionAnchor>>) {
    c.since += time.delta_secs();
    if c.since < EVERY {
        return;
    }
    c.since = 0.0;
    let (mut n, mut moving) = (0, 0);
    for (m, seen) in &meshes {
        if !seen.get() {
            continue;
        }
        let Some(m) = materials.get(&m.0) else { continue };
        if m.extension.refract {
            n += 1;
            if m.extension.fire_period != 0.0 {
                moving += 1;
            }
        }
    }
    if n > 0 && c.in_view == 0 {
        c.times += 1;
        info!("refraction: drawn: {n} refracting meshes in view ({moving} with a moving bend)");
    }
    c.in_view = n;
    c.most = c.most.max(n);
}

fn report(mut exit: MessageReader<AppExit>, c: Res<Counts>) {
    if exit.read().next().is_none() {
        return;
    }
    info!("refraction summary: {} times in view, at most {} meshes", c.times, c.most);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetPlugin};
    use bevy::camera::visibility::{NoFrustumCulling, VisibilityPlugin};
    use bevy::ecs::system::RunSystemOnce;
    use bevy::mesh::MeshPlugin;
    use bevy::transform::TransformPlugin;

    use crate::camera_overlay::{CameraOverlayPreUiCamera, OVERLAY_PRE_UI_LAYER};
    use crate::extra_camera::ExtraCameraTag;
    use crate::fly::FlyCam;
    use crate::reflection::{ReflectionCamera, WATER_LAYER};
    use crate::scope_view::LensCamera;

    fn test_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin, MeshPlugin, VisibilityPlugin))
            .init_asset::<NifMaterial>()
            .init_resource::<TransmissionAnchorAssets>()
            .register_required_components_with::<Camera3d, ScreenSpaceTransmission>(|| ScreenSpaceTransmission { steps: 0, ..default() })
            .add_plugins(RefractionPlugin);
        app
    }

    fn world_view(app: &mut App) -> Entity {
        app.world_mut().spawn((Camera3d::default(), FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 })).id()
    }

    fn mesh(app: &mut App, material: impl Component) -> Entity {
        app.world_mut().spawn((Mesh3d::default(), Transform::IDENTITY, NoFrustumCulling, material)).id()
    }

    fn nif_mesh(app: &mut App, material: NifMaterial) -> (Entity, Handle<NifMaterial>) {
        let handle = app.world_mut().resource_mut::<Assets<NifMaterial>>().add(material);
        (mesh(app, MeshMaterial3d(handle.clone())), handle)
    }

    fn additive() -> NifMaterial {
        NifMaterial { base: StandardMaterial { alpha_mode: AlphaMode::Add, ..default() }, ..default() }
    }

    fn steps(app: &App, camera: Entity) -> usize {
        app.world().get::<ScreenSpaceTransmission>(camera).unwrap().steps
    }

    fn anchor(app: &mut App) -> Option<(Entity, Visibility)> {
        app.world_mut().query_filtered::<(Entity, &Visibility), With<TransmissionAnchor>>()
            .single(app.world()).ok().map(|(entity, visibility)| (entity, *visibility))
    }

    fn sees(app: &App, camera: Entity, mesh: Entity) -> bool {
        app.world().get::<VisibleEntities>(camera).unwrap().get(TypeId::of::<Mesh3d>()).contains(&mesh)
    }

    #[test]
    fn dry_view_stays_at_zero_without_spawning_an_anchor() {
        let mut app = test_app();
        let camera = world_view(&mut app);
        let (mesh, _) = nif_mesh(&mut app, NifMaterial::default());
        app.update();
        assert!(sees(&app, camera, mesh));
        assert_eq!(steps(&app, camera), 0);
        assert_eq!(anchor(&mut app), None);
    }

    #[test]
    fn native_water_and_refraction_each_request_a_copy_without_an_anchor() {
        let mut app = test_app();
        let camera = world_view(&mut app);
        let water = mesh(&mut app, MeshMaterial3d::<WaterMaterial>::default());
        app.update();
        assert_eq!(steps(&app, camera), 1);
        assert_eq!(anchor(&mut app), None);

        app.world_mut().despawn(water);
        let mut refracting = NifMaterial::default();
        nvf_assets::nif_spawn::refraction_material(&mut refracting, 0.1, 0.0);
        let (refracting, _) = nif_mesh(&mut app, refracting);
        app.update();
        assert!(sees(&app, camera, refracting));
        assert_eq!(steps(&app, camera), 1);
        assert_eq!(anchor(&mut app), None);

        app.world_mut().despawn(refracting);
        app.update();
        assert_eq!(steps(&app, camera), 0);
    }

    #[test]
    fn scope_lens_requests_a_copy_for_each_kind_of_reader() {
        let mut app = test_app();
        let lens = app.world_mut().spawn((Camera3d::default(), LensCamera, RenderLayers::from_layers(&[0, WATER_LAYER]))).id();
        let mut refracting = NifMaterial::default();
        nvf_assets::nif_spawn::refraction_material(&mut refracting, 0.1, 0.0);

        let readers = [
            (mesh(&mut app, MeshMaterial3d::<WaterMaterial>::default()), WATER_LAYER, false),
            (nif_mesh(&mut app, refracting).0, 0, false),
            (mesh(&mut app, MeshMaterial3d::<GlowMaterial>::default()), 0, true),
            (nif_mesh(&mut app, additive()).0, 0, true),
        ];
        for (reader, layer, _) in readers {
            app.world_mut().entity_mut(reader).insert((RenderLayers::layer(layer), Visibility::Hidden));
        }
        for (reader, _, needs_anchor) in readers {
            app.world_mut().entity_mut(reader).insert(Visibility::Visible);
            app.update();
            assert!(sees(&app, lens, reader));
            assert_eq!(steps(&app, lens), 1);
            if needs_anchor {
                let (entity, Visibility::Visible) = anchor(&mut app).unwrap() else { panic!("anchor was hidden") };
                assert!(sees(&app, lens, entity));
            }
            app.world_mut().despawn(reader);
            app.update();
            assert_eq!(steps(&app, lens), 0);
            if let Some((entity, visibility)) = anchor(&mut app) {
                assert_eq!(visibility, Visibility::Hidden);
                assert!(!sees(&app, lens, entity));
            }
        }
    }

    #[test]
    fn preui_and_world_anchor_layers_follow_demand() {
        let mut app = test_app();
        let world = world_view(&mut app);
        let preui_layers = RenderLayers::layer(OVERLAY_PRE_UI_LAYER);
        let preui = app.world_mut().spawn((Camera3d::default(), CameraOverlayPreUiCamera, preui_layers.clone())).id();
        let (overlay, _) = nif_mesh(&mut app, additive());
        app.world_mut().entity_mut(overlay).insert(preui_layers.clone());
        app.update();

        let (entity, visibility) = anchor(&mut app).unwrap();
        assert_eq!(visibility, Visibility::Visible);
        assert_eq!(app.world().get::<RenderLayers>(entity), Some(&preui_layers));
        assert!(sees(&app, preui, entity));
        assert_eq!(steps(&app, preui), 1);
        assert!(!sees(&app, world, entity));
        assert_eq!(steps(&app, world), 0);

        let (world_reader, _) = nif_mesh(&mut app, additive());
        app.update();
        assert_eq!(app.world().get::<RenderLayers>(entity), Some(&preui_layers.with(0)));
        assert!(sees(&app, preui, entity));
        assert!(sees(&app, world, entity));

        app.world_mut().despawn(overlay);
        app.update();
        assert_eq!(app.world().get::<RenderLayers>(entity), Some(&RenderLayers::layer(0)));
        assert_eq!(steps(&app, preui), 0);
        assert!(!sees(&app, preui, entity));

        app.world_mut().despawn(world_reader);
        app.update();
        assert_eq!(steps(&app, world), 0);
        assert_eq!(anchor(&mut app), Some((entity, Visibility::Hidden)));
        assert_eq!(app.world().get::<RenderLayers>(entity), Some(&RenderLayers::none()));
        assert!(!sees(&app, world, entity));
    }

    #[test]
    fn additive_demand_creates_and_hides_the_same_anchor_as_assets_change() {
        let mut app = test_app();
        let camera = world_view(&mut app);
        let (_, handle) = nif_mesh(&mut app, additive());
        app.update();
        let (anchor_entity, visibility) = anchor(&mut app).unwrap();
        assert_eq!(steps(&app, camera), 1);
        assert_eq!(visibility, Visibility::Visible);
        assert!(sees(&app, camera, anchor_entity));

        app.world_mut().resource_mut::<Assets<NifMaterial>>()
            .get_mut(&handle).unwrap().extension.add_linear = true;
        app.update();
        assert_eq!(steps(&app, camera), 0);
        assert_eq!(anchor(&mut app), Some((anchor_entity, Visibility::Hidden)));
        assert!(!sees(&app, camera, anchor_entity));

        app.world_mut().resource_mut::<Assets<NifMaterial>>()
            .get_mut(&handle).unwrap().extension.refract = true;
        app.update();
        assert_eq!(steps(&app, camera), 1);
        assert_eq!(anchor(&mut app), Some((anchor_entity, Visibility::Visible)));

        app.world_mut().resource_mut::<Assets<NifMaterial>>().remove(handle.id());
        app.update();
        assert_eq!(steps(&app, camera), 0);
        assert_eq!(anchor(&mut app), Some((anchor_entity, Visibility::Hidden)));
    }

    #[test]
    fn visible_water_keeps_the_anchor_for_additive_readers() {
        let mut app = test_app();
        let camera = world_view(&mut app);
        let water = mesh(&mut app, MeshMaterial3d::<WaterMaterial>::default());
        let (additive, _handle) = nif_mesh(&mut app, additive());
        app.update();

        assert!(sees(&app, camera, water));
        assert!(sees(&app, camera, additive));
        assert_eq!(steps(&app, camera), 1);
        let (anchor_entity, visibility) = anchor(&mut app).unwrap();
        assert_eq!(visibility, Visibility::Visible);
        assert!(sees(&app, camera, anchor_entity));
    }

    #[test]
    fn glow_copy_is_queued_only_for_the_view_that_needs_an_anchor() {
        let mut app = test_app();
        let camera = world_view(&mut app);
        let extra = app.world_mut().spawn((Camera3d::default(), ExtraCameraTag, RenderLayers::from_layers(&[0, 1]))).id();
        let glow = mesh(&mut app, MeshMaterial3d::<GlowMaterial>::default());
        app.world_mut().entity_mut(glow).insert(RenderLayers::layer(1));
        mesh(&mut app, MeshMaterial3d::<WaterMaterial>::default());
        app.update();
        let (anchor_entity, visibility) = anchor(&mut app).unwrap();
        assert_eq!(visibility, Visibility::Visible);
        assert_eq!(steps(&app, camera), 1);
        assert_eq!(steps(&app, extra), 1);
        assert!(!sees(&app, camera, anchor_entity));
        assert!(sees(&app, extra, anchor_entity));

        app.world_mut().entity_mut(glow).insert(Visibility::Hidden);
        app.update();
        assert_eq!(steps(&app, camera), 1);
        assert_eq!(steps(&app, extra), 1);
        assert_eq!(anchor(&mut app), Some((anchor_entity, Visibility::Hidden)));
    }

    #[test]
    fn reflection_view_requests_a_copy_only_when_it_sees_a_reader() {
        let mut app = test_app();
        let camera = world_view(&mut app);
        let mirror = app.world_mut().spawn((Camera3d::default(), ReflectionCamera)).id();
        let other = app.world_mut().spawn(Camera3d::default()).id();
        let (additive, _handle) = nif_mesh(&mut app, additive());
        app.world_mut().entity_mut(additive).insert(RenderLayers::layer(1));
        app.update();
        assert_eq!(steps(&app, camera), 0);
        assert_eq!(steps(&app, mirror), 0);
        assert_eq!(anchor(&mut app), None);

        app.world_mut().entity_mut(additive).remove::<RenderLayers>();
        app.world_mut().get_mut::<Camera>(camera).unwrap().is_active = false;
        app.update();
        assert!(sees(&app, mirror, additive));
        assert!(sees(&app, other, additive));
        assert_eq!(steps(&app, camera), 0);
        assert_eq!(steps(&app, other), 1);
        assert_eq!(steps(&app, mirror), 1);
        let (anchor_entity, visibility) = anchor(&mut app).unwrap();
        assert_eq!(visibility, Visibility::Visible);
        assert!(sees(&app, mirror, anchor_entity));
        assert!(sees(&app, other, anchor_entity));
    }

    #[test]
    fn one_shot_scope_picture_stays_at_zero_with_visible_readers() {
        let mut app = test_app();
        let layer = RenderLayers::layer(1);
        let picture = app.world_mut().run_system_once({
            let layer = layer.clone();
            move |mut commands: Commands| {
                crate::scope_view::spawn_scope_camera(&mut commands, "scope picture", 0,
                    Color::NONE, Handle::<Image>::default(), bevy::math::Affine3A::IDENTITY, layer.clone())
            }
        }).unwrap();
        let control = app.world_mut().spawn((Camera3d::default(), layer.clone())).id();
        let mut material = NifMaterial::default();
        nvf_assets::nif_spawn::refraction_material(&mut material, 0.1, 0.0);
        let (refracting, _) = nif_mesh(&mut app, material);
        let glow = mesh(&mut app, MeshMaterial3d::<GlowMaterial>::default());
        for entity in [refracting, glow] {
            app.world_mut().entity_mut(entity).insert(layer.clone());
        }
        app.update();

        assert!(sees(&app, picture, refracting));
        assert!(sees(&app, picture, glow));
        assert_eq!(steps(&app, picture), 0);
        assert_eq!(steps(&app, control), 1);
        let (anchor, _) = anchor(&mut app).unwrap();
        assert!(!sees(&app, picture, anchor));
        assert!(sees(&app, control, anchor));
    }

    #[test]
    fn dry_views_skip_writes_and_material_swaps_reopen_and_clear_transmission() {
        let mut app = test_app();
        let camera = world_view(&mut app);
        let (mesh, opaque) = nif_mesh(&mut app, NifMaterial::default());
        let mut material = NifMaterial::default();
        nvf_assets::nif_spawn::refraction_material(&mut material, 0.1, 0.0);
        let refracting = app.world_mut().resource_mut::<Assets<NifMaterial>>().add(material);
        app.update();
        assert!(sees(&app, camera, mesh));
        assert_eq!(steps(&app, camera), 0);
        assert!(app.world().resource::<TransmissionReaders>().nif_entities.is_empty());

        app.world_mut().entity_mut(mesh).insert(MeshMaterial3d(refracting));
        app.update();
        assert_eq!(steps(&app, camera), 1);
        let tick = |app: &App| app.world().entity(camera)
            .get_ref::<ScreenSpaceTransmission>().unwrap().last_changed();
        let active_tick = tick(&app);
        app.update();
        assert_eq!(tick(&app), active_tick);

        app.world_mut().entity_mut(mesh).insert(MeshMaterial3d(opaque));
        app.update();
        assert_eq!(steps(&app, camera), 0);
        assert!(app.world().resource::<TransmissionReaders>().nif_entities.is_empty());
        let dry_tick = tick(&app);
        app.update();
        assert_eq!(tick(&app), dry_tick);
        assert_eq!(anchor(&mut app), None);
    }

}
