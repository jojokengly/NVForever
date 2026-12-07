// Screen-space ambient occlusion from the depth prepass (ssao.rs; enhanced graphics,
// docs/design/graphics-enhanced.md §3.1): ground-truth ambient occlusion (Jimenez, Wu,
// Pesce, Jarabo, "Practical Real-Time Strategies for Accurate Indirect Occlusion", SIGGRAPH
// 2016 course; `gtao_visibility`).
//
// Passes:
// - `resolve_depth` (MSAA only): copies sample 0 to a single-sampled depth target.
// - `downsample_depth_0` / `downsample_depth_mip`: builds a 3-mip half/quarter/eighth-res
//   reverse-Z depth pyramid (`R32Float`) using the 2nd-smallest depth in each 2 x 2 block so
//   outer horizon steps stay cache-friendly without dilating thin 1-pixel foliage into dark
//   halos or inventing phantom mid-air depths across edges.
// - `occlusion` (half resolution): evaluates GTAO at pixel 2q using full-res depth for inner
//   contact steps (< 8 px) and pyramid mips for outer steps, writing (openness, min(dist, SKY)).
// - `denoise` (half resolution, lighting placement): symmetric plane/distance-aware filter
//   centred on 2q that preserves exact 4 x 4 Bayer phase cancellation.
// - `apply` / `multiply` (picture placement fallback): full-resolution denoise + multiply.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import nvf_assets::first_person_depth::FIRST_PERSON_DEPTH_SHARE;

struct Ao {
    // x: radius (game units), y: strength, z: the projection's near plane, w: the
    // distance (game units) beyond which the effect has faded out.
    params: vec4<f32>,
    // x, y: the projection's x and y scale (clip_from_view[0][0], [1][1]); z: the
    // largest radius on the screen (a share of the height); w: the distance where the fade starts.
    proj: vec4<f32>,
    // x, y: the size the depth prepass was drawn at; z, w: the picture's size. They differ
    // under an upscaler's expanded depth (`NVF_AO_BEFORE_FSR=0`); all 1 otherwise.
    render_scale: vec4<f32>,
    // x, y: the size of the picture the passes cover, from the top left of the depth
    // texture: the render size under a temporal upscaler; 0 for the depth texture's whole size.
    area: vec4<f32>,
    // x: unused (0); y: 1 to show the factor alone as grey (debug switch NVF_PLAY_DEBUG_AO);
    // z: 1 when the occlusion is asked for in the lighting (ssao.rs; not read here); w: level.
    mode: vec4<f32>,
    // x: slice directions (0: SLICES), y: depth samples on each side of a slice (0: STEPS),
    // z: VARIANT_* flags (VARIANT_SOFT, VARIANT_THIN), w: 0 for the static pattern, else 1 + frame in 0..15.
    variant: vec4<f32>,
    // View-space world-up direction (xyz) and macro sky-visibility strength (w: 0 off).
    up_view: vec4<f32>,
    // View-space direction toward primary shadow-casting light (xyz) and sun contact strength (w: 0..1).
    sun_view: vec4<f32>,
    // Camera world-space right basis (xyz); w = 1 when Physical GTAO bent normals are enabled.
    cam_right_world: vec4<f32>,
    // Camera world-space up basis (xyz); w unused.
    cam_up_world: vec4<f32>,
}

@if(MULTISAMPLED) @group(0) @binding(0) var depth: texture_depth_multisampled_2d;
@if(!MULTISAMPLED) @group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var<uniform> ao: Ao;
// `apply` only.
@group(0) @binding(2) var screen: texture_2d<f32>;
@group(0) @binding(3) var screen_sampler: sampler;
// Half resolution: r how open, g the distance (game units).
@group(0) @binding(4) var openness: texture_2d<f32>;
// Half/quarter/eighth-resolution reverse-Z depth pyramid (`R32Float`), used by
// `occlusion` (all mips) and `downsample_depth_mip` (source mip view).
@group(0) @binding(5) var depth_pyramid: texture_2d<f32>;
// Single-dispatch 3-mip compute depth pyramid outputs (`downsample_depth_pyramid_compute`).
@group(0) @binding(6) var pyramid_mip0: texture_storage_2d<r32float, write>;
@group(0) @binding(7) var pyramid_mip1: texture_storage_2d<r32float, write>;
@group(0) @binding(8) var pyramid_mip2: texture_storage_2d<r32float, write>;

var<workgroup> wg_m0: array<array<f32, 8>, 8>;
var<workgroup> wg_m1: array<array<f32, 4>, 4>;

// Half resolution world-space bent normal (xyz in [-1, 1], w confidence in [0, 1]),
// used by Physical MRT `denoise_bent` and `denoise_wide_bent`.
@group(0) @binding(9) var bent_in: texture_2d<f32>;

struct OcclusionBentOut {
    @location(0) ao: vec4<f32>,
    @location(1) bent: vec4<f32>,
}

fn view_dir_to_world(d: vec3<f32>) -> vec3<f32> {
    let right = ao.cam_right_world.xyz;
    let up = ao.cam_up_world.xyz;
    let back = cross(right, up);
    let w = d.x * right + d.y * up + d.z * back;
    let len2 = dot(w, w);
    return select(vec3(0.0, 1.0, 0.0), w * inverseSqrt(len2), len2 > 1e-8);
}

// The distance written for depth 0, and the most any texel holds: half floats end at
// 65,504, and the sky dome lies in the depth prepass at 175,000 units or more. Far beyond
// the fade, so nothing compares against it but other far texels.
const SKY: f32 = 60000.0;

// What `occlusion` and `denoise` write: how open, and the distance held to SKY, plus neutral
// sky-vis (1) and sun-contact (1).
fn texel(open: f32, dist: f32) -> vec4<f32> {
    return vec4(open, min(dist, SKY), 1.0, 1.0);
}

const PI: f32 = 3.14159265;
const HALF_PI: f32 = 1.57079633;

// Ground-truth ambient occlusion constants (ssao.rs `GTAO_SLICES`/`GTAO_STEPS` mirror the
// first two; a test keeps them the same).
const SLICES: i32 = 2;
const STEPS: i32 = 4;
// Depth bias along the view vector (share of view distance, capped at a share of the
// occlusion radius): keeps a flat surface from occluding itself without capping sample
// cosines at 1 - bias, which blinded near-side occlusion on grazing floors below 14 deg
// [design: engineering choice, both values].
const DEPTH_BIAS: f32 = 0.0015;
const DEPTH_BIAS_MAX_RATIO: f32 = 0.05;
// Reverse-Z threshold above which depth holds squeezed first-person shapes
// (nvf_assets first_person_depth.wesl).
const FIRST_PERSON_THRESHOLD: f32 = 1.0 - FIRST_PERSON_DEPTH_SHARE;
// A neighbouring depth further than this share of the pixel's own depth is a depth edge,
// not the pixel's surface (`normal_at`, `depth_gradient`) [design: engineering choice].
const STEP_REJECT_RATIO: f32 = 0.2;
// An occluder counts fully within this share of the squared radius (half the radius) and
// not at all at the radius [engineering choice].
const FALLOFF_START: f32 = 0.25;
// The denoise keeps texels within this share of the distance (plus one unit) of the
// distance this pixel's plane has at them [engineering choice].
const DENOISE_TOLERANCE: f32 = 0.03;
// Where the plane-aware weights sum below PLANE_WEIGHT_FEW (depth with no plane: bushes,
// grass) the denoise blends smoothly to the tighter distance-only fallback
// (`FALLBACK_TOLERANCE`) [engineering choice].
const PLANE_WEIGHT_FEW: f32 = 1.0;
const PLANE_WEIGHT_BLEND: f32 = 2.0;
const FALLBACK_TOLERANCE: f32 = 0.05;

// `soft`: where few texels lie on the pixel's plane, the result is pulled towards the plain
// mean of the texels within SOFT_TOLERANCE of the pixel's distance (every turn of the 4 x 4
// pattern once, at whatever depth), by up to SOFT_PULL. Part of the lighting's default
// (ssao.rs `LIGHTING_VARIANT`; ssao.rs mirrors this value).
const VARIANT_SOFT: u32 = 4u;
// How plane-less the neighbourhood is, from the plane-aware weights of the 16 texels: 1 at
// or below SPARSE_FULL (where the weights have gone over to the distance's fallback
// wholly), 0 from SPARSE_NONE (half the texels on the plane). A leaf card is a plane of
// its own, so a pixel on one often has three to six texels on its plane.
const SPARSE_FULL: f32 = 3.0;
const SPARSE_NONE: f32 = 8.0;
const SOFT_TOLERANCE: f32 = 0.5;
const SOFT_PULL: f32 = 0.75;
// `thin` occluder flag (`Ao.variant.z`; ssao.rs mirrors this value).
const VARIANT_THIN: u32 = 8u;
const THIN_DECAY: f32 = 0.25;

// Where the 4 x 4 sample pattern lies this frame: shifted each frame while a temporal
// anti-aliasing method or upscaler is actively jittering (`ssao.rs` / `upscaler/prep.rs`).
fn frame_shift() -> vec2<i32> {
    let f = i32(ao.variant.w);
    if f == 0 {
        return vec2(0);
    }
    let k = ((f - 1) * 5 + 3) & 15;
    return vec2(k & 3, k >> 2u);
}

fn dims() -> vec2<i32> {
    if ao.area.x > 0.0 {
        return vec2<i32>(ao.area.xy);
    }
    return vec2<i32>(textureDimensions(depth));
}

// Whether a raw reverse-Z depth value belongs to a squeezed first-person shape.
fn is_first_person_depth(raw: f32) -> bool {
    return raw > FIRST_PERSON_THRESHOLD;
}

// The depth prepass's value at a pixel (reverse z: 0 is the far plane, the sky).
// First-person shapes (squeezed into [1 - FIRST_PERSON_DEPTH_SHARE, 1]) are excluded
// (returned as 0) so the player's weapon and arms neither receive nor cast world AO.
fn depth_at_clamped(p: vec2<i32>, max_px: vec2<i32>) -> f32 {
    let raw = textureLoad(depth, clamp(p, vec2(0), max_px), 0);
    if raw <= 0.0 || is_first_person_depth(raw) {
        return 0.0;
    }
    return raw;
}

fn depth_at(p: vec2<i32>) -> f32 {
    return depth_at_clamped(p, dims() - 1);
}

// Second-smallest of four values (branchless 4-element sorting network) [engineering
// choice, #5170]: in reverse-Z, selects an actual surface depth from the 2 x 2 block
// (avoiding mid-air depth averages across silhouettes) while dropping any single nearest
// 1-pixel outlier so thin foliage does not dilate into coarser pyramid mips.
fn second_smallest(a: f32, b: f32, c: f32, d: f32) -> f32 {
    let lo0 = min(a, b);
    let hi0 = max(a, b);
    let lo1 = min(c, d);
    let hi1 = max(c, d);
    return min(max(lo0, lo1), min(hi0, hi1));
}

