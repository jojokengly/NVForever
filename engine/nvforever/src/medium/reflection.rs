//! Water's planar mirror traces the same cloud field as the main camera, from the
//! reflected eye. Its small image is traced in full, before the mirror draws the dome.
//! There is no temporal history or light-volume producer for this camera.

use super::*;
use crate::reflection::{ReflectedClouds, ReflectionCamera};
use crate::volumetric_clouds::CloudVolumeMaterial;
use crate::volumetric_clouds_lightvol::gpu::{self as lightvol, LightVolumeReader};
use crate::volumetric_clouds_lightvol::LightVolumeWindow;
use bevy::core_pipeline::prepass::ViewPrepassTextures;
use bevy::render::render_resource::ComputePipeline;

/// Embedded 8x8 workgroup-compacted compute mirror cloud trace shader (R6-A2):
/// - Clears outside-scissor, below-water (`dir.y <= 0`), reflected-geometry-occluded
///   (`ViewPrepassTextures::depth_only_view()` conservative 5x5 halo check against oblique
///   sky cutoff), and slab-miss texels directly without pushing to `wg_compact`.
/// - Compacts active reflected sky texels into dense 32-lane warps (`0..active_count`)
///   before executing `vc_trace_refined`.
const MIRROR_TRACE_COMPUTE_SHADER: Handle<Shader> = bevy::asset::uuid_handle!("9f2a4c71-6e3b-4d18-b592-1c8e3a7f4b20");

pub(super) const MIRROR_TRACE_COMPUTE_SRC: &str = r#"
import nvforever::volumetric_clouds_march::{CloudVolume, MediumRay, MediumSample, vc_dither, vc_horizon_fade, vc_refined_spans, vc_trace_refined};

struct MediumTrace {
    world_from_clip: mat4x4<f32>,
    origin: vec4<f32>,
    grid: vec4<f32>,
    tiles: vec4<f32>,
}

struct MirrorComputeParams {
    // ReflectionCamera's actual oblique clip_from_view used by its DepthPrepass.
    depth_clip_from_view: mat4x4<f32>,
    // Inclusive-start, exclusive-end active scissor [x0, y0, x1, y1] in mirror cloud texels.
    scissor: vec4<u32>,
    // x: 0.75 * SKY_DEPTH_FROM; y: 1 / P00; z: 1 / P11; w: 1 when prepass depth occlusion is active.
    params: vec4<f32>,
    // 8-pixel-aligned origin [wg_x0 * 8, wg_y0 * 8, 0, 0] of the scissor-bounded dispatch.
    wg_origin: vec4<u32>,
}

@group(0) @binding(0) var<uniform> medium: MediumTrace;
@group(0) @binding(1) var<uniform> volume: CloudVolume;
@group(0) @binding(2) var noise_base: texture_3d<f32>;
@group(0) @binding(3) var noise_sampler: sampler;
@group(0) @binding(4) var noise_erosion: texture_3d<f32>;

@group(1) @binding(0) var<uniform> mirror_params: MirrorComputeParams;
@group(1) @binding(1) var mirror_depth: texture_depth_2d;
@group(1) @binding(2) var out_light: texture_storage_2d<rgba16float, write>;

const F16_ONE_FROM: f32 = 0.99975586;

var<workgroup> wg_active: atomic<u32>;
var<workgroup> wg_compact: array<u32, 64>;

fn mirror_cloud_empty(v: CloudVolume) -> bool {
    return v.march.z <= 0.0 || v.slab.y <= 0.0 || v.slab.z <= 0.0 || (v.scale.w <= 1e-4 && v.profile.y <= 1e-4);
}

fn mirror_ray_dir(frag: vec2<f32>) -> vec3<f32> {
    let uv = frag / max(medium.grid.xy, vec2<f32>(1.0));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let p = medium.world_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    return normalize(p.xyz / p.w);
}

fn mirror_sky_cutoff(ndc: vec2<f32>) -> f32 {
    let r_sky = mirror_params.params.x;
    let ray_view = normalize(vec3<f32>(ndc.x * mirror_params.params.y, ndc.y * mirror_params.params.z, -1.0));
    let clip = mirror_params.depth_clip_from_view * vec4<f32>(ray_view * r_sky, 1.0);
    if clip.w <= 1e-6 {
        return 1.0;
    }
    return max(clip.z / clip.w, 1e-6);
}

fn mirror_texel_occluded(px: vec2<u32>) -> bool {
    if mirror_params.params.w < 0.5 {
        return false;
    }
    let depth_dim = textureDimensions(mirror_depth);
    if depth_dim.x <= 1u || depth_dim.y <= 1u {
        return false;
    }
    let fsize = max(medium.grid.xy, vec2<f32>(1.0));
    let fdim = vec2<f32>(depth_dim);
    let last = vec2<i32>(depth_dim) - vec2<i32>(1);
    // Fast 1-load open-sky check at texel centre before probing the bilinear halo.
    let uv_c = (vec2<f32>(px) + 0.5) / fsize;
    let ndc_c = vec2<f32>(uv_c.x * 2.0 - 1.0, 1.0 - uv_c.y * 2.0);
    let pc = clamp(vec2<i32>(floor(uv_c * fdim)), vec2<i32>(0), last);
    if textureLoad(mirror_depth, pc, 0) <= mirror_sky_cutoff(ndc_c) {
        return false;
    }
    // Conservative +/-0.5 mirror-texel halo covering bilinear upsampling across silhouettes.
    let uv_min = clamp((vec2<f32>(px) - 0.5) / fsize, vec2<f32>(0.0), vec2<f32>(1.0));
    let uv_max = clamp((vec2<f32>(px) + 1.5) / fsize, vec2<f32>(0.0), vec2<f32>(1.0));
    let ndc_x0 = uv_min.x * 2.0 - 1.0;
    let ndc_x1 = uv_max.x * 2.0 - 1.0;
    let ndc_y0 = 1.0 - uv_min.y * 2.0;
    let ndc_y1 = 1.0 - uv_max.y * 2.0;
    let cutoff = max(
        max(mirror_sky_cutoff(vec2<f32>(ndc_x0, ndc_y0)), mirror_sky_cutoff(vec2<f32>(ndc_x1, ndc_y0))),
        max(mirror_sky_cutoff(vec2<f32>(ndc_x0, ndc_y1)), mirror_sky_cutoff(vec2<f32>(ndc_x1, ndc_y1))),
    );
    let p_min = clamp(vec2<i32>(floor(uv_min * fdim)), vec2<i32>(0), last);
    let p_max = clamp(vec2<i32>(ceil(uv_max * fdim)), vec2<i32>(0), last);
    let span = vec2<f32>(p_max - p_min);
    for (var iy = 0u; iy < 5u; iy += 1u) {
        let sy = clamp(p_min.y + i32(round(span.y * (f32(iy) * 0.25))), p_min.y, p_max.y);
        for (var ix = 0u; ix < 5u; ix += 1u) {
            let sx = clamp(p_min.x + i32(round(span.x * (f32(ix) * 0.25))), p_min.x, p_max.x);
            if textureLoad(mirror_depth, vec2<i32>(sx, sy), 0) <= cutoff {
                return false;
            }
        }
    }
    return true;
}

