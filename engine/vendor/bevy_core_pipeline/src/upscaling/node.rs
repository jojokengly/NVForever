use crate::{blit::BlitPipeline, upscaling::ViewUpscalingPipeline};
use bevy_camera::{CameraOutputMode, ClearColor, ClearColorConfig};
use bevy_ecs::prelude::*;
use bevy_render::{
    camera::ExtractedCamera,
    diagnostic::RecordDiagnostics,
    render_resource::{
        BindGroup, BlendState, LoadOp, PipelineCache, RenderPassDescriptor, TextureViewId,
    },
    renderer::{RenderContext, ViewQuery},
    view::ViewTarget,
};

#[derive(Default)]
pub struct UpscalingBindGroupCache {
    entries: [Option<((Entity, TextureViewId), u64, BindGroup)>; 4],
    tick: u64,
}

fn replaces_output(has_viewport: bool, blend: Option<BlendState>) -> bool {
    !has_viewport && blend.is_none()
}

pub fn upscaling(
    view: ViewQuery<(
        Entity,
        &ViewTarget,
        &ViewUpscalingPipeline,
        Option<&ExtractedCamera>,
    )>,
    pipeline_cache: Res<PipelineCache>,
    blit_pipeline: Res<BlitPipeline>,
    clear_color_global: Res<ClearColor>,
    mut cache: Local<UpscalingBindGroupCache>,
    mut ctx: RenderContext,
) {
    let (view_entity, target, upscaling_target, camera) = view.into_inner();

    let clear_color = if let Some(camera) = camera {
        match camera.output_mode {
            CameraOutputMode::Write { clear_color, .. } => clear_color,
            CameraOutputMode::Skip => return,
        }
    } else {
        ClearColorConfig::Default
    };
    let clear_color = match clear_color {
        ClearColorConfig::Default => Some(clear_color_global.0),
        ClearColorConfig::Custom(color) => Some(color),
        ClearColorConfig::None => None,
    };
    let converted_clear_color = clear_color.map(Into::into);

    // texture to be upscaled to the output texture
    let main_texture_view = target.main_texture_view();

    let key = (view_entity, main_texture_view.id());
    cache.tick = cache.tick.wrapping_add(1);
    let tick = cache.tick;

    let hit_idx = cache
        .entries
        .iter()
        .position(|entry| matches!(entry, Some((k, _, _)) if *k == key));

    let bind_group = if let Some(idx) = hit_idx {
        let entry = cache.entries[idx].as_mut().unwrap();
        entry.1 = tick;
        &entry.2
    } else {
        let bind_group = blit_pipeline.create_bind_group(
            ctx.render_device(),
            main_texture_view,
            &pipeline_cache,
        );
        let target_idx = cache
            .entries
            .iter()
            .position(|entry| matches!(entry, Some(((e, _), _, _)) if *e == view_entity))
            .or_else(|| cache.entries.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                cache
                    .entries
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, entry)| entry.as_ref().map_or(0, |(_, t, _)| *t))
                    .map_or(0, |(idx, _)| idx)
            });
        cache.entries[target_idx] = Some((key, tick, bind_group));
        &cache.entries[target_idx].as_ref().unwrap().2
    };

    let Some(mut out_attachment) = target.out_texture_color_attachment(converted_clear_color)
    else {
        return;
    };
    let pipeline = pipeline_cache.get_render_pipeline(upscaling_target.0);
    // A ready, unscissored replace blit writes every output pixel. Earlier output
    // is needed for blended or partial views and for the Metal no-pipeline fallback.
    if pipeline.is_some()
        && replaces_output(
            camera.is_some_and(|camera| camera.viewport.is_some()),
            upscaling_target.1.blend_state,
        )
        && matches!(out_attachment.ops.load, LoadOp::Load)
    {
        out_attachment.ops.load = LoadOp::Clear(Default::default());
    }

    let pass_descriptor = RenderPassDescriptor {
        label: Some("upscaling"),
        color_attachments: &[Some(out_attachment)],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    };

    let Some(pipeline) = pipeline else {
        // we need to do some work on the swapchain to avoid uninitialized-drawable
        // artifacts (a pink/magenta screen) on Metal platforms
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        ctx.command_encoder().begin_render_pass(&pass_descriptor);
        return;
    };

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let time_span = diagnostics.time_span(ctx.command_encoder(), "upscaling");

    {
        let mut render_pass = ctx.command_encoder().begin_render_pass(&pass_descriptor);

        if let Some(camera) = camera
            && let Some(viewport) = &camera.viewport
        {
            let size = viewport.physical_size;
            let position = viewport.physical_position;
            render_pass.set_scissor_rect(position.x, position.y, size.x, size.y);
        }

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    time_span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_replace_blit_may_clear_previous_output() {
        assert!(replaces_output(false, None));
        assert!(!replaces_output(true, None));
        assert!(!replaces_output(false, Some(BlendState::ALPHA_BLENDING)));
    }
}