// Mip 0 of `depth_pyramid` (half resolution): downsamples the full-resolution depth prepass.
@fragment
fn downsample_depth_0(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(floor(in.position.xy)) * 2;
    let d00 = depth_at(p);
    let d10 = depth_at(p + vec2(1, 0));
    let d01 = depth_at(p + vec2(0, 1));
    let d11 = depth_at(p + vec2(1, 1));
    return vec4(second_smallest(d00, d10, d01, d11), 0.0, 0.0, 0.0);
}

// Coarser mips of `depth_pyramid` (quarter, eighth resolution): downsamples the previous mip.
@fragment
fn downsample_depth_mip(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let src_max = vec2<i32>(textureDimensions(depth_pyramid, 0)) - 1;
    let p = vec2<i32>(floor(in.position.xy)) * 2;
    let d00 = textureLoad(depth_pyramid, clamp(p, vec2(0), src_max), 0).r;
    let d10 = textureLoad(depth_pyramid, clamp(p + vec2(1, 0), vec2(0), src_max), 0).r;
    let d01 = textureLoad(depth_pyramid, clamp(p + vec2(0, 1), vec2(0), src_max), 0).r;
    let d11 = textureLoad(depth_pyramid, clamp(p + vec2(1, 1), vec2(0), src_max), 0).r;
    return vec4(second_smallest(d00, d10, d01, d11), 0.0, 0.0, 0.0);
}

// Single-pass 8x8 workgroup compute reduction producing mip 0 (half), mip 1 (quarter), and
// mip 2 (eighth) of `depth_pyramid` bit-identically to the 3 raster passes.
@compute @workgroup_size(8, 8, 1)
fn downsample_depth_pyramid_compute(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) local_id: vec3<u32>,
    @builtin(global_invocation_id) gid: vec3<u32>,
) {
    let full_max = dims() - vec2<i32>(1);
    let mip0_size = vec2<i32>(textureDimensions(pyramid_mip0));
    let mip1_size = vec2<i32>(textureDimensions(pyramid_mip1));
    let mip2_size = vec2<i32>(textureDimensions(pyramid_mip2));

    let lx = local_id.x;
    let ly = local_id.y;

    // Level 0 (half resolution): 8x8 threads -> 8x8 mip 0 texels.
    let p0 = vec2<i32>(gid.xy);
    var m0 = 0.0;
    if p0.x < mip0_size.x && p0.y < mip0_size.y {
        let base = p0 * 2;
        let d00 = depth_at_clamped(base, full_max);
        let d10 = depth_at_clamped(base + vec2<i32>(1, 0), full_max);
        let d01 = depth_at_clamped(base + vec2<i32>(0, 1), full_max);
        let d11 = depth_at_clamped(base + vec2<i32>(1, 1), full_max);
        m0 = second_smallest(d00, d10, d01, d11);
        textureStore(pyramid_mip0, p0, vec4<f32>(m0, 0.0, 0.0, 0.0));
    }
    wg_m0[ly][lx] = m0;
    workgroupBarrier();

    // Level 1 (quarter resolution): 4x4 threads -> 4x4 mip 1 texels.
    if lx < 4u && ly < 4u {
        let p1 = vec2<i32>(wg.xy * 4u + vec2<u32>(lx, ly));
        var m1 = 0.0;
        if p1.x < mip1_size.x && p1.y < mip1_size.y {
            let sx0 = 2u * lx;
            let sx1 = select(sx0, sx0 + 1u, (2 * p1.x + 1) < mip0_size.x);
            let sy0 = 2u * ly;
            let sy1 = select(sy0, sy0 + 1u, (2 * p1.y + 1) < mip0_size.y);
            m1 = second_smallest(
                wg_m0[sy0][sx0],
                wg_m0[sy0][sx1],
                wg_m0[sy1][sx0],
                wg_m0[sy1][sx1],
            );
            textureStore(pyramid_mip1, p1, vec4<f32>(m1, 0.0, 0.0, 0.0));
        }
        wg_m1[ly][lx] = m1;
    }
    workgroupBarrier();

    // Level 2 (eighth resolution): 2x2 threads -> 2x2 mip 2 texels.
    if lx < 2u && ly < 2u {
        let p2 = vec2<i32>(wg.xy * 2u + vec2<u32>(lx, ly));
        if p2.x < mip2_size.x && p2.y < mip2_size.y {
            let sx0 = 2u * lx;
            let sx1 = select(sx0, sx0 + 1u, (2 * p2.x + 1) < mip1_size.x);
            let sy0 = 2u * ly;
            let sy1 = select(sy0, sy0 + 1u, (2 * p2.y + 1) < mip1_size.y);
            let m2 = second_smallest(
                wg_m1[sy0][sx0],
                wg_m1[sy0][sx1],
                wg_m1[sy1][sx0],
                wg_m1[sy1][sx1],
            );
            textureStore(pyramid_mip2, p2, vec4<f32>(m2, 0.0, 0.0, 0.0));
        }
    }
}

fn is_first_person(raw_d: f32) -> bool {
    return raw_d > 1.0 - FIRST_PERSON_DEPTH_SHARE;
}

// Raw depth prepass sample without unsqueezing first-person depth (0 is sky).
fn raw_depth_at_clamped(p: vec2<i32>, max_px: vec2<i32>) -> f32 {
    let q = clamp(p, vec2(0), max_px);
    return textureLoad(depth, q, 0);
}

fn raw_depth_at(p: vec2<i32>) -> f32 {
    return raw_depth_at_clamped(p, dims() - 1);
}

// Project a view-space position back to screen pixels (y down).
fn project_view(v: vec3<f32>, size: vec2<f32>) -> vec2<f32> {
    let inv_z = 1.0 / max(-v.z, 1e-4);
    let ndc = vec2(v.x * ao.proj.x * inv_z, v.y * ao.proj.y * inv_z);
    return vec2((ndc.x * 0.5 + 0.5) * size.x, (0.5 - ndc.y * 0.5) * size.y);
}

// 2x2 ordered pattern for sun contact shadow step jitter (0..1).
fn pattern_2x2(p: vec2<i32>) -> f32 {
    var b = array<f32, 4>(0.125, 0.625, 0.875, 0.375);
    return b[(p.y & 1) * 2 + (p.x & 1)];
}

// The view-space position of pixel `p` at depth value `d` (reverse infinite z:
// distance = near / d), looking down -z.
fn view_pos_sized(p: vec2<f32>, d: f32, size: vec2<f32>) -> vec3<f32> {
    let ndc = vec2(p.x / size.x * 2.0 - 1.0, 1.0 - p.y / size.y * 2.0);
    let z = ao.params.z / max(d, 1e-7);
    return vec3(ndc.x * z / ao.proj.x, ndc.y * z / ao.proj.y, -z);
}

fn view_pos_fast(p: vec2<f32>, d: f32, inv_size: vec2<f32>, inv_proj: vec2<f32>) -> vec3<f32> {
    let uv = p * inv_size;
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let z = ao.params.z / max(d, 1e-7);
    return vec3(ndc * z * inv_proj, -z);
}

fn view_pos(p: vec2<f32>, d: f32) -> vec3<f32> {
    return view_pos_sized(p, d, vec2<f32>(dims()));
}

// The texel of the depth as drawn that the pixel centred at `p` shows; without expanded
// upscaled depth, the pixel itself.
fn drawn_texel(p: vec2<f32>) -> vec2<f32> {
    return floor(p * ao.render_scale.xy / ao.render_scale.zw);
}

// The centre of drawn texel `t`, in pixels of the picture.
fn texel_centre(t: vec2<f32>) -> vec2<f32> {
    return (t + 0.5) * ao.render_scale.zw / ao.render_scale.xy;
}

// The depth value at drawn texel `t`, read at a pixel that shows it.
fn texel_depth_clamped(t: vec2<f32>, max_px: vec2<i32>) -> f32 {
    return depth_at_clamped(vec2<i32>(floor(texel_centre(t))), max_px);
}

fn texel_depth(t: vec2<f32>) -> f32 {
    return depth_at(vec2<i32>(floor(texel_centre(t))));
}

// The maximum valid drawn-texel index along each axis.
fn drawn_max() -> vec2<f32> {
    return max(floor(vec2<f32>(dims()) * ao.render_scale.xy / ao.render_scale.zw) - 1.0, vec2(0.0));
}

// The depth value at drawn texel `t`, or 0 when `t` lies outside the drawn viewport.
fn texel_depth_checked(t: vec2<f32>, max_t: vec2<f32>) -> f32 {
    if any(t < vec2(0.0)) || any(t > max_t) {
        return 0.0;
    }
    return texel_depth(t);
}

// Precomputed depth-pyramid metadata hoisted once per pixel in `occlusion`.
struct PyramidMeta {
    enabled: u32,
    mips: i32,
    mip0: vec2<i32>,
    mip1: vec2<i32>,
    mip2: vec2<i32>,
}

// Precomputed per-slice view-plane basis shared between `gtao_visibility` and
// `macro_sky_visibility` when `frame_shift() == (0, 0)`.
struct SliceGeom {
    dir: vec2<f32>,
    tangent: vec3<f32>,
    np_len: f32,
    gamma: f32,
    sin_g: f32,
    cos_g: f32,
}

fn slice_geom(dir: vec2<f32>, n: vec3<f32>, v: vec3<f32>, nv: f32) -> SliceGeom {
    let along = vec3(dir.x, -dir.y, 0.0);
    let tangent = normalize(along - v * dot(along, v));
    let nt = dot(n, tangent);
    let np_len = length(vec2(nt, nv));
    let gamma = select(0.0, atan2(nt, nv), np_len > 1e-6);
    return SliceGeom(dir, tangent, np_len, gamma, sin(gamma), cos(gamma));
}

fn pyramid_mip_size(mip: i32, pyr: PyramidMeta) -> vec2<i32> {
    if mip == 1 {
        return pyr.mip0;
    } else if mip == 2 {
        return pyr.mip1;
    } else if mip == 3 {
        return pyr.mip2;
    } else if mip > 3 {
        return vec2<i32>(textureDimensions(depth_pyramid, mip - 1));
    }
    return vec2<i32>(1);
}

