use super::*;
use crate::texture::bc5_tests::OwnedData;
use bevy::asset::{AssetApp, AssetPlugin};
use std::time::Duration;

#[test]
fn byte_pressure_uses_age_then_size_and_excludes_live_entries() {
    let keep = KeepLimits {
        secs: 300.0,
        max: 32,
    };
    let mut idle = Unused::default();
    let entries = [
        ("active scope", true, 64),
        ("old", false, 4),
        ("same-age small", false, 2),
        ("same-age large", false, 8),
    ];
    let since = |key: &&str| Some(if *key == "old" { 0.0 } else { 1.0 });
    assert_eq!(
        idle.sweep_bytes(2.0, entries, keep, (10, 0.0), since),
        (vec!["old"], 4)
    );
    let higher = entries.into_iter().filter(|(key, _, _)| *key != "old");
    assert_eq!(
        idle.sweep_bytes(3.0, higher, keep, (2, 0.0), since),
        (vec!["same-age large"], 8)
    );
    let critical = entries
        .into_iter()
        .filter(|(key, _, _)| matches!(*key, "active scope" | "same-age small"));
    assert_eq!(
        idle.sweep_bytes(4.0, critical, keep, (0, 0.0), since),
        (vec!["same-age small"], 2)
    );
}

#[test]
fn cold_images_observe_grace_even_with_an_old_hint_and_a_zero_byte_ceiling() {
    let mut idle = Unused::default();
    let keep = KeepLimits { secs: 30.0, max: 128 };
    let entries = [("recent", false, 8), ("live", true, 64)];
    assert!(idle.sweep_bytes(30.0, entries, keep, (0, 15.0), |_| Some(0.0)).0.is_empty());
    assert!(idle.sweep_bytes(44.0, entries, keep, (0, 15.0), |_| None).0.is_empty());
    assert_eq!(idle.sweep_bytes(45.0, entries, keep, (0, 15.0), |_| None), (vec!["recent"], 8));
}

fn get_image(app: &mut App, name: &str, srgb: bool, data: &crate::GameData) -> Handle<Image> {
    app.world_mut()
        .resource_scope(|world, mut cache: Mut<TextureCache>| {
            cache
                .get(
                    name,
                    srgb,
                    data,
                    &mut world.resource_mut::<Assets<Image>>(),
                    None,
                )
                .unwrap()
        })
}

fn update_after(app: &mut App, secs: u64) {
    app.world_mut()
        .resource_mut::<Time<Real>>()
        .advance_by(Duration::from_secs(secs));
    app.update();
}

#[test]
fn cell_transition_releases_cold_geometry_and_images_then_demand_reloads() {
    use crate::NifMaterial;

    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        AssetReleasePlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<Mesh>()
    .init_asset::<NifMaterial>()
    .init_resource::<Time<Real>>()
    .init_resource::<ModelCache>()
    .init_resource::<TextureCache>()
    .insert_resource(KeepLimits {
        secs: 30.0,
        max: 128,
    })
    .init_resource::<ResidencyLimits>();
    let files = OwnedData::new();
    let cold_image = get_image(&mut app, "old.dds", true, &files.data);
    let cold_id = cold_image.id();
    let expected_pixels = app
        .world()
        .resource::<Assets<Image>>()
        .get(cold_id)
        .unwrap()
        .data
        .clone();
    let active_image = get_image(&mut app, "unsigned.dds", false, &files.data);

    for (id, image) in [
        (1, Some(cold_image)),
        (2, None),
        (3, Some(active_image.clone())),
    ] {
        let world = app.world_mut();
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::default()));
        let material = world
            .resource_mut::<Assets<NifMaterial>>()
            .add(NifMaterial {
                base: StandardMaterial {
                    base_color_texture: image,
                    ..default()
                },
                ..default()
            });
        if id == 3 {
            world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone())));
        }
        world
            .resource_mut::<ModelCache>()
            .set_billboard(id, Some((mesh, material)));
        // Give the departing model enough time to rank as the oldest cold entry.
        if id == 1 {
            update_after(&mut app, 2);
        }
    }
    update_after(&mut app, 2);
    let active = app
        .world()
        .resource::<ModelCache>()
        .billboard(3)
        .unwrap()
        .unwrap();
    app.world_mut()
        .resource_mut::<ResidencyLimits>()
        .space_epoch = 1;
    update_after(&mut app, 0);
    assert!(app.world().resource::<ModelCache>().billboard(2).is_some());
    assert!(app.world().resource::<ModelCache>().billboard(1).is_some());
    update_after(&mut app, 26);
    assert!(app.world().resource::<ModelCache>().billboard(1).is_some());
    update_after(&mut app, 2);
    assert!(app.world().resource::<ModelCache>().billboard(1).is_none());
    assert_eq!(
        app.world().resource::<ModelCache>().billboard(3),
        Some(Some(active.clone()))
    );

    // Bevy processes drop events for material -> image across frames.
    for _ in 0..3 {
        update_after(&mut app, 2);
    }
    // Simulated critical pressure leaves the active geometry and its image valid.
    *app.world_mut().resource_mut::<KeepLimits>() = KeepLimits { secs: 0.0, max: 0 };
    app.world_mut()
        .resource_mut::<ResidencyLimits>()
        .cold_image_bytes = 0;
    update_after(&mut app, 2);
    update_after(&mut app, 2);
    let world = app.world();
    assert!(world.resource::<Assets<Mesh>>().get(&active.0).is_some());
    assert!(world
        .resource::<Assets<NifMaterial>>()
        .get(&active.1)
        .is_some());
    assert!(world
        .resource::<Assets<Image>>()
        .get(&active_image)
        .is_some());
    assert!(world.resource::<Assets<Image>>().get(cold_id).is_none());

    let reloaded = get_image(&mut app, "old.dds", true, &files.data);
    assert_ne!(reloaded.id(), cold_id);
    assert_eq!(
        app.world()
            .resource::<Assets<Image>>()
            .get(&reloaded)
            .unwrap()
            .data,
        expected_pixels
    );
}

#[test]
fn oversized_read_ahead_declines_without_poisoning_a_demand_load() {
    let files = OwnedData::new();
    let mut cache = TextureCache::default();
    let mut images = Assets::default();
    let mut idle = Unused::default();
    let hints = ImageHints::default();
    let path = r"textures\old.dds";
    let bytes = files.data.read(path).unwrap();
    cache.set_residency(
        ResidencyLimits {
            read_ahead_bytes: 1,
            ..default()
        },
        false,
    );
    assert!(!cache.offer(path.into(), bytes.clone(), 0.0));
    assert!(!cache.has_or_ahead(path));
    assert!(cache
        .get(path, true, &files.data, &mut images, None)
        .is_some());

    let mut cache = TextureCache::default();
    assert!(cache.offer(path.into(), bytes, 0.0));
    cache.set_residency(
        ResidencyLimits {
            read_ahead_bytes: 0,
            ..default()
        },
        true,
    );
    cache.release_with_images(&mut idle, &hints, Some(&images), 1.0, KeepLimits::default());
    assert!(!cache.has_or_ahead(path));
    assert!(!cache.offer(path.into(), files.data.read(path).unwrap(), 1.0));
}