@compute @workgroup_size(8, 8, 1)
fn medium_trace_mirror_compute(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
    @builtin(local_invocation_index) lid: u32,
) {
    if lid == 0u {
        atomicStore(&wg_active, 0u);
    }
    workgroupBarrier();

    let out_dim = textureDimensions(out_light);
    let tile_origin = mirror_params.wg_origin.xy + wg.xy * vec2<u32>(8u, 8u);
    let px = tile_origin + local_id.xy;
    let in_bounds = px.x < out_dim.x && px.y < out_dim.y;
    let in_scissor = in_bounds
        && px.x >= mirror_params.scissor.x
        && px.x < mirror_params.scissor.z
        && px.y >= mirror_params.scissor.y
        && px.y < mirror_params.scissor.w;

    var ray_active = false;
    if in_scissor && !mirror_cloud_empty(volume) {
        let frag = vec2<f32>(px) + 0.5;
        let dir = mirror_ray_dir(frag);
        if !(medium.tiles.w > 0.0 && dir.y <= 0.0) && !mirror_texel_occluded(px) {
            let start = select(0.0, medium.tiles.w / dir.y, medium.tiles.w > 0.0);
            let ray = MediumRay(medium.origin.xyz, dir, start, medium.grid.w, medium.origin.w);
            let spans = vc_refined_spans(ray, volume);
            if (spans.y > spans.x && vc_horizon_fade(spans.x, volume.slab.w) > 0.0)
                || (spans.w > spans.z && vc_horizon_fade(spans.z, volume.slab.w) > 0.0)
            {
                ray_active = true;
            }
        }
    }
    if ray_active {
        let slot = atomicAdd(&wg_active, 1u);
        wg_compact[slot] = lid;
    } else if in_scissor {
        textureStore(out_light, vec2<i32>(px), vec4<f32>(0.0, 0.0, 0.0, 1.0));
    }
    workgroupBarrier();

    let active_count = atomicLoad(&wg_active);
    if active_count == 0u || lid >= active_count {
        return;
    }
    let orig_lid = wg_compact[lid];
    let orig_px = tile_origin + vec2<u32>(orig_lid & 7u, orig_lid >> 3u);
    let frag = vec2<f32>(orig_px) + 0.5;
    let dir = mirror_ray_dir(frag);
    let start = select(0.0, medium.tiles.w / dir.y, medium.tiles.w > 0.0);
    let ray = MediumRay(medium.origin.xyz, dir, start, medium.grid.w, medium.origin.w);
    let dither = vc_dither(frag, u32(medium.grid.z), volume.flags.y > 0.5);
    let s = vc_trace_refined(ray, dither, noise_base, noise_sampler, noise_erosion, volume);
    if s.transmittance >= F16_ONE_FROM {
        textureStore(out_light, vec2<i32>(orig_px), vec4<f32>(0.0, 0.0, 0.0, 1.0));
    } else {
        textureStore(out_light, vec2<i32>(orig_px), vec4<f32>(s.colour, s.transmittance));
    }
}
"#;

pub(super) fn register_shaders(app: &mut App) {
    if let Some(mut shaders) = app.world_mut().get_resource_mut::<Assets<Shader>>() {
        let _ = shaders.insert(
            &MIRROR_TRACE_COMPUTE_SHADER,
            Shader::from_wesl(MIRROR_TRACE_COMPUTE_SRC, "embedded://nvforever/medium_mirror_compute.wesl"),
        );
    }
}

pub(super) fn install(render: &mut SubApp) {
    render.init_resource::<MirrorFrame>()
        .init_resource::<MirrorGpu>()
        .add_systems(ExtractSchedule, extract)
        .add_systems(Render, prepare.in_set(RenderSystems::PrepareBindGroups))
        .add_systems(
            Core3d,
            draw.after(Core3dSystems::Prepass)
                .after(crate::cloud_archetypes::compute_cloud_shadow_field)
                .before(Core3dSystems::MainPass),
        )
        .add_systems(Render, report.in_set(RenderSystems::Cleanup));
}

#[derive(Clone, Copy)]
struct MirrorTarget {
    view: Entity,
    world_from_view: Mat4,
    clip_from_view: Mat4,
    image: AssetId<Image>,
    proxy: Entity,
    material: UntypedAssetId,
    ndc_bounds: Option<(Vec2, Vec2)>,
    frame_index: u32,
}

type Ready = Arc<Mutex<Option<AssetId<Image>>>>;
type MirrorGroupKey = (TraceGroupKey, Option<[TextureViewId; 2]>);
type MirrorComputeOutGroupKey = (BufferId, TextureViewId, TextureViewId);

/// Required NDC margin around visible water bounds for wave-normal ripple offset.
const MIRROR_REQUIRED_NDC_MARGIN: f32 = 0.10;
/// Padded NDC margin actually traced into the mirror cloud buffer so odd-frame reuse
/// (`can_reuse_mirror`) holds across 1-2 deg camera pans without edge invalidation (R6-A2).
const MIRROR_DRAWN_NDC_MARGIN: f32 = 0.14;

#[derive(Clone, Copy, Default, ShaderType)]
struct MirrorComputeParams {
    depth_clip_from_view: Mat4,
    scissor: UVec4,
    params: Vec4,
    wg_origin: UVec4,
}

#[derive(Resource, Default)]
struct MirrorFrame {
    target: Option<MirrorTarget>,
    ready: Option<Ready>,
    written: Option<AssetId<Image>>,
}

enum MirrorPassMode {
    Compute {
        pipeline: ComputePipeline,
        group0: BindGroup,
        group1: BindGroup,
        dispatch: UVec2,
    },
    Fragment {
        far: TextureView,
        pipeline: RenderPipeline,
        group: BindGroup,
        group1: Option<BindGroup>,
        group2: Option<BindGroup>,
        scissor: [u32; 4],
    },
}

#[derive(Component)]
struct MirrorPass {
    image: AssetId<Image>,
    mode: MirrorPassMode,
}

#[derive(Clone, Copy)]
struct MirrorTraceKey {
    image: AssetId<Image>,
    size: UVec2,
    world_from_view: Mat4,
    clip_from_view: Mat4,
    water_above: f32,
    sun_dir: Vec3,
    cloud_step: IVec4,
    has_light_volume: bool,
    scale_w: f32,
    slab: Vec4,
    field: Vec4,
    families: Vec4,
    light: Vec4,
    lupper: Vec4,
    llower: Vec4,
    drawn_scissor: [u32; 4],
    required_scissor: [u32; 4],
    drawn_frame: u32,
}