// The view-space normal at pixel `px`, whose depth is `d` and precomputed view position /
// unit view ray are `(p, v)`: from the valid in-bounds neighbouring texels on the side with
// the smaller reverse-Z step, falling back to facing the camera (`v`) on 1-pixel foliage
// flanked by sky or depth discontinuities.
fn normal_at(
    px: vec2<i32>,
    d: f32,
    p: vec3<f32>,
    v: vec3<f32>,
    size: vec2<f32>,
    inv_size: vec2<f32>,
    inv_proj: vec2<f32>,
    max_px: vec2<i32>,
    native_scale: bool,
) -> vec3<f32> {
    var dl = 0.0;
    var dr = 0.0;
    var du = 0.0;
    var db = 0.0;
    var t = vec2<f32>(px);
    if native_scale {
        if px.x > 0 {
            dl = depth_at_clamped(px + vec2(-1, 0), max_px);
        }
        if px.x < max_px.x {
            dr = depth_at_clamped(px + vec2(1, 0), max_px);
        }
        if px.y > 0 {
            du = depth_at_clamped(px + vec2(0, -1), max_px);
        }
        if px.y < max_px.y {
            db = depth_at_clamped(px + vec2(0, 1), max_px);
        }
    } else {
        t = drawn_texel(vec2<f32>(px) + 0.5);
        let max_t = max(floor(size * ao.render_scale.xy / ao.render_scale.zw) - 1.0, vec2(0.0));
        dl = texel_depth_checked(t - vec2(1.0, 0.0), max_t);
        dr = texel_depth_checked(t + vec2(1.0, 0.0), max_t);
        du = texel_depth_checked(t - vec2(0.0, 1.0), max_t);
        db = texel_depth_checked(t + vec2(0.0, 1.0), max_t);
    }
    let el = select(3.4e38, abs(d - dl), dl > 0.0);
    let er = select(3.4e38, abs(dr - d), dr > 0.0);
    let eu = select(3.4e38, abs(d - du), du > 0.0);
    let eb = select(3.4e38, abs(db - d), db > 0.0);
    // Reject if both neighbours on either axis are out of bounds, sky, or a large jump.
    let max_step = max(d * STEP_REJECT_RATIO, 1e-6);
    if min(el, er) > max_step || min(eu, eb) > max_step {
        return v;
    }
    var dx: vec3<f32>;
    var dy: vec3<f32>;
    if native_scale {
        let cx = t + vec2(0.5);
        dx = select(
            p - view_pos_fast(cx - vec2(1.0, 0.0), dl, inv_size, inv_proj),
            view_pos_fast(cx + vec2(1.0, 0.0), dr, inv_size, inv_proj) - p,
            er < el,
        );
        dy = select(
            p - view_pos_fast(cx - vec2(0.0, 1.0), du, inv_size, inv_proj),
            view_pos_fast(cx + vec2(0.0, 1.0), db, inv_size, inv_proj) - p,
            eb < eu,
        );
    } else {
        dx = select(
            p - view_pos_fast(texel_centre(t - vec2(1.0, 0.0)), dl, inv_size, inv_proj),
            view_pos_fast(texel_centre(t + vec2(1.0, 0.0)), dr, inv_size, inv_proj) - p,
            er < el,
        );
        dy = select(
            p - view_pos_fast(texel_centre(t - vec2(0.0, 1.0)), du, inv_size, inv_proj),
            view_pos_fast(texel_centre(t + vec2(0.0, 1.0)), db, inv_size, inv_proj) - p,
            eb < eu,
        );
    }
    let c = cross(dy, dx);
    let len2 = dot(c, c);
    if !(len2 > 1e-12) {
        return v;
    }
    var n = c * inverseSqrt(len2);
    if dot(n, v) < 0.0 {
        n = -n;
    }
    return n;
}

// The 4 x 4 ordered pattern that turns each pixel's slices (0..1).
fn pattern(p: vec2<i32>) -> f32 {
    var b = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
    let i = (p.y & 3) * 4 + (p.x & 3);
    return (b[i] + 0.5) / 16.0;
}

// The offset of the first step along each side of a slice (0..1), a permutation of `pattern`
// so turns and step offsets do not correlate within the denoise footprint.
fn step_offset(p: vec2<i32>) -> f32 {
    let k = i32(pattern(p) * 16.0);
    return (f32((k * 7 + 5) & 15) + 0.5) / 16.0;
}

@fragment
fn occlusion(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let size_i = dims();
    let max_px = size_i - 1;
    let size = vec2<f32>(size_i);
    let inv_size = 1.0 / size;
    let inv_proj = 1.0 / ao.proj.xy;
    let half = vec2<i32>(floor(in.position.xy));
    let px = half * 2;
    let d = depth_at_clamped(px, max_px);
    if d <= 0.0 {
        return texel(1.0, SKY);
    }
    let c = vec2<f32>(px) + 0.5;
    let p = view_pos_fast(c, d, inv_size, inv_proj);
    let dist = -p.z;
    let fade = 1.0 - smoothstep(ao.proj.w, ao.params.w, dist);
    if fade <= 0.0 {
        return texel(1.0, dist);
    }
    let radius = ao.params.x;
    let on_screen = min(radius * ao.proj.y * 0.5 * size.y / dist, ao.proj.z * size.y);
    if on_screen < 1.0 {
        return texel(1.0, dist);
    }
    let native_scale = ao.render_scale.x == ao.render_scale.z && ao.render_scale.y == ao.render_scale.w;
    var centre = p;
    if !native_scale {
        centre = view_pos_fast(texel_centre(drawn_texel(c)), d, inv_size, inv_proj);
    }
    let p_len = length(centre);
    let v = -centre / max(p_len, 1e-6);
    let n = normal_at(px, d, centre, v, size, inv_size, inv_proj, max_px, native_scale);
    let pyr_mips = i32(textureNumLevels(depth_pyramid));
    let pyr_max_mip = max(pyr_mips - 1, 0);
    let pyr = PyramidMeta(
        select(0u, 1u, ao.render_scale.x == ao.render_scale.z),
        pyr_mips,
        vec2<i32>(textureDimensions(depth_pyramid, 0)),
        vec2<i32>(textureDimensions(depth_pyramid, min(1, pyr_max_mip))),
        vec2<i32>(textureDimensions(depth_pyramid, min(2, pyr_max_mip))),
    );
    let slices = select(SLICES, i32(ao.variant.x), ao.variant.x > 0.5);
    let nv = dot(n, v);
    let static_shift = i32(ao.variant.w) == 0;
    let half_turn = pattern(half);
    let half_offset = step_offset(half);
    let share_two_slices = slices == 2 && static_shift;
    var shared0 = SliceGeom(vec2(1.0, 0.0), vec3(1.0, 0.0, 0.0), 0.0, 0.0, 0.0, 1.0);
    var shared1 = shared0;
    if share_two_slices {
        let phi0 = half_turn * HALF_PI;
        let dir0 = vec2(cos(phi0), sin(phi0));
        shared0 = slice_geom(dir0, n, v, nv);
        shared1 = slice_geom(vec2(-dir0.y, dir0.x), n, v, nv);
    }
    let vis = gtao_visibility(
        half, c, centre, n, p_len, v, nv, on_screen, size, inv_size, inv_proj, max_px,
        pyr, slices, static_shift, half_turn, half_offset, share_two_slices, shared0, shared1,
    );
    let open = 1.0 - ao.params.y * (1.0 - vis);
    // Never NaN nor outside 0..1 (comparisons with NaN are false; negative open clamps to 0).
    let safe = select(1.0, clamp(open, 0.0, 1.0), vis >= 0.0);
    let local_ao = mix(1.0, safe, fade);
    if ao.up_view.w <= 0.001 && ao.sun_view.w <= 0.001 {
        return texel(local_ao, dist);
    }
    var sky_vis = 1.0;
    var contact = 1.0;
    // `depth_at_clamped(px) > 0.0` above already excluded squeezed first-person depth.
    if ao.mode.x <= 0.5 {
        if ao.up_view.w > 0.001 {
            sky_vis = macro_sky_visibility(
                c, centre, n, v, nv, dist, size, inv_size, inv_proj, max_px,
                pyr, slices, half_turn, half_offset, share_two_slices, shared0, shared1,
            );
        }
        if ao.sun_view.w > 0.001 {
            contact = sun_contact_shadow(half, centre, n, dist, size, inv_size, max_px);
        }
    }
    let sky_safe = select(1.0, clamp(sky_vis, 0.0, 1.0), sky_vis >= 0.0);
    let contact_safe = select(1.0, clamp(contact, 0.0, 1.0), contact >= 0.0);
    return vec4(local_ao, min(dist, SKY), sky_safe, contact_safe);
}

// Physical lighting MRT occlusion pass: computes the exact same AO / sky-vis / sun-contact
// channels as `occlusion` while also outputting the world-space GTAO bent normal (.xyz) and
// fade confidence (.w) to attachment 1 for diffuse IBL steering.
@fragment
fn occlusion_bent(in: FullscreenVertexOutput) -> OcclusionBentOut {
    let half = vec2<i32>(floor(in.position.xy));
    let px = half * 2;
    let dims_i = dims();
    let max_px = dims_i - vec2(1);
    let d = depth_at_clamped(px, max_px);
    if d <= 0.0 {
        return OcclusionBentOut(texel(1.0, SKY), vec4(0.0));
    }
    let size = vec2<f32>(dims_i);
    let inv_size = vec2(1.0) / size;
    let inv_proj = vec2(1.0 / ao.proj.x, 1.0 / ao.proj.y);
    let native_scale = ao.render_scale.x == ao.render_scale.z && ao.render_scale.y == ao.render_scale.w;
    let c = vec2<f32>(px) + 0.5;
    let p = view_pos_fast(c, d, inv_size, inv_proj);
    let dist = -p.z;
    let fade = 1.0 - smoothstep(ao.proj.w, ao.params.w, dist);
    if fade <= 0.0 {
        return OcclusionBentOut(texel(1.0, dist), vec4(0.0));
    }
    let radius = ao.params.x;
    let on_screen = min(radius * ao.proj.y * 0.5 * size.y / dist, ao.proj.z * size.y);
    var centre = p;
    if !native_scale {
        centre = view_pos_fast(texel_centre(drawn_texel(c)), d, inv_size, inv_proj);
    }
    let p_len = length(centre);
    let v = -centre / max(p_len, 1e-6);
    let n = normal_at(px, d, centre, v, size, inv_size, inv_proj, max_px, native_scale);
    if on_screen < 1.0 {
        return OcclusionBentOut(texel(1.0, dist), vec4(view_dir_to_world(n), fade));
    }
    let pyr_mips = i32(textureNumLevels(depth_pyramid));
    let pyr_max_mip = max(pyr_mips - 1, 0);
    let pyr = PyramidMeta(
        select(0u, 1u, ao.render_scale.x == ao.render_scale.z),
        pyr_mips,
        vec2<i32>(textureDimensions(depth_pyramid, 0)),
        vec2<i32>(textureDimensions(depth_pyramid, min(1, pyr_max_mip))),
        vec2<i32>(textureDimensions(depth_pyramid, min(2, pyr_max_mip))),
    );
    let slices = select(SLICES, i32(ao.variant.x), ao.variant.x > 0.5);
    let nv = dot(n, v);
    let static_shift = i32(ao.variant.w) == 0;
    let half_turn = pattern(half);
    let half_offset = step_offset(half);
    let share_two_slices = slices == 2 && static_shift;
    var shared0 = SliceGeom(vec2(1.0, 0.0), vec3(1.0, 0.0, 0.0), 0.0, 0.0, 0.0, 1.0);
    var shared1 = shared0;
    if share_two_slices {
        let phi0 = half_turn * HALF_PI;
        let dir0 = vec2(cos(phi0), sin(phi0));
        shared0 = slice_geom(dir0, n, v, nv);
        shared1 = slice_geom(vec2(-dir0.y, dir0.x), n, v, nv);
    }
    let gtao = gtao_visibility_and_bent(
        half, c, centre, n, p_len, v, nv, on_screen, size, inv_size, inv_proj, max_px,
        pyr, slices, static_shift, half_turn, half_offset, share_two_slices, shared0, shared1,
    );
    let vis = gtao.w;
    var bent_v = gtao.xyz;
    let open = 1.0 - ao.params.y * (1.0 - vis);
    let safe = select(1.0, clamp(open, 0.0, 1.0), vis >= 0.0);
    let local_ao = mix(1.0, safe, fade);
    var sky_vis = 1.0;
    var contact = 1.0;
    if ao.up_view.w > 0.001 {
        sky_vis = macro_sky_visibility(
            c, centre, n, v, nv, dist, size, inv_size, inv_proj, max_px,
            pyr, slices, half_turn, half_offset, share_two_slices, shared0, shared1,
        );
    }
    if ao.sun_view.w > 0.001 {
        contact = sun_contact_shadow(half, centre, n, dist, size, inv_size, max_px);
    }
    let sky_safe = select(1.0, clamp(sky_vis, 0.0, 1.0), sky_vis >= 0.0);
    let contact_safe = select(1.0, clamp(contact, 0.0, 1.0), contact >= 0.0);
    // Under overhangs/porches (low macro sky visibility), bias the bent normal subtly away
    // from the occluded overhead ceiling toward the open horizon / warm ground bounce. The
    // 0.35 is a look choice of ours [design].
    if ao.up_view.w > 0.001 {
        let tilt = bent_v - ao.up_view.xyz * ((1.0 - sky_safe) * 0.35);
        let t_len2 = dot(tilt, tilt);
        if t_len2 > 1e-6 {
            bent_v = tilt * inverseSqrt(t_len2);
        }
    }
    let bent_w = view_dir_to_world(bent_v);
    return OcclusionBentOut(vec4(local_ao, min(dist, SKY), sky_safe, contact_safe), vec4(bent_w, fade));
}

