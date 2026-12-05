use bevy_core_pipeline::core_3d::{AlphaMask3d, Opaque3d, Transparent3d};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    query::{Has, Or, With},
    system::{Commands, Query, Res, ResMut},
};
use bevy_image::ToExtents;
use bevy_platform::collections::HashMap;
use bevy_render::{
    camera::ExtractedCamera,
    render_phase::{ViewBinnedRenderPhases, ViewSortedRenderPhases},
    render_resource::{
        FilterMode, Sampler, SamplerDescriptor, Texture, TextureDescriptor, TextureDimension,
        TextureUsages, TextureView,
    },
    renderer::RenderDevice,
    texture::TextureCache,
    view::ExtractedView,
};

use crate::{ScreenSpaceTransmission, Transmissive3d};

#[derive(Component)]
pub struct ViewTransmissionTexture {
    pub texture: Texture,
    pub view: TextureView,
    pub sampler: Sampler,
}

pub fn prepare_core_3d_transmission_textures(
    mut commands: Commands,
    mut texture_cache: ResMut<TextureCache>,
    render_device: Res<RenderDevice>,
    opaque_3d_phases: Res<ViewBinnedRenderPhases<Opaque3d>>,
    alpha_mask_3d_phases: Res<ViewBinnedRenderPhases<AlphaMask3d>>,
    transmissive_3d_phases: Res<ViewSortedRenderPhases<Transmissive3d>>,
    transparent_3d_phases: Res<ViewSortedRenderPhases<Transparent3d>>,
    views_3d: Query<
        (
            Entity,
            Option<(&ExtractedCamera, &ScreenSpaceTransmission, &ExtractedView)>,
            Has<ViewTransmissionTexture>,
        ),
        Or<(With<ScreenSpaceTransmission>, With<ViewTransmissionTexture>)>,
    >,
) {
    let mut textures = <HashMap<_, _>>::default();
    for (entity, settings, has_texture) in &views_3d {
        let active = settings.and_then(|(camera, transmission, view)| {
            let id = &view.retained_view_entity;
            // Sorted before PrepareResources: items reading the copy follow those contributing to it.
            let has_reader = transmissive_3d_phases
                .get(id)
                .and_then(|phase| phase.items.last())
                .is_some_and(|(_, item)| !item.before_copy);
            if transmission.steps == 0
                || !has_reader
                || !opaque_3d_phases.contains_key(id)
                || !alpha_mask_3d_phases.contains_key(id)
                || !transparent_3d_phases.contains_key(id)
            {
                return None;
            }
            Some((camera, view, camera.physical_target_size?))
        });
        let Some((camera, view, physical_target_size)) = active else {
            // NVForever demand-driven transmission: release the old binding when the
            // view stops needing the copy, so the cache can reclaim the texture.
            if has_texture {
                commands.entity(entity).remove::<ViewTransmissionTexture>();
            }
            continue;
        };

        let cached_texture = textures
            .entry(camera.target.clone())
            .or_insert_with(|| {
                // NVForever one resolve: RENDER_ATTACHMENT, so the multisampled main
                // texture can be resolved straight into it (node.rs).
                let usage = TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_DST
                    | TextureUsages::RENDER_ATTACHMENT;

                let descriptor = TextureDescriptor {
                    label: Some("view_transmission_texture"),
                    // The size of the transmission texture
                    size: physical_target_size.to_extents(),
                    mip_level_count: 1,
                    sample_count: 1, // No need for MSAA, as we'll only copy the main texture here
                    dimension: TextureDimension::D2,
                    format: view.target_format,
                    usage,
                    view_formats: &[],
                };

                texture_cache.get(&render_device, descriptor)
            })
            .clone();

        let sampler = render_device.create_sampler(&SamplerDescriptor {
            label: Some("view_transmission_sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });

        commands.entity(entity).insert(ViewTransmissionTexture {
            texture: cached_texture.texture,
            view: cached_texture.default_view,
            sampler,
        });
    }
}
