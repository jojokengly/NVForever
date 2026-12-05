use crate::tonemapping::{TonemappingLuts, TonemappingPipeline, ViewTonemappingPipeline};

use bevy_ecs::prelude::*;
use bevy_render::{
    camera::ExtractedCamera,
    diagnostic::RecordDiagnostics,
    render_asset::RenderAssets,
    render_resource::{
        BindGroup, BindGroupEntries, BindGroupLayout, BufferId, LoadOp, Operations, PipelineCache,
        RenderPassColorAttachment, RenderPassDescriptor, StoreOp, TextureViewId,
    },
    renderer::{RenderContext, ViewQuery},
    texture::{FallbackImage, GpuImage},
    view::{ViewTarget, ViewUniformOffset, ViewUniforms},
};

use super::{get_lut_bindings, Tonemapping};

/// Per-view 4-slot LRU bind group cache for tonemapping so multi-view frames
/// (e.g. primary camera + reflection/scope camera) never evict each other.
#[derive(Default)]
pub struct TonemappingBindGroupCache {
    entries: [Option<(
        (Entity, BufferId, TextureViewId, Tonemapping),
        TextureViewId,
        u64,
        BindGroup,
    )>; 4],
    tick: u64,
    layout: Option<BindGroupLayout>,
}

pub fn tonemapping(
    view: ViewQuery<(
        Entity,
        &ExtractedCamera,
        &ViewUniformOffset,
        &ViewTarget,
        &ViewTonemappingPipeline,
        &Tonemapping,
    )>,
    pipeline_cache: Res<PipelineCache>,
    tonemapping_pipeline: Res<TonemappingPipeline>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    fallback_image: Res<FallbackImage>,
    view_uniforms: Res<ViewUniforms>,
    tonemapping_luts: Res<TonemappingLuts>,
    mut cache: Local<TonemappingBindGroupCache>,
    mut ctx: RenderContext,
) {
    let (view_entity, camera, view_uniform_offset, target, view_tonemapping_pipeline, tonemapping) =
        view.into_inner();

    if !tonemapping.is_enabled() {
        return;
    }

    if !camera.hdr {
        return;
    }

    let Some(pipeline) = pipeline_cache.get_render_pipeline(view_tonemapping_pipeline.0) else {
        return;
    };

    let view_uniforms_buffer = &view_uniforms.uniforms;
    let view_uniforms_id = view_uniforms_buffer.buffer().unwrap().id();

    let post_process = target.post_process_write();
    let source = post_process.source;
    let destination = post_process.destination;

    let key = (view_entity, view_uniforms_id, source.id(), *tonemapping);
    let fallback_lut_id = fallback_image.d3.texture_view.id();
    cache.tick = cache.tick.wrapping_add(1);
    let tick = cache.tick;

    let hit_idx = cache.entries.iter().position(|entry| {
        matches!(
            entry,
            Some((k, lut_id, _, _)) if *k == key && *lut_id != fallback_lut_id
        )
    });

    let bind_group = if let Some(idx) = hit_idx {
        let entry = cache.entries[idx].as_mut().unwrap();
        entry.2 = tick;
        &entry.3
    } else {
        let lut_bindings =
            get_lut_bindings(&gpu_images, &tonemapping_luts, tonemapping, &fallback_image);

        let layout = cache.layout.get_or_insert_with(|| {
            pipeline_cache.get_bind_group_layout(&tonemapping_pipeline.texture_bind_group)
        });
        let bind_group = ctx.render_device().create_bind_group(
            None,
            layout,
            &BindGroupEntries::sequential((
                view_uniforms_buffer,
                source,
                &tonemapping_pipeline.sampler,
                lut_bindings.0,
                lut_bindings.1,
            )),
        );

        let target_idx = cache
            .entries
            .iter()
            .position(|entry| matches!(entry, Some(((e, _, _, _), _, _, _)) if *e == view_entity))
            .or_else(|| cache.entries.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                cache
                    .entries
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, entry)| entry.as_ref().map_or(0, |(_, _, t, _)| *t))
                    .map_or(0, |(idx, _)| idx)
            });

        cache.entries[target_idx] = Some((key, lut_bindings.0.id(), tick, bind_group));
        &cache.entries[target_idx].as_ref().unwrap().3
    };

    let pass_descriptor = RenderPassDescriptor {
        label: Some("tonemapping"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: destination,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(Default::default()), // TODO shouldn't need to be cleared
                store: StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    };

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let time_span = diagnostics.time_span(ctx.command_encoder(), "tonemapping");

    {
        let mut render_pass = ctx.command_encoder().begin_render_pass(&pass_descriptor);

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, bind_group, &[view_uniform_offset.offset]);
        render_pass.draw(0..3, 0..1);
    }

    time_span.end(ctx.command_encoder());
}