// Ground-truth ambient occlusion [documented: Jimenez, Wu, Pesce, Jarabo, "Practical
// Real-Time Strategies for Accurate Indirect Occlusion", SIGGRAPH 2016 course]: cosine-
// weighted visible share of the hemisphere above `p`, normalized by the slices' unblocked
// integral so flat planes stay exactly 1 at any slice count.
fn gtao_visibility(
    half: vec2<i32>,
    c: vec2<f32>,
    p: vec3<f32>,
    n: vec3<f32>,
    p_len: f32,
    v: vec3<f32>,
    nv: f32,
    on_screen: f32,
    size: vec2<f32>,
    inv_size: vec2<f32>,
    inv_proj: vec2<f32>,
    max_px: vec2<i32>,
    pyr: PyramidMeta,
    slices: i32,
    static_shift: bool,
    half_turn: f32,
    half_offset: f32,
    share_two_slices: bool,
    shared0: SliceGeom,
    shared1: SliceGeom,
) -> f32 {
    return gtao_visibility_and_bent(
        half, c, p, n, p_len, v, nv, on_screen, size, inv_size, inv_proj, max_px,
        pyr, slices, static_shift, half_turn, half_offset, share_two_slices, shared0, shared1,
    ).w;
}

// Same GTAO horizon integral as `gtao_visibility`, also returning the view-space average
// unoccluded direction (bent normal) in `.xyz` alongside visibility in `.w`.
fn gtao_visibility_and_bent(
    half: vec2<i32>,
    c: vec2<f32>,
    p: vec3<f32>,
    n: vec3<f32>,
    p_len: f32,
    v: vec3<f32>,
    nv: f32,
    on_screen: f32,
    size: vec2<f32>,
    inv_size: vec2<f32>,
    inv_proj: vec2<f32>,
    max_px: vec2<i32>,
    pyr: PyramidMeta,
    slices: i32,
    static_shift: bool,
    half_turn: f32,
    half_offset: f32,
    share_two_slices: bool,
    shared0: SliceGeom,
    shared1: SliceGeom,
) -> vec4<f32> {
    let radius = ao.params.x;
    let bias = min(p_len * DEPTH_BIAS, radius * DEPTH_BIAS_MAX_RATIO);
    var turn = half_turn;
    var offset = half_offset;
    if !static_shift {
        let shifted = half + frame_shift();
        turn = pattern(shifted);
        offset = step_offset(shifted);
    }
    var visible = 0.0;
    var unblocked = 0.0;
    var bent_acc = vec3(0.0);
    let steps = select(STEPS, i32(ao.variant.y), ao.variant.y > 0.5);
    let thin = (u32(ao.variant.z) & VARIANT_THIN) != 0u;
    let use_pyramid = pyr.enabled != 0u;
    var dir0 = vec2(1.0, 0.0);
    if !share_two_slices {
        let phi0 = turn * PI / f32(slices);
        dir0 = vec2(cos(phi0), sin(phi0));
    }
    for (var k = 0; k < slices; k++) {
        var sg: SliceGeom;
        if share_two_slices {
            if k == 0 {
                sg = shared0;
            } else {
                sg = shared1;
            }
        } else {
            var dir: vec2<f32>;
            if k == 0 {
                dir = dir0;
            } else if slices == 2 && k == 1 {
                dir = vec2(-dir0.y, dir0.x);
            } else {
                let phi = (f32(k) + turn) * PI / f32(slices);
                dir = vec2(cos(phi), sin(phi));
            }
            sg = slice_geom(dir, n, v, nv);
        }
        let dir = sg.dir;
        let np_len = sg.np_len;
        let gamma = sg.gamma;
        let sin_g = sg.sin_g;
        let cos_g = sg.cos_g;
        var c_pos = -sin_g;
        var c_neg = sin_g;
        for (var j = 0; j < steps; j++) {
            let f = (f32(j) + offset) / f32(steps);
            let reach = 1.0 + f * f * (on_screen - 1.0);
            let mip = select(0, clamp(i32(floor(log2(max(reach * 0.25, 1.0)))), 0, pyr.mips), use_pyramid);
            let mip_size = pyramid_mip_size(mip, pyr);
            let s_pos = horizon_sample(c + dir * reach, p, v, bias, -sin_g, size, inv_size, inv_proj, max_px, radius, mip, mip_size);
            let s_neg = horizon_sample(c - dir * reach, p, v, bias, sin_g, size, inv_size, inv_proj, max_px, radius, mip, mip_size);
            if thin {
                c_pos = thin_horizon(c_pos, s_pos, -sin_g);
                c_neg = thin_horizon(c_neg, s_neg, sin_g);
            } else {
                c_pos = max(c_pos, s_pos.x);
                c_neg = max(c_neg, s_neg.x);
            }
        }
        let h_neg = max(-acos(clamp(c_neg, -1.0, 1.0)), gamma - HALF_PI);
        let h_pos = min(acos(clamp(c_pos, -1.0, 1.0)), gamma + HALF_PI);
        let slice_vis = np_len * (visible_arc(h_neg, gamma, cos_g, sin_g) + visible_arc(h_pos, gamma, cos_g, sin_g));
        visible += slice_vis;
        // The same with nothing in the way (h = gamma -/+ pi/2): cos g + g sin g.
        unblocked += np_len * (cos_g + gamma * sin_g);
        // Slice bent direction: midpoint between the two horizons in the slice plane,
        // recombined with the out-of-slice normal component (identically `n` when unoccluded),
        // the slices weighted by their visible arc (at least 0.02). Our own construction on
        // the paper's horizon angles, not its bent-normal formula [design].
        let h_mid = 0.5 * (h_neg + h_pos);
        let tangent = sg.tangent;
        let nt = dot(n, tangent);
        let n_perp = n - (nt * tangent + nv * v);
        let slice_bent = n_perp + np_len * (sin(h_mid) * tangent + cos(h_mid) * v);
        bent_acc += slice_bent * max(slice_vis, 0.02);
    }
    let b_len2 = dot(bent_acc, bent_acc);
    let bent_v = select(n, bent_acc * inverseSqrt(b_len2), b_len2 > 1e-6);
    if unblocked <= 1e-5 {
        return vec4(bent_v, 1.0);
    }
    return vec4(bent_v, clamp(visible / unblocked, 0.0, 1.0));
}

// Variant `thin`: raises `h` on higher samples and decays `h` by `sample.y` (0 for
// off-screen, sky, first-person, and out-of-radius foreground samples).
fn thin_horizon(h: f32, sample: vec2<f32>, lowest: f32) -> f32 {
    if ao.up_view.w > 0.001 || ao.sun_view.w > 0.001 {
        return select(mix(h, max(sample.x, lowest), sample.y * (0.45 / THIN_DECAY)), mix(h, sample.x, 0.36), sample.x > h);
    }
    return select(mix(h, max(sample.x, lowest), sample.y), sample.x, sample.x > h);
}

// Closed-form integral of cos(t - gamma) |sin t| from 0 to `h`.
fn visible_arc(h: f32, gamma: f32, cos_g: f32, sin_g: f32) -> f32 {
    return 0.25 * (cos_g - cos(2.0 * h - gamma) + 2.0 * h * sin_g);
}

