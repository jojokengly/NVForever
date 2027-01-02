//! Draw first-person refraction and the worn display in separate layers.
//! The displacement encoding and lighting equations are hypotheses.
use bevy::core_pipeline::{Core3d, Core3dSystems, fullscreen_material::fullscreen_material_system};
use bevy::pbr::Transmissive3d;
use bevy::prelude::*;
use bevy::render::{
    RenderApp,
    render_phase::{SortedRenderPhase, ViewSortedRenderPhases},
    render_resource::PipelineCache,
    renderer::{RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, ViewQuery},
    texture::{CachedTexture, TextureCache},
    view::{ExtractedView, RetainedViewEntity, ViewTarget},
};
use bevy::shader::ShaderDefVal;
use std::collections::HashMap;

const MENU_WIDTH: u32 = 1280;
const MENU_HEIGHT: u32 = 720;

type Phase = SortedRenderPhase<Transmissive3d>;

#[derive(Default)]
struct Layers {
    field: Phase,
    menu: Phase,
    detail: Option<CachedTexture>,
}

#[derive(Resource, Default)]
struct Selected(HashMap<RetainedViewEntity, Layers>);

pub(super) fn install(app: &mut App) {
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render
        .init_resource::<Selected>()
        .add_systems(RenderGraph, split.in_set(RenderGraphSystems::Begin))
        .add_systems(RenderGraph, restore.in_set(RenderGraphSystems::Finish))
        .add_systems(
            Core3d,
            capture_detail
                .in_set(Core3dSystems::PostProcess)
                .after(bevy::core_pipeline::tonemapping::tonemapping)
                .after(bevy::anti_alias::fxaa::fxaa)
                .after(bevy::anti_alias::smaa::smaa)
                .before(crate::imagespace::blur_pass),
        )
        .add_systems(
            Core3d,
            composite
                .in_set(Core3dSystems::PostProcess)
                .after(crate::imagespace::blur_pass)
                .before(fullscreen_material_system::<crate::imagespace::ImageSpaceGrade>),
        );
}

// The transmission phase is retained. Borrow its prepared, unbatched items only
// between graph begin and finish, after pipeline processing and instance upload.
fn split(
    mut phases: ResMut<ViewSortedRenderPhases<Transmissive3d>>,
    mut selected: ResMut<Selected>,
    cache: Res<PipelineCache>,
    views: Query<(&ExtractedView, &ViewTarget)>,
    mut textures: ResMut<TextureCache>,
    device: Res<RenderDevice>,
) {
    let field = ShaderDefVal::from("NVF_CLOAK_VECTOR");
    let menu = ShaderDefVal::from("NVF_CLOAK_MENU");
    for (&view, phase) in &mut phases.0 {
        let mut i = 0;
        while i < phase.items.len() {
            let (_, item) = phase.items.get_index(i).unwrap();
            if !item.after_readers || cache.get_render_pipeline(item.pipeline).is_none() {
                i += 1;
                continue;
            }
            let Some(fragment) = &cache.get_render_pipeline_descriptor(item.pipeline).fragment
            else {
                i += 1;
                continue;
            };
            let is_field = fragment.shader_defs.contains(&field);
            if !is_field && !fragment.shader_defs.contains(&menu) {
                i += 1;
                continue;
            }
            let layers = selected.0.entry(view).or_default();
            let (_, item) = phase.items.shift_remove_index(i).unwrap();
            if is_field {
                layers.field.add_retained(item);
            } else {
                layers.menu.add_retained(item);
            }
        }
    }
    if selected.0.is_empty() {
        return;
    }
    for (view, target) in &views {
        let Some(layers) = selected.0.get_mut(&view.retained_view_entity) else {
            continue;
        };
        let source = target.main_texture();
        if source.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            layers.detail = Some(textures.get(
                &device,
                wgpu::TextureDescriptor {
                    label: Some("cloak_pre_blur_detail"),
                    size: source.size(),
                    format: source.format(),
                    dimension: wgpu::TextureDimension::D2,
                    sample_count: 1,
                    mip_level_count: 1,
                    view_formats: &[],
                    usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                },
            ));
        }
    }
}

// Capture only the current frame and view. Both ping-pong textures will be
// overwritten by the two blur passes, so holding a view alone would lose detail.
fn capture_detail(
    view: ViewQuery<(&ExtractedView, &ViewTarget)>,
    layers: Res<Selected>,
    mut ctx: RenderContext,
) {
    let (camera, target) = view.into_inner();
    let Some(detail) = layers
        .0
        .get(&camera.retained_view_entity)
        .and_then(|l| l.detail.as_ref())
    else {
        return;
    };
    let source = target.main_texture();
    ctx.command_encoder().copy_texture_to_texture(
        source.as_image_copy(),
        detail.texture.as_image_copy(),
        source.size(),
    );
    static CAPTURED: std::sync::Once = std::sync::Once::new();
    CAPTURED.call_once(|| {
        info!(
            "cloak detail: pre-blur snapshot {}x{}",
            source.width(),
            source.height()
        )
    });
}

