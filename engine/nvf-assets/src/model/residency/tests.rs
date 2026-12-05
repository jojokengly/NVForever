use super::*;
use crate::release::{AssetReleasePlugin, KeepLimits, ResidencyLimits};
use crate::texture::bc5_tests::OwnedData;
use bevy::asset::{AssetApp, AssetPlugin};
use bevy::ecs::system::SystemState;
use std::time::{Duration, Instant};

const PATH: &str = "meshes/revisit.nif";

#[test]
fn critical_gpu_cell_revisit_reuses_cpu_geometry_and_reloads_evicted_images() {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        AssetReleasePlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<Mesh>()
    .init_asset::<NifMaterial>()
    .init_asset::<SkinnedMeshInverseBindposes>()
    .init_resource::<Time<Real>>()
    .init_resource::<ModelCache>()
    .init_resource::<TextureCache>()
    .insert_resource(KeepLimits { secs: 30.0, max: 128 })
    .insert_resource(ResidencyLimits {
        cold_image_bytes: 0,
        cpu_models: Some(KeepLimits::default()),
        ..default()
    });

    let files = OwnedData::new();
    assert!(!files.data.vfs.exists(&fnv_vfs::normalize(PATH)));
    app.insert_resource(files.data.clone());
    let world = app.world_mut();
    let mut state = SystemState::<ModelCtx>::new(world);
    let (cpu, old_mesh, old_material, old_image, pixels, entity) = {
        let mut model = state.get_mut(world).expect("model stores exist");
        let data = &*model.data;
        let image = model
            .textures
            .get("old.dds", true, data, &mut model.images, None)
            .unwrap();
        let pixels = model.images.get(&image).unwrap().data.clone();
        let mut mesh = Mesh::from(Cuboid::default());
        mesh.asset_usage = RenderAssetUsages::RENDER_WORLD;
        let cpu = Arc::new(mesh.clone());
        let mesh = model.meshes.add(mesh);
        let material = model.materials.add(NifMaterial {
            base: StandardMaterial {
                base_color_texture: Some(image.clone()),
                depth_bias: -7.0,
                ..default()
            },
            ..default()
        });
        let shape = PreparedShape {
            mesh: mesh.clone(),
            material: material.clone(),
            transform: Affine3A::IDENTITY,
            name: None,
            ancestors: Vec::new(),
            node: None,
            own: Affine3A::IDENTITY,
            cpu: Some(cpu.clone()),
            segments: Vec::new(),
            external_emittance: false,
            look: crate::material_anim::Look::stored([0.0; 3], 1.0, 1.0),
            missing_diffuse: None,
            block: 0,
        };
        let key = model_key(&fnv_vfs::normalize(PATH), true, false, &[]);
        model.cache.map.insert(
            key,
            Some(Arc::new(PreparedModel {
                shapes: vec![shape],
                ..default()
            })),
        );
        let ids = (mesh.id(), material.id(), image.id());
        let entity = world.spawn((Mesh3d(mesh), MeshMaterial3d(material))).id();
        (cpu, ids.0, ids.1, ids.2, pixels, entity)
    };

    sweep(&mut app);
    assert!(app
        .world()
        .resource::<Assets<Mesh>>()
        .get(old_mesh)
        .is_some());
    app.world_mut().despawn(entity);
    app.world_mut()
        .resource_mut::<ResidencyLimits>()
        .space_epoch = 1;
    for _ in 0..14 {
        sweep(&mut app);
    }
    assert!(app.world().resource::<Assets<Mesh>>().get(old_mesh).is_some());
    for _ in 0..5 {
        sweep(&mut app);
    }
    let world = app.world();
    assert!(world.resource::<Assets<Mesh>>().get(old_mesh).is_none());
    assert!(world
        .resource::<Assets<NifMaterial>>()
        .get(old_material)
        .is_none());
    assert!(world.resource::<Assets<Image>>().get(old_image).is_none());
    assert_eq!(world.resource::<ModelCache>().cpu_models.len(), 1);

    let world = app.world_mut();
    world.resource_mut::<ResidencyLimits>().space_epoch = 2;
    assert!(state
        .get_mut(world)
        .expect("model stores exist")
        .model_with_cpu_ready(PATH)
        .is_none());
    sweep(&mut app);
    let started = Instant::now();
    let restored = loop {
        let mut models = state.get_mut(app.world_mut()).expect("model stores exist");
        models.take_fetched(40.0, None);
        if let Some(result) = models.model_with_cpu_ready(PATH) {
            break result.expect("revisit must reuse the template without reading the absent NIF");
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "revisit did not publish the prepared model"
        );
        std::thread::sleep(Duration::from_millis(1));
    };
    let shape = &restored.shapes[0];
    assert!(Arc::ptr_eq(&cpu, shape.cpu.as_ref().unwrap()));
    assert_ne!(shape.mesh.id(), old_mesh);
    assert_ne!(shape.material.id(), old_material);
    let material = app
        .world()
        .resource::<Assets<NifMaterial>>()
        .get(&shape.material)
        .unwrap();
    assert_eq!(material.base.depth_bias, -7.0);
    let image = material.base.base_color_texture.as_ref().unwrap();
    assert_ne!(image.id(), old_image);
    assert_eq!(
        app.world()
            .resource::<Assets<Image>>()
            .get(image)
            .unwrap()
            .data,
        pixels
    );
    assert!(app.world().resource::<ModelCache>().failures.is_empty());
    assert!(app.world().resource::<ModelCache>().cpu_models.is_empty());

    // Critical RAM pressure clears CPU templates without cutting the GPU grace.
    drop(restored);
    app.world_mut().resource_mut::<ResidencyLimits>().cpu_models =
        Some(KeepLimits { secs: 0.0, max: 0 });
    sweep(&mut app);
    assert!(!app.world().resource::<ModelCache>().is_empty());
    for _ in 0..18 {
        sweep(&mut app);
    }
    let cache = app.world().resource::<ModelCache>();
    assert!(cache.is_empty());
    assert!(cache.cpu_models.is_empty());
}

fn sweep(app: &mut App) {
    app.world_mut()
        .resource_mut::<Time<Real>>()
        .advance_by(Duration::from_secs(2));
    app.update();
}