// Horizon sample at screen position `q`: returns (horizon cosine, thin-occluder decay weight).
// Inner steps (`mip == 0`) read full-resolution depth; outer steps (`mip > 0`) read the
// half/quarter/eighth-resolution depth pyramid [engineering choice, #5170: bounds outer-step
// cache footprint while keeping contact steps at full resolution].
fn horizon_sample(q: vec2<f32>, p: vec3<f32>, v: vec3<f32>, bias: f32, lowest: f32, size: vec2<f32>, inv_size: vec2<f32>, inv_proj: vec2<f32>, max_px: vec2<i32>, radius: f32, mip: i32, mip_size: vec2<i32>) -> vec2<f32> {
    if any(q < vec2(0.0)) || any(q >= size) {
        return vec2(lowest, 0.0);
    }
    var st: vec2<f32>;
    var eff_d: f32;
    if mip > 0 {
        let level = mip - 1;
        let scale = f32(1u << u32(mip));
        let mp = clamp(vec2<i32>(floor(q / scale)), vec2(0), mip_size - 1);
        eff_d = textureLoad(depth_pyramid, mp, level).r;
        if eff_d <= 0.0 {
            return vec2(lowest, 0.0);
        }
        st = (vec2<f32>(mp) + 0.5) * scale;
    } else {
        let dq = drawn_texel(q);
        st = texel_centre(dq);
        eff_d = depth_at_clamped(vec2<i32>(floor(st)), max_px);
        if eff_d <= 0.0 {
            return vec2(lowest, 0.0);
        }
        if ao.up_view.w > 0.001 || ao.sun_view.w > 0.001 {
            let d_p = texel_depth_clamped(dq + vec2(2.0, 2.0), max_px);
            let d_n = texel_depth_clamped(dq - vec2(2.0, 2.0), max_px);
            if d_p > 0.0 {
                eff_d = min(eff_d, d_p);
            }
            if d_n > 0.0 {
                eff_d = min(eff_d, d_n);
            }
        }
    }
    var slab = 1.0;
    let raw_delta = view_pos_fast(st, eff_d, inv_size, inv_proj) - p;
    let raw_dd = dot(raw_delta, raw_delta);
    if raw_dd < 1e-8 {
        return vec2(lowest, 0.0);
    }
    if ao.up_view.w > 0.001 || ao.sun_view.w > 0.001 {
        let fwd = max(dot(raw_delta, v), 0.0);
        let lat = sqrt(max(raw_dd - fwd * fwd, 0.0));
        slab = 1.0 - smoothstep(lat * 0.9 + 6.0, lat * 1.8 + 22.0, fwd);
    }
    let delta = raw_delta - v * bias;
    let dd = dot(delta, delta);
    let dv = dot(delta, v);
    let cosine = dv * inverseSqrt(max(dd, 1e-4));
    let weight = (1.0 - smoothstep(FALLOFF_START, 1.0, raw_dd / (radius * radius))) * slab;
    let s = mix(lowest, cosine, weight);
    // Continuous thin decay: any sample strictly behind `p` (open gap past a thin leaf/post)
    // decays at full `THIN_DECAY`; foreground samples decay at `THIN_DECAY * weight`,
    // reaching 0 smoothly at/beyond `radius` so distant foreground plants never erase wall AO.
    let decay = select(THIN_DECAY * weight, THIN_DECAY, dot(raw_delta, v) < 0.0);
    return vec2(s, decay);
}

// Long-range architectural sky-visibility constants (game units; ~3.2 m world radius).
const MACRO_RADIUS: f32 = 220.0;
const MACRO_STEPS: i32 = 8;
const MACRO_HORIZON_BIAS: f32 = 0.04;
const MACRO_FALLOFF_START: f32 = 0.35;
const MACRO_FADE_START: f32 = 3200.0;
const MACRO_FADE_END: f32 = 6500.0;
const MACRO_THIN_RISE: f32 = 0.22;
const MACRO_THIN_DECAY: f32 = 0.55;

// Horizon cosine sample for `macro_sky_visibility`: ignores sky and squeezed first-person arms.
// Outer steps (`mip > 0`, reach >= 6 px) read the second-smallest depth pyramid (already twig-eroded
// and first-person-filtered) in 1 cache-resident load instead of 3 scattered full-res loads (R6-A6).
fn macro_horizon_cosine(q: vec2<f32>, p: vec3<f32>, v: vec3<f32>, lowest: f32, size: vec2<f32>, inv_size: vec2<f32>, inv_proj: vec2<f32>, max_px: vec2<i32>, radius: f32, mip: i32, mip_size: vec2<i32>) -> f32 {
    if any(q < vec2(0.0)) || any(q >= size) {
        return lowest;
    }
    var st: vec2<f32>;
    var eff_d: f32;
    if mip > 0 {
        let level = mip - 1;
        let scale = f32(1u << u32(mip));
        let mp = clamp(vec2<i32>(floor(q / scale)), vec2(0), mip_size - 1);
        eff_d = textureLoad(depth_pyramid, mp, level).r;
        if eff_d <= 0.0 {
            return lowest;
        }
        st = (vec2<f32>(mp) + 0.5) * scale;
    } else {
        let dq = drawn_texel(q);
        st = texel_centre(dq);
        let px_q = vec2<i32>(floor(st));
        let raw_d = raw_depth_at_clamped(px_q, max_px);
        if raw_d <= 0.0 || is_first_person(raw_d) {
            return lowest;
        }
        // Erode isolated foreground twigs/blades via two symmetric neighbor taps.
        let st_p = texel_centre(dq + vec2(3.0, 3.0));
        let st_n = texel_centre(dq - vec2(3.0, 3.0));
        let raw_p = raw_depth_at_clamped(vec2<i32>(floor(st_p)), max_px);
        let raw_n = raw_depth_at_clamped(vec2<i32>(floor(st_n)), max_px);
        eff_d = raw_d;
        if raw_p > 0.0 && !is_first_person(raw_p) {
            eff_d = min(eff_d, raw_p);
        }
        if raw_n > 0.0 && !is_first_person(raw_n) {
            eff_d = min(eff_d, raw_n);
        }
    }
    let delta = view_pos_fast(st, eff_d, inv_size, inv_proj) - p;
    let dd = dot(delta, delta);
    if dd < 1e-8 {
        return lowest;
    }
    // Foreground slab-thickness attenuation so mid-air foliage does not act like solid walls.
    let fwd = max(dot(delta, v), 0.0);
    let lat = sqrt(max(dd - fwd * fwd, 0.0));
    let slab = 1.0 - smoothstep(lat * 0.85 + 8.0, lat * 1.7 + 26.0, fwd);
    let cosine = dot(delta, v) * inverseSqrt(max(dd, 1e-4)) - MACRO_HORIZON_BIAS;
    let weight = (1.0 - smoothstep(MACRO_FALLOFF_START, 1.0, dd / (radius * radius))) * slab;
    return mix(lowest, cosine, weight);
}

// Upward-weighted architectural sky-visibility (`.b`): detects roofs/awnings/overhangs.
fn macro_sky_visibility(
    c: vec2<f32>,
    p: vec3<f32>,
    n: vec3<f32>,
    v: vec3<f32>,
    nv: f32,
    dist: f32,
    size: vec2<f32>,
    inv_size: vec2<f32>,
    inv_proj: vec2<f32>,
    max_px: vec2<i32>,
    pyr: PyramidMeta,
    slices: i32,
    turn: f32,
    offset: f32,
    share_two_slices: bool,
    shared0: SliceGeom,
    shared1: SliceGeom,
) -> f32 {
    let fade = 1.0 - smoothstep(MACRO_FADE_START, MACRO_FADE_END, dist);
    if fade <= 0.0 {
        return 1.0;
    }
    // `ao.proj.z` is a share of the picture's height (ssao.rs `MAX_SCREEN_RADIUS`), so the cap
    // is in pixels only times the height, as the main estimate's is (`occlusion`): 1.6 times its largest
    // radius (128 pixels at 1080 lines). Without the height it was 0.12 pixels and the
    // function always returned 1 (#5373).
    let max_px_span = ao.proj.z * size.y * 1.6;
    let on_screen = min(MACRO_RADIUS * ao.proj.y * 0.5 * size.y / dist, max_px_span);
    if on_screen < 4.0 {
        return 1.0;
    }
    let up_v = normalize(ao.up_view.xyz);
    let use_pyramid = pyr.enabled != 0u;
    var dir0 = vec2(1.0, 0.0);
    if !share_two_slices {
        let phi0 = turn * PI / f32(slices);
        dir0 = vec2(cos(phi0), sin(phi0));
    }
    var visible = 0.0;
    var unblocked = 0.0;
    for (var k = 0; k < slices; k++) {
        var sg: SliceGeom;
        if share_two_slices {
            if k == 0 {
                sg = shared0;
            } else {
                sg = shared1;
            }
        } else {
            var dir: vec2<f32>;
            if k == 0 {
                dir = dir0;
            } else if slices == 2 && k == 1 {
                dir = vec2(-dir0.y, dir0.x);
            } else {
                let phi = (f32(k) + turn) * PI / f32(slices);
                dir = vec2(cos(phi), sin(phi));
            }
            sg = slice_geom(dir, n, v, nv);
        }
        let dir = sg.dir;
        let tangent = sg.tangent;
        let np_len = sg.np_len;
        let gamma = sg.gamma;
        let sin_g = sg.sin_g;
        let cos_g = sg.cos_g;
        var c_pos = -sin_g;
        var c_neg = sin_g;
        for (var j = 0; j < MACRO_STEPS; j++) {
            let f = (f32(j) + offset) / f32(MACRO_STEPS);
            let reach = 3.0 + f * f * (on_screen - 3.0);
            let mip = select(
                0,
                clamp(i32(floor(log2(max(reach / 3.0, 1.0)))), 1, pyr.mips),
                use_pyramid && reach >= 6.0,
            );
            let mip_size = pyramid_mip_size(mip, pyr);
            let s_pos = macro_horizon_cosine(c + dir * reach, p, v, -sin_g, size, inv_size, inv_proj, max_px, MACRO_RADIUS, mip, mip_size);
            let s_neg = macro_horizon_cosine(c - dir * reach, p, v, sin_g, size, inv_size, inv_proj, max_px, MACRO_RADIUS, mip, mip_size);
            c_pos = select(mix(c_pos, max(s_pos, -sin_g), MACRO_THIN_DECAY), mix(c_pos, s_pos, MACRO_THIN_RISE), s_pos > c_pos);
            c_neg = select(mix(c_neg, max(s_neg, sin_g), MACRO_THIN_DECAY), mix(c_neg, s_neg, MACRO_THIN_RISE), s_neg > c_neg);
        }
        let h_neg = max(-acos(clamp(c_neg, -1.0, 1.0)), gamma - HALF_PI);
        let h_pos = min(acos(clamp(c_pos, -1.0, 1.0)), gamma + HALF_PI);
        let up_t = dot(tangent, up_v);
        let w_pos = 0.55 + 0.95 * max(up_t, 0.0);
        let w_neg = 0.55 + 0.95 * max(-up_t, 0.0);
        visible += np_len * (w_neg * visible_arc(h_neg, gamma, cos_g, sin_g) + w_pos * visible_arc(h_pos, gamma, cos_g, sin_g));
        unblocked += np_len * (w_neg * visible_arc(gamma - HALF_PI, gamma, cos_g, sin_g) + w_pos * visible_arc(gamma + HALF_PI, gamma, cos_g, sin_g));
    }
    if unblocked <= 1e-5 {
        return 1.0;
    }
    let macro_vis = 1.0 - ao.up_view.w * (1.0 - clamp(visible / unblocked, 0.0, 1.0));
    return mix(1.0, macro_vis, fade);
}

// Screen-space sun contact shadow constants (game units; tight close-up contact seams).
const CONTACT_STEPS: i32 = 12;
const CONTACT_LENGTH: f32 = 24.0;
const CONTACT_FADE_START: f32 = 160.0;
const CONTACT_FADE_END: f32 = 380.0;