fn restore(
    mut phases: ResMut<ViewSortedRenderPhases<Transmissive3d>>,
    mut selected: ResMut<Selected>,
) {
    for (view, layers) in selected.0.drain() {
        if let Some(phase) = phases.0.get_mut(&view) {
            for (_, item) in layers.field.items.into_iter().chain(layers.menu.items) {
                phase.add_retained(item);
            }
        }
    }
}

struct Layer {
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
}

impl Layer {
    fn new(device: &wgpu::Device, size: wgpu::Extent3d, label: &'static str) -> Self {
        let make = |format, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&default())
        };
        Self {
            color: make(
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            depth: make(
                wgpu::TextureFormat::Depth32Float,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
        }
    }
    fn draw(
        &self,
        phase: &Phase,
        world: &World,
        entity: Entity,
        ctx: &mut RenderContext,
        label: &str,
    ) -> bool {
        let mut pass = ctx.begin_tracked_render_pass(wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Err(err) = phase.render(&mut pass, world, entity) {
            error!("cloak layer {label} failed: {err:?}");
            return false;
        }
        true
    }
}

struct Passes {
    size: wgpu::Extent3d,
    format: wgpu::TextureFormat,
    field: Layer,
    menu: Layer,
    layout: wgpu::BindGroupLayout,
    distort: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    add: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

impl Passes {
    fn new(device: &wgpu::Device, size: wgpu::Extent3d, format: wgpu::TextureFormat) -> Self {
        let field = Layer::new(device, size, "cloak_vectors");
        let menu = Layer::new(
            device,
            wgpu::Extent3d {
                width: MENU_WIDTH,
                height: MENU_HEIGHT,
                depth_or_array_layers: 1,
            },
            "cloak_menu",
        );
        let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            count: None,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        };
        let depth = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            count: None,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cloak_inputs"),
            entries: &[
                texture(0, false),
                texture(1, false),
                texture(2, true),
                depth(4),
                depth(5),
                texture(6, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    count: None,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cloak_display"),
            min_filter: wgpu::FilterMode::Linear,
            mag_filter: wgpu::FilterMode::Linear,
            ..default()
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cloak_composite"),
            source: wgpu::ShaderSource::Wgsl(include_str!("composite.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cloak_pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &'static str, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vertex"),
                    compilation_options: default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: default(),
                depth_stencil: None,
                multisample: default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let distort = pipeline("distort", None);
        let glass = pipeline("glass", None);
        let add = pipeline(
            "add_menu",
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
        );
        Self {
            size,
            format,
            field,
            menu,
            layout,
            distort,
            glass,
            add,
            sampler,
        }
    }
}

fn composite(
    world: &World,
    view: ViewQuery<(&ExtractedView, &ViewTarget)>,
    layers: Res<Selected>,
    mut state: Local<Option<Passes>>,
    mut ctx: RenderContext,
) {
    let entity = view.entity();
    let (camera, target) = view.into_inner();
    let Some(items) = layers.0.get(&camera.retained_view_entity) else {
        return;
    };
    let size = target.main_texture().size();
    let format = target.main_texture_format();
    let device = ctx.render_device().wgpu_device().clone();
    if state
        .as_ref()
        .is_none_or(|p| p.size != size || p.format != format)
    {
        *state = Some(Passes::new(&device, size, format));
    }
    let p = state.as_ref().unwrap();
    if !p
        .field
        .draw(&items.field, world, entity, &mut ctx, "cloak_vectors")
        || !p
            .menu
            .draw(&items.menu, world, entity, &mut ctx, "cloak_display")
    {
        return;
    }
    let post = target.post_process_write();
    // On a target without COPY_SRC, sampling the same scene twice is neutral.
    let sharp = items
        .detail
        .as_ref()
        .map_or(post.source, |t| &t.default_view);
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cloak_scene_and_vectors"),
        layout: &p.layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(post.source),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&p.field.color),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&p.menu.color),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&p.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&p.field.depth),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&p.menu.depth),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(sharp),
            },
        ],
    });
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cloak_composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: post.destination,
                depth_slice: None,
                resolve_target: None,
                ops: default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_bind_group(0, &group, &[]);
    for pipeline in [&p.distort, &p.glass, &p.add] {
        pass.set_pipeline(pipeline);
        pass.draw(0..3, 0..1);
    }
    static NOTED: std::sync::Once = std::sync::Once::new();
    if !items.menu.items.is_empty() && !items.field.items.is_empty() {
        NOTED.call_once(|| info!("cloak composite: {}x{} RGBA8 field, {} shapes, {} menu layers at {MENU_WIDTH}x{MENU_HEIGHT}, point scene + field, depth-tested additive display", size.width, size.height, items.field.items.len(), items.menu.items.len()));
    }
}