#[derive(Default)]
struct MirrorBuffers {
    trace: UniformBuffer<MediumTraceUniform>,
    clouds: UniformBuffer<CloudVolumeUniform>,
    params: UniformBuffer<MirrorComputeParams>,
    group: Option<(MirrorGroupKey, BindGroup)>,
    compute_group0: Option<(MirrorGroupKey, BindGroup)>,
    compute_group1: Option<(MirrorComputeOutGroupKey, BindGroup)>,
}

#[derive(Resource, Default)]
struct MirrorGpu {
    buffers: Option<MirrorBuffers>,
    /// Single-target legacy mirror pipeline (`medium_trace_mirror`, RGBA16F only).
    legacy: Option<CachedRenderPipelineId>,
    /// Single-target light-volume mirror pipeline (`medium_trace_mirror` + `LIGHT_VOLUME`).
    volume: Option<(BindGroupLayoutDescriptor, CachedRenderPipelineId)>,
    /// Physical-lighting archetype cloud mirror pipeline (Bauer 2019 slides 71-72):
    /// binds `@group(1)` physical aerial + `@group(2)` cloud archetypes & blurred shadow field.
    archetype: Option<CachedRenderPipelineId>,
    /// 8x8 workgroup-compacted compute mirror pipelines (0: legacy, 1: `LIGHT_VOLUME`) [R6-A2].
    compute_out_layout: Option<BindGroupLayoutDescriptor>,
    compute: [Option<CachedComputePipelineId>; 2],
    /// 1x1 `Depth32Float` fallback when `ReflectionCamera`'s prepass texture is absent.
    depth_dummy: Option<TextureView>,
    /// Last drawn mirror inputs for stationary/slow-pan reuse.
    cache: Option<MirrorTraceKey>,
}

fn mirror_compute_out_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "mirror_cloud_compute_out_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<MirrorComputeParams>(false),
                texture_2d(TextureSampleType::Depth),
                texture_storage_2d(FAR_FORMAT, StorageTextureAccess::WriteOnly),
            ),
        ),
    )
}

fn mirror_compute_pipeline(
    trace_layout: &BindGroupLayoutDescriptor,
    out_layout: &BindGroupLayoutDescriptor,
    light_volume: bool,
) -> ComputePipelineDescriptor {
    ComputePipelineDescriptor {
        label: Some(if light_volume {
            "mirror_cloud_compute_light_volume_pipeline".into()
        } else {
            "mirror_cloud_compute_legacy_pipeline".into()
        }),
        layout: vec![trace_layout.clone(), out_layout.clone()],
        shader: MIRROR_TRACE_COMPUTE_SHADER,
        shader_defs: if light_volume {
            vec![lightvol::LV_DEF.into()]
        } else {
            Vec::new()
        },
        entry_point: Some("medium_trace_mirror_compute".into()),
        zero_initialize_workgroup_memory: false,
        ..default()
    }
}

/// Convert main/mirror screen-space water NDC bounds (expanded by `±margin` NDC) to a
/// non-empty framebuffer pixel scissor rect `[x, y, w, h]`.
fn ndc_bounds_to_scissor_with_margin(bounds: Option<(Vec2, Vec2)>, size: UVec2, margin: f32) -> [u32; 4] {
    let size = size.max(UVec2::ONE);
    let Some((min_ndc, max_ndc)) = bounds else {
        return [0, 0, size.x, size.y];
    };
    let margin = Vec2::splat(margin);
    let lo = (min_ndc - margin).clamp(Vec2::NEG_ONE, Vec2::ONE);
    let hi = (max_ndc + margin).clamp(Vec2::NEG_ONE, Vec2::ONE);
    let u0 = (lo.x * 0.5 + 0.5) * size.x as f32;
    let u1 = (hi.x * 0.5 + 0.5) * size.x as f32;
    // Mirror framebuffer UV.y = 0.5 - ndc.y * 0.5 (top = +1 NDC, bottom = -1 NDC).
    let v0 = (0.5 - hi.y * 0.5) * size.y as f32;
    let v1 = (0.5 - lo.y * 0.5) * size.y as f32;
    let x0 = (u0.floor() as i32).clamp(0, size.x.saturating_sub(1) as i32) as u32;
    let y0 = (v0.floor() as i32).clamp(0, size.y.saturating_sub(1) as i32) as u32;
    let x1 = (u1.ceil() as i32).clamp(x0 as i32 + 1, size.x as i32) as u32;
    let y1 = (v1.ceil() as i32).clamp(y0 as i32 + 1, size.y as i32) as u32;
    [x0, y0, x1 - x0, y1 - y0]
}

/// Convert main/mirror screen-space water NDC bounds (expanded by `±0.10` NDC margin for
/// wave-normal ripple offset) to a non-empty framebuffer pixel scissor rect `[x, y, w, h]`.
#[cfg(test)]
fn ndc_bounds_to_scissor(bounds: Option<(Vec2, Vec2)>, size: UVec2) -> [u32; 4] {
    ndc_bounds_to_scissor_with_margin(bounds, size, MIRROR_REQUIRED_NDC_MARGIN)
}

fn scissor_contains(outer: [u32; 4], inner: [u32; 4]) -> bool {
    inner[0] >= outer[0]
        && inner[1] >= outer[1]
        && inner[0] + inner[2] <= outer[0] + outer[2]
        && inner[1] + inner[3] <= outer[1] + outer[3]
}

fn camera_deltas(a: Mat4, b: Mat4) -> (f32, f32) {
    let move_dist = (a.w_axis.truncate() - b.w_axis.truncate()).length();
    let ax = a.x_axis.truncate().normalize_or_zero();
    let ay = a.y_axis.truncate().normalize_or_zero();
    let az = a.z_axis.truncate().normalize_or_zero();
    let bx = b.x_axis.truncate().normalize_or_zero();
    let by = b.y_axis.truncate().normalize_or_zero();
    let bz = b.z_axis.truncate().normalize_or_zero();
    let min_cos = ax.dot(bx).min(ay.dot(by)).min(az.dot(bz)).clamp(-1.0, 1.0);
    (min_cos.acos().to_degrees(), move_dist)
}

/// Compute `(wg_origin_px, wg_counts)` for an `8x8` workgroup dispatch covering `scissor = [x, y, w, h]`.
fn mirror_dispatch_bounds(scissor: [u32; 4]) -> Option<(UVec2, UVec2)> {
    let [sx, sy, sw, sh] = scissor;
    if sw == 0 || sh == 0 {
        return None;
    }
    let wg_x0 = sx / 8;
    let wg_y0 = sy / 8;
    let wg_x1 = (sx + sw).div_ceil(8);
    let wg_y1 = (sy + sh).div_ceil(8);
    Some((
        UVec2::new(wg_x0 * 8, wg_y0 * 8),
        UVec2::new(wg_x1 - wg_x0, wg_y1 - wg_y0),
    ))
}