// Tight screen-space directional raymarch for crisp ground/bush/wheel contact shadows (`.a`).
fn sun_contact_shadow(half: vec2<i32>, p: vec3<f32>, n: vec3<f32>, dist: f32, size: vec2<f32>, inv_size: vec2<f32>, max_px: vec2<i32>) -> f32 {
    if ao.sun_view.w <= 0.001 || dist >= CONTACT_FADE_END {
        return 1.0;
    }
    let sun_dir = normalize(ao.sun_view.xyz);
    let ndotl = dot(n, sun_dir);
    if ndotl <= 0.02 {
        return 1.0;
    }
    let ray_len = clamp(CONTACT_LENGTH * (0.75 + 0.0003 * dist), 14.0, 32.0);
    let p0 = p + n * (0.25 + 0.0010 * dist) + sun_dir * (0.30 + 0.0008 * dist);
    var t_max = 1.0;
    if sun_dir.z > 1e-4 {
        let max_dz = (-ao.params.z * 1.15) - p0.z;
        if max_dz <= 0.0 {
            return 1.0;
        }
        t_max = min(1.0, max_dz / (sun_dir.z * ray_len));
    }
    // Cap screen-space march span to 24 px so steps stay <= 2 px apart and never dot thin geometry.
    let px0 = project_view(p0, size);
    let px1 = project_view(p0 + sun_dir * (ray_len * t_max), size);
    let delta_px = px1 - px0;
    let screen_span = length(delta_px);
    if screen_span > 24.0 {
        t_max *= 24.0 / screen_span;
    }
    let step_screen_dir = select(vec2(1.0, 0.0), delta_px / max(screen_span, 1e-4), screen_span > 1e-3);
    let perp = vec2(-step_screen_dir.y, step_screen_dir.x) * 3.0;
    let jitter = pattern(half);
    let min_bias = 0.30 + 0.0010 * dist;
    let thickness = 3.2 + 0.004 * dist;
    var hit = 0.0;
    for (var i = 0; i < CONTACT_STEPS; i++) {
        let t = ((f32(i) + jitter) / f32(CONTACT_STEPS)) * t_max;
        let qv = p0 + sun_dir * (ray_len * t);
        let qpx = project_view(qv, size);
        if any(qpx < vec2(0.0)) || any(qpx >= size) {
            break;
        }
        let raw_d = raw_depth_at_clamped(vec2<i32>(floor(qpx)), max_px);
        if raw_d <= 0.0 || is_first_person(raw_d) {
            continue;
        }
        let scene_z = ao.params.z / raw_d;
        let ray_z = -qv.z;
        let dz = ray_z - scene_z;
        if dz > min_bias && dz < thickness {
            let raw_d2 = raw_depth_at_clamped(vec2<i32>(floor(qpx + perp)), max_px);
            let raw_d3 = raw_depth_at_clamped(vec2<i32>(floor(qpx - perp)), max_px);
            if raw_d2 <= 0.0 || is_first_person(raw_d2) || raw_d3 <= 0.0 || is_first_person(raw_d3) {
                continue;
            }
            let eff_d = min(raw_d, min(raw_d2, raw_d3));
            let dz2 = ray_z - (ao.params.z / eff_d);
            if dz2 > min_bias && dz2 < thickness {
                let uv = qpx * inv_size;
                let edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
                let edge_fade = smoothstep(0.0, 0.06, edge);
                let conf = (1.0 - smoothstep(0.75, 1.0, t)) * (1.0 - smoothstep(thickness * 0.70, thickness, dz2)) * edge_fade;
                hit += conf * 0.34;
            }
        }
    }
    let strength = ao.sun_view.w * (1.0 - smoothstep(CONTACT_FADE_START, CONTACT_FADE_END, dist)) * smoothstep(0.02, 0.14, ndotl);
    return 1.0 - 0.28 * strength * clamp(hit, 0.0, 1.0);
}

@fragment
fn apply(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let src = textureSample(screen, screen_sampler, in.uv);
    let px = vec2<i32>(floor(in.position.xy));
    let d = depth_at(px);
    let shown = ao.mode.y > 0.5;
    if d <= 0.0 || ao.params.z / d >= ao.params.w {
        return select(src, vec4(1.0, 1.0, 1.0, src.a), shown);
    }
    let open = openness_at(px, d);
    return select(vec4(src.rgb * open, src.a), vec4(open, open, open, src.a), shown);
}

// Before FSR/DLSS/SGSR2 (picture placement fallback): multiplies the render-size HDR target.
@fragment
fn multiply(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let px = vec2<i32>(floor(in.position.xy));
    let d = depth_at(px);
    if d <= 0.0 || ao.params.z / d >= ao.params.w {
        return vec4(1.0);
    }
    let open = openness_at(px, d);
    let safe = select(1.0, min(open, 1.0), open >= 0.0);
    return vec4(safe, safe, safe, 1.0);
}

// Under multisampling (ssao.rs `resolve_depth`): copies sample 0 to a single-sampled depth
// texture once per frame so all subsequent AO passes read single-sampled texels.
@fragment
fn resolve_depth(in: FullscreenVertexOutput) -> @builtin(frag_depth) f32 {
    let p = vec2<i32>(floor(in.position.xy));
    return textureLoad(depth, p, 0);
}

// In the lighting (ssao.rs `ao_lighting_pass`): denoises full pixel 2q with the symmetric
// plane/distance-aware filter and stores (openness, min(dist, SKY)).
@fragment
fn denoise(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let px = vec2<i32>(floor(in.position.xy)) * 2;
    let d = depth_at(px);
    if d <= 0.0 {
        return texel(1.0, SKY);
    }
    let dist = ao.params.z / d;
    if dist >= ao.params.w {
        return texel(1.0, dist);
    }
    if ao.up_view.w > 0.001 || ao.sun_view.w > 0.001 {
        let phys = denoise_physical_with_openness(px, d);
        return vec4(phys.x, min(dist, SKY), phys.y, phys.z);
    }
    let open = openness_at(px, d);
    let safe = select(1.0, clamp(open, 0.0, 1.0), open >= 0.0);
    return texel(safe, dist);
}