/// Quantize coarse base cloud drift (`nphase.xy`) and fine 3D erosion wrap (`nphase.zw`)
/// to perceptually matched mirror-resolution steps so invisible sub-texel erosion phase
/// shifts do not thrash `can_reuse_mirror` while stationary.
fn quantize_cloud_step(nphase: Vec4) -> IVec4 {
    (nphase * Vec4::new(96.0, 96.0, 16.0, 16.0)).floor().as_ivec4()
}

fn can_reuse_mirror(cached: &MirrorTraceKey, next: &MirrorTraceKey, frame_index: u32) -> bool {
    if cached.image != next.image
        || cached.size != next.size
        || cached.has_light_volume != next.has_light_volume
        || cached.clip_from_view != next.clip_from_view
        || (cached.water_above - next.water_above).abs() > 1.0
        || cached.sun_dir.dot(next.sun_dir) <= 0.99999
        || cached.cloud_step != next.cloud_step
        || !scissor_contains(cached.drawn_scissor, next.required_scissor)
        || (cached.scale_w - next.scale_w).abs() > 1e-3
        || cached.slab != next.slab
        || cached.field != next.field
        || cached.families != next.families
        || (cached.light - next.light).abs().max_element() > 1e-2
        || (cached.lupper - next.lupper).abs().max_element() > 1e-2
        || (cached.llower - next.llower).abs().max_element() > 1e-2
    {
        return false;
    }
    let age = frame_index.wrapping_sub(cached.drawn_frame);
    let (rot_deg, move_dist) = camera_deltas(cached.world_from_view, next.world_from_view);
    if rot_deg < 1e-3 && move_dist < 1e-2 {
        return age < 12;
    }
    if rot_deg < 0.85 && move_dist < 20.0 {
        return age < 3;
    }
    if rot_deg < 2.2 && move_dist < 48.0 {
        return age < 2;
    }
    false
}

fn shift_lightvol_window(mut window: LightVolumeWindow, reader_cam_xz: Vec2, target_xz: Vec2) -> Option<LightVolumeWindow> {
    let delta = target_xz - reader_cam_xz;
    if !delta.is_finite() {
        return None;
    }
    let guard = window.floor.y;
    let in_bounds = |pos: Vec2, nodes: f32| {
        let hi = nodes - 1.0 - guard;
        pos.is_finite() && hi >= guard && pos.x >= guard && pos.x <= hi && pos.y >= guard && pos.y <= hi
    };
    if window.floor.z > 0.0 {
        if window.near.z > 0.0 {
            window.near.x += delta.x / window.near.z;
            window.near.y += delta.y / window.near.z;
            if !in_bounds(window.near.truncate().truncate(), window.size.x) {
                window.floor.z = 0.0;
                window.near = Vec4::ZERO;
            }
        } else {
            window.floor.z = 0.0;
            window.near = Vec4::ZERO;
        }
    }
    if window.floor.w > 0.0 {
        if window.far.z > 0.0 {
            window.far.x += delta.x / window.far.z;
            window.far.y += delta.y / window.far.z;
            if !in_bounds(window.far.truncate().truncate(), window.size.y) {
                window.floor.w = 0.0;
                window.far = Vec4::ZERO;
            }
        } else {
            window.floor.w = 0.0;
            window.far = Vec4::ZERO;
        }
    }
    if window.floor.z > 0.0 || window.floor.w > 0.0 {
        Some(window)
    } else {
        None
    }
}

fn mirror_lightvol_window(reader: &LightVolumeReader, target_xz: Vec2) -> Option<LightVolumeWindow> {
    if !reader.ready().contains(&true) {
        return None;
    }
    shift_lightvol_window(reader.window([1.0, 1.0]), reader.cam.xz(), target_xz)
}

fn mirror_trace_matrices(pose: &GlobalTransform, projection: &PerspectiveProjection) -> (Mat4, Mat4) {
    // The water plane clips reflected geometry. Its intersection with a pixel's
    // ray can lie behind the virtual eye. Preserve the eye's negative scale and
    // unproject the ray through the ordinary lens.
    let lens = Projection::Perspective(PerspectiveProjection {
        near_clip_plane: PerspectiveProjection::default().near_clip_plane,
        ..projection.clone()
    });
    (pose.to_matrix(), lens.get_clip_from_view())
}