// Stage 1 physical denoise fused with `openness_at` for even `px = 2q` (0 ULP vs separate calls):
// computes `depth_gradient` once and reuses the 5x5 `openness` loads across both the symmetric
// openness kernel and the 4x4 (`dx < 2 && dy < 2`) physical core + stride-2 outer ring.
fn denoise_physical_with_openness(px: vec2<i32>, d: f32) -> vec3<f32> {
    let near = ao.params.z;
    let z = near / d;
    let grad = depth_gradient(px, d);
    let size = vec2<i32>(textureDimensions(openness));
    let half = px >> vec2(1u);
    let dist_blur = smoothstep(110.0, 420.0, z);
    let soft_tol = (0.45 + 0.35 * dist_blur) * z + 85.0;

    // Symmetric 5x5 openness accumulators (`openness_at` with even `px`, `odd == (0, 0)`).
    var open_total = 0.0;
    var open_weight = 0.0;
    var open_dist_total = 0.0;
    var open_dist_weight = 0.0;
    var open_nearest = 1.0;
    var open_nearest_gap = 3.4e38;
    var open_soft_total = 0.0;
    var open_soft_count = 0.0;

    // 4x4 physical core accumulators (`half + (-2..=1, -2..=1)`).
    var plane_sum = vec3(0.0);
    var plane_w = 0.0;
    var dist_sum = vec3(0.0);
    var dist_w = 0.0;
    var soft_sum = vec3(0.0);
    var soft_count = 0.0;
    var nearest = vec3(1.0);
    var nearest_gap = 3.4e38;
    var min_v = vec3(1.0);
    var max_v = vec3(0.0);
    var valid_minmax = false;

    for (var dy = -2; dy <= 2; dy++) {
        let sy = select(1.0, 0.5, dy == -2 || dy == 2);
        for (var dx = -2; dx <= 2; dx++) {
            let sx = select(1.0, 0.5, dx == -2 || dx == 2);
            let spatial = sx * sy;
            let q = clamp(half + vec2(dx, dy), vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            let expected = d + dot(grad, vec2<f32>(q * 2 - px));
            let plane = near / max(expected, 1e-7);
            let gap = select(3.4e38, abs(t.g - plane), expected > 0.0);
            let w_base = max(1.0 - gap / (DENOISE_TOLERANCE * plane + 1.0), 0.0);
            let w_open = spatial * w_base;
            open_total += t.r * w_open;
            open_weight += w_open;
            let own_gap = abs(t.g - z);
            let wd_base = max(1.0 - own_gap / (FALLBACK_TOLERANCE * z + 1.0), 0.0);
            let wd_open = spatial * wd_base;
            open_dist_total += t.r * wd_open;
            open_dist_weight += wd_open;
            if own_gap < open_nearest_gap {
                open_nearest_gap = own_gap;
                open_nearest = t.r;
            }
            if own_gap <= SOFT_TOLERANCE * z + 1.0 {
                open_soft_total += t.r * spatial;
                open_soft_count += spatial;
            }
            if dx < 2 && dy < 2 {
                let v = vec3(t.r, t.b, t.a);
                plane_sum += v * w_base;
                plane_w += w_base;
                dist_sum += v * wd_base;
                dist_w += wd_base;
                if wd_base > 0.0 {
                    min_v = min(min_v, v);
                    max_v = max(max_v, v);
                    valid_minmax = true;
                }
                if own_gap < nearest_gap {
                    nearest_gap = own_gap;
                    nearest = v;
                }
                if t.g > 0.0 && t.g < SKY * 0.99 && own_gap <= soft_tol {
                    soft_sum += v;
                    soft_count += 1.0;
                }
            }
        }
    }

    let open_planar = smoothstep(PLANE_WEIGHT_FEW, PLANE_WEIGHT_FEW + PLANE_WEIGHT_BLEND, open_weight);
    let open_sum = mix(open_dist_total, open_total, open_planar);
    let open_sum_weight = mix(open_dist_weight, open_weight, open_planar);
    var open = select(open_nearest, open_sum / open_sum_weight, open_sum_weight > 0.0);
    if (u32(ao.variant.z) & VARIANT_SOFT) != 0u && open_soft_count > 0.0 {
        let open_sparse = 1.0 - smoothstep(SPARSE_FULL, SPARSE_NONE, open_weight);
        open = mix(open, open_soft_total / open_soft_count, SOFT_PULL * open_sparse);
    }
    let ao_in = select(1.0, clamp(open, 0.0, 1.0), open >= 0.0);

    // Outer ring at stride 2 (+-4 half-res texels = 18x18 screen px) for soft grass/bush/distant blur.
    for (var dy = -2; dy <= 2; dy++) {
        for (var dx = -2; dx <= 2; dx++) {
            if abs(dx) <= 1 && abs(dy) <= 1 {
                continue;
            }
            let q = clamp(half + vec2(dx, dy) * 2, vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            if t.g > 0.0 && t.g < SKY * 0.99 && abs(t.g - z) <= soft_tol {
                soft_sum += vec3(t.r, t.b, t.a);
                soft_count += 1.0;
            }
        }
    }
    let planar = smoothstep(PLANE_WEIGHT_FEW, PLANE_WEIGHT_FEW + PLANE_WEIGHT_BLEND, plane_w);
    let plane_mean = select(nearest, plane_sum / plane_w, plane_w > 0.0);
    let dist_mean = select(nearest, dist_sum / dist_w, dist_w > 0.0);
    let soft_mean = select(dist_mean, soft_sum / soft_count, soft_count > 0.0);
    let spread = select(0.0, max(max_v.x - min_v.x, max(max_v.y - min_v.y, max_v.z - min_v.z)), valid_minmax);
    let var_pull = smoothstep(0.08, 0.25, spread);
    let foliage_rough = 1.0 - smoothstep(3.0, 11.0, plane_w);
    let heavy_blur = max(dist_blur, max(foliage_rough, var_pull));

    var out = mix(dist_mean, plane_mean, planar * (1.0 - 0.65 * var_pull));
    out.x = mix(ao_in, out.x, max(heavy_blur, 1.0 - planar));

    if soft_count > 0.0 {
        let sparse = 1.0 - smoothstep(SPARSE_FULL, SPARSE_NONE, plane_w);
        let pull = max(SOFT_PULL * sparse, clamp(0.45 + 0.50 * heavy_blur, 0.0, 0.95) * step(0.02, heavy_blur));
        if pull > 0.0 {
            out = mix(out, soft_mean, pull);
        }
        let isolated = 1.0 - smoothstep(1.5, 4.5, dist_w);
        if isolated > 0.0 {
            out = mix(out, max(soft_mean, vec3(0.84, 0.88, 0.96)), isolated * 0.70);
        }
    }
    return select(vec3(1.0), clamp(out, vec3(0.0), vec3(1.0)), out >= vec3(0.0));
}

// Stage 2 physical denoise (separable 1D bilateral a-trous kernel: horizontal `denoise_wide_h`
// then vertical `denoise_wide`, 7+7 taps instead of 7x7 = 49). Preserves `.g` depth verbatim so
// both passes see identical depth weights. Passes through unchanged when physical channels are off.
fn denoise_wide_1d(half: vec2<i32>, axis: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(openness));
    let c = textureLoad(openness, clamp(half, vec2(0), size - 1), 0);
    if ao.up_view.w <= 0.001 && ao.sun_view.w <= 0.001 {
        return c;
    }
    let z = c.g;
    if z <= 0.0 || z >= ao.params.w + 300.0 {
        return c;
    }
    let dist_blur = smoothstep(110.0, 420.0, z);
    // When `z >= 420.0` (`dist_blur == 1.0`), `max(1.0, foliage_rough) == 1.0` and
    // `stride == 4` for every `foliage_rough in [0, 1]` (exact 0-ULP skip of 4 cross loads).
    var foliage_rough = 0.0;
    if dist_blur < 1.0 {
        let zw = textureLoad(openness, clamp(half + vec2(-2, 0), vec2(0), size - 1), 0).g;
        let ze = textureLoad(openness, clamp(half + vec2(2, 0), vec2(0), size - 1), 0).g;
        let zn = textureLoad(openness, clamp(half + vec2(0, -2), vec2(0), size - 1), 0).g;
        let zs = textureLoad(openness, clamp(half + vec2(0, 2), vec2(0), size - 1), 0).g;
        let inv_z = 1.0 / max(z, 1.0);
        let sky_edge = zw <= 0.0 || ze <= 0.0 || zn <= 0.0 || zs <= 0.0 || zw >= SKY * 0.99 || ze >= SKY * 0.99 || zn >= SKY * 0.99 || zs >= SKY * 0.99;
        let err_x = abs(0.5 * (1.0 / max(zw, 1.0) + 1.0 / max(ze, 1.0)) - inv_z) * z;
        let err_y = abs(0.5 * (1.0 / max(zn, 1.0) + 1.0 / max(zs, 1.0)) - inv_z) * z;
        foliage_rough = select(smoothstep(0.03, 0.20, max(err_x, err_y)), 1.0, sky_edge);
    }
    let blur_amt = max(dist_blur, foliage_rough);
    let stride = select(2, 3, dist_blur > 0.25 || foliage_rough > 0.35) + select(0, 1, dist_blur > 0.65);
    let tol = (0.06 + 0.55 * blur_amt) * z + 2.0 + 95.0 * blur_amt;

    var sum = vec3(0.0);
    var w_sum = 0.0;
    if blur_amt < 0.02 {
        var g3 = array<f32, 3>(1.0, 2.0, 1.0);
        for (var d = -1; d <= 1; d++) {
            let q = clamp(half + axis * (d * stride), vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            if t.g <= 0.0 || t.g >= SKY * 0.99 {
                continue;
            }
            let w_depth = max(1.0 - abs(t.g - z) / tol, 0.0);
            let w = g3[d + 1] * w_depth;
            sum += vec3(t.r, t.b, t.a) * w;
            w_sum += w;
        }
    } else {
        var g_w = array<f32, 7>(1.0, 6.0, 15.0, 20.0, 15.0, 6.0, 1.0);
        for (var d = -3; d <= 3; d++) {
            let q = clamp(half + axis * (d * stride), vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            if t.g <= 0.0 || t.g >= SKY * 0.99 {
                continue;
            }
            let w_depth = max(1.0 - abs(t.g - z) / tol, 0.0);
            let w = g_w[d + 3] * w_depth;
            sum += vec3(t.r, t.b, t.a) * w;
            w_sum += w;
        }
    }
    let res = select(vec3(c.r, c.b, c.a), sum / w_sum, w_sum > 1e-4);
    let safe_res = select(vec3(1.0), clamp(res, vec3(0.0), vec3(1.0)), res >= vec3(0.0));
    return vec4(safe_res.x, min(z, SKY), safe_res.y, safe_res.z);
}

// Stage 2a physical denoise: horizontal 1D Gaussian a-trous pass (mid -> openness ping-pong).
@fragment
fn denoise_wide_h(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    return denoise_wide_1d(vec2<i32>(floor(in.position.xy)), vec2(1, 0));
}

// Stage 2b physical denoise: vertical 1D Gaussian a-trous pass (openness ping-pong -> denoised).
@fragment
fn denoise_wide(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    return denoise_wide_1d(vec2<i32>(floor(in.position.xy)), vec2(0, 1));
}

// Stage 1 Physical MRT denoise: identical bilateral weights to `denoise_physical_channels`,
// jointly filtering both AO/sky-vis/sun-contact and the world-space GTAO bent normal.
@fragment
fn denoise_bent(in: FullscreenVertexOutput) -> OcclusionBentOut {
    let half = vec2<i32>(floor(in.position.xy));
    let px = half * 2;
    let d = depth_at(px);
    if d <= 0.0 {
        return OcclusionBentOut(texel(1.0, SKY), vec4(0.0));
    }
    let dist = ao.params.z / d;
    if dist >= ao.params.w {
        return OcclusionBentOut(texel(1.0, dist), vec4(0.0));
    }
    let open = openness_at(px, d);
    let safe = select(1.0, clamp(open, 0.0, 1.0), open >= 0.0);
    let near = ao.params.z;
    let z = dist;
    let grad = depth_gradient(px, d);
    let size = vec2<i32>(textureDimensions(openness));
    let odd = px & vec2(1);
    let dist_blur = smoothstep(110.0, 420.0, z);
    let soft_tol = (0.45 + 0.35 * dist_blur) * z + 85.0;
    var plane_sum = vec3(0.0);
    var plane_w = 0.0;
    var dist_sum = vec3(0.0);
    var dist_w = 0.0;
    var soft_sum = vec3(0.0);
    var soft_count = 0.0;
    var bent_plane = vec4(0.0);
    var bent_dist = vec4(0.0);
    var bent_soft = vec4(0.0);
    var nearest = vec3(1.0);
    var nearest_bent = vec4(0.0);
    var nearest_gap = 3.4e38;
    var min_v = vec3(1.0);
    var max_v = vec3(0.0);
    var valid_minmax = false;
    for (var dy = -2; dy <= 2; dy++) {
        let sy = select(select(1.0, 0.5, dy == -2 || dy == 2), select(1.0, 0.0, dy == -2), odd.y == 1);
        if sy <= 0.0 {
            continue;
        }
        for (var dx = -2; dx <= 2; dx++) {
            let sx = select(select(1.0, 0.5, dx == -2 || dx == 2), select(1.0, 0.0, dx == -2), odd.x == 1);
            if sx <= 0.0 {
                continue;
            }
            let spatial = sx * sy;
            let q = clamp(half + vec2(dx, dy), vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            let b = textureLoad(bent_in, q, 0);
            let v = vec3(t.r, t.b, t.a);
            let expected = d + dot(grad, vec2<f32>(q * 2 - px));
            let plane = near / max(expected, 1e-7);
            let gap = select(3.4e38, abs(t.g - plane), expected > 0.0);
            let w = spatial * max(1.0 - gap / (DENOISE_TOLERANCE * plane + 1.0), 0.0);
            plane_sum += v * w;
            plane_w += w;
            bent_plane += b * w;
            let own_gap = abs(t.g - z);
            let wd = spatial * max(1.0 - own_gap / (FALLBACK_TOLERANCE * z + 1.0), 0.0);
            dist_sum += v * wd;
            dist_w += wd;
            bent_dist += b * wd;
            if wd > 0.0 {
                min_v = min(min_v, v);
                max_v = max(max_v, v);
                valid_minmax = true;
            }
            if own_gap < nearest_gap {
                nearest_gap = own_gap;
                nearest = v;
                nearest_bent = b;
            }
            if t.g > 0.0 && t.g < SKY * 0.99 && own_gap <= soft_tol {
                soft_sum += v * spatial;
                bent_soft += b * spatial;
                soft_count += spatial;
            }
        }
    }
    for (var dy = -2; dy <= 2; dy++) {
        for (var dx = -2; dx <= 2; dx++) {
            if abs(dx) <= 1 && abs(dy) <= 1 {
                continue;
            }
            let q = clamp(half + vec2(dx, dy) * 2, vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            if t.g > 0.0 && t.g < SKY * 0.99 && abs(t.g - z) <= soft_tol {
                soft_sum += vec3(t.r, t.b, t.a);
                bent_soft += textureLoad(bent_in, q, 0);
                soft_count += 1.0;
            }
        }
    }
    let planar = smoothstep(PLANE_WEIGHT_FEW, PLANE_WEIGHT_FEW + PLANE_WEIGHT_BLEND, plane_w);
    let plane_mean = select(nearest, plane_sum / plane_w, plane_w > 0.0);
    let dist_mean = select(nearest, dist_sum / dist_w, dist_w > 0.0);
    let soft_mean = select(dist_mean, soft_sum / soft_count, soft_count > 0.0);
    let b_plane_mean = select(nearest_bent, bent_plane / plane_w, plane_w > 0.0);
    let b_dist_mean = select(nearest_bent, bent_dist / dist_w, dist_w > 0.0);
    let b_soft_mean = select(b_dist_mean, bent_soft / soft_count, soft_count > 0.0);
    let spread = select(0.0, max(max_v.x - min_v.x, max(max_v.y - min_v.y, max_v.z - min_v.z)), valid_minmax);
    let var_pull = smoothstep(0.08, 0.25, spread);
    let foliage_rough = 1.0 - smoothstep(3.0, 11.0, plane_w);
    let heavy_blur = max(dist_blur, max(foliage_rough, var_pull));

    var out = mix(dist_mean, plane_mean, planar * (1.0 - 0.65 * var_pull));
    var b_out = mix(b_dist_mean, b_plane_mean, planar * (1.0 - 0.65 * var_pull));
    out.x = mix(safe, out.x, max(heavy_blur, 1.0 - planar));

    if soft_count > 0.0 {
        let sparse = 1.0 - smoothstep(SPARSE_FULL, SPARSE_NONE, plane_w);
        let pull = max(SOFT_PULL * sparse, clamp(0.45 + 0.50 * heavy_blur, 0.0, 0.95) * step(0.02, heavy_blur));
        if pull > 0.0 {
            out = mix(out, soft_mean, pull);
            b_out = mix(b_out, b_soft_mean, pull * 0.65);
        }
        let isolated = 1.0 - smoothstep(1.5, 4.5, dist_w);
        if isolated > 0.0 {
            out = mix(out, max(soft_mean, vec3(0.84, 0.88, 0.96)), isolated * 0.70);
        }
    }
    let phys = select(vec3(1.0), clamp(out, vec3(0.0), vec3(1.0)), out >= vec3(0.0));
    let b_len2 = dot(b_out.xyz, b_out.xyz);
    let b_norm = select(vec4(0.0), vec4(b_out.xyz * inverseSqrt(b_len2), clamp(b_out.w, 0.0, 1.0)), b_len2 > 1e-4 && b_out.w > 0.01);
    return OcclusionBentOut(vec4(phys.x, min(dist, SKY), phys.y, phys.z), b_norm);
}

// Stage 2 Physical MRT wide denoise: identical 7x7 Gaussian a-trous bilateral weights to
// `denoise_wide`, jointly smoothing both AO/sky-vis/sun-contact and the world-space bent normal.
@fragment
fn denoise_wide_bent(in: FullscreenVertexOutput) -> OcclusionBentOut {
    let half = vec2<i32>(floor(in.position.xy));
    let size = vec2<i32>(textureDimensions(openness));
    let c = textureLoad(openness, clamp(half, vec2(0), size - 1), 0);
    let cb = textureLoad(bent_in, clamp(half, vec2(0), size - 1), 0);
    if ao.up_view.w <= 0.001 && ao.sun_view.w <= 0.001 {
        return OcclusionBentOut(c, cb);
    }
    let z = c.g;
    if z <= 0.0 || z >= SKY * 0.99 {
        return OcclusionBentOut(c, vec4(0.0));
    }
    let zw = textureLoad(openness, clamp(half + vec2(-2, 0), vec2(0), size - 1), 0).g;
    let ze = textureLoad(openness, clamp(half + vec2(2, 0), vec2(0), size - 1), 0).g;
    let zn = textureLoad(openness, clamp(half + vec2(0, -2), vec2(0), size - 1), 0).g;
    let zs = textureLoad(openness, clamp(half + vec2(0, 2), vec2(0), size - 1), 0).g;
    let inv_z = 1.0 / max(z, 1.0);
    let sky_edge = zw <= 0.0 || ze <= 0.0 || zn <= 0.0 || zs <= 0.0 || zw >= SKY * 0.99 || ze >= SKY * 0.99 || zn >= SKY * 0.99 || zs >= SKY * 0.99;
    let err_x = abs(0.5 * (1.0 / max(zw, 1.0) + 1.0 / max(ze, 1.0)) - inv_z) * z;
    let err_y = abs(0.5 * (1.0 / max(zn, 1.0) + 1.0 / max(zs, 1.0)) - inv_z) * z;
    let foliage_rough = select(smoothstep(0.03, 0.20, max(err_x, err_y)), 1.0, sky_edge);
    let dist_blur = smoothstep(110.0, 420.0, z);
    let blur_amt = max(dist_blur, foliage_rough);
    let stride = select(2, 3, dist_blur > 0.25 || foliage_rough > 0.35) + select(0, 1, dist_blur > 0.65);
    let tol = (0.06 + 0.55 * blur_amt) * z + 2.0 + 95.0 * blur_amt;

    var g_w = array<f32, 7>(1.0, 6.0, 15.0, 20.0, 15.0, 6.0, 1.0);
    var sum = vec3(0.0);
    var b_sum = vec4(0.0);
    var w_sum = 0.0;
    for (var dy = -3; dy <= 3; dy++) {
        let wy = g_w[dy + 3];
        for (var dx = -3; dx <= 3; dx++) {
            let q = clamp(half + vec2(dx, dy) * stride, vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            if t.g <= 0.0 || t.g >= SKY * 0.99 {
                continue;
            }
            let w_depth = max(1.0 - abs(t.g - z) / tol, 0.0);
            let w = wy * g_w[dx + 3] * w_depth;
            sum += vec3(t.r, t.b, t.a) * w;
            b_sum += textureLoad(bent_in, q, 0) * w;
            w_sum += w;
        }
    }
    let res = select(vec3(c.r, c.b, c.a), sum / w_sum, w_sum > 1e-4);
    let b_res = select(cb, b_sum / w_sum, w_sum > 1e-4);
    let safe_res = select(vec3(1.0), clamp(res, vec3(0.0), vec3(1.0)), res >= vec3(0.0));
    let b_len2 = dot(b_res.xyz, b_res.xyz);
    let b_norm = select(vec4(0.0), vec4(b_res.xyz * inverseSqrt(b_len2), clamp(b_res.w, 0.0, 1.0)), b_len2 > 1e-4 && b_res.w > 0.01);
    return OcclusionBentOut(vec4(safe_res.x, min(z, SKY), safe_res.y, safe_res.z), b_norm);
}

// How open pixel `px` (depth value `d`, not sky or first-person) is, from the
// half-resolution texels. Symmetric kernel centred on `px` whose 4 x 4 Bayer phase sums
// equal 1 on a flat plane (total flat-plane weight 16).
fn openness_at(px: vec2<i32>, d: f32) -> f32 {
    let near = ao.params.z;
    let z = near / d;
    let grad = depth_gradient(px, d);
    let size = vec2<i32>(textureDimensions(openness));
    let half = px >> vec2(1u);
    let odd = px & vec2(1);
    var total = 0.0;
    var weight = 0.0;
    var dist_total = 0.0;
    var dist_weight = 0.0;
    var nearest = 1.0;
    var nearest_gap = 3.4e38;
    // Variant `soft`: the plain sum and count of the texels within SOFT_TOLERANCE of this
    // pixel's distance.
    var soft_total = 0.0;
    var soft_count = 0.0;
    for (var dy = -2; dy <= 2; dy++) {
        let sy = select(select(1.0, 0.5, dy == -2 || dy == 2), select(1.0, 0.0, dy == -2), odd.y == 1);
        if sy <= 0.0 {
            continue;
        }
        for (var dx = -2; dx <= 2; dx++) {
            let sx = select(select(1.0, 0.5, dx == -2 || dx == 2), select(1.0, 0.0, dx == -2), odd.x == 1);
            if sx <= 0.0 {
                continue;
            }
            let spatial = sx * sy;
            let q = clamp(half + vec2(dx, dy), vec2(0), size - 1);
            let t = textureLoad(openness, q, 0);
            let expected = d + dot(grad, vec2<f32>(q * 2 - px));
            let plane = near / max(expected, 1e-7);
            let gap = select(3.4e38, abs(t.g - plane), expected > 0.0);
            let w = spatial * max(1.0 - gap / (DENOISE_TOLERANCE * plane + 1.0), 0.0);
            total += t.r * w;
            weight += w;
            let own_gap = abs(t.g - z);
            let wd = spatial * max(1.0 - own_gap / (FALLBACK_TOLERANCE * z + 1.0), 0.0);
            dist_total += t.r * wd;
            dist_weight += wd;
            if own_gap < nearest_gap {
                nearest_gap = own_gap;
                nearest = t.r;
            }
            if own_gap <= SOFT_TOLERANCE * z + 1.0 {
                soft_total += t.r * spatial;
                soft_count += spatial;
            }
        }
    }
    let planar = smoothstep(PLANE_WEIGHT_FEW, PLANE_WEIGHT_FEW + PLANE_WEIGHT_BLEND, weight);
    let sum = mix(dist_total, total, planar);
    let sum_weight = mix(dist_weight, weight, planar);
    let open = select(nearest, sum / sum_weight, sum_weight > 0.0);
    if (u32(ao.variant.z) & VARIANT_SOFT) == 0u || soft_count <= 0.0 {
        return open;
    }
    let sparse = 1.0 - smoothstep(SPARSE_FULL, SPARSE_NONE, weight);
    return mix(open, soft_total / soft_count, SOFT_PULL * sparse);
}

// How the depth value changes per pixel at pixel `px` (depth value `d`): valid in-bounds
// reverse-Z difference on each axis, guarding viewport borders and depth jumps.
fn depth_gradient(px: vec2<i32>, d: f32) -> vec2<f32> {
    let t = drawn_texel(vec2<f32>(px) + 0.5);
    let max_t = drawn_max();
    let pitch = ao.render_scale.zw / ao.render_scale.xy;
    let dl = texel_depth_checked(t - vec2(1.0, 0.0), max_t);
    let dr = texel_depth_checked(t + vec2(1.0, 0.0), max_t);
    let du = texel_depth_checked(t - vec2(0.0, 1.0), max_t);
    let db = texel_depth_checked(t + vec2(0.0, 1.0), max_t);
    let el = select(3.4e38, abs(d - dl), dl > 0.0);
    let er = select(3.4e38, abs(dr - d), dr > 0.0);
    let eu = select(3.4e38, abs(d - du), du > 0.0);
    let eb = select(3.4e38, abs(db - d), db > 0.0);
    let max_step = max(d * STEP_REJECT_RATIO, 1e-6);
    let gx = select(0.0, select(d - dl, dr - d, er < el), min(el, er) <= max_step);
    let gy = select(0.0, select(d - du, db - d, eb < eu), min(eu, eb) <= max_step);
    return vec2(gx, gy) / pitch;
}