#[allow(clippy::type_complexity)]
fn extract(
    mut commands: Commands,
    clouds: Extract<Option<Res<ReflectedClouds>>>,
    frame_count: Extract<Res<FrameCount>>,
    cameras: Extract<Query<(RenderEntity, &Camera, &GlobalTransform, &Projection), With<ReflectionCamera>>>,
    materials: Extract<Query<&MeshMaterial3d<CloudVolumeMaterial>>>,
    stale: Query<Entity, With<MirrorPass>>,
    mut frame: ResMut<MirrorFrame>,
) {
    for e in &stale {
        commands.entity(e).try_remove::<MirrorPass>();
    }
    frame.written = None;
    frame.target = None;
    // Teardown retires both the image and its report. Idle frames have no
    // current target to acknowledge or invalidate.
    frame.ready = clouds.as_ref().filter(|clouds| clouds.image.is_some()).map(|clouds| clouds.ready.clone());
    let Some(clouds) = clouds.as_ref() else { return };
    let (Some(image), Some(proxy)) = (&clouds.image, clouds.proxy) else { return };
    let Ok((view, camera, pose, Projection::Perspective(p))) = cameras.single() else { return };
    if !camera.is_active {
        return;
    }
    let Ok(material) = materials.get(proxy) else { return };
    let (world_from_view, clip_from_view) = mirror_trace_matrices(pose, p);
    frame.target = Some(MirrorTarget {
        view, world_from_view, clip_from_view,
        image: image.id(), proxy, material: material.id().untyped(),
        ndc_bounds: clouds.ndc_bounds,
        frame_index: frame_count.0,
    });
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare(
    mut commands: Commands,
    mut frame: ResMut<MirrorFrame>,
    main_frame: Res<MediumFrame>,
    main_gpu: Res<MediumGpu>,
    mut mirror: ResMut<MirrorGpu>,
    pipelines: Res<MediumPipelines>,
    (device, queue, cache, fullscreen, assets): (Res<RenderDevice>, Res<RenderQueue>, Res<PipelineCache>, Res<FullscreenShader>, Res<AssetServer>),
    (images, materials, specialized): (Res<RenderAssets<GpuImage>>, Option<Res<ErasedRenderAssets<PreparedMaterial>>>, Option<Res<SpecializedMaterialPipelineCache>>),
    reader: Option<Res<LightVolumeReader>>,
    aerial_gpu: Option<Res<crate::physical_aerial::PhysicalAerialGpu>>,
    arch_gpu: Option<Res<crate::cloud_archetypes::CloudArchetypeGpu>>,
    views: Query<(&ExtractedView, Option<&ViewPrepassTextures>)>,
) {
    let (Some(target), Some(source)) = (frame.target, main_frame.0.as_ref()) else {
        mirror.buffers = None;
        mirror.cache = None;
        return;
    };
    let Ok((view, prepass)) = views.get(target.view) else { return };
    let Some(image) = images.get(target.image).filter(|i| i.texture_descriptor.format == FAR_FORMAT) else { return };
    let Some([nb, ne]) = noise_views(source.noise, |id| images.get(id).map(|i| i.texture_view.clone())) else { return };
    let Some(ns) = main_gpu.noise_sampler.as_ref() else { return };
    let Some(pl) = pipelines.0.as_ref() else { return };
    let legacy = *mirror.legacy.get_or_insert_with(|| {
        cache.queue_render_pipeline(trace_mirror_pipeline(&pl.trace_layout, assets.load("embedded://nvforever/medium_trace.wesl"), "mirror_cloud_legacy", &fullscreen))
    });
    let compute_out_layout = mirror.compute_out_layout.get_or_insert_with(mirror_compute_out_layout).clone();
    mirror.compute[0].get_or_insert_with(|| {
        cache.queue_compute_pipeline(mirror_compute_pipeline(&pl.compute_trace_layout, &compute_out_layout, false))
    });
    mirror.compute[1].get_or_insert_with(|| {
        cache.queue_compute_pipeline(mirror_compute_pipeline(&pl.compute_trace_lv_layout, &compute_out_layout, true))
    });
    let mut u = source.clouds;
    u.flags.z = 0.0; // Reflected water always uses the lit cloud material.
    u.dshape.w = 1.0; // One reflected ray per texel; no tile reconstruction.
    let mut fronts = None;
    let mut lv_levels: Option<[TextureView; 2]> = None;
    let mut physical_groups: Option<(RenderPipeline, BindGroup, BindGroup)> = None;
    if nvf_assets::authored::physical_pbr() {
        if let (Some(bg1), Some(bg2)) = (
            aerial_gpu.as_deref().and_then(|g| g.cloud_trace_bind_group()),
            arch_gpu.as_deref().and_then(|g| g.trace_bind_group()),
        ) {
            let id = *mirror.archetype.get_or_insert_with(|| {
                let desc = with_aerial_trace(
                    trace_mirror_pipeline(
                        &pl.trace_layout,
                        assets.load("embedded://nvforever/medium_trace.wesl"),
                        "mirror_cloud_archetype",
                        &fullscreen,
                    ),
                    &crate::physical_aerial::cloud_aerial_layout(),
                );
                cache.queue_render_pipeline(desc)
            });
            if let Some(pipeline) = cache.get_render_pipeline(id) {
                physical_groups = Some((pipeline.clone(), bg1.clone(), bg2.clone()));
            }
        }
    }
    // Use completed sets guaranteed not to be overwritten during either camera.
    // Shift last frame's reader node offsets to this frame's mirror xz while inside guard bounds.
    if physical_groups.is_none() {
    if let Some((reader, window)) = reader
        .as_deref()
        .and_then(|r| mirror_lightvol_window(r, target.world_from_view.w_axis.xz()).map(|w| (r, w)))
    {
        let compute_lv_ready = image.texture_descriptor.usage.contains(TextureUsages::STORAGE_BINDING)
            && mirror.compute[1].and_then(|cid| cache.get_compute_pipeline(cid)).is_some();
        let (layout, id) = mirror.volume.get_or_insert_with(|| {
            let layout = lightvol::trace_layout();
            let mut desc = trace_mirror_pipeline(&layout, assets.load("embedded://nvforever/medium_trace.wesl"), "mirror_cloud_light_volume", &fullscreen);
            desc.fragment.as_mut().unwrap().shader_defs.push(lightvol::LV_DEF.into());
            let id = cache.queue_render_pipeline(desc);
            (layout, id)
        });
        let [near, far] = reader.levels.each_ref().map(Option::as_ref);
        if let (Some(a), Some(b)) = (near.or(far), far.or(near)) {
            let frag_lv = cache.get_render_pipeline(*id);
            if compute_lv_ready || frag_lv.is_some() {
                u.lv = Vec4::new(crate::volumetric_clouds_lightvol::lv_config().taps as f32, window.floor.z, window.floor.w, window.floor.y);
                u.lv_near = window.near;
                u.lv_far = window.far;
                u.lv_size = window.size;
                if let Some(main) = main_gpu.clouds_written {
                    u.lcell = main.lcell;
                }
                // A missing level has zero presence. Bind the other array there
                // to satisfy the layout without creating a stand-in texture.
                lv_levels = Some([a.view.clone(), b.view.clone()]);
                if let Some(pipeline) = frag_lv {
                    fronts = Some((layout.clone(), pipeline.clone()));
                }
            }
        }
    }
    }
    let prepared = materials.as_ref().is_some_and(|m| m.get(target.material).is_some());
    let proxy_pipeline = specialized.as_ref().and_then(|s| s.get(&view.retained_view_entity)?.get(&MainEntity::from(target.proxy)).copied());
    if !prepared || proxy_pipeline.and_then(|id| cache.get_render_pipeline(id)).is_none() {
        return;
    }
    let compute_pipeline = if physical_groups.is_none() && image.texture_descriptor.usage.contains(TextureUsages::STORAGE_BINDING) {
        mirror.compute[usize::from(lv_levels.is_some())].and_then(|id| cache.get_compute_pipeline(id)).cloned()
    } else {
        None
    };
    let frag_fallback = if compute_pipeline.is_none() {
        match (physical_groups, fronts) {
            (Some((pipeline, bg1, bg2)), _) => Some((pl.trace_layout.clone(), pipeline, Some(bg1), Some(bg2))),
            (None, Some((layout, pipeline))) => Some((layout, pipeline, None, None)),
            (None, None) => cache.get_render_pipeline(legacy).map(|p| (pl.trace_layout.clone(), p.clone(), None, None)),
        }
    } else {
        None
    };
    if compute_pipeline.is_none() && frag_fallback.is_none() {
        return;
    }
    let extent = image.texture_descriptor.size;
    let size = UVec2::new(extent.width, extent.height);
    // A fixed dither phase avoids swimming while stationary. Angular material
    // filtering uses this image's actual texel width.
    let mut trace = prepared_trace_uniform(target.world_from_view, target.clip_from_view, size, 0, MediumMode::Reference, 1);
    if let Some(main) = &source.camera {
        trace.tiles.w = (0.5 * (main.translation.y - trace.origin.y)).max(0.0);
    }
    let required_scissor = ndc_bounds_to_scissor_with_margin(target.ndc_bounds, size, MIRROR_REQUIRED_NDC_MARGIN);
    let drawn_scissor = ndc_bounds_to_scissor_with_margin(target.ndc_bounds, size, MIRROR_DRAWN_NDC_MARGIN);
    let next_key = MirrorTraceKey {
        image: target.image,
        size,
        world_from_view: target.world_from_view,
        clip_from_view: target.clip_from_view,
        water_above: trace.tiles.w,
        sun_dir: u.light_dir.truncate().normalize_or_zero(),
        cloud_step: quantize_cloud_step(u.nphase),
        has_light_volume: lv_levels.is_some(),
        scale_w: u.scale.w,
        slab: u.slab,
        field: u.field,
        families: u.families,
        light: u.light,
        lupper: u.lupper,
        llower: u.llower,
        drawn_scissor,
        required_scissor,
        drawn_frame: target.frame_index,
    };
    if let Some(cached) = mirror.cache {
        if can_reuse_mirror(&cached, &next_key, target.frame_index) {
            frame.written = Some(target.image);
            return;
        }
    }
    let depth_dummy = mirror
        .depth_dummy
        .get_or_insert_with(|| {
            let tex = device.create_texture(&TextureDescriptor {
                label: Some("mirror_cloud_depth_dummy"),
                size: Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Depth32Float,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            tex.create_view(&default())
        })
        .clone();
    let buf = mirror.buffers.get_or_insert_with(MirrorBuffers::default);
    buf.trace.set(trace);
    buf.trace.write_buffer(&device, &queue);
    buf.clouds.set(u);
    buf.clouds.write_buffer(&device, &queue);
    let (Some(t), Some(c)) = (buf.trace.buffer(), buf.clouds.buffer()) else { return };
    let key = ((t.id(), c.id(), nb.id(), ns.id(), ne.id()), lv_levels.as_ref().map(|l| [l[0].id(), l[1].id()]));
    let mode = if let Some(pipeline) = compute_pipeline {
        let prepass_depth = prepass.and_then(|p| {
            let single_sampled = p.depth.as_ref().is_some_and(|d| d.texture.texture.sample_count() == 1);
            if single_sampled {
                p.depth_only_view()
            } else {
                None
            }
        });
        let p00 = target.clip_from_view.x_axis.x;
        let p11 = target.clip_from_view.y_axis.y;
        let depth_enabled = prepass_depth.is_some()
            && p00.is_finite()
            && p11.is_finite()
            && p00.abs() > 1e-6
            && p11.abs() > 1e-6
            && view.clip_from_view.is_finite();
        let (wg_origin, dispatch) = match mirror_dispatch_bounds(drawn_scissor) {
            Some(bounds) => bounds,
            None => {
                frame.written = Some(target.image);
                return;
            }
        };
        let params = MirrorComputeParams {
            depth_clip_from_view: view.clip_from_view,
            scissor: UVec4::new(
                drawn_scissor[0],
                drawn_scissor[1],
                drawn_scissor[0] + drawn_scissor[2],
                drawn_scissor[1] + drawn_scissor[3],
            ),
            params: if depth_enabled {
                Vec4::new(0.75 * crate::sky::SKY_DEPTH_FROM, 1.0 / p00, 1.0 / p11, 1.0)
            } else {
                Vec4::ZERO
            },
            wg_origin: UVec4::new(wg_origin.x, wg_origin.y, 0, 0),
        };
        buf.params.set(params);
        buf.params.write_buffer(&device, &queue);
        let Some(pb) = buf.params.buffer() else { return };
        if buf.compute_group0.as_ref().is_none_or(|(k, _)| *k != key) {
            let (Some(tb), Some(cb)) = (buf.trace.binding(), buf.clouds.binding()) else { return };
            let group = match &lv_levels {
                Some([a, b]) => {
                    let layout = cache.get_bind_group_layout(&pl.compute_trace_lv_layout);
                    device.create_bind_group("mirror_cloud_compute_lv_group0", &layout, &BindGroupEntries::sequential((tb, cb, &nb, ns, &ne, a, b)))
                }
                None => {
                    let layout = cache.get_bind_group_layout(&pl.compute_trace_layout);
                    device.create_bind_group("mirror_cloud_compute_group0", &layout, &BindGroupEntries::sequential((tb, cb, &nb, ns, &ne)))
                }
            };
            buf.compute_group0 = Some((key, group));
        }
        let depth_view = prepass_depth.unwrap_or(&depth_dummy);
        let out_key: MirrorComputeOutGroupKey = (pb.id(), depth_view.id(), image.texture_view.id());
        if buf.compute_group1.as_ref().is_none_or(|(k, _)| *k != out_key) {
            let Some(p_binding) = buf.params.binding() else { return };
            let layout = cache.get_bind_group_layout(&compute_out_layout);
            let group = device.create_bind_group(
                "mirror_cloud_compute_group1",
                &layout,
                &BindGroupEntries::sequential((p_binding, depth_view, &image.texture_view)),
            );
            buf.compute_group1 = Some((out_key, group));
        }
        MirrorPassMode::Compute {
            pipeline,
            group0: buf.compute_group0.as_ref().unwrap().1.clone(),
            group1: buf.compute_group1.as_ref().unwrap().1.clone(),
            dispatch,
        }
    } else {
        let Some((layout, pipeline, group1, group2)) = frag_fallback else { return };
        if buf.group.as_ref().is_none_or(|(k, _)| *k != key) {
            let layout = cache.get_bind_group_layout(&layout);
            let (Some(tb), Some(cb)) = (buf.trace.binding(), buf.clouds.binding()) else { return };
            let group = match &lv_levels {
                Some([a, b]) => device.create_bind_group("mirror_cloud_trace", &layout, &BindGroupEntries::sequential((tb, cb, &nb, ns, &ne, a, b))),
                None => device.create_bind_group("mirror_cloud_trace", &layout, &BindGroupEntries::sequential((tb, cb, &nb, ns, &ne))),
            };
            buf.group = Some((key, group));
        }
        MirrorPassMode::Fragment {
            far: image.texture_view.clone(),
            pipeline,
            group: buf.group.as_ref().unwrap().1.clone(),
            group1,
            group2,
            scissor: drawn_scissor,
        }
    };
    mirror.cache = Some(next_key);
    commands.entity(target.view).insert(MirrorPass {
        image: target.image,
        mode,
    });
}

fn draw(view: ViewQuery<&MirrorPass>, mut frame: ResMut<MirrorFrame>, mut ctx: RenderContext) {
    let p = view.into_inner();
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "nvf_mirror_clouds");
    match &p.mode {
        MirrorPassMode::Compute { pipeline, group0, group1, dispatch } => {
            if dispatch.x > 0 && dispatch.y > 0 {
                let mut pass = ctx.command_encoder().begin_compute_pass(&ComputePassDescriptor {
                    label: Some("mirror_cloud_trace_compute"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group0, &[]);
                pass.set_bind_group(1, group1, &[]);
                pass.dispatch_workgroups(dispatch.x, dispatch.y, 1);
            }
        }
        MirrorPassMode::Fragment { far, pipeline, group, group1, group2, scissor } => {
            fullscreen_pass_with_groups_ext(
                &mut ctx,
                "mirror_cloud_trace",
                &[(far, CLEAR_LIGHT)],
                Some((pipeline, group, group1.as_ref(), group2.as_ref())),
                Some(*scissor),
            );
        }
    }
    span.end(ctx.command_encoder());
    frame.written = Some(p.image);
}

fn report(frame: Res<MirrorFrame>) {
    if let Some(ready) = &frame.ready {
        *ready.lock().unwrap_or_else(|e| e.into_inner()) = frame.written;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilted_mirror_rays_reach_clouds_outside_the_main_view() {
        let water_y = 30.0;
        let eye = Transform::from_xyz(100.0, 110.0, -220.0).with_rotation(
            Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-20f32.to_radians()),
        );
        let reflect = Mat4::from_translation(Vec3::Y * (2.0 * water_y)) * Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let virtual_eye = GlobalTransform::from(Transform::from_matrix(reflect * eye.to_matrix()));
        let lens = PerspectiveProjection { fov: 70f32.to_radians(), aspect_ratio: 16.0 / 9.0, near: 5.0, ..default() };
        let oblique = PerspectiveProjection {
            near_clip_plane: (eye.rotation.inverse() * Vec3::NEG_Y).extend(water_y - 1.0 - eye.translation.y),
            ..lens.clone()
        };
        let (world_from_view, clip_from_view) = mirror_trace_matrices(&virtual_eye, &oblique);
        let trace = prepared_trace_uniform(world_from_view, clip_from_view, UVec2::new(160, 90), 0, MediumMode::Reference, 1);
        assert_eq!(trace.origin.truncate(), Vec3::new(100.0, -50.0, -220.0));
        let main_clip = Projection::Perspective(lens.clone()).get_clip_from_view() * eye.to_matrix().inverse();
        let half_height = (0.5 * lens.fov).tan();
        for ndc in [Vec2::ZERO, Vec2::new(0.65, -0.7), Vec2::new(-0.55, 0.9)] {
            let incident = eye.rotation * Vec3::new(ndc.x * lens.aspect_ratio * half_height, ndc.y * half_height, -1.0).normalize();
            let expected = Vec3::new(incident.x, -incident.y, incident.z);
            // medium_trace.wesl's medium_ray_dir, starting at the pixel's NDC.
            let point = trace.world_from_clip * Vec4::new(ndc.x, ndc.y, 1.0, 1.0);
            let actual = (point.truncate() / point.w).normalize();
            assert!(actual.dot(expected) > 0.99999, "{ndc}: {actual} against {expected}");
            if ndc.y <= 0.0 {
                let cloud = trace.origin.truncate() + 100_000.0 * actual;
                let seen = main_clip * cloud.extend(1.0);
                assert!(cloud.y > eye.translation.y && seen.w > 0.0 && seen.y > seen.w, "{ndc}: cloud above the main frame");
            }
        }
    }

    #[test]
    fn water_ndc_bounds_map_to_top_down_mirror_scissor() {
        let size = UVec2::new(256, 102);
        assert_eq!(ndc_bounds_to_scissor(None, size), [0, 0, 256, 102]);
        // Water in bottom-right quadrant: NDC x in [0, 1], y in [-1, 0].
        // With ±0.10 margin: x in [-0.1, 1.0], y in [-1.0, 0.1].
        let [x, y, w, h] = ndc_bounds_to_scissor(Some((Vec2::new(0.0, -1.0), Vec2::new(1.0, 0.0))), size);
        assert!(x < 128 && x + w == 256);
        // Bottom half of framebuffer corresponds to larger y (top-down V = 0.5 - 0.5*ndc.y).
        assert!(y < 51 && y + h == 102);
        assert!(w > 0 && h > 0);
        assert!(scissor_contains([0, 0, 256, 102], [x, y, w, h]));
        assert!(!scissor_contains([x, y, w, h], [0, 0, 256, 102]));
    }

    #[test]
    fn mirror_lightvol_window_shifts_nodes_and_checks_guard_bounds() {
        let base = LightVolumeWindow {
            near: Vec4::new(32.0, 32.0, 100.0, 50.0),
            far: Vec4::new(32.0, 32.0, 1000.0, 100.0),
            size: Vec4::new(64.0, 64.0, 16.0, 16.0),
            cam: Vec4::new(500.0, 100.0, -300.0, 1.0),
            floor: Vec4::new(1000.0, 2.0, 1.0, 1.0),
        };
        let reader_xz = Vec2::new(500.0, -300.0);
        // Normal camera movement shifts both levels proportionally to their spacing.
        let shifted = shift_lightvol_window(base, reader_xz, reader_xz + Vec2::new(250.0, -150.0)).unwrap();
        assert!((shifted.near.x - 34.5).abs() < 1e-5);
        assert!((shifted.near.y - 30.5).abs() < 1e-5);
        assert!((shifted.far.x - 32.25).abs() < 1e-5);
        assert!((shifted.far.y - 31.85).abs() < 1e-5);
        assert_eq!((shifted.floor.z, shifted.floor.w), (1.0, 1.0));

        // Displacement past near guard drops near level while keeping far level valid.
        let far_only = shift_lightvol_window(base, reader_xz, reader_xz + Vec2::new(3500.0, 0.0)).unwrap();
        assert_eq!(far_only.floor.z, 0.0);
        assert_eq!(far_only.near, Vec4::ZERO);
        assert_eq!(far_only.floor.w, 1.0);
        assert!((far_only.far.x - 35.5).abs() < 1e-5);

        // Teleport outside both levels returns None (falls back to legacy mirror shader).
        assert!(shift_lightvol_window(base, reader_xz, reader_xz + Vec2::new(50_000.0, 0.0)).is_none());
    }

    #[test]
    fn mirror_compute_shader_validates_and_padded_scissor_holds_across_pan() {
        // 1. ±0.14 drawn scissor contains a ±0.10 required scissor shifted by 0.03 NDC during a pan.
        let size = UVec2::new(256, 102);
        let bounds0 = Some((Vec2::new(-0.4, -0.8), Vec2::new(0.4, 0.0)));
        let bounds1 = Some((Vec2::new(-0.37, -0.78), Vec2::new(0.43, 0.02)));
        let drawn0 = ndc_bounds_to_scissor_with_margin(bounds0, size, MIRROR_DRAWN_NDC_MARGIN);
        let req0 = ndc_bounds_to_scissor_with_margin(bounds0, size, MIRROR_REQUIRED_NDC_MARGIN);
        let req1 = ndc_bounds_to_scissor_with_margin(bounds1, size, MIRROR_REQUIRED_NDC_MARGIN);
        assert!(scissor_contains(drawn0, req0));
        assert!(scissor_contains(drawn0, req1), "padded ±0.14 drawn scissor must absorb 1-2 deg pan shift");
        assert!(!scissor_contains(req0, req1), "unpadded ±0.10 scissor would have invalidated odd-frame reuse");

        // 2. Oblique depth cutoff strictly separates foreground hills/buildings from sky dome.
        let water_y = 30.0;
        let eye = Transform::from_xyz(100.0, 110.0, -220.0).with_rotation(
            Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-12f32.to_radians()),
        );
        let lens = PerspectiveProjection { fov: 70f32.to_radians(), aspect_ratio: 16.0 / 9.0, near: 5.0, ..default() };
        let oblique = PerspectiveProjection {
            near_clip_plane: (eye.rotation.inverse() * Vec3::NEG_Y).extend(water_y - 1.0 - eye.translation.y),
            ..lens.clone()
        };
        let depth_clip_from_view = Projection::Perspective(oblique).get_clip_from_view();
        let un_oblique = Projection::Perspective(lens).get_clip_from_view();
        let inv_p00 = 1.0 / un_oblique.x_axis.x;
        let inv_p11 = 1.0 / un_oblique.y_axis.y;
        let r_sky = 0.75 * crate::sky::SKY_DEPTH_FROM;
        let ndc = Vec2::new(0.1, -0.2);
        let ray_view = Vec3::new(ndc.x * inv_p00, ndc.y * inv_p11, -1.0).normalize();
        let depth_at = |r: f32| {
            let clip = depth_clip_from_view * (ray_view * r).extend(1.0);
            clip.z / clip.w
        };
        let cutoff = depth_at(r_sky).max(1e-6);
        assert!(depth_at(5_000.0) > cutoff, "near reflected hill must exceed oblique sky cutoff");
        assert!(depth_at(60_000.0) > cutoff, "mid reflected mountain must exceed oblique sky cutoff");
        assert!(depth_at(175_000.0) < cutoff, "sky dome must stay below oblique sky cutoff");
        assert!(0.0 < cutoff, "cleared sky depth 0.0 must stay below oblique sky cutoff");

        // 3. Naga validation of MIRROR_TRACE_COMPUTE_SRC in both legacy and LIGHT_VOLUME variants.
        let light = include_str!("../volumetric_clouds_light.wesl").replace("\r\n", "\n");
        let march_raw = include_str!("../volumetric_clouds_march.wesl")
            .replace("\r\n", "\n")
            .lines()
            .filter(|l| !l.starts_with("import "))
            .collect::<Vec<_>>()
            .join("\n");
        let body = MIRROR_TRACE_COMPUTE_SRC
            .replace("\r\n", "\n")
            .lines()
            .filter(|l| !l.starts_with("import "))
            .collect::<Vec<_>>()
            .join("\n");
        for light_volume in [false, true] {
            let march = crate::volumetric_clouds_lightvol::lv_resolve_variant(&march_raw, light_volume, false);
            let wgsl = format!("{light}\n{march}\n{body}");
            let module = wgpu::naga::front::wgsl::parse_str(&wgsl).unwrap_or_else(|e| {
                panic!("mirror compute WGSL parse failed (light_volume={light_volume}): {}", e.emit_to_string(&wgsl))
            });
            wgpu::naga::valid::Validator::new(
                wgpu::naga::valid::ValidationFlags::all(),
                wgpu::naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("mirror compute WGSL validation failed (light_volume={light_volume}): {e:?}"));
            let entry = module
                .entry_points
                .iter()
                .find(|e| e.name == "medium_trace_mirror_compute")
                .expect("mirror compute entry point");
            assert_eq!(entry.stage, wgpu::naga::ShaderStage::Compute);
            assert_eq!(entry.workgroup_size, [8, 8, 1]);
        }
    }

    #[test]
    fn mirror_scissor_dispatch_bounds_and_cadence_reuse() {
        assert_eq!(mirror_dispatch_bounds([0, 0, 0, 10]), None);
        assert_eq!(mirror_dispatch_bounds([0, 0, 10, 0]), None);
        assert_eq!(
            mirror_dispatch_bounds([0, 0, 256, 144]),
            Some((UVec2::new(0, 0), UVec2::new(32, 18)))
        );
        let (origin, dispatch) = mirror_dispatch_bounds([13, 96, 118, 28]).unwrap();
        assert_eq!(origin, UVec2::new(8, 96));
        assert_eq!(dispatch, UVec2::new(16, 4));
        assert!(origin.x <= 13 && origin.x + dispatch.x * 8 >= 13 + 118);
        assert!(origin.y <= 96 && origin.y + dispatch.y * 8 >= 96 + 28);

        // Erosion-phase micro-shifts stay in the same quantized step while coarse drift advances.
        let base_phase = Vec4::new(0.251, 0.501, 0.126, 0.251);
        assert_eq!(
            quantize_cloud_step(base_phase),
            quantize_cloud_step(base_phase + Vec4::new(0.0, 0.0, 0.015, 0.015))
        );
        assert_ne!(
            quantize_cloud_step(base_phase),
            quantize_cloud_step(base_phase + Vec4::new(0.0, 0.0, 0.07, 0.0))
        );
        assert_ne!(
            quantize_cloud_step(base_phase),
            quantize_cloud_step(base_phase + Vec4::new(0.02, 0.0, 0.0, 0.0))
        );

        let base_key = MirrorTraceKey {
            image: AssetId::default(),
            size: UVec2::new(256, 144),
            world_from_view: Mat4::IDENTITY,
            clip_from_view: Mat4::IDENTITY,
            water_above: 10.0,
            sun_dir: Vec3::Y,
            cloud_step: quantize_cloud_step(base_phase),
            has_light_volume: true,
            scale_w: 1.0,
            slab: Vec4::ONE,
            field: Vec4::ONE,
            families: Vec4::ONE,
            light: Vec4::ONE,
            lupper: Vec4::ONE,
            llower: Vec4::ONE,
            drawn_scissor: [0, 80, 256, 64],
            required_scissor: [8, 88, 240, 48],
            drawn_frame: 100,
        };
        // Stationary: reuse up to 11 frames after drawn_frame, refresh on 12th.
        assert!(can_reuse_mirror(&base_key, &base_key, 111));
        assert!(!can_reuse_mirror(&base_key, &base_key, 112));

        // Gentle motion (<0.85 deg, <20 units): reuse 2 of 3 frames.
        let mut gentle = base_key;
        gentle.world_from_view = Mat4::from_rotation_y(0.4f32.to_radians());
        assert!(can_reuse_mirror(&base_key, &gentle, 102));
        assert!(!can_reuse_mirror(&base_key, &gentle, 103));

        // Moderate pan (<2.2 deg, <48 units): reuse 1 of 2 frames.
        let mut moderate = base_key;
        moderate.world_from_view = Mat4::from_rotation_y(1.5f32.to_radians());
        assert!(can_reuse_mirror(&base_key, &moderate, 101));
        assert!(!can_reuse_mirror(&base_key, &moderate, 102));

        // Out-of-scissor required rect always invalidates reuse even when stationary.
        let mut outside = base_key;
        outside.required_scissor = [0, 72, 256, 64];
        assert!(!can_reuse_mirror(&base_key, &outside, 101));
    }
}
